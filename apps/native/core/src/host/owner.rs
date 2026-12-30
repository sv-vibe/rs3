//! Another server that already uses the data folder. The server itself guards the folder and ends
//! with a code of its own; this only says whose it is, and takes it back from one that yields.
use std::{fs, path::{Path, PathBuf}, time::Duration};

use serde::Deserialize;
use tokio::time::{Instant, sleep};


#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Owner {
    pub pid: u32,
    pub port: u16,
    #[serde(default)]
    pub service_managed: bool,
    #[serde(default)]
    pub server_version: Option<String>,
}

fn is_alive(pid: u32) -> bool {
    #[cfg(unix)]
    // SAFETY: signal 0 only asks whether the process exists.
    return pid > 0 && (unsafe { libc::kill(pid as i32, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM));
    #[cfg(windows)]
    // SAFETY: the handle is closed again, and only if it was opened.
    unsafe {
        use windows_sys::Win32::{Foundation::{CloseHandle, WAIT_TIMEOUT}, System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject}};
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        let alive = !handle.is_null() && WaitForSingleObject(handle, 0) == WAIT_TIMEOUT;
        if !handle.is_null() {
            CloseHandle(handle);
        }
        alive
    }
}

/// Only meaningful once the folder is known to be in use: the number alone may be reused.
pub fn owner(home: &Path) -> Option<Owner> {
    let note = fs::read(home.join("userdata/server-runtime.json")).ok()?;
    serde_json::from_slice::<Owner>(&note).ok().filter(|owner| is_alive(owner.pid))
}

pub fn explain(owner: Option<&Owner>, home: &Path) -> String {
    let home = home.display();
    let Some(owner) = owner else {
        return format!(
            "Another rs3 server, such as the background service, is using this data directory, or an older background service is set up for it. Stop that server. To reinstall the background service, use the rs3 CLI already installed on this machine and pass `--base-dir \"{home}\"` to each command. Then try again."
        );
    };
    let version = owner.server_version.as_ref().map(|version| format!(", version {version}")).unwrap_or_default();
    let which = format!("PID {}, port {}{version}", owner.pid, owner.port);
    if owner.service_managed {
        return format!("The rs3 background service is using this rs3 home ({which}). Stop it with `rs3 service uninstall --base-dir \"{home}\"` and try again. You can also pair with the running server.");
    }
    format!(
        "Another rs3 server (for example `rs3 serve`, or one started over SSH) is using this rs3 home ({which}). If a rs3 app on another machine started it over SSH, that app restarts it: remove or disconnect that SSH environment there, or quit that app. Then stop the server, and try again. You can also pair with the running server."
    )
}

/// Orders `1.2.3-beta.4` as far as release numbers go; a version that does not parse is never older.
fn is_newer(left: &str, right: &str) -> bool {
    let parts = |version: &str| -> Option<(Vec<u64>, bool, Vec<u64>)> {
        let (core, pre) = version.split_once('-').map_or((version, None), |(core, pre)| (core, Some(pre)));
        let core: Option<Vec<u64>> = core.split('.').map(|part| part.parse().ok()).collect();
        Some((core?, pre.is_none(), pre.unwrap_or_default().split('.').filter_map(|part| part.parse().ok()).collect()))
    };
    match (parts(left), parts(right)) {
        (Some(left), Some(right)) => left > right,
        _ => true,
    }
}

/// Takes the folder back from a server that an rs3 app on another machine started over SSH. That
/// app's launch script then waits for the lock file held here and adopts this app's server.
pub struct Reclaimed {
    lock: PathBuf,
}

impl Drop for Reclaimed {
    fn drop(&mut self) {
        if fs::read_to_string(&self.lock).is_ok_and(|text| text.trim() == std::process::id().to_string()) {
            let _ = fs::remove_file(&self.lock);
        }
    }
}

pub async fn reclaim(home: &Path, version: &str) -> Option<Reclaimed> {
    let held = owner(home)?;
    if held.service_managed || held.server_version.as_deref().is_none_or(|theirs| is_newer(theirs, version)) || !is_started_over_ssh(home, &held) {
        return None;
    }
    let lock = home.join("ssh-launch/.launch.lock");
    let limit = Instant::now() + Duration::from_secs(10);
    let reclaimed = loop {
        let mut options = fs::OpenOptions::new();
        if let Ok(mut file) = options.write(true).create_new(true).open(&lock) {
            use std::io::Write;
            writeln!(file, "{}", std::process::id()).ok()?;
            break Reclaimed { lock };
        }
        if Instant::now() > limit {
            return None;
        }
        sleep(Duration::from_millis(250)).await;
    };
    // A launch that held the lock may have replaced that server.
    #[cfg(target_os = "linux")]
    if !super::orphan::signal(held.pid, libc::SIGTERM, || owner(home).is_some_and(|now| now.pid == held.pid && !now.service_managed && now.port == held.port && is_started_over_ssh(home, &now))) {
        return None;
    }
    Some(reclaimed)
}

fn is_started_over_ssh(home: &Path, owner: &Owner) -> bool {
    let read = |path: PathBuf| fs::read_to_string(path).unwrap_or_default().trim().to_owned();
    let Ok(launches) = fs::read_dir(home.join("ssh-launch")) else { return false };
    let recorded = launches.flatten().any(|entry| read(entry.path().join("managed")) == "managed" && read(entry.path().join("pid")) == owner.pid.to_string());
    if !recorded {
        return false;
    }
    let Ok(args) = fs::read(format!("/proc/{}/cmdline", owner.pid)) else { return false };
    let mut args = args.strip_suffix(&[0]).unwrap_or(&args).split(|byte| *byte == 0).rev();
    let port = owner.port.to_string();
    let expected = ["--base-dir", &port, "--port", "127.0.0.1", "--host", "serve"];
    args.next() == Some(home.as_os_str().as_encoded_bytes()) && args.take(6).eq(expected.map(str::as_bytes))
}

#[test]
fn a_newer_server_keeps_the_folder() {
    assert!(is_newer("0.2.0", "0.1.17") && is_newer("0.1.17.1", "0.1.17") && is_newer("0.1.18", "0.1.17.2") && is_newer("0.1.17", "0.1.17-beta.2") && is_newer("0.1.17-beta.10", "0.1.17-beta.9") && is_newer("odd", "0.1.0"));
    assert!(!is_newer("0.1.17", "0.1.17") && !is_newer("0.1.9", "0.1.10"));
}
