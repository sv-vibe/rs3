//! What an environment has for version control: Git and the GitLab command-line tool.
use super::some;
use crate::settings::{Settings, rows::{Line, note, problem, section}, rpc::DiscoverSourceControl};
use crate::settings::look::{Switch};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::settings::scoped::Change;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct State {
    found: HashMap<String, Result<Value, String>>,
    asking: HashSet<String>,
}

pub fn refresh(this: &mut Settings, cx: &mut Context<Settings>) {
    if this.now.scope.is_project() {
        return;
    }
    for id in this.now.targets.iter().map(|target| target.environment.clone()).collect::<Vec<_>>() {
        if !this.pages.source_control.found.contains_key(&id) {
            scan(this, id, cx);
        }
    }
}

fn scan(this: &mut Settings, id: String, cx: &mut Context<Settings>) {
    if !this.pages.source_control.asking.insert(id.clone()) {
        return;
    }
    let work = this.hub.read(cx).call::<DiscoverSourceControl>(&id, json!({}), cx);
    cx.spawn(async move |this, cx| {
        let result = work.await;
        let _ = this.update(cx, |this, cx| {
            this.pages.source_control.asking.remove(&id);
            this.pages.source_control.found.insert(id, result);
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

pub fn render(this: &mut Settings, _: &mut Window, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    if this.now.scope.is_project() {
        return vec![];
    }
    let many = this.now.targets.len() > 1;
    let mut parts = Vec::new();
    for target in this.now.targets.clone() {
        let id = target.environment.clone();
        let state = &this.pages.source_control;
        let scanning = state.asking.contains(&id);
        let list = |kind: &str| match state.found.get(&id) {
            Some(Ok(found)) => found[kind].as_array().cloned().unwrap_or_default(),
            _ => vec![],
        };
        let (systems, providers) = (list("versionControlSystems"), list("sourceControlProviders"));
        let failure = state.found.get(&id).and_then(|found| found.as_ref().err()).cloned();
        let name = |title: &str| if many { format!("{title} on {}", target.label) } else { title.to_owned() };
        let empty = |rows: &[Value]| rows.is_empty().then(|| match &failure {
            Some(why) => problem(why.clone(), cx),
            None => note(if scanning { "Checking…" } else { "Nothing detected yet" }, cx),
        });
        let system_rows = systems.iter().map(|item| tool_row(item, cx).into_any_element()).chain(empty(&systems)).collect();
        let offered = target.settings["offeredSourceControlProviders"].clone();
        let hub = this.hub.read(cx);
        let locked = super::managed(this, &id, "offeredSourceControlProviders", cx).is_some() || !hub.remote(&id).is_some_and(|remote| remote.may("settings:write"));
        let provider_rows: Vec<AnyElement> = providers.iter().map(|item| {
            let kind = item["kind"].as_str().unwrap_or_default().to_owned();
            let auth = &item["auth"];
            let who = [some(&auth["account"]), some(&auth["host"])].into_iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" on ");
            let signed_in = match auth["status"].as_str() {
                Some("authenticated") => Some(if who.is_empty() { "Signed in".to_owned() } else { format!("Signed in as {who}") }),
                Some("unauthenticated") => Some("Not signed in".into()),
                _ => None,
            };
            let detail = some(&auth["detail"]).as_str().filter(|detail| item["status"] == "available" && !detail.is_empty()).map(str::to_owned);
            let is_offered = offered[&kind] != false;
            let environment = id.clone();
            let muted = cx.theme().colors.muted_foreground;
            let small = move |text: String| div().text_xs().text_color(muted).child(text);
            tool_row(item, cx)
                .when_some(signed_in, |line, text| line.below(small(text)))
                .when_some(detail, |line, text| line.below(small(text)))
                .control(Switch::new("offer").checked(is_offered).disabled(locked).accessibility_label("Offer when adding or publishing a project").tooltip("Offer when adding or publishing a project").on_click(cx.listener(move |this, on: &bool, _, cx| {
                    let choice = rs3_core::settings::scope::Choice { environment: Some(environment.clone()), ..Default::default() };
                    let scope = rs3_core::settings::scope::resolve(&choice, &[], &this.now.known);
                    let change = Change::Set(json!({ "offeredSourceControlProviders": { kind.as_str(): on } }));
                    this.hub.update(cx, |hub, cx| hub.save(&scope, change, false, cx));
                })))
                .into_any_element()
        }).chain(empty(&providers)).collect();
        let rescan = Button::new("rescan").ghost().xsmall().icon(IconName::RefreshCw).disabled(scanning).tooltip("Rescan Git and hosting integrations").accessibility_label("Rescan Git and hosting integrations").on_click(cx.listener(move |this, _, _, cx| scan(this, id.clone(), cx)));
        parts.push(section(name("Version Control"), Some(rescan.into_any_element()), system_rows, cx));
        parts.push(section(name("Source control providers"), None, provider_rows, cx));
    }
    parts
}

fn tool_row(item: &Value, cx: &App) -> Line {
    let colors = cx.theme().colors;
    let text = |key: &str| item[key].as_str().unwrap_or_default().to_owned();
    let is_here = item["status"] == "available";
    let version = some(&item["version"]).as_str().unwrap_or_default().to_owned();
    let words = if item["implemented"] == false { format!("Support for {} is coming soon.", text("label")) } else if is_here { "Available".to_owned() } else { format!("Not available on this server: {}", text("installHint")) };
    let tone = if item["implemented"] == false { colors.muted_foreground.opacity(0.3) } else if is_here { colors.success } else { colors.warning };
    let number = (is_here && !version.is_empty()).then(|| div().font_family(cx.theme().mono_font_family.clone()).text_xs().text_color(colors.muted_foreground).child(version));
    let line = Line::new(format!("tool-{}", text("kind")), text("label"), words).beside(div().size(px(7.)).rounded_full().bg(tone));
    match number {
        Some(number) => line.beside(number),
        None => line,
    }
}
