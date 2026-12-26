//! Runs the system's own `ssh`, so its configuration, agent and keys all work.
use std::{env, path::Path, time::Duration};

use tokio::process::Command;

use super::SshTarget;
use crate::host::{process::{self, Output, RunError}, sha256, single_quoted};

/// Set for `ssh` when it asks this program for the password. See [`answer`].
const SECRET_VARIABLE: &str = "RS3_NATIVE_SSH_SECRET";
const ERROR_LIMIT: usize = 4000;

/// How `ssh` may sign in. Without a secret it must not ask, so a locked key fails at once.
#[derive(Clone, Default)]
pub(super) struct Auth {
    pub secret: Option<String>,
}

/// Prints the password if `ssh` started this program to ask for it. Call it first in `main` and
/// end if it returns true.
pub fn answer() -> bool {
    let Ok(secret) = env::var(SECRET_VARIABLE) else { return false };
    println!("{secret}");
    true
}

fn is_auth_failure_text(text: &str) -> bool {
    let text = text.to_lowercase();
    let denied = text.split("permission denied (").skip(1).any(|rest| {
        let methods = rest.split(')').next().unwrap_or_default();
        ["publickey", "password", "keyboard-interactive", "hostbased", "gssapi-with-mic"].iter().any(|method| methods.starts_with(method))
    });
    denied || text.contains("authentication failed") || text.contains("too many authentication failures")
}

#[derive(Clone, Debug, PartialEq)]
pub enum SshError {
    /// `ssh` could not sign in with what it has.
    Auth(String),
    /// The user closed the password prompt.
    Cancelled,
    Failed(String),
}

impl SshError {
    pub(super) fn new(text: String) -> Self {
        if is_auth_failure_text(&text) { Self::Auth(text) } else { Self::Failed(text) }
    }

    /// No account password helps where the local agent refuses to sign.
    pub(super) fn is_agent_refusal(&self) -> bool {
        matches!(self, Self::Auth(text) if text.contains("sign_and_send_pubkey: signing failed") && (text.contains("from agent") || text.contains("agent refused operation") || text.contains("communication with agent failed")))
    }
}

impl std::fmt::Display for SshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Auth(text) | Self::Failed(text) => f.write_str(text),
            Self::Cancelled => f.write_str("SSH authentication was cancelled."),
        }
    }
}

pub(super) fn destination(target: &SshTarget) -> Result<String, SshError> {
    let host = [&target.alias, &target.hostname].into_iter().map(|name| name.trim()).find(|name| !name.is_empty());
    let host = host.ok_or_else(|| SshError::Failed("SSH target is missing its alias/hostname.".into()))?;
    Ok(target.username.as_ref().map_or(host.to_owned(), |user| format!("{user}@{host}")))
}

/// Names what is behind one connection on the remote machine, see `remoteStateKey`.
pub(super) fn state_key(target: &SshTarget) -> String {
    let port = target.port.map(|port| port.to_string()).unwrap_or_default();
    let key = [&target.alias, &target.hostname, target.username.as_deref().unwrap_or_default(), &port].join("\0");
    sha256(key.as_bytes())[..16].to_owned()
}

/// `ssh` with the options every use shares.
pub(super) fn ssh(target: &SshTarget, auth: &Auth) -> Command {
    let mut command = process::command(if cfg!(windows) { "ssh.exe" } else { "ssh" });
    command.args(["-o", if auth.secret.is_some() { "BatchMode=no" } else { "BatchMode=yes" }]);
    // A host's own RemoteCommand or RequestTTY must not take over.
    command.args(["-o", "ConnectTimeout=10", "-o", "RemoteCommand=none", "-o", "RequestTTY=no"]);
    if let Some(port) = target.port {
        command.args(["-p", &port.to_string()]);
    }
    if let (Some(secret), Ok(program)) = (&auth.secret, env::current_exe()) {
        // Windows would cut an unquoted path at its first space.
        let program = if cfg!(windows) { format!("\"{}\"", program.display()).into() } else { program.into_os_string() };
        command.env("SSH_ASKPASS", program).env("SSH_ASKPASS_REQUIRE", "force").env(SECRET_VARIABLE, secret);
        if cfg!(unix) && env::var_os("DISPLAY").is_none() {
            // Older versions ask nobody without one.
            command.env("DISPLAY", "rs3");
        }
    }
    command.args(["-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3"]);
    command
}

/// Reaches a connection the user has signed in to in a terminal, and nothing else.
pub(super) fn shared_connection(path: &str) -> [String; 6] {
    ["-F".into(), "none".into(), "-o".into(), format!("ControlPath={path}"), "-o".into(), "ProxyCommand=false".into()]
}

pub(super) struct Remote<'a> {
    pub options: Vec<String>,
    pub command: Vec<&'a str>,
    pub script: Option<String>,
    pub limit: Duration,
}

pub(super) async fn run(target: &SshTarget, auth: &Auth, remote: Remote<'_>) -> Result<String, SshError> {
    let destination = destination(target)?;
    let mut command = ssh(target, auth);
    command.args(&remote.options).arg("--").arg(&destination).args(&remote.command);
    let limit = remote.limit;
    let output = process::run(command, remote.script.map(String::into_bytes), limit).await;
    answered(target, &destination, limit, output)
}

/// Sends a file to a command on the remote machine.
pub(super) async fn send(target: &SshTarget, auth: &Auth, shell: &str, file: &Path, limit: Duration) -> Result<String, SshError> {
    let destination = destination(target)?;
    let mut command = ssh(target, auth);
    command.arg("--").arg(&destination).arg(shell);
    let input = tokio::fs::File::open(file).await.map_err(|error| SshError::Failed(format!("Could not read the server for other computers at {}: {error}", file.display())))?;
    let output = process::run_with(command, Some(input), limit).await;
    answered(target, &destination, limit, output)
}

fn answered(target: &SshTarget, destination: &str, limit: Duration, output: Result<Output, RunError>) -> Result<String, SshError> {
    match output {
        Ok(Output { code: Some(0), stdout, .. }) => Ok(String::from_utf8_lossy(&stdout).into_owned()),
        Ok(output) => Err(explain(target, destination, &output)),
        Err(RunError::Late(output)) => Err(SshError::Failed(late(limit, &output))),
        Err(RunError::Start(error)) => Err(SshError::Failed(format!("ssh could not be started: {error}"))),
    }
}

fn late(limit: Duration, output: &Output) -> String {
    let said = shorten(&redact(&String::from_utf8_lossy(&output.stderr)));
    let said = said.trim();
    format!("SSH command timed out after {}s.{}", limit.as_secs(), if said.is_empty() { String::new() } else { format!("\n{said}") })
}

fn explain(target: &SshTarget, destination: &str, output: &Output) -> SshError {
    let (stderr, stdout) = (String::from_utf8_lossy(&output.stderr), redact(&String::from_utf8_lossy(&output.stdout)));
    if let Some(text) = host_key_problem(target, destination, &stderr) {
        return SshError::Failed(text);
    }
    let said = [stderr.trim(), stdout.trim()].into_iter().find(|said| !said.is_empty()).map(shorten);
    let code = output.code.map_or("a signal".into(), |code| format!("exit {code}"));
    SshError::new(said.unwrap_or_else(|| format!("SSH command failed for {destination} ({code}).")))
}

/// `ssh` may not ask about an unknown or changed key here, so the user checks it in a terminal.
fn host_key_problem(target: &SshTarget, destination: &str, stderr: &str) -> Option<String> {
    if !stderr.contains("Host key verification failed") {
        return None;
    }
    let port = target.port.map(|port| format!(" -p {port}")).unwrap_or_default();
    let dashes = if destination.starts_with('-') { " --" } else { "" };
    let command = format!("ssh{port}{dashes} {}", terminal_word(destination));
    let advice = if stderr.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") {
        format!("The host key for {destination} has changed since it was trusted. Only if you expect this change, remove the old key with the `ssh-keygen -R` command in the output below, run `{command}` in a terminal, check that the new host key fingerprint is the one you expect, then try again.")
    } else {
        format!("SSH could not verify the host key for {destination}. Run `{command}` in a terminal, check that the host key fingerprint is the one you expect, then try again.")
    };
    Some(format!("{advice}\n\n{}", stderr.trim()))
}

fn terminal_word(word: &str) -> String {
    let is_plain = word.chars().all(|char| char.is_ascii_alphanumeric() || "_@%+=:,./-".contains(char));
    match is_plain {
        true => word.into(),
        false if cfg!(windows) => format!("\"{word}\""),
        false => single_quoted(word),
    }
}

/// Hides pairing codes a failed command may have printed.
fn redact(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((at, name)) = ["access_token", "bearerToken", "credential", "pairingToken", "token"].iter().filter_map(|name| Some((rest.find(&format!("\"{name}\""))?, name.len() + 2))).min() {
        let (before, value) = rest.split_at(at + name);
        out.push_str(before);
        let quoted = value.trim_start().strip_prefix(':').map(str::trim_start).and_then(|value| value.strip_prefix('"'));
        rest = match quoted.and_then(|value| value.split_once('"')) {
            Some((_, after)) => {
                out.push_str(":\"[redacted]\"");
                after
            }
            None => value,
        };
    }
    out + rest
}

fn shorten(text: &str) -> String {
    match text.char_indices().nth(ERROR_LIMIT) {
        Some((end, _)) => format!("{}\n[truncated]", &text[..end]),
        None => text.into(),
    }
}

/// The first value of each key `ssh -G` prints.
fn setting<'a>(output: &'a str, key: &str) -> Option<&'a str> {
    output.lines().filter_map(|line| line.trim().split_once(char::is_whitespace)).find(|(name, _)| *name == key).map(|(_, value)| value.trim())
}

pub(super) fn parse_resolved(alias: &str, output: &str) -> SshTarget {
    SshTarget {
        alias: alias.into(),
        hostname: setting(output, "hostname").unwrap_or(alias).into(),
        username: setting(output, "user").map(Into::into),
        port: setting(output, "port").and_then(|port| port.parse().ok()),
    }
}

/// What the user's configuration makes of a target. What the user typed wins.
pub(super) async fn resolve(target: &SshTarget) -> Result<SshTarget, SshError> {
    let alias = [&target.alias, &target.hostname].into_iter().map(|name| name.trim()).find(|name| !name.is_empty());
    let alias = alias.ok_or_else(|| SshError::Failed("SSH host alias is required.".into()))?;
    let bare = SshTarget { alias: alias.into(), hostname: alias.into(), username: None, port: None };
    let resolved = match look_up(&bare).await {
        Some(output) => parse_resolved(alias, &output),
        None => bare,
    };
    Ok(SshTarget { username: target.username.clone().or(resolved.username), port: target.port.or(resolved.port), ..resolved })
}

async fn look_up(target: &SshTarget) -> Option<String> {
    let remote = Remote { options: vec!["-G".into()], command: vec![], script: None, limit: Duration::from_secs(60) };
    run(target, &Auth::default(), remote).await.ok()
}

/// The socket of a connection the user has open in a terminal.
pub(super) async fn live_connection(target: &SshTarget) -> Option<String> {
    let path = setting(&look_up(target).await?, "controlpath").filter(|path| *path != "none")?.to_owned();
    let options = shared_connection(&path).into_iter().chain(["-O".into(), "check".into()]).collect();
    run(target, &Auth::default(), Remote { options, command: vec![], script: None, limit: Duration::from_secs(60) }).await.ok()?;
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resolved_target_reads_as_in_the_original() {
        for case in crate::host::expected("resolved").as_array().unwrap() {
            let text = |name: &str| case[1][name].as_str().map(str::to_owned);
            let expected = SshTarget { alias: text("alias").unwrap(), hostname: text("hostname").unwrap(), username: text("username"), port: case[1]["port"].as_u64().map(|port| port as u16) };
            assert_eq!(parse_resolved("dev", case[0].as_str().unwrap()), expected);
        }
    }

    #[test]
    fn only_a_refused_sign_in_asks_for_a_password() {
        assert!(matches!(SshError::new("me@box: Permission denied (publickey,password).".into()), SshError::Auth(_)));
        assert!(matches!(SshError::new("sh: ./x: Permission denied (13)".into()), SshError::Failed(_)));
        assert!(SshError::new("sign_and_send_pubkey: signing failed for ED25519 \"k\" from agent: agent refused operation\nPermission denied (publickey).".into()).is_agent_refusal());
    }

    #[test]
    fn a_failure_never_shows_a_pairing_code() {
        assert_eq!(redact(r#"{"credential": "ABC", "x":1} "token":"T""#), r#"{"credential":"[redacted]", "x":1} "token":"[redacted]""#);
    }
}
