//! Asks for the password or code `ssh` wants.
use super::SECOND;
use gpui_kit::{
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::host::ssh::Question;
use std::{cell::Cell, time::Duration};

const LIMIT: Duration = Duration::from_secs(180);

struct Prompt {
    question: Option<Question>,
    text: SharedString,
    target: SharedString,
    is_repeated: bool,
    input: Entity<InputState>,
    left: Duration,
}

impl Prompt {
    fn is_expired(&self) -> bool {
        self.left.is_zero() || self.question.as_ref().is_none_or(|question| question.answer.is_closed())
    }

    fn answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_expired() {
            return;
        }
        if let Some(question) = self.question.take() {
            let _ = question.answer.send(self.input.read(cx).value().to_string());
        }
        window.close_dialog(cx);
    }
}

pub fn ask(question: Question, window: &mut Window, cx: &mut App) {
    let prompt = cx.new(|cx| {
        let input = cx.new(|cx| InputState::new(window, cx).masked(true));
        cx.subscribe_in(&input, window, |this: &mut Prompt, _, event, window, cx| if matches!(event, InputEvent::PressEnter { .. }) {
            this.answer(window, cx);
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SECOND).await;
                let counts = this.update(cx, |this: &mut Prompt, cx| {
                    this.left = this.left.saturating_sub(SECOND);
                    cx.notify();
                    !this.is_expired()
                });
                if !counts.unwrap_or_default() {
                    return;
                }
            }
        })
        .detach();
        let target = question.username.as_ref().map_or(question.destination.clone(), |name| format!("{name}@{}", question.destination));
        Prompt { text: question.prompt.clone().into(), target: target.into(), is_repeated: question.attempt > 1, question: Some(question), input, left: LIMIT }
    });
    let starts = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if starts.replace(false) {
            prompt.read(cx).input.focus_handle(cx).focus(window, cx);
        }
        let closing = prompt.clone();
        // Closing it in any way refuses, because that drops the question.
        dialog.title("SSH verification required").w(px(460.)).on_ok(|_, _, _| false).overlay_closable(false).child(prompt.clone()).on_close(move |_, _, cx| closing.update(cx, |prompt, _| prompt.question = None))
    });
}

impl Render for Prompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (colors, expired) = (cx.theme().colors, self.is_expired());
        let seconds = self.left.as_secs();
        let note = if expired {
            "This SSH verification prompt expired. Try connecting again."
        } else if self.is_repeated {
            "That was not accepted. Try again."
        } else {
            "SSH keys may replace a password, but your server can still require a verification code."
        };
        v_flex()
            .w_full()
            .gap_3()
            .child(div().text_sm().text_color(colors.muted_foreground).child(format!("Enter the password or verification code required by {}. rs3 passes your response to the local SSH process and keeps it in memory to reuse for this host. rs3 does not write it to disk.", self.target)))
            .child(h_flex().justify_between().gap_3().text_sm().child(div().flex_1().min_w_0().font_weight(FontWeight::MEDIUM).child(self.text.clone())).child(div().flex_none().text_xs().text_color(colors.muted_foreground).child(if expired { "Expired".into() } else { format!("{}:{:02}", seconds / 60, seconds % 60) })))
            .child(Input::new(&self.input).aria_label("Password or verification code").disabled(expired))
            .child(div().id("prompt-note").role(if expired || self.is_repeated { Role::Alert } else { Role::Paragraph }).aria_label(note).text_sm().text_color(if expired || self.is_repeated { colors.danger } else { colors.muted_foreground }).child(note))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(Button::new("cancel").outline().label(if expired { "Dismiss" } else { "Cancel" }).on_click(|_, window, cx| window.close_dialog(cx)))
                    .when(!expired, |row| row.child(Button::new("continue").primary().label("Continue").on_click(cx.listener(|this, _, window, cx| this.answer(window, cx))))),
            )
    }
}
