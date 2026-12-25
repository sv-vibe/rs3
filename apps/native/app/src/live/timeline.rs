//! What the timeline asks of an environment beyond following its thread.
use super::{Event, Live, Remote, Server, blocking, commands::{Outcome, new_id}, thread::Op};
use crate::{model::split, timeline::{images, item::{Fold, Source}}};
use gpui_kit::{Context, RenderImage, SharedString, SvgRenderer};
use rs3_core::net::HttpError;
use rs3_wire::{
    generated::{OrchestrationV2AppThread as AppThread, OrchestrationV2SearchThreadInput as SearchInput, OrchestrationV2SearchThreadResult as Found},
    methods::OrchestrationSearchThread,
};
use serde_json::{Value, json};
use std::sync::Arc;

const MAX_IMAGE: usize = 50 * 1024 * 1024;

impl Remote {
    /// The folder a thread works in.
    pub fn root(&self, thread: &AppThread) -> Option<String> {
        let project = || {
            let shell = self.shell.lock().unwrap();
            shell.shell()?.projects.iter().find(|project| project.id == thread.project_id).map(|project| project.workspace_root.clone())
        };
        thread.worktree_path.clone().or_else(project)
    }
}

impl Server {
    async fn image(&self, source: &Source) -> Result<Vec<u8>, SharedString> {
        let resource = match source {
            Source::File { thread, path } => json!({ "_tag": "media-file", "threadId": thread.as_ref(), "path": path.as_ref() }),
            Source::Output { thread, item, index } => json!({ "_tag": "tool-output-image", "threadId": thread.as_ref(), "itemId": item.as_ref(), "index": index }),
            Source::Unavailable | Source::Web(_) => return Err("Image unavailable".into()),
        };
        let address = self.address(&resource).await.map_err(|error| SharedString::from(super::commands::describe(&error)))?;
        let fetched = self.http().fetch(&address, MAX_IMAGE).await.map_err(explain)?;
        Ok(fetched.body.to_vec())
    }
}

fn explain(error: HttpError) -> SharedString {
    match error {
        HttpError::TooLarge => "The image is too large to show.".into(),
        HttpError::NotFound => "The file no longer exists.".into(),
        HttpError::Failed(failure) => super::environment::explain(&failure).into(),
        HttpError::Refused { detail, .. } if !detail.is_empty() => detail.into(),
        _ => "The file could not be loaded.".into(),
    }
}

impl Live {
    pub fn show_tools(&self, thread: &str, visibility: rs3_core::state::worklog::ToolCallVisibility) {
        self.with_timeline(thread, |remote, id, kept| {
            kept.set_visibility(visibility);
            kept.publish(remote, id);
            vec![]
        });
    }

    /// Opens or closes part of the open thread. Works offline too, for what is already here.
    pub fn toggle(&self, thread: &str, fold: &Fold) {
        self.with_timeline(thread, |remote, id, kept| {
            let ops = kept.toggle(fold);
            kept.publish(remote, id);
            ops
        });
    }

    /// Opens the folds that hide an entry of the open thread. False when none did.
    pub fn reveal(&self, thread: &str, entry: &str) -> bool {
        let mut found = false;
        self.with_timeline(thread, |remote, id, kept| {
            found = kept.reveal(entry);
            kept.publish(remote, id);
            vec![]
        });
        found
    }

    /// The folder a thread works in.
    pub fn root(&self, key: &str) -> Option<String> {
        let (environment, id) = split(key);
        let joined = self.joined.iter().find(|joined| joined.remote.id == environment)?;
        let kept = joined.kept.get(id)?.lock().unwrap();
        joined.remote.root(&kept.state.projection()?.thread)
    }

    fn with_timeline(&self, thread: &str, change: impl FnOnce(&Remote, &str, &mut super::thread::Kept) -> Vec<Op>) {
        let (environment, id) = split(thread);
        let Some(joined) = self.joined.iter().find(|joined| joined.remote.id == environment) else { return };
        let Some(kept) = joined.kept.get(id) else { return };
        let ops = change(&joined.remote, id, &mut kept.lock().unwrap());
        ops.into_iter().for_each(|op| self.op(thread, op));
    }

    /// An image, no larger than `side` pixels either way.
    pub fn image(&self, thread: &str, source: Source, side: u32, svg: SvgRenderer) -> impl Future<Output = Result<Arc<RenderImage>, SharedString>> + use<> {
        let (remote, net) = (self.server(thread), self.net.clone());
        let work = self.runtime.spawn(async move {
            let bytes = match (&source, remote) {
                (Source::Web(address), _) => net.fetch_public(address, MAX_IMAGE).await.map_err(explain)?.body.to_vec(),
                (_, Some(remote)) => remote.image(&source).await?,
                (_, None) => return Err("The environment is not connected.".into()),
            };
            blocking(move || images::decode(&bytes, side, &svg)).await.flatten().ok_or_else(|| "The image could not be read.".into())
        });
        async move { work.await.unwrap_or_else(|_| Err("The image could not be loaded.".into())) }
    }

    /// Searches the whole thread on its server, so turns that are not loaded are found too.
    pub fn find(&self, thread: &str, query: &str, dark: bool, start: Option<(SharedString, i64)>, offset: i64) -> impl Future<Output = Result<Found, SharedString>> + use<> {
        let remote = self.remote(thread);
        let mut input = json!({ "threadId": split(thread).1, "query": query, "theme": if dark { "dark" } else { "light" }, "noneSelectedLabel": "None selected", "skills": [] });
        if let Some((entry, occurrence)) = start {
            input["start"] = json!({ "entryId": entry.as_ref(), "occurrence": occurrence });
        }
        if offset != 0 {
            input["offset"] = offset.into();
        }
        let work = self.runtime.spawn(async move {
            let remote = remote.ok_or("The environment is not connected.")?;
            let input = serde_json::from_value::<SearchInput>(input).map_err(|error| SharedString::from(error.to_string()))?;
            remote.environment.call::<OrchestrationSearchThread>(&input).await.map_err(|error| super::commands::describe(&error).into())
        });
        async move { work.await.unwrap_or_else(|_| Err("The search ended early.".into())) }
    }

    /// Starts a thread from what one of its turns answered, and opens it.
    pub fn fork(&mut self, origin: gpui_kit::AnyWindowHandle, thread: &str, source: &str, run: &str, cx: &mut Context<Self>) {
        let Some(remote) = self.remote(thread) else { return };
        let target = new_id();
        let command: Value = json!({
            "type": "thread.fork", "commandId": new_id(), "createdBy": "user", "creationSource": "web",
            "sourceThreadId": source, "targetThreadId": target, "sourcePoint": { "type": "run", "runId": run },
        });
        let (from, target) = (SharedString::from(thread.to_owned()), remote.key(&target));
        self.ask(async move { remote.dispatch(command).await }, move |this, outcome, cx| match outcome {
            Outcome::Done => cx.emit(Event::Forked { origin, from, thread: target }),
            outcome => this.report("fork this thread", outcome, cx),
        }, cx);
    }
}
