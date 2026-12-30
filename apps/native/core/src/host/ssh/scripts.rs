//! The scripts that run on the remote machine. They are the original's, written by
//! `packaging/export-scripts.mjs` with stand-ins for the values filled in here.
use url::Url;

use super::SshError;
use crate::host::{bundle::Archive, single_quoted};

const LAUNCH: &str = include_str!("../scripts/ssh-launch.sh");
const PAIR: &str = include_str!("../scripts/ssh-pair.sh");
const UPLOAD: &str = include_str!("../scripts/ssh-upload.txt");
const STOP: &str = include_str!("../scripts/ssh-stop.sh");
const LOG: &str = include_str!("../scripts/ssh-log.sh");
const SHELL: &str = include_str!("../scripts/ssh-shell.txt");
const SHELL_PLAIN: &str = include_str!("../scripts/ssh-shell-plain.txt");

const VERSION: &str = "'0.0.0-rs3version'";
const BARE_VERSION: &str = "0.0.0-rs3version";
const UPLOAD_HASH: &str = "'0000rs3uploadsha256'";
const BARE_HASH: &str = "0000rs3uploadsha256";
/// The install script says this when it wants the server's archive from this app.
const UPLOAD_NEEDED: &str = "RS3_UPLOAD_NEEDED:";
const RELEASES: &str = "'http://rs3.release.base'";
const KEY: &str = "0000rs3statekey0";
const LAUNCHER: &str = "0000rs3launcherid";
const ARGUMENTS: &str = "0000rs3arguments";

/// Which server the remote machine should run, and where it may download it.
#[derive(Clone, Debug)]
pub struct Runtime {
    pub version: String,
    pub releases: String,
    /// Sent to a machine it can run on, which then downloads nothing.
    pub archive: Option<Archive>,
}

impl Runtime {
    /// The version names a folder that is removed and created again, so it must be exact.
    fn check(&self) -> Result<(), SshError> {
        let is_number = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()) && (part == "0" || !part.starts_with('0'));
        let (core, extra) = self.version.split_once('-').map_or((self.version.as_str(), None), |(core, extra)| (core, Some(extra)));
        let is_exact = matches!(core.split('.').count(), 3 | 4) && core.split('.').all(is_number)
            && extra.is_none_or(|extra| extra.split('.').all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')));
        if is_exact { Ok(()) } else { Err(SshError::Failed(format!("'{}' is not an exact rs3 version and cannot name a runtime directory.", self.version))) }
    }

    fn fill(&self, script: &str) -> Result<String, SshError> {
        self.check()?;
        let releases = self.releases.trim().trim_end_matches('/');
        let shown = format!("RS3_RELEASE_BASE_URL_SHOWN={RELEASES}");
        let shown_filled = format!("RS3_RELEASE_BASE_URL_SHOWN={}", single_quoted(&without_secrets(releases)));
        let hash = self.archive.as_ref().map_or("", |archive| archive.hash.as_str());
        Ok(script.replace(UPLOAD_HASH, &single_quoted(hash)).replace(&shown, &shown_filled).replace(RELEASES, &single_quoted(releases)).replace(VERSION, &single_quoted(&self.version)))
    }
}

/// An error on the remote machine names the address, which may hold a password.
fn without_secrets(address: &str) -> String {
    let Ok(mut url) = Url::parse(address) else { return address.into() };
    if !url.username().is_empty() {
        let _ = url.set_username("REDACTED");
    }
    if url.password().is_some() {
        let _ = url.set_password(Some("REDACTED"));
    }
    if url.query().is_some() {
        let names: Vec<_> = url.query_pairs().map(|(name, _)| name.into_owned()).collect();
        url.query_pairs_mut().clear().extend_pairs(names.iter().map(|name| (name, "REDACTED")));
    }
    url.into()
}

// Keep the generated scripts comparable with Electron. Tighten what they may
// download and which processes they may signal at the native adapter boundary.
fn checked(script: String) -> String {
    script
        .replace("pid_ours() {", concat!(include_str!("listener.sh"), "\npid_ours() {"))
        .replace(r#"pid_ours "${DEFAULT_RUNTIME_INFO%% *}""#, "owns_listener $DEFAULT_RUNTIME_INFO")
        .replace("curl -fsSL", "curl -q --proto '=https' -fsSL")
        .replace("wget -q", "wget --no-config --max-redirect=0 -q")
        .replace(r#"[ -n "$1" ] && kill -0"#, r#"case "$1" in ""|0*|*[!0-9]*) return 1 ;; esac
  kill -0"#)
        .replace(r#"*" serve --host 127.0.0.1 --port "[0-9]*) return 0 ;;"#, r#"*" serve --host 127.0.0.1 --port "[0-9]*" --base-dir $HOME/.rs3") return 0 ;;"#)
        .replace(r#"! ps -ww -o args= -p "$$" >/dev/null 2>&1"#, "return 1")
        .replace(r#"[ "$REMOTE_MANAGED" != "external" ] && managed_server_running"#, r#"[ "$REMOTE_MANAGED" = "managed" ] && managed_server_running"#)
        .replace(r#"    kill "$REMOTE_PID" 2>/dev/null || true
    wait_for_pid_exit"#, r#"    if managed_server_running "$REMOTE_PID"; then kill "$REMOTE_PID" 2>/dev/null || true; fi
    wait_for_pid_exit"#)
}

fn install(runtime: &Runtime, script: &str) -> Result<String, SshError> {
    let base = runtime.releases.trim();
    if !base.is_empty() && !Url::parse(base).is_ok_and(|url| {
        url.scheme() == "https" && url.username().is_empty() && url.password().is_none() && url.query().is_none() && url.fragment().is_none()
    }) {
        return Err(SshError::Failed("RS3_RELEASE_BASE_URL must be an HTTPS address without credentials, query or fragment.".into()));
    }
    runtime.fill(&checked(script.into()))
}

pub fn launch(runtime: &Runtime) -> Result<String, SshError> {
    install(runtime, LAUNCH)
}

pub fn pair(key: &str, runtime: &Runtime) -> Result<String, SshError> {
    install(runtime, &PAIR.replace(KEY, key))
}

/// Whether an install stopped because the server's archive has to be sent first.
pub fn wants_upload(error: &SshError) -> bool {
    matches!(error, SshError::Failed(text) if text.contains(UPLOAD_NEEDED))
}

/// A whole remote command that reads the archive.
pub fn upload(runtime: &Runtime) -> Result<String, SshError> {
    runtime.check()?;
    let hash = runtime.archive.as_ref().map_or("", |archive| archive.hash.as_str());
    Ok(UPLOAD.replace(BARE_HASH, hash).replace(BARE_VERSION, &runtime.version))
}

pub fn stop(key: &str, launcher: &str) -> String {
    checked(STOP.replace(KEY, key).replace(LAUNCHER, valid_launcher(launcher)))
}

pub fn log(key: &str) -> String {
    LOG.replace(KEY, key)
}

/// A whole remote command: starts the script's shell from the account's login shell, whose profile sets `PATH`.
pub fn login_shell(arguments: Option<(&str, &str)>) -> String {
    match arguments {
        None => SHELL_PLAIN.into(),
        Some((key, launcher)) => SHELL.replace(ARGUMENTS, format!("{key} {}", valid_launcher(launcher)).trim_end()),
    }
}

/// It becomes part of a command, so only what this app writes passes.
fn valid_launcher(launcher: &str) -> &str {
    if launcher.len() == 32 && launcher.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) { launcher } else { "" }
}

#[test]
fn filled_scripts_equal_the_originals() {
    let runtime = Runtime { version: "1.2.3-beta.1".into(), releases: "https://user:pass@mirror.lan/it's/rs3//".into(), archive: Some(Archive { path: "x".into(), hash: "ab".repeat(32) }) };
    let digest = |text: &str| crate::host::sha256(text.as_bytes());
    let expected = crate::host::expected("scripts");
    assert_eq!(digest(&runtime.fill(LAUNCH).unwrap()), expected["launch"]);
    assert_eq!(digest(&runtime.fill(&PAIR.replace(KEY, "00ff00ff00ff00ff")).unwrap()), expected["pair"]);
    assert_eq!(digest(&upload(&runtime).unwrap()), expected["upload"]);
    assert_eq!(digest(&STOP.replace(KEY, "00ff00ff00ff00ff").replace(LAUNCHER, "")), expected["stop"]);
    for version in ["1.2", "1.2.3/..", "01.2.3", "1.2.3-", "latest"] {
        assert!(launch(&Runtime { version: version.into(), releases: String::new(), archive: None }).is_err(), "{version}");
    }
}

#[test]
fn the_remote_installer_only_uses_authenticated_transport() {
    let runtime = |url: &str| Runtime { version: "1.2.3".into(), releases: url.into(), archive: None };
    for base in ["http://mirror.lan", "https://user:pass@mirror.lan", "https://mirror.lan/?key=value"] {
        assert!(launch(&runtime(base)).is_err());
    }
    let runtime = runtime("https://mirror.lan");
    assert!(launch(&runtime).unwrap().contains("owns_listener $DEFAULT_RUNTIME_INFO"));
    assert!(stop("00ff00ff00ff00ff", "").contains(r#"[ "$REMOTE_MANAGED" = "managed" ]"#));
    for script in [launch(&runtime).unwrap(), pair("00ff00ff00ff00ff", &runtime).unwrap()] {
        assert!(script.contains("--proto '=https'") && script.contains("--max-redirect=0"));
        assert!(script.contains("Checksum mismatch"));
    }
}
