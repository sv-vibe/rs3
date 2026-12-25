//! Ports of another environment made reachable on this machine. Each is a listener on this
//! machine's own address; every connection to it travels through the environment.
use std::{
    collections::HashMap,
    fmt,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener as Listener},
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio::{io::AsyncReadExt, net::{TcpListener, TcpStream}, sync::{Semaphore, watch}, task::JoinHandle, time::timeout};

use super::{claim, random_hex};
use crate::net::{DialError, Http, Net};

const PROBE_LIMIT: Duration = Duration::from_secs(3);
const TICKET_LIMIT: Duration = Duration::from_secs(15);
const CONNECTIONS: usize = 64;
const ATTEMPTS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct Forward {
    pub environment: String,
    pub remote_port: u16,
    /// The same as `remote_port` if that was free here.
    pub local_port: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ForwardError {
    /// The environment runs on this machine, where the forward would loop.
    SameMachine { port: u16 },
    Unavailable,
    Failed(String),
}

impl fmt::Display for ForwardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SameMachine { port } => write!(f, "This environment runs on this computer, so localhost:{port} already reaches it."),
            Self::Unavailable => f.write_str("This environment can't be reached right now. Try again once it reconnects."),
            Self::Failed(reason) => f.write_str(reason),
        }
    }
}

struct Running {
    forward: Forward,
    task: JoinHandle<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub struct Forwards {
    net: Net,
    running: Mutex<HashMap<(String, u16), Running>>,
    /// One at a time, so that two requests for a port share it.
    starting: tokio::sync::Mutex<()>,
    list: watch::Sender<Vec<Forward>>,
}

impl Forwards {
    pub fn new(net: Net) -> Self {
        Self { net, running: Mutex::default(), starting: Default::default(), list: watch::Sender::default() }
    }

    pub fn list(&self) -> watch::Receiver<Vec<Forward>> {
        self.list.subscribe()
    }

    /// Runs on the runtime of `net`.
    pub async fn start(&self, environment: &str, http: Http, port: u16) -> Result<Forward, ForwardError> {
        let _one = self.starting.lock().await;
        let key = (environment.to_owned(), port);
        if let Some(running) = self.running.lock().unwrap().get(&key) {
            return Ok(running.forward.clone());
        }
        if is_same_machine(&self.net, &http).await? {
            return Err(ForwardError::SameMachine { port });
        }
        let failed = |error: std::io::Error| ForwardError::Failed(format!("Port {port} could not be forwarded: {error}"));
        let listener = bind(port).map_err(failed)?;
        let forward = Forward { environment: environment.into(), remote_port: port, local_port: listener.local_addr().map_err(failed)?.port() };
        listener.set_nonblocking(true).map_err(failed)?;
        let listener = TcpListener::from_std(listener).map_err(failed)?;
        let task = tokio::spawn(serve(self.net.clone(), http, listener, port));
        self.running.lock().unwrap().insert(key, Running { forward: forward.clone(), task });
        self.announce();
        Ok(forward)
    }

    /// Also ends the connections through it.
    pub fn stop(&self, environment: &str, port: u16) {
        self.running.lock().unwrap().remove(&(environment.to_owned(), port));
        self.announce();
    }

    pub fn stop_all(&self, environment: &str) {
        self.running.lock().unwrap().retain(|(owner, _), _| owner != environment);
        self.announce();
    }

    fn announce(&self) {
        let mut forwards: Vec<_> = self.running.lock().unwrap().values().map(|running| running.forward.clone()).collect();
        forwards.sort_by(|a, b| (&a.environment, a.remote_port).cmp(&(&b.environment, b.remote_port)));
        self.list.send_replace(forwards);
    }
}

fn is_served(address: SocketAddr) -> bool {
    claim(address).is_err_and(|error| error.kind() == std::io::ErrorKind::AddrInUse)
}

/// Prefers the same port. `localhost` can also mean `::1`, where another server would answer in
/// place of the forward, so such a port will not do.
fn bind(port: u16) -> std::io::Result<Listener> {
    let on = |port| Listener::bind((Ipv4Addr::LOCALHOST, port));
    let is_free = !is_served((Ipv6Addr::LOCALHOST, port).into()) && !is_served((Ipv6Addr::UNSPECIFIED, port).into());
    if is_free && let Ok(listener) = on(port) {
        return Ok(listener);
    }
    // Kept open until one fits, so that the system does not offer them again.
    let mut rejected = Vec::new();
    for _ in 0..ATTEMPTS {
        let listener = on(0)?;
        if !is_served((Ipv6Addr::LOCALHOST, listener.local_addr()?.port()).into()) {
            return Ok(listener);
        }
        rejected.push(listener);
    }
    Err(std::io::Error::new(std::io::ErrorKind::AddrInUse, "Every ephemeral port tried is already served over IPv6 here."))
}

/// Sends a random word through the environment to a listener here. It arrives only if both are
/// the same machine; only a refusal by the environment proves that they are not.
async fn is_same_machine(net: &Net, http: &Http) -> Result<bool, ForwardError> {
    let ticket = timeout(TICKET_LIMIT, http.media_ticket()).await.ok().and_then(Result::ok).ok_or(ForwardError::Unavailable)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.map_err(|_| ForwardError::Unavailable)?;
    let port = listener.local_addr().map_err(|_| ForwardError::Unavailable)?.port();
    let word = random_hex(16).into_bytes();
    let arrives = async {
        loop {
            let Ok((mut near, _)) = listener.accept().await else { continue };
            let mut found = vec![0; word.len()];
            if near.read_exact(&mut found).await.is_ok() && found == word {
                return;
            }
        }
    };
    let dial = async {
        match net.dial_port(&ticket, port).await {
            Err(DialError::Refused) => Ok(false),
            Err(DialError::Failed(_)) => Err(ForwardError::Unavailable),
            Ok(far) => {
                // Whoever answers or hangs up is a service elsewhere.
                timeout(PROBE_LIMIT, far.probe(&word)).await.map_err(|_| ForwardError::Unavailable)?;
                Ok(false)
            }
        }
    };
    tokio::select! {
        biased;
        () = arrives => Ok(true),
        answer = dial => answer,
    }
}

async fn serve(net: Net, http: Http, listener: TcpListener, port: u16) {
    let slots = Arc::new(Semaphore::new(CONNECTIONS));
    let mut connections = tokio::task::JoinSet::new();
    loop {
        while connections.try_join_next().is_some() {}
        let Ok((near, client)) = listener.accept().await else {
            // Too many open files, say. It must not spin.
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        // Closed at once: a page that hammers the port must not queue up.
        let Ok(slot) = slots.clone().try_acquire_owned() else { continue };
        let (net, http) = (net.clone(), http.clone());
        connections.spawn(async move {
            let _slot = slot;
            let _ = near.set_nodelay(true);
            if !is_own(&near, client).await {
                return;
            }
            if let Ok(Ok(ticket)) = timeout(TICKET_LIMIT, http.media_ticket()).await
                && let Ok(far) = net.dial_port(&ticket, port).await
            {
                far.join(near).await;
            }
        });
    }
}

/// A plain port cannot ask who connects, so other users of this machine are turned away, and so is
/// anybody the system does not name.
async fn is_own(near: &TcpStream, client: SocketAddr) -> bool {
    match near.local_addr() {
        Ok(listener) => owns(client, listener).await,
        Err(_) => false,
    }
}

/// Whether this user holds the end `client` of a connection within this machine to `listener`.
pub(super) async fn owns(client: SocketAddr, listener: SocketAddr) -> bool {
    #[cfg(target_os = "linux")]
    let owner = tokio::task::spawn_blocking(move || {
        let tables = ["/proc/net/tcp", "/proc/net/tcp6"].map(|table| std::fs::read_to_string(table).unwrap_or_default());
        owner_in_tables(&tables, client, listener)
    })
    .await
    .unwrap_or_default();
    #[cfg(target_os = "linux")]
    // SAFETY: it only reads this process's own user.
    return owner == Some(unsafe { libc::getuid() });
    #[cfg(windows)]
    {
        tokio::task::spawn_blocking(move || super::peer::same_user(client, listener)).await.ok().flatten() == Some(true)
    }
}

/// Finds the row whose own end is the client. Addresses are little-endian hexadecimal.
#[cfg(any(target_os = "linux", test))]
fn owner_in_tables(tables: &[String], client: SocketAddr, listener: SocketAddr) -> Option<u32> {
    let written = |end: SocketAddr| {
        let std::net::IpAddr::V4(ip) = end.ip().to_canonical() else { return [const { String::new() }; 2] };
        let ip = format!("{:08X}:{:04X}", u32::from_le_bytes(ip.octets()), end.port());
        [ip.clone(), format!("0000000000000000FFFF0000{ip}")]
    };
    let (client, listener) = (written(client), written(listener));
    tables.iter().flat_map(|table| table.lines().skip(1)).find_map(|line| {
        let mut fields = line.split_whitespace().skip(1);
        let (own, far, uid) = (fields.next()?, fields.next()?, fields.nth(4)?);
        (client.iter().any(|end| end == own) && listener.iter().any(|end| end == far)).then(|| uid.parse().ok())?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owner_is_that_of_the_clients_end() {
        let ends = |client: &str, listener: &str| (client.parse().unwrap(), listener.parse().unwrap());
        let (client, listener) = ends("127.0.0.1:40000", "127.0.0.1:3000");
        let row = |own: &str, far: &str, uid: u32| format!("   0: {own} {far} 01 00000000:00000000 00:00000000 00000000  {uid}        0 1 1 0\n");
        let table = format!("  sl  local_address rem_address\n{}{}", row("0100007F:0BB8", "0100007F:9C40", 7), row("0100007F:9C40", "0100007F:0BB8", 1000));
        assert_eq!(owner_in_tables(&[table.clone()], client, listener), Some(1000));
        assert_eq!(owner_in_tables(&[table], listener, client), Some(7));
        let six = format!("head\n{}", row("0000000000000000FFFF00000100007F:9C40", "0000000000000000FFFF00000100007F:0BB8", 5));
        assert_eq!(owner_in_tables(&[six], client, listener), Some(5));
    }

    #[tokio::test]
    async fn the_kernel_names_this_user_for_its_own_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (near, client) = listener.accept().await.unwrap();
        assert!(is_own(&near, client).await);
        // An SSH tunnel asks the other way round: who holds the listening end.
        assert!(owns(near.local_addr().unwrap(), client).await);
    }
}
