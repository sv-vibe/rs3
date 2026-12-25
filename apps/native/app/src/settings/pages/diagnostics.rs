//! What an environment's server is doing: processes, traces, and where it sends telemetry.
use super::{managed, some};
use crate::{
    live::Notice,
    settings::{
        Settings,
        dialogs::{Ask, Kind, ask, confirm},
        rows::{Line, note, problem, section},
        rpc::{CheckEndpoint, HostResources, History, Processes, SignalProcess, Traces},
        time,
    },
};
use crate::settings::look::{Sizes as _};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::settings::scoped::Change;
use serde_json::{Value, json};
use std::collections::HashMap;

const SHOWN: usize = 20;

#[derive(Default)]
pub struct State {
    of: Option<String>,
    window: usize,
    found: HashMap<Part, Result<Value, String>>,
    asking: Vec<Part>,
    /// What each telemetry address answered.
    checks: HashMap<&'static str, String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    Host,
    Processes,
    History(usize),
    Traces,
}

pub fn refresh(this: &mut Settings, cx: &mut Context<Settings>) {
    let wanted = this.single().filter(|id| this.hub.read(cx).remote(id).is_some_and(|remote| remote.is_connected() && remote.may("diagnostics:read")));
    if wanted == this.pages.diagnostics.of {
        return;
    }
    this.pages.diagnostics = State { of: wanted.clone(), window: 1, ..State::default() };
    if wanted.is_some() {
        [Part::Host, Part::Processes, Part::History(1), Part::Traces].into_iter().for_each(|part| load(this, part, cx));
    }
}

/// Only when the page opens or someone asks: servers sample processes for whoever watches.
fn load(this: &mut Settings, part: Part, cx: &mut Context<Settings>) {
    let Some(id) = this.pages.diagnostics.of.clone().filter(|_| !this.pages.diagnostics.asking.contains(&part)) else { return };
    this.pages.diagnostics.asking.push(part);
    let hub = this.hub.read(cx);
    let work = match part {
        Part::Host => hub.call::<HostResources>(&id, json!({}), cx),
        Part::Processes => hub.call::<Processes>(&id, json!({}), cx),
        Part::History(index) => {
            let (_, minutes, bucket) = WINDOWS[index];
            hub.call::<History>(&id, json!({ "windowMs": minutes * 60_000, "bucketMs": bucket * 1000 }), cx)
        }
        Part::Traces => hub.call::<Traces>(&id, json!({}), cx),
    };
    cx.spawn(async move |this, cx| {
        let result = work.await;
        let _ = this.update(cx, |this, cx| {
            let state = &mut this.pages.diagnostics;
            if state.of.as_ref() == Some(&id) {
                state.asking.retain(|asked| *asked != part);
                state.found.insert(part, result);
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

fn reload(this: &Settings, part: Part, name: &'static str, cx: &mut Context<Settings>) -> AnyElement {
    let busy = this.pages.diagnostics.asking.contains(&part);
    Button::new(name).ghost().xsmall().icon(IconName::RefreshCw).disabled(busy).tooltip(name).accessibility_label(name).on_click(cx.listener(move |this, _, _, cx| load(this, part, cx))).into_any_element()
}

fn duration(ms: &Value) -> String {
    let ms = ms.as_f64().unwrap_or_default();
    if ms >= 60_000. { format!("{:.1} min", ms / 60_000.) } else if ms >= 1000. { format!("{:.2} s", ms / 1000.) } else if ms >= 10. { format!("{ms:.0} ms") } else { format!("{ms:.1} ms") }
}

/// Numbers side by side, each under its name.
fn figures(all: Vec<(&'static str, String)>, cx: &App) -> AnyElement {
    let colors = cx.theme().colors;
    h_flex()
        .flex_wrap()
        .gap_6()
        .px_4()
        .py_3()
        .children(all.into_iter().map(|(name, value)| v_flex().id(name).role(Role::Group).aria_label(format!("{name}: {value}")).child(div().text_xs().text_color(colors.muted_foreground).child(name)).child(div().text_sm().font_weight(FontWeight::MEDIUM).child(value))))
        .into_any_element()
}

/// The way here from Maintenance.
pub fn entry(this: &Settings, cx: &mut Context<Settings>) -> AnyElement {
    let text = if this.now.known.len() > 1 && this.now.scope.environments.len() != 1 { "Inspect processes, resource use, and logs on one environment at a time." } else { "Inspect processes, resource use, and logs on this environment." };
    let open = Button::new("view-diagnostics").outline().sm().label("View diagnostics").on_click(cx.listener(|this, _, window, cx| this.show(super::Page::Diagnostics, window, cx)));
    section("Diagnostics", None, vec![Line::new("diagnostics", "Diagnostics", text).control(open).into_any_element()], cx)
}

pub fn render(this: &mut Settings, _: &mut Window, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    let Some(id) = this.single() else { return vec![] };
    let Some(remote) = this.hub.read(cx).remote(&id) else { return vec![] };
    if !remote.is_connected() {
        return vec![note("Connect an environment to see diagnostics.", cx)];
    }
    if !remote.may("diagnostics:read") {
        return vec![note("This connection cannot view diagnostics.", cx)];
    }
    let mut parts = vec![host(this, cx), processes(this, &id, cx), history(this, cx)];
    parts.extend(traces(this, cx));
    parts.push(telemetry(this, &id, cx));
    parts
}

/// The answer, or a row that stands in for it.
fn found(this: &Settings, part: Part, loading: &'static str, cx: &App) -> Result<Value, AnyElement> {
    match this.pages.diagnostics.found.get(&part) {
        Some(Ok(found)) => Ok(found.clone()),
        Some(Err(why)) => Err(problem(why.clone(), cx)),
        None => Err(note(loading, cx)),
    }
}

fn host(this: &Settings, cx: &mut Context<Settings>) -> AnyElement {
    let rows = match found(this, Part::Host, "Loading host resources…", cx) {
        Err(row) => vec![row],
        Ok(host) => {
            let size = |value: &Value| time::bytes(value.as_f64().unwrap_or_default());
            let mut all = Vec::new();
            if let Some(cpu) = host["cpuUtilization"].as_f64() {
                all.push(("CPU", format!("{:.0}% of {} cores", cpu * 100., host["cpuCount"])));
            }
            if host["totalMemoryBytes"].is_number() {
                all.push(("Memory free", format!("{} of {}", size(&host["availableMemoryBytes"]), size(&host["totalMemoryBytes"]))));
            }
            if host["diskTotalBytes"].is_number() {
                all.push(("Disk free", format!("{} of {}", size(&host["diskFreeBytes"]), size(&host["diskTotalBytes"]))));
            }
            vec![figures(all, cx)]
        }
    };
    section("Machine", Some(reload(this, Part::Host, "Refresh host resources", cx)), rows, cx)
}

fn processes(this: &Settings, id: &str, cx: &mut Context<Settings>) -> AnyElement {
    let mut rows = Vec::new();
    match found(this, Part::Processes, "Loading live processes...", cx) {
        Err(row) => rows.push(row),
        Ok(found) => {
            rows.push(figures(vec![
                ("Child Processes", found["processCount"].to_string()),
                ("CPU", format!("{:.1}%", found["totalCpuPercent"].as_f64().unwrap_or_default())),
                ("Memory", time::bytes(found["totalRssBytes"].as_f64().unwrap_or_default())),
                ("Server PID", found["serverPid"].to_string()),
            ], cx));
            let error = some(&found["error"])["message"].as_str();
            rows.extend(error.map(|why| problem(why.to_owned(), cx)));
            let list = found["processes"].as_array().cloned().unwrap_or_default();
            if list.is_empty() && error.is_none() {
                rows.push(note("No live descendant processes found.", cx));
            }
            let may = this.hub.read(cx).remote(id).is_some_and(|remote| remote.may("environment:maintain"));
            rows.extend(list.iter().map(|process| {
                let command = process["command"].as_str().unwrap_or_default().to_owned();
                let name = process["name"].as_str().unwrap_or_else(|| command.split_whitespace().next().unwrap_or("Process")).to_owned();
                let depth = process["depth"].as_f64().unwrap_or_default().min(6.) as f32;
                let (stop, kill) = (process.clone(), process.clone());
                let numbers = format!("{:.1}% CPU · {} · PID {} · {}", process["cpuPercent"].as_f64().unwrap_or_default(), time::bytes(process["rssBytes"].as_f64().unwrap_or_default()), process["pid"], process["elapsed"].as_str().unwrap_or_default());
                div()
                    .pl(px(depth * 12.))
                    .child(Line::new(format!("process-{}", process["pid"]), name.clone(), numbers).control(
                        h_flex()
                            .gap_1()
                            .child(Button::new("stop").ghost().xs().label("Stop").disabled(!may).tooltip("Send SIGINT").accessibility_label(format!("Stop {name}")).on_click(cx.listener(move |this, _, _, cx| signal(this, &stop, "SIGINT", cx))))
                            .child(Button::new("kill").ghost().xs().label("Kill").disabled(!may).tooltip("Send SIGKILL").accessibility_label(format!("Kill {name}")).on_click(cx.listener(move |_, _, window, cx| {
                                let (view, process) = (cx.entity(), kill.clone());
                                confirm(format!("Send SIGKILL to process {}?", process["pid"]), "This cannot be handled by the process.", "Send SIGKILL", move |_, cx| view.update(cx, |this, cx| signal(this, &process, "SIGKILL", cx)), window, cx);
                            }))),
                    ).below(div().text_xs().font_family(cx.theme().mono_font_family.clone()).text_color(cx.theme().colors.muted_foreground).truncate().child(command)))
                    .into_any_element()
            }));
        }
    }
    section("Live Processes", Some(reload(this, Part::Processes, "Refresh process diagnostics", cx)), rows, cx)
}

fn signal(this: &mut Settings, process: &Value, signal: &'static str, cx: &mut Context<Settings>) {
    let Some(id) = this.pages.diagnostics.of.clone() else { return };
    let work = this.hub.read(cx).call::<SignalProcess>(&id, json!({ "pid": process["pid"], "startTimeMs": process["startTimeMs"], "signal": signal }), cx);
    cx.spawn(async move |this, cx| {
        let result = work.await;
        let _ = this.update(cx, |this, cx| {
            let why = match result {
                Ok(sent) if sent["signaled"] == true => None,
                Ok(sent) => Some(some(&sent["message"]).as_str().unwrap_or("It might already have exited.").to_owned()),
                Err(why) => Some(why),
            };
            if let Some(why) = why {
                this.tell(Notice::failed(format!("Could not send {signal}"), why), cx);
            }
            load(this, Part::Processes, cx);
        });
    })
    .detach();
}

fn traces(this: &Settings, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    let action = reload(this, Part::Traces, "Refresh trace diagnostics", cx);
    let data = match found(this, Part::Traces, "Loading trace diagnostics…", cx) {
        Err(row) => return vec![section("Trace Diagnostics", Some(action), vec![row], cx)],
        Ok(data) => data,
    };
    let number = |key: &str| data[key].to_string();
    let mut head = vec![figures(vec![("Spans", number("recordCount")), ("Failures", number("failureCount")), ("Slow Spans", number("slowSpanCount")), ("Parse Errors", number("parseErrorCount"))], cx)];
    if let Some(error) = some(&data["error"])["message"].as_str() {
        head.push(problem(error.to_owned(), cx));
    } else if some(&data["partialFailure"]) == true {
        head.push(problem("Some trace files could not be read, so diagnostics may be incomplete.", cx));
    }
    head.push(Line::new("trace-file", "Trace file", data["traceFilePath"].as_str().unwrap_or_default().to_owned()).control(copy("Copy path", data["traceFilePath"].as_str().unwrap_or_default())).into_any_element());
    let mut parts = vec![section("Trace Diagnostics", Some(action), head, cx)];
    let text = |row: &Value, key: &str| row[key].as_str().unwrap_or_default().to_owned();
    // Each list: its title, its key, what an empty one says, and a row's words.
    type Words = fn(&Value) -> String;
    let lists: [(&str, &str, &str, Words); 5] = [
        ("Latest Failures", "latestFailures", "No failed spans found.", |row| format!("{} · {}", duration(&row["durationMs"]), time::ago(&row["endedAt"]))),
        ("Most Common Failures", "commonFailures", "No repeated failures found.", |row| format!("{} times · last {}", row["count"], time::ago(&row["lastSeenAt"]))),
        ("Slowest Spans", "slowestSpans", "No spans found.", |row| format!("{} · {}", duration(&row["durationMs"]), time::ago(&row["endedAt"]))),
        ("Span Logs", "latestWarningAndErrorLogs", "No warnings or errors found.", |row| format!("{} · {}", row["level"].as_str().unwrap_or_default(), time::ago(&row["seenAt"]))),
        ("Top Span Names", "topSpansByCount", "No spans found.", |row| format!("{} runs · {} failed · {} on average · {} at most", row["count"], row["failureCount"], duration(&row["averageDurationMs"]), duration(&row["maxDurationMs"]))),
    ];
    for (title, key, empty, words) in lists {
        let all = data[key].as_array().cloned().unwrap_or_default();
        let mut rows: Vec<AnyElement> = all.iter().take(SHOWN).enumerate().map(|(index, row)| {
            let name = if row["name"].is_string() { text(row, "name") } else { text(row, "spanName") };
            let cause = if row["cause"].is_string() { text(row, "cause") } else { text(row, "message") };
            Line::new(format!("{key}-{index}"), name, words(row))
                .when(row["traceId"].is_string(), |line| line.control(copy("Copy full trace ID", row["traceId"].as_str().unwrap_or_default())))
                .when(!cause.is_empty(), |line| line.below(div().text_xs().line_clamp(4).text_color(cx.theme().colors.muted_foreground).child(cause)))
                .into_any_element()
        }).collect();
        if rows.is_empty() {
            rows.push(note(empty, cx));
        }
        parts.push(section(title, None, rows, cx));
    }
    parts
}

fn copy(name: &'static str, text: &str) -> AnyElement {
    let text = text.to_owned();
    Button::new("copy").ghost().xsmall().icon(IconName::Copy).tooltip(name).accessibility_label(name).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))).into_any_element()
}

const SIGNALS: [(&str, &str, &str); 3] = [("traces", "otlpTracesUrl", "Traces URL"), ("metrics", "otlpMetricsUrl", "Metrics URL"), ("logs", "otlpLogsUrl", "Logs URL")];

/// Where the server exports telemetry. Nothing is sent unless someone enters an address.
fn telemetry(this: &Settings, id: &str, cx: &mut Context<Settings>) -> AnyElement {
    let held = this.now.targets.first().map(|target| target.settings["observability"].clone()).unwrap_or_default();
    let lock = managed(this, id, "observability", cx).or_else(|| (!this.hub.read(cx).remote(id).is_some_and(|remote| remote.may("settings:write"))).then(|| "This connection cannot change these addresses.".into()));
    let is_locked = lock.is_some();
    let mut rows: Vec<AnyElement> = vec![note("Send this server's telemetry to a collector of your own. Empty sends nothing.", cx)];
    rows.extend(lock.map(|why| note(why, cx)));
    rows.extend(SIGNALS.iter().map(|&(signal, key, title)| {
        let url = held[key].as_str().unwrap_or_default().to_owned();
        let (edited, checked, id) = (url.clone(), url.clone(), id.to_owned());
        let check = (!url.is_empty()).then(|| Button::new("check").outline().sm().label("Check").accessibility_label(format!("Check {title}")).on_click(cx.listener(move |this, _, _, cx| {
            this.pages.diagnostics.checks.insert(signal, "Checking…".into());
            let work = this.hub.read(cx).call::<CheckEndpoint>(&id, json!({ "signal": signal, "url": checked }), cx);
            cx.spawn(async move |this, cx| {
                let answer = match work.await {
                    Ok(answer) => match answer["_tag"].as_str() {
                        Some("Accepted") => "The collector accepted a test.".to_owned(),
                        Some("Rejected") => format!("The collector refused the test{}.", answer["status"].as_i64().map(|status| format!(" with status {status}")).unwrap_or_default()),
                        _ => format!("Nothing answered there. {}", answer["message"].as_str().or(answer["reason"].as_str()).unwrap_or_default()),
                    },
                    Err(why) => why,
                };
                let _ = this.update(cx, |this, cx| {
                    this.pages.diagnostics.checks.insert(signal, answer);
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
        })));
        let edit = Button::new("edit").outline().sm().label(if url.is_empty() { "Set" } else { "Edit" }).disabled(is_locked).accessibility_label(format!("Edit {title}")).on_click(cx.listener(move |_, _, window, cx| {
            let view = cx.entity();
            ask(title, "", "Save", vec![Ask::new("Address", edited.clone(), Kind::Line).placeholder(format!("http://localhost:4318/v1/{signal}")).hint("Restart the server to apply.")], move |given, _, cx| {
                let text = given[0].text().to_owned();
                if !text.is_empty() && !url::Url::parse(&text).is_ok_and(|url| matches!(url.scheme(), "http" | "https")) {
                    return Err("Enter an http:// or https:// URL.".into());
                }
                view.update(cx, |this, cx| {
                    this.pages.diagnostics.checks.insert(signal, "Saved. Restart the server to apply.".into());
                    this.save(Change::Set(json!({ "observability": { key: text } })), cx);
                });
                Ok(Task::ready(Ok(())))
            }, window, cx);
        }));
        let answer = this.pages.diagnostics.checks.get(signal).cloned();
        Line::new(format!("otlp-{signal}"), title, if url.is_empty() { "Not set".to_owned() } else { url }).control(h_flex().gap_2().children(check).child(edit)).when_some(answer, |line, answer| line.below(div().id("answer").role(Role::Status).aria_label(answer.clone()).text_xs().text_color(cx.theme().colors.muted_foreground).child(answer))).into_any_element()
    }));
    section("OpenTelemetry", None, rows, cx)
}

const WINDOWS: [(&str, i32, i32); 4] = [("5 min", 5, 30), ("15 min", 15, 60), ("30 min", 30, 120), ("1 hour", 60, 300)];

fn history(this: &Settings, cx: &mut Context<Settings>) -> AnyElement {
    let index = this.pages.diagnostics.window;
    let part = Part::History(index);
    let view = cx.entity();
    let options = WINDOWS.iter().enumerate().map(|(i, (name, ..))| ((*name).into(), i == index, None)).collect();
    let menu = crate::settings::rows::choice("history-window", "Resource history window", WINDOWS[index].0, options, false, move |index, _, cx| {
        view.update(cx, |this, cx| {
            this.pages.diagnostics.window = index;
            load(this, Part::History(index), cx);
            cx.notify();
        });
    }, cx);
    let head = Some(h_flex().gap_2().child(menu).child(reload(this, part, "Refresh resource history", cx)).into_any_element());
    let data = match found(this, part, "Collecting process resource samples...", cx) {
        Ok(data) => data,
        Err(row) => return section("Resource History", head, vec![row], cx),
    };
    let processes = data["topProcesses"].as_array().map(Vec::as_slice).unwrap_or_default();
    let number = |value: &Value| value.as_f64().unwrap_or_default();
    let interval = &data["sampleIntervalMs"];
    let mut rows = vec![figures(vec![
        ("CPU Time", format!("{:.1} s", number(&data["totalCpuSecondsApprox"]))),
        ("Samples", data["retainedSampleCount"].to_string()),
        ("Interval", if interval == 0 { "On demand".into() } else { duration(interval) }),
        ("Processes", processes.len().to_string()),
    ], cx)];
    if let Some(error) = some(&data["error"])["message"].as_str() {
        rows.push(problem(error.to_owned(), cx));
    }
    if let Some(buckets) = data["buckets"].as_array().filter(|b| !b.is_empty()) {
        let peak = buckets.iter().map(|b| number(&b["maxCpuPercent"])).fold(1., f64::max);
        let color = cx.theme().colors.primary;
        let bars = buckets.iter().enumerate().map(|(i, b)| {
            let cpu = number(&b["maxCpuPercent"]);
            let label = format!("{} · peak CPU {cpu:.1}% · {}", time::ago(&b["endedAt"]), time::bytes(number(&b["maxRssBytes"])));
            div().id(("bucket", i)).role(Role::Group).aria_label(label.clone()).tooltip(move |window, cx| component::tooltip::Tooltip::new(label.clone()).build(window, cx))
                .flex_1().rounded_sm().bg(color).h(px((cpu / peak * 42.).max(1.) as f32))
        });
        rows.push(v_flex().px_4().pb_2().gap_1().text_xs().child(format!("Peak CPU · {peak:.1}% scale")).child(h_flex().items_end().gap_1().children(bars)).into_any_element());
    }
    for p in processes {
        let name = p["name"].as_str().or_else(|| p["command"].as_str()).unwrap_or("Process");
        let text = format!("PID {} · {:.1} s CPU · {:.1}% average · {:.1}% peak · {} peak memory", p["pid"], number(&p["cpuSecondsApprox"]), number(&p["avgCpuPercent"]), number(&p["maxCpuPercent"]), time::bytes(number(&p["maxRssBytes"])));
        rows.push(Line::new(format!("history-{}", p["processKey"]), name.to_owned(), text).into_any_element());
    }
    section("Resource History", head, rows, cx)
}
