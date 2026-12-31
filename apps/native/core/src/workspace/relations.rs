//! `threadRelationships.ts`: how threads descend from and hand over to each other.
use rs3_wire::generated::{
    OrchestrationV2Run as Run, OrchestrationV2RunStatus as RunStatus,
    OrchestrationV2AppThread as AppThread, OrchestrationV2ContextTransfer as Transfer, OrchestrationV2ContextTransferStatus as TransferStatus, OrchestrationV2ContextTransferType as TransferType,
    OrchestrationV2Subagent as Subagent, OrchestrationV2ThreadShell as Shell, OrchestrationV2TurnItemForkSource as ForkSource, OrchestrationV2TurnItemStatus as ItemStatus, OrchestrationV2RemoteTaskChild as RemoteChild, RelationshipToParent,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Fork,
    Subagent,
    Transfer,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub kind: Kind,
    pub status: Option<String>,
}

/// The records of an open thread that name other threads.
#[derive(Clone, Copy)]
pub struct Open<'a> {
    pub thread: &'a AppThread,
    pub subagents: &'a [Subagent],
    pub transfers: &'a [Transfer],
}

pub fn status(shell: &Shell) -> String {
    shell.activity_run_status.as_ref().and_then(Option::as_ref).map_or_else(|| shell.status.as_str().to_owned(), |status| status.as_str().to_owned())
}

/// Where a thread came from: the thread it forked, or the one that started it.
pub fn parent(forked_from: Option<&ForkSource>, lineage: Option<&String>) -> Option<String> {
    match forked_from {
        Some(ForkSource::Run(source)) => Some(source.thread_id.clone()),
        _ => lineage.cloned(),
    }
}

/// `resolveMergeBackTargetThreadId`: the thread a fork can give its work back to.
pub fn merge_target(thread: &AppThread) -> Option<String> {
    (thread.lineage.relationship_to_parent == Some(RelationshipToParent::Fork)).then(|| parent(thread.forked_from.as_ref(), thread.lineage.parent_thread_id.as_ref()))?
}

pub fn is_active(status: &str) -> bool {
    matches!(status, "pending" | "running" | "waiting")
}

/// `selectLatestSubagentsByChildThread`: the record that speaks for each child, in first-seen order.
pub fn latest_by_child(subagents: &[Subagent]) -> Vec<&Subagent> {
    let running = |subagent: &Subagent| subagent.status != ItemStatus::Pending && is_active(subagent.status.as_str());
    let at = |subagent: &Subagent| subagent.started_at.clone().unwrap_or_else(|| subagent.updated_at.clone());
    let mut latest: Vec<&Subagent> = vec![];
    for subagent in subagents.iter().filter(|subagent| subagent.child_thread_id.is_some()) {
        match latest.iter_mut().find(|held| held.child_thread_id == subagent.child_thread_id) {
            None => latest.push(subagent),
            Some(held) => match (running(held), running(subagent)) {
                (true, false) => {}
                (false, true) => *held = subagent,
                _ if at(subagent) >= at(held) => *held = subagent,
                _ => {}
            },
        }
    }
    latest
}

/// `oneTaskPerRemoteThread`: follow-ups sent to one thread on another node are tasks of their own,
/// but one agent.
pub fn one_per_remote_thread(subagents: &[Subagent]) -> Vec<&Subagent> {
    let rank = |subagent: &Subagent| if subagent.status == ItemStatus::Pending { 1 } else { 2 * u8::from(is_active(subagent.status.as_str())) };
    let speaks = |subagent: &Subagent| (rank(subagent), subagent.started_at.clone().unwrap_or_else(|| subagent.updated_at.clone()), subagent.id.clone());
    let mut best: HashMap<(&str, &str), &Subagent> = HashMap::new();
    for subagent in subagents {
        let Some(child) = &subagent.remote_child else { continue };
        let held = best.entry((&child.environment_id, &child.thread_id)).or_insert(subagent);
        if speaks(subagent) >= speaks(held) {
            *held = subagent;
        }
    }
    let is_kept = |subagent: &&Subagent| subagent.remote_child.as_ref().is_none_or(|child| std::ptr::eq(best[&(child.environment_id.as_str(), child.thread_id.as_str())], *subagent));
    subagents.iter().filter(is_kept).collect()
}

/// `remoteSubagentStanding`: what to say of an open task on another node besides that it runs.
#[derive(Clone, Copy, Debug, PartialEq, Hash)]
pub enum Standing {
    Away,
    Approval,
}

pub fn standing(status: &str, child: &RemoteChild) -> Option<Standing> {
    match () {
        _ if !is_active(status) => None,
        _ if child.unreachable_since.is_some() => Some(Standing::Away),
        _ => (child.awaiting_approval == Some(true)).then_some(Standing::Approval),
    }
}

/// `useRemoteSubagentLabels`: what a row says of an agent that works on `node`.
pub struct Labels {
    pub place: String,
    pub attention: Option<String>,
    pub hint: String,
}

pub fn labels(node: &str, standing: Option<Standing>, can_open: bool) -> Labels {
    Labels {
        place: format!("on {node}"),
        attention: standing.map(|standing| if standing == Standing::Away { format!("{node} does not answer") } else { "Waiting for you".into() }),
        hint: match standing {
            Some(Standing::Away) => format!("The agent may still be working there. Its result arrives when {node} answers again."),
            _ if can_open => format!("Open on {node}"),
            Some(Standing::Approval) => format!("Connect this app to {node} to approve it there."),
            None => format!("Connect this app to {node} to open the thread."),
        },
    }
}

/// `deriveThreadRelationshipGraph`. A thread listed twice counts as first listed.
pub fn edges(shells: &[Shell], open: Option<Open>) -> Vec<Edge> {
    let mut by_id: HashMap<&str, &Shell> = HashMap::new();
    let mut edges: Vec<Edge> = vec![];
    let mut add = |edge: Edge| {
        let edge = Edge { status: edge.status.map(|status| if edge.kind == Kind::Subagent && status == "rolled_back" { "interrupted".into() } else { status }), ..edge };
        match edges.iter_mut().find(|held| (&held.from, &held.to, held.kind) == (&edge.from, &edge.to, edge.kind)) {
            Some(held) => *held = edge,
            None => edges.push(edge),
        }
    };
    let kind = |relationship: &Option<RelationshipToParent>| if *relationship == Some(RelationshipToParent::Subagent) { Kind::Subagent } else { Kind::Fork };
    for shell in shells {
        if by_id.contains_key(shell.id.as_str()) {
            continue;
        }
        by_id.insert(&shell.id, shell);
        if let Some(from) = parent(shell.forked_from.as_ref(), shell.lineage.parent_thread_id.as_ref()) {
            add(Edge { from, to: shell.id.clone(), kind: kind(&shell.lineage.relationship_to_parent), status: Some(status(shell)) });
        }
    }
    let Some(open) = open else { return edges };
    if !by_id.contains_key(open.thread.id.as_str())
        && let Some(from) = parent(open.thread.forked_from.as_ref(), open.thread.lineage.parent_thread_id.as_ref())
    {
        add(Edge { from, to: open.thread.id.clone(), kind: kind(&open.thread.lineage.relationship_to_parent), status: None });
    }
    for subagent in latest_by_child(open.subagents) {
        let Some(child) = subagent.child_thread_id.clone() else { continue };
        let shell = by_id.get(child.as_str());
        let own = || if subagent.status == ItemStatus::Idle && subagent.parked == Some(true) { "waiting".to_owned() } else { subagent.status.as_str().to_owned() };
        let status = match shell {
            Some(shell) if shell.activity_run_status.as_ref().is_some_and(Option::is_some) => status(shell),
            Some(shell) if shell.latest_run_id.is_some() && !is_active(subagent.status.as_str()) => shell.status.as_str().to_owned(),
            _ => own(),
        };
        add(Edge { from: open.thread.id.clone(), to: child, kind: Kind::Subagent, status: Some(status) });
    }
    for transfer in open.transfers.iter().filter(|transfer| transfer.source_thread_id != transfer.target_thread_id) {
        // The fork has not started its first turn, so nothing waits for it.
        let is_new_fork = transfer.type_ == TransferType::Fork && transfer.status == TransferStatus::Pending;
        let status = if is_new_fork { "idle" } else { transfer.status.as_str() };
        add(Edge { from: transfer.source_thread_id.clone(), to: transfer.target_thread_id.clone(), kind: Kind::Transfer, status: Some(status.into()) });
    }
    edges
}

/// A thread next to the open one.
#[derive(Clone, Debug, PartialEq)]
pub struct Relation {
    pub thread: String,
    pub edge: Edge,
    pub is_parent: bool,
    pub status: Option<String>,
}

/// `immediateThreadRelationships`, `threadRelationshipRowStatus` and `orderWebThreadLineageRows`:
/// the parent first, then the thread to merge back to, then the newest.
pub fn around(thread: &str, shells: &[Shell], edges: &[Edge], merge_target: Option<&str>) -> Vec<Relation> {
    let shell = |id: &str| shells.iter().find(|shell| shell.id == id);
    let mut seen = HashSet::new();
    let mut found: Vec<Relation> = edges
        .iter()
        .filter_map(|edge| {
            let other = if edge.from == thread { &edge.to } else if edge.to == thread { &edge.from } else { return None };
            if !seen.insert(other.clone()) {
                return None;
            }
            let own = edge.kind == Kind::Transfer || *other == edge.to;
            let status = if own { edge.status.clone() } else { shell(other).map(status) };
            Some(Relation { thread: other.clone(), is_parent: edge.kind != Kind::Transfer && edge.to == thread, status, edge: edge.clone() })
        })
        .collect();
    let rank = |relation: &Relation| if relation.is_parent { 0 } else if Some(relation.thread.as_str()) == merge_target { 1 } else { 2 };
    let created = |relation: &Relation| shell(&relation.thread).map(|shell| shell.created_at.clone());
    found.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| created(b).cmp(&created(a))).then_with(|| a.thread.cmp(&b.thread)));
    found
}

pub fn status_label(status: Option<&str>) -> &'static str {
    match status.unwrap_or("") {
        "preparing" | "starting" => "Starting",
        "running" | "in_progress" => "Running",
        "pending" | "queued" => "Queued",
        "waiting" | "blocked" => "Waiting",
        "completed" => "Done",
        "failed" | "error" => "Failed",
        "cancelled" | "interrupted" => "Stopped",
        "rolled_back" => "Reverted",
        "resolved_native" => "Resolved (native)",
        "resolved_portable" => "Resolved (portable)",
        "consumed" => "Consumed",
        "superseded" => "Superseded",
        "idle" => "Idle",
        _ => "Unknown",
    }
}

/// `formatSubagentDisplayTitle`: an agent named by its path is called after the last part.
pub fn agent_title(title: &str) -> String {
    const PREFIX: &str = "subagent:";
    let title = title.get(..PREFIX.len()).filter(|start| start.eq_ignore_ascii_case(PREFIX)).map_or(title, |_| title[PREFIX.len()..].trim_start());
    let Some(path) = title.strip_prefix("/root/") else { return title.to_owned() };
    let parts: Vec<&str> = path.strip_suffix('/').unwrap_or(path).split('/').collect();
    if parts.contains(&"") {
        return title.to_owned();
    }
    let name = parts[parts.len() - 1].replace('_', " ");
    let words: Vec<String> = name.split_whitespace().map(|word| word.chars().take(1).flat_map(char::to_uppercase).chain(word.chars().skip(1)).collect()).collect();
    if words.is_empty() { title.to_owned() } else { words.join(" ") }
}

/// `orchestrationV2WorktreePending`: work started now would run in the project's own folder.
pub fn lacks_worktree(worktree: Option<&String>, runs: &[Run]) -> bool {
    let ran = runs.iter().filter(|run| run.status != RunStatus::Queued && !(run.status == RunStatus::Cancelled && run.started_at.is_none()));
    // Held queues can run out of order; one that has not ended counts as the latest.
    let latest = ran.max_by_key(|run| (run.completed_at.is_none(), run.completed_at.clone(), run.ordinal));
    worktree.is_none() && latest.is_some_and(|run| {
        matches!(run.status.as_str(), "preparing" | "failed" | "interrupted") && run.started_at.is_none() && serde_json::json!(run.workspace_preparation)["type"] == "worktree"
    })
}
