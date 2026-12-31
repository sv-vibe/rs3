//! What a thread that moves, or has moved, says above its message box.
use crate::{app::Shell, live::{Live, Notice, Refused}};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, button::{Button, ButtonVariants as _}, h_flex, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::moves::{self, Tone};
use rs3_wire::generated::{OrchestrationV2ThreadHandoff as Handoff, OrchestrationV2ThreadHandoffDeparted as Departed, OrchestrationV2ThreadHandoffProgress as Progress};
use std::collections::HashSet;

/// Failed moves whose notice was closed here, until the server has cleared them.
#[derive(Default)]
struct Dismissed(HashSet<String>);

impl Global for Dismissed {}

/// Stands where the message box would on a copy that takes no messages.
pub fn closed(live: &Live, thread: &str, cx: &App) -> Option<AnyElement> {
    let reason = SharedString::from(moves::closed(live.handoff(thread).as_ref())?);
    let colors = cx.theme().colors;
    let line = h_flex()
        .id("closed")
        .role(Role::Status)
        .aria_label(reason.clone())
        .w_full()
        .min_h(px(48.))
        .gap_2()
        .px_4()
        .rounded(px(16.))
        .border_1()
        .border_color(colors.border)
        .text_sm()
        .text_color(colors.muted_foreground)
        .child(Icon::new(IconName::Lock).size_4().flex_none())
        .child(div().flex_1().min_w_0().truncate().child(reason));
    Some(line.into_any_element())
}

pub fn notice(shell: &Shell, is_busy: bool, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let live = shell.live.read(cx);
    let handoff = live.handoff(&shell.thread)?;
    if matches!(&handoff, Handoff::Failed(failed) if cx.try_global::<Dismissed>().is_some_and(|told| told.0.contains(&failed.handoff_id))) {
        return None;
    }
    let notice = moves::notice(&handoff)?;
    let may = live.may_operate(&shell.thread);
    let button = |id: &'static str, label: &'static str| Button::new(id).ghost().small().label(label).disabled(is_busy);
    let mut buttons: Vec<Button> = vec![];
    match &handoff {
        Handoff::Pending(_) if may => buttons.push(button("keep-here", "Keep it here").on_click(cx.listener(|this, _, window, cx| {
            let answer = this.live.read(cx).cancel_move(&this.thread, None, None, cx);
            this.answer_move("Could not cancel the move", answer, window, cx);
        }))),
        Handoff::Departed(gone) => {
            let is_away = gone.progress == Some(Progress::Unreachable);
            // On its way back, all that is left is to stop waiting for a node that is gone.
            if may && (is_away || gone.returning != Some(true)) {
                let gone = gone.clone();
                buttons.push(button("take-back", if is_away { "Go on from this copy" } else { "Take back" }).on_click(cx.listener(move |this, _, window, cx| this.take_back(&gone, is_away, window, cx))));
            }
            buttons.push(open_there(shell, gone, cx));
        }
        Handoff::Failed(failed) => {
            if may {
                buttons.push(button("try-again", "Try again").on_click(cx.listener(|this, _, window, cx| super::open(&this.live, &this.model, this.thread.clone(), window, cx))));
            }
            let id = failed.handoff_id.clone();
            buttons.push(Button::new("dismiss").ghost().small().icon(IconName::X).accessibility_label("Dismiss").tooltip("Dismiss").on_click(cx.listener(move |this, _, _, cx| {
                // Hidden here at once; clearing it on the server closes it on every client.
                cx.default_global::<Dismissed>().0.insert(id.clone());
                this.live.read(cx).cancel_move(&this.thread, None, Some(&id), cx).detach();
                cx.notify();
            })));
        }
        _ => {}
    }
    let colors = cx.theme().colors;
    let (icon, color) = match notice.tone {
        Tone::Info => (IconName::MonitorUp, colors.muted_foreground),
        Tone::Warning => (IconName::TriangleAlert, crate::theme::warning(cx)),
        Tone::Error => (IconName::TriangleAlert, colors.danger),
    };
    let spoken = [Some(notice.title.clone()), notice.text.clone()].into_iter().flatten().collect::<Vec<_>>().join(". ");
    let strip = h_flex()
        .id("move-notice")
        .role(Role::Status)
        .aria_label(spoken)
        .w_full()
        .gap_3()
        .px_3()
        .py_2()
        .rounded(px(12.))
        .border_1()
        .border_color(colors.border)
        .bg(colors.popover)
        .text_sm()
        .child(Icon::new(icon).size_4().flex_none().text_color(color))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().font_weight(FontWeight::MEDIUM).child(notice.title))
                .children(notice.text.map(|text| div().text_xs().text_color(colors.muted_foreground).child(text))),
        )
        .when(!buttons.is_empty(), |strip| strip.child(h_flex().flex_none().gap_1().children(buttons)));
    Some(strip.into_any_element())
}

/// Opens the thread where it is now, or the page where this app can be connected to that node.
fn open_there(shell: &Shell, gone: &Departed, cx: &mut Context<Shell>) -> Button {
    let there = SharedString::from(format!("{}/{}", gone.environment_id, gone.thread_id));
    let is_known = shell.model.read(cx).knows(&there);
    Button::new("open-there").ghost().small().label(if is_known { "Open it there" } else { "Connect to open it" }).icon(IconName::ArrowUpRight).on_click(cx.listener(move |this, _, window, cx| this.open_linked(&this.thread.clone(), there.clone(), window, cx)))
}

impl Shell {
    /// Waits for the server's answer and says what went wrong.
    fn answer_move(&mut self, failure: &'static str, answer: Task<Result<(), Refused>>, window: &mut Window, cx: &mut Context<Self>) {
        let live = self.live.clone();
        self.moving = Some(cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.moving = None;
                if let Err(refused) = answer {
                    live.update(cx, |live, cx| live.notify(Notice::error(failure, refused.text), cx));
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn take_back(&mut self, gone: &Departed, is_away: bool, window: &mut Window, cx: &mut Context<Self>) {
        const FAILURE: &str = "Could not take the thread back";
        if is_away {
            return self.ask_to_abandon(gone.label.clone(), window, cx);
        }
        let answer = self.live.read(cx).bring_back(&self.thread, false, cx);
        let (live, label, thread) = (self.live.clone(), gone.label.clone(), self.thread.clone());
        self.moving = Some(cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.moving = None;
                match answer {
                    Err(refused) if refused.is_away && this.thread == thread => this.ask_to_abandon(label, window, cx),
                    Err(refused) => live.update(cx, |live, cx| live.notify(Notice::error(FAILURE, refused.text), cx)),
                    Ok(()) => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn ask_to_abandon(&mut self, label: String, window: &mut Window, cx: &mut Context<Self>) {
        let (shell, thread) = (cx.weak_entity(), self.thread.clone());
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (shell, thread) = (shell.clone(), thread.clone());
            let text = format!("What happened on {label} since the move is missing here. If {label} comes back, the thread there goes on too, and both agents could change the same files.");
            dialog.title(format!("{label} does not answer. Go on from this copy?")).description(text).ok_text("Go on from this copy").show_cancel(true).on_ok(move |_, window, cx| {
                let _ = shell.update(cx, |shell, cx| {
                    let answer = shell.live.read(cx).bring_back(&thread, true, cx);
                    shell.answer_move("Could not take the thread back", answer, window, cx);
                });
                true
            })
        });
    }

    /// Goes on to where a moved thread continues, so the conversation reads as one thread.
    pub fn follow_move(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_popped {
            return;
        }
        self.composer.update(cx, |composer, cx| composer.carry_moved(cx));
        if let Some(there) = self.live.read(cx).leads_to(&self.thread, cx).filter(|_| self.forge.is_none()) {
            self.open(there, window, cx);
        }
    }
}
