//! Connections, sessions and authorization.
//!
//! [`Net::pair`] redeems a pairing link, [`Net::connect`] keeps the environment connected, and
//! [`Environment`] sends typed calls and follows typed streams. Everything here can be awaited on
//! any executor.
mod auth;
mod environment;
mod failure;
mod http;
#[cfg(test)]
mod live_tests;
mod route;
mod socket;
mod transfer;
mod tunnel;

pub use auth::{Credential, CredentialStore, MemoryStore, Paired};
pub use environment::{Environment, State, Subscription, Wake};
pub use failure::{Failure, SignIn};
pub use http::Net;
pub use route::Route;
pub use socket::{CallError, Request};
pub use transfer::{Fetched, Http, HttpError, MediaTicket, OmittedFile, PullRequestDiff, Upload};
pub use tunnel::{DialError, Far};

/// The version of the orchestration contract these types speak. Any other server is refused.
const PROTOCOL_VERSION: i64 = 2;
