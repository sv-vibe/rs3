//! The sentences for rs3's own MCP tools. Ports of `rs3McpToolPresentation.ts` and `rs3ToolSummary.ts`;
//! `conformance/tools.mjs` writes the table.
use super::activity::{read_result, text_of};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

#[derive(Deserialize)]
struct Table {
    definitions: HashMap<String, Definition>,
    summaries: HashMap<String, Summary>,
}

#[derive(Debug, Deserialize)]
pub struct Definition {
    pub action: String,
    pub icon: String,
    /// While running, completed, failed, declined and stopped.
    text: [String; 5],
    numbered: Option<[String; 5]>,
}

#[derive(Deserialize)]
struct Summary {
    /// For one and for several.
    done: [String; 2],
    tried: [String; 2],
    /// The field that tells the things a call touched apart.
    by: Option<String>,
}

static TABLE: LazyLock<Table> = LazyLock::new(|| serde_json::from_str(include_str!("tools.json")).expect("the generated table is valid"));

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    Completed,
    Failed,
    Unfinished,
}

pub struct Call<'a> {
    pub input: Option<&'a Value>,
    pub output: Option<&'a Value>,
    pub outcome: Outcome,
}

fn is_own_server(name: &str) -> bool {
    matches!(name.to_lowercase().as_str(), "rs3" | "rs3-code" | "rs3_code" | "rs3-code-direct" | "rs3_code_direct")
}

fn strip_prefix_ignoring_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len()).filter(|head| head.eq_ignore_ascii_case(prefix)).map(|_| &text[prefix.len()..])
}

/// The tool a provider's name for it stands for, which may be one this table does not know.
fn tool_name(value: &str) -> Option<&str> {
    let label = super::activity::compact_label(value);
    if let Some((server, tool)) = strip_prefix_ignoring_case(label, "mcp__").and_then(|rest| rest.split_once("__")).filter(|(server, tool)| !server.is_empty() && !tool.is_empty()) {
        return is_own_server(server).then_some(tool);
    }
    for server in ["rs3-code-direct", "rs3_code_direct", "rs3-code_direct", "rs3_code-direct", "rs3-code", "rs3_code", "rs3"] {
        let Some(rest) = strip_prefix_ignoring_case(label, server) else { continue };
        let tool = match rest.chars().next() {
            Some('.' | ':' | '/') => &rest[1..],
            Some(_) if rest.trim_start().starts_with('·') => rest.trim_start()[2..].trim_start(),
            Some(c) if c.is_whitespace() => rest.trim_start(),
            _ => continue,
        };
        if !tool.is_empty() {
            return Some(tool);
        }
    }
    let known = |name: &str| TABLE.definitions.contains_key(name) && !name.contains('?');
    let mcp = ["mcp--", "mcp__", "mcp-_", "mcp_-", "mcp-", "mcp_"].iter().find_map(|prefix| strip_prefix_ignoring_case(label, prefix)).unwrap_or(label);
    let own = ["rs3-code", "rs3_code", "rs3 code", "rs3code"].iter().find_map(|prefix| strip_prefix_ignoring_case(mcp, prefix));
    let candidate = own.and_then(|rest| rest.strip_prefix("__").or(rest.strip_prefix(['-', '_', '.', ':', '/', ' ']))).filter(|tool| !tool.is_empty()).unwrap_or(label);
    if known(candidate) {
        return Some(candidate);
    }
    strip_prefix_ignoring_case(label, "rs3-code-")?;
    let suffix = |name: &&String| known(name) && label.strip_suffix(name.as_str()).is_some_and(|rest| rest.ends_with('_'));
    TABLE.definitions.keys().filter(suffix).max_by_key(|name| name.len()).map(|name| name.as_str())
}

pub fn tool_id(name: Option<&str>) -> Option<&str> {
    tool_name(name?).filter(|name| TABLE.definitions.contains_key(*name) && !name.contains('?'))
}

fn field<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    value?.get(key)
}

pub fn definition(name: Option<&str>, input: Option<&Value>) -> Option<&'static Definition> {
    let name = tool_id(name)?;
    let args = field(input, "args");
    let key = match name {
        "pull_request_list" if text_of(field(input, "query").or(field(args, "query"))).is_some_and(|query| !query.trim().is_empty()) => "pull_request_list?query".into(),
        "rs3_mcp_server_update" if field(input, "server").is_some_and(Value::is_null) => "rs3_mcp_server_update?remove".into(),
        "rs3_thread_configure" if input.is_some_and(|input| input.is_object() || input.is_array()) && field(input, "modelSelection").filter(|value| !value.is_null()).or(field(args, "modelSelection")).is_none() => "rs3_thread_configure?read".into(),
        "rs3_queue" | "rs3_pending_request" => text_of(field(input, "action")).map_or(String::new(), |action| format!("{name}_{action}")),
        "rs3_thread_transfer" => match text_of(field(input, "action")) {
            Some("fork") => "rs3_thread_fork".into(),
            Some("merge_back") => "rs3_thread_merge_back".into(),
            Some("status") => "rs3_thread_transfers".into(),
            _ => String::new(),
        },
        _ => String::new(),
    };
    TABLE.definitions.get(&key).or_else(|| TABLE.definitions.get(name))
}

pub fn summary_action(name: Option<&str>, input: Option<&Value>) -> Option<&'static str> {
    let definition = definition(name, input)?;
    if tool_id(name) == Some("schedule_task") && input.is_some_and(Value::is_object) {
        return Some(if field(input, "scheduledTaskId").is_none() { "schedule-create" } else { "schedule-update" });
    }
    Some(&definition.action)
}

/// The sentence for a call in one of the states of `Definition::text`.
pub fn sentence(definition: &Definition, status: usize, data: Option<&Value>) -> String {
    let input = ["arguments", "input", "rawInput"].iter().find_map(|key| field(data, key).filter(|value| value.is_object()));
    let linked = text_of(field(input, "url")).and_then(change_request_number);
    let number = linked.or_else(|| field(input, "number").and_then(Value::as_i64).filter(|number| *number > 0));
    match (&definition.numbered, number) {
        (Some(numbered), Some(number)) => numbered[status].replace("{n}", &number.to_string()),
        _ => definition.text[status].clone(),
    }
}

/// The number in a merge request's address.
fn change_request_number(url: &str) -> Option<i64> {
    let (_, rest) = url.split_once("/-/merge_requests/")?;
    let digits = rest.find(|c: char| !c.is_ascii_digit()).map_or(rest, |end| &rest[..end]);
    digits.parse().ok().filter(|number| *number > 0)
}

fn id(value: Option<&Value>) -> Option<&str> {
    text_of(value).filter(|value| !value.trim().is_empty())
}

struct Read {
    input: Option<Value>,
    output: Option<Value>,
    outcome: Outcome,
}

fn read_input(input: Option<&Value>) -> Option<Value> {
    let input = read_result(input?).data?;
    // Some providers keep the envelope an MCP call came in.
    if input.get("toolName").is_some_and(Value::is_string) { input.get("args").filter(|args| args.is_object()).cloned() } else { Some(input) }
}

fn count_distinct(ids: &[Option<String>]) -> usize {
    ids.iter().flatten().collect::<HashSet<_>>().len() + ids.iter().filter(|id| id.is_none()).count()
}

fn plural(count: usize, one: &str, other: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { other })
}

/// The label for calls with the same action, and how many of them failed.
pub fn summarize(action: &str, calls: &[Call]) -> (String, usize) {
    let results: Vec<Read> = calls
        .iter()
        .map(|call| {
            let output = call.output.map(read_result).unwrap_or_default();
            Read { input: read_input(call.input), output: output.data, outcome: if output.failed { Outcome::Failed } else { call.outcome } }
        })
        .collect();
    let mut failed = results.iter().filter(|call| call.outcome == Outcome::Failed).count();
    let done = results.iter().any(|call| call.outcome == Outcome::Completed);
    let selected: Vec<&Read> = results.iter().filter(|call| !done || call.outcome == Outcome::Completed).collect();
    let count = selected.len();
    let input = |call: &Read, key: &str| id(field(call.input.as_ref(), key)).map(str::to_owned);
    let output = |call: &Read, key: &str| id(field(call.output.as_ref(), key)).map(str::to_owned);
    let threads: Vec<Option<String>> = selected
        .iter()
        .map(|call| output(call, "threadId").or_else(|| id(field(field(call.output.as_ref(), "thread"), "threadId")).map(str::to_owned)).or_else(|| input(call, "threadId")))
        .collect();
    let named = threads.iter().all(Option::is_some);
    let thread_count = threads.iter().collect::<HashSet<_>>().len();
    let list = |key: &str| -> Vec<Value> { selected.iter().flat_map(|call| field(call.output.as_ref(), key).and_then(Value::as_array).cloned().unwrap_or_default()).collect() };
    let summary = TABLE.summaries.get(action);
    let say = |count: usize| {
        let texts = summary.map(|summary| if done { &summary.done } else { &summary.tried });
        texts.map_or_else(String::new, |texts| texts[(count != 1) as usize].replace('#', &count.to_string()))
    };
    let to_threads = || plural(thread_count, "thread", "threads");
    let label = match action {
        "thread-read" if named => format!("{} {}", if done { "Read" } else { "Tried to read" }, to_threads()),
        "thread-wait" if named => format!("{} {}", if done { "Waited on" } else { "Tried to wait on" }, to_threads()),
        "thread-send" => {
            let messages = count_distinct(&selected.iter().map(|call| output(call, "messageId")).collect::<Vec<_>>());
            let verb = if done { "Sent" } else { "Tried to send" };
            match () {
                _ if !named => say(messages),
                _ if messages == thread_count && messages > 1 => format!("{verb} messages to {}", to_threads()),
                _ => format!("{verb} {} to {}", plural(messages, "message", "messages"), to_threads()),
            }
        }
        "thread-create" => {
            let mut created = HashSet::new();
            let known = done
                && selected.iter().all(|call| {
                    let threads = field(call.output.as_ref(), "threads").and_then(Value::as_array).cloned().unwrap_or_else(|| call.output.iter().cloned().collect());
                    !threads.is_empty() && threads.iter().all(|thread| text_of(thread.get("status")) == Some("rolled_back") || id(thread.get("threadId")).is_some_and(|id| { created.insert(id.to_owned()); true }))
                        || field(call.output.as_ref(), "threads").and_then(Value::as_array).is_some_and(Vec::is_empty)
                });
            if known { format!("Created {}", plural(created.len(), "thread", "threads")) } else { say(count) }
        }
        "attachment-send" if named => {
            let mut messages: Vec<(String, usize)> = Vec::new();
            for (index, call) in selected.iter().enumerate() {
                let key = output(call, "messageId").unwrap_or_else(|| format!("call-{index}"));
                let sent = field(call.input.as_ref(), "attachments").and_then(Value::as_array).map_or(0, Vec::len);
                match messages.iter_mut().find(|(known, _)| *known == key) {
                    Some(message) => message.1 = sent,
                    None => messages.push((key, sent)),
                }
            }
            let verb = if done { "Sent" } else { "Tried to send" };
            let attachments: usize = messages.iter().map(|(_, sent)| sent).sum();
            if messages.iter().all(|(_, sent)| *sent > 0) { format!("{verb} {} to {}", plural(attachments, "attachment", "attachments"), to_threads()) } else { format!("{verb} attachments to {}", to_threads()) }
        }
        "link-pr" | "unlink-pr" => {
            let key = if action == "link-pr" { "linkedCount" } else { "unlinkedCount" };
            let counts = selected.iter().map(|call| {
                let reported = field(call.output.as_ref(), key).and_then(Value::as_u64).map(|count| count as usize);
                reported.or_else(|| (field(call.input.as_ref(), "url").is_some() || field(call.input.as_ref(), "number").is_some()).then_some(1))
            });
            match counts.sum::<Option<usize>>() {
                None => say(1),
                Some(count) => {
                    let verb = match (action, done) {
                        ("link-pr", true) => "Linked",
                        ("link-pr", false) => "Tried to link",
                        (_, true) => "Unlinked",
                        (_, false) => "Tried to unlink",
                    };
                    format!("{verb} {}", plural(count, "pull request", "pull requests"))
                }
            }
        }
        "write-pr-guides" => {
            let guides = list("guides");
            let refused = guides.iter().filter(|guide| text_of(guide.get("outcome")) == Some("failed")).count();
            let started = guides.len() - refused;
            failed += refused;
            let verb = if done { "Started" } else { "Tried to start" };
            match () {
                _ if guides.is_empty() => say(count),
                _ if started == 0 => format!("Could not start {}", plural(refused, "review guide", "review guides")),
                _ if refused > 0 => format!("{verb} {}, {refused} failed", plural(started, "review guide", "review guides")),
                _ => format!("{verb} {}", plural(started, "review guide", "review guides")),
            }
        }
        "create-pr" if done => {
            let existing = selected.iter().filter(|call| field(call.output.as_ref(), "created") == Some(&Value::Bool(false))).count();
            let opened = count - existing;
            match () {
                _ if opened == 0 => format!("Found {}", plural(existing, "open pull request", "open pull requests")),
                _ if existing == 0 => say(opened),
                _ => format!("Opened {}, found {existing} open", plural(opened, "pull request", "pull requests")),
            }
        }
        "merge-pr" if done => {
            let is_queued = |call: &&&Read| match field(call.output.as_ref(), "state") {
                None => field(call.input.as_ref(), "auto") == Some(&Value::Bool(true)),
                Some(state) => state != "merged",
            };
            let queued = selected.iter().filter(is_queued).count();
            let merged = count - queued;
            match () {
                _ if merged == 0 => format!("Queued {} to merge", plural(queued, "pull request", "pull requests")),
                _ if queued == 0 => say(merged),
                _ => format!("Merged {}, queued {queued}", plural(merged, "pull request", "pull requests")),
            }
        }
        "ci-rerun" => {
            let checks = list("checks");
            let rerun = checks.iter().filter(|check| check.get("rerun") == Some(&Value::Bool(true))).count();
            let refused = checks.len() - rerun;
            failed += refused;
            match () {
                _ if !done => say(count),
                _ if checks.is_empty() && selected.iter().any(|call| field(call.output.as_ref(), "checks").is_some_and(Value::is_array)) => "Found no failed checks to re-run".into(),
                _ if checks.is_empty() => say(count),
                _ if rerun == 0 => format!("Could not re-run {}", plural(refused, "check", "checks")),
                _ if refused == 0 => format!("Re-ran {}", plural(rerun, "check", "checks")),
                _ => format!("Re-ran {}, {refused} refused", plural(rerun, "check", "checks")),
            }
        }
        _ => match summary.and_then(|summary| summary.by.as_deref()) {
            None => say(count),
            Some("threadId") if matches!(action, "thread-read" | "thread-wait" | "attachment-send") => say(count),
            Some("threadId") => say(count_distinct(&threads)),
            Some("name") => {
                // A name means one server per environment and project.
                let server = |call: &&Read| input(call, "name").map(|name| format!("{}\n{}\n{name}", input(call, "environmentId").unwrap_or_default(), input(call, "projectId").unwrap_or_default()));
                say(count_distinct(&selected.iter().map(server).collect::<Vec<_>>()))
            }
            Some("projectId") => say(count_distinct(&selected.iter().map(|call| output(call, "id").or_else(|| output(call, "projectId")).or_else(|| input(call, "projectId"))).collect::<Vec<_>>())),
            Some(key) => say(count_distinct(&selected.iter().map(|call| output(call, key).or_else(|| input(call, key))).collect::<Vec<_>>())),
        },
    };
    (label, failed)
}

/// A finished call whose result says something other than its usual sentence.
pub fn outcome_label(action: &str, input: Option<&Value>, output: Option<&Value>) -> Option<String> {
    let read = output.map(read_result).unwrap_or_default().data;
    let get = |key: &str| field(read.as_ref(), key);
    let any = |key: &str, test: &dyn Fn(&Value) -> bool| get(key).and_then(Value::as_array).is_some_and(|entries| entries.iter().any(test));
    let contradicted = match action {
        "create-pr" => get("created") == Some(&Value::Bool(false)),
        "merge-pr" => match get("state") {
            None => field(read_input(input).as_ref(), "auto") == Some(&Value::Bool(true)),
            Some(state) => state != "merged",
        },
        "write-pr-guides" => any("guides", &|guide| text_of(guide.get("outcome")) == Some("failed")),
        "ci-rerun" => get("checks").and_then(Value::as_array).is_some_and(Vec::is_empty) || any("checks", &|check| check.get("rerun") != Some(&Value::Bool(true))),
        _ => false,
    };
    contradicted.then(|| summarize(action, &[Call { input, output, outcome: Outcome::Completed }]).0)
}
