//! Runs one server for the app: starts it, waits for it, signs in, starts it again when it ends, and
//! stops it with the app. Follows `DesktopBackendManager.ts`; the server proves over HTTP that it is
//! this launch, which is how the original treats its servers in WSL.
use std::{
    fs,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::watch,
    time::{Instant, sleep, sleep_until},
};

use super::{Bundle, Progress, claim, migration, orphan, owner, process, random_hex, sign, wsl::Wsl};
use crate::net::Net;

const FIRST_PORT: u16 = 4773;
const RESTART_BASE: Duration = Duration::from_millis(500);
const RESTART_LIMIT: Duration = Duration::from_secs(10);
/// Past a blip, early enough to help.
const TELL_AFTER: u32 = 3;
/// A large database can take over a minute.
const READY_LIMIT: Duration = Duration::from_secs(180);
const PROBE_EVERY: Duration = Duration::from_millis(100);
const PROBE_LIMIT: Duration = Duration::from_secs(1);
/// Lets the server stop the sessions of its agents.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// An app that is closing holds the data folder this long.
const OWNER_GRACE: Duration = Duration::from_secs(10);
const TAIL: usize = 4000;
const LOG_LIMIT: u64 = 10 * 1024 * 1024;
const TOKEN_WINDOW_MS: u64 = 12 * 60 * 60 * 1000;

const CODE_DATABASE: i32 = 76;
const CODE_POLICY: i32 = 77;
const CODE_OWNED: i32 = 78;

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Off,
    Starting,
    Upgrading(Progress),
    Ready { address: String },
    /// It does not start. The app keeps trying unless `is_final`.
    Failing(Trouble),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Trouble {
    pub kind: Kind,
    pub reason: String,
    /// The end of what the server said.
    pub output: String,
    pub is_final: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Generic,
    /// An organization's policy forbids it.
    Policy,
    /// Another version of rs3 has written the database.
    Database,
    /// Another server uses the data folder.
    Owned,
}

pub enum Place {
    Here { bundle: Bundle, network_access: bool },
    Wsl(Wsl),
}

/// How to start a server once.
pub(super) struct Launch {
    pub command: Command,
    /// The fields of the bootstrap message that depend on the place.
    pub bootstrap: Value,
    /// Where this machine reaches it.
    pub host: String,
}

pub(super) struct Blocked {
    pub reason: String,
    /// Trying again cannot help.
    pub is_final: bool,
}

/// Dropping it stops the server without waiting; see [`Server::stop`].
pub struct Server {
    wanted: watch::Sender<Wanted>,
    status: watch::Receiver<Status>,
    secret: String,
    log: PathBuf,
}

#[derive(Clone, Copy, Default)]
struct Wanted {
    runs: bool,
    /// Grows with every request to start over.
    launch: u64,
}

impl Server {
    pub fn new(net: &Net, place: Place, log: PathBuf) -> Self {
        let (wanted, requests) = watch::channel(Wanted::default());
        let (status, seen) = watch::channel(Status::Off);
        let secret = random_hex(32);
        let keeper = Keeper { net: net.clone(), place, requests, status, secret: secret.clone(), log: log.clone(), port: None, tail: Arc::new(Mutex::new(process::Tail::new(TAIL))) };
        net.runtime().spawn(keeper.run());
        Self { wanted, status: seen, secret, log }
    }

    pub fn status(&self) -> watch::Receiver<Status> {
        self.status.clone()
    }

    pub fn log(&self) -> &PathBuf {
        &self.log
    }

    /// Starts it, or starts over at once if it is failing or running.
    pub fn start(&self) {
        self.wanted.send_modify(|wanted| *wanted = Wanted { runs: true, launch: wanted.launch + 1 });
    }

    /// Returns once the server has ended.
    pub async fn stop(&self) {
        self.wanted.send_modify(|wanted| wanted.runs = false);
        let _ = self.status.clone().wait_for(|status| *status == Status::Off).await;
    }

    /// A pairing link for the running server. It only works from this app, for a few hours.
    pub fn pairing_link(&self) -> Option<String> {
        let Status::Ready { address } = &*self.status.borrow() else { return None };
        Some(format!("{address}/pair#token={}", token(&self.secret, now_ms())))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.wanted.send_modify(|wanted| wanted.runs = false);
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

/// The server derives the same one, see `desktopBootstrapToken.ts`.
fn token(secret: &str, at: u64) -> String {
    sign(secret, &format!("rs3-desktop-bootstrap:{}", at / TOKEN_WINDOW_MS))
}

/// The first port that is free on every address, so that network access can be turned on later.
fn free_port(first: u16) -> Option<u16> {
    let is_free = |port: u16| {
        let free = |address: SocketAddr| match claim(address) {
            Ok(()) => true,
            // A machine without IPv6 has nothing in the way there.
            Err(error) => error.kind() != std::io::ErrorKind::AddrInUse && address.is_ipv6(),
        };
        free((Ipv4Addr::LOCALHOST, port).into()) && free((Ipv4Addr::UNSPECIFIED, port).into()) && free((Ipv6Addr::UNSPECIFIED, port).into())
    };
    (first..=u16::MAX).find(|&port| is_free(port))
}

struct Keeper {
    net: Net,
    place: Place,
    requests: watch::Receiver<Wanted>,
    status: watch::Sender<Status>,
    secret: String,
    log: PathBuf,
    /// Kept across launches, so saved addresses and other devices keep working.
    port: Option<u16>,
    tail: Arc<Mutex<process::Tail>>,
}

enum End {
    /// Nobody wants it any more, or somebody wants a new one.
    Asked,
    /// `None` after a signal, or if it never started.
    Code(Option<i32>, String),
    Blocked(Blocked),
}

impl Keeper {
    async fn run(mut self) {
        let mut failures = 0;
        let mut owned_since = None;
        let mut _reclaimed = None;
        while self.requests.wait_for(|wanted| wanted.runs).await.is_ok() {
            let launch = self.requests.borrow_and_update().launch;
            if !matches!(&*self.status.borrow(), Status::Failing(_)) {
                self.status.send_replace(Status::Starting);
            }
            let (end, was_ready) = self.launch(launch).await;
            if was_ready {
                (failures, owned_since) = (0, None);
            }
            let trouble = match end {
                End::Asked => {
                    (failures, owned_since) = (0, None);
                    self.status.send_replace(if self.requests.borrow().runs { Status::Starting } else { Status::Off });
                    continue;
                }
                End::Blocked(blocked) => {
                    failures += 1;
                    self.trouble(Kind::Generic, blocked.reason, blocked.is_final || failures > 12)
                }
                End::Code(Some(CODE_DATABASE), _) => self.trouble(
                    Kind::Database,
                    "This version of rs3 does not support the database’s migration history. Use the build that last wrote to the database or install a compatible update.".into(),
                    true,
                ),
                End::Code(Some(CODE_OWNED), _) => {
                    let since = *owned_since.get_or_insert_with(Instant::now);
                    let home = match &self.place {
                        Place::Here { bundle, .. } => Some(bundle.clone()),
                        Place::Wsl(_) => None,
                    };
                    if _reclaimed.is_none() && let Some(bundle) = &home && let Ok(version) = bundle.version().await {
                        _reclaimed = owner::reclaim(&bundle.home, &version).await;
                    }
                    if since.elapsed() < OWNER_GRACE {
                        sleep(RESTART_BASE).await;
                        continue;
                    }
                    let reason = match &home {
                        Some(bundle) => owner::explain(owner::owner(&bundle.home).as_ref(), &bundle.home),
                        None => "Another rs3 server is using this distro's rs3 home, or an older background service is set up for it. Stop that server or pair with it. To reinstall the background service, use the rs3 CLI already installed in the distro and pass `--base-dir` with the service's rs3 home to each command.".into(),
                    };
                    self.trouble(Kind::Owned, reason, true)
                }
                End::Code(Some(CODE_POLICY), _) => {
                    failures += 1;
                    // A choice made before the policy must not keep the server from starting.
                    if let Place::Here { network_access: network_access @ true, .. } = &mut self.place {
                        *network_access = false;
                        continue;
                    }
                    self.trouble(Kind::Policy, "Your organization's managed policy stopped rs3 from starting. Send the details below to your IT administrator.".into(), false)
                }
                End::Code(_, how) => {
                    failures += 1;
                    self.trouble(Kind::Generic, format!("The server could not start ({how})."), false)
                }
            };
            _reclaimed = None;
            let is_final = trouble.is_final;
            if is_final || trouble.kind == Kind::Policy || failures >= TELL_AFTER {
                self.tell(trouble);
            } else {
                self.status.send_if_modified(|status| {
                    let was_ready = matches!(status, Status::Ready { .. });
                    if was_ready {
                        *status = Status::Starting;
                    }
                    was_ready
                });
            }
            let changed = self.requests.wait_for(move |wanted| !wanted.runs || wanted.launch != launch);
            if is_final {
                if changed.await.is_err() {
                    return;
                }
            } else {
                let delay = (RESTART_BASE * (1 << failures.min(5))).min(RESTART_LIMIT);
                let _ = tokio::time::timeout(delay, changed).await;
            }
            if !self.requests.borrow().runs {
                self.status.send_replace(Status::Off);
            }
        }
    }

    fn trouble(&self, kind: Kind, reason: String, is_final: bool) -> Trouble {
        Trouble { kind, reason, output: self.tail.lock().unwrap().text(), is_final }
    }

    /// The first crash explains the most, unless a later try is refused for a clear reason.
    fn tell(&self, trouble: Trouble) {
        self.status.send_if_modified(|status| {
            if matches!(status, Status::Failing(known) if known.kind == trouble.kind && known.is_final == trouble.is_final) {
                return false;
            }
            *status = Status::Failing(trouble);
            true
        });
    }

    /// Runs the server once. Also tells whether it became ready.
    async fn launch(&mut self, launch: u64) -> (End, bool) {
        let mut requests = self.requests.clone();
        let asked = async move { drop(requests.wait_for(|wanted| !wanted.runs || wanted.launch != launch).await) };
        tokio::pin!(asked);
        let failed = |reason: String| (End::Blocked(Blocked { reason, is_final: false }), false);

        let first = std::env::var("RS3_NATIVE_PORT").ok().and_then(|port| port.parse().ok()).unwrap_or(FIRST_PORT);
        let Some(port) = self.port.filter(|&port| free_port(port) == Some(port)).or_else(|| free_port(first)) else {
            return failed("No port is free for the server.".into());
        };
        self.port = Some(port);
        *self.tail.lock().unwrap() = process::Tail::new(TAIL);
        let prepared = async {
            match &self.place {
                Place::Here { bundle, network_access } => here(bundle, *network_access).await,
                Place::Wsl(wsl) => wsl.launch().await,
            }
        };
        let Launch { mut command, mut bootstrap, host } = tokio::select! {
            () = &mut asked => return (End::Asked, false),
            prepared = prepared => match prepared {
                Ok(launch) => launch,
                Err(blocked) => return (End::Blocked(blocked), false),
            },
        };
        let proof_secret = random_hex(32);
        for (name, value) in [
            ("mode", json!("desktop")),
            ("noBrowser", json!(true)),
            ("port", json!(port)),
            ("desktopBootstrapToken", json!(token(&self.secret, now_ms()))),
            ("desktopBootstrapSecret", json!(self.secret)),
            ("desktopReadinessSecret", json!(proof_secret)),
        ] {
            bootstrap[name] = value;
        }
        // The caller's own server may have left these behind.
        for name in ["RS3_PORT", "RS3_MODE", "RS3_NO_BROWSER", "RS3_HOST", "RS3_DESKTOP_WS_URL", "RS3_DESKTOP_LAN_HOST", "RS3_DESKTOP_HTTPS_ENDPOINTS", "RS3_NATIVE_PORT"] {
            command.env_remove(name);
        }
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => return failed(format!("The server could not be started: {error}")),
        };
        #[cfg(windows)]
        let _job = process::Job::holding(&child);
        let _noted = match (&self.place, child.id()) {
            (Place::Here { bundle, .. }, Some(pid)) => orphan::note(&bundle.notes, pid),
            _ => None,
        };
        let mut stdin = child.stdin.take().expect("piped");
        let message = format!("{bootstrap}\n");
        tokio::spawn(async move {
            let _ = stdin.write_all(message.as_bytes()).await;
        });
        let log = open_log(&self.log);
        let mut readers = Vec::new();
        let (heard, mut hears) = watch::channel(());
        for mut stream in [Box::new(child.stdout.take().expect("piped")) as Box<dyn tokio::io::AsyncRead + Send + Unpin>, Box::new(child.stderr.take().expect("piped"))] {
            let (tail, log, heard) = (self.tail.clone(), log.clone(), heard.clone());
            readers.push(tokio::spawn(async move {
                let mut buffer = vec![0; 16 * 1024];
                while let Ok(read @ 1..) = stream.read(&mut buffer).await {
                    tail.lock().unwrap().push(&buffer[..read]);
                    if let Some(log) = &log {
                        log.lock().unwrap().write(&buffer[..read]);
                    }
                    heard.send_replace(());
                }
            }));
        }
        drop(heard);

        let address = format!("http://{host}:{port}");
        let ready = is_ready(&self.net, &address, &proof_secret);
        tokio::pin!(ready);
        let mut progress = None;
        let mut deadline = Instant::now() + READY_LIMIT;
        let mut was_ready = false;
        let end = loop {
            tokio::select! {
                biased;
                () = &mut asked => {
                    process::end(&mut child, STOP_GRACE).await;
                    break End::Asked;
                }
                status = child.wait() => break match status {
                    Ok(status) => End::Code(status.code(), describe(&status)),
                    Err(error) => End::Code(None, error.to_string()),
                },
                () = &mut ready, if !was_ready => {
                    was_ready = true;
                    self.status.send_replace(Status::Ready { address: address.clone() });
                }
                Ok(()) = hears.changed(), if !was_ready => {
                    progress = migration::progress(&self.tail.lock().unwrap().text(), progress);
                    self.status.send_if_modified(|status| {
                        let next = progress.map_or(Status::Starting, Status::Upgrading);
                        let changed = !matches!(status, Status::Failing(_)) && *status != next;
                        if changed {
                            *status = next;
                        }
                        changed
                    });
                }
                () = sleep_until(deadline), if !was_ready => {
                    deadline = Instant::now() + READY_LIMIT;
                    if progress.is_none() && !migration::is_running(&self.tail.lock().unwrap().text()) {
                        self.tell(self.trouble(Kind::Generic, "The server started but did not become ready in time.".into(), false));
                    }
                }
            }
        };
        // The last words explain a crash. A process the server left behind may hold the pipe open.
        let _ = tokio::time::timeout(Duration::from_secs(1), futures::future::join_all(&mut readers)).await;
        readers.iter().for_each(|reader| reader.abort());
        (end, was_ready)
    }
}

async fn here(bundle: &Bundle, network_access: bool) -> Result<Launch, Blocked> {
    let blocked = |reason: String, is_final| Blocked { reason, is_final };
    let server = bundle.server.as_ref().ok_or_else(|| blocked("This build of rs3 comes without a server.".into(), true))?;
    bundle.prepare().map_err(|error| blocked(format!("The data folder {} cannot be created: {error}", bundle.home.display()), false))?;
    orphan::clear(&bundle.notes).await;
    let mut command = process::command(server);
    command.args(["--bootstrap-fd", "0"]).env("RS3_HOME", &bundle.home).env("RS3_CLI_PATH", server);
    if let Some(home) = dirs::home_dir() {
        command.current_dir(home);
    }
    let bind = if network_access { "0.0.0.0" } else { "127.0.0.1" };
    Ok(Launch { command, bootstrap: json!({ "rs3Home": bundle.home, "host": bind }), host: "127.0.0.1".into() })
}

fn describe(status: &std::process::ExitStatus) -> String {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(status) {
        return format!("killed by signal {signal}");
    }
    format!("code={}", status.code().unwrap_or(-1))
}

/// Completes once the server at `address` shows that it holds this launch's secret.
async fn is_ready(net: &Net, address: &str, secret: &str) {
    loop {
        let challenge = random_hex(16);
        let answer = net.get_text(&format!("{address}/.well-known/rs3/desktop-readiness?challenge={challenge}"), PROBE_LIMIT).await;
        if matches!(answer, Ok((200, body)) if body.trim() == sign(secret, &format!("rs3-desktop-readiness:{challenge}"))) {
            return;
        }
        sleep(PROBE_EVERY).await;
    }
}

struct Log {
    file: fs::File,
    left: u64,
}

impl Log {
    fn write(&mut self, bytes: &[u8]) {
        use std::io::Write;
        if self.left > 0 {
            self.left = self.left.saturating_sub(bytes.len() as u64);
            let _ = self.file.write_all(bytes);
        }
    }
}

/// Starts a new log and keeps the one before it.
fn open_log(path: &PathBuf) -> Option<Arc<Mutex<Log>>> {
    let _ = fs::create_dir_all(path.parent()?);
    let _ = fs::rename(path, path.with_extension("previous.log"));
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    Some(Arc::new(Mutex::new(Log { file: options.open(path).ok()?, left: LOG_LIMIT })))
}
