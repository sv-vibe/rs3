//! One running app per data folder. A second one hands its links to the first and ends.
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    sync::mpsc::{Receiver, channel},
    thread,
    time::{Duration, Instant},
};

/// An app that is closing still stops its servers, so a new one waits for it.
const PATIENCE: Duration = Duration::from_secs(12);
const LIMIT: u64 = 64 * 1024;

/// Holds the folder. Dropping it lets the next app start.
pub struct Instance {
    _lock: File,
    /// The links of apps started later. An empty list asks only for the window.
    pub calls: Receiver<Vec<String>>,
}

/// `None` if a running app took the links over. May block for a moment.
pub fn claim(folder: &Path, links: &[String]) -> Option<Instance> {
    let mut directory = fs::DirBuilder::new();
    directory.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut directory, 0o700);
    directory.create(folder).ok()?;
    let lock = File::options().create(true).truncate(false).write(true).open(folder.join("instance.lock")).ok()?;
    let started = Instant::now();
    loop {
        if lock.try_lock().is_ok() {
            break;
        }
        if hand_over(folder, links).is_ok() {
            return None;
        }
        if started.elapsed() > PATIENCE {
            eprintln!("rs3 is already running but does not answer.");
            return None;
        }
        thread::sleep(Duration::from_millis(100));
    }
    let (sender, calls) = channel();
    let listens = listen(folder, move |links| sender.send(links).is_ok());
    if let Err(error) = listens {
        eprintln!("links of other apps cannot be received: {error}");
    }
    Some(Instance { _lock: lock, calls })
}

fn read(stream: impl Read) -> Option<Vec<String>> {
    let mut text = String::new();
    stream.take(LIMIT).read_to_string(&mut text).ok()?;
    serde_json::from_str(&text).ok()
}

#[cfg(unix)]
fn hand_over(folder: &Path, links: &[String]) -> io::Result<()> {
    let mut stream = std::os::unix::net::UnixStream::connect(folder.join("instance.sock"))?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.write_all(&serde_json::to_vec(links)?)?;
    stream.shutdown(std::net::Shutdown::Write)?;
    // An app that is about to end closes without a word.
    stream.read_exact(&mut [0; 2])
}

#[cfg(unix)]
fn listen(folder: &Path, mut receive: impl FnMut(Vec<String>) -> bool + Send + 'static) -> io::Result<()> {
    let path = folder.join("instance.sock");
    let _ = fs::remove_file(&path);
    let listener = std::os::unix::net::UnixListener::bind(&path)?;
    fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            if let Some(links) = read(&stream) {
                if !receive(links) {
                    return;
                }
                let _ = stream.write_all(b"ok");
            }
        }
    });
    Ok(())
}

/// Only this user and administrators may open it, which is how Windows makes pipes.
#[cfg(windows)]
fn pipe(folder: &Path) -> String {
    format!(r"\\.\pipe\rs3-native-{}", &super::sha256(folder.to_string_lossy().to_lowercase().as_bytes())[..32])
}

#[cfg(windows)]
fn hand_over(folder: &Path, links: &[String]) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt as _;
    // The other end may learn who we are, but not act as us.
    let mut stream = File::options().read(true).write(true).security_qos_flags(windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION).open(pipe(folder))?;
    // Anybody can take the name first, and a link may hold a pairing code.
    if super::peer::owns_pipe(&stream) != Some(true) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "another user holds the pipe"));
    }
    let mut text = serde_json::to_vec(links)?;
    // A pipe has no end of its own while both sides are open.
    text.push(0);
    stream.write_all(&text)?;
    stream.read_exact(&mut [0; 2])
}

#[cfg(windows)]
fn listen(folder: &Path, mut receive: impl FnMut(Vec<String>) -> bool + Send + 'static) -> io::Result<()> {
    use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::windows::named_pipe::ServerOptions, time::timeout};
    let name = pipe(folder);
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let mut next = {
        let _inside = runtime.enter();
        // Nobody else may have taken the name.
        ServerOptions::new().first_pipe_instance(true).create(&name)?
    };
    thread::spawn(move || {
        runtime.block_on(async move {
            loop {
                if next.connect().await.is_err() {
                    return;
                }
                let Ok(replacement) = ServerOptions::new().create(&name) else { return };
                let mut stream = std::mem::replace(&mut next, replacement);
                let mut text = Vec::new();
                let reading = async {
                    loop {
                        match stream.read_u8().await {
                            Ok(0) | Err(_) => return,
                            Ok(byte) if (text.len() as u64) < LIMIT => text.push(byte),
                            Ok(_) => return,
                        }
                    }
                };
                let _ = timeout(Duration::from_secs(2), reading).await;
                if let Some(links) = read(&text[..]) {
                    if !receive(links) {
                        return;
                    }
                    let _ = stream.write_all(b"ok").await;
                    let _ = stream.flush().await;
                }
            }
        });
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_app_hands_its_links_to_the_first() {
        let folder = std::env::temp_dir().join(format!("rs3-instance-{}", std::process::id()));
        let first = claim(&folder, &[]).unwrap();
        assert!(claim(&folder, &["rs3-native://new".into()]).is_none());
        assert_eq!(first.calls.recv_timeout(Duration::from_secs(1)).unwrap(), ["rs3-native://new"]);
        drop(first);
        assert!(claim(&folder, &[]).is_some());
        fs::remove_dir_all(folder).unwrap();
    }
}
