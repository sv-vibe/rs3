//! Keeps attachments with their drafts across restarts, and drops those whose draft is gone.
use super::{Attachments, Entry, State, pictures, transfer::Source};
use crate::model::{Attachment, Link};
use gpui_kit::{Context, SharedString};
use rs3_core::store::Drafts;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, path::PathBuf, time::{Duration, SystemTime, UNIX_EPOCH}};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    id: String,
    name: String,
    mime: String,
    size: u64,
    #[serde(default)]
    is_image: bool,
    #[serde(default)]
    is_paste: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    copy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    /// When the file at `path` last changed, in nanoseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    modified: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    uploaded: Option<String>,
    #[serde(default)]
    print: u64,
}

impl From<&Entry> for Saved {
    fn from(entry: &Entry) -> Self {
        let mut saved = Self {
            id: entry.id.to_string(),
            name: entry.name.to_string(),
            mime: entry.mime.to_string(),
            size: entry.size,
            is_image: entry.is_image,
            is_paste: entry.is_paste,
            copy: None,
            path: None,
            modified: None,
            uploaded: entry.uploaded.clone(),
            print: entry.print,
        };
        match &entry.source {
            Source::Copy { name, .. } => saved.copy = Some(name.clone()),
            Source::Original { path, modified } => {
                saved.path = path.to_str().map(str::to_owned);
                saved.modified = modified.and_then(|at| at.duration_since(UNIX_EPOCH).ok()).map(|since| since.as_nanos() as u64);
            }
            Source::Memory(_) | Source::Gone => {}
        }
        saved
    }
}

impl Saved {
    fn restore(self, shelf: &Drafts) -> Entry {
        let source = match (self.copy.and_then(|name| Some((shelf.path(&name)?, name))), self.path) {
            (Some((path, name)), _) => Source::Copy { name, path },
            (None, Some(path)) => Source::Original { path: PathBuf::from(path), modified: self.modified.map(|nanos| -> SystemTime { UNIX_EPOCH + Duration::from_nanos(nanos) }) },
            (None, None) => Source::Gone,
        };
        let mut entry = Entry::new(self.name, self.mime, self.size, self.is_image, source);
        (entry.id, entry.is_paste, entry.uploaded, entry.print) = (self.id.into(), self.is_paste, self.uploaded, self.print);
        entry
    }
}

fn to_saved(entries: &[Entry]) -> Vec<Value> {
    // One that is still being copied has nothing to come back to.
    entries.iter().filter(|entry| entry.state != State::Preparing).filter_map(|entry| serde_json::to_value(Saved::from(entry)).ok()).collect()
}

impl Attachments {
    /// Puts back what was attached before the app closed.
    pub fn restore(&mut self, thread: &SharedString, files: &[Value], cx: &mut Context<Self>) {
        let entries = self.read_saved(files);
        if !entries.is_empty() {
            self.drafts.entry(thread.clone()).or_default().splice(0..0, entries);
            cx.notify();
        }
    }

    /// The same for the files of a message whose fate is not known yet.
    pub fn restore_sent(&mut self, thread: &SharedString, files: &[Value]) -> Vec<Attachment> {
        let entries = self.read_saved(files);
        let sent = entries.iter().map(Entry::sent).collect();
        if !entries.is_empty() {
            self.leaving.push((thread.clone(), entries));
        }
        sent
    }

    fn read_saved(&self, files: &[Value]) -> Vec<Entry> {
        let Some(store) = &self.store else { return vec![] };
        files.iter().filter_map(|file| Saved::deserialize(file).ok()).map(|saved| saved.restore(&store.drafts)).collect()
    }

    /// What to save of each draft.
    pub fn saved(&self) -> impl Iterator<Item = (&SharedString, Vec<Value>)> {
        self.drafts.iter().map(|(thread, entries)| (thread, to_saved(entries)))
    }

    /// What to save of a message on its way.
    pub fn saved_sent(&self, files: &[Attachment]) -> Vec<Value> {
        self.leaving_with(files).map_or(vec![], |at| to_saved(&self.leaving[at].1))
    }

    pub(super) fn forget(&self, sources: Vec<Source>) {
        let copies: Vec<String> = sources.into_iter().filter_map(|source| if let Source::Copy { name, .. } = source { Some(name) } else { None }).collect();
        if let Some(store) = self.store.as_ref().filter(|_| !copies.is_empty()) {
            store.drafts.forget(copies);
        }
    }

    /// Makes the pictures of images that were restored.
    pub(super) fn draw_tiles(&mut self, thread: &SharedString, cx: &mut Context<Self>) {
        let bare = |entry: &&Entry| entry.is_image && entry.tile.is_none() && entry.state != State::Preparing;
        let bare: Vec<_> = self.drafts.get(thread).into_iter().flatten().filter(bare).map(|entry| (entry.id.clone(), entry.source.clone(), entry.size)).collect();
        for (id, source, size) in bare {
            let work = move || pictures::square(&source.read(size, super::kinds::MAX_IMAGE_SOURCE)?).ok();
            self.off_thread(work, move |this, tile, cx| {
                if let Some((_, entry)) = this.entry(&id) {
                    entry.tile = tile.flatten();
                    cx.notify();
                }
            }, cx);
        }
    }

    /// Forgets a draft whose thread or environment is gone.
    pub(crate) fn drop_draft(&mut self, thread: &SharedString, cx: &mut Context<Self>) {
        if let Some(entries) = self.drafts.remove(thread) {
            self.release(thread, entries, cx);
            cx.notify();
        }
    }

    pub(super) fn follow_environments(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let now: HashMap<SharedString, bool> = model.environments.iter().map(|known| (known.id.clone(), known.link == Link::Connected)).collect();
        let is_back = now.iter().any(|(id, connected)| *connected && self.environments.get(id) != Some(&true));
        self.environments = now;
        // What the server describes decides what may upload.
        self.start_waiting(&self.thread.clone(), cx);
        if is_back && self.pictures.retry_failed() || !self.is_empty() {
            cx.notify();
        }
    }
}
