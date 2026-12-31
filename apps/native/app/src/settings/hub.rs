//! Follows each environment's configuration while Settings is open, and saves changes to it.
use super::rpc::{UpdateSettings, WatchConfig};
use crate::{
    live::{Live, Notice, describe, explain},
    model::{Change as ModelChange, Link},
};
use futures::{StreamExt as _, channel::mpsc::{UnboundedSender, unbounded}};
use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, SharedString, Subscription};
use rs3_core::{
    net::{CallError, Environment, Http},
    settings::{Object, config, contract, patch, same, scope::Scope, scoped::{self, Change, Newest}},
};
use rs3_wire::Rpc;
use serde_json::Value;
use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};
use tokio::task::JoinHandle;

const SAVE_LIMIT: Duration = Duration::from_secs(60);

/// One environment as Settings follows it.
pub struct Remote {
    pub id: String,
    pub label: SharedString,
    pub address: SharedString,
    pub link: Link,
    reach: Option<(Environment, Http)>,
    pub config: Option<Value>,
    /// What this device may do there: `/api/auth/session`.
    pub session: Option<Value>,
    newest: Newest,
    is_saving: bool,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.tasks.iter().for_each(|task| task.abort());
    }
}

impl Remote {
    pub fn is_connected(&self) -> bool {
        self.link == Link::Connected
    }

    /// A part of its configuration. Null until it is known.
    pub fn config(&self, key: &str) -> &Value {
        self.config.as_ref().map_or(&Value::Null, |config| &config[key])
    }

    pub fn can(&self, capability: &str) -> bool {
        self.config("environment")["capabilities"][capability] == true
    }

    /// Whether this device's sign-in has an access scope.
    pub fn may(&self, access: &str) -> bool {
        self.permissions().contains(&access)
    }

    pub fn permissions(&self) -> Vec<&str> {
        self.session.as_ref().map(granted).unwrap_or_default()
    }

    pub fn policy(&self) -> &Value {
        self.config("managedPolicy")
    }
}

/// What a session, client or pairing link may do. Older servers name only the wider scopes.
pub fn granted(holder: &Value) -> Vec<&str> {
    let list = holder["permissions"].as_array().or(holder["scopes"].as_array());
    list.into_iter().flatten().filter_map(Value::as_str).collect()
}

enum News {
    Config(Value),
    Session(Value),
}

#[derive(Clone)]
pub struct Shortcut {
    pub command: String,
    pub key: String,
}

struct Save {
    shortcut: Option<Shortcut>,
    id: u64,
    environment: String,
    scope: Scope,
    change: Change,
    is_device_page: bool,
    /// Set once it is sent. Until then it is planned again over the saves before it.
    sent: Option<Value>,
    outcome: Rc<RefCell<Outcome>>,
}

/// How one change went on all the environments it is for.
#[derive(Default)]
struct Outcome {
    left: usize,
    saved: Vec<String>,
    failed: Vec<String>,
}

pub enum Event {
    /// A save was refused, so a field that shows a draft has to show the saved value again.
    Refused,
}

pub struct Hub {
    pub live: Entity<Live>,
    pub remotes: Vec<Remote>,
    /// Settings of this device that differ from the defaults.
    pub client: Object,
    queue: Vec<Save>,
    saves: u64,
    news: UnboundedSender<(String, News)>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Event> for Hub {}

impl Hub {
    pub fn new(live: Entity<Live>, cx: &mut Context<Self>) -> Self {
        let (news, mut incoming) = unbounded::<(String, News)>();
        cx.spawn(async move |this, cx| {
            while let Some((id, news)) = incoming.next().await {
                let apply = |this: &mut Self, cx: &mut Context<Self>| {
                    let Some(remote) = this.remotes.iter_mut().find(|remote| remote.id == id) else { return };
                    let is_new = match news {
                        News::Config(event) => config::apply(&mut remote.config, &event),
                        News::Session(session) => remote.session.replace(session.clone()) != Some(session),
                    };
                    if is_new {
                        cx.notify();
                    }
                };
                if this.update(cx, apply).is_err() {
                    break;
                }
            }
        })
        .detach();
        let model = live.read(cx).model.clone();
        let watching = cx.subscribe(&model, |this, _, change, cx| {
            if matches!(change, ModelChange::Environments) {
                this.sync(cx);
            }
        });
        cx.observe_global::<crate::preferences::Current>(|this, cx| {
            let prefs = &crate::preferences::get(cx).sidebar;
            this.client.insert("boringSidebarEnabled".into(), serde_json::json!(prefs.by_project));
            this.client.insert("sidebarProjectGroupingMode".into(), serde_json::json!(prefs.grouping));
            cx.notify();
        }).detach();
        let client = crate::preferences::device(cx);
        let mut this = Self { live, remotes: vec![], client, queue: vec![], saves: 0, news, _subscriptions: vec![watching] };
        this.sync(cx);
        this
    }

    /// Takes up environments that came, went, or changed their connection.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let live = self.live.read(cx);
        let known = live.model.read(cx).environments.clone();
        let mut old = std::mem::take(&mut self.remotes);
        for known in known {
            let held = old.iter().position(|remote| remote.id == known.id.as_ref()).map(|at| old.remove(at));
            let mut remote = held.unwrap_or_else(|| Remote {
                id: known.id.to_string(), label: known.label.clone(), address: known.address.clone(), link: Link::Off, reach: None,
                config: None, session: None, newest: Newest::default(), is_saving: false, tasks: vec![],
            });
            let was_off = remote.link == Link::Off;
            (remote.label, remote.address, remote.link) = (known.label, known.address, known.link);
            if remote.link == Link::Off {
                remote.tasks.drain(..).for_each(|task| task.abort());
                (remote.reach, remote.config, remote.session) = (None, None, None);
            } else if was_off && let Some((environment, http)) = live.reach(&remote.id) {
                remote.reach = Some((environment.clone(), http.clone()));
                let (id, news) = (remote.id.clone(), self.news.clone());
                remote.tasks = vec![live.runtime().spawn(follow(id, environment, http, news))];
            }
            self.remotes.push(remote);
        }
        cx.notify();
    }

    pub fn remote(&self, id: &str) -> Option<&Remote> {
        self.remotes.iter().find(|remote| remote.id == id)
    }

    /// Every environment with its settings as they will be once all saves have arrived.
    pub fn environments(&self) -> Vec<scoped::Environment> {
        self.remotes.iter().map(|remote| self.environment(remote, u64::MAX)).collect()
    }

    fn environment(&self, remote: &Remote, before: u64) -> scoped::Environment {
        let mut environment = scoped::Environment {
            id: remote.id.clone(),
            label: remote.label.to_string(),
            is_connected: remote.is_connected() && remote.config.is_some(),
            version: remote.config("environment")["serverVersion"].as_str().map(str::to_owned),
            settings: remote.config.as_ref().map(|config| remote.newest.settings(&config["settings"])),
        };
        for save in self.queue.iter().filter(|save| save.environment == remote.id && save.id < before) {
            let planned = save.sent.clone().or_else(|| planned(save, &environment).map(|write| write.patch));
            if let (Some(settings), Some(planned)) = (&mut environment.settings, planned) {
                *settings = patch::apply(settings, &planned);
            }
        }
        environment
    }

    pub fn client(&self, key: &str) -> Value {
        self.client.get(key).unwrap_or(contract().default(key)).clone()
    }

    /// Saves a setting of this device.
    pub fn save_client(&mut self, changes: Object, cx: &mut Context<Self>) {
        crate::preferences::save_device(&self.live, &changes, cx);
        for (key, value) in changes {
            if same(&value, contract().default(&key)) { drop(self.client.remove(&key)) } else { drop(self.client.insert(key, value)) }
        }
        cx.notify();
    }

    pub fn save(&mut self, scope: &Scope, change: Change, is_device_page: bool, cx: &mut Context<Self>) {
        self.save_with_shortcut(scope, change, is_device_page, None, cx);
    }

    pub fn save_with_shortcut(&mut self, scope: &Scope, change: Change, is_device_page: bool, shortcut: Option<Shortcut>, cx: &mut Context<Self>) {
        let plan = scoped::plan(scope, &self.environments(), &change, is_device_page);
        if let Some(why) = plan.refused {
            self.tell(Notice::failed("Setting not saved", why), cx);
            cx.emit(Event::Refused);
            return;
        }
        if !plan.client.is_empty() {
            self.save_client(plan.client, cx);
        }
        let outcome = Rc::new(RefCell::new(Outcome { left: plan.writes.len(), ..Default::default() }));
        for write in plan.writes {
            self.saves += 1;
            self.queue.push(Save { shortcut: shortcut.clone(), id: self.saves, environment: write.environment.clone(), scope: scope.clone(), change: change.clone(), is_device_page, sent: None, outcome: outcome.clone() });
            self.send_next(&write.environment, cx);
        }
        cx.notify();
    }

    fn send_next(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(at) = self.queue.iter().position(|save| save.environment == id) else { return };
        let Some(remote) = self.remotes.iter().position(|remote| remote.id == id && !remote.is_saving) else {
            if self.remote(id).is_none() {
                self.queue.retain(|save| save.environment != id);
            }
            return;
        };
        let remote = &self.remotes[remote];
        let save_id = self.queue[at].id;
        let before = remote.config("settings").clone();
        let environment = self.environment(remote, save_id);
        let reach = remote.reach.clone();
        let write = planned(&self.queue[at], &environment);
        let missing = write.as_ref().is_some_and(|write| scoped::required_access(&write.patch).iter().any(|access| !remote.may(access)));
        let refused = match &write {
            _ if missing => Some("This connection lacks permission to change these settings."),
            Some(_) if reach.is_some() => None,
            _ => Some("The environment is not connected."),
        };
        if let Some(why) = refused {
            return self.finish(save_id, id, Err(why.into()), cx);
        }
        let (Some(write), Some((connection, _))) = (write, reach) else { return };
        self.queue[at].sent = Some(write.patch.clone());
        self.remotes.iter_mut().filter(|remote| remote.id == id).for_each(|remote| remote.is_saving = true);
        let input = serde_json::json!({ "patch": write.patch });
        let work = async move { tokio::time::timeout(SAVE_LIMIT, connection.call::<UpdateSettings>(&input)).await };
        let id = id.to_owned();
        self.ask(work, move |this, result, cx| {
            let result = match result {
                Ok(Ok(saved)) => {
                    let dropped = scoped::dropped(&write, &saved);
                    if let Some(remote) = this.remotes.iter_mut().find(|remote| remote.id == id) {
                        let copy = remote.config("settings").clone();
                        remote.newest.saved(&write.previous, &before, &copy, saved);
                    }
                    if dropped.is_empty() { Ok(()) } else { Err("This environment does not support this setting. Update rs3 on it.".into()) }
                }
                Ok(Err(error)) => Err(describe(&error)),
                Err(_) => Err("The server took too long to answer.".into()),
            };
            this.remotes.iter_mut().filter(|remote| remote.id == id).for_each(|remote| remote.is_saving = false);
            this.finish(save_id, &id, result, cx);
        }, cx);
    }

    fn finish(&mut self, save: u64, id: &str, result: Result<(), String>, cx: &mut Context<Self>) {
        let Some(at) = self.queue.iter().position(|held| held.id == save) else { return };
        let saved = self.queue.remove(at);
        if result.is_ok() && let Some(shortcut) = saved.shortcut {
            self.bind(id, shortcut, cx);
        }
        let outcome = saved.outcome;
        let label = self.remote(id).map(|remote| remote.label.to_string()).unwrap_or_default();
        {
            let mut outcome = outcome.borrow_mut();
            outcome.left -= 1;
            match result {
                Ok(()) => outcome.saved.push(label),
                Err(why) => outcome.failed.push(format!("Could not save on {label}: {why}")),
            }
            if outcome.left == 0 && !outcome.failed.is_empty() {
                let title = if outcome.saved.is_empty() { "Setting not saved" } else { "Setting saved on some environments" };
                let mut lines = outcome.failed.clone();
                if !outcome.saved.is_empty() {
                    lines.push(format!("Saved on {}.", outcome.saved.join(", ")));
                }
                self.tell(Notice::failed(title, lines.join("\n")), cx);
                cx.emit(Event::Refused);
            }
        }
        self.send_next(id, cx);
        cx.notify();
    }

    pub fn shortcut(&self, id: &str, command: &str) -> Option<String> {
        let bindings = self.remote(id)?.config("keybindings").as_array()?;
        let binding = bindings.iter().rev().find(|row| row["command"] == command && row["whenAst"].is_null())?;
        Some(rs3_core::settings::keys::input(&binding["shortcut"]))
    }

    fn bind(&self, id: &str, shortcut: Shortcut, cx: &mut Context<Self>) {
        let Shortcut { command, key } = shortcut;
        let old = self.shortcut(id, &command);
        if old.as_deref().unwrap_or_default() == key { return; }
        let previous = serde_json::json!({ "command": command, "key": old });
        let work = if key.is_empty() {
            self.call::<super::rpc::RemoveKeybinding>(id, previous, cx)
        } else {
            let mut input = serde_json::json!({ "command": command, "key": key });
            if old.is_some() { input["replace"] = previous; }
            self.call::<super::rpc::UpsertKeybinding>(id, input, cx)
        };
        cx.spawn(async move |this, cx| {
            if let Err(why) = work.await {
                let _ = this.update(cx, |this, cx| this.tell(Notice::failed("Action saved, but its shortcut could not be updated", why), cx));
            }
        }).detach();
    }

    pub fn tell(&self, notice: Notice, cx: &mut Context<Self>) {
        self.live.update(cx, |live, cx| live.tell(notice, cx));
    }

    /// Runs `work` on the network's runtime and hands its result to `then` here.
    pub fn ask<T: Send + 'static>(&self, work: impl Future<Output = T> + Send + 'static, then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        let work = self.live.read(cx).runtime().spawn(work);
        cx.spawn(async move |this, cx| {
            if let Ok(result) = work.await {
                let _ = this.update(cx, |this, cx| then(this, result, cx));
            }
        })
        .detach();
    }

    /// Calls one server. It never repeats a call.
    pub fn call<R>(&self, id: &str, input: Value, cx: &App) -> gpui_kit::Task<Result<Value, String>>
    where
        R: Rpc<Input = Value, Output = Value, Error = Value> + 'static,
    {
        let work = self.try_call::<R>(id, input, cx);
        cx.background_spawn(async move {
            work.await.map_err(|error| match error {
                CallError::NotConnected => "The environment is not connected.".into(),
                error => describe(&error),
            })
        })
    }

    /// The same, for a caller that acts on why it failed.
    pub fn try_call<R>(&self, id: &str, input: Value, cx: &App) -> gpui_kit::Task<Result<Value, CallError<Value>>>
    where
        R: Rpc<Input = Value, Output = Value, Error = Value> + 'static,
    {
        let Some((connection, _)) = self.remote(id).and_then(|remote| remote.reach.clone()) else {
            return gpui_kit::Task::ready(Err(CallError::NotConnected));
        };
        let work = self.live.read(cx).runtime().spawn(async move { connection.call::<R>(&input).await });
        cx.background_spawn(async move { work.await.unwrap_or_else(|error| Err(CallError::Defect(error.to_string()))) })
    }

    /// Calls one of a server's HTTP endpoints: posts `body` if there is one.
    pub fn http(&self, id: &str, path: &'static str, body: Option<Value>, cx: &App) -> gpui_kit::Task<Result<Value, String>> {
        let Some((_, http)) = self.remote(id).and_then(|remote| remote.reach.clone()) else {
            return gpui_kit::Task::ready(Err("The environment is not connected.".into()));
        };
        let work = self.live.read(cx).runtime().spawn(async move { http.json(path, body).await.map_err(|failure| explain(&failure)) });
        cx.background_spawn(async move { work.await.unwrap_or_else(|error| Err(error.to_string())) })
    }

    /// Follows a stream of one server until the returned handle is dropped.
    pub fn watch<R>(&self, id: &str, input: Value, hear: impl Fn(Result<Value, String>, &mut App) + 'static, cx: &App) -> Option<Watching>
    where
        R: Rpc<Input = Value, Output = Value, Error = Value> + 'static,
    {
        let (connection, _) = self.remote(id)?.reach.clone()?;
        let (tell, mut heard) = unbounded();
        let task = self.live.read(cx).runtime().spawn(async move {
            let mut stream = connection.subscribe::<R>(move || input.clone());
            while let Some(event) = stream.next().await {
                if tell.unbounded_send(event.map_err(|error| describe(&error))).is_err() {
                    return;
                }
            }
        });
        let hearing = cx.spawn(async move |cx| {
            while let Some(event) = heard.next().await {
                cx.update(|cx| hear(event, cx));
            }
        });
        Some(Watching { task: Arc::new(task), _hearing: hearing })
    }
}

pub struct Watching {
    task: Arc<JoinHandle<()>>,
    _hearing: gpui_kit::Task<()>,
}

impl Drop for Watching {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn planned(save: &Save, environment: &scoped::Environment) -> Option<scoped::Write> {
    scoped::plan(&save.scope, std::slice::from_ref(environment), &save.change, save.is_device_page).writes.pop()
}

async fn follow(id: String, environment: Environment, http: Http, news: UnboundedSender<(String, News)>) {
    let mut stream = environment.subscribe::<WatchConfig>(config::subscription);
    while let Some(event) = stream.next().await {
        let Ok(event) = event else { continue };
        // A new session starts with a snapshot, and its rights may be other ones.
        if event["type"] == "snapshot" && let Ok(session) = http.json("/api/auth/session", None).await {
            let _ = news.unbounded_send((id.clone(), News::Session(session)));
        }
        if news.unbounded_send((id.clone(), News::Config(event))).is_err() {
            return;
        }
    }
}
