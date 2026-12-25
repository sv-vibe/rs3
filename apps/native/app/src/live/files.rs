//! A thread's folder and the server it is on, for the views that work with files.
use super::{Live, Remote, commands::describe};
use crate::model::split;
use gpui_kit::SharedString;
use rs3_core::{
    net::{CallError, HttpError, State, Subscription},
    store::Via,
};
use rs3_wire::{Rpc, methods::AssetsCreateUrl};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::{runtime::Handle, sync::watch, time::timeout};

const ANSWER_LIMIT: Duration = Duration::from_secs(60);

/// Why something with a file did not work.
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    NotConnected,
    /// It was sent and no answer came.
    Unknown,
    /// `code` is the server's own word for it, such as `changed_on_disk`.
    Refused { code: String, text: String, details: Value },
}

impl Problem {
    pub fn text(&self) -> SharedString {
        match self {
            Problem::NotConnected => "This environment is not connected.".into(),
            Problem::Unknown => "The connection dropped before this finished.".into(),
            Problem::Refused { text, .. } => text.clone().into(),
        }
    }

    pub fn is(&self, name: &str) -> bool {
        matches!(self, Problem::Refused { code, .. } if code == name)
    }

    fn plain(text: impl Into<String>) -> Self {
        Problem::Refused { code: String::new(), text: text.into(), details: Value::Null }
    }

    fn of<E: Serialize>(error: CallError<E>) -> Self {
        match &error {
            CallError::NotConnected => Problem::NotConnected,
            CallError::Lost => Problem::Unknown,
            CallError::Failed(failed) => {
                let details = serde_json::to_value(failed).unwrap_or_default();
                let code = ["failure", "reason", "_tag"].iter().find_map(|key| details[key].as_str()).unwrap_or_default().to_owned();
                Problem::Refused { code, text: describe(&error), details }
            }
            _ => Problem::plain(describe(&error)),
        }
    }
}

impl From<HttpError> for Problem {
    fn from(error: HttpError) -> Self {
        match error {
            HttpError::Failed(failure) => Problem::plain(super::environment::explain(&failure)),
            HttpError::NotFound => Problem::Refused { code: "not_found".into(), text: "The file could not be loaded. Reconnect and try again.".into(), details: Value::Null },
            HttpError::Refused { detail, .. } if !detail.is_empty() => Problem::plain(detail),
            HttpError::Refused { status, .. } => Problem::plain(format!("The server answered with status {status}.")),
            HttpError::TooLarge => Problem::Refused { code: "too_large".into(), text: "This file is too large to show.".into(), details: Value::Null },
            HttpError::File(text) => Problem::plain(text),
        }
    }
}

/// A file the server lends for a while at an address that opens nothing else.
#[derive(Clone, Debug, Default)]
pub struct Asset {
    pub url: String,
    /// Changes only with the file.
    pub revision: Option<String>,
    /// Ties an MCP app's document to the address it was asked for.
    pub proof: Option<String>,
}

#[derive(Clone)]
pub struct Workspace {
    remote: Arc<Remote>,
    runtime: Handle,
    /// The thread's id on its server; a thread that has not started has none.
    pub thread: Option<String>,
    pub folder: String,
    pub project: SharedString,
    /// How the app reaches the server; `None` for an address the user added.
    via: Option<Via>,
}

impl PartialEq for Workspace {
    fn eq(&self, other: &Self) -> bool {
        self.remote.id == other.remote.id && self.folder == other.folder && self.thread == other.thread
    }
}

impl Live {

    /// The folder a thread works in, or `None` while its project is not known.
    pub fn workspace(&self, key: &str) -> Option<Workspace> {
        let remote = self.remote(key)?;
        let via = self.via(&remote.id);
        let id = split(key).1;
        let (thread, folder, project) = {
            let state = remote.shell.lock().unwrap();
            let shell = state.shell()?;
            let thread = shell.threads.iter().find(|thread| thread.id == id);
            let project = id.strip_prefix("new:").or(thread.map(|thread| thread.project_id.as_str()))?;
            let project = shell.projects.iter().find(|held| held.id == project)?;
            let folder = thread.and_then(|thread| thread.worktree_path.clone()).unwrap_or_else(|| project.workspace_root.clone());
            (thread.map(|thread| thread.id.clone()), folder, project.title.clone().into())
        };
        Some(Workspace { remote, runtime: self.runtime.handle().clone(), thread, folder, project, via })
    }

    /// Whether the environment's disk is this computer's own.
    pub fn environment_is_local(&self, environment: &str) -> bool {
        let Some(joined) = self.joined.iter().find(|joined| joined.remote.id == environment) else { return false };
        match &joined.via {
            Some(via) => local_via(via),
            None => joined.remote.is_loopback() && joined.remote.is_this_machine(),
        }
    }
}

impl Remote {
    pub(crate) fn is_loopback(&self) -> bool {
        let state = self.environment.state();
        let State::Ready { address } = &*state.borrow() else { return false };
        let host = address.split_once("://").map_or(address.as_str(), |(_, rest)| rest);
        ["127.", "localhost", "[::1]"].iter().any(|local| host.starts_with(local))
    }

    /// Whether a pasted loopback address is provably this computer, not a tunnel to another one.
    pub(crate) fn is_this_machine(&self) -> bool {
        let facts = self.facts.lock().unwrap();
        let platform = facts.editors["platform"].as_str().unwrap_or_default();
        let local_platform = match std::env::consts::OS {
            "macos" => "darwin",
            other => other,
        };
        if platform != local_platform {
            return false;
        }
        let server = facts.machine.host.name.trim();
        let local = local_hostname();
        !server.is_empty() && server.eq_ignore_ascii_case(local.trim())
    }
}

fn local_hostname() -> String {
    #[cfg(windows)]
    {
        std::env::var("COMPUTERNAME").unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        std::fs::read_to_string("/proc/sys/kernel/hostname").or_else(|_| std::fs::read_to_string("/etc/hostname")).unwrap_or_default()
    }
}

/// Connections this app starts itself are this computer's; WSL is another machine for opening files.
pub(crate) fn local_via(via: &Via) -> bool {
    crate::desktop::is_local(Some(via)) && !matches!(via, Via::Wsl { .. })
}

impl Workspace {
    /// Names the folder among all environments, for what is remembered about it.
    pub fn key(&self) -> String {
        format!("{}:{}", self.remote.id, self.folder)
    }

    pub fn environment(&self) -> &str {
        &self.remote.id
    }

    pub fn is_connected(&self) -> bool {
        matches!(*self.remote.environment.state().borrow(), State::Ready { .. })
    }

    /// Whether this sign-in may do something. `None` until the server has said.
    pub fn may(&self, permission: &str) -> Option<bool> {
        self.remote.facts.lock().unwrap().permissions.as_ref().map(|held| held.iter().any(|other| other == permission))
    }

    /// The environment's name for people.
    pub fn label(&self) -> String {
        let label = self.remote.facts.lock().unwrap().label.clone();
        if label.is_empty() { self.remote.id.clone() } else { label }
    }

    /// The editors to open a file in: only when the server runs on this machine, which starts them. WSL can.
    pub fn editors(&self) -> Vec<String> {
        if !(self.is_local() || matches!(self.via, Some(Via::Wsl { .. }))) || self.may("orchestration:operate") != Some(true) {
            return vec![];
        }
        let facts = self.remote.facts.lock().unwrap();
        facts.editors["available"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
    }

    /// What revealing a file in the system's file manager is called, where that works.
    pub fn reveal_label(&self) -> Option<&'static str> {
        if !self.editors().iter().any(|editor| editor == "file-manager") {
            return None;
        }
        let facts = self.remote.facts.lock().unwrap();
        (facts.editors["reveals"] == true).then(|| match (facts.editors["manager"].as_str(), facts.editors["platform"].as_str()) {
            (Some("finder"), _) | (None, Some("darwin")) => "Reveal in Finder",
            (Some("file-explorer"), _) | (None, Some("windows")) => "Reveal in File Explorer",
            _ => "Reveal in Files",
        })
    }

    pub fn is_local(&self) -> bool {
        match &self.via {
            Some(via) => local_via(via),
            None => self.remote.is_loopback() && self.remote.is_this_machine(),
        }
    }

    /// The server's address now in use, such as `http://127.0.0.1:3773`.
    pub fn address(&self) -> Option<String> {
        match &*self.remote.environment.state().borrow() {
            State::Ready { address } => Some(address.trim_end_matches('/').to_owned()),
            _ => None,
        }
    }

    pub async fn call<R>(&self, input: Value) -> Result<R::Output, Problem>
    where
        R: Rpc + 'static,
        R::Input: DeserializeOwned + Send + Sync,
        R::Output: Send,
        R::Error: Serialize + Send,
    {
        let input = serde_json::from_value::<R::Input>(input).map_err(|error| Problem::plain(error.to_string()))?;
        let environment = self.remote.environment.clone();
        let answer = self.runtime.spawn(async move { timeout(ANSWER_LIMIT, environment.call::<R>(&input)).await });
        match answer.await {
            Ok(Ok(answer)) => answer.map_err(Problem::of),
            Ok(Err(_)) => Err(Problem::Unknown),
            Err(error) => Err(Problem::plain(error.to_string())),
        }
    }

    /// Follows a stream for as long as what it returns is held.
    pub fn follow<R>(&self, input: Value) -> Option<Subscription<R>>
    where
        R: Rpc,
        R::Input: DeserializeOwned + Clone + Send + 'static,
    {
        let input = serde_json::from_value::<R::Input>(input).ok()?;
        Some(self.remote.environment.subscribe::<R>(move || input.clone()))
    }

    pub async fn asset(&self, resource: Value) -> Result<Asset, Problem> {
        let created = self.call::<AssetsCreateUrl>(json!({ "resource": resource })).await?;
        Ok(Asset { url: created.relative_url, revision: created.file_revision, proof: created.mcp_app_document_proof })
    }

    /// A file of this folder, or one named by its whole path, as something the server can lend.
    /// `whole` asks for the bytes of any file, which are not shown by the server's own page.
    pub fn resource(&self, path: &str, whole: bool) -> Value {
        let path = self.absolute(path);
        let mut resource = match &self.thread {
            Some(thread) => json!({ "_tag": "media-file", "threadId": thread, "path": path }),
            None => json!({ "_tag": "draft-workspace-file", "cwd": self.folder, "path": path }),
        };
        if whole {
            resource["disposition"] = "attachment".into();
        }
        resource
    }

    pub async fn fetch(&self, url: &str, limit: usize) -> Result<Vec<u8>, Problem> {
        Ok(self.remote.http.fetch(url, limit).await?.body.to_vec())
    }

    pub async fn download(&self, url: &str, target: &Path, progress: watch::Sender<u64>) -> Result<(), Problem> {
        Ok(self.remote.http.download(url, target, progress).await?)
    }

    pub fn absolute(&self, path: &str) -> String {
        if is_absolute(path) {
            return path.into();
        }
        let separator = if self.folder.contains('\\') && !self.folder.starts_with('/') { '\\' } else { '/' };
        let path = if separator == '\\' { path.replace('/', "\\") } else { path.to_owned() };
        format!("{}{separator}{path}", self.folder.trim_end_matches(['/', '\\']))
    }

    /// The path below this folder, or `None` for a file elsewhere.
    pub fn relative(&self, path: &str) -> Option<String> {
        if !is_absolute(path) {
            return Some(path.trim_start_matches("./").to_owned());
        }
        let rest = path.strip_prefix(self.folder.trim_end_matches(['/', '\\']))?;
        rest.starts_with(['/', '\\']).then(|| rest.trim_start_matches(['/', '\\']).replace('\\', "/"))
    }
}

pub fn is_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with(['/', '~']) || path.starts_with("\\\\") || bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'/' | b'\\')
}
