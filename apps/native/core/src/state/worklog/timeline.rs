//! The thread's items in the order the timeline draws them, and the state of its latest turn.
use super::{Entries, Entry, activity, entry::is_active, is_steer};
use crate::state::{
    item::Item as _,
    projection::{Projection, Row},
};
use rs3_wire::generated::{
    OrchestrationV2Actor as Actor, OrchestrationV2CreationSource as Origin, OrchestrationV2ExecutionNode as Node, OrchestrationV2ExecutionNodeKind as NodeKind,
    OrchestrationV2PendingRuntimeRequestSummaryKind as RequestKind, OrchestrationV2ProviderTurnStatus as ProviderTurnStatus, OrchestrationV2Run as Run, OrchestrationV2RunAttempt as Attempt, OrchestrationV2RunStatus as RunStatus,
    OrchestrationV2RuntimeRequestStatus as RequestStatus, OrchestrationV2TurnItem as TurnItem, OrchestrationV2TurnItemStatus as ItemStatus,
    OrchestrationV2TurnItemUserMessage as UserMessage, OrchestrationV2UserMessageInputIntent as Intent, RelationshipToParent,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// Milliseconds since 1970 of `2026-12-24T11:10:11.548Z`, the only form the server sends.
pub fn millis(text: &str) -> i64 {
    let mut parts = text.split(|c: char| !c.is_ascii_digit()).map(|part| part.parse::<i64>().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0);
    let (year, month, day, hour, minute, second, milli) = (next(), next(), next(), next(), next(), next(), next());
    // Days since 1970, counting years from March so a leap day comes last.
    let (year, month) = if month <= 2 { (year - 1, month + 9) } else { (year, month - 3) };
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day - 1 - 719_468;
    (((days * 24 + hour) * 60 + minute) * 60 + second) * 1000 + milli
}

/// `formatDuration`: `850ms`, `4.2s`, `35s`, `3m 5s` or `1h 2m`.
pub fn elapsed(millis: i64) -> String {
    let millis = millis.max(0);
    if millis < 1_000 {
        return format!("{}ms", millis.max(1));
    }
    if millis < 10_000 {
        let tenths = (millis + 50) / 100;
        return if tenths % 10 == 0 { format!("{}s", tenths / 10) } else { format!("{}.{}s", tenths / 10, tenths % 10) };
    }
    let seconds = (millis + 500) / 1000;
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    let mut parts = vec![];
    if hours > 0 {
        parts.push(format!("{hours}h"));
    }
    if minutes > 0 {
        parts.push(format!("{minutes}m"));
    }
    if seconds > 0 || minutes > 0 {
        parts.push(format!("{seconds}s"));
    }
    parts.join(" ")
}

pub enum Content {
    Message,
    Work(Arc<Entry>),
    /// Drawn as a row of its own kind: forks, requests, subagents, stops.
    Event,
    Plan,
    Html(String),
    McpApp { server: String, tool: String },
    Sent(String),
}

pub struct Moment<'a> {
    pub id: &'a str,
    /// The row of the projection it shows.
    pub at: usize,
    pub item: &'a Arc<TurnItem>,
    pub created_at: i64,
    pub attempt: Option<&'a Attempt>,
    pub content: Content,
    pub inherited: bool,
}

impl<'a> Moment<'a> {
    pub fn work(&self) -> Option<&Arc<Entry>> {
        if let Content::Work(entry) = &self.content { Some(entry) } else { None }
    }
    pub fn is_message(&self) -> bool {
        matches!(self.content, Content::Message)
    }
    pub fn is_user(&self) -> bool {
        matches!(**self.item, TurnItem::UserMessage(_))
    }
    pub fn is_reply(&self) -> bool {
        matches!(**self.item, TurnItem::AssistantMessage(_))
    }
    pub fn is_streaming(&self) -> bool {
        matches!(&**self.item, TurnItem::AssistantMessage(item) if item.streaming)
    }
    pub fn is_steer(&self) -> bool {
        is_steer(self.item)
    }
    pub fn is_event(&self) -> bool {
        matches!(self.content, Content::Event)
    }
    pub fn is_subagent(&self) -> bool {
        matches!(**self.item, TurnItem::Subagent(_))
    }
    pub fn is_compaction(&self) -> bool {
        matches!(**self.item, TurnItem::Compaction(_))
    }
    pub fn is_notification(&self) -> bool {
        matches!(**self.item, TurnItem::Notification(_))
    }
    pub fn is_system_notice(&self) -> bool {
        matches!(**self.item, TurnItem::SystemNotice(_))
    }
    /// Stays outside folds.
    pub fn is_card(&self) -> bool {
        self.is_event() && matches!(**self.item, TurnItem::Fork(_) | TurnItem::SecretRequest(_) | TurnItem::FeedbackRequest(_) | TurnItem::HandoffRequest(_) | TurnItem::LinkRequest(_))
    }
    pub fn run(&self) -> Option<&'a str> {
        self.item.run_id()
    }
    /// The run whose output this is: none for what the user sent.
    pub fn output_run(&self) -> Option<&'a str> {
        if self.is_user() || self.is_event() { None } else { self.run() }
    }
    /// An empty reply that ended.
    pub fn is_blank_reply(&self) -> bool {
        matches!(&**self.item, TurnItem::AssistantMessage(item) if !item.streaming && item.attachments.as_ref().is_none_or(Vec::is_empty) && item.text.trim().is_empty())
    }
    pub fn starts_response(&self) -> bool {
        self.is_user() && !self.is_steer() || self.is_notification()
    }
    pub fn failed_run(&self) -> Option<Option<&'a str>> {
        let is_failed = matches!(&**self.item, TurnItem::Error(item) if item.status == ItemStatus::Failed && item.parent_item_id.is_none());
        is_failed.then(|| self.run())
    }
}

/// A subagent that still works.
pub fn is_live(item: &TurnItem) -> bool {
    matches!(item, TurnItem::Subagent(item) if is_active(Some(&item.status)))
}

/// Preparing the workspace has its own card.
fn is_preparation(item: &TurnItem) -> bool {
    match item {
        TurnItem::CommandExecution(item) => item.input == "Preparing workspace",
        TurnItem::RunInterruptRequest(item) => item.status == ItemStatus::Cancelled,
        TurnItem::RunInterruptResult(item) => item.status == ItemStatus::Cancelled,
        TurnItem::Error(item) => item.status == ItemStatus::Cancelled && item.failure.code.as_deref() == Some("workspace_preparation_failed"),
        _ => false,
    }
}

struct Attempts<'a> {
    by_root: HashMap<&'a str, &'a Attempt>,
    nodes: HashMap<&'a str, &'a Node>,
}

impl<'a> Attempts<'a> {
    fn of(&self, item: &TurnItem) -> Option<&'a Attempt> {
        let (mut node, run) = (item.node_id()?, item.run_id()?);
        let of_run = |root: &str| self.by_root.get(root).copied().filter(|attempt| attempt.run_id == run);
        // Bounded, so a loop in the data cannot hang the app.
        for _ in 0..64 {
            if let Some(attempt) = of_run(node) {
                return Some(attempt);
            }
            let held = self.nodes.get(node)?;
            if let Some(attempt) = of_run(&held.root_node_id) {
                return Some(attempt);
            }
            node = held.parent_node_id.as_deref()?;
        }
        None
    }
}

pub fn moments<'a>(projection: &'a Projection, entries: &mut Entries) -> Vec<Moment<'a>> {
    let attempts = Attempts {
        by_root: projection.attempts.iter().map(|attempt| (attempt.root_node_id.as_str(), attempt)).collect(),
        nodes: projection.nodes.iter().map(|node| (node.id.as_str(), node)).collect(),
    };
    // An answer that started a later run stays a normal message at that run's position.
    let mut answers: HashMap<String, Option<&str>> = HashMap::new();
    for row in &projection.rows {
        if let TurnItem::UserInputRequest(item) = &*row.item
            && let Some(answer) = &item.question_answer
        {
            answers.insert(format!("async-answer:{}", answer.request_id), item.run_id.as_deref());
        }
    }
    let shown = |item: &TurnItem| match item {
        _ if is_preparation(item) && item.deferred_work().is_none() => false,
        TurnItem::Checkpoint(_) | TurnItem::Unknown(_) => false,
        TurnItem::AssistantMessage(item) => !(item.status == ItemStatus::Cancelled && item.text.is_empty() && item.attachments.as_ref().is_none_or(Vec::is_empty)),
        TurnItem::UserMessage(item) => {
            !(item.input_intent == Intent::QueuedTurn && item.status == ItemStatus::Pending) && answers.get(&item.message_id).is_none_or(|run| *run != item.run_id.as_deref())
        }
        _ => true,
    };
    let mut moments = Vec::with_capacity(projection.rows.len());
    for (at, row) in projection.rows.iter().enumerate().filter(|(_, row)| shown(&row.item)) {
        let step = moment(row, at, entries, &attempts);
        let app = if let TurnItem::DynamicTool(tool) = &*row.item
            && let Some(reference) = tool.output.as_ref().and_then(|output| output.get("rs3McpApp"))
            && reference["attachmentId"].as_str().is_some_and(|id| !id.is_empty())
            && reference["resourceUri"].as_str().is_some_and(|uri| uri.starts_with("ui://"))
            && let (Some(server), Some(tool)) = (reference["server"].as_str(), reference["tool"].as_str())
        {
            Some(Moment { content: Content::McpApp { server: server.into(), tool: tool.into() }, ..step })
        } else {
            None
        };
        moments.push(step);
        moments.extend(app);
    }
    entries.trim(projection);
    // A settled empty reply says nothing once its run has a real one.
    if moments.iter().any(Moment::is_blank_reply) {
        let answered: HashSet<&str> = moments.iter().filter(|moment| moment.is_reply() && !moment.is_blank_reply()).filter_map(Moment::run).collect();
        moments.retain(|moment| !moment.is_blank_reply() || moment.run().is_none_or(|run| !answered.contains(run)));
    }
    moments
}

fn moment<'a>(row: &'a Row, at: usize, entries: &mut Entries, attempts: &Attempts<'a>) -> Moment<'a> {
    let item = &row.item;
    let content = match &**item {
        TurnItem::UserMessage(_) | TurnItem::AssistantMessage(_) => Content::Message,
        TurnItem::ProposedPlan(_) => Content::Plan,
        TurnItem::Fork(_)
        | TurnItem::Handoff(_)
        | TurnItem::RunInterruptRequest(_)
        | TurnItem::RunInterruptResult(_)
        | TurnItem::SecretRequest(_)
        | TurnItem::FeedbackRequest(_)
        | TurnItem::HandoffRequest(_)
        | TurnItem::LinkRequest(_)
        | TurnItem::Subagent(_) => Content::Event,
        TurnItem::DynamicTool(tool) if tool.status == ItemStatus::Completed => {
            let (name, output) = (tool.tool_name.as_deref(), tool.output.as_ref());
            match (activity::html_render(name, output), activity::sent_message(name, output)) {
                (Some(title), _) => Content::Html(title),
                (_, Some(text)) => Content::Sent(text),
                _ => Content::Work(entries.get(row)),
            }
        }
        _ => Content::Work(entries.get(row)),
    };
    Moment {
        id: item.message_id().unwrap_or(item.id()),
        at,
        item,
        created_at: millis(item.started_at().unwrap_or(item.updated_at())),
        attempt: attempts.of(item),
        content,
        inherited: row.visibility == rs3_wire::generated::Visibility::Inherited,
    }
}

/// The turn the timeline treats as the current one.
pub struct Latest<'a> {
    pub run: Option<&'a Run>,
    /// The provider is done with it, though the server has not settled it yet.
    pub turn_ended: bool,
    pub working: bool,
    /// A subagent of the provider's own works here, without a run.
    pub runless: bool,
    pub started_at: Option<i64>,
    pub approvals: HashSet<&'a str>,
}

fn is_activity(run: &Run) -> bool {
    matches!(run.status, RunStatus::Preparing | RunStatus::Starting | RunStatus::Running | RunStatus::Waiting)
}

/// Steering a queued message cancels its run before it starts and hands the message to the earlier
/// run, which outlives it and then counts as the latest.
fn is_outlived(run: &Run, runs: &[Run]) -> bool {
    let Some(cancelled) = run.completed_at.as_deref().map(millis).filter(|_| run.status == RunStatus::Cancelled && run.started_at.is_none()) else { return false };
    runs.iter().any(|earlier| earlier.ordinal < run.ordinal && earlier.status != RunStatus::Queued && earlier.completed_at.as_deref().is_none_or(|at| millis(at) >= cancelled))
}

impl<'a> Latest<'a> {
    pub fn of(projection: &'a Projection) -> Self {
        let runs = &projection.runs;
        let is_held = |run: &Run| run.status == RunStatus::Queued && run.queue_held == Some(true);
        let active = runs.iter().filter(|run| is_activity(run)).max_by_key(|run| run.ordinal);
        let run = active.or_else(|| runs.iter().filter(|run| !is_held(run) && !is_outlived(run, runs)).max_by_key(|run| run.ordinal));
        let turn = active.and_then(|run| run.active_attempt_id.as_deref()).and_then(|attempt| {
            projection.provider_turns.iter().filter(|turn| turn.run_attempt_id.as_deref() == Some(attempt)).max_by_key(|turn| turn.ordinal)
        });
        let is_native = projection.thread.lineage.relationship_to_parent == Some(RelationshipToParent::Subagent) && projection.thread.creation_source == Origin::Provider;
        let root = projection.nodes.iter().rfind(|node| node.kind == NodeKind::RootTurn && node.run_id.is_none()).filter(|_| is_native);
        let runless = root.filter(|node| matches!(node.status.as_str(), "pending" | "running" | "waiting"));
        Self {
            run,
            turn_ended: turn.is_some_and(|turn| !matches!(turn.status, ProviderTurnStatus::Pending | ProviderTurnStatus::Running)),
            working: active.is_some() || run.is_some_and(|run| run.status == RunStatus::Queued) || runless.is_some(),
            runless: runless.is_some(),
            started_at: active.map(|run| run.started_at.as_deref().unwrap_or(&run.requested_at)).or(runless.and_then(|node| node.started_at.as_deref())).map(millis),
            approvals: projection.runtime_requests.iter().filter(|request| request.status == RequestStatus::Pending && request.kind != RequestKind::UserInput).map(|request| request.id.as_str()).collect(),
        }
    }

    /// The run whose work is not over.
    pub fn unsettled(&self) -> Option<&'a str> {
        self.run.filter(|run| is_activity(run) || run.completed_at.is_none()).map(|run| run.id.as_str())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolCallVisibility {
    #[default]
    ShowAll,
    HideSuccessful,
    HideAll,
    Zen,
}

/// What the reader opened.
#[derive(Clone, Debug, Default)]
pub struct Folds {
    pub visibility: ToolCallVisibility,
    pub runs: HashSet<String>,
    pub attempts: HashSet<String>,
    pub groups: HashSet<String>,
    /// The interrupted run that opened by itself, so only that one closes by itself.
    opened: Option<String>,
    latest: Option<(String, RunStatus)>,
}

impl Folds {
    /// An interrupted run opens its fold, and the next run closes it again. Folds the reader opened stay.
    pub fn follow(&mut self, projection: &Projection) {
        let latest = Latest::of(projection).run.map(|run| (run.id.clone(), run.status.clone()));
        let previous = std::mem::replace(&mut self.latest, latest.clone());
        let (Some((before, was)), Some((run, status))) = (previous, latest) else { return };
        if before != run {
            if self.opened.as_deref() == Some(&before) {
                self.runs.remove(&before);
                self.opened = None;
            }
        } else if was == RunStatus::Running && status == RunStatus::Interrupted && self.runs.insert(run.clone()) {
            self.opened = Some(run);
        }
    }

    pub fn toggle_run(&mut self, run: &str) {
        if self.runs.remove(run) {
            self.opened.take_if(|opened| opened == run);
        } else {
            self.runs.insert(run.to_owned());
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Attribution {
    Automation,
    Agent,
    Rs3,
}

/// The text of a message as the reader sees it, and who sent it when it was not the user.
pub fn attribution(message: &UserMessage) -> (&str, Option<Attribution>) {
    if message.scheduled_task_id.is_some() {
        return (&message.text, Some(Attribution::Automation));
    }
    let is_agent = message.created_by == Actor::Agent;
    let legacy = message.text.strip_prefix("[Triggered by schedule task: ").and_then(|rest| {
        let (first, rest) = rest.split_once('\n')?;
        let title = first.trim_end_matches('\r').strip_suffix(']')?;
        (!title.is_empty()).then_some(())?;
        rest.strip_prefix("\r\n").or(rest.strip_prefix('\n'))
    });
    if let Some(text) = legacy
        && (is_agent || message.message_id.starts_with("scheduled-task-message:"))
    {
        return (text, Some(Attribution::Automation));
    }
    let who = is_agent.then(|| if message.creation_source == Origin::Server { Attribution::Rs3 } else { Attribution::Agent });
    (&message.text, who)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Delivery {
    Unread,
    Cancelled,
    Failed,
    Delivered,
}

/// What the label on a user message says about its delivery, and whether it is a steer.
pub fn delivery(message: &UserMessage, continues_steer: bool) -> Option<(bool, Delivery)> {
    let is_steer = matches!(message.input_intent, Intent::Steer | Intent::PromotedQueuedToSteer);
    match message.status {
        ItemStatus::Failed => Some((is_steer, Delivery::Failed)),
        _ if !is_steer => None,
        ItemStatus::Cancelled => Some((true, Delivery::Cancelled)),
        _ if continues_steer => None,
        ItemStatus::Pending => Some((true, Delivery::Unread)),
        _ => Some((true, Delivery::Delivered)),
    }
}
