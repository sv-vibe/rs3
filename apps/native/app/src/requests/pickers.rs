//! The control in the message box that names the model and its effort, and what it opens: models,
//! options and permissions in one popup, as the web's model picker.
//!
//! A pick is a wish for the next message: the host keeps it with the draft and sends it then.
mod menu;
mod modes;

use super::{
    Pane,
    options::{Instance, Selection, find_model, is_fast, label, options, reasoning, step_reasoning, summary},
};
use crate::{keys::Command, theme};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon,
        button::{Button, ButtonVariants as _},
        h_flex,
        popover::Popover,
    },
    prelude::FluentBuilder as _,
    *,
};
use menu::Menu;
pub use modes::Modes;
use rs3_wire::generated::{ProviderOptionDescriptor as Descriptor, RuntimeMode};
use std::{collections::HashSet, rc::Rc};

/// Adds the pickers' commands.
pub fn commands(pickers: impl Fn(&Window, &App) -> Option<Entity<Pickers>> + Clone + 'static, cx: &mut App) {
    let open = |id: &'static str, title: &'static str, icon: IconName, part: Part| {
        let (run, asked) = (pickers.clone(), pickers.clone());
        let command = Command::new(id, title, icon, move |window, cx| if let Some(view) = run(window, cx) { view.update(cx, |pickers, cx| pickers.go(part, window, cx)); });
        command.when(move |window, cx| asked(window, cx).is_some_and(|view| view.read(cx).offers(part)))
    };
    let step = |id: &'static str, title: &'static str, up: bool| {
        let (run, asked) = (pickers.clone(), pickers.clone());
        Command::new(id, title, IconName::Gauge, move |window, cx| if let Some(view) = run(window, cx) { view.update(cx, |pickers, cx| pickers.step(up, cx)); }).hidden().repeats().when(move |window, cx| asked(window, cx).is_some_and(|view| view.read(cx).offers(Part::Options)))
    };
    let within = |id: SharedString, title: &'static str, act: Rc<dyn Fn(&mut Menu, &mut Window, &mut Context<Menu>)>| {
        let (run, asked) = (pickers.clone(), pickers.clone());
        let menu = move |view: Entity<Pickers>, cx: &App| view.read(cx).open.as_ref().map(|(menu, _)| menu.clone());
        Command::new(id, title, IconName::Bot, move |window, cx| if let Some(menu) = run(window, cx).and_then(|view| menu(view, cx)) { menu.update(cx, |menu, cx| act(menu, window, cx)); }).hidden().when(move |window, cx| asked(window, cx).is_some_and(|view| view.read(cx).is_open()))
    };
    let mut added = vec![
        open(MODEL, "Change model", IconName::Bot, Part::Models).words(&["model", "provider"]),
        open("composer.effort", "Change effort", IconName::Gauge, Part::Options).words(&["effort", "reasoning", "thinking", "speed"]),
        open("composer.mode", "Change permissions", IconName::Lock, Part::Permissions).words(&["permissions", "mode", "access", "supervised"]),
        step("composer.decreaseEffort", "Less effort", false),
        step("composer.increaseEffort", "More effort", true),
        within("modelPicker.previousProvider".into(), "Previous provider", Rc::new(|menu, window, cx| menu.turn(-1, window, cx))),
        within("modelPicker.nextProvider".into(), "Next provider", Rc::new(|menu, window, cx| menu.turn(1, window, cx))),
    ];
    added.extend((0..menu::JUMPS).map(|at| within(menu::jump_command(at), "Choose model", Rc::new(move |menu, window, cx| menu.jump(at, window, cx)))));
    added.into_iter().for_each(|command| crate::keys::add(command, cx));
}

const MODEL: &str = "modelPicker.toggle";

/// Lets the cards see every key of the window first. Wrap the window's root element.
pub fn keys<E: InteractiveElement>(root: E, pane: &Entity<Pane>) -> E {
    let (pane, released) = (pane.clone(), pane.clone());
    // The cards of a side conversation have the keys while it has the keyboard.
    root.capture_key_down(move |event, window, cx| if crate::side::focused(window, cx).is_none_or(|side| side.read(cx).pane == pane) { pane.update(cx, |pane, cx| pane.key_down(event, window, cx)) }).capture_key_up(move |_, _, cx| released.update(cx, |pane, _| pane.key_up()))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mode {
    pub mode: RuntimeMode,
    /// Why the server's policy does not allow it.
    pub refused: Option<SharedString>,
}

/// What can be chosen for the open thread, and what is.
#[derive(Clone, Debug, PartialEq)]
pub struct Choices {
    pub instances: Vec<Instance>,
    pub selection: Selection,
    /// What the provider says it runs, shown where the selection leaves an option open.
    pub reported: Option<Selection>,
    pub mode: RuntimeMode,
    pub modes: Vec<Mode>,
    /// Instance and model of each favorite.
    pub favorites: HashSet<(SharedString, SharedString)>,
    /// `orchestration:operate`.
    pub can_change: bool,
    /// The thread has a turn, and stays with its provider.
    pub started: bool,
    /// `settings:write`, which favorites take.
    pub can_prefer: bool,
}

impl Default for Choices {
    fn default() -> Self {
        Choices {
            instances: Vec::new(),
            selection: Selection::default(),
            reported: None,
            mode: RuntimeMode::FullAccess,
            modes: Vec::new(),
            favorites: HashSet::new(),
            can_change: false,
            started: false,
            can_prefer: false,
        }
    }
}

impl Choices {
    fn options(&self) -> Vec<Descriptor> {
        find_model(&self.instances, &self.selection).map_or(Vec::new(), |model| options(model, &self.selection))
    }

    fn model_name(&self) -> SharedString {
        let name = find_model(&self.instances, &self.selection).map_or(self.selection.model.clone(), |model| model.name.clone().into());
        if name.is_empty() { "Choose model".into() } else { name }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Picked {
    /// Another model, or another option of it.
    Model(Selection),
    Mode(RuntimeMode),
}

/// A model to put among the favorites, or to take out.
#[derive(Clone, Debug, PartialEq)]
pub struct Favorite {
    pub instance: SharedString,
    pub model: SharedString,
    pub on: bool,
}

pub fn mode_text(mode: &RuntimeMode) -> (&str, &'static str) {
    match mode {
        RuntimeMode::ApprovalRequired => ("Supervised", "Ask before commands and file changes."),
        RuntimeMode::AutoAcceptEdits => ("Auto-accept edits", "Auto-approve edits, ask before other actions."),
        RuntimeMode::Auto => ("Auto", "Supported providers approve routine actions; others still ask."),
        RuntimeMode::FullAccess => ("Full access", "Allow commands and edits without prompts."),
        RuntimeMode::Other(name) => (name, ""),
    }
}

fn mode_icon(mode: &RuntimeMode) -> IconName {
    match mode {
        RuntimeMode::AutoAcceptEdits => IconName::PenLine,
        RuntimeMode::Auto => IconName::ShieldCheck,
        RuntimeMode::FullAccess => IconName::ShieldOff,
        _ => IconName::Lock,
    }
}

/// Where the popup puts the keyboard.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Models,
    Options,
    Permissions,
}

pub struct Pickers {
    pub(crate) choices: Rc<Choices>,
    /// The permissions of a thread that has not started, for the row under the message box.
    pub strip: Entity<Modes>,
    open: Option<(Entity<Menu>, [Subscription; 4])>,
    /// What had the keyboard before the popup opened.
    before: Option<FocusHandle>,
    _picks: Subscription,
}

impl EventEmitter<Picked> for Pickers {}
impl EventEmitter<Favorite> for Pickers {}

impl Pickers {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let strip = cx.new(|cx| Modes::new(window, cx));
        let picks = cx.subscribe(&strip, |this, _, picked, cx| this.pick(picked, cx));
        Pickers { choices: Rc::default(), strip, open: None, before: None, _picks: picks }
    }

    /// Whether there is nothing to pick from.
    pub fn is_empty(&self) -> bool {
        self.choices.instances.is_empty()
    }

    pub fn show(&mut self, choices: Choices, cx: &mut Context<Self>) {
        if choices == *self.choices {
            return;
        }
        self.choices = Rc::new(choices);
        self.strip.update(cx, |modes, cx| modes.show(self.choices.clone(), cx));
        if let Some((menu, _)) = &self.open {
            menu.update(cx, |menu, cx| menu.show(self.choices.clone(), cx));
        }
        cx.notify();
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    fn offers(&self, part: Part) -> bool {
        self.choices.can_change && !self.is_empty() && (part != Part::Options || !self.choices.options().is_empty())
    }

    fn step(&mut self, up: bool, cx: &mut Context<Self>) {
        let Choices { selection, reported, can_change, .. } = &*self.choices;
        if let Some(next) = step_reasoning(&self.choices.options(), selection, reported.as_ref(), up).filter(|_| *can_change) {
            cx.emit(Picked::Model(next));
        }
    }

    fn pick(&mut self, picked: &Picked, cx: &mut Context<Self>) {
        let same = match picked {
            Picked::Model(selection) => *selection == self.choices.selection,
            Picked::Mode(mode) => *mode == self.choices.mode,
        };
        if !same {
            cx.emit(picked.clone());
        }
    }

    /// Opens the popup at a part of it, or goes there. The models' shortcut also closes it.
    fn go(&mut self, part: Part, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_open() && part == Part::Models {
            return self.close(window, cx);
        }
        if !self.offers(part) {
            return;
        }
        if self.open.is_none() {
            self.before = window.focused(cx);
            let menu = cx.new(|cx| Menu::new(self.choices.clone(), window, cx));
            let focus = menu.focus_handle(cx);
            let events = [
                // Something else took the keyboard, such as the palette. A menu of the popup that closes gives it back within a frame.
                cx.on_focus_out(&focus, window, |_, _, window, cx| cx.on_next_frame(window, |this, window, cx| {
                    if window.is_window_active() && this.open.as_ref().is_some_and(|(menu, _)| !menu.focus_handle(cx).contains_focused(window, cx)) {
                        this.close(window, cx);
                    }
                })),
                cx.subscribe(&menu, |this, _, picked: &Picked, cx| this.pick(picked, cx)),
                cx.subscribe(&menu, |_, _, favorite: &Favorite, cx| cx.emit(favorite.clone())),
                cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| this.close(window, cx)),
            ];
            self.open = Some((menu, events));
        }
        if let Some((menu, _)) = &self.open {
            menu.update(cx, |menu, cx| menu.go(part, window, cx));
        }
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Unless a click already gave it to something else.
        let had_keyboard = self.open.take().is_some_and(|(menu, _)| menu.focus_handle(cx).contains_focused(window, cx));
        if let Some(before) = self.before.take().filter(|_| had_keyboard) {
            window.focus(&before, cx);
        }
        cx.notify();
    }
}

/// The icon of something that is on, drawn full.
fn full(path: &str) -> Icon {
    Icon::empty().data(format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="{path}"/></svg>"#).as_bytes())
}

fn bolt() -> Icon {
    full("M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z")
}

fn star() -> Icon {
    full("M11.525 2.295a.53.53 0 0 1 .95 0l2.31 4.679a2.123 2.123 0 0 0 1.595 1.16l5.166.756a.53.53 0 0 1 .294.904l-3.736 3.638a2.123 2.123 0 0 0-.611 1.878l.882 5.14a.53.53 0 0 1-.771.56l-4.618-2.428a2.122 2.122 0 0 0-1.973 0L6.396 21.01a.53.53 0 0 1-.77-.56l.881-5.139a2.122 2.122 0 0 0-.611-1.879L2.16 9.795a.53.53 0 0 1 .294-.906l5.165-.755a2.122 2.122 0 0 0 1.597-1.16z")
}

/// Whether the options ask for a faster answer.
fn runs_fast(options: &[Descriptor]) -> bool {
    options.iter().any(|option| match option {
        Descriptor::Boolean(option) => option.id == "fastMode" && option.current_value == Some(true),
        Descriptor::Select(option) => option.id == "serviceTier" && option.options.iter().any(|choice| Some(&choice.id) == option.current_value.as_ref() && is_fast(choice)),
        Descriptor::Unknown(_) => false,
    })
}

/// A provider's mark, a model and what follows its name, as the message box shows them.
pub fn model_label(name: SharedString, after: Vec<AnyElement>, is_open: bool, cx: &App) -> Div {
    let colors = cx.theme().colors;
    h_flex()
        .min_w_0()
        .gap(px(6.))
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .child(theme::provider_icon(px(16.), cx))
        .child(div().min_w_0().max_w(px(224.)).truncate().text_color(if is_open { colors.foreground } else { colors.foreground.opacity(0.8) }).group_hover("model", |name| name.text_color(colors.foreground)).child(name))
        .when(!after.is_empty(), |line| line.child(h_flex().flex_none().ml(px(-2.)).gap(px(6.)).text_color(if is_open { colors.foreground } else { colors.muted_foreground }).group_hover("model", |after| after.text_color(colors.foreground)).children(after)))
}

impl Render for Pickers {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Choices { selection, reported, can_change, .. } = &*self.choices;
        let options = self.choices.options();
        let word = |text: String| div().max_w(px(96.)).truncate().child(text);
        let effort = match reasoning(&options) {
            Some(Descriptor::Select(option)) => label(option, selection, reported.as_ref()),
            Some(Descriptor::Boolean(option)) => Some(format!("{} {}", option.label, if option.current_value == Some(true) { "On" } else { "Off" })),
            _ => None,
        };
        let has_workflow = options.iter().any(|option| matches!(option, Descriptor::Boolean(option) if option.id == "ultracode" && option.current_value == Some(true)));
        let context = options.iter().find_map(|option| match option {
            Descriptor::Select(option) if option.id == "contextWindow" => label(option, selection, reported.as_ref()),
            _ => None,
        });
        let after = [
            effort.map(|effort| word(effort).into_any_element()),
            runs_fast(&options).then(|| bolt().size(px(12.)).into_any_element()),
            has_workflow.then(|| Icon::new(IconName::Workflow).size(px(12.)).into_any_element()),
            context.map(|context| word(context).text_xs().into_any_element()),
        ];
        let (name, detail) = (self.choices.model_name(), summary(&options, selection, reported.as_ref()));
        let menu = self.open.as_ref().map(|(menu, _)| menu.clone());
        let button = Button::new("pick-model")
            .ghost()
            .group("model")
            .h(px(28.))
            .px_2()
            .min_w(px(52.))
            .flex_shrink(1.)
            .when(menu.is_some(), |button| button.bg(cx.theme().accent))
            .accessibility_label(if detail.is_empty() { name.clone() } else { format!("{name}, {detail}").into() })
            .aria_expanded(menu.is_some())
            .disabled(!can_change)
            .child(model_label(name, after.into_iter().flatten().collect(), menu.is_some(), cx));
        let this = cx.weak_entity();
        Popover::new("model-picker")
            .anchor(Anchor::BottomRight)
            .trigger(button)
            .trigger_style(StyleRefinement::default().min_w_0())
            .open(menu.is_some())
            .when_some(menu.as_ref().map(|menu| menu.read(cx).keyboard(cx)), |popover, focus| popover.track_focus(&focus))
            .on_open_change(move |open, window, cx| {
                let open = *open;
                let _ = this.update(cx, |this, cx| {
                    if open != this.is_open() {
                        if open { this.go(Part::Models, window, cx) } else { this.close(window, cx) }
                    }
                });
            })
            .p_0()
            .when_some(menu, |popover, menu| popover.content(move |_, _, _| menu.clone()))
    }
}
