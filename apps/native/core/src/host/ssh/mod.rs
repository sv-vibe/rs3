//! Servers on other machines, reached through the system's `ssh`: installs and starts them, keeps
//! a tunnel to each, and stops the ones this app started. Follows `packages/ssh/src/tunnel.ts`.
mod command;
mod config;
mod scripts;
mod target;
mod tunnel;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}},
    time::Duration,
};

use serde::{Deserialize, de::DeserializeOwned};
use tokio::sync::{mpsc, oneshot, watch};

pub use crate::store::SshTarget;
pub use command::{SshError, answer};
pub use config::{Host, hosts};
pub use scripts::Runtime;
pub use target::matching;

use crate::net::Net;
use command::{Auth, Remote, state_key};
use tunnel::Tunnel;

/// The remote machine may install a server and then wait for another launch to migrate a database.
const LAUNCH_LIMIT: Duration = Duration::from_secs(900 + 240);
/// About 220 MB, also over a slow line.
const UPLOAD_LIMIT: Duration = Duration::from_secs(3600);
const PAIR_LIMIT: Duration = Duration::from_secs(900);
const STOP_LIMIT: Duration = Duration::from_secs(60);
const LOG_LIMIT: Duration = Duration::from_secs(10);
const PROMPT_LIMIT: Duration = Duration::from_secs(180);
const PROMPTS: u32 = 2;

/// Asks the user for a password. Dropping `answer` refuses; it is closed once nobody waits.
#[derive(Debug)]
pub struct Question {
    pub destination: String,
    pub username: Option<String>,
    /// From 1. Above it, the last answer was refused.
    pub attempt: u32,
    pub prompt: String,
    pub answer: oneshot::Sender<String>,
}

pub struct Reached {
    /// Only this machine can use it.
    pub address: String,
    /// Closes when the tunnel ends.
    pub gone: watch::Receiver<()>,
    /// Opened just now, perhaps to a server that was started again.
    pub is_new: bool,
}

pub struct Tunnels {
    net: Net,
    /// Names this install to the servers it starts, so that it stops no others.
    launcher: String,
    ask: mpsc::UnboundedSender<Question>,
    /// By [`state_key`]. The lock keeps one thing at a time happening to a host.
    hosts: Mutex<HashMap<String, Arc<tokio::sync::Mutex<Known>>>>,
    /// Grows with every time the machine wakes up. A tunnel from before may be dead.
    resumes: AtomicU64,
}

#[derive(Default)]
struct Known {
    tunnel: Option<Tunnel>,
    target: SshTarget,
    /// Kept for the next tunnel, so an address stays the same for as long as it can.
    port: Option<u16>,
    secret: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Launched {
    remote_port: u16,
    remote_host: Option<String>,
}

#[derive(Deserialize)]
struct Pairing {
    credential: String,
}

/// Runs work as the user is signed in now, and with a password only once that was refused. A
/// macro, because the compiler cannot tell that a generic one's future may change threads.
macro_rules! signed_in {
    ($tunnels:expr, $known:ident, $target:expr, |$auth:ident| $work:expr) => {{
        let mut attempt = 0;
        loop {
            let auth = Auth { secret: $known.secret.clone() };
            let $auth = &auth;
            match $work.await {
                Ok(done) => break Ok(done),
                Err(error) => {
                    if let Err(error) = $tunnels.refused(&mut $known, $target, &mut attempt, error).await {
                        break Err(error);
                    }
                }
            }
        }
    }};
}

impl Tunnels {
    pub fn new(net: Net, launcher: String, ask: mpsc::UnboundedSender<Question>) -> Self {
        Self { net, launcher, ask, hosts: Mutex::default(), resumes: AtomicU64::new(0) }
    }

    /// Tells that the machine slept, so no tunnel is trusted before it answers again.
    pub fn suspect(&self) {
        self.resumes.fetch_add(1, Ordering::Relaxed);
    }

    /// Returns the address of the target's server, starting it and opening a tunnel as needed.
    pub async fn reach(&self, target: &SshTarget, runtime: &Runtime) -> Result<Reached, SshError> {
        let target = command::resolve(target).await?;
        let known = self.known(&target);
        let mut known = known.lock().await;
        known.target = target.clone();
        let resumes = self.resumes.load(Ordering::Relaxed);
        if let Some(tunnel) = &mut known.tunnel {
            if tunnel.still_works(&self.net, resumes).await {
                return Ok(tunnel.reached(false));
            }
            // The server behind it may be fine, so nothing stops it.
            if let Some(tunnel) = known.tunnel.take() {
                tunnel.close().await;
            }
        }
        let script = scripts::launch(runtime)?;
        let key = state_key(&target);
        let shell = scripts::login_shell(Some((&key, &self.launcher)));
        let launched: Launched = {
            let launch = async |auth: &Auth| match run_script(&target, auth, &shell, script.clone(), LAUNCH_LIMIT).await {
                Err(error) if scripts::wants_upload(&error) => {
                    let archive = runtime.archive.as_ref().ok_or(error)?;
                    command::send(&target, auth, &scripts::upload(runtime)?, &archive.path, UPLOAD_LIMIT).await?;
                    run_script(&target, auth, &shell, script.clone(), LAUNCH_LIMIT).await
                }
                done => done,
            };
            let output = signed_in!(self, known, &target, |auth| launch(auth))?;
            last_json(&output).ok_or_else(|| SshError::Failed("SSH launch returned unparseable output.".into()))?
        };
        let far = format!("{}:{}", if launched.remote_host.as_deref() == Some("::1") { "[::1]" } else { "127.0.0.1" }, launched.remote_port);
        let port = tunnel::local_port(known.port).ok_or_else(|| SshError::Failed("No port is free for the SSH tunnel.".into()))?;
        let open = async |auth: &Auth| match Tunnel::open(&self.net, &target, auth, port, &far, None, resumes).await {
            // A new login cannot answer a second factor, but a connection the user has open
            // in a terminal already has.
            Err(error @ SshError::Auth(_)) => match command::live_connection(&target).await {
                Some(path) => Tunnel::open(&self.net, &target, auth, port, &far, Some(path), resumes).await,
                None => Err(error),
            },
            opened => opened,
        };
        let tunnel = match signed_in!(self, known, &target, |auth| open(auth)) {
            Err(SshError::Failed(reason)) => {
                let auth = Auth { secret: known.secret.clone() };
                let log = command::run(&target, &auth, Remote { options: vec![], command: vec!["sh", "-s"], script: Some(scripts::log(&key)), limit: LOG_LIMIT }).await;
                let log = log.unwrap_or_default();
                let log = log.trim();
                return Err(SshError::Failed(if log.is_empty() { reason } else { format!("{reason}\n\nThe server's log ends with:\n{log}") }));
            }
            opened => opened?,
        };
        known.port = Some(port);
        let reached = tunnel.reached(true);
        known.tunnel = Some(tunnel);
        Ok(reached)
    }

    /// A pairing link for a server [`Tunnels::reach`] has reached.
    pub async fn pairing_link(&self, target: &SshTarget, runtime: &Runtime) -> Result<String, SshError> {
        let target = command::resolve(target).await?;
        let known = self.known(&target);
        let mut known = known.lock().await;
        let address = known.tunnel.as_ref().map(|tunnel| tunnel.reached(false).address).ok_or_else(|| SshError::Failed("The SSH tunnel is closed.".into()))?;
        let script = scripts::pair(&state_key(&target), runtime)?;
        let shell = scripts::login_shell(None);
        let output = signed_in!(self, known, &target, |auth| run_script(&target, auth, &shell, script.clone(), PAIR_LIMIT))?;
        let pairing: Option<Pairing> = last_json(&output).filter(|pairing: &Pairing| !pairing.credential.trim().is_empty());
        let credential = pairing.ok_or_else(|| SshError::Failed("SSH pairing returned unparseable output.".into()))?.credential;
        Ok(format!("{address}/pair#token={credential}"))
    }

    /// Closes the tunnel and stops the server if this app started it.
    pub async fn disconnect(&self, target: &SshTarget) -> Result<(), SshError> {
        let target = command::resolve(target).await?;
        let known = self.known(&target);
        let mut known = known.lock().await;
        if let Some(tunnel) = known.tunnel.take() {
            tunnel.close().await;
        }
        known.port = None;
        let script = scripts::stop(&state_key(&target), &self.launcher);
        signed_in!(self, known, &target, |auth| stop(&target, auth, script.clone()))
    }

    /// Closes the tunnel and leaves the server alone.
    pub async fn close(&self, target: &SshTarget) {
        let Ok(target) = command::resolve(target).await else { return };
        let known = self.known(&target);
        let tunnel = known.lock().await.tunnel.take();
        if let Some(tunnel) = tunnel {
            tunnel.close().await;
        }
    }

    /// Disconnects every host without asking for anything.
    pub async fn close_all(&self) {
        let known: Vec<_> = self.hosts.lock().unwrap().values().cloned().collect();
        futures::future::join_all(known.into_iter().map(|known| async move {
            let mut known = known.lock().await;
            let Some(tunnel) = known.tunnel.take() else { return };
            tunnel.close().await;
            let auth = Auth { secret: known.secret.clone() };
            let _ = stop(&known.target, &auth, scripts::stop(&state_key(&known.target), &self.launcher)).await;
        }))
        .await;
    }

    fn known(&self, target: &SshTarget) -> Arc<tokio::sync::Mutex<Known>> {
        self.hosts.lock().unwrap().entry(state_key(target)).or_default().clone()
    }

    /// Asks for a password after a refused sign-in, unless none would help.
    async fn refused(&self, known: &mut Known, target: &SshTarget, attempt: &mut u32, error: SshError) -> Result<(), SshError> {
        let is_hopeless = !matches!(error, SshError::Auth(_)) || *attempt >= PROMPTS || error.is_agent_refusal();
        if matches!(error, SshError::Auth(_)) {
            known.secret = None;
        }
        if is_hopeless {
            return Err(error);
        }
        *attempt += 1;
        known.secret = Some(self.ask(target, *attempt).await?);
        Ok(())
    }

    async fn ask(&self, target: &SshTarget, attempt: u32) -> Result<String, SshError> {
        let destination = command::destination(target)?;
        let (answer, answered) = oneshot::channel();
        let name = [&target.alias, &target.hostname].into_iter().find(|name| !name.trim().is_empty()).cloned().unwrap_or_default();
        let question = Question { destination: name, username: target.username.clone(), attempt, prompt: format!("Enter the SSH password or verification code for {destination}."), answer };
        self.ask.send(question).map_err(|_| SshError::Cancelled)?;
        match tokio::time::timeout(PROMPT_LIMIT, answered).await {
            Ok(answer) => answer.map_err(|_| SshError::Cancelled),
            Err(_) => Err(SshError::Failed(format!("SSH authentication timed out for {destination}."))),
        }
    }
}

async fn run_script(target: &SshTarget, auth: &Auth, shell: &str, script: String, limit: Duration) -> Result<String, SshError> {
    command::run(target, auth, Remote { options: vec![], command: vec![shell], script: Some(script), limit }).await
}

async fn stop(target: &SshTarget, auth: &Auth, script: String) -> Result<(), SshError> {
    command::run(target, auth, Remote { options: vec![], command: vec!["sh", "-s"], script: Some(script), limit: STOP_LIMIT }).await.map(drop)
}

/// A login profile may print text of its own around the answer, which can take several lines.
fn last_json<T: DeserializeOwned>(output: &str) -> Option<T> {
    output.rmatch_indices('{').find_map(|(at, _)| serde_json::Deserializer::from_str(&output[at..]).into_iter().next()?.ok())
}

#[test]
fn the_answer_is_found_among_other_text() {
    let pairing: Pairing = last_json("Welcome {you}\n{\n  \"id\": \"x\",\n  \"credential\": \"C{1}\"\n}\nbye\n").unwrap();
    assert_eq!(pairing.credential, "C{1}");
    assert!(last_json::<Launched>("sh: not found").is_none());
}
