//! Direct HTTP and TLS connections. Redirects and proxies are never followed: either would hand a
//! credential to a host that has not proven which environment it is.
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use http_body_util::{BodyExt, Full, Limited};
use hyper::{Method, Request, StatusCode, body::Bytes, client::conn::http1};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, de::DeserializeOwned};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    runtime::Handle,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, RootCertStore, crypto::ring, pki_types::ServerName},
};
use url::{Position, Url};

use super::{Failure, PROTOCOL_VERSION, SignIn};

const MAX_BODY: usize = 1024 * 1024;

pub(super) trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

/// The runtime and TLS state every connection shares. The futures of this module may be awaited on
/// any executor; their I/O runs on `runtime`.
#[derive(Clone)]
pub struct Net {
    pub(super) runtime: Handle,
    tls: Arc<Mutex<Option<TlsConnector>>>,
}

pub(super) struct Reply {
    pub status: StatusCode,
    pub body: Bytes,
}

impl Net {
    pub fn new(runtime: Handle) -> Self {
        Self { runtime, tls: Arc::default() }
    }

    /// Where work that needs timers or blocking threads can run.
    pub fn runtime(&self) -> &Handle {
        &self.runtime
    }

    fn connector(&self) -> Result<TlsConnector, Failure> {
        let mut cached = self.tls.lock().unwrap();
        if let Some(connector) = &*cached {
            return Ok(connector.clone());
        }
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        // The provider with post-quantum keys needs a C toolchain, which the Windows build lacks.
        #[expect(deprecated)]
        let mut config = ClientConfig::builder_with_provider(Arc::new(ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|error| Failure::Configuration(error.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(cached.insert(Arc::new(config).into()).clone())
    }

    pub(super) async fn dial(&self, url: &Url) -> Result<Box<dyn Io>, Failure> {
        let network = |error: std::io::Error| Failure::Network(error.to_string());
        let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']).to_owned();
        let port = url.port_or_known_default().unwrap_or(443);
        let tcp = TcpStream::connect((host.as_str(), port)).await.map_err(network)?;
        let _ = tcp.set_nodelay(true);
        if url.scheme() != "https" {
            return Ok(Box::new(tcp));
        }
        let name = ServerName::try_from(host).map_err(|error| Failure::Configuration(error.to_string()))?;
        match self.connector()?.connect(name, tcp).await {
            Ok(stream) => Ok(Box::new(stream)),
            Err(error) => {
                // The user may install the server's authority before trying again.
                *self.tls.lock().unwrap() = None;
                Err(network(error))
            }
        }
    }

    /// Reads a small public answer. For servers this app starts, which have proven nothing yet.
    pub(crate) async fn get_text(&self, address: &str, limit: Duration) -> Result<(u16, String), Failure> {
        let url = Url::parse(address).map_err(|error| Failure::Configuration(error.to_string()))?;
        let reply = self.request(Method::GET, &url, &[], None, limit).await?;
        Ok((reply.status.as_u16(), String::from_utf8_lossy(&reply.body).into_owned()))
    }

    pub(super) async fn request(
        &self,
        method: Method,
        url: &Url,
        headers: &[(&str, &str)],
        form: Option<String>,
        limit: Duration,
    ) -> Result<Reply, Failure> {
        let exchange = async {
            let mut request = head(method, url);
            for (name, value) in headers {
                request = request.header(*name, *value);
            }
            if form.is_some() {
                request = request.header("content-type", "application/x-www-form-urlencoded");
            }
            let request = request
                .body(Full::new(Bytes::from(form.unwrap_or_default())))
                .map_err(|error| Failure::Configuration(error.to_string()))?;
            let network = |error: hyper::Error| Failure::Network(error.to_string());
            let (mut sender, connection) =
                http1::handshake(TokioIo::new(self.dial(url).await?)).await.map_err(network)?;
            let reply = async {
                let response = sender.send_request(request).await.map_err(network)?;
                let status = response.status();
                let body = Limited::new(response.into_body(), MAX_BODY).collect().await;
                let body = body.map_err(|error| Failure::Network(error.to_string()))?.to_bytes();
                Ok(Reply { status, body })
            };
            tokio::pin!(reply, connection);
            tokio::select! {
                biased;
                reply = &mut reply => reply,
                _ = &mut connection => reply.await,
            }
        };
        tokio::time::timeout(limit, exchange)
            .await
            .unwrap_or_else(|_| Err(Failure::Timeout(format!("{} did not answer.", &url[..Position::BeforePath]))))
    }
}

pub(super) fn head(method: Method, url: &Url) -> hyper::http::request::Builder {
    Request::builder()
        .method(method)
        .uri(&url[Position::BeforePath..Position::AfterQuery])
        .header("host", &url[Position::BeforeHost..Position::AfterPort])
        .header("user-agent", "rs3-native")
}

impl Reply {
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, Failure> {
        if !self.status.is_success() {
            return Err(refusal(self.status, &self.body));
        }
        serde_json::from_slice(&self.body)
            .map_err(|error| Failure::Server(format!("The server sent an unreadable answer: {error}")))
    }
}

/// Reads the server's own refusals. Any other body came from something in between, such as a proxy
/// whose backend is restarting, so it is retried.
pub(super) fn refusal(status: StatusCode, body: &[u8]) -> Failure {
    #[derive(Default, Deserialize)]
    #[serde(default, rename_all = "camelCase")]
    struct Refusal {
        code: String,
        reason: String,
        credential_failure_reason: Option<String>,
        dpop_failure_reason: Option<String>,
        orchestration_protocol_version: Option<i64>,
    }
    let refusal: Refusal = serde_json::from_slice(body).unwrap_or_default();
    match (status.as_u16(), refusal.code.as_str()) {
        (_, "orchestration_protocol_incompatible") => Failure::Unsupported {
            server_is_newer: refusal.orchestration_protocol_version.unwrap_or(1) > PROTOCOL_VERSION,
        },
        (401, "auth_invalid") => Failure::SignIn(
            match (refusal.credential_failure_reason.as_deref(), refusal.dpop_failure_reason.as_deref()) {
                (Some("session_expired"), _) => SignIn::Expired,
                (Some("session_revoked"), _) => SignIn::Revoked,
                (_, Some("time_window")) => SignIn::ClockSkew,
                _ => SignIn::Rejected,
            },
        ),
        (403, code) if !code.is_empty() => Failure::Permission,
        (400 | 404, code) if !code.is_empty() => {
            Failure::Configuration(format!("The server refused the request: {}", refusal.reason))
        }
        _ => Failure::Server(format!("The server answered with status {status}.")),
    }
}
