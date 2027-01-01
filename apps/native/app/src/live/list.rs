//! What the thread list needs beyond a row for each thread: every thread as the server describes
//! it, the older settled ones read in pages, and the actions its menus offer.
use super::{Event, Live, Notice, Remote, Update, commands::{Outcome, describe, on_thread}, iso, rows};
use crate::model::{Listed, Thread, now, split};
use futures::future::join_all;
use gpui_kit::{Context, Image, ImageFormat, SharedString};
use rs3_core::{
    net::CallError,
    search::Message,
    state::{
        RowChange, Shell, ShellState, ShellStatus,
        list::{self, ListThread, OLDER_PAGE, Older, Step, read_presets},
    },
    store::SidebarPreferences,
};
use rs3_wire::{
    generated::{OrchestrationGetThreadFamilyInput, OrchestrationThreadSearchMatch as ThreadMatch, OrchestrationThreadSearchSource as MatchSource, OrchestrationV2ThreadShell as ThreadShell, ThreadGroup},
    methods::{AssetsCreateUrl, OrchestrationGetOlderSettledThreads, OrchestrationGetThreadFamily, OrchestrationSearchThreads},
};
use serde_json::{Value, json};
use std::{collections::{HashMap, HashSet}, sync::Arc, time::Duration};

/// Counts are read again once things have been quiet for this long.
const RECOUNT_AFTER: Duration = Duration::from_millis(500);

const ICON_LIMIT: usize = 512 * 1024;

/// The list as last told to the views, and the rows that are not in the server's stream.
#[derive(Default)]
pub struct Rows {
    generation: Option<u64>,
    held: HashMap<String, Arc<ListThread>>,
    /// Threads read separately, with the event they are as recent as.
    older: Vec<(ThreadShell, i64)>,
    settled: Option<Older>,
    /// The projects the pages are limited to.
    scope: Option<Vec<String>>,
    counted: u64,
    /// Threads that other environments' copies continue as.
    sought: HashSet<String>,
    /// Those the stream says nothing of, and whether the server still lists them. None while it has
    /// not said so.
    asked: HashMap<String, Option<bool>>,
}

impl Remote {
    /// Tells the views the list. `changes` are those since the last time; without them all rows are new.
    pub(super) fn publish_list(self: &Arc<Self>, state: &ShellState, shell: &Shell, changes: &[RowChange]) {
        let (generation, removed) = (state.generation(), state.removed());
        let mut rows = self.rows.lock().unwrap();
        if rows.generation != Some(generation) {
            rows.generation = Some(generation);
            rows.older.clear();
            rows.asked.clear();
            rows.settled = shell.older_settled.as_ref().map(Older::new);
            rows.counted = rows.settled.as_ref().map_or(0, |older| older.count_key(&shell.threads, removed));
            // Until the server has sent its list there is nothing to read pages for.
            if generation == 0 && let Some(older) = &mut rows.settled {
                older.frontier = None;
            }
        }
        let is_current = |id: &str, sequence: i64| removed.get(id).is_none_or(|gone| *gone <= sequence);
        let listed: HashSet<&str> = shell.threads.iter().map(|thread| thread.id.as_str()).collect();
        rows.older.retain(|(thread, sequence)| !listed.contains(thread.id.as_str()) && is_current(&thread.id, *sequence));
        let gone = if state.status() == ShellStatus::Live && generation > 0 { self.find_gone(&mut rows, &listed, removed) } else { HashSet::new() };
        let shells: Vec<&ThreadShell> = shell.threads.iter().chain(rows.older.iter().map(|(thread, _)| thread)).collect();
        let requests = list::child_requests(&shells);
        let updated: Option<HashSet<usize>> = changes.iter().map(|change| if let RowChange::Updated(at) = change { Some(*at) } else { None }).collect();
        let mut held = HashMap::with_capacity(shells.len());
        let mut threads = Vec::with_capacity(shells.len());
        for (at, shell) in shells.iter().enumerate() {
            let request = requests.get(&shell.id).copied();
            let old = rows.held.get(&shell.id);
            let is_same = |old: &&Arc<ListThread>| old.child_request == request && updated.as_ref().is_some_and(|updated| !updated.contains(&at));
            let row = old.filter(is_same).cloned().unwrap_or_else(|| {
                let row = ListThread::new(&self.id, shell, request);
                old.filter(|old| ***old == row).cloned().unwrap_or_else(|| Arc::new(row))
            });
            held.insert(shell.id.clone(), row.clone());
            threads.push(row);
        }
        rows.held = held;
        let counts = rows.settled.as_ref().filter(|_| generation > 0).map(|older| older.count_key(&shell.threads, removed));
        if counts.is_some_and(|key| key != rows.counted) {
            rows.counted = counts.unwrap_or_default();
            tokio::spawn(self.clone().recount(rows.counted));
        }
        let facts = self.facts.lock().unwrap();
        let project = |project| list::Project::new(&self.id, project, facts.scratch.as_deref());
        self.tell(Update::List {
            environment: self.id.clone().into(),
            listed: Listed {
                threads,
                projects: shell.projects.iter().map(project).collect(),
                gone,
                older: rows.settled.clone(),
                presets: read_presets(&facts.settings),
                groups: facts.settings["threadGroupsEnabled"] == true,
                may_change: facts.may_change,
            },
        });
    }

    /// The sought threads that are archived or deleted. The stream leaves out older settled ones, so
    /// a thread it does not have is asked for, once for each whole list.
    fn find_gone(self: &Arc<Self>, rows: &mut Rows, listed: &HashSet<&str>, removed: &HashMap<String, i64>) -> HashSet<Arc<str>> {
        let Rows { sought, asked, older, .. } = rows;
        let is_held = |id: &str| listed.contains(id) || older.iter().any(|(thread, _)| thread.id == id);
        let mut gone = HashSet::new();
        for id in sought.iter().filter(|id| !is_held(id)) {
            if removed.contains_key(id) || asked.get(id) == Some(&Some(false)) {
                gone.insert(format!("{}/{id}", self.id).into());
            } else if !asked.contains_key(id) {
                asked.insert(id.clone(), None);
                tokio::spawn(self.clone().look_for(id.clone(), rows.generation));
            }
        }
        gone
    }

    async fn look_for(self: Arc<Self>, id: String, generation: Option<u64>) {
        let input = OrchestrationGetThreadFamilyInput { compact_shell: Some(true), compact_ids: Some(true), ..OrchestrationGetThreadFamilyInput::new(&id) };
        let answer = self.environment.call::<OrchestrationGetThreadFamily>(&input).await;
        {
            let mut rows = self.rows.lock().unwrap();
            if rows.generation != generation {
                return;
            }
            match answer {
                Ok(family) => drop(rows.asked.insert(id.clone(), Some(family.0.threads.iter().any(|thread| thread.id == id)))),
                // Asked again once the connection is back.
                Err(CallError::Lost | CallError::NotConnected) => drop(rows.asked.remove(&id)),
                Err(_) => {}
            }
        }
        self.republish();
    }

    /// Names the threads that copies in other environments continue as.
    pub(super) fn seek(self: &Arc<Self>, sought: HashSet<String>) {
        let mut rows = self.rows.lock().unwrap();
        if rows.sought == sought {
            return;
        }
        rows.sought = sought;
        let remote = self.clone();
        self.runtime.spawn(async move { remote.republish() });
    }

    /// Tells the views the list again, after something besides the stream changed it.
    pub(super) fn republish(self: &Arc<Self>) {
        let state = self.shell.lock().unwrap();
        if let Some(shell) = state.shell() {
            self.publish_list(&state, shell, &[]);
        }
    }

    pub(super) fn older_rows(&self, label: &SharedString, titles: &HashMap<String, SharedString>) -> Vec<Thread> {
        let rows = self.rows.lock().unwrap();
        rows.older.iter().filter_map(|(thread, _)| rows::thread(&self.id, label, titles, thread, now())).collect()
    }

    async fn recount(self: Arc<Self>, key: u64) {
        tokio::time::sleep(RECOUNT_AFTER).await;
        let before = {
            let rows = self.rows.lock().unwrap();
            let Some(older) = rows.settled.as_ref().filter(|_| rows.counted == key) else { return };
            json!({ "settledAt": older.cut.text })
        };
        let Ok(input) = serde_json::from_value(json!({ "before": before, "limit": 0 })) else { return };
        let Ok(page) = self.environment.call::<OrchestrationGetOlderSettledThreads>(&input).await else { return };
        if let Some(older) = self.rows.lock().unwrap().settled.as_mut() {
            older.set_counts(&page.0.counts);
        }
        self.republish();
    }

    /// Reads the next page of settled threads, of these projects only if given. `only_if_new` leaves
    /// it at a change of projects, which starts over.
    async fn read_older(self: Arc<Self>, scope: Option<Vec<String>>, only_if_new: bool) {
        let (input, generation) = {
            let mut rows = self.rows.lock().unwrap();
            let rows = &mut *rows;
            let Some(older) = &mut rows.settled else { return };
            if rows.scope != scope {
                older.frontier = Some(older.cut.clone());
                rows.scope.clone_from(&scope);
            } else if older.loading || only_if_new {
                return;
            }
            let Some(from) = older.frontier.clone() else { return };
            (older.loading, older.failed) = (true, false);
            let mut input = json!({ "before": { "settledAt": from.text }, "limit": OLDER_PAGE, "compactShell": true, "compactIds": true });
            if let Some(id) = from.id {
                input["before"]["threadId"] = id.into();
            }
            if let Some(projects) = &scope {
                input["projectIds"] = json!(projects);
            }
            (input, rows.generation)
        };
        self.republish();
        let page = match serde_json::from_value(input) {
            Ok(input) => self.environment.call::<OrchestrationGetOlderSettledThreads>(&input).await.ok(),
            Err(_) => None,
        };
        {
            let titles = self.titles();
            let mut rows = self.rows.lock().unwrap();
            if rows.generation != generation || rows.scope != scope {
                return;
            }
            let Some(older) = &mut rows.settled else { return };
            match page {
                Some(page) => {
                    older.read(&page.0.threads);
                    self.keep(&mut rows, &titles, page.0.threads, page.0.snapshot_sequence);
                }
                None => (older.loading, older.failed) = (false, true),
            }
        }
        self.republish();
    }

    /// Read before `rows` is locked: a change locks the shell first and then the rows.
    fn titles(&self) -> HashMap<String, SharedString> {
        self.shell.lock().unwrap().shell().map(|shell| rows::project_titles(&shell.projects)).unwrap_or_default()
    }

    /// Holds threads that the server's stream leaves out, for all views.
    fn keep(&self, rows: &mut Rows, titles: &HashMap<String, SharedString>, threads: Vec<ThreadShell>, sequence: i64) {
        let new: HashSet<&str> = threads.iter().map(|thread| thread.id.as_str()).collect();
        rows.older.retain(|(thread, _)| !new.contains(thread.id.as_str()));
        let label = self.facts.lock().unwrap().label.clone().into();
        let shown = threads.iter().filter_map(|thread| rows::thread(&self.id, &label, titles, thread, now())).collect();
        self.tell(Update::Threads { environment: self.id.clone().into(), projects: None, threads: shown });
        rows.older.extend(threads.into_iter().map(|thread| (thread, sequence)));
    }

    /// Looks for a text in messages, and in the threads that are not loaded.
    async fn search(self: Arc<Self>, query: String, projects: Option<Vec<String>>) -> Result<Vec<Message>, String> {
        let (before, generation) = {
            let rows = self.rows.lock().unwrap();
            (rows.settled.as_ref().map(|older| older.cut.text.clone()), rows.generation)
        };
        let mut input = json!({ "query": query });
        if let Some(projects) = projects {
            input["projectIds"] = json!(projects);
        }
        if let Some(before) = before {
            input["olderSettledBefore"] = before.into();
        }
        let input = serde_json::from_value(input).map_err(|error| error.to_string())?;
        let found = self.environment.call::<OrchestrationSearchThreads>(&input).await.map_err(|error| describe(&error))?;
        if let Some(threads) = found.threads.filter(|threads| !threads.is_empty()) {
            let titles = self.titles();
            let mut rows = self.rows.lock().unwrap();
            if rows.generation == generation {
                self.keep(&mut rows, &titles, threads, found.snapshot_sequence.unwrap_or(0));
            }
            drop(rows);
            self.republish();
        }
        let message = |found: ThreadMatch| Message {
            by_user: found.source == MatchSource::User,
            quality: found.quality.map_or(0., |quality| quality.0),
            hits: found.hits.unwrap_or(1) as f64,
            written_at: found.message_created_at.unwrap_or_default(),
            thread: self.key(&found.thread_id).into(),
            snippet: found.snippet,
        };
        Ok(found.matches.into_iter().map(message).collect())
    }

    /// Asks what this device's sign-in allows.
    pub(super) async fn read_permission(self: Arc<Self>) {
        let mut wait = Duration::from_secs(2);
        while let Err(failure) = {
            let answer = self.http.permissions().await.map(|permissions| {
                let allowed = permissions.iter().any(|scope| scope == "orchestration:operate");
                self.configured(|facts| facts.permissions = Some(permissions));
                allowed
            });
            if let Ok(may_change) = answer {
                let old = std::mem::replace(&mut self.facts.lock().unwrap().may_change, may_change);
                if old != may_change {
                    self.republish();
                }
            }
            answer
        } {
            if !matches!(failure, rs3_core::net::Failure::Network(_) | rs3_core::net::Failure::Timeout(_) | rs3_core::net::Failure::Server(_)) {
                return;
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(Duration::from_secs(60));
        }
    }
}

/// One thing to do to a thread.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Settle,
    /// With the earlier return from Settled to restore, when this takes back a settle.
    Unsettle(Option<Option<i64>>),
    Snooze(i64),
    Wake,
    Pin(Option<String>),
    Unpin,
    MovePin(String),
    MoveActive(String),
    /// The group to be in, and the one it is in now.
    Group(Option<ThreadGroup>, Option<ThreadGroup>),
    MarkUnread,
    Retitle,
    Archive,
    Delete,
}

impl From<Step> for Act {
    fn from(step: Step) -> Self {
        match step {
            Step::Unsettle(at) => Self::Unsettle(Some(at)),
            Step::Unsnooze => Self::Wake,
            Step::Pin(key) => Self::Pin(key),
            Step::MoveActive(key) => Self::MoveActive(key),
            Step::Snooze(until) => Self::Snooze(until),
        }
    }
}

impl Act {
    fn command(&self, thread: &str) -> Value {
        let command = |kind: &str, more: Value| on_thread(kind, thread, more);
        match self {
            Self::Settle => command("thread.settle", Value::Null),
            Self::Unsettle(None) => command("thread.unsettle", json!({ "reason": "user" })),
            Self::Unsettle(Some(at)) => command("thread.unsettle", json!({ "reason": "user", "restoreUnsettledAt": at.map(iso) })),
            Self::Snooze(until) => command("thread.snooze", json!({ "snoozedUntil": iso(*until) })),
            Self::Wake => command("thread.unsnooze", json!({ "reason": "user" })),
            Self::Pin(None) => command("thread.pin", Value::Null),
            Self::Pin(Some(key)) => command("thread.pin", json!({ "orderKey": key })),
            Self::Unpin => command("thread.unpin", Value::Null),
            Self::MovePin(key) => command("thread.pin.reorder", json!({ "orderKey": key })),
            Self::MoveActive(key) => command("thread.active.reorder", json!({ "orderKey": key })),
            Self::Group(to, from) => command("thread.group.set", json!({ "group": to, "expectedGroup": from })),
            Self::MarkUnread => command("thread.mark-unread", Value::Null),
            Self::Retitle => command("thread.metadata.update", json!({ "regenerateTitle": true })),
            Self::Archive => command("thread.archive", Value::Null),
            Self::Delete => command("thread.delete", Value::Null),
        }
    }

    /// The thread as it will be, so the list need not wait for the server.
    pub fn apply(&self, thread: &mut ListThread, now: i64) {
        let wake = |thread: &mut ListThread| (thread.snoozed_until, thread.snoozed_at) = (None, None);
        match self {
            Self::Settle => {
                wake(thread);
                (thread.settled, thread.settled_at) = (true, Some(now));
                (thread.pinned_at, thread.pin_key, thread.active_key) = (None, None, None);
            }
            Self::Unsettle(earlier) => (thread.settled, thread.settled_at, thread.unsettled_at) = (false, None, earlier.unwrap_or(Some(now))),
            Self::Snooze(until) => (thread.snoozed_until, thread.snoozed_at) = (Some(*until), Some(now)),
            Self::Wake => wake(thread),
            Self::Pin(key) => {
                wake(thread);
                (thread.settled, thread.settled_at, thread.pinned_at) = (false, None, Some(now));
                thread.pin_key.clone_from(key);
            }
            Self::Unpin => (thread.pinned_at, thread.pin_key) = (None, None),
            Self::MovePin(key) => thread.pin_key = Some(key.clone()),
            Self::MoveActive(key) => (thread.active_key, thread.active_order_at) = (Some(key.clone()), Some(now)),
            Self::Group(to, _) => thread.group.clone_from(to),
            Self::Archive | Self::Delete => thread.archived = true,
            Self::MarkUnread | Self::Retitle => {}
        }
    }
}

impl Live {
    pub fn sidebar_preferences(&self) -> SidebarPreferences {
        self.store.as_ref().and_then(|store| store.preferences.load().ok()).unwrap_or_default().sidebar
    }

    /// Reads the icon file of a project. None means it has none; an error, that this may change.
    pub fn load_icon(&self, project: &list::Project, then: impl FnOnce(Result<Option<Image>, ()>, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        let Some(remote) = self.remote(&project.key) else { return then(Err(()), cx) };
        let mut resource = json!({ "_tag": "project-favicon", "cwd": project.root });
        if let Some(path) = project.icon_path.as_ref().filter(|path| !path.is_empty()) {
            resource["path"] = path.as_str().into();
        }
        let work = async move {
            let input = serde_json::from_value(json!({ "resource": resource })).map_err(drop)?;
            let url = remote.environment.call::<AssetsCreateUrl>(&input).await.map_err(drop)?.relative_url;
            if url.split(['?', '#']).next().is_some_and(|path| path.ends_with("/project-favicon-missing")) {
                return Ok(None);
            }
            let file = remote.http.fetch(&url, ICON_LIMIT).await.map_err(drop)?;
            let kind = file.content_type.as_deref().unwrap_or_default().split(';').next().unwrap_or_default().trim();
            let format = match kind {
                "image/x-icon" | "image/vnd.microsoft.icon" => Some(ImageFormat::Ico),
                kind => ImageFormat::from_mime_type(kind),
            };
            let bytes = file.body.to_vec();
            Ok(format.and_then(|format| Some(Image::from_bytes(format, if format == ImageFormat::Svg { crate::svg::without_files(bytes)? } else { bytes }))))
        };
        self.ask(work, |_, found, cx| then(found, cx), cx);
    }

    /// Does things to threads, each one's in order. `then` gets those where something failed.
    pub fn act(&mut self, work: Vec<(SharedString, Vec<Act>)>, what: &'static str, then: impl FnOnce(Vec<SharedString>, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        for (key, acts) in &work {
            if self.is_open(key) && acts.contains(&Act::MarkUnread) {
                self.visits.entry(key.clone()).or_default().stays_unread = true;
            }
        }
        let remotes: Vec<_> = work.into_iter().map(|(key, acts)| (self.remote(&key), key, acts)).collect();
        let run = |(remote, key, acts): (Option<Arc<Remote>>, SharedString, Vec<Act>)| async move {
            let Some(remote) = remote else { return Some((key, Outcome::NotConnected)) };
            for act in acts {
                let outcome = remote.dispatch(act.command(split(&key).1)).await;
                // A wake time restored too late has passed, and the thread is back as it should be.
                let is_late = matches!(act, Act::Snooze(until) if until <= now());
                if outcome != Outcome::Done && !is_late {
                    return Some((key, outcome));
                }
            }
            None
        };
        let done = move |this: &mut Self, results: Vec<Option<(SharedString, Outcome)>>, cx: &mut Context<Self>| {
            let count = results.len();
            let failed: Vec<_> = results.into_iter().flatten().collect();
            let keys = failed.iter().map(|(key, _)| key.clone()).collect();
            if let Some((_, outcome)) = failed.into_iter().next() {
                match outcome {
                    Outcome::Refused(reason) if count > 1 => cx.emit(Event::Notice(Notice::error("Some threads could not be updated", reason))),
                    outcome => this.report(what, outcome, cx),
                }
            }
            then(keys, cx);
        };
        self.ask(async move { join_all(remotes.into_iter().map(run)).await }, done, cx);
    }

    /// Reads more settled threads of an environment. The views hear of it as of any change.
    pub fn load_older(&self, environment: &str, projects: Option<Vec<String>>, only_if_new: bool) {
        if let Some(remote) = self.remote(&format!("{environment}/")) {
            self.runtime.spawn(remote.read_older(projects, only_if_new));
        }
    }

    /// Searches the messages of these environments; `then` gets what each found or why it could not.
    pub fn search(&self, query: String, scopes: Vec<(SharedString, Option<Vec<String>>)>, then: impl FnOnce(Vec<Result<Vec<Message>, String>>, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> gpui_kit::Task<()> {
        let of = |(environment, projects): (SharedString, _)| Some(self.remote(&format!("{environment}/"))?.search(query.clone(), projects));
        let work = self.runtime.spawn(join_all(scopes.into_iter().filter_map(of).collect::<Vec<_>>()));
        cx.spawn(async move |this, cx| {
            if let Ok(found) = work.await {
                let _ = this.update(cx, |_, cx| then(found, cx));
            }
        })
    }


}

impl Live {
    pub fn project_actions(&self, key: &str) -> (bool, bool) {
        let Some(remote) = self.remote(key) else { return (false, false) };
        let facts = remote.facts.lock().unwrap();
        (facts.may_change && facts.capabilities["threadWorkspaceMoves"] == true,
         facts.may_change && facts.capabilities["threadProjectFromScratch"] == true)
    }

    pub fn change_project(&self, key: &str, target: Option<rs3_wire::generated::ThreadWorkspaceDestination>, cx: &mut Context<Self>) {
        use rs3_wire::{generated::{ProjectsCreateFromThreadInput, ThreadsMoveWorkspaceInput}, methods::{ProjectsCreateFromThread, ThreadsMoveWorkspace}};
        use super::commands::outcome;
        let Some(remote) = self.remote(key) else { return };
        let thread_id = split(key).1.to_owned();
        let limit = Duration::from_secs(60);
        let work = async move {
            if let Some(target) = target {
                outcome(tokio::time::timeout(limit, remote.environment.call::<ThreadsMoveWorkspace>(&ThreadsMoveWorkspaceInput { target, thread_id })).await)
            } else {
                outcome(tokio::time::timeout(limit, remote.environment.call::<ProjectsCreateFromThread>(&ProjectsCreateFromThreadInput { thread_id })).await)
            }
        };
        self.ask(work, |this, result, cx| {
            if result == Outcome::Done {
                this.notify(Notice { title: "Thread workspace updated".into(), text: "".into(), is_error: false, copy: None, open: None }, cx);
            } else {
                this.report("change the workspace", result, cx);
            }
        }, cx);
    }
}
