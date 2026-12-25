//! What a message is besides its words and files: a reply to a response, or the new version of a queued message.
use super::*;
use crate::live::{Notice, queue::Contents};
use gpui_kit::component::Sizable as _;
use rs3_core::cite;
use serde_json::Value;

/// A draft closed with its edit: its name, its words and what it replies to.
type Closed = (SharedString, String, Option<Value>);

impl Composer {
    /// Shows the draft that belongs in the message box now: the thread's own, or that of an open edit.
    pub(super) fn reslot(&mut self, cx: &mut Context<Self>) {
        let next = self.live().clone().read(cx).slot(&self.thread);
        if next == self.slot {
            return;
        }
        self.keep_comment(cx);
        let draft = self.drafts.remove(&next).unwrap_or(Draft::new(""));
        let draft = self.input.update(cx, |input, cx| input.swap(draft, cx));
        let old = std::mem::replace(&mut self.slot, next.clone());
        if !draft.is_empty() {
            self.drafts.insert(old, draft);
        }
        self.attachments.update(cx, |attachments, cx| attachments.open(next, cx));
        self.menu = None;
        cx.notify();
    }

    fn text_of(&self, slot: &str, cx: &App) -> String {
        if *slot == *self.slot { self.written(cx) } else { self.drafts.get(slot).map(|draft| draft.value().to_string()).unwrap_or_default() }
    }

    // Replies.

    /// What each draft replies to.
    pub fn replies(&self) -> impl Iterator<Item = (&SharedString, &Value)> {
        self.replies.iter()
    }

    pub fn set_reply(&mut self, slot: SharedString, record: Value, cx: &mut Context<Self>) {
        self.live().clone().update(cx, |live, _| live.restore_records(vec![record.clone()]));
        self.replies.insert(slot, record);
        cx.notify();
    }

    /// Replies with what is in the message box to a response.
    pub fn reply(&mut self, record: Value, window: &mut Window, cx: &mut Context<Self>) {
        self.set_reply(self.slot.clone(), record, cx);
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// The reply leads the message, so its card stands above the words about it.
    pub(super) fn with_reply(&self, slot: &str, text: &str) -> String {
        let reference = self.replies.get(slot).map(cite::reference).filter(|reference| !text.contains(reference.as_str()));
        reference.map_or_else(|| text.to_owned(), |reference| format!("{reference} {text}"))
    }

    /// Takes the reply out of a message that comes back, unless its draft has one already.
    pub(super) fn take_reply(&mut self, slot: &str, text: &str, cx: &mut Context<Self>) -> Option<String> {
        let (id, rest) = cite::without_reply(text).filter(|_| !self.replies.contains_key(slot))?;
        let record = self.live().clone().read(cx).held_record(&id)?.clone();
        self.replies.insert(slot.to_owned().into(), record);
        Some(rest)
    }

    pub(super) fn render_reply(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let record = self.replies.get(&self.slot)?;
        let citation = cite::replied(record)?;
        let colors = cx.theme().colors;
        let title = cite::titles(record).map_or("Replying to".to_owned(), |titles| format!("Replying to {titles}"));
        let label = citation.label();
        Some(
            h_flex()
                .id("reply-to")
                .role(Role::Group)
                .aria_label(format!("{title} {label}"))
                .w_full()
                .gap_2()
                .pl(px(12.))
                .pr_2()
                .py(px(6.))
                .border_b_1()
                .border_color(colors.border)
                .text_sm()
                .child(Icon::empty().path("icons/reply.svg").size_4().flex_none().text_color(colors.muted_foreground))
                .child(div().flex_none().max_w(relative(0.5)).truncate().font_weight(FontWeight::MEDIUM).child(title))
                .child(
                    div()
                        .id("reply-source")
                        .test_support()
                        .role(Role::Link)
                        .aria_label(format!("Go to the response this replies to: {label}"))
                        .tab_index(0)
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .cursor_pointer()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(transparent_black())
                        .focus_visible(|label| label.border_color(colors.ring))
                        .text_color(colors.muted_foreground)
                        .hover(|label| label.text_color(colors.foreground))
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(Request::Show(citation.clone()))))
                        .child(label),
                )
                .child(Button::new("cancel-reply").ghost().xsmall().icon(IconName::Close).accessibility_label("Cancel reply").tooltip("Cancel reply").on_click(cx.listener(|this, _, window, cx| {
                    this.replies.remove(&this.slot);
                    this.input.update(cx, |input, cx| input.focus(window, cx));
                    cx.notify();
                }))),
        )
    }

    // Queued messages.

    pub(super) fn is_editing(&self) -> bool {
        self.slot != self.thread
    }

    pub(super) fn is_saving(&self, cx: &App) -> bool {
        self.live().clone().read(cx).editing(&self.thread).is_some_and(|edit| edit.sent.is_some())
    }

    fn contents(&self, thread: &str, slot: &str, cx: &App) -> Contents {
        Contents {
            text: self.text_of(slot, cx),
            files: self.attachments.read(cx).ids(slot),
            reply: self.replies.get(slot).and_then(|record| record["contextId"].as_str()).map(str::to_owned),
            model: self.live().clone().read(cx).picked_model(thread),
        }
    }

    /// Opens a queued message in the message box and puts the thread's own draft aside.
    pub fn edit_queued(&mut self, run: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (live, thread) = (self.live().clone(), self.thread.clone());
        if live.read(cx).edit_refused(&thread, cx).is_some() || self.is_saving(cx) {
            return;
        }
        if let Some(open) = live.read(cx).editing(&thread) {
            if open.run != run && self.contents(&thread, &self.slot, cx) != open.was {
                let notice = Notice::error("Another queued message is being edited", "Save or cancel that edit first.");
                return live.update(cx, |live, cx| live.notify(notice, cx));
            }
            if open.run != run {
                self.cancel_edit(window, cx);
            }
        }
        if !self.is_editing() {
            let Some(opened) = live.update(cx, |live, cx| live.begin_edit(&thread, run, cx)) else { return };
            let slot = live.read(cx).slot(&thread);
            self.drafts.insert(slot.clone(), Draft::new(&opened.text));
            self.replies.extend(opened.reply.map(|reply| (slot.clone(), reply)));
            self.attachments.update(cx, |attachments, cx| attachments.show_sent(&slot, opened.files, cx));
            self.reslot(cx);
            let was = self.contents(&thread, &slot, cx);
            live.update(cx, |live, _| live.set_edited(&thread, was));
        }
        self.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.act(cx, |draft| draft.select(Selection::caret(draft.end())));
        });
    }

    fn close_edit(&mut self, thread: &SharedString, keeps_model: bool, cx: &mut Context<Self>) -> Closed {
        let live = self.live().clone();
        let slot = live.read(cx).slot(thread);
        live.update(cx, |live, cx| live.end_edit(thread, keeps_model, cx));
        self.reslot(cx);
        let text = self.drafts.remove(&slot).map(|draft| draft.value().to_string()).unwrap_or_default();
        let reply = self.replies.remove(&slot);
        (slot, text, reply)
    }

    /// Leaves the queued message as it was and brings the thread's own draft back.
    pub fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_editing() || self.is_saving(cx) {
            return;
        }
        let (slot, ..) = self.close_edit(&self.thread.clone(), false, cx);
        self.attachments.update(cx, |attachments, cx| attachments.drop_draft(&slot, cx));
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub(super) fn save_edit(&mut self, opposite: bool, cx: &mut Context<Self>) {
        if self.is_saving(cx) {
            return;
        }
        self.keep_comment(cx);
        let files = match self.attachments.update(cx, |attachments, cx| attachments.look(cx)) {
            Ok(files) => files,
            Err(reason) => return cx.emit(Request::Refused(reason)),
        };
        let sent = self.contents(&self.thread, &self.slot, cx);
        let text = self.with_reply(&self.slot, trimmed(&sent.text));
        let steer = opposite && self.running(cx) && queues(cx);
        let thread = self.thread.clone();
        self.live().clone().update(cx, |live, cx| live.save_edit(&thread, sent, text, &files, steer, cx));
    }

    /// The server has the edit now. What was changed since stays open.
    pub fn edit_saved(&mut self, thread: &SharedString, steer: bool, cx: &mut Context<Self>) {
        let live = self.live().clone();
        let Some((run, was)) = live.read(cx).editing(thread).map(|edit| (edit.run.clone(), edit.was.clone())) else { return };
        if self.contents(thread, &live.read(cx).slot(thread), cx) != was {
            let notice = Notice { is_error: false, ..Notice::error("The earlier edit was saved", "Review your newer changes and save again.") };
            return live.update(cx, |live, cx| live.notify(notice, cx));
        }
        let (slot, ..) = self.close_edit(thread, false, cx);
        self.attachments.update(cx, |attachments, cx| attachments.saved_files(&slot, cx));
        if steer {
            live.update(cx, |live, cx| live.send_queued(thread, &run, cx));
        }
    }

    /// The message was sent or removed while it was edited. An edit that changed it goes below the thread's own draft.
    pub fn edit_left(&mut self, thread: &SharedString, cx: &mut Context<Self>) {
        let live = self.live().clone();
        let held = live.read(cx);
        let Some(was) = held.editing(thread).map(|edit| edit.was.clone()) else { return };
        let slot = held.slot(thread);
        let now = self.contents(thread, &slot, cx);
        let is_same = now == was || held.has_message(thread, &now, &self.with_reply(&slot, trimmed(&now.text)));
        let (slot, text, reply) = self.close_edit(thread, !is_same && now.model != was.model, cx);
        if is_same {
            return self.attachments.update(cx, |attachments, cx| attachments.drop_draft(&slot, cx));
        }
        self.attachments.update(cx, |attachments, cx| attachments.move_files(&slot, thread, cx));
        let text = trimmed(&text).to_owned();
        let text = match reply {
            Some(reply) if !self.replies.contains_key(thread) => {
                self.replies.insert(thread.clone(), reply);
                text
            }
            Some(reply) => format!("{} {text}", cite::reference(&reply)),
            None => text,
        };
        if !text.is_empty() {
            self.restore(thread, &text, cx);
        }
        let model = self.model.read(cx);
        let is_gone = model.details(thread).is_some_and(|details| details.sync == crate::model::Sync::Deleted);
        let words = match model.thread(thread) {
            _ if is_gone => "Its thread is gone. Copy the message to send it elsewhere.".to_owned(),
            Some(thread) => format!("Your unsaved edit in “{}” was kept in the composer.", thread.title),
            None => "Your unsaved edit was kept in the composer.".to_owned(),
        };
        let notice = Notice { is_error: is_gone, copy: is_gone.then(|| text.into()), ..Notice::error("Queued message is no longer queued", words) };
        live.update(cx, |live, cx| live.notify(notice, cx));
    }
}
