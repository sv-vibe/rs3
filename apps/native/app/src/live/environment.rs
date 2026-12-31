//! Keeps one environment's thread list current, and its offline copy.
use super::{Remote, Update, blocking, rows};
use crate::{model::{Link, now}, notify::{Watched, watch::Seen}};
use futures::FutureExt as _;
use rs3_core::{
    net::{CallError, Failure, SignIn, State},
    state::{RowChange, Shell, ShellState, ShellStatus},
    store::Cursor,
};
use rs3_wire::{Rpc, generated::{NodeGroupState, OrchestrationV2ShellStreamItem as ShellItem, ServerProvider}, methods::{NodeGroupSubscribe, OrchestrationSubscribeShell}};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, future::pending, sync::{Arc, atomic::{AtomicBool, Ordering}}, time::Duration};
use tokio::time::{Instant, sleep, sleep_until, timeout};

const FORMAT: u32 = 1;
const RESUME_LIMIT: i64 = 12 * 60 * 60 * 1000;
const SAVE_AFTER: Duration = Duration::from_secs(5);
const SYNC_LIMIT: Duration = Duration::from_secs(30);

/// The server's configuration, read as plain JSON: only a few of its many fields matter here.
pub struct Configuration;
impl Rpc for Configuration {
    const TAG: &'static str = "subscribeServerConfig";
    const STREAM: bool = true;
    type Input = Value;
    type Output = Value;
    type Error = Value;
}

/// What a saved list came from. A replay only brings rows from the same server build, with the same
/// omissions, up to date.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Origin {
    server_version: String,
    database_migration: Option<i64>,
    omits_idle_subagents: bool,
    #[serde(default)]
    omits_older_settled: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedShell {
    origin: Origin,
    /// When the rows were last a whole snapshot, in milliseconds since the Unix epoch.
    snapshot_at: i64,
    shell: Shell,
}

struct Listing {
    remote: Arc<Remote>,
    origin: Origin,
    snapshot_at: i64,
    saved: i64,
    /// Removed threads whose offline copy is gone too.
    dropped: HashMap<String, i64>,
    /// Whether the views have its rows. An empty list has no changes to tell of.
    published: AtomicBool,
    /// Whether notifications know these rows as current.
    is_watched: bool,
}

/// Passes on the connection's state.
pub async fn watch(remote: Arc<Remote>) {
    let mut state = remote.environment.state();
    loop {
        let link = match &*state.borrow_and_update() {
            State::Connecting { failure: None, .. } => Link::Connecting,
            State::Connecting { failure: Some(failure), .. } | State::Retrying { failure, .. } => Link::Reconnecting(explain(failure).into()),
            State::Ready { address } => {
                let (store, id, address) = (remote.store.clone(), remote.id.clone(), address.clone());
                tokio::task::spawn_blocking(move || store.connections.set_last_route(&id, &address));
                Link::Connected
            }
            State::Blocked(Failure::Unsupported { .. }) => Link::Unsupported,
            State::Blocked(failure) => Link::Failed(explain(failure).into()),
            State::Offline => Link::Offline,
        };
        remote.tell(Update::Link { environment: remote.id.clone().into(), link });
        if state.changed().await.is_err() {
            return;
        }
    }
}

pub fn explain(failure: &Failure) -> String {
    match failure {
        Failure::Network(text) | Failure::Timeout(text) | Failure::Server(text) | Failure::Configuration(text) => text.clone(),
        Failure::SignIn(SignIn::Missing) => "The environment did not receive credentials for this request.".into(),
        Failure::SignIn(SignIn::Expired) => "The environment session has expired.".into(),
        Failure::SignIn(SignIn::Revoked) => "The environment session was revoked.".into(),
        Failure::SignIn(SignIn::ClockSkew) => "This device's clock is off.".into(),
        Failure::SignIn(SignIn::Rejected) => "The environment credential is invalid.".into(),
        Failure::Permission => "The environment credential does not grant the required access.".into(),
        Failure::WrongEnvironment { expected, actual } => {
            format!("This address now runs a different rs3 install ({actual}, not {expected}). Remove this connection and add it again.")
        }
        Failure::Unsupported { .. } => "Client not supported".into(),
    }
}

pub async fn list(remote: Arc<Remote>) {
    let mut listing = Listing { remote, origin: Origin::default(), snapshot_at: 0, saved: 0, dropped: HashMap::new(), published: AtomicBool::new(false), is_watched: false };
    listing.restore().await;
    let mut state = listing.remote.environment.state();
    let mut failures = 0u32;
    loop {
        if state.wait_for(|state| matches!(state, State::Ready { .. })).await.is_err() {
            return;
        }
        let started = Instant::now();
        let error = listing.follow().await;
        listing.save().await;
        listing.change(|shell| match error {
            Some(error) => shell.failed(error),
            None => shell.disconnected(),
        });
        failures = if started.elapsed() > SYNC_LIMIT { 0 } else { failures + 1 };
        // A lost session shows in the state a moment later.
        sleep(Duration::from_millis(50) * (1 << failures.min(9))).await;
    }
}

impl Listing {
    async fn restore(&mut self) {
        let (store, id) = (self.remote.store.clone(), self.remote.id.clone());
        let saved = blocking(move || {
            let saved = store.cache.load_shell(&id, FORMAT)?;
            serde_json::from_slice::<SavedShell>(&saved.body).ok()
        });
        if let Some(Some(saved)) = saved.await {
            (self.origin, self.snapshot_at, self.saved) = (saved.origin, saved.snapshot_at, saved.shell.snapshot_sequence);
            *self.remote.shell.lock().unwrap() = ShellState::from_saved(saved.shell);
            self.publish(true);
        }
    }

    /// Follows the list on the current session. Returns an error the user should see.
    async fn follow(&mut self) -> Option<String> {
        let environment = self.remote.environment.clone();
        let input = json!({"workspaceSnapshotsOnDemand": true, "providerCatalogsOnDemand": true, "modelCapabilityProfiles": true, "environmentThemes": true});
        let mut configuration = environment.stream::<Configuration>(&input).ok()?;
        while !self.configure(configuration.next().await?.ok()?) {}
        tokio::spawn(self.remote.clone().read_permission());
        let origin = self.remote.facts.lock().unwrap().origin.clone();
        let fits = self.origin == origin && (0..RESUME_LIMIT).contains(&(now() - self.snapshot_at));
        let input = self.change(|shell| shell.subscribe(fits, origin.omits_idle_subagents, origin.omits_older_settled));
        self.remote.lists.fetch_add(1, Ordering::Relaxed);
        let mut updates = environment.stream::<OrchestrationSubscribeShell>(&input).ok()?;
        let has_groups = self.remote.facts.lock().unwrap().capabilities["nodeGroups"] == true;
        let mut group = has_groups.then(|| environment.stream::<NodeGroupSubscribe>(&Default::default()).ok()).flatten();
        self.note_nodes(None);
        let synced_by = Instant::now() + SYNC_LIMIT;
        let mut save_at = None;
        loop {
            let is_live = self.remote.shell.lock().unwrap().status() == ShellStatus::Live;
            tokio::select! {
                update = updates.next() => {
                    let mut batch = vec![match update {
                        Some(Ok(update)) => update.0,
                        Some(Err(CallError::Lost | CallError::NotConnected)) | None => return None,
                        Some(Err(error)) => return Some(super::commands::describe(&error)),
                    }];
                    while let Some(Some(Ok(update))) = updates.next().now_or_never() {
                        batch.push(update.0);
                    }
                    if batch.iter().any(|item| matches!(item, ShellItem::Snapshot(snapshot) if snapshot.resolved_repository_identity_roots.is_none())) {
                        (self.origin, self.snapshot_at) = (origin.clone(), now());
                    }
                    if self.change(|shell| shell.receive(batch)) {
                        return None;
                    }
                    self.drop_removed();
                    let wait = if self.saved == 0 { Duration::ZERO } else { SAVE_AFTER };
                    save_at = save_at.or(Some(Instant::now() + wait));
                }
                event = configuration.next() => { self.configure(event?.ok()?); }
                // It ends for a sign-in that may not see the group.
                state = async { match &mut group { Some(group) => group.next().await, None => pending().await } } => {
                    let state = state.and_then(Result::ok);
                    if state.is_none() {
                        group = None;
                    }
                    self.note_nodes(state);
                }
                () = sleep_until(synced_by), if !is_live => return Some("Could not synchronize the thread list.".into()),
                () = sleep_until(save_at.unwrap_or(synced_by)), if save_at.is_some() => {
                    save_at = None;
                    self.save().await;
                }
            }
        }
    }

    /// Whether the server's machine has other nodes to move threads to.
    fn note_nodes(&self, state: Option<NodeGroupState>) {
        let has_nodes = state.is_some_and(|state| state.unavailable.is_none() && state.group.is_some_and(|group| group.members.len() > 1));
        if self.remote.facts.lock().unwrap().has_nodes != has_nodes {
            self.remote.configured(|facts| facts.has_nodes = has_nodes);
        }
    }

    /// Keeps what matters of a configuration event. True once the server has described itself.
    fn configure(&self, event: Value) -> bool {
        let environment = &event["config"]["environment"];
        for part in [&event["config"], &event["payload"]] {
            if let Some(rules) = part["keybindings"].as_array() {
                self.remote.configured(|facts| {
                    facts.shortcuts = rules.iter().filter(|rule| rule["whenAst"].is_null() && rule["command"].as_str().is_some_and(|id| id.starts_with("script."))).filter_map(|rule| serde_json::from_value(rule.clone()).ok()).collect();
                });
            }
            let providers = event["type"] != "providerStatusDeltas" && part["providers"].is_array();
            if providers || part["settings"].is_object() {
                let mut groups_changed = false;
                self.remote.configured(|facts| {
                    if part["settings"].is_object() {
                        groups_changed = facts.settings["threadGroupsEnabled"] != part["settings"]["threadGroupsEnabled"];
                        facts.settings = part["settings"].clone();
                    }
                    if let Some(known) = part["providers"].as_array().filter(|_| providers) {
                        let old = std::mem::replace(&mut facts.providers, known.iter().filter_map(|provider| ServerProvider::deserialize(provider).ok()).collect());
                        for provider in &mut facts.providers {
                            if provider.workspace_snapshots.as_ref().is_none_or(Vec::is_empty) {
                                provider.workspace_snapshots = old.iter().find(|old| old.instance_id == provider.instance_id).and_then(|old| old.workspace_snapshots.clone());
                            }
                        }
                        facts.profiles = Deserialize::deserialize(&part["modelCapabilityProfiles"]).ok();
                    }
                    if environment.is_object() {
                        facts.policy = Deserialize::deserialize(&part["managedPolicy"]).ok();
                    }
                });
                if groups_changed && !environment.is_object() {
                    self.remote.republish();
                }
            }
        }
        let published = if event["type"] == "environmentThemesUpdated" {
            Some(event["payload"]["themes"].clone())
        } else if event["config"]["environmentThemes"].is_array() {
            Some(event["config"]["environmentThemes"].clone())
        } else {
            None
        };
        if let Some(themes) = published {
            self.remote.configured(|facts| facts.themes = themes);
        }
        let is_new = self.remote.facts.lock().unwrap().configured.get_or_insert_default().read(&event);
        if is_new {
            self.remote.tell(Update::Configured);
        }
        if !environment.is_object() {
            return false;
        }
        let mut facts = self.remote.facts.lock().unwrap();
        facts.always_on = environment["alwaysOn"].as_bool();
        facts.capabilities = environment["capabilities"].clone();
        if facts.capabilities.is_object() { facts.capabilities["pastedSecretFiles"] = event["config"]["pastedSecretFiles"].clone(); }
        facts.machine = super::terminal::Machine::read(&event["config"]);
        let config = &event["config"];
        facts.editors = json!({
            "available": config["availableEditors"], "reveals": config["shellRevealInFileManager"], "manager": config["shellRevealInFileManagerKind"],
            "platform": environment["platform"]["os"],
        });
        facts.origin = Origin {
            server_version: environment["serverVersion"].as_str().unwrap_or_default().into(),
            database_migration: environment["databaseMigration"].as_i64(),
            omits_idle_subagents: event["config"]["shellThreadFamilies"] == true,
            omits_older_settled: event["config"]["shellOlderSettled"] == true,
        };
        facts.scratch = event["config"]["scratchWorkspaceRoot"].as_str().map(str::to_owned);
        if let Some(label) = environment["label"].as_str() {
            self.remote.tell(Update::Label { environment: self.remote.id.clone().into(), label: label.to_owned().into() });
            if facts.label != label {
                facts.label = label.into();
                let (store, id, label) = (self.remote.store.clone(), self.remote.id.clone(), label.to_owned());
                tokio::task::spawn_blocking(move || store.connections.rename(&id, &label));
            }
        }
        true
    }

    fn change<T>(&mut self, change: impl FnOnce(&mut ShellState) -> T) -> T {
        let result = change(&mut self.remote.shell.lock().unwrap());
        self.publish(false);
        result
    }

    fn publish(&mut self, whole: bool) {
        let label = self.remote.facts.lock().unwrap().label.clone().into();
        let mut state = self.remote.shell.lock().unwrap();
        let changes = state.take_changes();
        let was_watched = std::mem::replace(&mut self.is_watched, state.status() == ShellStatus::Live);
        if was_watched && !self.is_watched {
            self.remote.tell(Update::Watched { environment: self.remote.id.clone().into(), watched: Watched::Paused });
        }
        let Some(shell) = state.shell() else { return };
        self.remote.publish_list(shell, state.generation(), state.removed(), if whole { &[] } else { &changes.threads });
        let is_moved = changes.threads.iter().any(|change| matches!(change, RowChange::Replaced { .. }));
        if self.is_watched && !(was_watched && changes.threads.is_empty()) {
            let whole = !was_watched || is_moved;
            let is_changed = |at: usize| whole || changes.threads.contains(&RowChange::Updated(at));
            let hidden = self.remote.facts.lock().unwrap().hidden_tags();
            let threads = shell.threads.iter().enumerate().filter(|(at, _)| is_changed(*at)).map(|(_, thread)| Arc::new(Seen::new(thread, &hidden))).collect();
            self.remote.tell(Update::Watched { environment: self.remote.id.clone().into(), watched: Watched::Threads { whole, threads } });
        }
        let whole = whole || !self.published.swap(true, Ordering::Relaxed) || !changes.projects.is_empty() || is_moved;
        if !whole && changes.threads.is_empty() {
            return;
        }
        let (titles, now) = (rows::project_titles(&shell.projects), now());
        let row = |thread| rows::thread(&self.remote.id, &label, &titles, thread, now);
        let changed = changes.threads.iter().filter_map(|change| if let RowChange::Updated(at) = change { shell.threads.get(*at) } else { None });
        let update = Update::Threads {
            environment: self.remote.id.clone().into(),
            projects: whole.then(|| rows::projects(&self.remote.id, &shell.projects)),
            threads: if whole { shell.threads.iter().filter_map(row).chain(self.remote.older_rows(&label, &titles)).collect() } else { changed.filter_map(row).collect() },
        };
        self.remote.tell(update);
    }

    /// Only what the server says was removed: a thread missing from the list may be there next time.
    fn drop_removed(&mut self) {
        let removed = self.remote.shell.lock().unwrap().removed().clone();
        let new: Vec<String> = removed.iter().filter(|(id, at)| self.dropped.get(*id) != Some(at)).map(|(id, _)| id.clone()).collect();
        self.dropped = removed;
        if new.is_empty() {
            return;
        }
        for thread in &new {
            self.remote.tell(Update::Removed(self.remote.key(thread)));
        }
        let (store, id) = (self.remote.store.clone(), self.remote.id.clone());
        tokio::task::spawn_blocking(move || new.iter().for_each(|thread| drop(store.cache.remove_thread(&id, thread))));
    }

    async fn save(&mut self) {
        let saved = {
            let state = self.remote.shell.lock().unwrap();
            let Some(shell) = state.shell().filter(|shell| shell.snapshot_sequence != self.saved && state.status() == ShellStatus::Live) else { return };
            SavedShell { origin: self.origin.clone(), snapshot_at: self.snapshot_at, shell: shell.clone() }
        };
        self.saved = saved.shell.snapshot_sequence;
        let (store, id) = (self.remote.store.clone(), self.remote.id.clone());
        let write = blocking(move || {
            let cursor = Cursor { sequence: saved.shell.snapshot_sequence, event_log: saved.shell.event_log_id.clone() };
            let body = serde_json::to_vec(&saved)?;
            store.cache.save_shell(&id, FORMAT, &cursor, &body)
        });
        let _ = timeout(SYNC_LIMIT, write).await;
    }
}
