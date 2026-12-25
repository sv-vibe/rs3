//! One running app for each data directory. A later start hands over to the first and ends.
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, BufRead as _, BufReader, Read as _, Write as _},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::Path,
    thread,
    time::{Duration, Instant},
};

use super::files::{create_private_dir, replace};

/// The first app may still be starting, or closing.
const PATIENCE: Duration = Duration::from_secs(5);
const ANSWER: Duration = Duration::from_secs(1);

pub enum Claim {
    /// This is the only running app. `later` gets a call for every start after it.
    First(Instance),
    /// The running app was asked to show itself.
    HandedOver,
}

/// Released by the system when the process ends, however that happens.
pub struct Instance {
    _lock: File,
}

/// `message` reaches the app that already runs, as the argument of its `later`.
pub fn claim(directory: &Path, message: &str, later: impl Fn(String) + Send + 'static) -> io::Result<Claim> {
    create_private_dir(directory)?;
    let lock = OpenOptions::new().create(true).truncate(false).write(true).open(directory.join("instance.lock"))?;
    let address = directory.join("instance");
    let started = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => {
                // A failure here only costs later starts their hand-over.
                if let Err(error) = listen(&address, later) {
                    eprintln!("later starts cannot raise this window: {error}");
                }
                return Ok(Claim::First(Instance { _lock: lock }));
            }
            Err(TryLockError::Error(error)) => return Err(error),
            Err(TryLockError::WouldBlock) if hand_over(&address, message).is_ok() => return Ok(Claim::HandedOver),
            Err(TryLockError::WouldBlock) if started.elapsed() < PATIENCE => thread::sleep(Duration::from_millis(50)),
            Err(TryLockError::WouldBlock) => return Err(io::Error::new(io::ErrorKind::TimedOut, "rs3 is already running but does not answer.")),
        }
    }
}

/// Loopback works the same on every system. The secret, readable only by this user, keeps other
/// users of the machine out.
fn listen(address: &Path, later: impl Fn(String) + Send + 'static) -> io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let secret = uuid::Uuid::new_v4().to_string();
    let text = format!("{}\n{secret}\n", listener.local_addr()?.port());
    replace(address, &address.with_extension("tmp"), text.as_bytes(), false)?;
    thread::Builder::new().name("instance".into()).spawn(move || {
        for stream in listener.incoming() {
            // Out of file handles, most likely. Must not spin.
            let Ok(mut stream) = stream else { thread::sleep(ANSWER); continue };
            let _ = stream.set_read_timeout(Some(ANSWER));
            let Ok(reader) = stream.try_clone() else { continue };
            let mut lines = BufReader::new(reader.take(4096)).lines().map_while(Result::ok);
            if lines.next().as_deref() == Some(secret.as_str()) {
                later(lines.next().unwrap_or_default());
                let _ = stream.write_all(b"ok\n");
            }
        }
    })?;
    Ok(())
}

fn hand_over(address: &Path, message: &str) -> io::Result<()> {
    let text = fs::read_to_string(address)?;
    let stale = || io::Error::from(io::ErrorKind::InvalidData);
    let (port, secret) = text.split_once('\n').ok_or_else(stale)?;
    let port: u16 = port.parse().map_err(|_| stale())?;
    let mut stream = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), ANSWER)?;
    stream.set_read_timeout(Some(ANSWER))?;
    stream.write_all(format!("{}\n{}\n", secret.trim(), message.replace('\n', " ")).as_bytes())?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer)?;
    if answer == "ok\n" { Ok(()) } else { Err(stale()) }
}
