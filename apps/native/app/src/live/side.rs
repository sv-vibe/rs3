//! Side chats: forks of a thread that stay out of the thread list and show beside their parent.
//! Also keeps the threads of the panel's tabs current, subagents among them.
use super::*;
use crate::{model::Setup, requests::Selection};
use gpui_kit::AnyWindowHandle;
use rs3_core::{net::State, workspace::relations};
use rs3_wire::{
    generated::{OrchestrationV2CreationSource as CreationSource, OrchestrationV2TurnItemSubagentOrigin as AgentOrigin, RelationshipToParent, RuntimeMode},
    methods::OrchestrationGetThreadProjection,
};
use std::time::Duration;
use tokio::time::{sleep, timeout};

const OPERATE: &str = "orchestration:operate";
const RESENDS: usize = 3;
const RECONNECT_LIMIT: Duration = Duration::from_secs(30);
const LIST_LIMIT: Duration = Duration::from_secs(5);
const CONFIRM_LIMIT: Duration = Duration::from_secs(2);

/// What a new side chat starts with.
pub enum SideStart {
    Empty,
    /// Markdown left unsent in its message box. The records it names are kept already.
    Draft(SharedString),
    Message { text: SharedString, files: Vec<Attachment> },
}

/// What the window does about a side chat that was asked for.
pub enum SideNews {
    Started { origin: AnyWindowHandle, parent: SharedString, thread: SharedString, draft: Option<SharedString> },
    /// The same message was sent before, and nobody knows whether it arrived.
    Unconfirmed { origin: AnyWindowHandle, attempt: Attempt, reason: Option<SharedString> },
}

/// The parent, and the message with its files if there is one.
pub type Attempt = (SharedString, Option<(SharedString, Vec<SharedString>)>);

/// A thread that opens beside the one you are in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SideKind {
    Chat,
    Subagent,
    /// The provider runs it, so it takes no messages.
    Provider,
}

/// The ids of a side chat whose answer was lost, so that asking again cannot make a second one.
#[derive(Clone)]
struct Fork {
    target: String,
    command: String,
    message: Option<String>,
}

impl Fork {
    fn new() -> Self {
        Self { target: new_id(), command: new_id(), message: None }
    }
}

#[derive(Default)]
pub(super) struct Sides {
    /// The threads that tabs show. Closing a sender ends its thread's task.
    pub(super) tabs: HashMap<SharedString, Option<mpsc::UnboundedSender<Op>>>,
    unconfirmed: HashMap<Attempt, Fork>,
    starting: HashSet<SharedString>,
}

enum Begun {
    Open(String),
    /// `lost` holds the ids if the server may have acted on them.
    Failed { reason: String, lost: Option<Fork> },
    Unconfirmed(Option<String>),
}

struct Outgoing {
    text: SharedString,
    files: Vec<Attachment>,
    context: Option<Value>,
    model: Option<Selection>,
}

fn kind_of(side_chat: Option<bool>, parent: Option<&String>, relationship: Option<&RelationshipToParent>, source: &CreationSource) -> Option<SideKind> {
    match () {
        _ if side_chat == Some(true) && parent.is_some() => Some(SideKind::Chat),
        _ if relationship != Some(&RelationshipToParent::Subagent) => None,
        _ if source.as_str() == "provider" => Some(SideKind::Provider),
        _ => Some(SideKind::Subagent),
    }
}

impl Remote {
    pub(super) fn listed(&self, id: &str) -> Option<ThreadShell> {
        self.shell.lock().unwrap().shell()?.threads.iter().find(|thread| thread.id == id).cloned()
    }

    /// Waits for the connection after an answer was lost with it.
    async fn is_back(&self) -> bool {
        // The state changes a moment after the call failed.
        sleep(Duration::from_millis(200)).await;
        timeout(RECONNECT_LIMIT, self.environment.state().wait_for(|state| matches!(state, State::Ready { .. }))).await.is_ok_and(|state| state.is_ok())
    }

    async fn has_run_for(&self, thread: &str, message: &str) -> Result<bool, String> {
        if !self.is_back().await {
            return Err("The connection dropped before this finished.".into());
        }
        let input = serde_json::from_value(json!({ "threadId": thread, "acceptPrunedOffWindowMessages": true, "fields": ["runs"] })).map_err(|error| error.to_string())?;
        let found = timeout(CONFIRM_LIMIT, self.environment.call::<OrchestrationGetThreadProjection>(&input)).await.map_err(|_| "The server did not answer in time.".to_owned())?;
        let found = found.map_err(|error| describe(&error))?;
        Ok(found.thread.archived_at.is_none() && found.thread.deleted_at.is_none() && found.runs.iter().any(|run| run.user_message_id == message))
    }

    async fn discard_side_chat(&self, id: &str) {
        self.dispatch(on_thread("thread.delete", id, json!({ "onlyIfUnused": true }))).await;
    }

    async fn begin_side_chat(&self, parent: &str, known: Option<Fork>, mode: RuntimeMode, outgoing: Option<Outgoing>) -> Begun {
        if let Some(Fork { target, message: Some(message), .. }) = &known {
            return match self.has_run_for(target, message).await {
                Ok(true) => Begun::Open(target.clone()),
                Ok(false) => Begun::Unconfirmed(None),
                Err(reason) => Begun::Unconfirmed(Some(reason)),
            };
        }
        let mut is_reused = known.is_some();
        let mut fork = known.unwrap_or_else(Fork::new);
        let shell = loop {
            let command = json!({
                "type": "thread.fork", "commandId": fork.command, "createdBy": "user", "creationSource": "web", "title": "Side chat",
                "sourceThreadId": parent, "targetThreadId": fork.target, "sourcePoint": { "type": "latest_stable" }, "sideChat": true,
            });
            let mut resends = 0;
            // The server knows the command by its id and forks once.
            let outcome = loop {
                let outcome = self.dispatch(command.clone()).await;
                if outcome != Outcome::Unknown || resends == RESENDS || !self.is_back().await {
                    break outcome;
                }
                resends += 1;
            };
            match outcome {
                Outcome::Done => {}
                Outcome::Refused(reason) => return Begun::Failed { reason, lost: None },
                Outcome::Unknown => return Begun::Failed { reason: "The connection dropped before this finished.".into(), lost: Some(fork) },
                Outcome::NotConnected => return Begun::Failed { reason: "The environment is not connected. Try again once it is.".into(), lost: is_reused.then_some(fork) },
            }
            let listed = timeout(LIST_LIMIT, async {
                loop {
                    if let Some(shell) = self.listed(&fork.target) { return shell; }
                    sleep(Duration::from_millis(50)).await;
                }
            });
            let Ok(shell) = listed.await else {
                return Begun::Failed { reason: "The side chat was created, but it did not reach this client.".into(), lost: (!is_reused).then_some(fork) };
            };
            if shell.archived_at.is_some() {
                return Begun::Failed { reason: "The side chat is no longer available.".into(), lost: None };
            }
            if is_reused && has_started(&shell) {
                (is_reused, fork) = (false, Fork::new());
                continue;
            }
            break shell;
        };
        if shell.runtime_mode != mode {
            let outcome = self.command(wire::set_mode(new_id(), &*fork.target, mode)).await;
            if outcome != Outcome::Done {
                // One found again may belong to another client even without messages.
                if !is_reused { self.discard_side_chat(&fork.target).await; }
                let reason = if let Outcome::Refused(reason) = outcome { format!(" {reason}") } else { String::new() };
                return Begun::Failed { reason: format!("Could not set the side chat's permission mode.{reason}"), lost: None };
            }
        }
        let Some(outgoing) = outgoing else { return Begun::Open(fork.target) };
        let id = new_id();
        let command = message(&fork.target, &id, &outgoing.text, &outgoing.files, outgoing.context, Mode::Auto, outgoing.model.as_ref());
        match self.dispatch(command).await {
            Outcome::Done => Begun::Open(fork.target),
            Outcome::Unknown if self.has_run_for(&fork.target, &id).await == Ok(true) => Begun::Open(fork.target),
            Outcome::Unknown => Begun::Failed { reason: "Could not send the side chat message.".into(), lost: Some(Fork { message: Some(id), ..fork }) },
            outcome => {
                if !is_reused { self.discard_side_chat(&fork.target).await; }
                let reason = if let Outcome::Refused(reason) = outcome { reason } else { "The environment is not connected. Try again once it is.".into() };
                Begun::Failed { reason, lost: None }
            }
        }
    }
}

fn has_started(shell: &ThreadShell) -> bool {
    shell.latest_run_id.is_some() || shell.latest_user_message_at.is_some()
}

impl Live {
    /// Why no side chat can start from this thread now. `None` when one can.
    pub fn side_chat_refused(&self, parent: &str) -> Option<SharedString> {
        const NOT_READY: &str = "Side chats are not ready yet. Try again in a moment.";
        let Some(remote) = self.remote(parent) else { return Some(NOT_READY.into()) };
        let is_connected = matches!(*remote.environment.state().borrow(), State::Ready { .. });
        let capability = remote.facts.lock().unwrap().capabilities.clone();
        let is_new = split(parent).1.starts_with("new:");
        let kind = self.side_kind(parent);
        let reason = match () {
            _ if kind == Some(SideKind::Chat) => "Side chats cannot start side chats.",
            _ if kind.is_some() => "Subagent threads cannot start side chats.",
            _ if !is_connected || !capability.is_object() => NOT_READY,
            _ if capability["sideChats"] != true => "Update this environment's rs3 server to use side chats.",
            _ if !remote.may(OPERATE) => "This connection cannot change threads or projects.",
            _ if self.is_popped(parent) => "Return to the main window to start a side chat.",
            _ if is_new || parent.is_empty() => "Side chats start after the first message.",
            _ if self.projection(parent, |records| relations::lacks_worktree(records.thread.worktree_path.as_ref(), &records.runs)) == Some(true) => "Available once the thread's worktree is set up.",
            _ => return None,
        };
        Some(reason.into())
    }

    /// Starts a side chat of `parent` and shows it beside it in the window `origin`.
    pub fn start_side_chat(&mut self, origin: AnyWindowHandle, parent: &str, start: SideStart, cx: &mut Context<Self>) {
        let parent = SharedString::from(parent.to_owned());
        if let Some(reason) = self.side_chat_refused(&parent) {
            self.give_back(&parent, start, cx);
            return self.notify(Notice::error("Could not start a side chat.", reason), cx);
        }
        let Some(remote) = self.remote(&parent) else { return };
        if !self.side.starting.insert(parent.clone()) {
            return self.give_back(&parent, start, cx);
        }
        let setup: Option<Setup> = self.offer(&parent, cx).map(|offer| offer.setup);
        let mode = setup.as_ref().map_or(RuntimeMode::FullAccess, |setup| setup.mode.clone());
        let model = setup.map(|setup| setup.selection);
        let (attempt, outgoing) = match &start {
            SideStart::Message { text, files } => (
                (parent.clone(), Some((text.clone(), files.iter().map(|file| file.id.clone()).collect()))),
                Some(Outgoing { text: text.clone(), files: files.clone(), context: self.context(text), model: model.clone() }),
            ),
            _ => ((parent.clone(), None), None),
        };
        let fork_only = (parent.clone(), None);
        let known = self.side.unconfirmed.get(&attempt).filter(|fork| fork.message.is_some()).cloned().or_else(|| {
            let fork = self.side.unconfirmed.get(&fork_only)?.clone();
            if remote.listed(&fork.target).is_some_and(|shell| has_started(&shell)) {
                self.side.unconfirmed.remove(&fork_only);
                return None;
            }
            Some(fork)
        });
        let (id, asked) = (split(&parent).1.to_owned(), remote.clone());
        let work = async move { asked.begin_side_chat(&id, known, mode, outgoing).await };
        self.ask(work, move |this, begun, cx| {
            this.side.starting.remove(&parent);
            match begun {
                Begun::Open(target) => {
                    this.side.unconfirmed.remove(&attempt);
                    this.side.unconfirmed.remove(&fork_only);
                    let thread = remote.key(&target);
                    let draft = match start {
                        SideStart::Message { files, .. } => {
                            cx.emit(Event::Sent(files));
                            None
                        }
                        start => {
                            this.wishes.insert(thread.clone(), Wish { model, mode: None });
                            if let SideStart::Draft(text) = start { Some(text) } else { None }
                        }
                    };
                    cx.emit(Event::Side(SideNews::Started { origin, parent, thread, draft }));
                }
                Begun::Failed { reason, lost } => {
                    this.side.unconfirmed.remove(&fork_only);
                    if let Some(fork) = lost {
                        this.side.unconfirmed.insert(if fork.message.is_some() { attempt } else { fork_only }, fork);
                    }
                    this.give_back(&parent, start, cx);
                    this.notify(Notice::error("Could not start a side chat.", reason), cx);
                }
                Begun::Unconfirmed(reason) => {
                    this.give_back(&parent, start, cx);
                    cx.emit(Event::Side(SideNews::Unconfirmed { origin, attempt, reason: reason.map(Into::into) }));
                }
            }
        }, cx);
    }

    /// A message that started no side chat goes back where it was written.
    fn give_back(&self, parent: &SharedString, start: SideStart, cx: &mut Context<Self>) {
        match start {
            SideStart::Message { text, files } => cx.emit(Event::Restore { thread: parent.clone(), text, files }),
            SideStart::Draft(text) => cx.emit(Event::Restore { thread: parent.clone(), text, files: vec![] }),
            SideStart::Empty => {}
        }
    }

    /// Sending the same message again starts another side chat from now on.
    pub fn forget_attempt(&mut self, attempt: &Attempt) {
        self.side.unconfirmed.remove(attempt);
    }

    /// Deletes a side chat nobody has written in. The server keeps one that was used after all.
    pub fn discard_if_unused(&mut self, thread: &SharedString, cx: &mut Context<Self>) {
        let Some(remote) = self.remote(thread).filter(|remote| remote.may(OPERATE)) else { return };
        let id = split(thread).1.to_owned();
        if self.side_kind(thread) == Some(SideKind::Chat) && remote.listed(&id).is_some_and(|shell| !has_started(&shell)) {
            self.ask(async move { remote.discard_side_chat(&id).await }, |_, (), _| {}, cx);
        }
    }

    pub fn may_operate(&self, key: &str) -> bool {
        self.remote(key).is_some_and(|remote| remote.may(OPERATE))
    }

    /// Whether a side chat has a message, which is when it can be added to its parent's.
    pub fn has_messages(&self, key: &str) -> bool {
        self.remote(key).and_then(|remote| remote.listed(split(key).1)).is_some_and(|shell| shell.latest_user_message_at.is_some())
    }

    pub fn delete_side_chat(&mut self, key: &SharedString, then: impl FnOnce(&mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        let Some(remote) = self.remote(key) else { return };
        let command = on_thread("thread.delete", split(key).1, Value::Null);
        self.ask(async move { remote.dispatch(command).await }, move |this, outcome, cx| match outcome {
            Outcome::Done => then(cx),
            outcome => this.report("delete the side chat", outcome, cx),
        }, cx);
    }

    /// Which side thread this is, or none for a thread that opens like any other.
    pub fn side_kind(&self, key: &str) -> Option<SideKind> {
        let listed = self.remote(key).and_then(|remote| remote.listed(split(key).1));
        match listed {
            Some(shell) => kind_of(shell.lineage.side_chat, shell.lineage.parent_thread_id.as_ref(), shell.lineage.relationship_to_parent.as_ref(), &shell.creation_source),
            None => self.projection(key, |records| {
                let thread = &records.thread;
                kind_of(thread.lineage.side_chat, thread.lineage.parent_thread_id.as_ref(), thread.lineage.relationship_to_parent.as_ref(), &thread.creation_source)
            }).flatten(),
        }
    }

    /// The thread that started this one.
    pub fn parent_of(&self, key: &str) -> Option<SharedString> {
        let remote = self.remote(key)?;
        let listed = remote.listed(split(key).1).map(|shell| shell.lineage.parent_thread_id);
        let parent = listed.unwrap_or_else(|| self.projection(key, |records| records.thread.lineage.parent_thread_id.clone()).flatten())?;
        Some(remote.key(&parent))
    }

    /// Whether a thread named in `parent` belongs beside it. The list leaves idle subagents out.
    pub fn is_side_thread(&self, parent: &str, key: &str) -> bool {
        let id = split(key).1;
        self.side_kind(key).is_some() || self.projection(parent, |records| records.subagents.iter().any(|agent| agent.child_thread_id.as_deref() == Some(id))) == Some(true)
    }

    /// A tab's title, and what the thread is doing if the user should know.
    pub fn side_state(&self, parent: &str, key: &str) -> (Option<SharedString>, SideKind, Option<&'static str>) {
        let kind = self.side_kind(key).unwrap_or(SideKind::Subagent);
        let id = split(key).1;
        let Some(shell) = self.remote(key).and_then(|remote| remote.listed(id)) else {
            let own = self.projection(key, |records| records.thread.title.clone());
            let title = own.or_else(|| self.projection(parent, |records| records.subagents.iter().find(|agent| agent.child_thread_id.as_deref() == Some(id))?.title.clone()).flatten());
            return (title.map(|title| shown_title(title, kind)), kind, None);
        };
        let state = match shell.pending_runtime_request.as_ref().map(|request| request.kind.as_str()) {
            Some("user_input") => Some("needs input"),
            Some(_) => Some("needs approval"),
            _ if shell.active_run_id.is_some() || rows::is_running(&shell.status) => Some("running"),
            _ => None,
        };
        (Some(shown_title(shell.title.clone(), kind)), kind, state)
    }

    /// A subagent's status, when it started, and when it ended.
    pub fn agent_state(&self, parent: &str, key: &str) -> Option<(String, Option<i64>, Option<i64>)> {
        let id = split(key).1;
        let shell = self.remote(key).and_then(|remote| remote.listed(id));
        let millis = |at: &Option<String>| at.as_deref().map(rows::millis);
        let known = self.projection(parent, |records| {
            relations::latest_by_child(&records.subagents).into_iter().find(|agent| agent.child_thread_id.as_deref() == Some(id)).map(|agent| (agent.status.as_str().to_owned(), millis(&agent.started_at), millis(&agent.completed_at)))
        });
        let active = shell.as_ref().filter(|shell| shell.activity_run_status.as_ref().is_some_and(Option::is_some)).map(relations::status);
        match (known.flatten(), active, shell) {
            (Some((_, started, _)), Some(active), _) => Some((active, started, None)),
            (Some((status, started, ended)), None, _) => Some((status, started, ended)),
            (None, _, Some(shell)) => Some((relations::status(&shell), shell.latest_run_started_at.as_ref().and_then(millis_of), shell.latest_run_completed_at.as_ref().and_then(millis_of))),
            _ => None,
        }
    }

    /// Whether the user may stop a subagent. The server refuses for one its provider started itself.
    pub fn can_stop_agent(&self, parent: &str, key: &str) -> bool {
        let is_active = self.agent_state(parent, key).is_some_and(|(status, ..)| relations::is_active(&status));
        let owned = self.projection(parent, |records| records.subagents.iter().rfind(|agent| agent.child_thread_id.as_deref() == Some(split(key).1)).map(|agent| agent.origin == AgentOrigin::AppOwned)).flatten();
        is_active && self.may_operate(key) && owned.unwrap_or(self.side_kind(key) == Some(SideKind::Subagent))
    }

    pub fn stop_agent(&mut self, parent: &str, key: &str, cx: &mut Context<Self>) {
        let Some(remote) = self.remote(key) else { return };
        let (owner, child) = (split(parent).1.to_owned(), split(key).1.to_owned());
        let record = self.projection(parent, |records| {
            let agents = relations::latest_by_child(&records.subagents);
            agents.into_iter().find(|agent| agent.child_thread_id.as_deref() == Some(&child)).and_then(|agent| Some((agent.run_id.clone()?, agent.id.clone())))
        });
        let work = async move {
            if let Some((run, agent)) = record.flatten() {
                // The parent ends the task even when its thread lost track of it; an older server refuses.
                remote.dispatch(json!({ "type": "subagent.stop", "commandId": new_id(), "threadId": owner, "runId": run, "subagentId": agent })).await;
            }
            remote.stop(&child, None).await
        };
        self.ask(work, |this, outcome, cx| this.report("stop subagent", outcome, cx), cx);
    }

    // The threads that tabs show.

    /// Keeps a tab's thread current until [`Live::leave_beside`].
    pub fn show_beside(&mut self, key: &SharedString, cx: &mut Context<Self>) {
        // A tab that was closed and opened at once hands its task on.
        let ops = self.side.tabs.remove(key).flatten();
        let ops = ops.or_else(|| if self.is_open(key) { None } else { self.follow(key, cx) });
        self.side.tabs.insert(key.clone(), ops);
        self.unload_old(cx);
        self.watch_children(key.clone(), cx);
        self.reveal_beside(split(key).0, cx);
        self.visit(cx);
    }

    pub fn leave_beside(&mut self, key: &SharedString, cx: &mut Context<Self>) {
        self.side.tabs.remove(key);
        if self.is_open(key) {
            return;
        }
        self.children.remove(key);
        self.visits.remove(key);
        self.model.update(cx, |model, _| model.drafts.retain(|row| row.id != *key));
        if self.model.read(cx).files_of == *key {
            self.list_files(&self.open.clone(), cx);
        }
    }

    pub(super) fn is_beside(&self, key: &str) -> bool {
        self.side.tabs.contains_key(key)
    }

    /// Where the task of a shown thread hangs. The window a thread was moved to comes first.
    pub(super) fn ops_of(&mut self, key: &str) -> &mut Option<mpsc::UnboundedSender<Op>> {
        if self.popped.contains_key(key) {
            return &mut self.popped.get_mut(key).expect("just found").ops;
        }
        if key != self.open.as_ref() && self.side.tabs.contains_key(key) {
            return self.side.tabs.get_mut(key).expect("just found");
        }
        &mut self.ops
    }

    /// Offers the files of the thread whose message box has the focus.
    pub fn offer_files(&mut self, key: &SharedString, cx: &mut Context<Self>) {
        if self.model.read(cx).files_of != *key {
            self.list_files(key, cx);
        }
    }

    /// A thread that no list has changes only with its records.
    pub fn refresh_row(&mut self, key: &SharedString, cx: &mut Context<Self>) {
        if self.remote(key).is_some_and(|remote| remote.listed(split(key).1).is_none()) {
            self.reveal_beside(split(key).0, cx);
        }
    }

    /// The views read a thread's title and whether it runs from its row, which the list leaves out.
    pub(super) fn reveal_beside(&mut self, environment: &str, cx: &mut Context<Self>) {
        let keys: Vec<_> = self.side.tabs.keys().filter(|key| split(key).0 == environment).cloned().collect();
        for key in keys {
            let Some(remote) = self.remote(&key) else { return };
            if let Some(shell) = remote.listed(split(&key).1) {
                self.reveal_thread(&key, &shell, cx);
                continue;
            }
            // An idle subagent is in no list, but its own records say enough.
            let Some((title, project, model)) = self.projection(&key, |records| (records.thread.title.clone(), records.thread.project_id.clone(), rows::model_name(&records.thread.model_selection.model))) else { continue };
            let label = remote.facts.lock().unwrap().label.clone();
            let project = remote.shell.lock().unwrap().shell().and_then(|shell| shell.projects.iter().find(|held| held.id == project).map(|held| held.title.clone())).unwrap_or_default();
            self.model.update(cx, |state, cx| {
                let running = state.details(&key).is_some_and(|details| details.active_run.is_some());
                let row = Thread { id: key.clone(), title: title.into(), project: project.into(), environment: label.into(), model, running, ..Default::default() };
                if !state.drafts.contains(&row) {
                    state.drafts.retain(|draft| draft.id != key);
                    state.drafts.push(row);
                    cx.emit(Change::Threads);
                }
            });
        }
    }
}

fn millis_of(at: &Option<String>) -> Option<i64> {
    at.as_deref().map(rows::millis)
}

fn shown_title(title: String, kind: SideKind) -> SharedString {
    if kind == SideKind::Chat { title.into() } else { relations::agent_title(&title).into() }
}
