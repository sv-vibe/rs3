//! Plain data the views draw. `live` fills it; views never talk to a server.
pub use crate::timeline::item::Item;
use crate::{requests::{Requests, Selection}, timeline::item::{Kind, Text}};
use gpui_kit::{Context, EventEmitter, SharedString};
use rs3_core::state::list::{self, ListThread, Older, PresetRule};
use rs3_wire::generated::RuntimeMode;
use std::sync::Arc;
use std::collections::{HashMap, HashSet};

/// A row of the thread list. Its `id`, like every id here, is `<environment>/<thread>`, or
/// `<environment>/new:<project>` for one that has not started.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Thread {
    pub id: SharedString,
    pub title: SharedString,
    pub project: SharedString,
    pub environment: SharedString,
    pub model: SharedString,
    /// Milliseconds since the Unix epoch.
    pub updated_at: i64,
    /// Whether a message sent now meets a running turn.
    pub running: bool,
    /// It finished and the user has not opened it since, on any device.
    pub unread: bool,
    /// Whether there is a result that could be marked unread.
    pub has_finished: bool,
    pub status: Option<Status>,
    pub section: Section,
    /// Sorts the thread within its section of the list.
    pub order: SharedString,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    #[default]
    Active,
    Snoozed,
    Settled,
}

/// What a row says in place of its time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    SettingUp,
    Working,
    Waiting,
    Approval,
    Input,
    Failed,
    Limited,
    Done,
}

/// A file sent with a message.
#[derive(Clone, Debug, Default, PartialEq, Hash)]
pub struct Attachment {
    pub id: SharedString,
    pub name: SharedString,
    pub mime: SharedString,
    pub size: u64,
    /// Sent for the model to look at, not as a file.
    pub is_image: bool,
    pub is_paste: bool,
}

/// Where the shown messages come from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Sync {
    /// Nothing to show yet.
    #[default]
    Loading,
    /// An offline copy, or one that lost its connection.
    Cached,
    /// Readable, and about to be current.
    CatchingUp,
    Live,
    Deleted,
}

/// A message waiting for the running turn to end.
#[derive(Clone, Debug, PartialEq)]
pub struct Queued {
    pub run: SharedString,
    pub text: SharedString,
}

/// What an open thread shows besides its items.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    pub checkpoints: usize,
    pub sync: Sync,
    /// How often it had to catch up with the server.
    pub syncs: u64,
    pub error: Option<SharedString>,
    pub active_run: Option<SharedString>,
    pub queue: Vec<Queued>,
    pub has_earlier: bool,
    pub loading_earlier: bool,
    pub history_error: Option<SharedString>,
    /// The newest message ids, to tell whether a message whose answer was lost arrived.
    pub recent_messages: Vec<String>,
    /// What it waits on. `live` adds what the user may answer.
    pub requests: Requests,
    /// None until the thread has loaded.
    pub setup: Option<Setup>,
}

/// What a thread's next turn runs with, unless the user picks something else.
#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    pub selection: Selection,
    /// What the provider says it runs.
    pub reported: Option<Selection>,
    pub mode: RuntimeMode,
    /// Whether it has had a turn, which ties it to its provider.
    pub started: bool,
}

/// An opened thread's conversation.
#[derive(Default)]
pub struct Content {
    /// Tells updates for this copy from those for an earlier one of the same thread.
    pub epoch: u64,
    pub items: Vec<Item>,
    /// Unchanged prefix and suffix across all edits in this GPUI update.
    pub unchanged: Option<(usize, usize, usize)>,
    pub details: Details,
    /// Messages on their way, by message id.
    pub sending: Vec<Sending>,
}

#[derive(Clone, Debug)]
pub struct Sending {
    pub message: String,
    pub text: SharedString,
    pub files: Vec<Attachment>,
    /// Set when no answer came, so the server may have it.
    pub uncertain: Option<Since>,
}

/// How often a thread and its environment's list were in step with the server when an answer was
/// lost. Only what comes after can tell whether the message arrived.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Since {
    pub syncs: u64,
    pub lists: u64,
}

/// One change to an open thread's items.
#[derive(Clone, Debug)]
pub enum Edit {
    Splice { at: usize, removed: usize, items: Vec<Item> },
    /// More text of a streaming reply.
    Append { at: usize, text: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Environment {
    pub id: SharedString,
    pub label: SharedString,
    pub address: SharedString,
    pub link: Link,
    /// Whether its list has loaded at least once.
    pub has_threads: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    /// Switched off on this device.
    Off,
    Connecting,
    Reconnecting(SharedString),
    Connected,
    Offline,
    Failed(SharedString),
    Unsupported,
}

impl Link {
    pub fn text(&self) -> String {
        match self {
            Link::Off => "Off".into(),
            Link::Connecting => "Connecting".into(),
            Link::Reconnecting(reason) if reason.is_empty() => "Reconnecting".into(),
            Link::Reconnecting(reason) => format!("Reconnecting: {reason}"),
            Link::Connected => "Connected".into(),
            Link::Offline => "Offline".into(),
            Link::Failed(reason) => format!("Connection failed: {reason}"),
            Link::Unsupported => "Client not supported".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    /// `<environment>/<project>`.
    pub id: SharedString,
    pub title: SharedString,
}

/// One environment's threads as its server describes them, those under a parent included.
#[derive(Clone, Default)]
pub struct Listed {
    pub threads: Vec<Arc<ListThread>>,
    pub projects: Vec<list::Project>,
    /// Moved here from elsewhere, and archived or deleted since. Empty while the server is away.
    pub gone: HashSet<Arc<str>>,
    /// The settled threads that are not loaded.
    pub older: Option<Older>,
    pub presets: Vec<PresetRule>,
    /// Whether threads can be grouped there.
    pub groups: bool,
    pub may_change: bool,
}

#[derive(Default)]
pub struct Model {
    /// In list order, section by section.
    pub threads: Vec<Thread>,
    /// By environment.
    pub lists: HashMap<SharedString, Listed>,
    /// Workspace files the composer can mention.
    pub files: Vec<SharedString>,
    pub files_of: SharedString,
    pub loading_files: bool,
    /// Threads that start with their first message.
    pub drafts: Vec<Thread>,
    pub contents: HashMap<SharedString, Content>,
    pub environments: Vec<Environment>,
    pub projects: Vec<Project>,
    /// The archive, once asked for.
    pub archived: Option<Vec<Thread>>,
}

#[derive(Clone, Debug)]
pub enum Change {
    /// A thread's title, time, status or place in the list.
    Threads,
    /// `removed` items starting at `at` gave way to `added` new ones.
    Items { thread: SharedString, at: usize, removed: usize, added: usize },
    /// Anything else an open thread shows.
    Details(SharedString),
    Environments,
}

impl EventEmitter<Change> for Model {}

/// The environment and the thread or project in an id.
pub fn split(id: &str) -> (&str, &str) {
    id.split_once('/').unwrap_or(("", id))
}

impl Model {
    pub fn thread(&self, id: &str) -> Option<&Thread> {
        let archived = self.archived.iter().flatten();
        self.threads.iter().chain(&self.drafts).chain(archived).find(|thread| thread.id == id)
    }

    pub fn listed(&self, id: &str) -> Option<&Arc<ListThread>> {
        self.lists.get(split(id).0)?.threads.iter().find(|thread| &*thread.key == id)
    }

    pub fn environment(&self, id: &str) -> Option<&Environment> {
        self.environments.iter().find(|environment| environment.id == split(id).0)
    }

    /// Whether this app is set up to connect to the environment of `id`.
    pub fn knows(&self, id: &str) -> bool {
        self.environment(id).is_some_and(|known| known.link != Link::Off)
    }

    /// An environment's name, with its address when another has the same name.
    pub fn name(&self, environment: &Environment) -> SharedString {
        if self.environments.iter().any(|other| other.id != environment.id && other.label == environment.label) {
            let address = environment.address.trim_start_matches("http://").trim_start_matches("https://").trim_end_matches('/');
            return format!("{} ({address})", environment.label).into();
        }
        environment.label.clone()
    }

    pub fn items(&self, id: &str) -> &[Item] {
        self.contents.get(id).map_or(&[], |content| &content.items)
    }

    pub fn details(&self, id: &str) -> Option<&Details> {
        self.contents.get(id).map(|content| &content.details)
    }

    /// Replaces an environment's rows: all of them, or only the changed ones given.
    pub fn set_threads(&mut self, environment: &str, whole: bool, threads: Vec<Thread>, cx: &mut Context<Self>) {
        let ids: HashSet<_> = threads.iter().map(|thread| thread.id.clone()).collect();
        self.threads.retain(|thread| !(ids.contains(&thread.id) || whole && split(&thread.id).0 == environment));
        self.threads.extend(threads);
        self.drafts.retain(|draft| !ids.contains(&draft.id));
        self.threads.sort_by(|a, b| (a.section, &a.order, &a.id).cmp(&(b.section, &b.order, &b.id)));
        cx.emit(Change::Threads);
    }

    pub fn edit(&mut self, id: &SharedString, epoch: u64, edits: Vec<Edit>, cx: &mut Context<Self>) {
        let Some(content) = self.contents.get_mut(id).filter(|content| content.epoch == epoch) else { return };
        for edit in edits {
            let (at, removed, added) = match edit {
                Edit::Splice { at, removed, items } => {
                    let added = items.len();
                    content.items.splice(at..at + removed, items);
                    (at, removed, added)
                }
                Edit::Append { at, text: more } => {
                    let Some(Item { kind: Kind::Reply { text: Text::Own(text), .. }, .. }) = content.items.get_mut(at) else { continue };
                    text.push_str(&more);
                    (at, 1, 1)
                }
            };
            // Subscribers see the final list, even when a batch splices it several times.
            let end = content.items.len() - at - added;
            if let Some((prefix, suffix, _)) = &mut content.unchanged {
                *prefix = (*prefix).min(at);
                *suffix = (*suffix).min(end);
                continue;
            }
            content.unchanged = Some((at, end, at + removed + end));
            let (model, thread) = (cx.entity(), id.clone());
            cx.defer(move |cx| {
                model.update(cx, |model, cx| {
                    let Some(content) = model.contents.get_mut(&thread).filter(|content| content.epoch == epoch) else { return };
                    let Some((at, suffix, before)) = content.unchanged.take() else { return };
                    let removed = before - at - suffix;
                    let added = content.items.len() - at - suffix;
                    cx.emit(Change::Items { thread, at, removed, added });
                });
            });
        }
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_millis() as i64)
}
