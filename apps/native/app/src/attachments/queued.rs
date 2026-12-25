//! The files of a queued message while the message box edits it. The server lets several messages of a thread name the same
//! copy, and gives up only copies that no message has. Our own copies keep the files if it does.
use super::*;

impl Attachments {
    /// Shows the files of a queued message as a draft of their own.
    pub fn show_sent(&mut self, slot: &SharedString, files: Vec<Attachment>, cx: &mut Context<Self>) {
        let entries = files.into_iter().map(|file| {
            let mut entry = Entry::new(file.name.to_string(), file.mime.to_string(), file.size, file.is_image, Source::Gone);
            (entry.uploaded, entry.is_paste, entry.state) = (Some(file.id.to_string()), file.is_paste, State::Ready);
            entry
        });
        self.drafts.insert(slot.clone(), entries.collect());
        self.fetch_copies(slot, cx);
        cx.notify();
    }

    pub(super) fn fetch_copies(&mut self, slot: &SharedString, cx: &mut Context<Self>) {
        let Some(server) = self.server(slot, cx) else { return };
        let bare = |entry: &&Entry| entry.source == Source::Gone && entry.uploaded.is_some();
        let bare: Vec<_> = self.drafts.get(slot).into_iter().flatten().filter(bare).map(|entry| (entry.id.clone(), entry.sent())).collect();
        for (id, file) in bare {
            let (server, store) = (server.clone(), self.store.clone());
            let work = async move {
                let bytes = transfer::fetch(server, file.id.to_string(), file.name.to_string(), file.mime.to_string(), file.size).await.ok()?;
                tokio::task::spawn_blocking(move || store_copy(store.as_deref(), &bytes)).await.ok()
            };
            self.ask(work, move |this, source, cx| {
                let Some(source) = source.flatten() else { return };
                let Some((thread, entry)) = this.entry(&id) else { return this.forget(vec![source]) };
                entry.source = source;
                // The message went away with its files before this was here.
                if entry.state == State::Missing {
                    entry.state = State::Idle;
                }
                this.draw_tiles(&thread, cx);
                this.start_waiting(&thread, cx);
                cx.notify();
            }, cx);
        }
    }

    /// The names of a draft's files: the server's, for those it has.
    pub fn ids(&self, slot: &str) -> Vec<String> {
        self.drafts.get(slot).into_iter().flatten().map(|entry| entry.uploaded.clone().unwrap_or_else(|| entry.id.to_string())).collect()
    }

    /// The shown files, for a message that stays in the message box until it is saved. Refuses with the reason.
    pub fn look(&mut self, cx: &mut Context<Self>) -> Result<Vec<Attachment>, SharedString> {
        let failed: Vec<SharedString> = self.shown().filter(|entry| matches!(entry.state, State::Failed(_))).map(|entry| entry.id.clone()).collect();
        failed.iter().for_each(|id| self.retry(id, cx));
        if let Some(reason) = self.block(cx) {
            return Err(reason);
        }
        let files: Vec<Attachment> = self.shown().map(Entry::sent).collect();
        kinds::refuse_total(&files).map_or(Ok(files), |reason| Err(reason.into()))
    }

    /// The message was saved with these files, so only our copies go.
    pub fn saved_files(&mut self, slot: &str, cx: &mut Context<Self>) {
        for entry in self.drafts.remove(slot).into_iter().flatten() {
            if let Some(tile) = entry.tile {
                cx.drop_image(tile, None);
            }
            self.forget(vec![entry.source]);
        }
        cx.notify();
    }

    /// Moves the files of a message that is no longer queued below those of the thread's own draft.
    pub fn move_files(&mut self, slot: &str, thread: &SharedString, cx: &mut Context<Self>) {
        let Some(mut entries) = self.drafts.remove(slot) else { return };
        // The server may have dropped its copies, so each is looked up again.
        entries.iter_mut().filter(|entry| entry.state != State::Preparing).for_each(|entry| (entry.state, entry.running) = (State::Idle, None));
        self.drafts.entry(thread.clone()).or_default().extend(entries);
        self.start_waiting(thread, cx);
        self.draw_tiles(thread, cx);
        cx.notify();
    }
}
