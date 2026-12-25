//! Quotes from responses in the message box, and the comment each may carry.
use super::*;
use gpui_kit::component::{Sizable as _, input::{InputEvent, Textarea, TextareaState}};
use rs3_core::cite::{self, Citation, MAX_COMMENT};

/// The comment being written on a quote.
pub(super) struct Comment {
    quote: Citation,
    input: Entity<TextareaState>,
    /// Cancelling takes the quote out again.
    is_new: bool,
    /// Asks whether to throw the changed words away.
    asks: bool,
    _heard: Subscription,
}

impl Composer {
    /// Puts a quote at the caret and offers to comment on it.
    pub fn cite(&mut self, quote: Citation, window: &mut Window, cx: &mut Context<Self>) {
        self.insert(&quote.markdown(), window, cx);
        self.comment_on(quote, true, window, cx);
    }

    pub(super) fn press_quote(&mut self, source: &str, edits: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, quote)) = cite::quotes(source).into_iter().next() else { return };
        if edits { self.comment_on(quote, false, window, cx) } else { cx.emit(Request::Show(quote)) }
    }

    fn comment_on(&mut self, quote: Citation, is_new: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_comment(cx);
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 6).submit_on_enter(true).placeholder("Add an optional comment...").default_value(quote.comment.clone().unwrap_or_default()));
        let heard = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { secondary, shift: false } => this.save_comment(*secondary, window, cx),
            InputEvent::Change => {
                if let Some(comment) = &mut this.comment { comment.asks = false }
                cx.notify();
            }
            _ => {}
        });
        input.update(cx, |input, cx| {
            let end = input.value().len();
            input.set_selected_range(end..end, cx);
            input.focus(window, cx);
        });
        self.comment = Some(Comment { quote, input, is_new, asks: false, _heard: heard });
        cx.notify();
    }

    /// Writes an open comment into its quote, as leaving it any other way than by cancelling does.
    pub(super) fn keep_comment(&mut self, cx: &mut Context<Self>) {
        let Some(comment) = self.comment.take() else { return };
        let words = comment.input.read(cx).value().to_string();
        let new = comment.quote.clone().with_comment(&words);
        if new != comment.quote {
            self.swap_quote(&comment.quote, &new.markdown(), cx);
        }
        cx.notify();
    }

    /// The words in the message box, with the comment that is being written.
    pub(super) fn written(&self, cx: &App) -> String {
        let value = self.input.read(cx).draft.value().to_string();
        let Some(comment) = &self.comment else { return value };
        value.replacen(&comment.quote.markdown(), &comment.quote.clone().with_comment(&comment.input.read(cx).value()).markdown(), 1)
    }

    fn swap_quote(&mut self, old: &Citation, new: &str, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.act(cx, |draft| {
            draft.finish_composing();
            let value = write(&draft.blocks).value;
            let source = old.markdown();
            if let Some(at) = value.find(&source) {
                let space = usize::from(value[at + source.len()..].starts_with(' '));
                draft.replace_markdown(at..at + source.len(), new, at + new.len() + space);
            }
        }));
    }

    fn is_too_long(&self, cx: &App) -> bool {
        self.comment.as_ref().is_some_and(|comment| cite::units(&comment.input.read(cx).value()) > MAX_COMMENT)
    }

    fn save_comment(&mut self, sends: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_too_long(cx) || self.comment.as_ref().is_some_and(|comment| comment.asks) {
            return;
        }
        self.keep_comment(cx);
        self.input.update(cx, |input, cx| input.focus(window, cx));
        if sends {
            self.send(false, window, cx);
        }
    }

    fn cancel_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(comment) = &mut self.comment else { return };
        let words = comment.input.read(cx).value();
        if !comment.asks && words.trim() != comment.quote.comment.as_deref().unwrap_or_default().trim() {
            comment.asks = true;
            return cx.notify();
        }
        let Some(comment) = self.comment.take() else { return };
        if comment.is_new {
            self.remove(&comment.quote.markdown(), cx);
        }
        self.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn keep_writing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(comment) = &mut self.comment {
            comment.asks = false;
            comment.input.update(cx, |input, cx| input.focus(window, cx));
            cx.notify();
        }
    }

    pub(super) fn render_comment(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let comment = self.comment.as_ref()?;
        let colors = cx.theme().colors;
        let too_long = self.is_too_long(cx);
        let note = match () {
            _ if comment.asks => Some(("Discard your comment?".to_owned(), colors.muted_foreground)),
            _ if too_long => Some((format!("Comments can contain up to {},000 characters.", MAX_COMMENT / 1000), colors.danger)),
            _ => None,
        };
        let buttons = h_flex().flex_none().gap_1p5();
        let buttons = if comment.asks {
            buttons
                .child(Button::new("discard-comment").outline().danger().xsmall().label("Discard").on_click(cx.listener(|this, _, window, cx| this.cancel_comment(window, cx))))
                .child(Button::new("keep-comment").primary().xsmall().label("Keep editing").on_click(cx.listener(|this, _, window, cx| this.keep_writing(window, cx))))
        } else {
            buttons
                .child(Button::new("cancel-comment").ghost().xsmall().label("Cancel").on_click(cx.listener(|this, _, window, cx| this.cancel_comment(window, cx))))
                .child(Button::new("save-comment").primary().xsmall().label(if too_long { "Shorten comment" } else { "Save" }).tooltip("Save to composer (↵)").disabled(too_long).on_click(cx.listener(|this, _, window, cx| this.save_comment(false, window, cx))))
                .child(Button::new("send-comment").outline().xsmall().label("Send").tooltip("Save and send (Ctrl+↵)").disabled(too_long).on_click(cx.listener(|this, _, window, cx| this.save_comment(true, window, cx))))
        };
        Some(
            v_flex()
                .id("comment")
                .role(Role::Dialog)
                .aria_label("Edit citation comment")
                .occlude()
                .absolute()
                .bottom_full()
                .left_0()
                .mb_1()
                .w(px(384.))
                .max_w_full()
                .p_2()
                .gap_2()
                .rounded(px(12.))
                .border_1()
                .border_color(colors.border)
                .bg(colors.popover)
                .text_color(colors.popover_foreground)
                .shadow_md()
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    if this.comment.as_ref().is_some_and(|comment| comment.asks) { this.keep_writing(window, cx) } else { this.cancel_comment(window, cx) }
                }))
                .child(div().px_1().truncate().text_xs().text_color(colors.muted_foreground).child(cite::fold(&comment.quote.text)))
                .child(Textarea::new(&comment.input).appearance(false).aria_label("Comment on selected text"))
                .child(h_flex().gap_2().justify_end().children(note.map(|(note, color)| div().id("comment-note").role(Role::Status).aria_label(note.clone()).mr_auto().px_1().text_xs().text_color(color).child(note))).child(buttons)),
        )
    }
}
