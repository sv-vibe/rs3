//! One thread's records and its timeline, and what each server event does to them.
use super::{
    changes::{RowChange, splice},
    item::{Item, Visibility, is_known, is_queued_message, last_index, locale_compare},
    thread::ThreadChanges,
};
use rs3_wire::{
    BodySource, append_text, reasoning_preview_matches, restore_snapshot, restore_subagent, restore_turn_item, utf16_len,
    generated::{
        OrchestrationV2AppThread as AppThread, OrchestrationV2Checkpoint as Checkpoint, OrchestrationV2CheckpointScope as CheckpointScope,
        OrchestrationV2ContextHandoff as ContextHandoff, OrchestrationV2ContextTransfer as ContextTransfer,
        OrchestrationV2ConversationMessage as Message, OrchestrationV2DomainEvent as Event,
        OrchestrationV2DomainEventThreadChangedType as ThreadChange, OrchestrationV2ExecutionNode as Node,
        OrchestrationV2PlanArtifact as Plan, OrchestrationV2PlanArtifactProposedPlanStatus as PlanStatus,
        OrchestrationV2ProjectedTurnItem as WireRow, OrchestrationV2ProviderSession as ProviderSession,
        OrchestrationV2ProviderThread as ProviderThread, OrchestrationV2ProviderThreadStatus as ProviderThreadStatus,
        OrchestrationV2ProviderTurn as ProviderTurn, OrchestrationV2Run as Run, OrchestrationV2RunAttempt as Attempt,
        OrchestrationV2RunStatus as RunStatus, OrchestrationV2RuntimeRequest as RuntimeRequest, OrchestrationV2Subagent as Subagent,
        OrchestrationV2ThreadProjection as WireProjection, OrchestrationV2ThreadStreamItemTextDelta as TextDelta,
        OrchestrationV2TurnItem as TurnItem, OrchestrationV2TurnItemCheckpointFile as CheckpointFile,
        OrchestrationV2TurnItemStatus as ItemStatus, ThreadPullRequestLink, Visibility as Origin,
    },
};
use std::sync::{Arc, LazyLock};

/// One row of the timeline.
#[derive(Clone, Debug)]
pub struct Row {
    pub position: i64,
    pub visibility: Origin,
    pub source_thread_id: String,
    pub source_item_id: String,
    pub item: Arc<TurnItem>,
    /// Set on rows that came from a fold of earlier work: the row that owns the fold. It stays
    /// after the last page, when the fold itself has no cursor left.
    pub work_anchor_id: Option<String>,
}

impl Row {
    pub(super) fn is_local(&self, thread_id: &str) -> bool {
        self.visibility == Origin::Local || self.source_thread_id == thread_id
    }
    pub(super) fn key(&self) -> (&str, &str) {
        (&self.source_thread_id, &self.source_item_id)
    }
    /// The same content under the same key. Positions follow from the index.
    pub(super) fn same(&self, other: &Self) -> bool {
        self.key() == other.key()
            && Arc::ptr_eq(&self.item, &other.item)
            && self.visibility == other.visibility
            && self.work_anchor_id == other.work_anchor_id
    }
}

impl From<WireRow> for Row {
    fn from(row: WireRow) -> Self {
        Self {
            position: row.position,
            visibility: row.visibility,
            source_thread_id: row.source_thread_id,
            source_item_id: row.source_item_id,
            item: Arc::new(row.item),
            work_anchor_id: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Projection {
    pub thread: AppThread,
    pub runs: Vec<Run>,
    pub attempts: Vec<Attempt>,
    pub nodes: Vec<Node>,
    pub subagents: Vec<Subagent>,
    pub provider_sessions: Vec<ProviderSession>,
    pub provider_threads: Vec<ProviderThread>,
    pub provider_turns: Vec<ProviderTurn>,
    pub runtime_requests: Vec<RuntimeRequest>,
    pub messages: Vec<Message>,
    pub plans: Vec<Plan>,
    /// Every item held, including hidden ones. A row shows the same allocation.
    pub turn_items: Vec<Arc<TurnItem>>,
    pub checkpoint_scopes: Vec<CheckpointScope>,
    pub checkpoints: Vec<Checkpoint>,
    pub context_handoffs: Vec<ContextHandoff>,
    pub context_transfers: Vec<ContextTransfer>,
    pub rows: Vec<Row>,
    pub updated_at: String,
}

/// Set while the snapshot is a window of a longer history: the newest ordinal seen in it, below
/// which an item the client does not hold is unloaded history rather than news.
pub(super) type Window = Option<Option<i64>>;

impl BodySource for Projection {
    fn message_text(&self, id: &str) -> Option<&str> {
        self.messages.iter().rfind(|message| message.id == id).map(|message| message.text.as_str())
    }
    fn checkpoint_files(&self, id: &str) -> Option<&[CheckpointFile]> {
        self.checkpoints.iter().rfind(|checkpoint| checkpoint.id == id).map(|checkpoint| checkpoint.files.as_slice())
    }
    fn subagent(&self, id: &str) -> Option<&Subagent> {
        self.subagents.iter().rfind(|subagent| subagent.id == id)
    }
}

macro_rules! by_id {
    ($($type:ty)*) => { $(impl ById for $type { fn id(&self) -> &str { &self.id } })* };
}
trait ById {
    fn id(&self) -> &str;
}
by_id!(Run Attempt Node Subagent ProviderSession ProviderThread ProviderTurn RuntimeRequest Message CheckpointScope Checkpoint ContextHandoff ContextTransfer);
impl ById for Plan {
    fn id(&self) -> &str {
        match self {
            Plan::ProposedPlan(plan) => &plan.id,
            Plan::TodoList(plan) => &plan.id,
            Plan::Unknown(_) => "",
        }
    }
}

fn upsert<T: ById>(records: &mut Vec<T>, record: T) {
    match records.iter_mut().find(|held| held.id() == record.id()) {
        Some(held) => *held = record,
        None => records.push(record),
    }
}

/// Stands in for an item while it is edited, so its only reference is the one being edited.
static HOLE: LazyLock<Arc<TurnItem>> = LazyLock::new(|| Arc::new(TurnItem::Unknown(Default::default())));

impl Projection {
    /// `omits_local_visible` is the snapshot's `turn_items_omit_local_visible`.
    pub fn from_wire(mut wire: WireProjection, omits_local_visible: bool) -> Self {
        wire.turn_items.retain(is_known);
        wire.visible_turn_items.retain(|row| is_known(&row.item));
        restore_snapshot(&mut wire, false);
        let mut rows: Vec<Row> = wire.visible_turn_items.into_iter().map(Row::from).collect();
        let mut turn_items: Vec<Arc<TurnItem>> = Vec::new();
        if omits_local_visible {
            turn_items.extend(rows.iter().filter(|row| row.is_local(&wire.thread.id)).map(|row| row.item.clone()));
        }
        turn_items.extend(wire.turn_items.into_iter().map(Arc::new));
        // A plain snapshot repeats each shown item. Keep one copy.
        let held = last_index(turn_items.iter().map(|item| item.id()));
        for row in &mut rows {
            if let Some(item) = held.get(row.item.id()).map(|&index| &turn_items[index])
                && *item == row.item
            {
                row.item = item.clone();
            }
        }
        Self {
            thread: wire.thread,
            runs: wire.runs,
            attempts: wire.attempts,
            nodes: wire.nodes,
            subagents: wire.subagents,
            provider_sessions: wire.provider_sessions,
            provider_threads: wire.provider_threads,
            provider_turns: wire.provider_turns,
            runtime_requests: wire.runtime_requests,
            messages: wire.messages,
            plans: wire.plans,
            turn_items,
            checkpoint_scopes: wire.checkpoint_scopes,
            checkpoints: wire.checkpoints,
            context_handoffs: wire.context_handoffs,
            context_transfers: wire.context_transfers,
            rows,
            updated_at: wire.updated_at,
        }
    }

    /// The plain wire record, for the offline cache.
    pub fn to_wire(&self) -> WireProjection {
        let row = |row: &Row| WireRow {
            position: row.position,
            visibility: row.visibility.clone(),
            source_thread_id: row.source_thread_id.clone(),
            source_item_id: row.source_item_id.clone(),
            item: TurnItem::clone(&row.item),
        };
        WireProjection {
            thread: self.thread.clone(),
            runs: self.runs.clone(),
            attempts: self.attempts.clone(),
            nodes: self.nodes.clone(),
            subagents: self.subagents.clone(),
            provider_sessions: self.provider_sessions.clone(),
            provider_threads: self.provider_threads.clone(),
            provider_turns: self.provider_turns.clone(),
            runtime_requests: self.runtime_requests.clone(),
            messages: self.messages.clone(),
            plans: self.plans.clone(),
            turn_items: self.turn_items.iter().map(|item| TurnItem::clone(item)).collect(),
            checkpoint_scopes: self.checkpoint_scopes.clone(),
            checkpoints: self.checkpoints.clone(),
            context_handoffs: self.context_handoffs.clone(),
            context_transfers: self.context_transfers.clone(),
            visible_turn_items: self.rows.iter().map(row).collect(),
            updated_at: self.updated_at.clone(),
        }
    }

    /// Applies one event. False means it changed nothing here.
    pub(super) fn apply(&mut self, event: Event, window: Window, changes: &mut ThreadChanges) -> bool {
        // Cleanup ends runtime state no work is driving, which is not activity.
        macro_rules! active {
            ($event:ident) => {{
                if $event.thread_id != self.thread.id {
                    return false;
                }
                if $event.cleanup != Some(true) {
                    self.updated_at = $event.occurred_at;
                }
                $event.payload
            }};
        }
        macro_rules! quiet {
            ($event:ident) => {{
                if $event.thread_id != self.thread.id {
                    return false;
                }
                $event.payload
            }};
        }
        match event {
            Event::ThreadCreated(event) => {
                self.thread = active!(event);
                changes.thread = true;
            }
            Event::ThreadChanged(event) => {
                use ThreadChange as Type;
                self.thread = match event.type_ {
                    // Visits, tags and tool switches are not activity.
                    Type::ThreadVisited | Type::ThreadTagsUpdated | Type::ThreadToolOverridesUpdated | Type::ThreadMarkedUnread => quiet!(event),
                    // Reordering and refreshes keep the orchestrator's activity time, as the server does.
                    Type::ThreadActiveReordered | Type::ThreadPullRequestSynced | Type::ThreadIssueSynced => {
                        let thread = quiet!(event);
                        self.updated_at.clone_from(&thread.updated_at);
                        thread
                    }
                    _ => active!(event),
                };
                changes.thread = true;
            }
            Event::ThreadPullRequestLinkUpdated(event) => {
                let link = quiet!(event);
                update_link(&mut self.thread, link);
                changes.thread = true;
            }
            Event::ThreadVisitRecorded(event) => {
                let visit = quiet!(event);
                self.thread.last_visited_at = visit.last_visited_at;
                if visit.opens.is_some() {
                    self.thread.opens = visit.opens;
                }
                changes.thread = true;
            }
            Event::RunCreated(event) => {
                let run = active!(event);
                self.set_run(run, changes);
            }
            Event::RunUpdated(event) => {
                let run = active!(event);
                self.set_run(run, changes);
            }
            Event::RunBackgroundWorkCancelled(event) => {
                let payload = active!(event);
                for run in self.runs.iter_mut().filter(|run| run.id == payload.run_id) {
                    run.restart_cancelled_background_work = Some(payload.restart_cancelled_background_work.clone());
                }
                changes.runs = true;
            }
            Event::RunOutputSubmitted(event) => {
                let payload = active!(event);
                for run in self.runs.iter_mut().filter(|run| run.id == payload.run_id) {
                    run.output = Some(payload.output.clone());
                }
                changes.runs = true;
            }
            Event::RunAttemptCreated(event) => {
                let attempt = active!(event);
                self.set_attempt(attempt, changes);
            }
            Event::RunAttemptUpdated(event) => {
                let attempt = active!(event);
                self.set_attempt(attempt, changes);
            }
            Event::NodeUpdated(event) => {
                upsert(&mut self.nodes, active!(event));
                changes.other = true;
            }
            Event::SubagentUpdated(event) => {
                let mut subagent = active!(event);
                let held = self.subagents.iter().find(|held| held.id == subagent.id);
                restore_subagent(&mut subagent, held);
                upsert(&mut self.subagents, subagent);
                changes.subagents = true;
            }
            Event::ProviderSessionChanged(event) => {
                upsert(&mut self.provider_sessions, quiet!(event));
                changes.other = true;
            }
            Event::ProviderSessionDetached(event) => {
                let payload = quiet!(event);
                self.provider_sessions.retain(|session| session.id != payload.provider_session_id);
                changes.other = true;
            }
            Event::ProviderThreadUpdated(event) => {
                let provider_thread = active!(event);
                // A queued provider thread only reserves a seat for the next run.
                let is_placeholder = provider_thread.status == ProviderThreadStatus::NotLoaded
                    && provider_thread.first_run_ordinal.is_none()
                    && provider_thread.native_thread_ref.is_none()
                    && provider_thread.provider_session_id.is_none();
                if provider_thread.app_thread_id.as_ref() == Some(&self.thread.id) && !is_placeholder {
                    self.thread.active_provider_thread_id = Some(provider_thread.id.clone());
                    changes.thread = true;
                }
                upsert(&mut self.provider_threads, provider_thread);
                changes.other = true;
            }
            Event::ProviderTurnUpdated(event) => {
                let mut turn = active!(event);
                // OpenCode's last report omits the context size when the session compacted after that step.
                let is_final = turn.native_turn_ref.as_ref().is_some_and(|native| native.driver == "opencode")
                    && turn.completed_at.is_some()
                    && turn.turn_token_usage.is_some();
                if turn.token_usage.is_none() && !is_final {
                    turn.token_usage = self.provider_turns.iter().find(|held| held.id == turn.id).and_then(|held| held.token_usage.clone());
                }
                upsert(&mut self.provider_turns, turn);
                changes.other = true;
            }
            Event::RuntimeRequestUpdated(event) => {
                upsert(&mut self.runtime_requests, active!(event));
                changes.requests = true;
            }
            Event::MessageUpdated(event) => {
                upsert(&mut self.messages, active!(event));
                changes.messages = true;
            }
            Event::PlanUpdated(event) => {
                upsert(&mut self.plans, active!(event));
                changes.plans = true;
            }
            Event::TurnItemUpdated(event) => {
                if event.thread_id != self.thread.id || !is_known(&event.payload) {
                    return false;
                }
                let at = (event.cleanup != Some(true)).then_some(event.occurred_at);
                return self.set_item(event.payload, at, window, changes);
            }
            Event::CheckpointScopeCreated(event) => {
                upsert(&mut self.checkpoint_scopes, active!(event));
                changes.other = true;
            }
            Event::CheckpointCaptured(event) => {
                upsert(&mut self.checkpoints, active!(event));
                changes.other = true;
            }
            Event::CheckpointRollbackRequested(event) => {
                let is_cleanup = event.cleanup == Some(true);
                active!(event);
                return !is_cleanup;
            }
            Event::ContextHandoffUpdated(event) => {
                upsert(&mut self.context_handoffs, active!(event));
                changes.other = true;
            }
            Event::ContextTransferCreated(event) => {
                upsert(&mut self.context_transfers, active!(event));
                changes.other = true;
            }
            Event::ContextTransferUpdated(event) => {
                upsert(&mut self.context_transfers, active!(event));
                changes.other = true;
            }
            Event::Unknown(_) => return false,
        }
        true
    }

    fn set_run(&mut self, mut run: Run, changes: &mut ThreadChanges) {
        let known = self.runs.iter().find(|held| held.id == run.id);
        // What a run returned has its own event; an update without it must not take it away.
        if run.output.is_none() {
            run.output = known.and_then(|known| known.output.clone());
        }
        let left_queue = known.is_some_and(|known| known.status == RunStatus::Queued) && run.status != RunStatus::Queued;
        let id = run.id.clone();
        upsert(&mut self.runs, run);
        changes.runs = true;
        self.refresh_rows(left_queue.then_some(Some(&id)), changes);
    }

    fn set_attempt(&mut self, attempt: Attempt, changes: &mut ThreadChanges) {
        upsert(&mut self.attempts, attempt);
        changes.other = true;
        self.refresh_rows(None, changes);
    }

    fn set_item(&mut self, mut item: TurnItem, at: Option<String>, window: Window, changes: &mut ThreadChanges) -> bool {
        restore_turn_item(&mut item, &*self);
        let index = self.turn_items.iter().rposition(|held| held.id() == item.id());
        let previous = index.map(|index| &*self.turn_items[index]);
        if let Some(work) = previous.and_then(|previous| previous.deferred_work()) {
            item.set_deferred_work(Some(work.clone()));
        }
        if let (TurnItem::Reasoning(next), Some(TurnItem::Reasoning(held))) = (&mut item, previous)
            && next.text_omitted == Some(true)
            && held.text_omitted != Some(true)
            && utf16_len(&held.text) > utf16_len(&next.text)
            && reasoning_preview_matches(&next.text, &held.text)
        {
            // Keep the streamed text on screen; the marker still says the full body is on the server.
            next.text.clone_from(&held.text);
        }
        let is_stop = |item: &TurnItem| matches!(item, TurnItem::RunInterruptRequest(_));
        let affects_others = is_stop(&item) || previous.is_some_and(is_stop);
        if index.is_none() && window.is_some_and(|newest| self.is_unloaded(&item, newest)) {
            return false;
        }
        if let Some(at) = at {
            self.updated_at = at;
        }
        let item = Arc::new(item);
        match index {
            Some(index) => self.turn_items[index] = item.clone(),
            None => self.turn_items.push(item.clone()),
        }
        if affects_others {
            self.refresh_rows(None, changes);
        }
        self.show(item, window, changes);
        true
    }

    fn show(&mut self, item: Arc<TurnItem>, window: Window, changes: &mut ThreadChanges) {
        if Visibility::new(&self.runs, &self.attempts, &self.turn_items).shows(&item) {
            self.upsert_row(item, window, changes);
        } else if let Some(index) = self.rows.iter().position(|row| row.source_item_id == item.id()) {
            self.rows.remove(index);
            self.renumber();
            changes.rows.push(RowChange::Replaced { at: index, removed: 1, added: 0 });
        }
    }

    pub(super) fn renumber(&mut self) {
        self.rows.iter_mut().zip(0..).for_each(|(row, position)| row.position = position);
    }

    pub(super) fn set_rows(&mut self, rows: Vec<Row>, changes: &mut ThreadChanges) {
        splice(&self.rows, &rows, |a, b| a.key() == b.key(), Row::same, &mut changes.rows);
        self.rows = rows;
        self.renumber();
    }

    /// Hides rows whose run or attempt no longer shows them. `restore` also brings back queued
    /// messages that were delivered: those of one run, or with `Some(None)` of every run.
    pub(super) fn refresh_rows(&mut self, restore: Option<Option<&str>>, changes: &mut ThreadChanges) {
        let visibility = Visibility::new(&self.runs, &self.attempts, &self.turn_items);
        let mut delivered: Vec<Arc<TurnItem>> = Vec::new();
        if let Some(run) = restore {
            let is_due = |item: &&Arc<TurnItem>| is_queued_message(item) && (run.is_none() || item.run_id() == run) && visibility.shows(item);
            delivered.extend(self.turn_items.iter().filter(is_due).cloned());
        }
        let mut rows = Vec::with_capacity(self.rows.len());
        let mut changed = false;
        for row in &self.rows {
            if row.visibility == Origin::Local {
                if !visibility.shows(&row.item) {
                    changed = true;
                    continue;
                }
                let same = |item: &Arc<TurnItem>| {
                    item.id() == row.source_item_id && item.thread_id() == row.source_thread_id && item.ordinal() == row.item.ordinal()
                };
                if let Some(index) = delivered.iter().position(same) {
                    let item = delivered.remove(index);
                    if !Arc::ptr_eq(&item, &row.item) {
                        changed = true;
                        rows.push(Row { item, ..row.clone() });
                        continue;
                    }
                }
            }
            rows.push(row.clone());
        }
        if changed {
            self.set_rows(rows, changes);
        }
        for item in delivered {
            self.upsert_row(item, None, changes);
        }
    }

    /// Whether an item the client does not hold belongs to history it has not loaded.
    fn is_unloaded(&self, item: &TurnItem, newest: Option<i64>) -> bool {
        let is_unfinished =
            |run: &Run| matches!(run.status, RunStatus::Preparing | RunStatus::Queued | RunStatus::Starting | RunStatus::Running | RunStatus::Waiting);
        // A queued run keeps the ordinal it got when queued, so a later steer can pass it. Items of
        // a run that has not finished are new, whatever their ordinal.
        if let Some(run) = item.run_id()
            && self.runs.iter().any(|held| held.id == run && is_unfinished(held))
        {
            return false;
        }
        if self.rows.iter().any(|row| row.source_item_id == item.id()) {
            return false;
        }
        let local = || self.rows.iter().filter(|row| row.visibility == Origin::Local).map(|row| &row.item);
        if item.run_id().is_some() && local().any(|held| held.run_id() == item.run_id() && held.ordinal() <= item.ordinal()) {
            return false;
        }
        newest.is_some_and(|newest| item.ordinal() <= newest) || local().map(|held| held.ordinal()).min().is_some_and(|oldest| item.ordinal() < oldest)
    }

    fn upsert_row(&mut self, item: Arc<TurnItem>, window: Window, changes: &mut ThreadChanges) {
        let next = Row {
            position: 0,
            visibility: Origin::Local,
            source_thread_id: item.thread_id().to_owned(),
            source_item_id: item.id().to_owned(),
            item: item.clone(),
            work_anchor_id: None,
        };
        // Streamed updates land on the newest rows, so the search starts there. It also learns
        // whether a new item simply goes last.
        let mut goes_last = true;
        let mut index = None;
        for (at, row) in self.rows.iter().enumerate().rev() {
            if row.source_item_id == next.source_item_id {
                index = Some(at);
                break;
            }
            goes_last &= row.position == at as i64 && (row.visibility != Origin::Local || row.item.ordinal() < item.ordinal());
        }
        match index {
            Some(index) => {
                let row = &mut self.rows[index];
                if row.visibility == Origin::Local && row.source_thread_id == next.source_thread_id {
                    if Arc::ptr_eq(&row.item, &item) {
                        return;
                    }
                    if row.item.ordinal() == item.ordinal() {
                        *row = Row { position: row.position, ..next };
                        changes.rows.push(RowChange::Updated(index));
                        return;
                    }
                }
                self.rows.remove(index);
                changes.rows.push(RowChange::Replaced { at: index, removed: 1, added: 0 });
            }
            None if window.is_some_and(|newest| self.is_unloaded(&item, newest)) => return,
            None if goes_last => {
                changes.rows.push(RowChange::Replaced { at: self.rows.len(), removed: 0, added: 1 });
                self.rows.push(Row { position: self.rows.len() as i64, ..next });
                return;
            }
            None => {}
        }
        let is_later = |row: &Row| {
            row.visibility == Origin::Local
                && row.item.ordinal().cmp(&item.ordinal()).then_with(|| locale_compare(row.item.id(), item.id())).is_gt()
        };
        let at = self.rows.iter().position(is_later).unwrap_or(self.rows.len());
        self.rows.insert(at, next);
        self.renumber();
        changes.rows.push(RowChange::Replaced { at, removed: 0, added: 1 });
    }

    /// Appends streamed text to a record and to the item that mirrors it. False leaves everything
    /// alone: the client holds other text than the server assumed.
    pub(super) fn apply_text(&mut self, delta: &TextDelta, window: Window, changes: &mut ThreadChanges) -> bool {
        match delta {
            TextDelta::Message(delta) => {
                let updated_at = delta.updated_at.as_ref().unwrap_or(&delta.occurred_at);
                let Some(index) = self.messages.iter().rposition(|message| message.id == delta.id) else { return false };
                let message = &self.messages[index];
                if !message.streaming || utf16_len(&message.text) as i64 != delta.offset {
                    return false;
                }
                if let Some(id) = &delta.mirror_item_id {
                    let is_mirror = |item: &TurnItem| matches!(item, TurnItem::AssistantMessage(item) if item.message_id == delta.id);
                    let text = ItemText { id, offset: delta.offset, chunk: &delta.chunk, updated_at: delta.mirror_updated_at.as_ref().unwrap_or(updated_at), done: delta.done == Some(true) };
                    if !self.extend_item(text, is_mirror, window, changes) {
                        return false;
                    }
                }
                let message = &mut self.messages[index];
                rs3_wire::push_text(&mut message.text, &delta.chunk);
                message.updated_at.clone_from(updated_at);
                message.streaming = delta.done != Some(true);
                self.updated_at.clone_from(&delta.occurred_at);
                changes.messages = true;
            }
            TextDelta::TurnItem(delta) => {
                let updated_at = delta.updated_at.as_ref().unwrap_or(&delta.occurred_at);
                let text = ItemText { id: &delta.id, offset: delta.offset, chunk: &delta.chunk, updated_at, done: delta.done == Some(true) };
                if !self.extend_item(text, |_| true, window, changes) {
                    return false;
                }
                self.updated_at.clone_from(&delta.occurred_at);
            }
            TextDelta::Plan(delta) => {
                let Some(index) = self.plans.iter().rposition(|plan| plan.id() == delta.id) else { return false };
                let Plan::ProposedPlan(plan) = &self.plans[index] else { return false };
                if !matches!(plan.status, PlanStatus::Draft | PlanStatus::Active) || utf16_len(&plan.markdown) as i64 != delta.offset {
                    return false;
                }
                if let Some(id) = &delta.mirror_item_id {
                    let is_mirror = |item: &TurnItem| matches!(item, TurnItem::ProposedPlan(item) if item.plan_id == delta.id);
                    let text = ItemText { id, offset: delta.offset, chunk: &delta.chunk, updated_at: delta.mirror_updated_at.as_ref().unwrap_or(&delta.occurred_at), done: false };
                    if !self.extend_item(text, is_mirror, window, changes) {
                        return false;
                    }
                }
                if let Plan::ProposedPlan(plan) = &mut self.plans[index] {
                    rs3_wire::push_text(&mut plan.markdown, &delta.chunk);
                }
                self.updated_at.clone_from(&delta.occurred_at);
                changes.plans = true;
            }
            TextDelta::Unknown(_) => return false,
        }
        true
    }

    fn extend_item(&mut self, text: ItemText, is_target: impl Fn(&TurnItem) -> bool, window: Window, changes: &mut ThreadChanges) -> bool {
        let Some(index) = self.turn_items.iter().rposition(|item| item.id() == text.id) else { return false };
        if !is_target(&self.turn_items[index]) {
            return false;
        }
        // Row and record share the item. Taking it out of the row lets the text grow in place.
        let row = self.rows.iter().rposition(|row| row.source_item_id == text.id);
        let shown = row.map(|row| std::mem::replace(&mut self.rows[row].item, HOLE.clone()));
        let ordinal = shown.as_ref().map(|item| item.ordinal());
        let shared = shown.filter(|item| !Arc::ptr_eq(item, &self.turn_items[index]));
        let grew = text.append_to(Arc::make_mut(&mut self.turn_items[index]));
        let item = self.turn_items[index].clone();
        if let Some(at) = row {
            let row = &mut self.rows[at];
            let is_same = row.visibility == Origin::Local && row.source_thread_id == item.thread_id() && ordinal == Some(item.ordinal());
            row.item = if !grew || !is_same { shared.unwrap_or_else(|| item.clone()) } else { item.clone() };
            if !grew {
                return false;
            }
            if is_same {
                changes.rows.push(RowChange::Updated(at));
                return true;
            }
        } else if !grew {
            return false;
        }
        self.show(item, window, changes);
        true
    }
}

struct ItemText<'a> {
    id: &'a str,
    offset: i64,
    chunk: &'a str,
    updated_at: &'a String,
    done: bool,
}

impl ItemText<'_> {
    fn append_to(&self, item: &mut TurnItem) -> bool {
        macro_rules! append {
            ($item:ident, $text:ident) => {{
                let grew = $item.streaming && $item.status == ItemStatus::Running && append_text(&mut $item.$text, self.offset, self.chunk);
                if grew {
                    $item.updated_at.clone_from(self.updated_at);
                    if self.done {
                        $item.status = ItemStatus::Completed;
                        $item.streaming = false;
                        $item.completed_at = Some(self.updated_at.clone());
                    }
                }
                grew
            }};
        }
        match item {
            TurnItem::AssistantMessage(item) => append!(item, text),
            TurnItem::Reasoning(item) => append!(item, text),
            TurnItem::ProposedPlan(item) => append!(item, markdown),
            _ => false,
        }
    }
}

/// Two links to one merge request can be stored; the update stands for both.
fn update_link(thread: &mut AppThread, link: ThreadPullRequestLink) {
    let key = |link: &ThreadPullRequestLink| (link.host.trim().to_lowercase(), link.repository.trim().to_lowercase(), link.number);
    let updated = key(&link);
    let mut link = Some(link);
    let links = thread.pull_requests.take().unwrap_or_default();
    thread.pull_requests = Some(links.into_iter().filter_map(|held| if key(&held) == updated { link.take() } else { Some(held) }).collect());
}
