//! What Settings decides about a node group. Ports `packages/client-runtime/src/state/nodeGroup.ts`
//! and `parsePeerSshAddress` of the contracts.
use crate::store::{SavedEnvironment, Via};
use regex::Regex;
use rs3_wire::generated::{Group, NodeGroupNodeCheck, NodeGroupNodeCheckSignIn as SignIn, PeerLinkState};
use std::sync::LazyLock;

/// Creating a group, adding to it, or letting one in gives its agents full access.
pub const GIVES_ACCESS: [&str; 6] = ["access:write", "terminal:operate", "orchestration:read", "orchestration:operate", "settings:write", "source-control:write"];
pub const NAME_LIMIT: usize = 64;
pub const BAD_ADDRESS: &str = "Enter an SSH address such as user@host or user@host:22.";

#[derive(Clone, Debug, PartialEq)]
pub struct Host {
    pub username: Option<String>,
    pub host: String,
    pub port: Option<u16>,
}

/// `host`, `user@host` or `user@host:port`. No part can start with `-`, so none reads as an option.
pub fn parse(address: &str) -> Option<Host> {
    static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:([A-Za-z0-9._][A-Za-z0-9._-]*)@)?(?:\[([0-9A-Fa-f:.]+(?:%[A-Za-z0-9]+)?)\]|([A-Za-z0-9._][A-Za-z0-9._-]*))(?::([0-9]{1,5}))?$").expect("the pattern is fixed")
    });
    let address = address.trim();
    let found = ADDRESS.captures(address).filter(|_| address.len() <= 320)?;
    let part = |index: usize| found.get(index).map(|part| part.as_str().to_owned());
    let port = part(4).map(|port| port.parse::<u16>().ok().filter(|port| *port > 0));
    Some(Host { username: part(1), host: part(2).or(part(3))?, port: port.map_or(Some(None), |port| port.map(Some))? })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// Over the SSH that already works.
    Ready,
    /// Through this app's own connection to the node.
    App,
    /// The user compares the fingerprint, before anything is typed or run for that machine.
    Confirm,
    Password,
    Command,
}

pub fn next(check: &NodeGroupNodeCheck, via_app: bool, is_confirmed: bool) -> Step {
    let is_trusted = check.host_key.trusted;
    match check.sign_in {
        SignIn::Ready if is_trusted => Step::Ready,
        _ if via_app => Step::App,
        _ if !is_trusted && !is_confirmed => Step::Confirm,
        SignIn::Ready => Step::Ready,
        SignIn::Password => Step::Password,
        _ => Step::Command,
    }
}

/// Prints a machine's own fingerprint, to compare with the one shown.
pub fn fingerprint_command(host_key: &str) -> String {
    let kind = host_key.split(' ').next().unwrap_or_default();
    let name = ["ecdsa", "rsa"].into_iter().find(|name| kind.contains(name)).unwrap_or("ed25519");
    format!("ssh-keygen -lf /etc/ssh/ssh_host_{name}_key.pub")
}

fn normal(host: &str) -> String {
    host.to_lowercase().trim_start_matches('[').trim_end_matches(']').trim_end_matches('.').to_owned()
}

fn is_loopback(host: &str) -> bool {
    host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|address| address.is_loopback())
}

/// Where the machine is reached: its SSH target first, then the hosts of its other addresses.
fn hosts(environment: &SavedEnvironment) -> Vec<Host> {
    let ssh = match &environment.via {
        Some(Via::Ssh(target)) => Some(Host { username: target.username.clone(), host: normal(&target.hostname), port: target.port }),
        _ => None,
    };
    let direct = environment.routes.iter().filter_map(|route| Some(Host { username: None, host: normal(url::Url::parse(&route.address).ok()?.host_str()?), port: None }));
    ssh.into_iter().chain(direct).filter(|host| !is_loopback(&host.host)).collect()
}

/// The SSH address another machine can try for this one, if this app knows any.
pub fn suggested(environment: &SavedEnvironment) -> Option<String> {
    let Host { username, host, port } = hosts(environment).into_iter().next()?;
    let host = if host.contains(':') { format!("[{host}]") } else { host };
    let address = format!("{}{host}{}", username.map(|name| format!("{name}@")).unwrap_or_default(), port.map(|port| format!(":{port}")).unwrap_or_default());
    parse(&address).map(|_| address)
}

/// Whether a typed address names this machine. An alias proves nothing.
pub fn is_at(environment: &SavedEnvironment, address: &str) -> bool {
    let Some(typed) = parse(address) else { return false };
    let name = normal(&typed.host);
    hosts(environment).iter().any(|host| host.host == name && (host.username.is_none() || typed.username.is_none() || host.username == typed.username))
}

/// One direction between two members that fails, or that has its own address.
#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    pub from: String,
    pub to: String,
    pub address: String,
    pub has_own_address: bool,
    pub failing: Option<PeerLinkState>,
}

/// The pairs a user can act on, failing ones first.
pub fn pairs(group: &Group) -> Vec<Pair> {
    let failing = group.failing_pairs.iter().map(|pair| Pair {
        from: pair.from.clone(),
        to: pair.to.clone(),
        address: pair.link.address.clone(),
        has_own_address: group.pair_addresses.iter().any(|own| own.from == pair.from && own.to == pair.to),
        failing: Some(pair.link.clone()),
    });
    let own = group.pair_addresses.iter().filter(|own| !group.failing_pairs.iter().any(|pair| pair.from == own.from && pair.to == own.to));
    failing.chain(own.map(|own| Pair { from: own.from.clone(), to: own.to.clone(), address: own.address.clone(), has_own_address: true, failing: None })).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn saved(via: serde_json::Value, routes: &[&str]) -> SavedEnvironment {
        let routes: Vec<_> = routes.iter().map(|address| json!({ "address": address, "credential": "c" })).collect();
        let via = match via {
            serde_json::Value::Null => None,
            target => Some(Via::Ssh(serde_json::from_value(target).unwrap())),
        };
        let mut saved: SavedEnvironment = serde_json::from_value(json!({ "id": "a", "label": "a", "routes": routes })).unwrap();
        saved.via = via;
        saved
    }

    #[test]
    fn addresses_read_as_on_the_server() {
        let read = |address: &str| parse(address).map(|host| (host.username.unwrap_or_default(), host.host, host.port.unwrap_or_default()));
        let of = |name: &str, host: &str, port: u16| Some((name.to_owned(), host.to_owned(), port));
        assert_eq!(read(" dev@node2:2222 "), of("dev", "node2", 2222));
        assert_eq!(read("[fe80::1%eth0]:22"), of("", "fe80::1%eth0", 22));
        for bad in ["", "-oProxyCommand=x", "a@-b", "fe80::1", "node:0", "node:70000", "ssh://node", "a b"] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_connected_machine_is_known_by_its_address_but_not_by_loopback() {
        let direct = saved(json!(null), &["http://127.0.0.1:3773/", "http://Node2.lab:3773/"]);
        assert_eq!(suggested(&direct).as_deref(), Some("node2.lab"));
        assert!(is_at(&direct, "dev@node2.lab.") && !is_at(&direct, "node2") && !is_at(&direct, "127.0.0.1"));
        let tunnel = saved(json!({ "alias": "gpu", "hostname": "10.0.0.2", "username": "dev", "port": 2222 }), &["http://127.0.0.1:41000/"]);
        assert_eq!(suggested(&tunnel).as_deref(), Some("dev@10.0.0.2:2222"));
        assert!(is_at(&tunnel, "10.0.0.2") && !is_at(&tunnel, "root@10.0.0.2"));
        assert_eq!(suggested(&saved(json!(null), &["http://[::1]:3773/"])), None);
    }

    #[test]
    fn an_unknown_host_key_is_confirmed_before_a_password() {
        let check = |sign_in: &str, trusted: bool| serde_json::from_value::<NodeGroupNodeCheck>(json!({ "address": "a", "signIn": sign_in, "command": null, "hostKey": { "key": "k", "fingerprint": "f", "trusted": trusted } })).unwrap();
        assert_eq!(next(&check("password", false), false, false), Step::Confirm);
        assert_eq!(next(&check("password", false), false, true), Step::Password);
        assert_eq!(next(&check("ready", false), false, false), Step::Confirm);
        assert_eq!(next(&check("password", false), true, false), Step::App);
        assert_eq!(next(&check("ready", true), true, false), Step::Ready);
        assert_eq!(next(&check("command", true), false, false), Step::Command);
    }

    #[test]
    #[ignore = "generate RS3_NODES_CASES with conformance/nodes.mjs"]
    fn nodes_match_web() {
        let cases: serde_json::Value = serde_json::from_slice(&std::fs::read(std::env::var("RS3_NODES_CASES").unwrap()).unwrap()).unwrap();
        let all = |name: &str| cases[name].as_array().unwrap().iter();
        for case in all("addresses") {
            let parsed = parse(case["address"].as_str().unwrap()).map(|Host { username, host, port }| json!({ "username": username, "host": host, "port": port }));
            assert_eq!(json!(parsed), case["parsed"], "{case}");
        }
        for case in all("machines") {
            let machine = &case["machine"];
            // The first route of a tunnel is the tunnel itself.
            let tunnel = (!machine["ssh"].is_null()).then_some("http://127.0.0.1:41000/");
            let routes: Vec<&str> = tunnel.into_iter().chain(machine["addresses"].as_array().unwrap().iter().filter_map(|address| address.as_str())).collect();
            let saved = saved(machine["ssh"].clone(), &routes);
            assert_eq!(json!(suggested(&saved)), case["suggested"], "{case}");
            assert_eq!(is_at(&saved, case["address"].as_str().unwrap()), case["isAt"] == true, "{case}");
        }
        for case in all("steps") {
            let step = next(&serde_json::from_value(case["check"].clone()).unwrap(), case["viaApp"] == true, case["confirmed"] == true);
            assert_eq!(json!(format!("{step:?}").to_lowercase()), case["step"], "{case}");
        }
        for case in all("fingerprints") {
            assert_eq!(json!(fingerprint_command(case["key"].as_str().unwrap())), case["command"], "{case}");
        }
        for case in all("groups") {
            let pairs: Vec<_> = pairs(&serde_json::from_value(case["group"].clone()).unwrap()).into_iter().map(|pair| {
                json!({ "from": pair.from, "to": pair.to, "address": pair.address, "ownAddress": pair.has_own_address, "failing": pair.failing })
            }).collect();
            assert_eq!(json!(pairs), case["pairs"], "{case}");
        }
    }
}
