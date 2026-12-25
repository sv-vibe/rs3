use rs3_wire::generated::{
    DeferredWork, OrchestrationV2Run as Run, OrchestrationV2RunAttempt as Attempt, OrchestrationV2RunAttemptStatus as AttemptStatus,
    OrchestrationV2RunStatus as RunStatus, OrchestrationV2TurnItem as TurnItem, OrchestrationV2TurnItemStatus as ItemStatus,
    OrchestrationV2UserMessageInputIntent as InputIntent, ToolActivitySource, ToolActivitySurface,
};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// The fields every kind of turn item has. Kinds this build does not know never enter the state.
pub trait Item {
    fn id(&self) -> &str;
    fn thread_id(&self) -> &str;
    fn run_id(&self) -> Option<&str>;
    fn node_id(&self) -> Option<&str>;
    fn ordinal(&self) -> i64;
    fn status(&self) -> Option<&ItemStatus>;
    fn deferred_work(&self) -> Option<&DeferredWork>;
    fn set_deferred_work(&mut self, work: Option<DeferredWork>);
    fn message_id(&self) -> Option<&str>;
    fn title(&self) -> Option<&str>;
    fn started_at(&self) -> Option<&str>;
    fn completed_at(&self) -> Option<&str>;
    fn updated_at(&self) -> &str;
    fn parent_id(&self) -> Option<&str>;
    fn provider_turn(&self) -> Option<&str>;
    /// Why a tool that was asked for never ran.
    fn non_execution_kind(&self) -> Option<&str>;
    fn surface(&self) -> Option<&ToolActivitySurface>;
    fn source(&self) -> Option<&ToolActivitySource>;
}

macro_rules! each {
    ($item:expr, $unknown:expr, $body:ident => $value:expr) => {
        each!(@ $item, $unknown, $body => $value, Notification UserMessage AssistantMessage Reasoning ProposedPlan TodoList
            UserInputRequest FileChange CommandExecution FileSearch WebSearch ApprovalRequest Checkpoint RunInterruptRequest
            RunInterruptResult SystemNotice Error Compaction Handoff Fork ThreadCreated SecretRequest LinkRequest FeedbackRequest
            HandoffRequest Subagent DynamicTool)
    };
    (@ $item:expr, $unknown:expr, $body:ident => $value:expr, $($kind:ident)*) => {
        match $item { $(TurnItem::$kind($body) => $value,)* TurnItem::Unknown(_) => $unknown }
    };
}

impl Item for TurnItem {
    fn id(&self) -> &str {
        each!(self, "", item => &item.id)
    }
    fn thread_id(&self) -> &str {
        each!(self, "", item => &item.thread_id)
    }
    fn run_id(&self) -> Option<&str> {
        each!(self, None, item => item.run_id.as_deref())
    }
    fn node_id(&self) -> Option<&str> {
        each!(self, None, item => item.node_id.as_deref())
    }
    fn ordinal(&self) -> i64 {
        each!(self, 0, item => item.ordinal)
    }
    fn status(&self) -> Option<&ItemStatus> {
        each!(self, None, item => Some(&item.status))
    }
    fn deferred_work(&self) -> Option<&DeferredWork> {
        each!(self, None, item => item.deferred_work.as_ref())
    }
    fn set_deferred_work(&mut self, work: Option<DeferredWork>) {
        each!(self, (), item => item.deferred_work = work)
    }
    fn message_id(&self) -> Option<&str> {
        match self {
            TurnItem::UserMessage(item) => Some(&item.message_id),
            TurnItem::AssistantMessage(item) => Some(&item.message_id),
            _ => None,
        }
    }
    fn title(&self) -> Option<&str> {
        each!(self, None, item => item.title.as_deref())
    }
    fn started_at(&self) -> Option<&str> {
        each!(self, None, item => item.started_at.as_deref())
    }
    fn completed_at(&self) -> Option<&str> {
        each!(self, None, item => item.completed_at.as_deref())
    }
    fn updated_at(&self) -> &str {
        each!(self, "", item => &item.updated_at)
    }
    fn parent_id(&self) -> Option<&str> {
        each!(self, None, item => item.parent_item_id.as_deref())
    }
    fn provider_turn(&self) -> Option<&str> {
        each!(self, None, item => item.provider_turn_id.as_deref())
    }
    fn non_execution_kind(&self) -> Option<&str> {
        each!(self, None, item => item.tool_non_execution_kind.as_deref())
    }
    fn surface(&self) -> Option<&ToolActivitySurface> {
        each!(self, None, item => item.tool_surface.as_ref())
    }
    fn source(&self) -> Option<&ToolActivitySource> {
        each!(self, None, item => item.tool_source.as_ref())
    }
}

pub(super) fn is_known(item: &TurnItem) -> bool {
    !matches!(item, TurnItem::Unknown(_))
}

/// A queued message, which stays out of the timeline until its run starts.
pub(super) fn is_queued_message(item: &TurnItem) -> bool {
    matches!(item, TurnItem::UserMessage(message) if message.input_intent == InputIntent::QueuedTurn)
}

/// Which turn items the timeline shows.
pub(super) struct Visibility<'a> {
    rolled_back: HashSet<&'a str>,
    held: HashSet<&'a str>,
    superseded: HashSet<(&'a str, &'a str)>,
    items: &'a [Arc<TurnItem>],
}

impl<'a> Visibility<'a> {
    pub fn new(runs: &'a [Run], attempts: &'a [Attempt], items: &'a [Arc<TurnItem>]) -> Self {
        // A run that started received its queued input, even if recovery cancelled it later.
        let is_held = |run: &Run| run.status == RunStatus::Queued || (run.status == RunStatus::Cancelled && run.started_at.is_none());
        let ids = |keep: &dyn Fn(&Run) -> bool| runs.iter().filter(|run| keep(run)).map(|run| run.id.as_str()).collect();
        Self {
            rolled_back: ids(&|run| run.status == RunStatus::RolledBack),
            held: ids(&is_held),
            superseded: attempts
                .iter()
                .filter(|attempt| attempt.status == AttemptStatus::Superseded)
                .map(|attempt| (attempt.run_id.as_str(), attempt.root_node_id.as_str()))
                .collect(),
            items,
        }
    }

    pub fn shows(&self, item: &TurnItem) -> bool {
        let Some(run) = item.run_id() else { return true };
        if self.rolled_back.contains(run) || (is_queued_message(item) && self.held.contains(run)) {
            return false;
        }
        // A stop is shown only when the user asked for it; a plain steer also ends its attempt.
        !(matches!(item, TurnItem::RunInterruptResult(_))
            && item.node_id().is_some_and(|node| self.superseded.contains(&(run, node)))
            && !self.items.iter().any(|item| {
                matches!(&**item, TurnItem::RunInterruptRequest(request)
                    if request.run_id.as_deref() == Some(run) && request.status != ItemStatus::Cancelled)
            }))
    }
}

/// Later entries win, as in the original's maps.
pub(super) fn last_index<'a>(ids: impl Iterator<Item = &'a str>) -> HashMap<&'a str, usize> {
    ids.enumerate().map(|(index, id)| (id, index)).collect()
}

/// JavaScript's `localeCompare` for the ASCII that ids are made of: punctuation, then digits, then
/// letters without case; case decides only between otherwise equal strings.
pub(super) fn locale_compare(a: &str, b: &str) -> Ordering {
    const PUNCTUATION: &str = " _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
    let weight = |c: char| match PUNCTUATION.find(c) {
        Some(at) => at as u32,
        None => c.to_ascii_lowercase() as u32 + 100,
    };
    let primary = a.chars().map(weight).cmp(b.chars().map(weight));
    // Lowercase first, the reverse of the byte order.
    primary.then_with(|| b.cmp(a))
}
