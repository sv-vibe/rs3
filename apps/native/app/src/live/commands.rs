//! What the user asks a server to do. Nothing here is ever sent twice.
use super::{Remote, requests::Wish};
use crate::{attachments, composer::Mode, model::{Attachment, Setup}, requests::{Answer, Selection, wire::{self, Call}}};
use rs3_core::net::CallError;
use rs3_wire::{
    generated::{ModelSelection, OrchestrationV2Command as Command, OrchestrationV2ThreadLaunchInput as LaunchInput, OrchestrationV2ThreadShell as ThreadShell, ProviderApprovalDecision as Decision, RuntimeMode, ThreadGroup, ThreadEnvMode},
    methods::{OrchestrationDispatchCommand, OrchestrationGetArchivedShellSnapshot, OrchestrationLaunchThread, ProjectsListEntries, VcsListRefs},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::timeout;

const ANSWER_LIMIT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Done,
    /// Nothing was sent.
    NotConnected,
    /// It was sent and no answer came: the server may or may not have acted on it.
    Unknown,
    Refused(String),
}

/// The server's own sentence, for people.
pub fn describe<E: Serialize>(error: &CallError<E>) -> String {
    match error {
        CallError::NotConnected | CallError::Lost => "The connection dropped before this finished.".into(),
        CallError::Defect(text) | CallError::Unreadable(text) => text.clone(),
        CallError::Failed(error) => {
            let error = serde_json::to_value(error).unwrap_or_default();
            let text = |key: &str| error[key].as_str().filter(|text| !text.is_empty()).map(str::to_owned);
            text("detail").or_else(|| text("message")).unwrap_or_else(|| "An error occurred.".into())
        }
    }
}

pub(super) fn outcome<T, E: Serialize>(result: Result<Result<T, CallError<E>>, tokio::time::error::Elapsed>) -> Outcome {
    match result {
        Ok(Ok(_)) => Outcome::Done,
        Ok(Err(CallError::NotConnected)) => Outcome::NotConnected,
        // An answer came, only not one this build can read.
        Ok(Err(CallError::Lost | CallError::Unreadable(_))) | Err(_) => Outcome::Unknown,
        Ok(Err(error)) => Outcome::Refused(describe(&error)),
    }
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// A command that names only its thread, and what `more` adds.
pub fn on_thread(kind: &str, thread: &str, more: Value) -> Value {
    let mut command = json!({ "type": kind, "commandId": new_id(), "threadId": thread });
    if let (Some(command), Value::Object(more)) = (command.as_object_mut(), more) {
        command.extend(more);
    }
    command
}

/// What a thread is called until it has a better title.
fn title_of(text: &str, files: &[Attachment]) -> String {
    let title: String = crate::composer::spoken(text).split_whitespace().collect::<Vec<_>>().join(" ");
    match title.char_indices().nth(50) {
        Some((end, _)) => format!("{}...", title[..end].trim_end()),
        None if title.is_empty() => attachments::title(files),
        None => title,
    }
}

pub fn message(thread: &str, message: &str, text: &str, files: &[Attachment], context: Option<Value>, mode: Mode, model: Option<&Selection>) -> Value {
    let mut more = json!({
        "createdBy": "user", "creationSource": "web", "messageId": message, "text": text, "attachments": files.iter().map(attachments::to_wire).collect::<Vec<_>>(),
        // The server names a side chat or a fork after its first message.
        "titleSeed": title_of(text, files),
        "dispatchMode": { "type": if mode == Mode::Queue { "queue_after_active" } else { "start_immediately" } },
    });
    if let Some(context) = context { more["context"] = context; }
    match mode {
        Mode::Auto => more["deliveryIntent"] = "auto".into(),
        Mode::Fresh => more["freshContext"] = true.into(),
        Mode::Steer => more["deliveryIntent"] = "steer".into(),
        Mode::Queue => {}
    }
    if let Some(model) = model {
        more["modelSelection"] = json!(ModelSelection::from(model));
    }
    on_thread("message.dispatch", thread, more)
}

impl Remote {
    pub async fn dispatch(&self, command: Value) -> Outcome {
        match serde_json::from_value::<Command>(command) {
            Ok(command) if !matches!(command, Command::Unknown(_)) => self.command(command).await,
            Ok(_) => Outcome::Refused("This client cannot build that command.".into()),
            Err(error) => Outcome::Refused(error.to_string()),
        }
    }

    pub async fn command(&self, command: Command) -> Outcome {
        let answer = {
            let _runtime = self.runtime.enter();
            timeout(ANSWER_LIMIT, self.environment.call::<OrchestrationDispatchCommand>(&command))
        };
        outcome(answer.await)
    }

    pub async fn decline(&self, thread: &str, request: &str, feedback: Option<String>) -> Outcome {
        let answer = Answer::Approval { thread: thread.to_owned().into(), request: request.to_owned().into(), decision: Decision::Decline, feedback };
        match wire::call(answer, new_id()) {
            Call::Dispatch(command) => self.command(command).await,
            Call::Secret(_) => unreachable!("an approval is a command"),
        }
    }

    /// Stops the thread's work, as the web app's Stop does.
    pub async fn stop(&self, thread: &str, run: Option<&str>) -> Outcome {
        let can_stop_thread = self.facts.lock().unwrap().capabilities["threadStop"] == true;
        match run {
            Some(run) if !can_stop_thread => self.dispatch(on_thread("run.interrupt", thread, json!({ "runId": run, "holdQueue": true }))).await,
            None if !can_stop_thread => Outcome::Refused("Nothing is running.".into()),
            _ => self.dispatch(on_thread("thread.stop", thread, Value::Null)).await,
        }
    }

    /// Starts a thread in a project with its first message.
    pub async fn launch(&self, project: &str, thread: &str, message: &str, text: &str, files: &[Attachment], context: Option<Value>, wish: &Wish, group: Option<ThreadGroup>) -> Outcome {
        let (selection, in_worktree) = self.defaults(project);
        let selection = wish.model.as_ref().map(Into::into).or(selection);
        let Some(selection) = selection else { return Outcome::Refused("No model is available. Check Providers in Settings.".into()) };
        let runtime = wish.mode.clone().unwrap_or_else(|| self.default_mode());
        let title = title_of(text, files);
        let mut strategy = self.strategies.lock().unwrap().get(project).cloned().unwrap_or_else(|| json!({ "type": if in_worktree { "worktree" } else { "root" } }));
        if strategy["type"] == "worktree" && strategy["baseRef"].is_null() {
            // The server refuses a worktree without a base; the picker shows this one until another is chosen.
            strategy["baseRef"] = self.checked_out(project).await.into();
        }
        let mut input = json!({
            "commandId": new_id(), "creationSource": "web", "threadId": thread, "projectId": project,
            "title": title, "generateTitle": true, "modelSelection": selection, "runtimeMode": runtime, "interactionMode": "default",
            "workspaceStrategy": strategy, "group": group,
            "initialMessage": { "messageId": message, "text": text, "attachments": files.iter().map(attachments::to_wire).collect::<Vec<_>>() },
        });
        if let Some(context) = context { input["initialMessage"]["context"] = context; }
        match serde_json::from_value::<LaunchInput>(input) {
            Ok(input) => outcome(timeout(ANSWER_LIMIT, self.environment.call::<OrchestrationLaunchThread>(&input)).await),
            Err(error) => Outcome::Refused(error.to_string()),
        }
    }

    async fn checked_out(&self, project: &str) -> Option<String> {
        let root = self.shell.lock().unwrap().shell()?.projects.iter().find(|held| held.id == project)?.workspace_root.clone();
        let input = serde_json::from_value(json!({ "cwd": root, "limit": 100 })).ok()?;
        let refs = timeout(ANSWER_LIMIT, self.environment.call::<VcsListRefs>(&input)).await.ok()?.ok()?;
        refs.refs.into_iter().find(|found| found.current).map(|found| found.name)
    }

    fn default_mode(&self) -> RuntimeMode {
        self.facts.lock().unwrap().settings["defaultRuntimeMode"].as_str().unwrap_or("full-access").into()
    }

    /// What a thread that is not loaded, or not started, runs with.
    pub fn setup(&self, id: &str) -> Option<Setup> {
        if let Some(project) = id.strip_prefix("new:") {
            return Some(Setup { selection: Selection::from(&self.defaults(project).0?), reported: None, mode: self.default_mode(), started: false });
        }
        let shell = self.shell.lock().unwrap();
        let thread = shell.shell()?.threads.iter().find(|thread| thread.id == id)?;
        Some(Setup { selection: Selection::from(&thread.model_selection), reported: None, mode: thread.runtime_mode.clone(), started: thread.latest_run_id.is_some() })
    }

    /// The model a new thread of a project uses, and whether it gets its own worktree.
    pub fn defaults(&self, project: &str) -> (Option<ModelSelection>, bool) {
        let settings = self.facts.lock().unwrap().settings.clone();
        let shell = self.shell.lock().unwrap();
        let threads = || shell.shell().into_iter().flat_map(|shell| &shell.threads);
        let project_shell = shell.shell().and_then(|shell| shell.projects.iter().find(|held| held.id == project));
        let newest = |of_project: bool| threads().filter(|thread| !of_project || thread.project_id == project).max_by(|a, b| a.created_at.cmp(&b.created_at));
        let selection = project_shell
            .and_then(|project| project.default_model_selection.clone())
            .or_else(|| serde_json::from_value(settings["defaultModelSelection"].clone()).ok())
            .or_else(|| newest(true).or_else(|| newest(false)).map(|thread: &ThreadShell| thread.model_selection.clone()));
        let worktree = match project_shell.and_then(|project| project.default_thread_env_mode.clone().flatten()) {
            Some(mode) => mode == ThreadEnvMode::Worktree,
            None => settings["defaultThreadEnvMode"] == "worktree",
        };
        drop(shell);
        let selection = selection.or_else(|| wire::automatic_model(&self.facts.lock().unwrap().providers, &settings, project));
        (selection, worktree)
    }

    pub fn link_projects(&self, thread: &str) -> Option<(String, Vec<rs3_core::forge::link::Repository>)> {
        let state = self.shell.lock().unwrap();
        let shell = state.shell()?;
        let own = shell.threads.iter().find(|held| held.id == thread)?.project_id.clone();
        let projects = shell.projects.iter().filter_map(|project| {
            let identity = project.repository_identity.as_ref()?.as_ref()?;
            rs3_core::forge::link::Repository::from_identity(project.id.clone(), identity)
        }).collect();
        Some((own, projects))
    }

    /// The files the composer can mention in a thread, or in a project's new one. Nothing if this
    /// cannot be known yet.
    pub async fn files(&self, thread: Option<&str>, project: Option<&str>) -> Option<Vec<String>> {
        let folder = {
            let state = self.shell.lock().unwrap();
            let shell = state.shell()?;
            let thread = thread.and_then(|id| shell.threads.iter().find(|thread| thread.id == id));
            let project = project.or(thread.map(|thread| thread.project_id.as_str()));
            let root = shell.projects.iter().find(|held| Some(held.id.as_str()) == project).map(|project| project.workspace_root.clone());
            thread.and_then(|thread| thread.worktree_path.clone()).or(root)?
        };
        let input = serde_json::from_value(json!({ "cwd": folder })).ok()?;
        let found = match self.environment.call::<ProjectsListEntries>(&input).await {
            Ok(found) => found,
            Err(CallError::NotConnected | CallError::Lost) => return None,
            Err(_) => return Some(vec![]),
        };
        Some(found.entries.into_iter().filter(|entry| entry.kind.as_str() == "file").map(|entry| entry.path).collect())
    }

    pub async fn archive(&self) -> Option<Vec<ThreadShell>> {
        let input = serde_json::from_value(json!({})).ok()?;
        Some(self.environment.call::<OrchestrationGetArchivedShellSnapshot>(&input).await.ok()?.0.threads)
    }
}
