//! Pairing, stored credentials and DPoP proofs (RFC 9449).
use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use hyper::Method;
use ring::{
    digest::{SHA256, digest},
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use url::{Url, form_urlencoded};

use super::{Failure, Net, PROTOCOL_VERSION, Route, SignIn, route};

const REQUEST_LIMIT: Duration = Duration::from_secs(10);
const NEARBY_LIMIT: Duration = Duration::from_secs(3);
const ACCESS_TOKEN: &str = "urn:ietf:params:oauth:token-type:access_token";
const BOOTSTRAP: &str = "urn:rs3:params:oauth:token-type:environment-bootstrap";

/// A session the server issued to this device. Serializable so a store can keep it in the
/// operating system's keychain; it holds secrets, so never log or write it in the clear.
#[derive(Clone, Serialize, Deserialize)]
pub struct Credential {
    pub(super) token: String,
    /// The origin it was paired at, which decides where it may be sent.
    pub(super) paired_at: String,
    /// The P-256 key the token is bound to, as base64 PKCS#8. Absent for a bearer token.
    pub(super) key: Option<String>,
    pub(super) expires_at_ms: u64,
}

impl Credential {
    /// A session token of another client on this machine, paired at the address `paired_at`.
    pub fn bearer(token: &str, paired_at: &str) -> Self {
        Self { token: token.into(), paired_at: paired_at.into(), key: None, expires_at_ms: 0 }
    }
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credential(..)")
    }
}

/// Called on a blocking thread, so an implementation may wait for a keychain prompt.
pub trait CredentialStore: Send + Sync + 'static {
    fn load(&self, id: &str) -> Result<Option<Credential>, String>;
    fn save(&self, id: &str, credential: &Credential) -> Result<(), String>;
    fn remove(&self, id: &str) -> Result<(), String>;
}

#[derive(Default)]
pub struct MemoryStore(Mutex<HashMap<String, Credential>>);

impl CredentialStore for MemoryStore {
    fn load(&self, id: &str) -> Result<Option<Credential>, String> {
        Ok(self.0.lock().unwrap().get(id).cloned())
    }
    fn save(&self, id: &str, credential: &Credential) -> Result<(), String> {
        self.0.lock().unwrap().insert(id.into(), credential.clone());
        Ok(())
    }
    fn remove(&self, id: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
}

/// What an address says about itself. Public, so reading it exposes nothing.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Descriptor {
    pub environment_id: String,
    label: String,
    #[serde(default = "first_protocol")]
    orchestration_protocol_version: i64,
    #[serde(default)]
    pub capabilities: Capabilities,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Capabilities {
    access_token_renewal: bool,
    pub ws_ack_window: Option<usize>,
}

fn first_protocol() -> i64 {
    1
}

#[derive(Deserialize)]
struct Access {
    access_token: String,
    expires_in: f64,
}

#[derive(Clone, Debug)]
pub struct Paired {
    pub environment_id: String,
    pub label: String,
    pub route: Route,
}

struct Pairing {
    base: Url,
    code: String,
}

fn parse_pairing(link: &str) -> Result<Pairing, Failure> {
    let invalid = || Failure::Configuration("The pairing link is invalid.".into());
    let mut url = Url::parse(link.trim()).map_err(|_| invalid())?;
    if url.scheme() == "rs3" || url.scheme().starts_with("rs3-") {
        let inner = url.query_pairs().find(|(name, _)| name == "pairingUrl").ok_or_else(invalid)?;
        url = Url::parse(inner.1.trim()).map_err(|_| invalid())?;
    }
    let token = |params: &str| {
        let value = form_urlencoded::parse(params.as_bytes()).find(|(name, _)| name == "token")?.1;
        Some(value.trim().to_owned()).filter(|value| !value.is_empty())
    };
    let code = token(url.fragment().unwrap_or_default()).or_else(|| token(url.query().unwrap_or_default()));
    Ok(Pairing { base: route::origin(url.as_str())?, code: code.ok_or_else(invalid)? })
}

impl Net {
    /// Redeems a one-time pairing link and stores the credential. `label` names this device in the
    /// server's session list. With `expected`, a link to any other environment stays unspent.
    pub async fn pair(
        &self,
        link: &str,
        label: &str,
        expected: Option<&str>,
        store: Arc<dyn CredentialStore>,
    ) -> Result<Paired, Failure> {
        let Pairing { base, code } = parse_pairing(link)?;
        let (net, label, expected) = (self.clone(), label.to_owned(), expected.map(str::to_owned));
        let work = async move {
            let descriptor = net.descriptor(&base, REQUEST_LIMIT).await?;
            descriptor.verify(expected.as_deref())?;
            let id = format!("{}@{}", descriptor.environment_id, base.origin().ascii_serialization());
            let key = if descriptor.capabilities.access_token_renewal {
                // The server lists one device per key, so pairing again keeps the key.
                let previous = blocking(&store, &id, |store, id| store.load(id)).await?;
                Some(previous.and_then(|saved| saved.key).map_or_else(new_key, Ok)?)
            } else {
                None
            };
            let access = net.exchange(&base, &code, BOOTSTRAP, key.as_deref(), Some(&label)).await?;
            let credential = Credential {
                token: access.access_token,
                paired_at: base.to_string(),
                key,
                expires_at_ms: now_ms() + (access.expires_in * 1000.0) as u64,
            };
            blocking(&store, &id, move |store, id| store.save(id, &credential)).await?;
            Ok(Paired {
                environment_id: descriptor.environment_id,
                label: descriptor.label,
                route: Route { base, credential: id },
            })
        };
        joined(self.runtime.spawn(work).await)
    }

    /// Which environment answers at an address. Sends no credential.
    pub(crate) async fn environment_at(&self, address: &str) -> Result<String, Failure> {
        Ok(self.descriptor(&route::origin(address)?, REQUEST_LIMIT).await?.environment_id)
    }

    pub(super) async fn descriptor(&self, base: &Url, limit: Duration) -> Result<Descriptor, Failure> {
        let limit = if route::is_nearby(base) { limit.min(NEARBY_LIMIT) } else { limit };
        self.request(Method::GET, &at(base, "/.well-known/rs3/environment"), &[], None, limit).await?.json()
    }

    async fn exchange(
        &self,
        base: &Url,
        subject: &str,
        subject_type: &str,
        key: Option<&str>,
        label: Option<&str>,
    ) -> Result<Access, Failure> {
        let url = at(base, "/oauth/token");
        let mut fields = vec![
            ("grant_type", "urn:ietf:params:oauth:grant-type:token-exchange"),
            ("subject_token", subject),
            ("subject_token_type", subject_type),
            ("requested_token_type", ACCESS_TOKEN),
        ];
        if let Some(label) = label.map(str::trim).filter(|label| !label.is_empty()) {
            fields.extend([("client_label", label), ("client_device_type", "desktop")]);
        }
        let form = form_urlencoded::Serializer::new(String::new()).extend_pairs(fields).finish();
        let proof = key.map(|key| prove(key, "POST", &url, None)).transpose()?;
        let headers: Vec<_> = proof.iter().map(|proof| ("dpop", proof.as_str())).collect();
        self.request(Method::POST, &url, &headers, Some(form), REQUEST_LIMIT).await?.json()
    }

    /// Mints the short-lived ticket that opens one RPC socket.
    pub(super) async fn ticket(&self, base: &Url, credential: &Credential) -> Result<String, Failure> {
        #[derive(Deserialize)]
        struct Ticket {
            ticket: String,
        }
        let url = at(base, "/api/auth/websocket-ticket/rpc");
        let authorization = credential.authorize("POST", &url)?;
        let headers: Vec<_> = authorization.iter().map(|(name, value)| (*name, value.as_str())).collect();
        let reply = self.request(Method::POST, &url, &headers, None, REQUEST_LIMIT).await?;
        Ok(reply.json::<Ticket>()?.ticket)
    }
}

impl Descriptor {
    pub fn verify(&self, expected: Option<&str>) -> Result<(), Failure> {
        if let Some(expected) = expected.filter(|expected| *expected != self.environment_id) {
            return Err(Failure::WrongEnvironment { expected: expected.into(), actual: self.environment_id.clone() });
        }
        if self.orchestration_protocol_version != PROTOCOL_VERSION {
            let server_is_newer = self.orchestration_protocol_version > PROTOCOL_VERSION;
            return Err(Failure::Unsupported { server_is_newer });
        }
        Ok(())
    }
}

impl Credential {
    pub(super) fn authorize(&self, method: &str, url: &Url) -> Result<Vec<(&'static str, String)>, Failure> {
        Ok(match &self.key {
            None => vec![("authorization", format!("Bearer {}", self.token))],
            Some(key) => vec![
                ("authorization", format!("DPoP {}", self.token)),
                ("dpop", prove(key, method, url, Some(&self.token))?),
            ],
        })
    }

    /// The upgrade of a key-bound ticket needs its own proof.
    pub fn upgrade_proof(&self, url: &Url, ticket: &str) -> Result<Option<String>, Failure> {
        self.key.as_deref().map(|key| prove(key, "GET", url, Some(ticket))).transpose()
    }

    /// How long until the token should be renewed; `None` for tokens that cannot renew themselves.
    pub fn renew_in(&self) -> Option<Duration> {
        self.key.as_ref()?;
        Some(Duration::from_millis(self.expires_at_ms.saturating_sub(now_ms() + 60_000)))
    }
}

/// Reads and renews one environment's credentials. One request renews at a time.
pub(super) struct Keyring {
    pub store: Arc<dyn CredentialStore>,
    renewing: tokio::sync::Mutex<()>,
}

impl Keyring {
    pub fn new(store: Arc<dyn CredentialStore>) -> Self {
        Self { store, renewing: Default::default() }
    }

    /// The caller has verified that `route` reaches the expected environment. `rejected` is a token
    /// the server just refused, which renews even before its expiry.
    pub async fn current(&self, net: &Net, route: &Route, rejected: Option<&str>) -> Result<Credential, Failure> {
        let _one_at_a_time = self.renewing.lock().await;
        let saved = blocking(&self.store, &route.credential, |store, id| store.load(id)).await?;
        let mut credential = saved.ok_or(Failure::SignIn(SignIn::Missing))?;
        if !route::may_send(&route::origin(&credential.paired_at)?, &route.base) {
            return Err(Failure::Configuration(
                "This address would send the credential over a less protected connection than it was paired on.".into(),
            ));
        }
        let due = credential.renew_in().is_some_and(|left| left.is_zero());
        if credential.key.is_none() || !(due || rejected == Some(credential.token.as_str())) {
            return Ok(credential);
        }
        let access =
            net.exchange(&route.base, &credential.token, ACCESS_TOKEN, credential.key.as_deref(), None).await?;
        credential.token = access.access_token;
        credential.expires_at_ms = now_ms() + (access.expires_in * 1000.0) as u64;
        let renewed = credential.clone();
        blocking(&self.store, &route.credential, move |store, id| store.save(id, &renewed)).await?;
        Ok(credential)
    }
}

async fn blocking<T: Send + 'static>(
    store: &Arc<dyn CredentialStore>,
    id: &str,
    work: impl FnOnce(&dyn CredentialStore, &str) -> Result<T, String> + Send + 'static,
) -> Result<T, Failure> {
    let (store, id) = (store.clone(), id.to_owned());
    joined(tokio::task::spawn_blocking(move || work(&*store, &id).map_err(Failure::Configuration)).await)
}

fn joined<T>(result: Result<Result<T, Failure>, tokio::task::JoinError>) -> Result<T, Failure> {
    result.unwrap_or_else(|error| Err(Failure::Configuration(error.to_string())))
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

pub(super) fn at(base: &Url, path: &str) -> Url {
    let mut url = base.clone();
    url.set_path(path);
    url
}

pub(super) fn new_key() -> Result<String, Failure> {
    EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
        .map(|key| BASE64.encode(key))
        .map_err(|_| Failure::Configuration("Could not create a device key.".into()))
}

/// `bound` is the token or ticket the proof is tied to.
fn prove(key: &str, method: &str, url: &Url, bound: Option<&str>) -> Result<String, Failure> {
    let unusable = || Failure::Configuration("The stored device key is unusable.".into());
    let random = SystemRandom::new();
    let pkcs8 = BASE64.decode(key).map_err(|_| unusable())?;
    let pair =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &pkcs8, &random).map_err(|_| unusable())?;
    // Uncompressed point: a 0x04 prefix, then x and y.
    let (x, y) = pair.public_key().as_ref()[1..].split_at(32);
    let jwk = json!({"kty": "EC", "crv": "P-256", "x": BASE64.encode(x), "y": BASE64.encode(y)});
    let mut claims = json!({
        "htm": method, "htu": &url[..url::Position::AfterPath],
        "jti": uuid::Uuid::new_v4().to_string(), "iat": now_ms() / 1000,
    });
    if let Some(bound) = bound {
        claims["ath"] = BASE64.encode(digest(&SHA256, bound.as_bytes())).into();
    }
    let header = json!({"typ": "dpop+jwt", "alg": "ES256", "jwk": jwk});
    let signed = format!("{}.{}", BASE64.encode(header.to_string()), BASE64.encode(claims.to_string()));
    let signature = pair.sign(&random, signed.as_bytes()).map_err(|_| unusable())?;
    Ok(format!("{signed}.{}", BASE64.encode(signature)))
}
