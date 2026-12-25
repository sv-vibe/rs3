//! The command palette: finds commands, threads, projects and settings, and adds projects.
mod flows;
pub mod items;
mod paths;
pub mod rows;
#[cfg(test)]
mod tests;
mod view;

pub use view::keycaps;

use crate::{
    app::Shell,
    keys::{self, Pressed},
    live::{Live, desk::{Configured, Provider}},
    model::{Change, Link, Model, now, split},
};
use flows::{Clone_, Folders};
use gpui_kit::{component::input::{InputEvent, InputState}, *};
use rows::{Act, Everything, Group, Item};
use rs3_core::search::{self, MESSAGE_LIMIT, Message, Subject};
use std::{collections::HashMap, rc::Rc, time::Duration};

const RECENT_THREADS: usize = 12;
/// How long typing has to rest before the servers search their messages.
const SEARCH_AFTER: Duration = Duration::from_millis(150);
/// Threads change many times a second while agents work.
const REFRESH_AFTER: Duration = Duration::from_millis(400);

/// What the palette opens with.
#[derive(Clone, PartialEq)]
pub enum Intent {
    Search,
    NewThreadIn,
    AddProject,
    NewProject,
    Themes,
}

/// What is listed instead of the commands.
#[derive(Clone)]
enum Kind {
    /// The choices of a command, by its id.
    Menu(SharedString),
    /// Which environment gets the project.
    Environments,
    Sources(SharedString),
    /// The folder of a project, or of a clone.
    Folder { environment: SharedString, clone: Option<Clone_> },
    /// The repository to clone, from a host or by its URL.
    Repository { environment: SharedString, host: Option<&'static paths::Host> },
    NewProject { environment: SharedString },
}

struct View {
    kind: Kind,
    /// What was typed when it opened.
    before: SharedString,
}

enum Row {
    Label(SharedString),
    Item(Box<Item>),
}

pub struct Palette {
    shell: WeakEntity<Shell>,
    live: Entity<Live>,
    model: Entity<Model>,
    pub input: Entity<InputState>,
    is_open: bool,
    /// Tells an answer for this palette from one that was closed since.
    session: usize,
    came_from: Option<FocusHandle>,
    views: Vec<View>,
    rows: Vec<Row>,
    list: ListState,
    /// Of the list on screen.
    height: f32,
    /// The row Enter runs.
    chosen: Option<usize>,
    /// When it opened, so rows do not trade places as time passes.
    now: f64,
    threads: Vec<Item>,
    recent: Vec<Item>,
    projects: Vec<Item>,
    settings: Rc<Vec<Item>>,
    messages: Vec<Item>,
    messages_for: String,
    lead: Option<SharedString>,
    searching: Option<Task<()>>,
    search_failed: bool,
    folders: Folders,
    providers: Option<Vec<Provider>>,
    /// Work that Enter must not start twice.
    is_working: bool,
    asking: Option<Task<()>>,
    refreshing: Option<Task<()>>,
    /// A project that was just made; its first thread opens once it is listed.
    awaited: Option<SharedString>,
}

impl Palette {
    pub fn new(shell: WeakEntity<Shell>, live: Entity<Live>, model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::Change) && this.is_open {
                let typed = input.read(cx).value();
                this.typed(&typed, window, cx);
            }
        })
        .detach();
        cx.subscribe_in(&model, window, |this, _, change, window, cx| {
            if matches!(change, Change::Threads | Change::Environments) {
                this.open_awaited(window, cx);
                this.refresh_soon(window, cx);
            }
        })
        .detach();
        Self {
            shell,
            live,
            model,
            input,
            is_open: false,
            session: 0,
            came_from: None,
            views: vec![],
            rows: vec![],
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            height: 0.,
            chosen: None,
            now: 0.,
            threads: vec![],
            recent: vec![],
            projects: vec![],
            settings: Rc::new(items::settings()),
            messages: vec![],
            messages_for: String::new(),
            lead: None,
            searching: None,
            search_failed: false,
            folders: Folders::default(),
            providers: None,
            is_working: false,
            asking: None,
            refreshing: None,
            awaited: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    pub fn open(&mut self, intent: Intent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_open {
            self.came_from = window.focused(cx);
            (self.is_open, self.session, self.now) = (true, self.session + 1, now() as f64);
            self.views.clear();
            self.messages.clear();
            self.gather(cx);
            self.input.update(cx, |input, cx| input.focus(window, cx));
            self.write("", window, cx);
        }
        match intent {
            Intent::Search => {}
            Intent::NewThreadIn => self.push(Kind::Menu("action:new-thread-in".into()), "", window, cx),
            Intent::AddProject => self.add_project(window, cx),
            Intent::NewProject => {
                if let Some(environment) = self.makers(cx).into_iter().next() {
                    self.push(Kind::NewProject { environment }, "", window, cx);
                }
            }
            Intent::Themes => self.push(Kind::Menu("theme.select".into()), "", window, cx),
        }
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_open {
            return;
        }
        self.is_open = false;
        self.views.clear();
        self.rows.clear();
        (self.threads, self.recent, self.projects, self.messages) = Default::default();
        (self.searching, self.asking, self.refreshing, self.is_working) = (None, None, None, false);
        let shell = self.shell.clone();
        match self.came_from.take() {
            Some(focus) => focus.focus(window, cx),
            None => window.defer(cx, move |window, cx| drop(shell.update(cx, |shell, cx| shell.focus_composer(window, cx)))),
        }
        cx.notify();
    }

    fn text(&self, cx: &App) -> SharedString {
        self.input.read(cx).value()
    }

    fn kind(&self) -> Option<&Kind> {
        self.views.last().map(|view| &view.kind)
    }

    /// Goes one step further in, starting with `typed`.
    fn push(&mut self, kind: Kind, typed: &str, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.text(cx);
        self.views.push(View { kind, before });
        (self.is_working, self.search_failed) = (false, false);
        self.write(typed, window, cx);
    }

    /// Goes one step back, to what was typed there.
    fn pop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.views.pop() else { return self.close(window, cx) };
        self.is_working = false;
        self.write(&view.before, window, cx);
    }

    /// Replaces what is typed, with the caret at its end.
    fn write(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = self.placeholder();
        self.input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value(text.to_owned(), window, cx);
        });
        self.typed(text, window, cx);
    }

    fn typed(&mut self, typed: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.folder_view(typed, cx).is_some() {
            let pasted = paths::pasted(&self.folders.typed, typed);
            self.folders.typed = pasted.clone();
            if pasted != typed {
                return self.write(&pasted, window, cx);
            }
            self.list_folders(window, cx);
        } else {
            self.folders = Folders { typed: typed.to_owned(), ..Default::default() };
        }
        self.search_messages(typed, window, cx);
        self.show(None, window, cx);
    }

    /// Reads the threads and projects anew, a moment after they changed.
    fn refresh_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_open || self.refreshing.is_some() {
            return;
        }
        self.refreshing = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(REFRESH_AFTER).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.refreshing = None;
                this.gather(cx);
                this.show(this.chosen_value(), window, cx);
            });
        }));
    }

    fn gather(&mut self, cx: &App) {
        let Some(shell) = self.shell.upgrade() else { return };
        let (live, model, shell) = (self.live.read(cx), self.model.read(cx), shell.read(cx));
        let sidebar = shell.sidebar.read(cx);
        self.threads = items::threads(live, model, sidebar, &shell.thread);
        let mut recent: Vec<&Item> = self.threads.iter().filter(|item| !item.is_secondary).collect();
        let used = |item: &&Item| item.thread.as_ref().map_or(0., |thread| thread.used_at());
        recent.sort_by(|left, right| used(right).total_cmp(&used(left)));
        self.recent = recent.into_iter().take(RECENT_THREADS).cloned().collect();
        self.projects = items::projects(live, model, sidebar);
    }

    fn commands(&self, window: &Window, cx: &App) -> Vec<Item> {
        keys::all(cx).iter().filter_map(|command| items::command(command, window, cx)).collect()
    }

    /// Lists what fits what is typed. Keeps the row `keep` chosen if it is still there.
    fn show(&mut self, keep: Option<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.text(cx);
        let groups = match self.flow_groups(&typed, cx) {
            Some(groups) => groups,
            None => {
                let mut root = vec![Group::new("actions", "Actions", self.commands(window, cx))];
                if !self.recent.is_empty() {
                    root.push(Group::new("recent-threads", "Recent Threads", self.recent.clone()));
                }
                let menu = match self.kind() {
                    Some(Kind::Menu(id)) => root[0].items.iter().find(|item| item.value == *id).map(|item| match &item.act {
                        Act::Menu(groups) => groups.as_ref().clone(),
                        _ => vec![],
                    }),
                    _ => None,
                };
                let shown = menu.or_else(|| self.menu_groups(cx));
                let all = Everything { root: &root, threads: &self.threads, projects: &self.projects, settings: &self.settings, messages: &self.messages, messages_for: &self.messages_for, lead: self.lead.as_deref().filter(|_| self.messages_for == typed.trim()), now: self.now };
                rows::find(shown.as_deref().unwrap_or(&root), &typed, !self.views.is_empty(), &all)
            }
        };
        self.rows.clear();
        for group in groups {
            if !group.label.is_empty() {
                self.rows.push(Row::Label(group.label));
            }
            self.rows.extend(group.items.into_iter().map(|item| Row::Item(item.into())));
        }
        let kept = keep.and_then(|value| self.rows.iter().position(|row| matches!(row, Row::Item(item) if item.value == value)));
        self.chosen = kept.or_else(|| if self.chooses_first(&typed, cx) { self.step(None, 1) } else { None });
        let top = self.list.logical_scroll_top();
        self.list.reset(self.rows.len());
        if kept.is_some() {
            self.list.scroll_to(top);
        }
        let _ = window;
        cx.notify();
    }

    fn chosen_value(&self) -> Option<SharedString> {
        match self.rows.get(self.chosen?)? {
            Row::Item(item) => Some(item.value.clone()),
            Row::Label(_) => None,
        }
    }

    fn chosen_item(&self) -> Option<Item> {
        match self.rows.get(self.chosen?)? {
            Row::Item(item) => Some(item.as_ref().clone()),
            Row::Label(_) => None,
        }
    }

    /// The next row that can be chosen after `from`, around the ends.
    fn step(&self, from: Option<usize>, by: isize) -> Option<usize> {
        let count = self.rows.len() as isize;
        let start = from.map_or(if by > 0 { -1 } else { count }, |from| from as isize);
        (1..=count).map(|step| (start + step * by).rem_euclid(count) as usize).find(|at| matches!(&self.rows[*at], Row::Item(item) if !item.is_disabled))
    }

    fn choose(&mut self, at: Option<usize>, cx: &mut Context<Self>) {
        let Some(at) = at else { return };
        self.chosen = Some(at);
        // The heading above the first row comes into view with it. Rows not drawn yet have no
        // height for the list, so it is asked for a place, not for a row.
        let heights: Vec<f32> = self.rows.iter().enumerate().map(|(at, row)| row.height(at)).collect();
        let top: f32 = if self.step(None, 1) == Some(at) { 0. } else { heights[..at].iter().sum() };
        let bottom = top + heights[at] + view::PADDING * 2.;
        let end = (heights.iter().sum::<f32>() + view::PADDING * 2. - self.height).max(0.);
        let from = view::scrolled(&self.list, &heights);
        let to = from.min(top - view::FADE).max(bottom + view::FADE - self.height).clamp(0., end);
        let (mut item_ix, mut offset) = (0, to);
        while item_ix + 1 < heights.len() && offset >= heights[item_ix] {
            offset -= heights[item_ix];
            item_ix += 1;
        }
        self.list.scroll_to(ListOffset { item_ix, offset_in_item: px(offset) });
        cx.notify();
    }

    fn run(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        if item.is_disabled {
            return;
        }
        match &item.act {
            Act::Run(run) => {
                let (run, shell) = (run.clone(), self.shell.clone());
                let typed = self.input.read(cx).value().to_string();
                let typed = Some(typed).filter(|typed| item.thread.is_some() && !typed.trim().is_empty() && !typed.starts_with('>'));
                self.close(window, cx);
                // The shell may be drawing or updating now, and most commands change it.
                window.defer(cx, move |window, cx| {
                    let _ = shell.update(cx, |shell, _| shell.typed = typed);
                    run(window, cx);
                });
            }
            Act::Step(step) => step.clone()(self, window, cx),
            Act::Menu(_) => self.push(Kind::Menu(item.value.clone()), "", window, cx),
        }
    }

    /// Takes the keys that move, choose and go back. The rest types.
    pub fn key(&mut self, pressed: &Pressed, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if pressed.types || self.input.read(cx).is_composing() {
            return false;
        }
        let command = pressed.command(true, false, &|_| true, window, cx);
        let is_repeat = pressed.is_repeat;
        if let Some(command) = command.as_deref() {
            if command == "commandPalette.toggle" {
                if !is_repeat {
                    self.close(window, cx);
                }
                return true;
            }
            let row = |row: &Row| match row {
                Row::Item(item) if item.command.as_deref() == Some(command) && !item.value.starts_with("setting:") => Some(item.as_ref().clone()),
                _ => None,
            };
            let item = self.rows.iter().find_map(row);
            if command.starts_with("thread.jump.") || command.starts_with("chat.new") && item.is_some() {
                if let Some(item) = item.filter(|_| !is_repeat) {
                    self.run(&item, window, cx);
                }
                return true;
            }
            if command == "thread.copyReference" && keys::find(command, cx).is_some_and(|command| (command.offer)(window, cx).is_some()) {
                self.close(window, cx);
                window.defer(cx, |window, cx| keys::run("thread.copyReference", window, cx));
                return true;
            }
        }
        let held = pressed.stroke.modifiers;
        let (is_plain, is_submit) = (!held.modified(), held.control);
        match pressed.stroke.key.as_str() {
            "escape" if self.views.is_empty() => self.close(window, cx),
            "escape" => self.pop(window, cx),
            "enter" => self.enter(is_submit, window, cx),
            "tab" => {
                if is_plain {
                    self.complete(window, cx);
                }
            }
            "up" if is_plain => self.choose(self.step(self.chosen, -1), cx),
            "down" if is_plain => self.choose(self.step(self.chosen, 1), cx),
            "home" if is_plain => self.choose(self.step(None, 1), cx),
            "end" if is_plain => self.choose(self.step(None, -1), cx),
            "backspace" if is_plain && !is_repeat && !self.views.is_empty() && self.text(cx).is_empty() => self.pop(window, cx),
            _ => return false,
        }
        true
    }

    fn enter(&mut self, is_submit: bool, window: &mut Window, cx: &mut Context<Self>) {
        if (is_submit || self.chosen.is_none()) && self.submit(window, cx) {
            return;
        }
        if let Some(item) = self.chosen_item() {
            self.run(&item, window, cx);
        }
    }

    /// The query messages are searched for, if this is a search at all.
    fn message_query(&self, typed: &str, cx: &App) -> Option<String> {
        let typed = typed.trim();
        let searches = self.views.is_empty() && !typed.starts_with('>') && self.folder_view(typed, cx).is_none() && search::searches_messages(typed);
        searches.then(|| typed.to_owned())
    }

    fn search_messages(&mut self, typed: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search_failed = false;
        let Some(query) = self.message_query(typed, cx) else {
            (self.searching, self.lead) = (None, None);
            self.messages.clear();
            self.messages_for.clear();
            return;
        };
        if query == self.messages_for && self.searching.is_none() {
            return;
        }
        self.searching = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SEARCH_AFTER).await;
            let Ok(answer) = this.update(cx, |this, cx| this.live.read(cx).search_messages(&query, this.model.read(cx), cx)) else { return };
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.searching = None;
                this.search_failed = answer.is_err();
                this.take_messages(query, answer.unwrap_or_default(), window, cx);
            });
        }));
    }

    fn take_messages(&mut self, query: String, found: Vec<Message>, window: &mut Window, cx: &mut Context<Self>) {
        let rows: HashMap<&str, &Item> = self.threads.iter().filter_map(|item| Some((item.value.strip_prefix("thread:")?, item))).collect();
        let subjects: HashMap<String, &Subject> = rows.iter().filter_map(|(key, item)| Some((key.to_string(), item.thread.as_deref()?))).collect();
        let ranked = search::rank_messages(found, &subjects, &query, self.now);
        self.messages = ranked
            .into_iter()
            .take(MESSAGE_LIMIT)
            .filter_map(|message| {
                let row = *rows.get(message.thread.as_str())?;
                let time = if message.written_at.is_empty() { row.time.clone() } else { Some(items::ago(crate::live::millis(&message.written_at))) };
                Some(Item { time, message: Some(Rc::new(message)), ..row.clone() })
            })
            .collect();
        self.lead = self.messages.first().filter(|item| !item.is_secondary && item.message.as_ref().is_some_and(|message| search::is_message_word(message.quality))).map(|item| item.value.clone());
        self.messages_for = query;
        // Rows already moved into keep their place.
        let keep = self.chosen.filter(|chosen| Some(*chosen) != self.step(None, 1)).and_then(|_| self.chosen_value());
        self.show(keep, window, cx);
    }

    fn connected(&self, environment: &str, cx: &App) -> bool {
        self.model.read(cx).environments.iter().any(|known| known.id == environment && known.link == Link::Connected)
    }

    fn configured(&self, environment: &str, cx: &App) -> Configured {
        self.live.read(cx).configured(environment).unwrap_or_default()
    }

    pub fn start_once_listed(&mut self, project: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.awaited = Some(project);
        self.open_awaited(window, cx);
    }

    /// Opens a project's first thread once the server lists it.
    fn open_awaited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_listed = |project: &SharedString| self.model.read(cx).projects.iter().any(|known| known.id == *project);
        if let Some(project) = self.awaited.take_if(|project| is_listed(project)) {
            let shell = self.shell.clone();
            window.defer(cx, move |window, cx| drop(shell.update(cx, |shell, cx| shell.start_in(&project, window, cx))));
        }
    }
}

/// The environment of a project, thread or new thread.
fn environment_of(key: &str) -> SharedString {
    split(key).0.to_owned().into()
}
