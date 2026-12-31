//! A second conversation in the window: a side chat or a subagent as a tab beside its parent. It has
//! a timeline, message box, pickers and request cards of its own, and lives only while it is shown.
mod window;
pub use window::{register, surface};

use crate::{
    app::Shell,
    attachments::{Attachments, drop_area},
    composer::{Composer, Request},
    diffs::revert,
    files::Files,
    live::{Live, Notice, Offer, SideKind},
    model::{Change, Model, Sync, split},
    panel::TabView,
    requests::{self, Answer, Pane, Pickers},
    timeline::{self, Timeline, time},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{PopupMenu, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::{panel::Surface, workspace::relations};
use std::time::Duration;

/// What a shortcut or a command acts on.
pub struct Conversation {
    pub thread: SharedString,
    pub timeline: Entity<Timeline>,
    pub composer: Entity<Composer>,
    pub pickers: Entity<Pickers>,
}

pub struct Side {
    shell: WeakEntity<Shell>,
    live: Entity<Live>,
    model: Entity<Model>,
    parent: SharedString,
    pub thread: SharedString,
    pub timeline: Entity<Timeline>,
    pub composer: Entity<Composer>,
    pub pickers: Entity<Pickers>,
    pub pane: Entity<Pane>,
    offer: Option<Offer>,
    focus: FocusHandle,
    /// The palette's, which acts on the conversation it was opened from.
    palette: FocusHandle,
    was_last: bool,
    ticking: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// The one side conversation on screen. Only the main window has tabs with one.
struct Shown(WeakEntity<Side>);

impl Global for Shown {}

pub fn shown(cx: &App) -> Option<Entity<Side>> {
    cx.try_global::<Shown>()?.0.upgrade()
}

/// The message box of a thread that a tab shows.
pub fn composer(thread: &str, cx: &App) -> Option<Entity<Composer>> {
    let side = shown(cx)?;
    let side = side.read(cx);
    (side.thread == thread).then(|| side.composer.clone())
}

/// The side conversation, if the keyboard is in it or was before the palette took it.
pub fn focused(window: &Window, cx: &App) -> Option<Entity<Side>> {
    let side = shown(cx)?;
    let held = side.read(cx);
    (held.focus.contains_focused(window, cx) || held.was_last && held.palette.contains_focused(window, cx)).then_some(side)
}

/// What the request cards need from the tab.
struct Host {
    side: WeakEntity<Side>,
    shell: WeakEntity<Shell>,
    live: Entity<Live>,
}

impl requests::Host for Host {
    fn answer(&self, scope: &SharedString, answer: Answer, _: &mut Window, cx: &mut App) -> Task<Result<(), Option<SharedString>>> {
        self.live.update(cx, |live, cx| live.answer(scope, answer, cx))
    }

    fn set_aside(&self, scope: &SharedString, text: &str, _: &mut Window, cx: &mut App) {
        if let Some(composer) = crate::desktop::composer(scope, cx) {
            composer.update(cx, |composer, cx| composer.restore(scope, text, cx));
        }
    }

    fn focus_message(&self, window: &mut Window, cx: &mut App) {
        let _ = self.side.update(cx, |side, cx| side.focus_message(window, cx));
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

impl Side {
    pub fn new(shell: &Entity<Shell>, parent: SharedString, thread: SharedString, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (live, model, palette) = {
            let shell = shell.read(cx);
            (shell.live.clone(), shell.model.clone(), shell.palette.read(cx).input.focus_handle(cx))
        };
        let shell = shell.downgrade();
        live.update(cx, |live, cx| live.show_beside(&thread, cx));
        let attachments = cx.new(|cx| Attachments::new(model.clone(), live.clone(), cx));
        let timeline = cx.new(|cx| Timeline::new(model.clone(), live.clone(), attachments.clone(), window, cx));
        let pickers = cx.new(|cx| Pickers::new(window, cx));
        let composer = cx.new(|cx| Composer::new(model.clone(), pickers.clone(), attachments, window, cx));
        let host = Host { side: cx.weak_entity(), shell: shell.clone(), live: live.clone() };
        let pane = cx.new(|_| Pane::new(host));
        timeline.update(cx, |timeline, cx| {
            timeline.is_narrow = true;
            timeline.open(thread.clone(), window, cx);
        });
        composer.update(cx, |composer, cx| {
            composer.is_narrow = true;
            composer.begin(thread.clone(), cx);
        });
        pane.update(cx, |pane, _| pane.is_narrow = true);
        // What is unsent moves here, and back when the tab goes.
        if let Some(owner) = crate::desktop::composer(&thread, cx) {
            owner.update(cx, |owner, cx| owner.hand_over(&thread, &composer, cx));
        }
        cx.set_global(Shown(cx.weak_entity()));
        cx.on_release(|this, cx| {
            let to = crate::desktop::composer(&this.thread, cx);
            if let Some(to) = to {
                this.composer.update(cx, |composer, cx| composer.hand_over(&this.thread, &to, cx));
            }
            if composer_of_other(this, cx) { return; }
            this.live.update(cx, |live, cx| live.leave_beside(&this.thread, cx));
        })
        .detach();
        let focus = cx.focus_handle();
        let input = composer.read(cx).input.read(cx).focus.clone();
        let subscriptions = vec![
            cx.subscribe_in(&timeline, window, Self::hear_timeline),
            cx.subscribe_in(&composer, window, |this, _, request, window, cx| match request {
                Request::Prepare(_) => this.composer.update(cx, |composer, cx| composer.send_ready(false, cx)),
                Request::Send { thread, text, files, mode } => this.live.update(cx, |live, cx| live.send(thread.clone(), text.clone(), files.clone(), *mode, cx)),
                Request::Refused(reason) => this.live.update(cx, |live, cx| live.notify(Notice::error("Message not sent", reason.clone()), cx)),
                Request::Stop(thread) => this.live.update(cx, |live, cx| live.stop(thread, cx)),
                Request::Show(quote) => this.show_quote(quote, window, cx),
            }),
            cx.subscribe(&pickers, |this, _, picked: &requests::Picked, cx| this.live.update(cx, |live, cx| live.pick(&this.thread, picked.clone(), cx))),
            cx.subscribe(&pickers, |this, _, favorite: &requests::Favorite, cx| this.live.update(cx, |live, cx| live.favor(&this.thread, favorite, cx))),
            cx.observe(&composer, |this, _, cx| drop(this.shell.update(cx, |shell, cx| shell.keeper.note_draft(cx)))),
            cx.observe(&live, |_, _, cx| cx.notify()),
            cx.subscribe_in(&model, window, |this, _, change, window, cx| match change {
                Change::Items { .. } => {}
                Change::Details(thread) if *thread != this.thread && *thread != this.parent => {}
                change => {
                    if matches!(change, Change::Details(thread) if *thread == this.thread) {
                        this.live.update(cx, |live, cx| live.refresh_row(&this.thread, cx));
                        this.note_rewinds(cx);
                    }
                    this.show_requests(window, cx);
                    cx.notify();
                }
            }),
            cx.on_focus(&focus, window, |this, window, cx| this.focus_message(window, cx)),
            cx.on_focus_in(&focus, window, |this, _, _| this.was_last = true),
            cx.on_focus_in(&input, window, |this, _, cx| this.live.update(cx, |live, cx| live.offer_files(&this.thread, cx))),
        ];
        let mut this = Self { shell, live, model, parent, thread, timeline, composer, pickers, pane, offer: None, focus, palette, was_last: false, ticking: None, _subscriptions: subscriptions };
        this.note_rewinds(cx);
        this.show_requests(window, cx);
        this
    }

    /// Commands go to the window's own conversation again.
    pub fn is_left(&mut self) {
        self.was_last = false;
    }

    pub fn conversation(&self) -> Conversation {
        Conversation { thread: self.thread.clone(), timeline: self.timeline.clone(), composer: self.composer.clone(), pickers: self.pickers.clone() }
    }

    fn focus_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.takes_messages(cx) {
            self.composer.read(cx).input.clone().update(cx, |input, cx| input.focus(window, cx));
        } else {
            self.timeline.read(cx).focus.clone().focus(window, cx);
        }
    }

    fn kind(&self, cx: &App) -> SideKind {
        self.live.read(cx).side_kind(&self.thread).unwrap_or(SideKind::Subagent)
    }

    fn takes_messages(&self, cx: &App) -> bool {
        !self.live.read(cx).is_popped(&self.thread) && !self.is_gone(cx) && self.kind(cx) != SideKind::Provider
    }

    fn is_gone(&self, cx: &App) -> bool {
        self.model.read(cx).details(&self.thread).is_some_and(|details| details.sync == Sync::Deleted)
    }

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

    fn note_rewinds(&mut self, cx: &mut Context<Self>) {
        let ids = self.live.read(cx).rewinds(&self.thread).into_iter().flatten().collect();
        self.timeline.update(cx, |timeline, cx| if timeline.rewinds != ids {
            timeline.rewinds = ids;
            cx.notify();
        });
    }

    fn hear_timeline(&mut self, _: &Entity<Timeline>, event: &timeline::Event, window: &mut Window, cx: &mut Context<Self>) {
        let thread = self.thread.clone();
        match event {
            timeline::Event::Typed(text) => {
                if !self.pane.update(cx, |pane, cx| pane.typed(text, window, cx)) && self.takes_messages(cx) {
                    self.composer.update(cx, |composer, cx| composer.typed(text, window, cx));
                }
            }
            timeline::Event::EditQueued(run) => self.composer.update(cx, |composer, cx| composer.edit_queued(run, window, cx)),
            timeline::Event::CancelQueued => self.composer.update(cx, |composer, cx| composer.cancel_edit(window, cx)),
            timeline::Event::Cite(quote) => self.composer.update(cx, |composer, cx| composer.cite(quote.clone(), window, cx)),
            timeline::Event::Show(quote) => self.show_quote(quote, window, cx),
            timeline::Event::Reply(record) => {
                let (shell, record) = (self.shell.clone(), record.clone());
                window.defer(cx, move |window, cx| _ = shell.update(cx, |shell, cx| shell.reply(&thread, &record, window, cx)));
            }
            timeline::Event::OpenDiff(item) => _ = self.shell.update(cx, |shell, cx| shell.show_diff_of(&thread, item, window, cx)),
            timeline::Event::OpenItem(item) => {
                if let Some(files) = self.shell.upgrade().map(|shell| shell.read(cx).files.clone()) {
                    Files::open_item(&files, &thread, split(&thread).1, item, window, cx);
                }
            }
            timeline::Event::OpenPage(path) => {
                if let Some(files) = self.shell.upgrade().map(|shell| shell.read(cx).files.clone()) {
                    Files::open_page(&files, &thread, path, window, cx);
                }
            }
            timeline::Event::Open(target) => {
                let (shell, target) = (self.shell.clone(), target.clone());
                window.defer(cx, move |window, cx| _ = shell.update(cx, |shell, cx| shell.open_linked(&thread, target, window, cx)));
            }
            timeline::Event::EditFrom(message) => {
                let timeline = self.timeline.downgrade();
                revert::confirm(self.live.clone(), thread, message, window, cx, move |step, window, cx| {
                    let _ = timeline.update(cx, |timeline, cx| {
                        timeline.rewinding = matches!(step, revert::Step::Started);
                        cx.notify();
                    });
                    revert::give_back(step, window, cx);
                });
            }
        }
    }

    fn show_quote(&self, quote: &rs3_core::cite::Citation, window: &mut Window, cx: &mut Context<Self>) {
        let (shell, quote) = (self.shell.clone(), quote.clone());
        window.defer(cx, move |window, cx| _ = shell.update(cx, |shell, cx| shell.show_quote(&quote, window, cx)));
    }

    /// Draws again at the next full second while a subagent's time grows.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.ticking.is_none() {
            self.ticking = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = this.update(cx, |this, cx| {
                    this.ticking = None;
                    cx.notify();
                });
            }));
        }
    }

    fn icon_button(id: &'static str, icon: IconName, label: &'static str, cx: &App) -> Button {
        Button::new(id).ghost().xsmall().icon(Icon::new(icon).text_color(cx.theme().muted_foreground)).accessibility_label(label).tooltip(label)
    }

    fn header(&mut self, title: SharedString, kind: SideKind, cx: &mut Context<Self>) -> impl IntoElement {
        let (colors, key) = (cx.theme().colors, self.thread.clone());
        let is_chat = kind == SideKind::Chat;
        let is_popped = self.live.read(cx).is_popped(&key);
        let may = self.live.read(cx).may_operate(&key);
        // Not from inside this view, which the window may look at.
        let to_shell = |act: fn(&mut Shell, &SharedString, &SharedString, &mut Window, &mut Context<Shell>)| {
            let (shell, parent, thread) = (self.shell.clone(), self.parent.clone(), self.thread.clone());
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| _ = shell.update(cx, |shell, cx| act(shell, &parent, &thread, window, cx))
        };
        let line = h_flex().id("side-header").flex_none().h(px(36.)).gap_1().pl(px(if is_chat { 12. } else { 8. })).pr_1().border_b_1().border_color(colors.border);
        let heading = div().id("side-title").role(Role::Heading).aria_level(2).aria_label(title.clone()).flex_1().min_w_0().truncate().text_xs().font_weight(FontWeight::MEDIUM).child(title);
        let main = (!is_popped && !self.is_gone(cx)).then(|| Self::icon_button("open-in-main", IconName::ArrowUpRight, "Open in main view", cx).on_click(to_shell(|shell, _, thread, window, cx| shell.open_in_main(thread, window, cx))));
        let close = |label| Self::icon_button("close-side", IconName::Close, label, cx).on_click(to_shell(|shell, parent, thread, window, cx| shell.close_beside(parent, thread, window, cx)));
        if is_chat {
            let can_add = self.live.read(cx).has_messages(&key);
            let add = Button::new("add-to-chat").ghost().xsmall().label("Add to chat").disabled(!can_add);
            let add = add.tooltip(if can_add { "Adds this side chat to the main thread's next message." } else { "Available after the first message." });
            return line
                .child(heading)
                .child(add.on_click(to_shell(|shell, _, thread, window, cx| shell.add_to_chat(thread, window, cx))))
                .children(main)
                .child(Self::icon_button("delete-side", IconName::Trash, "Delete side chat", cx).disabled(!may || self.is_gone(cx)).on_click(to_shell(|shell, parent, thread, window, cx| shell.delete_side_chat(parent, thread, window, cx))))
                .child(close("Close side chat"));
        }
        let state = self.live.read(cx).agent_state(&self.parent, &key);
        let can_stop = self.live.read(cx).can_stop_agent(&self.parent, &key);
        let ticks = state.as_ref().is_some_and(|(status, started, _)| relations::is_active(status) && started.is_some());
        let status = state.map(|(status, started, ended)| {
            let is_active = relations::is_active(&status);
            let took = started.and_then(|started| if is_active { Some(crate::model::now() - started) } else { ended.map(|ended| ended - started) });
            let color = if is_active { colors.info } else if status == "failed" { colors.danger } else { colors.muted_foreground };
            let label = relations::status_label(Some(&status));
            h_flex().id("side-status").role(Role::Status).aria_label(label).flex_none().gap_1().text_xs().text_color(colors.muted_foreground).child(div().text_color(color).child(label)).children(took.map(|took| format!("· {}", time::running(took))))
        });
        let line = line.child(Self::icon_button("back-to-subagents", IconName::ArrowLeft, "Back to subagents", cx).on_click(to_shell(|shell, _, _, window, cx| shell.show_beside(Surface::single("subagents"), window, cx))))
            .child(Icon::new(IconName::Bot).size(px(14.)).flex_none().text_color(colors.muted_foreground))
            .child(heading)
            .children(status)
            .when(can_stop, |line| line.child(Self::icon_button("stop-side", IconName::Square, "Stop subagent", cx).icon(Icon::new(IconName::Square).text_color(colors.danger)).on_click(cx.listener(|this, _, _, cx| {
                this.live.update(cx, |live, cx| live.stop_agent(&this.parent, &this.thread, cx));
            }))))
            .children(main)
            .child(close("Close"));
        if ticks { self.tick(cx); }
        line
    }
}

/// Stands where the message box would for a subagent its provider runs.
pub fn read_only(model: SharedString, open_parent: Option<Button>, cx: &App) -> Stateful<Div> {
    let colors = cx.theme().colors;
    h_flex()
        .id("read-only")
        .role(Role::Status)
        .aria_label(format!("{model} subagent. Runs on its own"))
        .flex_none()
        .min_h(px(48.))
        .gap_2()
        .px_4()
        .rounded(px(16.))
        .border_1()
        .border_color(colors.border)
        .text_sm()
        .child(Icon::new(IconName::Bot).size_4().flex_none())
        .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(model))
        .child(div().flex_none().text_color(colors.muted_foreground).child("Runs on its own"))
        .children(open_parent)
}

/// Whether another tab view shows the same thread by now.
fn composer_of_other(this: &Side, cx: &App) -> bool {
    shown(cx).is_some_and(|side| side.read(cx).thread == this.thread)
}

impl Focusable for Side {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TabView for Side {
    fn title(&self, cx: &App) -> SharedString {
        window::title(self.live.read(cx), &self.parent, &self.thread).0
    }

    fn icon(&self, cx: &App) -> Icon {
        window::icon(self.kind(cx))
    }

    fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.timeline.update(cx, |timeline, cx| timeline.open_find(window, cx));
    }

    fn add_menu_items(&self, menu: PopupMenu, _: &App) -> PopupMenu {
        let (shell, thread) = (self.shell.clone(), self.thread.clone());
        menu.item(PopupMenuItem::new("Open in main view").on_click(move |_, window, cx| _ = shell.update(cx, |shell, cx| shell.open_in_main(&thread, window, cx))))
    }
}

impl Render for Side {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (colors, kind) = (cx.theme().colors, self.kind(cx));
        let title = TabView::title(self, cx);
        let header = self.header(title, kind, cx).into_any_element();
        let model = self.model.read(cx);
        let details = model.details(&self.thread);
        let has_items = !model.items(&self.thread).is_empty() || model.contents.get(&self.thread).is_some_and(|content| !content.sending.is_empty());
        let is_connected = model.environment(&self.thread).is_some_and(|known| known.link == crate::model::Link::Connected);
        let (status, error) = match details {
            Some(details) if is_connected && details.sync == Sync::Loading => ("Loading thread", details.error.clone()),
            Some(details) if is_connected && details.sync == Sync::Live && details.active_run.is_some() => ("Working", details.error.clone()),
            details => ("", details.and_then(|details| details.error.clone())),
        };
        let words = |text: &'static str| div().size_full().flex().items_center().justify_center().p_3().text_xs().text_color(colors.muted_foreground).child(text).into_any_element();
        let body = if self.live.read(cx).is_popped(&self.thread) {
            let buttons = h_flex()
                .gap_2()
                .child(Button::new("side-bring-back").outline().small().label("Bring back here").on_click(cx.listener(|this, _, _, cx| crate::desktop::bring_back(&this.live, &this.thread, cx))))
                .child(Button::new("side-show-window").primary().small().label("Show window").on_click(cx.listener(|this, _, _, cx| _ = crate::desktop::show(&this.thread, cx))));
            v_flex().flex_1().items_center().justify_center().gap_3().text_sm().child("This thread is in its own window").child(buttons)
        } else if self.is_gone(cx) {
            v_flex().flex_1().child(words(if kind == SideKind::Chat { "This side chat was deleted." } else { "This thread is no longer available." }))
        } else {
            let timeline = if window.is_a11y_active() { self.timeline.clone().into_any_element() } else { self.timeline.clone().cached(StyleRefinement::default().size_full()).into_any_element() };
            let empty = (!has_items && details.is_some_and(|details| details.sync == Sync::Live)).then(|| div().absolute().inset_0().child(words("No messages yet")));
            let line = div()
                .id("side-working")
                .role(Role::Status)
                .aria_label(status)
                .flex_none()
                .min_h(px(24.))
                .px_3()
                .flex()
                .justify_center()
                .text_xs()
                .text_color(colors.muted_foreground)
                .map(|line| match error {
                    Some(error) => line.text_color(colors.danger).child(error),
                    None => line.child(status),
                });
            let attachments = self.composer.read(cx).attachments.clone();
            let takes_messages = self.takes_messages(cx);
            let area = v_flex().flex_1().min_h_0().relative();
            let area = if takes_messages { drop_area(area, &attachments, cx) } else { area };
            area.child(div().flex_1().min_h_0().relative().child(timeline).children(empty))
                .child(line)
                .child(self.pane.clone())
                .child(if takes_messages { self.composer.clone().into_any_element() } else { {
                    let model = self.model.read(cx).thread(&self.thread).map(|thread| thread.model.clone()).unwrap_or_default();
                    read_only(model, None, cx).mx_3().mb_3().into_any_element()
                } })
        };
        requests::keys(div(), &self.pane)
            .key_context("SideChat")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.background)
            .text_color(colors.foreground)
            .child(header)
            .child(body)
    }
}
