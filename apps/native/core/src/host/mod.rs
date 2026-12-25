//! What the desktop app does for servers: it starts the bundled one and those in WSL, tunnels to
//! others over SSH, and forwards their ports. No user interface and no saved state of its own.
pub mod bundle;
mod desk;
pub mod electron;
pub mod exposure;
pub mod forward;
pub mod instance;
pub mod links;
mod migration;
mod orphan;
mod owner;
#[cfg(windows)]
mod peer;
mod process;
pub mod server;
pub mod ssh;
pub mod wsl;

pub use bundle::Bundle;
pub use desk::{Desk, News};
pub use migration::Progress;
pub use server::{Server, Status, Trouble};

use std::net::SocketAddr;

use ring::{digest, hmac, rand::{SecureRandom, SystemRandom}};
use tokio::net::TcpSocket;

/// Takes the address for a moment, to see whether it is free. It must not listen there: Windows
/// would ask the user to let the app through the firewall.
fn claim(address: SocketAddr) -> std::io::Result<()> {
    let socket = if address.is_ipv4() { TcpSocket::new_v4() } else { TcpSocket::new_v6() }?;
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    socket.bind(address)
}

/// One word for a POSIX shell.
fn single_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn sha256(bytes: &[u8]) -> String {
    hex(digest::digest(&digest::SHA256, bytes).as_ref())
}

fn sign(secret: &str, text: &str) -> String {
    hex(hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes()), text.as_bytes()).as_ref())
}

pub(crate) fn random_hex(bytes: usize) -> String {
    let mut random = vec![0; bytes];
    SystemRandom::new().fill(&mut random).expect("the system has no random numbers");
    hex(&random)
}

/// What the original desktop app answers, written by `packaging/export-scripts.mjs`.
#[cfg(test)]
fn expected(name: &str) -> serde_json::Value {
    serde_json::from_str::<serde_json::Value>(include_str!("scripts/expected.json")).unwrap()[name].clone()
}
