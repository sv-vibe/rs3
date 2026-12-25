//! Scheduled tasks: when they run, what they did, and requests to their webhooks.
use super::providers::{self, report};
use crate::{
    live::new_id,
    settings::{
        Event, Settings,
        dialogs::{Ask, Given, Kind, ask, confirm},
        hub::Watching,
        picker::Entry,
        rows::{Line, note, problem, section},
        rpc::{DeleteTask, EnableTask, RotateWebhook, RunTask, UpsertTask, WatchTasks, WebhookDeliveries, WebhookDelivery},
        table::RUNTIME_MODES,
        time,
    },
};
use crate::settings::look::{self, Sizes as _, Switch};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use jiff::{civil::DateTime, tz::TimeZone};
use serde_json::{Value, json};
use std::collections::HashMap;

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const TESTS: [&str; 5] = ["equals", "notEquals", "startsWith", "in", "exists"];
const MINUTE: i64 = 60_000;

#[derive(Default)]
pub struct State {
    watched: Option<String>,
    _watching: Option<Watching>,
    /// Null until the server answered.
    held: Value,
    error: Option<String>,
    /// Requests to the webhook of a task that is open, and those looked at.
    deliveries: HashMap<String, Result<Vec<Value>, String>>,
    bodies: HashMap<String, Value>,
}

pub fn refresh(this: &mut Settings, cx: &mut Context<Settings>) {
    let wanted = this.single().filter(|id| this.hub.read(cx).remote(id).is_some_and(|remote| remote.is_connected()));
    if wanted == this.pages.tasks.watched {
        return;
    }
    let view = cx.entity().downgrade();
    let watching = wanted.as_ref().and_then(|id| {
        this.hub.read(cx).watch::<WatchTasks>(id, json!({}), move |event, cx| drop(view.update(cx, |this, cx| {
            let state = &mut this.pages.tasks;
            match event {
                Ok(held) => (state.held, state.error) = (held, None),
                Err(why) => state.error = Some(why),
            }
            // A run changes its task, and may come from a request that an open webhook does not list yet.
            for task in this.pages.tasks.deliveries.keys().filter(|task| this.open.contains(&format!("task {task}"))).cloned().collect::<Vec<_>>() {
                if let Some(id) = this.pages.tasks.watched.clone() {
                    load_deliveries(this, id, task, cx);
                }
            }
            cx.notify();
        })), cx)
    });
    this.pages.tasks = State { watched: wanted, _watching: watching, ..State::default() };
}

/// "Weekdays at 09:00".
fn schedule_label(schedule: &Value, zone: &str) -> String {
    match schedule["type"].as_str() {
        Some("webhook") => "On webhook".into(),
        Some("once") => format!("Once, {}", time::parse(&schedule["runAt"]).map(time::absolute).unwrap_or_default()),
        Some("interval") => {
            let every = schedule["everyMs"].as_i64().unwrap_or_default();
            if every % MINUTE == 0 { format!("Every {} min", every / MINUTE) } else { format!("Every {} sec", every / 1000) }
        }
        _ => {
            let days = weekdays(schedule);
            let days = match days.as_slice() {
                [] | [_, _, _, _, _, _, _] => "Daily".to_owned(),
                [1, 2, 3, 4, 5] => "Weekdays".into(),
                days => days.iter().map(|day| DAYS[*day]).collect::<Vec<_>>().join(", "),
            };
            format!("{days} at {} {zone}", schedule["timeOfDay"].as_str().unwrap_or_default())
        }
    }
}

fn weekdays(schedule: &Value) -> Vec<usize> {
    let mut days: Vec<usize> = schedule["weekdays"].as_array().into_iter().flatten().filter_map(Value::as_u64).map(|day| day as usize).filter(|day| *day < 7).collect();
    days.sort();
    days.dedup();
    days
}

/// The zone is only said where it is not this device's own.
fn zone(this: &Settings) -> String {
    let zone = this.pages.tasks.held["timeZone"].as_str().unwrap_or_default();
    if TimeZone::system().iana_name() == Some(zone) { String::new() } else { zone.to_owned() }
}

fn webhooks_refused(this: &Settings, id: &str, cx: &App) -> Option<String> {
    let remote = this.hub.read(cx).remote(id)?;
    (remote.policy()["limits"]["webhookTasks"] == false).then(|| format!("Managed by {}. Webhook tasks are switched off.", remote.policy()["organization"].as_str().unwrap_or("your organization")))
}

pub fn render(this: &mut Settings, _: &mut Window, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    let Some(id) = this.single() else { return vec![] };
    let Some(remote) = this.hub.read(cx).remote(&id) else { return vec![] };
    let (label, is_connected, may) = (remote.label.clone(), remote.is_connected(), remote.may("orchestration:operate"));
    let state = &this.pages.tasks;
    let new = {
        let id = id.clone();
        Button::new("new-task").primary().xs().icon(IconName::Plus).label("New task").disabled(!may || state.held.is_null()).on_click(cx.listener(move |this, _, window, cx| edit(this, id.clone(), None, window, cx))).into_any_element()
    };
    let mut rows: Vec<AnyElement> = Vec::new();
    if !is_connected {
        rows.push(note(format!("Reconnect {label} to view its scheduled tasks."), cx));
    } else if let Some(error) = &state.error {
        rows.push(problem(format!("Could not load scheduled tasks. {error}"), cx));
    } else if state.held.is_null() {
        rows.push(note("Loading scheduled tasks…", cx));
    }
    let tasks = state.held["tasks"].as_array().cloned().unwrap_or_default();
    if rows.is_empty() && tasks.is_empty() {
        rows.push(look::empty(IconName::CalendarClock, "No scheduled tasks yet", "A task runs a prompt on a schedule, in a project checkout or a new worktree, and shows up in the sidebar as a thread when it runs.", cx).into_any_element());
    }
    rows.extend(tasks.iter().map(|task| task_row(this, &id, task, may, cx)));
    vec![section("Scheduled tasks", is_connected.then_some(new), rows, cx)]
}

fn projects(this: &Settings, id: &str, cx: &App) -> Vec<(String, String)> {
    let live = this.hub.read(cx).live.read(cx);
    let mut projects: Vec<Value> = live.project_shells(id).into_iter().filter(|project| project["archivedAt"].is_null()).collect();
    projects.sort_by_key(|project| project["pinnedAt"].is_null());
    projects.into_iter().filter_map(|project| Some((project["id"].as_str()?.to_owned(), project["title"].as_str()?.to_owned()))).collect()
}

fn task_row(this: &mut Settings, environment: &str, task: &Value, may: bool, cx: &mut Context<Settings>) -> AnyElement {
    let colors = cx.theme().colors;
    let text = |key: &str| task[key].as_str().unwrap_or_default().to_owned();
    let (id, title) = (text("id"), text("title"));
    let is_webhook = task["schedule"]["type"] == "webhook";
    let is_on = task["enabled"] == true;
    let blocked = task["blockedByPolicy"].as_str().map(str::to_owned);
    let next = match time::parse(&task["nextRunAt"]) {
        _ if !is_on => "Paused".to_owned(),
        _ if is_webhook => "Listening".into(),
        Some(at) => format!("Next run {}", time::relative(at)),
        None => "Not scheduled".into(),
    };
    let status = text("lastRunStatus");
    let status = match status.as_str() {
        "succeeded" if task["lastRunQueued"] == true => "queued",
        "succeeded" if task["lastRunInProgress"] == true => "running",
        status => status,
    };
    let (word, color) = match status {
        "running" => ("Running", colors.primary),
        "queued" => ("Queued", colors.primary),
        "succeeded" => ("Succeeded", colors.success),
        "failed" => ("Failed", colors.danger),
        _ => ("Never run", colors.muted_foreground.opacity(0.4)),
    };
    let runs = task["runCount"].as_i64().unwrap_or_default();
    let count = format!("{runs} run{}", if runs == 1 { "" } else { "s" });
    let last = if task["lastRunAt"].is_null() { word.to_owned() } else if matches!(status, "running" | "queued") { format!("{word} · {count}") } else { format!("{word} {} · {count}", time::ago(&task["lastRunAt"])) };
    let project = projects(this, environment, cx).into_iter().find(|(id, _)| task["projectId"] == id.as_str()).map(|(_, name)| name).unwrap_or("Archived or removed project".into());
    let summary = format!("{} · {project} · {next} · {last}", schedule_label(&task["schedule"], &zone(this)).trim_end());
    let key = format!("task {id}");
    let is_open = this.open.contains(&key);
    let (toggle_env, toggle_id) = (environment.to_owned(), id.clone());
    let enabled = Switch::new("enabled").checked(is_on).disabled(!may || blocked.is_some() && !is_on).accessibility_label(format!("Enable {title}")).on_click(cx.listener(move |this, on: &bool, _, cx| {
        let work = this.hub.read(cx).call::<EnableTask>(&toggle_env, json!({ "id": toggle_id, "enabled": on }), cx);
        report(work, "Could not update scheduled task", |_| {}, cx);
    }));
    let menu = {
        let (view, environment, task, thread) = (cx.entity(), environment.to_owned(), task.clone(), text("threadId"));
        Button::new("task-menu").ghost().small().icon(IconName::Ellipsis).accessibility_label(format!("Actions for {title}")).dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let act = |label: &'static str, refused: bool, run: fn(&mut Settings, &str, &Value, &mut Window, &mut Context<Settings>)| {
                let (view, environment, task) = (view.clone(), environment.clone(), task.clone());
                PopupMenuItem::new(label).disabled(refused).on_click(move |_, window, cx| view.update(cx, |this, cx| run(this, &environment, &task, window, cx)))
            };
            let (opener, thread_key) = (view.clone(), SharedString::from(format!("{environment}/{thread}")));
            menu.item(act("Run now", !may, |this, environment, task, _, cx| {
                let work = this.hub.read(cx).call::<RunTask>(environment, json!({ "id": task["id"] }), cx);
                report(work, "Could not run scheduled task", |_| {}, cx);
            }))
            .item(act("Edit", !may, |this, environment, task, window, cx| edit(this, environment.to_owned(), Some(task.clone()), window, cx)))
            .when(!thread.is_empty(), |menu| menu.item(PopupMenuItem::new("Open thread").on_click(move |_, _, cx| opener.update(cx, |_, cx| cx.emit(Event::OpenThread(thread_key.clone()))))))
            .separator()
            .item(act("Delete", !may, |_, environment, task, window, cx| {
                let (view, environment, id) = (cx.entity(), environment.to_owned(), task["id"].clone());
                confirm(format!("Delete \"{}\"?", task["title"].as_str().unwrap_or_default()), "This cannot be undone.", "Delete", move |_, cx| view.update(cx, |this, cx| {
                    let work = this.hub.read(cx).call::<DeleteTask>(&environment, json!({ "id": id }), cx);
                    report(work, "Could not delete scheduled task", |_| {}, cx);
                }), window, cx);
            }))
        })
    };
    let (fold, fold_env, fold_id) = (key.clone(), environment.to_owned(), id.clone());
    let details_button = Button::new("details").ghost().small().icon(if is_open { IconName::ChevronDown } else { IconName::ChevronRight }).aria_expanded(is_open).accessibility_label(format!("Details of {title}")).on_click(cx.listener(move |this, _, _, cx| {
        this.fold(&fold, cx);
        if is_webhook && !is_open {
            load_deliveries(this, fold_env.clone(), fold_id.clone(), cx);
        }
    }));
    let error = task["lastRunError"].as_str().map(|error| format!("Last run failed: {error}"));
    let details = is_open.then(|| details(this, environment, task, may, cx));
    Line::new(format!("task-{id}"), title, summary)
        .beside(div().size(px(7.)).rounded_full().bg(color))
        .control(h_flex().gap_2().child(enabled).child(menu).child(details_button))
        .when_some(blocked, |line, why| line.below(div().text_xs().text_color(colors.warning).child(why)))
        .when_some(error, |line, error| line.below(div().text_xs().text_color(colors.danger).child(error)))
        .when_some(details, |line, details| line.below(details))
        .into_any_element()
}

fn block(title: impl Into<SharedString>, text: impl Into<SharedString>, cx: &App) -> AnyElement {
    let colors = cx.theme().colors;
    v_flex()
        .gap_1()
        .child(div().text_xs().font_weight(FontWeight::MEDIUM).child(title.into()))
        .child(div().px_2().py_1().rounded(px(6.)).bg(colors.muted).text_xs().whitespace_normal().child(text.into()))
        .into_any_element()
}

fn details(this: &Settings, environment: &str, task: &Value, may: bool, cx: &mut Context<Settings>) -> AnyElement {
    let colors = cx.theme().colors;
    let text = |key: &str| task[key].as_str().unwrap_or_default().to_owned();
    let model = &task["modelSelection"];
    let name = providers::model_name(this, model["instanceId"].as_str().unwrap_or_default(), model["model"].as_str().unwrap_or_default(), cx);
    let place = match task["workspaceStrategy"]["type"].as_str() {
        Some("worktree") => format!("A new worktree from {}", task["workspaceStrategy"]["baseRef"].as_str().unwrap_or_default()),
        Some("existing_worktree") => task["workspaceStrategy"]["worktreePath"].as_str().unwrap_or_default().to_owned(),
        _ => "The project checkout".into(),
    };
    let mode = RUNTIME_MODES.iter().find(|(mode, _)| mode.is_some_and(|mode| task["runtimeMode"] == mode)).map_or("", |(_, name)| name);
    let mut parts = vec![block("Prompt", text("prompt"), cx), div().text_xs().text_color(colors.muted_foreground).child(format!("{} · {place} · {name} · {mode}", DESTINATIONS[destination(task)])).into_any_element()];
    if let Some(script) = task["gateScript"].as_str() {
        parts.push(block("Gate script", script.to_owned(), cx));
    }
    if task["schedule"]["type"] == "webhook" {
        parts.push(webhook(this, environment, task, may, cx));
    }
    v_flex().gap_3().children(parts).into_any_element()
}

fn webhook(this: &Settings, environment: &str, task: &Value, may: bool, cx: &mut Context<Settings>) -> AnyElement {
    let colors = cx.theme().colors;
    let id = task["id"].as_str().unwrap_or_default().to_owned();
    // The address this device reaches the environment at, so that what is copied works from here.
    let live = this.hub.read(cx).live.read(cx);
    let route = live.saved().into_iter().find(|saved| saved.id == environment).and_then(|saved| saved.last_route.clone().or_else(|| saved.routes.first().map(|route| route.address.clone())));
    let path = task["webhook"]["path"].as_str().unwrap_or_default();
    let address = task["webhook"]["url"].as_str().map(str::to_owned).unwrap_or_else(|| format!("{}{path}", route.unwrap_or_default().trim_end_matches('/')));
    let signature = if task["schedule"]["signature"].is_object() { format!("Requests must be signed in {}.", task["schedule"]["signature"]["header"].as_str().unwrap_or_default()) } else { "The secret address is the only check. Add a signature to verify who sent a request.".into() };
    let copied = address.clone();
    let (env, rotate_id) = (environment.to_owned(), id.clone());
    let rows: Vec<AnyElement> = match this.pages.tasks.deliveries.get(&id) {
        None => vec![div().text_xs().text_color(colors.muted_foreground).child("Loading requests…").into_any_element()],
        Some(Err(why)) => vec![div().text_xs().text_color(colors.danger).child(why.clone()).into_any_element()],
        Some(Ok(list)) if list.is_empty() => vec![div().text_xs().text_color(colors.muted_foreground).child("No requests yet.").into_any_element()],
        Some(Ok(list)) => list.iter().map(|delivery| delivery_row(this, environment, &id, delivery, cx)).collect(),
    };
    let (load_env, load_id) = (environment.to_owned(), id.clone());
    v_flex()
        .gap_2()
        .child(div().text_xs().font_weight(FontWeight::MEDIUM).child("Webhook URL"))
        .child(
            h_flex()
                .gap_2()
                .child(div().flex_1().min_w_0().px_2().py_1().rounded(px(6.)).bg(colors.muted).font_family(cx.theme().mono_font_family.clone()).text_xs().truncate().child(address))
                .child(Button::new("copy-webhook").outline().xs().icon(IconName::Copy).label("Copy").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))))
                .child(Button::new("rotate").outline().xs().label("Rotate").disabled(!may).on_click(cx.listener(move |_, _, window, cx| {
                    let (view, environment, id) = (cx.entity(), env.clone(), rotate_id.clone());
                    confirm("Rotate this webhook URL?", "The current URL stops working.", "Rotate", move |_, cx| view.update(cx, |this, cx| {
                        let work = this.hub.read(cx).call::<RotateWebhook>(&environment, json!({ "id": id }), cx);
                        report(work, "Could not rotate webhook URL", |_| {}, cx);
                    }), window, cx);
                }))),
        )
        .child(div().text_xs().text_color(colors.muted_foreground).child(signature))
        .child(h_flex().gap_2().child(div().flex_1().text_xs().font_weight(FontWeight::MEDIUM).child("Recent requests")).child(Button::new("reload").ghost().xsmall().icon(IconName::RefreshCw).tooltip("Refresh").accessibility_label("Refresh recent requests").on_click(cx.listener(move |this, _, _, cx| load_deliveries(this, load_env.clone(), load_id.clone(), cx)))))
        .children(rows)
        .into_any_element()
}

fn load_deliveries(this: &Settings, environment: String, id: String, cx: &mut Context<Settings>) {
    let work = this.hub.read(cx).call::<WebhookDeliveries>(&environment, json!({ "id": id, "acceptAnyOutcome": true }), cx);
    cx.spawn(async move |this, cx| {
        let result = work.await.map(|found| found["deliveries"].as_array().cloned().unwrap_or_default());
        let _ = this.update(cx, |this, cx| {
            this.pages.tasks.deliveries.insert(id, result);
            cx.notify();
        });
    })
    .detach();
}

fn outcome(delivery: &Value) -> String {
    match delivery["outcome"].as_str().unwrap_or_default() {
        "accepted" if delivery["pendingWindow"] == true => "Opened window".into(),
        "accepted" => "Ran".into(),
        "dispatch_failed" => "Run failed".into(),
        "duplicate" => "Duplicate".into(),
        "coalesced" => "Coalesced".into(),
        "filtered" => "Filtered".into(),
        "rejected_signature" => "Bad signature".into(),
        "disabled" => "Task paused".into(),
        "rate_limited" => "Rate limited".into(),
        "expired" => "Too old".into(),
        other => other.replace('_', " "),
    }
}

fn delivery_row(this: &Settings, environment: &str, task: &str, delivery: &Value, cx: &mut Context<Settings>) -> AnyElement {
    let colors = cx.theme().colors;
    let id = delivery["id"].as_str().unwrap_or_default().to_owned();
    let key = format!("delivery {id}");
    let is_open = this.open.contains(&key);
    let what = outcome(delivery);
    let words = format!("{} · {} · {}", what, time::ago(&delivery["receivedAt"]), time::bytes(delivery["bodyBytes"].as_f64().unwrap_or_default()));
    let body = this.pages.tasks.bodies.get(&id);
    let shown = is_open.then(|| match body {
        None => vec![div().text_xs().text_color(colors.muted_foreground).child("Loading…").into_any_element()],
        Some(body) => {
            let text = |value: &Value| value.as_str().map(str::to_owned).unwrap_or_else(|| serde_json::to_string_pretty(value).unwrap_or_default());
            let missing: Vec<&str> = body["missingFields"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let headers = body["headers"].as_object().map(|headers| headers.iter().map(|(name, value)| format!("{name}: {}", text(value))).collect::<Vec<_>>().join("\n")).unwrap_or_else(|| text(&body["headers"]));
            let prompt = body["renderedPrompt"].as_str().unwrap_or(if body["pendingWindow"] == true { "Run scheduled when the window closes; no run started yet." } else { "No run was started for this request." }).to_owned();
            let content = text(&body["body"]);
            let mut parts = Vec::new();
            if let Some(error) = body["error"].as_str() {
                parts.push(div().text_xs().text_color(colors.danger).child(error.to_owned()).into_any_element());
            }
            parts.push(block("Prompt sent to the agent", prompt, cx));
            if !missing.is_empty() {
                parts.push(div().text_xs().text_color(colors.warning).child(format!("Empty placeholders: {}", missing.join(", "))).into_any_element());
            }
            parts.push(block("Headers", headers, cx));
            if body["query"].as_str().is_some_and(|query| !query.is_empty()) {
                parts.push(block("Query", text(&body["query"]), cx));
            }
            parts.push(block(if body["bodyTruncated"] == true { "Body (truncated)" } else { "Body" }, if content.is_empty() { "(empty)".into() } else { content }, cx));
            parts
        }
    });
    let (environment, task) = (environment.to_owned(), task.to_owned());
    v_flex()
        .gap_2()
        .child(Button::new(ElementId::Name(key.clone().into())).ghost().xsmall().w_full().accessibility_label(words.clone()).child(h_flex().w_full().gap_1().child(component::Icon::new(if is_open { IconName::ChevronDown } else { IconName::ChevronRight }).size_3p5()).child(words)).aria_expanded(is_open).on_click(cx.listener(move |this, _, _, cx| {
            this.fold(&key, cx);
            if is_open || this.pages.tasks.bodies.contains_key(&id) {
                return;
            }
            let work = this.hub.read(cx).call::<WebhookDelivery>(&environment, json!({ "id": task, "deliveryId": id }), cx);
            let id = id.clone();
            cx.spawn(async move |this, cx| {
                let body = work.await.map(|found| found["delivery"].clone()).unwrap_or_else(|why| json!({ "error": why }));
                let _ = this.update(cx, |this, cx| {
                    this.pages.tasks.bodies.insert(id, body);
                    cx.notify();
                });
            })
            .detach();
        })))
        .children(shown.map(|parts| v_flex().pl_6().gap_2().children(parts)))
        .into_any_element()
}

// The form

const DESTINATIONS: [&str; 3] = ["New thread each run", "One thread, continuing the conversation", "One thread, fresh session each run"];
const MODES: [&str; 3] = ["new_thread", "continue", "fresh_session"];

fn destination(task: &Value) -> usize {
    match task["threadMode"].as_str() {
        Some(mode) => MODES.iter().position(|known| *known == mode).unwrap_or(0),
        None => usize::from(!task["threadId"].is_null()),
    }
}

fn filter_lines(filters: &Value) -> String {
    let line = |filter: &Value| {
        let value = match &filter["value"] {
            Value::Null => String::new(),
            Value::String(text) => text.clone(),
            Value::Array(list) => list.iter().map(|value| value.as_str().map_or(value.to_string(), str::to_owned)).collect::<Vec<_>>().join(", "),
            other => other.to_string(),
        };
        format!("{} {} {value}", filter["path"].as_str().unwrap_or_default(), filter["op"].as_str().unwrap_or_default()).trim_end().to_owned()
    };
    filters.as_array().into_iter().flatten().map(line).collect::<Vec<_>>().join("\n")
}

/// Reads "body.action equals opened", one test per line. `in` takes names between commas.
fn parse_filters(text: &str) -> Result<Vec<Value>, String> {
    let scalar = |text: &str| match text.trim() {
        "true" => json!(true),
        "false" => json!(false),
        text => text.parse::<i64>().map_or_else(|_| json!(text), |number| json!(number)),
    };
    text.lines().map(str::trim).filter(|line| !line.is_empty()).map(|line| {
        let mut parts = line.splitn(3, char::is_whitespace);
        let (path, op, value) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default(), parts.next().unwrap_or_default().trim());
        if !TESTS.contains(&op) {
            return Err(format!("Filter \"{line}\" needs a path, then one of {}, then a value.", TESTS.join(", ")));
        }
        if op == "exists" {
            return Ok(json!({ "path": path, "op": op }));
        }
        if value.is_empty() {
            return Err(format!("Filter \"{line}\" needs a value."));
        }
        let value = match op {
            "in" => value.split(',').map(scalar).collect(),
            "startsWith" => json!(value),
            _ => scalar(value),
        };
        Ok(json!({ "path": path, "op": op, "value": value }))
    }).collect()
}

fn local(at: jiff::Timestamp) -> String {
    at.to_zoned(TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string()
}

/// Where each answer of the form is.
mod at {
    pub const NAME: usize = 0;
    pub const PROMPT: usize = 1;
    pub const PROJECT: usize = 2;
    pub const MODEL: usize = 3;
    pub const WHEN: usize = 4;
    pub const TIME: usize = 5;
    pub const DAYS: usize = 6;
    pub const DAY_LIST: usize = 7;
    pub const ONCE: usize = 8;
    pub const EVERY: usize = 9;
    pub const SIGNED: usize = 10;
    pub const HEADER: usize = 11;
    pub const PREFIX: usize = 12;
    pub const ENCODING: usize = 13;
    pub const SECRET: usize = 14;
    pub const FILTERS: usize = 15;
    pub const REPLAY: usize = 16;
    pub const COALESCE: usize = 17;
    pub const WINDOW: usize = 18;
    pub const DESTINATION: usize = 19;
    pub const THREAD: usize = 20;
    pub const WORKSPACE: usize = 21;
    pub const BASE: usize = 22;
    pub const PATH: usize = 23;
    pub const PERMISSIONS: usize = 24;
    pub const GATE: usize = 25;
}

/// What the "When" choice sends, given the answers and the schedule as it was.
fn schedule(given: &[Given], old: &Value) -> Result<Value, String> {
    let text = |index: usize| given[index].text().to_owned();
    match given[at::WHEN].choice() {
        0 => {
            let time = super::threads::time_of_day(&text(at::TIME)).ok_or("Enter a time as HH:MM.")?;
            let days: Vec<usize> = match given[at::DAYS].choice() {
                0 => vec![],
                1 => vec![1, 2, 3, 4, 5],
                2 => vec![0, 6],
                _ => {
                    let mut days = Vec::new();
                    for word in text(at::DAY_LIST).split([',', ' ']).filter(|word| !word.is_empty()) {
                        days.push(DAYS.iter().position(|day| word.to_lowercase().starts_with(&day.to_lowercase())).ok_or_else(|| format!("\"{word}\" is not a day."))?);
                    }
                    if days.is_empty() {
                        return Err("Enter at least one day.".into());
                    }
                    days.sort();
                    days.dedup();
                    days
                }
            };
            Ok(if days.is_empty() || days.len() == 7 { json!({ "type": "fixed_time", "timeOfDay": time }) } else { json!({ "type": "fixed_time", "timeOfDay": time, "weekdays": days }) })
        }
        1 => {
            let text = text(at::ONCE);
            // Unchanged text keeps the exact moment, also in an hour that a clock change repeats.
            if let Some(saved) = time::parse(&old["runAt"]).filter(|saved| local(*saved) == text) {
                return Ok(json!({ "type": "once", "runAt": saved.to_string() }));
            }
            let when: DateTime = text.replace(' ', "T").parse().map_err(|_| "Enter a date and time as YYYY-MM-DD HH:MM.".to_owned())?;
            let zoned = when.to_zoned(TimeZone::system()).map_err(|error| error.to_string())?;
            if zoned.datetime() != when {
                return Err("That time does not exist in your time zone.".into());
            }
            Ok(json!({ "type": "once", "runAt": zoned.timestamp().to_string() }))
        }
        2 => {
            let minutes: f64 = text(at::EVERY).parse().map_err(|_| "Enter an interval of at least one minute.".to_owned())?;
            if !(1. ..=5_256_000.).contains(&minutes) {
                return Err("Enter an interval of at least one minute.".into());
            }
            Ok(json!({ "type": "interval", "everyMs": (minutes * MINUTE as f64).round() as i64 }))
        }
        _ => {
            let mut signature = Value::Null;
            if given[at::SIGNED].choice() == 1 {
                let is_stored = old["signature"].is_object();
                if text(at::HEADER).is_empty() || text(at::SECRET).is_empty() && !is_stored {
                    return Err("Enter the signature header and secret.".into());
                }
                signature = json!({ "header": text(at::HEADER), "encoding": (["hex", "base64"][given[at::ENCODING].choice()]), "prefix": text(at::PREFIX) });
                if !text(at::SECRET).is_empty() {
                    signature["secret"] = text(at::SECRET).into();
                }
            }
            let mut dedupe = json!({});
            for (index, key) in [(at::REPLAY, "replayKey"), (at::COALESCE, "coalesceKey")] {
                if !text(index).is_empty() {
                    dedupe[key] = text(index).into();
                }
            }
            if !text(at::WINDOW).is_empty() {
                let seconds = text(at::WINDOW).parse::<i64>().ok().filter(|seconds| (10..=3600).contains(seconds)).ok_or("Coalesce window must be whole seconds from 10 to 3600.")?;
                dedupe["coalesceWindowSeconds"] = seconds.into();
            }
            Ok(json!({ "type": "webhook", "signature": signature, "dedupe": dedupe, "filters": parse_filters(&text(at::FILTERS))? }))
        }
    }
}

fn edit(this: &mut Settings, environment: String, old: Option<Value>, window: &mut Window, cx: &mut Context<Settings>) {
    let task = old.clone().unwrap_or_default();
    let projects = projects(this, &environment, cx);
    let mut models: Vec<(String, String)> = providers::model_entries(this, None, false, cx).into_iter().filter(|entry| entry.refused.is_none()).map(|entry| (entry.value.clone(), if entry.second.is_empty() { entry.title.to_string() } else { format!("{} · {}", entry.title, entry.second) })).collect();
    let settings = this.now.targets.first().map(|target| target.settings.clone()).unwrap_or_default();
    let selection = if old.is_some() { task["modelSelection"].clone() } else { settings["defaultModelSelection"].clone() };
    let current = format!("{}\n{}", selection["instanceId"].as_str().unwrap_or_default(), selection["model"].as_str().unwrap_or_default());
    if old.is_some() && !models.iter().any(|(id, _)| *id == current) {
        // A model that is gone stays the task's until someone picks another.
        models.insert(0, (current.clone(), selection["model"].as_str().unwrap_or_default().to_owned()));
    }
    let mut project_ids: Vec<(String, String)> = projects;
    if let Some(held) = task["projectId"].as_str().filter(|held| !project_ids.iter().any(|(id, _)| id == held)) {
        project_ids.insert(0, (held.to_owned(), "Archived or removed project".into()));
    }
    if project_ids.is_empty() || models.is_empty() {
        let why = if models.is_empty() { "No model is available on this environment." } else { "Add a project first." };
        return this.tell(crate::live::Notice::failed("Cannot create a task", why), cx);
    }
    let was = task["schedule"].clone();
    let when = match was["type"].as_str() { Some("once") => 1, Some("interval") => 2, Some("webhook") => 3, _ => 0 };
    let days = weekdays(&was);
    let day_choice = match days.as_slice() { [] | [_, _, _, _, _, _, _] => 0, [1, 2, 3, 4, 5] => 1, [0, 6] => 2, _ => 3 };
    let text = |value: &Value, default: &str| value.as_str().unwrap_or(default).to_owned();
    let place = &task["workspaceStrategy"];
    let place_choice = match place["type"].as_str() { Some("root") => 1, Some("existing_worktree") => 2, _ => 0 };
    let names = |list: &[(String, String)]| list.iter().map(|(_, name)| SharedString::from(name.clone())).collect::<Vec<_>>();
    let mode = if old.is_some() { task["runtimeMode"].clone() } else { settings["defaultRuntimeMode"].clone() };
    let refused = webhooks_refused(this, &environment, cx);
    let mut kinds: Vec<SharedString> = ["At a time", "Once", "Every interval", "On webhook"].map(Into::into).into();
    if refused.is_some() && when != 3 {
        kinds.pop();
    }
    let zone = this.pages.tasks.held["timeZone"].as_str().unwrap_or("the environment's time zone").to_owned();
    let live = this.hub.read(cx).live.clone();
    let thread = task["threadId"].as_str().unwrap_or_default();
    let selected = live.read(cx).model.read(cx).thread(&format!("{environment}/{thread}"))
        .map_or_else(|| Entry::new(thread, thread), |row| Entry::new(thread, &row.title));
    let env = environment.clone();
    let projects = project_ids.clone();
    let choices = std::rc::Rc::new(move |index: usize, cx: &App| {
        let live = live.read(cx);
        let mut entries = vec![Entry::new("", "Started by the first run")];
        if let Some((ids, _, _)) = live.project_threads(&env, &projects[index].0) {
            let ids: std::collections::HashSet<_> = ids.into_iter().collect();
            let prefix = format!("{env}/");
            entries.extend(live.model.read(cx).threads.iter().filter_map(|row| {
                let id = row.id.strip_prefix(&prefix)?;
                ids.contains(id).then(|| Entry::new(id, if row.title.is_empty() { "Untitled thread" } else { &row.title }).second(&row.model))
            }));
        }
        entries
    });
    let signature = &was["signature"];
    let dedupe = &was["dedupe"];
    let asks = vec![
        Ask::new("Name", text(&task["title"], ""), Kind::Line).placeholder("e.g. Check for Sentry issues"),
        Ask::new("Prompt", text(&task["prompt"], ""), Kind::Lines).placeholder("What should the agent do each time this runs?"),
        Ask::new("Project", "", Kind::Choice(names(&project_ids), project_ids.iter().position(|(id, _)| task["projectId"] == id.as_str()).unwrap_or(0))),
        Ask::new("Model", "", Kind::Choice(names(&models), models.iter().position(|(id, _)| *id == current).unwrap_or(0))),
        Ask::new("When", "", Kind::Choice(kinds, when)).hint(refused.unwrap_or_default()),
        Ask::new("Time", text(&was["timeOfDay"], "09:00"), Kind::Line).hint(format!("24-hour time in {zone}.")).only(at::WHEN, 0),
        Ask::new("Days to run", "", Kind::Choice(["Every day", "Weekdays", "Weekends", "Chosen days"].map(Into::into).into(), day_choice)).only(at::WHEN, 0),
        Ask::new("Days", days.iter().map(|day| DAYS[*day]).collect::<Vec<_>>().join(", "), Kind::Line).placeholder("Mon, Wed, Fri").only(at::DAYS, 3),
        Ask::new("Date and time", time::parse(&was["runAt"]).map(local).unwrap_or_default(), Kind::Line).placeholder("2027-01-31 09:00").hint("In this device's time zone.").only(at::WHEN, 1),
        Ask::new("Minutes between runs", was["everyMs"].as_i64().map_or("15".into(), |every| (every as f64 / MINUTE as f64).to_string()), Kind::Line).only(at::WHEN, 2),
        Ask::new("Verify requests", "", Kind::Choice(["Secret URL only", "HMAC signature"].map(Into::into).into(), usize::from(signature.is_object()))).hint("Each request runs the prompt. Use {{body.path}}, {{headers.name}}, {{query.name}} or {{body}} in it.").only(at::WHEN, 3),
        Ask::new("Header", text(&signature["header"], "x-hub-signature-256"), Kind::Line).only(at::SIGNED, 1),
        Ask::new("Prefix", text(&signature["prefix"], "sha256="), Kind::Line).placeholder("None").only(at::SIGNED, 1),
        Ask::new("Encoding", "", Kind::Choice(["hex", "base64"].map(Into::into).into(), usize::from(signature["encoding"] == "base64"))).only(at::SIGNED, 1),
        Ask::new("Secret", "", Kind::Secret(signature.is_object())).placeholder("Shared secret").only(at::SIGNED, 1),
        Ask::new("Filters", filter_lines(&was["filters"]), Kind::Lines).placeholder("body.action equals opened").hint("One test per line, and all must match: a path, then equals, notEquals, startsWith, in or exists, then a value.").only(at::WHEN, 3),
        Ask::new("Duplicate request key", text(&dedupe["replayKey"], ""), Kind::Line).placeholder("{{headers.x-request-id}}").hint("Optional template. A request with a key seen before is ignored.").only(at::WHEN, 3),
        Ask::new("Coalesce key", text(&dedupe["coalesceKey"], ""), Kind::Line).placeholder("{{body.pull_request.id}}").hint("Optional template. Requests with one key within the window run once.").only(at::WHEN, 3),
        Ask::new("Coalesce window", dedupe["coalesceWindowSeconds"].as_i64().map(|seconds| seconds.to_string()).unwrap_or_default(), Kind::Line).hint("Seconds, 10–3600.").only(at::WHEN, 3),
        Ask::new("Destination", "", Kind::Choice(DESTINATIONS.map(Into::into).into(), destination(&task))),
        Ask::new("Thread", "", Kind::Picker { parent: at::PROJECT, choices, selected, enabled_by: at::DESTINATION }).placeholder("Started by the first run").hint("The task posts to this thread instead of starting one."),
        Ask::new("Workspace", "", Kind::Choice(["Create a new worktree", "Use the project checkout", "Use a specific checkout"].map(Into::into).into(), place_choice)),
        Ask::new("Base branch", text(&place["baseRef"], "main"), Kind::Line).only(at::WORKSPACE, 0),
        Ask::new("Checkout path", text(&place["worktreePath"], ""), Kind::Line).only(at::WORKSPACE, 2),
        Ask::new("Permissions", "", Kind::Choice(RUNTIME_MODES.iter().map(|(_, name)| (*name).into()).collect(), RUNTIME_MODES.iter().position(|(held, _)| held.is_some_and(|held| mode == held)).unwrap_or(3))),
        Ask::new("Gate script", text(&task["gateScript"], ""), Kind::Lines).hint("Optional shell command before each scheduled run. The run starts only if it exits with 0."),
    ];
    let view = cx.entity();
    ask(if old.is_some() { "Edit task" } else { "New task" }, "", if old.is_some() { "Save task" } else { "Create task" }, asks, move |given, _, cx| {
        let text = |index: usize| given[index].text().to_owned();
        if text(at::NAME).is_empty() || text(at::PROMPT).is_empty() {
            return Err("Add a title and a prompt.".into());
        }
        let place = match given[at::WORKSPACE].choice() {
            0 if text(at::BASE).is_empty() => return Err("Enter the base branch.".into()),
            0 => json!({ "type": "worktree", "baseRef": text(at::BASE), "startFromOrigin": task["workspaceStrategy"]["startFromOrigin"].as_bool().unwrap_or(old.is_none()) }),
            1 => json!({ "type": "root" }),
            _ if text(at::PATH).is_empty() => return Err("Enter the path of the checkout to run in.".into()),
            _ => json!({ "type": "existing_worktree", "worktreePath": text(at::PATH) }),
        };
        let model = &models[given[at::MODEL].choice()].0;
        let model = if *model == current { selection.clone() } else { model.split_once('\n').map_or(Value::Null, |(instance, model)| json!({ "instanceId": instance, "model": model })) };
        let project = &project_ids[given[at::PROJECT].choice()].0;
        let mut input = json!({
            "commandId": new_id(), "title": text(at::NAME), "prompt": text(at::PROMPT), "enabled": old.is_none() || task["enabled"] == true, "schedule": schedule(&given, &was)?, "projectId": project,
            "threadMode": MODES[given[at::DESTINATION].choice()], "sendMode": task["sendMode"].as_str().unwrap_or("queue"), "workspaceStrategy": place, "modelSelection": model,
            "runtimeMode": RUNTIME_MODES[given[at::PERMISSIONS].choice()].0, "interactionMode": task["interactionMode"].as_str().unwrap_or("default"),
            "gateScript": Some(text(at::GATE)).filter(|script| !script.is_empty()),
        });
        let thread = text(at::THREAD);
        let use_thread = given[at::DESTINATION].choice() != 0 && !thread.is_empty();
        input["threadId"] = json!(use_thread.then_some(thread));
        if let Some(id) = task["id"].as_str() {
            (input["id"], input["requireExisting"]) = (id.into(), true.into());
            // Its thread belongs to the project and destination it had.
            if !task["threadId"].is_null() && !use_thread {
                input["unbindThread"] = true.into();
            }
        }
        let work = view.read(cx).hub.read(cx).call::<UpsertTask>(&environment, input, cx);
        Ok(cx.background_spawn(async move { work.await.map(drop) }))
    }, window, cx);
}
