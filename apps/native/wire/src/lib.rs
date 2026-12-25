//! Types for the rs3 server's RPC contract.
#[macro_use]
mod support;
mod bodies;
mod compact;
mod halves;
mod legacy;
#[rustfmt::skip]
#[allow(clippy::all)]
pub mod generated;

pub use bodies::*;
pub use compact::{CompactWire, Expanded};
pub use generated::methods;
pub use halves::{from_json, push_text, readable_json};
pub use support::{Empty, Lenient, Map, Num, Tagged, Value};

/// One server method. The generator implements this for all of them.
pub trait Rpc {
    const TAG: &'static str;
    const STREAM: bool;
    type Input: serde::Serialize;
    type Output: serde::de::DeserializeOwned;
    type Error: serde::de::DeserializeOwned + std::fmt::Debug;
}
