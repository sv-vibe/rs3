//! The git state of one folder and the git action that runs in it.
use super::call;
use crate::{live::{Notice, Remote, commands::{describe, new_id}}, model::now};
use gpui_kit::{Context, EventEmitter, SharedString, Task};
use rs3_core::workspace::git;
use rs3_wire::{
    generated::{Cta, GitActionProgressEvent as Progress, GitRunStackedActionInput, GitStackedAction as Action, VcsPullResultStatus, VcsRefreshStatusResult as Status, VcsStatusSubscriptionInput},
    methods::{GitRunStackedAction, SubscribeVcsStatus, VcsInit, VcsPull, VcsRefreshStatus},
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

/// How long the result of an action stays.
const SHOWN: Duration = Duration::from_secs(10);

pub enum Event {
    Notice(Notice),
}

/// A git action the user asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub action: Action,
    pub message: Option<String>,
    /// Commit on a new branch, which the server names after the commit.
    pub on_new_branch: bool,
    /// Only these files; all of them without a list.
    pub files: Option<Vec<String>>,
    /// The branch the user saw when they asked.
    pub branch: Option<String>,
    pub project: String,
    pub thread: Option<String>,
}

pub struct Running {
    pub label: SharedString,
    pub output: Option<SharedString>,
    pub started: i64,
    /// Set for actions that stop cleanly when their request ends.
    pub can_cancel: bool,
    _task: Task<()>,
    /// Moves the shown time on once a second.
    _clock: Task<()>,
}

/// What an action did, with a next step the server offers.
#[derive(Clone, Debug)]
pub struct Done {
    pub title: SharedString,
    pub text: Option<SharedString>,
    pub next: Option<(SharedString, Next)>,
}

#[derive(Clone, Debug)]
pub enum Next {
    Open(String),
    Run(Action, String),
}

pub struct Folder {
    pub remote: Arc<Remote>,
    pub cwd: String,
    pub status: Option<Status>,
    pub error: Option<String>,
    pub running: Option<Running>,
    pub done: Option<Done>,
    /// Tells the result shown now from one whose time ran out.
    results: u64,
    _status: Task<()>,
}

impl EventEmitter<Event> for Folder {}

/// Follows a folder's status until the task is dropped.
pub fn follow<V: 'static>(remote: Arc<Remote>, cwd: &str, with_files: bool, cx: &mut Context<V>, apply: impl Fn(&mut V, Result<Option<Status>, String>, &mut Context<V>) + 'static) -> Task<()> {
    let mut input = VcsStatusSubscriptionInput::new(cwd);
    (input.include_remote, input.omit_working_tree_files) = (Some(true), Some(!with_files));
    let mut events = remote.environment.subscribe::<SubscribeVcsStatus>(move || input.clone());
    cx.spawn(async move |this, cx| {
        let mut status = None;
        while let Some(event) = events.next().await {
            let result = match event {
                Ok(event) => {
                    status = git::apply(status.take(), event);
                    Ok(status.clone())
                }
                Err(error) => Err(describe(&error)),
            };
            if this.update(cx, |this, cx| apply(this, result, cx)).is_err() {
                break;
            }
        }
    })
}

impl Folder {
    pub fn new(remote: Arc<Remote>, cwd: String, cx: &mut Context<Self>) -> Self {
        let follow = follow(remote.clone(), &cwd, false, cx, |this: &mut Self, result, cx| {
            match result {
                Ok(status) if status != this.status || this.error.is_some() => (this.status, this.error) = (status, None),
                Err(error) if this.error.as_ref() != Some(&error) => this.error = Some(error),
                _ => return,
            }
            cx.notify();
        });
        Self { remote, cwd, status: None, error: None, running: None, done: None, results: 0, _status: follow }
    }

    pub fn is_busy(&self) -> bool {
        self.running.is_some()
    }

    /// Looks at the folder and its remote again; the result arrives as a status.
    pub fn refresh(&self, cx: &mut Context<Self>) {
        let (remote, input) = (self.remote.clone(), json!({ "cwd": self.cwd, "omitResult": true }));
        cx.background_executor().spawn(async move { drop(call::<VcsRefreshStatus>(&remote, input).await) }).detach();
    }

    fn start(&mut self, label: impl Into<SharedString>, can_cancel: bool, task: Task<()>, cx: &mut Context<Self>) {
        self.done = None;
        let clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        self.running = Some(Running { label: label.into(), output: None, started: now(), can_cancel, _task: task, _clock: clock });
        cx.notify();
    }

    fn finish(&mut self, result: Result<Done, Notice>, cx: &mut Context<Self>) {
        self.running = None;
        match result {
            Ok(done) => {
                self.done = Some(done);
                self.results += 1;
                let shown = self.results;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SHOWN).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.results == shown {
                            this.done = None;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            Err(notice) => cx.emit(Event::Notice(notice)),
        }
        cx.notify();
    }

    pub fn pull(&mut self, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        let (remote, input, this) = (self.remote.clone(), json!({ "cwd": self.cwd }), cx.entity());
        let task = cx.spawn(async move |_, cx| {
            let result = call::<VcsPull>(&remote, input).await;
            this.update(cx, |this, cx| {
                let result = result.map_err(|error| Notice::error("Pull failed", error)).map(|pulled| {
                    let is_new = pulled.status == VcsPullResultStatus::Pulled;
                    let from = pulled.upstream_ref.unwrap_or_else(|| "upstream".into());
                    let text = if is_new { format!("Updated {} from {from}", pulled.ref_name) } else { format!("{} is already synchronized.", pulled.ref_name) };
                    Done { title: if is_new { "Pulled" } else { "Already up to date" }.into(), text: Some(text.into()), next: None }
                });
                this.finish(result, cx);
            });
        });
        self.start("Pulling latest changes...", false, task, cx);
    }

    pub fn init(&mut self, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        let (remote, input, this) = (self.remote.clone(), json!({ "cwd": self.cwd }), cx.entity());
        let task = cx.spawn(async move |_, cx| {
            let result = call::<VcsInit>(&remote, input).await;
            this.update(cx, |this, cx| {
                this.refresh(cx);
                let result = result.map_err(|error| Notice::error("Git initialization failed", error));
                this.finish(result.map(|()| Done { title: "Git repository initialized".into(), text: None, next: None }), cx);
            });
        });
        self.start("Initializing...", false, task, cx);
    }

    /// Ends the running action's request, which stops it on the server.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.running.as_ref().is_some_and(|running| running.can_cancel) {
            self.running = None;
            self.refresh(cx);
            cx.notify();
        }
    }

    /// Runs commit, push and create-request steps. `then` learns the branch a commit was moved to.
    pub fn run(&mut self, request: Request, then: impl FnOnce(String, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        let id = new_id();
        let mut input = json!({ "action": request.action, "actionId": id, "cwd": self.cwd, "projectId": request.project });
        let mut set = |name: &str, value: Option<Value>| {
            if let Some(value) = value {
                input[name] = value;
            }
        };
        set("commitMessage", request.message.map(Value::from));
        let expected = request.branch;
        set("expectedBranch", expected.clone().map(Value::from));
        set("featureBranch", request.on_new_branch.then_some(Value::from(true)));
        set("filePaths", request.files.map(Value::from));
        set("threadId", request.thread.map(Value::from));
        let input = match serde_json::from_value::<GitRunStackedActionInput>(input) {
            Ok(input) => input,
            Err(error) => return self.finish(Err(Notice::error("Action failed", error.to_string())), cx),
        };
        let mut progress = match self.remote.environment.stream::<GitRunStackedAction>(&input) {
            Ok(progress) => progress,
            Err(error) => return self.finish(Err(Notice::error("Action failed", describe(&error))), cx),
        };
        // Holds the folder, so a result still arrives after its view is gone.
        let this = cx.entity();
        let task = cx.spawn(async move |_, cx| {
            let mut then = Some(then);
            let mut end = Err("The connection dropped before this finished. Check the repository before you try again.".to_owned());
            while let Some(event) = progress.next().await {
                let event = match event {
                    Ok(event) => event,
                    Err(error) => {
                        end = Err(describe(&error));
                        break;
                    }
                };
                match event {
                    Progress::ActionFinished(event) => {
                        end = Ok(event.result);
                        break;
                    }
                    Progress::ActionFailed(event) => {
                        if let Some((branch, then)) = event.created_branch.zip(then.take()) {
                            this.update(cx, |_, cx| then(branch, cx));
                        }
                        end = Err(event.message);
                        break;
                    }
                    event => this.update(cx, |this, cx| this.note(event, cx)),
                }
            }
            this.update(cx, |this, cx| {
                let result = end.map_err(|error| Notice::error("Action failed", error)).map(|result| {
                    let after = result.branch.name.clone().or(expected);
                    if let Some((branch, then)) = result.branch.name.zip(then) {
                        then(branch, cx);
                    }
                    let next = match result.toast.cta {
                        Cta::OpenPr(open) => Some((open.label.into(), Next::Open(open.url))),
                        Cta::RunAction(run) => after.map(|branch| (run.label.into(), Next::Run(run.action.kind, branch))),
                        _ => None,
                    };
                    Done { title: result.toast.title.into(), text: result.toast.description.map(Into::into), next }
                });
                this.finish(result, cx);
            });
        });
        let can_cancel = matches!(request.action, Action::Push | Action::CommitPush);
        self.start("Starting source control action...", can_cancel, task, cx);
    }

    fn note(&mut self, event: Progress, cx: &mut Context<Self>) {
        let Some(running) = &mut self.running else { return };
        match event {
            Progress::PhaseStarted(event) => (running.label, running.output, running.started) = (event.label.into(), None, now()),
            Progress::HookStarted(event) => (running.label, running.started) = (format!("Running {}...", event.hook_name).into(), now()),
            Progress::HookOutput(event) => {
                let Some(line) = event.text.lines().rfind(|line| !line.trim().is_empty()) else { return };
                running.output = Some(line.trim().to_owned().into());
            }
            _ => return,
        }
        cx.notify();
    }
}
