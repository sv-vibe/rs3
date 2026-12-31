//! The message box: a field that formats Markdown as it is typed, file mentions, and a draft for each thread.
mod bar;
mod doc;
mod draft;
mod editor;
mod element;
mod inline;
mod layout;
mod lists;
mod menu;
pub(crate) use menu::sent_skills;
use menu::{Menu, Suggestions};
mod quote;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod web;

use crate::{
    attachments::{self, Attachments, attach_button},
    model::{Attachment, Change, Model, split},
    requests::{Pickers, model_label},
    theme::{self, look},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon,
        button::{Button, ButtonCustomVariant, ButtonVariants as _},
        h_flex,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use doc::{Pos, trimmed, write};
pub(crate) use draft::Draft;
use draft::Selection;
use editor::{Editor, Event, Key, Motion, Press};
use inline::{CHIP, file_link, is_space};
use rs3_core::store::FollowUp;
use std::collections::{HashMap, HashSet};

const MENU_ROWS: usize = 8;

pub use editor::init;
pub(crate) use inline::spoken;

/// How a message meets a turn that is already running.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// None runs, as far as known here: the server decides.
    Auto,
    Fresh,
    Steer,
    Queue,
}

/// How a message names a file.
pub fn mention(path: &str) -> String {
    file_link(path)
}

pub enum Request {
    Prepare(SharedString),
    Send { thread: SharedString, text: SharedString, files: Vec<Attachment>, mode: Mode },
    /// Attachments stand in the way of sending.
    Refused(SharedString),
    Stop(SharedString),
    /// Go to what a reply or a quote is about.
    Show(rs3_core::cite::Citation),
}

/// Whether a message waits for a running turn unless asked otherwise.
fn queues(cx: &App) -> bool {
    crate::preferences::get(cx).follow_up_behavior == FollowUp::Queue
}

pub struct Composer {
    model: Entity<Model>,
    pub input: Entity<Editor>,
    pickers: Entity<Pickers>,
    thread: SharedString,
    /// The draft in the message box: the thread's own, or that of the queued message it edits.
    slot: SharedString,
    pub(crate) replies: HashMap<SharedString, serde_json::Value>,
    /// Of the threads that are not open, by the id each was opened with.
    pub(crate) drafts: HashMap<SharedString, Draft>,
    pub attachments: Entity<Attachments>,
    menu: Option<Menu>,
    suggestions: Suggestions,
    /// It stands in a narrow column, whatever the window's width.
    pub is_narrow: bool,
    comment: Option<quote::Comment>,
}

impl EventEmitter<Request> for Composer {}

impl Composer {
    pub fn new(model: Entity<Model>, pickers: Entity<Pickers>, attachments: Entity<Attachments>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| Editor::new(window, cx));
        cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            Event::Changed => this.update_menu(cx),
            Event::Send => this.send(false, window, cx),
            Event::Quote(source, edits) => this.press_quote(source, *edits, window, cx),
            Event::Blur => {
                this.menu = None;
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&model, |_, _, change, cx| {
            if matches!(change, Change::Threads) {
                cx.notify();
            }
        })
        .detach();
        let focus = input.focus_handle(cx);
        cx.on_focus_in(&focus, window, |this, _, cx| this.keep_comment(cx)).detach();
        cx.observe(&model, |this, _, cx| {
            if this.menu.as_ref().is_some_and(|menu| menu.waiting_for_files) { this.update_menu(cx); }
        }).detach();
        cx.observe(&pickers, |this, _, cx| this.provider_changed(cx)).detach();
        cx.observe(&attachments, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&attachments, window, |this, _, event, window, cx| {
            let (thread, text) = match event {
                attachments::Event::Insert(thread, text) => (thread, text.clone()),
                attachments::Event::Focus => return this.input.update(cx, |input, cx| input.focus(window, cx)),
                attachments::Event::Folder(thread, path) => (thread, format!("{} ", file_link(path))),
            };
            if *thread != this.slot {
                this.drafts.entry(thread.clone()).or_insert_with(|| Draft::new("")).paste(&text);
                cx.notify();
                return;
            }
            this.input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.act(cx, |draft| draft.paste(&text));
            });
        })
        .detach();
        Composer { suggestions: Suggestions::new(attachments.read(cx).live.clone()), model, input, pickers, attachments, thread: "".into(), slot: "".into(), replies: HashMap::new(), comment: None, drafts: HashMap::new(), menu: None, is_narrow: false }
    }

    /// Shows the first thread and leaves the keyboard where it is.
    pub fn begin(&mut self, thread: SharedString, cx: &mut Context<Self>) {
        self.thread = thread;
        self.reslot(cx);
    }

    pub fn open(&mut self, thread: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.thread = thread;
        self.suggestions.reset();
        self.menu = None;
        self.reslot(cx);
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Moves a thread's draft to the composer of another window.
    pub fn hand_over(&mut self, thread: &SharedString, to: &Entity<Self>, cx: &mut Context<Self>) {
        let own = self.attachments.read(cx).live.read(cx).slot(thread);
        for key in if own == *thread { vec![own] } else { vec![own, thread.clone()] } {
            self.hand_over_draft(&key, to, cx);
        }
    }

    /// Takes what is unsent along to where its thread went on. The old copy leads there, so nobody
    /// would find it again.
    pub fn carry_moved(&mut self, cx: &mut Context<Self>) {
        let files = self.attachments.read(cx);
        let threads: HashSet<&SharedString> = self.drafts.keys().chain(files.threads()).chain([&self.slot]).collect();
        let live = files.live.read(cx);
        let moves: Vec<_> = threads.into_iter().filter_map(|thread| Some((live.continues_at(thread, cx)?, thread.clone()))).collect();
        for (to, from) in moves {
            self.carry(&from, &to, cx);
        }
    }

    /// Does nothing if something is written in `to` already.
    fn carry(&mut self, from: &SharedString, to: &SharedString, cx: &mut Context<Self>) {
        if !self.is_blank(to, cx) || !self.attachments.read(cx).is_blank(to) {
            return;
        }
        let draft = if *from == self.slot { Some(self.input.update(cx, |input, cx| input.swap(Draft::new(""), cx))) } else { self.drafts.remove(from) };
        if let Some(draft) = draft.filter(|draft| !draft.is_blank()) {
            if *to == self.slot { self.input.update(cx, |input, cx| drop(input.swap(draft, cx))) } else { drop(self.drafts.insert(to.clone(), draft)) }
        }
        self.replies.remove(from);
        self.attachments.update(cx, |attachments, _| attachments.carry(from, to));
    }

    fn hand_over_draft(&mut self, slot: &SharedString, to: &Entity<Self>, cx: &mut Context<Self>) {
        let files = to.read(cx).attachments.clone();
        self.attachments.update(cx, |attachments, cx| attachments.hand_over(slot, &files, cx));
        let reply = self.replies.remove(slot);
        let draft = if *slot == self.slot { Some(self.input.update(cx, |input, cx| input.swap(Draft::new(""), cx))) } else { self.drafts.remove(slot) };
        to.update(cx, |to, cx| {
            to.reslot(cx);
            to.replies.extend(reply.map(|reply| (slot.clone(), reply)));
            let Some(draft) = draft.filter(|draft| !draft.is_empty()) else { return };
            if *slot == to.slot { to.input.update(cx, |input, cx| drop(input.swap(draft, cx))) } else { drop(to.drafts.insert(slot.clone(), draft)) }
        });
    }

    /// Every message not sent yet, by thread.
    pub fn unsent(&self, cx: &App) -> Vec<(SharedString, String)> {
        let here = (!self.input.read(cx).draft.is_blank()).then(|| (self.slot.clone(), self.written(cx)));
        let drafts = self.drafts.iter().filter(|(thread, draft)| **thread != self.slot && !draft.is_blank()).map(|(thread, draft)| (thread.clone(), draft.value().to_string()));
        drafts.chain(here).filter(|(thread, _)| !thread.is_empty()).collect()
    }

    /// Adds text typed elsewhere in the window.
    pub fn typed(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.act(cx, |draft| {
                for c in text.chars() {
                    if c == '\n' { drop(draft.enter(true)) } else { draft.type_text(c.encode_utf8(&mut [0; 4])) }
                }
            });
        });
    }

    /// Puts Markdown at the end of the draft.
    pub fn add(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.act(cx, |draft| {
                draft.select(Selection::caret(draft.end()));
                draft.paste(text);
            });
        });
    }

    /// Puts Markdown at the caret, with space around it, and leaves the keyboard where it is.
    pub fn insert(&mut self, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.act(cx, |draft| {
                draft.finish_composing();
                let written = write(&draft.blocks);
                let at = written.offset(draft.selection.head);
                let before = if written.value[..at].chars().next_back().is_none_or(is_space) { "" } else { " " };
                let after = if written.value[at..].starts_with(' ') { "" } else { " " };
                let text = format!("{before}{text}{after}");
                draft.replace_markdown(at..at, &text, at + text.len());
            });
        });
    }

    pub fn remove(&mut self, text: &str, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.act(cx, |draft| {
                draft.finish_composing();
                let value = write(&draft.blocks).value;
                if let Some(at) = value.find(text) {
                    let end = at + text.len();
                    draft.replace_markdown(at..end + value[end..].starts_with(' ') as usize, "", at);
                }
            });
        });
    }

    /// Adds a message that was taken back below what is written already.
    pub fn give_back(&mut self, thread: &SharedString, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let peeled = self.take_reply(thread, text, cx);
        let text = peeled.as_deref().unwrap_or(text);
        let join = |draft: &Draft| if draft.is_blank() { text.to_owned() } else { format!("{}\n\n{text}", trimmed(&draft.value())) };
        if *thread != self.slot {
            let whole = self.drafts.get(thread).map_or(text.to_owned(), join);
            self.drafts.insert(thread.clone(), Draft::new(&whole));
            return;
        }
        self.input.update(cx, |input, cx| {
            let mut draft = Draft::new(&join(&input.draft));
            let end = draft.end();
            draft.select(Selection::caret(end));
            input.swap(draft, cx);
            input.focus(window, cx);
        });
        self.menu = None;
        cx.notify();
    }

    /// Takes the unsent message out, to go on with it elsewhere.
    pub fn take(&mut self, cx: &mut Context<Self>) -> String {
        self.input.update(cx, |input, cx| input.swap(Draft::new(""), cx)).value()
    }

    fn running(&self, cx: &App) -> bool {
        self.model.read(cx).thread(&self.thread).is_some_and(|thread| thread.running)
    }

    /// Whether there is nothing to send.
    pub fn is_empty(&self, cx: &App) -> bool {
        self.input.read(cx).draft.is_blank() && self.attachments.read(cx).is_empty()
    }

    /// Drops what is written for the threads of an environment that was removed.
    pub fn forget(&mut self, environment: &str, cx: &mut Context<Self>) {
        self.drafts.retain(|thread, _| split(thread).0 != environment);
        self.replies.retain(|thread, _| split(thread).0 != environment);
        if split(&self.thread).0 == environment {
            self.input.update(cx, |input, cx| input.swap(Draft::new(""), cx));
        }
    }

    /// The same for one thread, with its files.
    pub fn forget_thread(&mut self, thread: &SharedString, cx: &mut Context<Self>) {
        self.drafts.remove(thread);
        self.replies.remove(thread);
        self.attachments.update(cx, |attachments, cx| attachments.drop_draft(thread, cx));
        if self.slot == *thread {
            self.input.update(cx, |input, cx| input.swap(Draft::new(""), cx));
        }
    }

    /// Whether no text is written for a thread.
    pub fn is_blank(&self, thread: &str, cx: &App) -> bool {
        if *thread == *self.slot { self.input.read(cx).draft.is_blank() } else { self.drafts.get(thread).is_none_or(Draft::is_blank) }
    }

    /// Adds Markdown to the end of a thread's draft, open or not: words that were not sent.
    pub fn restore(&mut self, thread: &str, text: &str, cx: &mut Context<Self>) {
        if self.suggestions.fresh_sent.get(thread).is_some_and(|sent| sent == text) {
            self.suggestions.fresh_sent.remove(thread);
            self.suggestions.fresh.insert(thread.to_owned().into());
        }
        let peeled = self.take_reply(thread, text, cx);
        let text = peeled.as_deref().unwrap_or(text);
        let add = |draft: &mut Draft| {
            let old = if draft.is_blank() { String::new() } else { trimmed(&draft.value()).to_owned() };
            let new = if old.is_empty() { text.to_owned() } else { format!("{old}\n\n{text}") };
            draft.finish_composing();
            draft.replace_markdown(0..draft.value().len(), &new, new.len());
        };
        if *thread == *self.slot {
            self.input.update(cx, |input, cx| input.act(cx, add));
        } else {
            add(self.drafts.entry(thread.to_owned().into()).or_insert_with(|| Draft::new("")));
        }
        cx.notify();
    }

    /// Sends by the follow-up setting, or the `opposite` way.
    pub fn send(&mut self, opposite: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_empty(cx) {
            return;
        }
        self.keep_comment(cx);
        if self.is_editing() {
            return self.save_edit(opposite, cx);
        }
        if self.local_command(window, cx) {
            return;
        }
        if split(&self.thread).1.starts_with("new:") && self.attachments.read(cx).is_empty()
            && crate::preferences::get(cx).client.get("loadBalancingEnabled").is_some_and(|v| v == true)
        {
            return cx.emit(Request::Prepare(self.thread.clone()));
        }
        self.send_ready(opposite, cx);
    }

    pub fn send_ready(&mut self, opposite: bool, cx: &mut Context<Self>) {
        let files = match self.attachments.update(cx, |attachments, cx| attachments.take(cx)) {
            Ok(files) => files,
            Err(reason) => return cx.emit(Request::Refused(reason)),
        };
        let is_fresh = self.suggestions.fresh.remove(&self.thread);
        let mode = if is_fresh { Mode::Fresh } else if !self.running(cx) { Mode::Auto } else if queues(cx) != opposite { Mode::Queue } else { Mode::Steer };
        let draft = self.input.update(cx, |input, cx| input.swap(Draft::new(""), cx));
        self.menu = None;
        let text = SharedString::from(self.with_reply(&self.slot, trimmed(&draft.value())));
        self.replies.remove(&self.slot);
        if is_fresh { self.suggestions.fresh_sent.insert(self.thread.clone(), text.clone()); }
        cx.emit(Request::Send { thread: self.thread.clone(), text, files, mode });
        cx.notify();
    }

    /// The menu's keys, before the field gets them.
    fn press(&mut self, Press(key): &Press, window: &mut Window, cx: &mut Context<Self>) {
        if let Key::Paste | Key::PasteAsText = key {
            let draft = &self.input.read(cx).draft;
            let stays = draft.value().encode_utf16().count().saturating_sub(draft.copied().encode_utf16().count());
            if self.attachments.update(cx, |attachments, cx| attachments.paste(*key == Key::PasteAsText, stays, cx)) {
                cx.stop_propagation();
            }
            return;
        }
        if self.menu.as_ref().is_none_or(|menu| menu.rows.is_empty() && *key != Key::Escape) {
            return;
        }
        match key {
            Key::Move(Motion::Up, false) => self.step(-1, cx),
            Key::Move(Motion::Home, false) => self.step(isize::MIN, cx),
            Key::Move(Motion::End, false) => self.step(isize::MAX, cx),
            Key::Move(Motion::Down, false) => self.step(1, cx),
            Key::Enter | Key::Tab => self.choose(window, cx),
            Key::Escape => {
                self.suggestions.lookup = None;
                self.menu = None;
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (look, colors, dark) = (look(cx), cx.theme().colors, cx.theme().is_dark());
        let running = self.running(cx);
        let block = self.attachments.read(cx).block(cx);
        let empty = self.is_empty(cx);
        // Without a list to pick from, such as offline, only the model's name is known.
        let picks = (!self.pickers.read(cx).is_empty()).then(|| self.pickers.clone());
        let model = picks.is_none().then(|| self.model.read(cx).thread(&self.thread).map(|thread| thread.model.clone())).flatten();
        let gutter = if self.is_narrow || crate::titlebar::room(window).width < px(640.) { 12. } else { 48. };
        let menu = self.render_menu(window, cx);
        let fresh = self.fresh_banner(cx);
        let queues = queues(cx) != window.modifiers().control;
        let round = |button: Button| button.rounded(px(99.)).size(px(32.)).p_0();
        let (edits, saves) = (self.is_editing(), self.is_saving(cx));
        let action = if running && empty && !edits {
            let danger = Hsla::from(colors.danger);
            round(Button::new("stop"))
                .custom(ButtonCustomVariant::new(cx).color(danger.opacity(0.9)).hover(danger).active(danger).foreground(white()).hover_foreground(white()))
                .bg(danger.opacity(0.9))
                .child(div().size(px(8.)).rounded(px(1.5)).bg(white()))
                .accessibility_label("Stop generation")
                .tooltip(crate::keys::hint("Interrupt", "thread.stop", cx))
                .on_click(cx.listener(|this, _, _, cx| cx.emit(Request::Stop(this.thread.clone()))))
        } else {
            let (icon, label) = match (running, queues) {
                _ if edits => (IconName::Check, if saves { "Updating queued message" } else { "Update queued message" }),
                (false, _) => (IconName::ArrowUp, "Submit message"),
                (true, true) => (IconName::ListPlus, "Queue message"),
                (true, false) => (IconName::CornerUpRight, "Steer message"),
            };
            let other = crate::keys::label("composer.sendAlternate", cx).map_or(String::new(), |keys| format!(" or {keys}"));
            let tooltip = match &block {
                Some(reason) => reason.clone(),
                None if !running || edits => label.into(),
                None if self::queues(cx) => format!("Click to queue, Ctrl-click{other} to steer").into(),
                None => format!("Click to steer, Ctrl-click{other} to queue").into(),
            };
            let is_off = empty || block.is_some() || saves;
            round(Button::new("send"))
                .primary()
                .when(is_off, |send| send.bg(colors.foreground.opacity(0.12)))
                .child(Icon::new(icon).size_4().text_color(if is_off { colors.muted_foreground } else { colors.primary_foreground }))
                .accessibility_label(label)
                .tooltip(tooltip)
                .disabled(is_off)
                .on_click(cx.listener(|this, event: &ClickEvent, window, cx| this.send(event.modifiers().control, window, cx)))
        };
        div().w_full().flex().justify_center().px(px(gutter)).pb(px(20.)).child(
            v_flex()
                .key_context("Composer")
                .id("composer")
                .on_drop(cx.listener(|this, drag: &crate::sidebar::Dragged, window, cx| drag.insert_into(this, window, cx)))
                .on_drop(cx.listener(|this, file: &crate::files::DragFile, window, cx| this.add(&format!("{} ", mention(&file.0)), window, cx)))
                .test_support()
                .role(Role::Form)
                .aria_label("New message")
                .relative()
                .w_full()
                .max_w(px(theme::CONTENT_WIDTH))
                .rounded(px(16.))
                .border_1()
                .border_color(look.composer_border)
                .bg(look.composer)
                .when(!dark, |card| card.shadow(vec![BoxShadow { color: hsla(0., 0., 0., 0.05), offset: point(px(0.), px(1.)), blur_radius: px(2.), spread_radius: px(0.), inset: false }]))
                .capture_action(cx.listener(Self::press))
                // Ctrl turns what the button does about.
                .when(running && !empty, |card| card.on_modifiers_changed(cx.listener(|_, _, _, cx| cx.notify())))
                .children(menu)
                .children(fresh)
                .children(self.render_comment(cx))
                .children(self.render_reply(cx))
                .child(self.attachments.clone())
                .child(
                    div().px(px(12.)).pt(px(12.)).pb(px(4.)).child(self.input.clone()),
                )
                .child(
                    h_flex()
                        .px_2()
                        .pb_2()
                        .gap_2()
                        .child(attach_button(&self.attachments, cx))
                        .child(h_flex().flex_1().min_w_0().justify_end().children(picks).children(model.map(|model| div().px_2().child(model_label(model, vec![], false, cx)))))
                        .child(action),
                ),
        )
    }
}
