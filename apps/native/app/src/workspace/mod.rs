//! Everything around the folder a thread works in: its branch, worktree and repositories, git
//! actions, project scripts, adding projects, and how threads relate.
mod bar;
mod branches;
mod browse;
pub mod card;
mod choices;
mod details;
mod folder;
mod git;
mod moves;
mod removal;
pub use removal::confirm_delete;
mod projects;
mod publish;
mod scripts;
mod settings;
mod setup;
mod surfaces;

pub use surfaces::Surfaces;

use bar::Bar;
use details::Details;
use projects::Projects;
use scripts::Scripts;
use setup::Setup;

use crate::{
    live::{Live, Notice, Remote, commands::{describe, on_thread}},
    model::{Change, Model, split},
};
use folder::Folder;
use gpui_kit::{component::{ActiveTheme as _, WindowExt as _}, *};
use rs3_core::workspace::{branches::Mode, repositories::Repository};
use rs3_wire::{Rpc, generated::{OrchestrationProjectShell as Project, OrchestrationV2ThreadShell as Thread, WorkspaceFolder, TaskFolder}, methods::{WorkspaceListFolders, WorkspaceTaskFolder}};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{cell::Cell, collections::HashMap, sync::Arc};

pub enum Event {
    Open(SharedString),
    /// A subagent or side chat of the open thread.
    Beside(SharedString),
    /// Start a thread in this project.
    New(SharedString),
    /// Go on with the unsent message in a new thread of this project, the same one elsewhere.
    Move { from: SharedString, project: SharedString, automatic: bool, send: Option<String> },
    /// Send the cancelled setup’s message in its local draft.
    Send(SharedString, SharedString),
    /// Write this into the open thread's message.
    Compose(SharedString),
    Notice(Notice),
    /// Show the changes, the subagents, or a linked pull request beside the conversation.
    Diff,
    Agents,
    Request(serde_json::Value),
    LinkedItems,
    Issue(rs3_core::panel::Surface),
}

/// What the user chose for a thread that has not started.
#[derive(Clone, Debug, Default, PartialEq)]
struct Draft {
    mode: Option<Mode>,
    worktree: Option<String>,
    branch: Option<String>,
    is_remote: Option<bool>,
    from_origin: Option<bool>,
    repositories: Option<Vec<String>>,
}

/// Where a thread works, or will once it starts.
#[derive(Clone)]
struct Place {
    key: SharedString,
    remote: Arc<Remote>,
    project: Project,
    /// None until it started.
    thread: Option<Thread>,
    worktree: Option<String>,
    branch: Option<String>,
    mode: Mode,
}

impl Place {
    fn cwd(&self) -> &str {
        self.worktree.as_deref().unwrap_or(&self.project.workspace_root)
    }

    fn project_key(&self) -> SharedString {
        self.remote.key(&self.project.id)
    }
}

/// Asks a server for something. The error is a sentence for people.
async fn call<M>(remote: &Remote, input: Value) -> Result<M::Output, String>
where
    M: Rpc + 'static,
    M::Input: DeserializeOwned,
    M::Output: Send,
    M::Error: Send + Serialize,
{
    let input = serde_json::from_value(input).map_err(|error| error.to_string())?;
    remote.environment.call::<M>(&input).await.map_err(|error| describe(&error))
}

impl Remote {
    pub(crate) fn can(&self, capability: &str) -> bool {
        self.facts.lock().unwrap().capabilities[capability] == true
    }

    /// A setting as it applies to a project.
    pub(crate) fn setting(&self, project: &str, name: &str) -> Value {
        let facts = self.facts.lock().unwrap();
        let own = &facts.settings["projectSettingsOverrides"][project][name];
        if own.is_null() { facts.settings[name].clone() } else { own.clone() }
    }
}

const GIT: &str = "source-control:write";
const THREADS: &str = "orchestration:operate";
const TERMINAL: &str = "terminal:operate";
const SETTINGS: &str = "settings:write";

pub struct Workspace {
    live: Entity<Live>,
    model: Entity<Model>,
    folders: HashMap<(String, String), WeakEntity<Folder>>,
    drafts: HashMap<SharedString, Draft>,
    /// The folders each project tracks, once asked for.
    tracked: HashMap<SharedString, Vec<WorkspaceFolder>>,
    /// The task folder a worktree belongs to, by environment and path.
    tasks: HashMap<(String, String), Option<TaskFolder>>,
    /// Repositories the user added to a thread's list.
    pins: HashMap<SharedString, Vec<Repository>>,
    /// Threads the list leaves out, met beside another one.
    met: HashMap<SharedString, Thread>,
    open: SharedString,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Event> for Workspace {}

impl Workspace {
    pub fn new(live: Entity<Live>, cx: &mut Context<Self>) -> Self {
        let model = live.read(cx).model.clone();
        let subscriptions = vec![
            cx.subscribe(&model, |this, _, change, cx| {
                if matches!(change, Change::Threads | Change::Environments) {
                    this.leave_removed(cx);
                    this.reveal(cx);
                    cx.notify();
                }
            }),
            // The next thread of the project starts from its defaults again.
            cx.subscribe(&live, |this, live, event, cx| {
                if let crate::live::Event::Started { draft, .. } = event {
                    this.drafts.remove(draft);
                    if let Some(remote) = live.read(cx).remote(draft) {
                        remote.strategies.lock().unwrap().remove(split(draft).1.trim_start_matches("new:"));
                    }
                }
            }),
        ];
        Self { live, model, folders: HashMap::new(), drafts: HashMap::new(), tracked: HashMap::new(), tasks: HashMap::new(), pins: HashMap::new(), met: HashMap::new(), open: "".into(), _subscriptions: subscriptions }
    }

    fn open(&mut self, key: &SharedString, cx: &mut Context<Self>) {
        self.open = key.clone();
        self.reveal(cx);
    }

    /// Closes the new thread of a project that was removed.
    fn leave_removed(&mut self, cx: &mut Context<Self>) {
        let id = split(&self.open).1.strip_prefix("new:");
        let Some((id, remote)) = id.zip(self.remote(&self.open, cx)) else { return };
        let is_gone = remote.shell.lock().unwrap().shell().is_some_and(|shell| shell.projects.iter().all(|project| project.id != id));
        if is_gone {
            cx.emit(Event::Open("".into()));
        }
    }

    /// Keeps a row for the open thread when it is one the list leaves out.
    fn reveal(&mut self, cx: &mut Context<Self>) {
        let key = self.open.clone();
        if key.is_empty() || bar::is_new(&key) {
            return;
        }
        let Some(remote) = self.remote(&key, cx) else { return };
        let listed = remote.shell.lock().unwrap().shell().and_then(|shell| shell.threads.iter().find(|thread| thread.id == split(&key).1).cloned());
        if let Some(shell) = listed.or_else(|| self.met.get(&key).cloned()) {
            let live = self.live.clone();
            cx.defer(move |cx| live.update(cx, |live, cx| live.reveal_thread(&key, &shell, cx)));
        }
    }

    fn remote(&self, key: &str, cx: &App) -> Option<Arc<Remote>> {
        self.live.read(cx).remote(key)
    }

    fn fail(&self, title: impl Into<SharedString>, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        cx.emit(Event::Notice(Notice::error(title, text)));
    }

    fn tell(&self, title: impl Into<SharedString>, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        cx.emit(Event::Notice(Notice { is_error: false, ..Notice::error(title, text) }));
    }

    fn project(&self, key: &str, cx: &App) -> Option<(Arc<Remote>, Project)> {
        let remote = self.remote(key, cx)?;
        let found = remote.shell.lock().unwrap().shell()?.projects.iter().find(|project| project.id == split(key).1).cloned();
        found.map(|project| (remote, project))
    }

    fn place(&self, key: &SharedString, cx: &App) -> Option<Place> {
        let remote = self.remote(key, cx)?;
        let id = split(key).1;
        if let Some(project) = id.strip_prefix("new:") {
            let (_, project) = self.project(&remote.key(project), cx)?;
            let draft = self.drafts.get(key).cloned().unwrap_or_default();
            let default = if remote.defaults(&project.id).1 { Mode::Worktree } else { Mode::Local };
            let mode = if draft.worktree.is_some() { Mode::Worktree } else { draft.mode.unwrap_or(default) };
            return Some(Place { key: key.clone(), project, thread: None, worktree: draft.worktree, branch: draft.branch, mode, remote });
        }
        let (thread, project) = {
            let state = remote.shell.lock().unwrap();
            let shell = state.shell()?;
            let thread = shell.threads.iter().find(|thread| thread.id == id).or_else(|| self.met.get(key))?.clone();
            let project = shell.projects.iter().find(|project| project.id == thread.project_id)?.clone();
            (thread, project)
        };
        let mode = if thread.worktree_path.is_some() { Mode::Worktree } else { Mode::Local };
        Some(Place { key: key.clone(), project, worktree: thread.worktree_path.clone(), branch: thread.branch.clone(), thread: Some(thread), mode, remote })
    }

    /// The git state of a folder, shared by everything that shows it and followed until none does.
    fn folder(&mut self, remote: &Arc<Remote>, cwd: &str, cx: &mut Context<Self>) -> Entity<Folder> {
        let key = (remote.id.clone(), cwd.to_owned());
        if let Some(folder) = self.folders.get(&key).and_then(WeakEntity::upgrade) {
            return folder;
        }
        self.folders.retain(|_, folder| folder.upgrade().is_some());
        let folder = cx.new(|cx| Folder::new(remote.clone(), cwd.to_owned(), cx));
        cx.subscribe(&folder, |_, _, folder::Event::Notice(notice), cx| cx.emit(Event::Notice(notice.clone()))).detach();
        self.folders.insert(key, folder.downgrade());
        folder
    }

    fn draft(&self, key: &SharedString) -> Draft {
        self.drafts.get(key).cloned().unwrap_or_default()
    }

    pub fn carry_plan(&mut self, from: &SharedString, to: &SharedString, cx: &mut Context<Self>) -> bool {
        if self.drafts.contains_key(to) || self.drafts.get(from).is_some_and(|draft| draft.branch.is_some() || draft.worktree.is_some() || draft.repositories.is_some()) {
            return false;
        }
        if let Some(draft) = self.drafts.remove(from) {
            self.apply_plan(from, cx);
            self.plan(to, |next| *next = draft, cx);
        }
        true
    }

    /// Changes where a thread that has not started will work.
    fn plan(&mut self, key: &SharedString, change: impl FnOnce(&mut Draft), cx: &mut Context<Self>) {
        let mut draft = self.draft(key);
        change(&mut draft);
        self.drafts.insert(key.clone(), draft);
        self.apply_plan(key, cx);
        cx.notify();
    }

    /// Hands the plan to the launch of the project's next thread.
    fn apply_plan(&mut self, key: &SharedString, cx: &mut Context<Self>) {
        let Some(place) = self.place(key, cx).filter(|place| place.thread.is_none()) else { return };
        let draft = self.draft(key);
        let mut strategy = match (&place.worktree, place.mode) {
            (Some(path), _) => json!({ "type": "existing_worktree", "worktreePath": path }),
            (None, Mode::Local) => json!({ "type": "root" }),
            (None, Mode::Worktree) => json!({ "type": "worktree", "startFromOrigin": self.starts_from_origin(&place) }),
        };
        let is_new = place.worktree.is_none() && place.mode == Mode::Worktree;
        // The checked out branch is what the picker shows as the base until another is chosen.
        let current = is_new.then(|| self.folder(&place.remote, place.cwd(), cx).read(cx).status.as_ref()?.ref_name.clone()).flatten();
        if let Some(branch) = draft.branch.clone().or(current) {
            strategy[if is_new { "baseRef" } else { "branch" }] = json!(branch);
        }
        if let Some(chosen) = draft.repositories.filter(|_| is_new) {
            strategy["repositories"] = chosen.iter().map(|path| json!({ "path": path })).collect();
        }
        place.remote.strategies.lock().unwrap().insert(place.project.id.clone(), strategy);
    }

    fn starts_from_origin(&self, place: &Place) -> bool {
        self.draft(&place.key).from_origin.unwrap_or_else(|| place.remote.setting(&place.project.id, "newWorktreesStartFromOrigin") == true)
    }

    /// Asks again for what a project tracks, and for a worktree's task folder.
    fn load_repositories(&mut self, place: &Place, cx: &mut Context<Self>) {
        let (remote, project, key) = (place.remote.clone(), place.project.id.clone(), place.project_key());
        cx.spawn(async move |this, cx| {
            let Ok(found) = call::<WorkspaceListFolders>(&remote, json!({ "projectId": project })).await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.tracked.insert(key, found.folders.clone()) != Some(found.folders) {
                    cx.notify();
                }
            });
        })
        .detach();
        let Some(path) = place.worktree.clone() else { return };
        let remote = place.remote.clone();
        cx.spawn(async move |this, cx| {
            let Ok(found) = call::<WorkspaceTaskFolder>(&remote, json!({ "worktreePath": path })).await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.tasks.insert((remote.id.clone(), path), found.task_folder.clone()) != Some(found.task_folder) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn task_folder(&self, place: &Place) -> Option<&TaskFolder> {
        self.tasks.get(&(place.remote.id.clone(), place.worktree.clone()?))?.as_ref()
    }

    /// Records where a started thread works now.
    fn record(&self, place: &Place, more: Value, cx: &mut Context<Self>) {
        let mut command = on_thread("thread.metadata.update", split(&place.key).1, more);
        command["expectedWorktreePath"] = json!(place.worktree);
        self.live.update(cx, |live, cx| live.command(&place.key, "update the thread", |_| command, cx));
    }
}

/// The word for a count, as in "2 files".
fn counted(count: usize, one: &str) -> String {
    format!("{count} {one}{}", if count == 1 { "" } else { "s" })
}

/// Opens a dialog that starts in one of its fields. Enter does `submit`, which closes it when that is due.
fn open_form<V: Render>(title: &'static str, width: f32, form: Entity<V>, start: Option<FocusHandle>, submit: fn(&mut V, &mut Window, &mut Context<V>), window: &mut Window, cx: &mut App) {
    // The menu a dialog was opened from gives focus back when it closes, so this waits for the first drawing.
    let starts = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if let Some(start) = start.as_ref().filter(|_| starts.replace(false)) {
            start.focus(window, cx);
        }
        let held = form.clone();
        dialog.title(title).w(px(width)).child(form.clone()).on_ok(move |_, window, cx| {
            held.update(cx, |form, cx| submit(form, window, cx));
            false
        })
    });
}

fn warning(cx: &App) -> Hsla {
    if cx.theme().is_dark() { rgb(0xfbbf24) } else { rgb(0xb45309) }.into()
}
