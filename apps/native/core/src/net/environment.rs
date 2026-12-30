//! Keeps one environment connected. This task is the only place that retries a connection.
use std::{
    collections::HashMap,
    convert::Infallible,
    pin::Pin,
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    time::{Duration, SystemTime},
};

use futures::{StreamExt, stream::FuturesUnordered};
use rs3_wire::{Empty, Rpc, methods::ServerProbe};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    runtime::Handle,
    sync::{mpsc, watch},
    time::{Instant, interval_at, sleep, sleep_until, timeout},
};
use url::Url;

use super::{
    CallError, CredentialStore, Failure, Net, Request, Route, SignIn,
    auth::{Descriptor, Keyring},
    route::{self, Reach},
    socket::Session,
};

const RETRY_BASE: Duration = Duration::from_secs(1);
const RETRY_LIMIT: Duration = Duration::from_secs(300);
const RETRY_IN_USE: Duration = Duration::from_secs(30);
const SESSION_LOSS_DELAY: Duration = Duration::from_millis(250);
const STABLE_AFTER: Duration = Duration::from_secs(30);
const HTTP_LIMIT: Duration = Duration::from_secs(10);
const SYNC_LIMIT: Duration = Duration::from_secs(75);
const ROUTE_HEAD_START: Duration = Duration::from_millis(500);
const BETTER_ROUTE_EVERY: Duration = Duration::from_secs(60);
const BETTER_ROUTE_PAUSE_LIMIT: Duration = Duration::from_secs(1800);
const QUICK_PROBE: Duration = Duration::from_secs(3);
const PROBE: Duration = Duration::from_secs(15);
const SILENT_CHECK_AFTER: Duration = Duration::from_millis(500);
/// One lost packet can stall a live socket this long on a distant route.
const REMOTE_SILENCE: Duration = Duration::from_millis(2500);
const RESUME_REPLACEMENT_AFTER: Duration = Duration::from_millis(150);
const RENEWAL_RETRY: Duration = Duration::from_secs(10);
const RESUBSCRIBE_LIMIT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// `failure` is why the previous attempt failed.
    Connecting { attempt: u32, failure: Option<Failure> },
    Ready { address: String },
    Retrying { at: SystemTime, attempt: u32, failure: Failure },
    /// Waits for a [`Wake`] or new routes.
    Blocked(Failure),
    /// This device reports no network.
    Offline,
}

/// What may have changed since the last attempt.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wake {
    /// The user asked for a connection now.
    Retry,
    /// The app came to the front.
    Foreground,
    /// The machine woke from sleep, so an open socket may be dead without a close event.
    Resumed,
    NetworkChanged,
    /// A stored credential was replaced.
    CredentialsChanged,
}

enum Signal {
    Wake(Wake),
    /// Whether a window of the app is active, which caps retries. Not a wakeup.
    InUse(bool),
    Offline(bool),
    Routes(Vec<Route>),
}

/// A handle to one environment's connection. The connection closes when the last clone is dropped.
#[derive(Clone)]
pub struct Environment {
    runtime: Handle,
    signals: mpsc::UnboundedSender<Signal>,
    suspended: Arc<AtomicBool>,
    state: watch::Receiver<State>,
    sessions: watch::Receiver<Option<Arc<Session>>>,
}

impl Net {
    /// Starts connecting. `routes` are in order of preference; `last_route` is the address that
    /// worked last time and is tried first.
    pub fn connect(
        &self,
        environment_id: &str,
        routes: Vec<Route>,
        last_route: Option<&str>,
        store: Arc<dyn CredentialStore>,
    ) -> Environment {
        let suspended = Arc::new(AtomicBool::new(routes.is_empty()));
        let (signals, incoming) = mpsc::unbounded_channel();
        let (state, state_view) = watch::channel(State::Connecting { attempt: 1, failure: None });
        let (sessions, sessions_view) = watch::channel(None);
        let supervisor = Supervisor {
            dialer: Arc::new(Dialer {
                net: self.clone(),
                environment_id: environment_id.into(),
                keyring: Keyring::new(store),
                paused: Mutex::default(),
            }),
            routes,
            last_route: last_route.and_then(|address| route::origin(address).ok()),
            offline: false,
            in_use: false,
            ignore_offline: false,
            failures: 0,
            last_failure: None,
            woken: false,
            hurried: false,
            dialing: None,
            signals: incoming,
            state,
            sessions,
        };
        self.runtime.spawn(supervisor.run());
        Environment { runtime: self.runtime.clone(), signals, suspended, state: state_view, sessions: sessions_view }
    }
}

impl Environment {
    pub fn state(&self) -> watch::Receiver<State> {
        self.state.clone()
    }

    pub fn wake(&self, wake: Wake) {
        let _ = self.signals.send(Signal::Wake(wake));
    }

    /// Whether the user is using the app, which caps the wait between retries. It does not itself
    /// start an attempt.
    pub fn set_in_use(&self, in_use: bool) {
        let _ = self.signals.send(Signal::InUse(in_use));
    }

    /// Passes on the operating system's network report. A live connection is checked first, because
    /// such reports are often wrong.
    pub fn set_offline(&self, offline: bool) {
        let _ = self.signals.send(Signal::Offline(offline));
    }

    /// Replaces the saved routes. A preferred one connects beside the live session.
    pub fn set_routes(&self, routes: Vec<Route>) {
        // Retained editors may send before the supervisor handles the change.
        self.suspended.store(routes.is_empty(), Ordering::Release);
        if routes.is_empty() && let Some(session) = self.sessions.borrow().as_ref() {
            session.close();
        }
        let _ = self.signals.send(Signal::Routes(routes));
    }

    /// Sends one request on the live session. It is never sent again, so after
    /// [`CallError::Lost`] the caller decides whether repeating it is safe.
    pub async fn call<R>(&self, input: &R::Input) -> Result<R::Output, CallError<R::Error>>
    where
        R: Rpc + 'static,
        R::Output: Send,
        R::Error: Send,
    {
        self.stream::<R>(input)?.reply().await
    }

    /// Opens a stream that ends with the session, for streams that act rather than observe.
    pub fn stream<R>(&self, input: &R::Input) -> Result<Request<R>, CallError<R::Error>>
    where
        R: Rpc + 'static,
        R::Output: Send,
        R::Error: Send,
    {
        if self.suspended.load(Ordering::Acquire) {
            return Err(CallError::NotConnected);
        }
        let session = self.sessions.borrow().clone();
        session.ok_or(CallError::NotConnected)?.start(input)
    }

    /// Follows a stream across sessions. `input` runs for every new attempt, only once
    /// [`Subscription::next`] has handed over everything that arrived before, so a resume cursor
    /// read from applied state neither skips nor repeats an update.
    pub fn subscribe<R: Rpc>(&self, input: impl FnMut() -> R::Input + Send + 'static) -> Subscription<R> {
        Subscription {
            runtime: self.runtime.clone(),
            sessions: self.sessions.clone(),
            input: Box::new(input),
            request: None,
            attempted: None,
            failures: 0,
            done: false,
        }
    }
}

pub struct Subscription<R: Rpc> {
    runtime: Handle,
    sessions: watch::Receiver<Option<Arc<Session>>>,
    input: Box<dyn FnMut() -> R::Input + Send>,
    request: Option<Request<R>>,
    /// The session of the last attempt. An attempt it interrupted waits for another session.
    attempted: Option<Arc<Session>>,
    failures: u32,
    done: bool,
}

impl<R> Subscription<R>
where
    R: Rpc + 'static,
    R::Output: Send,
    R::Error: Send,
{
    /// The next value. An error ends only the current attempt: calling again subscribes anew after
    /// a growing delay, so stop on errors that cannot pass. `None` means the server completed the
    /// stream or the environment was dropped.
    pub async fn next(&mut self) -> Option<Result<R::Output, CallError<R::Error>>> {
        while !self.done {
            if self.request.is_none() {
                match self.subscribe().await? {
                    Ok(request) => self.request = Some(request),
                    Err(error) => return Some(Err(error)),
                }
            }
            let request = self.request.as_mut()?;
            match request.next().await {
                Some(Ok(value)) => {
                    self.failures = 0;
                    return Some(Ok(value));
                }
                Some(Err(CallError::Lost | CallError::NotConnected)) => self.request = None,
                Some(Err(error)) => {
                    self.request = None;
                    self.attempted = None;
                    self.failures += 1;
                    return Some(Err(error));
                }
                None => self.done = true,
            }
        }
        None
    }

    async fn subscribe(&mut self) -> Option<Result<Request<R>, CallError<R::Error>>> {
        if self.failures > 0 {
            let delay = Duration::from_secs(1 << (self.failures - 1).min(5)).min(RESUBSCRIBE_LIMIT);
            // The caller's executor has no timers of this runtime, and even creating one there panics.
            let _ = self.runtime.spawn(async move { sleep(delay).await }).await;
        }
        let attempted = self.attempted.clone();
        let fresh = |session: &Option<Arc<Session>>| {
            session.as_ref().is_some_and(|session| attempted.as_ref().is_none_or(|old| !Arc::ptr_eq(old, session)))
        };
        let session = self.sessions.wait_for(fresh).await.ok()?.clone()?;
        self.attempted = Some(session.clone());
        let input = (self.input)();
        Some(session.start(&input))
    }
}

/// Reads only the identity from the server's configuration, which also shows it is ready to serve.
struct Identity;
impl Rpc for Identity {
    const TAG: &'static str = "subscribeServerConfig";
    const STREAM: bool = true;
    type Input = Value;
    type Output = ConfigEvent;
    type Error = Value;
}
#[derive(Deserialize)]
struct ConfigEvent {
    config: Option<Config>,
}
#[derive(Deserialize)]
struct Config {
    environment: ConfigEnvironment,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfigEnvironment {
    environment_id: String,
}

/// A connected session. Dropping it closes the socket.
struct Live {
    session: Arc<Session>,
    route: Route,
    renew_in: Option<Duration>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.session.close();
    }
}

/// Makes single connection attempts.
struct Dialer {
    net: Net,
    environment_id: String,
    keyring: Keyring,
    /// Routes that failed while another worked, how often, and when to try them again.
    paused: Mutex<HashMap<Url, (u32, Instant)>>,
}

impl Dialer {
    /// Checks that `base` answers as this environment. Sends no credential.
    async fn verify(&self, base: &Url) -> Result<Descriptor, Failure> {
        let descriptor = self.net.descriptor(base, HTTP_LIMIT).await?;
        descriptor.verify(Some(&self.environment_id))?;
        Ok(descriptor)
    }

    async fn open(&self, route: &Route) -> Result<Live, Failure> {
        let descriptor = self.verify(&route.base).await?;
        let mut credential = self.keyring.current(&self.net, route, None).await?;
        let ticket = match self.net.ticket(&route.base, &credential).await {
            // The server can refuse a token early, for example after its clock moved.
            Err(Failure::SignIn(SignIn::Rejected | SignIn::Expired)) if credential.renew_in().is_some() => {
                credential = self.keyring.current(&self.net, route, Some(&credential.token)).await?;
                self.net.ticket(&route.base, &credential).await?
            }
            ticket => ticket?,
        };
        let proof = credential.upgrade_proof(&super::auth::at(&route.base, "/ws"), &ticket)?;
        let window = descriptor.capabilities.ws_ack_window;
        let session = Session::open(&self.net, &route.base, &ticket, proof, window).await?;
        let live = Live { session, route: route.clone(), renew_in: credential.renew_in() };
        timeout(SYNC_LIMIT, self.synchronize(&live.session))
            .await
            .unwrap_or_else(|_| Err(Failure::Timeout("The server did not send its configuration.".into())))?;
        Ok(live)
    }

    async fn synchronize(&self, session: &Arc<Session>) -> Result<(), Failure> {
        let input = json!({"omitKeybindings": true, "workspaceSnapshotsOnDemand": true, "providerCatalogsOnDemand": true});
        let mut events = session.start::<Identity>(&input).map_err(|_| Failure::Network("The connection ended.".into()))?;
        loop {
            match events.next().await {
                Some(Ok(ConfigEvent { config: Some(config) })) => {
                    let actual = config.environment.environment_id;
                    return if actual == self.environment_id {
                        Ok(())
                    } else {
                        Err(Failure::WrongEnvironment { expected: self.environment_id.clone(), actual })
                    };
                }
                Some(Ok(_)) => {}
                Some(Err(CallError::Failed(error))) if error["_tag"] == "EnvironmentAuthorizationError" => {
                    return Err(Failure::Permission);
                }
                Some(Err(CallError::Lost)) if events.session_ended() => return Err(session.ended().await),
                Some(Err(_)) | None => {
                    return Err(Failure::Server("The server did not send its configuration.".into()));
                }
            }
        }
    }

    /// Connects over the first route that answers, giving earlier ones a head start.
    async fn dial(&self, routes: &[Route]) -> Result<Live, Failure> {
        match routes {
            [] => return Err(Failure::Configuration("The environment has no address.".into())),
            [only] => return self.open(only).await,
            _ => {}
        }
        let mut checks: FuturesUnordered<_> = routes
            .iter()
            .enumerate()
            .map(|(index, route)| async move { (index, self.verify(&route.base).await) })
            .collect();
        let mut unanswered: Vec<usize> = (0..routes.len()).collect();
        let mut answered = Vec::new();
        let mut failures = Vec::new();
        let head_start = Instant::now() + ROUTE_HEAD_START;
        loop {
            let patient = Instant::now() < head_start;
            answered.sort_unstable();
            if let Some(&index) = answered.first()
                && !(patient && unanswered.first().is_some_and(|&earlier| earlier < index))
            {
                answered.remove(0);
                match self.open(&routes[index]).await {
                    Ok(live) => return Ok(live),
                    // Every route reaches the same server.
                    Err(failure @ Failure::Unsupported { .. }) => return Err(failure),
                    Err(failure) => failures.push((true, failure)),
                }
                continue;
            }
            tokio::select! {
                Some((index, result)) = checks.next() => {
                    unanswered.retain(|&other| other != index);
                    match result {
                        Ok(_) => answered.push(index),
                        Err(failure) => failures.push((false, failure)),
                    }
                }
                _ = sleep_until(head_start), if patient && !answered.is_empty() => {}
                else => break,
            }
        }
        // A host that proved itself explains the failure best. An address that now belongs to
        // another machine must not stop retries of one that is only out of reach.
        failures.sort_by_key(|(proven, failure)| match failure {
            Failure::Unsupported { .. } => 0,
            _ if *proven && !failure.blocks() => 1,
            Failure::SignIn(_) | Failure::Permission => 2,
            _ if !failure.blocks() => 3,
            _ => 4,
        });
        Err(failures.swap_remove(0).1)
    }

    /// Renews the token of a live session, whose socket the server closes at the token's expiry.
    /// A failure leaves the socket alone and is tried again.
    async fn keep_renewed(&self, live: &Live) -> Infallible {
        if live.renew_in.is_none() {
            std::future::pending::<()>().await;
        }
        let mut left = live.renew_in.unwrap_or_default();
        loop {
            sleep(left).await;
            left = match self.verify(&live.route.base).await {
                Ok(_) => self.keyring.current(&self.net, &live.route, None).await.ok().and_then(|new| new.renew_in()),
                Err(_) => None,
            }
            .unwrap_or_default()
            .max(RENEWAL_RETRY);
        }
    }

    /// Whether the session still answers. With `replace_silent`, a socket that delivers nothing
    /// while its server answers a fresh request counts as dead before `limit`.
    async fn probe(&self, session: &Arc<Session>, base: &Url, limit: Instant, replace_silent: bool) -> Probed {
        let answer = async {
            match session.start::<ServerProbe>(&Empty {}) {
                Ok(request) => !matches!(request.reply().await, Err(CallError::Lost)),
                Err(_) => false,
            }
        };
        let silent = async {
            let started = Instant::now();
            sleep(SILENT_CHECK_AFTER).await;
            let before = session.frames();
            while self.verify(base).await.is_err() {
                sleep(Duration::from_secs(1)).await;
            }
            if !route::is_nearby(base) {
                sleep_until(started + REMOTE_SILENCE).await;
            }
            if session.frames() != before {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            biased;
            alive = answer => if alive { Probed::Alive } else { Probed::Dead { server_answers: false } },
            _ = silent, if replace_silent => Probed::Dead { server_answers: true },
            _ = sleep_until(limit) => Probed::Dead { server_answers: false },
        }
    }

    fn pause(&self, route: &Route) {
        let mut paused = self.paused.lock().unwrap();
        let (failures, until) = paused.entry(route.base.clone()).or_insert((0, Instant::now()));
        *failures += 1;
        *until = Instant::now() + (BETTER_ROUTE_EVERY * (1 << (*failures).min(5))).min(BETTER_ROUTE_PAUSE_LIMIT);
    }

    fn is_paused(&self, route: &Route) -> bool {
        self.paused.lock().unwrap().get(&route.base).is_some_and(|(_, until)| *until > Instant::now())
    }
}

enum Probed {
    Alive,
    Dead { server_answers: bool },
}

type Work<T> = Pin<Box<dyn Future<Output = T> + Send>>;
type Dial = Work<Result<Live, Failure>>;

#[derive(Clone, Copy, PartialEq)]
enum Beside {
    BetterRoute,
    Resume,
}

/// Why a live session is over.
enum End {
    Lost(Failure),
    /// It failed a probe.
    Dead { server_answers: bool },
    /// Another one connected beside it.
    Replaced(Live),
}

enum Attempt {
    Connected(Live),
    Failed(Failure),
    Restart,
}

/// `None` from its methods means every handle was dropped, which ends the task.
struct Supervisor {
    dialer: Arc<Dialer>,
    /// In order of preference.
    routes: Vec<Route>,
    last_route: Option<Url>,
    offline: bool,
    in_use: bool,
    /// Lets the next attempt run although the device reports offline.
    ignore_offline: bool,
    /// Failures since a connection last stayed up, which set the delay.
    failures: u32,
    last_failure: Option<Failure>,
    /// A wakeup arrived during the attempt that just failed, and whether the last one was used.
    woken: bool,
    hurried: bool,
    /// Started while a resumed session was being probed.
    dialing: Option<Dial>,
    signals: mpsc::UnboundedReceiver<Signal>,
    state: watch::Sender<State>,
    sessions: watch::Sender<Option<Arc<Session>>>,
}

impl Supervisor {
    async fn run(mut self) {
        while self.turn().await.is_some() {}
    }

    /// One attempt, the session it leads to, and the wait after it.
    async fn turn(&mut self) -> Option<()> {
        if self.routes.is_empty() || self.is_offline() && !self.ignore_offline {
            self.dialing = None;
            self.state.send_replace(State::Offline);
            return self.wakeup().await;
        }
        let mut lost = false;
        let failure = match self.attempt().await? {
            Attempt::Restart => return Some(()),
            Attempt::Failed(failure) => failure,
            Attempt::Connected(live) => match self.serve(live).await? {
                Some(failure) => {
                    lost = true;
                    failure
                }
                None => return Some(()),
            },
        };
        self.last_failure = Some(failure.clone());
        if failure.blocks() {
            self.state.send_replace(State::Blocked(failure));
            return self.wakeup().await;
        }
        let first_loss = lost && self.failures == 0;
        self.failures += 1;
        // Even a wakeup during every failed attempt leaves a full delay between two hurried ones.
        self.hurried = self.woken && !self.hurried && self.failures > 1;
        let started = Instant::now();
        let mut deadline = started + jitter(self.retry_ceiling(first_loss));
        self.state.send_replace(State::Retrying { at: SystemTime::now() + deadline.saturating_duration_since(Instant::now()), attempt: self.failures, failure: failure.clone() });
        loop {
            tokio::select! {
                _ = sleep_until(deadline) => return Some(()),
                signal = self.signals.recv() => {
                    let was_in_use = self.in_use;
                    let signal = self.apply(signal?);
                    if let Signal::InUse(in_use) = signal {
                        if in_use && !was_in_use {
                            let shorter = started + jitter(self.retry_ceiling(first_loss));
                            if shorter < deadline {
                                deadline = shorter;
                                let left = deadline.saturating_duration_since(Instant::now());
                                self.state.send_replace(State::Retrying { at: SystemTime::now() + left, attempt: self.failures, failure: failure.clone() });
                            }
                        }
                        continue;
                    }
                    match signal {
                        Signal::Wake(Wake::CredentialsChanged) | Signal::Routes(_) => {}
                        signal => {
                            self.failures = 0;
                            self.ignore_offline = matches!(signal, Signal::Wake(Wake::Retry));
                        }
                    }
                    return Some(());
                }
            }
        }
    }

    fn retry_ceiling(&self, first_loss: bool) -> Duration {
        if first_loss {
            return SESSION_LOSS_DELAY;
        }
        let doublings = if self.hurried { 1 } else { self.failures.min(9) };
        let limit = if self.in_use { RETRY_IN_USE } else { RETRY_LIMIT };
        (RETRY_BASE * (1 << doublings)).min(limit)
    }

    async fn attempt(&mut self) -> Option<Attempt> {
        self.state.send_replace(State::Connecting { attempt: self.failures + 1, failure: self.last_failure.clone() });
        let forced = std::mem::take(&mut self.ignore_offline);
        self.woken = false;
        let mut dial = self.dialing.take().unwrap_or_else(|| self.dial(self.plan(), Duration::ZERO));
        loop {
            tokio::select! {
                result = &mut dial => return Some(match result {
                    Ok(live) => Attempt::Connected(live),
                    Err(failure) => {
                        // Only the first attempt after a session leads with its route.
                        self.last_route = None;
                        Attempt::Failed(failure)
                    }
                }),
                signal = self.signals.recv() => match self.apply(signal?) {
                    Signal::Wake(Wake::Retry | Wake::Resumed) => {
                        self.failures = 0;
                        self.ignore_offline = true;
                        return Some(Attempt::Restart);
                    }
                    Signal::Offline(true) if self.is_offline() && !forced => return Some(Attempt::Restart),
                    Signal::Routes(_) | Signal::Wake(Wake::CredentialsChanged) => return Some(Attempt::Restart),
                    // A slow attempt may still work. If it fails, the next one comes sooner.
                    Signal::Wake(Wake::Foreground | Wake::NetworkChanged) | Signal::Offline(false) => self.woken = true,
                    Signal::Offline(true) | Signal::InUse(_) => {}
                }
            }
        }
    }

    /// Publishes a session and those that replace it, until one ends without a successor. The
    /// inner `None` asks for a reconnect at once.
    async fn serve(&mut self, mut live: Live) -> Option<Option<Failure>> {
        self.last_failure = None;
        let mut moved = false;
        loop {
            self.last_route = Some(live.route.base.clone());
            // Published before the replaced session closes, so subscriptions move straight over.
            let replaced = self.sessions.send_replace(Some(live.session.clone()));
            self.state.send_replace(State::Ready { address: live.route.address().into() });
            if let Some(replaced) = replaced {
                replaced.close();
            }
            let since = Instant::now();
            let end = self.hold(&live).await?;
            let stable = since.elapsed() >= STABLE_AFTER;
            if stable {
                self.failures = 0;
            }
            let outcome = match end {
                End::Replaced(next) => {
                    moved = next.route != live.route;
                    live = next;
                    continue;
                }
                End::Dead { server_answers } => {
                    self.failures = 0;
                    self.ignore_offline = server_answers;
                    None
                }
                End::Lost(failure) => {
                    // A route that keeps dropping yields to the others.
                    if !stable && self.routes.len() > 1 && (moved || self.failures > 0) {
                        self.dialer.pause(&live.route);
                    }
                    Some(failure)
                }
            };
            self.sessions.send_replace(None);
            return Some(outcome);
        }
    }

    async fn hold(&mut self, live: &Live) -> Option<End> {
        let (dialer, session, base) = (self.dialer.clone(), live.session.clone(), live.route.base.clone());
        let nearby = route::is_nearby(&base);
        let mut renewal = std::pin::pin!(dialer.keep_renewed(live));
        let mut unanswered = Box::pin(session.unanswered());
        let mut probe: Option<(Instant, Work<Probed>)> = None;
        let mut beside: Option<(Beside, Vec<Route>, Dial)> = None;
        let mut better_route = interval_at(Instant::now(), BETTER_ROUTE_EVERY);
        loop {
            // How long the session has to answer, and whether a silent socket may be given up sooner.
            let check: Option<(Duration, bool)> = tokio::select! {
                failure = session.ended() => return Some(End::Lost(failure)),
                never = &mut renewal => match never {},
                _ = better_route.tick() => {
                    if beside.is_none() {
                        let better = self.better_routes(&base);
                        if !better.is_empty() {
                            beside = Some((Beside::BetterRoute, better.clone(), self.dial(better, Duration::ZERO)));
                        }
                    }
                    None
                }
                _ = &mut unanswered, if probe.is_none() => Some((PROBE, true)),
                probed = async { probe.as_mut().expect("guarded").1.as_mut().await }, if probe.is_some() => {
                    if let Probed::Dead { server_answers } = probed {
                        self.dialing = beside.filter(|(why, ..)| *why == Beside::Resume).map(|(.., dial)| dial);
                        return Some(End::Dead { server_answers });
                    }
                    probe = None;
                    unanswered = Box::pin(session.unanswered());
                    beside = beside.filter(|(why, ..)| *why != Beside::Resume);
                    None
                }
                result = async { beside.as_mut().expect("guarded").2.as_mut().await }, if beside.is_some() => {
                    let (why, tried, _) = beside.take().expect("guarded");
                    match result {
                        Ok(next) => return Some(End::Replaced(next)),
                        Err(_) if why == Beside::BetterRoute => tried.iter().for_each(|route| dialer.pause(route)),
                        Err(_) => {}
                    }
                    None
                }
                signal = self.signals.recv() => {
                    let signal = self.apply(signal?);
                    if self.routes.is_empty() {
                        return Some(End::Dead { server_answers: false });
                    }
                    if !matches!(signal, Signal::Offline(true) | Signal::Wake(Wake::Retry) | Signal::InUse(_)) {
                        better_route.reset_immediately();
                    }
                    match signal {
                        Signal::Offline(true) | Signal::Wake(Wake::Retry) => Some((QUICK_PROBE, true)),
                        // A busy server may answer other requests before a queued probe.
                        Signal::Wake(Wake::Foreground) => Some((PROBE * 2, false)),
                        Signal::Offline(false) | Signal::Wake(Wake::NetworkChanged) => {
                            Some((if nearby { QUICK_PROBE } else { PROBE }, true))
                        }
                        Signal::Wake(Wake::Resumed) => {
                            beside = Some((Beside::Resume, Vec::new(), self.dial(self.plan(), RESUME_REPLACEMENT_AFTER)));
                            Some((QUICK_PROBE, true))
                        }
                        Signal::Wake(Wake::CredentialsChanged) | Signal::Routes(_) | Signal::InUse(_) => None,
                    }
                }
            };
            if let Some((limit, replace_silent)) = check {
                let limit = Instant::now() + limit;
                let limit = probe.map_or(limit, |(earlier, _)| earlier.min(limit));
                let (dialer, session, base) = (dialer.clone(), session.clone(), base.clone());
                let work = async move { dialer.probe(&session, &base, limit, replace_silent).await };
                probe = Some((limit, Box::pin(work)));
            }
        }
    }

    fn dial(&self, routes: Vec<Route>, after: Duration) -> Dial {
        let dialer = self.dialer.clone();
        Box::pin(async move {
            sleep(after).await;
            dialer.dial(&routes).await
        })
    }

    /// The route that worked last, then the saved order, then routes that recently failed.
    fn plan(&self) -> Vec<Route> {
        let mut routes = self.routes.clone();
        routes.sort_by_key(|route| (self.dialer.is_paused(route), Some(&route.base) != self.last_route.as_ref()));
        routes
    }

    /// Routes to try in place of the one in use. All of them, once that one is no longer saved.
    fn better_routes(&self, current: &Url) -> Vec<Route> {
        let better = self.routes.iter().take_while(|route| route.base != *current);
        better.filter(|route| !self.dialer.is_paused(route)).cloned().collect()
    }

    /// The device can always reach itself, whatever its network reports.
    fn is_offline(&self) -> bool {
        self.offline && !self.routes.iter().any(|route| route::reach(&route.base) == Reach::Loopback)
    }

    fn apply(&mut self, signal: Signal) -> Signal {
        match &signal {
            Signal::Offline(offline) => self.offline = *offline,
            Signal::InUse(in_use) => self.in_use = *in_use,
            Signal::Routes(routes) => self.routes = routes.clone(),
            Signal::Wake(_) => {}
        }
        // A route that did not answer before may answer now.
        if !matches!(signal, Signal::Offline(true) | Signal::Wake(Wake::Retry | Wake::Foreground) | Signal::InUse(_)) {
            self.dialer.paused.lock().unwrap().clear();
        }
        signal
    }

    /// Waits for a reason to try again.
    async fn wakeup(&mut self) -> Option<()> {
        loop {
            let signal = self.signals.recv().await?;
            match self.apply(signal) {
                Signal::InUse(_) => {}
                Signal::Wake(Wake::CredentialsChanged) | Signal::Routes(_) => return Some(()),
                signal => {
                    self.failures = 0;
                    self.ignore_offline = matches!(signal, Signal::Wake(Wake::Retry));
                    return Some(());
                }
            }
        }
    }
}

fn jitter(ceiling: Duration) -> Duration {
    ceiling.mul_f64(0.5 + fastrand::f64() / 2.0)
}

#[cfg(test)]
#[path = "environment_tests.rs"]
mod tests;
