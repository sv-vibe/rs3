//! One forwarded port, held open by an `ssh` process of its own.
use std::{
    net::{Ipv4Addr, TcpListener},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio::{io::AsyncReadExt, net::TcpStream, process::{Child, ChildStdin}, sync::watch, time::{sleep, timeout}};

use super::{Reached, SshError, SshTarget, command::{self, Auth, Remote}};
use crate::{host::{forward, process::{self, Tail}}, net::Net};

const CONNECT_LIMIT: Duration = Duration::from_secs(90);
const READY_LIMIT: Duration = Duration::from_secs(20);
const PROBE_LIMIT: Duration = Duration::from_secs(5);
const PROBE_EVERY: Duration = Duration::from_millis(100);
const GRACE: Duration = Duration::from_secs(2);

/// Dropping it kills the process.
pub struct Tunnel {
    child: Child,
    #[cfg(windows)]
    _job: Option<process::Job>,
    /// Keeps the session through a shared connection open.
    _stdin: Option<ChildStdin>,
    port: u16,
    gone: watch::Receiver<()>,
    /// The machine's wake count when it last answered.
    seen: u64,
    /// The shared connection to take the forward back from.
    shared: Option<(SshTarget, Vec<String>)>,
}

/// The preferred port if it is free, else any.
pub fn local_port(preferred: Option<u16>) -> Option<u16> {
    let bind = |port: u16| TcpListener::bind((Ipv4Addr::LOCALHOST, port)).ok()?.local_addr().ok();
    preferred.and_then(bind).or_else(|| bind(0)).map(|address| address.port())
}

enum Probe {
    Ready,
    /// It answered, but not as a server.
    Broken(String),
    Silent(String),
}

async fn probe(net: &Net, port: u16) -> Probe {
    use crate::net::Failure;
    match net.get_text(&format!("http://127.0.0.1:{port}/"), PROBE_LIMIT).await {
        Ok((200..300, _)) => Probe::Ready,
        Ok((status, _)) => Probe::Broken(format!("it answered with status {status}")),
        Err(Failure::Timeout(text)) => Probe::Silent(text),
        Err(error) => Probe::Broken(format!("{error:?}")),
    }
}

impl Tunnel {
    pub async fn open(net: &Net, target: &SshTarget, auth: &Auth, port: u16, far: &str, shared: Option<String>, seen: u64) -> Result<Self, SshError> {
        let destination = command::destination(target)?;
        // A shared connection's own GatewayPorts would otherwise choose the address.
        let forward = format!("127.0.0.1:{port}:{far}");
        let mut ssh;
        if let Some(path) = &shared {
            ssh = command::ssh(target, &Auth::default());
            ssh.args(command::shared_connection(path)).args(["-o", "ExitOnForwardFailure=yes", "-o", "ControlMaster=no", "-T", "-L", &forward, "--", &destination]);
            // With -N it would end as soon as the shared connection has the forward.
            ssh.arg("sh -c 'exec cat >/dev/null'").stdin(Stdio::piped());
        } else {
            ssh = command::ssh(target, auth);
            for option in ["ExitOnForwardFailure=yes", "ControlMaster=no", "ControlPath=none", "ControlPersist=no"] {
                ssh.args(["-o", option]);
            }
            ssh.args(["-n", "-N", "-L", &forward, "--", &destination]).stdin(Stdio::null());
        }
        let mut child = ssh.stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|error| SshError::Failed(format!("ssh could not be started: {error}")))?;
        #[cfg(windows)]
        let job = process::Job::holding(&child);
        let tail = Arc::new(Mutex::new(Tail::new(16 * 1024)));
        let (alive, gone) = watch::channel(());
        let (mut stderr, said) = (child.stderr.take().expect("piped"), tail.clone());
        tokio::spawn(async move {
            let _alive = alive;
            let mut buffer = [0; 4096];
            while let Ok(read @ 1..) = stderr.read(&mut buffer).await {
                said.lock().unwrap().push(&buffer[..read]);
            }
        });
        let shared = shared.map(|path| (target.clone(), command::shared_connection(&path).into_iter().chain(["-O".into(), "cancel".into(), "-L".into(), forward]).collect()));
        let mut tunnel = Self {
            _stdin: child.stdin.take(),
            child,
            #[cfg(windows)]
            _job: job,
            port,
            gone,
            seen,
            shared,
        };
        let mut ended = tunnel.gone.clone();
        let result = tokio::select! {
            ready = tunnel.ready(net, &target.alias) => ready,
            _ = ended.changed() => {
                let status = timeout(GRACE, tunnel.child.wait()).await.ok().and_then(Result::ok).and_then(|status| status.code()).unwrap_or(-1);
                let said = tail.lock().unwrap().text();
                Err(SshError::new(if said.trim().is_empty() { format!("SSH tunnel exited unexpectedly for {} (exit {status}).", target.alias) } else { said.trim().to_owned() }))
            }
        };
        match result {
            Ok(()) => Ok(tunnel),
            Err(error) => {
                tunnel.close().await;
                Err(error)
            }
        }
    }

    /// Whether what listens on the port runs as this user, as `ssh` does.
    async fn is_ours(&self) -> bool {
        let Ok(stream) = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).await else { return false };
        let (Ok(theirs), Ok(ours)) = (stream.peer_addr(), stream.local_addr()) else { return false };
        // The system names no owner before the connection is accepted.
        for _ in 0..5 {
            if forward::owns(theirs, ours).await {
                return true;
            }
            sleep(PROBE_EVERY / 5).await;
        }
        false
    }

    async fn ready(&self, net: &Net, alias: &str) -> Result<(), SshError> {
        // It listens only once it has connected. Until then another user of this machine can take the
        // port, and the pairing code would go to them.
        let listens = async { while !self.is_ours().await { sleep(PROBE_EVERY).await } };
        timeout(CONNECT_LIMIT, listens).await.map_err(|_| SshError::Failed(format!("SSH connection to {alias} did not come up within {}s.", CONNECT_LIMIT.as_secs())))?;
        let mut last = String::new();
        let answers = async {
            loop {
                match probe(net, self.port).await {
                    Probe::Ready => return,
                    Probe::Broken(text) | Probe::Silent(text) => last = text,
                }
                sleep(PROBE_EVERY).await;
            }
        };
        let is_ready = timeout(READY_LIMIT, answers).await.is_ok();
        if is_ready { Ok(()) } else { Err(SshError::Failed(format!("The rs3 server on {alias} did not answer through the SSH tunnel: {last}"))) }
    }

    /// Once `ssh` is gone, anybody may listen on its port, so nothing is sent there.
    pub async fn still_works(&mut self, net: &Net, resumes: u64) -> bool {
        if !matches!(self.child.try_wait(), Ok(None)) {
            return false;
        }
        match probe(net, self.port).await {
            Probe::Ready => {
                self.seen = resumes;
                true
            }
            // `ssh` closes the connection when nothing listens at the far end, so silence means a
            // slow server, unless the machine slept since and the tunnel is a dead one.
            Probe::Silent(_) => self.seen == resumes,
            Probe::Broken(_) => false,
        }
    }

    pub fn reached(&self, is_new: bool) -> Reached {
        Reached { address: format!("http://127.0.0.1:{}", self.port), gone: self.gone.clone(), is_new }
    }

    pub async fn close(mut self) {
        process::end(&mut self.child, GRACE).await;
        if let Some((target, options)) = &self.shared {
            // The shared connection would keep the forward.
            let _ = command::run(target, &Auth::default(), Remote { options: options.clone(), command: vec![], script: None, limit: Duration::from_secs(10) }).await;
        }
    }
}
