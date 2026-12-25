//! Turns the server's records into the rows the views draw.
use crate::{
    model::{Details, Project, Queued, Section, Setup, Status, Sync, Thread},
    notify::visits::Shown,
    requests::wire,
};
use gpui_kit::SharedString;
pub use rs3_core::state::worklog::millis;
use rs3_core::state::{Projection, ThreadState, ThreadStatus};
use rs3_wire::generated::{
    LatestVisibleMessageRole as Role, OrchestrationProjectShell as ProjectShell, OrchestrationV2PendingRuntimeRequestSummaryKind as RequestKind,
    OrchestrationV2ProviderFailureClass as FailureClass, OrchestrationV2RunStatus as RunStatus, OrchestrationV2ThreadShell as ThreadShell,
    OrchestratorMcpThreadStatus as ThreadRunStatus,
    RelationshipToParent, SettledOverride,
};
use std::collections::HashMap;

fn time(text: &Option<Option<String>>) -> Option<i64> {
    text.as_ref()?.as_deref().map(millis)
}

pub fn project_titles(projects: &[ProjectShell]) -> HashMap<String, SharedString> {
    projects.iter().map(|project| (project.id.clone(), project.title.clone().into())).collect()
}

pub fn projects(environment: &str, projects: &[ProjectShell]) -> Vec<Project> {
    let is_open = |project: &&ProjectShell| time(&project.archived_at).is_none();
    projects.iter().filter(is_open).map(|project| Project { id: format!("{environment}/{}", project.id).into(), title: project.title.clone().into() }).collect()
}

/// A list row, or none for a thread the list leaves out: subagents, side chats and workflow steps show under their parent.
pub fn thread(environment: &str, label: &SharedString, titles: &HashMap<String, SharedString>, shell: &ThreadShell, now: i64) -> Option<Thread> {
    let lineage = &shell.lineage;
    let is_nested = lineage.relationship_to_parent == Some(RelationshipToParent::Subagent) || lineage.side_chat == Some(true) || lineage.workflow_step == Some(true);
    if is_nested || shell.deleted_at.is_some() {
        return None;
    }
    let at = [shell.latest_user_message_at.as_deref().map(millis), time(&shell.latest_run_requested_at), time(&shell.latest_run_started_at), time(&shell.latest_run_completed_at)];
    let updated_at = at.into_iter().flatten().max().unwrap_or_else(|| millis(&shell.updated_at));
    let snoozed = time(&shell.snoozed_until).is_some_and(|until| until > now) && shell.pending_runtime_request.is_none();
    let section = match () {
        _ if snoozed => Section::Snoozed,
        _ if shell.settled_override == Some(SettledOverride::Settled) => Section::Settled,
        _ => Section::Active,
    };
    let newest_first = |at: i64| format!("{:020}", i64::MAX - at);
    let order = match section {
        Section::Snoozed => format!("{:020}", time(&shell.snoozed_until).unwrap_or(0)),
        Section::Settled => newest_first(shell.settled_at.as_deref().map_or(updated_at, millis)),
        Section::Active if time(&shell.pinned_at).is_some() => format!("0{}", shell.pin_order_key.clone().flatten().unwrap_or("~".into())),
        Section::Active => {
            let anchor = millis(&shell.created_at).max(time(&shell.unsettled_at).unwrap_or(0));
            format!("1{}", shell.active_order_key.clone().flatten().unwrap_or_else(|| implied_order(anchor)))
        }
    };
    Some(Thread {
        id: format!("{environment}/{}", shell.id).into(),
        title: shell.title.clone().into(),
        project: titles.get(&shell.project_id).cloned().unwrap_or_default(),
        environment: label.clone(),
        model: model_name(&shell.model_selection.model),
        updated_at,
        running: shell.active_run_id.is_some() || is_running(&shell.status),
        unread: is_unread(shell),
        has_finished: time(&shell.latest_run_completed_at).is_some(),
        status: status(shell),
        section,
        order: order.into(),
    })
}

pub fn model_name(model: &str) -> SharedString {
    model.rsplit('/').next().unwrap_or("").to_owned().into()
}

/// `activeOrderKeyAt` in `threadSort.ts`: keys the server stores for moved threads sort against it.
fn implied_order(at: i64) -> String {
    let mut left = 26i64.pow(10) - 1 - at.clamp(0, 26i64.pow(10) - 1);
    let mut letters = [b'a'; 10];
    for letter in letters.iter_mut().rev() {
        *letter = b'a' + (left % 26) as u8;
        left /= 26;
    }
    format!("0{}n", String::from_utf8_lossy(&letters))
}

pub(super) fn is_running(status: &ThreadRunStatus) -> bool {
    matches!(status, ThreadRunStatus::Preparing | ThreadRunStatus::Starting | ThreadRunStatus::Running | ThreadRunStatus::Waiting)
}

/// What decides whether a visit is due.
pub fn shown(shell: &ThreadShell, now: i64) -> Shown {
    let woke_at = time(&shell.snoozed_until).filter(|until| *until <= now);
    Shown { updated_at: millis(&shell.updated_at), visited_at: time(&shell.last_visited_at), finished_at: time(&shell.latest_run_completed_at), woke_at }
}

/// `hasUnseenCompletion` in `threadStatus.ts`.
fn is_unread(shell: &ThreadShell) -> bool {
    let is_news = time(&shell.latest_run_completed_at).zip(time(&shell.last_visited_at)).is_some_and(|(completed, seen)| completed > seen);
    is_news && shell.latest_run_quiet != Some(true) && !matches!(shell.status, ThreadRunStatus::Interrupted | ThreadRunStatus::Cancelled)
}

fn status(shell: &ThreadShell) -> Option<Status> {
    if let Some(request) = &shell.pending_runtime_request {
        return Some(if request.kind == RequestKind::UserInput { Status::Input } else { Status::Approval });
    }
    let seen = time(&shell.last_visited_at);
    let completed = time(&shell.latest_run_completed_at);
    let is_news = completed.zip(seen).is_some_and(|(completed, seen)| completed > seen);
    match shell.status {
        ThreadRunStatus::Running if shell.blocked_on_thread_wait == Some(true) => Some(Status::Waiting),
        ThreadRunStatus::Preparing => Some(Status::SettingUp),
        ThreadRunStatus::Queued | ThreadRunStatus::Starting | ThreadRunStatus::Running | ThreadRunStatus::Waiting => Some(Status::Working),
        ThreadRunStatus::Failed if shell.last_error_class == Some(Some(FailureClass::UsageLimit)) => Some(Status::Limited),
        ThreadRunStatus::Failed if is_news => Some(Status::Failed),
        ThreadRunStatus::Completed if is_news && shell.latest_run_quiet != Some(true) => Some(Status::Done),
        _ => None,
    }
}

/// Whether a reply can start another thread, by what its provider can do.
pub fn can_fork(projection: &Projection) -> bool {
    let session = projection.provider_sessions.iter().rfind(|session| session.provider_instance_id == projection.thread.provider_instance_id);
    session.is_none_or(|session| {
        let can = &session.capabilities;
        let natively = can.threads.can_fork_thread && can.threads.can_fork_from_turn && can.identity.native_thread_ids.as_str() == "strong";
        natively || can.context.supports_full_thread_handoff
    })
}

pub fn details(state: &ThreadState) -> Details {
    let sync = match state.status() {
        ThreadStatus::Empty => Sync::Loading,
        ThreadStatus::Cached => Sync::Cached,
        ThreadStatus::Synchronizing if state.projection().is_none() => Sync::Loading,
        ThreadStatus::Synchronizing => Sync::CatchingUp,
        ThreadStatus::Live => Sync::Live,
        ThreadStatus::Deleted => Sync::Deleted,
    };
    let shared = |text: &str| SharedString::from(text.to_owned());
    let history = state.history();
    let mut details = Details {
        sync,
        error: state.error().map(shared),
        has_earlier: history.has_more,
        loading_earlier: history.loading,
        history_error: history.error.as_deref().map(shared),
        ..Default::default()
    };
    let Some(projection) = state.projection() else { return details };
    let is_active = |status: &RunStatus| matches!(status, RunStatus::Preparing | RunStatus::Starting | RunStatus::Running | RunStatus::Waiting);
    details.checkpoints = projection.checkpoints.iter().filter(|checkpoint| checkpoint.status.as_str() != "stale").count();
    details.active_run = projection.runs.iter().rfind(|run| is_active(&run.status)).map(|run| shared(&run.id));
    let mut queued: Vec<_> = projection.runs.iter().filter(|run| run.status == RunStatus::Queued).collect();
    queued.sort_by_key(|run| (run.queue_position.flatten().unwrap_or(i64::MAX), run.ordinal));
    let text = |id: &str| projection.messages.iter().rfind(|message| message.id == id).map_or("", |message| &message.text);
    details.queue = queued.into_iter().map(|run| Queued { run: shared(&run.id), text: shared(text(&run.user_message_id)) }).collect();
    details.recent_messages = projection.messages.iter().rev().filter(|message| message.role == Role::User).take(20).map(|message| message.id.clone()).collect();
    let thread = &projection.thread;
    details.requests = wire::pending(&thread.id, &projection.runtime_requests, projection.turn_items.iter().map(|item| &**item));
    let provider = projection.provider_threads.iter().find(|provider| Some(&provider.id) == thread.active_provider_thread_id.as_ref());
    let reported = provider.filter(|provider| Some(&provider.provider_instance_id) == thread.model_selection.instance_id.as_ref().and_then(Option::as_ref));
    let reported = reported.and_then(|provider| provider.native_metadata.as_ref()?.as_ref()?.model_selection.as_ref());
    details.setup = Some(Setup { selection: (&thread.model_selection).into(), reported: reported.map(Into::into), mode: thread.runtime_mode.clone(), started: !projection.runs.is_empty() });
    details
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_keys_match_the_web_app() {
        assert_eq!(millis("2026-12-24T11:10:11.548Z"), 1_798_110_611_548);
        assert_eq!(millis("2024-02-29T00:00:00.000Z"), 1_709_164_800_000);
        assert!(implied_order(2_000) < implied_order(1_000), "newest first");
    }
}
