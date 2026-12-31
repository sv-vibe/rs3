//! Tells the user about threads that finish or need them, by the rules of the web's
//! `ThreadNotificationCoordinator.tsx`.
mod gate;
mod system;
pub mod visits;
pub mod watch;

use crate::{
    live::{self, Live},
    model::{Change, Model, split},
    preferences,
};
use futures::{StreamExt as _, channel::mpsc::unbounded};
use gate::{GRACE, Gate, News, State};
use gpui_kit::{
    component::{Sizable as _, WindowExt as _, button::Button, notification::{Notification, NotificationType}},
    *,
};
use rs3_core::store::NotificationMode;
use std::{collections::{HashMap, HashSet}, path::PathBuf, sync::Arc, time::Duration};
pub use system::{APP_ID, raise};
use system::{Banner, Click, System, sound::{self, Sound}};
use watch::{Need, Seen, Threads};

/// What an environment's connection reports.
pub enum Watched {
    /// Its rows may be out of date from now on.
    Paused,
    /// Its current rows: all of them when `whole`, else the changed ones.
    Threads { whole: bool, threads: Vec<Arc<Seen>> },
}

pub enum Event {
    /// The user chose the thread in a notification.
    Open(SharedString),
}

#[derive(Default)]
struct Environment {
    threads: Threads,
    is_live: bool,
}

type Known = (Arc<Seen>, Option<watch::Ask>);

pub struct Notifier {
    model: Entity<Model>,
    environments: HashMap<String, Environment>,
    gate: Gate<SharedString>,
    /// The rows as last looked at, with what their children asked.
    known: HashMap<SharedString, Known>,
    /// Above `system`, to end first: the thread behind that would wake it on its own way out.
    _clicks: Task<()>,
    system: System,
    sounds: Option<PathBuf>,
    /// Banners not dealt with yet, with the thread's last visit then.
    banners: HashMap<SharedString, Option<i64>>,
    /// How many of them the task bar counts.
    counted: HashSet<SharedString>,
    toasts: HashSet<SharedString>,
    /// The thread on screen.
    open: SharedString,
    mode: NotificationMode,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Event> for Notifier {}

/// Marks the in-app messages about threads.
struct Toast;

fn shows_banners(mode: NotificationMode) -> bool {
    matches!(mode, NotificationMode::Notifications | NotificationMode::NotificationsAndSound)
}

impl Notifier {
    pub fn new(model: Entity<Model>, live: &Entity<Live>, sounds: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (clicks, mut clicked) = unbounded::<Click>();
        let listener = cx.spawn_in(window, async move |this, cx| {
            while let Some(click) = clicked.next().await {
                let answer = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    raise(window, click.token.as_deref(), cx);
                    this.forget(&click.thread, window, cx);
                    cx.emit(Event::Open(click.thread));
                };
                if this.update_in(cx, answer).is_err() {
                    break;
                }
            }
        });
        let subscriptions = vec![
            cx.subscribe_in(live, window, |this, _, event, window, cx| {
                if let live::Event::Watched { environment, watched } = event {
                    this.hear(environment, watched, window, cx);
                }
            }),
            cx.subscribe_in(&model, window, |this, _, change, window, cx| {
                if matches!(change, Change::Environments) {
                    this.drop_removed(window, cx);
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.look(window, cx);
                }
            }),
            cx.observe_global_in::<preferences::Current>(window, |this, window, cx| {
                let preferences = preferences::get(cx);
                let (mode, has_toasts) = (preferences.notification_mode, preferences.in_app_notifications_enabled);
                if mode != this.mode {
                    this.mode = mode;
                    this.clear_banners(window, cx);
                }
                if !has_toasts {
                    this.toasts.drain().for_each(|thread| window.remove_notification1::<Toast>(thread, cx));
                }
            }),
            cx.on_app_quit(|this, cx| {
                let had_banners = !this.banners.is_empty();
                this.banners.drain().for_each(|(thread, _)| this.system.close(&thread, cx));
                let executor = cx.background_executor().clone();
                async move {
                    if had_banners {
                        // The system hears it from another thread.
                        executor.timer(Duration::from_millis(150)).await;
                    }
                }
            }),
        ];
        Self {
            model,
            environments: HashMap::new(),
            gate: Gate::default(),
            known: HashMap::new(),
            _clicks: listener,
            system: System::new(clicks, cx),
            sounds,
            banners: HashMap::new(),
            counted: HashSet::new(),
            toasts: HashSet::new(),
            open: "".into(),
            mode: preferences::get(cx).notification_mode,
            _subscriptions: subscriptions,
        }
    }

    /// The thread that is on screen now, or none.
    pub fn opened(&mut self, thread: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.close_toast(&thread, window, cx);
        self.open = thread;
    }

    fn close_toast(&mut self, thread: &SharedString, window: &mut Window, cx: &mut App) {
        if self.toasts.remove(thread) {
            window.remove_notification1::<Toast>(thread.clone(), cx);
        }
    }

    fn close_banner(&mut self, thread: &SharedString, window: &Window, cx: &App) {
        if self.banners.remove(thread).is_some() {
            self.system.close(thread, cx);
        }
        if self.counted.remove(thread) {
            self.system.badge(self.counted.len(), window);
        }
    }

    fn forget(&mut self, thread: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.close_banner(thread, window, cx);
        self.close_toast(thread, window, cx);
    }

    fn clear_banners(&mut self, window: &Window, cx: &App) {
        self.banners.drain().for_each(|(thread, _)| self.system.close(&thread, cx));
        self.clear_count(window);
    }

    fn clear_count(&mut self, window: &Window) {
        if !self.counted.is_empty() {
            self.counted.clear();
            self.system.badge(0, window);
        }
    }

    /// The user came back to the window.
    fn look(&mut self, window: &Window, cx: &App) {
        self.clear_banners(window, cx);
    }

    fn drop_removed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_known = |id: &str| self.model.read(cx).environments.iter().any(|known| known.id == id);
        let removed: Vec<String> = self.environments.keys().filter(|id| !is_known(id)).cloned().collect();
        if removed.is_empty() {
            return;
        }
        self.environments.retain(|id, _| !removed.contains(id));
        self.observe(window, cx);
    }

    fn hear(&mut self, environment: &SharedString, watched: &Watched, window: &mut Window, cx: &mut Context<Self>) {
        // A removed environment's last word may still be on its way.
        if !self.model.read(cx).environments.iter().any(|known| known.id == *environment) {
            return;
        }
        let held = self.environments.entry(environment.to_string()).or_default();
        match watched {
            Watched::Paused => {
                held.is_live = false;
                return self.gate.pause();
            }
            Watched::Threads { whole, threads } => {
                if *whole {
                    held.threads.clear();
                }
                if !held.is_live {
                    held.is_live = true;
                    // Rows that did not change still have to restart what the pause stopped.
                    self.known.retain(|thread, _| split(thread).0 != environment.as_ref());
                }
                held.threads.extend(threads.iter().map(|thread| (thread.id.clone(), thread.clone())));
            }
        }
        self.observe(window, cx);
    }

    /// Looks at every thread that changed, or whose children did.
    fn observe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = watch::asked(self.environments.iter().map(|(id, environment)| (id.as_str(), &environment.threads)));
        let find = |key: &str| {
            let (environment, thread) = split(key);
            self.environments.get(environment)?.threads.get(thread).cloned()
        };
        let mut listed: HashSet<SharedString> = HashSet::new();
        let mut changed: Vec<(SharedString, Known)> = Vec::new();
        for (id, environment) in &self.environments {
            for thread in environment.threads.values().filter(|thread| !watch::is_under_parent(thread, find)) {
                let key = SharedString::from(format!("{id}/{}", thread.id));
                listed.insert(key.clone());
                let next = (thread.clone(), asked.get(id).and_then(|asked| asked.get(&thread.id)).copied());
                let is_same = self.known.get(&key).is_some_and(|known| Arc::ptr_eq(&known.0, &next.0) && known.1 == next.1);
                if environment.is_live && !is_same {
                    changed.push((key, next));
                }
            }
        }
        let gone: Vec<SharedString> = self.banners.keys().chain(&self.toasts).filter(|key| !listed.contains(*key)).cloned().collect();
        self.gate.retain(|key| listed.contains(key));
        self.known.retain(|key, _| listed.contains(key));
        gone.iter().for_each(|thread| self.forget(thread, window, cx));
        let now = crate::model::now();
        for (key, (seen, child)) in changed {
            self.known.insert(key.clone(), (seen.clone(), child));
            if self.banners.get(&key).is_some_and(|before| seen.visited_at > *before) {
                self.close_banner(&key, window, cx);
            }
            if seen.is_hidden {
                self.forget(&key, window, cx);
            }
            let state = State { attention: seen.attention(child), finished_at: seen.finished_at(child), is_wake: seen.is_wake };
            match self.gate.observe(&key, state, seen.is_archived, seen.is_muted(child, now)) {
                None => {}
                Some(News::Attention) => self.present(&key, false, window, cx),
                Some(News::Finished) => self.present(&key, true, window, cx),
                Some(News::Later(timer)) => {
                    cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(GRACE).await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            if this.gate.ripen(&key, timer) {
                                this.present(&key, true, window, cx);
                            }
                        });
                    })
                    .detach();
                }
            }
        }
    }

    fn is_viewed(&self, thread: &SharedString, window: &Window) -> bool {
        window.is_window_active() && self.open == *thread
    }

    fn present(&mut self, key: &SharedString, finished: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((seen, child)) = self.known.get(key).filter(|known| !known.0.is_hidden) else { return };
        let (thread_title, visited_at, need) = (seen.title.clone(), seen.visited_at, seen.need(*child));
        let preferences = preferences::get(cx);
        // Quiets sounds and banners only. In-app messages are a setting of their own.
        let mode = if finished && preferences.notifications_only_when_needed { NotificationMode::Off } else { preferences.notification_mode };
        let has_toasts = preferences.in_app_notifications_enabled;
        let (title, tone) = match need {
            None => ("Thread completed", NotificationType::Success),
            Some(Need::Approval) => ("Approval needed", NotificationType::Warning),
            Some(Need::Input) => ("Input needed", NotificationType::Warning),
            Some(Need::Limited) => ("Usage limit reached", NotificationType::Warning),
            Some(Need::Failed) => ("Thread failed", NotificationType::Error),
        };
        if matches!(mode, NotificationMode::Sound | NotificationMode::NotificationsAndSound)
            && let Some(directory) = &self.sounds
        {
            sound::play(if finished { Sound::Finished } else { Sound::Attention }, directory);
        }
        if window.is_window_active() {
            if has_toasts && !self.is_viewed(key, window) {
                self.toasts.insert(key.clone());
                let (view, thread) = (cx.weak_entity(), key.clone());
                let open = move |_: &mut Notification, _: &mut Window, _: &mut Context<Notification>| {
                    let (view, thread) = (view.clone(), thread.clone());
                    Button::new("open-thread").small().outline().label("Open thread").on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.forget(&thread, window, cx);
                            cx.emit(Event::Open(thread.clone()));
                        });
                    })
                };
                window.push_notification(Notification::new().id1::<Toast>(key.clone()).title(title).message(thread_title).with_type(tone).action(open).autohide(true), cx);
            }
        } else if shows_banners(mode) {
            self.system.show(Banner { thread: key.clone(), title: title.into(), finished, body: thread_title }, cx);
            self.banners.insert(key.clone(), visited_at);
            self.counted.insert(key.clone());
            self.system.badge(self.counted.len(), window);
        }
    }
}
