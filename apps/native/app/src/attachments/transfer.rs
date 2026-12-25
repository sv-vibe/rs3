//! Moves attachments between this device and a server. Runs on the network runtime.
use crate::live::Server;
use rs3_core::net::{CallError, Failure, Fetched, HttpError, State, Upload};
use rs3_wire::{
    generated::AssetsCreateUrlError,
    methods::{AttachmentsCreateUploadUrl, AttachmentsDelete},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::{
    sync::{Semaphore, watch},
    task::JoinHandle,
    time::{Instant, timeout},
};

const CALL_LIMIT: Duration = Duration::from_secs(60);
/// Most uploads end sooner, and a number that flashes by only distracts.
const QUIET: Duration = Duration::from_millis(150);
const CANNOT_UPLOAD: &str = "This connection cannot upload attachments.";
const NOT_CONNECTED: &str = "Not connected";

/// Where the bytes of a draft's attachment are.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A copy this app made.
    Copy { name: String, path: PathBuf },
    /// The user's own file. It counts as gone once it changes.
    Original { path: PathBuf, modified: Option<SystemTime> },
    /// Only here, because no copy could be saved.
    Memory(Arc<Vec<u8>>),
    /// Only the server may still have it.
    Gone,
}

impl Source {
    /// The path and size, unless the file is no longer what was attached.
    pub fn check(&self, size: u64) -> Option<&Path> {
        let (path, modified) = match self {
            Source::Copy { path, .. } => (path, None),
            Source::Original { path, modified } => (path, *modified),
            Source::Memory(_) | Source::Gone => return None,
        };
        let data = std::fs::metadata(path).ok()?;
        (data.is_file() && data.len() == size && (modified.is_none() || data.modified().ok() == modified)).then_some(path)
    }

    pub fn read(&self, size: u64, limit: u64) -> Option<Vec<u8>> {
        match self {
            Source::Memory(bytes) => Some(bytes.to_vec()),
            _ if size > limit => None,
            _ => std::fs::read(self.check(size)?).ok(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Outgoing {
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub is_image: bool,
    pub source: Source,
    /// The copy the server got earlier, which it keeps for a day.
    pub uploaded: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// In percent.
    Progress(u8),
    /// The server expects the bytes under this id.
    Named(String),
    Ready(String),
    /// Neither side has the bytes any more.
    Missing,
    Failed(String),
}

struct Trouble {
    text: String,
    /// It broke with the connection, so it is worth another try on the next one.
    is_passing: bool,
}

impl Trouble {
    fn lasting(text: impl Into<String>) -> Self {
        Self { text: text.into(), is_passing: false }
    }

    fn passing(text: impl Into<String>) -> Self {
        Self { text: text.into(), is_passing: true }
    }

    /// `text` unless the reason says more.
    fn call<E: Serialize>(error: &CallError<E>, text: &str) -> Self {
        match error {
            CallError::NotConnected | CallError::Lost => Self::passing(NOT_CONNECTED),
            CallError::Failed(error) if serde_json::to_value(error).is_ok_and(|error| error["_tag"] == "EnvironmentAuthorizationError") => Self::lasting(CANNOT_UPLOAD),
            _ => Self::lasting(text),
        }
    }
}

/// Ends its task when it is dropped.
pub struct Running(pub JoinHandle<()>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Uploads one attachment, however often the connection comes and goes meanwhile.
pub async fn upload(server: Server, turn: Arc<Semaphore>, file: Outgoing, say: impl Fn(Step)) {
    let mut state = server.environment().state();
    loop {
        if state.wait_for(|state| matches!(state, State::Ready { .. })).await.is_err() {
            return;
        }
        let trouble = {
            let Ok(_permit) = turn.acquire().await else { return };
            match attempt(&server, &file, &say).await {
                Ok(step) => return say(step),
                Err(trouble) => trouble,
            }
        };
        say(Step::Failed(trouble.text));
        if !trouble.is_passing || state.wait_for(|state| !matches!(state, State::Ready { .. })).await.is_err() {
            return;
        }
    }
}

async fn attempt(server: &Server, file: &Outgoing, say: &impl Fn(Step)) -> Result<Step, Trouble> {
    if let Some(id) = &file.uploaded {
        match server.address(&file.reference(id)).await {
            Ok(_) => return Ok(Step::Ready(id.clone())),
            Err(CallError::Failed(AssetsCreateUrlError::AssetAttachmentNotFoundError(_))) => {}
            Err(CallError::NotConnected | CallError::Lost) => return Err(Trouble::passing(NOT_CONNECTED)),
            Err(_) => return Err(Trouble::lasting("Uploaded file could not be verified. Retry when the server reconnects.")),
        }
    }
    let content = {
        let (source, size) = (file.source.clone(), file.size);
        let find = move || match &source {
            Source::Memory(bytes) => Some(Upload::Bytes(bytes.to_vec().into())),
            source => source.check(size).map(|path| Upload::File(path.to_owned())),
        };
        tokio::task::spawn_blocking(find).await.ok().flatten()
    };
    let Some(content) = content else {
        return if file.uploaded.is_some() || file.source == Source::Gone { Ok(Step::Missing) } else { Err(Trouble::lasting("Original file is no longer available")) };
    };
    let mut input = json!({ "name": file.name, "mimeType": file.mime, "sizeBytes": file.size });
    if !file.is_image {
        input["type"] = "file".into();
    }
    let input = serde_json::from_value(input).map_err(|_| Trouble::lasting("Upload could not start"))?;
    let named = timeout(CALL_LIMIT, server.environment().call::<AttachmentsCreateUploadUrl>(&input)).await;
    let named = named.map_err(|_| Trouble::passing("Upload timed out"))?.map_err(|error| Trouble::call(&error, "Upload could not start"))?;
    say(Step::Named(named.attachment_id.clone()));
    let (sent, mut received) = watch::channel(0);
    let transfer = server.http().upload(&named.relative_url, &file.mime, content, sent);
    tokio::pin!(transfer);
    let (started, mut shown) = (Instant::now(), None);
    let result = loop {
        tokio::select! {
            result = &mut transfer => break result,
            Ok(()) = received.changed() => {
                let bytes = *received.borrow_and_update();
                // In steps of five, so a fast upload does not redraw the window for every chunk.
                let percent = (bytes * 20 / file.size.max(1)).min(20) as u8 * 5;
                if started.elapsed() > QUIET && shown != Some(percent) {
                    shown = Some(percent);
                    say(Step::Progress(percent));
                }
            }
        }
    };
    match result {
        Ok(()) => Ok(Step::Ready(named.attachment_id)),
        Err(HttpError::Failed(Failure::Timeout(_))) => Err(Trouble::passing("Upload timed out")),
        Err(HttpError::Failed(Failure::Network(_))) => Err(Trouble::passing("Upload failed")),
        Err(HttpError::Refused { status, detail }) if detail.is_empty() || detail.len() > 200 => Err(Trouble::lasting(format!("Upload rejected ({status})"))),
        Err(HttpError::Refused { status, detail }) => Err(Trouble::lasting(format!("Upload rejected ({status}): {detail}"))),
        Err(HttpError::File(_)) => Err(Trouble::lasting("Original file is no longer available")),
        Err(HttpError::Failed(_) | HttpError::NotFound | HttpError::TooLarge) => Err(Trouble::lasting("Upload failed")),
    }
}

impl Outgoing {
    fn reference(&self, id: &str) -> Value {
        reference(id, &self.name, &self.mime)
    }
}

fn reference(id: &str, name: &str, mime: &str) -> Value {
    json!({ "_tag": "attachment", "attachmentId": id, "fileName": name, "mimeType": mime })
}

/// Lets the server drop an upload no message uses. It drops forgotten ones itself after a day.
pub async fn discard(server: Server, id: String) {
    if let Ok(input) = serde_json::from_value(json!({ "attachmentId": id })) {
        let _ = timeout(CALL_LIMIT, server.environment().call::<AttachmentsDelete>(&input)).await;
    }
}

fn explain(error: HttpError) -> String {
    match error {
        HttpError::Failed(Failure::Network(text) | Failure::Timeout(text) | Failure::Server(text)) => text,
        HttpError::Failed(_) => "Reconnect to this environment and try again.".into(),
        HttpError::NotFound => "The file may have been moved or deleted.".into(),
        HttpError::Refused { detail, .. } if !detail.is_empty() => detail,
        HttpError::Refused { status, .. } => format!("The server refused the request ({status})."),
        HttpError::TooLarge => "The file is larger than expected.".into(),
        HttpError::File(text) => text,
    }
}

async fn asset(server: &Server, id: &str, name: &str, mime: &str) -> Result<String, String> {
    server.address(&reference(id, name, mime)).await.map_err(|error| match error {
        CallError::Failed(AssetsCreateUrlError::AssetAttachmentNotFoundError(_)) => explain(HttpError::NotFound),
        CallError::NotConnected | CallError::Lost => "Reconnect to this environment and try again.".into(),
        error => crate::live::describe(&error),
    })
}

/// Reads an attachment the server has, up to `limit` bytes.
pub async fn fetch(server: Server, id: String, name: String, mime: String, limit: u64) -> Result<Vec<u8>, String> {
    let address = asset(&server, &id, &name, &mime).await?;
    let Fetched { body, .. } = server.http().fetch(&address, limit as usize).await.map_err(explain)?;
    Ok(body.to_vec())
}

pub async fn download(server: Server, id: String, name: String, mime: String, target: PathBuf) -> Result<(), String> {
    let address = asset(&server, &id, &name, &mime).await?;
    server.http().download(&address, &target, watch::Sender::new(0)).await.map_err(explain)
}
