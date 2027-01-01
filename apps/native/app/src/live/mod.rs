//! Joins the connections, their state and the local store to the model the views draw. Everything
//! that waits, decodes or reduces runs on `runtime`; the UI thread only applies what changed.
mod assets;
pub(crate) mod commands;
pub mod desk;
mod environment;
mod lines;
mod diffs;
pub use diffs::{Refusal, Repository, Rewind, Workplace};
mod files;
pub use files::{Problem, Workspace, is_absolute};
mod list;
mod host;
mod moves;
pub use moves::{Loads, Refused};
mod network;
mod popout;
pub mod queue;
mod side;
pub use side::{SideKind, SideNews, SideStart};
pub use host::upgrading;
mod requests;
mod settings;
mod themes;
pub mod rows;
pub mod terminal;
mod thread;
mod timeline;

use crate::notify::{Watched, visits::{Visit, Visits}};
use crate::model::{Attachment, Change, Content, Details, Edit, Environment as Known, Link, Listed, Model, Project, Sending, Since, Sync, Thread, now, split};
use crate::{composer::Mode, requests::wire};
pub use assets::{Server, Uploads};
pub use commands::{describe, new_id};
pub use environment::explain;
pub use list::Act;
pub use rows::millis;
pub use commands::{Outcome, on_thread};
use commands::message;
pub use requests::Offer;
use requests::{Child, Wish};
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, SharedString, Task};
use rs3_core::{
    net::{Environment, Failure, Http, Net, Wake},
    state::{LoadTarget, ShellState},
    store::{Via, DraftMap, Keeping, Preferences, SavedEnvironment, Store},
};
use rs3_wire::{Lenient, Map, generated::{ManagedPolicySummary, OrchestrationV2ThreadShell as ThreadShell, ThreadGroup, ProviderOptionDescriptor, ServerProvider}};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io,
    time::Instant,
    sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}},
};
use thread::{Kept, Op};
use tokio::{runtime::Runtime, sync::mpsc, task::JoinHandle};

/// Threads left open in memory, so going back to one is instant.
const KEPT_THREADS: usize = 6;

/// Something the user has to know.
#[derive(Clone, Debug)]
pub struct Notice {
    pub title: SharedString,
    pub text: SharedString,
    pub is_error: bool,
    /// Offered for copying: a message that found no way back into its draft.
    pub copy: Option<SharedString>,
    /// The thread it is about, if that is not the open one.
    pub open: Option<SharedString>,
}

impl Notice {
    pub fn error(title: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self { title: title.into(), text: text.into(), is_error: true, copy: None, open: None }
    }
}

/// What the tasks of an environment tell the views.
enum Update {
    Link { environment: SharedString, link: Link },
    Label { environment: SharedString, label: SharedString },
    /// All rows of an environment when `projects` is set, else only the changed ones.
    Threads { environment: SharedString, projects: Option<Vec<Project>>, threads: Vec<Thread> },
    /// All an environment's threads, for the thread list.
    List { environment: SharedString, listed: Listed },
    Thread { thread: SharedString, epoch: u64, edits: Vec<Edit>, details: Option<Details> },
    Watched { environment: SharedString, watched: Watched },
    /// The server no longer lists it: deleted, or archived.
    Removed(SharedString),
    /// Its providers, settings or permissions changed.
    Configured,
    Keeping(Keeping),
}

#[derive(Default)]
pub(crate) struct Facts {
    pub(crate) shortcuts: Vec<rs3_wire::generated::ResolvedKeybindingRule>,
    label: String,
    origin: environment::Origin,
    pub(crate) capabilities: Value,
    pub(crate) settings: Value,
    pub(crate) themes: Value,
    pub(crate) providers: Vec<ServerProvider>,
    pub(crate) always_on: Option<bool>,
    /// Options that several models share.
    profiles: Option<Map<String, Lenient<ProviderOptionDescriptor>>>,
    policy: Option<ManagedPolicySummary>,
    pub(crate) permissions: Option<Vec<String>>,
    scratch: Option<String>,
    may_change: bool,
    /// Its machine is in a group with others.
    has_nodes: bool,
    machine: terminal::Machine,
    editors: Value,
    /// Counts the changes to all of the above.
    version: u64,
    configured: Option<desk::Configured>,
}

impl Facts {
    /// Keeps what an agent offers in one folder. The server leaves it out of its configuration.
    pub(crate) fn keep_catalog(&mut self, instance: &str, catalog: rs3_wire::generated::ServerProviderWorkspaceSnapshot) {
        let Some(provider) = self.providers.iter_mut().find(|provider| provider.instance_id == instance) else { return };
        let kept = provider.workspace_snapshots.get_or_insert_default();
        kept.retain(|old| old.cwd != catalog.cwd);
        kept.truncate(7);
        kept.insert(0, catalog);
    }

    /// The tags whose threads the user keeps out of sight on this server.
    fn hidden_tags(&self) -> Vec<String> {
        let tags = self.settings["hiddenThreadTags"].as_array().filter(|_| self.settings["hideTaggedThreads"] == true);
        tags.into_iter().flatten().filter_map(|tag| tag.as_str()).map(|tag| tag.trim().to_owned()).filter(|tag| !tag.is_empty()).collect()
    }
}

/// One environment, shared by the tasks that follow it.
pub struct Remote {
    runtime: tokio::runtime::Handle,
    pub(crate) strategies: Mutex<HashMap<String, Value>>,
    pub(crate) id: String,
    pub(crate) environment: Environment,
    pub(crate) http: Http,
    store: Arc<Store>,
    pub(crate) facts: Mutex<Facts>,
    // Lock shell before rows, rows before facts.
    pub(crate) shell: Mutex<ShellState>,
    rows: Mutex<list::Rows>,
    /// How often the list had to catch up with the server.
    lists: AtomicU64,
    updates: UnboundedSender<Update>,
}

impl Remote {
    fn tell(&self, update: Update) {
        let _ = self.updates.unbounded_send(update);
    }

    pub(crate) fn configured(&self, change: impl FnOnce(&mut Facts)) {
        let mut facts = self.facts.lock().unwrap();
        change(&mut facts);
        facts.version += 1;
        self.tell(Update::Configured);
    }

    pub(crate) fn key(&self, id: &str) -> SharedString {
        format!("{}/{id}", self.id).into()
    }
}

/// Runs disk work where it may block. None if it failed.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work).await.ok()
}

struct Joined {
    via: Option<Via>,
    direct: Vec<rs3_core::net::Route>,
    remote: Arc<Remote>,
    tasks: Vec<JoinHandle<()>>,
    kept: HashMap<String, Arc<Mutex<Kept>>>,
}

impl Drop for Joined {
    fn drop(&mut self) {
        self.tasks.iter().for_each(|task| task.abort());
    }
}

/// What a view may have to act on.
pub enum Event {
    Notice(Notice),
    /// Put a message that was not sent back in its draft.
    Restore { thread: SharedString, text: SharedString, files: Vec<Attachment> },
    /// A message went out with these.
    Sent(Vec<Attachment>),
    /// A new thread exists under this id now.
    Started { draft: SharedString, thread: SharedString },
    Removed(SharedString),
    /// A new thread to show, made from this one.
    Forked { origin: gpui_kit::AnyWindowHandle, from: SharedString, thread: SharedString },
    /// A message nobody had confirmed is in this thread after all.
    Arrived(SharedString),
    /// An edited queued message was saved. `steer` asks to send it into the running turn.
    EditSaved { thread: SharedString, steer: bool },
    /// The message edited in this thread is no longer queued.
    EditLeft(SharedString),
    /// The user removed an environment.
    Forgotten(SharedString),
    /// For notifications: where an environment's threads stand.
    Watched { environment: SharedString, watched: Watched },
    Side(SideNews),
    Paired,
    PairingFailed(SharedString),
    /// `ssh` needs a password. Whoever takes the question answers it.
    Ask(std::cell::RefCell<Option<rs3_core::host::ssh::Question>>),
}

pub struct Live {
    records: HashMap<String, Value>,
    pub model: Entity<Model>,
    pub documents: Entity<crate::files::Documents>,
    runtime: Runtime,
    net: Net,
    store: Option<Arc<Store>>,
    joined: Vec<Joined>,
    suspended: HashMap<String, Arc<Remote>>,
    updates: UnboundedSender<Update>,
    open: SharedString,
    /// The group for the next draft, and those of the drafts there are.
    pub next_group: Option<ThreadGroup>,
    draft_groups: HashMap<SharedString, ThreadGroup>,
    /// Closing it ends the open thread's task.
    ops: Option<mpsc::UnboundedSender<Op>>,
    recent: VecDeque<SharedString>,
    epochs: u64,
    pub keeping: Keeping,
    /// Whether the user can see the open thread.
    is_viewing: bool,
    /// Whether the main window is active.
    main_active: bool,
    /// Whether any window of the app is active.
    active: bool,
    visits: HashMap<SharedString, Visits>,
    /// What was typed to find the open thread.
    found_by: Option<String>,
    /// Looks at the open thread again later.
    next_visit: Option<Task<()>>,
    /// The open thread's files could not be listed yet.
    lacks_files: bool,
    /// Looks after the environments this app starts or tunnels to.
    pub desk: Option<Arc<rs3_core::host::Desk>>,
    /// What those that cannot be reached now are doing.
    pub servers: Vec<(Via, rs3_core::host::Status)>,
    /// The environments among them, whose connections have nothing to say yet.
    held: HashSet<SharedString>,
    /// Those that can be reached now.
    reached: HashSet<String>,
    pub forwards: Vec<rs3_core::host::forward::Forward>,
    side: side::Sides,
    /// Threads shown in windows of their own.
    popped: HashMap<SharedString, popout::Popped>,
    /// Threads the server is being asked about, for messages without an answer.
    checking: HashSet<SharedString>,
    /// Queued messages open in a message box, by thread.
    edits: HashMap<SharedString, queue::Edit>,
    /// Picks for the next message, by thread.
    wishes: HashMap<SharedString, Wish>,
    /// The open thread's subagents that wait for an approval.
    children: HashMap<SharedString, Vec<Child>>,
}

impl EventEmitter<Event> for Live {}

impl Live {
    pub fn new(model: Entity<Model>, store: Option<io::Result<Store>>, cx: &mut Context<Self>) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("rs3").enable_all().build().expect("the system refuses to start threads");
        let net = Net::new(runtime.handle().clone());
        let (updates, incoming) = unbounded();
        Self::receive(incoming, cx);
        let mut this = Self {
            documents: cx.new(|_| crate::files::Documents::new()),
            records: HashMap::new(),
            model,
            net,
            store: None,
            joined: vec![],
            suspended: HashMap::new(),
            updates,
            open: "".into(),
            next_group: None,
            draft_groups: HashMap::new(),
            ops: None,
            recent: VecDeque::new(),
            epochs: 0,
            keeping: Keeping::Checking,
            is_viewing: true,
            main_active: false,
            active: false,
            visits: HashMap::new(),
            found_by: None,
            next_visit: None,
            lacks_files: false,
            desk: None,
            servers: vec![],
            held: HashSet::new(),
            reached: HashSet::new(),
            forwards: vec![],
            side: side::Sides::default(),
            popped: HashMap::new(),
            checking: HashSet::new(),
            edits: HashMap::new(),
            wishes: HashMap::new(),
            children: HashMap::new(),
            runtime,
        };
        match store {
            Some(Ok(store)) => {
                this.start(Arc::new(store), cx);
                this.watch_network(cx);
            }
            None => {}
            Some(Err(error)) => this.notify(Notice::error("Your connections could not be read", error.to_string()), cx),
        }
        this
    }

    fn receive(mut incoming: UnboundedReceiver<Update>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Some(first) = incoming.next().await {
                let mut batch = vec![first];
                while let Ok(update) = incoming.try_recv() {
                    batch.push(update);
                }
                if this.update(cx, |this, cx| batch.into_iter().for_each(|update| this.apply(update, cx))).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn start(&mut self, store: Arc<Store>, cx: &mut Context<Self>) {
        self.store = Some(store.clone());
        let (mut keeping, updates) = (store.credentials.keeping(), self.updates.clone());
        self.runtime.spawn(async move {
            loop {
                let _ = updates.unbounded_send(Update::Keeping(keeping.borrow_and_update().clone()));
                if keeping.changed().await.is_err() {
                    return;
                }
            }
        });
        match store.connections.list() {
            Ok(known) => {
                if let Some(path) = known.set_aside {
                    self.notify(Notice::error("Your connections could not be read", format!("The damaged file was kept as {}.", path.display())), cx);
                }
                let left_out = self.start_desk(&store, &known.environments, cx);
                for saved in known.environments.into_iter().filter(|saved| !left_out.contains(&saved.id)) {
                    self.join(saved, cx);
                }
            }
            Err(error) => self.notify(Notice::error("Your connections could not be read", error.to_string()), cx),
        }
        self.runtime.spawn_blocking(move || store.tidy());
    }

    fn watch_network(&mut self, cx: &mut Context<Self>) {
        let (report, mut reports) = unbounded();
        self.runtime.spawn(network::watch(move |offline| {
            let _ = report.unbounded_send(offline);
        }));
        cx.spawn(async move |this, cx| {
            while let Some(offline) = reports.next().await {
                let tell = |this: &mut Self, _: &mut Context<Self>| {
                    for joined in &this.joined {
                        joined.remote.environment.set_offline(offline);
                        joined.remote.environment.wake(Wake::NetworkChanged);
                    }
                };
                if this.update(cx, tell).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn join(&mut self, saved: SavedEnvironment, cx: &mut Context<Self>) {
        let address = host::place(&saved);
        if !saved.is_off {
            self.connect(&saved, cx);
        }
        self.model.update(cx, |model, cx| {
            model.environments.push(Known {
                id: saved.id.into(),
                label: saved.label.into(),
                address: address.into(),
                link: if saved.is_off { Link::Off } else { Link::Connecting },
                has_threads: false,
            });
            cx.emit(Change::Environments);
        });
    }

    fn connect(&mut self, saved: &SavedEnvironment, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else { return };
        // Its last address says nothing before the desk has reached it again.
        let waits = saved.via.is_some() && self.servers_wait_for(saved);
        let mut routes = saved.routes().unwrap_or_default();
        let direct = routes.iter().skip(usize::from(saved.via.is_some())).cloned().collect::<Vec<_>>();
        if waits {
            routes = direct.clone();
        }
        if waits && routes.is_empty() {
            self.held.insert(saved.id.clone().into());
        }
        let remote = if let Some(remote) = self.suspended.remove(&saved.id) {
            remote.http.set_routes(routes.clone());
            remote.environment.set_routes(routes);
            remote
        } else {
            let credentials = store.credentials.clone();
            let environment = self.net.connect(&saved.id, routes.clone(), saved.last_route.as_deref(), credentials.clone());
            let http = self.net.http(&environment, routes, credentials);
            Arc::new(Remote {
                runtime: self.runtime.handle().clone(),
                strategies: Mutex::default(),
                id: saved.id.clone(),
                environment,
                http,
                store,
                facts: Mutex::new(Facts { label: saved.label.clone(), origin: Default::default(), capabilities: Value::Null, settings: Value::Null, ..Default::default() }),
                shell: Mutex::default(),
                rows: Mutex::default(),
                lists: AtomicU64::new(0),
                updates: self.updates.clone(),
            })
        };
        let tasks = vec![self.runtime.spawn(environment::watch(remote.clone())), self.runtime.spawn(environment::list(remote.clone()))];
        remote.environment.set_in_use(in_use(self.active, saved.via.as_ref()));
        self.joined.push(Joined { via: saved.via.clone(), direct, remote, tasks, kept: HashMap::new() });
        for key in self.visible_on(&saved.id) {
            let ops = self.follow(&key, cx);
            *self.ops_of(&key) = ops;
        }
        if split(&self.model.read(cx).files_of).0 == saved.id {
            self.lacks_files = true;
        }
    }

    pub(crate) fn remote(&self, id: &str) -> Option<Arc<Remote>> {
        let environment = split(id).0;
        self.joined.iter().find(|joined| joined.remote.id == environment).map(|joined| joined.remote.clone())
    }

    /// Reads the records of a thread that is open, or was a moment ago.
    pub(crate) fn projection<T>(&self, key: &str, read: impl FnOnce(&rs3_core::state::Projection) -> T) -> Option<T> {
        let (environment, id) = split(key);
        let kept = self.joined.iter().find(|joined| joined.remote.id == environment)?.kept.get(id)?;
        kept.lock().unwrap().records().map(read)
    }

    /// Gives a thread the list leaves out, such as a subagent's, a row of its own for the open view.
    pub(crate) fn reveal_thread(&mut self, key: &SharedString, shell: &ThreadShell, cx: &mut Context<Self>) {
        let Some(remote) = self.remote(key) else { return };
        let titles = remote.shell.lock().unwrap().shell().map(|shell| rows::project_titles(&shell.projects)).unwrap_or_default();
        let label = remote.facts.lock().unwrap().label.clone().into();
        let mut shell = shell.clone();
        (shell.lineage.relationship_to_parent, shell.lineage.side_chat, shell.lineage.workflow_step) = (None, None, None);
        let Some(row) = rows::thread(&remote.id, &label, &titles, &shell, now()) else { return };
        self.model.update(cx, |model, cx| {
            if model.threads.iter().any(|thread| thread.id == *key) || model.drafts.contains(&row) {
                return;
            }
            model.drafts.retain(|draft| draft.id != *key);
            model.drafts.push(row);
            cx.emit(Change::Threads);
        });
    }

    pub fn notify(&self, notice: Notice, cx: &mut Context<Self>) {
        cx.emit(Event::Notice(notice));
    }

    /// Runs `work` on the runtime and hands its result to `then` on the UI thread.
    fn ask<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let work = self.runtime.spawn(work);
        cx.spawn(async move |this, cx| {
            if let Ok(result) = work.await {
                let _ = this.update(cx, |this, cx| then(this, result, cx));
            }
        })
        .detach();
    }

    fn apply(&mut self, update: Update, cx: &mut Context<Self>) {
        match update {
            Update::Link { environment, .. } if self.held.contains(&environment) || self.suspended.contains_key(environment.as_ref()) => {}
            Update::Link { environment, link } => {
                let connected = link == Link::Connected;
                if matches!(link, Link::Reconnecting(_)) {
                    self.check_tunnel(&environment);
                }
                self.model.update(cx, |model, cx| {
                    if let Some(known) = model.environments.iter_mut().find(|known| known.id == environment)
                        && known.link != link
                    {
                        known.link = link;
                        cx.emit(Change::Environments);
                    }
                });
                if connected {
                    self.list_missing_files(cx);
                }
            }
            Update::Label { environment, label } => self.model.update(cx, |model, cx| {
                if let Some(known) = model.environments.iter_mut().find(|known| known.id == environment)
                    && known.label != label
                {
                    known.label = label.clone();
                    model.threads.iter_mut().filter(|thread| split(&thread.id).0 == environment.as_ref()).for_each(|thread| thread.environment = label.clone());
                    cx.emit(Change::Environments);
                    cx.emit(Change::Threads);
                }
            }),
            Update::Threads { environment, projects, threads } => {
                // A removed environment's last updates may still be on their way.
                if self.remote(&format!("{environment}/")).is_none() {
                    return;
                }
                self.model.update(cx, |model, cx| {
                    let whole = projects.is_some();
                    if let Some(projects) = projects {
                        model.projects.retain(|project| split(&project.id).0 != environment.as_ref());
                        for draft in &mut model.drafts {
                            let (host, id) = split(&draft.id);
                            if host == environment.as_ref()
                                && let Some(id) = id.strip_prefix("new:")
                                && let Some(project) = projects.iter().find(|project| split(&project.id).1 == id)
                            {
                                draft.project = project.title.clone();
                            }
                        }
                        model.projects.extend(projects);
                    }
                    if let Some(known) = model.environments.iter_mut().find(|known| known.id == environment) {
                        known.has_threads = true;
                    }
                    model.set_threads(&environment, whole, threads, cx);
                    cx.emit(Change::Environments);
                });
                self.list_missing_files(cx);
                self.settle_uncertain_starts(cx);
                self.settle_uncertain_elsewhere(cx);
                for key in self.visible_on(&environment) {
                    self.watch_children(key, cx);
                }
                self.reveal_beside(&environment, cx);
                self.visit(cx);
            }
            Update::List { environment, listed } => {
                if self.remote(&format!("{environment}/")).is_some() {
                    self.model.update(cx, |model, cx| {
                        model.lists.insert(environment, listed);
                        cx.emit(Change::Threads);
                    });
                    self.seek_moved(cx);
                    self.visit(cx);
                }
            }
            Update::Thread { thread, epoch, edits, details } => {
                self.model.update(cx, |model, cx| {
                    model.edit(&thread, epoch, edits, cx);
                    if let Some(details) = details
                        && let Some(content) = model.contents.get_mut(&thread).filter(|content| content.epoch == epoch)
                    {
                        content.details = details;
                        cx.emit(Change::Details(thread.clone()));
                    }
                });
                self.settle_uncertain_messages(&thread, cx);
                self.follow_edit(&thread, cx);
            }
            Update::Keeping(keeping) => {
                let was_saved = matches!(self.keeping, Keeping::Saved);
                if keeping == Keeping::Saved && !was_saved {
                    self.wake(Wake::CredentialsChanged);
                }
                self.keeping = keeping;
                self.tell_of_no_keyring(cx);
                self.model.update(cx, |_, cx| cx.emit(Change::Environments));
            }
            Update::Configured => {
                self.refresh_themes(cx);
                self.model.update(cx, |_, cx| cx.emit(Change::Environments));
            }
            Update::Watched { environment, watched } => {
                cx.emit(Event::Watched { environment, watched });
                self.visit(cx);
            }
            Update::Removed(thread) => cx.emit(Event::Removed(thread)),
        }
    }

    /// Has each server tell of the threads that moved to it from the others.
    fn seek_moved(&self, cx: &App) {
        let mut sought: HashMap<&str, HashSet<String>> = HashMap::new();
        let model = self.model.read(cx);
        for next in model.lists.values().flat_map(|list| &list.threads).filter_map(|thread| thread.continues_as.as_deref()) {
            let (environment, id) = split(next);
            sought.entry(environment).or_default().insert(id.to_owned());
        }
        for joined in &self.joined {
            joined.remote.seek(sought.remove(joined.remote.id.as_str()).unwrap_or_default());
        }
    }

    /// Writes a setting of this machine. The file is small, and a closing window cannot wait.
    pub fn recall(&self) -> Preferences {
        self.store.as_ref().and_then(|store| store.preferences.load().ok()).unwrap_or_default()
    }

    pub fn remember(&self, change: impl FnOnce(&mut Preferences)) {
        if let Some(Err(error)) = self.store.as_ref().map(|store| store.preferences.update(change)) {
            eprintln!("settings were not saved: {error}");
        }
    }

    pub fn wake(&self, wake: Wake) {
        if let (Wake::Resumed, Some(desk)) = (wake, &self.desk) {
            desk.resumed();
        }
        self.joined.iter().for_each(|joined| joined.remote.environment.wake(wake));
    }

    pub fn set_main_active(&mut self, active: bool) {
        self.main_active = active;
        self.refresh_active();
    }

    fn refresh_active(&mut self) {
        let active = self.main_active || self.popped.values().any(|popped| popped.is_active);
        if self.active == active {
            return;
        }
        self.active = active;
        for joined in &self.joined {
            joined.remote.environment.set_in_use(in_use(self.active, joined.via.as_ref()));
        }
    }

    /// Whether the open thread is in front of the user.
    pub fn set_viewing(&mut self, is_viewing: bool, cx: &mut Context<Self>) {
        self.is_viewing = is_viewing;
        let files_of = self.model.read(cx).files_of.clone();
        if is_viewing && files_of != self.open && !self.is_beside(&files_of) {
            self.list_files(&self.open.clone(), cx);
        }
        self.visit(cx);
    }

    /// The unsent messages of the last run.
    pub fn saved_drafts(&self) -> DraftMap {
        self.store.as_ref().and_then(|store| store.drafts.load().ok()).unwrap_or_default()
    }

    pub fn save_drafts(&self, drafts: DraftMap) {
        if let Some(store) = &self.store {
            store.drafts.save(drafts);
        }
    }

    /// A closing window cannot leave before its text is on disk.
    pub fn flush_drafts(&self) {
        if let Some(store) = &self.store {
            store.drafts.flush();
        }
    }

    /// Where this machine's files are.
    pub fn directory(&self) -> Option<std::path::PathBuf> {
        self.store.as_ref().map(|store| store.directory.clone())
    }

    pub fn retry(&self, environment: &str) {
        if let Some(remote) = self.remote(&format!("{environment}/")) {
            self.retry_desk(&remote);
            remote.environment.wake(Wake::Retry);
        }
    }

    /// Lets the system ask for its keyring's password again.
    pub fn unlock(&self) {
        if let Some(store) = &self.store {
            store.credentials.unlock();
        }
    }

    pub fn pair(&mut self, link: String, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else { return cx.emit(Event::PairingFailed("Your connections could not be read".into())) };
        let net = self.net.clone();
        let work = async move {
            let paired = store.pair(&net, &link, &device_name(), None).await.map_err(|failure| match failure {
                Failure::SignIn(_) => "This pairing link has expired or was already used. Create a new one.".to_owned(),
                failure => environment::explain(&failure),
            })?;
            let id = paired.environment_id.clone();
            let known = blocking(move || store.connections.list()).await.and_then(Result::ok);
            known.and_then(|known| known.environments.into_iter().find(|saved| saved.id == id)).ok_or_else(|| "The connection could not be saved.".to_owned())
        };
        let then = |this: &mut Self, result: Result<SavedEnvironment, String>, cx: &mut Context<Self>| match result {
            Ok(saved) => {
                // It may be paired again, over the same address or another one.
                this.reconnect(saved, cx);
                cx.emit(Event::Paired);
            }
            Err(reason) => cx.emit(Event::PairingFailed(reason.into())),
        };
        self.ask(work, then, cx);
    }

    /// Forgets an environment here. Nothing changes on its server.
    pub fn remove(&mut self, environment: &str, cx: &mut Context<Self>) {
        cx.emit(Event::Forgotten(environment.to_owned().into()));
        self.disconnect(environment, cx);
        self.leave(environment, true, cx);
        let Some(store) = self.store.clone() else { return };
        let environment = environment.to_owned();
        let work = async move { blocking(move || store.remove(&environment)).await };
        let then = |this: &mut Self, result: Option<io::Result<()>>, cx: &mut Context<Self>| {
            if let Some(Err(error)) = result {
                this.notify(Notice::error("Could not remove backend", error.to_string()), cx);
            }
        };
        self.ask(work, then, cx);
    }

    fn suspend(&mut self, environment: &str) {
        self.reached.remove(environment);
        self.held.remove(environment);
        if let Some(index) = self.joined.iter().position(|joined| joined.remote.id == environment) {
            let joined = self.joined.remove(index);
            joined.remote.http.set_routes(vec![]);
            joined.remote.environment.set_routes(vec![]);
            self.suspended.insert(environment.to_owned(), joined.remote.clone());
        }
    }

    /// Shows an environment no longer, and keeps what is saved about it.
    fn leave(&mut self, environment: &str, forget: bool, cx: &mut Context<Self>) {
        self.held.remove(environment);
        self.popped.keys().filter(|thread| split(thread).0 == environment).for_each(|thread| cx.emit(Event::Removed(thread.clone())));
        self.popped.retain(|thread, _| split(thread).0 != environment);
        self.side.tabs.iter_mut().filter(|(thread, _)| split(thread).0 == environment).for_each(|(_, ops)| *ops = None);
        if split(&self.open).0 == environment {
            self.ops = None;
            if forget { self.open = "".into(); }
        }
        self.suspend(environment);
        if forget { self.suspended.remove(environment); self.edits.retain(|thread, _| split(thread).0 != environment); }
        self.recent.retain(|thread| split(thread).0 != environment);
        self.wishes.retain(|thread, _| split(thread).0 != environment);
        self.model.update(cx, |model, cx| {
            model.environments.retain(|known| known.id != environment);
            model.projects.retain(|project| split(&project.id).0 != environment);
            model.contents.retain(|thread, content| split(thread).0 != environment || !forget && !content.sending.is_empty());
            if forget { model.drafts.retain(|thread| split(&thread.id).0 != environment); }
            model.archived = None;
            model.lists.remove(environment);
            model.set_threads(environment, true, vec![], cx);
            cx.emit(Change::Environments);
        });
    }

    /// Shows a thread and keeps it current until another one is opened.
    pub fn open(&mut self, key: SharedString, found_by: Option<String>, cx: &mut Context<Self>) {
        if key == self.open {
            return;
        }
        self.open = key.clone();
        self.ops = None;
        self.children.retain(|key, _| self.popped.contains_key(key) || self.side.tabs.contains_key(key));
        self.visits.retain(|key, _| self.popped.contains_key(key) || self.side.tabs.contains_key(key));
        self.found_by = found_by;
        if self.popped.contains_key(&key) {
            return;
        }
        if self.is_viewing { self.list_files(&key, cx); }
        self.ops = self.follow(&key, cx);
        self.unload_old(cx);
        self.watch_children(key, cx);
        self.visit(cx);
    }

    fn unload_old(&mut self, cx: &mut Context<Self>) {
        // One with a message on its way stays, so its text is not lost.
        let is_idle = |key: &SharedString| self.model.read(cx).contents.get(key).is_none_or(|content| content.sending.is_empty()) && !self.is_open(key);
        let surplus = self.recent.len().saturating_sub(KEPT_THREADS);
        let old: Vec<_> = self.recent.iter().take(surplus).filter(|key| is_idle(key)).cloned().collect();
        self.recent.retain(|key| !old.contains(key));
        for oldest in old {
            let (environment, id) = split(&oldest);
            if let Some(joined) = self.joined.iter_mut().find(|joined| joined.remote.id == environment) {
                joined.kept.remove(id);
            }
            self.model.update(cx, |model, _| model.contents.remove(&oldest));
        }
    }

    /// Keeps a thread current until the returned sender is dropped.
    fn follow(&mut self, key: &SharedString, cx: &mut Context<Self>) -> Option<mpsc::UnboundedSender<Op>> {
        let (environment, id) = split(key);
        if id.starts_with("new:") {
            return None;
        }
        self.epochs += 1;
        let (epoch, runtime) = (self.epochs, self.runtime.handle().clone());
        let joined = self.joined.iter_mut().find(|joined| joined.remote.id == environment)?;
        let (ops, incoming) = mpsc::unbounded_channel();
        let is_new = !joined.kept.contains_key(id);
        let kept = joined.kept.entry(id.to_owned()).or_insert_with(|| Arc::new(Mutex::new(Kept::new(id, epoch)))).clone();
        kept.lock().unwrap().set_visibility(crate::preferences::get(cx).tool_call_visibility);
        let task = runtime.spawn(thread::follow(joined.remote.clone(), id.to_owned(), kept, epoch, incoming));
        joined.tasks.retain(|task| !task.is_finished());
        joined.tasks.push(task);
        self.recent.retain(|other| other != key);
        self.recent.push_back(key.clone());
        self.model.update(cx, |model, _| {
            if is_new {
                let sending = model.contents.remove(key).map(|content| content.sending).unwrap_or_default();
                model.contents.insert(key.clone(), Content { epoch, sending, ..Default::default() });
            }
        });
        Some(ops)
    }

    fn list_files(&mut self, key: &SharedString, cx: &mut Context<Self>) {
        let remote = self.remote(key);
        self.model.update(cx, |model, _| { model.files_of = key.clone(); model.files.clear(); model.loading_files = remote.is_some(); });
        let Some(remote) = remote else { return };
        let (id, key) = (split(key).1.to_owned(), key.clone());
        let work = async move {
            match id.strip_prefix("new:") {
                Some(project) => remote.files(None, Some(project)).await,
                None => remote.files(Some(&id), None).await,
            }
        };
        let then = move |this: &mut Self, files: Option<Vec<String>>, cx: &mut Context<Self>| {
            if this.model.read(cx).files_of == key {
                this.lacks_files = files.is_none();
                let files = files.unwrap_or_default();
                this.model.update(cx, |model, cx| {
                    model.loading_files = false;
                    model.files = files.into_iter().map(SharedString::from).collect();
                    cx.notify();
                });
            }
        };
        self.ask(work, then, cx);
    }

    fn list_missing_files(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.lacks_files) {
            let key = self.model.read(cx).files_of.clone();
            self.list_files(&key, cx);
        }
    }

    fn op(&self, key: &str, op: Op) {
        if let Some(ops) = self.popped.get(key).and_then(|popped| popped.ops.as_ref()).or_else(|| self.side.tabs.get(key)?.as_ref()).or_else(|| self.ops.as_ref().filter(|_| self.open == key)) {
            let _ = ops.send(op);
        }
    }

    pub fn load_earlier(&self, thread: &str) {
        self.op(thread, Op::Load(LoadTarget::Earlier));
    }

    pub fn load_gap(&self, thread: &str, seam: &str) {
        self.op(thread, Op::Load(LoadTarget::Gap(seam.into())));
    }



    /// A row for a thread that starts with its first message.
    pub fn draft(&mut self, project: &str, cx: &mut Context<Self>) -> SharedString {
        let (environment, project_id) = split(project);
        let id = SharedString::from(format!("{environment}/new:{project_id}"));
        self.draft_groups.remove(&id);
        self.draft_groups.extend(self.next_group.take().map(|group| (id.clone(), group)));
        let model = self.remote(project).and_then(|remote| remote.defaults(project_id).0).map(|selection| rows::model_name(&selection.model));
        self.model.update(cx, |model_state, cx| {
            let title = model_state.projects.iter().find(|held| held.id == project).map(|project| project.title.clone()).unwrap_or_default();
            let environment = model_state.environment(project).map(|known| known.label.clone()).unwrap_or_default();
            model_state.drafts.retain(|draft| draft.id != id);
            model_state.drafts.push(Thread { id: id.clone(), title: "New thread".into(), project: title, environment, model: model.unwrap_or_default(), ..Default::default() });
            cx.emit(Change::Threads);
        });
        id
    }

    pub fn send(&mut self, key: SharedString, text: SharedString, files: Vec<Attachment>, mode: Mode, cx: &mut Context<Self>) {
        let is_connected = self.model.read(cx).environment(&key).is_some_and(|known| known.link == Link::Connected);
        let Some(remote) = self.remote(&key).filter(|_| is_connected) else { return self.not_sent(key, text, files, Outcome::NotConnected, cx) };
        let (id, message_id) = (split(&key).1.to_owned(), new_id());
        let sending = Sending { message: message_id.clone(), text: text.clone(), files: files.clone(), uncertain: None };
        self.model.update(cx, |model, cx| {
            model.contents.entry(key.clone()).or_default().sending.push(sending);
            cx.emit(Change::Details(key.clone()));
        });
        let context = self.context(&text);
        let (sent_text, sent_files, sent_id) = (text.clone(), files.clone(), message_id.clone());
        let project = id.strip_prefix("new:").map(str::to_owned);
        // Known before the answer, so a start whose answer is lost can be recognized later. It
        // doubles as the first message's id.
        let thread_id = if project.is_some() { message_id.clone() } else { id };
        let started = remote.key(&thread_id);
        let is_start = project.is_some();
        let wish = self.wishes.get(&key).cloned().unwrap_or_default();
        let group = self.draft_groups.get(&key).cloned();
        let sent_wish = wish.clone();
        let approvals: Vec<_> = self.model.read(cx).details(&key).map(|details| details.requests.approvals.clone()).unwrap_or_default();
        let set_mode = wish.mode.clone().filter(|mode| self.model.read(cx).details(&key).and_then(|details| details.setup.as_ref()).is_none_or(|setup| setup.mode != *mode));
        let kept = self.joined.iter().find(|joined| joined.remote.id == remote.id).and_then(|joined| joined.kept.get(&thread_id)).cloned();
        let work = async move {
            if let Some(project) = project {
                return remote.launch(&project, &thread_id, &sent_id, &sent_text, &sent_files, context, &wish, group).await;
            }
            // The agent takes these words as the reason it was declined, so there is no message to send.
            if let Some(first) = approvals.first().filter(|first| first.live && first.feedback && sent_files.is_empty()) {
                return match remote.decline(&thread_id, &first.request, Some(sent_text.to_string())).await {
                    Outcome::Unknown => Outcome::Refused("The connection dropped before this finished. It may still have arrived; check the thread before you send it again.".into()),
                    outcome => outcome,
                };
            }
            // A message sent over approvals redirects the agent, and any still waiting would block it.
            for approval in approvals.iter().filter(|approval| approval.live) {
                match remote.decline(&thread_id, &approval.request, None).await {
                    Outcome::Done => {}
                    Outcome::Unknown => return Outcome::NotConnected,
                    outcome => return outcome,
                }
            }
            let arrived = kept.is_some_and(|kept| kept.lock().unwrap().approvals().any(|id| approvals.iter().all(|declined| declined.request != *id)));
            if arrived && !approvals.is_empty() {
                return Outcome::Refused("Another approval arrived, so your message wasn't sent. Send again when it's ready.".into());
            }
            if let Some(mode) = set_mode {
                match remote.command(wire::set_mode(new_id(), &*thread_id, mode)).await {
                    Outcome::Done => {}
                    Outcome::Unknown => return Outcome::NotConnected,
                    outcome => return outcome,
                }
            }
            remote.dispatch(message(&thread_id, &sent_id, &sent_text, &sent_files, context, mode, wish.model.as_ref())).await
        };
        let then = move |this: &mut Self, outcome: Outcome, cx: &mut Context<Self>| {
            if outcome == Outcome::Unknown {
                let lists = this.remote(&key).map_or(0, |remote| remote.lists.load(Ordering::Relaxed));
                this.model.update(cx, |model, cx| {
                    let since = Since { syncs: model.details(&key).map_or(0, |details| details.syncs), lists };
                    let held = model.contents.get_mut(&key).and_then(|content| content.sending.iter_mut().find(|sending| sending.message == message_id));
                    if let Some(held) = held {
                        held.uncertain = Some(since);
                    }
                    cx.emit(Change::Details(key.clone()));
                });
                if !this.is_open(&key) && !is_start {
                    let notice = Notice::error("Message not confirmed", "The connection dropped before this finished. It is checked once the environment is connected again.");
                    this.notify(this.about(notice, &key, cx), cx);
                }
                this.settle_uncertain_messages(&key, cx);
                return;
            }
            this.forget_sending(&key, &message_id, cx);
            if outcome == Outcome::Done {
                cx.emit(Event::Sent(files.clone()));
            }
            if outcome == Outcome::Done && this.wishes.get(&key) == Some(&sent_wish) {
                this.wishes.remove(&key);
                this.model.update(cx, |_, cx| cx.emit(Change::Details(key.clone())));
            }
            match outcome {
                Outcome::Done if is_start => this.started(key, started, cx),
                Outcome::Done => {}
                outcome => this.not_sent(key, text, files, outcome, cx),
            }
        };
        self.ask(work, then, cx);
    }

    /// Gives up waiting for word of a message and puts it back in the composer.
    pub fn take_back(&mut self, key: &SharedString, sending: &Sending, cx: &mut Context<Self>) {
        self.forget_sending(key, &sending.message, cx);
        cx.emit(Event::Restore { thread: key.clone(), text: sending.text.clone(), files: sending.files.clone() });
    }

    fn started(&mut self, draft: SharedString, thread: SharedString, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            // The list may not have it yet, and the view needs a title until then.
            if model.thread(&thread).is_none()
                && let Some(row) = model.thread(&draft).cloned()
            {
                model.drafts.push(Thread { id: thread.clone(), running: true, ..row });
            }
            cx.emit(Change::Threads);
        });
        cx.emit(Event::Started { draft, thread });
    }

    fn forget_sending(&mut self, key: &SharedString, message: &str, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            if let Some(content) = model.contents.get_mut(key) {
                content.sending.retain(|sending| sending.message != message);
                // A draft holds nothing else, and would look like a thread that is loading.
                if content.sending.is_empty() && split(key).1.starts_with("new:") {
                    model.contents.remove(key);
                }
                cx.emit(Change::Details(key.clone()));
            }
        });
    }

    fn not_sent(&mut self, key: SharedString, text: SharedString, files: Vec<Attachment>, outcome: Outcome, cx: &mut Context<Self>) {
        let notice = match outcome {
            Outcome::NotConnected => Notice::error("Not connected: message not sent", "Reconnecting to the environment. Try again once it is connected."),
            Outcome::Unknown => Notice::error("Message may not have been sent", "The connection dropped before this finished, and the message is not among the latest in the thread."),
            Outcome::Refused(reason) => Notice::error("Message not sent", reason),
            Outcome::Done => return,
        };
        let notice = self.about(notice, &key, cx);
        cx.emit(Event::Restore { thread: key, text, files });
        self.notify(notice, cx);
    }

    /// Once a thread is live again it shows whether a message without an answer arrived.
    fn settle_uncertain_messages(&mut self, key: &SharedString, cx: &mut Context<Self>) {
        let Some(content) = self.model.read(cx).contents.get(key).filter(|content| content.details.sync == Sync::Live) else { return };
        let arrived = |sending: &Sending| content.details.recent_messages.contains(&sending.message);
        let is_known = |sending: &&Sending| sending.uncertain.is_some_and(|since| arrived(sending) || content.details.syncs > since.syncs);
        let known: Vec<_> = content.sending.iter().filter(is_known).map(|sending| (sending.clone(), arrived(sending))).collect();
        known.into_iter().for_each(|(sending, arrived)| self.conclude(key, sending, arrived, cx));
    }

    /// The same for new threads, by the list.
    fn settle_uncertain_starts(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let is_draft = |key: &SharedString| split(key).1.starts_with("new:");
        let mut settled = Vec::new();
        for (key, content) in model.contents.iter().filter(|(key, _)| is_draft(key)) {
            let Some(remote) = self.remote(key) else { continue };
            let is_live = remote.shell.lock().unwrap().status() == rs3_core::state::ShellStatus::Live;
            let lists = remote.lists.load(Ordering::Relaxed);
            for (sending, after) in content.sending.iter().filter_map(|sending| Some((sending, sending.uncertain?))) {
                let thread = SharedString::from(format!("{}/{}", split(key).0, sending.message));
                let exists = model.threads.iter().any(|row| row.id == thread);
                if exists || is_live && lists > after.lists {
                    settled.push((key.clone(), sending.clone(), exists.then_some(thread)));
                }
            }
        }
        for (key, sending, thread) in settled {
            self.forget_sending(&key, &sending.message, cx);
            match thread {
                Some(thread) => {
                    cx.emit(Event::Sent(sending.files));
                    self.started(key, thread, cx);
                }
                None => self.not_sent(key, sending.text, sending.files, Outcome::Unknown, cx),
            }
        }
    }

    /// The same for messages of threads that are not open: asks the server for each.
    fn settle_uncertain_elsewhere(&mut self, cx: &mut Context<Self>) {
        let mut due = Vec::new();
        for (key, content) in &self.model.read(cx).contents {
            let Some(since) = content.sending.iter().filter_map(|sending| sending.uncertain).map(|since| since.lists).max() else { continue };
            let Some(remote) = self.remote(key).filter(|_| !self.is_open(key) && !split(key).1.starts_with("new:")) else { continue };
            let is_live = remote.shell.lock().unwrap().status() == rs3_core::state::ShellStatus::Live;
            if is_live && remote.lists.load(Ordering::Relaxed) > since {
                due.push((key.clone(), remote));
            }
        }
        for (key, remote) in due {
            if !self.checking.insert(key.clone()) {
                continue;
            }
            let id = split(&key).1.to_owned();
            let asked = remote.clone();
            let work = async move { asked.http.thread_snapshot(&id, true, false).await.ok().map(|found| found.map_or(vec![], |found| found.projection.messages.into_iter().map(|message| message.id).collect::<Vec<_>>())) };
            let then = move |this: &mut Self, messages: Option<Vec<String>>, cx: &mut Context<Self>| {
                this.checking.remove(&key);
                // The open thread shows for itself.
                if this.is_open(&key) {
                    return;
                }
                let sendings = this.model.read(cx).contents.get(&key).map(|content| content.sending.clone()).unwrap_or_default();
                for sending in sendings.into_iter().filter(|sending| sending.uncertain.is_some()) {
                    match &messages {
                        Some(messages) => this.conclude(&key, sending.clone(), messages.contains(&sending.message), cx),
                        // Not before the next sync, or a server that fails would be asked all the time.
                        None => this.model.update(cx, |model, _| {
                            let held = model.contents.get_mut(&key).and_then(|content| content.sending.iter_mut().find(|held| held.message == sending.message));
                            if let Some(since) = held.and_then(|held| held.uncertain.as_mut()) {
                                since.lists = remote.lists.load(Ordering::Relaxed);
                            }
                        }),
                    }
                }
            };
            self.ask(work, then, cx);
        }
    }

    fn conclude(&mut self, key: &SharedString, sending: Sending, arrived: bool, cx: &mut Context<Self>) {
        self.forget_sending(key, &sending.message, cx);
        if arrived {
            cx.emit(Event::Sent(sending.files));
            cx.emit(Event::Arrived(key.clone()));
        } else {
            self.not_sent(key.clone(), sending.text, sending.files, Outcome::Unknown, cx);
        }
    }

    /// Names the thread of a notice, unless the user is looking at it.
    fn about(&self, notice: Notice, key: &SharedString, cx: &App) -> Notice {
        let thread = self.model.read(cx).thread(key).filter(|_| !self.is_open(key));
        match thread {
            Some(thread) => Notice { text: format!("In “{}”: {}", thread.title, notice.text).into(), open: Some(key.clone()), ..notice },
            None => notice,
        }
    }

    /// Messages of the last run that nobody confirmed.
    pub fn restore_sent(&mut self, thread: SharedString, message: String, text: SharedString, files: Vec<Attachment>, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            model.contents.entry(thread.clone()).or_default().sending.push(Sending { message, text, files, uncertain: Some(Since::default()) });
            cx.emit(Change::Details(thread));
        });
    }

    /// Sends a command about a thread and reports only what went wrong.
    pub(crate) fn command(&mut self, key: &str, what: &'static str, build: impl FnOnce(&str) -> Value, cx: &mut Context<Self>) {
        let Some(remote) = self.remote(key) else { return };
        let command = build(split(key).1);
        self.ask(async move { remote.dispatch(command).await }, move |this, outcome, cx| this.report(what, outcome, cx), cx);
    }

    fn report(&mut self, what: &'static str, outcome: Outcome, cx: &mut Context<Self>) {
        let text = match outcome {
            Outcome::Done => return,
            Outcome::NotConnected => "The environment is not connected. Try again once it is.".into(),
            Outcome::Unknown => return self.notify(Notice::error(format!("Not confirmed: {what}"), "The connection dropped before this finished. It may still have happened; check before you try again."), cx),
            Outcome::Refused(reason) => reason,
        };
        self.notify(Notice::error(format!("Could not {what}"), text), cx);
    }

    pub fn stop(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(remote) = self.remote(key) else { return };
        let (id, run) = (split(key).1.to_owned(), self.model.read(cx).details(key).and_then(|details| details.active_run.clone()));
        self.ask(async move { remote.stop(&id, run.as_deref()).await }, |this, outcome, cx| this.report("stop the turn", outcome, cx), cx);
    }

    /// Sends a queued message into the running turn, or starts a turn with it.
    pub fn send_queued(&mut self, key: &str, run: &str, cx: &mut Context<Self>) {
        let active = self.model.read(cx).details(key).and_then(|details| details.active_run.clone());
        self.command(key, "send queued message", |id| match active {
            Some(active) => on_thread("queued-message.promote-to-steer", id, json!({ "queuedRunId": run, "targetRunId": active.as_ref() })),
            None => on_thread("queued-run.start", id, json!({ "runId": run })),
        }, cx);
    }

    pub fn cancel_queued(&mut self, key: &str, run: &str, cx: &mut Context<Self>) {
        self.command(key, "remove queued message", |id| on_thread("queued-run.cancel", id, json!({ "runId": run })), cx);
    }

    pub fn rename(&mut self, key: &str, title: &str, cx: &mut Context<Self>) {
        self.command(key, "rename thread", |id| on_thread("thread.metadata.update", id, json!({ "title": title })), cx);
    }

    pub fn unarchive(&mut self, key: SharedString, cx: &mut Context<Self>) {
        let Some(remote) = self.remote(&key) else { return };
        let command = on_thread("thread.unarchive", split(&key).1, Value::Null);
        let then = |this: &mut Self, outcome: Outcome, cx: &mut Context<Self>| {
            this.report("unarchive thread", outcome, cx);
            this.load_archive(cx);
        };
        self.ask(async move { remote.dispatch(command).await }, then, cx);
    }

    /// Why sign-ins do not outlast the app, if so.
    pub fn keyring_warning(&self) -> Option<&'static str> {
        match self.keeping {
            Keeping::Checking | Keeping::Saved => None,
            Keeping::Locked => Some("The keyring is locked. New sign-ins last until rs3 closes."),
            Keeping::NotAnswering => Some("The keyring does not answer. New sign-ins last until rs3 closes."),
            Keeping::SessionOnly(_) => Some("This computer has no keyring. Sign-ins last until rs3 closes."),
        }
    }

    /// Says once on this computer that nothing keeps its sign-ins. Settings says it from then on.
    fn tell_of_no_keyring(&self, cx: &mut Context<Self>) {
        const TOLD: &str = "toldOfNoKeyring";
        let Some(store) = self.store.clone().filter(|store| matches!(self.keeping, Keeping::SessionOnly(_)) && !store.local.get::<bool>(TOLD)) else { return };
        store.local.set(TOLD, &true);
        self.runtime.spawn_blocking(move || {
            if let Err(error) = store.local.save(TOLD) {
                eprintln!("the note on the missing keyring was not saved: {error}");
            }
        });
        let text = "This computer has no keyring, so sign-ins last until rs3 closes. See Settings > Environments.";
        self.notify(Notice { title: "Sign-ins are not saved".into(), text: text.into(), is_error: false, copy: None, open: None }, cx);
    }

    /// Asks every connected environment for its archive.
    pub fn load_archive(&mut self, cx: &mut Context<Self>) {
        let remotes: Vec<_> = self.joined.iter().map(|joined| joined.remote.clone()).collect();
        let work = async move {
            let mut found: Vec<(Arc<Remote>, Vec<ThreadShell>)> = Vec::new();
            for remote in remotes {
                if let Some(threads) = remote.archive().await {
                    found.push((remote, threads));
                }
            }
            let mut archived: Vec<Thread> = Vec::new();
            for (remote, threads) in found {
                let titles = remote.shell.lock().unwrap().shell().map(|shell| rows::project_titles(&shell.projects)).unwrap_or_default();
                let label = remote.facts.lock().unwrap().label.clone().into();
                archived.extend(threads.iter().filter_map(|thread| rows::thread(&remote.id, &label, &titles, thread, now())));
            }
            archived.sort_by_key(|thread| -thread.updated_at);
            archived
        };
        let then = |this: &mut Self, archived: Vec<Thread>, cx: &mut Context<Self>| {
            this.model.update(cx, |model, cx| {
                model.archived = Some(archived);
                cx.emit(Change::Threads);
            });
        };
        self.ask(work, then, cx);
    }

    /// Marks a finished thread as not seen, on every device.
    pub fn mark_unread(&mut self, key: &str, cx: &mut Context<Self>) {
        self.command(key, "mark thread unread", |id| on_thread("thread.mark-unread", id, Value::Null), cx);
    }

    /// Tells the server that the open thread was seen, which clears its Done or Failed mark everywhere.
    fn visit(&mut self, cx: &mut Context<Self>) {
        self.next_visit = None;
        let active = self.popped.iter().find(|(_, popped)| popped.is_active).map(|(key, _)| key);
        let seen: Vec<_> = match active {
            Some(key) => vec![key.clone()],
            None if self.is_viewing => std::iter::once(&self.open).chain(self.side.tabs.keys()).filter(|key| !self.is_popped(key)).cloned().collect(),
            None => vec![],
        };
        let next = seen.into_iter().filter_map(|key| self.visit_one(key, cx)).min();
        self.next_visit = next.map(|delay| cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, Self::visit);
        }));
    }

    /// Returns when to look again.
    fn visit_one(&mut self, key: SharedString, cx: &mut Context<Self>) -> Option<std::time::Duration> {
        let remote = self.remote(&key)?;
        if remote.facts.lock().unwrap().capabilities["threadVisitedTracking"] != true {
            return None;
        }
        let id = split(&key).1.to_owned();
        let is_live = |state: &&ShellState| state.status() == rs3_core::state::ShellStatus::Live;
        let Some(shown) = Some(&*remote.shell.lock().unwrap()).filter(is_live).and_then(ShellState::shell).and_then(|shell| shell.threads.iter().find(|thread| thread.id == id)).map(|thread| rows::shown(thread, now())) else { return None };
        match self.visits.entry(key.clone()).or_default().look(shown, Instant::now()) {
            Visit::Nothing => {}
            Visit::Wait(delay) => return Some(delay),
            Visit::Send { at, is_open } => {
                let mut command = json!({ "visitedAt": iso(at) });
                if is_open {
                    command["opened"] = true.into();
                    // The server ranks it higher the next time this is typed.
                    if let Some(typed) = self.found_by.as_ref().filter(|_| self.open == key) {
                        command["searchQuery"] = rs3_core::search::picked(typed).into();
                    }
                }
                let command = on_thread("thread.visit", &id, command);
                let then = move |this: &mut Self, outcome: Outcome, cx: &mut Context<Self>| {
                    if outcome != Outcome::Done && let Some(visits) = this.visits.get_mut(&key) {
                        visits.failed(at, is_open);
                        this.visit(cx);
                    }
                };
                self.ask(async move { remote.dispatch(command).await }, then, cx);
            }
        }
        None
    }
}

/// Whether an environment's retries are capped while a window is active. SSH may need a sign-in.
fn in_use(active: bool, via: Option<&Via>) -> bool {
    active && !matches!(via, Some(Via::Ssh(_)))
}

/// How the server's list of paired devices names this one.
fn device_name() -> String {
    let host = std::env::var("COMPUTERNAME").ok().or_else(|| std::fs::read_to_string("/etc/hostname").ok()).unwrap_or_default();
    match host.trim() {
        "" => "rs3".into(),
        host => format!("rs3 on {host}"),
    }
}

/// Writes `2026-12-24T11:10:11.548Z`.
pub(crate) fn iso(at: i64) -> String {
    let (days, rest) = (at.div_euclid(86_400_000), at.rem_euclid(86_400_000));
    // Counted in years that start in March, as in `rows::millis`.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let of_era = shifted.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let day_of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let (seconds, milli) = (rest / 1000, rest % 1000);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{milli:03}Z", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

pub fn new(model: Entity<Model>, store: Option<io::Result<Store>>, cx: &mut App) -> Entity<Live> {
    let live = cx.new(|cx| Live::new(model, store, cx));
    crate::links::keep(&live, cx);
    live
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_reads_back_as_written() {
        for at in [0, 951_782_400_000, 1_709_164_800_000, 1_798_110_611_548, 1_798_761_599_999] {
            assert_eq!(rs3_core::state::worklog::millis(&iso(at)), at);
        }
    }

    #[test]
    fn ssh_keeps_the_long_retry_limit() {
        let ssh = Via::Ssh(Default::default());
        assert!(in_use(true, Some(&Via::Local)));
        assert!(!in_use(true, Some(&ssh)));
        assert!(!in_use(false, Some(&Via::Local)));
    }
}
