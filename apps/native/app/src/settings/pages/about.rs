//! The app's version, who manages the environments, and the licences of what it ships.
use crate::settings::{Settings, rows::{Line, note, section}};
use crate::settings::look::Sizes as _;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use serde::Deserialize;
use std::sync::LazyLock;

const PAGE: usize = 60;

#[derive(Default)]
pub struct State {
    query: Option<(Entity<InputState>, Subscription)>,
    shown: usize,
}

pub fn render(this: &mut Settings, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    for remote in &this.hub.read(cx).remotes {
        let Some(organization) = remote.policy()["organization"].as_str() else { continue };
        let help = remote.policy()["supportUrl"].as_str().filter(|url| url.starts_with("https://") || url.starts_with("http://")).map(str::to_owned);
        rows.push(Line::new(format!("organization-{}", remote.id), format!("Organization of {}", remote.label), format!("This environment is managed by {organization}. Some settings and features follow its policy.")).when_some(help, |line, url| line.control(Button::new("help").outline().sm().label("Get help").on_click(move |_, _, cx| crate::links::open(&url, cx)))).into_any_element());
    }
    let version = crate::VERSION;
    let number = div().font_family(cx.theme().mono_font_family.clone()).text_xs().text_color(cx.theme().colors.muted_foreground).child(version);
    rows.push(Line::new("app-version", "Version", "Current version of the application.").beside(number).control(Button::new("copy-version").ghost().small().icon(IconName::Copy).tooltip("Copy version").accessibility_label(format!("Copy version {version}")).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(version.into())))).into_any_element());
    let servers = this.hub.read(cx).remotes.iter().map(|remote| {
        let version = remote.config("environment")["serverVersion"].as_str().map_or("Not connected".to_owned(), |version| format!("rs3 {version}"));
        Line::new(format!("server-{}", remote.id), remote.label.clone(), version).into_any_element()
    }).collect::<Vec<_>>();
    let mut parts = vec![section("App", None, rows, cx)];
    if !servers.is_empty() {
        parts.push(section("Environments", None, servers, cx));
    }
    let view = Button::new("view-licenses").outline().sm().label("View licenses").on_click(cx.listener(|this, _, window, cx| this.show(super::Page::Licenses, window, cx)));
    parts.push(section("Legal", None, vec![Line::new("licenses", "Open source licenses", "Notices for dependencies, assets, and optional tools used by rs3.").control(view).into_any_element()], cx));
    parts
}

#[derive(Deserialize)]
struct Licenses {
    entries: Vec<Entry>,
    texts: Vec<String>,
}

#[derive(Deserialize)]
struct Entry {
    name: String,
    version: String,
    license: String,
    home: String,
    /// Places in `texts`, which holds each text once.
    texts: Vec<usize>,
}

/// Made by `app/licenses/generate.mjs`.
static LICENSES: LazyLock<Licenses> = LazyLock::new(|| serde_json::from_str(include_str!("../../../licenses/licenses.json")).expect("the generated licence list is valid"));

pub fn licenses(this: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    if this.pages.about.query.is_none() {
        let state = cx.new(|cx| InputState::new(window, cx).placeholder("Search packages or licenses"));
        let typing = cx.subscribe(&state, |this, _, event, cx| if matches!(event, InputEvent::Change) {
            this.pages.about.shown = PAGE;
            cx.notify();
        });
        this.pages.about = State { query: Some((state, typing)), shown: PAGE };
    }
    let Some((input, _)) = &this.pages.about.query else { return vec![] };
    let input = input.clone();
    let query = input.read(cx).value().to_lowercase();
    let found: Vec<&Entry> = LICENSES.entries.iter().filter(|entry| query.split_whitespace().all(|word| entry.name.to_lowercase().contains(word) || entry.license.to_lowercase().contains(word))).collect();
    let left = found.len().saturating_sub(this.pages.about.shown);
    let colors = cx.theme().colors;
    let mut rows: Vec<AnyElement> = found.iter().take(this.pages.about.shown).map(|entry| {
        let title = format!("{} {}", entry.name, entry.version).trim_end().to_owned();
        let key = format!("license {title}");
        let is_open = this.open.contains(&key);
        let text = is_open.then(|| {
            let text = entry.texts.iter().map(|at| LICENSES.texts[*at].as_str()).collect::<Vec<_>>().join("\n\n");
            let text = if text.is_empty() { format!("This package ships no license text. It is offered under {}.", entry.license) } else { text };
            v_flex().id("text").max_h(px(320.)).overflow_y_scroll().p_3().rounded(px(6.)).bg(colors.muted).font_family(cx.theme().mono_font_family.clone()).text_xs().whitespace_normal().children(text.lines().map(|line| div().min_h(px(16.)).child(line.to_owned())).collect::<Vec<_>>())
        });
        let home = (!entry.home.is_empty()).then(|| {
            let home = entry.home.clone();
            Button::new("home").ghost().xsmall().child(Icon::new(IconName::ExternalLink).size(px(12.)).text_color(colors.muted_foreground)).tooltip(home.clone()).accessibility_label(format!("Open the page of {title}")).on_click(move |_, _, cx| crate::links::open(&home, cx))
        });
        let words = h_flex()
            .w_full()
            .gap_2()
            .text_sm()
            .child(Icon::new(if is_open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(14.)).flex_none().text_color(colors.muted_foreground))
            .child(div().min_w_0().truncate().child(entry.name.clone()))
            .child(div().flex_none().font_family(cx.theme().mono_font_family.clone()).text_xs().text_color(colors.muted_foreground).child(entry.version.clone()))
            .child(div().flex_1())
            .child(div().max_w(relative(0.5)).truncate().text_xs().text_color(colors.muted_foreground).child(entry.license.clone()));
        let row = Button::new("text").ghost().small().flex_1().min_w_0().h(px(36.)).px_4().rounded(px(0.)).aria_expanded(is_open).accessibility_label(format!("{title}, {}. License text", entry.license)).child(words).on_click(cx.listener(move |this, _, _, cx| this.fold(&key, cx)));
        v_flex()
            .id(ElementId::Name(format!("package-{title}").into()))
            .w_full()
            .child(h_flex().w_full().pr_3().child(row).child(div().w(px(24.)).children(home)))
            .children(text.map(|text| div().px_4().pb_3().child(text)))
            .into_any_element()
    }).collect();
    if rows.is_empty() {
        rows.push(note("No packages match your search.", cx));
    }
    if left > 0 {
        rows.push(h_flex().justify_center().py_2().child(Button::new("more").ghost().sm().label(format!("Show {} more", left.min(PAGE))).on_click(cx.listener(|this, _, _, cx| {
            this.pages.about.shown += PAGE;
            cx.notify();
        }))).into_any_element());
    }
    let search = h_flex().gap_3().child(div().text_xs().text_color(colors.muted_foreground).child(format!("{} notices", LICENSES.entries.len()))).child(div().w(px(260.)).child(Input::new(&input).small().min_h(px(28.)).cleanable(true).aria_label("Search packages or licenses"))).into_any_element();
    vec![section("Third-party notices", Some(search), rows, cx)]
}
