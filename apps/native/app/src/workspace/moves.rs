//! Forking threads and bringing the work back.
use super::{Event, Workspace};
use crate::{live::{Remote, commands::{Outcome, new_id}}, model::split};
use gpui_kit::*;
use serde_json::{Value, json};
use std::sync::Arc;

impl Workspace {
    pub fn fork(&mut self, key: &SharedString, cx: &mut Context<Self>) {
        let Some(place) = self.place(key, cx) else { return };
        let Some(thread) = place.thread else { return };
        let target = new_id();
        let command = json!({
            "type": "thread.fork", "commandId": new_id(), "createdBy": "user", "creationSource": "web", "sourceThreadId": thread.id, "targetThreadId": target,
            "sourcePoint": { "type": "latest_stable" }, "title": format!("{} fork", thread.title),
        });
        self.dispatch_and_open(place.remote, command, &target, "Could not fork the thread", cx);
    }

    /// Gives a fork's work back to the thread it came from.
    pub fn merge_back(&mut self, key: &SharedString, target: &str, cx: &mut Context<Self>) {
        let command = json!({
            "type": "thread.merge_back", "commandId": new_id(), "createdBy": "user", "creationSource": "web", "sourceThreadId": split(key).1, "targetThreadId": target,
            "sourcePoint": { "type": "latest_stable" },
        });
        let Some(remote) = self.remote(key, cx) else { return };
        self.dispatch_and_open(remote, command, target, "Could not merge back", cx);
    }

    fn dispatch_and_open(&mut self, remote: Arc<Remote>, command: Value, thread: &str, failure: &'static str, cx: &mut Context<Self>) {
        let opened = remote.key(thread);
        cx.spawn(async move |this, cx| {
            let outcome = remote.dispatch(command).await;
            let _ = this.update(cx, |this, cx| match outcome {
                Outcome::Done => cx.emit(Event::Open(opened)),
                Outcome::Refused(reason) => this.fail(failure, reason, cx),
                _ => this.fail(failure, "The connection dropped before this finished.", cx),
            });
        })
        .detach();
    }

    /// Sends a command and says so when it fails.
    pub(super) fn dispatch_about(&mut self, key: &str, failure: &'static str, command: Value, cx: &mut Context<Self>) {
        let Some(remote) = self.remote(key, cx) else { return };
        cx.spawn(async move |this, cx| {
            let reason = match remote.dispatch(command).await {
                Outcome::Done => return,
                Outcome::Refused(reason) => reason,
                Outcome::NotConnected | Outcome::Unknown => "The connection dropped before this finished.".into(),
            };
            let _ = this.update(cx, |this, cx| this.fail(failure, reason, cx));
        })
        .detach();
    }
}
