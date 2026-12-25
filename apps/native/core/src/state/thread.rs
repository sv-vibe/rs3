use super::{
    changes::RowChange,
    history::{self, Fold, History, Page, needs_turn_page},
    item::{Item, is_known},
    messages,
    projection::{Projection, Row, Window},
};
use rs3_wire::{
    generated::{
        DeferredWork, OrchestrationV2Actor as Actor, OrchestrationV2DomainEvent as Event, OrchestrationV2DomainEventThreadChangedType as ThreadChange,
        OrchestrationV2ProjectedTurnItem as WireRow, OrchestrationV2PendingRuntimeRequestSummaryKind as RequestKind, OrchestrationV2RunStatus as RunStatus,
        OrchestrationV2RuntimeRequestStatus as RequestStatus, OrchestrationV2SubscribeThreadInput as SubscribeInput,
        OrchestrationV2ThreadDetailSnapshot as SavedSnapshot, OrchestrationV2ThreadHistoryPage as WirePage,
        OrchestrationV2ThreadStreamItem as StreamItem, OrchestrationV2TurnItem as TurnItem, OrchestrationV2TurnItemStatus as ItemStatus,
        OrchestrationV2ThreadStreamItemTextDelta as TextDelta, OrchestrationV2UserMessageInputIntent as InputIntent,
    },
    restore_history_page, utf16_len,
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ThreadStatus {
    #[default]
    Empty,
    /// Readable, but nothing says it is current.
    Cached,
    Synchronizing,
    Live,
    Deleted,
}

/// What to redraw. `rows` are edits to `Projection::rows`, in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThreadChanges {
    pub rows: Vec<RowChange>,
    pub thread: bool,
    pub runs: bool,
    pub messages: bool,
    pub plans: bool,
    pub requests: bool,
    pub subagents: bool,
    /// Attempts, nodes, provider sessions, threads and turns, checkpoints, handoffs, transfers.
    pub other: bool,
    pub history: bool,
    pub status: bool,
}

impl ThreadChanges {
    fn everything(&mut self) {
        *self = Self { rows: std::mem::take(&mut self.rows), thread: true, runs: true, messages: true, plans: true, requests: true, subagents: true, other: true, history: true, status: true };
    }
}

/// After this many deltas that did not fit, ask for whole records instead.
const MAX_TEXT_RESYNCS: u32 = 2;

/// One open thread. The records, the cursor and the event log it counts in only change together.
#[derive(Clone, Debug)]
pub struct ThreadState {
    thread_id: String,
    projection: Option<Projection>,
    status: ThreadStatus,
    history: History,
    error: Option<String>,
    sequence: i64,
    event_log_id: Option<String>,
    /// False between a failed attempt and the next `subscribe`: late items are not applied, and
    /// the cursor makes the server send them again.
    receiving: bool,
    /// Until the marker arrives, items wait in `held` and then apply together.
    awaiting_marker: bool,
    held: Vec<StreamItem>,
    needs_snapshot: bool,
    /// The thread was left while live, so it stays so until a resume says it is behind.
    is_warm: bool,
    text_resyncs: u32,
    no_deferred_turns: bool,
    /// Grows with each snapshot or deletion, so a history load knows its rows are gone.
    generation: u64,
    changes: ThreadChanges,
}

impl ThreadState {
    pub fn new(thread_id: impl Into<String>) -> Self {
        Self {
            thread_id: thread_id.into(),
            projection: None,
            status: ThreadStatus::Empty,
            history: History::default(),
            error: None,
            sequence: 0,
            event_log_id: None,
            receiving: false,
            awaiting_marker: false,
            held: Vec::new(),
            needs_snapshot: false,
            is_warm: false,
            text_resyncs: 0,
            no_deferred_turns: false,
            generation: 0,
            changes: ThreadChanges::default(),
        }
    }

    /// Opens a thread from the offline cache, to be shown at once and caught up from its cursor.
    pub fn from_saved(thread_id: impl Into<String>, saved: SavedSnapshot) -> Self {
        let mut state = Self::new(thread_id);
        let has_card = |request: &str| {
            saved.projection.turn_items.iter().any(|item| matches!(item, TurnItem::UserInputRequest(card) if card.request_id == request))
        };
        // Old caches can lack a pending question's card, which a replay cannot bring back.
        let is_incomplete = saved.projection.runtime_requests.iter().any(|request| {
            request.kind == RequestKind::UserInput && request.status == RequestStatus::Pending && !has_card(&request.id)
        });
        if is_incomplete {
            return state;
        }
        let is_active = |status: &ItemStatus| matches!(status, ItemStatus::Pending | ItemStatus::Running | ItemStatus::Waiting);
        // The server can settle a subagent without an event, so a resume would leave it running.
        state.needs_snapshot = saved.projection.subagents.iter().any(|subagent| is_active(&subagent.status));
        let mut projection = Projection::from_wire(saved.projection, false);
        projection.refresh_rows(Some(None), &mut state.changes);
        state.history = History::of_snapshot(
            &projection.rows,
            saved.history_cursor.flatten(),
            saved.has_more_history == Some(true),
            saved.latest_local_turn_ordinal.flatten(),
            saved.history_gap_cursor,
        );
        state.sequence = saved.snapshot_sequence;
        state.event_log_id = saved.event_log_id;
        state.projection = Some(projection);
        state.status = ThreadStatus::Cached;
        state
    }

    /// The snapshot to save, or none while a turn runs or older pages are loaded.
    pub fn to_saved(&self) -> Option<SavedSnapshot> {
        let projection = self.projection.as_ref()?;
        let is_running = projection.runs.iter().any(|run| matches!(run.status, RunStatus::Preparing | RunStatus::Starting | RunStatus::Running));
        if self.history.expanded || is_running {
            return None;
        }
        Some(SavedSnapshot {
            snapshot_sequence: self.sequence,
            event_log_id: self.event_log_id.clone(),
            projection: projection.to_wire(),
            history_cursor: Some(self.history.cursor.clone()),
            has_more_history: Some(self.history.has_more),
            latest_local_turn_ordinal: Some(self.history.latest_ordinal),
            history_gap_cursor: self.history.gaps.first().map(|gap| gap.cursor.clone()),
        })
    }

    pub fn projection(&self) -> Option<&Projection> {
        self.projection.as_ref()
    }
    pub fn status(&self) -> ThreadStatus {
        self.status
    }
    pub fn history(&self) -> &History {
        &self.history
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    /// The last server event these records include.
    pub fn sequence(&self) -> i64 {
        self.sequence
    }
    /// Deltas that did not fit so far. From the third on, wait longer before each new attempt.
    pub fn text_resyncs(&self) -> u32 {
        self.text_resyncs
    }
    pub fn take_changes(&mut self) -> ThreadChanges {
        std::mem::take(&mut self.changes)
    }

    fn set_status(&mut self, status: ThreadStatus) {
        self.changes.status |= self.status != status;
        self.status = status;
    }

    fn set_error(&mut self, error: Option<String>) {
        self.changes.status |= self.error != error;
        self.error = error;
    }

    fn status_without_stream(&self) -> ThreadStatus {
        match (&self.projection, self.status) {
            (_, ThreadStatus::Deleted) => ThreadStatus::Deleted,
            (Some(_), _) => ThreadStatus::Cached,
            (None, _) => ThreadStatus::Empty,
        }
    }

    /// Starts an attempt. Items the last one held back are dropped; the cursor replays them. None
    /// for a deleted thread. An import can bring one back under its id: open it as a new state.
    pub fn subscribe(&mut self) -> Option<SubscribeInput> {
        if self.status == ThreadStatus::Deleted {
            return None;
        }
        self.held.clear();
        self.receiving = true;
        self.awaiting_marker = true;
        if !std::mem::take(&mut self.is_warm) {
            self.set_status(ThreadStatus::Synchronizing);
            self.set_error(None);
        }
        let resumes = self.projection.is_some() && !self.needs_snapshot;
        Some(SubscribeInput {
            thread_id: self.thread_id.clone(),
            after_sequence: resumes.then_some(self.sequence),
            // The number counts in this log only. A restored database hands out the same numbers again.
            event_log_id: self.event_log_id.clone().filter(|_| resumes),
            request_completion_marker: Some(true),
            accept_bounded_snapshot: Some(true),
            accept_deferred_work: Some(true),
            accept_deferred_turns: (!self.no_deferred_turns).then_some(true),
            accept_compact_turn_items: Some(true),
            accept_compact_ids: Some(true),
            accept_pruned_off_window_messages: Some(true),
            accept_history_gap: Some(true),
            accept_deduped_bodies: Some(true),
            accept_text_deltas: (self.text_resyncs < MAX_TEXT_RESYNCS).then_some(true),
            accept_compact_item_bodies: Some(true),
        })
    }

    pub fn disconnected(&mut self) {
        self.receiving = false;
        self.held.clear();
        self.awaiting_marker = false;
        self.set_status(self.status_without_stream());
    }

    /// The stream ended with an error the user should see.
    pub fn failed(&mut self, error: String) {
        self.disconnected();
        self.set_error(Some(error));
    }

    /// The stream sent something that could not be read. A replay would fail at the same place, so
    /// the next attempt asks for a snapshot.
    pub fn distrust_cursor(&mut self) {
        self.needs_snapshot = true;
    }

    /// The last view of the thread closed. A live thread shows as live when it opens again.
    pub fn leave(&mut self) {
        self.is_warm = self.status == ThreadStatus::Live;
        self.receiving = false;
        self.held.clear();
        self.awaiting_marker = false;
        self.set_error(None);
        self.history.loading = false;
        self.history.error = None;
        if !self.is_warm {
            self.set_status(self.status_without_stream());
        }
    }

    /// Applies a batch from the stream. True means these records no longer match the server's:
    /// close the stream and `subscribe` again.
    #[must_use]
    pub fn receive(&mut self, items: Vec<StreamItem>) -> bool {
        if !self.receiving {
            return false;
        }
        for item in &items {
            if let StreamItem::Synchronized(marker) = item
                && marker.event_log_id.is_some()
            {
                self.event_log_id.clone_from(&marker.event_log_id);
            }
        }
        let is_complete = items.iter().any(|item| matches!(item, StreamItem::Synchronized(_)));
        self.held.extend(items);
        if self.held.is_empty() {
            return false;
        }
        if !is_complete && self.awaiting_marker {
            if self.status == ThreadStatus::Live {
                self.set_status(ThreadStatus::Synchronizing);
            }
            return false;
        }
        let held = std::mem::take(&mut self.held);
        for item in held {
            if !self.apply(item) {
                self.text_resyncs += 1;
                self.needs_snapshot = true;
                self.receiving = false;
                self.awaiting_marker = true;
                if self.status == ThreadStatus::Live {
                    self.set_status(ThreadStatus::Synchronizing);
                }
                return true;
            }
        }
        false
    }

    /// False means a text delta did not fit. The cursor then still names the event before it.
    fn apply(&mut self, item: StreamItem) -> bool {
        let sequence = match &item {
            StreamItem::Event(event) => event.sequence,
            StreamItem::TextDelta(delta) => match delta.as_ref() {
                TextDelta::Message(delta) => delta.sequence,
                TextDelta::TurnItem(delta) => delta.sequence,
                TextDelta::Plan(delta) => delta.sequence,
                TextDelta::Unknown(_) => return false,
            },
            _ => i64::MAX,
        };
        if sequence <= self.sequence {
            return true;
        }
        let window = self.window();
        match item {
            StreamItem::Synchronized(_) => {
                self.awaiting_marker = false;
                if self.projection.is_some() && self.status != ThreadStatus::Deleted && self.error.is_none() {
                    self.set_status(ThreadStatus::Live);
                }
                return true;
            }
            StreamItem::Snapshot(snapshot) => {
                let projection = Projection::from_wire(snapshot.projection, snapshot.turn_items_omit_local_visible == Some(true));
                let history = History::of_snapshot(
                    &projection.rows,
                    snapshot.history_cursor.flatten(),
                    snapshot.has_more_history == Some(true),
                    snapshot.latest_local_turn_ordinal.flatten(),
                    snapshot.history_gap_cursor,
                );
                self.replace(Some(projection), history);
                self.needs_snapshot = false;
                self.sequence = snapshot.snapshot_sequence;
                self.set_status(match self.error {
                    Some(_) => ThreadStatus::Cached,
                    None => self.streaming_status(),
                });
                return true;
            }
            StreamItem::TextDelta(delta) => {
                if self.status != ThreadStatus::Deleted {
                    let Some(projection) = &mut self.projection else { return false };
                    if !projection.apply_text(&delta, window, &mut self.changes) {
                        return false;
                    }
                    self.applied();
                }
            }
            StreamItem::Event(event) => self.apply_event(event.event, window),
            StreamItem::Unknown(_) => return true,
        }
        self.sequence = sequence;
        true
    }

    fn apply_event(&mut self, event: Event, window: Window) {
        if self.status == ThreadStatus::Deleted {
            return;
        }
        if matches!(&event, Event::ThreadChanged(event) if event.type_ == ThreadChange::ThreadDeleted) {
            self.replace(None, History::default());
            self.awaiting_marker = false;
            self.set_error(None);
            self.set_status(ThreadStatus::Deleted);
            return;
        }
        let Some(projection) = &mut self.projection else { return };
        let ordinal = match &event {
            Event::TurnItemUpdated(event) if window.is_some() && is_known(&event.payload) => Some(event.payload.ordinal()),
            _ => None,
        };
        if projection.apply(event, window, &mut self.changes) {
            self.history.latest_ordinal = self.history.latest_ordinal.max(ordinal);
            self.applied();
        }
    }

    fn applied(&mut self) {
        self.set_error(None);
        self.set_status(self.streaming_status());
    }

    fn streaming_status(&self) -> ThreadStatus {
        if self.awaiting_marker { ThreadStatus::Synchronizing } else { ThreadStatus::Live }
    }

    fn window(&self) -> Window {
        self.history.is_partial().then_some(self.history.latest_ordinal)
    }

    fn replace(&mut self, projection: Option<Projection>, history: History) {
        let rows = |projection: &Option<Projection>| projection.as_ref().map_or(0, |projection| projection.rows.len());
        self.changes.rows.push(RowChange::Replaced { at: 0, removed: rows(&self.projection), added: rows(&projection) });
        self.changes.everything();
        self.projection = projection;
        self.history = history;
        self.generation += 1;
    }
}

/// Which older rows to load.
#[derive(Clone, Debug, PartialEq)]
pub enum LoadTarget {
    /// The rows before the timeline, back to the start of a turn.
    Earlier,
    /// Every row back to the first one.
    Start,
    /// The gap above this row.
    Gap(String),
    /// The work folded into this row.
    Work(String),
    /// Everything back to this item or message. With `detach`, a far target comes as the page
    /// around it and leaves a gap. `run_id` narrows the search in folded turns.
    Entry { id: String, run_id: Option<String>, detach: bool },
}

/// A request to `GET /api/orchestration/threads/{id}/history`.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryRequest {
    pub cursor: String,
    pub through_entry_id: Option<String>,
    pub through_start: bool,
    pub is_work: bool,
    pub detach: bool,
    pub defer_turns: bool,
}

impl HistoryRequest {
    pub fn query(&self) -> Vec<(&'static str, &str)> {
        let mut query = vec![("cursor", self.cursor.as_str()), ("dedupeBodies", "1"), ("compactIds", "1"), ("compactItemBodies", "1")];
        let mut flag = |name, on: bool| if on { query.push((name, "1")) };
        flag("deferWork", !self.is_work);
        flag("deferTurns", !self.is_work && self.defer_turns);
        flag("detach", self.detach);
        flag("throughStart", self.through_start);
        if self.is_work {
            query.push(("view", "work"));
        }
        if let Some(entry) = &self.through_entry_id {
            query.push(("throughEntryId", entry));
        }
        query
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum LoadEnd {
    Loaded,
    /// There was nothing to load, or a new snapshot replaced what the load was for.
    Nothing,
    /// Another load of the timeline is running.
    Busy,
    Failed(&'static str),
    /// The server does not support folded turns: `subscribe` again, without them.
    Resubscribe,
}

/// A load in progress. Fetch `request`, pass the page to `ThreadState::add_page`, and repeat until
/// it returns how the load ended.
#[derive(Clone, Debug)]
pub struct HistoryLoad {
    pub request: HistoryRequest,
    target: LoadTarget,
    /// The cursor the timeline holds for what this load fills; none when only folds are searched.
    cursor: Option<String>,
    /// The gap being filled ends below this ordinal.
    gap_start: Option<i64>,
    from_gap: bool,
    needs_turn_page: bool,
    /// Pages of a jump, applied together so the timeline moves once.
    pages: Vec<WirePage>,
    /// Folded turns to search before older history, and whether more of them are left unsearched.
    folds: Vec<String>,
    leaves_folds: bool,
    opened_fold: bool,
    fold: Option<Box<HistoryLoad>>,
    generation: u64,
    budget: Budget,
}

/// Bounds on the pages one "load earlier" may take while it looks for the start of a turn.
#[derive(Clone, Copy, Debug, Default)]
struct Budget {
    pages: usize,
    items: usize,
    bytes: usize,
}

const HISTORY_CHANGED: &str = "Work history changed. Retry loading it.";
/// Without a run to look in, a jump opens this many folded turns at a time, newest first.
const MAX_FOLDS_PER_JUMP: usize = 2;

impl LoadTarget {
    fn work(&self) -> Option<&str> {
        match self {
            Self::Work(anchor) => Some(anchor),
            _ => None,
        }
    }
    fn entry(&self) -> Option<&str> {
        match self {
            Self::Entry { id, .. } => Some(id),
            _ => None,
        }
    }
    fn reaches(&self, item: &TurnItem) -> bool {
        self.entry().is_some_and(|entry| item.id() == entry || item.message_id() == Some(entry))
    }
}

impl ThreadState {
    /// Starts loading older rows.
    pub fn load_history(&mut self, target: LoadTarget) -> Result<HistoryLoad, LoadEnd> {
        let Some(projection) = self.projection.as_ref().filter(|_| self.status != ThreadStatus::Deleted) else { return Err(LoadEnd::Nothing) };
        let work = target.work().and_then(|anchor| self.folded_work(anchor));
        let detaches = matches!(target, LoadTarget::Entry { detach: true, .. });
        let gap = match &target {
            LoadTarget::Gap(seam) => self.history.gaps.iter().find(|gap| gap.seam.item_id == *seam),
            // Every missing row is older than the lowest gap, so a jump starts from there.
            _ if detaches => self.history.gaps.last(),
            _ => None,
        };
        let from_gap = gap.is_some() || matches!(target, LoadTarget::Gap(_));
        let cursor = match &target {
            LoadTarget::Work(_) => work.map(|work| work.cursor.clone()),
            _ if from_gap => gap.map(|gap| gap.cursor.clone()),
            _ => self.history.cursor.clone(),
        };
        let is_folded_turn = |row: &&Row| row.item.deferred_work().is_some_and(|work| work.deferred_turn == Some(true));
        let mut folds: Vec<String> = match &target {
            LoadTarget::Entry { run_id, .. } if !projection.rows.iter().any(|row| target.reaches(&row.item)) => projection
                .rows
                .iter()
                .filter(is_folded_turn)
                .filter(|row| run_id.is_none() || row.item.run_id() == run_id.as_deref())
                .map(|row| row.source_item_id.clone())
                .rev()
                .collect(),
            _ => Vec::new(),
        };
        let leaves_folds = matches!(target, LoadTarget::Entry { run_id: None, .. }) && folds.len() > MAX_FOLDS_PER_JUMP;
        if leaves_folds {
            folds.truncate(MAX_FOLDS_PER_JUMP);
        }
        let has_older = cursor.is_some() && (target.work().is_some() || from_gap || self.history.has_more);
        if !has_older && folds.is_empty() {
            return Err(LoadEnd::Nothing);
        }
        if target.work().is_none() && self.history.loading {
            return Err(LoadEnd::Busy);
        }
        let mut load = HistoryLoad {
            request: self.first_request(&target, cursor.as_deref()),
            needs_turn_page: work.is_some_and(needs_turn_page),
            gap_start: gap.map(|gap| gap.after_ordinal),
            from_gap,
            cursor,
            target,
            pages: Vec::new(),
            folds,
            leaves_folds,
            opened_fold: false,
            fold: None,
            generation: self.generation,
            budget: Budget::default(),
        };
        self.set_loading(&load, true);
        match self.search_folds(&mut load) {
            Some(end) => Err(end),
            None => Ok(load),
        }
    }

    /// Applies the page `load.request` asked for. None means: fetch `load.request` again, it has moved on.
    pub fn add_page(&mut self, load: &mut HistoryLoad, mut page: WirePage) -> Option<LoadEnd> {
        if let Some(fold) = &mut load.fold {
            let end = self.add_page(fold, page);
            load.request = fold.request.clone();
            match end? {
                LoadEnd::Loaded => load.opened_fold = true,
                LoadEnd::Failed(message) => return Some(self.fail_load(load, message)),
                LoadEnd::Resubscribe => return Some(LoadEnd::Resubscribe),
                LoadEnd::Nothing | LoadEnd::Busy => {}
            }
            load.fold = None;
            if !self.is_current(load) {
                return Some(if load.opened_fold { LoadEnd::Loaded } else { self.stale(load) });
            }
            return self.search_folds(load);
        }
        let is_work = load.target.work().is_some();
        if is_work && load.needs_turn_page && page.deferred_turn != Some(true) {
            self.no_deferred_turns = true;
            self.needs_snapshot = true;
            return Some(LoadEnd::Resubscribe);
        }
        page.items.retain(|row| is_known(&row.item));
        restore_history_page(&mut page);
        let is_jump = load.target.entry().is_some();
        let is_start = load.target == LoadTarget::Start;
        let closes_gap = load.gap_start.is_some_and(|start| {
            page.items.iter().any(|row| !matches!(row.item, TurnItem::RunInterruptRequest(_)) && row.item.ordinal() <= start)
        });
        let budget = if is_work || is_jump || is_start || closes_gap { None } else { load.budget.after(&page) };
        let continues = if is_work {
            page.next_cursor.is_some()
        } else {
            page.detached != Some(true)
                && page.has_more_history
                && (is_start || if is_jump { !page.items.iter().any(|row| load.target.reaches(&row.item)) } else { budget.is_some() })
        };
        if continues && page.next_cursor.as_ref().is_none_or(|next| *next == load.request.cursor) {
            return Some(self.fail_load(load, if is_work { "Work history did not advance." } else { "History did not advance." }));
        }
        let next = page.next_cursor.clone().filter(|_| continues);
        load.pages.push(page);
        if let Some(next) = next.clone().filter(|_| is_jump || is_start) {
            load.request.through_start = false;
            load.request.cursor = next;
            return None;
        }
        if !self.is_current(load) {
            return Some(self.stale(load));
        }
        self.join_pages(load, next.is_some());
        let Some(next) = next else { return Some(LoadEnd::Loaded) };
        load.budget = budget.unwrap_or(load.budget);
        load.cursor = Some(next.clone());
        load.request.cursor = next;
        None
    }

    /// The request failed. The rows stay as they are and the load can start again.
    pub fn fail_load(&mut self, load: &HistoryLoad, message: &'static str) -> LoadEnd {
        if !self.is_current(load) {
            return self.stale(load);
        }
        if load.target.work().is_none() {
            self.history.loading = false;
            self.history.error = Some(message.to_owned());
            self.changes.history = true;
        }
        LoadEnd::Failed(message)
    }

    /// The load stops without a result, as when its view closes.
    pub fn cancel_load(&mut self, load: &HistoryLoad) {
        self.set_loading(load, false);
    }

    fn folded_work(&self, anchor: &str) -> Option<&DeferredWork> {
        self.projection.as_ref()?.rows.iter().find(|row| row.source_item_id == anchor)?.item.deferred_work()
    }

    fn is_current(&self, load: &HistoryLoad) -> bool {
        self.generation == load.generation
            && match (&load.target, &load.cursor) {
                (LoadTarget::Work(anchor), Some(cursor)) => self.folded_work(anchor).is_some_and(|work| work.cursor == *cursor),
                (LoadTarget::Work(_), None) => false,
                (_, Some(cursor)) => self.history.holds(cursor),
                (_, None) => self.history.cursor.is_none(),
            }
    }

    fn stale(&self, load: &HistoryLoad) -> LoadEnd {
        match load.target.work() {
            Some(anchor) if self.folded_work(anchor).is_some() => LoadEnd::Failed(HISTORY_CHANGED),
            _ => LoadEnd::Nothing,
        }
    }

    fn set_loading(&mut self, load: &HistoryLoad, loading: bool) {
        if load.target.work().is_none() && self.is_current(load) && self.history.loading != loading {
            self.history.loading = loading;
            self.history.error = self.history.error.take().filter(|_| !loading);
            self.changes.history = true;
        }
    }

    fn shows_target(&self, load: &HistoryLoad) -> bool {
        self.projection.as_ref().is_some_and(|projection| projection.rows.iter().any(|row| load.target.reaches(&row.item)))
    }

    /// Opens the folds a jump has to search, one after the other. None means there is a page to fetch.
    fn search_folds(&mut self, load: &mut HistoryLoad) -> Option<LoadEnd> {
        let had_folds = !load.folds.is_empty() || load.opened_fold || load.fold.is_some();
        while !load.folds.is_empty() {
            if self.shows_target(load) {
                self.set_loading(load, false);
                return Some(LoadEnd::Loaded);
            }
            let anchor = load.folds.remove(0);
            if let Ok(fold) = self.load_history(LoadTarget::Work(anchor)) {
                load.request = fold.request.clone();
                load.fold = Some(Box::new(fold));
                return None;
            }
        }
        let end = if !had_folds {
            None
        } else if self.shows_target(load) || (load.leaves_folds && load.opened_fold) {
            Some(LoadEnd::Loaded)
        } else if load.cursor.is_none() || !(load.from_gap || self.history.has_more) {
            Some(LoadEnd::Nothing)
        } else {
            None
        };
        if end.is_some() {
            self.set_loading(load, false);
        } else {
            load.request = self.first_request(&load.target, load.cursor.as_deref());
        }
        end
    }

    fn first_request(&self, target: &LoadTarget, cursor: Option<&str>) -> HistoryRequest {
        HistoryRequest {
            cursor: cursor.unwrap_or_default().to_owned(),
            through_entry_id: target.work().or(target.entry()).map(str::to_owned),
            through_start: *target == LoadTarget::Start,
            is_work: target.work().is_some(),
            detach: matches!(target, LoadTarget::Entry { detach: true, .. } | LoadTarget::Start),
            defer_turns: !self.no_deferred_turns,
        }
    }

    fn join_pages(&mut self, load: &mut HistoryLoad, continues: bool) {
        let Some(projection) = &mut self.projection else { return };
        let mut request_cursor = load.cursor.clone().unwrap_or_default();
        for page in load.pages.drain(..) {
            let deferred_turn = page.deferred_turn == Some(true);
            let (subagents, messages) = (page.subagents, page.messages);
            let page = Page {
                rows: page.items.into_iter().map(Row::from).collect(),
                next_cursor: page.next_cursor,
                has_more: page.has_more_history,
                detached: page.detached == Some(true),
            };
            let is_placed = load.from_gap || page.detached;
            let fold = load.target.work().map(|anchor_id| Fold { anchor_id, next_cursor: page.next_cursor.clone(), deferred_turn });
            if fold.is_some() {
                self.history.expanded = true;
            } else {
                if is_placed {
                    self.history.add_range(&projection.rows, &page, &request_cursor);
                } else {
                    self.history.add_page(&page);
                }
                self.history.loading = continues;
            }
            history::merge(projection, &page.rows, fold, is_placed, &mut self.changes);
            let held = projection.subagents.len();
            let mut subagents = subagents.unwrap_or_default();
            subagents.retain(|older| !projection.subagents.iter().any(|held| held.id == older.id));
            projection.subagents.splice(0..0, subagents);
            self.changes.subagents |= projection.subagents.len() != held;
            self.changes.messages |= messages::merge_older(projection, messages.unwrap_or_default());
            self.changes.messages |= messages::restore_from_items(projection, &page.rows);
            request_cursor = page.next_cursor.unwrap_or(request_cursor);
        }
        self.changes.history = true;
        if load.target.work().is_none() && self.awaiting_marker {
            self.set_status(ThreadStatus::Synchronizing);
        }
    }
}

impl Budget {
    /// The budget after `page`, or none when the load should stop there.
    fn after(self, page: &WirePage) -> Option<Self> {
        if page.detached == Some(true) || !page.has_more_history {
            return None;
        }
        // A steer joins a running turn; any other message, or a notification, opens one.
        let is_turn_start = |row: &WireRow| match &row.item {
            TurnItem::Notification(_) => true,
            TurnItem::UserMessage(item) => {
                item.created_by == Actor::User || !matches!(item.input_intent, InputIntent::Steer | InputIntent::PromotedQueuedToSteer)
            }
            _ => false,
        };
        if page.has_earlier_user_message != Some(true) && page.items.iter().any(is_turn_start) {
            return None;
        }
        let next = Self {
            pages: self.pages + 1,
            items: self.items + page.items.len(),
            bytes: self.bytes + serde_json::to_string(&page.items).map_or(usize::MAX / 2, |json| utf16_len(&json)),
        };
        (next.pages < 16 && next.items < 4_000 && next.bytes < 8 << 20).then_some(next)
    }
}
