use std::net::{IpAddr, Ipv4Addr};

use url::{Host, Url};

use super::Failure;

/// One address of an environment, and the stored credential it signs in with.
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub(super) base: Url,
    pub(super) credential: String,
}

impl Route {
    /// `credential` is the id under which pairing stored it, see [`Route::credential`].
    pub fn new(address: &str, credential: impl Into<String>) -> Result<Self, Failure> {
        Ok(Self { base: origin(address)?, credential: credential.into() })
    }

    pub fn address(&self) -> &str {
        self.base.as_str()
    }

    /// Whether uploads over it reach the server with no tunnel between, as far as its address tells.
    pub fn is_direct(&self) -> bool {
        reach(&self.base) != Reach::Public
    }

    pub fn is_loopback(&self) -> bool {
        reach(&self.base) == Reach::Loopback
    }

    pub fn credential(&self) -> &str {
        &self.credential
    }
}

pub(super) fn origin(address: &str) -> Result<Url, Failure> {
    let invalid = || Failure::Configuration("The environment address is invalid.".into());
    let mut url = Url::parse(address.trim()).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(invalid());
    }
    let _ = (url.set_username(""), url.set_password(None));
    url.set_path("/");
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Reach {
    Loopback,
    Lan,
    Vpn,
    Public,
}

pub(super) fn reach(url: &Url) -> Reach {
    let v4 = |ip: Ipv4Addr| {
        let [a, b, ..] = ip.octets();
        match (a, b) {
            (127, _) => Reach::Loopback,
            (100, 64..=127) => Reach::Vpn,
            _ if ip.is_private() || ip.is_link_local() => Reach::Lan,
            _ => Reach::Public,
        }
    };
    match url.host() {
        Some(Host::Ipv4(ip)) => v4(ip),
        Some(Host::Ipv6(ip)) => match IpAddr::V6(ip).to_canonical() {
            IpAddr::V4(ip) => v4(ip),
            IpAddr::V6(ip) if ip.is_loopback() => Reach::Loopback,
            IpAddr::V6(ip) if ip.is_unique_local() || ip.is_unicast_link_local() => Reach::Lan,
            IpAddr::V6(_) => Reach::Public,
        },
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            let within = |suffix: &str| name.ends_with(suffix);
            if name == "localhost" {
                Reach::Loopback
            } else if within(".ts.net") {
                Reach::Vpn
            } else if !name.contains('.') || within(".local") || within(".lan") || within(".home.arpa") {
                Reach::Lan
            } else {
                Reach::Public
            }
        }
        None => Reach::Public,
    }
}

/// These answer within a few seconds or are not there.
pub(super) fn is_nearby(url: &Url) -> bool {
    matches!(reach(url), Reach::Loopback | Reach::Lan)
}

/// Whether a credential paired at `paired` may be sent to `target`. Plain HTTP is allowed only
/// where pairing already exposed the credential to the same kind of network.
pub(super) fn may_send(paired: &Url, target: &Url) -> bool {
    if target.scheme() == "https" || paired == target {
        return true;
    }
    if paired.scheme() == "https" {
        return false;
    }
    match reach(paired) {
        Reach::Lan | Reach::Public => true,
        Reach::Loopback => reach(target) == Reach::Loopback,
        Reach::Vpn => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_credential_never_moves_to_a_more_exposed_network() {
        let may = |paired, target| may_send(&origin(paired).unwrap(), &origin(target).unwrap());
        assert!(!may("https://box.example", "http://box.example"));
        assert!(!may("https://10.0.0.5:3773", "http://10.0.0.5:3773"));
        assert!(!may("https://localhost", "http://localhost"));
        assert!(!may("http://127.0.0.1:3773", "http://10.0.0.5:3773"));
        assert!(!may("http://100.101.1.1:3773", "http://10.0.0.5:3773"));
        assert!(!may("http://box.tail.ts.net", "http://10.0.0.5"));
        assert!(may("http://127.0.0.1:4000", "http://localhost:5000"));
        assert!(may("http://10.0.0.5:3773", "http://box.lan:3773"));
        assert!(may("http://10.0.0.5:3773", "https://box.example"));
    }
}
