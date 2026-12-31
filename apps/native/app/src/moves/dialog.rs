//! "Continue on another node", which the thread's menu and the command palette open.
use super::nodes::Nodes;
use crate::{live::{Live, Notice}, model::Model};
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::{DialogClose, DialogFooter},
        h_flex,
        spinner::Spinner,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::moves;
use rs3_wire::generated::{OrchestrationV2ThreadHandoff as Handoff, ThreadHandoffOption as Choice};

const TEXT: &str = "The whole conversation moves, and this copy closes. You can take the thread back later.";
const TEXT_WORKTREE: &str = "The whole conversation moves, and this copy closes. You can take the thread back later. If the node does not see this worktree, it makes its own with your commits and uncommitted changes. Files that Git ignores stay here.";

struct Picker {
    live: Entity<Live>,
    thread: SharedString,
    nodes: Entity<Nodes>,
    picked: Option<String>,
}

pub fn open(live: &Entity<Live>, model: &Entity<Model>, thread: SharedString, window: &mut Window, cx: &mut App) {
    let text = if live.read(cx).has_worktree(&thread) { TEXT_WORKTREE } else { TEXT };
    // A failed move starts over on the node it was going to.
    let picked = live.read(cx).handoff(&thread).and_then(|handoff| if let Handoff::Failed(failed) = handoff { Some(failed.environment_id) } else { None });
    let picker = cx.new(|cx| {
        let nodes = cx.new(|cx| Nodes::new(live, model, thread.clone(), window, cx));
        cx.observe(&nodes, |_, _, cx| cx.notify()).detach();
        Picker { live: live.clone(), thread, nodes, picked }
    });
    window.open_dialog(cx, move |dialog, _, cx| {
        let chosen = picker.read(cx).chosen(cx);
        let label: SharedString = chosen.as_ref().map_or("Move thread".into(), |chosen| format!("Move to {}", chosen.label).into());
        let mover = picker.clone();
        let button = Button::new("move").primary().label(label).disabled(chosen.is_none()).on_click(move |_, window, cx| {
            if mover.update(cx, |picker, cx| picker.send(cx)) {
                window.close_dialog(cx);
            }
        });
        let footer = DialogFooter::new().child(DialogClose::new().child(Button::new("cancel").outline().label("Cancel"))).child(div().flex_1().child(button.w_full()));
        let about = div().text_sm().text_color(cx.theme().muted_foreground).child(text);
        dialog.title("Continue on another node").w(px(520.)).child(v_flex().gap_4().child(about).child(picker.clone())).footer(footer)
    });
}

impl Picker {
    /// The node a move would go to now.
    fn chosen(&self, cx: &App) -> Option<Choice> {
        let options = self.nodes.read(cx).options.as_ref().filter(|options| options.blocked.is_none())?;
        moves::target(&options.options, self.picked.as_deref()).filter(|target| target.reason.is_none()).cloned()
    }

    /// The move outlasts the dialog: the thread's own notice shows how it goes.
    fn send(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(chosen) = self.chosen(cx) else { return false };
        let answer = self.live.read(cx).start_move(&self.thread, &chosen.environment_id, None, cx);
        self.live.update(cx, |_, cx| {
            cx.spawn(async move |live, cx| {
                if let Err(refused) = answer.await {
                    let _ = live.update(cx, |live, cx| live.notify(Notice::error(format!("Could not move the thread to {}", chosen.label), refused.text), cx));
                }
            })
            .detach();
        });
        true
    }
}

fn mark(is_chosen: bool, cx: &App) -> Div {
    let colors = cx.theme().colors;
    let mark = div().size_4().flex_none().mt(px(2.)).flex().items_center().justify_center().rounded_full().border_1();
    if !is_chosen {
        return mark.border_color(colors.foreground.opacity(0.55));
    }
    mark.border_color(colors.primary).bg(colors.primary).child(div().size(px(6.)).rounded_full().bg(colors.primary_foreground))
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let nodes = self.nodes.read(cx);
        let blocked = nodes.options.as_ref().and_then(|options| options.blocked.clone());
        let chosen = self.chosen(cx).map(|chosen| chosen.environment_id);
        let words = |text: &'static str| div().text_sm().text_color(colors.muted_foreground).child(text);
        let body = match (&nodes.options, &nodes.failure) {
            (None, None) => h_flex().gap_2().child(Spinner::new()).child(words("Asking the nodes…")).into_any_element(),
            (None, Some(why)) => div().id("error").role(Role::Alert).aria_label(why.clone()).text_sm().text_color(colors.danger).child(why.clone()).into_any_element(),
            (Some(options), _) if options.options.is_empty() && blocked.is_some() => Empty.into_any_element(),
            (Some(options), _) if options.options.is_empty() => words("There is no other node to go to.").into_any_element(),
            (Some(options), _) => {
                let count = options.options.len();
                let rows = options.options.iter().enumerate().map(|(index, choice)| {
                    let is_chosen = chosen.as_ref() == Some(&choice.environment_id);
                    let is_off = blocked.is_some() || choice.reason.is_some();
                    let node = choice.environment_id.clone();
                    let pick = cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                        this.picked = Some(node.clone());
                        cx.notify();
                    });
                    let about = if is_chosen { v_flex().gap_1().child(div().truncate().child(choice.label.clone())).child(nodes.load(&choice.environment_id, cx)) } else { nodes.line(choice, cx) };
                    h_flex()
                        .id(("node", index))
                        .role(Role::RadioButton)
                        .aria_label(nodes.spoken(choice))
                        .aria_toggled(if is_chosen { accesskit::Toggled::True } else { accesskit::Toggled::False })
                        .aria_position_in_set(index + 1)
                        .aria_size_of_set(count)
                        .w_full()
                        .items_start()
                        .gap(px(10.))
                        .p_3()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(if is_chosen { colors.ring } else { colors.border })
                        .text_sm()
                        .child(mark(is_chosen, cx))
                        .child(about.flex_1())
                        .map(|row| if is_off { row.text_color(colors.muted_foreground) } else { row.tab_index(0).cursor_pointer().hover(|row| row.bg(colors.accent.opacity(0.5))).focus_visible(|row| row.border_color(colors.ring)).on_click(pick) })
                });
                v_flex().id("nodes").role(Role::RadioGroup).aria_label("Node to continue on").gap_2().children(rows).into_any_element()
            }
        };
        let room = f32::from(crate::titlebar::room(window).height) * 0.55;
        let obstacle = blocked.map(|blocked| super::obstacle(blocked.into(), &self.nodes, crate::theme::warning(cx), cx).text_sm());
        v_flex().w_full().gap_4().children(obstacle).child(div().id("scroll").w_full().max_h(px(room)).overflow_y_scroll().child(body))
    }
}
