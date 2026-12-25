//! Which terminals each thread has, on the server and on screen here.
use super::{session, surface::{self, Surface}};
use crate::{live::{Live, Notice, terminal as server}, model::{Change, split}};
use futures::StreamExt as _;
use gpui_kit::*;
use rs3_core::terminal::layout::{Layout, Split, Thread, default_name, next_id};
use rs3_wire::{generated::{TerminalMetadataStreamEvent as Listed, TerminalSummary}, methods::SubscribeTerminalMetadata};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use tokio::task::JoinHandle;

/// Terminals kept ready though hidden, so that going back to one is instant.
const KEPT: usize = 8;
const SAVED_AS: &str = "terminals";

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    threads: BTreeMap<String, Thread>,
    /// Names given here, by thread and terminal.
    names: BTreeMap<String, String>,
}

/// What an environment runs, as it last said.
struct Listing {
    task: JoinHandle<()>,
    manager: Option<String>,
    /// None until the first list.
    terminals: Option<Vec<TerminalSummary>>,
}

impl Drop for Listing {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub struct AddToChat {
    pub record: Option<serde_json::Value>,
    pub thread: SharedString,
    pub text: SharedString,
}

struct Held {
    thread: SharedString,
    surface: Entity<Surface>,
    _events: Subscription,
}

pub struct Terminals {
    pub live: Entity<Live>,
    saved: Saved,
    listings: HashMap<String, Listing>,
    /// The least recently shown first.
    surfaces: Vec<Held>,
    /// Closed to start again under the same name.
    restarting: HashSet<(SharedString, String)>,
    save: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<AddToChat> for Terminals {}

fn name_key(thread: &str, id: &str) -> String {
    format!("{thread} {id}")
}

impl Terminals {
    pub fn new(live: Entity<Live>, cx: &mut Context<Self>) -> Self {
        let saved = live.read(cx).store().map(|store| store.local.get::<Saved>(SAVED_AS)).unwrap_or_default();
        let model = live.read(cx).model.clone();
        let subscriptions = [
            cx.subscribe(&model, |_, _, change, cx| {
                if matches!(change, Change::Environments | Change::Threads) {
                    cx.notify();
                }
            }),
            cx.subscribe(&live, |this, _, event, cx| {
                if let crate::live::Event::Removed(thread) = event {
                    this.forget(thread, cx);
                }
            }),
        ];
        Self { live, saved, listings: HashMap::new(), surfaces: vec![], restarting: HashSet::new(), save: None, _subscriptions: subscriptions }
    }

    pub fn layout(&self, thread: &str) -> Layout {
        self.saved.threads.get(thread).map(|thread| thread.layout.clone()).unwrap_or_default()
    }

    pub fn may_operate(&self, thread: &str, cx: &App) -> bool {
        self.live.read(cx).may(thread, server::OPERATE)
    }

    pub fn may_look(&self, thread: &str, cx: &App) -> bool {
        self.may_operate(thread, cx) || self.live.read(cx).may(thread, server::READ)
    }

    pub fn change<R>(&mut self, thread: &str, change: impl FnOnce(&mut Thread) -> R, cx: &mut Context<Self>) -> R {
        let result = change(self.saved.threads.entry(thread.into()).or_default());
        self.keep(cx);
        cx.notify();
        result
    }

    /// Saves the arrangement a moment later, once for a burst of changes.
    fn keep(&mut self, cx: &mut Context<Self>) {
        self.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
            let _ = this.update(cx, |this, cx| {
                let live = this.live.read(cx);
                let Some(store) = live.store() else { return };
                store.local.set(SAVED_AS, &this.saved);
                live.handle().spawn_blocking(move || {
                    if let Err(error) = store.local.save(SAVED_AS) {
                        eprintln!("the terminals' arrangement was not saved: {error}");
                    }
                });
            });
        }));
    }

    fn forget(&mut self, thread: &str, cx: &mut Context<Self>) {
        self.saved.threads.remove(thread);
        self.saved.names.retain(|key, _| key.split(' ').next() != Some(thread));
        self.surfaces.retain(|held| held.thread != thread);
        self.keep(cx);
        cx.notify();
    }

    /// Follows what the thread's environment runs.
    pub fn follow(&mut self, thread: &str, cx: &mut Context<Self>) {
        let environment = split(thread).0.to_owned();
        // A finished task was refused, or its connection was removed.
        if self.listings.get(&environment).is_some_and(|listing| !listing.task.is_finished()) || !self.may_look(thread, cx) {
            return;
        }
        let live = self.live.read(cx);
        let Some(connection) = live.environment(thread) else { return };
        let (tell, mut told) = futures::channel::mpsc::unbounded();
        let mut events = connection.subscribe::<SubscribeTerminalMetadata>(Default::default);
        let task = live.handle().spawn(async move {
            while let Some(event) = events.next().await {
                if let Ok(event) = event
                    && tell.unbounded_send(event).is_err()
                {
                    return;
                }
            }
        });
        let name = environment.clone();
        cx.spawn(async move |this, cx| {
            while let Some(event) = told.next().await {
                if this.update(cx, |this, cx| this.list(&name, event, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        self.listings.insert(environment, Listing { task, manager: None, terminals: None });
    }

    fn list(&mut self, environment: &str, event: Listed, cx: &mut Context<Self>) {
        let Some(listing) = self.listings.get_mut(environment) else { return };
        let mut touched = HashSet::new();
        match event {
            Listed::Snapshot(event) => {
                listing.manager = event.manager_id;
                touched.extend(listing.terminals.iter().flatten().chain(&event.terminals).map(|terminal| terminal.thread_id.clone()));
                let own = format!("{environment}/");
                touched.extend(self.saved.threads.keys().filter_map(|key| key.strip_prefix(&own)).map(str::to_owned));
                listing.terminals = Some(event.terminals);
            }
            Listed::Upsert(event) => {
                touched.insert(event.terminal.thread_id.clone());
                let terminals = listing.terminals.get_or_insert_default();
                match terminals.iter_mut().find(|held| held.thread_id == event.terminal.thread_id && held.terminal_id == event.terminal.terminal_id) {
                    Some(held) => *held = event.terminal,
                    None => terminals.push(event.terminal),
                }
            }
            Listed::Remove(event) => {
                touched.insert(event.thread_id.clone());
                listing.terminals.iter_mut().for_each(|terminals| terminals.retain(|held| held.thread_id != event.thread_id || held.terminal_id != event.terminal_id));
            }
            Listed::Unknown(_) => return,
        }
        let manager = listing.manager.clone();
        for id in touched {
            let key = SharedString::from(format!("{environment}/{id}"));
            let mut ids: Vec<String> = self.listed(&key).map(|terminal| terminal.terminal_id.clone()).collect();
            ids.extend(self.restarting.iter().filter(|(thread, id)| *thread == key && !ids.contains(id)).map(|(_, id)| id.clone()).collect::<Vec<_>>());
            if !ids.is_empty() || self.saved.threads.contains_key(key.as_ref()) {
                self.saved.threads.entry(key.to_string()).or_default().list(&ids, manager.as_deref());
            }
            let layout = self.layout(&key);
            self.surfaces.retain(|held| held.thread != key || layout.terminal_ids.contains(&held.surface.read(cx).id));
            for held in self.surfaces.iter().filter(|held| held.thread == key) {
                let label = self.label(&key, &held.surface.read(cx).id);
                held.surface.update(cx, |surface, _| surface.label = label);
            }
        }
        self.keep(cx);
        cx.notify();
    }

    pub fn running_count(&self, thread: &str) -> usize {
        self.listed(thread).filter(|terminal| terminal.has_running_subprocess).count()
    }

    fn listed(&self, thread: &str) -> impl Iterator<Item = &TerminalSummary> {
        let (environment, id) = split(thread);
        self.listings.get(environment).and_then(|listing| listing.terminals.as_ref()).into_iter().flatten().filter(move |terminal| terminal.thread_id == id)
    }

    /// The name given here, else the running program, else its number.
    pub fn label(&self, thread: &str, id: &str) -> SharedString {
        if let Some(name) = self.saved.names.get(&name_key(thread, id)) {
            return name.clone().into();
        }
        let known = self.listed(thread).find(|terminal| terminal.terminal_id == id);
        // The server calls an idle one by its number, just as `default_name` does.
        known.map(|terminal| terminal.label.trim()).filter(|label| !label.is_empty()).map_or_else(|| default_name(id), str::to_owned).into()
    }

    pub fn rename(&mut self, thread: &str, id: &str, name: &str, cx: &mut Context<Self>) {
        let (key, name) = (name_key(thread, id), name.trim());
        if name.is_empty() { self.saved.names.remove(&key) } else { self.saved.names.insert(key, name.into()) };
        let label = self.label(thread, id);
        if let Some(surface) = self.surface(thread, id, cx) {
            surface.update(cx, |surface, cx| {
                surface.label = label;
                cx.notify();
            });
        }
        self.keep(cx);
        cx.notify();
    }

    /// Puts a new terminal somewhere. It starts once it is on screen.
    pub fn launch(&mut self, thread: &str, place: impl FnOnce(&mut Layout, &str), cx: &mut Context<Self>) -> Option<String> {
        if !self.may_operate(thread, cx) || self.live.read(cx).place(thread).is_none() {
            return None;
        }
        let is_listed = self.live.read(cx).may(thread, server::READ) && self.listings.get(split(thread).0).is_some_and(|listing| listing.terminals.is_some());
        let layout = self.layout(thread);
        let taken = self.listed(thread).map(|terminal| terminal.terminal_id.as_str()).chain(layout.terminal_ids.iter().map(String::as_str));
        // An id that is taken would show someone else's terminal.
        let id = next_id(taken, (!is_listed).then(crate::live::terminal::new_id).as_deref());
        self.change(thread, |thread| thread.place(&id, place), cx);
        Some(id)
    }

    /// The action opens its shell with its own environment before the view attaches.
    pub fn launch_action(&mut self, thread: &SharedString, label: &str, cx: &mut Context<Self>) -> Option<String> {
        let id = self.launch(thread, Layout::add, cx)?;
        self.restarting.insert((thread.clone(), id.clone()));
        self.rename(thread, &id, label, cx);
        Some(id)
    }

    pub fn action_opened(&mut self, thread: SharedString, id: String, ok: bool, cx: &mut Context<Self>) {
        self.restarting.remove(&(thread.clone(), id.clone()));
        if !ok {
            self.change(&thread, |layout| layout.close(&id), cx);
        }
        cx.notify();
    }

    pub fn split(&mut self, thread: &str, direction: Split, cx: &mut Context<Self>) {
        if !self.layout(thread).is_full() {
            self.launch(thread, |layout, id| layout.split(id, direction), cx);
        }
    }

    /// Opens or hides a thread's terminals. The first time it shows one that runs already, or starts one.
    pub fn set_open(&mut self, thread: &str, open: bool, cx: &mut Context<Self>) {
        if open && self.layout(thread).terminal_ids.is_empty() && self.may_operate(thread, cx) {
            let running = self.listed(thread).next().map(|terminal| terminal.terminal_id.clone());
            match running {
                Some(id) => self.change(thread, |thread| thread.show(&id), cx),
                None if self.launch(thread, Layout::add, cx).is_none() => self.change(thread, |thread| thread.layout.set_open(true), cx),
                None => {}
            }
        } else {
            self.change(thread, |thread| thread.layout.set_open(open), cx);
        }
    }

    fn surface(&self, thread: &str, id: &str, cx: &App) -> Option<Entity<Surface>> {
        self.surfaces.iter().find(|held| held.thread == thread && held.surface.read(cx).id == id).map(|held| held.surface.clone())
    }

    /// The terminals that are on screen now. Others stop following the server, which sizes a program to all who watch it.
    pub fn show(&mut self, thread: &SharedString, ids: &[String], window: &mut Window, cx: &mut Context<Self>) -> Vec<Entity<Surface>> {
        let may_operate = self.may_operate(thread, cx);
        let mut shown = vec![];
        for id in ids.iter().filter(|id| !self.restarting.contains(&(thread.clone(), (*id).clone()))) {
            let at = self.surfaces.iter().position(|held| held.thread == *thread && held.surface.read(cx).id == *id);
            let held = match at {
                Some(at) => self.surfaces.remove(at),
                None => {
                    let Some(place) = self.live.read(cx).place(thread) else { continue };
                    let (live, label, key, id) = (self.live.clone(), self.label(thread, id), thread.clone(), id.clone());
                    let surface = cx.new(|cx| Surface::new(live, key, place, id, label, window, cx));
                    let events = cx.subscribe(&surface, |this, surface, event, cx| this.hear(&surface, event, cx));
                    Held { thread: thread.clone(), surface, _events: events }
                }
            };
            if self.may_look(thread, cx) {
                held.surface.update(cx, |surface, _| surface.session.attach(may_operate));
            }
            shown.push(held.surface.clone());
            self.surfaces.push(held);
        }
        for held in self.surfaces.iter().filter(|held| !shown.contains(&held.surface)) {
            held.surface.update(cx, |surface, _| surface.session.detach());
        }
        let surplus = (self.surfaces.len() - shown.len()).saturating_sub(KEPT);
        self.surfaces.drain(..surplus);
        shown
    }

    fn hear(&mut self, surface: &Entity<Surface>, event: &surface::Event, cx: &mut Context<Self>) {
        let Some(thread) = self.surfaces.iter().find(|held| held.surface == *surface).map(|held| held.thread.clone()) else { return };
        match event {
            surface::Event::AddToChat(text, record) => cx.emit(AddToChat { record: record.clone(), thread, text: text.clone() }),
            surface::Event::Ended if self.may_operate(&thread, cx) => {
                let id = surface.read(cx).id.clone();
                self.close(&thread, &id, cx);
            }
            surface::Event::Ended => {}
        }
    }

    /// Ends a terminal and its history.
    pub fn close(&mut self, thread: &SharedString, id: &str, cx: &mut Context<Self>) {
        self.saved.names.remove(&name_key(thread, id));
        self.change(thread, |thread| thread.close(id), cx);
        self.end(thread, id, |_, _| {}, cx);
    }

    /// Ends the program and starts a new one in the same place.
    pub fn restart(&mut self, thread: &SharedString, id: &str, cx: &mut Context<Self>) {
        let key = (thread.clone(), id.to_owned());
        if self.restarting.insert(key.clone()) {
            let end = move |this: &mut Self, cx: &mut Context<Self>| {
                this.restarting.remove(&key);
                this.change(&key.0, |thread| thread.restarted(&key.1), cx);
            };
            self.end(thread, id, end, cx);
            cx.notify();
        }
    }

    fn end(&mut self, thread: &SharedString, id: &str, then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        self.surfaces.retain(|held| held.thread != *thread || held.surface.read(cx).id != id);
        let live = self.live.read(cx);
        let Some(place) = live.place(thread) else { return then(self, cx) };
        let closing = live.handle().spawn(session::close(place, id.to_owned()));
        cx.spawn(async move |this, cx| {
            let closed = closing.await.unwrap_or(Ok(()));
            let _ = this.update(cx, |this, cx| {
                if let Err(reason) = closed {
                    this.live.update(cx, |live, cx| live.notify(Notice::error("Could not close terminal", reason), cx));
                }
                then(this, cx);
                cx.notify();
            });
        })
        .detach();
    }
}
