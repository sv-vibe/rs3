//! Small forms in a dialog: a few text fields and switches, with checks and a server's answer.
use crate::settings::look::{Switch};
use gpui_kit::{
    component::{
        color_picker::{ColorPickerState, ColorSelect}, Colorize as _, ActiveTheme as _, Disableable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        dialog::{DialogAction, DialogButtonProps, DialogClose, DialogFooter},
        h_flex,
        input::{Input, InputState, Textarea, TextareaState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::rc::Rc;

type Choices = Rc<dyn Fn(usize, &App) -> Vec<super::picker::Entry>>;

pub enum Kind {
    Picker { parent: usize, enabled_by: usize, choices: Choices, selected: super::picker::Entry },
    Color(Hsla),
    Line,
    /// Never shows what is stored; `true` when something is.
    Secret(bool),
    Lines,
    Switch(bool),
    /// Names, and which is chosen.
    Choice(Vec<SharedString>, usize),
}

pub struct Ask {
    name: SharedString,
    hint: SharedString,
    placeholder: SharedString,
    value: String,
    kind: Kind,
    /// Shown only while the field with this index has this choice.
    only: Option<(usize, usize)>,
}

impl Ask {
    pub fn new(name: impl Into<SharedString>, value: impl Into<String>, kind: Kind) -> Self {
        Self { name: name.into(), hint: "".into(), placeholder: "".into(), value: value.into(), kind, only: None }
    }

    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = hint.into();
        self
    }

    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn only(mut self, field: usize, choice: usize) -> Self {
        self.only = Some((field, choice));
        self
    }
}

enum Held {
    Picked(usize, super::picker::Entry),
    Color(Entity<ColorPickerState>),
    Line(Entity<InputState>),
    Lines(Entity<TextareaState>),
    Switch(bool),
    Choice(Vec<SharedString>, usize),
}

/// What the user entered, field by field.
#[derive(Clone, Debug, PartialEq)]
pub enum Given {
    Text(String),
    Switch(bool),
    Choice(usize),
}

impl Given {
    pub fn text(&self) -> &str {
        if let Given::Text(text) = self { text } else { "" }
    }

    pub fn is_on(&self) -> bool {
        *self == Given::Switch(true)
    }

    pub fn choice(&self) -> usize {
        if let Given::Choice(index) = self { *index } else { 0 }
    }
}

/// Checks and sends the answers. An `Err` stays in the dialog, `Ok` closes it.
pub type Send = Rc<dyn Fn(Vec<Given>, &mut Window, &mut App) -> Result<Task<Result<(), String>>, String>>;

struct Form {
    asks: Vec<Ask>,
    held: Vec<Held>,
    text: SharedString,
    ok: SharedString,
    error: Option<SharedString>,
    is_sending: bool,
    send: Send,
}

pub fn ask(title: impl Into<SharedString>, text: impl Into<SharedString>, ok: impl Into<SharedString>, asks: Vec<Ask>, send: impl Fn(Vec<Given>, &mut Window, &mut App) -> Result<Task<Result<(), String>>, String> + 'static, window: &mut Window, cx: &mut App) {
    let (title, ok): (SharedString, SharedString) = (title.into(), ok.into());
    let held: Vec<Held> = asks
        .iter()
        .map(|ask| match &ask.kind {
            Kind::Picker { parent, selected, .. } => {
                let Kind::Choice(_, index) = asks[*parent].kind else { unreachable!() };
                Held::Picked(index, selected.clone())
            }
            Kind::Color(color) => Held::Color(cx.new(|cx| ColorPickerState::new(window, cx).default_value(*color))),
            Kind::Line => Held::Line(cx.new(|cx| InputState::new(window, cx).placeholder(ask.placeholder.clone()).default_value(ask.value.clone()))),
            Kind::Secret(is_stored) => {
                let placeholder = if *is_stored { "Stored secret, enter a new value to replace".into() } else if ask.placeholder.is_empty() { "Not set".into() } else { ask.placeholder.clone() };
                Held::Line(cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(placeholder)))
            }
            Kind::Lines => Held::Lines(cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 10).placeholder(ask.placeholder.clone()).default_value(ask.value.clone()))),
            Kind::Switch(is_on) => Held::Switch(*is_on),
            Kind::Choice(names, index) => Held::Choice(names.clone(), *index),
        })
        .collect();
    let first = held.iter().find_map(|held| match held {
        Held::Line(state) => Some(state.focus_handle(cx)),
        Held::Lines(state) => Some(state.focus_handle(cx)),
        _ => None,
    });
    let form = cx.new(|_| Form { asks, held, text: text.into(), ok: ok.clone(), error: None, is_sending: false, send: Rc::new(send) });
    let starts = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if starts.replace(false)
            && let Some(first) = &first
        {
            first.focus(window, cx);
        }
        let sending = form.read(cx).is_sending;
        let footer = DialogFooter::new().child(DialogClose::new().child(Button::new("cancel").outline().label("Cancel"))).child(DialogAction::new().child(Button::new("ok").primary().disabled(sending).label(if sending { "Saving…".into() } else { ok.clone() })));
        let submit = form.clone();
        // A click beside it would lose what was typed. Escape and Cancel close it.
        dialog.title(title.clone()).w(px(480.)).overlay_closable(false).child(form.clone()).footer(footer).button_props(DialogButtonProps::default().ok_text(ok.clone()).show_cancel(true)).on_ok(move |_, window, cx| {
            submit.update(cx, |form, cx| form.submit(window, cx));
            false
        })
    });
}

impl Form {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_sending {
            return;
        }
        let given = self
            .held
            .iter()
            .zip(&self.asks)
            .map(|(held, ask)| match held {
                Held::Picked(index, entry) => {
                    let Kind::Picker { parent, .. } = ask.kind else { unreachable!() };
                    Given::Text(if matches!(&self.held[parent], Held::Choice(_, current) if current == index) { entry.value.clone() } else { String::new() })
                }
                Held::Color(state) => Given::Text(state.read(cx).value().map(|value| value.to_hex()).unwrap_or_default()),
                Held::Line(state) => Given::Text(state.read(cx).value().trim().to_owned()),
                Held::Lines(state) => Given::Text(state.read(cx).value().trim().to_owned()),
                Held::Switch(is_on) => Given::Switch(*is_on),
                Held::Choice(_, index) => Given::Choice(*index),
            })
            .collect();
        let send = self.send.clone();
        let view = cx.entity();
        // `send` may read the view that opened this dialog, so it runs outside this update.
        window.defer(cx, move |window, cx| {
            let sent = send(given, window, cx);
            view.update(cx, |this, cx| this.sent(sent, window, cx));
        });
    }

    fn sent(&mut self, sent: Result<Task<Result<(), String>>, String>, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        match sent {
            Err(why) => self.error = Some(why.into()),
            Ok(sent) => {
                self.is_sending = true;
                cx.spawn_in(window, async move |this, cx| {
                    let result = sent.await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.is_sending = false;
                        match result {
                            Ok(()) => window.close_dialog(cx),
                            Err(why) => this.error = Some(why.into()),
                        }
                        window.refresh();
                    });
                })
                .detach();
            }
        }
        window.refresh();
        cx.notify();
    }
}

/// A field needs its choice, and the field with that choice has to show too.
fn is_shown(asks: &[Ask], chosen: &[usize], ask: &Ask) -> bool {
    if let Kind::Picker { enabled_by, .. } = ask.kind && chosen[enabled_by] == 0 { return false; }
    ask.only.is_none_or(|(field, choice)| chosen[field] == choice && is_shown(asks, chosen, &asks[field]))
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let chosen: Vec<usize> = self.held.iter().map(|held| if let Held::Choice(_, index) = held { *index } else { usize::MAX }).collect();
        let fields = self.asks.iter().zip(&self.held).enumerate().filter(|(_, (ask, _))| is_shown(&self.asks, &chosen, ask)).map(|(index, (ask, held))| {
            let name = ask.name.clone();
            let label = div().text_sm().font_weight(FontWeight::MEDIUM).child(name.clone());
            let hint = (!ask.hint.is_empty()).then(|| div().text_xs().text_color(colors.muted_foreground).child(ask.hint.clone()));
            match held {
                Held::Switch(is_on) => h_flex()
                    .gap_3()
                    .child(v_flex().flex_1().min_w_0().child(label).children(hint))
                    .child(Switch::new(("switch", index)).checked(*is_on).accessibility_label(name).on_click(cx.listener(move |this, on: &bool, _, cx| {
                        this.held[index] = Held::Switch(*on);
                        cx.notify();
                    })))
                    .into_any_element(),
                Held::Choice(names, current) if names.len() > 8 => {
                    let view = cx.entity();
                    let options = names.iter().enumerate().map(|(at, option)| (option.clone(), at == *current, None)).collect();
                    let menu = super::rows::choice(format!("choice-{index}"), name, names[*current].clone(), options, self.is_sending, move |at, _, cx| view.update(cx, |this, cx| {
                        if let Held::Choice(_, current) = &mut this.held[index] {
                            *current = at;
                        }
                        cx.notify();
                    }), cx);
                    v_flex().gap_1p5().child(label).child(h_flex().child(menu)).children(hint).into_any_element()
                }
                Held::Choice(names, current) => v_flex()
                    .gap_1p5()
                    .child(label)
                    .child(h_flex().id(("choice", index)).role(Role::RadioGroup).aria_label(name).flex_wrap().gap_1().children(names.iter().enumerate().map(|(at, option)| {
                        let is_current = at == *current;
                        Button::new(("option", at)).map(|button| if is_current { button.primary() } else { button.outline() }).label(option.clone()).toggled(is_current).on_click(cx.listener(move |this, _, _, cx| {
                            if let Held::Choice(_, current) = &mut this.held[index] {
                                *current = at;
                            }
                            cx.notify();
                        }))
                    })))
                    .children(hint)
                    .into_any_element(),
                Held::Picked(at, selected) => {
                    let Kind::Picker { parent, choices, .. } = &ask.kind else { unreachable!() };
                    let parent = chosen[*parent];
                    let choices = choices.clone();
                    let current = (*at == parent).then(|| selected.value.clone()).unwrap_or_default();
                    let title = if current.is_empty() { ask.placeholder.clone() } else { selected.title.clone() };
                    let button = Button::new(("pick", index)).outline().label(title).accessibility_label(name.clone()).on_click(cx.listener(move |_, _, window, cx| {
                        let entries = choices(parent, cx);
                        let form = cx.entity();
                        super::picker::open(name.clone(), entries.clone(), Some(current.clone()), move |value, _, cx| {
                            if let Some(entry) = entries.iter().find(|entry| entry.value == value) {
                                form.update(cx, |form, cx| {
                                    form.held[index] = Held::Picked(parent, entry.clone());
                                    cx.notify();
                                });
                            }
                        }, window, cx);
                    }));
                    v_flex().gap_1p5().child(label).child(h_flex().child(button)).children(hint).into_any_element()
                }
                Held::Color(state) => h_flex().justify_between().child(label).child(ColorSelect::new(state).accessibility_label(name)).into_any_element(),
                Held::Line(state) => v_flex().gap_1p5().child(label).child(Input::new(state).aria_label(name).disabled(self.is_sending)).children(hint).into_any_element(),
                Held::Lines(state) => v_flex().gap_1p5().child(label).child(Textarea::new(state).aria_label(name).disabled(self.is_sending)).children(hint).into_any_element(),
            }
        });
        let _ = &self.ok;
        v_flex()
            .id("form")
            .max_h(px(560.))
            .overflow_y_scroll()
            .gap_4()
            .when(!self.text.is_empty(), |form| form.child(div().text_sm().text_color(colors.muted_foreground).child(self.text.clone())))
            .children(fields)
            .children(self.error.clone().map(|error| div().id("error").role(Role::Alert).aria_label(error.clone()).text_sm().text_color(colors.danger).child(error)))
    }
}

/// Asks before something that cannot be taken back.
pub fn confirm(title: impl Into<SharedString>, text: impl Into<SharedString>, ok: impl Into<SharedString>, then: impl Fn(&mut Window, &mut App) + 'static, window: &mut Window, cx: &mut App) {
    let (title, text, ok): (SharedString, SharedString, SharedString) = (title.into(), text.into(), ok.into());
    let then = Rc::new(then);
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let then = then.clone();
        dialog.title(title.clone()).description(text.clone()).ok_text(ok.clone()).ok_variant(ButtonVariant::Danger).show_cancel(true).on_ok(move |_, window, cx| {
            then(window, cx);
            true
        })
    });
}

/// Asks where a project that the nodes of a group share is removed. `then` hears whether on all of them.
pub fn confirm_removal(title: impl Into<SharedString>, text: impl Into<SharedString>, here: &'static str, then: impl Fn(bool, &mut Window, &mut App) + 'static, window: &mut Window, cx: &mut App) {
    let (title, text): (SharedString, SharedString) = (title.into(), text.into());
    let then = Rc::new(then);
    window.open_dialog(cx, move |dialog, _, cx| {
        let answer = |everywhere: bool| {
            let then = then.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                window.close_dialog(cx);
                then(everywhere, window, cx);
            }
        };
        let buttons = h_flex()
            .flex_wrap()
            .gap_2()
            .justify_end()
            .child(Button::new("cancel").outline().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
            .child(Button::new("remove-everywhere").danger().outline().label("Remove on all nodes").on_click(answer(true)))
            .child(Button::new("remove-here").danger().label(here).on_click(answer(false)));
        dialog.title(title.clone()).w(px(520.)).child(div().text_sm().text_color(cx.theme().colors.muted_foreground).child(text.clone())).footer(buttons)
    });
}

pub const SHARED_PROJECT: &str = "Other nodes of the group have this project too. Removing it on all nodes also deletes its threads there.";
