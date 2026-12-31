//! Files and images on their way into a message, kept with their thread's draft, and those of sent
//! messages. The message box shows [`Attachments`] above its text, hands it pastes and asks it
//! what to send; the conversation draws [`sent::view`].
mod clipboard;
mod drafts;
pub mod kinds;
pub(crate) mod pictures;
mod preview;
mod queued;
pub mod sent;
mod strip;
mod transfer;
pub use transfer::fetch;

pub use kinds::{from_wire, title, to_wire};
pub use strip::{attach_button, drop_area};

use crate::{
    live::{self, Live, Notice, Server},
    model::{Attachment, Change, Details, Link, Model, Sync, split},
};
use clipboard::{Clip, sort};
use futures::{StreamExt as _, channel::mpsc::unbounded};
use gpui_kit::{App, Context, Entity, EventEmitter, PathPromptOptions, RenderImage, SharedString, Task};
use kinds::{Kind, Paste};
use pictures::Prepared;
use rs3_core::store::Store;
use sent::Pictures;
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash as _, Hasher as _},
    path::PathBuf,
    sync::Arc,
    time::SystemTime,
};
use tokio::sync::Semaphore;
use transfer::{Outgoing, Running, Source, Step};

const UPLOADS_AT_ONCE: usize = 3;

pub enum Event {
    /// Text the message box should take in at the caret: a paste that turned out to hold no files.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Insert(SharedString, String),
    /// A folder's path, to be mentioned at the caret.
    Folder(SharedString, String),
    /// Files were added, and what follows is usually words about them.
    Focus,
}

#[derive(Clone, Debug, PartialEq)]
enum State {
    /// An image is being read and made smaller, or a file is being copied.
    Preparing,
    /// Uploads once the thread is open.
    Idle,
    Uploading(Option<u8>),
    Ready,
    Failed(SharedString),
    /// The file has to be attached again.
    Missing,
}

/// One attachment of a message that is not sent.
struct Entry {
    /// Its own id. The server names its copy differently.
    id: SharedString,
    name: SharedString,
    mime: SharedString,
    size: u64,
    is_image: bool,
    is_paste: bool,
    source: Source,
    state: State,
    /// The server's name for its copy, and for one that is still arriving.
    uploaded: Option<String>,
    arriving: Option<String>,
    /// Tells the steps of the running upload from those of an earlier one.
    attempt: u64,
    running: Option<Running>,
    tile: Option<Arc<RenderImage>>,
    /// Tells an image that is attached twice.
    print: u64,
}

impl Entry {
    fn new(name: String, mime: String, size: u64, is_image: bool, source: Source) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string().into(),
            name: name.into(),
            mime: mime.into(),
            size,
            is_image,
            is_paste: false,
            source,
            state: State::Idle,
            uploaded: None,
            arriving: None,
            attempt: 0,
            running: None,
            tile: None,
            print: 0,
        }
    }

    fn sent(&self) -> Attachment {
        Attachment {
            id: self.uploaded.clone().unwrap_or_default().into(),
            name: self.name.clone(),
            mime: self.mime.clone(),
            size: self.size,
            is_image: self.is_image,
            is_paste: self.is_paste,
        }
    }

    /// The user's file, as it was when it was attached.
    fn same_file(&self, other: &Source) -> bool {
        matches!(other, Source::Original { modified: Some(_), .. }) && self.source == *other
    }
}

/// A file as it was found on disk.
struct Found {
    path: PathBuf,
    name: String,
    size: u64,
    modified: Option<SystemTime>,
    is_folder: bool,
    is_file: bool,
}

fn look_at(path: PathBuf) -> Found {
    let data = std::fs::metadata(&path).ok();
    Found {
        name: kinds::file_name(&path),
        size: data.as_ref().map_or(0, |data| data.len()),
        modified: data.as_ref().and_then(|data| data.modified().ok()),
        is_folder: data.as_ref().is_some_and(|data| data.is_dir()),
        is_file: data.as_ref().is_some_and(|data| data.is_file()),
        path,
    }
}

pub struct Attachments {
    model: Entity<Model>,
    pub(crate) live: Entity<Live>,
    /// Whose attachments the message box shows.
    thread: SharedString,
    drafts: HashMap<SharedString, Vec<Entry>>,
    /// Left with a message whose fate is not known yet.
    leaving: Vec<(SharedString, Vec<Entry>)>,
    attempts: u64,
    turns: HashMap<String, Arc<Semaphore>>,
    store: Option<Arc<Store>>,
    /// And whether each is connected.
    environments: HashMap<SharedString, bool>,
    pictures: Pictures,
    /// Files from another app, while they are over the area that takes them.
    dragged: Option<Vec<PathBuf>>,
}

impl EventEmitter<Event> for Attachments {}

impl Attachments {
    pub fn new(model: Entity<Model>, live: Entity<Live>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&live, |this, _, event, cx| match event {
            live::Event::Restore { thread, files, .. } => this.take_back(thread, files, cx),
            live::Event::Sent(files) => this.settle(files),
            live::Event::Forgotten(environment) => {
                let gone: Vec<_> = this.drafts.keys().filter(|thread| split(thread).0 == environment.as_ref()).cloned().collect();
                for thread in gone { this.drop_draft(&thread, cx); }
                let sources = this.leaving.extract_if(.., |(thread, _)| split(thread).0 == environment.as_ref()).flat_map(|(_, files)| files.into_iter().map(|file| file.source)).collect();
                this.forget(sources);
                cx.notify();
            }
            // The shell omits older settled threads and also removes archived ones.
            live::Event::Removed(thread) if this.drafts.contains_key(thread) => {
                let Some(server) = this.server(thread, cx) else { return };
                let (thread, id) = (thread.clone(), split(thread).1.to_owned());
                this.ask(async move { matches!(server.http().thread_snapshot(&id, true, false).await, Ok(None)) }, move |this, deleted, cx| {
                    if deleted == Some(true) { this.drop_draft(&thread, cx); }
                }, cx);
            }
            _ => {}
        })
        .detach();
        cx.subscribe(&model, |this, _, change, cx| match change {
            Change::Environments => this.follow_environments(cx),
            Change::Details(thread) if this.model.read(cx).details(thread).is_some_and(|details: &Details| details.sync == Sync::Deleted) => this.drop_draft(&thread.clone(), cx),
            _ => {}
        })
        .detach();
        let store = live.read(cx).store();
        let mut this = Self {
            model,
            live,
            thread: "".into(),
            drafts: HashMap::new(),
            leaving: vec![],
            attempts: 0,
            turns: HashMap::new(),
            store,
            environments: HashMap::new(),
            pictures: Pictures::default(),
            dragged: None,
        };
        this.follow_environments(cx);
        this
    }

    /// Runs `work` where it may block and hands its result to `then`.
    fn off_thread<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static, then: impl FnOnce(&mut Self, Option<T>, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        let runtime = self.live.read(cx).runtime();
        self.ask(async move { runtime.spawn_blocking(work).await.ok() }, move |this, result, cx| then(this, result.flatten(), cx), cx);
    }

    /// The same for work that waits for a server. `then` gets None if the work broke down.
    fn ask<T: Send + 'static>(&self, work: impl Future<Output = T> + Send + 'static, then: impl FnOnce(&mut Self, Option<T>, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        let work = self.live.read(cx).runtime().spawn(work);
        cx.spawn(async move |this, cx| {
            let result = work.await.ok();
            let _ = this.update(cx, |this, cx| then(this, result, cx));
        })
        .detach();
    }

    fn notify(&self, title: impl Into<SharedString>, text: impl Into<SharedString>, is_error: bool, cx: &mut Context<Self>) {
        let notice = Notice { title: title.into(), text: text.into(), is_error, copy: None, open: None };
        self.live.update(cx, |_, cx| cx.emit(live::Event::Notice(notice)));
    }

    fn server(&self, thread: &str, cx: &App) -> Option<Server> {
        self.live.read(cx).server(thread)
    }

    // What the message box asks.

    pub fn hand_over(&mut self, thread: &SharedString, to: &Entity<Self>, cx: &mut Context<Self>) {
        let entries = self.drafts.remove(thread);
        let leaving: Vec<_> = self.leaving.extract_if(.., |(key, _)| key == thread).collect();
        to.update(cx, |to, cx| {
            if let Some(entries) = entries {
                to.drafts.entry(thread.clone()).or_default().extend(entries);
                to.start_waiting(thread, cx);
                to.draw_tiles(thread, cx);
            }
            to.leaving.extend(leaving);
            cx.notify();
        });
        cx.notify();
    }

    pub fn threads(&self) -> impl Iterator<Item = &SharedString> {
        self.drafts.iter().filter(|(_, entries)| !entries.is_empty()).map(|(thread, _)| thread)
    }

    /// The same for a thread that goes on in another environment, which gets its own copies.
    pub fn carry(&mut self, from: &SharedString, to: &SharedString) {
        let Some(mut entries) = self.drafts.remove(from).filter(|entries| !entries.is_empty()) else { return };
        for entry in &mut entries {
            (entry.uploaded, entry.arriving, entry.running) = (None, None, None);
            entry.state = match (&entry.source, &entry.state) {
                (Source::Gone, _) => State::Missing,
                (_, State::Preparing) => State::Preparing,
                _ => State::Idle,
            };
        }
        self.drafts.insert(to.clone(), entries);
    }

    // Reading or preparing a file may outlive its original window.
    fn prepare_for<T: Send + 'static>(&self, thread: SharedString, work: impl FnOnce() -> T + Send + 'static, then: impl FnOnce(&mut Self, Option<T>, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        let work = self.live.read(cx).runtime().spawn_blocking(work);
        cx.spawn(async move |this, cx| {
            let result = work.await.ok();
            cx.update(|cx| {
                if let Some(owner) = crate::desktop::attachments(&thread, cx).or_else(|| this.upgrade()) {
                    owner.update(cx, |this, cx| then(this, result, cx));
                }
            });
        }).detach();
    }

    /// Shows a thread's attachments and starts the uploads that wait.
    pub fn open(&mut self, thread: SharedString, cx: &mut Context<Self>) {
        self.thread = thread.clone();
        self.start_waiting(&thread, cx);
        self.draw_tiles(&thread, cx);
        self.fetch_copies(&thread, cx);
        cx.notify();
    }

    pub fn is_empty(&self) -> bool {
        self.is_blank(&self.thread)
    }

    pub fn is_blank(&self, thread: &str) -> bool {
        self.drafts.get(thread).is_none_or(Vec::is_empty)
    }

    /// Why a message with the shown attachments cannot be sent now. Failed uploads do not count:
    /// sending tries them again.
    pub fn block(&self, cx: &App) -> Option<SharedString> {
        let entries = self.drafts.get(&self.thread).filter(|entries| !entries.is_empty())?;
        let uploads = self.server(&self.thread, cx).and_then(|server| server.uploads());
        let Some(uploads) = uploads else { return Some("Waiting for the server before file attachments can send".into()) };
        let Some(limit) = kinds::file_limit(Some(uploads)) else { return Some("This server does not accept file attachments right now. Remove the files to send.".into()) };
        if let Some(entry) = entries.iter().find(|entry| entry.uploaded.is_none() && entry.size > limit) {
            return Some(kinds::too_large(&entry.name, entry.size, limit, uploads.is_direct || !self.is_connected(&self.thread, cx)).into());
        }
        if entries.iter().any(|entry| entry.state == State::Missing) {
            return Some("Uploaded attachment expired. Remove it and attach it again.".into());
        }
        match entries.iter().filter(|entry| !matches!(entry.state, State::Ready | State::Failed(_))).count() {
            0 => None,
            1 => Some("Attachment still uploading".into()),
            _ => Some("Attachments still uploading".into()),
        }
    }

    /// The shown attachments, for a message that is sent now. They leave the draft and come back
    /// if the message does. Refuses with the reason.
    pub fn take(&mut self, cx: &mut Context<Self>) -> Result<Vec<Attachment>, SharedString> {
        let thread = self.thread.clone();
        let failed: Vec<SharedString> = self.shown().filter(|entry| matches!(entry.state, State::Failed(_))).map(|entry| entry.id.clone()).collect();
        failed.iter().for_each(|id| self.retry(id, cx));
        if let Some(reason) = self.block(cx) {
            return Err(reason);
        }
        let files: Vec<Attachment> = self.shown().map(Entry::sent).collect();
        if let Some(reason) = kinds::refuse_total(&files) {
            return Err(reason.into());
        }
        if let Some(entries) = self.drafts.remove(&thread).filter(|entries| !entries.is_empty()) {
            self.leaving.push((thread.clone(), entries));
            cx.notify();
        }
        Ok(files)
    }

    /// Handles a paste into the message box. False if the clipboard holds text that belongs in the
    /// message, which is `stays` UTF-16 units long without what is selected.
    pub fn paste(&mut self, as_text: bool, stays: usize, cx: &mut Context<Self>) -> bool {
        let thread = self.thread.clone();
        match cx.read_from_clipboard().map_or(Clip::Empty, |item| sort(item, as_text)) {
            Clip::Files(paths) => self.add_paths(paths, cx),
            Clip::Image(bytes, name) => {
                #[cfg(target_os = "linux")]
                if std::env::var_os("WAYLAND_DISPLAY").is_none() {
                    self.prepare_for(thread.clone(), clipboard::copied_text, move |this, text, cx| match text.flatten() {
                        Some(text) if matches!(sort(gpui_kit::ClipboardItem { entries: vec![gpui_kit::ClipboardEntry::String(gpui_kit::ClipboardString::new(text.clone())), gpui_kit::ClipboardEntry::Image(gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, vec![]))] }, as_text), Clip::Text(_)) => cx.emit(Event::Insert(thread, text)),
                        _ => this.add_bytes(thread, name, bytes, cx),
                    }, cx);
                    return true;
                }
                self.add_bytes(thread, name, bytes, cx);
            }
            #[cfg(target_os = "linux")]
            Clip::Text(text) if !as_text && clipboard::may_be_files(&text) => {
                self.prepare_for(thread.clone(), clipboard::copied_files, move |this, paths, cx| match paths {
                    Some(paths) if !paths.is_empty() => this.add_paths_to(thread, paths, cx),
                    _ if this.fold(&thread, &text, stays, false, cx) => {}
                    _ => cx.emit(Event::Insert(thread, text)),
                }, cx);
            }
            // Some file managers offer nothing but the list.
            #[cfg(target_os = "linux")]
            Clip::Empty => self.prepare_for(thread.clone(), clipboard::copied_files, move |this, paths, cx| this.add_paths_to(thread, paths.unwrap_or_default(), cx), cx),
            Clip::Text(text) => return self.fold(&thread, &text, stays, as_text, cx),
            #[cfg(not(target_os = "linux"))]
            Clip::Empty => return false,
        }
        true
    }

    /// Turns a long paste into a file. False if it should go into the message.
    fn fold(&mut self, thread: &SharedString, text: &str, stays: usize, as_text: bool, cx: &mut Context<Self>) -> bool {
        let paste = kinds::measure_paste(text, stays, as_text);
        if paste == Paste::Inline {
            return false;
        }
        let uploads = self.server(thread, cx).and_then(|server| server.uploads());
        let limit = kinds::file_limit(uploads).filter(|_| self.drafts.get(thread).into_iter().flatten().count() < kinds::MAX_ATTACHMENTS);
        let refusal = match limit {
            None => ("Pasted text is too large for this message", "Remove some text or an attachment, then paste again."),
            Some(limit) if text.len() as u64 > limit => ("Pasted text is too large to attach", "Reduce the clipboard contents or save a smaller excerpt as a file."),
            Some(_) => {
                let name = kinds::next_paste_name(self.drafts.get(thread).into_iter().flatten().map(|entry| &*entry.name));
                let size = kinds::size_label(text.len() as u64);
                let shortcut = "Ctrl+Shift+V";
                self.notify(format!("Large paste attached as {name}"), format!("{size} · Use {shortcut} to keep a large paste inline."), false, cx);
                let mut entry = Entry::new(name, "text/plain;charset=utf-8".into(), text.len() as u64, false, Source::Gone);
                entry.is_paste = true;
                self.keep_in(thread.clone(), entry, text.as_bytes().to_vec(), cx);
                return true;
            }
        };
        if paste == Paste::MustFold {
            self.notify(refusal.0, refusal.1, true, cx);
        }
        paste == Paste::MustFold
    }

    /// Lets the user choose files, or folders to mention.
    pub fn pick(&mut self, folders: bool, cx: &mut Context<Self>) {
        let options = PathPromptOptions { files: !folders, directories: folders, multiple: true, prompt: Some(if folders { "Add" } else { "Attach" }.into()) };
        let (chosen, thread) = (cx.prompt_for_paths(options), self.thread.clone());
        cx.spawn(async move |this, cx| {
            let chosen = chosen.await;
            let _ = this.update(cx, |this, cx| match chosen {
                Ok(Ok(Some(paths))) => this.add_paths_to(thread, paths, cx),
                Ok(Err(error)) => this.notify(if folders { "Couldn't open the folder picker" } else { "Couldn't open the file picker" }, error.to_string(), true, cx),
                _ => {}
            });
        })
        .detach();
    }

    /// Attaches files that were dropped, pasted or chosen.
    pub fn add_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.add_paths_to(self.thread.clone(), paths, cx);
    }

    fn add_paths_to(&mut self, thread: SharedString, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if thread.is_empty() || paths.is_empty() {
            return;
        }
        if thread == self.thread {
            cx.emit(Event::Focus);
        }
        // A path can lead to a network drive that takes its time.
        let look = move || paths.into_iter().map(look_at).collect::<Vec<_>>();
        self.prepare_for(thread.clone(), look, move |this, found, cx| this.accept(thread, found.unwrap_or_default(), cx), cx);
    }

    /// Takes what fits, as the web app decides it, and reports the last refusal.
    fn accept(&mut self, thread: SharedString, found: Vec<Found>, cx: &mut Context<Self>) {
        let server = self.server(&thread, cx);
        let uploads = server.as_ref().and_then(|server| server.uploads());
        let limit = kinds::file_limit(uploads);
        // Offline nothing is known about the way, so it takes no blame.
        let has_no_detour = uploads.is_none_or(|uploads| uploads.is_direct) || !self.is_connected(&thread, cx);
        let mut refusal = None;
        for file in found {
            let name = file.name.clone();
            if file.is_folder {
                match server.as_ref().is_some_and(|server| server.is_here()) {
                    true => cx.emit(Event::Folder(thread.clone(), file.path.to_string_lossy().into_owned())),
                    false => refusal = Some("Folders can only be referenced on a server running on this computer".to_owned()),
                }
                continue;
            }
            let (kind, mime) = kinds::classify(&name);
            let source = Source::Original { path: file.path, modified: file.modified };
            let entries = self.drafts.entry(thread.clone()).or_default();
            // Attached again after its upload was lost.
            let missing = entries.iter().position(|entry| entry.state == State::Missing && entry.name == name && entry.size == file.size);
            refusal = match (kind, limit) {
                (Kind::UnsupportedImage, _) => Some(kinds::unsupported_image(&name)),
                (Kind::Image, _) if file.size == 0 => Some(pictures::Refusal::Unreadable.text(&name)),
                (Kind::Image, _) if file.size > kinds::MAX_IMAGE_SOURCE => Some(pictures::Refusal::TooLarge.text(&name)),
                (_, None) => Some("This server does not support file attachments.".into()),
                (Kind::File, Some(limit)) if file.size > limit => Some(kinds::too_large(&name, file.size, limit, has_no_detour)),
                _ if missing.is_none() && entries.len() >= kinds::MAX_ATTACHMENTS => Some(format!("You can attach up to {} files per message.", kinds::MAX_ATTACHMENTS)),
                _ if !file.is_file || file.size == 0 => Some(format!("'{name}' is empty or could not be read.")),
                _ if entries.iter().any(|entry| entry.same_file(&source)) => continue,
                _ => {
                    if let Some(at) = missing {
                        entries.remove(at);
                    }
                    let entry = Entry::new(name, mime, file.size, kind == Kind::Image, source);
                    if kind == Kind::Image {
                        self.prepare(thread.clone(), entry, None, cx);
                    } else {
                        entries.push(entry);
                    }
                    continue;
                }
            };
        }
        self.start_waiting(&thread, cx);
        if let Some(text) = refusal {
            self.notify("Attachment not added", text, true, cx);
        }
        cx.notify();
    }

    /// Attaches a file that exists only in memory.
    fn add_bytes(&mut self, thread: SharedString, name: &str, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let (kind, mime) = kinds::classify(name);
        let entry = Entry::new(name.into(), mime, bytes.len() as u64, kind == Kind::Image, Source::Gone);
        let limit = kinds::file_limit(self.server(&thread, cx).and_then(|server| server.uploads()));
        let refusal = match limit {
            _ if thread.is_empty() => return,
            _ if bytes.is_empty() => Some("The pasted image has not finished copying. Paste again in a moment.".into()),
            None => Some("This server does not support file attachments.".into()),
            _ if self.drafts.get(&thread).into_iter().flatten().count() >= kinds::MAX_ATTACHMENTS => Some(format!("You can attach up to {} files per message.", kinds::MAX_ATTACHMENTS)),
            _ => None,
        };
        match refusal {
            Some(text) => self.notify("Attachment not added", text, true, cx),
            None if entry.is_image => self.prepare(thread.clone(), entry, Some(bytes), cx),
            None => self.keep_in(thread, entry, bytes, cx),
        }
    }

    /// Puts an image in the draft at once and swaps in the checked, smaller copy when it is made.
    fn prepare(&mut self, thread: SharedString, mut entry: Entry, bytes: Option<Vec<u8>>, cx: &mut Context<Self>) {
        entry.state = State::Preparing;
        let (id, name, size, source, store) = (entry.id.clone(), entry.name.clone(), entry.size, entry.source.clone(), self.store.clone());
        self.drafts.entry(thread.clone()).or_default().push(entry);
        let label = name.clone();
        let work = move || {
            let bytes = bytes.or_else(|| source.read(size, kinds::MAX_IMAGE_SOURCE)).ok_or(pictures::Refusal::Unreadable)?;
            let prepared = pictures::prepare(bytes, &label)?;
            let mut hasher = DefaultHasher::new();
            prepared.bytes.hash(&mut hasher);
            let source = store_copy(store.as_deref(), &prepared.bytes);
            Ok::<_, pictures::Refusal>((prepared, hasher.finish(), source))
        };
        let owner = thread.clone();
        let then = move |this: &mut Self, made: Option<Result<(Prepared, u64, Source), pictures::Refusal>>, cx: &mut Context<Self>| {
            let entries = this.drafts.entry(thread.clone()).or_default();
            let at = entries.iter().position(|entry| entry.id == id);
            match (at, made.unwrap_or(Err(pictures::Refusal::Unreadable))) {
                // Removed in the meantime.
                (None, Ok((_, _, source))) => this.forget(vec![source]),
                (None, Err(_)) => {}
                (Some(at), Err(refusal)) => {
                    entries.remove(at);
                    this.notify("Attachment not added", refusal.text(&name), true, cx);
                }
                (Some(at), Ok((prepared, print, source))) => {
                    let is_repeat = entries.iter().any(|entry| entry.print == print && entry.name == prepared.name);
                    if is_repeat {
                        entries.remove(at);
                        this.forget(vec![source]);
                    } else {
                        let entry = &mut entries[at];
                        (entry.name, entry.mime, entry.size) = (prepared.name.into(), prepared.mime.into(), prepared.bytes.len() as u64);
                        (entry.source, entry.print, entry.tile, entry.state) = (source, print, Some(prepared.tile), State::Idle);
                    }
                }
            }
            this.start_waiting(&thread, cx);
            cx.notify();
        };
        self.prepare_for(owner, work, then, cx);
        cx.notify();
    }

    pub fn return_files(&mut self, thread: &SharedString, files: Vec<(Attachment, Vec<u8>)>, cx: &mut Context<Self>) {
        for (file, bytes) in files {
            let mut entry = Entry::new(file.name.to_string(), file.mime.to_string(), bytes.len() as u64, file.is_image, Source::Gone);
            entry.is_paste = file.is_paste;
            self.keep_in(thread.clone(), entry, bytes, cx);
        }
    }

    fn keep_in(&mut self, thread: SharedString, mut entry: Entry, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let (id, store) = (entry.id.clone(), self.store.clone());
        entry.state = State::Preparing;
        self.drafts.entry(thread.clone()).or_default().push(entry);
        let owner = thread.clone();
        let then = move |this: &mut Self, source: Option<Source>, cx: &mut Context<Self>| {
            let source = source.unwrap_or(Source::Gone);
            match this.drafts.get_mut(&thread).and_then(|entries| entries.iter_mut().find(|entry| entry.id == id)) {
                Some(entry) => (entry.source, entry.state) = (source, State::Idle),
                None => this.forget(vec![source]),
            }
            this.start_waiting(&thread, cx);
            cx.notify();
        };
        self.prepare_for(owner, move || store_copy(store.as_deref(), &bytes), then, cx);
        cx.notify();
    }

    // Uploads.

    fn shown(&self) -> impl Iterator<Item = &Entry> {
        self.drafts.get(&self.thread).into_iter().flatten()
    }

    fn entry(&mut self, id: &str) -> Option<(SharedString, &mut Entry)> {
        self.drafts.iter_mut().find_map(|(thread, entries)| Some((thread.clone(), entries.iter_mut().find(|entry| entry.id == id)?)))
    }

    fn start_waiting(&mut self, thread: &SharedString, cx: &mut Context<Self>) {
        let Some(server) = self.server(thread, cx) else { return };
        let limit = kinds::file_limit(server.uploads()).unwrap_or(0);
        let turn = self.turns.entry(split(thread).0.to_owned()).or_insert_with(|| Arc::new(Semaphore::new(UPLOADS_AT_ONCE))).clone();
        let runtime = self.live.read(cx).runtime();
        for entry in self.drafts.get_mut(thread).into_iter().flatten().filter(|entry| entry.state == State::Idle && (entry.size <= limit || entry.uploaded.is_some())) {
            self.attempts += 1;
            (entry.attempt, entry.state) = (self.attempts, State::Uploading(None));
            let file = Outgoing { name: entry.name.to_string(), mime: entry.mime.to_string(), size: entry.size, is_image: entry.is_image, source: entry.source.clone(), uploaded: entry.uploaded.clone() };
            let (steps, mut incoming) = unbounded();
            let (key, id, attempt) = (thread.clone(), entry.id.clone(), entry.attempt);
            cx.spawn(async move |this, cx| {
                while let Some(step) = incoming.next().await {
                    cx.update(|cx| {
                        if let Some(owner) = crate::desktop::attachments(&key, cx).or_else(|| this.upgrade()) {
                            owner.update(cx, |this, cx| this.advance(&id, attempt, step, cx));
                        }
                    });
                }
            }).detach();
            let say = move |step| drop(steps.unbounded_send(step));
            entry.running = Some(Running(runtime.spawn(transfer::upload(server.clone(), turn.clone(), file, say))));
        }
    }

    fn advance(&mut self, id: &str, attempt: u64, step: Step, cx: &mut Context<Self>) {
        let Some((thread, entry)) = self.entry(id).filter(|(_, entry)| entry.attempt == attempt) else { return };
        let mut stale = None;
        match step {
            Step::Progress(percent) => entry.state = State::Uploading(Some(percent)),
            Step::Named(name) => {
                entry.state = State::Uploading(None);
                stale = entry.arriving.replace(name);
            }
            Step::Ready(name) => {
                (entry.state, entry.arriving) = (State::Ready, None);
                entry.uploaded = Some(name);
            }
            Step::Missing => {
                (entry.state, entry.uploaded) = (State::Missing, None);
            }
            Step::Failed(reason) => entry.state = State::Failed(reason.into()),
        }
        if let Some(stale) = stale {
            self.discard(&thread, stale, cx);
        }
        cx.notify();
    }

    fn retry(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some((thread, entry)) = self.entry(id).filter(|(_, entry)| matches!(entry.state, State::Failed(_))) else { return };
        (entry.running, entry.state) = (None, State::Idle);
        self.start_waiting(&thread, cx);
        cx.notify();
    }

    fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(thread) = self.entry(id).map(|(thread, _)| thread) else { return };
        let entries = self.drafts.get_mut(&thread).expect("just found");
        let gone: Vec<Entry> = entries.extract_if(.., |entry| entry.id == id).collect();
        self.release(&thread, gone, cx);
        cx.notify();
    }

    /// Lets go of attachments no message will use: the upload, the server's copy and ours.
    fn release(&mut self, thread: &SharedString, entries: Vec<Entry>, cx: &mut Context<Self>) {
        for mut entry in entries {
            entry.running = None;
            for name in [entry.arriving.take(), entry.uploaded.take()].into_iter().flatten() {
                self.discard(thread, name, cx);
            }
            if let Some(tile) = entry.tile.take() {
                cx.drop_image(tile, None);
            }
            self.forget(vec![entry.source]);
        }
    }

    fn discard(&self, thread: &str, name: String, cx: &App) {
        if let Some(server) = self.server(thread, cx) {
            self.live.read(cx).runtime().spawn(transfer::discard(server, name));
        }
    }

    // After sending.

    fn left_with(&mut self, files: &[Attachment]) -> Option<(SharedString, Vec<Entry>)> {
        let at = self.leaving_with(files)?;
        Some(self.leaving.remove(at))
    }

    fn leaving_with(&self, files: &[Attachment]) -> Option<usize> {
        let first = files.first()?;
        self.leaving.iter().position(|(_, entries)| entries.iter().any(|entry| entry.uploaded.as_deref() == Some(first.id.as_ref())))
    }

    fn settle(&mut self, files: &[Attachment]) {
        if let Some((_, entries)) = self.left_with(files) {
            self.forget(entries.into_iter().map(|entry| entry.source).collect());
        }
    }

    fn take_back(&mut self, thread: &SharedString, files: &[Attachment], cx: &mut Context<Self>) {
        let Some((_, mut entries)) = self.left_with(files) else { return };
        // The server may have used up its copies, so each is looked up again.
        entries.iter_mut().for_each(|entry| entry.state = State::Idle);
        self.drafts.entry(thread.clone()).or_default().splice(0..0, entries);
        self.start_waiting(thread, cx);
        cx.notify();
    }
}

fn store_copy(store: Option<&Store>, bytes: &[u8]) -> Source {
    let kept = store.and_then(|store| store.drafts.keep(bytes).ok());
    match kept.and_then(|name| Some((store?.drafts.path(&name)?, name))) {
        Some((path, name)) => Source::Copy { name, path },
        None => Source::Memory(Arc::new(bytes.to_vec())),
    }
}

/// Shows an image of a draft or a sent message on its own.
#[derive(Clone)]
enum Origin {
    Draft { source: Source, size: u64 },
    Sent { thread: SharedString, file: Attachment },
}

impl Attachments {
    /// Reads an image's bytes, wherever they are.
    fn read(&self, origin: Origin, cx: &App) -> Task<Result<Vec<u8>, String>> {
        const UNAVAILABLE: &str = "Image unavailable. The file may have been moved or deleted.";
        let runtime = self.live.read(cx).runtime();
        let work = match origin {
            Origin::Draft { source, size } => {
                let read = runtime.spawn_blocking(move || source.read(size, kinds::MAX_IMAGE_SOURCE));
                runtime.spawn(async move { read.await.ok().flatten().ok_or(UNAVAILABLE.to_owned()) })
            }
            Origin::Sent { thread, file } => match self.server(&thread, cx) {
                Some(server) => runtime.spawn(transfer::fetch(server, file.id.to_string(), file.name.to_string(), file.mime.to_string(), kinds::MAX_IMAGE_SOURCE)),
                None => return Task::ready(Err(UNAVAILABLE.into())),
            },
        };
        cx.background_executor().spawn(async move { work.await.unwrap_or(Err(UNAVAILABLE.into())) })
    }

    fn is_connected(&self, thread: &str, cx: &App) -> bool {
        self.model.read(cx).environment(thread).is_some_and(|known| known.link == Link::Connected)
    }
}
