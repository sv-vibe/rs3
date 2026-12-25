//! The Rust state in the shape the original's JSON has.
use crate::state::{Gap, History, Row, Seam, ShellState, ShellStatus, ThreadState, ThreadStatus};
use serde::Serialize;
use serde_json::{Map, Value, json};

fn plain(value: &impl Serialize) -> Value {
    serde_json::to_value(value).unwrap()
}

fn row(row: &Row, with_position: bool) -> Value {
    let mut out = json!({
        "visibility": plain(&row.visibility), "sourceThreadId": row.source_thread_id, "sourceItemId": row.source_item_id, "item": plain(&*row.item),
    });
    if with_position {
        out["position"] = row.position.into();
    }
    if let Some(anchor) = &row.work_anchor_id {
        out["workAnchorId"] = anchor.as_str().into();
    }
    out
}

/// Everything the look of a row depends on. Its index is not part of that.
pub fn thread_rows(state: &ThreadState) -> Vec<u64> {
    let drawn = |row: &Row| hash(&(&row.item, &row.visibility, &row.source_thread_id, &row.work_anchor_id));
    state.projection().map(|projection| projection.rows.iter().map(drawn).collect()).unwrap_or_default()
}

pub fn shell_rows(state: &ShellState) -> Vec<u64> {
    state.shell().map(|shell| shell.threads.iter().map(|thread| hash(&thread)).collect()).unwrap_or_default()
}

fn hash(value: &impl std::fmt::Debug) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    format!("{value:?}").hash(&mut hasher);
    hasher.finish()
}

pub fn thread_records(state: &ThreadState, wanted: impl Fn(&str) -> bool) -> Option<Map<String, Value>> {
    let held = state.projection()?;
    let mut out = Map::new();
    let mut put = |key: &str, value: &dyn Fn() -> Value| {
        if wanted(key) {
            out.insert(key.into(), value());
        }
    };
    put("thread", &|| plain(&held.thread));
    put("runs", &|| plain(&held.runs));
    put("attempts", &|| plain(&held.attempts));
    put("nodes", &|| plain(&held.nodes));
    put("subagents", &|| plain(&held.subagents));
    put("providerSessions", &|| plain(&held.provider_sessions));
    put("providerThreads", &|| plain(&held.provider_threads));
    put("providerTurns", &|| plain(&held.provider_turns));
    put("runtimeRequests", &|| plain(&held.runtime_requests));
    put("messages", &|| plain(&held.messages));
    put("plans", &|| plain(&held.plans));
    put("turnItems", &|| held.turn_items.iter().map(|item| plain(&**item)).collect());
    put("checkpointScopes", &|| plain(&held.checkpoint_scopes));
    put("checkpoints", &|| plain(&held.checkpoints));
    put("contextHandoffs", &|| plain(&held.context_handoffs));
    put("contextTransfers", &|| plain(&held.context_transfers));
    put("visibleTurnItems", &|| held.rows.iter().map(|held| row(held, true)).collect());
    put("updatedAt", &|| plain(&held.updated_at));
    Some(out)
}

pub fn thread_rest(state: &ThreadState) -> Value {
    let status = match state.status() {
        ThreadStatus::Empty => "empty",
        ThreadStatus::Cached => "cached",
        ThreadStatus::Synchronizing => "synchronizing",
        ThreadStatus::Live => "live",
        ThreadStatus::Deleted => "deleted",
    };
    json!({ "status": status, "sequence": state.sequence(), "error": state.error().is_some(), "history": history(state.history()) })
}

fn history(held: &History) -> Value {
    let seam = |seam: &Seam| json!({ "seamItemId": seam.item_id, "ordinal": seam.ordinal });
    let gap = |gap: &Gap| {
        let mut out = seam(&gap.seam);
        out["afterOrdinal"] = gap.after_ordinal.into();
        out["cursor"] = gap.cursor.as_str().into();
        if let Some(run) = &gap.run_id {
            out["runId"] = run.as_str().into();
        }
        out
    };
    let mut out = json!({
        "historyCursor": held.cursor, "hasMoreHistory": held.has_more, "loading": held.loading, "error": held.error,
        "expanded": held.expanded, "latestLocalTurnOrdinal": held.latest_ordinal,
    });
    if let Some(top) = &held.top_seam {
        out["topSeam"] = seam(top);
    }
    if !held.gaps.is_empty() {
        out["gaps"] = held.gaps.iter().map(gap).collect();
    }
    out
}

pub fn shell_records(state: &ShellState) -> Option<Map<String, Value>> {
    match plain(state.shell()?) {
        Value::Object(records) => Some(records),
        _ => None,
    }
}

pub fn shell_rest(state: &ShellState) -> Value {
    let status = match state.status() {
        ShellStatus::Empty => "empty",
        ShellStatus::Cached => "cached",
        ShellStatus::Synchronizing => "synchronizing",
        ShellStatus::Live => "live",
    };
    json!({ "status": status, "error": state.error().is_some(), "removed": state.removed() })
}
