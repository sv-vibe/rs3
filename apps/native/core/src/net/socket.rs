//! One RPC session over one WebSocket. It never reconnects; `environment` replaces it.
use std::{
    borrow::Cow,
    collections::HashMap,
    fmt::Debug,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};

use futures::{SinkExt, StreamExt};
use rs3_wire::{Rpc, from_json};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{json, value::RawValue};
use tokio::{
    sync::{Notify, mpsc, watch},
    time::{Instant, sleep, sleep_until, timeout},
};
use tokio_tungstenite::{
    WebSocketStream, client_async,
    tungstenite::{self, Message, client::IntoClientRequest},
};
use url::Url;

use super::{Failure, Net, PROTOCOL_VERSION, http, http::Io};

const OPEN_LIMIT: Duration = Duration::from_secs(15);
const PING_AFTER: Duration = Duration::from_secs(5);
const SILENCE_LIMIT: Duration = Duration::from_secs(15);
/// Starts every part of a split frame but the last. No JSON message starts with it.
const PART: char = '\u{1e}';
const ACK_WINDOW: usize = 4;
/// The server caps these by bytes and expects one Ack per chunk.
const BYTE_WINDOWED: [&str; 2] = ["terminal.attach", "terminal.observe"];

#[derive(Clone, Debug, PartialEq)]
pub enum CallError<E> {
    /// Nothing was sent.
    NotConnected,
    /// The connection ended before the answer, so the server may or may not have acted on it.
    Lost,
    /// The server's typed error.
    Failed(E),
    /// The server failed in a way the contract does not describe.
    Defect(String),
    /// The answer does not match this client's types.
    Unreadable(String),
}

/// Returns whether the request still wants more.
type Handler = Box<dyn FnMut(Incoming<'_>) -> bool + Send>;

enum Incoming<'a> {
    Chunk(Vec<&'a RawValue>),
    Exit(Exit<'a>),
}

enum Reply<R: Rpc> {
    Chunk(Vec<R::Output>),
    End(Result<Option<R::Output>, CallError<R::Error>>),
}

#[derive(Deserialize)]
struct Frame<'a> {
    #[serde(rename = "_tag", borrow)]
    tag: Cow<'a, str>,
    #[serde(rename = "requestId", borrow, default)]
    request: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    values: Vec<&'a RawValue>,
    #[serde(borrow, default)]
    exit: Option<Exit<'a>>,
}

#[derive(Deserialize)]
struct Exit<'a> {
    #[serde(rename = "_tag", borrow)]
    tag: Cow<'a, str>,
    #[serde(borrow, default)]
    value: Option<&'a RawValue>,
    #[serde(borrow, default)]
    cause: Vec<Reason<'a>>,
}

#[derive(Deserialize)]
struct Reason<'a> {
    #[serde(rename = "_tag", borrow)]
    tag: Cow<'a, str>,
    #[serde(borrow, default)]
    error: Option<&'a RawValue>,
    #[serde(borrow, default)]
    defect: Option<&'a RawValue>,
}

pub(super) struct Session {
    out: mpsc::UnboundedSender<Message>,
    /// `None` once the session ended.
    requests: Mutex<Option<HashMap<u64, Handler>>>,
    next_id: AtomicU64,
    ended: watch::Sender<Option<Failure>>,
    ack_window: usize,
    frames: AtomicU64,
    awaiting_reply: AtomicBool,
    requested: Notify,
}

impl Session {
    pub async fn open(
        net: &Net,
        base: &Url,
        ticket: &str,
        proof: Option<String>,
        server_ack_window: Option<usize>,
    ) -> Result<Arc<Self>, Failure> {
        let mut url = super::auth::at(base, "/ws");
        url.query_pairs_mut()
            .append_pair("orchestrationProtocol", &PROTOCOL_VERSION.to_string())
            .append_pair("clientCapabilities", "httpUsageLimitSources")
            .append_pair("frameParts", "1")
            .append_pair("ackWindow", &ACK_WINDOW.to_string())
            .append_pair("wsTicket", ticket);
        let scheme = if base.scheme() == "https" { "wss" } else { "ws" };
        let mut request = format!("{scheme}{}", &url[url::Position::AfterScheme..])
            .into_client_request()
            .map_err(|_| Failure::Configuration("The environment address is invalid.".into()))?;
        if let Some(proof) = proof.and_then(|proof| proof.parse().ok()) {
            request.headers_mut().insert("dpop", proof);
        }
        let open = async {
            client_async(request, net.dial(base).await?).await.map_err(|error| match error {
                tungstenite::Error::Http(response) => {
                    http::refusal(response.status(), response.body().as_deref().unwrap_or_default())
                }
                // The error can name the request, whose URL holds the ticket.
                _ => Failure::Network("The server did not accept a WebSocket connection.".into()),
            })
        };
        let (socket, _) = timeout(OPEN_LIMIT, open)
            .await
            .unwrap_or_else(|_| Err(Failure::Timeout("The server did not open a WebSocket connection.".into())))?;
        let (out, outgoing) = mpsc::unbounded_channel();
        let session = Arc::new(Self {
            out,
            requests: Mutex::new(Some(HashMap::new())),
            next_id: AtomicU64::new(1),
            ended: watch::Sender::new(None),
            ack_window: server_ack_window.unwrap_or(1).clamp(1, ACK_WINDOW),
            frames: AtomicU64::new(0),
            awaiting_reply: AtomicBool::new(false),
            requested: Notify::new(),
        });
        tokio::spawn(run(session.clone(), socket, outgoing));
        Ok(session)
    }

    pub fn start<R>(self: &Arc<Self>, input: &R::Input) -> Result<Request<R>, CallError<R::Error>>
    where
        R: Rpc + 'static,
        R::Output: Send,
        R::Error: Send,
    {
        let payload = serde_json::to_value(input).map_err(|error| CallError::Unreadable(error.to_string()))?;
        let id = self.next_id.fetch_add(1, Relaxed);
        let (replies, incoming) = mpsc::unbounded_channel();
        let handler: Handler = Box::new(move |message| {
            let reply = match message {
                Incoming::Chunk(values) => match values.into_iter().map(read).collect() {
                    Ok(values) => Reply::Chunk(values),
                    Err(error) => Reply::End(Err(CallError::Unreadable(error))),
                },
                Incoming::Exit(exit) => Reply::End(outcome::<R>(exit)),
            };
            let more = matches!(reply, Reply::Chunk(_));
            replies.send(reply).is_ok() && more
        });
        match &mut *self.requests.lock().unwrap() {
            Some(requests) => requests.insert(id, handler),
            None => return Err(CallError::NotConnected),
        };
        let frame =
            json!({"_tag": "Request", "id": id.to_string(), "tag": R::TAG, "payload": payload, "headers": []});
        self.awaiting_reply.store(true, Relaxed);
        self.send(frame);
        self.requested.notify_one();
        Ok(Request {
            session: self.clone(),
            id,
            incoming,
            ready: Vec::new().into_iter(),
            unacked: 0,
            chunk_open: false,
            ended: false,
        })
    }

    fn send(&self, frame: serde_json::Value) {
        let _ = self.out.send(Message::text(frame.to_string()));
    }

    pub fn close(&self) {
        self.end(Failure::Network("The connection was closed.".into()));
    }

    /// The first reason wins. Dropping the handlers ends every open request.
    fn end(&self, failure: Failure) {
        let open = self.requests.lock().unwrap().take();
        self.ended.send_if_modified(|ended| {
            let first = ended.is_none();
            if first {
                *ended = Some(failure);
            }
            first
        });
        drop(open);
    }

    pub async fn ended(&self) -> Failure {
        let mut ended = self.ended.subscribe();
        let failure = ended.wait_for(Option::is_some).await.ok().and_then(|failure| failure.clone());
        failure.unwrap_or_else(|| Failure::Network("The connection was closed.".into()))
    }

    /// Frames received so far: proof the socket works that needs no reply.
    pub fn frames(&self) -> u64 {
        self.frames.load(Relaxed)
    }

    /// Resolves when a request has gone a second without any frame following it.
    pub async fn unanswered(&self) {
        loop {
            if !self.awaiting_reply.load(Relaxed) {
                self.requested.notified().await;
                continue;
            }
            let before = self.frames();
            sleep(Duration::from_secs(1)).await;
            if self.awaiting_reply.load(Relaxed) && self.frames() == before {
                return;
            }
        }
    }

    fn receive(&self, text: &str) -> Result<(), Failure> {
        let unreadable = |error: serde_json::Error| Failure::Server(format!("The server sent an unreadable frame: {error}"));
        let frames: Vec<Frame> = if text.starts_with('[') {
            serde_json::from_str(text).map_err(unreadable)?
        } else {
            vec![serde_json::from_str(text).map_err(unreadable)?]
        };
        for frame in frames {
            let id = frame.request.as_deref().and_then(|id| id.parse::<u64>().ok());
            // Taken out while it runs, so decoding a large value does not block other requests.
            let take = || self.requests.lock().unwrap().as_mut()?.remove(&id?);
            match &*frame.tag {
                "Ping" => self.send(json!({"_tag": "Pong"})),
                "Chunk" => {
                    if let Some(mut handler) = take()
                        && handler(Incoming::Chunk(frame.values))
                        && let (Some(requests), Some(id)) = (&mut *self.requests.lock().unwrap(), id)
                    {
                        requests.insert(id, handler);
                    }
                }
                "Exit" => {
                    if let (Some(mut handler), Some(exit)) = (take(), frame.exit) {
                        handler(Incoming::Exit(exit));
                    }
                }
                "Defect" | "ClientProtocolError" => {
                    return Err(Failure::Server("The server failed to handle this connection.".into()));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

async fn run(session: Arc<Session>, socket: WebSocketStream<Box<dyn Io>>, mut outgoing: mpsc::UnboundedReceiver<Message>) {
    let (mut sink, mut stream) = socket.split();
    // Its own task: a frozen server stops reading, and a blocked write must not hide that silence.
    let mut writer = tokio::spawn(async move {
        while let Some(message) = outgoing.recv().await {
            let last = message.is_close();
            if sink.send(message).await.is_err() || last {
                return;
            }
        }
    });
    let mut parts = String::new();
    let mut last_frame = Instant::now();
    // Silence only counts once a ping has asked for an answer, so time spent suspended does not.
    let mut first_ping = None;
    let mut next_check = last_frame + PING_AFTER;
    let failure = loop {
        tokio::select! {
            failure = session.ended() => break failure,
            message = stream.next() => {
                let text = match message {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Close(_))) | None => {
                        break Failure::Network("The server closed the connection.".into());
                    }
                    Some(Err(error)) => break Failure::Network(error.to_string()),
                    Some(Ok(_)) => continue,
                };
                session.frames.fetch_add(1, Relaxed);
                session.awaiting_reply.store(false, Relaxed);
                last_frame = Instant::now();
                first_ping = None;
                next_check = last_frame + PING_AFTER;
                let result = if let Some(part) = text.strip_prefix(PART) {
                    parts.push_str(part);
                    Ok(())
                } else if parts.is_empty() {
                    session.receive(&text)
                } else {
                    parts.push_str(&text);
                    session.receive(&std::mem::take(&mut parts))
                };
                if let Err(failure) = result {
                    break failure;
                }
            }
            _ = sleep_until(next_check) => {
                let now = Instant::now();
                let pinged = *first_ping.get_or_insert(now);
                let deadline = (last_frame + SILENCE_LIMIT).max(pinged + PING_AFTER);
                if now >= deadline {
                    break Failure::Timeout("The server stopped answering.".into());
                }
                session.send(json!({"_tag": "Ping"}));
                next_check = deadline.min(now + PING_AFTER);
            }
        }
    };
    session.end(failure);
    let _ = session.out.send(Message::Close(None));
    if timeout(Duration::from_secs(1), &mut writer).await.is_err() {
        writer.abort();
    }
}

fn read<T: DeserializeOwned>(raw: &RawValue) -> Result<T, String> {
    from_json(raw.get()).map_err(|error| error.to_string())
}

fn outcome<R: Rpc>(exit: Exit<'_>) -> Result<Option<R::Output>, CallError<R::Error>> {
    if exit.tag == "Success" {
        if R::STREAM {
            return Ok(None);
        }
        let value = exit.value.map_or("null", RawValue::get);
        return from_json(value).map(Some).map_err(|error| CallError::Unreadable(error.to_string()));
    }
    if let Some(error) = exit.cause.iter().find(|reason| reason.tag == "Fail").and_then(|reason| reason.error) {
        return Err(read(error).map_or_else(CallError::Unreadable, CallError::Failed));
    }
    match exit.cause.iter().find(|reason| reason.tag == "Die") {
        Some(reason) => Err(CallError::Defect(reason.defect.map_or_else(String::new, |defect| defect.get().into()))),
        // The server interrupts what is running when it shuts down.
        None => Err(CallError::Lost),
    }
}

/// An open request. Dropping it before it ends interrupts it on the server.
pub struct Request<R: Rpc> {
    session: Arc<Session>,
    id: u64,
    incoming: mpsc::UnboundedReceiver<Reply<R>>,
    ready: std::vec::IntoIter<R::Output>,
    unacked: usize,
    chunk_open: bool,
    ended: bool,
}

impl<R: Rpc> Request<R> {
    /// The next streamed value, or `None` once the server completed the stream. Asking for more
    /// than has arrived is what lets the server send on, so a slow reader slows the server.
    pub async fn next(&mut self) -> Option<Result<R::Output, CallError<R::Error>>> {
        loop {
            if let Some(value) = self.ready.next() {
                return Some(Ok(value));
            }
            if self.ended {
                return None;
            }
            self.acknowledge();
            match self.receive().await {
                Ok(Reply::Chunk(values)) => {
                    self.ready = values.into_iter();
                    self.chunk_open = true;
                }
                Ok(Reply::End(Ok(_))) => {}
                Ok(Reply::End(Err(error))) | Err(error) => return Some(Err(error)),
            }
        }
    }

    /// Whether the session that carried this request is over.
    pub(super) fn session_ended(&self) -> bool {
        self.session.ended.borrow().is_some()
    }

    pub(super) async fn reply(mut self) -> Result<R::Output, CallError<R::Error>> {
        loop {
            match self.receive().await? {
                Reply::End(Ok(Some(value))) => return Ok(value),
                Reply::End(Ok(None)) => return Err(CallError::Defect("The server sent no answer.".into())),
                Reply::End(Err(error)) => return Err(error),
                Reply::Chunk(_) => {}
            }
        }
    }

    async fn receive(&mut self) -> Result<Reply<R>, CallError<R::Error>> {
        let reply = self.incoming.recv().await;
        match &reply {
            Some(Reply::Chunk(_)) => {}
            // The server still considers the stream open.
            Some(Reply::End(Err(CallError::Unreadable(_)))) => self.interrupt(),
            Some(Reply::End(_)) | None => self.ended = true,
        }
        reply.ok_or(CallError::Lost)
    }

    fn acknowledge(&mut self) {
        if !std::mem::take(&mut self.chunk_open) {
            return;
        }
        self.unacked += 1;
        if self.unacked >= self.session.ack_window || BYTE_WINDOWED.contains(&R::TAG) {
            self.unacked = 0;
            self.session.send(json!({"_tag": "Ack", "requestId": self.id.to_string()}));
        }
    }

    fn interrupt(&mut self) {
        if std::mem::replace(&mut self.ended, true) {
            return;
        }
        // Absent requests ended meanwhile, and their exit may still be unread.
        self.session.requests.lock().unwrap().as_mut().map(|requests| requests.remove(&self.id));
        self.session.send(json!({"_tag": "Interrupt", "requestId": self.id.to_string()}));
    }
}

impl<R: Rpc> Drop for Request<R> {
    fn drop(&mut self) {
        self.interrupt();
    }
}
