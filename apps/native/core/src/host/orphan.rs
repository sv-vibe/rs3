//! Ends a server that a crashed app left behind, which would hold the data folder. The note names
//! both processes by number and start time, so a reused number is never taken for either. On
//! Windows a job object does this, see [`super::process::Job`].
use std::{fs, path::{Path, PathBuf}, time::Duration};

use serde::{Deserialize, Serialize};
use tokio::time::{Instant, sleep};

const NOTE: &str = "running.json";
const GRACE: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Known {
    pid: u32,
    /// As the system tells it; compared, never read.
    started: String,
}

#[derive(Serialize, Deserialize)]
struct Note {
    /// Start times count from here on Linux.
    boot: String,
    app: Known,
    server: Known,
}

/// Removes its note when dropped, which happens after the server has ended.
pub struct Noted(PathBuf);

impl Drop for Noted {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn boot() -> String {
    fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default().trim().into()
}

#[cfg(target_os = "linux")]
fn look(pid: u32) -> Option<Known> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The program's name is in parentheses and may hold anything.
    let fields: Vec<_> = stat[stat.rfind(')')? + 2..].split(' ').collect();
    // One that has ended but was not waited for holds nothing.
    (*fields.first()? != "Z").then_some(Known { pid, started: fields.get(19)?.to_string() })
}

#[cfg(all(unix, not(target_os = "linux")))]
fn look(pid: u32) -> Option<Known> {
    let output = std::process::Command::new("/bin/ps").args(["-o", "stat=", "-o", "lstart=", "-p", &pid.to_string()]).output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let (state, started) = text.trim().split_once(char::is_whitespace)?;
    (!state.starts_with('Z')).then_some(Known { pid, started: started.trim().into() })
}

#[cfg(not(unix))]
fn look(_: u32) -> Option<Known> {
    None
}

pub fn note(folder: &Path, server: u32) -> Option<Noted> {
    let note = Note { boot: boot(), app: look(std::process::id())?, server: look(server)? };
    let path = folder.join(NOTE);
    fs::write(&path, serde_json::to_vec(&note).ok()?).ok()?;
    Some(Noted(path))
}

#[cfg(target_os = "linux")]
pub(super) fn signal(pid: u32, signal: i32, verify: impl FnOnce() -> bool) -> bool {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    // Pin the process before checking its identity. A recycled PID must never get the signal.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        return false;
    }
    // SAFETY: pidfd_open returned a new descriptor, owned here until after the signal.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    verify() && unsafe { libc::syscall(libc::SYS_pidfd_send_signal, fd.as_raw_fd(), signal, std::ptr::null::<libc::siginfo_t>(), 0) == 0 }
}

/// Ends the server of an app that is gone.
pub async fn clear(folder: &Path) {
    let path = folder.join(NOTE);
    let Some(note) = fs::read(&path).ok().and_then(|bytes| serde_json::from_slice::<Note>(&bytes).ok()) else { return };
    let runs = |known: &Known| note.boot == boot() && look(known.pid).as_ref() == Some(known);
    if note.boot.is_empty() || runs(&note.app) {
        return;
    }
    #[cfg(target_os = "linux")]
    for sig in [libc::SIGTERM, libc::SIGKILL] {
        if !signal(note.server.pid, sig, || runs(&note.server)) {
            break;
        }
        let limit = Instant::now() + GRACE;
        while runs(&note.server) && Instant::now() < limit {
            sleep(Duration::from_millis(100)).await;
        }
    }
    let _ = (fs::remove_file(path), GRACE, Instant::now(), sleep);
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_the_server_of_a_gone_app_is_ended() {
        // Before Linux 5.3 there is no pidfd_open, and the server is left alone.
        let own = unsafe { libc::syscall(libc::SYS_pidfd_open, std::process::id(), 0) };
        if own < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOSYS) {
            return;
        }
        // SAFETY: pidfd_open returned a new descriptor that nothing else owns.
        drop(unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(own as i32) });
        let folder = std::env::temp_dir().join(format!("rs3-orphan-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let mut server = tokio::process::Command::new("sleep").arg("60").spawn().unwrap();
        let pid = server.id().unwrap();
        std::mem::forget(note(&folder, pid).unwrap());
        clear(&folder).await;
        assert!(server.try_wait().unwrap().is_none(), "its app still runs");

        let mut held: Note = serde_json::from_slice(&fs::read(folder.join(NOTE)).unwrap()).unwrap();
        held.app.started = "0".into();
        held.server.started = "0".into();
        fs::write(folder.join(NOTE), serde_json::to_vec(&held).unwrap()).unwrap();
        clear(&folder).await;
        assert!(server.try_wait().unwrap().is_none(), "its number names another process");

        held.server = look(pid).unwrap();
        fs::write(folder.join(NOTE), serde_json::to_vec(&held).unwrap()).unwrap();
        clear(&folder).await;
        assert!(server.try_wait().unwrap().is_some());
        fs::remove_dir_all(folder).unwrap();
    }
}
