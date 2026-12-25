//! Requests beside the socket. They have connections of their own, so a lost socket does not
//! interrupt them, and their failures say nothing to the socket.
use std::{
    fmt,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use flate2::read::GzDecoder;
use futures::{StreamExt, stream};
use http_body_util::{BodyExt, StreamBody, combinators::UnsyncBoxBody};
use hyper::{
    HeaderMap, Method, StatusCode,
    body::{Bytes, Frame, Incoming},
    client::conn::http1,
};
use hyper_util::rt::TokioIo;
use rs3_wire::{
    CompactWire, Expanded,
    generated::{OrchestrationV2ThreadBoundedSnapshot, OrchestrationV2ThreadHistoryPage},
};
use serde::{Deserialize, de::DeserializeOwned};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::watch,
    task::{JoinHandle, spawn_blocking},
    time::{sleep, timeout},
};
use url::Url;

use super::{
    CredentialStore, Environment, Failure, Net, PROTOCOL_VERSION, Route, SignIn, State,
    auth::{Keyring, at},
    http::{head, refusal},
};

const CONNECTED_LIMIT: Duration = Duration::from_secs(10);
/// How long an interrupted upload waits for the server to come back.
const RETURN_LIMIT: Duration = Duration::from_secs(120);
const UPLOAD_ATTEMPTS: u32 = 3;
const DIAL_LIMIT: Duration = Duration::from_secs(10);
const JSON_LIMIT: Duration = Duration::from_secs(30);
const DOWNLOAD_STALL: Duration = Duration::from_secs(60);
/// Covers the server's own work after the last byte, such as reading a large document's text.
const UPLOAD_STALL: Duration = Duration::from_secs(5 * 60);
const MAX_JSON: usize = 256 * 1024 * 1024;
const MAX_REFUSAL: usize = 16 * 1024;
const CHUNK: usize = 64 * 1024;
const TICKET_MARGIN: Duration = Duration::from_secs(30);
const UPLOAD_PATH: &str = "/api/attachments/upload/";
const ASSET_PATH: &str = "/api/assets/";

#[derive(Clone, Debug, PartialEq)]
pub enum HttpError {
    /// The server was not reached, or it refused this device's sign-in.
    Failed(Failure),
    /// The signed address expired or the file is gone. Asking for a new address tells which.
    NotFound,
    /// `detail` is the server's own sentence, if it sent one.
    Refused { status: u16, detail: String },
    TooLarge,
    /// The local file could not be read or written.
    File(String),
}

impl From<Failure> for HttpError {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

pub enum Upload {
    Bytes(Bytes),
    /// Read while it is sent. It must keep the size the upload address was asked for.
    File(PathBuf),
}

pub struct Fetched {
    pub content_type: Option<String>,
    pub body: Bytes,
}

/// Lets a media socket or element in, which cannot send credentials. Put it in the `wsTicket`
/// query parameter of an address under `address`. It is a secret, so keep it out of logs.
#[derive(Clone)]
pub struct MediaTicket {
    pub address: String,
    pub ticket: String,
    pub expires_at: SystemTime,
}

impl fmt::Debug for MediaTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MediaTicket(..)")
    }
}

/// Requests to one environment, over the route its connection uses. Without one they wait a few
/// seconds for it. Dropping a request's future cancels it.
#[derive(Clone)]
pub struct Http(Arc<Inner>);

struct Inner {
    net: Net,
    state: watch::Receiver<State>,
    routes: Mutex<Vec<Route>>,
    keyring: Keyring,
    ticket: tokio::sync::Mutex<Option<MediaTicket>>,
}

impl Net {
    /// Pass the routes and store that `environment` was connected with.
    pub fn http(&self, environment: &Environment, routes: Vec<Route>, store: Arc<dyn CredentialStore>) -> Http {
        Http::for_state(self, environment.state(), routes, store)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestDiff {
    pub patch: String,
    /// Some of it was left out. `next_cursor` says separately that there is more to read.
    pub truncated: bool,
    pub next_cursor: Option<String>,
    #[serde(default)]
    pub omitted_file_stats: Vec<OmittedFile>,
    #[serde(default)]
    pub withheld_files_readable: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct OmittedFile {
    pub path: String,
    pub additions: f64,
    pub deletions: f64,
}

impl Http {
    /// One slice of a merge request's diff. The input is a `PullRequestDiffInput`.
    pub async fn pull_request_diff(&self, input: &serde_json::Value) -> Result<PullRequestDiff, Failure> {
        let (inner, json) = (self.0.clone(), input.clone());
        self.run(async move {
            let path = at(&Url::parse("http://path").expect("constant"), "/api/pull-requests/diff");
            let (_, reply) = inner.authorized(Method::POST, &path, Some(json)).await?;
            if !reply.status.is_success() {
                // Its own errors say what the forge answered.
                let detail = serde_json::from_slice::<serde_json::Value>(&reply.body).ok().and_then(|error| Some(error["detail"].as_str()?.to_owned()));
                return Err(detail.map_or_else(|| refusal(reply.status, &reply.body), Failure::Server));
            }
            serde_json::from_slice(&reply.body).map_err(|error| Failure::Server(format!("The server sent an unreadable answer: {error}")))
        })
        .await
    }

    pub(super) fn for_state(
        net: &Net,
        state: watch::Receiver<State>,
        routes: Vec<Route>,
        store: Arc<dyn CredentialStore>,
    ) -> Self {
        Self(Arc::new(Inner {
            net: net.clone(),
            state,
            routes: Mutex::new(routes),
            keyring: Keyring::new(store),
            ticket: Default::default(),
        }))
    }

    /// Call it together with `Environment::set_routes`.
    pub fn set_routes(&self, routes: Vec<Route>) {
        *self.0.routes.lock().unwrap() = routes;
    }

    pub async fn json(&self, path: &str, body: Option<serde_json::Value>) -> Result<serde_json::Value, Failure> {
        let path = at(&Url::parse("http://path").expect("constant"), path);
        let method = if body.is_some() { Method::POST } else { Method::GET };
        let inner = self.0.clone();
        self.run(async move {
            let (_, reply) = inner.authorized(method, &path, body).await?;
            if !reply.status.is_success() {
                return Err(refusal(reply.status, &reply.body));
            }
            serde_json::from_slice(&reply.body).map_err(|error| Failure::Server(format!("The server sent an unreadable answer: {error}")))
        })
        .await
    }

    /// The recent window of a thread, or `None` if there is no such thread. Repeated bodies are
    /// still left out, as in a snapshot from the socket: see `rs3_wire::restore_snapshot`.
    pub async fn thread_snapshot(
        &self,
        thread: &str,
        defer_turns: bool,
        history_gap: bool,
    ) -> Result<Option<OrchestrationV2ThreadBoundedSnapshot>, Failure> {
        let mut query = vec![
            ("compactTurnItems", "1"),
            ("dedupeBodies", "1"),
            ("compactIds", "1"),
            ("compactItemBodies", "1"),
            ("pruneOffWindowMessages", "1"),
            ("deferWork", "1"),
        ];
        query.extend(defer_turns.then_some(("deferTurns", "1")));
        query.extend(history_gap.then_some(("historyGap", "1")));
        self.thread_json(thread, "bounded", &query).await
    }

    /// Older rows of a thread. `query` is `HistoryRequest::query`.
    pub async fn thread_history(
        &self,
        thread: &str,
        query: &[(&str, &str)],
    ) -> Result<Option<OrchestrationV2ThreadHistoryPage>, Failure> {
        self.thread_json(thread, "history", query).await
    }

    async fn thread_json<T: CompactWire + DeserializeOwned + Send + 'static>(
        &self,
        thread: &str,
        what: &str,
        query: &[(&str, &str)],
    ) -> Result<Option<T>, Failure> {
        let mut path = at(&Url::parse("http://path").expect("constant"), "/");
        if let Ok(mut segments) = path.path_segments_mut() {
            segments.clear().extend(["api", "orchestration", "threads", thread, what]);
        }
        path.query_pairs_mut().extend_pairs(query);
        let inner = self.0.clone();
        self.run(async move {
            let (_, reply) = inner.authorized(Method::GET, &path, None).await?;
            if reply.status == StatusCode::NOT_FOUND && is_missing_resource(&reply.body) {
                return Ok(None);
            }
            if !reply.status.is_success() {
                return Err(refusal(reply.status, &reply.body));
            }
            let decoded = spawn_blocking(move || serde_json::from_str::<Expanded<T>>(&rs3_wire::readable_json(&String::from_utf8_lossy(&reply.body))));
            match decoded.await {
                Ok(Ok(Expanded(value))) => Ok(Some(value)),
                Ok(Err(error)) => Err(Failure::Server(format!("The server sent an unreadable answer: {error}"))),
                Err(error) => Err(Failure::Server(error.to_string())),
            }
        })
        .await
    }

    /// What this sign-in may do, as the server names it.
    pub async fn permissions(&self) -> Result<Vec<String>, Failure> {
        #[derive(Deserialize)]
        struct Session {
            #[serde(default)]
            scopes: Vec<String>,
            permissions: Option<Vec<String>>,
        }
        let inner = self.0.clone();
        self.run(async move {
            let path = at(&Url::parse("http://path").expect("constant"), "/api/auth/session");
            let (_, reply) = inner.authorized(Method::GET, &path, None).await?;
            if !reply.status.is_success() {
                return Err(refusal(reply.status, &reply.body));
            }
            let session: Session = serde_json::from_slice(&reply.body)
                .map_err(|error| Failure::Server(format!("The server sent an unreadable session: {error}")))?;
            Ok(session.permissions.unwrap_or(session.scopes))
        })
        .await
    }

    /// A ticket for this environment's media routes, reused until shortly before it expires.
    pub async fn media_ticket(&self) -> Result<MediaTicket, Failure> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Minted {
            ticket: String,
            expires_at: jiff::Timestamp,
        }
        let inner = self.0.clone();
        self.run(async move {
            let address = inner.route(CONNECTED_LIMIT).await?.address().to_owned();
            let mut current = inner.ticket.lock().await;
            if let Some(ticket) = &*current
                && ticket.address == address
                && ticket.expires_at > SystemTime::now() + TICKET_MARGIN
            {
                return Ok(ticket.clone());
            }
            let path = at(&Url::parse("http://path").expect("constant"), "/api/auth/websocket-ticket/media");
            let (address, reply) = inner.authorized(Method::POST, &path, None).await?;
            if !reply.status.is_success() {
                return Err(refusal(reply.status, &reply.body));
            }
            let minted: Minted = serde_json::from_slice(&reply.body)
                .map_err(|error| Failure::Server(format!("The server sent an unreadable ticket: {error}")))?;
            let expires_at = SystemTime::try_from(minted.expires_at).unwrap_or(SystemTime::UNIX_EPOCH);
            let ticket = MediaTicket { address, ticket: minted.ticket, expires_at };
            Ok(current.insert(ticket).clone())
        })
        .await
    }

    /// A code that pairs one more client with this environment, once and for a few minutes.
    pub async fn pairing_code(&self, label: &str) -> Result<String, Failure> {
        let (inner, body) = (self.0.clone(), serde_json::json!({ "label": label }));
        self.run(async move {
            let path = at(&Url::parse("http://path").expect("constant"), "/api/auth/pairing-token");
            let (_, reply) = inner.authorized(Method::POST, &path, Some(body)).await?;
            if !reply.status.is_success() {
                return Err(refusal(reply.status, &reply.body));
            }
            let made: serde_json::Value = serde_json::from_slice(&reply.body).unwrap_or_default();
            made["credential"].as_str().map(str::to_owned).ok_or_else(|| Failure::Server("The server sent an unreadable code.".into()))
        })
        .await
    }

    /// Reads an asset into memory. `relative_url` is what `assets.createUrl` returned.
    pub async fn fetch(&self, relative_url: &str, max_bytes: usize) -> Result<Fetched, HttpError> {
        let (inner, relative_url) = (self.0.clone(), relative_url.to_owned());
        self.run(async move {
            let base = inner.route(CONNECTED_LIMIT).await?.base;
            let url = signed(&base, &relative_url, ASSET_PATH)?;
            let progress = watch::Sender::new(0);
            let work = async {
                let request = [("accept-encoding", "gzip".to_owned())];
                let answer = inner.net.send(Method::GET, &url, &request, None).await?;
                let answer = accepted(answer).await?;
                let header = answer.headers.get("content-type").and_then(|value| value.to_str().ok());
                let content_type = header.map(str::to_owned);
                Ok(Fetched { content_type, body: answer.read(max_bytes, &progress).await? })
            };
            unless_stalled(DOWNLOAD_STALL, &progress, work).await?
        })
        .await
    }

    /// Writes an asset to `target`, which is replaced only once everything has arrived.
    /// `progress` counts bytes.
    pub async fn download(
        &self,
        relative_url: &str,
        target: &Path,
        progress: watch::Sender<u64>,
    ) -> Result<(), HttpError> {
        let (inner, relative_url, target) = (self.0.clone(), relative_url.to_owned(), target.to_owned());
        self.run(async move {
            let base = inner.route(CONNECTED_LIMIT).await?.base;
            let url = signed(&base, &relative_url, ASSET_PATH)?;
            let work = async {
                let answer = accepted(inner.net.send(Method::GET, &url, &[], None).await?).await?;
                let mut body = answer.body;
                let part = PartialFile::beside(&target);
                let mut file = tokio::fs::File::create_new(&part.0).await.map_err(file_error)?;
                while let Some(frame) = body.frame().await {
                    if let Ok(data) = frame.map_err(network)?.into_data() {
                        file.write_all(&data).await.map_err(file_error)?;
                        progress.send_modify(|bytes| *bytes += data.len() as u64);
                    }
                }
                file.sync_all().await.map_err(file_error)?;
                drop(file);
                tokio::fs::rename(&part.0, &target).await.map_err(file_error)
            };
            unless_stalled(DOWNLOAD_STALL, &progress, work).await?
        })
        .await
    }

    /// Sends an attachment. `relative_url` is what `attachments.createUploadUrl` returned, and it
    /// already authorizes the upload. If the network drops, it starts over once the environment
    /// is connected again: the server keeps the first complete copy. `progress` counts bytes.
    pub async fn upload(
        &self,
        relative_url: &str,
        content_type: &str,
        content: Upload,
        progress: watch::Sender<u64>,
    ) -> Result<(), HttpError> {
        let (inner, relative_url) = (self.0.clone(), relative_url.to_owned());
        let content_type = content_type.to_owned();
        self.run(async move {
            let mut attempt = 1;
            let mut base = inner.route(CONNECTED_LIMIT).await?.base;
            loop {
                progress.send_replace(0);
                let url = signed(&base, &relative_url, UPLOAD_PATH)?;
                let read_error = Arc::new(Mutex::new(None));
                let work = async {
                    let (length, body) = content.body(progress.clone(), read_error.clone()).await?;
                    let headers = [("content-type", content_type.clone()), ("content-length", length.to_string())];
                    let answer = inner.net.send(Method::POST, &url, &headers, Some(body)).await?;
                    accepted(answer).await.map(|_| ())
                };
                let result = unless_stalled(UPLOAD_STALL, &progress, work).await?;
                if let Some(error) = read_error.lock().unwrap().take() {
                    return Err(HttpError::File(error));
                }
                match result {
                    Err(HttpError::Failed(Failure::Network(_))) if attempt < UPLOAD_ATTEMPTS => attempt += 1,
                    result => return result,
                }
                // The connection may not have noticed yet that the server is gone.
                sleep(Duration::from_secs(1)).await;
                base = inner.route(RETURN_LIMIT).await?.base;
            }
        })
        .await
    }

    async fn run<T: Send + 'static, E: From<Failure> + Send + 'static>(
        &self,
        work: impl Future<Output = Result<T, E>> + Send + 'static,
    ) -> Result<T, E> {
        let mut task = Task(self.0.net.runtime.spawn(work));
        (&mut task.0).await.unwrap_or_else(|error| Err(Failure::Network(error.to_string()).into()))
    }
}

impl Inner {
    /// The route in use. The connection has checked that this environment answers there.
    async fn route(&self, limit: Duration) -> Result<Route, Failure> {
        let gone = || Failure::Network("The environment is not connected.".into());
        let mut state = self.state.clone();
        let settled = state.wait_for(|state| matches!(state, State::Ready { .. } | State::Blocked(_)));
        let settled = timeout(limit, settled).await.map_err(|_| gone())?.map_err(|_| gone())?.clone();
        let address = match settled {
            State::Ready { address } => address,
            State::Blocked(failure) => return Err(failure),
            _ => return Err(gone()),
        };
        let routes = self.routes.lock().unwrap();
        routes.iter().find(|route| route.address() == address).cloned().ok_or_else(gone)
    }

    /// Sends a request with this device's credential, and once more with a renewed one if the
    /// server no longer takes it. The host in `path` is ignored.
    async fn authorized(&self, method: Method, path: &Url, json: Option<serde_json::Value>) -> Result<(String, JsonReply), Failure> {
        let route = self.route(CONNECTED_LIMIT).await?;
        let mut url = route.base.clone();
        url.set_path(path.path());
        url.set_query(path.query());
        let exchange = async {
            let mut rejected: Option<String> = None;
            loop {
                let credential = self.keyring.current(&self.net, &route, rejected.as_deref()).await?;
                let mut headers = credential.authorize(method.as_str(), &url)?;
                headers.push(("x-rs3-orchestration-protocol", PROTOCOL_VERSION.to_string()));
                headers.push(("accept-encoding", "gzip".into()));
                let body = json.as_ref().map(|json| {
                    headers.push(("content-type", "application/json".into()));
                    http_body_util::Full::new(hyper::body::Bytes::from(json.to_string())).map_err(|never| match never {}).boxed_unsync()
                });
                let answer = self.net.send(method.clone(), &url, &headers, body).await?;
                let status = answer.status;
                let body = answer.read(MAX_JSON, &watch::Sender::new(0)).await.map_err(|error| match error {
                    HttpError::Failed(failure) => failure,
                    _ => Failure::Server("The server's answer is too large.".into()),
                })?;
                let expired = status == StatusCode::UNAUTHORIZED
                    && matches!(refusal(status, &body), Failure::SignIn(SignIn::Rejected | SignIn::Expired));
                if expired && rejected.is_none() && credential.renew_in().is_some() {
                    rejected = Some(credential.token);
                    continue;
                }
                return Ok((route.address().to_owned(), JsonReply { status, body }));
            }
        };
        let late = || Failure::Timeout("The server took too long to answer.".into());
        timeout(JSON_LIMIT, exchange).await.unwrap_or_else(|_| Err(late()))
    }
}

impl Net {
    /// A file on any host, sent no sign-in. Only for an address the user asked to load.
    pub async fn fetch_public(&self, address: &str, max_bytes: usize) -> Result<Fetched, HttpError> {
        let invalid = |error: url::ParseError| HttpError::Failed(Failure::Configuration(error.to_string()));
        let mut url = Url::parse(address).map_err(invalid)?;
        let exchange = async {
            for _ in 0..5 {
                if !matches!(url.scheme(), "http" | "https") {
                    break;
                }
                let answer = self.send(Method::GET, &url, &[], None).await?;
                match answer.headers.get("location").and_then(|to| to.to_str().ok()).filter(|_| answer.status.is_redirection()) {
                    Some(to) => url = url.join(to).map_err(invalid)?,
                    None => {
                        let answer = accepted(answer).await?;
                        let content_type = answer.headers.get("content-type").and_then(|value| value.to_str().ok()).map(str::to_owned);
                        return Ok(Fetched { content_type, body: answer.read(max_bytes, &watch::Sender::new(0)).await? });
                    }
                }
            }
            Err(HttpError::NotFound)
        };
        timeout(DOWNLOAD_STALL, exchange).await.unwrap_or_else(|_| Err(Failure::Timeout("The host did not answer.".into()).into()))
    }
}

struct JsonReply {
    status: StatusCode,
    body: Bytes,
}

type Body = UnsyncBoxBody<Bytes, io::Error>;

/// An answer whose body is still arriving.
struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: Incoming,
    _connection: Task<()>,
}

impl Net {
    async fn send(
        &self,
        method: Method,
        url: &Url,
        headers: &[(&'static str, String)],
        body: Option<Body>,
    ) -> Result<Answer, Failure> {
        let mut request = head(method, url);
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        let body = body.unwrap_or_else(|| http_body_util::Empty::new().map_err(|never| match never {}).boxed_unsync());
        let request = request.body(body).map_err(|error| Failure::Configuration(error.to_string()))?;
        let late = |_| Failure::Timeout("The server did not answer.".into());
        let io = timeout(DIAL_LIMIT, self.dial(url)).await.map_err(late)??;
        let (mut sender, connection) = http1::handshake(TokioIo::new(io)).await.map_err(network)?;
        let connection = Task(tokio::spawn(async move {
            let _ = connection.await;
        }));
        let (head, body) = sender.send_request(request).await.map_err(network)?.into_parts();
        Ok(Answer { status: head.status, headers: head.headers, body, _connection: connection })
    }
}

impl Answer {
    async fn read(mut self, max_bytes: usize, progress: &watch::Sender<u64>) -> Result<Bytes, HttpError> {
        let packed = self.headers.get("content-encoding").is_some_and(|encoding| encoding == "gzip");
        let mut received = Vec::new();
        while let Some(frame) = self.body.frame().await {
            if let Ok(data) = frame.map_err(network)?.into_data() {
                if received.len() + data.len() > max_bytes {
                    return Err(HttpError::TooLarge);
                }
                received.extend_from_slice(&data);
                progress.send_modify(|bytes| *bytes += data.len() as u64);
            }
        }
        if !packed {
            return Ok(received.into());
        }
        let mut unpacked = Vec::new();
        let limited = GzDecoder::new(&*received).take(max_bytes as u64 + 1).read_to_end(&mut unpacked);
        limited.map_err(|error| Failure::Network(error.to_string()))?;
        if unpacked.len() > max_bytes { Err(HttpError::TooLarge) } else { Ok(unpacked.into()) }
    }
}

async fn accepted(answer: Answer) -> Result<Answer, HttpError> {
    match answer.status {
        status if status.is_success() => Ok(answer),
        StatusCode::NOT_FOUND => Err(HttpError::NotFound),
        status => {
            let text = answer.read(MAX_REFUSAL, &watch::Sender::new(0)).await.unwrap_or_default();
            Err(HttpError::Refused { status: status.as_u16(), detail: String::from_utf8_lossy(&text).trim().into() })
        }
    }
}

impl Upload {
    async fn body(
        &self,
        progress: watch::Sender<u64>,
        read_error: Arc<Mutex<Option<String>>>,
    ) -> Result<(u64, Body), HttpError> {
        let (length, source): (u64, stream::BoxStream<'static, io::Result<Bytes>>) = match self {
            Self::Bytes(bytes) => {
                let mut rest = bytes.clone();
                let chunks = std::iter::from_fn(move || {
                    let chunk = rest.split_to(rest.len().min(CHUNK));
                    (!chunk.is_empty()).then_some(Ok(chunk))
                });
                (bytes.len() as u64, stream::iter(chunks).boxed())
            }
            Self::File(path) => {
                let file = tokio::fs::File::open(path).await.map_err(file_error)?;
                let length = file.metadata().await.map_err(file_error)?.len();
                let chunks = stream::try_unfold((file, length), |(mut file, left)| async move {
                    if left == 0 {
                        return Ok(None);
                    }
                    let mut chunk = vec![0; (CHUNK as u64).min(left) as usize];
                    let read = file.read(&mut chunk).await?;
                    if read == 0 {
                        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "The file became shorter."));
                    }
                    chunk.truncate(read);
                    Ok(Some((Bytes::from(chunk), (file, left - read as u64))))
                });
                (length, chunks.boxed())
            }
        };
        let frames = source.map(move |chunk| match chunk {
            Ok(chunk) => {
                progress.send_modify(|bytes| *bytes += chunk.len() as u64);
                Ok(Frame::data(chunk))
            }
            Err(error) => {
                *read_error.lock().unwrap() = Some(error.to_string());
                Err(error)
            }
        });
        Ok((length, StreamBody::new(frames).boxed_unsync()))
    }
}

/// A signed address carries its own permission, so it may only lead to the host that signed it.
fn signed(base: &Url, relative_url: &str, prefix: &str) -> Result<Url, HttpError> {
    match base.join(relative_url) {
        Ok(url) if url.origin() == base.origin() && url.path().starts_with(prefix) => Ok(url),
        _ => Err(Failure::Server("The server gave an address that is not its own.".into()).into()),
    }
}

fn is_missing_resource(body: &[u8]) -> bool {
    #[derive(Deserialize)]
    struct Refusal {
        code: String,
    }
    serde_json::from_slice::<Refusal>(body).is_ok_and(|refusal| refusal.code == "not_found")
}

/// Fails once `limit` passes without progress, however long the whole transfer takes.
async fn unless_stalled<T>(
    limit: Duration,
    progress: &watch::Sender<u64>,
    work: impl Future<Output = T>,
) -> Result<T, Failure> {
    let mut moved = progress.subscribe();
    tokio::pin!(work);
    loop {
        tokio::select! {
            result = &mut work => return Ok(result),
            _ = moved.changed() => {}
            _ = sleep(limit) => return Err(Failure::Timeout("The transfer made no progress.".into())),
        }
    }
}

/// Stops the work when it is dropped.
struct Task<T>(JoinHandle<T>);

impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct PartialFile(PathBuf);

impl PartialFile {
    fn beside(target: &Path) -> Self {
        let mut name = target.as_os_str().to_owned();
        name.push(format!(".{}.part", uuid::Uuid::new_v4()));
        Self(name.into())
    }
}

impl Drop for PartialFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn network(error: hyper::Error) -> Failure {
    Failure::Network(error.to_string())
}

fn file_error(error: io::Error) -> HttpError {
    HttpError::File(error.to_string())
}
