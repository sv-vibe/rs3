//! Which address of this machine other devices on the network can use.
use std::{env, net::Ipv4Addr};

/// Names the address for a machine where the guess is wrong.
const HOST_VARIABLE: &str = "RS3_DESKTOP_LAN_HOST";

/// The host name or address to give to other devices.
pub fn network_host() -> Option<String> {
    let chosen = env::var(HOST_VARIABLE).ok().map(|host| host.trim().to_owned()).filter(|host| !host.is_empty());
    chosen.or_else(|| {
        let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
        let addresses: Vec<_> = interfaces.iter().filter_map(|interface| if let std::net::IpAddr::V4(ip) = interface.ip() { Some((interface.name.as_str(), ip)) } else { None }).collect();
        pick(&addresses).map(|ip| ip.to_string())
    })
}

fn pick(addresses: &[(&str, Ipv4Addr)]) -> Option<Ipv4Addr> {
    let usable: Vec<_> = addresses.iter().filter(|(_, ip)| is_usable(*ip)).collect();
    // A container's isolated bridge can come before the network card.
    let real = |bridges: bool| usable.iter().find(move |(name, _)| !is_host_only(name) && (bridges || !name.starts_with("br-")));
    real(false).or_else(|| real(true)).or(usable.first()).map(|(_, ip)| *ip)
}

fn is_usable(ip: Ipv4Addr) -> bool {
    let is_reserved = matches!(ip.octets(), [198, 18..=19, ..] | [100, 64..=127, ..]);
    !(ip.is_loopback() || ip.is_link_local() || is_reserved)
}

/// Networks between this machine and its own virtual ones.
fn is_host_only(name: &str) -> bool {
    let is_container_bridge = name.strip_prefix("br-").is_some_and(|id| id.len() == 12 && id.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')));
    is_container_bridge
        || ["ipsec", "ppp", "tun", "tap", "wg", "docker", "veth", "virbr", "vmnet", "vboxnet", "VirtualBox", "VMware"].iter().any(|prefix| name.starts_with(prefix))
        || ["vEthernet (Default Switch)", "vEthernet (WSL)", "vEthernet (WSL (Hyper-V firewall))"].contains(&name)
}

#[test]
fn a_real_network_card_comes_before_virtual_ones() {
    let ip = |text: &str| text.parse::<Ipv4Addr>().unwrap();
    let pick = |found: &[(&str, &str)]| pick(&found.iter().map(|(name, address)| (*name, ip(address))).collect::<Vec<_>>());
    assert_eq!(pick(&[("lo", "127.0.0.1"), ("docker0", "172.17.0.1"), ("br-lan", "10.1.0.1"), ("eth0", "192.168.1.5")]), Some(ip("192.168.1.5")));
    assert_eq!(pick(&[("br-0123456789ab", "172.18.0.1"), ("br-lan", "10.1.0.1")]), Some(ip("10.1.0.1")));
    assert_eq!(pick(&[("tailscale0", "100.100.1.1"), ("eth0", "169.254.1.1")]), None);
    assert_eq!(pick(&[("wg0", "10.9.0.1")]), Some(ip("10.9.0.1")));
}
