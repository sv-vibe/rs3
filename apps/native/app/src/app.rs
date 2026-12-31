//! The window: thread list, header, conversation and message box, laid out as in the web app.
use crate::{
    attachments::{Attachments, drop_area},
    composer::{Composer, Request},
    desktop,
    keys,
    files::{self, Files},
    panel::{self, Panel},
    live::{self, Live, Notice, Offer},
    model::{Change, Link, Model, Sync, split},
    notify::{self, Notifier},
    pairing::Pairing,
    palette::{self, Palette},
    preferences, forge::{self, Forge}, machines::{self, Machines},
    settings::{self, Page, Settings},
    requests::{self, Answer, Pane, Pickers},
    sidebar::{self, Sidebar, thread_menu},
    terminal::{self, Terminals},
    theme,
    timeline::{self, Timeline},
    window::Keeper,
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, FocusTrapElement as _, Icon, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
        notification::Notification,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::{
    net::Wake,
    store::{Store, Theme},
};
use std::{cell::Cell, io};

use crate::workspace::{self, Surfaces};
actions!(app, [ToggleDetails]);

const NARROW: Pixels = px(768.);
const LEAST_SIDEBAR: f32 = 208.;
/// What the conversation keeps while the thread list grows.
const LEAST_MAIN: f32 = 640.;
/// Kept in `local.json`.
const SIDEBAR_WIDTH: &str = "sidebarWidth";
const DETAILS_OPEN: &str = "threadDetailsOpen";

pub fn init(cx: &mut App) {
    theme::init(cx);
    keys::init(cx);
    forge::init(cx);
    machines::init(cx);
    settings::init(cx);
    timeline::init(cx);
    crate::composer::init(cx);
    sidebar::init(cx);
    crate::diffs::init(cx);
    panel::init(cx);
    files::init(cx);
    terminal::init(cx);
}

#[derive(Clone, Copy, PartialEq)]
struct ComposerLayout {
    rem: Pixels,
    width: Pixels,
    sidebar: bool,
    side: Pixels,
}

/// The edge of the thread list while it is dragged.
struct DragSidebar;

pub struct Shell {
    pub scripts: std::sync::Arc<Vec<keys::rules::Rule>>,
    pub work: Surfaces,
    pub changes: crate::diffs::Side,
    empty_composer_height: std::rc::Rc<Cell<Option<(ComposerLayout, Pixels)>>>,
    pub model: Entity<Model>,
    pub live: Entity<Live>,
    pub sidebar: Entity<Sidebar>,
    pub timeline: Entity<Timeline>,
    pub composer: Entity<Composer>,
    adding: Entity<desktop::AddEnvironment>,
    pub menu_bar: Entity<desktop::MenuBar>,
    /// This window shows one thread and nothing else.
    pub(crate) is_popped: bool,
    pub pane: Entity<Pane>,
    pub pickers: Entity<Pickers>,
    /// What the pickers show choices for.
    offer: Option<Offer>,
    pub panel: Entity<Panel>,
    pub files: Entity<Files>,
    pub terminals: Entity<terminal::View>,
    notifier: Option<Entity<Notifier>>,
    pub keeper: Keeper,
    /// Shown in place of the conversation.
    pub forge: Option<Entity<Forge>>,
    pub modal: Option<(Modal, Subscription)>,
    pub palette: Entity<Palette>,
    pub thread: SharedString,
    /// What the user chose; until then the width decides.
    sidebar_shown: Option<bool>,
    sidebar_width: f32,
    /// The details stay beside the conversation where they have room, and open over it elsewhere.
    details_open: bool,
    details_over: bool,
    /// The first thread list has arrived, and with it the page to start on.
    is_home: bool,
    last_pointer: Option<Point<Pixels>>,
    /// The next thread to start does not take the window.
    pub starts_behind: bool,
    /// An answer about moving the open thread is on its way.
    pub(crate) moving: Option<Task<()>>,
    is_shut: bool,
    /// What was typed to find the thread that opens next.
    pub typed: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(model: Model, store: Option<io::Result<Store>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = cx.new(|_| model);
        let live = live::new(model.clone(), store, cx);
        let shell = Self::over(live.clone(), false, window, cx);
        live.update(cx, |live, _| live.set_main_active(window.is_window_active()));
        shell
    }

    /// A window for one thread, which `live` follows already.
    pub fn for_thread(live: Entity<Live>, thread: SharedString, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shell = Self::over(live, true, window, cx);
        // Notifications and pickers need the component root, installed after this returns.
        cx.on_next_frame(window, move |this, window, cx| this.open(thread, window, cx));
        shell
    }

    fn over(live: Entity<Live>, is_popped: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = live.read(cx).model.clone();
        let attachments = cx.new(|cx| Attachments::new(model.clone(), live.clone(), cx));
        let timeline = cx.new(|cx| Timeline::new(model.clone(), live.clone(), attachments.clone(), window, cx));
        let pickers = cx.new(|cx| Pickers::new(window, cx));
        let composer = cx.new(|cx| Composer::new(model.clone(), pickers.clone(), attachments, window, cx));
        let store = cx.new(|cx| Terminals::new(live.clone(), cx));
        let sidebar = cx.new(|cx| Sidebar::new(model.clone(), live.clone(), composer.clone(), store.clone(), window, cx));
        let host = Host { shell: cx.weak_entity(), live: live.clone() };
        let pane = cx.new(|_| Pane::new(host));
        let pairing = cx.new(|cx| Pairing::new(live.clone(), window, cx));
        let adding = cx.new(|cx| desktop::AddEnvironment::new(live.clone(), pairing, window, cx));
        let menu_bar = cx.new(desktop::MenuBar::new);
        let sounds = live.read(cx).directory();
        let notifier = (!is_popped).then(|| cx.new(|cx| Notifier::new(model.clone(), &live, sounds, window, cx)));
        let (keeper, kept) = if is_popped {
            (Keeper::default(), vec![])
        } else {
            let (keeper, kept) = Keeper::new(&live, window, cx);
            Keeper::restore(keeper.drafts(), &composer, &live, cx);
            sidebar.update(cx, |sidebar, cx| sidebar.restore_previews(cx));
            cx.subscribe_in(&live.read(cx).documents.clone(), window, |this, _, event, window, cx| {
                if let files::Event::Unsaved(path) = event {
                    files::say_unsaved(&this.files, path, window, cx);
                }
            }).detach();
            keys::commands::init(cx);
            requests::commands(|window, cx| desktop::shell(window, cx).map(|shell| shell.read(cx).conversation(window, cx).pickers), cx);
            (keeper, Vec::from(kept))
        };
        let shell = cx.weak_entity();
        let palette = cx.new(|cx| Palette::new(shell, live.clone(), model.clone(), window, cx));
        let terminals = cx.new(|cx| terminal::View::new(store.clone(), false, window, cx));
        let panel = cx.new(|cx| Panel::new(live.read(cx).store(), cx));
        let files = files::register(&panel, &live, &model, cx);
        let changes = crate::diffs::Side::new(&panel, live.clone(), window, cx);
        let work = Surfaces::new(live.clone(), &panel, store.clone(), window, cx);
        let modes = pickers.read(cx).strip.clone();
        work.bar.update(cx, |bar, cx| bar.show_modes(modes, cx));
        terminal::register(&panel, &terminals, cx);
        forge::tab::register(&panel, live.clone(), model.clone(), cx);
        forge::linked::register(&panel, live.clone(), model.clone(), cx);
        if !is_popped { crate::side::register(&panel, live.clone(), &model, window, cx); }
        if !is_popped { terminal::commands(cx); }
        let mut subscriptions = vec![
            cx.subscribe_in(&work.space, window, Self::work),
            cx.observe_in(&panel, window, |this, panel, window, cx| {
                this.empty_composer_height.set(None);
                let tabs = panel.read(cx).tabs();
                this.changes.visible(tabs.is_open && tabs.active().is_some_and(|tab| tab.kind == "diff"), cx);
                let in_panel = tabs.is_open && tabs.active().is_some_and(|tab| tab.kind == "terminal");
                this.terminals.update(cx, |view, cx| view.place(in_panel, window, cx));
                cx.notify();
            }),
            cx.subscribe_in(&panel, window, |this, _, event, window, cx| match event {
                panel::Event::OpenThread(thread) => this.open(thread.clone(), window, cx),
                panel::Event::LostFocus => this.focus_composer(window, cx),
                panel::Event::Closed(surface) => this.closed_beside(&this.thread.clone(), surface, cx),
            }),
            cx.subscribe_in(&files, window, |this, _, event: &files::Event, window, cx| {
                let text = match event {
                    files::Event::Unsaved(path) => return files::say_unsaved(&this.files, path, window, cx),
                    files::Event::Mention(path) => format!("{} ", crate::composer::mention(path)),
                    files::Event::Quote(excerpt) if excerpt.lines.encode_utf16().count() <= 32_000 && excerpt.comment.encode_utf16().count() <= 16_000 && excerpt.path.encode_utf16().count() <= 2048 => {
                        let label = format!("{} {}", excerpt.path.rsplit(['/', '\\']).next().unwrap_or_default(), excerpt.range());
                        let reference = this.live.update(cx, |live, _| live.keep_record(excerpt.record(), &label));
                        return this.composer.update(cx, |composer, cx| composer.insert(&reference, window, cx));
                    }
                    files::Event::Quote(excerpt) => excerpt.markdown(),
                };
                this.composer.update(cx, |composer, cx| composer.add(&text, window, cx));
            }),
            cx.observe(&terminals, |_, _, cx| cx.notify()),
            cx.subscribe_in(&terminals, window, |this, _, _: &terminal::Event, window, cx| this.focus_composer(window, cx)),
            cx.subscribe_in(&store, window, |this, _, add: &terminal::AddToChat, window, cx| if add.thread == this.thread {
                if let Some(record) = &add.record {
                    let reference = this.live.update(cx, |live, _| live.keep_record(record.clone(), &add.text));
                    this.composer.update(cx, |composer, cx| composer.insert(&reference, window, cx));
                } else {
                    this.composer.update(cx, |composer, cx| composer.typed(&add.text, window, cx));
                }
            }),
            cx.subscribe_in(&sidebar, window, |this, _, event, window, cx| this.act(event, window, cx)),
            cx.subscribe_in(&timeline, window, |this, _, event, window, cx| match event {
                timeline::Event::Typed(text) => {
                    if !this.pane.update(cx, |pane, cx| pane.typed(text, window, cx)) && this.takes_messages(cx) {
                        this.composer.update(cx, |composer, cx| composer.typed(text, window, cx));
                    }
                }
                timeline::Event::OpenDiff(item) => this.show_step_diff(item, window, cx),
                timeline::Event::EditQueued(run) => this.composer.update(cx, |composer, cx| composer.edit_queued(run, window, cx)),
                timeline::Event::CancelQueued => this.composer.update(cx, |composer, cx| composer.cancel_edit(window, cx)),
                timeline::Event::Reply(record) => this.reply(&this.thread.clone(), record, window, cx),
                timeline::Event::Cite(quote) => this.composer.update(cx, |composer, cx| composer.cite(quote.clone(), window, cx)),
                timeline::Event::Show(quote) => this.show_quote(quote, window, cx),
                timeline::Event::EditFrom(message) => this.edit_from(message, window, cx),
                timeline::Event::OpenItem(item) => Files::open_item(&this.files, &this.thread, crate::model::split(&this.thread).1, item, window, cx),
                timeline::Event::OpenPage(path) => Files::open_page(&this.files, &this.thread, path, window, cx),
                timeline::Event::Open(thread) => this.open_linked(&this.thread.clone(), thread.clone(), window, cx),
            }),
            cx.subscribe_in(&composer, window, |this, _, request, window, cx| match request {
                Request::Prepare(thread) => {
                    if thread != &this.thread { return; }
                    let text = this.composer.read(cx).input.read(cx).draft.value();
                    if text.contains("rs3-context://") || text.contains("rs3-file://")
                        || !this.work.bar.update(cx, |bar, cx| bar.balance(false, Some(text), cx))
                    {
                        this.composer.update(cx, |composer, cx| composer.send_ready(false, cx));
                    }
                }
                Request::Send { thread, text, files, mode } => this.live.update(cx, |live, cx| live.send(thread.clone(), text.clone(), files.clone(), *mode, cx)),
                Request::Refused(reason) => {
                    this.starts_behind = false;
                    let notice = Notice { title: "Message not sent".into(), text: reason.clone(), is_error: true, copy: None, open: None };
                    this.live.update(cx, |live, cx| live.tell(notice, cx));
                }
                Request::Show(citation) => this.show_quote(citation, window, cx),
                Request::Stop(thread) => this.live.update(cx, |live, cx| live.stop(thread, cx)),
            }),
            cx.subscribe(&pickers, |this, _, picked: &requests::Picked, cx| this.live.update(cx, |live, cx| live.pick(&this.thread, picked.clone(), cx))),
            cx.subscribe(&pickers, |this, _, favorite: &requests::Favorite, cx| this.live.update(cx, |live, cx| live.favor(&this.thread, favorite, cx))),
            cx.observe(&composer, |this, _, cx| { this.empty_composer_height.set(None); this.keeper.note_draft(cx); this.note_comments(cx); }),
            cx.observe(&live, |_, _, cx| cx.notify()),
            cx.subscribe_in(&live, window, Self::hear),
            cx.subscribe_in(&model, window, |this, _, change, window, cx| {
                if matches!(change, Change::Environments) {
                    this.follow_rules(window, cx);
                }
                if matches!(change, Change::Threads) {
                    this.set_title(window, cx);
                    if !this.is_home && !this.is_popped && !this.model.read(cx).projects.is_empty() {
                        this.is_home = true;
                        if this.thread.is_empty() && this.forge.is_none() && this.modal.is_none() { this.go_home(window, cx); }
                    }
                }
                if matches!(change, Change::Details(_)) {
                    this.keeper.note_draft(cx);
                }
                // A move closes the copy that stays, or opens it again.
                let is_shut = if matches!(change, Change::Items { .. }) { this.is_shut } else { this.live.read(cx).is_closed(&this.thread) };
                if is_shut != std::mem::replace(&mut this.is_shut, is_shut) || matches!(change, Change::Details(thread) if *thread == this.thread) { this.note_rewinds(cx); }
                match change {
                    Change::Items { .. } => {}
                    Change::Details(thread) if *thread != this.thread => {}
                    _ => {
                        this.show_requests(window, cx);
                        this.follow_move(window, cx);
                        cx.notify();
                    }
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                keys::released(cx);
                if window.is_window_active() {
                    this.live.read(cx).wake(Wake::Foreground);
                }
                this.look(window, cx);
            }),
            cx.on_focus_in(&composer.read(cx).input.read(cx).focus.clone(), window, |this, _, cx| {
                if let Some(side) = crate::side::shown(cx) { side.update(cx, |side, _| side.is_left()); }
                this.live.update(cx, |live, cx| live.offer_files(&this.thread, cx));
            }),
            cx.observe_window_appearance(window, |_, window, cx| theme::follow_system(window.appearance().into(), cx)),
        ];
        if let Some(notifier) = &notifier {
            subscriptions.push(cx.subscribe_in(notifier, window, |this, _, event, window, cx| match event {
                notify::Event::Open(thread) => this.open(thread.clone(), window, cx),
            }));
        }
        let woken = live.downgrade();
        cx.on_system_wake(move |cx| drop(woken.update(cx, |live, _| live.wake(Wake::Resumed)))).detach();
        subscriptions.extend(kept);
        // Without focus somewhere inside, no shortcut works until the first click.
        timeline.read(cx).focus.clone().focus(window, cx);
        let local = live.read(cx).store();
        let sidebar_width = local.as_ref().and_then(|store| store.local.get::<Option<f32>>(SIDEBAR_WIDTH)).unwrap_or(theme::SIDEBAR_WIDTH);
        let details_open = local.and_then(|store| store.local.get::<Option<bool>>(DETAILS_OPEN)).unwrap_or(true);
        Shell { moving: None, is_shut: false, sidebar_width, details_open, details_over: false, is_home: false, scripts: Default::default(), adding, menu_bar, is_popped, forge: None, work, changes, empty_composer_height: Default::default(), model, live, sidebar, timeline, composer, panel, files, terminals, pane, pickers, offer: None, notifier, keeper, modal: None, palette, thread: "".into(), sidebar_shown: None, last_pointer: None, starts_behind: false, typed: None, _subscriptions: subscriptions }
    }

    fn act(&mut self, event: &sidebar::Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            sidebar::Event::Open(thread) => self.open(thread.clone(), window, cx),
            sidebar::Event::Page(page) => self.show_page(page.clone(), window, cx),
            sidebar::Event::ProjectSettings(project) => {
                self.show_settings(Page::Projects, window, cx);
                if let Some(settings) = self.settings() {
                    settings.update(cx, |settings, cx| settings.select_project(project, window, cx));
                }
            }
            sidebar::Event::Settings => self.open_settings(window, cx),
            sidebar::Event::Usage => self.toggle_usage(window, cx),
            sidebar::Event::Machines => self.toggle_machines(window, cx),
            sidebar::Event::Collapse => self.toggle_sidebar(window, cx),
            sidebar::Event::Home => self.go_home(window, cx),
            sidebar::Event::Back => self.leave_page(window, cx),
            sidebar::Event::New(project) => {
                let draft = self.live.update(cx, |live, cx| live.draft(project, cx));
                self.open(draft, window, cx);
                if !self.is_popped && self.composer.read(cx).is_empty(cx) && crate::preferences::get(cx).client.get("loadBalancingEnabled").is_some_and(|v| v == true) {
                    self.work.bar.update(cx, |bar, cx| bar.balance(false, None, cx));
                }
            }
            sidebar::Event::Fork(thread) => self.work.space.update(cx, |space, cx| space.fork(thread, cx)),
            sidebar::Event::AddProject => self.work.projects.update(cx, |projects, cx| projects.open_add(window, cx)),
            sidebar::Event::Rename(thread) => self.rename(thread.clone(), window, cx),
            sidebar::Event::PopOut(thread) => desktop::pop_out(&self.live, thread.clone(), window, cx),
        }
    }

    fn work(&mut self, _: &Entity<workspace::Workspace>, event: &workspace::Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            workspace::Event::Open(thread) => self.open(thread.clone(), window, cx),
            workspace::Event::Beside(thread) => self.open_linked(&self.thread.clone(), thread.clone(), window, cx),
            workspace::Event::New(project) => self.act(&sidebar::Event::New(project.clone()), window, cx),
            workspace::Event::Move { from, project, automatic, send } => {
                if from != &self.thread || !self.is_draft() || self.model.read(cx).contents.get(from).is_some_and(|d| !d.sending.is_empty()) {
                    return;
                }
                let composer = self.composer.read(cx);
                let text = composer.input.read(cx).draft.value();
                let (env, id) = split(project);
                let target = SharedString::from(format!("{env}/new:{id}"));
                if !composer.attachments.read(cx).is_empty() || text.contains("rs3-context://") || text.contains("rs3-file://")
                {
                    show(&Notice { title: "Cannot switch machines".into(), text: "Remove attachments and file or context references before switching machines.".into(), is_error: true, copy: None, open: None }, window, cx);
                    return;
                }
                if send.as_ref().is_some_and(|pending| pending != &text) { return; }
                if from == &target {
                    if send.is_some() {
                        self.composer.update(cx, |composer, cx| composer.send_ready(false, cx));
                    }
                    return;
                }
                if self.model.read(cx).contents.get(&target).is_some_and(|d| !d.sending.is_empty())
                    || !composer.is_blank(&target, cx) || !composer.attachments.read(cx).is_blank(&target)
                    || !self.work.space.update(cx, |space, cx| space.carry_plan(from, &target, cx))
                {
                    show(&Notice { title: "Cannot switch machines".into(), text: "Check the draft on that machine and any branch or worktree choices. Both drafts were kept.".into(), is_error: true, copy: None, open: None }, window, cx);
                    return;
                }
                let text = self.composer.update(cx, |composer, cx| composer.take(cx));
                let draft = self.live.update(cx, |live, cx| {
                    let draft = live.draft(project, cx);
                    live.carry_model(from, &draft, cx);
                    draft
                });
                self.open(draft.clone(), window, cx);
                if *automatic { self.work.bar.update(cx, |bar, _| bar.automatic()); }
                if !text.is_empty() {
                    self.composer.update(cx, |composer, cx| {
                        composer.restore(&draft, &text, cx);
                        if send.is_some() { composer.send_ready(false, cx); }
                    });
                }
            }
            workspace::Event::Compose(text) => self.composer.update(cx, |composer, cx| composer.typed(text, window, cx)),
            workspace::Event::Send(draft, text) => self.live.update(cx, |live, cx| live.send(draft.clone(), text.clone(), vec![], crate::composer::Mode::Auto, cx)),
            workspace::Event::Notice(notice) => show(notice, window, cx),
            workspace::Event::Diff => self.show_beside(rs3_core::panel::Surface::single("diff"), window, cx),
            workspace::Event::Agents => self.show_beside(rs3_core::panel::Surface::single("subagents"), window, cx),
            workspace::Event::Request(request) => self.show_beside(forge::tab::surface(request.clone()), window, cx),
            workspace::Event::LinkedItems => self.show_beside(forge::linked::surface(), window, cx),
            workspace::Event::Issue(surface) => self.show_beside(surface.clone(), window, cx),
        }
    }

    /// Shows a tab beside the conversation, and puts away the details that lay over it.
    pub fn show_beside(&mut self, surface: rs3_core::panel::Surface, window: &mut Window, cx: &mut Context<Self>) {
        self.details_over = false;
        self.panel.update(cx, |panel, cx| panel.open(surface, window, cx));
        cx.notify();
    }

    pub fn toggle_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.thread.is_empty() || self.modal.is_some() || self.forge.is_some() {
            return;
        }
        if self.details_fit(window, cx) {
            self.details_open = !self.details_open;
            self.keep_local(DETAILS_OPEN, &self.details_open, cx);
        } else {
            self.details_over = !self.details_over;
            if self.details_over { self.work.details.focus_handle(cx).focus(window, cx) } else { self.focus_composer(window, cx) }
        }
        cx.notify();
    }

    fn keep_local(&self, name: &'static str, value: &impl serde::Serialize, cx: &App) {
        let Some(store) = self.live.read(cx).store() else { return };
        store.local.set(name, value);
        cx.background_executor().spawn(async move {
            if let Err(error) = store.local.save(name) {
                eprintln!("the window's layout was not saved: {error}");
            }
        }).detach();
    }

    fn sidebar_width(&self, window: &Window) -> f32 {
        self.sidebar_width.min(f32::from(crate::titlebar::room(window).width) - LEAST_MAIN).max(LEAST_SIDEBAR)
    }

    /// The room for the conversation: right of the thread list, left of the panel, below the header.
    fn area(&self, window: &Window, cx: &App) -> Size<Pixels> {
        let viewport = crate::titlebar::room(window);
        let has_sidebar = self.sidebar_visible(window) && viewport.width >= NARROW;
        let room = viewport.width - px(if has_sidebar { self.sidebar_width(window) } else { 0. });
        size(room - panel::taken(self.panel.read(cx), room, window), viewport.height - px(theme::TOPBAR_HEIGHT) - self.terminals.read(cx).drawer_height(window, cx))
    }

    fn details_fit(&self, window: &Window, cx: &App) -> bool {
        workspace::card::has_room(self.area(window, cx), f32::from(window.rem_size()) / 16.)
    }

    /// A new thread in the project used last, as the web app's start page.
    pub fn go_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.home_project(cx) {
            Some(project) => self.start_in(&project, window, cx),
            None => self.open("".into(), window, cx),
        }
    }

    /// Goes from a page such as Pull requests back to the conversation.
    fn leave_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = None;
        if self.thread.is_empty() { self.go_home(window, cx) } else { self.open(self.thread.clone(), window, cx) }
    }

    fn hear(&mut self, _: &Entity<Live>, event: &live::Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            live::Event::Removed(thread) if self.is_popped && *thread == self.thread => desktop::bring_back(&self.live, &self.thread, cx),
            live::Event::EditSaved { thread, .. } | live::Event::EditLeft(thread) | live::Event::Restore { thread, .. } if (self.is_popped && *thread != self.thread) || (!self.is_popped && self.live.read(cx).is_popped(thread)) => {}
            live::Event::Ask(question) => {
                if let Some(question) = question.take() {
                    desktop::raise(window, cx);
                    desktop::ask(question, window, cx);
                }
            }
            live::Event::Notice(notice) => show(notice, window, cx),
            // Its files go back by themselves.
            live::Event::Restore { text, .. } if text.is_empty() => {}
            live::Event::Restore { thread, text, .. } => self.restore(thread, text, window, cx),
            live::Event::EditSaved { thread, steer } => self.composer_of(thread, cx).update(cx, |composer, cx| composer.edit_saved(thread, *steer, cx)),
            live::Event::EditLeft(thread) => self.composer_of(thread, cx).update(cx, |composer, cx| composer.edit_left(thread, cx)),
            live::Event::Arrived(thread) => window.remove_notification1::<Told>(thread.clone(), cx),
            live::Event::Forgotten(environment) => self.composer.update(cx, |composer, cx| composer.forget(environment, cx)),
            live::Event::Started { draft, thread } => {
                self.panel.update(cx, |panel, cx| panel.started(draft, thread, cx));
                if *draft == self.thread && !std::mem::take(&mut self.starts_behind) {
                    self.open(thread.clone(), window, cx);
                }
            }
            live::Event::Removed(thread) => {
                self.panel.update(cx, |panel, cx| panel.forget(thread, cx));
                if *thread == self.thread {
                    self.open("".into(), window, cx);
                    self.go_home(window, cx);
                }
            }
            live::Event::Forked { origin, from, thread } if *origin == window.window_handle() && (self.thread == *from || crate::side::composer(from, cx).is_some()) => self.open(thread.clone(), window, cx),
            live::Event::Side(news) => self.hear_side(news, window, cx),
            live::Event::Paired => cx.notify(),
            _ => {}
        }
    }

    /// Puts a message that was not sent back where it was written.
    fn restore(&mut self, thread: &SharedString, text: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let exists = !self.model.read(cx).details(thread).is_some_and(|details| details.sync == Sync::Deleted);
        let composer = self.composer_of(thread, cx);
        if exists && composer.read(cx).is_blank(thread, cx) {
            return composer.update(cx, |composer, cx| composer.restore(thread, text, cx));
        }
        let words = if exists { "Your new draft was kept. Copy the failed message to send it again." } else { "Its thread is gone. Copy the message to send it elsewhere." };
        show(&Notice { title: "Message not sent".into(), text: words.into(), is_error: true, copy: Some(text.clone()), open: None }, window, cx);
    }

    /// The message box in this window that holds a thread's draft.
    fn composer_of(&self, thread: &str, cx: &App) -> Entity<Composer> {
        crate::side::composer(thread, cx).filter(|_| !self.is_popped).unwrap_or_else(|| self.composer.clone())
    }

    /// Replies in the conversation of `thread`.
    pub fn reply(&mut self, thread: &str, record: &serde_json::Value, window: &mut Window, cx: &mut Context<Self>) {
        // An open question's answer would not carry the reply.
        if self.model.read(cx).details(thread).is_some_and(|details| !details.requests.questions.is_empty()) {
            let notice = Notice { is_error: false, ..Notice::error("The composer is not ready", "Try replying after the connection or pending input is resolved.") };
            return show(&notice, window, cx);
        }
        self.composer_of(thread, cx).update(cx, |composer, cx| composer.reply(record.clone(), window, cx));
    }

    /// Goes to a quoted place, in this thread or another.
    pub fn show_quote(&mut self, quote: &rs3_core::cite::Citation, window: &mut Window, cx: &mut Context<Self>) {
        let thread = SharedString::from(format!("{}/{}", quote.environment_id, quote.thread_id));
        if self.is_popped && self.thread != thread {
            let quote = quote.clone();
            return desktop::with_main(cx, move |main, window, cx| {
                main.show_quote(&quote, window, cx);
                desktop::raise(window, cx);
            });
        }
        if let Some(side) = crate::side::shown(cx).filter(|side| !self.is_popped && side.read(cx).thread == thread) {
            let timeline = side.read(cx).timeline.clone();
            return timeline.update(cx, |timeline, cx| timeline.show_quote(quote.clone(), cx));
        }
        self.open(thread.clone(), window, cx);
        if self.thread == thread {
            self.timeline.update(cx, |timeline, cx| timeline.show_quote(quote.clone(), cx));
        } else {
            crate::desktop::with_thread(&thread, cx, { let quote = quote.clone(); move |shell, _, cx| shell.timeline.update(cx, |timeline, cx| timeline.show_quote(quote, cx)) });
        }
    }

    /// What a page or tab of a merge request asks of the window.
    pub fn hear_forge(&mut self, event: &forge::Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            forge::Event::Go(_) => {}
            forge::Event::OpenThread(thread) => self.open(thread.clone(), window, cx),
            forge::Event::Prepared { thread, text } => {
                self.open(thread.clone(), window, cx);
                if self.thread == *thread {
                    self.composer.update(cx, |composer, cx| composer.insert(text, window, cx));
                }
            }
            forge::Event::StartThread { project, text } => {
                self.act(&sidebar::Event::New(project.clone()), window, cx);
                self.composer.update(cx, |composer, cx| composer.typed(text, window, cx));
            }
        }
    }

    pub fn show_page(&mut self, page: forge::Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_popped {
            return desktop::with_main(cx, move |main, window, cx| {
                main.show_page(page, window, cx);
                desktop::raise(window, cx);
            });
        }
        if crate::titlebar::room(window).width < NARROW {
            self.sidebar_shown = None;
        }
        self.modal = None;
        self.sidebar.update(cx, |sidebar, _| sidebar.page = Some(page.clone()));
        match self.forge.clone() {
            Some(forge) => forge.update(cx, |forge, cx| forge.go(page, window, cx)),
            None => {
                let forge = cx.new(|cx| Forge::new(self.live.clone(), self.model.clone(), page, window, cx));
                cx.subscribe_in(&forge, window, |this, _, event, window, cx| this.hear_forge(event, window, cx)).detach();
                cx.observe_in(&forge, window, |this, forge, window, cx| {
                    this.set_title(window, cx);
                    let page = this.forge.is_some().then(|| forge.read(cx).page().clone());
                    this.sidebar.update(cx, |sidebar, cx| {
                        if sidebar.page != page {
                            sidebar.page = page;
                            cx.notify();
                        }
                    });
                })
                .detach();
                self.forge = Some(forge);
            }
        }
        self.look(window, cx);
        self.set_title(window, cx);
        cx.notify();
        self.follow_move(window, cx);
    }

    pub fn open(&mut self, thread: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_popped && !self.thread.is_empty() && thread != self.thread {
            if !thread.is_empty() && !desktop::show(&thread, cx) {
                let typed = self.typed.take();
                desktop::with_main(cx, move |main, window, cx| {
                    main.typed = typed;
                    main.open(thread, window, cx);
                    desktop::raise(window, cx);
                });
            }
            return;
        }
        if !self.is_popped && desktop::show(&thread, cx) {
            return;
        }
        if crate::titlebar::room(window).width < NARROW {
            self.sidebar_shown = None;
        }
        let had_page = self.forge.take().is_some();
        if had_page {
            self.sidebar.update(cx, |sidebar, cx| { sidebar.page = None; cx.notify(); });
        }
        let typed = self.typed.take();
        self.details_over = false;
        if thread != self.thread {
            self.thread = thread.clone();
            if !self.is_popped { keys::commands::visited(&thread, cx); }
            self.follow_rules(window, cx);
            if !self.is_popped { self.live.update(cx, |live, cx| live.open(thread.clone(), typed, cx)); }
            self.timeline.update(cx, |timeline, cx| timeline.open(thread.clone(), window, cx));
            self.composer.update(cx, |composer, cx| composer.open(thread.clone(), window, cx));
            self.sidebar.update(cx, |sidebar, cx| sidebar.set_open(thread.clone(), cx));
            self.show_requests(window, cx);
            self.panel.update(cx, |panel, cx| panel.set_thread(thread.clone(), cx));
            self.work.open(&thread, window, cx);
            self.move_diff(cx);
            self.terminals.update(cx, |terminals, cx| terminals.open(thread.clone(), window, cx));
        }
        window.remove_notification1::<Told>(thread, cx);
        // What had the focus went away with the page, and shortcuts need something focused.
        if self.modal.take().is_some() || had_page {
            self.composer.read(cx).input.clone().update(cx, |input, cx| input.focus(window, cx));
        }
        self.look(window, cx);
        self.set_title(window, cx);
        cx.notify();
    }

    /// Shows what the open thread waits on, and what its next message can run with.
    fn show_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let live = self.live.read(cx);
        let (requests, offer) = (live.requests(&self.thread, cx), live.offer(&self.thread, cx));
        if offer != self.offer {
            let choices = offer.as_ref().map(|offer| live.choices(offer)).unwrap_or_default();
            self.offer = offer;
            self.pickers.update(cx, |pickers, cx| pickers.show(choices, cx));
        }
        self.pane.update(cx, |pane, cx| pane.show(self.thread.clone(), requests, window, cx));
    }

    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        !self.conversation(window, cx).composer.read(cx).is_empty(cx)
    }

    /// Notes which thread the user can see now.
    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let thread = if self.forge.is_some() { "".into() } else { self.thread.clone() };
        if self.is_popped {
            self.live.update(cx, |live, cx| live.set_popped_active(&self.thread, window.is_window_active() && !thread.is_empty(), cx));
            return;
        }
        self.live.update(cx, |live, cx| {
            live.set_main_active(window.is_window_active());
            live.set_viewing(window.is_window_active() && !thread.is_empty(), cx);
        });
        if let Some(notifier) = &self.notifier {
            notifier.update(cx, |notifier, cx| notifier.opened(thread, window, cx));
        }
    }

    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings().is_some() {
            return self.close_modal(window, cx);
        }
        self.show_settings(Page::General, window, cx);
    }

    pub fn settings(&self) -> Option<&Entity<Settings>> {
        match &self.modal {
            Some((Modal::Settings(settings), _)) => Some(settings),
            _ => None,
        }
    }

    pub fn toggle_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.modal, Some((Modal::Usage(_), _))) {
            return self.close_modal(window, cx);
        }
        if self.is_popped {
            return desktop::with_main(cx, move |main, window, cx| {
                main.toggle_usage(window, cx);
                desktop::raise(window, cx);
            });
        }
        let usage = cx.new(|cx| forge::Usage::new(self.live.clone(), self.model.clone(), window, cx));
        usage.focus_handle(cx).focus(window, cx);
        let hearing = cx.subscribe_in(&usage, window, |this, _, _: &DismissEvent, window, cx| this.close_modal(window, cx));
        self.show_modal(Modal::Usage(usage), hearing, window, cx);
    }

    pub fn toggle_machines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.modal, Some((Modal::Machines(_), _))) {
            return self.close_modal(window, cx);
        }
        if self.is_popped {
            return desktop::with_main(cx, move |main, window, cx| {
                main.toggle_machines(window, cx);
                desktop::raise(window, cx);
            });
        }
        let machines = cx.new(|cx| Machines::new(self.live.clone(), self.model.clone(), window, cx));
        machines.focus_handle(cx).focus(window, cx);
        let hearing = cx.subscribe_in(&machines, window, |this, _, event, window, cx| match event {
            machines::Event::Close => this.close_modal(window, cx),
            machines::Event::Settings => this.show_settings(Page::Environments, window, cx),
        });
        self.show_modal(Modal::Machines(machines), hearing, window, cx);
    }

    fn show_modal(&mut self, modal: Modal, hearing: Subscription, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = Some((modal, hearing));
        self.details_over = false;
        self.set_title(window, cx);
        cx.notify();
    }

    pub fn show_settings(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(settings) = self.settings() {
            return settings.clone().update(cx, |settings, cx| settings.show(page, window, cx));
        }
        let settings = cx.new(|cx| Settings::new(self.live.clone(), page, window, cx));
        settings.focus_handle(cx).focus(window, cx);
        let hearing = cx.subscribe_in(&settings, window, |this, _, event, window, cx| match event {
            settings::Event::Close => this.close_modal(window, cx),
            settings::Event::OpenThread(thread) => {
                this.close_modal(window, cx);
                this.open(thread.clone(), window, cx);
            }
            settings::Event::AddEnvironment => this.add_environment(window, cx),
            settings::Event::RemoveEnvironment(environment) => this.remove_environment(environment.clone(), window, cx),
        });
        self.show_modal(Modal::Settings(settings), hearing, window, cx);
    }

    fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = None;
        self.set_title(window, cx);
        match &self.forge {
            Some(forge) => forge.focus_handle(cx).focus(window, cx),
            None => self.composer.read(cx).input.clone().update(cx, |input, cx| input.focus(window, cx)),
        }
        cx.notify();
    }

    /// Settings, usage or machines, over a dimmed window.
    fn render_modal(&self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (modal, _) = self.modal.as_ref()?;
        let (label, focus, view): (_, _, AnyView) = match modal {
            Modal::Settings(settings) => ("Settings", settings.focus_handle(cx), settings.clone().into()),
            Modal::Usage(usage) => ("Usage", usage.focus_handle(cx), usage.clone().into()),
            Modal::Machines(machines) => ("Machines", machines.focus_handle(cx), machines.clone().into()),
        };
        let width = f32::from(crate::titlebar::room(window).width);
        let (gap, colors) = (if width < 640. { 0. } else if width < 1024. { 24. } else { 40. }, cx.theme().colors);
        let close = cx.listener(|this, _: &MouseDownEvent, window, cx| match &this.modal {
            Some((Modal::Settings(settings), _)) => settings.clone().update(cx, |settings, cx| settings.leave(window, cx)),
            _ => this.close_modal(window, cx),
        });
        let card = div()
            .id("modal")
            .role(Role::Dialog)
            .aria_label(label)
            .size_full()
            .max_w(px(1280.))
            .max_h(px(960.))
            .overflow_hidden()
            .bg(colors.background)
            .when(gap > 0., |card| card.rounded(px(16.)).border_1().border_color(colors.border).shadow_xl())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(view)
            .focus_trap("modal-keys", &focus);
        Some(deferred(div().absolute().inset_0().occlude().bg(colors.background.opacity(0.7)).p(px(gap)).pt(px(gap.max(crate::titlebar::controls_height(window)))).flex().items_center().justify_center().on_mouse_down(MouseButton::Left, close).child(card)))
    }

    fn set_title(&self, window: &mut Window, cx: &App) {
        match &self.modal {
            Some((Modal::Settings(_), _)) => return window.set_window_title("Settings - rs3"),
            Some((Modal::Usage(_), _)) => return window.set_window_title("Usage - rs3"),
            Some((Modal::Machines(_), _)) => return window.set_window_title("Machines - rs3"),
            None => {}
        }
        if let Some(forge) = &self.forge {
            return window.set_window_title(&format!("{} - rs3", forge.read(cx).title()));
        }
        let title = self.model.read(cx).thread(&self.thread).map(|thread| format!("{} - rs3", thread.title));
        window.set_window_title(title.as_deref().unwrap_or("rs3"));
    }

    pub fn rename(&mut self, thread: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.model.read(cx).thread(&thread).map(|thread| thread.title.clone()).unwrap_or_default();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(title.clone()));
        let (live, starts) = (self.live.clone(), Cell::new(true));
        window.open_dialog(cx, move |dialog, window, cx| {
            if starts.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let (live, thread, title, value) = (live.clone(), thread.clone(), title.clone(), input.clone());
            let footer = component::dialog::DialogFooter::new()
                .child(component::dialog::DialogClose::new().child(Button::new("cancel").outline().label("Cancel")))
                .child(component::dialog::DialogAction::new().child(Button::new("rename").primary().label("Rename")));
            dialog.title("Rename thread").w(px(420.)).child(Input::new(&input).aria_label("Thread title")).footer(footer).button_props(component::dialog::DialogButtonProps::default().ok_text("Rename").show_cancel(true)).on_ok(move |_, _, cx| {
                let name = value.read(cx).value().trim().to_owned();
                if !name.is_empty() && name != title {
                    live.update(cx, |live, cx| live.rename(&thread, &name, cx));
                }
                true
            })
        });
    }

    pub fn add_environment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (adding, starts) = (self.adding.clone(), Cell::new(true));
        window.open_dialog(cx, move |dialog, window, cx| {
            if starts.replace(false) {
                adding.update(cx, |adding, cx| adding.focus(window, cx));
            }
            // Enter sends the form, which closes the dialog once it worked.
            dialog.title("Add Environment").w(px(480.)).on_ok(|_, _, _| false).child(adding.clone())
        });
    }

    fn remove_environment(&mut self, environment: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let label = model.environments.iter().find(|known| known.id == environment).map(|known| model.name(known)).unwrap_or_default();
        let view = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, environment) = (view.clone(), environment.clone());
            dialog
                .title(format!("Remove {label} from this device?"))
                .description("This forgets its pairing, credentials, and cached threads here.")
                .ok_text("Remove")
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        if split(&this.thread).0 == environment.as_ref() {
                            this.open("".into(), window, cx);
                        }
                        this.live.update(cx, |live, cx| live.remove(&environment, cx));
                    });
                    true
                })
        });
    }

    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        let theme = if cx.theme().is_dark() { Theme::Light } else { Theme::Dark };
        preferences::change(&self.live, cx, |preferences| preferences.theme = theme);
    }

    pub fn sidebar_visible(&self, window: &Window) -> bool {
        if self.is_popped {
            return false;
        }
        self.sidebar_shown.unwrap_or(crate::titlebar::room(window).width >= NARROW)
    }

    fn resize_sidebar(&mut self, width: f32, cx: &mut Context<Self>) {
        if self.sidebar_width != width {
            self.sidebar_width = width;
            self.empty_composer_height.set(None);
            self.keep_local(SIDEBAR_WIDTH, &width, cx);
            cx.notify();
        }
    }

    pub fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let show = !self.sidebar_visible(window);
        self.sidebar_shown = Some(show);
        if show {
            self.sidebar.update(cx, |sidebar, cx| sidebar.focus(window, cx));
        } else {
            self.composer.read(cx).input.clone().update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    fn header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let thread = self.model.read(cx).thread(&self.thread).cloned();
        let is_draft = self.is_draft();
        let sidebar = self.sidebar.clone();
        let mark = self.sidebar.read(cx).project_mark(&self.thread, cx);
        let crumbs = thread.map(|thread| {
            let title = div().id("title").role(Role::Heading).aria_level(1).aria_label(thread.title.clone()).min_w_0().truncate().text_color(colors.foreground).child(thread.title.clone());
            let project = Button::new("project")
                .ghost()
                .h(px(28.))
                .px_1()
                .ml(px(-4.))
                .min_w_0()
                .flex_shrink(1.)
                .accessibility_label(format!("New thread in {}", thread.project))
                .tooltip(format!("New thread in {}", thread.project))
                .child(h_flex().min_w_0().gap(px(6.)).text_sm().font_weight(FontWeight::MEDIUM).text_color(colors.muted_foreground).children(mark).child(div().min_w_0().truncate().child(thread.project.clone())))
                .on_click(cx.listener(|this, _, window, cx| if let Some(project) = this.current_project(cx) { this.start_in(&project, window, cx) }));
            let id = thread.id.clone();
            let (settings, own) = (self.work.project_settings(), self.live.read(cx).project_of(&self.thread));
            let settings = std::rc::Rc::new(settings);
            let project = div().id("project-crumb").occlude().flex().min_w_0().child(project).context_menu(move |menu, _, _| {
                let (settings, own) = (settings.clone(), own.clone());
                menu.item(PopupMenuItem::new("Project settings").icon(IconName::Settings2).on_click(move |_, window, cx| if let Some(project) = &own { settings(project, window, cx) }))
            });
            h_flex()
                .min_w_0()
                .flex_1()
                .gap(px(8.))
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(project)
                .child(div().flex_none().text_color(colors.muted_foreground.opacity(0.7)).child("/"))
                .child(if is_draft {
                    title.into_any_element()
                } else {
                    let chevron = Icon::new(IconName::ChevronDown).size(px(14.)).flex_none().text_color(colors.muted_foreground);
                    let menu = Button::new("thread-menu")
                        .ghost()
                        .h(px(28.))
                        .px_1()
                        .min_w(px(40.))
                        .flex_shrink(1.)
                        .accessibility_label(format!("Thread actions for {}", thread.title))
                        .child(h_flex().group("title").min_w_0().gap_1().text_sm().font_weight(FontWeight::MEDIUM).child(title).child(div().invisible().group_hover("title", |mark| mark.visible()).child(chevron)))
                        .dropdown_menu(move |menu, window, cx| thread_menu(menu, &id, &sidebar, window, cx));
                    crate::titlebar::control(menu).flex_shrink(1.).min_w_0().into_any_element()
                })
        });
        let has_panel = self.panel.read(cx).is_open();
        let shows_details = if self.details_fit(window, cx) { self.details_open } else { self.details_over };
        h_flex()
            .id("header")
            .role(Role::Banner)
            .aria_label("Thread")
            .flex_none()
            .h(px(theme::TOPBAR_HEIGHT))
            .pl(px(if self.sidebar_visible(window) || self.is_popped { 20. } else { 10. }))
            .pr(px(12.) + if panel::stands_beside(self.panel.read(cx), window) { px(0.) } else { crate::titlebar::controls_width(window, cx) })
            .relative()
            .children(crate::titlebar::handle(window))
            .gap_3()
            .when(!self.is_popped && !self.sidebar_visible(window), |bar| bar.child(crate::titlebar::control(sidebar::collapse_button(cx).on_click(cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx))))))
            .child(h_flex().flex_1().min_w_0().overflow_hidden().children(crumbs))
            .when(self.is_popped, |bar| bar.child(crate::titlebar::control(Button::new("bring-back").ghost().small().label("Bring back").accessibility_label("Bring back to the main window").on_click(cx.listener(|this, _, _, cx| desktop::bring_back(&this.live, &this.thread, cx))))))
            .child(
                h_flex()
                    .occlude()
                    .flex_none()
                    .gap_1()
                    .when(!self.thread.is_empty(), |bar| bar.child(panel::details_button(shows_details, cx).on_click(cx.listener(|this, _, window, cx| this.toggle_details(window, cx)))))
                    // While the panel is open, it has these.
                    .when(!has_panel && self.terminals.read(cx).may_look(cx), |bar| bar.child(panel::terminal_button(self.terminals.read(cx).in_drawer(cx), cx)))
                    .when(!has_panel && !self.thread.is_empty(), |bar| bar.child(panel::toggle_button(&self.panel, false, cx))),
            )
    }

    /// The thread's details: a card beside the conversation, or over it when there is no room.
    fn details(&self, area: Size<Pixels>, over: bool, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let scale = f32::from(window.rem_size()) / 16.;
        let room = area.height - px(2. * workspace::card::GAP);
        self.work.details.update(cx, |details, _| details.room = room);
        div()
            .absolute()
            .top(px(theme::TOPBAR_HEIGHT + if over { 0. } else { workspace::card::GAP }))
            .right(px(workspace::card::GAP))
            .w(px(workspace::card::WIDTH * scale))
            .occlude()
            .overflow_hidden()
            .rounded(px(16.))
            .border_1()
            .border_color(colors.border)
            .bg(colors.popover)
            .shadow_lg()
            .child(self.work.details.clone())
    }

    /// Says when what is shown is not live, and offers to connect.
    fn connection(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let known = self.model.read(cx).environment(&self.thread)?;
        let title = match &known.link {
            Link::Connected => return None,
            Link::Connecting | Link::Reconnecting(_) => format!("{} is reconnecting", known.label),
            Link::Unsupported => format!("{}: client not supported", known.label),
            _ => format!("{} is offline", known.label),
        };
        let has_copy = !self.model.read(cx).items(&self.thread).is_empty();
        let reason = match &known.link {
            Link::Reconnecting(reason) | Link::Failed(reason) if !reason.is_empty() => Some(reason.clone()),
            _ => None,
        };
        let text = [has_copy.then(|| "You are reading a saved copy.".into()), reason].into_iter().flatten().collect::<Vec<SharedString>>().join(" ");
        let (colors, live, id) = (cx.theme().colors, self.live.clone(), known.id.clone());
        let is_local = desktop::is_local(self.live.read(cx).via(&known.id).as_ref()) && matches!(known.link, Link::Failed(_));
        Some(
            h_flex()
                .id("connection")
                .role(Role::Alert)
                .aria_label(format!("{title}. {text}"))
                .w_full()
                .gap_3()
                .px_3()
                .py_2()
                .rounded(px(12.))
                .border_1()
                .border_color(colors.border)
                .bg(colors.popover)
                .text_sm()
                .child(v_flex().flex_1().min_w_0().child(div().font_weight(FontWeight::MEDIUM).child(title)).when(!text.is_empty(), |lines| lines.child(div().text_xs().text_color(colors.muted_foreground).child(text))))
                .when(is_local, |strip| strip.child(Button::new("server-details").ghost().small().label("Show details").on_click(cx.listener(|this, _, window, cx| desktop::details(&this.live, window, cx)))))
                .child(Button::new("retry-now").outline().small().label("Retry now").on_click(move |_, _, cx| live.read(cx).retry(&id))),
        )
    }

    /// What stands in for the conversation when there is none.
    fn empty(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let model = self.model.read(cx);
        let muted = cx.theme().muted_foreground;
        let words = |title: SharedString, text: SharedString| {
            v_flex().size_full().items_center().justify_center().gap_1().px_6().child(div().text_lg().font_weight(FontWeight::MEDIUM).child(title)).child(div().text_sm().text_color(muted).child(text)).into_any_element()
        };
        if !self.is_popped && self.live.read(cx).is_popped(&self.thread) {
            let buttons = h_flex()
                .gap_2()
                .pt_3()
                .child(Button::new("show-window").primary().small().label("Show window").on_click(cx.listener(|this, _, _, cx| _ = desktop::show(&this.thread, cx))))
                .child(Button::new("bring-back").outline().small().label("Bring back here").on_click(cx.listener(|this, _, _, cx| desktop::bring_back(&this.live, &this.thread, cx))));
            return Some(v_flex().size_full().bg(cx.theme().background).items_center().justify_center().child(div().text_lg().font_weight(FontWeight::MEDIUM).child("This thread is in its own window")).child(buttons).into_any_element());
        }
        // Nothing else is there to read while this computer's own server is on its way.
        let live = self.live.read(cx);
        if self.thread.is_empty()
            && model.environments.iter().all(|known| desktop::is_local(live.via(&known.id).as_ref()))
            && let Some(panel) = desktop::panel(&self.live, cx)
        {
            return Some(panel);
        }
        if model.environments.is_empty() {
            let form = v_flex()
                .w(px(420.))
                .gap_4()
                .child(v_flex().gap_1().child(div().text_lg().font_weight(FontWeight::MEDIUM).child("No computer connected")).child(div().text_sm().text_color(muted).child("Your agents run on your computer. Start rs3 there first.")))
                .child(self.adding.clone());
            return Some(h_flex().size_full().justify_center().px_6().child(form).into_any_element());
        }
        if self.thread.is_empty() {
            return Some(words("Pick a thread to continue".into(), "Select an existing thread or create a new one to get started.".into()));
        }
        let details = model.details(&self.thread)?;
        let connected = model.environment(&self.thread).is_some_and(|known| known.link == Link::Connected);
        match details.sync {
            Sync::Deleted => Some(words("This thread was deleted".into(), "Pick a thread to continue.".into())),
            _ if !model.items(&self.thread).is_empty() || model.contents.get(&self.thread).is_some_and(|content| !content.sending.is_empty()) => None,
            Sync::Live => Some(words("No messages yet".into(), "".into())),
            _ if !connected => Some(words("Not saved on this device".into(), "This thread loads once its environment is connected.".into())),
            _ => None,
        }
    }

    /// What a new thread shows above its message box, which stands in the middle until the first message.
    fn hero(&self, lane: Pixels, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let own = self.live.read(cx).project_of(&self.thread);
        let is_scratch = own.is_some_and(|own| self.model.read(cx).lists.get(split(&own).0).is_some_and(|list| list.projects.iter().any(|project| *project.key == *own && project.is_scratch)));
        let project = self.model.read(cx).thread(&self.thread).map(|thread| thread.project.clone()).unwrap_or_default();
        let has_scratch = self.scratch_environment(cx).is_some();
        let room = crate::titlebar::room(window);
        let (large, line) = (if room.width < px(640.) { px(24.) } else { px(30.) }, px(36.));
        let width = |text: &str, weight: FontWeight| {
            let run = TextRun { len: text.len(), font: Font { weight, ..font(cx.theme().font_family.clone()) }, color: colors.foreground, background_color: None, underline: None, strikethrough: None };
            window.text_system().shape_line(text.to_owned().into(), large, &[run], None).width()
        };
        const ASKS: &str = "What should we build in";
        let fits = room.width >= px(1024.) && width(ASKS, FontWeight::NORMAL) + width(&project, FontWeight::MEDIUM) + px(24.) <= lane;
        // Low windows keep the project alone.
        let is_low = room.height <= px(448.);
        let pick = |name: SharedString, size: Pixels, height: Pixels| {
            Button::new("pick-project")
                .ghost()
                .h(height)
                .px_1()
                .mx(px(-4.))
                .min_w_0()
                .max_w(lane)
                .flex_shrink(1.)
                .accessibility_label(format!("Project: {name}"))
                .tooltip("Choose another project")
                .child(div().min_w_0().truncate().text_size(size).line_height(height).font_weight(FontWeight::MEDIUM).text_color(colors.foreground).child(name))
                .on_click(|_, window, cx| crate::keys::run("action:new-thread-in", window, cx))
        };
        let words = |text: &'static str| div().flex_none().child(text);
        let heading = h_flex().id("hero").role(Role::Heading).aria_level(1).max_w_full().gap_2().justify_center().text_size(large).line_height(line);
        let heading = match (is_scratch, fits) {
            (true, _) => heading.child(words("What should we work on?")),
            (false, true) => heading.when(!is_low, |line| line.child(words(ASKS))).child(h_flex().min_w_0().child(pick(project, large, line)).when(!is_low, |name| name.child(words("?")))),
            (false, false) => heading.flex_col().when(!is_low, |lines| lines.child(words("What should we build?"))).child(pick(project, px(16.), px(24.))),
        };
        v_flex()
            .w_full()
            .flex_none()
            .items_center()
            .pb_4()
            .gap_2()
            .child(heading)
            .when(is_scratch, |lines| lines.child(pick("No project".into(), px(14.), px(24.))))
            .when(!is_scratch && has_scratch, |lines| {
                let words = div().text_sm().font_weight(FontWeight::MEDIUM).child("or start without a project");
                lines.child(Button::new("no-project").ghost().h(px(24.)).px_1().text_color(colors.muted_foreground).accessibility_label("Start without a project").child(words).on_click(|_, window, cx| crate::keys::run("chat.newWithoutProject", window, cx)))
            })
    }

    fn status(&self, cx: &App) -> &'static str {
        let model = self.model.read(cx);
        let connected = model.environment(&self.thread).is_some_and(|known| known.link == Link::Connected);
        match model.details(&self.thread) {
            Some(details) if connected && details.sync == Sync::Loading => "Loading thread",
            Some(details) if connected && details.sync == Sync::Live && details.active_run.is_some() => "Working",
            _ => "",
        }
    }
}

/// What lies over the dimmed window.
pub enum Modal {
    Settings(Entity<Settings>),
    Usage(Entity<forge::Usage>),
    Machines(Entity<Machines>),
}

/// What the request cards need from the window.
struct Host {
    shell: WeakEntity<Shell>,
    live: Entity<Live>,
}

impl requests::Host for Host {
    fn answer(&self, scope: &SharedString, answer: Answer, _: &mut Window, cx: &mut App) -> Task<Result<(), Option<SharedString>>> {
        self.live.update(cx, |live, cx| live.answer(scope, answer, cx))
    }

    fn set_aside(&self, scope: &SharedString, text: &str, _: &mut Window, cx: &mut App) {
        if let Some(composer) = desktop::composer(scope, cx) {
            composer.update(cx, |composer, cx| composer.restore(scope, text, cx));
        }
    }

    fn focus_message(&self, window: &mut Window, cx: &mut App) {
        let _ = self.shell.update(cx, |shell, cx| shell.composer.read(cx).input.clone().update(cx, |input, cx| input.focus(window, cx)));
    }

    fn open_thread(&self, scope: &SharedString, thread: &SharedString, window: &mut Window, cx: &mut App) {
        if let Some(key) = self.live.update(cx, |live, cx| live.show_child(scope, thread, cx)) {
            let _ = self.shell.update(cx, |shell, cx| shell.open_linked(scope, key, window, cx));
        }
    }

    fn open_link(&self, scope: &SharedString, url: &str, cx: &mut App) {
        self.live.update(cx, |live, cx| live.open_link(split(scope).0, url, cx));
    }

    fn move_card(&self, scope: &SharedString, request: &requests::MoveRequest, window: &mut Window, cx: &mut App) -> Option<AnyView> {
        let model = self.live.read(cx).model.clone();
        Some(cx.new(|cx| crate::moves::Ask::new(&self.live, &model, scope.clone(), request.clone(), window, cx)).into())
    }

    fn open_in_web(&self, scope: &SharedString, _: &mut Window, cx: &mut App) {
        if let Some(page) = self.live.read(cx).web_page(scope, cx) {
            cx.open_url(&page);
        }
    }
}

/// Marks notices, each with what it is about.
struct Told;

pub fn show(notice: &Notice, window: &mut Window, cx: &mut App) {
    // A second failed message must not replace the only copy of the first.
    let id = notice.copy.clone().or(notice.open.clone()).unwrap_or_else(|| notice.title.clone());
    let note = Notification::new().id1::<Told>(id).title(notice.title.clone()).message(notice.text.clone()).with_type(if notice.is_error { component::notification::NotificationType::Error } else { component::notification::NotificationType::Info }).autohide(notice.copy.is_none() && notice.open.is_none());
    let note = match (notice.copy.clone(), notice.open.clone()) {
        (Some(text), _) => note.action(move |_, _, _| {
            let text = text.to_string();
            Button::new("copy-message").small().outline().label("Copy").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
        }),
        (None, Some(thread)) => note.action(move |_, _, cx| {
            let (note, thread) = (cx.weak_entity(), thread.clone());
            Button::new("open-thread").small().outline().label("Open thread").on_click(move |_, window, cx| {
                palette::items::with_shell(window, cx, |shell, window, cx| shell.open(thread.clone(), window, cx));
                let _ = note.update(cx, |note, cx| note.dismiss(window, cx));
            })
        }),
        (None, None) => note,
    };
    window.push_notification(note, cx);
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let narrow = crate::titlebar::room(window).width < NARROW;
        let shown = self.sidebar_visible(window);
        // A reused view does not report its accessibility nodes again, so a screen reader would lose them.
        let cached = !window.is_a11y_active();
        // A dirty cached parent forces GPUI to redraw every nested row. Leave caching
        // to the rows while hovering, including the frame that clears the last hover.
        let pointer = window.is_window_hovered().then(|| window.mouse_position());
        let stationary = self.last_pointer == pointer;
        self.last_pointer = pointer;
        let sidebar_width = self.sidebar_width(window);
        let cache_sidebar = cached && stationary && pointer.is_none_or(|point| point.x >= crate::titlebar::area(window).left() + px(sidebar_width))
            && !self.sidebar.read(cx).search.focus_handle(cx).is_focused(window);
        let full = StyleRefinement::default().size_full();
        let area = self.area(window, cx);
        let has_page = self.forge.is_some();
        let has_details = !self.thread.is_empty() && !has_page && !self.panel.read(cx).is_maximized();
        let fits = has_details && self.details_fit(window, cx);
        let beside = fits && self.details_open;
        let over = has_details && !fits && self.details_over;
        let shows_details = beside || over || self.panel.read(cx).tabs().active().is_some_and(|tab| tab.kind == "subagents") && self.panel.read(cx).is_open();
        if shows_details != self.work.shows_details() {
            cx.defer_in(window, move |this, _, cx| this.work.visible(shows_details, cx));
        }
        let gutter = if crate::titlebar::room(window).width < px(640.) { 12. } else { 48. };
        // The conversation moves aside for the card, and is drawn anew when it does.
        let has_thread = self.model.read(cx).thread(&self.thread).is_some() && (self.is_popped || !self.live.read(cx).is_popped(&self.thread));
        // A first message on its way shows as part of its conversation.
        let is_sending = self.model.read(cx).contents.get(&self.thread).is_some_and(|content| !content.sending.is_empty());
        let is_draft = has_thread && self.is_draft() && !is_sending;
        let side = if beside { workspace::card::inset(area.width, gutter, f32::from(window.rem_size()) / 16.) } else { px(0.) };
        let below = self.terminals.read(cx).drawer_height(window, cx);
        let moved = self.timeline.update(cx, |timeline, _| timeline.set_side(side, below));
        let timeline = if cached && !moved { self.timeline.clone().cached(full).into_any_element() } else { self.timeline.clone().into_any_element() };
        let status = self.status(cx);
        let error = self.model.read(cx).details(&self.thread).and_then(|details| details.error.clone());
        let sidebar = Sidebar::element(&self.sidebar, cache_sidebar, cx);
        let edge = div()
            .id("sidebar-width")
            .role(Role::Splitter)
            .aria_label("Thread list width")
            .aria_orientation(Orientation::Vertical)
            .aria_numeric_value(sidebar_width.into())
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(-3.))
            .w(px(6.))
            .cursor_col_resize()
            .hover(|edge| edge.bg(colors.border))
            .on_drag(DragSidebar, |_, _, _, cx| cx.new(|_| Empty))
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| if event.click_count() == 2 { this.resize_sidebar(theme::SIDEBAR_WIDTH, cx) }));
        let panel = div().relative().h_full().flex_none().w(px(sidebar_width)).border_r_1().border_color(colors.sidebar_border).child(sidebar).when(!narrow, |panel| panel.child(deferred(edge)));
        let attachments = self.composer.read(cx).attachments.clone();
        // GPUI needs a height before reusing a view. The empty toolbar can wrap,
        // so remeasure on width changes and on panel or composer notifications.
        let composer = self.composer.read(cx);
        let draft = &composer.input.read(cx).draft;
        let composer = if cached && draft.is_empty() && draft.composing.is_none() && attachments.read(cx).is_empty() {
            let measured = self.empty_composer_height.clone();
            let layout = ComposerLayout { rem: window.rem_size(), width: area.width, sidebar: shown, side };
            if let Some((_, height)) = measured.get().filter(|(size, _)| *size == layout) {
                self.composer.clone().cached(StyleRefinement::default().w_full().h(height)).into_any_element()
            } else {
                div().w_full().on_children_prepainted(move |bounds, _, _| measured.set(bounds.first().map(|bounds| (layout, bounds.size.height)))).child(self.composer.clone()).into_any_element()
            }
        } else {
            self.composer.clone().into_any_element()
        };
        let composer = if self.runs_on_its_own(cx) {
            let model = self.model.read(cx).thread(&self.thread).map(|thread| thread.model.clone()).unwrap_or_default();
            let parent = self.live.read(cx).parent_of(&self.thread).filter(|_| !self.is_popped);
            let back = parent.map(|parent| Button::new("open-parent").ghost().small().icon(IconName::ArrowUpLeft).label("Open parent").on_click(cx.listener(move |this, _, window, cx| this.open(parent.clone(), window, cx))));
            let gutter = if area.width < px(640.) { 12. } else { 48. };
            div().w_full().px(px(gutter)).pb_4().child(crate::side::read_only(model, back, cx).w_full().max_w(px(theme::CONTENT_WIDTH)).mx_auto()).into_any_element()
        } else if let Some(closed) = crate::moves::closed(self.live.read(cx), &self.thread, cx) {
            div().w_full().px(px(gutter)).pb_4().child(div().w_full().max_w(px(theme::CONTENT_WIDTH)).mx_auto().child(closed)).into_any_element()
        } else {
            composer
        };
        let moving = crate::moves::notice(self, self.moving.is_some(), cx);
        let strips = v_flex().w_full().max_w(px(theme::CONTENT_WIDTH)).gap_2().children(moving).children(self.connection(cx)).children(self.work.render_strips(cx));
        let body = requests::keys(div(), &self.pane)
            .w_full().flex_1().min_h_0()
            .flex()
            .relative()
            .bg(colors.background)
            .text_color(colors.foreground)
            .font_family(cx.theme().font_family.clone())
            .on_action(cx.listener(|this, _: &files::PickFile, window, cx| Files::pick(&this.files, window, cx)))
            .on_action(cx.listener(|this, _: &files::SearchContents, window, cx| Files::search_contents(&this.files, window, cx)))
            .on_action(cx.listener(|this, _: &panel::ReopenTab, window, cx| {
                let threads: std::collections::HashSet<_> = this.model.read(cx).threads.iter().map(|thread| thread.id.clone()).collect();
                this.panel.update(cx, |panel, cx| panel.reopen(|thread| threads.contains(thread), window, cx));
            }))
            .on_action(cx.listener(|this, _: &ToggleDetails, window, cx| this.toggle_details(window, cx)))
            .on_action(cx.listener(Self::toggle_diff))
            .map(|root| Panel::keys(&self.panel, root))
            .on_drag_move::<DragSidebar>(cx.listener(|this, event: &DragMoveEvent<DragSidebar>, window, cx| {
                let width = f32::from(event.event.position.x - event.bounds.left());
                // Pulled well below its least width, the list goes away.
                if width < LEAST_SIDEBAR * 0.75 {
                    if this.sidebar_visible(window) { this.toggle_sidebar(window, cx) }
                } else {
                    if !this.sidebar_visible(window) { this.sidebar_shown = Some(true) }
                    this.resize_sidebar(width.clamp(LEAST_SIDEBAR, (f32::from(crate::titlebar::room(window).width) - LEAST_MAIN).max(LEAST_SIDEBAR)), cx);
                }
            }))
            .capture_key_down(cx.listener(|this, event, window, cx| this.keeper.press_quit(event, window, cx)))
            .on_key_up(|_, _, cx| keys::released(cx))
            .on_action(cx.listener(|this, action: &terminal::Toggle, window, cx| {
                if this.terminals.read(cx).is_open(cx) && !this.terminals.read(cx).in_drawer(cx) {
                    this.panel.update(cx, |panel, cx| panel.toggle(window, cx));
                } else {
                    this.terminals.update(cx, |terminals, cx| terminals.toggle(action, window, cx));
                }
            }))
            .map(|root| if shown && !narrow { root.child(panel) } else if shown {
                root.child(
                    deferred(
                        div()
                            .absolute()
                            .inset_0()
                            .occlude()
                            .bg(hsla(0., 0., 0., 0.4))
                            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                                this.sidebar_shown = None;
                                cx.notify();
                            }))
                            .child(panel.occlude()),
                    ),
                )
            } else { root })
            .child(if let Some(page) = &self.forge { page.update(cx, |page, _| page.is_alone = !shown); div().flex_1().min_w_0().h_full().child(page.clone()).into_any_element() } else {
                let main = v_flex()
                    .map(|main| if has_thread { drop_area(main, &attachments, cx) } else { main })
                    .id("main")
                    .role(Role::Main)
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .relative()
                    .child(self.header(window, cx))
                    .when(is_draft, |main| main.child({
                        // The message box starts a little above the middle, and near the end of a low window.
                        let above = if crate::titlebar::room(window).height <= px(544.) { area.height - px(192.) } else { area.height / 2. - px(80.) };
                        let lane = (area.width - side - px(2. * gutter)).min(px(theme::CONTENT_WIDTH));
                        v_flex().h(above.max(px(0.))).min_h_0().flex_shrink(1.).w_full().pl(px(gutter)).pr(px(gutter) + side).justify_end().overflow_hidden().child(self.hero(lane, window, cx))
                    }))
                    .when(!is_draft, |main| main.child(div().flex_1().min_h_0().relative().child(timeline).children(self.empty(cx).map(|empty| div().absolute().inset_0().occlude().child(empty)))))
                    .when(has_thread, |main| {
                        main.child(
                            div()
                                .id("status")
                                .pr(side)
                                .role(Role::Status)
                                .aria_label(status)
                                .when(!is_draft, |line| line.min_h(px(24.)))
                                .flex()
                                .justify_center()
                                .text_xs()
                                .text_color(colors.muted_foreground)
                                .map(|line| match error {
                                    Some(error) => line.text_color(colors.danger).child(error),
                                    None => line.when(!status.is_empty(), |line| line.child(status)),
                                }),
                        )
                        .child(
                            v_flex()
                                .flex_none()
                                .w_full()
                                .pr(side)
                                .when(is_draft, |stack| stack.flex_col_reverse())
                                .child(div().w_full().flex().justify_center().px(px(gutter)).when(!is_draft, |line| line.pb_2()).child(strips))
                                .child(v_flex().w_full().flex_none().child(self.pane.clone()).child(composer).child(self.work.bar.clone())),
                        )
                        .when(is_draft, |main| main.child(div().flex_1().min_h_0()))
                    })
                    .when(beside, |main| main.child(self.details(area, false, window, cx)))
                    .when(over, |main| {
                        let close = cx.listener(|this, _: &MouseDownEvent, window, cx| this.toggle_details(window, cx));
                        // Menus opened from the card lie above this, so choosing from one does not close it.
                        main.child(deferred(div().id("details-over").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, close).on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            this.toggle_details(window, cx);
                        })).child(div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(self.details(area, true, window, cx)))))
                    })
                    .when(self.terminals.read(cx).in_drawer(cx), |main| main.child(self.terminals.clone()));
                panel::beside(&self.panel, main.into_any_element(), window, cx)
            })
            .child(div().absolute().top(px(56.)).right_4().child(self.work.projects.clone()))
            .children(self.render_modal(window, cx))
            .children(crate::titlebar::controls(window, cx.listener(|this, _, window, cx| this.close(window, cx))))
            .when(self.palette.read(cx).is_open(), |root| root.child(deferred(self.palette.clone()).with_priority(1)));
        let (menu_bar, touched, typed) = (self.menu_bar.clone(), self.menu_bar.clone(), self.menu_bar.clone());
        desktop::actions(div(), cx)
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.background)
            .text_color(colors.foreground)
            .font_family(cx.theme().font_family.clone())
            .on_modifiers_changed(move |event, window, cx| menu_bar.update(cx, |bar, cx| bar.modifiers(event, window, cx)))
            .capture_any_mouse_down(move |_, _, cx| touched.update(cx, |bar, _| bar.other_input()))
            .capture_key_down(move |_, _, cx| typed.update(cx, |bar, _| bar.other_input()))
            .child(self.menu_bar.clone())
            .child(body)
    }
}
