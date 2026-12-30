use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{Duration, Instant, sleep, timeout},
};
use tokio_tungstenite::tungstenite::Message;

use super::{super::{Credential, MemoryStore}, *};

async fn refusing() -> (String, Arc<Mutex<Vec<Instant>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(Mutex::new(Vec::new()));
    let seen = hits.clone();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            seen.lock().unwrap().push(Instant::now());
            tokio::spawn(async move {
                let mut buffer = [0; 4096];
                let _ = socket.read(&mut buffer).await;
                let _ = socket.write_all(b"HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await;
            });
        }
    });
    (address, hits)
}

async fn refusing_descriptor() -> (String, Arc<Mutex<Vec<Instant>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(Mutex::new(Vec::new()));
    let seen = hits.clone();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            seen.lock().unwrap().push(Instant::now());
            tokio::spawn(async move {
                let mut buffer = [0; 4096];
                let _ = socket.read(&mut buffer).await;
                let body = r#"{"environmentId":"other","label":"test","orchestrationProtocolVersion":2,"capabilities":{}}"#;
                let reply = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    (address, hits)
}

fn start(address: &str) -> Environment {
    let net = Net::new(Handle::current());
    let store = Arc::new(MemoryStore::default());
    net.connect("mine", vec![Route::new(address, "cred").unwrap()], None, store)
}

#[tokio::test(start_paused = true)]
async fn a_window_in_use_caps_retries_at_30_seconds_without_tight_loops() {
    let (address, hits) = refusing().await;
    let environment = start(&address);
    environment.set_in_use(true);
    sleep(Duration::from_secs(400)).await;
    let hits = hits.lock().unwrap().clone();
    assert!(hits.len() >= 8, "{} attempts", hits.len());
    let gaps: Vec<_> = hits.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert!(gaps.iter().all(|gap| *gap >= Duration::from_secs(1) && *gap <= Duration::from_secs(30)), "{gaps:?}");
    assert!(gaps.iter().any(|gap| *gap >= Duration::from_secs(15)), "{gaps:?}");
    environment.set_in_use(false);
}

#[tokio::test(start_paused = true)]
async fn without_a_window_in_use_retries_still_reach_300_seconds() {
    let (address, hits) = refusing().await;
    let environment = start(&address);
    sleep(Duration::from_secs(1600)).await;
    let hits = hits.lock().unwrap().clone();
    let gaps: Vec<_> = hits.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert!(gaps.iter().all(|gap| *gap >= Duration::from_secs(1) && *gap <= Duration::from_secs(300)), "{gaps:?}");
    assert!(gaps.iter().any(|gap| *gap >= Duration::from_secs(150)), "{gaps:?}");
    environment.set_in_use(true);
}

#[tokio::test(start_paused = true)]
async fn becoming_in_use_shortens_a_running_long_wait() {
    let (address, hits) = refusing().await;
    let environment = start(&address);
    let mut state = environment.state();
    let _ = state.wait_for(|state| matches!(state, State::Retrying { attempt, .. } if *attempt == 7)).await.unwrap();
    let last = *hits.lock().unwrap().last().unwrap();
    sleep(Duration::from_secs(5)).await;
    environment.set_in_use(true);
    let _ = timeout(Duration::from_secs(31), state.wait_for(|state| matches!(state, State::Retrying { attempt, .. } if *attempt == 8))).await.unwrap();
    let hits = hits.lock().unwrap().clone();
    let gap = hits[7] - last;
    assert!(gap >= Duration::from_secs(15) && gap <= Duration::from_secs(30), "{gap:?}");
}

#[tokio::test(start_paused = true)]
async fn blocked_failures_ignore_in_use_and_wait_for_a_wakeup() {
    let (address, hits) = refusing_descriptor().await;
    let environment = start(&address);
    let mut state = environment.state();
    let _ = state.wait_for(|state| matches!(state, State::Blocked(Failure::WrongEnvironment { .. }))).await.unwrap();
    assert_eq!(hits.lock().unwrap().len(), 1);
    environment.set_in_use(true);
    environment.set_in_use(false);
    sleep(Duration::from_secs(600)).await;
    assert_eq!(hits.lock().unwrap().len(), 1);
    environment.wake(Wake::Retry);
    let _ = timeout(Duration::from_secs(5), async {
        while hits.lock().unwrap().len() < 2 {
            sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    environment.set_in_use(true);
}

async fn working() -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let descriptors = Arc::new(AtomicUsize::new(0));
    let sockets = Arc::new(AtomicUsize::new(0));
    let (seen_descriptors, seen_sockets) = (descriptors.clone(), sockets.clone());
    tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let (descriptors, sockets) = (seen_descriptors.clone(), seen_sockets.clone());
            tokio::spawn(async move { serve(socket, descriptors, sockets).await });
        }
    });
    (address, descriptors, sockets)
}

async fn serve(mut socket: TcpStream, descriptors: Arc<AtomicUsize>, sockets: Arc<AtomicUsize>) {
    let mut peek = [0; 2048];
    let head = loop {
        let seen = socket.peek(&mut peek).await.unwrap_or(0);
        if seen == 0 {
            return;
        }
        let text = String::from_utf8_lossy(&peek[..seen]).into_owned();
        if text.contains("\r\n\r\n") {
            break text;
        }
        sleep(Duration::from_millis(1)).await;
    };
    if head.starts_with("GET /ws") {
        sockets.fetch_add(1, Ordering::SeqCst);
        let Ok(mut socket) = tokio_tungstenite::accept_async(socket).await else { return };
        while let Some(Ok(message)) = socket.next().await {
            let Message::Text(text) = message else { continue };
            let Ok(value) = serde_json::from_str::<Value>(&text) else { continue };
            if value["_tag"] != "Request" {
                continue;
            }
            let reply = match value["tag"].as_str() {
                Some("subscribeServerConfig") => json!({"_tag":"Chunk","requestId":value["id"],"values":[{"config":{"environment":{"environmentId":"mine"}}}]}),
                Some("serverProbe") => json!({"_tag":"Exit","requestId":value["id"],"exit":{"_tag":"Success","value":null}}),
                Some(Refused::TAG) => json!({"_tag":"Exit","requestId":value["id"],"exit":{"_tag":"Failure","cause":[{"_tag":"Fail","error":"locked"}]}}),
                _ => continue,
            };
            if socket.send(Message::text(reply.to_string())).await.is_err() {
                return;
            }
        }
        return;
    }
    let mut request = Vec::new();
    let mut buffer = [0; 4096];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = socket.read(&mut buffer).await.unwrap_or(0);
        if read == 0 {
            break;
        }
        request.extend_from_slice(&buffer[..read]);
    }
    let text = String::from_utf8_lossy(&request);
    let path = text.split_whitespace().nth(1).unwrap_or_default();
    let body = if path.starts_with("/.well-known/rs3/environment") {
        descriptors.fetch_add(1, Ordering::SeqCst);
        r#"{"environmentId":"mine","label":"test","orchestrationProtocolVersion":2,"capabilities":{}}"#
    } else if path.starts_with("/api/auth/websocket-ticket/rpc") {
        r#"{"ticket":"ticket"}"#
    } else {
        ""
    };
    let status = if body.is_empty() { "404 Not Found" } else { "200 OK" };
    let reply = format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
    let _ = socket.write_all(reply.as_bytes()).await;
}

#[tokio::test(start_paused = true)]
async fn activity_changes_do_not_open_a_second_connection() {
    let (address, descriptors, sockets) = working().await;
    let net = Net::new(Handle::current());
    let store = Arc::new(MemoryStore::default());
    store.save("cred", &Credential { token: "secret".into(), paired_at: address.clone(), key: None, expires_at_ms: 0 }).unwrap();
    let environment = net.connect("mine", vec![Route::new(&address, "cred").unwrap()], None, store);
    let mut state = environment.state();
    let _ = timeout(Duration::from_secs(10), state.wait_for(|state| matches!(state, State::Ready { .. }))).await.unwrap();
    assert_eq!((descriptors.load(Ordering::SeqCst), sockets.load(Ordering::SeqCst)), (1, 1));
    environment.set_in_use(true);
    environment.set_in_use(false);
    environment.set_in_use(true);
    sleep(Duration::from_secs(1)).await;
    assert_eq!((descriptors.load(Ordering::SeqCst), sockets.load(Ordering::SeqCst)), (1, 1));
    assert!(matches!(*environment.state().borrow(), State::Ready { .. }));
}

struct Refused;
impl Rpc for Refused {
    const TAG: &'static str = "refused";
    const STREAM: bool = true;
    type Input = Value;
    type Output = Value;
    type Error = Value;
}

/// The UI thread polls subscriptions, and a panic there ends the app.
#[test]
fn a_refused_subscription_retries_outside_the_runtime() {
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
    let environment = runtime.block_on(async {
        let (address, ..) = working().await;
        let store = Arc::new(MemoryStore::default());
        store.save("cred", &Credential { token: "secret".into(), paired_at: address.clone(), key: None, expires_at_ms: 0 }).unwrap();
        Net::new(Handle::current()).connect("mine", vec![Route::new(&address, "cred").unwrap()], None, store)
    });
    let mut updates = environment.subscribe::<Refused>(|| json!({}));
    for _ in 0..2 {
        let update = futures::executor::block_on(updates.next());
        assert!(matches!(update, Some(Err(CallError::Failed(error))) if error == "locked"));
    }
}
