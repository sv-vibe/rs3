//! The thread list: which section a thread is in, their order, groups, folders, and where a drag
//! puts a row. A port of `threadList.ts`, `threadSort.ts`, `threadGroups.ts`, `threadInbox.ts` and
//! `threadSettled.ts`; `conformance/list.sh` compares it with them on generated threads.
//!
//! Times are milliseconds since the Unix epoch. Keys are `<environment>/<thread>`.
pub mod card;
mod drag;
mod inbox;
mod layout;
mod older;
mod order;
mod projects;
mod snooze;
mod status;
mod undo;

pub use drag::{Drop, Item, Marker, Plan, Target, Write, plan_drop, plan_group_move, target};
pub use inbox::{Inbox, is_working};
pub use layout::{
    Entry, Folder, Folders, GroupHeading, Layout, Options, Section, Shelf, folder_threads, project_folders, joinable_groups, layout, left_behind, order_keys, partition, pin_targets, starts_collapsed,
    toggle_key,
};
pub use older::{Cursor as OlderCursor, Older, PAGE as OLDER_PAGE};
pub use order::{active_order_key_at, compare, key_between, top_of_pins};
pub use projects::{Grouping, Project, ProjectGroup, ProjectOrder, group_projects, sort_projects};
pub use snooze::{
    clock_presets,
    CustomSnooze, FOREVER, Preset, PresetRule, Unit, can_snooze, custom as custom_snooze, default_presets, is_snoozed, presets, read_presets,
    resolve as resolve_preset, wake_label, woke_at,
};
pub use status::{Dot, Status, dot, is_unread, status};
pub use undo::{Step, Undo, plan as plan_undo};

use rs3_wire::generated::{
    ActivityRunStatus, OrchestrationV2CreationSource as Source, OrchestrationV2PendingBackgroundTask as Task,
    OrchestrationV2PendingRuntimeRequestSummaryKind as RequestKind, OrchestrationV2ProviderFailureClass as FailureClass,
    OrchestrationV2ProviderGoalStatus as GoalStatus, OrchestrationV2ThreadHandoff as Handoff, OrchestrationV2ThreadHandoffProgress as HandoffProgress, OrchestrationV2ThreadOpens as Opens, OrchestrationV2ThreadShell as Shell,
    OrchestratorMcpThreadStatus as RunStatus, ProviderInteractionMode, RelationshipToParent, SettledOverride, ThreadGroup,
    ThreadPullRequestLinkSource as LinkSource,
};
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunState {
    /// Nothing runs, but the agent waits on work it left running.
    Idle,
    Preparing,
    Queued,
    Starting,
    Running,
    Waiting,
    Completed,
    Interrupted,
    Failed,
    Cancelled,
    RolledBack,
}

impl RunState {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Preparing | Self::Queued | Self::Starting | Self::Running | Self::Waiting)
    }

    fn of(status: &RunStatus) -> Self {
        match status {
            RunStatus::Preparing => Self::Preparing,
            RunStatus::Queued => Self::Queued,
            RunStatus::Starting => Self::Starting,
            RunStatus::Running => Self::Running,
            RunStatus::Waiting => Self::Waiting,
            RunStatus::Completed => Self::Completed,
            RunStatus::Interrupted => Self::Interrupted,
            RunStatus::Failed => Self::Failed,
            RunStatus::Cancelled => Self::Cancelled,
            RunStatus::RolledBack => Self::RolledBack,
            _ => Self::Idle,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub state: RunState,
    pub is_active: bool,
    pub requested_at: Option<i64>,
    pub started_at: Option<i64>,
    pub completed_at: Option<i64>,
}

/// What a thread, or one below it, asks the user for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Request {
    Input,
    /// Only the user can answer, not the agent that started the thread.
    UserOnlyInput,
    Approval,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListThread {
    pub key: Arc<str>,
    /// How much of `key` names the environment.
    environment: usize,
    pub project: String,
    pub title: String,
    pub model: String,
    pub instance: String,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub message_at: Option<i64>,
    /// The user's own latest message. `None` from a server that does not tell them apart.
    pub authored_at: Option<Option<i64>>,
    pub run: Option<Run>,
    /// What the thread does now; unlike `run` it counts work left running.
    pub runtime: Option<RunState>,
    pub has_error: bool,
    pub usage_limited: bool,
    pub approval: bool,
    pub question: bool,
    /// The kind of open request that neither `approval` nor `question` covers.
    pub signs_in: bool,
    pub question_at: Option<i64>,
    /// An open question has no card: the agent waits for something the user does elsewhere.
    pub waits_on_user: bool,
    pub child_request: Option<Request>,
    delegated_request: Option<Request>,
    live_run: bool,
    pub remote_working: bool,
    pub plan_waits: bool,
    pub goal: bool,
    pub holds_completion: bool,
    pub blocked: bool,
    pub subagents: i64,
    pub archived: bool,
    pub settled: bool,
    pub settled_at: Option<i64>,
    pub unsettled_at: Option<i64>,
    pub snoozed_at: Option<i64>,
    pub snoozed_until: Option<i64>,
    pub pinned_at: Option<i64>,
    pub pin_key: Option<String>,
    pub active_key: Option<String>,
    pub active_order_at: Option<i64>,
    pub group: Option<ThreadGroup>,
    /// `None` from a server that does not track visits.
    pub visited_at: Option<Option<i64>>,
    /// Its latest run said nothing worth showing as done.
    pub quiet: bool,
    /// Subagents, side chats and workflow steps show under their parent.
    pub nested: bool,
    pub parent: Option<Arc<str>>,
    /// The thread in another environment that started this one.
    pub delegated_from: Option<Arc<str>>,
    /// It moved, and waits for the user there.
    pub waits_elsewhere: bool,
    /// Where the thread moved to.
    pub continues_as: Option<Arc<str>>,
    /// It moved, and the node there does not answer.
    pub cut_off: bool,
    /// A move to another node is waiting, under way or done.
    pub moves: bool,
    pub retitling: bool,
    pub pull_requests: Vec<PullRequest>,
    pub issues: usize,
    pub opens: Option<Opens>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PullRequest {
    pub repository: String,
    pub number: i64,
    pub url: String,
}

/// Reads `2026-12-24T11:10:11.548Z`, the only form the server sends.
pub fn millis(text: &str) -> i64 {
    let mut parts = text.split(|c: char| !c.is_ascii_digit()).map(|part| part.parse::<i64>().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0);
    let (year, month, day, hour, minute, second, milli) = (next(), next(), next(), next(), next(), next(), next());
    // Days since 1970, counting years from March so a leap day comes last.
    let (year, month) = if month <= 2 { (year - 1, month + 9) } else { (year, month - 3) };
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day - 1 - 719_468;
    (((days * 24 + hour) * 60 + minute) * 60 + second) * 1000 + milli
}

fn nested(text: &Option<Option<String>>) -> Option<i64> {
    text.as_ref()?.as_deref().map(millis)
}

fn task(task: &Task) -> Option<(bool, bool, Option<&str>, bool)> {
    let (kind_holds, awaited, needs_user, at, is_subagent) = match task {
        Task::Subagent(task) => (true, task.awaited, task.needs_user_action, &task.needs_user_action_at, true),
        Task::BackgroundTask(task) => (true, task.awaited, task.needs_user_action, &task.needs_user_action_at, false),
        Task::Command(task) => (false, task.awaited, task.needs_user_action, &task.needs_user_action_at, false),
        Task::Monitor(task) => (false, task.awaited, task.needs_user_action, &task.needs_user_action_at, false),
        Task::Unknown(_) => return None,
    };
    Some((kind_holds || awaited == Some(true), needs_user == Some(true), at.as_deref(), is_subagent))
}

impl ListThread {
    pub fn environment(&self) -> &str {
        &self.key[..self.environment]
    }

    pub fn id(&self) -> &str {
        &self.key[self.environment + 1..]
    }

    pub fn is_pinned(&self) -> bool {
        self.pinned_at.is_some()
    }

    pub fn group_id(&self) -> Option<&str> {
        self.group.as_ref().map(|group| group.id.as_str())
    }

    /// The latest of what the user sent and what a run did.
    pub fn activity_at(&self) -> i64 {
        let run = self.run.as_ref();
        let of_run = |at: fn(&Run) -> Option<i64>| run.and_then(at);
        [self.message_at, of_run(|run| run.requested_at), of_run(|run| run.started_at), of_run(|run| run.completed_at)]
            .into_iter()
            .flatten()
            .max()
            .unwrap_or(self.updated_at)
    }

    pub fn can_archive(&self) -> bool {
        !matches!(self.runtime, Some(RunState::Preparing | RunState::Starting | RunState::Running))
            && !(self.runtime == Some(RunState::Queued) && self.run.as_ref().is_some_and(|run| run.is_active))
    }

    pub fn new(environment: &str, shell: &Shell, child_request: Option<Request>) -> Self {
        let tasks: Vec<_> = shell.pending_background_tasks.iter().flatten().filter_map(task).collect();
        let holds_completion = tasks.iter().any(|task| task.0);
        let waits_on_user = tasks.iter().any(|task| task.1);
        let updated_at = millis(&shell.updated_at);
        let status = RunState::of(&shell.status);
        let run = shell.latest_run_id.as_ref().map(|_| Run {
            state: if status == RunState::Idle { RunState::Completed } else { status },
            is_active: shell.active_run_id.is_some() && shell.active_run_id == shell.latest_run_id,
            requested_at: nested(&shell.latest_run_requested_at),
            started_at: nested(&shell.latest_run_started_at),
            completed_at: match &shell.latest_run_completed_at {
                Some(at) => at.as_deref().map(millis),
                None => (!status.is_active()).then_some(updated_at),
            },
        });
        let parks = holds_completion && status != RunState::Failed;
        let activity = shell.activity_run_status.as_ref().and_then(|status| status.as_ref()).map(|status| match status {
            ActivityRunStatus::Preparing => RunState::Preparing,
            ActivityRunStatus::Starting => RunState::Starting,
            ActivityRunStatus::Waiting => RunState::Waiting,
            _ => RunState::Running,
        });
        let runtime = match () {
            _ if parks => Some(RunState::Idle),
            _ if shell.latest_run_id.is_none() && activity.is_none() => None,
            _ => Some(activity.unwrap_or(status)),
        };
        let request = shell.pending_runtime_request.as_ref();
        let asks = request.is_some_and(|request| request.kind == RequestKind::UserInput);
        let signs_in = request.is_some_and(|request| request.kind == RequestKind::AuthRefresh);
        let question = request.filter(|_| asks).map(|request| millis(&request.created_at));
        let waits = tasks.iter().filter(|task| task.1).filter_map(|task| task.2.map(millis));
        let lineage = &shell.lineage;
        let is_subagent = lineage.relationship_to_parent == Some(RelationshipToParent::Subagent);
        let key = |id: &str| Arc::<str>::from(format!("{environment}/{id}"));
        let links = shell.pull_requests.as_deref().unwrap_or_default();
        let visible = links.iter().filter(|link| link.source != LinkSource::StackDismissed);
        let mut pull_requests: Vec<PullRequest> =
            visible.map(|link| PullRequest { repository: link.repository.clone(), number: link.number, url: link.url.clone() }).collect();
        if pull_requests.is_empty() {
            let is_dismissed = |url: &str| links.iter().any(|link| link.source == LinkSource::StackDismissed && link.url == url);
            let linked = shell.linked_pull_request.iter().flatten();
            let of_branch = shell.branch_pull_request.iter().flatten().filter(|found| !is_dismissed(&found.url));
            let legacy = linked.chain(of_branch).next();
            pull_requests.extend(legacy.map(|found| PullRequest { repository: found.repository.clone(), number: found.number, url: found.url.clone() }));
        }
        Self {
            key: key(&shell.id),
            environment: environment.len(),
            project: shell.project_id.clone(),
            title: shell.title.clone(),
            model: shell.model_selection.model.clone(),
            instance: shell.provider_instance_id.clone(),
            branch: shell.branch.clone(),
            worktree: shell.worktree_path.clone(),
            created_at: millis(&shell.created_at),
            updated_at,
            message_at: shell.latest_user_message_at.as_deref().map(millis),
            authored_at: shell.latest_user_authored_message_at.as_ref().map(|at| at.as_deref().map(millis)),
            run,
            runtime,
            has_error: shell.last_error.as_ref().is_some_and(Option::is_some),
            usage_limited: shell.last_error_class == Some(Some(FailureClass::UsageLimit)),
            approval: request.is_some() && !asks && !signs_in,
            question: asks || waits_on_user,
            signs_in,
            question_at: question.into_iter().chain(waits).max(),
            waits_on_user: waits_on_user && !asks,
            child_request,
            live_run: run_is_live(shell),
            remote_working: false,
            delegated_request: if shell.delegated_from.is_some() && shell.creation_source != Source::Provider {
                rolled_request(shell, waits_on_user)
            } else { None },
            plan_waits: shell.interaction_mode == ProviderInteractionMode::Plan && shell.has_actionable_proposed_plan,
            goal: shell.goal.iter().flatten().any(|goal| goal.status == GoalStatus::Active),
            holds_completion,
            blocked: shell.blocked_on_thread_wait == Some(true),
            subagents: shell.running_subagent_count.unwrap_or_else(|| tasks.iter().filter(|task| task.3).count() as i64),
            archived: shell.archived_at.is_some(),
            settled: shell.settled_override == Some(SettledOverride::Settled),
            settled_at: shell.settled_at.as_deref().map(millis),
            unsettled_at: nested(&shell.unsettled_at),
            snoozed_at: nested(&shell.snoozed_at),
            snoozed_until: nested(&shell.snoozed_until),
            pinned_at: nested(&shell.pinned_at),
            pin_key: shell.pin_order_key.clone().flatten(),
            active_key: shell.active_order_key.clone().flatten(),
            active_order_at: nested(&shell.active_order_at),
            group: shell.group.clone().flatten(),
            visited_at: shell.last_visited_at.as_ref().map(|at| at.as_deref().map(millis)),
            quiet: shell.latest_run_quiet == Some(true),
            nested: is_subagent || lineage.side_chat == Some(true) || lineage.workflow_step == Some(true),
            parent: lineage.parent_thread_id.as_deref().map(key),
            delegated_from: shell.delegated_from.as_ref().map(|from| format!("{}/{}", from.environment_id, from.thread_id).into()),
            waits_elsewhere: matches!(&shell.handoff, Some(Handoff::Departed(handoff)) if handoff.progress == Some(HandoffProgress::WaitingForUser)),
            continues_as: match &shell.handoff {
                Some(Handoff::Departed(handoff)) => Some(format!("{}/{}", handoff.environment_id, handoff.thread_id).into()),
                _ => None,
            },
            cut_off: matches!(&shell.handoff, Some(Handoff::Departed(handoff)) if handoff.progress == Some(HandoffProgress::Unreachable)),
            moves: matches!(&shell.handoff, Some(handoff) if !matches!(handoff, Handoff::Failed(_))),
            retitling: shell.title_regeneration.as_ref().is_some_and(Option::is_some),
            pull_requests,
            issues: shell.issues.as_ref().map_or(0, Vec::len),
            opens: shell.opens.clone().flatten(),
        }
    }
}

fn run_is_live(shell: &Shell) -> bool {
    match &shell.activity_run_status {
        Some(status) => status.is_some(),
        None => matches!(shell.status, RunStatus::Preparing | RunStatus::Starting | RunStatus::Running | RunStatus::Waiting),
    }
}

fn rolled_request(child: &Shell, waits: bool) -> Option<Request> {
    let pending = child.pending_runtime_request.as_ref();
    let user_only = pending.is_some_and(|request| request.user_only == Some(true));
    let live = run_is_live(child) || user_only;
    match pending.map(|request| &request.kind) {
        Some(RequestKind::UserInput) if live => Some(if user_only || waits { Request::UserOnlyInput } else { Request::Input }),
        Some(kind) if *kind != RequestKind::AuthRefresh && *kind != RequestKind::UserInput && (live || child.running_subagent_count.unwrap_or(0) > 0) => Some(Request::Approval),
        _ if waits => Some(Request::UserOnlyInput),
        _ => None,
    }
}

/// What the threads below each thread ask for, by the id of the thread to mark: up a chain of
/// subagents, and from a side chat to its parent. `pendingSubagentRequestsByThread` in `threadShell.ts`.
pub fn child_requests(shells: &[&Shell]) -> HashMap<String, Request> {
    let mut found: HashMap<String, Request> = HashMap::new();
    let asking = |shell: &Shell| {
        let kind = shell.pending_runtime_request.as_ref().map(|request| &request.kind).filter(|kind| **kind != RequestKind::AuthRefresh);
        let waits = shell.pending_background_tasks.iter().flatten().filter_map(task).any(|task| task.1);
        let own = kind.map(|kind| if *kind == RequestKind::UserInput { Request::Input } else { Request::Approval });
        (own, waits)
    };
    let children = shells.iter().filter(|shell| shell.lineage.parent_thread_id.is_some());
    let asks = |shell: &Shell| shell.pending_runtime_request.is_some() || asking(shell).1;
    let children: Vec<&&Shell> = children.filter(|shell| asks(shell)).collect();
    if children.is_empty() {
        return found;
    }
    let by_id: HashMap<&str, &Shell> = shells.iter().map(|shell| (shell.id.as_str(), *shell)).collect();
    let mut mark = |id: &str, request: Request| {
        let held = found.entry(id.to_owned()).or_insert(request);
        *held = (*held).max(request);
    };
    for child in children {
        let (own, waits) = asking(child);
        let parent_id = child.lineage.parent_thread_id.as_deref().unwrap_or_default();
        if child.lineage.side_chat == Some(true) {
            if let Some(request) = own.or(waits.then_some(Request::Input)) {
                mark(parent_id, request);
            }
            continue;
        }
        if child.lineage.relationship_to_parent != Some(RelationshipToParent::Subagent) || child.creation_source == Source::Provider {
            continue;
        }
        let pending = child.pending_runtime_request.as_ref();
        let Some(request) = rolled_request(child, waits) else { continue };
        let mut parent = by_id.get(parent_id).copied();
        if let (Request::Input, Some(parent), Some(asked)) = (request, parent, pending) {
            let since = millis(&asked.created_at);
            let after = |at: &Option<Option<String>>| nested(at).is_some_and(|at| at >= since);
            let stopped = matches!(parent.status, RunStatus::Interrupted | RunStatus::Cancelled) && after(&parent.latest_run_completed_at);
            // The agent that started the child is still about to answer it.
            if parent.status == RunStatus::Queued || !(after(&parent.latest_run_requested_at) || stopped) {
                continue;
            }
        }
        let (mut at, mut seen) = (parent_id, vec![child.id.as_str()]);
        while !seen.contains(&at) {
            seen.push(at);
            if request == Request::Input && parent.is_none_or(run_is_live) {
                break;
            }
            mark(at, request);
            let climbs = |shell: &&Shell| shell.lineage.relationship_to_parent == Some(RelationshipToParent::Subagent) || shell.lineage.side_chat == Some(true);
            let Some(next) = parent.filter(climbs).and_then(|shell| shell.lineage.parent_thread_id.as_deref()) else { break };
            at = next;
            parent = by_id.get(at).copied();
        }
    }
    found
}

/// Remote work follows a direct delegation. Requests can climb several machines
/// and local subagent chains, even when the child is filtered out of the list.
pub fn delegated_status<'a>(all: impl Iterator<Item = &'a ListThread> + Clone, connected: impl Fn(&str) -> bool, shown: &mut [Arc<ListThread>]) {
    let mut tasks = all.clone().filter(|thread| thread.delegated_from.is_some()).peekable();
    if tasks.peek().is_none() {
        return;
    }
    let by_key: HashMap<_, _> = all.map(|thread| (&*thread.key, thread)).collect();
    let mut flags = HashMap::<&str, (bool, Option<Request>)>::new();
    for child in tasks {
        let Some(mut key) = child.delegated_from.as_deref() else { continue };
        if !child.archived && !child.blocked && child.runtime.is_some_and(RunState::is_active) && connected(child.environment()) {
            flags.entry(key).or_default().0 = true;
        }
        let Some(request) = child.delegated_request.max(child.child_request) else { continue };
        while let Some(parent) = by_key.get(key) {
            if request == Request::Input && parent.live_run {
                break;
            }
            let held = &mut flags.entry(key).or_default().1;
            if *held >= Some(request) {
                break;
            }
            *held = Some(request);
            let Some(next) = parent.delegated_from.as_deref().or_else(|| parent.parent.as_deref().filter(|_| parent.nested)) else { break };
            key = next;
        }
    }
    for thread in shown {
        let Some(&(working, request)) = flags.get(&*thread.key) else { continue };
        let row = Arc::make_mut(thread);
        row.child_request = row.child_request.max(request);
        row.remote_working = working && !row.runtime.is_some_and(|run| run.is_active() || matches!(run, RunState::Idle | RunState::Failed));
    }
}
