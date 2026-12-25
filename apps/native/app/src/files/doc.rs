//! One file as text: what is on disk, what the user typed over it, and saving that.
use super::{Changed, Documents, Files, fail};
use crate::{
    live::{Problem, Workspace},
    model::Change as ModelChange,
};
use gpui_kit::*;
use rs3_core::files::{Change, Decoded, Refusal, Session, decode};
use rs3_wire::methods::{ProjectsReadFile, ProjectsWriteFile};
use serde_json::json;
use std::{sync::Arc, time::Duration};

const PAUSE: Duration = Duration::from_millis(500);
/// What is held in memory of one file.
pub const WHOLE_BYTES: usize = 256 * 1024 * 1024;

#[derive(Clone)]
pub enum Disk {
    Loading,
    Failed(Problem),
    Text(Arc<str>),
    /// Too large for the editor.
    Large(Arc<str>),
    Binary(Arc<[u8]>),
}

pub enum DocEvent {
    /// The text changed other than by typing here.
    Replaced,
    State,
}

pub struct Doc {
    documents: WeakEntity<Documents>,
    store: Option<Arc<rs3_core::store::Store>>,
    pub workspace: Workspace,
    pub path: String,
    pub disk: Disk,
    /// Every line ends with `\r\n`. The editor gets and gives `\n`.
    is_crlf: bool,
    pub recovered: bool,
    recovery_key: String,
    is_outside: bool,
    session: Session,
    /// The server's name for the bytes last fetched whole.
    revision: Option<String>,
    /// How many tabs show it.
    pub viewers: usize,
    pub error: Option<SharedString>,
    timer: Task<()>,
    read: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DocEvent> for Doc {}

fn uses_crlf(text: &str) -> bool {
    text.contains('\n') && text.matches('\n').count() == text.matches("\r\n").count()
}

impl Doc {
    pub fn new(files: &Entity<Files>, workspace: Workspace, path: String, cx: &mut Context<Self>) -> Self {
        let model = files.read(cx).live.read(cx).model.clone();
        let documents = files.read(cx).documents.clone();
        let subscriptions = vec![
            cx.subscribe(&documents, |this: &mut Self, _, _: &Changed, cx| this.reload(cx)),
            cx.subscribe(&model, |this, _, change, cx| {
                if matches!(change, ModelChange::Environments) {
                    this.reconnected(cx);
                }
            }),
        ];
        let mut this = Self {
            documents: documents.downgrade(),
            store: files.read(cx).store.clone(),
            is_outside: crate::live::is_absolute(&path),
            recovered: false,
            recovery_key: format!("{}\0{}", workspace.key(), path),
            workspace,
            path,
            disk: Disk::Loading,
            is_crlf: false,
            session: Session::default(),
            revision: None,
            viewers: 0,
            error: None,
            timer: Task::ready(()),
            read: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    pub fn may_write(&self) -> bool {
        !self.is_outside && self.workspace.may("filesystem:write") == Some(true)
    }

    /// Whether the file itself can never be saved from here, whatever the connection allows.
    pub fn is_outside(&self) -> bool {
        self.is_outside
    }

    pub fn is_pending(&self) -> bool {
        self.session.draft().is_some()
    }

    pub fn has_conflict(&self) -> bool {
        self.session.draft().is_some_and(|draft| draft.changed_on_disk)
    }

    pub fn is_saving(&self) -> bool {
        self.session.is_saving()
    }

    pub fn is_overwriting(&self) -> bool {
        self.session.is_overwriting()
    }

    /// The text to show: what the user typed, or else what is on disk.
    pub fn text(&self) -> Option<SharedString> {
        let Disk::Text(disk) = &self.disk else { return None };
        let text = self.session.draft().map_or(disk.as_ref(), |draft| &draft.text);
        Some(if self.is_crlf { text.replace("\r\n", "\n").into() } else { text.to_owned().into() })
    }

    pub fn edit(&mut self, text: &str, cx: &mut Context<Self>) {
        let Disk::Text(disk) = &self.disk else { return };
        let text = if self.is_crlf { text.replace('\n', "\r\n") } else { text.to_owned() };
        let shown = self.session.draft().map_or(disk.as_ref(), |draft| &draft.text);
        if text == shown {
            return;
        }
        // An older read can finish after this edit has already been saved.
        self.read = Task::ready(());
        self.session.edit(text, disk);
        self.error = None;
        self.hold(cx);
        self.save_later(cx);
        cx.emit(if self.viewers > 1 { DocEvent::Replaced } else { DocEvent::State });
        cx.notify();
    }

    /// Unsaved text outlives its tab.
    fn hold(&self, cx: &mut Context<Self>) {
        let key = self.recovery_key.clone();
        let draft = self.session.draft().map(|draft| draft.text.clone());
        let (doc, is_pending) = (cx.entity(), self.is_pending());
        let _ = self.documents.update(cx, |files, cx| {
            if let Some(store) = self.store.clone() {
                let previous = std::mem::replace(&mut files.recovery, Task::ready(()));
                files.recovery = cx.background_spawn(async move {
                    previous.await;
                    if let Err(error) = store.save_file_draft(&key, draft.as_deref()) {
                        eprintln!("Could not update file recovery copy: {error}");
                    }
                });
            }
            files.unsaved.retain(|other| *other != doc);
            if is_pending {
                files.unsaved.push(doc);
            }
        });
    }

    fn save_later(&mut self, cx: &mut Context<Self>) {
        self.timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update(cx, |this, cx| this.save(cx));
        });
    }

    /// Saves without waiting, because the tab or the app closes.
    pub fn flush(&mut self, cx: &mut Context<Self>) {
        if self.is_pending() {
            self.session.flush();
            self.save(cx);
        }
    }

    pub fn overwrite(&mut self, cx: &mut Context<Self>) {
        self.session.overwrite();
        self.save(cx);
    }

    pub fn discard(&mut self, cx: &mut Context<Self>) {
        self.recovered = false;
        self.session.discard();
        if let Disk::Text(text) = &self.disk {
            self.is_crlf = uses_crlf(text);
        }
        self.error = None;
        self.hold(cx);
        self.reload(cx);
        cx.emit(DocEvent::Replaced);
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if !self.may_write() || !self.workspace.is_connected() {
            return cx.notify();
        }
        let Some((text, replaces)) = self.session.next() else { return };
        let mut input = json!({ "cwd": self.workspace.folder, "relativePath": self.path, "contents": text });
        if let Some(replaces) = replaces {
            input["ifRevisions"] = replaces.into();
        }
        let workspace = self.workspace.clone();
        cx.spawn(async move |this, cx| {
            let answer = workspace.call::<ProjectsWriteFile>(input).await;
            let _ = this.update(cx, |this, cx| this.saved(text, answer.map(drop), cx));
        })
        .detach();
        cx.notify();
    }

    fn saved(&mut self, text: String, answer: Result<(), Problem>, cx: &mut Context<Self>) {
        let refusal = answer.as_ref().map(|_| ()).map_err(|problem| match problem {
            _ if problem.is("changed_on_disk") => Refusal::ChangedOnDisk,
            Problem::Unknown => Refusal::Unknown,
            _ => Refusal::Other,
        });
        self.error = answer.err().filter(|problem| !problem.is("changed_on_disk") && *problem != Problem::NotConnected).map(|problem| problem.text());
        if refusal.is_ok() {
            self.recovered = false;
            self.disk = Disk::Text(text.into());
        }
        match self.session.finish(refusal) {
            Change::Settled => {}
            Change::Later => self.save_later(cx),
            Change::Now => self.save(cx),
        }
        self.hold(cx);
        if self.is_pending() && !self.is_saving() && self.viewers == 0 {
            let _ = self.documents.update(cx, |_, cx| cx.emit(super::Event::Unsaved(self.path.clone().into())));
        }
        cx.emit(DocEvent::State);
        cx.notify();
    }

    fn reconnected(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if !self.workspace.is_connected() {
            return;
        }
        if self.is_pending() && !self.is_saving() {
            self.save(cx);
        } else if matches!(self.disk, Disk::Failed(Problem::NotConnected | Problem::Unknown)) {
            self.reload(cx);
        }
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        // The next save finds out whether the file changed meanwhile.
        if self.is_pending() {
            return;
        }
        let (workspace, path, known) = (self.workspace.clone(), self.path.clone(), self.revision.clone());
        let recovery = if matches!(self.disk, Disk::Loading | Disk::Failed(_)) {
            let key = self.recovery_key.clone();
            self.store.clone().map(|store| cx.background_spawn(async move {
                store.file_draft(&key).ok().flatten()
            }))
        } else { None };
        self.read = cx.spawn(async move |this, cx| {
            let answer = workspace.call::<ProjectsReadFile>(json!({ "cwd": workspace.folder, "relativePath": path })).await;
            let is_outside = answer.as_ref().is_ok_and(|read| read.read_only == Some(true));
            let is_whole = answer.as_ref().map_or_else(|problem| problem.is("binary_file"), |read| read.truncated);
            let (disk, revision) = match answer {
                _ if is_whole => match Self::whole(&workspace, &path, known, cx).await {
                    Some(fetched) => fetched,
                    None => return,
                },
                Ok(read) => (Disk::Text(read.contents.into()), None),
                Err(problem) => (Disk::Failed(problem), None),
            };
            let recovered = match recovery { Some(read) => read.await, None => None };
            let _ = this.update(cx, |this, cx| {
                if this.is_pending() { return }
                this.is_outside = is_outside || crate::live::is_absolute(&this.path);
                this.revision = revision;
                this.show(disk, cx);
                if let (Disk::Text(disk), Some(text)) = (&this.disk, recovered) {
                    if disk.as_ref() != text {
                        this.is_crlf = uses_crlf(&text);
                        this.session.recover(text);
                        this.recovered = true;
                    }
                    this.hold(cx);
                }
            });
        });
    }

    /// Fetches the bytes, unless they are the `known` ones.
    async fn whole(workspace: &Workspace, path: &str, known: Option<String>, cx: &AsyncApp) -> Option<(Disk, Option<String>)> {
        let asset = match workspace.asset(workspace.resource(path, true)).await {
            Ok(asset) => asset,
            Err(problem) => return Some((Disk::Failed(problem), None)),
        };
        if known.is_some() && known == asset.revision {
            return None;
        }
        let bytes = match workspace.fetch(&asset.url, WHOLE_BYTES).await {
            Ok(bytes) => bytes,
            Err(problem) => return Some((Disk::Failed(problem), None)),
        };
        let disk = cx.background_spawn(async move {
            match decode(&bytes) {
                Decoded::Text(text) => Disk::Large(text.into()),
                Decoded::Binary | Decoded::Unknown => Disk::Binary(bytes.into()),
            }
        });
        Some((disk.await, asset.revision))
    }

    fn show(&mut self, disk: Disk, cx: &mut Context<Self>) {
        if self.is_pending() {
            return;
        }
        let is_same = match (&self.disk, &disk) {
            (Disk::Text(old), Disk::Text(new)) | (Disk::Large(old), Disk::Large(new)) => old == new,
            (Disk::Binary(old), Disk::Binary(new)) => old == new,
            // What was read stays readable while the connection is away.
            (Disk::Text(_) | Disk::Large(_) | Disk::Binary(_), Disk::Failed(Problem::NotConnected | Problem::Unknown)) => true,
            _ => false,
        };
        if is_same {
            return;
        }
        if let Disk::Text(text) = &disk {
            self.is_crlf = uses_crlf(text);
        }
        self.disk = disk;
        cx.emit(DocEvent::Replaced);
        cx.notify();
    }
}

impl Files {
    /// The one [`Doc`] of a file: two tabs of it share what is typed.
    pub fn doc(files: &Entity<Self>, workspace: &Workspace, path: &str, cx: &mut App) -> Entity<Doc> {
        let held = |doc: &Entity<Doc>, cx: &App| {
            let doc = doc.read(cx);
            doc.path == path && doc.workspace.key() == workspace.key()
        };
        let documents = files.read(cx).documents.clone();
        let found = documents.read(cx).docs.iter().filter_map(WeakEntity::upgrade).find(|doc| held(doc, cx));
        found.unwrap_or_else(|| {
            let doc = cx.new(|cx| Doc::new(files, workspace.clone(), path.to_owned(), cx));
            documents.update(cx, |files, _| {
                files.docs.retain(|doc| doc.upgrade().is_some());
                files.docs.push(doc.downgrade());
            });
            doc
        })
    }

}

impl Documents {
    /// Saves what is still unsaved, for as long as the app gives a closing window.
    pub fn flush(&mut self, cx: &mut Context<Self>) -> Vec<Entity<Doc>> {
        let docs = self.unsaved.clone();
        docs.iter().for_each(|doc| doc.update(cx, Doc::flush));
        docs
    }
}

/// Says that a file whose tab is closed could not be saved.
pub fn say_unsaved(files: &Entity<Files>, path: &SharedString, window: &mut Window, cx: &mut App) {
    let Some(doc) = files.read(cx).documents.read(cx).unsaved.iter().find(|doc| doc.read(cx).path == path.as_ref()).cloned() else { return };
    let doc = doc.read(cx);
    let text = if doc.has_conflict() { format!("{path} changed on disk while you were editing. Open it again to choose which version to keep.").into() } else { doc.error.clone().unwrap_or_else(|| "Please try again.".into()) };
    fail("Could not save file", text, window, cx);
}
