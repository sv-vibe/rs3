//! Follows one open thread: the live stream, older pages and the offline copy. Runs off the UI
//! thread and tells the views only which items changed.
use super::{Remote, Update, blocking, lines, rows};
use crate::{model::{Details, Edit, Item}, timeline::item::{Fold, Kind}};
use futures::FutureExt as _;
use gpui_kit::SharedString;
use rs3_core::{
    net::{CallError, State},
    state::{HistoryLoad, LoadEnd, LoadTarget, RowChange, ThreadState, ThreadStatus, worklog::{self, Entries, Folds, Line}},
    store::Cursor,
};
use rs3_wire::{
    generated::{OrchestrationV2SubscribeThreadInput as Input, OrchestrationV2ThreadHistoryPage as Page, OrchestrationV2TurnItem as TurnItem},
    methods::{OrchestrationGetTurnItem, OrchestrationSubscribeThread},
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    future::pending,
    hash::{DefaultHasher, Hash as _, Hasher as _},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
    time::{Instant, sleep, sleep_until},
};

const FORMAT: u32 = 1;
const SAVE_AFTER: Duration = Duration::from_secs(3);
/// Items handled together, so a burst redraws once.
const BATCH: usize = 256;
const NOT_LOADED: &str = "Earlier turns could not be loaded.";

pub enum Op {
    Load(LoadTarget),
    /// Fetch the body a step was sent without.
    Body { thread: String, item: String },
}

/// How much of a streaming reply the views have, and how that ends.
struct Streamed {
    /// Its place among the items.
    at: usize,
    length: usize,
    ending: String,
}

/// An opened thread, kept for a while after it is left.
pub struct Kept {
    epoch: u64,
    /// The task that may change it; an older one that is still ending must not.
    pub(super) owner: u64,
    pub state: ThreadState,
    setup: Option<rs3_wire::generated::WorktreeSetupSnapshot>,
    entries: Entries,
    lines: Vec<Line>,
    /// What the views were told: each item's name and content.
    sent: Vec<(SharedString, u64)>,
    streamed: HashMap<usize, Streamed>,
    folds: Folds,
    /// Steps the reader opened.
    opened: HashSet<String>,
    /// Bodies the server had left out. None: asked for.
    bodies: HashMap<String, Result<Option<Arc<TurnItem>>, SharedString>>,
    /// Anchors of folded work, and whether loading them failed.
    loads: HashMap<String, bool>,
    /// Something outside the records changed, such as a fold.
    stale: bool,
    details: Details,
    saved: i64,
    syncs: u64,
    /// The connection as the last task that followed the thread saw it.
    seen: Option<watch::Receiver<State>>,
}

impl Kept {
    pub fn records(&self) -> Option<&rs3_core::state::Projection> {
        self.state.projection()
    }

    pub fn new(thread: &str, epoch: u64) -> Self {
        Self {
            epoch,
            owner: 0,
            state: ThreadState::new(thread),
            setup: None,
            entries: Entries::default(),
            lines: vec![],
            sent: vec![],
            streamed: HashMap::new(),
            folds: Folds::default(),
            opened: HashSet::new(),
            bodies: HashMap::new(),
            loads: HashMap::new(),
            stale: true,
            details: Details::default(),
            saved: 0,
            syncs: 0,
            seen: None,
        }
    }

    /// The approvals it waits on that can still be answered.
    pub fn approvals(&self) -> impl Iterator<Item = &gpui_kit::SharedString> {
        self.details.requests.approvals.iter().filter(|approval| approval.live).map(|approval| &approval.request)
    }

    pub fn set_visibility(&mut self, visibility: worklog::ToolCallVisibility) {
        self.stale |= self.folds.visibility != visibility;
        self.folds.visibility = visibility;
    }

    fn edits(&mut self, remote: &Remote) -> Vec<Edit> {
        let changes = self.state.take_changes();
        let stale = std::mem::take(&mut self.stale);
        let other = changes.runs || changes.requests || changes.subagents || changes.other || changes.history || changes.plans || changes.thread;
        if !stale && !other && !self.lines.is_empty() {
            if changes.rows.is_empty() {
                return vec![];
            }
            if let Some(edits) = self.appended(&changes.rows) {
                return edits;
            }
        }
        let Some(projection) = self.state.projection() else { return vec![] };
        // A body fetched while its step ran is only a part.
        for change in &changes.rows {
            if let RowChange::Updated(at) = change
                && let Some(row) = projection.rows.get(*at)
            {
                self.bodies.remove(&row.source_item_id);
            }
        }
        self.folds.follow(projection);
        self.lines = worklog::rows(projection, &mut self.entries, &self.folds);
        let root = remote.root(&projection.thread);
        let context = lines::Context {
            environment: &remote.id,
            root: root.as_deref(),
            forks: rows::can_fork(projection),
            projection,
            opened: &self.opened,
            bodies: &self.bodies,
            loads: &self.loads,
        };
        let gaps: HashSet<&str> = self.state.history().gaps.iter().map(|gap| gap.seam.item_id.as_str()).collect();
        let mut items = Vec::with_capacity(self.lines.len());
        if let Some(setup) = &self.setup {
            items.push(lines::setup(setup, &self.opened));
        }
        self.streamed.clear();
        for line in &self.lines {
            if let Some(seam) = lines::first_item(line, projection).filter(|seam| gaps.contains(seam)) {
                let seam = SharedString::from(seam.to_owned());
                items.push(Item { id: format!("gap:{seam}").into(), kind: Kind::Gap(seam), continues: false });
            }
            lines::items(line, &context, &mut items);
            if let (worklog::Kind::Reply { at, .. }, Some(Item { kind: Kind::Reply { text, streaming: true, .. }, .. })) = (&line.kind, items.last()) {
                self.streamed.insert(*at, Streamed { at: items.len() - 1, length: text.len(), ending: ending(text) });
            }
        }
        let sent = items.iter().map(|item| (item.id.clone(), hash(item))).collect();
        let old = std::mem::replace(&mut self.sent, sent);
        difference(&old, &self.sent, items)
    }

    /// Passes on only the new text of replies that are being written, which can be long. None when
    /// something else changed too.
    fn appended(&mut self, changes: &[RowChange]) -> Option<Vec<Edit>> {
        let projection = self.state.projection()?;
        let mut edits = Vec::new();
        for change in changes {
            let RowChange::Updated(at) = change else { return None };
            let TurnItem::AssistantMessage(message) = &*projection.rows.get(*at)?.item else { return None };
            let streamed = self.streamed.get_mut(at).filter(|_| message.streaming)?;
            if !message.text.get(..streamed.length)?.ends_with(&streamed.ending) {
                return None;
            }
            let text = message.text[streamed.length..].to_owned();
            (streamed.length, streamed.ending) = (message.text.len(), ending(&message.text));
            if !text.is_empty() {
                edits.push(Edit::Append { at: streamed.at, text });
            }
        }
        Some(edits)
    }

    /// Opens or closes something. The answer is what has to be loaded for it.
    pub fn toggle(&mut self, fold: &Fold) -> Vec<Op> {
        self.stale = true;
        let flip = |set: &mut HashSet<String>, key: &str| {
            let opens = !set.remove(key);
            if opens {
                set.insert(key.to_owned());
            }
            opens
        };
        let opens = match fold {
            // Failed loading is tried again before anything closes.
            Fold::Run(key) if self.folds.runs.contains(key.as_ref()) && self.has_failed(fold) => true,
            Fold::Run(key) => {
                self.folds.toggle_run(key);
                self.folds.runs.contains(key.as_ref())
            }
            Fold::Attempt(key) if self.folds.attempts.contains(key.as_ref()) && self.has_failed(fold) => true,
            Fold::Attempt(key) => flip(&mut self.folds.attempts, key),
            Fold::Group(key) => flip(&mut self.folds.groups, key) && false,
            Fold::Step(key) => {
                let opens = flip(&mut self.opened, key);
                let rows = self.state.projection().map_or(&[][..], |projection| &projection.rows);
                let row = rows.iter().find(|row| rs3_core::state::Item::id(&*row.item) == key.as_ref()).filter(|row| opens && worklog::needs_fetch(&row.item));
                let Some(row) = row.filter(|row| !matches!(self.bodies.get(&row.source_item_id), Some(Ok(_)))) else { return vec![] };
                self.bodies.insert(row.source_item_id.clone(), Ok(None));
                return vec![Op::Body { thread: row.source_thread_id.clone(), item: row.source_item_id.clone() }];
            }
        };
        if !opens {
            return vec![];
        }
        let anchors = self.anchors(fold);
        self.loads.extend(anchors.iter().map(|anchor| (anchor.clone(), false)));
        anchors.into_iter().map(|anchor| Op::Load(LoadTarget::Work(anchor))).collect()
    }

    fn anchors(&self, fold: &Fold) -> Vec<String> {
        let deferred = |line: &Line| match (&line.kind, fold) {
            (worklog::Kind::TurnFold { key, deferred, .. }, Fold::Run(fold)) if key == fold.as_ref() => Some(deferred.clone()),
            (worklog::Kind::AttemptFold { attempt, deferred, .. }, Fold::Attempt(fold)) if attempt == fold.as_ref() => Some(deferred.clone()),
            _ => None,
        };
        self.lines.iter().find_map(deferred).unwrap_or_default()
    }

    fn has_failed(&self, fold: &Fold) -> bool {
        self.anchors(fold).iter().any(|anchor| self.loads.get(anchor) == Some(&true))
    }

    /// Opens whatever hides an entry. False when nothing did, or it is not loaded.
    pub fn reveal(&mut self, entry: &str) -> bool {
        let Some(projection) = self.state.projection() else { return false };
        let shown = |lines: &[Line]| lines.iter().any(|line| line.id == entry);
        if shown(&self.lines) {
            return false;
        }
        for line in &self.lines {
            let mut folds = self.folds.clone();
            match &line.kind {
                worklog::Kind::TurnFold { key, expanded: false, .. } => drop(folds.runs.insert(key.clone())),
                worklog::Kind::AttemptFold { attempt, expanded: false, .. } => drop(folds.attempts.insert(attempt.clone())),
                _ => continue,
            }
            if shown(&worklog::rows(projection, &mut self.entries, &folds)) {
                self.folds = folds;
                self.stale = true;
                return true;
            }
        }
        false
    }

    /// Sends the views what changed. Under the lock, so two tasks cannot swap their updates.
    pub fn publish(&mut self, remote: &Remote, id: &str) {
        let edits = self.edits(remote);
        let details = Details { syncs: self.syncs, ..rows::details(&self.state) };
        let details = (details != self.details).then(|| {
            self.details = details.clone();
            details
        });
        if !edits.is_empty() || details.is_some() {
            remote.tell(Update::Thread { thread: remote.key(id), epoch: self.epoch, edits, details });
        }
    }
}

/// The splices that turn the old items into the new ones, keeping those of the same name in place.
fn difference(old: &[(SharedString, u64)], new: &[(SharedString, u64)], items: Vec<Item>) -> Vec<Edit> {
    let same = old.iter().zip(new).take_while(|(old, new)| old == new).count();
    let places: HashMap<&str, usize> = old.iter().enumerate().skip(same).map(|(at, (id, _))| (id.as_ref(), at)).collect();
    let mut edits: Vec<Edit> = Vec::new();
    // Items are taken from `old` in order; `at` counts in the list as edited so far.
    let mut taken = same;
    let mut fresh: Vec<Item> = Vec::new();
    let mut flush = |at: usize, removed: usize, fresh: &mut Vec<Item>| {
        if removed > 0 || !fresh.is_empty() {
            edits.push(Edit::Splice { at: at - fresh.len(), removed, items: std::mem::take(fresh) });
        }
    };
    for (at, item) in items.into_iter().enumerate().skip(same) {
        let Some(place) = places.get(new[at].0.as_ref()).copied().filter(|place| *place >= taken) else {
            fresh.push(item);
            continue;
        };
        flush(at, place - taken, &mut fresh);
        taken = place + 1;
        if old[place].1 != new[at].1 {
            flush(at + 1, 1, &mut vec![item]);
        }
    }
    flush(new.len(), old.len() - taken, &mut fresh);
    edits
}

fn hash(item: &Item) -> u64 {
    let mut hasher = DefaultHasher::new();
    item.hash(&mut hasher);
    hasher.finish()
}

fn ending(text: &str) -> String {
    text[text.ceil_char_boundary(text.len().saturating_sub(48))..].to_owned()
}

type Loading = JoinHandle<Option<Page>>;

struct Follower {
    remote: Arc<Remote>,
    id: String,
    kept: Arc<Mutex<Kept>>,
    owner: u64,
    loads: VecDeque<LoadTarget>,
    load: Option<(HistoryLoad, Loading)>,
}

pub async fn follow(remote: Arc<Remote>, id: String, kept: Arc<Mutex<Kept>>, owner: u64, mut ops: mpsc::UnboundedReceiver<Op>) {
    let empty = {
        let mut kept = kept.lock().unwrap();
        kept.owner = owner;
        // Left live, but the connection changed since: what it shows may be out of date.
        if kept.seen.take().is_some_and(|seen| seen.has_changed().unwrap_or(true)) {
            kept.state.disconnected();
            kept.state.leave();
        }
        kept.state.projection().is_none()
    };
    let mut connection = remote.environment.state();
    let mut follower = Follower { remote, id, kept, owner, loads: VecDeque::new(), load: None };
    if empty {
        follower.restore().await;
    }
    follower.run(&mut ops, &mut connection).await;
    follower.change(|kept| {
        kept.state.leave();
        kept.seen = Some(connection);
    });
    follower.save().await;
}

impl Follower {
    /// Changes the state, if it is still this task's, and passes the result to the views.
    fn change<T>(&self, change: impl FnOnce(&mut Kept) -> T) -> Option<T> {
        let mut kept = self.kept.lock().unwrap();
        if kept.owner != self.owner {
            return None;
        }
        let result = change(&mut kept);
        kept.publish(&self.remote, &self.id);
        Some(result)
    }

    async fn restore(&self) {
        let (store, environment, id) = (self.remote.store.clone(), self.remote.id.clone(), self.id.clone());
        let saved = blocking(move || {
            let saved = store.cache.load_thread(&environment, &id, FORMAT)?;
            serde_json::from_slice(&saved.body).ok().map(|snapshot| ThreadState::from_saved(id, snapshot))
        });
        if let Some(Some(state)) = saved.await {
            self.change(|kept| {
                kept.saved = state.sequence();
                kept.state = state;
            });
        }
    }

    async fn save(&self) {
        let saved = {
            let mut kept = self.kept.lock().unwrap();
            if kept.state.sequence() == kept.saved {
                return;
            }
            let Some(saved) = kept.state.to_saved() else { return };
            kept.saved = kept.state.sequence();
            saved
        };
        let (store, environment, id) = (self.remote.store.clone(), self.remote.id.clone(), self.id.clone());
        blocking(move || {
            let cursor = Cursor { sequence: saved.snapshot_sequence, event_log: saved.event_log_id.clone() };
            let body = serde_json::to_vec(&saved)?;
            store.cache.save_thread(&environment, &id, FORMAT, &cursor, &body)
        })
        .await;
    }

    async fn run(&mut self, ops: &mut mpsc::UnboundedReceiver<Op>, connection: &mut watch::Receiver<State>) {
        let thread = self.id.clone();
        let mut setup = self.remote.environment.subscribe::<rs3_wire::methods::SubscribeWorktreeSetup>(move || rs3_wire::generated::WorktreeSetupSubscribeInput::new(thread.clone()));
        let mut watch_setup = true;
        let mut failures = 0u32;
        loop {
            let Some(Some(_)) = self.change(|kept| (kept.details.sync != crate::model::Sync::Deleted).then_some(())) else {
                // Nothing more will come; wait until the view closes.
                while ops.recv().await.is_some() {}
                return;
            };
            let (kept, id) = (self.kept.clone(), self.id.clone());
            let mut updates = self.remote.environment.subscribe::<OrchestrationSubscribeThread>(move || {
                let mut kept = kept.lock().unwrap();
                let input = kept.state.subscribe();
                // A thread that stays live only asks for more of itself.
                kept.syncs += (kept.state.status() != ThreadStatus::Live) as u64;
                input.unwrap_or_else(|| Input::new(id.clone()))
            });
            let mut save_at = None;
            loop {
                tokio::select! {
                    snapshot = setup.next(), if watch_setup => match snapshot {
                        Some(Ok(snapshot)) => {
                            self.change(|kept| {
                                kept.stale |= kept.setup != snapshot;
                                kept.setup = snapshot;
                            });
                        }
                        Some(Err(CallError::Lost | CallError::NotConnected)) => {}
                        _ => watch_setup = false,
                    },
                    op = ops.recv() => match op {
                        None => return,
                        Some(Op::Load(target)) => {
                            self.loads.push_back(target);
                            if self.next_load() {
                                break;
                            }
                        }
                        Some(Op::Body { thread, item }) => self.fetch_body(thread, item),
                    },
                    update = updates.next() => match update {
                        Some(Ok(update)) => {
                            let mut batch = vec![update.0];
                            while batch.len() < BATCH && let Some(Some(Ok(update))) = updates.next().now_or_never() {
                                batch.push(update.0);
                            }
                            if self.change(|kept| kept.state.receive(batch)).unwrap_or(true) {
                                break;
                            }
                            failures = 0;
                            save_at = Some(Instant::now() + SAVE_AFTER);
                        }
                        Some(Err(error)) => {
                            let unreadable = matches!(error, CallError::Unreadable(_));
                            let text = super::commands::describe(&error);
                            self.change(|kept| {
                                if unreadable {
                                    kept.state.distrust_cursor();
                                }
                                kept.state.failed(text);
                            });
                        }
                        None => break,
                    },
                    changed = connection.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        if !matches!(*connection.borrow_and_update(), State::Ready { .. }) {
                            self.change(|kept| kept.state.disconnected());
                        }
                    }
                    page = async { match &mut self.load { Some((_, page)) => page.await.ok().flatten(), None => pending().await } } => {
                        if self.add_page(page) || self.next_load() {
                            break;
                        }
                    }
                    () = async { match save_at { Some(at) => sleep_until(at).await, None => pending().await } } => {
                        save_at = None;
                        self.save().await;
                    }
                }
            }
            drop(updates);
            failures += 1;
            let resyncs = self.kept.lock().unwrap().state.text_resyncs();
            if failures > 1 || resyncs > 2 {
                sleep(Duration::from_secs(1 << failures.max(resyncs.saturating_sub(2)).min(5))).await;
            }
        }
    }

    fn fetch(&self, load: &HistoryLoad) -> Loading {
        let (http, id, request) = (self.remote.http.clone(), self.id.clone(), load.request.clone());
        tokio::spawn(async move { http.thread_history(&id, &request.query()).await.ok().flatten() })
    }

    /// Starts the next load that was asked for. True means: subscribe again.
    fn next_load(&mut self) -> bool {
        while self.load.is_none()
            && let Some(target) = self.loads.pop_front()
        {
            match self.change(|kept| kept.state.load_history(target)) {
                Some(Ok(load)) => self.load = Some((load.clone(), self.fetch(&load))),
                Some(Err(LoadEnd::Resubscribe)) => return true,
                _ => self.finish_loads(),
            }
        }
        false
    }

    /// Settles what the folds say about work that has loaded, or could not.
    fn finish_loads(&self) {
        self.change(|kept| {
            let waiting: HashSet<&str> = self.loads.iter().filter_map(|target| if let LoadTarget::Work(anchor) = target { Some(anchor.as_str()) } else { None }).collect();
            let projection = kept.state.projection();
            let is_missing = |anchor: &str| projection.is_some_and(|projection| projection.rows.iter().any(|row| row.source_item_id == anchor && rs3_core::state::Item::deferred_work(&*row.item).is_some()));
            let before = kept.loads.clone();
            let over = before.iter().filter(|(anchor, failed)| !**failed && !waiting.contains(anchor.as_str()));
            for (anchor, _) in over {
                if is_missing(anchor) { kept.loads.insert(anchor.clone(), true) } else { kept.loads.remove(anchor) };
            }
            kept.stale |= kept.loads != before;
        });
    }

    fn add_page(&mut self, page: Option<Page>) -> bool {
        let Some((mut load, _)) = self.load.take() else { return false };
        let end = self.change(|kept| match page {
            Some(page) => kept.state.add_page(&mut load, page),
            None => Some(kept.state.fail_load(&load, NOT_LOADED)),
        });
        match end {
            Some(None) => self.load = Some((load.clone(), self.fetch(&load))),
            Some(Some(LoadEnd::Resubscribe)) => return true,
            _ => self.finish_loads(),
        }
        false
    }

    fn fetch_body(&self, thread: String, item: String) {
        let (remote, kept, id) = (self.remote.clone(), self.kept.clone(), self.id.clone());
        tokio::spawn(async move {
            let input = rs3_wire::generated::OrchestrationV2GetTurnItemInput { thread_id: thread, item_id: item.clone(), revision: None };
            let body = match remote.environment.call::<OrchestrationGetTurnItem>(&input).await {
                Ok(found) => found.item.map(|item| Some(Arc::new(item))).ok_or_else(|| "Output is no longer available.".into()),
                Err(error) => Err(format!("Couldn’t load output: {}", super::commands::describe(&error)).into()),
            };
            // The thread can close and reopen while loading. Only an updated row invalidates its body.
            let mut kept = kept.lock().unwrap();
            if matches!(kept.bodies.get(&item), Some(Ok(None))) {
                kept.bodies.insert(item, body);
                kept.stale = true;
                kept.publish(&remote, &id);
            }
        });
    }
}
