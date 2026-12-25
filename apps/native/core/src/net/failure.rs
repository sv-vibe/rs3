/// Why a connection attempt or a live session ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// Nothing usable answered at the address.
    Network(String),
    Timeout(String),
    /// The server answered but cannot serve this client now.
    Server(String),
    SignIn(SignIn),
    /// The credential is valid but lacks the access a connection needs.
    Permission,
    /// The address reaches another rs3 install. No credential was sent to it.
    WrongEnvironment { expected: String, actual: String },
    Unsupported { server_is_newer: bool },
    /// The saved address or credential store has to change before a retry can work.
    Configuration(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SignIn {
    /// No credential is stored for the route.
    Missing,
    Expired,
    Revoked,
    /// This device's clock is too far from the server's.
    ClockSkew,
    Rejected,
}

impl Failure {
    /// Retrying alone cannot fix these; they wait for a wakeup.
    pub fn blocks(&self) -> bool {
        !matches!(self, Self::Network(_) | Self::Timeout(_) | Self::Server(_))
    }
}
