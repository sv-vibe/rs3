//! What the shortcuts and the command palette need of the servers: their configuration, what can
//! be found on them, and ways to add a project.
use super::{Live, Notice, Remote, commands::{describe, new_id, on_thread}, iso, rows::{self, millis}};
use crate::{keys::rules::{self, Rule}, model::{Link, Model, now, split}};
use gpui_kit::{App, AppContext as _, Context, SharedString, Task};
use rs3_core::{net::State, search::{Issue, Message, Opens, Pick, PullRequest, Subject}};
use rs3_wire::{
    Rpc,
    generated::{OrchestrationV2ThreadHandoff as Handoff, OrchestrationV2ThreadShell as ThreadShell, RelationshipToParent, SettledOverride},
    methods::{FilesystemBrowse, OrchestrationSearchThreads, ProjectCloneStart, ProjectsCreateNew, ProjectsEnsureScratch, ProjectsMutate, ServerDiscoverSourceControl, SourceControlLookupRepository},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc, time::Duration};
use tokio::time::timeout;

const ANSWER_LIMIT: Duration = Duration::from_secs(60);
/// Only the newest pull requests of a thread are found by title.
const SEARCHED_TITLES: usize = 3;

/// What a server says about itself once connected, as far as this file's readers care.
#[derive(Clone, Debug, Default)]
pub struct Configured {
    pub rules: Arc<Vec<Rule>>,
    /// Rules of its keybindings file that it had to leave out.
    pub issues: usize,
    pub keybindings_path: String,
    pub is_windows: bool,
    /// Where new projects go. None on a server that cannot make them.
    pub new_projects: Option<String>,
    /// The folder for threads without a project.
    pub scratch: Option<String>,
}

impl Configured {
    /// Takes over a configuration event. True if it said something new.
    pub fn read(&mut self, event: &Value) -> bool {
        let mut seen = false;
        let (config, payload) = (&event["config"], &event["payload"]);
        for source in [config, payload] {
            if source["keybindings"].is_array() {
                self.rules = Arc::new(rules::with_defaults(rules::read(&source["keybindings"])));
                self.issues = source["issues"].as_array().map_or(0, Vec::len);
                seen = true;
            }
        }
        if config.is_object() {
            let text = |key: &str| config[key].as_str().map(str::to_owned);
            self.keybindings_path = text("keybindingsConfigPath").unwrap_or_default();
            self.is_windows = config["environment"]["platform"]["os"] == "windows";
            (self.new_projects, self.scratch) = (text("newProjectsRoot"), text("scratchWorkspaceRoot"));
            seen = true;
        }
        seen
    }
}

/// A thread the palette can find.
pub struct Found {
    /// `<environment>/<thread>`.
    pub key: SharedString,
    pub subject: Subject,
    pub project: SharedString,
    /// When something last happened in it, in milliseconds since the Unix epoch.
    pub active_at: i64,
}

/// What can be done with one thread now, and what there is to copy of it.
#[derive(Clone, Debug, Default)]
pub struct Record {
    pub is_pinned: bool,
    pub is_settled: bool,
    pub is_snoozed: bool,
    pub is_running: bool,
    pub is_unread: bool,
    pub can_mark_unread: bool,
    pub can_pin: bool,
    pub can_settle: bool,
    pub can_retitle: bool,
    pub is_retitling: bool,
    pub branch: Option<String>,
    pub folder: Option<String>,
    pub updated_at: String,
}

#[derive(Clone, Debug)]
pub struct Provider {
    pub kind: String,
    /// Why it cannot be used yet.
    pub problem: Option<String>,
}

pub struct Repository {
    pub name: String,
    pub url: String,
    pub ssh_url: String,
}

/// Where a clone comes from.
#[derive(Clone)]
pub enum Origin {
    Url(String),
    Provider { provider: String, repository: String },
}

fn set(text: &Option<Option<String>>) -> Option<&str> {
    text.as_ref()?.as_deref()
}

/// `filterSearchableThreads`: only what stands in the list on its own.
pub(crate) fn is_listed(thread: &ThreadShell) -> bool {
    let lineage = &thread.lineage;
    let is_nested = lineage.relationship_to_parent == Some(RelationshipToParent::Subagent) || lineage.side_chat == Some(true) || lineage.workflow_step == Some(true);
    !is_nested && thread.archived_at.is_none() && thread.deleted_at.is_none() && thread.delegated_from.is_none() && !matches!(thread.handoff, Some(Handoff::Departed(_)))
}

fn host(url: &str) -> Option<&str> {
    url.split_once("://").map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(rest))
}

/// `threadSearchPullRequests`.
fn pull_requests(thread: &ThreadShell) -> Vec<PullRequest> {
    let entry = |number: i64, repository: &str, url: &str, title: Option<String>| PullRequest { number, title, references: vec![format!("{repository}#{number}"), url.to_owned()] };
    let branch = thread.branch_pull_request.as_ref().and_then(Option::as_ref);
    let of_branch = || branch.map(|link| entry(link.number, &link.repository, &link.url, None)).into_iter().collect::<Vec<_>>();
    let links = thread.pull_requests.as_deref().unwrap_or_default();
    if links.is_empty() {
        let linked = thread.linked_pull_request.as_ref().and_then(Option::as_ref).map(|link| entry(link.number, &link.repository, &link.url, None));
        return of_branch().into_iter().chain(linked).collect();
    }
    let same = links.iter().position(|link| branch.is_some_and(|branch| link.number == branch.number && link.repository.eq_ignore_ascii_case(&branch.repository) && host(&link.url).is_some() && host(&link.url) == host(&branch.url)));
    let updated = |at: usize| millis(links[at].snapshot.as_ref().and_then(|snapshot| snapshot.updated_at.as_deref()).unwrap_or(&links[at].linked_at));
    let mut newest: Vec<usize> = (0..links.len()).filter(|at| links[*at].source.as_str() != "stack-dismissed").collect();
    newest.sort_by_key(|at| std::cmp::Reverse(updated(*at)));
    let rows = newest.into_iter().enumerate().map(|(place, at)| {
        let link = &links[at];
        let title = link.snapshot.as_ref().filter(|_| place < SEARCHED_TITLES).map(|snapshot| snapshot.title.clone());
        let mut found = entry(link.number, &link.repository, &link.url, title);
        found.references.extend(branch.filter(|branch| Some(at) == same && branch.url != link.url).map(|branch| branch.url.clone()));
        found
    });
    let rows: Vec<PullRequest> = rows.collect();
    if same.is_some() { rows } else { of_branch().into_iter().chain(rows).collect() }
}

fn active_at(thread: &ThreadShell) -> i64 {
    let at = [thread.latest_user_message_at.as_deref(), set(&thread.latest_run_requested_at), set(&thread.latest_run_started_at), set(&thread.latest_run_completed_at)];
    at.into_iter().flatten().map(millis).max().unwrap_or_else(|| millis(&thread.created_at))
}

pub(crate) fn subject(thread: &ThreadShell, project: Option<String>, environment: Option<String>) -> Subject {
    let sent = [thread.latest_user_message_at.as_deref(), Some(thread.updated_at.as_str())].into_iter().flatten().next().map(millis);
    let opens = thread.opens.as_ref().and_then(Option::as_ref).map(|opens| Opens {
        opened_at: opens.opened_at.0,
        scored_at: opens.scored_at.map(|at| at.0),
        score: opens.score.0,
        picks: opens.picks.iter().map(|pick| Pick { query: pick.query.clone(), at: pick.at.0 }).collect(),
    });
    Subject {
        id: thread.id.clone(),
        title: thread.title.clone(),
        branch: thread.branch.clone(),
        project,
        environment,
        pull_requests: pull_requests(thread),
        issues: thread.issues.iter().flatten().map(|issue| Issue { key: issue.display_key.clone(), title: issue.title.clone(), scope: issue.scope.clone(), url: issue.url.clone() }).collect(),
        activity_at: sent.map(|at| at as f64),
        untouched: thread.latest_user_message_at.is_some() && thread.latest_user_authored_message_at == Some(None) && opens.is_none(),
        opens,
        settled: thread.settled_override == Some(SettledOverride::Settled),
        pinned: set(&thread.pinned_at).is_some(),
        prepared: Default::default(),
    }
}

impl Remote {
    /// Calls a method with an input written as JSON, and turns a failure into a sentence.
    async fn call<R>(&self, input: Value) -> Result<R::Output, String>
    where
        R: Rpc<Input: DeserializeOwned + Send + Sync, Output: Send, Error: Serialize + Send> + 'static,
    {
        let input = serde_json::from_value::<R::Input>(input).map_err(|error| error.to_string())?;
        match timeout(ANSWER_LIMIT, self.environment.call::<R>(&input)).await {
            Ok(answer) => answer.map_err(|error| describe(&error)),
            Err(_) => Err("The server did not answer.".into()),
        }
    }

    /// Creates a project for a folder, which may not exist yet.
    async fn create_project(&self, folder: &str, title: &str) -> Result<String, String> {
        let id = new_id();
        let input = json!({ "type": "project.create", "commandId": new_id(), "projectId": id, "title": title, "workspaceRoot": folder, "createWorkspaceRootIfMissing": true, "defaultModelSelection": null });
        self.call::<ProjectsMutate>(input).await.map(|_| id)
    }
}

impl Live {
    /// Runs a call and hands back its result on the UI thread. Dropping the task forgets it.
    fn request<T: Send + 'static, F: Future<Output = Result<T, String>> + Send + 'static>(&self, environment: &str, cx: &App, call: impl FnOnce(Arc<Remote>) -> F) -> Task<Result<T, String>> {
        let Some(remote) = self.remote(&format!("{environment}/")) else { return Task::ready(Err("The environment is not connected.".into())) };
        let work = self.runtime.spawn(call(remote));
        cx.background_spawn(async move { work.await.unwrap_or_else(|error| Err(error.to_string())) })
    }

    pub fn configured(&self, environment: &str) -> Option<Configured> {
        self.remote(&format!("{environment}/"))?.facts.lock().unwrap().configured.clone()
    }

    pub fn has_capability(&self, environment: &str, name: &str) -> bool {
        self.remote(&format!("{environment}/")).is_some_and(|remote| remote.facts.lock().unwrap().capabilities[name] == true)
    }

    pub fn setting(&self, environment: &str, name: &str) -> Value {
        self.remote(&format!("{environment}/")).map(|remote| remote.facts.lock().unwrap().settings[name].clone()).unwrap_or_default()
    }

    /// Where a browser reaches the environment now.
    pub fn address(&self, environment: &str) -> Option<String> {
        let state = self.remote(&format!("{environment}/"))?.environment.state();
        match &*state.borrow() {
            State::Ready { address } => Some(address.trim_end_matches('/').to_owned()),
            _ => None,
        }
    }

    /// The page that signs a browser in, and a one-time code for it, never this device's own
    /// credential. They stay apart: other users of this computer can read the browser's command line.
    pub fn browser_code(&self, environment: &str, cx: &App) -> Task<Result<(String, String), String>> {
        let address = self.address(environment);
        self.request(environment, cx, async move |remote| {
            let address = address.ok_or("The environment is not connected.")?;
            let code = remote.http.pairing_code("Browser opened from the rs3 app").await.map_err(|failure| super::environment::explain(&failure))?;
            Ok((format!("{address}/pair"), code))
        })
    }

    /// Every thread that can be found, with the project it is in.
    pub fn findable(&self, model: &Model) -> Vec<Found> {
        let mut found = Vec::new();
        for joined in &self.joined {
            let remote = &joined.remote;
            let label = (model.environments.len() > 1).then(|| model.environments.iter().find(|known| known.id == remote.id).map(|known| model.name(known).to_string())).flatten();
            let scratch = remote.facts.lock().unwrap().configured.as_ref().and_then(|configured| configured.scratch.clone());
            let state = remote.shell.lock().unwrap();
            let Some(shell) = state.shell() else { continue };
            let titles = rows::project_titles(&shell.projects);
            let unnamed: Vec<&str> = shell.projects.iter().filter(|project| Some(&project.workspace_root) == scratch.as_ref()).map(|project| project.id.as_str()).collect();
            found.extend(shell.threads.iter().filter(|thread| is_listed(thread)).map(|thread| {
                let project = titles.get(&thread.project_id).cloned().unwrap_or_default();
                let searched = Some(project.to_string()).filter(|title| !title.is_empty() && !unnamed.contains(&thread.project_id.as_str()));
                Found { key: remote.key(&thread.id), subject: subject(thread, searched, label.clone()), project, active_at: active_at(thread) }
            }));
        }
        found
    }

    pub fn record(&self, key: &str) -> Option<Record> {
        let remote = self.remote(key)?;
        let state = remote.shell.lock().unwrap();
        let shell = state.shell()?;
        let thread = shell.threads.iter().find(|thread| thread.id == split(key).1)?;
        let facts = remote.facts.lock().unwrap();
        let can = |name: &str| facts.capabilities[name] == true;
        let (completed, seen) = (set(&thread.latest_run_completed_at).map(millis), set(&thread.last_visited_at).map(millis));
        let project = shell.projects.iter().find(|project| project.id == thread.project_id);
        let is_running = thread.active_run_id.is_some();
        Some(Record {
            is_pinned: set(&thread.pinned_at).is_some(),
            is_settled: thread.settled_override == Some(SettledOverride::Settled),
            is_snoozed: set(&thread.snoozed_until).is_some_and(|until| millis(until) > now()) && thread.pending_runtime_request.is_none(),
            is_running,
            is_unread: completed.zip(seen).is_some_and(|(completed, seen)| completed > seen),
            can_mark_unread: can("threadVisitedTracking") && completed.is_some() && !is_running && thread.latest_run_quiet != Some(true) && !matches!(thread.status.as_str(), "interrupted" | "cancelled"),
            can_pin: can("threadPinning"),
            can_settle: can("threadSettlement"),
            can_retitle: can("threadTitleRegeneration"),
            is_retitling: thread.title_regeneration.as_ref().is_some_and(Option::is_some),
            branch: thread.branch.clone(),
            folder: thread.worktree_path.clone().or(project.map(|project| project.workspace_root.clone())),
            updated_at: thread.updated_at.clone(),
        })
    }

    pub fn folder_of(&self, project: &str) -> Option<String> {
        let remote = self.remote(project)?;
        let state = remote.shell.lock().unwrap();
        state.shell()?.projects.iter().find(|held| held.id == split(project).1).map(|project| project.workspace_root.clone())
    }

    /// The folder a thread works in, or a new one will.
    pub fn work_folder(&self, key: &str) -> Option<String> {
        self.record(key).and_then(|record| record.folder).or_else(|| self.folder_of(&self.project_of(key)?))
    }

    /// The names of the skills the agents of an environment have in a thread's folder.
    pub fn skills(&self, key: &str) -> HashSet<String> {
        let folder = self.work_folder(key);
        let Some(remote) = self.remote(key) else { return HashSet::new() };
        let facts = remote.facts.lock().unwrap();
        let mut names = HashSet::new();
        for provider in &facts.providers {
            let here = provider.workspace_snapshots.iter().flatten().filter(|catalog| Some(&catalog.cwd) == folder.as_ref()).flat_map(|catalog| &catalog.skills);
            names.extend(provider.skills.iter().flatten().chain(here).map(|skill| skill.name.clone()));
        }
        names
    }

    /// The project of a thread, a new thread or a project.
    pub fn project_of(&self, key: &str) -> Option<SharedString> {
        let remote = self.remote(key)?;
        let id = split(key).1;
        if let Some(project) = id.strip_prefix("new:") {
            return Some(remote.key(project));
        }
        let state = remote.shell.lock().unwrap();
        state.shell()?.threads.iter().find(|thread| thread.id == id).map(|thread| remote.key(&thread.project_id))
    }

    /// Whether messages of the connected environments mention what is typed.
    pub fn search_messages(&self, typed: &str, model: &Model, cx: &App) -> Task<Result<Vec<Message>, String>> {
        let connected = model.environments.iter().filter(|known| known.link == Link::Connected);
        let several = model.environments.len() > 1;
        let calls: Vec<Task<Result<Vec<Message>, String>>> = connected
            .map(|known| {
                let mut input = json!({ "query": typed });
                if several {
                    input["environmentLabel"] = model.name(known).to_string().into();
                }
                self.request(&known.id, cx, async move |remote| {
                    let found = remote.call::<OrchestrationSearchThreads>(input).await?.matches;
                    let message = |found: rs3_wire::generated::OrchestrationThreadSearchMatch| Message {
                        thread: remote.key(&found.thread_id).to_string(),
                        by_user: found.source.as_str() == "user",
                        quality: found.quality.map_or(1., |quality| quality.0),
                        hits: found.hits.unwrap_or(1) as f64,
                        written_at: found.message_created_at.unwrap_or_default(),
                        snippet: found.snippet,
                    };
                    Ok(found.into_iter().map(message).collect())
                })
            })
            .collect();
        cx.background_spawn(async move {
            let answers = futures::future::join_all(calls).await;
            // One server that answers is enough to show something.
            match answers.iter().find_map(|answer| answer.as_ref().err()) {
                Some(error) if answers.iter().all(Result::is_err) => Err(error.clone()),
                _ => Ok(answers.into_iter().flatten().flatten().collect()),
            }
        })
    }

    pub fn browse(&self, environment: &str, folder: &str, cwd: Option<&str>, cx: &App) -> Task<Result<(String, Vec<(String, String)>), String>> {
        let mut input = json!({ "partialPath": folder });
        if let Some(cwd) = cwd {
            input["cwd"] = cwd.into();
        }
        self.request(environment, cx, async move |remote| {
            let found = remote.call::<FilesystemBrowse>(input).await?;
            Ok((found.parent_path, found.entries.into_iter().map(|entry| (entry.name, entry.full_path)).collect()))
        })
    }

    /// The Git hosts this server can clone from, and what keeps the others from working.
    pub fn providers(&self, environment: &str, cx: &App) -> Task<Result<Vec<Provider>, String>> {
        self.request(environment, cx, async move |remote| {
            let found = remote.call::<ServerDiscoverSourceControl>(json!({})).await?;
            let text = |value: Value| value["value"].as_str().or(value.as_str()).map(str::to_owned);
            let provider = |item: rs3_wire::generated::SourceControlProviderDiscoveryItem| {
                let problem = match () {
                    _ if item.status.as_str() != "available" => Some(item.install_hint),
                    _ if item.auth.status.as_str() == "unauthenticated" => Some(text(serde_json::to_value(&item.auth.detail).unwrap_or_default()).unwrap_or_else(|| format!("{} is not authenticated. Open Source Control settings for setup guidance.", item.label))),
                    _ => None,
                };
                Provider { kind: item.kind, problem }
            };
            Ok(found.source_control_providers.into_iter().map(provider).collect())
        })
    }

    pub fn look_up(&self, environment: &str, provider: &str, repository: &str, cx: &App) -> Task<Result<Repository, String>> {
        let input = json!({ "provider": provider, "repository": repository });
        self.request(environment, cx, async move |remote| {
            let found = remote.call::<SourceControlLookupRepository>(input).await?;
            Ok(Repository { name: found.name_with_owner, url: found.url, ssh_url: found.ssh_url })
        })
    }

    /// Starts a clone, which the server goes on with by itself. Returns the project's id.
    pub fn clone_project(&self, environment: &str, origin: Origin, folder: &str, title: &str, cx: &App) -> Task<Result<String, String>> {
        let mut input = json!({ "projectId": new_id(), "title": title, "createdAt": iso(now()), "destinationPath": folder });
        match origin {
            Origin::Url(url) => input["remoteUrl"] = url.into(),
            Origin::Provider { provider, repository } => (input["provider"], input["repository"]) = (provider.into(), repository.into()),
        }
        self.request(environment, cx, async move |remote| Ok(remote.call::<ProjectCloneStart>(input).await?.project_id))
    }

    pub fn add_project(&self, environment: &str, folder: &str, title: &str, cx: &App) -> Task<Result<String, String>> {
        let (folder, title) = (folder.to_owned(), title.to_owned());
        self.request(environment, cx, async move |remote| remote.create_project(&folder, &title).await)
    }

    /// Makes a repository with this name in the server's folder for new projects. Returns its
    /// project, its folder and why it has no first commit, if so.
    pub fn new_project(&self, environment: &str, name: &str, cx: &App) -> Task<Result<(String, String, Option<String>), String>> {
        let input = json!({ "name": name });
        self.request(environment, cx, async move |remote| {
            let made = remote.call::<ProjectsCreateNew>(input).await?;
            Ok((made.project_id, made.workspace_root, made.commit_error))
        })
    }

    /// The project that holds the threads without one.
    pub fn scratch_project(&self, environment: &str, cx: &App) -> Task<Result<String, String>> {
        self.request(environment, cx, async move |remote| Ok(remote.call::<ProjectsEnsureScratch>(json!({})).await?.project_id))
    }

    pub fn pin(&mut self, key: &str, pinned: bool, cx: &mut Context<Self>) {
        let (what, kind) = if pinned { ("pin thread", "thread.pin") } else { ("unpin thread", "thread.unpin") };
        self.command(key, what, |id| on_thread(kind, id, Value::Null), cx);
    }

    pub fn regenerate_title(&mut self, key: &str, cx: &mut Context<Self>) {
        self.command(key, "regenerate title", |id| on_thread("thread.metadata.update", id, json!({ "regenerateTitle": true })), cx);
    }

    /// Marks a thread as seen without opening it.
    pub fn mark_read(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(record) = self.record(key) else { return };
        self.command(key, "mark thread read", |id| on_thread("thread.visit", id, json!({ "visitedAt": record.updated_at })), cx);
    }

    pub fn tell(&self, notice: Notice, cx: &mut Context<Self>) {
        self.notify(notice, cx);
    }
}
