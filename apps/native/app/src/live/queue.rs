//! Changing a message that waits in the queue. The message box holds its words and files as a draft of their own, under
//! [`slot`], so the thread's draft stays as it is until the edit ends.
use super::*;
use rs3_wire::generated::ModelSelection;
use serde::{Deserialize, Serialize};

/// What the web sends in place of words with files alone, since a queued message cannot be empty.
const FILES_ONLY: &str = "[User attached one or more files without additional text. Respond using the conversation context and the attached files.]";

/// The words of a message, without those that only stand for its files.
pub fn words(text: &str) -> &str {
    text.strip_suffix(FILES_ONLY).map_or(text, |rest| if rest.trim().is_empty() || rest.trim().eq_ignore_ascii_case("ultrathink:") { rest.trim_end() } else { text })
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Contents {
    /// Markdown, as the message box writes it.
    pub text: String,
    /// The server's ids.
    pub files: Vec<String>,
    /// The id of the record of the response it replies to.
    pub reply: Option<String>,
    /// None while it runs with what the thread does.
    pub model: Option<ModelSelection>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Edit {
    pub run: String,
    message: String,
    /// What the server has.
    pub was: Contents,
    /// The model picked meanwhile, for the next start of the app.
    picked: Option<ModelSelection>,
    /// On its way to the server.
    #[serde(skip)]
    pub sent: Option<Contents>,
    /// What was picked for the thread's own next message.
    #[serde(skip)]
    own: Option<Wish>,
}

/// A queued message, for the message box.
pub struct Opened {
    pub text: String,
    pub files: Vec<Attachment>,
    pub reply: Option<Value>,
}

/// The name of an edit's draft among those of the threads.
pub fn slot(thread: &str, run: &str) -> SharedString {
    format!("{thread}#{run}").into()
}

impl Live {
    pub fn editing(&self, key: &str) -> Option<&Edit> {
        self.edits.get(key)
    }

    /// The draft the message box shows for a thread.
    pub fn slot(&self, key: &SharedString) -> SharedString {
        self.edits.get(key).map_or_else(|| key.clone(), |edit| slot(key, &edit.run))
    }

    /// Why no queued message can be edited now.
    pub fn edit_refused(&self, key: &str, cx: &App) -> Option<&'static str> {
        let asks = self.model.read(cx).details(key).is_some_and(|details| !details.requests.questions.is_empty());
        asks.then_some("Answer the question to edit queued messages")
    }

    pub fn begin_edit(&mut self, key: &SharedString, run: &str, cx: &mut Context<Self>) -> Option<Opened> {
        let (message, model, follows) = self.projection(key, |projection| {
            let run = projection.runs.iter().find(|held| held.id == run)?;
            let message = projection.messages.iter().rfind(|message| message.id == run.user_message_id)?;
            Some((message.clone(), run.model_selection.clone(), message.follows_thread_selection == Some(true)))
        })??;
        self.learn_comments(key, &message.id);
        let model = Some(model).filter(|_| !follows);
        let own = self.wishes.remove(key);
        self.wishes.insert(key.clone(), Wish { model: model.as_ref().map(Into::into), mode: own.as_ref().and_then(|own| own.mode.clone()) });
        let text = words(&message.text);
        let reply = rs3_core::cite::without_reply(text).and_then(|(id, rest)| Some((self.records.get(&id)?.clone(), rest)));
        let (reply, text) = reply.map_or_else(|| (None, text.to_owned()), |(reply, rest)| (Some(reply), rest));
        self.edits.insert(key.clone(), Edit { run: run.to_owned(), message: message.id, was: Contents { model, ..Default::default() }, own, ..Default::default() });
        self.edit_changed(key, cx);
        Some(Opened { text, files: message.attachments.iter().filter_map(crate::attachments::from_wire).collect(), reply })
    }

    /// Notes what the message box shows of a message right after it was opened there, or was saved.
    pub fn set_edited(&mut self, key: &str, was: Contents) {
        if let Some(edit) = self.edits.get_mut(key) {
            edit.was = was;
        }
    }

    pub fn end_edit(&mut self, key: &SharedString, keeps_model: bool, cx: &mut Context<Self>) {
        let Some(edit) = self.edits.remove(key) else { return };
        let wish = self.wishes.remove(key).unwrap_or_default();
        let mut own = edit.own.unwrap_or_default();
        own.mode = wish.mode;
        if keeps_model && own.model.is_none() {
            own.model = wish.model;
        }
        if own != Wish::default() {
            self.wishes.insert(key.clone(), own);
        }
        self.edit_changed(key, cx);
    }

    /// The model picked for the thread's next message, or for the edited one.
    pub fn picked_model(&self, key: &str) -> Option<ModelSelection> {
        self.wishes.get(key)?.model.as_ref().map(Into::into)
    }

    /// What to save of the edits, by the name of each one's draft.
    pub fn saved_edits(&self) -> Vec<(SharedString, Value)> {
        self.edits.iter().map(|(key, edit)| (slot(key, &edit.run), json!(Edit { picked: self.picked_model(key), ..edit.clone() }))).collect()
    }

    pub fn restore_edit(&mut self, slot: &str, edit: Value) {
        let Ok(edit) = serde_json::from_value::<Edit>(edit) else { return };
        let Some(key) = slot.strip_suffix(&edit.run).and_then(|key| key.strip_suffix('#')).map(|key| SharedString::from(key.to_owned())) else { return };
        self.wishes.insert(key.clone(), Wish { model: edit.picked.as_ref().map(Into::into), mode: None });
        self.edits.insert(key, edit);
    }

    /// Replaces the queued message. `steer` also sends it into the running turn.
    pub fn save_edit(&mut self, key: &SharedString, sent: Contents, text: String, files: &[Attachment], steer: bool, cx: &mut Context<Self>) {
        const WHAT: &str = "Could not save the edited queued message.";
        let is_connected = self.model.read(cx).environment(key).is_some_and(|known| known.link == Link::Connected);
        let Some(remote) = self.remote(key).filter(|_| is_connected) else { return self.notify(Notice::error(WHAT, "The environment is not connected. Try again once it is."), cx) };
        let is_held = |record: &Value| record["attachmentId"].as_str().is_none_or(|id| files.iter().any(|file| file.id == id));
        let records: Vec<_> = self.records_in(&text).into_iter().filter(is_held).collect();
        let Some(edit) = self.edits.get_mut(key).filter(|edit| edit.sent.is_none()) else { return };
        let run = edit.run.clone();
        let command = on_thread("queued-run.edit", split(key).1, json!({
            "runId": run, "text": if text.trim().is_empty() { FILES_ONLY } else { &text }, "modelSelection": sent.model,
            "attachments": files.iter().map(crate::attachments::to_wire).collect::<Vec<_>>(), "context": { "version": 1, "records": records },
        }));
        edit.sent = Some(sent);
        self.edit_changed(key, cx);
        let key = key.clone();
        self.ask(async move { remote.dispatch(command).await }, move |this, outcome, cx| {
            let Some(edit) = this.edits.get_mut(&key).filter(|edit| edit.run == run) else { return };
            let sent = edit.sent.take();
            let notice = match outcome {
                Outcome::Done => {
                    edit.was = sent.unwrap_or_default();
                    cx.emit(Event::EditSaved { thread: key.clone(), steer });
                    return this.edit_changed(&key, cx);
                }
                Outcome::NotConnected => Notice::error(WHAT, "The environment is not connected. Try again once it is."),
                Outcome::Unknown => Notice::error("Not confirmed: the edited queued message", "The connection dropped before this finished. Your edit is still in the composer; save it again."),
                Outcome::Refused(reason) => Notice::error(WHAT, reason),
            };
            let notice = this.about(notice, &key, cx);
            this.notify(notice, cx);
            this.edit_changed(&key, cx);
            this.follow_edit(&key, cx);
        }, cx);
    }

    /// Whether the server has these words and files already, though no answer said so.
    pub fn has_message(&self, key: &str, now: &Contents, text: &str) -> bool {
        let Some(edit) = self.edits.get(key) else { return false };
        let is_same = |projection: &rs3_core::state::Projection| {
            let message = projection.messages.iter().rfind(|message| message.id == edit.message)?;
            // A new file gets another name when the message takes it.
            Some(words(&message.text) == text && message.attachments.len() == now.files.len() && now.model == edit.was.model)
        };
        self.projection(key, is_same).flatten() == Some(true)
    }

    /// Notices that an edited message is no longer queued: it was sent, or removed elsewhere. A save on its way decides
    /// first, and an old copy of the thread says nothing.
    pub(super) fn follow_edit(&mut self, key: &SharedString, cx: &mut Context<Self>) {
        let Some(edit) = self.edits.get(key).filter(|edit| edit.sent.is_none()) else { return };
        let Some(details) = self.model.read(cx).details(key) else { return };
        if details.sync == Sync::Deleted || details.sync == Sync::Live && details.queue.iter().all(|queued| *queued.run != edit.run) {
            cx.emit(Event::EditLeft(key.clone()));
        }
    }

    /// The subagents a response reported on, for a reply to it.
    pub fn reported(&self, key: &str, item: &str) -> Vec<rs3_core::cite::Reported> {
        let mut found = self.projection(key, |projection| rs3_core::cite::reported(projection, item)).unwrap_or_default();
        for one in found.iter_mut().filter(|one| one.title.trim().is_empty()) {
            let environment = one.environment.as_deref().unwrap_or(split(key).0);
            let title = self.remote(&format!("{environment}/")).and_then(|remote| {
                let state = remote.shell.lock().unwrap();
                state.shell()?.threads.iter().find(|thread| thread.id == one.thread).map(|thread| thread.title.trim().to_owned())
            });
            one.title = title.filter(|title| !title.is_empty()).unwrap_or_else(|| "Agent".into());
        }
        found
    }

    fn edit_changed(&self, key: &SharedString, cx: &mut Context<Self>) {
        self.model.update(cx, |_, cx| cx.emit(Change::Details(key.clone())));
    }
}
