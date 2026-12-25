//! Checks against a real server. They skip unless RS3_TEST_BASE is set, see `live_server.sh`.
use std::{
    collections::BTreeMap,
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rs3_wire::{Rpc, methods};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    process::{Child, Command},
    runtime::Handle,
    time::{Instant, sleep, timeout},
};

use super::*;

/// The tests share one database and port.
static SERVER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Server {
    child: Child,
    _alone: tokio::sync::MutexGuard<'static, ()>,
}

fn script(mode: &str) -> Command {
    let mut command = Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/net/live_server.sh"));
    command.arg(mode).kill_on_drop(true);
    command
}

impl Server {
    async fn start() -> Option<Self> {
        if std::env::var_os("RS3_TEST_BASE").is_none() {
            eprintln!("skipped: RS3_TEST_BASE is not set");
            return None;
        }
        let alone = SERVER.lock().await;
        Some(Self { child: Self::spawn(), _alone: alone })
    }

    fn spawn() -> Child {
        script("serve").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
    }

    async fn restart(&mut self) {
        self.child.kill().await.unwrap();
        self.child = Self::spawn();
    }

    async fn signal(&self, signal: &str) {
        let pid = self.child.id().unwrap().to_string();
        assert!(Command::new("kill").args([signal, &pid]).status().await.unwrap().success());
    }

    async fn stop(mut self) {
        self.signal("-TERM").await;
        let _ = timeout(Duration::from_secs(20), self.child.wait()).await;
    }

    async fn pair(&self, net: &Net, store: &Arc<MemoryStore>) -> Paired {
        let started = Instant::now();
        loop {
            let link = String::from_utf8(script("pair").output().await.unwrap().stdout).unwrap();
            match net.pair(link.trim(), "live test", None, store.clone()).await {
                Ok(paired) => return paired,
                Err(error) => assert!(started.elapsed() < Duration::from_secs(60), "{error:?}"),
            }
            sleep(Duration::from_millis(500)).await;
        }
    }
}

fn thread_id(title: &str) -> String {
    let base = std::env::var("RS3_TEST_BASE").unwrap();
    let ids: Value = serde_json::from_slice(&std::fs::read(format!("{base}/bench-threads.json")).unwrap()).unwrap();
    ids[title].as_str().unwrap().to_owned()
}

async fn reaches(environment: &Environment, what: &str, limit: u64, wanted: impl Fn(&State) -> bool) -> State {
    let mut state = environment.state();
    let reached = timeout(Duration::from_secs(limit), state.wait_for(wanted)).await.map(|state| state.unwrap().clone());
    reached.unwrap_or_else(|_| panic!("not {what} within {limit}s: {:?}", environment.state().borrow()))
}

async fn ready(environment: &Environment) {
    reaches(environment, "ready", 90, |state| matches!(state, State::Ready { .. })).await;
}

struct ThreadStream;
impl Rpc for ThreadStream {
    const TAG: &'static str = "orchestration.subscribeThread";
    const STREAM: bool = true;
    type Input = Value;
    type Output = Value;
    type Error = Value;
}

struct Dispatch;
impl Rpc for Dispatch {
    const TAG: &'static str = "orchestration.dispatchCommand";
    const STREAM: bool = false;
    type Input = Value;
    type Output = Value;
    type Error = Value;
}

fn message(thread: &str) -> Value {
    json!({
        "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
        "commandId": uuid::Uuid::new_v4().to_string(), "messageId": uuid::Uuid::new_v4().to_string(),
        "threadId": thread, "text": "go", "attachments": [], "dispatchMode": {"type": "start_immediately"},
    })
}

/// Applies thread updates strictly: any repeated, skipped or misplaced one panics.
#[derive(Default)]
struct Timeline {
    sequence: Option<u64>,
    event_log: Option<String>,
    items: BTreeMap<String, Value>,
    active: bool,
    snapshots: usize,
}

impl Timeline {
    fn input(&self, thread: &str) -> Value {
        let mut input = json!({
            "threadId": thread, "requestCompletionMarker": true, "acceptBoundedSnapshot": true, "acceptTextDeltas": true,
        });
        if let (Some(sequence), Some(event_log)) = (self.sequence, &self.event_log) {
            input["afterSequence"] = json!(sequence);
            input["eventLogId"] = json!(event_log);
        }
        input
    }

    fn apply(&mut self, update: &Value) {
        if let Some(event_log) = update["eventLogId"].as_str() {
            self.event_log = Some(event_log.into());
        }
        match update["kind"].as_str().unwrap() {
            "snapshot" => {
                self.snapshots += 1;
                self.sequence = update["snapshotSequence"].as_u64();
                self.active = !update["projection"]["thread"]["activeRunId"].is_null();
                self.items.clear();
                for row in update["projection"]["visibleTurnItems"].as_array().unwrap() {
                    self.items.insert(row["item"]["id"].as_str().unwrap().into(), row["item"].clone());
                }
                return;
            }
            "synchronized" => return,
            "text-delta" => {
                let id = if update["target"] == "turn-item" { &update["id"] } else { &update["mirrorItemId"] };
                if let Some(item) = id.as_str().and_then(|id| self.items.get_mut(id)) {
                    let text = item["text"].as_str().unwrap();
                    let length = text.encode_utf16().count() as u64;
                    assert_eq!(update["offset"].as_u64().unwrap(), length, "a delta does not continue the text");
                    item["text"] = json!(format!("{text}{}", update["chunk"].as_str().unwrap()));
                }
            }
            _ => match update["event"]["type"].as_str().unwrap() {
                "turn-item.updated" => {
                    let item = &update["event"]["payload"];
                    self.items.insert(item["id"].as_str().unwrap().into(), item.clone());
                }
                "run.created" | "run.updated" => {
                    let status = update["event"]["payload"]["status"].as_str().unwrap_or_default();
                    self.active = !matches!(status, "completed" | "failed" | "interrupted" | "cancelled" | "error");
                }
                _ => {}
            },
        }
        let sequence = update["sequence"].as_u64().unwrap();
        // One stored event can carry both a delta and an update.
        assert!(self.sequence.is_none_or(|last| sequence >= last), "{sequence} arrived after {:?}", self.sequence);
        self.sequence = Some(sequence);
    }

    fn replies(&self) -> Vec<(&str, &str)> {
        let replies = self.items.iter().filter(|(_, item)| item["type"] == "assistant_message");
        replies.map(|(id, item)| (id.as_str(), item["text"].as_str().unwrap())).collect()
    }

    fn reply_length(&self) -> usize {
        self.replies().iter().map(|(_, text)| text.len()).sum()
    }
}

struct Follower {
    timeline: Arc<Mutex<Timeline>>,
    updates: Subscription<ThreadStream>,
}

impl Follower {
    fn new(environment: &Environment, thread: &str) -> Self {
        let timeline = Arc::new(Mutex::new(Timeline::default()));
        let (cursor, thread) = (timeline.clone(), thread.to_owned());
        let updates = environment.subscribe(move || cursor.lock().unwrap().input(&thread));
        Self { timeline, updates }
    }

    async fn until(&mut self, what: &str, limit: u64, done: impl Fn(&Timeline, &Value) -> bool) {
        let follow = async {
            loop {
                let update = self.updates.next().await.unwrap().unwrap();
                let mut timeline = self.timeline.lock().unwrap();
                timeline.apply(&update);
                if done(&timeline, &update) {
                    return;
                }
            }
        };
        timeout(Duration::from_secs(limit), follow).await.unwrap_or_else(|_| panic!("not {what} within {limit}s"));
    }
}

#[tokio::test]
async fn follows_the_shell_and_a_long_thread_with_the_generated_types() {
    let Some(server) = Server::start().await else { return };
    let (net, store) = (Net::new(Handle::current()), Arc::new(MemoryStore::default()));
    let paired = server.pair(&net, &store).await;
    let environment = net.connect(&paired.environment_id, vec![paired.route], None, store);
    ready(&environment).await;

    let mut shell = environment.subscribe::<methods::OrchestrationSubscribeShell>(|| {
        serde_json::from_value(json!({"requestCompletionMarker": true})).unwrap()
    });
    let long = thread_id("Bench long");
    let mut thread = environment.subscribe::<methods::OrchestrationSubscribeThread>(move || {
        serde_json::from_value(json!({"threadId": long, "requestCompletionMarker": true})).unwrap()
    });
    for _ in 0..2 {
        shell.next().await.unwrap().unwrap();
        thread.next().await.unwrap().unwrap();
    }
    environment.call::<methods::ServerProbe>(&rs3_wire::Empty {}).await.unwrap();
    server.stop().await;
}

#[tokio::test]
async fn a_killed_server_loses_and_repeats_no_update() {
    let Some(mut server) = Server::start().await else { return };
    let (net, store) = (Net::new(Handle::current()), Arc::new(MemoryStore::default()));
    let paired = server.pair(&net, &store).await;
    let environment = net.connect(&paired.environment_id, vec![paired.route], None, store);
    ready(&environment).await;

    let thread = thread_id("Bench stream");
    let mut follower = Follower::new(&environment, &thread);
    follower.until("synchronized", 30, |_, update| update["kind"] == "synchronized").await;
    let before = follower.timeline.lock().unwrap().reply_length();
    let mut sent = Err(CallError::NotConnected);
    // The agent may still be starting.
    for _ in 0..30 {
        sent = environment.call::<Dispatch>(&message(&thread)).await;
        if sent.is_ok() {
            break;
        }
        sleep(Duration::from_secs(1)).await;
    }
    sent.unwrap();
    follower.until("streaming", 60, |timeline, _| timeline.reply_length() > before + 3000).await;

    let at_kill = follower.timeline.lock().unwrap().reply_length() - before;
    server.restart().await;
    // Every update, before and after, passes the strict checks in `apply`.
    follower.until("resumed", 120, |_, update| update["kind"] == "synchronized").await;
    follower.until("settled", 120, |timeline, _| !timeline.active).await;

    let mut fresh = Follower::new(&environment, &thread);
    fresh.until("synchronized", 30, |_, update| update["kind"] == "synchronized").await;
    let (followed, fresh) = (follower.timeline.lock().unwrap(), fresh.timeline.lock().unwrap());
    let (reply, snapshots) = (followed.reply_length() - before, followed.snapshots);
    eprintln!("killed after {at_kill} characters of {reply}; snapshots {snapshots}");
    assert_eq!(followed.replies(), fresh.replies());
    drop((followed, fresh));
    server.stop().await;
}

#[tokio::test]
async fn a_frozen_server_is_noticed_and_picked_up_again() {
    let Some(server) = Server::start().await else { return };
    let (net, store) = (Net::new(Handle::current()), Arc::new(MemoryStore::default()));
    let paired = server.pair(&net, &store).await;
    let environment = net.connect(&paired.environment_id, vec![paired.route], None, store);
    ready(&environment).await;
    let mut follower = Follower::new(&environment, &thread_id("Bench stream"));
    follower.until("synchronized", 30, |_, update| update["kind"] == "synchronized").await;

    // A pause shorter than the probe allows must not cost the session.
    let mut state = environment.state();
    state.mark_unchanged();
    server.signal("-STOP").await;
    environment.wake(Wake::NetworkChanged);
    sleep(Duration::from_secs(2)).await;
    server.signal("-CONT").await;
    environment.call::<methods::ServerProbe>(&rs3_wire::Empty {}).await.unwrap();
    assert!(!state.has_changed().unwrap());

    server.signal("-STOP").await;
    let frozen = Instant::now();
    reaches(&environment, "waiting", 30, |state| matches!(state, State::Retrying { .. } | State::Connecting { .. })).await;
    eprintln!("noticed after {:?}", frozen.elapsed());
    sleep(Duration::from_secs(5)).await;
    server.signal("-CONT").await;
    let thawed = Instant::now();
    ready(&environment).await;
    follower.until("resumed", 30, |_, update| update["kind"] == "synchronized").await;
    eprintln!("recovered after {:?}", thawed.elapsed());
    server.stop().await;
}

#[tokio::test]
async fn a_better_route_takes_over_and_a_due_token_renews_on_the_live_session() {
    let Some(server) = Server::start().await else { return };
    let (net, store) = (Net::new(Handle::current()), Arc::new(MemoryStore::default()));
    let paired = server.pair(&net, &store).await;
    let id = paired.route.credential().to_owned();
    let first = store.load(&id).unwrap().unwrap();
    let due = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64 + 65_000;
    store.save(&id, &Credential { expires_at_ms: due, ..first.clone() }).unwrap();

    let other = Route::new(&paired.route.address().replace("127.0.0.1", "localhost"), &id).unwrap();
    let environment = net.connect(&paired.environment_id, vec![other.clone()], None, store.clone());
    ready(&environment).await;
    let mut state = environment.state();
    state.mark_unchanged();
    environment.set_routes(vec![paired.route.clone(), other]);
    timeout(Duration::from_secs(20), state.changed()).await.unwrap().unwrap();
    assert_eq!(*state.borrow_and_update(), State::Ready { address: paired.route.address().into() });

    sleep(Duration::from_secs(8)).await;
    assert_ne!(store.load(&id).unwrap().unwrap().token, first.token);
    assert!(!state.has_changed().unwrap());
    environment.call::<methods::ServerProbe>(&rs3_wire::Empty {}).await.unwrap();
    server.stop().await;
}

#[tokio::test]
async fn another_environment_at_a_saved_address_never_sees_the_credential() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = vec![0; 8192];
            let length = socket.read(&mut request).await.unwrap();
            log.lock().unwrap().push(String::from_utf8_lossy(&request[..length]).into_owned());
            let body = r#"{"environmentId":"impostor","label":"x","orchestrationProtocolVersion":2,"capabilities":{}}"#;
            let reply = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{body}", body.len());
            socket.write_all(reply.as_bytes()).await.unwrap();
        }
    });
    let store = Arc::new(MemoryStore::default());
    let net = Net::new(Handle::current());
    let credential = Credential { token: "secret".into(), paired_at: address.clone(), key: None, expires_at_ms: 0 };
    store.save("saved", &credential).unwrap();
    let wrong = Failure::WrongEnvironment { expected: "mine".into(), actual: "impostor".into() };

    let environment = net.connect("mine", vec![Route::new(&address, "saved").unwrap()], None, store.clone());
    let state = reaches(&environment, "blocked", 10, |state| matches!(state, State::Blocked(_))).await;
    assert_eq!(state, State::Blocked(wrong.clone()));
    let link = format!("{address}/pair#token=secret");
    assert_eq!(net.pair(&link, "test", Some("mine"), store).await.unwrap_err(), wrong);

    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(seen.iter().all(|request| request.starts_with("GET /.well-known/") && !request.contains("secret")));
}

/// Requests beside the socket, on the same server.
#[path = "transfer_tests.rs"]
mod transfer;
