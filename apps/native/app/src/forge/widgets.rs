//! Small parts the forge pages share.
use crate::{live::Live, model::now};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Selectable, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        input::{Input, InputEvent, InputState},
        notification::{Notification, NotificationType},
        popover::Popover,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::forge::list::time;
use rs3_wire::generated::{IssueActor as Actor, IssueLabel as Label, IssueReaction as Reaction, PullRequestCheckStatus as Check, PullRequestMergeability as Mergeability, PullRequestState as State};
use std::{collections::BTreeSet, rc::Rc, sync::{Arc, LazyLock}};

pub fn amber(cx: &App) -> Hsla {
    if cx.theme().is_dark() { rgb(0xfbbf24).into() } else { rgb(0xb45309).into() }
}

pub fn green(cx: &App) -> Hsla {
    if cx.theme().is_dark() { rgb(0x34d399).into() } else { rgb(0x047857).into() }
}

pub fn violet(cx: &App) -> Hsla {
    if cx.theme().is_dark() { rgb(0xa78bfa).into() } else { rgb(0x7c3aed).into() }
}

/// How long ago something was, such as `5m ago`.
pub fn ago(iso: &str) -> SharedString {
    let Some(at) = time(iso) else { return "".into() };
    let minutes = (now() - at).max(0) / 60_000;
    match minutes {
        0 => "just now".into(),
        1..60 => format!("{minutes}m ago").into(),
        60..1440 => format!("{}h ago", minutes / 60).into(),
        1440..43_200 => format!("{}d ago", minutes / 1440).into(),
        43_200..525_600 => format!("{}mo ago", minutes / 43_200).into(),
        _ => format!("{}y ago", minutes / 525_600).into(),
    }
}

pub fn plural(count: usize, one: &str) -> String {
    if count == 1 { format!("1 {one}") } else { format!("{count} {one}s") }
}

/// The icon, colour and name of a merge request's state.
pub fn state(state: &State, is_draft: bool, mergeability: Option<&Mergeability>, cx: &App) -> (IconName, Hsla, &'static str) {
    match state {
        State::Merged => (IconName::GitMerge, violet(cx), "Merged"),
        State::Closed => (IconName::GitPullRequestClosed, cx.theme().danger, "Closed"),
        _ if is_draft => (IconName::GitPullRequestDraft, cx.theme().muted_foreground, "Draft"),
        _ if mergeability == Some(&Mergeability::Conflicting) => (IconName::GitPullRequest, cx.theme().danger, "Has conflicts"),
        _ => (IconName::GitPullRequest, green(cx), "Open"),
    }
}

pub fn check(status: &Check, cx: &App) -> (IconName, Hsla, &'static str) {
    let muted = cx.theme().muted_foreground;
    match status {
        Check::Pending => (IconName::CircleDot, amber(cx), "Running"),
        Check::ActionRequired => (IconName::CircleDot, amber(cx), "Awaiting action"),
        Check::Success => (IconName::CircleCheck, green(cx), "Passed"),
        Check::Failure => (IconName::CircleX, cx.theme().danger, "Failed"),
        Check::Cancelled => (IconName::OctagonX, muted, "Cancelled"),
        Check::Skipped => (IconName::CircleSlash, muted, "Skipped"),
        _ => (IconName::CircleDashed, muted, "Neutral"),
    }
}

pub fn login(actor: Option<&Actor>) -> SharedString {
    actor.map_or("ghost".into(), |actor| actor.login.clone().into())
}

fn drawn(width: f32, height: f32, view: &str, body: &str) -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Svg, format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{view}" width="{width}" height="{height}">{body}</svg>"#).into_bytes()))
}

const GITLAB: &str = r##"<path fill="#E24329" d="m31.46 12.78-.04-.12-4.35-11.35A1.14 1.14 0 0 0 25.94.6c-.24 0-.47.1-.66.24-.19.15-.33.36-.39.6l-2.94 9h-11.9l-2.94-9A1.14 1.14 0 0 0 6.07.58a1.15 1.15 0 0 0-1.14.72L.58 12.68l-.05.11a8.1 8.1 0 0 0 2.68 9.34l.02.01.04.03 6.63 4.97 3.28 2.48 2 1.52a1.35 1.35 0 0 0 1.62 0l2-1.52 3.28-2.48 6.67-5h.02a8.09 8.09 0 0 0 2.7-9.36Z"/><path fill="#FC6D26" d="m31.46 12.78-.04-.12a14.75 14.75 0 0 0-5.86 2.64l-9.55 7.24 6.09 4.6 6.67-5h.02a8.09 8.09 0 0 0 2.67-9.36Z"/><path fill="#FCA326" d="m9.9 27.14 3.28 2.48 2 1.52a1.35 1.35 0 0 0 1.62 0l2-1.52 3.28-2.48-6.1-4.6-6.07 4.6Z"/><path fill="#FC6D26" d="M6.44 15.3a14.71 14.71 0 0 0-5.86-2.63l-.05.12a8.1 8.1 0 0 0 2.68 9.34l.02.01.04.03 6.63 4.97 6.1-4.6-9.56-7.24Z"/>"##;

/// GitLab's mark, from `packages/source-control-gitlab/src/shared/icon.ts`.
pub fn gitlab(size: Pixels) -> Img {
    static DRAWN: LazyLock<Arc<Image>> = LazyLock::new(|| drawn(64., 64., "0 0 32 32", GITLAB));
    img(DRAWN.clone()).flex_none().size(size)
}

/// A branch that has not come back yet, over a list without merge requests.
pub fn branch(cx: &App) -> Img {
    static DRAWN: LazyLock<[Arc<Image>; 2]> = LazyLock::new(|| {
        ["#71717a", "#a1a1a1"].map(|tone| {
            drawn(240., 144., "0 0 120 72", &format!(r##"<g fill="none" stroke="{tone}" stroke-width="2" stroke-linecap="round"><path stroke-opacity=".3" d="M10 58h100"/><g stroke-opacity=".6" fill="{tone}" fill-opacity=".15"><circle cx="10" cy="58" r="5"/><circle cx="110" cy="58" r="5"/></g><path stroke-opacity=".6" d="M30 58c0-18 8-26 24-26h4"/><path stroke-opacity=".5" stroke-dasharray="2 7" d="M90 58c0-18-8-26-24-26h-4"/><circle stroke-opacity=".45" cx="60" cy="32" r="4"/></g>"##))
        })
    });
    img(DRAWN[usize::from(cx.theme().is_dark())].clone()).flex_none().w(px(128.)).h(px(80.))
}

/// The first letter of a name in a circle. Pictures would be read from the forge's host.
pub fn avatar(name: &str, cx: &App) -> Div {
    let letter = name.chars().next().unwrap_or('?').to_uppercase().to_string();
    let colors = cx.theme().colors;
    h_flex().size(px(18.)).flex_none().justify_center().rounded_full().bg(colors.foreground.opacity(0.1)).text_size(px(10.)).font_weight(FontWeight::MEDIUM).text_color(colors.muted_foreground).child(letter)
}

pub fn person(actor: Option<&Actor>, cx: &App) -> Div {
    let name = login(actor);
    h_flex().gap(px(6.)).min_w_0().child(avatar(&name, cx)).child(div().min_w_0().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(name))
}

fn color(hex: Option<&str>) -> Option<Hsla> {
    let hex = hex?.trim().trim_start_matches('#');
    (hex.len() == 6).then(|| u32::from_str_radix(hex, 16).ok()).flatten().map(|value| rgb(value).into())
}

pub fn chip(name: &str, hex: Option<&str>, cx: &App) -> Div {
    let colors = cx.theme().colors;
    let tone = color(hex);
    h_flex()
        .flex_none()
        .max_w(px(160.))
        .h(px(20.))
        .px(px(7.))
        .gap(px(5.))
        .rounded_full()
        .border_1()
        .border_color(tone.map_or(colors.border, |tone| tone.opacity(0.45)))
        .bg(tone.map_or(colors.secondary, |tone| tone.opacity(0.14)))
        .text_xs()
        .children(tone.map(|tone| div().flex_none().size(px(7.)).rounded_full().bg(tone)))
        .child(div().min_w_0().truncate().child(name.to_owned()))
}

pub fn label(label: &Label, cx: &App) -> Div {
    chip(&label.name, label.color.as_deref(), cx)
}

pub fn stat(additions: i64, deletions: i64, cx: &App) -> Option<Div> {
    (additions + deletions > 0).then(|| h_flex().flex_none().gap_1().text_xs().child(div().text_color(green(cx)).child(format!("+{additions}"))).child(div().text_color(cx.theme().danger).child(format!("-{deletions}"))))
}

pub fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_sm().text_color(cx.theme().muted_foreground).child(text.into())
}

/// A page or a part of one that has nothing to show.
pub fn empty(title: impl Into<SharedString>, text: impl Into<SharedString>, cx: &App) -> Div {
    let (title, text) = (title.into(), text.into());
    v_flex().w_full().items_center().justify_center().gap_1().px_6().py_10().child(div().text_base().font_weight(FontWeight::MEDIUM).child(title)).when(!text.is_empty(), |lines| lines.child(muted(text, cx).text_center()))
}

/// Something that failed, and a way to try again.
pub fn failure(id: &'static str, text: SharedString, cx: &App, retry: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    h_flex()
        .id(id)
        .role(Role::Alert)
        .aria_label(text.clone())
        .w_full()
        .gap_3()
        .px_3()
        .py_2()
        .rounded(px(10.))
        .border_1()
        .border_color(cx.theme().danger.opacity(0.4))
        .text_sm()
        .child(div().flex_1().min_w_0().child(text))
        .child(Button::new("retry").outline().small().label("Retry").on_click(retry))
}

pub fn told(title: impl Into<SharedString>, text: impl Into<SharedString>, failed: bool, window: &mut Window, cx: &mut App) {
    let text = text.into();
    // At the right it would lie on the page's own buttons.
    let note = Notification::new().placement(Anchor::TopCenter).title(title.into()).when(!text.is_empty(), |note| note.message(text)).with_type(if failed { NotificationType::Error } else { NotificationType::Success }).autohide(!failed);
    window.push_notification(note, cx);
}

pub const REACTIONS: [(&str, &str, &str); 8] =
    [("thumbs-up", "👍", "thumbs up"), ("thumbs-down", "👎", "thumbs down"), ("laugh", "😄", "laugh"), ("hooray", "🎉", "hooray"), ("confused", "😕", "confused"), ("heart", "❤️", "heart"), ("rocket", "🚀", "rocket"), ("eyes", "👀", "eyes")];

type React = Rc<dyn Fn(&'static str, bool, &mut Window, &mut App)>;

/// Reactions, and a menu with those not given yet. `on_react` gets the reaction and whether it is given now.
pub fn reactions(id: impl Into<SharedString>, given: &[Reaction], can_react: bool, on_react: impl Fn(&'static str, bool, &mut Window, &mut App) + 'static, cx: &App) -> Option<Stateful<Div>> {
    if given.is_empty() && !can_react {
        return None;
    }
    let (id, on_react): (SharedString, React) = (id.into(), Rc::new(on_react));
    let held = REACTIONS.iter().filter_map(|known| Some((known, given.iter().find(|reaction| reaction.content.as_str() == known.0)?)));
    let buttons = held.map(|((content, emoji, name), reaction)| {
        let (mine, act) = (reaction.viewer_has_reacted, on_react.clone());
        let people = reaction.actors.join(", ");
        Button::new(ElementId::Name(format!("{id}-{content}").into()))
            .outline()
            .xsmall()
            .selected(mine)
            .when(mine, |button| button.border_color(cx.theme().primary))
            .label(format!("{emoji} {}", reaction.count))
            .accessibility_label(format!("{name}, {}", plural(reaction.count.max(0) as usize, "reaction")))
            .tooltip(if people.is_empty() { format!("{} reacted with {name} emoji", reaction.count) } else { format!("{people} reacted with {name} emoji") })
            .when(can_react, |button| button.on_click(move |_, window, cx| act(content, !mine, window, cx)))
    });
    let bar = h_flex().id(id.clone()).flex_wrap().gap_1().children(buttons.collect::<Vec<_>>());
    if !can_react {
        return Some(bar);
    }
    let missing: Vec<_> = REACTIONS.iter().filter(|known| !given.iter().any(|reaction| reaction.content.as_str() == known.0)).collect();
    let add = Popover::new(ElementId::Name(format!("{id}-more").into())).trigger(Button::new("add").ghost().xsmall().icon(IconName::HeartPlus).accessibility_label("Add reaction").tooltip("Add reaction")).content(move |_, _, cx| {
        let popover = cx.entity();
        h_flex().gap_1().children(missing.iter().map(|(content, emoji, name)| {
            let (act, popover) = (on_react.clone(), popover.clone());
            Button::new(*content).ghost().small().label(*emoji).accessibility_label(*name).tooltip(*name).on_click(move |_, window, cx| {
                popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                act(content, true, window, cx);
            })
        }).collect::<Vec<_>>())
    });
    Some(bar.child(add))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub id: SharedString,
    pub label: SharedString,
    pub detail: SharedString,
    pub color: Option<String>,
}

/// A searchable list to tick entries of. What it holds is only used once it closes.
pub struct Picker {
    input: Entity<InputState>,
    title: SharedString,
    choices: Vec<Choice>,
    pub chosen: BTreeSet<SharedString>,
    /// What to say in place of the choices.
    note: Option<SharedString>,
    /// Ticking one unticks the others.
    single: bool,
}

pub struct Picked;

impl EventEmitter<Picked> for Picker {}

impl Picker {
    pub fn new(title: &'static str, placeholder: &'static str, single: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        cx.subscribe(&input, |_, _, event, cx| if matches!(event, InputEvent::Change) {
            cx.notify();
        })
        .detach();
        Self { input, title: title.into(), choices: vec![], chosen: BTreeSet::new(), note: Some("Loading...".into()), single }
    }

    pub fn offer(&mut self, choices: Vec<Choice>, cx: &mut Context<Self>) {
        (self.choices, self.note) = (choices, None);
        cx.notify();
    }

    pub fn say(&mut self, note: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(note.into());
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.focus_handle(cx).focus(window, cx);
    }

    fn toggle(&mut self, id: &SharedString, on: bool, cx: &mut Context<Self>) {
        if self.single {
            self.chosen.clear();
        }
        if on {
            self.chosen.insert(id.clone());
        } else {
            self.chosen.remove(id);
        }
        cx.emit(Picked);
        cx.notify();
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.input.read(cx).value().trim().to_lowercase();
        let matching: Vec<&Choice> = self.choices.iter().filter(|choice| query.is_empty() || format!("{} {}", choice.label, choice.detail).to_lowercase().contains(&query)).take(100).collect();
        let note = self.note.clone().or_else(|| matching.is_empty().then(|| "Nothing matches".into()));
        let rows: Vec<_> = matching
            .into_iter()
            .map(|choice| {
                let id = choice.id.clone();
                let dot = color(choice.color.as_deref()).map(|tone| div().flex_none().size(px(8.)).rounded_full().bg(tone));
                h_flex()
                    .gap_2()
                    .min_h(px(28.))
                    .child(Checkbox::new(ElementId::Name(choice.id.clone())).checked(self.chosen.contains(&choice.id)).label(choice.label.clone()).on_click(cx.listener(move |this, on: &bool, _, cx| this.toggle(&id, *on, cx))))
                    .children(dot)
                    .when(!choice.detail.is_empty() && choice.detail != choice.label, |row| row.child(div().min_w_0().truncate().text_xs().text_color(cx.theme().muted_foreground).child(choice.detail.clone())))
            })
            .collect();
        v_flex()
            .id("picker")
            .role(Role::Dialog)
            .aria_label(self.title.clone())
            .w(px(280.))
            .gap_2()
            .child(Input::new(&self.input).small().aria_label(self.title.clone()))
            .child(v_flex().id("choices").max_h(px(260.)).overflow_y_scroll().children(rows).children(note.map(|note| muted(note, cx).py_1())))
    }
}

/// Texts of this machine that a page wrote and has not sent.
pub fn kept(live: &Entity<Live>, group: &str, key: &str, cx: &App) -> serde_json::Value {
    live.read(cx).recall().forge[group][key].clone()
}

pub fn keep(live: &Entity<Live>, group: &'static str, key: String, value: serde_json::Value, cx: &App) {
    live.read(cx).remember(move |preferences| {
        if !preferences.forge.is_object() {
            preferences.forge = serde_json::json!({});
        }
        let group = &mut preferences.forge[group];
        if !group.is_object() {
            *group = serde_json::json!({});
        }
        match value {
            serde_json::Value::Null => drop(group.as_object_mut().and_then(|group| group.remove(&key))),
            value => group[key] = value,
        }
    });
}
