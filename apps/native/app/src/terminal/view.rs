//! A thread's terminals: the ones on screen, their list and their buttons. It fills the drawer below the
//! conversation, or a tab beside it.
use super::{Close, New, Next, Previous, Rename, Restart, Split, SplitVertical, Terminals, Toggle, surface::Surface};
use crate::model::split as key;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        dialog::{DialogAction, DialogButtonProps, DialogClose, DialogFooter},
        h_flex,
        input::{Input, InputState},
        menu::{ContextMenuExt as _, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::terminal::layout::{Layout, MOST_PER_GROUP, Split as Direction};
use std::cell::Cell;

const LEAST_HEIGHT: Pixels = px(180.);
const MOST_SHARE: f32 = 0.75;
const LIST_WIDTH: Pixels = px(144.);

pub enum Event {
    /// The terminals were hidden while one had the focus.
    Left,
}

pub struct View {
    pub store: Entity<Terminals>,
    pub(super) thread: SharedString,
    pub(super) panes: Vec<Entity<Surface>>,
    focus: FocusHandle,
    /// Fills a tab, and has neither a height of its own nor a button to hide it.
    in_panel: bool,
    /// Where a drag of the upper edge started, and the height it has now.
    drag: Option<(Pixels, Pixels, Pixels)>,
    wants_focus: bool,
    _subscription: Subscription,
}

impl EventEmitter<Event> for View {}

impl Focusable for View {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.active(cx).map_or_else(|| self.focus.clone(), |surface| surface.read(cx).focus.clone())
    }
}

impl View {
    pub fn new(store: Entity<Terminals>, in_panel: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe_in(&store, window, |this, _, window, cx| this.sync(window, cx));
        Self { store, thread: "".into(), panes: vec![], focus: cx.focus_handle(), in_panel, drag: None, wants_focus: false, _subscription: subscription }
    }

    /// For the tab that holds it.
    #[allow(dead_code)]
    pub fn title(&self, cx: &App) -> SharedString {
        let store = self.store.read(cx);
        let layout = store.layout(&self.thread);
        if layout.active.is_empty() { "Terminal".into() } else { store.label(&self.thread, &layout.active) }
    }

    #[allow(dead_code)]
    pub fn icon(&self) -> Icon {
        Icon::new(IconName::SquareTerminal)
    }

    pub fn open(&mut self, thread: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.thread = thread;
        self.sync(window, cx);
    }

    pub(super) fn layout(&self, cx: &App) -> Layout {
        self.store.read(cx).layout(&self.thread)
    }

    pub fn is_open(&self, cx: &App) -> bool {
        !self.thread.is_empty() && (self.in_panel || self.layout(cx).is_open)
    }

    pub fn in_drawer(&self, cx: &App) -> bool {
        !self.in_panel && self.is_open(cx)
    }

    /// What the drawer takes from the window, or nothing while it is away.
    pub fn drawer_height(&self, window: &Window, cx: &App) -> Pixels {
        if self.in_drawer(cx) { self.height(&self.layout(cx), window) } else { px(0.) }
    }

    pub fn place(&mut self, in_panel: bool, window: &mut Window, cx: &mut Context<Self>) {
        if in_panel == self.in_panel {
            return;
        }
        self.in_panel = in_panel;
        if !self.thread.is_empty() && in_panel != self.layout(cx).is_open {
            self.act(cx, |store, thread, cx| store.set_open(thread, in_panel, cx));
        }
        self.sync(window, cx);
    }

    pub fn may_look(&self, cx: &App) -> bool {
        self.store.read(cx).may_look(&self.thread, cx)
    }

    /// Attaches what is on screen and lets go of the rest.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = match self.is_open(cx) {
            true => self.layout(cx).shown().map(|group| group.terminal_ids.clone()).unwrap_or_default(),
            false => vec![],
        };
        let (thread, had_focus) = (self.thread.clone(), self.focus.contains_focused(window, cx));
        // The store tells its observers, of which this is one, only of what others change.
        self.panes = self.store.update(cx, |store, cx| {
            if !thread.is_empty() {
                store.follow(&thread, cx);
            }
            store.show(&thread, &ids, window, cx)
        });
        let is_inside = self.panes.iter().any(|pane| pane.read(cx).area.contains_focused(window, cx));
        // A terminal that starts again gets the focus once it is back.
        let active = self.layout(cx).active;
        let is_ready = ids.is_empty() || self.panes.iter().any(|pane| pane.read(cx).id == active);
        if is_ready && std::mem::take(&mut self.wants_focus) || had_focus && !is_inside {
            match self.active(cx) {
                Some(surface) => surface.read(cx).focus.clone().focus(window, cx),
                None if self.is_open(cx) => self.focus.focus(window, cx),
                None => cx.emit(Event::Left),
            }
        }
        cx.notify();
    }

    fn active(&self, cx: &App) -> Option<Entity<Surface>> {
        let active = self.layout(cx).active;
        self.panes.iter().find(|pane| pane.read(cx).id == active).or(self.panes.first()).cloned()
    }

    #[cfg(feature = "bench")]
    pub fn layout_json(&self, cx: &App) -> serde_json::Value {
        let layout = self.layout(cx);
        let labels: Vec<_> = layout.terminal_ids.iter().map(|id| self.store.read(cx).label(&self.thread, id).to_string()).collect();
        serde_json::json!({ "groups": layout.groups, "active": layout.active, "labels": labels, "panes": self.panes.len() })
    }

    #[cfg(feature = "bench")]
    pub fn active_surface(&self, cx: &App) -> Option<Entity<Surface>> {
        self.active(cx)
    }

    /// Opens or hides the terminals, and moves the focus with them.
    pub fn toggle(&mut self, _: &Toggle, window: &mut Window, cx: &mut Context<Self>) {
        let open = !self.layout(cx).is_open;
        if self.thread.is_empty() || open && !self.may_look(cx) {
            return;
        }
        self.wants_focus = true;
        self.act(cx, |store, thread, cx| store.set_open(thread, open, cx));
        self.sync(window, cx);
    }

    fn act(&self, cx: &mut Context<Self>, act: impl FnOnce(&mut Terminals, &SharedString, &mut Context<Terminals>)) {
        let thread = self.thread.clone();
        self.store.update(cx, |store, cx| act(store, &thread, cx));
    }

    fn split(&mut self, direction: Direction, cx: &mut Context<Self>) {
        self.wants_focus = true;
        self.act(cx, |store, thread, cx| store.split(thread, direction, cx));
    }

    fn launch(&mut self, cx: &mut Context<Self>) {
        self.wants_focus = true;
        self.act(cx, |store, thread, cx| drop(store.launch(thread, Layout::add, cx)));
    }

    fn activate(&mut self, id: &str, cx: &mut Context<Self>) {
        self.wants_focus = true;
        self.act(cx, |store, thread, cx| store.change(thread, |thread| thread.layout.activate(id), cx));
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(id) = self.layout(cx).beside(forward).map(str::to_owned) {
            self.activate(&id, cx);
        }
    }

    fn confirm(&mut self, question: String, action: &'static str, window: &mut Window, cx: &mut Context<Self>, then: impl Fn(&mut Self, &mut Context<Self>) + 'static) {
        let (view, then) = (cx.entity(), std::rc::Rc::new(then));
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, then) = (view.clone(), then.clone());
            dialog.title(question.clone()).description("This stops the running process and clears its history.").ok_text(action).ok_variant(ButtonVariant::Danger).show_cancel(true).on_ok(move |_, _, cx| {
                view.update(cx, |this, cx| then(this, cx));
                true
            })
        });
    }

    fn close(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if id.is_empty() || !self.store.read(cx).may_operate(&self.thread, cx) {
            return;
        }
        if crate::preferences::get(cx).client.get("confirmTerminalClose").and_then(serde_json::Value::as_bool) == Some(false) {
            self.wants_focus = true;
            return self.act(cx, |store, thread, cx| store.close(thread, &id, cx));
        }
        let label = self.store.read(cx).label(&self.thread, &id);
        self.confirm(format!("Close terminal \"{label}\"?"), "Close Terminal", window, cx, move |this, cx| {
            this.wants_focus = true;
            this.act(cx, |store, thread, cx| store.close(thread, &id, cx));
        });
    }

    fn restart(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if id.is_empty() || !self.store.read(cx).may_operate(&self.thread, cx) {
            return;
        }
        let label = self.store.read(cx).label(&self.thread, &id);
        self.confirm(format!("Restart terminal \"{label}\"?"), "Restart Terminal", window, cx, move |this, cx| {
            this.wants_focus = true;
            this.act(cx, |store, thread, cx| store.restart(thread, &id, cx));
        });
    }

    fn rename(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if id.is_empty() {
            return;
        }
        let (label, thread, store) = (self.store.read(cx).label(&self.thread, &id), self.thread.clone(), self.store.clone());
        let input = cx.new(|cx| InputState::new(window, cx).default_value(label));
        let starts = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if starts.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let (store, thread, id, value) = (store.clone(), thread.clone(), id.clone(), input.clone());
            let footer = DialogFooter::new().child(DialogClose::new().child(Button::new("cancel").outline().label("Cancel"))).child(DialogAction::new().child(Button::new("rename").primary().label("Rename")));
            dialog
                .title("Rename terminal")
                .w(px(420.))
                .child(v_flex().gap_2().child(Input::new(&input).aria_label("Terminal name")).child(div().text_xs().text_color(cx.theme().muted_foreground).child("Only this device shows the name. Clear it to show the running program again.")))
                .footer(footer)
                .button_props(DialogButtonProps::default().ok_text("Rename").show_cancel(true))
                .on_ok(move |_, _, cx| {
                    let name = value.read(cx).value().to_string();
                    store.update(cx, |store, cx| store.rename(&thread, &id, &name, cx));
                    true
                })
        });
    }

    fn height(&self, layout: &Layout, window: &Window) -> Pixels {
        let height = self.drag.map_or(px(layout.height), |(_, _, height)| height);
        height.min(crate::titlebar::room(window).height * MOST_SHARE).max(LEAST_HEIGHT)
    }

    fn edge(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        div()
            .id("terminal-edge")
            .absolute()
            .top(px(-1.))
            .left_0()
            .right_0()
            .h(px(7.))
            .cursor_row_resize()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                let height = crate::titlebar::area(window).bottom() - event.position.y;
                this.drag = Some((event.position.y, height, height));
                cx.stop_propagation();
                cx.notify();
            }))
            .child(canvas(|_, _, _| {}, move |_, _, window, cx| {
                if view.read(cx).drag.is_none() {
                    return;
                }
                let moved = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        moved.update(cx, |this, cx| {
                            if let Some((from, start, height)) = &mut this.drag {
                                *height = *start + *from - event.position.y;
                                cx.notify();
                            }
                        });
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        view.update(cx, |this, cx| {
                            let height = this.height(&this.layout(cx), window);
                            if let Some((_, start, _)) = this.drag.take()
                                && start != height
                            {
                                this.act(cx, |store, thread, cx| store.change(thread, |thread| thread.layout.set_height(height.into()), cx));
                            }
                            cx.notify();
                        });
                    }
                });
            }))
    }

    fn buttons(&self, layout: &Layout, cx: &mut Context<Self>) -> Vec<Button> {
        let may_operate = self.store.read(cx).may_operate(&self.thread, cx);
        let (is_full, has_any) = (layout.is_full(), !layout.terminal_ids.is_empty());
        let button = |id: &'static str, icon: IconName, label: String, command: &str| Button::new(id).ghost().xsmall().icon(Icon::new(icon).size(px(13.))).accessibility_label(label.clone()).tooltip(crate::keys::hint(&label, command, cx));
        let split = |direction| if is_full { format!("Split Terminal {direction} (max {MOST_PER_GROUP} per group)") } else { format!("Split Terminal {direction}") };
        let mut buttons = vec![];
        if has_any {
            buttons.push(button("terminal-split", IconName::SquareSplitHorizontal, split("Horizontally"), "terminal.split").disabled(!may_operate || is_full).on_click(cx.listener(|this, _, _, cx| this.split(Direction::Horizontal, cx))));
            buttons.push(button("terminal-split-vertical", IconName::SquareSplitVertical, split("Vertically"), "terminal.splitVertical").disabled(!may_operate || is_full).on_click(cx.listener(|this, _, _, cx| this.split(Direction::Vertical, cx))));
            buttons.push(button("terminal-new", IconName::Plus, "New Terminal".into(), "terminal.new").disabled(!may_operate).on_click(cx.listener(|this, _, _, cx| this.launch(cx))));
            let active = layout.active.clone();
            buttons.push(button("terminal-close", IconName::Trash, "Close Terminal".into(), "terminal.close").disabled(!may_operate).on_click(cx.listener(move |this, _, window, cx| this.close(active.clone(), window, cx))));
        }
        if !self.in_panel {
            buttons.push(button("terminal-hide", IconName::Close, "Hide Terminal".into(), "terminal.toggle").on_click(cx.listener(|this, _, window, cx| this.toggle(&Toggle, window, cx))));
        }
        buttons
    }

    fn panes(&self, layout: &Layout, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let stacked = layout.shown().is_some_and(|group| group.split_direction == Direction::Vertical);
        let active = layout.active.clone();
        let panes = self.panes.iter().enumerate().map(|(index, pane)| {
            let id = pane.read(cx).id.clone();
            let is_active = id == active;
            div()
                .id(SharedString::from(format!("pane-{id}")))
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .when(index > 0, |pane| if stacked { pane.border_t_1() } else { pane.border_l_1() })
                .border_color(border)
                .capture_any_mouse_down(cx.listener(move |this, _, _, cx| if !is_active {
                    this.act(cx, |store, thread, cx| store.change(thread, |thread| thread.layout.activate(&id), cx));
                }))
                .child(pane.clone())
        });
        div().flex().when(stacked, |panes| panes.flex_col()).size_full().children(panes)
    }

    fn list(&self, layout: &Layout, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let may_operate = self.store.read(cx).may_operate(&self.thread, cx);
        let shows_groups = layout.groups.len() > 1 || layout.groups.iter().any(|group| group.terminal_ids.len() > 1);
        let mut groups: Vec<_> = layout.groups.iter().collect();
        groups.sort_by_key(|group| layout.terminal_ids.iter().position(|id| group.terminal_ids.contains(id)));
        let buttons = self.buttons(layout, cx);
        let groups = groups.into_iter().map(|group| {
            let (count, is_active) = (group.terminal_ids.len(), group.terminal_ids.contains(&layout.active));
            let (name, icon) = match group.split_direction {
                _ if count < 2 => ("Single", IconName::Square),
                Direction::Vertical => ("Stacked", IconName::SquareSplitVertical),
                Direction::Horizontal => ("Side by side", IconName::SquareSplitHorizontal),
            };
            let first = if is_active { layout.active.clone() } else { group.terminal_ids[0].clone() };
            let header = shows_groups.then(|| {
                h_flex()
                    .id(SharedString::from(format!("head-{}", group.id)))
                    .role(Role::Button)
                    .aria_label(format!("{name}, {count}"))
                    .h(px(22.))
                    .gap_1()
                    .px_1p5()
                    .rounded(px(4.))
                    .text_size(px(11.))
                    .cursor_pointer()
                    .map(|head| if is_active { head.bg(colors.accent.opacity(0.5)) } else { head.text_color(colors.muted_foreground) })
                    .hover(|head| head.bg(colors.accent))
                    .on_click(cx.listener(move |this, _, _, cx| this.activate(&first, cx)))
                    .child(Icon::new(icon).size(px(12.)))
                    .child(div().flex_1().child(name))
                    .child(div().text_color(colors.muted_foreground).child(count.to_string()))
            });
            let tabs = group.terminal_ids.iter().map(|id| {
                let (label, is_active) = (self.store.read(cx).label(&self.thread, id), *id == layout.active);
                let (open, close, menu, view) = (id.clone(), id.clone(), id.clone(), cx.entity());
                let tab = h_flex()
                    .id(SharedString::from(format!("tab-{id}")))
                    .role(Role::Tab)
                    .aria_label(label.clone())
                    .aria_selected(is_active)
                    .tab_index(0)
                    .h_6()
                    .w_full()
                    .gap_1()
                    .pl_1p5()
                    .rounded(px(6.))
                    .text_xs()
                    .cursor_pointer()
                    .map(|tab| if is_active { tab.bg(colors.secondary) } else { tab.text_color(colors.muted_foreground) })
                    .hover(|tab| tab.bg(colors.secondary).text_color(colors.foreground))
                    .on_click(cx.listener(move |this, _, _, cx| this.activate(&open, cx)))
                    .child(Icon::new(IconName::SquareTerminal).size(px(12.)))
                    .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                    .when(may_operate, |tab| {
                        let label = format!("Close {label}");
                        tab.child(Button::new(SharedString::from(format!("close-{id}"))).ghost().xsmall().icon(Icon::new(IconName::Close).size(px(12.))).accessibility_label(label.clone()).tooltip(label).on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close(close.clone(), window, cx);
                        })))
                    });
                tab.context_menu(move |list, _, _| {
                    let item = |label: &'static str, disabled: bool, act: fn(&mut Self, String, &mut Window, &mut Context<Self>)| {
                        let (view, id) = (view.clone(), menu.clone());
                        PopupMenuItem::new(label).disabled(disabled).on_click(move |_, window, cx| view.update(cx, |this, cx| act(this, id.clone(), window, cx)))
                    };
                    list.item(item("Rename…", false, Self::rename)).item(item("Restart Terminal", !may_operate, Self::restart)).separator().item(item("Close Terminal", !may_operate, Self::close))
                })
            });
            v_flex().gap_0p5().pb_0p5().children(header).children(tabs)
        });
        v_flex()
            .id("terminal-list")
            .role(Role::TabList)
            .aria_label("Terminals")
            .flex_none()
            .w(LIST_WIDTH)
            .border_l_1()
            .border_color(colors.border)
            .child(h_flex().flex_none().h(px(24.)).justify_end().border_b_1().border_color(colors.border).children(buttons))
            .child(div().id("terminal-tabs").flex_1().min_h_0().overflow_y_scroll().p_1().children(groups))
    }

    fn nothing(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let (is_new, may_look) = (key(&self.thread).1.starts_with("new:"), store.may_look(&self.thread, cx));
        let (has_place, may_operate) = (store.live.read(cx).place(&self.thread).is_some(), store.may_operate(&self.thread, cx));
        let words = if is_new {
            "Terminals are available once the thread has started."
        } else if !may_look && has_place {
            "Terminals are not available with this connection."
        } else {
            "No terminal sessions for this thread yet."
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(words)
            .child(Button::new("terminal-first").outline().xsmall().label("New Terminal").disabled(!may_operate || !has_place).on_click(cx.listener(|this, _, _, cx| this.launch(cx))))
    }
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let layout = self.layout(cx);
        let height = self.height(&layout, window);
        let has_list = layout.terminal_ids.len() > 1;
        let buttons = (!has_list).then(|| {
            h_flex().absolute().top_2().right_2().occlude().rounded(px(6.)).border_1().border_color(colors.border).bg(colors.background).children(self.buttons(&layout, cx))
        });
        let content = if self.panes.is_empty() { self.nothing(cx).into_any_element() } else { self.panes(&layout, cx).into_any_element() };
        div()
            .id("terminals")
            .track_focus(&self.focus)
            .key_context("Terminals")
            .role(Role::Region)
            .aria_label("Terminal")
            .relative()
            .w_full()
            .bg(colors.background)
            .map(|view| if self.in_panel { view.h_full() } else { view.h(height).min_h(px(72.)).border_t_1().border_color(colors.foreground.opacity(0.17)) })
            .on_action(cx.listener(|this, _: &Split, _, cx| this.split(Direction::Horizontal, cx)))
            .on_action(cx.listener(|this, _: &SplitVertical, _, cx| this.split(Direction::Vertical, cx)))
            .on_action(cx.listener(|this, _: &New, _, cx| this.launch(cx)))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &Close, window, cx| this.close(this.layout(cx).active, window, cx)))
            .on_action(cx.listener(|this, _: &Rename, window, cx| this.rename(this.layout(cx).active, window, cx)))
            .on_action(cx.listener(|this, _: &Restart, window, cx| this.restart(this.layout(cx).active, window, cx)))
            .child(h_flex().size_full().items_stretch().child(div().flex_1().min_w_0().h_full().child(content)).when(has_list, |row| row.child(self.list(&layout, cx))))
            .children(buttons)
            .when(!self.in_panel, |view| view.child(self.edge(cx)))
    }
}
