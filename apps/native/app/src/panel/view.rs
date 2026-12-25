//! How the panel is drawn: beside the chat, over it in a narrow window, or instead of it.
use super::*;
use crate::theme;
use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{ContextMenuExt as _, PopupMenuItem},
        tooltip::Tooltip,
        v_flex,
    },
    prelude::FluentBuilder as _,
};

/// Below this the panel lies over the chat.
const INLINE_FROM: Pixels = px(980.);
const LEAST_CHAT: f32 = 360.;

struct DragWidth;

/// A tab on its way to another place.
struct DragTab {
    id: String,
    title: SharedString,
}

impl Render for DragTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        div().px_2().h(px(24.)).flex().items_center().rounded(px(6.)).text_xs().bg(colors.accent).text_color(colors.foreground).border_1().border_color(colors.border).child(self.title.clone())
    }
}

/// Whether the panel is at the window's right edge itself, and not in a sheet over the chat.
pub fn stands_beside(panel: &Panel, window: &Window) -> bool {
    panel.is_open() && (panel.is_maximized() || crate::titlebar::room(window).width > INLINE_FROM)
}

/// How much of `room` the panel takes from the chat beside it.
pub fn taken(panel: &Panel, room: Pixels, window: &Window) -> Pixels {
    if !panel.is_open() || crate::titlebar::room(window).width <= INLINE_FROM {
        return px(0.);
    }
    if panel.is_maximized() {
        return room;
    }
    px(panel.width).min(room * MAX_SHARE).min(room - px(LEAST_CHAT)).max(px(MIN_WIDTH))
}

/// Lays out the chat with its panel.
pub fn beside(panel: &Entity<Panel>, chat: AnyElement, window: &mut Window, cx: &mut App) -> AnyElement {
    if !panel.read(cx).is_open() {
        return chat;
    }
    let colors = cx.theme().colors;
    let is_maximized = panel.read(cx).is_maximized();
    let content = panel.clone().into_any_element();
    let area = |content: AnyElement| div().id("panel").role(Role::Region).aria_label("Workspace panel").h_full().bg(colors.background).child(content);
    if is_maximized {
        return area(content).flex_1().min_w_0().into_any_element();
    }
    if crate::titlebar::room(window).width <= INLINE_FROM {
        let width = f32::from(crate::titlebar::room(window).width);
        let width = if width <= 760. { (width * 0.88).min(384.) } else { (width * 0.42).clamp(320., 448.) };
        let close = panel.clone();
        let sheet = deferred(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .bg(hsla(0., 0., 0., 0.4))
                .pt(px(crate::titlebar::controls_height(window)))
                .flex()
                .justify_end()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| close.update(cx, |panel, cx| panel.toggle(window, cx)))
                .child(area(content).w(px(width)).occlude().border_l_1().border_color(colors.border).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())),
        );
        return div().relative().flex_1().min_w_0().h_full().flex().child(chat).child(sheet).into_any_element();
    }
    let (drag, keys, width) = (panel.clone(), panel.clone(), panel.read(cx).width);
    let handle = div()
        .id("panel-width")
        .role(Role::Splitter)
        .aria_label("Panel width")
        .aria_orientation(Orientation::Vertical)
        .aria_numeric_value(width.into())
        .absolute()
        .top_0()
        .bottom_0()
        .left(px(-3.))
        .w(px(6.))
        .cursor_col_resize()
        .tab_index(0)
        .hover(|handle| handle.bg(colors.border))
        .focus_visible(|handle| handle.bg(colors.primary))
        .on_drag(DragWidth, |_, _, _, cx| cx.new(|_| Empty))
        .on_key_down(move |event, window, cx| {
            let step = match event.keystroke.key.as_str() {
                "left" => 24.,
                "right" => -24.,
                _ => return,
            };
            cx.stop_propagation();
            keys.update(cx, |panel, cx| panel.set_width(px(panel.width + step), window, cx));
        });
    let area = area(content).flex_shrink(1.).min_w(px(MIN_WIDTH)).w(px(width)).max_w(relative(MAX_SHARE)).relative().border_l_1().border_color(colors.border).child(handle);
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .on_drag_move::<DragWidth>(move |event, window, cx| {
            let width = event.bounds.right() - event.event.position.x;
            drag.update(cx, |panel, cx| panel.set_width(width, window, cx));
        })
        // The chat keeps enough room for its message box.
        .child(div().flex_1().flex_shrink_0().min_w(px(LEAST_CHAT)).h_full().flex().child(chat))
        .child(area)
        .into_any_element()
}

impl Panel {
    /// The panel's own buttons, which stay where the button that opens it is.
    fn controls(&self, tabs: &Tabs, cx: &mut Context<Self>) -> impl IntoElement {
        let label = if tabs.maximized { "Restore panel size" } else { "Maximize panel" };
        let muted = cx.theme().muted_foreground;
        h_flex()
            .flex_none()
            .gap_1()
            .child(control("maximize-panel", tabs.maximized, cx).icon(Icon::new(if tabs.maximized { IconName::Minimize2 } else { IconName::Maximize2 }).size_4().text_color(muted)).accessibility_label(label).tooltip(crate::keys::hint(label, "rightPanel.toggleMaximized", cx)).on_click(cx.listener(|this, _, window, cx| this.maximize(window, cx))))
            .child(terminal_button(false, cx))
            .child(toggle_button(&cx.entity(), true, cx))
    }

    fn tab(&mut self, surface: &Surface, at: usize, tabs: &Tabs, chosen: &[String], window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let is_active = tabs.active_surface_id.as_deref() == Some(surface.id.as_str());
        let is_chosen = chosen.contains(&surface.id);
        let view = if is_active { self.view(surface, window, cx) } else { self.views.get(&surface.id).map(|(view, _)| view.clone()) };
        let kind = self.kinds.iter().find(|kind| kind.name == surface.kind);
        let title = match (&view, surface.text("relativePath")) {
            (Some(view), _) => view.title(cx),
            // A tab that was not opened since the thread was.
            (None, Some(path)) => path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned().into(),
            (None, None) => surface.text("title").map(|title| title.to_owned().into()).or(kind.map(|kind| kind.label.into())).unwrap_or_default(),
        };
        let icon = view.as_ref().map_or_else(|| kind.map(|kind| Icon::new(kind.icon.clone())).unwrap_or_else(|| Icon::new(IconName::File)), |view| view.icon(cx));
        let is_pending = view.as_ref().is_some_and(|view| view.is_pending(cx));
        let (title, icon, state) = self.name(surface, cx).unwrap_or((title, icon, None));
        let id = surface.id.clone();
        let ids = [id.clone(), id.clone(), id.clone(), id.clone(), id.clone(), id.clone(), id];
        let [activate, keep, close, aux, drop, keys, menu] = ids;
        let (path, last) = (surface.is_preview().then(|| surface.text("relativePath").unwrap_or_default().to_owned()), tabs.surfaces.len() - 1);
        let (panel, view_menu, count, in_choice) = (cx.entity(), view, tabs.surfaces.len(), is_chosen);
        let kept = path.clone();
        div()
            .id(("tab", at))
            .role(Role::Tab)
            .aria_label(if is_pending { format!("{title}, not saved yet") } else { state.map_or(title.to_string(), |state| format!("{title}, {state}")) })
            .aria_selected(is_active || is_chosen)
            .aria_position_in_set(at + 1)
            .aria_size_of_set(count)
            .group("tab")
            .tab_index(0)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(24.))
            .max_w(px(144.))
            .pl(px(6.))
            .pr_2()
            .rounded(px(6.))
            .text_xs()
            .cursor_pointer()
            .text_color(if is_active || is_chosen { colors.foreground } else { colors.muted_foreground })
            .when(is_active, |tab| tab.bg(colors.accent))
            .when(is_chosen, |tab| tab.bg(colors.primary.opacity(0.15)))
            .hover(|tab| tab.bg(colors.accent).text_color(colors.foreground))
            .focus_visible(|tab| tab.border_1().border_color(colors.ring))
            .drag_over::<DragTab>(move |tab, _, _, _| tab.bg(colors.primary.opacity(0.2)))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.modifiers().shift && this.tabs().active_surface_id.as_deref() != Some(&activate) {
                    this.selected_to = Some(activate.clone());
                    return cx.notify();
                }
                if event.click_count() == 2
                    && let Some(path) = &kept
                {
                    this.keep_file(path, cx);
                }
                this.activate(&activate, window, cx);
            }))
            .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.is_middle_click() {
                    this.close(window, cx, |tabs| tabs.close(std::slice::from_ref(&aux)));
                }
            }))
            .on_drag(DragTab { id: keep, title: title.clone() }, |tab, _, _, cx| cx.new(|_| DragTab { id: tab.id.clone(), title: tab.title.clone() }))
            .on_drop(cx.listener(move |this, tab: &DragTab, _, cx| this.move_tabs(&tab.id, &drop, cx)))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let (key, moves) = (event.keystroke.key.as_str(), event.keystroke.modifiers.alt);
                let tabs = this.tabs();
                let next = match key {
                    "left" => at.checked_sub(1),
                    "right" => Some(at + 1),
                    "home" => Some(0),
                    "end" => Some(tabs.surfaces.len() - 1),
                    "delete" => {
                        this.close(window, cx, |tabs| tabs.close(std::slice::from_ref(&keys)));
                        return;
                    }
                    "escape" if this.selected_to.is_some() => {
                        this.selected_to = None;
                        cx.stop_propagation();
                        return cx.notify();
                    }
                    _ => return,
                };
                cx.stop_propagation();
                let Some(target) = next.and_then(|next| tabs.surfaces.get(next)).map(|surface| surface.id.clone()) else { return };
                if moves { this.move_tabs(&keys, &target, cx) } else { this.change(window, cx, |panels, thread| panels.change(thread, |tabs| tabs.activate(&target))) }
            }))
            .child(
                div()
                    .id(("close-tab", at))
                    .role(Role::Button)
                    .aria_label(format!("Close {title}"))
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(16.))
                    .rounded(px(4.))
                    .hover(|button| button.bg(colors.secondary_hover))
                    .child(div().group_hover("tab", |icon| icon.invisible()).child(icon.size_3()))
                    .child(div().absolute().inset_0().flex().items_center().justify_center().invisible().group_hover("tab", |icon| icon.visible()).child(Icon::new(IconName::Close).size_3()))
                    .when(is_pending, |icon| icon.child(div().absolute().right(px(1.)).bottom(px(1.)).size(px(6.)).rounded_full().bg(colors.foreground)))
                    .when_some(state, |icon, state| icon.child(div().absolute().right(px(1.)).top(px(1.)).size(px(6.)).rounded_full().bg(if state == "running" { colors.muted_foreground } else { colors.info })))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close(window, cx, |tabs| tabs.close(std::slice::from_ref(&close)));
                    })),
            )
            .child(div().min_w_0().truncate().when(path.is_some(), |name| name.italic()).child(title.clone()))
            .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
            .context_menu(move |popup, _, cx| {
                let act = |label: &'static str, act: fn(&mut Tabs, &str)| {
                    let (panel, id) = (panel.clone(), menu.clone());
                    PopupMenuItem::new(label).on_click(move |_, window, cx| panel.update(cx, |panel, cx| panel.close(window, cx, |tabs| act(tabs, &id))))
                };
                let popup = match path.clone() {
                    Some(path) => {
                        let panel = panel.clone();
                        popup.item(PopupMenuItem::new("Keep open").on_click(move |_, _, cx| panel.update(cx, |panel, cx| panel.keep_file(&path, cx))))
                    }
                    None => popup,
                };
                let popup = match &view_menu {
                    Some(view) => view.add_menu_items(popup, cx),
                    None => popup,
                };
                let close = if in_choice {
                    let panel = panel.clone();
                    PopupMenuItem::new("Close selected tabs").on_click(move |_, window, cx| _ = panel.update(cx, |panel, cx| panel.close_active(window, cx)))
                } else {
                    act("Close", |tabs, id| tabs.close(&[id.to_owned()]))
                };
                popup
                    .item(close)
                    .item(act("Close others", |tabs, id| tabs.close_others(id)).disabled(last == 0))
                    .item(act("Close to the right", |tabs, id| tabs.close_to_right(id)).disabled(at >= last))
                    .item(act("Close all", |tabs, _| tabs.close_all()))
            })
    }

    /// What can be opened: the whole panel when it has no tab, else a list under the plus.
    fn launcher(&self, is_list: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let thread = self.thread.clone();
        let rows: Vec<_> = self.kinds.iter().filter_map(|kind| Some((kind.clone(), kind.letter?, (kind.refused)(&thread, cx)))).collect();
        let count = rows.len();
        let open = {
            let rows: Vec<_> = rows.iter().map(|(kind, letter, refused)| (kind.new.clone(), *letter, refused.is_none())).collect();
            move |this: &mut Self, chosen: Option<char>, window: &mut Window, cx: &mut Context<Self>| {
                let row = match chosen {
                    Some(letter) => rows.iter().find(|row| row.1 == letter),
                    None => this.highlight.and_then(|at| rows.get(at)),
                };
                let Some((new, ..)) = row.filter(|row| row.2) else { return false };
                let surface = new(&this.thread.clone(), cx);
                this.open(surface, window, cx);
                true
            }
        };
        let list = v_flex().w_full().gap(px(2.)).children(rows.into_iter().enumerate().map(|(at, (kind, letter, refused))| {
            let is_refused = refused.is_some();
            let new = kind.new.clone();
            div()
                .id(("open-kind", at))
                .role(Role::Button)
                .aria_label(match &refused {
                    Some(reason) => format!("{}, unavailable: {reason}", kind.label),
                    None => kind.label.to_owned(),
                })
                .flex()
                .items_center()
                .gap(px(10.))
                .h_8()
                .px(px(10.))
                .rounded(px(8.))
                .text_sm()
                .when(self.highlight == Some(at) && !is_refused, |row| row.bg(colors.accent))
                .when(is_refused, |row| row.opacity(0.5))
                .when(!is_refused, |row| row.cursor_pointer().hover(|row| row.bg(colors.accent)))
                .child(Icon::new(kind.icon.clone()).size_4())
                .child(div().flex_1().min_w_0().truncate().child(kind.label))
                .child(div().px_1().rounded(px(4.)).bg(colors.secondary).text_xs().text_color(colors.muted_foreground).child(letter.to_string()))
                .when_some(refused, |row, reason| row.tooltip(move |window, cx| Tooltip::new(reason.clone()).build(window, cx)))
                .when(!is_refused, |row| {
                    row.on_click(cx.listener(move |this, _, window, cx| {
                        let surface = new(&this.thread.clone(), cx);
                        this.open(surface, window, cx);
                    }))
                })
        }));
        div()
            .id("open-surface")
            .role(Role::Group)
            .aria_label("Open a surface")
            .track_focus(&self.launcher)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.modifiers.modified() && !key.modifiers.shift {
                    return;
                }
                match key.key.as_str() {
                    "down" | "right" => this.highlight = Some(this.highlight.map_or(0, |at| at + 1) % count.max(1)),
                    "up" | "left" => this.highlight = Some((this.highlight.unwrap_or(0) + count.max(1) - 1) % count.max(1)),
                    "enter" | "space" => _ = open(this, None, window, cx),
                    "escape" if is_list => {
                        this.is_adding = false;
                        this.focus_active(window, cx);
                    }
                    letter if letter.chars().count() == 1 => {
                        if !open(this, letter.to_uppercase().chars().next(), window, cx) {
                            return;
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .map(|area| {
                if is_list {
                    area.p_1().w(px(220.)).rounded(px(10.)).border_1().border_color(colors.border).bg(colors.popover).shadow_lg().child(list)
                } else {
                    let title = div().mb_3().text_sm().font_weight(FontWeight::MEDIUM).text_center().child("Open a surface");
                    area.size_full().overflow_y_scroll().flex().items_center().justify_center().px_6().pb(px(theme::TOPBAR_HEIGHT)).child(div().w_full().max_w(px(320.)).py_6().child(title).child(list))
                }
            })
    }
}

/// A button of the window's top bar.
pub fn control(id: &'static str, is_on: bool, cx: &App) -> Button {
    use component::Selectable as _;
    Button::new(id).ghost().size(px(28.)).p_0().rounded(px(8.)).text_color(cx.theme().muted_foreground).toggled(is_on).selected(is_on)
}

fn control_icon(icon: IconName, cx: &App) -> Icon {
    Icon::new(icon).size_4().text_color(cx.theme().muted_foreground)
}

/// Opens and closes the panel.
pub fn toggle_button(panel: &Entity<Panel>, is_open: bool, cx: &App) -> Button {
    let panel = panel.clone();
    control("toggle-panel", is_open, cx).icon(control_icon(IconName::PanelRight, cx)).accessibility_label("Toggle right panel").tooltip(crate::keys::hint("Toggle right panel", "rightPanel.toggle", cx)).on_click(move |_, window, cx| panel.update(cx, |panel, cx| panel.toggle(window, cx)))
}

pub fn terminal_button(is_open: bool, cx: &App) -> Button {
    control("toggle-terminal", is_open, cx).icon(control_icon(IconName::PanelBottom, cx)).accessibility_label("Toggle terminal drawer").tooltip(crate::keys::hint("Toggle terminal drawer", "terminal.toggle", cx)).on_click(|_, window, cx| crate::keys::run("terminal.toggle", window, cx))
}

pub fn details_button(is_open: bool, cx: &App) -> Button {
    control("toggle-details", is_open, cx).icon(control_icon(IconName::SquareMenu, cx)).accessibility_label("Toggle thread details").tooltip(crate::keys::hint("Toggle thread details", "workspace.details", cx))
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = self.tabs();
        if let Some((at, surface)) = tabs.active().and_then(|active| tabs.surfaces.iter().enumerate().find(|(_, tab)| tab.id == active.id))
            && self.scrolled_to != surface.id
        {
            self.scrolled_to = surface.id.clone();
            self.strip.scroll_to_item(at);
            // Once laid out, an overflowing strip gets its arrows and becomes narrower.
            cx.on_next_frame(window, move |_, window, cx| {
                cx.notify();
                cx.on_next_frame(window, move |this, _, cx| {
                    this.strip.scroll_to_item(at);
                    cx.notify();
                });
            });
        }
        let chosen = self.selection(&tabs);
        let colors = cx.theme().colors;
        let strip: Vec<_> = tabs.surfaces.iter().enumerate().map(|(at, surface)| self.tab(surface, at, &tabs, &chosen, window, cx).into_any_element()).collect();
        let content = match tabs.active() {
            None => self.launcher(false, cx).into_any_element(),
            Some(surface) => match self.view(surface, window, cx) {
                Some(view) if window.is_a11y_active() => view.view().into_any_element(),
                Some(view) => view.view().cached(StyleRefinement::default().size_full()).into_any_element(),
                None => div().p_4().text_sm().text_color(colors.muted_foreground).child("This version of rs3 cannot show this tab.").into_any_element(),
            },
        };
        let is_scrolled = self.strip.max_offset().x > px(1.);
        let scroll = |id: &'static str, icon: IconName, label: &'static str, step: f32, strip: &ScrollHandle| {
            let strip = strip.clone();
            Button::new(id).ghost().xsmall().icon(icon).accessibility_label(label).tooltip(label).on_click(cx.listener(move |_, _, _, cx| {
                let offset = strip.offset();
                let left = (offset.x - strip.bounds().size.width.max(px(160.)) * 0.75 * step).clamp(-strip.max_offset().x, px(0.));
                strip.set_offset(point(left, offset.y));
                cx.notify();
            }))
        };
        let scrolls = is_scrolled.then(|| h_flex().flex_none().child(scroll("tabs-left", IconName::ChevronLeft, "Scroll tabs left", -1., &self.strip)).child(scroll("tabs-right", IconName::ChevronRight, "Scroll tabs right", 1., &self.strip)));
        let add = div()
            .flex_none()
            .child(Button::new("add-tab").ghost().xsmall().icon(Icon::new(IconName::Plus).text_color(colors.muted_foreground)).accessibility_label("Add panel surface").tooltip(crate::keys::hint("Add panel surface", "rightPanel.new", cx)).on_click(cx.listener(|this, _, window, cx| this.add(window, cx))))
            .when(self.is_adding && tabs.active().is_some(), |add| {
                let list = div().occlude().on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.is_adding = false;
                    cx.notify();
                }));
                add.child(deferred(anchored().snap_to_window_with_margin(px(8.)).child(div().pt_1().child(list.child(self.launcher(true, cx))))).with_priority(1))
            });
        v_flex()
            .key_context("Panel")
            .size_full()
            .text_color(colors.foreground)
            .on_action(cx.listener(|this, _: &Find, window, cx| {
                let tabs = this.tabs();
                if let Some((view, _)) = tabs.active().and_then(|surface| this.views.get(&surface.id)) {
                    view.clone().find(window, cx);
                }
            }))
            .child(
                h_flex()
                    .flex_none()
                    .h(px(theme::TOPBAR_HEIGHT))
                    .relative()
                    .children(crate::titlebar::handle(window))
                    .pl_2()
                    .pr(px(12.) + if stands_beside(self, window) { crate::titlebar::controls_width(window, cx) } else { px(0.) })
                    .gap_1()
                    .child(h_flex().id("panel-tabs").occlude().role(Role::TabList).aria_label("Panel tabs").min_w_0().flex_shrink(1.).gap_1().overflow_x_scroll().track_scroll(&self.strip).children(strip))
                    .child(crate::titlebar::control(add))
                    .child(div().flex_1())
                    .children(scrolls.map(crate::titlebar::control))
                    .child(crate::titlebar::control(self.controls(&tabs, cx))),
            )
            .child(div().id("panel-content").role(Role::TabPanel).flex_1().min_h_0().child(content))
    }
}

impl Panel {
    pub fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.highlight = None;
        self.is_adding = self.tabs().active().is_some();
        cx.on_next_frame(window, |this, window, cx| this.launcher.focus(window, cx));
        cx.notify();
    }

    /// The panel's keys, which work wherever the focus is.
    pub fn keys(panel: &Entity<Self>, root: Div) -> Div {
        let [toggle, maximize, add, close] = [panel.clone(), panel.clone(), panel.clone(), panel.clone()];
        root.on_action(move |_: &TogglePanel, window, cx| toggle.update(cx, |panel, cx| panel.toggle(window, cx)))
            .on_action(move |_: &MaximizePanel, window, cx| maximize.update(cx, |panel, cx| panel.maximize(window, cx)))
            .on_action(move |_: &NewTab, window, cx| {
                if add.read(cx).is_open() {
                    add.update(cx, |panel, cx| panel.add(window, cx));
                }
            })
            .on_action(move |_: &CloseTab, window, cx| _ = close.update(cx, |panel, cx| panel.close_active(window, cx)))
    }
}
