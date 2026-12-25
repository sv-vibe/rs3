//! What each turn changed and what a thread can be rewound to: `threadCheckpoints.ts`,
//! `threadRepositories.ts` and the rewind rules of `ChatView.logic.ts` and `session-logic.ts`.
use crate::state::{Projection, Row, ThreadState};
use rs3_wire::generated::{
    OrchestrationV2Checkpoint as Checkpoint, OrchestrationV2CheckpointStatus as Status, OrchestrationV2ContextHandoffStatus as HandoffStatus,
    OrchestrationV2RunStatus as RunStatus, OrchestrationV2TurnItem as TurnItem, OrchestrationV2UserMessageInputIntent as Intent, Visibility as Origin,
};
use std::collections::{HashMap, HashSet};

/// A finished turn whose changes can be shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    pub run: String,
    pub number: i64,
    pub finished_at: String,
    /// It changed tracked repositories besides the thread's folder.
    pub has_repositories: bool,
}

/// What a rewind can also put back on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restore {
    Files,
    /// Only the repositories of a task folder whose project folder has no snapshot.
    Repositories,
}

fn repository_scopes(projection: &Projection) -> HashSet<&str> {
    projection.checkpoint_scopes.iter().filter(|scope| scope.repository_path.is_some()).map(|scope| scope.id.as_str()).collect()
}

/// Newest first.
pub fn turns(projection: &Projection) -> Vec<Turn> {
    let repositories = repository_scopes(projection);
    let of_repository = |checkpoint: &&Checkpoint| repositories.contains(checkpoint.scope_id.as_str());
    let changed: HashSet<&str> = projection.checkpoints.iter().filter(of_repository).filter(|checkpoint| checkpoint.status == Status::Ready && !checkpoint.files.is_empty()).filter_map(|checkpoint| checkpoint.run_id.as_deref()).collect();
    let mut turns: Vec<Turn> = projection
        .checkpoints
        .iter()
        // A rewind keeps the checkpoints of the turns it discarded, marked stale.
        .filter(|checkpoint| checkpoint.status != Status::Stale)
        .filter_map(|checkpoint| {
            let run = checkpoint.run_id.clone()?;
            let has_repositories = changed.contains(run.as_str());
            Some(Turn { number: checkpoint.app_run_ordinal?, finished_at: checkpoint.captured_at.clone(), has_repositories, run })
        })
        .collect();
    turns.sort_by(|a, b| b.number.cmp(&a.number).then_with(|| b.finished_at.cmp(&a.finished_at)));
    turns
}

/// The checkpoint that holds the thread as it was after turn `number`; 0 is its start.
pub fn revert_checkpoint(projection: &Projection, number: i64) -> Option<&Checkpoint> {
    let repositories = repository_scopes(projection);
    projection.checkpoints.iter().rfind(|checkpoint| {
        let names_turn = match checkpoint.app_run_ordinal {
            Some(ordinal) => ordinal == number,
            None => checkpoint.ordinal_within_scope == number && (number == 0 || checkpoint.conversation_only == Some(true)),
        };
        names_turn && checkpoint.status != Status::Stale && !repositories.contains(checkpoint.scope_id.as_str())
    })
}

/// The server refuses a file rewind this does not offer. `project_is_worktree` is a task folder's.
pub fn can_restore(projection: &Projection, checkpoint: Option<&Checkpoint>, project_is_worktree: Option<bool>) -> Option<Restore> {
    let checkpoint = checkpoint.filter(|checkpoint| checkpoint.conversation_only != Some(true))?;
    if checkpoint.status == Status::Ready {
        return Some(Restore::Files);
    }
    if checkpoint.status != Status::Missing || project_is_worktree != Some(false) {
        return None;
    }
    let target = checkpoint.app_run_ordinal.unwrap_or(0);
    let has_snapshot = |scope: &str| {
        let own = || projection.checkpoints.iter().filter(|checkpoint| checkpoint.scope_id == scope);
        let Some(first) = own().filter(|checkpoint| checkpoint.status == Status::Ready && checkpoint.ordinal_within_scope >= target).min_by_key(|checkpoint| checkpoint.ordinal_within_scope) else { return false };
        // A later run's own checkpoint holds that run's changes, not the state before them, and a
        // failed one in between may have changed the repository unrecorded.
        let unrecorded = own().any(|checkpoint| checkpoint.run_id.is_some() && matches!(checkpoint.status, Status::Error | Status::Missing) && (target + 1..first.ordinal_within_scope).contains(&checkpoint.ordinal_within_scope));
        (first.ordinal_within_scope == target || first.run_id.is_none()) && !unrecorded
    };
    repository_scopes(projection).into_iter().any(has_snapshot).then_some(Restore::Repositories)
}

/// The turns the provider can go back to, by run; None is the thread's start.
fn available(projection: &Projection) -> HashMap<Option<&str>, i64> {
    let mut available = HashMap::new();
    let provider = projection.provider_threads.iter().find(|thread| Some(&thread.id) == projection.thread.active_provider_thread_id.as_ref());
    let Some(provider) = provider.filter(|thread| thread.provider_session_id.is_some() && Some(&thread.provider_instance_id) == projection.thread.model_selection.instance_id.as_ref().and_then(|id| id.as_ref())) else { return available };
    available.insert(None, 0);
    let captured: HashSet<&str> = projection.checkpoints.iter().filter(|checkpoint| checkpoint.app_run_ordinal.is_some() && checkpoint.status != Status::Stale).filter_map(|checkpoint| checkpoint.run_id.as_deref()).collect();
    for run in &projection.runs {
        let hands_over = provider.first_run_ordinal == Some(run.ordinal + 1)
            && run.status == RunStatus::Failed
            && run.checkpoint_id.is_none()
            && run.provider_thread_id.as_ref().is_some_and(|from| {
                *from != provider.id
                    && projection.context_handoffs.iter().any(|handoff| {
                        let delivery = serde_json::to_value(&handoff.delivery).unwrap_or_default();
                        handoff.to_provider_thread_id == provider.id
                            && handoff.from_provider_thread_ids.contains(from)
                            && serde_json::to_value(&handoff.covered_run_ordinals).is_ok_and(|covered| covered["to"] == run.ordinal)
                            && serde_json::to_value(&handoff.strategy).is_ok_and(|strategy| strategy == "full_thread_summary")
                            && handoff.status == HandoffStatus::Ready
                            && delivery["status"] == "inline"
                    })
            });
        if hands_over && revert_checkpoint(projection, run.ordinal).is_some_and(|checkpoint| checkpoint.conversation_only == Some(true)) {
            available.insert(Some(&run.id), run.ordinal);
        }
        let Some(attempt) = run.active_attempt_id.as_ref().filter(|_| captured.contains(run.id.as_str())) else { continue };
        let latest = projection.provider_turns.iter().filter(|turn| turn.run_attempt_id.as_ref() == Some(attempt)).max_by_key(|turn| turn.ordinal);
        let named = || {
            let turn = projection.attempts.iter().find(|held| held.id == *attempt)?.provider_turn_id.as_ref()?;
            projection.provider_turns.iter().find(|held| held.id == *turn)
        };
        // A file checkpoint alone cannot restore the provider's conversation.
        if latest.or_else(named).is_some_and(|turn| turn.provider_thread_id == provider.id) {
            available.insert(Some(&run.id), run.ordinal);
        }
    }
    available
}

/// By message id, the turn a user message can be edited from: the thread goes back to right after it.
pub fn reverts(state: &ThreadState) -> HashMap<String, i64> {
    let Some(projection) = state.projection() else { return HashMap::new() };
    let history = state.history();
    let available = available(projection);
    let is_fork = |row: &Row| row.visibility == Origin::Synthetic && matches!(&*row.item, TurnItem::Fork(_));
    let starts_here = revert_checkpoint(projection, 0).is_some() && (!history.has_more || projection.rows.iter().any(is_fork));
    let settled = |run: &str| {
        projection.runs.iter().find(|held| held.id == run).is_none_or(|run| !matches!(run.status, RunStatus::Queued | RunStatus::Preparing | RunStatus::Starting | RunStatus::Running | RunStatus::Waiting))
    };
    let gaps: HashSet<&str> = history.gaps.iter().map(|gap| gap.seam.item_id.as_str()).collect();
    let (mut found, mut targets): (HashMap<String, i64>, HashMap<&str, Option<i64>>) = Default::default();
    let (mut previous, mut passed_gap): (Option<&str>, bool) = (None, false);
    // Run numbers keep growing after a rewind; only the runs still shown come before one another.
    for row in projection.rows.iter().filter(|row| row.visibility != Origin::Inherited) {
        if gaps.contains(row.source_item_id.as_str()) {
            (previous, passed_gap) = (None, true);
            targets.clear();
        }
        let run = match &*row.item {
            TurnItem::UserMessage(item) => item.run_id.as_deref(),
            TurnItem::AssistantMessage(item) => item.run_id.as_deref(),
            TurnItem::Notification(item) => item.run_id.as_deref(),
            _ => None,
        };
        let Some(run) = run else { continue };
        if !targets.contains_key(run) {
            let target = match previous {
                None => available.get(&None).copied().filter(|_| !passed_gap && starts_here),
                Some(previous) => available.get(&Some(previous)).copied(),
            };
            targets.insert(run, target);
            previous = Some(run);
        }
        if let TurnItem::UserMessage(item) = &*row.item
            && matches!(item.input_intent, Intent::TurnStart | Intent::QueuedTurn)
            && settled(run)
            && let Some(Some(target)) = targets.get(run)
        {
            found.insert(item.message_id.clone(), *target);
        }
    }
    found
}
