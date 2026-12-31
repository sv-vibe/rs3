//! What the diff panel asks of a thread and its server.
use super::{Joined, Live, Remote, commands::{Outcome, describe, on_thread}};
use crate::model::split;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui_kit::{App, Image, ImageFormat, SharedString, Task};
use rs3_core::{
    diff::{Restore, ReviewComment, Turn, can_restore, revert_checkpoint, reverts, turns},
    net::{CallError, State},
    state::{Item as _, ThreadState, ThreadStatus},
};
use rs3_wire::{Rpc, generated::{OrchestrationV2RunStatus as RunStatus, OrchestrationV2TurnItem as TurnItem}, methods::AssetsCreateUrl};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::time::timeout;

const ANSWER_LIMIT: Duration = Duration::from_secs(120);
const REWIND_LIMIT: Duration = Duration::from_secs(120);
const MOST_IMAGE: usize = 32 << 20;

#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    NotConnected,
    /// This device may not do that on this server.
    NotAllowed,
    Said(SharedString),
}

impl Refusal {
    pub fn text(&self) -> SharedString {
        match self {
            Refusal::NotConnected => "The environment is not connected.".into(),
            Refusal::NotAllowed => "This connection cannot read local diffs.".into(),
            Refusal::Said(text) => text.clone(),
        }
    }
}

/// A repository besides the thread's folder that its turns changed.
#[derive(Clone, Debug, PartialEq)]
pub struct Repository {
    pub path: SharedString,
    pub name: SharedString,
    pub folder: String,
}

/// Where a thread works and what it has done.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Workplace {
    pub folder: String,
    pub project: SharedString,
    pub turns: Vec<Turn>,
    pub repositories: Vec<Repository>,
    /// The thread's history is here, so that a missing turn is a gone one.
    pub is_loaded: bool,
    pub reads_groups: bool,
}

/// How far the files can be taken back with the conversation.
#[derive(Clone, Debug, PartialEq)]
pub struct Rewind {
    pub number: i64,
    pub attachments: Vec<crate::model::Attachment>,
    key: SharedString,
    witness: String,
    epoch: u64,
    sequence: i64,
    latest: Option<String>,
    worktree: Option<String>,
    checkpoint: String,
    scope: String,
    pub message: String,
    pub text: SharedString,
    pub restore: Option<Restore>,
    /// Asks whether the project folder of a task folder has snapshots, which decides what a
    /// missing one leaves to restore.
    pub task_folder: Option<String>,
}

impl Rewind {
    fn command(&self, current: Option<&Self>, restore: Option<Restore>) -> Option<Value> {
        if current != Some(self) {
            return None;
        }
        if let Some(kind) = restore {
            match kind {
                Restore::Files if self.restore != Some(kind) => return None,
                Restore::Repositories if self.task_folder.is_none() => return None,
                _ => {}
            }
        }
        Some(on_thread("checkpoint.rollback", split(&self.key).1, json!({
            "scopeId": self.scope, "checkpointId": self.checkpoint, "restoreFiles": restore.is_some(),
        })))
    }
}

fn refused<E: Serialize>(error: CallError<E>) -> Refusal {
    match &error {
        CallError::NotConnected | CallError::Lost => Refusal::NotConnected,
        CallError::Failed(inner) if serde_json::to_value(inner).is_ok_and(|inner| inner["_tag"] == "EnvironmentAuthorizationError") => Refusal::NotAllowed,
        _ => Refusal::Said(describe(&error).into()),
    }
}

async fn ask<R: Rpc + 'static>(remote: &Remote, input: Value) -> Result<R::Output, Refusal>
where
    R::Input: DeserializeOwned + Send + Sync,
    R::Output: Send,
    R::Error: Serialize + Send,
{
    let input = serde_json::from_value(input).map_err(|error| Refusal::Said(error.to_string().into()))?;
    match timeout(ANSWER_LIMIT, remote.environment.call::<R>(&input)).await {
        Ok(answer) => answer.map_err(refused),
        Err(_) => Err(Refusal::Said("The server took too long to answer.".into())),
    }
}

impl Live {
    fn joined(&self, key: &str) -> Option<&Joined> {
        self.joined.iter().find(|joined| joined.remote.id == split(key).0)
    }

    /// Reads the state of a thread that is open or was a moment ago.
    fn with_thread<T>(&self, key: &str, read: impl FnOnce(&ThreadState) -> T) -> Option<T> {
        let kept = self.joined(key)?.kept.get(split(key).1)?.clone();
        let kept = kept.lock().unwrap();
        Some(read(&kept.state))
    }

    /// Asks the server that `key` lives on. Dropping the task gives up the answer.
    pub fn call<R: Rpc + 'static>(&self, key: &str, input: Value, cx: &App) -> Task<Result<R::Output, Refusal>>
    where
        R::Input: DeserializeOwned + Send + Sync,
        R::Output: Send + 'static,
        R::Error: Serialize + Send,
    {
        let Some(remote) = self.remote(key) else { return Task::ready(Err(Refusal::NotConnected)) };
        let work = self.runtime.spawn(async move { ask::<R>(&remote, input).await });
        cx.background_executor().spawn(async move { work.await.unwrap_or(Err(Refusal::NotConnected)) })
    }

    /// Follows a server stream across reconnections, until the receiver is dropped.
    pub fn watch<R: Rpc + 'static>(&self, key: &str, input: Value) -> Option<UnboundedReceiver<Result<R::Output, Refusal>>>
    where
        R::Input: DeserializeOwned + Clone + Send + Sync + 'static,
        R::Output: Send + 'static,
        R::Error: Serialize + Send,
    {
        let remote = self.remote(key)?;
        let input: R::Input = serde_json::from_value(input).ok()?;
        let (send, receive) = unbounded();
        self.runtime.spawn(async move {
            let mut updates = remote.environment.subscribe::<R>(move || input.clone());
            loop {
                tokio::select! {
                    update = updates.next() => match update {
                        Some(update) => if send.unbounded_send(update.map_err(refused)).is_err() { return },
                        None => return,
                    },
                    () = async { while !send.is_closed() { tokio::time::sleep(Duration::from_secs(1)).await } } => return,
                }
            }
        });
        Some(receive)
    }

    pub fn workplace(&self, key: &str) -> Option<Workplace> {
        let id = split(key).1;
        let remote = &self.joined(key)?.remote;
        let mut place = {
            let state = remote.shell.lock().unwrap();
            let shell = state.shell()?;
            let thread = shell.threads.iter().find(|thread| thread.id == id);
            let project = id.strip_prefix("new:").or(thread.map(|thread| thread.project_id.as_str()))?;
            let project = shell.projects.iter().find(|held| held.id == project)?;
            let folder = thread.and_then(|thread| thread.worktree_path.clone()).unwrap_or_else(|| project.workspace_root.clone());
            Workplace { folder, project: project.title.clone().into(), ..Default::default() }
        };
        place.reads_groups = remote.facts.lock().unwrap().capabilities["reviewFileGroups"] == true;
        self.with_thread(key, |state| {
            let Some(projection) = state.projection() else { return };
            place.is_loaded = true;
            place.turns = turns(projection);
            for scope in &projection.checkpoint_scopes {
                if let Some(path) = scope.repository_path.as_ref().filter(|path| place.repositories.iter().all(|known| known.path != **path)) {
                    let name = scope.label.clone().unwrap_or_else(|| scope.cwd.rsplit(['/', '\\']).next().unwrap_or(&scope.cwd).to_owned());
                    place.repositories.push(Repository { path: path.clone().into(), name: name.into(), folder: scope.cwd.clone() });
                }
            }
            place.repositories.sort_by(|a, b| (&a.name, &a.path).cmp(&(&b.name, &b.path)));
        });
        Some(place)
    }

    /// The thread and item a timeline step stands for; a fork's or side chat's step lives elsewhere.
    pub fn step_source(&self, key: &str, item: &str) -> Option<(String, String)> {
        self.with_thread(key, |state| {
            let row = state.projection()?.rows.iter().find(|row| (row.item.id() == item || row.source_item_id == item) && matches!(&*row.item, TurnItem::FileChange(_)))?;
            Some((row.source_thread_id.clone(), row.source_item_id.clone()))
        })?
    }

    /// IDs of editable messages in timeline order. History can prepend rows before a click arrives.
    /// None where the server would refuse.
    pub fn rewinds(&self, key: &str) -> Vec<Option<SharedString>> {
        if !self.can_rewind(key) {
            return vec![];
        }
        self.with_thread(key, |state| {
            let targets: HashMap<String, i64> = reverts(state);
            let rows = state.projection().map_or(&[][..], |projection| &projection.rows);
            rows.iter().filter_map(|row| if let TurnItem::UserMessage(item) = &*row.item { Some(targets.contains_key(&item.message_id).then(|| item.message_id.clone().into())) } else { None }).collect()
        })
        .unwrap_or_default()
    }

    /// Whether the agent of the thread can forget its last turns.
    fn can_rewind(&self, key: &str) -> bool {
        let is_closed = self.is_closed(key);
        let Some(remote) = self.joined(key).map(|joined| &joined.remote) else { return false };
        let instance = {
            let state = remote.shell.lock().unwrap();
            state.shell().and_then(|shell| shell.threads.iter().find(|thread| thread.id == split(key).1)).and_then(|thread| thread.model_selection.instance_id.clone().flatten())
        };
        let facts = remote.facts.lock().unwrap();
        let known = facts.providers.iter().find(|provider| Some(provider.instance_id.as_str()) == instance.as_deref());
        !is_closed && known.is_none_or(|provider| provider.supports_conversation_rollback != Some(false))
    }

    pub fn has_worktree(&self, key: &str) -> bool {
        let Some(joined) = self.joined(key) else { return false };
        let state = joined.remote.shell.lock().unwrap();
        state.shell().is_some_and(|shell| shell.threads.iter().any(|thread| thread.id == split(key).1 && thread.worktree_path.is_some()))
    }

    // Comments on lines. A message only names them; what they say goes along with it.

    pub fn keep_comment(&mut self, comment: ReviewComment) {
        self.records.insert(comment.context_id.clone(), json!(comment));
    }

    pub fn keep_record(&mut self, mut record: Value, label: &str) -> String {
        let id = super::new_id();
        let kind = record["kind"].as_str().unwrap_or_default();
        let label: String = label.replace(['[', ']', '\\', '\n'], " ").chars().take(100).collect();
        let reference = format!("[{label}](rs3-context://v1/{kind}/{id})");
        record["contextId"] = json!(id);
        record["label"] = json!(label);
        self.records.insert(id, record);
        reference
    }

    pub fn restore_records(&mut self, records: Vec<Value>) {
        for record in records {
            if let Some(id) = record["contextId"].as_str() {
                self.records.insert(id.into(), record);
            }
        }
    }

    pub fn held_record(&self, id: &str) -> Option<&Value> { self.records.get(id) }

    pub fn has_comments(&self) -> bool { !self.records.is_empty() }

    pub fn comment(&self, id: &str) -> Option<ReviewComment> {
        serde_json::from_value(self.records.get(id)?.clone()).ok()
    }

    pub fn records_in(&self, text: &str) -> Vec<Value> {
        let mut found = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for rest in text.split("](rs3-context://v1/").skip(1) {
            if let Some((kind, id)) = rest.split_once(')').and_then(|(path, _)| path.split_once('/'))
                && let Some(record) = self.records.get(id)
                && record["kind"] == kind && seen.insert(id) {
                found.push(record.clone());
            }
        }
        found
    }

    pub fn comments_in(&self, text: &str) -> Vec<ReviewComment> {
        self.records_in(text).into_iter().filter_map(|record| serde_json::from_value(record).ok()).collect()
    }

    pub(super) fn context(&self, text: &str) -> Option<Value> {
        let records = self.records_in(text);
        (!records.is_empty()).then(|| json!({ "version": 1, "records": records }))
    }

    /// Learns the comments of a message that goes back to the composer.
    pub fn learn_comments(&mut self, key: &str, message: &str) {
        let records = self.with_thread(key, |state| {
            let found = state.projection()?.messages.iter().find(|held| held.id == message)?;
            Some(found.context.as_ref()?.records.clone())
        });
        self.restore_records(records.flatten().unwrap_or_default());
    }

    /// What editing this user message would do.
    pub fn rewind(&self, key: &str, id: &str) -> Option<Rewind> {
        if !self.is_open(key) || !self.can_rewind(key) {
            return None;
        }
        let (worktree, latest) = {
            let state = self.joined(key)?.remote.shell.lock().unwrap();
            let thread = state.shell()?.threads.iter().find(|thread| thread.id == split(key).1)?;
            if thread.active_run_id.is_some() || thread.deleted_at.is_some() {
                return None;
            }
            (thread.worktree_path.clone(), thread.latest_run_id.clone())
        };
        let owner = self.joined(key)?.kept.get(split(key).1)?.lock().unwrap().owner;
        self.with_thread(key, |state| {
            let projection = state.projection()?;
            if state.status() != ThreadStatus::Live || projection.thread.id != split(key).1 {
                return None;
            }
            let message = projection.rows.iter().filter_map(|row| if let TurnItem::UserMessage(item) = &*row.item { Some(item) } else { None }).find(|item| item.message_id == id)?;
            let number = *reverts(state).get(&message.message_id)?;
            let ended = |status: &RunStatus| matches!(status, RunStatus::Completed | RunStatus::Interrupted | RunStatus::Failed | RunStatus::Cancelled);
            if projection.runs.iter().any(|run| !ended(&run.status) && run.status != RunStatus::RolledBack) {
                return None;
            }
            // The newest run that has to go tells when the whole rewind is done.
            let witness = projection.runs.iter().filter(|run| run.ordinal > number && ended(&run.status)).max_by_key(|run| run.ordinal)?.id.clone();
            let target = revert_checkpoint(projection, number)?;
            let is_missing = target.status.as_str() == "missing";
            // The server only puts files back in a thread's own worktree.
            let restore = worktree.as_ref().and_then(|_| can_restore(projection, Some(target), None));
            Some(Rewind {
                key: key.to_owned().into(), witness, epoch: owner, sequence: state.sequence(), latest, worktree: worktree.clone(),
                checkpoint: target.id.clone(), scope: target.scope_id.clone(),
                number, message: message.message_id.clone(), text: message.text.clone().into(),
                attachments: message.attachments.iter().filter_map(crate::attachments::from_wire).collect(), restore, task_folder: worktree.filter(|_| is_missing),
            })
        })?
    }

    /// Whether a missing snapshot still leaves repositories to restore, once the task folder is known.
    pub fn restore_in(&self, key: &str, number: i64, project_is_worktree: Option<bool>) -> Option<Restore> {
        self.with_thread(key, |state| state.projection().and_then(|projection| can_restore(projection, revert_checkpoint(projection, number), project_is_worktree)))?
    }

    /// Takes the thread back to the confirmed checkpoint. Answers once that shows in the thread,
    /// with the repositories that kept their changes for want of a snapshot.
    pub fn take_back_to(&self, rewind: &Rewind, restore: Option<Restore>, cx: &App) -> Task<Result<Vec<String>, SharedString>> {
        let key = &rewind.key;
        let Some((remote, kept)) = self.joined(key).and_then(|joined| Some((joined.remote.clone(), joined.kept.get(split(key).1)?.clone()))) else { return Task::ready(Err("The environment is not connected.".into())) };
        if !matches!(*remote.environment.state().borrow(), State::Ready { .. }) {
            return Task::ready(Err("The environment is not connected.".into()));
        }
        let current = self.rewind(key, &rewind.message);
        let Some(command) = rewind.command(current.as_ref(), restore) else {
            return Task::ready(Err("The thread has changed. Select a message to rewind again.".into()));
        };
        let request = command["commandId"].as_str().unwrap().to_owned();
        let witness = rewind.witness.clone();
        let work = self.runtime.spawn(async move {
            let sent = remote.dispatch(command).await;
            match sent {
                Outcome::Refused(reason) => return Err(reason.into()),
                Outcome::NotConnected => return Err("The environment is not connected.".into()),
                // Without an answer the thread itself still tells how it ended.
                Outcome::Done | Outcome::Unknown => {}
            }
            let watched = async {
                loop {
                    let ended = {
                        let kept = kept.lock().unwrap();
                        kept.state.projection().and_then(|projection| {
                            let thread = serde_json::to_value(&projection.thread).unwrap_or_default();
                            let failure = &thread["rollbackFailure"];
                            if failure["requestId"] == request.as_str() {
                                return Some(Err(SharedString::from(failure["message"].as_str().unwrap_or("Failed to revert thread state.").to_owned())));
                            }
                            let is_back = projection.runs.iter().any(|run| run.id == witness && run.status == RunStatus::RolledBack);
                            is_back.then(|| {
                                let left = &thread["rollbackUnrestored"];
                                let names = left["repositories"].as_array().filter(|_| left["requestId"] == request.as_str());
                                Ok(names.into_iter().flatten().filter_map(|name| name.as_str().map(str::to_owned)).collect())
                            })
                        })
                    };
                    match ended {
                        Some(ended) => return ended,
                        None => tokio::time::sleep(Duration::from_millis(100)).await,
                    }
                }
            };
            timeout(REWIND_LIMIT, watched).await.unwrap_or_else(|_| Err("Timed out waiting for the thread to rewind.".into()))
        });
        cx.background_executor().spawn(async move { work.await.unwrap_or(Err("Failed to revert thread state.".into())) })
    }

    /// An image of the working tree, as it is now.
    pub fn workspace_image(&self, key: &str, folder: &str, path: String, cx: &App) -> Task<Option<Arc<Image>>> {
        let Some(remote) = self.remote(key) else { return Task::ready(None) };
        let thread = split(key).1;
        let resource = if thread.starts_with("new:") { json!({ "_tag": "draft-workspace-file", "cwd": folder, "path": path }) } else { json!({ "_tag": "workspace-file", "threadId": thread, "path": path }) };
        let work = self.runtime.spawn(async move {
            let asset = ask::<AssetsCreateUrl>(&remote, json!({ "resource": resource })).await.ok()?;
            let url = serde_json::to_value(&asset).ok()?["relativeUrl"].as_str()?.to_owned();
            let fetched = remote.http.fetch(&url, MOST_IMAGE).await.ok()?;
            let format = match path.rsplit('.').next()?.to_lowercase().as_str() {
                "png" => ImageFormat::Png,
                "jpg" | "jpeg" => ImageFormat::Jpeg,
                "gif" => ImageFormat::Gif,
                "webp" => ImageFormat::Webp,
                "svg" => ImageFormat::Svg,
                "bmp" => ImageFormat::Bmp,
                "ico" => ImageFormat::Ico,
                _ => return None,
            };
            let bytes = fetched.body.to_vec();
            let bytes = if format == ImageFormat::Svg { crate::svg::without_files(bytes)? } else { bytes };
            Some(Arc::new(Image::from_bytes(format, bytes)))
        });
        cx.background_executor().spawn(async move { work.await.ok().flatten() })
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_completed_turn_or_replaced_worktree_invalidates_an_open_file_revert() {
        let asked = Rewind {
            key: "server/thread".into(), epoch: 1, sequence: 10, latest: Some("two".into()), witness: "two".into(),
            worktree: Some("/work/a".into()), checkpoint: "before".into(), scope: "project".into(),
            number: 1, message: "prompt".into(), text: "Change a file".into(), attachments: vec![],
            restore: Some(Restore::Files), task_folder: None,
        };
        let command = |current: &Rewind| asked.command(Some(current), Some(Restore::Files));
        assert_eq!(command(&asked).unwrap()["checkpointId"], "before");
        let later = Rewind { sequence: 20, latest: Some("three".into()), witness: "three".into(), ..asked.clone() };
        assert!(command(&later).is_none());
        let moved = Rewind { worktree: Some("/work/b".into()), ..asked.clone() };
        assert!(command(&moved).is_none());
    }
}
