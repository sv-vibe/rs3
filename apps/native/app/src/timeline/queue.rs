//! Below the last message: those that wait for the running turn, and those still on their way.
use super::{Event, Timeline, draw::{self, icon, icon_button, pressable}};
use crate::{keys, live, model::{Queued, Sending}, theme};
use gpui_kit::{component::{ActiveTheme as _, h_flex, tooltip::Tooltip, v_flex}, prelude::FluentBuilder as _, *};

/// With more than this many, all but the first two are folded.
const MOST: usize = 3;

type Ui<'a> = Context<'a, Timeline>;

impl Timeline {
    /// The last item of the list, which is also the space below the conversation.
    pub(super) fn render_end(&self, window: &Window, cx: &mut Ui) -> AnyElement {
        let (queue, sending) = self.model.read(cx).contents.get(&self.thread).map(|content| (content.details.queue.clone(), content.sending.clone())).unwrap_or_default();
        let gutter = draw::gutter(self.is_narrow, window);
        let is_empty = queue.is_empty() && sending.is_empty();
        // The window keeps some of the room below the last message itself.
        let above = self.above(self.rows.len()) - if is_empty { 8. } else { 0. };
        let end = div().w_full().flex().justify_center().pl(px(gutter)).pr(px(gutter) + self.side).pt(px(above.max(0.)));
        if is_empty {
            return end.into_any_element();
        }
        let count = queue.len();
        let folds = count > MOST;
        let shown = if folds && !self.shows_queue { MOST - 1 } else { count };
        let queued: Vec<_> = queue.into_iter().take(shown).enumerate().map(|(index, queued)| self.render_queued(index, count, queued, cx).into_any_element()).collect();
        let sending: Vec<_> = sending.into_iter().enumerate().map(|(index, sending)| self.render_sending(index, sending, cx).into_any_element()).collect();
        let label = if self.shows_queue { "Show fewer".to_owned() } else { format!("Show all {count} queued") };
        let list = v_flex()
            .id("queue")
            .role(Role::List)
            .aria_label("Queued messages")
            .w_full()
            .max_w(px(theme::CONTENT_WIDTH))
            .items_end()
            .gap_3()
            .pb_2()
            .children(queued)
            .when(folds, |list| {
                list.child(
                    pressable("all-queued", label.clone(), cx).aria_expanded(self.shows_queue).flex().items_center().gap_1().px_1().text_xs().text_color(cx.theme().muted_foreground).child(label).child(draw::chevron(self.shows_queue)).on_click(cx.listener(|this, _, _, cx| {
                        this.shows_queue ^= true;
                        this.measure_end();
                        cx.notify();
                    })),
                )
            })
            .children(sending);
        end.child(list).into_any_element()
    }

    fn render_queued(&self, index: usize, count: usize, queued: Queued, cx: &Ui) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let is_running = self.model.read(cx).details(&self.thread).is_some_and(|details| details.active_run.is_some());
        let hint = if is_running { "Send into the current turn" } else { "Start a turn with this message" };
        // The shortcut sends the first one.
        let shortcut = (index == 0).then(|| keys::shortcuts("thread.steerQueuedMessage", cx).into_iter().next()).flatten().unwrap_or_default();
        let hint = if shortcut.is_empty() { hint.into() } else { keys::hint(hint, "thread.steerQueuedMessage", cx) };
        let caps = shortcut.into_iter().map(|key| {
            let key = if key == "Enter" { "↵".to_owned() } else { key };
            h_flex().h(px(20.)).min_w(px(20.)).justify_center().px_1().rounded(px(4.)).bg(cx.theme().foreground.opacity(0.07)).child(key)
        });
        let live = self.live.read(cx);
        let edit = live.editing(&self.thread);
        let text = rs3_core::cite::preview(live::queue::words(&queued.text));
        let text = if text.trim().is_empty() { "Attachments".to_owned() } else { text };
        let label = format!("Queued message {} of {count}, not sent", index + 1);
        if let Some(edit) = edit.filter(|edit| *edit.run == *queued.run) {
            return self.render_edited(index, label, text, edit.sent.is_some(), cx).into_any_element();
        }
        let refused = live.edit_refused(&self.thread, cx);
        let is_off = refused.is_some() || edit.is_some_and(|edit| edit.sent.is_some());
        let hinted = if index + 1 == count { keys::hint("Edit in the composer", "thread.editQueuedMessage", cx) } else { "Edit in the composer".into() };
        let why: SharedString = refused.map_or(hinted, Into::into);
        let run = queued.run.clone();
        let edit = pressable(("edit-queued", index), "Edit queued message", cx).flex().flex_none().items_center().justify_center().size(px(24.)).text_color(muted).child(icon("pencil").size(px(14.)));
        let edit = edit.when(is_off, |edit| edit.opacity(0.64)).tooltip(move |window, cx| Tooltip::new(why.clone()).build(window, cx)).on_click(cx.listener(move |_, _, _, cx| if !is_off { cx.emit(Event::EditQueued(run.clone())) }));
        let (now, remove) = (queued.run.clone(), queued.run);
        let buttons = h_flex()
            .gap_0p5()
            .pr_1()
            .child(
                pressable(("send-now", index), "Send now", cx)
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .h(px(24.))
                    .px(px(7.))
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(muted)
                    .child(icon("arrow-up").size(px(14.)))
                    .child("Send now")
                    .child(h_flex().gap_1().children(caps))
                    .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let thread = this.thread.clone();
                        this.live.update(cx, |live, cx| live.send_queued(&thread, &now, cx));
                    })),
            )
            .child(edit)
            .child(icon_button(("remove-queued", index), "x", "Remove from queue", 14., cx).on_click(cx.listener(move |this, _, _, cx| {
                let thread = this.thread.clone();
                this.live.update(cx, |live, cx| live.cancel_queued(&thread, &remove, cx));
            })));
        message(("queued", index), label, text.into(), cx).child(buttons).into_any_element()
    }

    /// The message that is open in the message box.
    fn render_edited(&self, index: usize, label: String, text: String, saves: bool, cx: &Ui) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let line = h_flex().gap_0p5().h(px(24.)).pr_1().text_xs().text_color(colors.foreground);
        let line = if saves {
            line.child(h_flex().px_1().gap_1().text_color(colors.muted_foreground).child(icon("clock-3").size(px(12.))).child("Saving"))
        } else {
            line.child(div().px_1().child("Editing in the composer")).child(
                pressable(("cancel-edit", index), "Cancel editing queued message", cx).flex().items_center().h(px(24.)).px(px(7.)).font_weight(FontWeight::MEDIUM).child("Cancel").on_click(cx.listener(|_, _, _, cx| cx.emit(Event::CancelQueued))),
            )
        };
        bubble(("queued", index), label, text.into(), colors.primary.opacity(0.6), colors.foreground).child(line)
    }

    fn render_sending(&self, index: usize, sending: Sending, cx: &Ui) -> impl IntoElement + use<> {
        let is_uncertain = sending.uncertain.is_some();
        let state = if is_uncertain { "May not have been sent. Checking once connected." } else { "Sending…" };
        let text = if sending.text.is_empty() { sending.files.iter().map(|file| &*file.name).collect::<Vec<_>>().join(", ").into() } else { sending.text.clone() };
        let line = h_flex().gap_1().h(px(24.)).pr_1().text_xs().text_color(cx.theme().muted_foreground).child(icon("clock-3").size(px(12.))).child(state).when(is_uncertain, |line| {
            line.child(icon_button(("take-back", index), "pencil", "Stop waiting and put it back in the composer", 14., cx).on_click(cx.listener(move |this, _, _, cx| {
                let thread = this.thread.clone();
                this.live.update(cx, |live, cx| live.take_back(&thread, &sending, cx));
            })))
        });
        message(("sending", index), state.to_owned(), text, cx).child(line)
    }
}

/// Dashed and unfilled: it is not part of the conversation yet.
fn message(id: impl Into<ElementId>, label: String, text: SharedString, cx: &App) -> Stateful<Div> {
    let muted = cx.theme().muted_foreground;
    bubble(id, label, text, muted.opacity(0.4), muted)
}

fn bubble(id: impl Into<ElementId>, label: String, text: SharedString, border: Hsla, color: Hsla) -> Stateful<Div> {
    let bubble = div().max_w(relative(0.8)).min_w_0().px_3().py_2().rounded(px(16.)).border_1().border_dashed().border_color(border).text_sm().line_height(rems(1.25)).text_color(color).child(text);
    v_flex().id(id).role(Role::ListItem).aria_label(label).w_full().items_end().gap_1().child(bubble)
}
