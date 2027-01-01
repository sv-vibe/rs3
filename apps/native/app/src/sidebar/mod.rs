//! The thread list with its search, and the environments the threads live in.
mod card;
mod dialog;
mod drag;
pub mod icon;
mod items;
mod menu;
mod row;
mod scope;
mod search;
mod status;

use crate::{
    live::{Act, Live},
    model::{Change, Environment, Link, Listed, Model, now, split},
    theme::look,
};
pub use drag::Dragged;
use drag::Dragging;
mod folders;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, VirtualListScrollHandle,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex, v_virtual_list,
    },
    prelude::FluentBuilder as _,
    *,
};
use icon::{Mark, Picture};
pub use dialog::{custom_snooze, move_project, pick_group};
pub use menu::{ELSEWHERE, Offers, offers, snooze_times, thread_menu};
use row::{FolderRow, GroupRow, Offer, Row, RowView, Shape, ThreadRow};
use rs3_core::{
    search::{Message, searches_messages},
    state::list::{self, Entry, Folders, Inbox, ListThread, Older, Options, Project, ProjectGroup, Section, Status, Undo},
    store::SidebarPreferences,
};
use rs3_wire::{generated::ThreadGroup, methods::ProjectsMutate};
use serde_json::json;
use std::{collections::{HashMap, HashSet}, rc::Rc, sync::Arc, time::Duration};

/// Settled threads shown at first, and with each "Show more".
const SETTLED: usize = 10;
const MORE_SETTLED: usize = 25;
/// Group states remembered; more would only grow the file.
const TOGGLED_GROUPS: usize = 200;
const UNDO_TIME: Duration = Duration::from_secs(5);
/// How long the server's answer may take before a change shown early is taken back.
const PENDING_LIMIT: i64 = 60_000;
const MINUTE: i64 = 60_000;

actions!(sidebar, [UndoThread]);

pub enum Event {
    PopOut(SharedString),
    Page(crate::forge::Page),
    Settings,
    Usage,
    Machines,
    /// Hide the list.
    Collapse,
    /// Show the start page.
    Home,
    /// Leave the page that stands in for the conversation.
    Back,
    AddProject,
    ProjectSettings(SharedString),
    Fork(SharedString),
    Open(SharedString),
    /// Start a thread in this project.
    New(SharedString),
    Rename(SharedString),
}

/// A change shown before the server has it.
struct Pending {
    operation: Rc<()>,
    /// The row the server had. Once it has another, that one counts.
    base: Arc<ListThread>,
    acts: Vec<Act>,
    since: i64,
}

struct Notice {
    discarded: Option<(SharedString, crate::composer::Draft)>,
    operation: Rc<()>,
    text: SharedString,
    steps: Vec<(SharedString, Vec<Act>)>,
    _timer: Task<()>,
}

/// What the message search of the typed text came to.
#[derive(Default)]
enum Messages {
    #[default]
    None,
    Searching,
    Found(Vec<Message>),
    Failed,
}

enum File {
    Loading,
    Known(Option<Picture>),
}

pub struct Sidebar {
    pub page: Option<crate::forge::Page>,
    composer: Entity<crate::composer::Composer>,
    previews: HashMap<SharedString, SharedString>,
    model: Entity<Model>,
    live: Entity<Live>,
    pub search: Entity<InputState>,
    prefs: SidebarPreferences,
    items: Rc<items::Items>,
    terminals: Entity<crate::terminal::Terminals>,
    open: SharedString,
    /// The row that stands for the open thread: a subagent or side chat shows under its parent.
    open_row: SharedString,
    /// Every thread of the environments shown, with the changes under way.
    threads: Vec<Arc<ListThread>>,
    /// Old copies among them that stay out of the list.
    left_behind: HashSet<Arc<str>>,
    /// Of the environments with threads in scope: what their servers left out.
    olders: HashMap<String, Older>,
    unloaded: usize,
    /// Environments that are not connected, and what their working threads say.
    connections: HashMap<String, Status>,
    /// Environments where this device may only read.
    forbidden: HashSet<String>,
    /// Environments where threads can be grouped.
    grouping: HashSet<String>,
    pending: HashMap<Arc<str>, Pending>,
    inbox: Inbox,
    projects: Vec<Project>,
    badges: Vec<(SharedString, Mark)>,
    groups: Vec<ProjectGroup>,
    rows: Vec<Rc<Row>>,
    /// The keys of `rows`.
    order: Vec<SharedString>,
    sizes: Rc<Vec<Size<Pixels>>>,
    views: HashMap<SharedString, Entity<RowView>>,
    cached_as_one: std::cell::Cell<bool>,
    scroll: VirtualListScrollHandle,
    selected: HashSet<Arc<str>>,
    /// Where a range of selected threads starts.
    anchor: Option<Arc<str>>,
    settled_limit: usize,
    /// Folders that list all their threads.
    whole_folders: HashSet<String>,
    names: search::Names,
    messages: Messages,
    searching: Option<Task<()>>,
    files: HashMap<String, File>,
    notice: Option<Notice>,
    picker: Option<Entity<scope::Picker>>,
    card: card::Card,
    /// The height of the list, once drawn.
    room: Pixels,
    dragging: Option<Dragging>,
    sweep: Option<Vec<Arc<str>>>,
    /// The row that has or had the keyboard focus, and its place.
    last_focused: Option<(SharedString, usize)>,
    /// Takes the keys while the focused row is out of sight, where GPUI does not draw it.
    list_focus: FocusHandle,
    alarm: Option<Task<()>>,
    is_stale: bool,
}

impl EventEmitter<Event> for Sidebar {}

pub fn init(cx: &mut App) {
    crate::keys::local("sidebar:undo", "mod+z", "Sidebar", UndoThread, cx);
}

impl Sidebar {
    pub fn new(model: Entity<Model>, live: Entity<Live>, composer: Entity<crate::composer::Composer>, terminals: Entity<crate::terminal::Terminals>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        cx.subscribe_in(&search, window, |this, _, event, window, cx| match event {
            InputEvent::Change => this.typed(cx),
            InputEvent::PressEnter { .. } => {
                if let Some(Row::Thread(row)) = this.rows.first().map(|row| &**row) {
                    this.press(&SharedString::from(row.key.clone()), Default::default(), window, cx);
                }
            }
            InputEvent::Focus | InputEvent::Blur => cx.notify(),
        })
        .detach();
        cx.subscribe(&model, |this, _, change, cx| {
            if matches!(change, Change::Threads | Change::Environments) {
                this.schedule(cx);
            }
        })
        .detach();
        cx.observe(&terminals, |this, _, cx| this.schedule(cx)).detach();
        cx.observe_global::<crate::preferences::Current>(|this, cx| {
            let prefs = &crate::preferences::get(cx).sidebar;
            this.prefs.by_project = prefs.by_project;
            this.prefs.grouping = prefs.grouping;
            this.items = items::Items::read(cx);
            this.schedule(cx);
        }).detach();
        let prefs = live.read(cx).sidebar_preferences();
        let mut this = Sidebar {
            page: None,
            composer,
            previews: HashMap::new(),
            model,
            live,
            search,
            prefs,
            items: items::Items::read(cx),
            terminals,
            open: "".into(),
            open_row: "".into(),
            threads: vec![],
            left_behind: HashSet::new(),
            olders: HashMap::new(),
            unloaded: 0,
            connections: HashMap::new(),
            forbidden: HashSet::new(),
            grouping: HashSet::new(),
            pending: HashMap::new(),
            inbox: Inbox::default(),
            projects: vec![],
            badges: vec![],
            groups: vec![],
            rows: vec![],
            order: vec![],
            sizes: Rc::default(),
            views: HashMap::new(),
            cached_as_one: Default::default(),
            scroll: VirtualListScrollHandle::new(),
            selected: HashSet::new(),
            anchor: None,
            settled_limit: SETTLED,
            whole_folders: HashSet::new(),
            names: Default::default(),
            messages: Messages::None,
            searching: None,
            files: HashMap::new(),
            notice: None,
            picker: None,
            card: Default::default(),
            room: px(0.),
            dragging: None,
            sweep: None,
            last_focused: None,
            list_focus: cx.focus_handle().tab_stop(false),
            alarm: None,
            is_stale: false,
        };
        this.rebuild(cx);
        this
    }

    pub fn restore_previews(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<_> = self.model.read(cx).drafts.iter().map(|row| row.id.clone()).chain(self.composer.read(cx).drafts.keys().cloned()).collect();
        for key in keys {
            self.preview(key, cx);
        }
        self.schedule(cx);
    }

    fn preview(&mut self, key: SharedString, cx: &App) {
        self.previews.remove(&key);
        if let Some(draft) = self.composer.read(cx).drafts.get(&key).filter(|draft| !draft.is_blank()) {
            self.previews.insert(key.clone(), draft.value().trim().chars().take(100).collect::<String>().into());
        }
        if !self.previews.contains_key(&key) && !self.composer.read(cx).attachments.read(cx).is_blank(&key) {
            self.previews.insert(key, "Attachments".into());
        }
    }

    fn discard(&mut self, key: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_kit::component::{WindowExt as _, button::ButtonVariant};
        if key == self.open { return; }
        let files = self.composer.read(cx).attachments.clone();
        if !files.read(cx).is_blank(&key) {
            let sidebar = cx.entity();
            window.open_alert_dialog(cx, move |dialog, _, _| {
                let (sidebar, key) = (sidebar.clone(), key.clone());
                dialog.title("Discard draft?").description("This removes the draft and its attachments.").ok_text("Discard").ok_variant(ButtonVariant::Danger).show_cancel(true).on_ok(move |_, _, cx| {
                    sidebar.update(cx, |sidebar, cx| {
                        if key == sidebar.open { return; }
                        sidebar.composer.update(cx, |composer, cx| {
                            composer.attachments.update(cx, |files, cx| files.drop_draft(&key, cx));
                            composer.drafts.remove(&key);
                            cx.notify();
                        });
                        sidebar.previews.remove(&key);
                        sidebar.rebuild(cx);
                    });
                    true
                })
            });
            return;
        }
        let Some(draft) = self.composer.update(cx, |composer, cx| { cx.notify(); composer.drafts.remove(&key) }) else { return };
        self.previews.remove(&key);
        self.notice = Some(Notice { discarded: Some((key, draft)), operation: Rc::new(()), steps: vec![], text: "Draft discarded".into(), _timer: Self::expire(cx) });
        self.rebuild(cx);
    }

    pub fn visible(&self) -> impl Iterator<Item = SharedString> + '_ {
        self.rows.iter().filter_map(|row| match &**row {
            Row::Thread(row) => Some(SharedString::from(row.key.clone())),
            _ => None,
        })
    }

    pub fn set_open(&mut self, thread: SharedString, cx: &mut Context<Self>) {
        self.preview(self.open.clone(), cx);
        self.open = thread;
        self.rebuild(cx);
        if let Some(at) = self.place(&self.open_row) {
            self.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.search.focus_handle(cx).focus(window, cx);
    }

    /// Rebuilds once, after everything of this moment has arrived.
    fn schedule(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.is_stale, true) {
            let this = cx.weak_entity();
            cx.defer(move |cx| drop(this.update(cx, |this, cx| this.rebuild(cx))));
        }
    }

    fn remember(&self, cx: &mut App) {
        let prefs = self.prefs.clone();
        let current = &crate::preferences::get(cx).sidebar;
        if current.by_project != prefs.by_project || current.grouping != prefs.grouping {
            crate::preferences::change(&self.live, cx, |all| all.sidebar = prefs.clone());
        } else {
            self.live.read(cx).remember(move |all| all.sidebar = prefs);
        }
    }

    fn set_prefs(&mut self, change: impl FnOnce(&mut SidebarPreferences), cx: &mut Context<Self>) {
        let scope = self.prefs.projects.clone();
        change(&mut self.prefs);
        self.remember(cx);
        self.rebuild(cx);
        if scope != self.prefs.projects {
            self.settled_limit = SETTLED;
            self.rescope_older(cx);
        }
    }

    // What the menus and the drag read.

    pub fn thread(&self, key: &str) -> Option<Arc<ListThread>> {
        self.threads.iter().find(|thread| &*thread.key == key).cloned()
    }

    fn listed(&self) -> Vec<&ListThread> {
        self.threads.iter().map(|thread| &**thread).collect()
    }

    fn group(&self, id: &str) -> Option<ThreadGroup> {
        let groups = || self.threads.iter().filter(|thread| !thread.archived).filter_map(|thread| thread.group.as_ref()).filter(|group| group.id == id);
        groups().find(|group| group.icon.is_some()).or_else(|| groups().next()).cloned()
    }

    /// The keys of the projects the list is limited to.
    fn scope(&self) -> Option<HashSet<String>> {
        let chosen: HashSet<String> = self.groups.iter().filter(|group| !group.archived && self.prefs.projects.contains(&group.key)).flat_map(|group| group.projects.iter().cloned()).collect();
        (!chosen.is_empty()).then_some(chosen)
    }

    fn project_name(&self, thread: &ListThread) -> SharedString {
        let key = format!("{}/{}", thread.environment(), thread.project);
        let project = self.projects.iter().find(|project| project.key == key);
        project.map(|project| if project.is_scratch { "No project".into() } else { SharedString::from(project.title.clone()) }).unwrap_or_default()
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).value().trim().to_owned()
    }

    /// The project a key names, with the same project's other checkouts.
    pub fn group_of(&self, project: &str) -> Option<&ProjectGroup> {
        self.groups.iter().find(|group| group.projects.iter().any(|key| key == project))
    }

    /// Whether this device may pin a project, on every machine that has it.
    pub fn may_pin(&self, group: &ProjectGroup, cx: &App) -> bool {
        let live = self.live.read(cx);
        group.projects.iter().map(|key| split(key).0).all(|environment| !self.connections.contains_key(environment) && !self.forbidden.contains(environment) && live.has_capability(environment, "projectOrganization"))
    }

    pub fn toggle_project_pin(&mut self, project: &str, cx: &mut Context<Self>) {
        let Some(group) = self.group_of(project) else { return };
        let (pinned, failure) = if group.pinned { (false, "Failed to unpin project") } else { (true, "Failed to pin project") };
        let live = self.live.clone();
        let calls: Vec<_> = group.projects.iter().map(|key| {
            let input = json!({ "type": "project.update", "commandId": crate::live::new_id(), "projectId": split(key).1, "pinned": pinned });
            live.read(cx).call::<ProjectsMutate>(key, input, cx)
        }).collect();
        cx.spawn(async move |_, cx| {
            for call in calls {
                if let Err(error) = call.await {
                    return live.update(cx, |live, cx| live.tell(crate::live::Notice::error(failure, error.text()), cx));
                }
            }
        })
        .detach();
    }

    pub fn is_by_project(&self) -> bool {
        self.prefs.by_project
    }

    pub fn toggle_by_project(&mut self, cx: &mut Context<Self>) {
        self.set_prefs(|prefs| prefs.by_project ^= true, cx);
    }

    fn place(&self, key: &str) -> Option<usize> {
        self.rows.iter().position(|row| *row.key() == *key)
    }

    // Building the rows.

    fn with_options<T>(&self, now: i64, read: impl FnOnce(&Options) -> T) -> T {
        let (projects, toggled) = (self.scope(), self.prefs.toggled_groups.iter().cloned().collect());
        read(&Options {
            now,
            inbox: self.prefs.working_section.then_some(&self.inbox),
            projects: projects.as_ref(),
            folders: self.prefs.by_project.then(|| self.folders()),
            open: (!self.open_row.is_empty()).then_some(&*self.open_row),
            left_behind: &self.left_behind,
            toggled: &toggled,
            shelves: &self.prefs.open_sections,
            settled_limit: self.settled_limit,
            frontier: Older::shared_frontier(self.olders.values()).map(|cursor| (cursor.at, cursor.id.clone())),
            unloaded: self.unloaded,
            connection: &|thread| self.connections.get(thread.environment()).copied(),
        })
    }

    fn folders(&self) -> Folders<'_> {
        Folders { folders: list::project_folders(&self.groups, &self.prefs.projects), closed: &self.prefs.closed_folders, show_all: &self.whole_folders }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.is_stale = false;
        let now = now();
        self.read_model(now, cx);
        // Work that just ended leaves Working a moment later, a snooze ends, and ages move on.
        let mut next = now + MINUTE;
        next = next.min(self.inbox.observe(self.threads.iter().filter(|thread| !thread.nested).map(|thread| &**thread), now).unwrap_or(next));
        next = self.pending.values().map(|pending| pending.since + PENDING_LIMIT).fold(next, i64::min);
        let (rows, wake) = self.build(now, cx);
        // Work of less than a minute counts its seconds.
        let counts = rows.iter().any(|row| matches!(row, Row::Thread(ThreadRow { works: Some(time), .. }) if time.ends_with('s')));
        next = next.min(wake.unwrap_or(next)).min(if counts { now + 1_000 } else { next }).max(now + 20);
        self.alarm = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis((next - now) as u64)).await;
            let _ = this.update(cx, |this, cx| this.rebuild(cx));
        }));
        self.show(rows, cx);
        self.read_older(cx);
        self.read_files(cx);
    }

    /// Takes over what the model has. Rows that kept their content are not drawn again.
    fn show(&mut self, rows: Vec<Row>, cx: &mut Context<Self>) {
        let held: HashMap<SharedString, Rc<Row>> = self.rows.drain(..).map(|row| (row.key(), row)).collect();
        let old_sizes = self.sizes.clone();
        let mut order_changed = rows.len() != held.len();
        for (at, row) in rows.into_iter().enumerate() {
            let key = row.key();
            let old = held.get(&key);
            order_changed |= old.is_none() || old_sizes.get(at).is_none_or(|size| size.height != row.height());
            let row = old.filter(|old| ***old == row).cloned().unwrap_or_else(|| Rc::new(row));
            if let Some(view) = self.views.get(&key).filter(|view| !Rc::ptr_eq(&view.read(cx).row, &row)).cloned() {
                view.update(cx, |view, cx| {
                    view.row = row.clone();
                    cx.notify();
                });
            }
            self.rows.push(row);
        }
        let order: Vec<SharedString> = self.rows.iter().map(|row| row.key()).collect();
        order_changed |= order != self.order;
        if order_changed {
            self.sizes = Rc::new(self.rows.iter().map(|row| size(px(0.), row.height())).collect());
            self.order = order;
            let keys: HashSet<&SharedString> = self.order.iter().collect();
            self.views.retain(|key, _| keys.contains(key));
            self.card.keep(|key| keys.contains(key));
            cx.notify();
        }
    }

    fn read_model(&mut self, now: i64, cx: &App) {
        let model = self.model.read(cx);
        let shown: Vec<_> = model.environments.iter().filter(|known| !self.prefs.hidden_environments.contains(known.id.as_ref())).collect();
        self.threads.clear();
        self.projects.clear();
        self.olders.clear();
        self.connections = shown.iter().filter_map(|known| Some((known.id.to_string(), match known.link {
            Link::Connected => return None,
            Link::Connecting => Status::Connecting,
            Link::Reconnecting(_) => Status::Reconnecting,
            _ => Status::Offline,
        }))).collect();
        let of = |is: fn(&Listed) -> bool| model.lists.iter().filter(|(_, listed)| is(listed)).map(|(id, _)| id.to_string()).collect();
        (self.forbidden, self.grouping) = (of(|listed| !listed.may_change), of(|listed| listed.groups));
        self.pending.retain(|_, pending| now - pending.since < PENDING_LIMIT);
        for known in &shown {
            let Some(listed) = model.lists.get(&known.id) else { continue };
            self.projects.extend(listed.projects.iter().cloned());
            for thread in &listed.threads {
                let shown = match self.pending.get(&thread.key) {
                    Some(pending) if Arc::ptr_eq(&pending.base, thread) => {
                        let mut changed = ListThread::clone(thread);
                        pending.acts.iter().for_each(|act| act.apply(&mut changed, pending.since));
                        Arc::new(changed)
                    }
                    Some(_) => {
                        self.pending.remove(&thread.key);
                        thread.clone()
                    }
                    None => thread.clone(),
                };
                self.threads.push(shown);
            }
        }
        let all = model.lists.values().flat_map(|list| list.threads.iter().map(Arc::as_ref));
        let connected = |id: &str| model.environments.iter().any(|known| known.id == id && known.link == Link::Connected);
        list::delegated_status(all, connected, &mut self.threads);
        let all = model.lists.values().flat_map(|list| &list.threads).chain(&self.threads).map(Arc::as_ref);
        self.left_behind = list::left_behind(all, |key| model.lists.get(split(key).0).is_some_and(|list| list.gone.contains(key)));
        self.open_row = self.open.clone();
        // A loop of parents would be a server's mistake; it must not hang the list.
        for _ in 0..16 {
            let above = model.listed(&self.open_row).and_then(|thread| thread.delegated_from.clone().filter(|key| self.thread(key).is_some()).or_else(|| thread.parent.clone().filter(|_| thread.nested)));
            let Some(above) = above else { break };
            self.open_row = above.into();
        }
        self.badges = self.projects.iter().map(|project| {
            let name = if project.is_scratch { "No project".into() } else { SharedString::from(project.title.clone()) };
            (name, self.mark(project))
        }).collect();
        self.groups = list::group_projects(&self.projects, self.prefs.grouping);
        let listed: Vec<&ListThread> = self.threads.iter().map(|thread| &**thread).collect();
        list::sort_projects(&mut self.groups, &self.projects, &listed, self.prefs.project_order, &self.prefs.manual_order);
        self.unloaded = 0;
        for known in &shown {
            let Some((listed, projects)) = model.lists.get(&known.id).zip(self.scope_in(&known.id)) else { continue };
            let Some(older) = &listed.older else { continue };
            let projects = projects.as_ref().map(|projects| projects.iter().map(String::as_str).collect());
            self.unloaded += older.unloaded(listed.threads.iter().map(|thread| &**thread), projects.as_ref());
            self.olders.insert(known.id.to_string(), older.clone());
        }
        self.selected.retain(|key| listed_has(&self.threads, key) && !self.left_behind.contains(key));
    }

    /// The projects of an environment the list is limited to: `Some(None)` for all, None for none.
    #[expect(clippy::option_option)]
    fn scope_in(&self, environment: &str) -> Option<Option<Vec<String>>> {
        let Some(scope) = self.scope() else { return Some(None) };
        let mut projects: Vec<String> = scope.iter().map(|key| split(key)).filter(|(of, _)| *of == environment).map(|(_, id)| id.to_owned()).collect();
        projects.sort();
        (!projects.is_empty()).then_some(Some(projects))
    }

    fn build(&mut self, now: i64, cx: &App) -> (Vec<Row>, Option<i64>) {
        if !self.query(cx).is_empty() {
            return (self.found_rows(now, cx), None);
        }
        let threads: Vec<&ListThread> = self.threads.iter().map(|thread| &**thread).collect();
        let (mut rows, wake) = self.with_options(now, |options| {
            let layout = list::layout(&threads, options);
            let mut rows: Vec<Row> = layout.entries.iter().map(|entry| self.row(entry, now, cx)).collect();
            if crate::preferences::get(cx).client.get("sidebarThreadGroupTint").is_some_and(|on| on == true) {
                let mut tint = None;
                for row in &mut rows {
                    match row {
                        Row::Group(group) => {
                            tint = match &group.mark {
                                Some(Mark::Symbol(_, color) | Mark::Letters(_, color)) => Some(*color),
                                _ => None,
                            };
                            group.tint = tint;
                        }
                        Row::Thread(row) if row.shape == Shape::Grouped => row.tint = tint,
                        _ => {}
                    }
                }
            }
            if let Some(Row::Folder(first)) = rows.first_mut() {
                first.is_first = true;
            }
            (rows, layout.next_wake)
        });
        if self.prefs.open_sections.contains(&Section::Settled) {
            if self.olders.values().any(|older| older.failed) {
                rows.push(Row::Retry);
            }
            if self.settled_limit > SETTLED {
                rows.push(Row::More { folder: None, text: "Show less".into(), fewer: true });
            }
        }
        let model = self.model.read(cx);
        if !model.projects.is_empty() && !rows.iter().any(|row| matches!(row, Row::Shelf { section: Section::Settled, .. })) {
            rows.push(Row::Shelf { section: Section::Settled, count: 0, open: false });
        }
        let shelves = rows.iter().position(|row| matches!(row, Row::Shelf { .. })).unwrap_or(rows.len());
        let scope = self.scope();
        let mut drafts = model.drafts.iter().rev().filter_map(|draft| {
            let preview = self.previews.get(&draft.id)?;
            let (environment, id) = split(&draft.id);
            let project = format!("{environment}/{}", id.strip_prefix("new:")?);
            if self.prefs.hidden_environments.contains(environment) || scope.as_ref().is_some_and(|scope| !scope.contains(&project)) {
                return None;
            }
            Some(Row::Draft { key: draft.id.clone(), project: draft.project.clone(), mark: self.mark_of(&project), preview: preview.clone(), open: draft.id == self.open })
        }).collect::<Vec<_>>();
        if shelves == 0 && drafts.is_empty() {
            rows.insert(0, self.why_empty(rows.iter().any(|row| matches!(row, Row::Shelf { count: 1.., .. })), cx));
        } else if self.dragging.is_some() && !self.prefs.by_project {
            let first = rows.iter().position(|row| !matches!(row, Row::Thread(ThreadRow { section: Section::Pinned, .. }) | Row::Group(GroupRow { section: Section::Pinned, .. })));
            rows.insert(first.unwrap_or(rows.len()), Row::Boundary(Section::Active));
            rows.insert(0, Row::Boundary(Section::Pinned));
        }
        if !drafts.is_empty() {
            if shelves > 0 { drafts.push(Row::Line); }
            rows.splice(0..0, drafts);
        }
        if let Some(first) = rows.iter().position(|row| matches!(row, Row::Shelf { .. })) {
            rows.push(Row::End);
            let held = rows.iter().fold(px(0.), |sum, row| sum + row.height());
            if held < self.room { rows.insert(first, Row::Gap(self.room - held)); }
        }
        (rows, wake)
    }

    /// What it says instead of threads.
    #[cfg(test)]
    pub fn empty_text(&self) -> Option<SharedString> {
        self.rows.iter().find_map(|row| if let Row::Empty { text, .. } = &**row { Some(text.clone()) } else { None })
    }

    fn why_empty(&self, has_set_aside: bool, cx: &App) -> Row {
        let model = self.model.read(cx);
        let several = self.prefs.projects.len() > 1;
        let shown = || model.environments.iter().filter(|known| !self.prefs.hidden_environments.contains(known.id.as_ref()));
        let has_loaded = shown().any(|known| known.has_threads);
        let is_coming = |known: &Environment| match known.link {
            Link::Connecting | Link::Connected => !known.has_threads,
            // It may be starting its server, or retry for as long as the app runs.
            Link::Reconnecting(_) => !has_loaded,
            Link::Off | Link::Offline | Link::Failed(_) | Link::Unsupported => false,
        };
        let (text, offer) = match self.scope_label() {
            _ if shown().any(is_coming) => ("Loading…".into(), None),
            _ if !has_loaded && shown().next().is_some() => ("Not connected".into(), None),
            _ if model.projects.is_empty() => ("No projects yet".into(), Some(Offer::AddProject)),
            Some(_) if several => (if has_set_aside { "No active threads in these projects".into() } else { "No threads in these projects yet".into() }, Some(Offer::AllProjects)),
            Some(scope) => (if has_set_aside { format!("No active threads in {scope}") } else { format!("No threads in {scope} yet") }, Some(Offer::AllProjects)),
            None if !self.prefs.hidden_environments.is_empty() => ("No threads in the selected environments".into(), Some(Offer::AllEnvironments)),
            None => ("No threads yet".into(), None),
        };
        Row::Empty { text: text.into(), offer }
    }

    fn row(&self, entry: &Entry, now: i64, cx: &App) -> Row {
        match entry {
            Entry::Thread { thread, section, grouped, ends_group, in_folder } => {
                let shape = match () {
                    _ if *grouped => Shape::Grouped,
                    _ if *in_folder && crate::preferences::get(cx).client.get("boringSidebarMultilineRows").is_some_and(|on| on == true) => Shape::FolderCard,
                    _ if *in_folder => Shape::InFolder,
                    _ if list::starts_collapsed(*section) => Shape::Line,
                    _ => Shape::Card,
                };
                let in_open_group = *grouped && thread.group_id().is_some() && self.thread(&self.open_row).is_some_and(|open| open.group_id() == thread.group_id());
                Row::Thread(ThreadRow { ends_group: *ends_group, in_open_group, ..self.thread_row(thread, *section, shape, now, cx) })
            }
            Entry::Group(heading) => {
                let icon = heading.group.icon.as_ref().and_then(icon::chosen);
                let pull_requests: HashSet<_> = heading.members.iter().flat_map(|thread| &thread.pull_requests).collect();
                Row::Group(GroupRow {
                    id: heading.group.id.clone().into(),
                    section: heading.section,
                    name: heading.group.name.clone().into(),
                    mark: icon,
                    tint: None,
                    members: heading.members.iter().map(|thread| thread.key.clone()).collect(),
                    partial: heading.partial,
                    collapsed: heading.collapsed,
                    active: heading.active,
                    status: heading.dot.and_then(|_| heading.members.iter().filter_map(|thread| self.status_of(thread)).min_by_key(|status| urgency(*status))),
                    wakes: heading.wakes_at.map(|until| list::wake_label(until, now).into()),
                    pull_requests: pull_requests.len(),
                })
            }
            Entry::Shelf(shelf) => Row::Shelf { section: shelf.section, count: shelf.count, open: shelf.open },
            Entry::Folder { key, closed, dot, hidden } => {
                let group = self.groups.iter().find(|group| group.key == *key);
                let project = group.map(|group| &self.projects[group.members[0]]);
                let writable = group.into_iter().flat_map(|group| &group.members).map(|at| &self.projects[*at]).find(|project| !project.archived && !self.forbidden.contains(project.environment()));
                Row::Folder(FolderRow {
                    key: key.clone().into(),
                    label: group.map(|group| group.label.clone()).unwrap_or_default().into(),
                    mark: project.map_or(Mark::Letters("PR".into(), 0), |project| self.mark(project)),
                    closed: *closed,
                    dot: *dot,
                    pinned: group.is_some_and(|group| group.pinned),
                    hidden: *hidden,
                    project: writable.map(|project| project.key.clone().into()),
                    is_first: false,
                    draggable: self.prefs.project_order == list::ProjectOrder::Manual,
                })
            }
            Entry::FolderMore { key, hidden: 0 } => Row::More { folder: Some(key.clone().into()), text: "Show less".into(), fewer: true },
            Entry::FolderMore { key, hidden } => Row::More { folder: Some(key.clone().into()), text: format!("Show {hidden} more").into(), fewer: false },
            Entry::MoreSettled { hidden } => {
                let is_loading = self.olders.values().any(|older| older.loading);
                let text = if is_loading { "Loading…".into() } else { format!("Show {} more", hidden.min(&MORE_SETTLED)) };
                Row::More { folder: None, text: text.into(), fewer: false }
            }
        }
    }

    fn mark(&self, project: &Project) -> Mark {
        let file = self.files.get(&project.key).and_then(|file| if let File::Known(file) = file { file.as_ref() } else { None });
        icon::of_project(project, file)
    }

    fn thread_row(&self, thread: &ListThread, section: Section, shape: Shape, now: i64, cx: &App) -> ThreadRow {
        let model = self.model.read(cx);
        let badge = self.projects.iter().position(|project| split(&project.key) == (thread.environment(), &thread.project)).map(|at| &self.badges[at]);
        let environment = model.environments.iter().find(|known| known.id == *thread.environment());
        let time = match section {
            Section::Snoozed => list::wake_label(thread.snoozed_until.unwrap_or(now), now),
            Section::Settled => age(thread.settled_at.unwrap_or_else(|| thread.activity_at()), now),
            _ => age(thread.activity_at(), now),
        };
        let pull_request = match &thread.pull_requests[..] {
            [] => None,
            [only] => Some(format!("#{}", only.number).into()),
            several => Some(several.len().to_string().into()),
        };
        let status = if list::starts_collapsed(section) { None } else { list::status(thread, self.connections.get(thread.environment()).copied(), now) };
        let works = thread.run.as_ref().filter(|_| status == Some(Status::Working)).and_then(|run| run.started_at.or(run.requested_at)).map(|since| duration(since, now).into());
        let open = *self.open_row == *thread.key;
        let selected = self.sweep.as_ref().map_or_else(|| self.selected.contains(&thread.key), |keys| keys.contains(&thread.key));
        let asks = match status {
            None => false,
            Some(Status::Approval) => list::is_unread(thread),
            Some(status) => !status.is_busy() && !matches!(status, Status::Connecting | Status::Reconnecting | Status::Offline),
        };
        ThreadRow {
            key: thread.key.clone(),
            shape,
            section,
            title: thread.title.clone().into(),
            items: self.items.clone(),
            branch: thread.branch.as_ref().filter(|_| self.items.branch).map(|name| name.clone().into()),
            issues: thread.issues,
            terminals: self.terminals.read(cx).running_count(&thread.key),
            project: badge.map(|badge| badge.0.clone()).unwrap_or_default(),
            mark: badge.map(|badge| badge.1.clone()),
            environment: environment.map(|known| model.name(known)).unwrap_or_default(),
            status,
            works,
            recedes: !asks && !open && !selected,
            time: time.into(),
            subagents: thread.subagents,
            pull_request,
            snippet: None,
            leads: false,
            ends_group: false,
            tint: None,
            in_open_group: false,
            unsent: !open && self.previews.contains_key(&*thread.key),
            open,
            selected,
            pinned: thread.is_pinned(),
            retitling: thread.retitling,
            can_snooze: list::can_snooze(thread, now),
            may_change: !self.forbidden.contains(thread.environment()),
        }
    }

    fn found_rows(&mut self, now: i64, cx: &App) -> Vec<Row> {
        let typed = self.query(cx);
        let several = self.model.read(cx).environments.len() > 1;
        let keys: Vec<(Arc<str>, Section)> = self.with_options(now, |options| {
            let threads = self.listed();
            let sections = list::partition(&threads, options);
            Section::ALL.iter().zip(sections).flat_map(|(section, threads)| threads.into_iter().map(|thread| (thread.key.clone(), *section))).collect()
        });
        let sections: HashMap<Arc<str>, Section> = keys.into_iter().collect();
        let threads = self.threads.clone();
        let searched: Vec<&Arc<ListThread>> = threads.iter().filter(|thread| sections.contains_key(&thread.key)).collect();
        let messages: &[Message] = if let Messages::Found(messages) = &self.messages { messages } else { &[] };
        let mut names = std::mem::take(&mut self.names);
        let label = |thread: &ListThread| self.model.read(cx).environment(&thread.key).filter(|_| several).map(|known| known.label.clone());
        let hits = names.find(&searched, &typed, messages, |thread| self.project_name(thread), label, now);
        let mut rows: Vec<Row> = hits
            .into_iter()
            .enumerate()
            .map(|(at, hit)| Row::Thread(ThreadRow { snippet: hit.snippet, leads: at == 0, ..self.thread_row(hit.thread, sections[&hit.thread.key], Shape::Found, now, cx) }))
            .collect();
        self.names = names;
        if rows.is_empty() {
            let text = match self.messages {
                Messages::Searching => "Searching thread messages…",
                Messages::Failed => "Couldn't search thread messages",
                _ => "No threads found",
            };
            rows.push(Row::Empty { text: text.into(), offer: None });
        }
        rows
    }

    /// The projects the list is limited to, for people.
    fn scope_label(&self) -> Option<SharedString> {
        let chosen: Vec<&ProjectGroup> = self.groups.iter().filter(|group| !group.archived && self.prefs.projects.contains(&group.key)).collect();
        match &chosen[..] {
            [] => None,
            [only] => Some(only.label.clone().into()),
            several => Some(format!("{} projects", several.len()).into()),
        }
    }

    // Reading what the rows need.

    /// Reads on until Settled is as long as it may be.
    fn read_older(&self, cx: &App) {
        if !self.prefs.open_sections.contains(&Section::Settled) {
            return;
        }
        let now = now();
        let threads = self.listed();
        let listed = self.with_options(now, |options| list::layout(&threads, options).listed_settled);
        if listed >= self.settled_limit {
            return;
        }
        let Some(end) = Older::shared_frontier(self.olders.values()).cloned() else { return };
        for (environment, older) in &self.olders {
            if older.frontier.as_ref() == Some(&end) && !older.loading && !older.failed {
                self.live.read(cx).load_older(environment, self.scope_in(environment).flatten(), false);
            }
        }
    }

    /// The pages read so far may be of other projects.
    fn rescope_older(&self, cx: &App) {
        for environment in self.olders.keys() {
            self.live.read(cx).load_older(environment, self.scope_in(environment).flatten(), true);
        }
    }

    fn read_files(&mut self, cx: &mut Context<Self>) {
        let is_wanted = |project: &&Project| project.icon.is_none() && !project.is_scratch && !project.archived && !self.files.contains_key(&project.key) && !self.connections.contains_key(project.environment());
        let wanted: Vec<Project> = self.projects.iter().filter(is_wanted).cloned().collect();
        for project in wanted {
            self.files.insert(project.key.clone(), File::Loading);
            let (this, key) = (cx.weak_entity(), project.key.clone());
            let then = move |found: Result<Option<Image>, ()>, cx: &mut Context<Live>| {
                let _ = this.update(cx, |this, cx| {
                    match found {
                        Ok(file) => drop(this.files.insert(key, File::Known(file.map(|file| Picture(Arc::new(file)))))),
                        // Asked again when the environment is back.
                        Err(()) if this.connections.contains_key(split(&key).0) => drop(this.files.remove(&key)),
                        Err(()) => drop(this.files.insert(key, File::Known(None))),
                    }
                    this.schedule(cx);
                });
            };
            self.live.update(cx, |live, cx| live.load_icon(&project, then, cx));
        }
    }

    fn typed(&mut self, cx: &mut Context<Self>) {
        let typed = self.query(cx);
        self.searching = None;
        self.messages = Messages::None;
        if typed.is_empty() {
            self.names.clear();
        } else if searches_messages(&typed) {
            self.messages = Messages::Searching;
            self.searching = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(200)).await;
                let _ = this.update(cx, |this, cx| this.search_messages(typed, cx));
            }));
        }
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.rebuild(cx);
        cx.notify();
    }

    fn search_messages(&mut self, typed: String, cx: &mut Context<Self>) {
        let environments = self.model.read(cx).environments.iter().filter(|known| known.link == Link::Connected && !self.prefs.hidden_environments.contains(known.id.as_ref()));
        let scopes: Vec<_> = environments.filter_map(|known| Some((known.id.clone(), self.scope_in(&known.id)?))).collect();
        let this = cx.weak_entity();
        let then = move |found: Vec<Result<Vec<Message>, String>>, cx: &mut Context<Live>| {
            let _ = this.update(cx, |this, cx| {
                let failed = found.iter().any(Result::is_err);
                let messages: Vec<Message> = found.into_iter().flatten().flatten().collect();
                this.messages = if failed && messages.is_empty() { Messages::Failed } else { Messages::Found(messages) };
                this.rebuild(cx);
            });
        };
        self.searching = Some(self.live.update(cx, |live, cx| live.search(typed, scopes, then, cx)));
    }

    // What the user does.

    fn may_change(&self, thread: &ListThread) -> bool {
        !self.connections.contains_key(thread.environment()) && !self.forbidden.contains(thread.environment())
    }

    fn has_groups(&self, thread: &ListThread) -> bool {
        self.grouping.contains(thread.environment())
    }

    /// Does things to threads and shows them at once.
    fn act(&mut self, work: Vec<(Arc<str>, Vec<Act>)>, what: &'static str, cx: &mut Context<Self>) -> Rc<()> {
        let operation = Rc::new(());
        let since = now();
        for (key, acts) in &work {
            let server = self.model.read(cx).listed(key).cloned();
            if let Some(base) = server {
                let pending = self.pending.entry(key.clone()).or_insert(Pending { base, acts: vec![], since, operation: operation.clone() });
                pending.operation = operation.clone();
                (pending.since, _) = (since, pending.acts.extend(acts.iter().cloned()));
            }
        }
        if self.notice.as_ref().is_some_and(|notice| notice.steps.iter().any(|(key, _)| work.iter().any(|(acted, _)| **acted == **key))) {
            self.notice = None;
            cx.notify();
        }
        self.selected.clear();
        let keys: Vec<Arc<str>> = work.iter().map(|(key, _)| key.clone()).collect();
        let this = cx.weak_entity();
        let sent = operation.clone();
        let then = move |failed: Vec<SharedString>, cx: &mut Context<Live>| {
            let _ = this.update(cx, |this, cx| {
                if let Some(notice) = this.notice.as_mut().filter(|notice| Rc::ptr_eq(&notice.operation, &sent)) {
                    notice.steps.retain(|(key, _)| !failed.contains(key));
                    if notice.steps.is_empty() {
                        this.notice = None;
                        cx.notify();
                    }
                }
                for key in keys {
                    if !this.pending.get(&key).is_some_and(|pending| Rc::ptr_eq(&pending.operation, &sent)) {
                        continue;
                    }
                    if failed.iter().any(|failed| **failed == *key) {
                        this.pending.remove(&key);
                    } else if let Some(pending) = this.pending.get_mut(&key) {
                        // The server's row is on its way.
                        pending.since = pending.since.min(now() - PENDING_LIMIT + 2_000);
                    }
                }
                this.schedule(cx);
            });
        };
        let work = work.into_iter().map(|(key, acts)| (SharedString::from(key), acts)).collect();
        self.live.update(cx, |live, cx| live.act(work, what, then, cx));
        self.rebuild(cx);
        operation
    }

    /// Acts on each thread in the same way.
    fn act_on(&mut self, keys: Vec<Arc<str>>, act: Act, what: &'static str, cx: &mut Context<Self>) {
        self.act(keys.into_iter().map(|key| (key, vec![act.clone()])).collect(), what, cx);
    }

    /// Acts, and offers to take it back for a few seconds.
    fn act_with_undo(&mut self, keys: Vec<Arc<str>>, act: Act, what: &'static str, undo: Undo, done: &str, cx: &mut Context<Self>) {
        let step = |key: &Arc<str>| Some((SharedString::from(key.clone()), list::plan_undo(undo, &*self.thread(key)?, now()).into_iter().map(Act::from).collect()));
        let steps: Vec<(SharedString, Vec<Act>)> = keys.iter().filter_map(step).collect();
        let text = if keys.len() == 1 { done.to_owned() } else { format!("{done} {}", keys.len()) };
        let operation = self.act(keys.into_iter().map(|key| (key, vec![act.clone()])).collect(), what, cx);
        self.notice = Some(Notice { discarded: None, operation, text: text.into(), steps, _timer: Self::expire(cx) });
        cx.notify();
    }

    fn expire(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNDO_TIME).await;
            let _ = this.update(cx, |this, cx| {
                this.notice = None;
                cx.notify();
            });
        })
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some(notice) = self.notice.take() {
            if let Some((key, draft)) = notice.discarded {
                self.composer.update(cx, |composer, cx| {
                    if key == self.open {
                        composer.input.update(cx, |input, cx| {
                            if input.draft.is_blank() { input.swap(draft, cx); }
                        });
                    } else {
                        composer.drafts.entry(key.clone()).or_insert(draft);
                    }
                    cx.notify();
                });
                self.preview(key, cx);
                self.rebuild(cx);
                cx.notify();
                return;
            }
            let work = notice.steps.into_iter().map(|(key, acts)| (key.into(), acts)).collect();
            self.act(work, "undo", cx);
            cx.notify();
        }
    }

    pub fn settle(&mut self, keys: Vec<Arc<str>>, _: &mut Window, cx: &mut Context<Self>) {
        self.leave(&keys, cx);
        self.act_with_undo(keys, Act::Settle, "settle thread", Undo::Settle, "Settled", cx);
    }

    pub fn unsettle(&mut self, keys: Vec<Arc<str>>, cx: &mut Context<Self>) {
        self.act_on(keys, Act::Unsettle(None), "un-settle thread", cx);
    }

    pub fn snooze(&mut self, keys: Vec<Arc<str>>, until: i64, cx: &mut Context<Self>) {
        self.leave(&keys, cx);
        self.act_with_undo(keys, Act::Snooze(until), "snooze thread", Undo::Snooze, "Snoozed", cx);
    }

    pub fn wake(&mut self, keys: Vec<Arc<str>>, cx: &mut Context<Self>) {
        self.act_on(keys, Act::Wake, "wake thread", cx);
    }

    pub fn unpin(&mut self, keys: Vec<Arc<str>>, cx: &mut Context<Self>) {
        self.act_with_undo(keys, Act::Unpin, "unpin thread", Undo::Unpin, "Unpinned", cx);
    }

    /// Pins above all others, in this order.
    pub fn pin(&mut self, keys: Vec<Arc<str>>, cx: &mut Context<Self>) {
        let mut top = list::top_of_pins(self.listed());
        let mut work = Vec::new();
        for key in keys.into_iter().rev() {
            work.push((key, vec![Act::Pin(top.clone())]));
            top = top.and_then(|top| list::key_between(None, Some(&top)));
        }
        self.act(work, "pin thread", cx);
    }

    /// Goes on to the next thread when the open one is put away.
    fn leave(&self, keys: &[Arc<str>], cx: &mut Context<Self>) {
        if !keys.iter().any(|key| **key == *self.open_row) {
            return;
        }
        let at = self.place(&self.open_row).unwrap_or(0);
        let after = self.rows[at.min(self.rows.len())..].iter().chain(&self.rows[..at.min(self.rows.len())]);
        let next = after.filter_map(|row| if let Row::Thread(row) = &**row { Some(row) } else { None }).find(|row| !list::starts_collapsed(row.section) && !keys.contains(&row.key));
        cx.emit(Event::Open(next.map(|row| row.key.clone().into()).unwrap_or_default()));
    }

    fn toggle_group(&mut self, section: Section, id: &str, cx: &mut Context<Self>) {
        let key = list::toggle_key(section, id);
        self.set_prefs(|prefs| {
            if let Some(at) = prefs.toggled_groups.iter().position(|held| *held == key) {
                prefs.toggled_groups.remove(at);
            } else {
                prefs.toggled_groups.push(key);
                let surplus = prefs.toggled_groups.len().saturating_sub(TOGGLED_GROUPS);
                prefs.toggled_groups.drain(..surplus);
            }
        }, cx);
    }

    /// A row was clicked, or Enter pressed on it.
    fn press(&mut self, key: &SharedString, modifiers: Modifiers, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.place(key).map(|at| self.rows[at].clone()) else { return };
        if let Some(view) = self.views.get(key) {
            window.focus(&view.read(cx).focus.clone(), cx);
        }
        match &*row {
            Row::Draft { key, .. } => cx.emit(Event::Open(key.clone())),
            Row::Thread(row) if modifiers.shift => self.select_to(&row.key, cx),
            Row::Thread(row) if Modifiers::secondary(&modifiers, cx) => self.toggle_selected(&row.key, cx),
            Row::Thread(row) => {
                self.anchor = Some(row.key.clone());
                if !self.selected.is_empty() {
                    self.selected.clear();
                    self.rebuild(cx);
                }
                cx.emit(Event::Open(row.key.clone().into()));
            }
            Row::Group(row) => self.toggle_group(row.section, &row.id, cx),
            Row::Shelf { section, count, .. } if *count > 0 => self.toggle_section(*section, cx),
            Row::Folder(row) => self.set_prefs(|prefs| {
                if !prefs.closed_folders.remove(row.key.as_ref()) {
                    prefs.closed_folders.insert(row.key.to_string());
                }
            }, cx),
            Row::More { folder: Some(folder), fewer, .. } => {
                if *fewer { self.whole_folders.remove(folder.as_ref()); } else { self.whole_folders.insert(folder.to_string()); }
                self.rebuild(cx);
            }
            Row::More { fewer, .. } => {
                self.settled_limit = if *fewer { SETTLED } else { self.settled_limit + MORE_SETTLED };
                self.rebuild(cx);
            }
            Row::Empty { offer: Some(offer), .. } => match offer {
                Offer::AddProject => cx.emit(Event::AddProject),
                Offer::AllProjects => self.set_prefs(|prefs| prefs.projects.clear(), cx),
                Offer::AllEnvironments => self.set_prefs(|prefs| prefs.hidden_environments.clear(), cx),
            },
            Row::Retry => {
                for (environment, _) in self.olders.iter().filter(|(_, older)| older.failed) {
                    self.live.read(cx).load_older(environment, self.scope_in(environment).flatten(), false);
                }
            }
            _ => {}
        }
    }

    fn toggle_section(&mut self, section: Section, cx: &mut Context<Self>) {
        self.settled_limit = SETTLED;
        self.set_prefs(|prefs| {
            if !prefs.open_sections.remove(&section) {
                prefs.open_sections.insert(section);
            }
        }, cx);
        if section == Section::Settled && self.prefs.open_sections.contains(&section) {
            self.rescope_older(cx);
        }
    }

    fn toggle_selected(&mut self, key: &Arc<str>, cx: &mut Context<Self>) {
        if self.selected.is_empty() && *self.open_row != **key && self.place(&self.open_row).is_some() && self.thread(&self.open_row).is_some() {
            self.selected.insert(self.open_row.clone().into());
        }
        if !self.selected.remove(key) {
            self.selected.insert(key.clone());
        }
        self.anchor = Some(key.clone());
        self.rebuild(cx);
    }

    fn select_to(&mut self, key: &Arc<str>, cx: &mut Context<Self>) {
        let anchor = self.anchor.clone().unwrap_or_else(|| self.open_row.clone().into());
        let end = self.place(key).unwrap_or(0);
        let start = self.place(&anchor).unwrap_or(end);
        self.anchor = Some(anchor);
        let within = &self.rows[start.min(end)..=start.max(end)];
        self.selected = within.iter().filter_map(|row| if let Row::Thread(row) = &**row { Some(row.key.clone()) } else { None }).collect();
        self.rebuild(cx);
    }

    /// The threads a menu on this one acts on.
    fn targets(&self, key: &Arc<str>) -> Vec<Arc<str>> {
        if !self.selected.contains(key) {
            return vec![key.clone()];
        }
        self.rows.iter().filter_map(|row| if let Row::Thread(row) = &**row { Some(row.key.clone()) } else { None }).filter(|key| self.selected.contains(key)).collect()
    }

    fn focused_row(&self, window: &Window, cx: &App) -> Option<usize> {
        let key = self.views.iter().find(|(_, view)| view.read(cx).focus.is_focused(window))?.0;
        self.place(key)
    }

    /// The row the keys are for, also while it is out of sight.
    fn focused(&self, window: &Window, cx: &App) -> Option<usize> {
        let last = self.last_focused.as_ref().filter(|_| self.list_focus.is_focused(window));
        self.focused_row(window, cx).or_else(|| self.place(&last?.0))
    }

    fn focus_row(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        let view = self.view(at, cx);
        window.focus(&view.read(cx).focus.clone(), cx);
        cx.notify();
    }

    fn is_in_sight(&self, at: usize) -> bool {
        let list = self.scroll.base_handle();
        let top: Pixels = self.rows[..at].iter().map(|row| row.height()).sum::<Pixels>() + list.offset().y;
        top + self.rows[at].height() > px(0.) && top < list.bounds().size.height
    }

    /// Moves the focus on when its row was put away, so that the keys keep working.
    fn keep_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.focused_row(window, cx);
        if let Some(at) = at.filter(|at| self.is_in_sight(*at)) {
            self.last_focused = Some((self.rows[at].key(), at));
        } else if at.is_some() || self.last_focused.as_ref().is_some_and(|(key, _)| !self.views.contains_key(key)) {
            // In this frame the list may still scroll to it, and a menu may still have the focus.
            cx.on_next_frame(window, Self::refocus);
        }
    }

    fn refocus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.focused_row(window, cx);
        if at.is_some_and(|at| self.is_in_sight(at)) {
            return;
        }
        let Some((_, was_at)) = self.last_focused.clone().filter(|_| at.is_some() || window.focused(cx).is_none()) else {
            self.last_focused = None;
            return;
        };
        if at == Some(was_at) {
            // Only scrolled away.
            return window.focus(&self.list_focus.clone(), cx);
        }
        let near = (was_at..self.rows.len()).chain((0..was_at.min(self.rows.len())).rev()).find(|at| self.rows[*at].takes_focus());
        if let Some(near) = near {
            self.focus_row(near, window, cx);
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let is_typing = self.search.focus_handle(cx).is_focused(window);
        if key == "escape" {
            if self.sweep.is_some() {
                cx.stop_active_drag(window);
                self.finish_sweep(None, window, cx);
            } else if self.dragging.is_some() {
                cx.stop_active_drag(window);
                self.end_drag(cx);
            } else if !self.selected.is_empty() {
                self.selected.clear();
                self.rebuild(cx);
            } else if !self.query(cx).is_empty() {
                self.search.update(cx, |search, cx| search.set_value("", window, cx));
                self.typed(cx);
            } else {
                return;
            }
            return cx.stop_propagation();
        }
        let from = self.focused(window, cx);
        let stops: Vec<usize> = (0..self.rows.len()).filter(|at| self.rows[*at].takes_focus()).collect();
        let to = match (key, from) {
            ("down", None) if is_typing => stops.first().copied(),
            (_, None) => return,
            ("down", Some(from)) => stops.iter().copied().find(|at| *at > from),
            ("up", Some(from)) => match stops.iter().copied().rfind(|at| *at < from) {
                None => {
                    self.focus(window, cx);
                    return cx.stop_propagation();
                }
                at => at,
            },
            ("home", _) => stops.first().copied(),
            ("end", _) => stops.last().copied(),
            ("enter", Some(from)) => {
                let key = self.rows[from].key();
                self.press(&key, Modifiers::default(), window, cx);
                return cx.stop_propagation();
            }
            ("space", Some(from)) => {
                match &*self.rows[from].clone() {
                    Row::Thread(row) => self.toggle_selected(&row.key, cx),
                    row => self.press(&row.key(), Modifiers::default(), window, cx),
                }
                return cx.stop_propagation();
            }
            ("left" | "right", Some(from)) => {
                let is_open = match &*self.rows[from] {
                    Row::Group(row) => !row.collapsed,
                    Row::Shelf { open, .. } => *open,
                    Row::Folder(row) => !row.closed,
                    _ => return,
                };
                if is_open == (key == "left") {
                    let key = self.rows[from].key();
                    self.press(&key, Modifiers::default(), window, cx);
                }
                return cx.stop_propagation();
            }
            _ => return,
        };
        if let Some(to) = to {
            if let (true, Some(Row::Thread(row)), Some(from)) = (modifiers.shift, self.rows.get(to).map(|row| &**row), from) {
                let key = row.key.clone();
                if let (true, Row::Thread(row)) = (self.selected.is_empty(), &*self.rows[from]) {
                    self.anchor = Some(row.key.clone());
                }
                self.select_to(&key, cx);
            }
            self.focus_row(to, window, cx);
        }
        cx.stop_propagation();
    }

    // Drawing.

    fn view(&mut self, at: usize, cx: &mut Context<Self>) -> Entity<RowView> {
        let row = self.rows[at].clone();
        let sidebar = cx.weak_entity();
        self.views.entry(row.key()).or_insert_with(|| cx.new(|cx| RowView::new(row, sidebar, cx))).clone()
    }

    /// What marks the project of a thread, for the window's header.
    pub fn project_mark(&self, thread: &str, cx: &App) -> Option<AnyElement> {
        Some(icon::render(&self.mark_of(&self.live.read(cx).project_of(thread)?)?, px(14.), cx))
    }

    pub fn mark_of(&self, project: &str) -> Option<Mark> {
        self.projects.iter().find(|known| known.key == project).map(|project| self.mark(project))
    }

    /// What a thread has to say for itself now.
    pub fn status_of(&self, thread: &ListThread) -> Option<Status> {
        list::status(thread, self.connections.get(thread.environment()).copied(), now())
    }

    fn render_brand(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .flex_none()
            .h(px(crate::theme::TOPBAR_HEIGHT))
            .relative()
            .children(crate::titlebar::handle(window))
            .pl(px(10.))
            .pr_3()
            .gap_1()
            .child(crate::titlebar::control(toggle_button(IconName::PanelLeftClose, cx).on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Collapse)))))
            .child(
                div()
                    .id("home")
                    .occlude()
                    .role(Role::Button)
                    .aria_label("rs3 home")
                    .tab_index(0)
                    .ml(px(4.))
                    .px(px(4.))
                    .py(px(7.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .focus_visible(|home| home.bg(cx.theme().accent))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Home)))
                    .child(img(crate::theme::wordmark(cx)).h(px(14.)).w(px(14. * 176. / 78.))),
            )
    }

    fn render_top(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, colors) = (look(cx).sidebar_muted, cx.theme().colors);
        let is_focused = self.search.focus_handle(cx).is_focused(window);
        let input = Input::new(&self.search).small().appearance(false).cleanable(true).px_0().text_sm().font_weight(FontWeight::MEDIUM).aria_label("Search threads");
        let search = h_flex()
            .flex_1()
            .min_w_0()
            .h(px(32.))
            .pl(px(7.))
            .pr(px(6.))
            .gap(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_color(if is_focused { colors.ring } else { transparent_black() })
            .when(is_focused, |search| search.bg(colors.list_hover))
            .hover(|search| search.bg(colors.list_hover))
            .child(Icon::new(IconName::Search).size_4().flex_none().text_color(muted))
            .child(div().flex_1().min_w_0().child(input));
        let hint = [crate::keys::hint("New thread", "chat.new", cx).to_string(), format!("In the current project: Shift+click{}", crate::keys::label("chat.newLocal", cx).map(|keys| format!(" ({keys})")).unwrap_or_default())].join("\n");
        let new = crate::panel::control("new-thread", false, cx).icon(Icon::new(IconName::SquarePen).size_4().text_color(muted)).accessibility_label("New thread").tooltip(hint);
        h_flex()
            .flex_none()
            .h(px(48.))
            .px_2()
            .child(search)
            .child(div().w(px(4.)))
            .child(self.render_scope(cx))
            .child(new.on_click(|event, window, cx| crate::keys::run(if event.modifiers().shift { "chat.newLocal" } else { "chat.new" }, window, cx)))
    }

    /// The ways to the other pages, or back from one.
    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = look(cx).sidebar_muted;
        let line = h_flex().id("pages").role(Role::Navigation).aria_label("Pages").flex_none().h(px(44.)).px_2().pt(px(4.)).pb(px(8.)).gap(px(4.));
        if self.page.is_some() {
            let back = Button::new("back").ghost().w_full().h(px(32.)).px_2().rounded(px(8.)).accessibility_label("Back").child(h_flex().w_full().gap_2().text_sm().text_color(muted).child(Icon::new(IconName::ArrowLeft).size_4()).child("Back"));
            return line.child(back.on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Back))));
        }
        let button = |id: &'static str, icon: IconName, label: &'static str, command: &'static str| crate::panel::control(id, false, cx).size(px(32.)).icon(Icon::new(icon).size_4().text_color(muted)).accessibility_label(label).tooltip(crate::keys::hint(label, command, cx));
        line.child(button("open-settings", IconName::Settings, "Settings", "action:settings").on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Settings))))
            .children(crate::forge::Page::LISTS.map(|(page, label, icon, command)| button(label, icon, label, command).on_click(cx.listener(move |_, _, _, cx| cx.emit(Event::Page(page.clone()))))))
            .child(button("open-usage", IconName::ChartNoAxesColumn, "Usage", "usage.open").on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Usage))))
            .when(!crate::machines::able(self.live.read(cx), self.model.read(cx)).is_empty(), |line| line.child(button("open-machines", IconName::Cpu, "Machines", "machines.open").on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Machines)))))
            .children(self.render_notice(cx))
    }

    fn render_notice(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let notice = self.notice.as_ref()?;
        let undo = Button::new("undo").text().h(px(24.)).p_0().flex_none().accessibility_label("Undo").on_click(cx.listener(|this, _, _, cx| this.undo(cx)));
        let undo = undo.child(div().text_size(px(11.)).font_weight(FontWeight::MEDIUM).text_color(cx.theme().sidebar_foreground).child(crate::keys::hint("Undo", "thread.undo", cx)));
        // Where there is no room beside the icons, what happened wraps out of sight behind the empty first child.
        let done = div().flex_1().h(px(24.)).line_height(px(24.)).overflow_hidden().flex().flex_wrap().content_start().justify_end().child(div().flex_none().w(px(1.)).h_full()).child(div().flex_none().h_full().child(format!("{},", notice.text)));
        Some(h_flex().id("undo-notice").role(Role::Status).aria_label(notice.text.clone()).flex_1().min_w_0().justify_end().gap(px(4.)).text_size(px(11.)).text_color(look(cx).sidebar_muted).child(done).child(undo))
    }

    pub fn element(view: &Entity<Self>, cached: bool, cx: &App) -> AnyElement {
        let cached = cached && !view.read(cx).is_pointed_at();
        view.read(cx).cached_as_one.set(cached);
        if cached {
            view.clone().cached(StyleRefinement::default().size_full()).into_any_element()
        } else {
            view.clone().into_any_element()
        }
    }

    fn render_list(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let list = v_virtual_list(cx.entity(), "threads", self.sizes.clone(), |this, range, window, cx| {
            // GPUI rebases the outer cache's frame ranges but not the inner rows'.
            // Replaying both can reuse stale text and hitbox ranges after scrolling.
            let cached = !this.cached_as_one.get() && !window.is_a11y_active();
            let shown = range.start..range.end.min(this.rows.len());
            shown
                .map(|at| {
                    let (view, height) = (this.view(at, cx), this.rows[at].height());
                    let full = StyleRefinement::default().w_full().h(height);
                    let row = if cached { view.cached(full).into_any_element() } else { view.into_any_element() };
                    div().w_full().h(height).child(row)
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.scroll);
        let mark = self.dragging.as_ref().and_then(|dragging| dragging.target.clone()).map(|(drops, line)| {
            let colors = cx.theme().colors;
            let top = line + self.scroll.base_handle().offset().y;
            let verb = drops.verb.map(|verb| div().absolute().right_2().top(px(-9.)).px(px(6.)).rounded(px(6.)).bg(colors.primary).text_color(colors.primary_foreground).text_xs().child(verb));
            div().absolute().left_2().right_2().top(top - px(1.)).h(px(2.)).rounded_full().bg(colors.primary).children(verb)
        });
        let (above, room) = (-self.scroll.base_handle().offset().y, self.scroll.base_handle().bounds().size.height);
        let whole = self.sizes.iter().fold(px(0.), |sum, size| sum + size.height);
        let (shade, clear) = (cx.theme().sidebar, cx.theme().sidebar.opacity(0.));
        let fade = |angle: f32| div().absolute().left_0().right_0().h(px(12.)).bg(linear_gradient(angle, linear_color_stop(shade, 0.), linear_color_stop(clear, 1.)));
        let this = cx.weak_entity();
        let measure = canvas(move |bounds, _, cx| {
            let _ = this.update(cx, |this, cx| {
                if this.room != bounds.size.height {
                    this.room = bounds.size.height;
                    this.schedule(cx);
                }
            });
        }, |_, _, _, _| {}).absolute().size_full();
        div()
            .id("thread-list")
            .role(Role::List)
            .aria_label("Threads")
            .relative()
            .flex_1()
            .min_h_0()
            .on_drag_move::<drag::Sweep>(cx.listener(|this, event: &DragMoveEvent<drag::Sweep>, _, cx| {
                this.sweep_to(&event.drag(cx).clone(), event.event.position, cx);
            }))
            .on_drop::<drag::Sweep>(cx.listener(|this, drag, window, cx| this.finish_sweep(Some(drag), window, cx)))
            .on_drag_move::<Dragged>(cx.listener(|this, event: &DragMoveEvent<Dragged>, _, cx| this.move_drag(event.event.position, cx)))
            .on_drop::<Dragged>(cx.listener(|this, _, _, cx| this.drop_dragged(cx)))
            .child(measure)
            .child(list)
            .when(above > px(1.), |list| list.child(fade(180.).top_0()))
            .when(above + room < whole - px(1.), |list| list.child(fade(0.).bottom_0()))
            .children(mark)
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.keep_focus(window, cx);
        // Let go of outside the list, or given up.
        if self.sweep.is_some() && !cx.has_active_drag() {
            let this = cx.weak_entity();
            window.defer(cx, move |window, cx| drop(this.update(cx, |this, cx| this.finish_sweep(None, window, cx))));
        }
        if self.dragging.is_some() && !cx.has_active_drag() {
            let this = cx.weak_entity();
            cx.defer(move |cx| drop(this.update(cx, |this, cx| this.end_drag(cx))));
        }
        v_flex()
            .id("sidebar")
            .key_context("Sidebar")
            .track_focus(&self.list_focus)
            .test_support()
            .role(Role::Navigation)
            .aria_label("Threads")
            .size_full()
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(|this, _: &UndoThread, _, cx| if this.notice.is_some() { this.undo(cx) } else { cx.propagate() }))
            .child(self.render_brand(window, cx))
            .child(self.render_top(window, cx))
            .child(self.render_list(cx))
            .child(self.render_footer(cx))
            .children(self.render_card(cx))
    }
}

/// Hides the list, and stands in the window's header while it is hidden.
pub fn collapse_button(cx: &App) -> Button {
    toggle_button(IconName::PanelLeft, cx)
}

fn toggle_button(icon: IconName, cx: &App) -> Button {
    crate::panel::control("toggle-sidebar", false, cx).icon(Icon::new(icon).size_4().text_color(look(cx).sidebar_muted)).accessibility_label("Toggle thread list").tooltip(crate::keys::hint("Toggle thread list", "sidebar.toggle", cx))
}

fn listed_has(threads: &[Arc<ListThread>], key: &str) -> bool {
    threads.iter().any(|thread| *thread.key == *key)
}

/// Least for the state that a group's heading shows first.
fn urgency(status: Status) -> u8 {
    match status {
        Status::Input | Status::NeedsYou => 0,
        Status::Approval => 1,
        Status::Limited => 2,
        Status::Failed => 3,
        Status::SettingUp | Status::Working | Status::Goal => 4,
        Status::Waiting => 5,
        _ => 6,
    }
}

fn duration(since: i64, now: i64) -> String {
    let seconds = (now - since).max(0) / 1_000;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        _ => format!("{}h {}m", seconds / 3600, seconds / 60 % 60),
    }
}

/// A short relative time, such as `42m`.
fn age(at: i64, now: i64) -> String {
    let minutes = (now - at).max(0) / MINUTE;
    match minutes {
        0 => "now".into(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", minutes / 60),
        1440..10_080 => format!("{}d", minutes / 1440),
        _ => format!("{}w", minutes / 10_080),
    }
}

#[cfg(feature = "bench")]
impl Sidebar {
    /// The rows with their middle in the window, for scripts.
    pub fn describe(&self) -> serde_json::Value {
        let list = self.scroll.base_handle();
        let mut top = list.bounds().top() + list.offset().y;
        let rows = self.rows.iter().map(|row| {
            let at = top + row.height() / 2.;
            top += row.height();
            serde_json::json!([row.key().as_ref(), f32::from(at), format!("{row:?}")])
        });
        let rows: Vec<_> = rows.collect();
        serde_json::json!({ "rows": rows, "threads": self.threads.len(), "drawn": row::DRAWN.load(std::sync::atomic::Ordering::Relaxed), "selected": self.selected.len(), "notice": self.notice.as_ref().map(|notice| notice.text.to_string()), "unloaded": self.unloaded })
    }

    pub fn time_rebuild(&mut self, cx: &mut Context<Self>) -> f64 {
        let start = std::time::Instant::now();
        self.rebuild(cx);
        start.elapsed().as_secs_f64() * 1000.
    }
}
