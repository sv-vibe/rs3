//! What a thread's record says about needing the user, by the rules of the web's `threadStatus.ts`,
//! `threadSettled.ts` and `threadShell.ts`.
use crate::live::rows::millis;
use gpui_kit::SharedString;
use rs3_wire::generated::{
    ActivityRunStatus, OrchestrationV2CreationSource as Source, OrchestrationV2PendingBackgroundTask as Task, OrchestrationV2PendingRuntimeRequestSummaryKind as RequestKind,
    OrchestrationV2ProviderFailureClass as FailureClass, OrchestrationV2ThreadShell as ThreadShell, OrchestratorMcpThreadStatus as RunStatus, RelationshipToParent,
};
use std::{collections::{HashMap, HashSet}, sync::Arc};

/// What a thread asks its user, or a child asks through its parent. The strongest one is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ask {
    Input,
    /// Only the user can answer it, not the agent that started the child.
    UserInput,
    Approval,
}

/// Where a thread stands when nothing is asked.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Base {
    #[default]
    Ready,
    Busy,
    Failed,
    Limited,
}

/// A thread as notifications see it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    pub id: String,
    pub title: SharedString,
    parent: Option<String>,
    is_subagent: bool,
    is_side_chat: bool,
    /// Not listed by itself, whoever its parent is.
    is_nested: bool,
    /// The environment and thread that gave it this task.
    delegated_from: Option<(String, String)>,
    asks: Option<Ask>,
    /// Asked by its card alone, leaving out work that waits for the user.
    has_question: bool,
    has_request: bool,
    request_id: Option<String>,
    asked_at: Option<i64>,
    question_at: Option<i64>,
    /// What its parent should show for it.
    asks_parent: Option<Ask>,
    is_live: bool,
    is_queued: bool,
    requested_at: Option<i64>,
    stopped_at: Option<i64>,
    base: Base,
    run_id: Option<String>,
    has_completed: bool,
    /// A monitor still runs, so this end of a turn is not the end of the work.
    is_held: bool,
    completed_at: Option<i64>,
    pub is_wake: bool,
    pub is_archived: bool,
    pub is_quiet: bool,
    pub is_hidden: bool,
    snoozed_until: Option<i64>,
    snoozed_at: Option<i64>,
    failed_at: Option<i64>,
    pub visited_at: Option<i64>,
}

struct Work<'a> {
    kind: &'static str,
    id: &'a str,
    awaited: bool,
    needs_user: bool,
    needs_user_at: Option<&'a str>,
}

fn work(shell: &ThreadShell) -> impl Iterator<Item = Work<'_>> {
    macro_rules! read {
        ($task:expr, $kind:literal) => {
            Some(Work { kind: $kind, id: &$task.task_id, awaited: $task.awaited == Some(true), needs_user: $task.needs_user_action == Some(true), needs_user_at: $task.needs_user_action_at.as_deref() })
        };
    }
    shell.pending_background_tasks.iter().flatten().filter_map(|task| match task {
        Task::Subagent(task) => read!(task, "subagent"),
        Task::Command(task) => read!(task, "command"),
        Task::Monitor(task) => read!(task, "monitor"),
        Task::BackgroundTask(task) => read!(task, "background_task"),
        Task::Unknown(_) => None,
    })
}

impl Seen {
    pub fn new(shell: &ThreadShell, hidden_tags: &[String]) -> Self {
        let time = |at: &Option<Option<String>>| at.as_ref().and_then(|at| at.as_deref()).map(millis);
        let request = shell.pending_runtime_request.as_ref();
        let has_question = request.is_some_and(|request| request.kind == RequestKind::UserInput);
        let waits_on_user = work(shell).any(|work| work.needs_user);
        let card = request.filter(|request| request.kind != RequestKind::AuthRefresh).map(|_| if has_question { Ask::Input } else { Ask::Approval });
        let asks = card.or(waits_on_user.then_some(Ask::Input));
        let is_live = match &shell.activity_run_status {
            Some(activity) => activity.is_some(),
            None => matches!(shell.status, RunStatus::Preparing | RunStatus::Starting | RunStatus::Running | RunStatus::Waiting),
        };
        let user_only = request.is_some_and(|request| request.user_only == Some(true));
        let (lineage, has_ended) = (&shell.lineage, matches!(shell.status, RunStatus::Completed | RunStatus::Failed | RunStatus::Interrupted | RunStatus::Cancelled));
        let is_subagent = lineage.relationship_to_parent == Some(RelationshipToParent::Subagent);
        let is_side_chat = lineage.side_chat == Some(true);
        let outlives_run = user_only || request.is_some() && !has_question && shell.running_subagent_count.unwrap_or(0) > 0;
        let asks_parent = if is_side_chat {
            asks
        } else if (is_subagent || shell.delegated_from.is_some()) && !(is_subagent && shell.creation_source == Source::Provider) {
            let ask = card.filter(|_| is_live || outlives_run).or(waits_on_user.then_some(Ask::Input));
            ask.map(|ask| if ask == Ask::Input && (user_only || waits_on_user) { Ask::UserInput } else { ask })
        } else {
            None
        };
        let updated_at = millis(&shell.updated_at);
        let completed_at = match &shell.latest_run_completed_at {
            None if shell.status == RunStatus::Idle || has_ended => Some(updated_at),
            _ => time(&shell.latest_run_completed_at),
        };
        let run_failed = shell.latest_run_id.is_some() && shell.status == RunStatus::Failed;
        let parked = shell.status != RunStatus::Failed && work(shell).any(|work| work.awaited || matches!(work.kind, "subagent" | "background_task"));
        let activity = shell.activity_run_status.clone().flatten();
        let base = match (&activity, &shell.status) {
            _ if parked => Base::Busy,
            (None, _) if shell.latest_run_id.is_none() => Base::Ready,
            (Some(ActivityRunStatus::Preparing | ActivityRunStatus::Starting | ActivityRunStatus::Running | ActivityRunStatus::Waiting), _) => Base::Busy,
            (_, RunStatus::Failed) if shell.last_error_class == Some(Some(FailureClass::UsageLimit)) => Base::Limited,
            (_, RunStatus::Failed) => Base::Failed,
            (_, RunStatus::Completed | RunStatus::Interrupted | RunStatus::Cancelled) => Base::Ready,
            _ => Base::Busy,
        };
        let is_wake = shell.latest_run_background_wake == Some(true);
        Self {
            id: shell.id.clone(),
            title: shell.title.clone().into(),
            parent: lineage.parent_thread_id.clone(),
            is_subagent,
            is_side_chat,
            is_nested: is_subagent || is_side_chat || lineage.workflow_step == Some(true) || shell.deleted_at.is_some(),
            delegated_from: shell.delegated_from.as_ref().map(|from| (from.environment_id.clone(), from.thread_id.clone())),
            asks,
            has_question,
            has_request: request.is_some(),
            request_id: request.map(|request| request.id.clone()),
            asked_at: request.map(|request| millis(&request.created_at)),
            question_at: work(shell).filter(|work| work.needs_user).filter_map(|work| work.needs_user_at.map(millis)).chain(request.filter(|_| has_question).map(|request| millis(&request.created_at))).max(),
            asks_parent,
            is_live,
            is_queued: shell.status == RunStatus::Queued,
            requested_at: time(&shell.latest_run_requested_at),
            stopped_at: completed_at.filter(|_| matches!(shell.status, RunStatus::Interrupted | RunStatus::Cancelled)),
            base,
            run_id: shell.latest_run_id.clone(),
            has_completed: shell.latest_run_id.is_some() && shell.status == RunStatus::Completed,
            is_held: is_wake && work(shell).any(|work| work.kind == "monitor" && !work.id.starts_with("pull-request-watch:")),
            completed_at,
            is_wake,
            is_archived: shell.archived_at.is_some(),
            is_quiet: shell.latest_run_stop_requested == Some(true) || shell.latest_run_quiet == Some(true),
            is_hidden: shell.tags.iter().flatten().any(|tag| hidden_tags.contains(tag)),
            snoozed_until: time(&shell.snoozed_until),
            snoozed_at: time(&shell.snoozed_at),
            failed_at: if run_failed { completed_at } else if matches!(base, Base::Failed | Base::Limited) { Some(updated_at) } else { None },
            visited_at: time(&shell.last_visited_at),
        }
    }

    /// Only a request or a fresh failure ends a snooze early.
    fn is_snoozed(&self, child: Option<Ask>, at: i64) -> bool {
        let since = |time: Option<i64>| self.snoozed_at.is_none_or(|snoozed| time.is_none_or(|time| time > snoozed));
        let raised = self.has_request && !self.has_question
            || self.asks == Some(Ask::Approval)
            || self.asks.is_some() && since(self.question_at)
            || child.is_some()
            || self.failed_at.is_some_and(|failed| since(Some(failed)));
        self.snoozed_until.is_some_and(|until| until > at) && !raised
    }

    /// A result that came during a snooze stays quiet even if it is noticed after the snooze.
    pub fn is_muted(&self, child: Option<Ask>, now: i64) -> bool {
        let came_snoozed = |at: i64| self.snoozed_at.is_none_or(|snoozed| at >= snoozed) && self.is_snoozed(child, at);
        self.is_quiet || self.is_snoozed(child, now) || self.finished_at(child).is_some_and(came_snoozed)
    }

    /// Why the thread needs the user, given what its children ask.
    pub fn need(&self, child: Option<Ask>) -> Option<Need> {
        match self.asks.max(child) {
            Some(Ask::Approval) => Some(Need::Approval),
            Some(_) => Some(Need::Input),
            None => match self.base {
                Base::Limited => Some(Need::Limited),
                Base::Failed => Some(Need::Failed),
                _ => None,
            },
        }
    }

    /// Tells one need from the next, and whether a request's id backs it.
    pub fn attention(&self, child: Option<Ask>) -> Option<(String, bool)> {
        let need = self.need(child)?;
        // A child's request must not take the parent's id.
        let is_own = match need {
            Need::Approval => self.asks == Some(Ask::Approval),
            Need::Input => self.asks.is_some(),
            _ => false,
        };
        Some(match self.request_id.as_ref().filter(|_| is_own) {
            Some(id) => (format!("{need:?}:{id}"), true),
            None => (format!("{}:{need:?}", self.run_id.as_deref().unwrap_or("")), false),
        })
    }

    /// When the work ended, if it did and nothing is asked.
    pub fn finished_at(&self, child: Option<Ask>) -> Option<i64> {
        let is_done = self.need(child).is_none() && self.base == Base::Ready && self.has_completed && !self.is_held;
        self.completed_at.filter(|_| is_done)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Need {
    Approval,
    Input,
    Failed,
    Limited,
}

/// The threads of one environment by id.
pub type Threads = HashMap<String, Arc<Seen>>;

/// What the children of each thread ask, up the chain of parents. `delegated` are tasks other
/// environments run for these threads.
fn asked_of(threads: &Threads, delegated: &[(&str, Ask)]) -> HashMap<String, Ask> {
    let mut asked: HashMap<String, Ask> = HashMap::new();
    let mut flag = |first: Option<&str>, ask: Ask, mut passed: HashSet<String>, climbs: bool| {
        let mut next = first.map(str::to_owned);
        while let Some(id) = next.take().filter(|id| passed.insert(id.clone())) {
            let parent = threads.get(&id);
            // A working parent can answer for the user.
            if climbs && ask == Ask::Input && parent.is_none_or(|parent| parent.is_live) {
                return;
            }
            let held = asked.entry(id).or_insert(ask);
            *held = ask.max(*held);
            next = parent.filter(|parent| climbs && (parent.is_subagent || parent.is_side_chat)).and_then(|parent| parent.parent.clone());
        }
    };
    for child in threads.values().filter(|child| child.is_side_chat || child.is_subagent) {
        let Some(ask) = child.asks_parent else { continue };
        let parent = child.parent.as_ref().and_then(|id| threads.get(id));
        // The server wakes an idle parent for its child's question a moment later.
        let wakes = |parent: &Seen, at: i64| parent.is_queued || !(parent.requested_at.is_some_and(|time| time >= at) || parent.stopped_at.is_some_and(|time| time >= at));
        if !child.is_side_chat && ask == Ask::Input && parent.zip(child.asked_at).is_some_and(|(parent, at)| wakes(parent, at)) {
            continue;
        }
        flag(child.parent.as_deref(), ask, HashSet::from([child.id.clone()]), !child.is_side_chat);
    }
    for (parent, ask) in delegated {
        flag(Some(parent), *ask, HashSet::new(), true);
    }
    asked
}

/// What each environment's threads are asked by their children, wherever those run.
pub fn asked<'a>(environments: impl Iterator<Item = (&'a str, &'a Threads)> + Clone) -> HashMap<String, HashMap<String, Ask>> {
    let mut asked: HashMap<String, HashMap<String, Ask>> = environments.clone().map(|(id, threads)| (id.to_owned(), asked_of(threads, &[]))).collect();
    let tasks: Vec<(&str, &Seen, &(String, String))> = environments
        .clone()
        .flat_map(|(id, threads)| threads.values().filter_map(move |thread| thread.delegated_from.as_ref().filter(|from| from.0 != id).map(|from| (id, thread.as_ref(), from))))
        .collect();
    // Each pass settles one more hop between environments.
    for _ in 0..if tasks.is_empty() { 0 } else { 8 } {
        let mut next = asked.clone();
        for (id, threads) in environments.clone() {
            let task = |(runs_in, thread, from): &(&str, &Seen, &'a (String, String))| {
                let ask = asked.get(*runs_in).and_then(|asked| asked.get(&thread.id).copied()).max(thread.asks_parent);
                ask.filter(|_| from.0 == id).map(|ask| (from.1.as_str(), ask))
            };
            let delegated: Vec<_> = tasks.iter().filter_map(task).collect();
            if !delegated.is_empty() {
                next.insert(id.to_owned(), asked_of(threads, &delegated));
            }
        }
        if next == asked {
            break;
        }
        asked = next;
    }
    asked
}

/// Whether the thread stands under another one instead of in the list.
pub fn is_under_parent(thread: &Seen, threads_of: impl Fn(&str) -> Option<Arc<Seen>>) -> bool {
    let is_listed = |from: &(String, String)| threads_of(&format!("{}/{}", from.0, from.1)).is_some_and(|parent| !parent.is_archived);
    thread.is_nested || thread.delegated_from.as_ref().is_some_and(is_listed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const AT: &str = "2026-12-24T11:00:00.000Z";
    const LATER: &str = "2026-12-24T11:05:00.000Z";

    fn seen(id: &str, more: Value) -> Seen {
        let mut shell = json!({
            "activeProviderThreadId": null, "activeRunId": null, "archivedAt": null, "branch": null, "createdAt": AT, "createdBy": "user",
            "creationSource": "web", "deletedAt": null, "forkedFrom": null, "hasActionableProposedPlan": false, "id": id, "interactionMode": "default",
            "itemCount": 1, "latestRunId": "r1", "latestRunCompletedAt": AT, "latestRunRequestedAt": AT, "latestUserMessageAt": AT, "latestVisibleMessage": null,
            "lineage": { "parentThreadId": null, "relationshipToParent": null, "rootThreadId": id }, "modelSelection": { "instanceId": "opencode", "model": "m" },
            "pendingRuntimeRequest": null, "projectId": "p", "providerInstanceId": "opencode", "runtimeMode": "full-access", "settledAt": null,
            "settledOverride": null, "status": "completed", "title": id, "updatedAt": AT, "visibleItemCount": 1, "worktreePath": null,
        });
        shell.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        Seen::new(&serde_json::from_value(shell).unwrap(), &["private".into()])
    }

    fn threads(all: Vec<Seen>) -> Threads {
        all.into_iter().map(|thread| (thread.id.clone(), Arc::new(thread))).collect()
    }

    fn request(kind: &str) -> Value {
        json!({ "id": "q", "kind": kind, "createdAt": AT })
    }

    #[test]
    fn needs_follow_the_web() {
        assert_eq!(seen("a", json!({})).finished_at(None), Some(millis(AT)));
        assert_eq!(seen("a", json!({ "status": "running" })).finished_at(None), None);
        assert_eq!(seen("a", json!({ "status": "interrupted" })).finished_at(None), None);
        assert_eq!(seen("a", json!({ "status": "failed" })).need(None), Some(Need::Failed));
        assert_eq!(seen("a", json!({ "status": "failed", "lastErrorClass": "usage_limit" })).need(None), Some(Need::Limited));
        assert_eq!(seen("a", json!({ "pendingRuntimeRequest": request("command") })).need(None), Some(Need::Approval));
        assert_eq!(seen("a", json!({ "pendingRuntimeRequest": request("auth_refresh") })).need(None), None);
        let work = |kind: &str| json!({ "latestRunBackgroundWake": true, "pendingBackgroundTasks": [{ "kind": kind, "taskId": "t" }] });
        assert_eq!(seen("a", work("command")).finished_at(None), Some(millis(AT)), "often a dev server");
        assert_eq!(seen("a", work("monitor")).finished_at(None), None);
        assert_eq!(seen("a", work("subagent")).finished_at(None), None);
        assert!(seen("a", json!({ "tags": ["private"] })).is_hidden);
    }

    #[test]
    fn a_snooze_ends_early_only_for_something_new() {
        let snoozed = |more: Value| {
            let mut all = json!({ "snoozedAt": AT, "snoozedUntil": "2026-12-25T00:00:00.000Z" });
            all.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            seen("a", all).is_muted(None, millis(LATER))
        };
        assert!(snoozed(json!({})));
        assert!(snoozed(json!({ "pendingRuntimeRequest": request("user_input") })), "asked before the snooze");
        assert!(!snoozed(json!({ "pendingRuntimeRequest": request("command") })));
        assert!(!snoozed(json!({ "status": "failed", "latestRunCompletedAt": LATER })));
    }

    #[test]
    fn a_child_asks_through_its_parent_once() {
        let child = |more: Value| {
            let mut all = json!({ "status": "running", "pendingRuntimeRequest": request("command"), "lineage": { "parentThreadId": "a", "relationshipToParent": "subagent", "rootThreadId": "a" } });
            all.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            seen("child", all)
        };
        let ask = |parent: Value, child: Seen| asked_of(&threads(vec![seen("a", parent), child]), &[]).get("a").copied();
        assert_eq!(ask(json!({ "status": "running" }), child(json!({}))), Some(Ask::Approval));
        let question = || child(json!({ "pendingRuntimeRequest": request("user_input") }));
        assert_eq!(ask(json!({ "status": "running" }), question()), None, "its parent can answer");
        assert_eq!(ask(json!({}), question()), Some(Ask::Input));

        // The same task, seen on the environment that runs it and on the one that gave it.
        let task = seen("task", json!({ "status": "running", "pendingRuntimeRequest": request("command"), "delegatedFrom": { "environmentId": "one", "threadId": "a", "title": "a" } }));
        let (one, two) = (threads(vec![seen("a", json!({}))]), threads(vec![task.clone()]));
        let asked = asked([("one", &one), ("two", &two)].into_iter());
        assert_eq!(asked["one"].get("a"), Some(&Ask::Approval));
        assert!(is_under_parent(&task, |key| (key == "one/a").then(|| one["a"].clone())));
        assert!(!is_under_parent(&task, |_| None), "a parent out of reach");
    }
}
