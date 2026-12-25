//! The permission modes: one toggle, with the shown mode named below it.
use super::{Choices, Mode, Picked, mode_icon, mode_text};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Disableable as _, Icon, button::Button, h_flex, popover::Popover, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use std::rc::Rc;

pub struct Modes {
    choices: Rc<Choices>,
    open: bool,
    /// The one under the pointer or the keyboard, named before it is picked.
    at: Option<usize>,
    focus: FocusHandle,
    _keys: Subscription,
}

impl EventEmitter<Picked> for Modes {}

impl Modes {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() == handle && this.update(cx, |this, cx| this.press(&event.keystroke, window, cx)).unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        Modes { choices: Rc::default(), open: false, at: None, focus: cx.focus_handle(), _keys: keys }
    }

    pub(super) fn show(&mut self, choices: Rc<Choices>, cx: &mut Context<Self>) {
        self.choices = choices;
        cx.notify();
    }

    pub(super) fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        (self.open, self.at) = (open, None);
        cx.notify();
    }

    /// Whether there is a mode to choose.
    pub fn is_empty(&self) -> bool {
        self.choices.modes.is_empty()
    }

    pub fn icon(&self) -> IconName {
        mode_icon(&self.choices.mode)
    }

    pub fn name(&self) -> SharedString {
        mode_text(&self.choices.mode).0.to_owned().into()
    }

    /// Lets `trigger`, which shows the mode, open the modes above it.
    pub fn popover(this: &Entity<Self>, trigger: Button, cx: &App) -> Popover {
        let modes = this.read(cx);
        let (view, content) = (this.downgrade(), this.clone());
        let trigger = trigger.accessibility_label(format!("Permissions: {}", modes.name())).aria_expanded(modes.open).disabled(!modes.choices.can_change);
        Popover::new("permissions")
            .anchor(Anchor::BottomRight)
            .trigger(trigger)
            .open(modes.open)
            .track_focus(&modes.focus)
            .on_open_change(move |open, _, cx| {
                let open = *open;
                let _ = view.update(cx, |this, cx| if this.open != open { this.set_open(open, cx) });
            })
            .p_0()
            .when(modes.open, |popover| popover.content(move |_, _, _| content.clone()))
    }

    fn shown(&self) -> usize {
        self.at.or_else(|| self.choices.modes.iter().position(|mode| mode.mode == self.choices.mode)).unwrap_or(0)
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.choices.modes.len() as isize;
        let from = self.shown() as isize;
        self.at = (1..=count).map(|step| (from + by * step).rem_euclid(count) as usize).find(|at| self.choices.modes[*at].refused.is_none()).or(self.at);
        cx.notify();
    }

    fn press(&mut self, key: &Keystroke, window: &Window, cx: &mut Context<Self>) -> bool {
        if !self.open || !self.focus.is_focused(window) || key.modifiers.modified() {
            return false;
        }
        match key.key.as_str() {
            "left" | "up" => self.step(-1, cx),
            "right" | "down" => self.step(1, cx),
            "enter" | "space" => self.pick(self.shown(), cx),
            "escape" | "tab" => self.set_open(false, cx),
            _ => return false,
        }
        true
    }

    fn pick(&mut self, at: usize, cx: &mut Context<Self>) {
        if let Some(Mode { mode, refused: None }) = self.choices.modes.get(at) {
            cx.emit(Picked::Mode(mode.clone()));
            self.set_open(false, cx);
        }
    }
}

impl Render for Modes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let (modes, count, shown) = (&self.choices.modes, self.choices.modes.len(), self.shown());
        let segments: Vec<_> = modes
            .iter()
            .enumerate()
            .map(|(at, Mode { mode, refused })| {
                let is_on = *mode == self.choices.mode;
                let (name, text) = mode_text(mode);
                div()
                    .id(("mode", at))
                    .role(Role::RadioButton)
                    .aria_label(name.to_owned())
                    .aria_description(refused.clone().unwrap_or(text.into()))
                    .aria_selected(is_on)
                    .flex()
                    .flex_1()
                    .h(px(24.))
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_color(transparent_black())
                    .text_color(colors.muted_foreground)
                    .when(at == 0, |segment| segment.rounded_l(px(6.)))
                    .when(at + 1 == count, |segment| segment.rounded_r(px(6.)))
                    .when(at == shown, |segment| segment.text_color(colors.foreground).when(!is_on, |segment| segment.bg(colors.accent)).aria_active_descendant())
                    .when(is_on, |segment| segment.bg(colors.input.opacity(0.72)).text_color(colors.foreground))
                    .when(self.at == Some(at) && window.last_input_was_keyboard(), |segment| segment.border_color(colors.ring))
                    .map(|segment| if refused.is_some() { segment.opacity(0.4) } else { segment.cursor_pointer() })
                    .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                        this.at = over.then_some(at);
                        cx.notify();
                    }))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(at, cx)))
                    .child(Icon::new(mode_icon(mode)).size(px(14.)))
            })
            .collect();
        let named = modes.get(shown).map(|Mode { mode, refused }| {
            let (name, text) = mode_text(mode);
            v_flex()
                .gap(px(2.))
                .child(div().text_sm().line_height(px(20.)).when(*mode != self.choices.mode, |name| name.text_color(colors.muted_foreground)).child(name.to_owned()))
                // Two lines are kept free, so the popup does not move from mode to mode.
                .child(div().min_h(px(32.)).text_xs().line_height(px(16.)).text_color(colors.muted_foreground).child(refused.clone().unwrap_or(text.into())))
        });
        v_flex()
            .track_focus(&self.focus)
            .w(px(296.))
            .px_3()
            .py(px(10.))
            .gap(px(6.))
            .child(div().text_xs().line_height(px(16.)).font_weight(FontWeight::MEDIUM).text_color(colors.muted_foreground).child("Permissions"))
            .child(h_flex().id("modes").role(Role::RadioGroup).aria_label("Permissions").p(px(2.)).rounded(px(8.)).bg(colors.input.opacity(0.4)).children(segments))
            .children(named)
    }
}
