//! What a thread waits on, the answers to it, and what its next turn runs with.
use super::{Live, Notice, Remote, commands::new_id};
use crate::{
    model::{Change, Link, Setup, Thread, now, split},
    requests::{Answer, Choices, Favorite, Picked, Requests, Selection, wire::{self, Call}},
};
use gpui_kit::{App, Context, SharedString, Task};
use rs3_core::net::CallError;
use rs3_wire::{
    generated::{OrchestrationV2PendingRuntimeRequestSummaryKind as RequestKind, RuntimeMode},
    methods::{OrchestrationDispatchCommand, SecretsAnswerRequest, ServerUpdateSettings},
};
use serde_json::json;
use std::{collections::HashSet, time::Duration};
use tokio::time::timeout;

const ANSWER_LIMIT: Duration = Duration::from_secs(60);
const OPERATE: &str = "orchestration:operate";
const WRITE_SETTINGS: &str = "settings:write";

/// What the user picked for a thread's next message.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wish {
    pub model: Option<Selection>,
    pub mode: Option<RuntimeMode>,
}

/// All that the pickers' choices depend on. Comparing two is cheap; building the choices is not.
#[derive(Clone, PartialEq)]
pub struct Offer {
    thread: SharedString,
    /// Of the environment's configuration.
    version: u64,
    pub(crate) setup: Setup,
    can_change: bool,
}

/// A subagent of the open thread that waits for an approval.
pub struct Child {
    id: String,
    title: String,
    /// Changes when its approvals may have.
    stamp: String,
    pending: Option<Requests>,
}

impl Remote {
    /// Whether this sign-in may do something. The server decides; until it has said, assume so.
    pub(crate) fn may(&self, permission: &str) -> bool {
        self.facts.lock().unwrap().permissions.as_ref().is_none_or(|held| held.iter().any(|held| held == permission))
    }

    async fn child_requests(&self, thread: &str) -> Option<Requests> {
        let mut snapshot = self.http.thread_snapshot(thread, true, false).await.ok()??;
        rs3_wire::restore_snapshot(&mut snapshot.projection, snapshot.turn_items_omit_local_visible == Some(true));
        let projection = &snapshot.projection;
        Some(wire::pending(thread, &projection.runtime_requests, projection.turn_items.iter()))
    }
}

/// What came of an answer: words for the user, or that nobody knows.
enum Answered {
    Done,
    Failed(Option<String>),
    Unknown,
}

fn answered<T, E>(result: Result<Result<T, CallError<E>>, tokio::time::error::Elapsed>, words: impl Fn(&E) -> Option<String>) -> Answered {
    match result {
        Ok(Ok(_)) => Answered::Done,
        Ok(Err(CallError::Failed(error))) => Answered::Failed(words(&error)),
        // The other errors can quote the call, which may hold a secret.
        Ok(Err(CallError::NotConnected | CallError::Defect(_))) => Answered::Failed(None),
        Ok(Err(CallError::Lost | CallError::Unreadable(_))) | Err(_) => Answered::Unknown,
    }
}

impl Live {
    /// What the open thread waits on, its subagents' approvals included.
    pub fn requests(&self, key: &str, cx: &App) -> Requests {
        let model = self.model.read(cx);
        let mut requests = model.details(key).map(|details| details.requests.clone()).unwrap_or_default();
        if let Some(children) = self.children.get(key) {
            for child in children {
                requests.add_subagent(&child.title, child.pending.clone().unwrap_or_default());
            }
        }
        if let Some(remote) = self.remote(key) {
            (requests.can_answer, requests.can_remember) = (remote.may(OPERATE) && !self.is_closed(key), remote.may(WRITE_SETTINGS));
        }
        requests
    }

    /// Answers a request of the open thread or of a subagent of it.
    pub fn answer(&mut self, scope: &str, answer: Answer, cx: &mut Context<Self>) -> Task<Result<(), Option<SharedString>>> {
        let Some(remote) = self.remote(scope) else { return Task::ready(Err(None)) };
        let call = wire::call(answer, new_id());
        let work = self.runtime.spawn(async move {
            let environment = &remote.environment;
            match call {
                Call::Dispatch(command) => answered(timeout(ANSWER_LIMIT, environment.call::<OrchestrationDispatchCommand>(&command)).await, wire::dispatch_failure),
                Call::Secret(input) => answered(timeout(ANSWER_LIMIT, environment.call::<SecretsAnswerRequest>(&input)).await, wire::secret_failure),
            }
        });
        cx.spawn(async move |this, cx| match work.await.unwrap_or(Answered::Failed(None)) {
            Answered::Done => Ok(()),
            Answered::Failed(words) => Err(words.map(Into::into)),
            Answered::Unknown => {
                let notice = Notice::error("Not confirmed: your answer", "The connection dropped before this finished. It may still have arrived; the request closes once it has.");
                let _ = this.update(cx, |this, cx| this.notify(notice, cx));
                Err(None)
            }
        })
    }

    /// What the thread's next message runs with, picks included. None before anything is known of it.
    pub fn offer(&self, key: &SharedString, cx: &App) -> Option<Offer> {
        let remote = self.remote(key)?;
        let model = self.model.read(cx);
        let mut setup = model.details(key).and_then(|details| details.setup.clone()).or_else(|| remote.setup(split(key).1))?;
        let wish = self.wishes.get(key).cloned().unwrap_or_default();
        setup.selection = wish.model.unwrap_or(setup.selection);
        setup.mode = wish.mode.unwrap_or(setup.mode);
        let is_connected = model.environment(key).is_some_and(|known| known.link == Link::Connected);
        let version = remote.facts.lock().unwrap().version;
        Some(Offer { thread: key.clone(), version, setup, can_change: is_connected && remote.may(OPERATE) })
    }

    pub(crate) fn carry_model(&mut self, from: &SharedString, to: &SharedString, cx: &App) {
        if let Some(offer) = self.offer(from, cx) {
            self.wishes.insert(to.clone(), Wish { model: Some(offer.setup.selection), mode: Some(offer.setup.mode) });
        }
    }

    pub fn choices(&self, offer: &Offer) -> Choices {
        let Some(remote) = self.remote(&offer.thread) else { return Choices::default() };
        let facts = remote.facts.lock().unwrap();
        let Setup { selection, reported, mode, started } = offer.setup.clone();
        let mut choices = wire::choices(&facts.providers, facts.profiles.as_ref(), facts.policy.as_ref(), selection, reported, mode, started, offer.can_change);
        choices.can_prefer = facts.permissions.as_ref().is_none_or(|held| held.iter().any(|held| held == WRITE_SETTINGS));
        let text = |value: &serde_json::Value| SharedString::from(value.as_str().unwrap_or_default().to_owned());
        let favorites = facts.settings["favorites"].as_array().into_iter().flatten();
        choices.favorites = favorites.map(|favorite| (text(&favorite["provider"]), text(&favorite["model"]))).collect();
        for instance in &mut choices.instances {
            let hidden = facts.settings["providerModelPreferences"][instance.id.as_ref()]["hiddenModels"].as_array();
            let hidden: HashSet<&str> = hidden.into_iter().flatten().filter_map(|model| model.as_str()).collect();
            let chosen = choices.selection.model.as_ref();
            instance.models.retain(|model| model.is_custom || !hidden.contains(model.slug.as_str()) || model.slug == chosen);
        }
        choices
    }

    /// Keeps a pick for the thread's next message.
    pub fn pick(&mut self, key: &SharedString, picked: Picked, cx: &mut Context<Self>) {
        let wish = self.wishes.entry(key.clone()).or_default();
        match picked {
            Picked::Model(selection) => wish.model = Some(selection),
            Picked::Mode(mode) => wish.mode = Some(mode),
        }
        self.model.update(cx, |_, cx| cx.emit(Change::Details(key.clone())));
    }

    /// Puts a model among the environment's favorites, or takes it out.
    pub fn favor(&self, key: &str, favorite: &Favorite, cx: &mut Context<Self>) {
        let Some(remote) = self.remote(key) else { return };
        let Favorite { instance, model, on } = favorite;
        let input = serde_json::from_value(json!({ "patch": { "setModelFavorites": [{ "provider": instance, "model": model, "favorite": on }] } }));
        let work = self.runtime.spawn(async move { timeout(ANSWER_LIMIT, remote.environment.call::<ServerUpdateSettings>(&input.ok()?)).await.ok()?.ok() });
        cx.spawn(async move |this, cx| {
            if !matches!(work.await, Ok(Some(_))) {
                let _ = this.update(cx, |this, cx| this.notify(Notice::error("Favorites not saved", "The server did not save the change. Try again."), cx));
            }
        })
        .detach();
    }

    /// Looks up what the open thread's waiting subagents ask. The list only says that they do.
    pub(super) fn watch_children(&mut self, open: SharedString, cx: &mut Context<Self>) {
        let Some(remote) = self.remote(&open) else { return };
        let waiting: Vec<Child> = {
            let shell = remote.shell.lock().unwrap();
            let threads = shell.shell().into_iter().flat_map(|shell| &shell.threads);
            let children = threads.filter(|thread| thread.lineage.parent_thread_id.as_deref() == Some(split(&open).1));
            let asking = children.filter_map(|thread| Some((thread, thread.pending_runtime_request.as_ref().filter(|request| request.kind != RequestKind::UserInput)?)));
            asking.map(|(thread, request)| Child { id: thread.id.clone(), title: thread.title.clone(), stamp: format!("{} {}", request.id, thread.updated_at), pending: None }).collect()
        };
        let children = self.children.entry(open.clone()).or_default();
        let old = std::mem::replace(children, waiting);
        for child in &mut *children {
            // What was known shows until the new answer is here.
            let known = old.iter().find(|old| old.id == child.id);
            child.pending = known.and_then(|known| known.pending.clone());
            if known.is_some_and(|known| known.stamp == child.stamp && known.pending.is_some()) {
                continue;
            }
            let (remote, open, id, stamp) = (remote.clone(), open.clone(), child.id.clone(), child.stamp.clone());
            let work = self.runtime.spawn(async move { remote.child_requests(&id).await.map(|pending| (id, pending)) });
            cx.spawn(async move |this, cx| {
                let Ok(Some((id, pending))) = work.await else { return };
                let _ = this.update(cx, |this, cx| {
                    if let Some(child) = this.children.get_mut(&open).into_iter().flatten().find(|child| child.id == id && child.stamp == stamp) {
                        child.pending = Some(pending);
                        this.model.update(cx, |_, cx| cx.emit(Change::Details(open)));
                    }
                });
            })
            .detach();
        }
        if !old.is_empty() || !children.is_empty() {
            self.model.update(cx, |_, cx| cx.emit(Change::Details(open)));
        }
    }

    /// Gives a subagent's thread, which the list leaves out, a row so it can be opened.
    pub fn show_child(&mut self, scope: &str, id: &str, cx: &mut Context<Self>) -> Option<SharedString> {
        let remote = self.remote(scope)?;
        let key = remote.key(id);
        let parent = self.model.read(cx).thread(scope).cloned()?;
        if self.model.read(cx).thread(&key).is_none() {
            let title = remote.shell.lock().unwrap().shell()?.threads.iter().find(|thread| thread.id == id)?.title.clone();
            let row = Thread { id: key.clone(), title: title.into(), project: parent.project, environment: parent.environment, updated_at: now(), ..Default::default() };
            self.model.update(cx, |model, cx| {
                model.drafts.push(row);
                cx.emit(Change::Threads);
            });
        }
        Some(key)
    }

    /// The open thread's page in the web app its server hosts.
    pub fn web_page(&self, scope: &str, cx: &App) -> Option<String> {
        let address = self.model.read(cx).environment(scope)?.address.clone();
        let mut page = url::Url::parse(&address).ok()?;
        let (environment, thread) = split(scope);
        page.path_segments_mut().ok()?.clear().extend([environment, thread]);
        Some(page.into())
    }
}

