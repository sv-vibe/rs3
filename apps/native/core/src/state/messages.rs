//! Puts messages of older turns between the ones a thread already holds.
use super::{
    item::Item,
    projection::{Projection, Row},
};
use rs3_wire::generated::{
    LatestVisibleMessageRole as Role, OrchestrationV2Actor as Actor, OrchestrationV2ConversationMessage as Message,
    OrchestrationV2CreationSource as CreationSource, OrchestrationV2RunStatus as RunStatus, OrchestrationV2TurnItem as TurnItem,
};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

struct Order {
    rolled_back: HashSet<String>,
    ordinals: HashMap<String, i64>,
    run_ordinals: HashMap<String, i64>,
    unstarted_runs: HashSet<String>,
    unstarted_messages: HashSet<String>,
}

impl Order {
    fn new(projection: &Projection) -> Self {
        let runs = &projection.runs;
        let unstarted = || runs.iter().filter(|run| run.status == RunStatus::Queued || (run.started_at.is_none() && run.status != RunStatus::RolledBack));
        Self {
            rolled_back: runs.iter().filter(|run| run.status == RunStatus::RolledBack).map(|run| run.id.clone()).collect(),
            ordinals: HashMap::new(),
            run_ordinals: runs.iter().map(|run| (run.id.clone(), run.ordinal)).collect(),
            unstarted_runs: unstarted().map(|run| run.id.clone()).collect(),
            unstarted_messages: unstarted().map(|run| run.user_message_id.clone()).collect(),
        }
    }

    fn is_rolled_back(&self, run: Option<&str>) -> bool {
        run.is_some_and(|run| self.rolled_back.contains(run))
    }

    /// A message can have several items; it sits where the first one is.
    fn record(&mut self, item: &TurnItem) {
        let Some(id) = item.message_id() else { return };
        let ordinal = item.ordinal();
        self.ordinals.entry(id.to_owned()).and_modify(|held| *held = ordinal.min(*held)).or_insert(ordinal);
    }

    fn is_unstarted(&self, message: &Message) -> bool {
        self.unstarted_messages.contains(&message.id) || message.run_id.as_ref().is_some_and(|run| self.unstarted_runs.contains(run))
    }

    fn compare_runs(&self, a: &Message, b: &Message) -> Option<Ordering> {
        let ordinal = |message: &Message| message.run_id.as_ref().and_then(|run| self.run_ordinals.get(run));
        Some(ordinal(a)?.cmp(ordinal(b)?)).filter(|order| order.is_ne())
    }
}

// Timestamps all have the form `toISOString` gives, so they order as text.
fn compare_ages(a: &Message, b: &Message) -> Ordering {
    a.created_at.cmp(&b.created_at)
}

fn compare_placed((a, a_at): &(Message, i64), (b, b_at): &(Message, i64)) -> Ordering {
    a_at.cmp(b_at).then_with(|| compare_ages(a, b)).then_with(|| a.id.cmp(&b.id))
}

/// Merges `added`, already in order, into `held`. `goes_before` decides for a held message whose
/// place in the timeline is unknown.
fn weave(held: &mut Vec<Message>, first: Vec<Message>, mut added: Vec<(Message, i64)>, order: &Order, goes_before: impl Fn(&Message, &Message) -> bool) {
    added.sort_by(compare_placed);
    let mut merged = Vec::with_capacity(held.len() + first.len() + added.len());
    merged.extend(first);
    let mut added = added.into_iter().peekable();
    for message in held.drain(..) {
        let at = order.ordinals.get(&message.id);
        while let Some((candidate, _)) = added.next_if(|(candidate, ordinal)| match at {
            Some(at) => ordinal.cmp(at).then_with(|| compare_ages(candidate, &message)).then_with(|| candidate.id.cmp(&message.id)).is_lt(),
            None => goes_before(candidate, &message),
        }) {
            merged.push(candidate);
        }
        merged.push(message);
    }
    merged.extend(added.map(|(message, _)| message));
    *held = merged;
}

/// Adds the message records of an older page. A record already held is newer and stays.
pub(super) fn merge_older(projection: &mut Projection, older: Vec<Message>) -> bool {
    let mut order = Order::new(projection);
    let mut held: HashSet<String> = projection.messages.iter().map(|message| message.id.clone()).collect();
    let added: Vec<Message> =
        older.into_iter().filter(|message| !order.is_rolled_back(message.run_id.as_deref()) && held.insert(message.id.clone())).collect();
    if added.is_empty() {
        return false;
    }
    projection.rows.iter().for_each(|row| order.record(&row.item));
    for item in &projection.turn_items {
        if !order.is_rolled_back(item.run_id()) {
            order.record(item);
        }
    }
    let (mut placed, mut unplaced) = (Vec::new(), Vec::new());
    for message in added {
        match order.ordinals.get(&message.id) {
            Some(&ordinal) => placed.push((message, ordinal)),
            None => unplaced.push(message),
        }
    }
    weave(&mut projection.messages, unplaced, placed, &order, |candidate, held| {
        let is_script = |message: &Message| message.workflow_script == Some(true);
        match (is_script(candidate), is_script(held)) {
            (false, true) => return false,
            (true, false) => return true,
            _ => {}
        }
        order.is_unstarted(held) || order.compare_runs(candidate, held).unwrap_or_else(|| compare_ages(candidate, held)).is_le()
    });
    true
}

/// A snapshot leaves out old messages whose items a page brings back. Rebuilds those records.
pub(super) fn restore_from_items(projection: &mut Projection, older: &[Row]) -> bool {
    let mut order = Order::new(projection);
    let mut held: HashSet<String> = projection.messages.iter().map(|message| message.id.clone()).collect();
    let in_thread = |row: &&Row| row.is_local(&projection.thread.id) && !order.is_rolled_back(row.item.run_id());
    let restored: Vec<(Message, i64)> = older
        .iter()
        .filter(in_thread)
        .filter_map(|row| Some((from_item(&row.item)?, row.item.ordinal())))
        .filter(|(message, _)| held.insert(message.id.clone()))
        .collect();
    if restored.is_empty() {
        return false;
    }
    let rows: Vec<&Row> = projection.rows.iter().chain(older).filter(|row| in_thread(row)).collect();
    let items: Vec<_> = projection.turn_items.iter().filter(|item| !order.is_rolled_back(item.run_id())).collect();
    rows.into_iter().for_each(|row| order.record(&row.item));
    items.into_iter().for_each(|item| order.record(item));
    weave(&mut projection.messages, Vec::new(), restored, &order, |candidate, held| {
        if order.is_unstarted(held) && !order.is_unstarted(candidate) {
            return true;
        }
        if let Some(order) = order.compare_runs(candidate, held).or_else(|| Some(compare_ages(candidate, held)).filter(|order| order.is_ne())) {
            return order.is_lt();
        }
        let answers_held = held.run_id.is_some() && held.run_id == candidate.run_id && held.role == Role::User && candidate.role == Role::Assistant;
        held.workflow_script != Some(true) && !answers_held
    });
    true
}

fn from_item(item: &TurnItem) -> Option<Message> {
    match item {
        TurnItem::UserMessage(item) if item.text_omitted != Some(true) => Some(Message {
            asking_provider_thread_id: None,
            attachments: item.attachments.clone(),
            context: item.context.clone(),
            created_at: item.started_at.as_ref().unwrap_or(&item.updated_at).clone(),
            created_by: item.created_by.clone(),
            creation_source: item.creation_source.clone(),
            delegated_completion: None,
            follows_thread_selection: None,
            id: item.message_id.clone(),
            idle_compaction: item.idle_compaction.clone(),
            linked_sender: item.linked_sender.clone(),
            media_sizes: None,
            node_id: item.node_id.clone(),
            notification: None,
            role: Role::User,
            run_id: item.run_id.clone(),
            scheduled_task_id: item.scheduled_task_id.clone(),
            sender_thread_id: item.sender_thread_id.clone(),
            streaming: false,
            text: item.text.clone(),
            thread_id: item.thread_id.clone(),
            updated_at: item.updated_at.clone(),
            workflow_script: item.workflow_script,
        }),
        TurnItem::AssistantMessage(item) if item.text_omitted != Some(true) => Some(Message {
            asking_provider_thread_id: None,
            attachments: item.attachments.clone().unwrap_or_default(),
            context: None,
            created_at: item.started_at.as_ref().unwrap_or(&item.updated_at).clone(),
            created_by: Actor::Agent,
            creation_source: CreationSource::Provider,
            delegated_completion: None,
            follows_thread_selection: None,
            id: item.message_id.clone(),
            idle_compaction: None,
            linked_sender: None,
            media_sizes: item.media_sizes.clone(),
            node_id: item.node_id.clone(),
            notification: None,
            role: Role::Assistant,
            run_id: item.run_id.clone(),
            scheduled_task_id: None,
            sender_thread_id: None,
            streaming: item.streaming,
            text: item.text.clone(),
            thread_id: item.thread_id.clone(),
            updated_at: item.updated_at.clone(),
            workflow_script: None,
        }),
        _ => None,
    }
}
