//! What a thread that moves, or has moved, says above its message box.
use crate::{app::Shell, live::{Live, Notice, Refused}};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, button::{Button, ButtonVariants as _}, h_flex, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::moves::{self, Tone};
use rs3_wire::generated::{OrchestrationV2ThreadHandoff as Handoff, OrchestrationV2ThreadHandoffDeparted as Departed, ThreadHandoffErrorReason as Reason};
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
        Handoff::Departing(going) if may && moves::needs_abandon(&handoff) => buttons.push(give_up(Doubt::Arrival, &going.label, is_busy, cx)),
        Handoff::Departed(gone) => {
            // On its way back, all that is left is to stop waiting for a node that is gone.
            if may && moves::needs_abandon(&handoff) {
                buttons.push(give_up(Doubt::Away, &gone.label, is_busy, cx));
            } else if may && gone.returning != Some(true) {
                let label = gone.label.clone();
                buttons.push(button("take-back", "Take back").on_click(cx.listener(move |this, _, window, cx| this.take_back(label.clone(), window, cx))));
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

const NOT_BACK: &str = "Could not take the thread back";

/// Why going on here could leave two copies of the thread, or lose what happened there.
#[derive(Clone, Copy)]
enum Doubt {
    /// The node never said whether the thread arrived.
    Arrival,
    /// The node no longer has the thread.
    Gone,
    /// The node does not answer.
    Away,
}

fn give_up(doubt: Doubt, label: &str, is_busy: bool, cx: &mut Context<Shell>) -> Button {
    let label = label.to_owned();
    Button::new("give-up").ghost().small().label("Go on from here").disabled(is_busy).on_click(cx.listener(move |this, _, window, cx| this.ask_to_abandon(doubt, label.clone(), window, cx)))
}

/// Opens the thread where it is now, or the page where this app can be connected to that node.
fn open_there(shell: &Shell, gone: &Departed, cx: &mut Context<Shell>) -> Button {
    let there = SharedString::from(format!("{}/{}", gone.environment_id, gone.thread_id));
    let is_known = shell.model.read(cx).knows(&there);
    Button::new("open-there").ghost().small().label(if is_known { "Open" } else { "Connect" }).icon(IconName::ArrowUpRight).on_click(cx.listener(move |this, _, window, cx| this.open_linked(&this.thread.clone(), there.clone(), window, cx)))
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

    fn take_back(&mut self, label: String, window: &mut Window, cx: &mut Context<Self>) {
        let answer = self.live.read(cx).bring_back(&self.thread, false, cx);
        let (live, thread) = (self.live.clone(), self.thread.clone());
        self.moving = Some(cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.moving = None;
                if let Err(refused) = answer {
                    let doubt = match refused.reason {
                        Some(Reason::Unreachable) => Some(Doubt::Away),
                        Some(Reason::NotFound) => Some(Doubt::Gone),
                        _ => None,
                    };
                    match doubt.filter(|_| this.thread == thread) {
                        Some(doubt) => this.ask_to_abandon(doubt, label, window, cx),
                        None => live.update(cx, |live, cx| live.notify(Notice::error(NOT_BACK, refused.text), cx)),
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn ask_to_abandon(&mut self, doubt: Doubt, label: String, window: &mut Window, cx: &mut Context<Self>) {
        let (shell, thread) = (cx.weak_entity(), self.thread.clone());
        let (title, text) = match doubt {
            Doubt::Arrival => (
                format!("Go on here without waiting for {label}?"),
                format!("{label} has not said whether the thread arrived. If it did, the thread goes on there too, and both agents could change the same files."),
            ),
            Doubt::Gone => (format!("The thread is no longer on {label}. Go on from here?"), format!("What happened on {label} since the move is missing here.")),
            Doubt::Away => (
                format!("{label} does not answer. Go on from here?"),
                format!("What happened on {label} since the move is missing here. If {label} comes back, the thread there goes on too, and both agents could change the same files."),
            ),
        };
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (shell, thread) = (shell.clone(), thread.clone());
            dialog.title(title.clone()).description(text.clone()).ok_text("Go on from here").show_cancel(true).on_ok(move |_, window, cx| {
                let _ = shell.update(cx, |shell, cx| {
                    let answer = shell.live.read(cx).bring_back(&thread, true, cx);
                    shell.answer_move(NOT_BACK, answer, window, cx);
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
