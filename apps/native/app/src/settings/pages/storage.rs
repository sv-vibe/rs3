//! Cleaning up worktrees and logs, background work, and the server's database.
use super::providers::report;
use crate::{
    live::Notice,
    settings::{
        Settings,
        dialogs::{Ask, Kind, ask, confirm},
        hub::Watching,
        rows::{Line, choice, note, section},
        rpc::{CleanupReport, DatabaseStorage, ReclaimDatabase, RunCleanup},
        table::{SETTINGS, Setting},
        time,
    },
};
use crate::settings::look::{Sizes as _};
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::settings::{background, project::Source, scoped::Change};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct State {
    watching: HashMap<String, Vec<Watching>>,
    /// Each environment's last cleanup, null before the first one.
    reports: HashMap<String, Value>,
    running: HashSet<String>,
    databases: HashMap<String, Value>,
}

pub fn refresh(this: &mut Settings, cx: &mut Context<Settings>) {
    let ready: Vec<String> = this.now.targets.iter().map(|target| target.environment.clone()).collect();
    for id in ready {
        if this.pages.storage.watching.contains_key(&id) {
            continue;
        }
        let hub = this.hub.read(cx);
        let Some(remote) = hub.remote(&id) else { continue };
        let hear = |keep: fn(&mut State) -> &mut HashMap<String, Value>| {
            let (view, id) = (cx.entity().downgrade(), id.clone());
            move |event: Result<Value, String>, cx: &mut App| {
                let Ok(found) = event else { return };
                let _ = view.update(cx, |this, cx| {
                    keep(&mut this.pages.storage).insert(id.clone(), found);
                    cx.notify();
                });
            }
        };
        let report = remote.can("storageCleanupRun").then(|| hub.watch::<CleanupReport>(&id, json!({}), hear(|state| &mut state.reports), cx));
        let database = remote.can("databaseStorage").then(|| hub.watch::<DatabaseStorage>(&id, json!({}), hear(|state| &mut state.databases), cx));
        this.pages.storage.watching.insert(id, [report, database].into_iter().flatten().flatten().collect());
    }
}

/// A project inherits its environment's rules, has its own, or keeps every worktree. Environments
/// have no such choice: each rule is on or off.
pub fn cleanup_mode(this: &mut Settings, setting: &Setting, _: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let shown = this.shown(setting, cx);
    let setting = SETTINGS.iter().find(|held| held.key == setting.key && held.fields == setting.fields).expect("this row's own entry");
    let is_own = shown.source == Some(Source::Project);
    let view = cx.entity();
    let current = if !is_own { 0 } else if shown.value == "off" { 1 } else { 2 };
    let names = ["Inherit", "Off", "Custom"];
    let options = names.iter().enumerate().map(|(index, name)| ((*name).into(), !shown.is_mixed && index == current, None)).collect();
    choice("cleanup-mode", setting.title, if shown.is_mixed { "Mixed" } else { names[current] }, options, shown.lock.is_some(), move |index, _, cx| {
        view.update(cx, |this, cx| match index {
            0 => this.save(Change::Clear { keys: vec!["worktreeCleanup"], fields: vec![] }, cx),
            1 => this.save(Change::Set(json!({ "worktreeCleanup": { "mode": "off" } })), cx),
            _ => this.save(Change::Set(json!({ "worktreeCleanup": { "mode": "custom", "rules": {} } })), cx),
        });
    }, cx)
}

/// What the last cleanup did, and running it now.
pub fn cleanup(this: &mut Settings, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    if this.now.scope.is_project() {
        return vec![];
    }
    let targets: Vec<(String, String)> = this.now.targets.iter().map(|target| (target.environment.clone(), target.label.clone())).collect();
    let many = targets.len() > 1;
    let muted = cx.theme().colors.muted_foreground;
    let mut rows = Vec::new();
    for (id, label) in targets {
        let hub = this.hub.read(cx);
        let Some(remote) = hub.remote(&id).filter(|remote| remote.can("storageCleanupRun")) else { continue };
        let settings = this.now.environments.iter().find(|environment| environment.id == id).and_then(|environment| environment.settings.as_ref());
        let has_rule = settings.is_some_and(|settings| {
            let rules = rs3_core::settings::project::worktree_cleanup(settings, None);
            let cleans = settings["worktreeCleanup"]["mode"] != "off" && rules.iter().any(|(key, value)| key != "worktreeKeepWhen" && (value == true || value.is_number()));
            cleans || settings["storageCleanup"]["logsAfterDays"].is_number()
        });
        let may = remote.may("environment:maintain") || remote.may("settings:write");
        let running = this.pages.storage.running.contains(&id);
        let report = this.pages.storage.reports.get(&id);
        let text = match report {
            None => "Loading last run…".to_owned(),
            Some(Value::Null) => "Cleanup hasn't run yet.".into(),
            Some(report) => {
                let count = |key: &str| report["counts"][key].as_i64().unwrap_or_default();
                let failed = if count("failed") > 0 { format!(", {} failed", count("failed")) } else { String::new() };
                format!("Last run {}. {} removed, {} kept{failed}. {} recovered.", time::ago(&report["finishedAt"]), count("removed"), count("kept"), time::bytes(report["bytesFreed"].as_f64().unwrap_or_default()))
            }
        };
        let text = if has_rule { text } else { format!("Turn on a cleanup rule to use this. {text}") };
        let entries: Vec<Value> = report.and_then(|report| report["entries"].as_array().cloned()).unwrap_or_default();
        let key = format!("report {id}");
        let is_open = this.open.contains(&key);
        let details = (!entries.is_empty()).then(|| Button::new("details").ghost().xs().label(if is_open { "Hide details" } else { "Show details" }).aria_expanded(is_open).on_click(cx.listener(move |this, _, _, cx| this.fold(&key, cx))));
        let run_id = id.clone();
        let button = Button::new("delete-now").outline().sm().label(if running { "Deleting…" } else { "Delete now" }).disabled(running || !has_rule || !may).on_click(cx.listener(move |_, _, window, cx| {
            let (view, id) = (cx.entity(), run_id.clone());
            confirm("Run cleanup now?", "Worktrees and logs that the rules above select are deleted from this machine. This cannot be undone.", "Delete now", move |_, cx| view.update(cx, |this, cx| run(this, id.clone(), cx)), window, cx);
        }));
        let list = is_open.then(|| {
            v_flex().id("report").max_h(px(260.)).overflow_y_scroll().gap_1().children(entries.into_iter().map(|entry| {
                let text = |key: &str| entry[key].as_str().unwrap_or_default().to_owned();
                let path = if text("path").is_empty() { "Rotated logs".to_owned() } else { text("path") };
                v_flex().text_xs().child(div().child(format!("{}: {path}", text("outcome")))).child(div().text_color(muted).child(text("reason")))
            }))
        });
        let title = if many { format!("Delete now on {label}") } else { "Delete now".to_owned() };
        rows.push(Line::new(format!("cleanup-{id}"), title, text).control(h_flex().gap_2().children(details).child(button)).when_some(list, |line, list| line.below(list)).into_any_element());
    }
    rows
}

fn run(this: &mut Settings, id: String, cx: &mut Context<Settings>) {
    this.pages.storage.running.insert(id.clone());
    let work = this.hub.read(cx).call::<RunCleanup>(&id, json!({}), cx);
    cx.spawn(async move |this, cx| {
        let result = work.await;
        let _ = this.update(cx, |this, cx| {
            this.pages.storage.running.remove(&id);
            match result {
                Ok(report) => drop(this.pages.storage.reports.insert(id, report)),
                Err(why) => this.tell(Notice::failed("Could not run cleanup", why), cx),
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

/// How large the database is, and giving unused space back.
pub fn database(this: &mut Settings, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    for target in this.now.targets.clone() {
        let Some(status) = this.pages.storage.databases.get(&target.environment).filter(|status| !status.is_null()) else { continue };
        let size = |key: &str| status[key].as_f64().unwrap_or_default();
        let (total, unused) = (size("databaseBytes"), size("reclaimableBytes"));
        let mut text = format!("{} in use on {}, {} of it can be given back.", time::bytes(total), target.label, time::bytes(unused));
        if let Some(why) = status["reclaimFailure"].as_str() {
            text = format!("{text} The last attempt failed: {why}");
        }
        let can = status["canReclaim"] == true && status["incrementalVacuumEnabled"] != true && unused >= 1024. * 1024. * 1024. && this.hub.read(cx).remote(&target.environment).is_some_and(|remote| remote.may("environment:maintain"));
        let id = target.environment.clone();
        let button = can.then(|| Button::new("reclaim").outline().sm().label("Reclaim space…").on_click(cx.listener(move |_, _, window, cx| {
            let (view, id) = (cx.entity(), id.clone());
            confirm("Reclaim database space?", "The server restarts to do this. Running turns are interrupted, and clients reconnect on their own.", "Restart and reclaim", move |_, cx| {
                view.update(cx, |this, cx| {
                    let work = this.hub.read(cx).call::<ReclaimDatabase>(&id, json!({}), cx);
                    report(work, "Could not reclaim database space", |_| {}, cx);
                });
            }, window, cx);
        })));
        rows.push(Line::new(format!("database-{}", target.environment), "Database", text).when_some(button, |line, button| line.control(button)).into_any_element());
    }
    if rows.is_empty() { vec![] } else { vec![section("Database", None, rows, cx)] }
}

// Background activity

const PROFILES: [(&str, &str, &str); 3] = [
    ("balanced", "Balanced", "Pauses probes for idle clients, locked hosts, or low power mode."),
    ("performance", "Performance", "Allows scoped background probes while any subscribed client remains connected."),
    ("battery-saver", "Battery saver", "Also pauses background probes when the host or client is on battery."),
];
const INTERVALS: [(&str, &str, &str); 4] = [
    ("automaticGitFetchInterval", "Git fetch interval in seconds", "Refresh remote branch status in the background. 0 turns it off."),
    ("providerHealthRefreshInterval", "Provider health interval in seconds", "Refresh provider status, versions, and models in the background. 0 turns it off."),
    ("hostPowerMonitorActiveInterval", "Host power monitor in seconds", "Poll host power state while clients are active."),
    ("hostPowerMonitorIdleInterval", "Idle host monitor in seconds", "Poll host power state when no foreground client is active."),
];
const PAUSES: [(&str, &str); 4] = [("pauseWhenHostLocked", "Pause when host is locked"), ("pauseWhenHostLowPower", "Pause on host low power"), ("pauseWhenClientLowPower", "Pause on client low power"), ("pauseWhenOnBattery", "Pause on battery")];

/// What the chosen amount of background work means.
pub fn background_text(settings: &Value) -> &'static str {
    let current = background::option(settings);
    PROFILES.iter().find(|(profile, ..)| *profile == current).map_or("Uses custom intervals.", |(.., text)| text)
}

pub fn background(this: &mut Settings, setting: &Setting, _: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let shown = this.shown(setting, cx);
    let locked = shown.lock.is_some();
    let Some(settings) = this.now.targets.first().map(|target| target.settings.clone()) else { return note("Unavailable", cx) };
    let current = background::option(&settings);
    let label = if shown.is_mixed { "Mixed" } else { PROFILES.iter().find(|(profile, ..)| *profile == current).map_or("Advanced", |(_, name, _)| name) };
    let view = cx.entity();
    let menu = choice("background-profile", setting.title, label, PROFILES.iter().map(|(profile, name, _)| ((*name).into(), !shown.is_mixed && *profile == current, None)).collect(), locked, move |index, _, cx| {
        let patch = background::pick(PROFILES[index].0);
        view.update(cx, |this, cx| this.save(Change::Set(patch), cx));
    }, cx);
    let one = this.now.targets.len() == 1;
    h_flex().gap_2().child(menu).child(Button::new("background-advanced").outline().sm().label("Advanced…").disabled(locked || !one).tooltip(if one { "Configure background activity" } else { "Advanced (one environment)" }).on_click(cx.listener(move |_, _, window, cx| advanced(settings.clone(), window, cx))))
        .into_any_element()
}

fn advanced(settings: Value, window: &mut Window, cx: &mut Context<Settings>) {
    let resolved = background::resolve(&settings);
    let base = PROFILES.iter().position(|(profile, ..)| resolved["profile"] == *profile).unwrap_or(0);
    let mut asks = vec![Ask::new("Shared policy", "", Kind::Choice(PROFILES.iter().map(|(_, name, _)| (*name).into()).collect(), base)).hint("Controls whether background work may run after a subscribed interval fires.")];
    asks.extend(INTERVALS.iter().map(|(key, name, hint)| Ask::new(*name, (resolved[*key].as_f64().unwrap_or_default() / 1000.).round().to_string(), Kind::Line).hint(*hint)));
    asks.extend(PAUSES.iter().map(|(key, name)| Ask::new(*name, "", Kind::Switch(resolved[*key] == true))));
    let view = cx.entity();
    ask("Background Activity", "Tune the shared power policy and the background intervals that feed it.", "Save", asks, move |given, _, cx| {
        let mut patch = background::share(&settings, PROFILES[given[0].choice()].0);
        let mut next = settings.clone();
        for (index, (key, name, _)) in INTERVALS.iter().enumerate() {
            let seconds: i64 = given[index + 1].text().parse().map_err(|_| format!("{name}: enter a whole number of seconds."))?;
            let least = if index < 2 { 0 } else { 1 };
            if !(least..=86_400).contains(&seconds) {
                return Err(format!("{name}: enter {least} to 86400."));
            }
            next = rs3_core::settings::patch::apply(&next, &patch);
            if background::resolve(&next)[*key] != json!(seconds * 1000) {
                patch = background::change(&next, key, json!(seconds * 1000));
            }
        }
        for (index, (key, _)) in PAUSES.iter().enumerate() {
            next = rs3_core::settings::patch::apply(&next, &patch);
            if background::resolve(&next)[*key] != json!(given[index + 1 + INTERVALS.len()].is_on()) {
                patch = background::change(&next, key, json!(given[index + 1 + INTERVALS.len()].is_on()));
            }
        }
        view.update(cx, |this, cx| this.save(Change::Set(patch.clone()), cx));
        Ok(Task::ready(Ok(())))
    }, window, cx);
}
