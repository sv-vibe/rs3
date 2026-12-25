//! Builds the timeline's lines after each update of a recorded thread and prints them beside the
//! records they came from, for `worklog.mjs` to compare with the web app's.
//! usage: worklog <recording.jsonl> [showAll|hideSuccessful|hideAll|zen]
#[path = "../../../core/src/state/mod.rs"]
#[allow(unused)]
mod state;

use rs3_wire::{Expanded, generated::OrchestrationV2ThreadStreamItem as Item};
use serde_json::{Value, json};
use state::{
    ThreadState,
    worklog::{self, Entries, Entry, Folds, Kind},
};
use std::{collections::BTreeMap, sync::Arc};

/// Every update of a long thread would say the same many times over.
const MOST: usize = 120;

fn step(entry: &Entry, root: &str) -> Value {
    json!([entry.id(), entry.display_label(Some(root)), entry.icon(), entry.has_failed()])
}

fn line(line: &worklog::Line, projection: &state::Projection, root: &str) -> Value {
    let item = |at: usize| {
        use state::Item as _;
        let item = &projection.rows[at].item;
        item.message_id().unwrap_or(item.id()).to_owned()
    };
    let steps = |entries: &[Arc<Entry>]| entries.iter().map(|entry| step(entry, root)).collect::<Vec<_>>();
    let shown = match &line.kind {
        Kind::User { at, after_own, before_own, continues_steer } => json!(["user", item(*at), after_own, before_own, continues_steer]),
        Kind::Reply { at, is_final, in_progress, may_be_empty } => json!(["reply", item(*at), is_final, in_progress, may_be_empty]),
        Kind::ReplyMeta { at } => json!(["assistant-meta", item(*at)]),
        Kind::Plan { at } => json!(["proposed-plan", item(*at)]),
        Kind::McpApp { .. } => json!(["mcp-app"]),
        Kind::Html { title, .. } => json!(["html-render", title]),
        Kind::Sent { text, .. } => json!(["sent-message", text]),
        Kind::Work { entries, expanded, label } => json!(["work", steps(entries), expanded, label]),
        Kind::Live { entry, entries, expanded, active, thought, .. } => {
            json!(["work-live", entry.live_label(Some(root), *active), steps(entries), expanded, active, thought.as_ref().map(|thought| thought.thought_line())])
        }
        Kind::Working { compacting, agents } => json!(["working", compacting, agents.as_ref().map(|agents| (agents.running, agents.expanded))]),
        Kind::Thinking { waiting, group } => json!(["thinking", waiting, group.as_ref().map(|group| group.1)]),
        Kind::Toggle { count, expanded, summary, icon, failed, .. } => json!(["work-toggle", summary, count, expanded, icon, failed]),
        Kind::Images(images) => json!(["viewed-images", images.iter().map(|image| json!([image.path, image.pending])).collect::<Vec<_>>()]),
        Kind::TurnFold { label, expanded, running, deferred, .. } => json!(["turn-fold", label, expanded, running, deferred]),
        Kind::AttemptFold { expanded, deferred, .. } => json!(["attempt-fold", expanded, deferred]),
        Kind::Compaction { label, title, tokens, active, failure, done } => json!(["context-compaction", label, title, tokens, active, failure.is_some(), done]),
        Kind::Event { at, summary, stopped_by } => json!(["event", item(*at), summary, stopped_by]),
        Kind::Subagents { rows, more } => json!(["subagents", rows.iter().map(|at| item(*at)).collect::<Vec<_>>(), more.as_ref().map(|more| (more.count, more.expanded))]),
    };
    json!({ "id": line.id, "continues": line.continues, "shown": shown })
}

fn main() {
    let file = std::env::args().nth(1).expect("a recording");
    let mut closed_folds = Folds::default();
    if let Some(mode) = std::env::args().nth(2) {
        closed_folds.visibility = serde_json::from_value(Value::String(mode)).expect("tool call visibility");
    }
    let mut session = 0;
    let mut threads: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for line in std::fs::read_to_string(file).unwrap().lines() {
        // Half an emoji at the end of a chunk, which only the wire crate's own reader accepts.
        let Ok(mut line) = serde_json::from_str::<Value>(line) else { continue };
        let sub = if let Some(sub) = line["sub"].as_str() {
            sub.to_owned()
        } else if line["tag"] == "orchestration.subscribeThread" {
            session += usize::from(line["part"] == "Input");
            format!("thread-{session}")
        } else {
            continue;
        };
        if line["part"] == "Output" && !sub.starts_with("shell") {
            let updates = threads.entry(sub).or_default();
            match line["value"].take() {
                Value::Array(batch) => updates.extend(batch),
                update => updates.push(update),
            }
        }
    }
    for (name, updates) in threads {
        let Some(id) = updates.iter().find_map(|update| update["projection"]["thread"]["id"].as_str()) else { continue };
        let mut state = ThreadState::new(id);
        let _ = state.subscribe();
        let mut entries = Entries::default();
        let mut opened = closed_folds.clone();
        let every = updates.len().div_ceil(MOST);
        for (index, update) in updates.iter().enumerate() {
            let item = serde_json::from_str::<Expanded<Item>>(&update.to_string()).unwrap().0;
            if state.receive(vec![item]) {
                let _ = state.subscribe();
            }
            if index % every != 0 && index + 1 != updates.len() {
                continue;
            }
            let Some(projection) = state.projection() else { continue };
            let root = "/work/project";
            let closed = worklog::rows(projection, &mut entries, &closed_folds);
            for line in &closed {
                match &line.kind {
                    Kind::TurnFold { key, .. } => drop(opened.runs.insert(key.clone())),
                    Kind::AttemptFold { attempt, .. } => drop(opened.attempts.insert(attempt.clone())),
                    _ => {}
                }
            }
            let groups = |lines: &[worklog::Line]| -> Vec<String> {
                let group = |line: &worklog::Line| match &line.kind {
                    Kind::Toggle { group, .. } | Kind::Live { group, .. } => Some(group.clone()),
                    Kind::Thinking { group: Some((group, _)), .. } => Some(group.clone()),
                    Kind::Subagents { more: Some(more), .. } => Some(more.group.clone()),
                    _ => None,
                };
                lines.iter().filter_map(group).collect()
            };
            opened.groups.extend(groups(&closed));
            opened.groups.extend(groups(&worklog::rows(projection, &mut entries, &opened)));
            let print = |lines: &[worklog::Line]| lines.iter().map(|entry| line(entry, projection, root)).collect::<Vec<_>>();
            let open = worklog::rows(projection, &mut entries, &opened);
            let folds = |folds: &Folds| json!({ "visibility": folds.visibility, "runs": folds.runs, "attempts": folds.attempts, "groups": folds.groups });
            println!(
                "{}",
                json!({ "name": format!("{name} #{index}"), "root": root, "projection": projection.to_wire(), "views": [
                    { "folds": folds(&closed_folds), "lines": print(&closed) },
                    { "folds": folds(&opened), "lines": print(&open) },
                ] })
            );
        }
    }
}
