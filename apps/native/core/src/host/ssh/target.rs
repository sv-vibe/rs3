//! Reads and writes targets the way people do.
use std::fmt;

use super::{Host, SshTarget};

impl SshTarget {
    /// From a form. `host` may also be `user@host:port`, `[::1]:22` or an `ssh://` address.
    pub fn parse(host: &str, username: &str, port: &str) -> Result<Self, String> {
        let missing = || "SSH host or alias is required.".to_owned();
        let host = host.trim();
        let address = host.get(..6).filter(|scheme| scheme.eq_ignore_ascii_case("ssh://")).map(|_| host[6..].trim_end_matches('/'));
        let mut hostname = address.unwrap_or(host);
        let mut username = Some(username.trim().to_owned()).filter(|name| !name.is_empty());
        if let Some((name, rest)) = hostname.rsplit_once('@').filter(|(name, _)| !name.is_empty()) {
            hostname = rest.trim();
            let name = if address.is_some() { decode(name.trim()) } else { name.trim().to_owned() };
            username = username.or(Some(name).filter(|name| !name.is_empty()));
        }
        let is_number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
        let mut inline = None;
        if let Some((inside, rest)) = hostname.strip_prefix('[').and_then(|rest| rest.split_once(']')) {
            match rest.strip_prefix(':') {
                Some(port) if is_number(port) => (hostname, inline) = (inside.trim(), Some(port)),
                None if rest.is_empty() => hostname = inside.trim(),
                _ => {}
            }
        } else if let Some((name, port)) = hostname.split_once(':').filter(|(_, port)| is_number(port)) {
            (hostname, inline) = (name.trim(), Some(port));
        }
        if hostname.is_empty() {
            return Err(missing());
        }
        let port = Some(port.trim()).filter(|port| !port.is_empty()).or(inline);
        let port = port.map(|port| port.parse::<u16>().ok().filter(|&port| port > 0).ok_or("SSH port must be between 1 and 65535.")).transpose()?;
        Ok(Self { alias: hostname.into(), hostname: hostname.into(), username, port })
    }
}

fn decode(name: &str) -> String {
    url::form_urlencoded::parse(name.replace('+', "%2B").as_bytes()).next().map(|(name, _)| name.into_owned()).unwrap_or_default()
}

fn write(f: &mut fmt::Formatter<'_>, hostname: &str, username: Option<&str>, port: Option<u16>) -> fmt::Result {
    if let Some(name) = username {
        write!(f, "{name}@")?;
    }
    match port {
        Some(port) if hostname.contains(':') => write!(f, "[{hostname}]:{port}"),
        Some(port) => write!(f, "{hostname}:{port}"),
        None => f.write_str(hostname),
    }
}

impl fmt::Display for SshTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write(f, &self.hostname, self.username.as_deref(), self.port)
    }
}

impl fmt::Display for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write(f, &self.hostname, None, self.port)
    }
}

/// Those whose alias starts with what was typed, then those that contain it.
pub fn matching<'a>(hosts: &'a [Host], typed: &str) -> Vec<&'a Host> {
    let typed = typed.trim().to_lowercase();
    let starts = |host: &&Host| host.alias.to_lowercase().starts_with(&typed);
    let contains = |host: &&Host| !starts(host) && (host.alias.to_lowercase().contains(&typed) || host.hostname.to_lowercase().contains(&typed));
    hosts.iter().filter(starts).chain(hosts.iter().filter(contains)).collect()
}

#[test]
fn typed_targets_read_as_in_the_original() {
    let read = |host: &str, user: &str, port: &str| SshTarget::parse(host, user, port).map(|target| (target.alias, target.username, target.port));
    let of = |host: &str, user: Option<&str>, port| Ok((host.to_owned(), user.map(str::to_owned), port));
    assert_eq!(read(" me@box:2222 ", "", ""), of("box", Some("me"), Some(2222)));
    assert_eq!(read("me@box:2222", "root", "22"), of("box", Some("root"), Some(22)));
    assert_eq!(read("SSH://a%40b@[::1]:22/", "", ""), of("::1", Some("a@b"), Some(22)));
    assert_eq!(read("fe80::1", "", ""), of("fe80::1", None, None));
    assert!(read("me@", "", "").is_err());
    assert!(read("box", "", "0").is_err());
    assert!(read("box", "", "x").is_err());
    assert!(read("box:70000", "", "").is_err());
}
