//! Keeps every environment behind [`Via`] reachable for as long as the app runs, and tells the app
//! where each one is. One task looks after each.
use std::{
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio::{sync::{Notify, mpsc, watch}, task::JoinHandle, time::{sleep, timeout}};

use super::{
    Bundle, Server, Status, Trouble,
    bundle::Archive,
    exposure,
    forward::Forwards,
    random_hex,
    server::{Kind, Place},
    ssh::{Question, Runtime, SshError, SshTarget, Tunnels},
    wsl::{self, Wsl},
};
use crate::{net::{CredentialStore, Failure, Net}, store::{HostSettings, SavedEnvironment, Store, Via}};

const RETRY_BASE: Duration = Duration::from_secs(5);
const RETRY_LIMIT: Duration = Duration::from_secs(60);
/// The user is waiting for the window to close.
const SHUTDOWN_LIMIT: Duration = Duration::from_secs(10);
/// Where other machines download the server that this app cannot send them. There is no public default.
const RELEASES_VARIABLE: &str = "RS3_RELEASE_BASE_URL";
const OTHER_ENVIRONMENT: &str = "This SSH host now reaches a different environment. To use that one, remove this connection and add the host again.";

/// What the app has to know.
#[derive(Debug)]
pub enum News {
    /// It can be reached now, with the routes given.
    Reached(Box<SavedEnvironment>),
    /// It cannot be reached yet, or not any more. `environment` is unknown until its first start.
    Waiting { via: Via, environment: Option<String>, status: Status },
    /// This app no longer looks after it.
    Left { environment: String },
    Ask(Question),
}

pub struct Desk {
    inner: Arc<Inner>,
    kept: Mutex<Vec<Kept>>,
    pub forwards: Forwards,
}

struct Inner {
    net: Net,
    store: Arc<Store>,
    /// How the servers' lists of paired devices name this one.
    device: String,
    bundle: Bundle,
    tunnels: Tunnels,
    news: mpsc::UnboundedSender<News>,
}

struct Kept {
    via: Via,
    server: Option<Arc<Server>>,
    poke: Arc<Poke>,
    task: JoinHandle<()>,
}

#[derive(Default)]
struct Poke {
    notify: Notify,
    /// The stored sign-in was refused.
    pairs_again: std::sync::atomic::AtomicBool,
}

impl Drop for Kept {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Desk {
    /// May block on the disk. `start` begins the work.
    pub fn new(net: Net, store: Arc<Store>, device: String, news: mpsc::UnboundedSender<News>) -> io::Result<Self> {
        let settings = store.host.update(|settings| {
            if settings.launcher_id.is_empty() {
                settings.launcher_id = random_hex(16);
            }
        })?;
        let (ask, mut questions) = mpsc::unbounded_channel();
        let passed_on = news.clone();
        net.runtime().spawn(async move {
            while let Some(question) = questions.recv().await {
                let _ = passed_on.send(News::Ask(question));
            }
        });
        let tunnels = Tunnels::new(net.clone(), settings.launcher_id, ask);
        let inner = Inner { bundle: Bundle::find(&store.directory), tunnels, store, device, news, net: net.clone() };
        Ok(Self { inner: Arc::new(inner), kept: Mutex::default(), forwards: Forwards::new(net) })
    }

    pub fn has_server(&self) -> bool {
        self.inner.bundle.server.is_some()
    }

    pub fn bundle(&self) -> &Bundle {
        &self.inner.bundle
    }

    pub fn settings(&self) -> HostSettings {
        self.inner.store.host.load().unwrap_or_default()
    }

    /// Looks after the servers the settings ask for, and after the saved SSH environments.
    pub fn start(&self) -> io::Result<()> {
        self.reconcile();
        for saved in self.inner.store.connections.list()?.environments {
            if !saved.is_off && let Some(Via::Ssh(target)) = saved.via {
                self.keep_ssh(target);
            }
        }
        Ok(())
    }

    /// Changes the settings, and starts and stops servers to match.
    pub fn change(&self, change: impl FnOnce(&mut HostSettings)) -> io::Result<()> {
        let before = self.settings();
        let now = self.inner.store.host.update(change)?;
        if now.network_access != before.network_access || now.wsl.distro != before.wsl.distro {
            // The server reads both only when it starts.
            self.kept.lock().unwrap().retain(|kept| match kept.via {
                Via::Local => now.network_access == before.network_access,
                Via::Wsl { .. } => now.wsl.distro == before.wsl.distro,
                Via::Ssh(_) => true,
            });
        }
        self.reconcile();
        Ok(())
    }

    fn reconcile(&self) {
        let settings = self.settings();
        let uses_wsl = settings.wsl.enabled && wsl::is_available();
        let local = (settings.local_environment && self.has_server() && !(uses_wsl && settings.wsl.only)).then_some(Via::Local);
        let inside = uses_wsl.then(|| Via::Wsl { distro: settings.wsl.distro.clone() });
        let mut kept = self.kept.lock().unwrap();
        let gone: Vec<_> = kept.extract_if(.., |kept| !matches!(kept.via, Via::Ssh(_)) && Some(&kept.via) != local.as_ref() && Some(&kept.via) != inside.as_ref()).map(|kept| kept.via.clone()).collect();
        for via in gone {
            if let Some(known) = self.inner.known(&via) {
                let _ = self.inner.news.send(News::Left { environment: known.id });
            }
        }
        for via in [local, inside].into_iter().flatten() {
            if kept.iter().any(|kept| kept.via == via) || self.inner.known(&via).is_some_and(|known| known.is_off) {
                continue;
            }
            let (place, log) = match &via {
                Via::Wsl { distro } => (Place::Wsl(Wsl::new(distro.clone(), self.inner.bundle.linux_archive())), "server-wsl.log"),
                _ => (Place::Here { bundle: self.inner.bundle.clone(), network_access: settings.network_access }, "server.log"),
            };
            let server = Arc::new(Server::new(&self.inner.net, place, self.inner.bundle.notes.join(log)));
            server.start();
            let poke = Arc::<Poke>::default();
            let task = self.inner.net.runtime().spawn(self.inner.clone().keep_server(via.clone(), server.clone(), poke.clone()));
            kept.push(Kept { via, server: Some(server), poke, task });
        }
    }

    pub fn keep_ssh(&self, target: SshTarget) {
        self.drop_replaced();
        let via = Via::Ssh(target.clone());
        let mut kept = self.kept.lock().unwrap();
        if kept.iter().any(|kept| kept.via == via) || self.inner.known(&via).is_none_or(|saved| saved.is_off) {
            return;
        }
        let poke = Arc::<Poke>::default();
        let task = self.inner.net.runtime().spawn(self.inner.clone().keep_ssh(target, poke.clone()));
        kept.push(Kept { via, server: None, poke, task });
    }

    /// Tries to reach an environment now. `pairs_again` if it refused the stored sign-in.
    pub fn retry(&self, via: &Via, pairs_again: bool) {
        if let Via::Ssh(target) = via {
            self.keep_ssh(target.clone());
        }
        self.poke(via, pairs_again);
    }

    /// A reconnect on another route must not start a tunnel the user disconnected.
    pub fn poke(&self, via: &Via, pairs_again: bool) {
        for kept in self.kept.lock().unwrap().iter().filter(|kept| kept.via == *via) {
            kept.poke.pairs_again.store(pairs_again, std::sync::atomic::Ordering::Relaxed);
            kept.poke.notify.notify_one();
            if let Some(server) = &kept.server
                && matches!(*server.status().borrow(), Status::Failing(_))
            {
                server.start();
            }
        }
    }

    /// The machine woke up.
    pub fn resumed(&self) {
        self.inner.tunnels.suspect();
        self.kept.lock().unwrap().iter().filter(|kept| matches!(kept.via, Via::Ssh(_))).for_each(|kept| kept.poke.notify.notify_one());
    }

    /// Installs and starts the server on another machine as needed, and pairs with it.
    pub fn add_ssh(&self, target: SshTarget) -> impl Future<Output = Result<SavedEnvironment, String>> + Send + use<> {
        let inner = self.inner.clone();
        async move {
            let reached = inner.reach(&target).await.map_err(|error| error.to_string())?;
            let paired = inner.pair_ssh(&target, &reached.address, None).await;
            if paired.is_err() {
                // Another alias may use it already, but nothing is saved for this one.
                inner.tunnels.close(&target).await;
            }
            paired
        }
    }

    /// Forgets connections that another one to the same environment has replaced.
    fn drop_replaced(&self) {
        let Ok(known) = self.inner.store.connections.list() else { return };
        let is_saved = |via: &Via| known.environments.iter().any(|known| known.via.as_ref() == Some(via));
        let gone: Vec<Kept> = self.kept.lock().unwrap().extract_if(.., |kept| matches!(kept.via, Via::Ssh(_)) && !is_saved(&kept.via)).collect();
        for kept in gone {
            let (inner, via) = (self.inner.clone(), kept.via.clone());
            self.inner.net.runtime().spawn(async move {
                if let Via::Ssh(target) = &via {
                    inner.tunnels.close(target).await;
                }
            });
        }
    }

    /// Switching off closes the tunnel without asking the remote host to stop.
    pub fn switch(&self, environment: &str, via: &Via, on: bool) {
        if !on { self.forwards.stop_all(environment); }
        match via {
            Via::Ssh(target) if on => self.keep_ssh(target.clone()),
            Via::Ssh(target) => {
                self.kept.lock().unwrap().retain(|kept| kept.via != *via);
                let (inner, target) = (self.inner.clone(), target.clone());
                self.inner.net.runtime().spawn(async move { inner.tunnels.close(&target).await; });
            }
            _ if on => self.reconcile(),
            _ => self.kept.lock().unwrap().retain(|kept| kept.via != *via),
        }
    }

    /// Closes the connection. The server stops too, if this app started it.
    pub fn disconnect(&self, environment: String, target: SshTarget) -> impl Future<Output = Result<(), String>> + Send + use<> {
        let via = Via::Ssh(target.clone());
        self.kept.lock().unwrap().retain(|kept| kept.via != via);
        self.forwards.stop_all(&environment);
        let inner = self.inner.clone();
        async move {
            let _ = inner.news.send(News::Waiting { via, environment: Some(environment), status: Status::Off });
            inner.tunnels.disconnect(&target).await.map_err(|error| error.to_string())
        }
    }

    /// The local server's log, for reports.
    pub fn log(&self) -> PathBuf {
        self.inner.bundle.notes.join("server.log")
    }

    /// The address other devices can use, if network access is on.
    pub fn network_address(&self) -> Option<String> {
        let kept = self.kept.lock().unwrap();
        let server = kept.iter().find(|kept| kept.via == Via::Local)?.server.clone()?;
        let status = server.status();
        let Status::Ready { address } = &*status.borrow() else { return None };
        let port = address.rsplit(':').next()?;
        self.settings().network_access.then(exposure::network_host)?.map(|host| format!("http://{host}:{port}"))
    }

    /// Stops the servers and tunnels this app started.
    pub fn shutdown(&self) -> impl Future<Output = ()> + Send + use<> {
        let kept = std::mem::take(&mut *self.kept.lock().unwrap());
        let inner = self.inner.clone();
        async move {
            let servers: Vec<_> = kept.iter().filter_map(|kept| kept.server.clone()).collect();
            drop(kept);
            let servers = futures::future::join_all(servers.iter().map(|server| server.stop()));
            let _ = timeout(SHUTDOWN_LIMIT, futures::future::join(servers, inner.tunnels.close_all())).await;
        }
    }
}

impl Inner {
    fn known(&self, via: &Via) -> Option<SavedEnvironment> {
        let known = self.store.connections.list().ok()?.environments;
        let is_same = |other: &Via| match (via, other) {
            // Another distribution is another server, but only one of them runs.
            (Via::Wsl { .. }, Via::Wsl { .. }) => true,
            _ => via == other,
        };
        known.into_iter().find(|known| known.via.as_ref().is_some_and(is_same))
    }

    fn saved(&self, id: &str) -> Option<SavedEnvironment> {
        self.store.connections.list().ok()?.environments.into_iter().find(|known| known.id == id)
    }

    fn wait(&self, via: &Via, status: Status) {
        let environment = self.known(via).map(|known| known.id);
        let _ = self.news.send(News::Waiting { via: via.clone(), environment, status });
    }

    async fn keep_server(self: Arc<Self>, via: Via, server: Arc<Server>, poke: Arc<Poke>) {
        let mut status = server.status();
        loop {
            let now = status.borrow_and_update().clone();
            let retry_in = match now {
                Status::Ready { .. } => match self.sign_in(&via, &server).await {
                    Ok(saved) => {
                        let _ = self.news.send(News::Reached(Box::new(saved)));
                        None
                    }
                    Err(failure) => {
                        let reason = format!("The local server did not let this app in: {}", failure_text(&failure));
                        self.wait(&via, failing(reason));
                        Some(RETRY_BASE)
                    }
                },
                other => {
                    self.wait(&via, other);
                    None
                }
            };
            tokio::select! {
                changed = status.changed() => if changed.is_err() { return },
                // Only a server that runs has a sign-in to renew.
                () = poke.notify.notified() => {}
                () = sleep(retry_in.unwrap_or_default()), if retry_in.is_some() => {}
            }
        }
    }

    /// Pairs anew with every launch, so nothing depends on what the keyring kept.
    async fn sign_in(&self, via: &Via, server: &Server) -> Result<SavedEnvironment, Failure> {
        let gone = || Failure::Network("The server ended.".into());
        let before = self.known(via);
        let link = server.pairing_link().ok_or_else(gone)?;
        let paired = self.store.pair_via(&self.net, &link, &self.device, None, via.clone()).await?;
        if let Some(before) = before.filter(|before| before.id != paired.environment_id) {
            // Its data folder is another one now.
            let _ = self.store.retire(&before.id);
            let _ = self.news.send(News::Left { environment: before.id });
        }
        self.saved(&paired.environment_id).ok_or_else(gone)
    }

    async fn runtime(&self) -> Result<Runtime, SshError> {
        let version = self.bundle.version().await.map_err(SshError::Failed)?;
        let archive = match self.bundle.linux_archive() {
            Some(path) => Some(Archive::read(path).await.ok_or_else(|| SshError::Failed("The server for other computers is damaged in this rs3 build. Unpack or install it again.".into()))?),
            None => None,
        };
        Ok(Runtime { version, releases: std::env::var(RELEASES_VARIABLE).unwrap_or_default(), archive })
    }

    async fn reach(&self, target: &SshTarget) -> Result<super::ssh::Reached, SshError> {
        self.tunnels.reach(target, &self.runtime().await?).await
    }

    async fn pair_ssh(&self, target: &SshTarget, address: &str, expected: Option<&str>) -> Result<SavedEnvironment, String> {
        let id = self.net.environment_at(address).await.map_err(|failure| failure_text(&failure))?;
        if expected.is_some_and(|expected| expected != id) {
            return Err(OTHER_ENVIRONMENT.into());
        }
        if let Some(known) = self.saved(&id).filter(|known| matches!(known.via, Some(Via::Local | Via::Wsl { .. }))) {
            return Err(format!("{} already runs on this computer.", known.label));
        }
        let runtime = self.runtime().await.map_err(|error| error.to_string())?;
        let link = self.tunnels.pairing_link(target, &runtime).await.map_err(|error| error.to_string())?;
        let paired = self.store.pair_via(&self.net, &link, &self.device, Some(&id), Via::Ssh(target.clone())).await;
        let paired = paired.map_err(|failure| failure_text(&failure))?;
        self.saved(&paired.environment_id).ok_or_else(|| "The connection could not be saved.".into())
    }

    async fn keep_ssh(self: Arc<Self>, target: SshTarget, poke: Arc<Poke>) {
        let via = Via::Ssh(target.clone());
        let mut address = String::new();
        let mut failures = 0;
        loop {
            if address.is_empty() {
                self.wait(&via, Status::Starting);
            }
            match self.connect(&target, &poke, &mut address).await {
                Ok(mut gone) => {
                    failures = 0;
                    tokio::select! {
                        _ = gone.changed() => address.clear(),
                        () = poke.notify.notified() => {}
                    }
                }
                Err(error) => {
                    address.clear();
                    let needs_user = matches!(error, SshError::Auth(_) | SshError::Cancelled);
                    self.wait(&via, failing(error.to_string()));
                    // Asking again and again for a password would be a nuisance.
                    let delay = if needs_user { Duration::MAX } else { (RETRY_BASE * (1 << failures.min(4))).min(RETRY_LIMIT) };
                    failures += 1;
                    tokio::select! {
                        () = sleep(delay) => {}
                        () = poke.notify.notified() => {}
                    }
                }
            }
        }
    }

    async fn connect(&self, target: &SshTarget, poke: &Poke, address: &mut String) -> Result<watch::Receiver<()>, SshError> {
        let reached = self.reach(target).await?;
        let known = self.known(&Via::Ssh(target.clone())).ok_or_else(|| SshError::Failed("The connection is no longer saved.".into()))?;
        let mut pairs = poke.pairs_again.swap(false, std::sync::atomic::Ordering::Relaxed);
        if !pairs {
            let (store, credential) = (self.store.clone(), known.routes.first().map(|route| route.credential.clone()));
            let has_one = move || credential.is_some_and(|id| store.credentials.load(&id).is_ok_and(|credential| credential.is_some()));
            pairs = !tokio::task::spawn_blocking(has_one).await.unwrap_or_default();
        }
        let id = known.id;
        if known.routes.len() > 1 && self.net.environment_at(&reached.address).await.map_err(|failure| SshError::Failed(failure_text(&failure)))? != id {
            return Err(SshError::Failed(OTHER_ENVIRONMENT.into()));
        }
        if pairs {
            self.pair_ssh(target, &reached.address, Some(&id)).await.map_err(SshError::Failed)?;
        } else if *address == reached.address && !reached.is_new {
            return Ok(reached.gone);
        } else {
            self.store.move_route(&id, &reached.address).map_err(|error| SshError::Failed(format!("The connection could not be saved: {error}")))?;
        }
        *address = reached.address;
        if let Some(saved) = self.saved(&id) {
            let _ = self.news.send(News::Reached(Box::new(saved)));
        }
        Ok(reached.gone)
    }
}

fn failing(reason: String) -> Status {
    Status::Failing(Trouble { kind: Kind::Generic, reason, output: String::new(), is_final: false })
}

fn failure_text(failure: &Failure) -> String {
    match failure {
        Failure::Network(text) | Failure::Timeout(text) | Failure::Server(text) | Failure::Configuration(text) => text.clone(),
        Failure::Unsupported { .. } => "The server speaks another version of the protocol. Update rs3 on both sides.".into(),
        failure => format!("The server refused the pairing ({failure:?})."),
    }
}
