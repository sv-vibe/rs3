//! The server inside a WSL distribution: which ones there are, installing the Linux server that
//! comes with the app, starting it, and what paths are called on either side. Follows
//! `apps/desktop/src/wsl`.
use std::{
    collections::HashSet,
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::json;
use tokio::process::Command;

use super::{process::{self, Output, RunError}, server::{Blocked, Launch}, single_quoted};

const LIST_LIMIT: Duration = Duration::from_secs(8);
const PROBE_LIMIT: Duration = Duration::from_secs(10);
const ADDRESS_LIMIT: Duration = Duration::from_secs(5);
const INSTALL_LIMIT: Duration = Duration::from_secs(120);
const PRUNE_LIMIT: Duration = Duration::from_secs(30);
const REMOVE_LIMIT: Duration = Duration::from_secs(15);

const INSTALL: &str = include_str!("scripts/wsl-install.sh");
const STAGE: &str = include_str!("scripts/wsl-stage.sh");
const PRUNE: &str = include_str!("scripts/wsl-prune.sh");
const PROBE: &str = include_str!("scripts/wsl-probe.sh");
const SYSTEM_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// Windows passes a variable on to Linux only if `WSLENV` names it.
const FORWARDED: [&str; 26] = [
    "OPENAI_API_KEY", "ANTHROPIC_API_KEY", "DO_NOT_TRACK", "RS3_OTEL_SDK_DISABLED", "OTEL_SDK_DISABLED",
    "RS3_OTLP_HEADERS", "RS3_OTLP_PROTOCOL", "RS3_OTLP_TRACES_URL", "RS3_OTLP_METRICS_URL", "RS3_OTLP_LOGS_URL",
    "OTEL_EXPORTER_OTLP_ENDPOINT", "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT", "OTEL_EXPORTER_OTLP_METRICS_ENDPOINT",
    "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT", "OTEL_EXPORTER_OTLP_HEADERS", "OTEL_EXPORTER_OTLP_TRACES_HEADERS",
    "OTEL_EXPORTER_OTLP_METRICS_HEADERS", "OTEL_EXPORTER_OTLP_LOGS_HEADERS", "OTEL_EXPORTER_OTLP_PROTOCOL",
    "OTEL_EXPORTER_OTLP_TRACES_PROTOCOL", "OTEL_EXPORTER_OTLP_METRICS_PROTOCOL", "OTEL_EXPORTER_OTLP_LOGS_PROTOCOL",
    "OTEL_TRACES_EXPORTER", "OTEL_METRICS_EXPORTER", "OTEL_LOGS_EXPORTER", "OTEL_RESOURCE_ATTRIBUTES",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Distro {
    pub name: String,
    pub is_default: bool,
    pub version: u8,
}

/// Where a server runs in WSL and what is installed there.
#[derive(Clone, Debug)]
pub struct Wsl {
    program: OsString,
    /// `None` is the default distribution.
    pub distro: Option<String>,
    /// The Linux server's archive, with its SHA-256 beside it.
    pub archive: Option<PathBuf>,
}

/// Whether WSL is installed. Without it, `wsl.exe` would offer to install it, so ask this before
/// anything else here.
#[cfg(windows)]
pub fn is_available() -> bool {
    use windows_sys::Win32::{Foundation::ERROR_SUCCESS, System::Registry::{HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegOpenKeyExW}};
    let can_open = |key: &str| {
        let key: Vec<u16> = key.encode_utf16().chain([0]).collect();
        let mut opened = std::ptr::null_mut();
        // SAFETY: `key` ends in zero and `opened` is closed once.
        unsafe {
            let is_open = RegOpenKeyExW(HKEY_LOCAL_MACHINE, key.as_ptr(), 0, KEY_READ, &mut opened) == ERROR_SUCCESS;
            if is_open {
                RegCloseKey(opened);
            }
            is_open
        }
    };
    let services = r"SYSTEM\CurrentControlSet\Services";
    let program = Path::new(&env::var_os("WINDIR").unwrap_or("C:\\Windows".into())).join("System32").join("wsl.exe");
    // An account that may not read the services learns nothing from them.
    program.exists() && (!can_open(services) || ["WSLService", "LxssManager"].iter().any(|service| can_open(&format!(r"{services}\{service}"))))
}

#[cfg(not(windows))]
pub fn is_available() -> bool {
    false
}

struct Probed {
    path: String,
    home: Option<String>,
}

impl Wsl {
    pub fn new(distro: Option<String>, archive: Option<PathBuf>) -> Self {
        Self { program: "wsl.exe".into(), distro, archive }
    }

    fn command(&self, distro: Option<&str>) -> Command {
        let mut command = process::command(&self.program);
        command.args(distro.iter().flat_map(|name| ["-d", name]));
        command
    }

    pub async fn distros(&self) -> Result<Vec<Distro>, String> {
        let mut command = self.command(None);
        command.args(["--list", "--verbose"]);
        match process::run(command, None, LIST_LIMIT).await {
            Ok(Output { code: Some(0), stdout, .. }) => Ok(parse_distros(&stdout)),
            Ok(output) => Err(format!("wsl.exe --list --verbose exited with code {}", output.code.unwrap_or(-1))),
            Err(RunError::Late(_)) => Err("wsl.exe --list --verbose timed out".into()),
            Err(RunError::Start(error)) => Err(format!("Failed to run wsl.exe --list --verbose: {error}")),
        }
    }

    /// The home folder of the distribution's user, such as `/home/me`.
    pub async fn home(&self) -> Option<String> {
        let mut command = self.command(self.distro.as_deref());
        command.args(["--", "sh", "-c", r#"printf "%s" "$(getent passwd "$(id -un)" | cut -d: -f6)""#]);
        let home = self.said(command, ADDRESS_LIMIT).await?;
        home.starts_with('/').then_some(home)
    }

    /// What a Windows path is called inside.
    pub async fn linux_path(&self, distro: Option<&str>, path: &str) -> Option<String> {
        let mut command = self.command(distro);
        // Its shell would expand `$` in a folder's name, and it eats backslashes itself.
        command.args(["--exec", "wslpath", "-u", &path.replace('\\', "/")]);
        self.said(command, PROBE_LIMIT).await
    }

    async fn said(&self, command: Command, limit: Duration) -> Option<String> {
        let output = process::run(command, None, limit).await.ok().filter(|output| output.code == Some(0))?;
        let said = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        (!said.is_empty()).then_some(said)
    }

    async fn shell(&self, distro: &str, script: &str, limit: Duration) -> Result<Output, RunError> {
        let mut command = self.command(Some(distro));
        command.args(["--exec", "sh", "-s"]);
        process::run(command, Some(script.as_bytes().to_vec()), limit).await
    }

    /// The address of the distribution on this machine. Its ports on this machine's own address
    /// are not always passed on.
    async fn address(&self, distro: &str) -> String {
        let mut command = self.command(Some(distro));
        command.args(["--", "sh", "-c", "hostname -I"]);
        let said = self.said(command, ADDRESS_LIMIT).await.unwrap_or_default();
        let found = said.split_whitespace().find_map(|part| part.parse::<std::net::Ipv4Addr>().ok());
        let own = if_addrs::get_if_addrs().unwrap_or_default();
        match found {
            // It shares this machine's network.
            Some(address) if own.iter().any(|interface| interface.ip() == address) => "127.0.0.1".into(),
            Some(address) => address.to_string(),
            None => "127.0.0.1".into(),
        }
    }

    /// Everything a login there would have on its `PATH`, where the agents' programs are.
    async fn probe(&self, distro: &str) -> Result<Probed, String> {
        let output = self.shell(distro, PROBE, PROBE_LIMIT).await.map_err(|error| match error {
            RunError::Late(_) => "WSL backend preflight timed out while probing for the login shell. WSL may be slow to start; retry, or check that the distro is healthy.",
            RunError::Start(_) => "WSL backend preflight could not start wsl.exe to probe for the login shell. Check that WSL is installed and the distro is accessible.",
        })?;
        let said = String::from_utf8_lossy(&output.stdout).into_owned();
        let path = path_field(&said, "resolvedPath").ok_or("WSL login-shell PATH could not be resolved during backend preflight.")?;
        Ok(Probed { path, home: path_field(&said, "rs3Home") })
    }

    /// Installs the server unless it is there, and returns its folder.
    async fn install(&self, distro: &str, archive: &Path, hash: &str, home: Option<&str>) -> Result<String, String> {
        let id = format!("sha256-{hash}");
        let run = async |script: String| match self.shell(distro, &script, INSTALL_LIMIT).await {
            Ok(Output { code: Some(0), stdout, .. }) => Ok(String::from_utf8_lossy(&stdout).into_owned()),
            Ok(output) => Err(format!("WSL runtime installation failed (exit {}): {}", output.code.unwrap_or(-1), end_of(&output))),
            Err(RunError::Late(_)) => Err("WSL runtime installation timed out. Check that the distro has free disk space, then retry.".into()),
            Err(RunError::Start(_)) => Err("WSL runtime installation lost communication with wsl.exe. Retry, or check that the distro is healthy.".into()),
        };
        let root = |said: &str| path_field(said, "runtimeRoot").ok_or_else(|| "WSL runtime installation completed without reporting its cache path.".to_owned());
        if let Some(inside) = self.linux_path(Some(distro), &archive.to_string_lossy()).await {
            return root(&run(install_script(&inside, &id, hash, home)).await?);
        }
        // Without its drives mounted, the archive has to go in through a pipe.
        let staged = run(stage_script(&id, home)).await?;
        if let Some(root) = path_field(&staged, "runtimeRoot") {
            return Ok(root);
        }
        let stage = path_field(&staged, "archiveStage").ok_or_else(|| format!("wslpath conversion failed for {}, and the distro did not provide a directory to copy the runtime archive into.", archive.display()))?;
        let inside = format!("{stage}/runtime.tar.gz");
        let copied = async {
            let bytes = tokio::fs::read(archive).await.map_err(|error| format!("Could not read the WSL runtime archive at {}: {error}", archive.display()))?;
            let mut command = self.command(Some(distro));
            command.args(["--exec", "dd", &format!("of={inside}"), "bs=65536"]);
            match process::run(command, Some(bytes), INSTALL_LIMIT).await {
                Ok(Output { code: Some(0), .. }) => root(&run(install_script(&inside, &id, hash, home)).await?),
                Ok(output) => Err(format!("Could not copy the WSL runtime archive into the distro (exit {}): {}", output.code.unwrap_or(-1), end_of(&output))),
                Err(_) => Err("Could not copy the WSL runtime archive into the distro.".into()),
            }
        }
        .await;
        let _ = self.shell(distro, &format!("rm -rf {}", single_quoted(&stage)), REMOVE_LIMIT).await;
        copied
    }

    pub(super) async fn launch(&self) -> Result<Launch, Blocked> {
        let blocked = |reason: String, is_final| Blocked { reason, is_final };
        if self.program == "wsl.exe" && !is_available() {
            return Err(blocked("WSL is not available on this system".into(), false));
        }
        let installed = self.distros().await.map_err(|error| blocked(format!("Unable to list WSL distributions: {error}"), false))?;
        let distro = match &self.distro {
            Some(wanted) => installed.iter().find(|known| known.name.eq_ignore_ascii_case(wanted)),
            None => installed.iter().find(|known| known.is_default),
        };
        let distro = distro.map(|distro| distro.name.clone()).ok_or_else(|| {
            blocked(
                match &self.distro {
                    Some(wanted) => format!("WSL distro is not installed: {wanted}"),
                    None if installed.is_empty() => "WSL has no installed distributions".into(),
                    None => "WSL has no default distribution".into(),
                },
                true,
            )
        })?;
        let archive = self.archive.as_ref().ok_or_else(|| blocked("WSL support is missing from this rs3 build. Install a build that includes WSL support.".into(), true))?;
        let hash = tokio::fs::read_to_string(archive.with_added_extension("sha256")).await.unwrap_or_default().trim().to_lowercase();
        if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(blocked("WSL support is damaged in this rs3 build. Reinstall the package to replace this build.".into(), true));
        }
        let Probed { path, home } = self.probe(&distro).await.map_err(|reason| blocked(reason, false))?;
        let root = self.install(&distro, archive, &hash, home.as_deref()).await.map_err(|reason| blocked(format!("WSL runtime unavailable: {reason}"), false))?;
        let host = self.address(&distro).await;
        let mut command = self.command(Some(&distro));
        // Older versions set SHELL to the program they run.
        command.args(["--cd", "~", "--exec", "env", "-u", "SHELL", &format!("PATH={SYSTEM_PATH}:{path}")]);
        command.args(home.iter().map(|home| format!("RS3_HOME={home}")));
        command.args([&format!("{root}/rs3"), "--bootstrap-fd", "0"]).env_remove("RS3_HOME");
        let forwarded: Vec<_> = FORWARDED.into_iter().filter(|name| env::var_os(name).is_some_and(|value| !value.is_empty())).collect();
        if let Some(names) = merged_names(env::var("WSLENV").ok().as_deref(), &forwarded) {
            command.env("WSLENV", names);
        }
        let (this, id) = (self.clone(), format!("sha256-{hash}"));
        tokio::spawn(async move {
            // Another app may be starting an older one right now, which the script checks for.
            let _ = this.shell(&distro, &prune_script(&id, home.as_deref()), PRUNE_LIMIT).await;
        });
        // Without `rs3Home` it uses the distribution's own, never one on a Windows drive.
        Ok(Launch { command, bootstrap: json!({ "host": "0.0.0.0" }), host })
    }
}

fn end_of(output: &Output) -> String {
    let said = [&output.stdout[..], &output.stderr[..]].concat();
    let said = String::from_utf8_lossy(&said).trim().to_owned();
    let start = said.char_indices().rev().nth(499).map_or(0, |(at, _)| at);
    if said.is_empty() { "no stderr captured".into() } else { said[start..].into() }
}

fn path_field(said: &str, name: &str) -> Option<String> {
    let value = said.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))?.trim_end_matches('\r');
    value.starts_with('/').then(|| value.to_owned())
}

fn merged_names(existing: Option<&str>, added: &[&str]) -> Option<String> {
    let existing = existing.unwrap_or_default().trim();
    let known: HashSet<&str> = existing.split(':').filter_map(|entry| entry.trim().split('/').next()).collect();
    let parts: Vec<&str> = [existing].into_iter().chain(added.iter().copied().filter(|name| !known.contains(name))).filter(|part| !part.is_empty()).collect();
    (!parts.is_empty()).then(|| parts.join(":"))
}

fn fill(script: &str, id: &str, home: Option<&str>) -> String {
    let id: String = id.chars().map(|char| if char.is_ascii_alphanumeric() || "._-".contains(char) { char } else { '_' }).collect();
    let parent = home.map_or(r#"runtime_parent="$HOME/.rs3/wsl-runtime""#.into(), |home| format!("runtime_parent={}", single_quoted(&format!("{home}/wsl-runtime"))));
    script.replace("runtime_parent='/0000rs3home/wsl-runtime'", &parent).replace("0000rs3runtimeid", &id)
}

fn install_script(archive: &str, id: &str, hash: &str, home: Option<&str>) -> String {
    fill(INSTALL, id, home).replace("'/0000rs3archive'", &single_quoted(archive)).replace("0000rs3sha256", hash)
}

fn stage_script(id: &str, home: Option<&str>) -> String {
    fill(STAGE, id, home)
}

fn prune_script(id: &str, home: Option<&str>) -> String {
    fill(PRUNE, id, home)
}

fn parse_distros(output: &[u8]) -> Vec<Distro> {
    let odd_zeros = output.iter().take(80).skip(1).step_by(2).filter(|&&byte| byte == 0).count();
    let text = if output.starts_with(&[0xff, 0xfe]) || odd_zeros > 10 {
        String::from_utf16_lossy(&output.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect::<Vec<_>>())
    } else {
        String::from_utf8_lossy(output).into_owned()
    };
    let lines = text.trim_start_matches('\u{feff}').lines().filter(|line| !line.trim().is_empty()).skip(1);
    lines
        .filter_map(|line| {
            let (is_default, line) = line.strip_prefix('*').map_or((false, line), |line| (true, line));
            // One space may be part of a name.
            let mut fields = line.trim().split("  ").map(str::trim).filter(|field| !field.is_empty());
            let (name, _, version) = (fields.next()?, fields.next()?, fields.next()?);
            let version = version.parse().ok().filter(|version| matches!(version, 1 | 2))?;
            Some(Distro { name: name.into(), is_default, version })
        })
        .collect()
}

/// Splits `\\wsl.localhost\Name\home\me` into the distribution and `/home/me`.
pub fn from_unc(path: &str) -> Option<(String, String)> {
    let rest = path.strip_prefix(r"\\")?;
    let (server, rest) = rest.split_once('\\')?;
    if !["wsl.localhost", "wsl$"].contains(&server.to_lowercase().as_str()) {
        return None;
    }
    let (distro, rest) = rest.split_once('\\').unwrap_or((rest, ""));
    is_distro_name(distro).then(|| (distro.to_owned(), format!("/{}", rest.split('\\').filter(|part| !part.is_empty()).collect::<Vec<_>>().join("/"))))
}

/// What Windows calls a path inside a distribution.
pub fn to_unc(distro: &str, path: &str) -> String {
    format!(r"\\wsl.localhost\{distro}{}", path.replace('/', r"\"))
}

fn is_distro_name(name: &str) -> bool {
    let is_plain = |char: char| char.is_ascii_alphanumeric() || "_.-".contains(char);
    // Dots alone would be a step in the path.
    !matches!(name, "." | "..") && name.starts_with(is_plain) && name.ends_with(is_plain) && name.chars().all(|char| is_plain(char) || char == ' ')
}

/// Where a folder picker for `distro` opens: at a path typed so far, or in its home folders.
pub fn picker_start(typed: Option<&str>, distro: &str, home: Option<&str>) -> String {
    let homes = to_unc(distro, "/home");
    let typed = typed.unwrap_or_default().trim();
    let below = |rest: &str| home.map_or_else(|| format!(r"{homes}\{}", rest.replace('/', r"\")), |home| to_unc(distro, &format!("{home}/{rest}")));
    match typed {
        "~" => home.map_or(homes.clone(), |home| to_unc(distro, home)),
        _ if typed.starts_with(r"\\") => typed.into(),
        _ if typed.starts_with("~/") => below(&typed[2..]),
        _ if typed.starts_with('/') => to_unc(distro, typed),
        _ => homes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{expected, sha256};

    #[test]
    fn filled_scripts_equal_the_originals() {
        let expected = expected("scripts");
        assert_eq!(sha256(install_script("/mnt/c/a 'b'/x.tar.gz", "sha256-ab/c", "abc", None).as_bytes()), expected["wslInstall"]);
        assert_eq!(sha256(stage_script("sha256-abc", Some("/srv/it's")).as_bytes()), expected["wslStage"]);
        assert_eq!(sha256(prune_script("sha256-abc", Some("/srv/x")).as_bytes()), expected["wslPrune"]);
    }

    #[test]
    fn distributions_and_paths_read_as_in_the_original() {
        let list = expected("distroList");
        let text = list[0].as_str().unwrap();
        let rows = |value: &serde_json::Value| value.as_array().unwrap().iter().map(|row| Distro { name: row["name"].as_str().unwrap().into(), is_default: row["isDefault"] == true, version: row["version"].as_u64().unwrap() as u8 }).collect::<Vec<_>>();
        assert_eq!(parse_distros(text.as_bytes()), rows(&list[1]));
        let wide: Vec<u8> = [0xfeff].into_iter().chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect();
        assert_eq!(parse_distros(&wide), rows(&list[2]));
        for case in expected("uncDistro").as_array().unwrap() {
            // The original trims before one of the two answers only.
            let both = case[1].as_str().zip(case[2].as_str()).map(|(distro, path)| (distro.to_owned(), path.to_owned()));
            assert_eq!(from_unc(case[0].as_str().unwrap()), both, "{}", case[0]);
        }
        for case in expected("picks").as_array().unwrap() {
            assert_eq!(picker_start(case[0].as_str(), "Ubuntu", Some("/home/me")), case[1]);
            assert_eq!(picker_start(case[0].as_str(), "Debian", None), case[2]);
        }
    }

    #[test]
    fn variables_already_passed_on_are_not_named_twice() {
        assert_eq!(merged_names(Some("A/p::B"), &["B", "C"]).unwrap(), "A/p::B:C");
        assert_eq!(merged_names(None, &[]), None);
    }

    /// Runs everything but `wsl.exe` itself, which a script stands in for.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_server_is_installed_and_started_through_wsl() {
        use std::{fs, os::unix::fs::PermissionsExt as _};
        let folder = std::env::temp_dir().join(format!("rs3 wsl {}", std::process::id()));
        fs::create_dir_all(folder.join("rs3-linux")).unwrap();
        let program = |path: PathBuf, text: &str| {
            fs::write(&path, text).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        };
        program(folder.join("rs3-linux/rs3"), "#!/bin/sh\necho \"rs3 $*\"\n");
        let wsl = folder.join("wsl");
        let fake = format!("#!/bin/sh\nexport HOME='{0}/home' PATH='{0}/bin:/usr/bin:/bin'\nunset RS3_HOME\nif [ \"$1\" = --list ]; then printf '  NAME  STATE  VERSION\\n* Deb  Running  2\\n'; exit; fi\n[ \"$2\" = Deb ] || exit 9\nshift 2\n[ \"$1\" = --cd ] && shift 2\nshift\nexec \"$@\"\n", folder.display());
        program(wsl.clone(), &fake);
        fs::create_dir_all(folder.join("home")).unwrap();
        fs::create_dir_all(folder.join("bin")).unwrap();
        let archive = folder.join("wsl-runtime.tar.gz");
        let packed = std::process::Command::new("tar").args(["-czf"]).arg(&archive).arg("-C").arg(&folder).arg("rs3-linux").status().unwrap();
        assert!(packed.success());
        fs::write(folder.join("wsl-runtime.tar.gz.sha256"), sha256(&fs::read(&archive).unwrap())).unwrap();
        // First through a pipe, as there is no `wslpath`, then from the installed copy.
        for _ in 0..2 {
            let wsl = Wsl { program: wsl.clone().into(), distro: None, archive: Some(archive.clone()) };
            let launch = wsl.launch().await.map_err(|blocked| blocked.reason).unwrap();
            let output = process::run(launch.command, None, Duration::from_secs(10)).await.unwrap();
            assert_eq!(String::from_utf8_lossy(&output.stdout), "rs3 --bootstrap-fd 0\n");
        }
        assert!(folder.join("home/.rs3/wsl-runtime/current/rs3").exists());
        fs::remove_dir_all(folder).unwrap();
    }
}
