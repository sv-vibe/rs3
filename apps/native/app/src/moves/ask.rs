//! What an agent's request to move its thread asks: which node, or not now.
use super::nodes::Nodes;
use crate::{live::{Live, Refused}, model::Model, requests::MoveRequest, settings::look as web};
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    *,
};
use rs3_core::moves;
use rs3_wire::generated::ThreadHandoffOption as Choice;

pub struct Ask {
    live: Entity<Live>,
    thread: SharedString,
    request: MoveRequest,
    nodes: Entity<Nodes>,
    picked: Option<String>,
    error: Option<SharedString>,
    sending: Option<Task<()>>,
}

impl Ask {
    pub fn new(live: &Entity<Live>, model: &Entity<Model>, thread: SharedString, request: MoveRequest, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let nodes = cx.new(|cx| Nodes::new(live, model, thread.clone(), window, cx));
        cx.observe(&nodes, |_, _, cx| cx.notify()).detach();
        Self { live: live.clone(), thread, request, nodes, picked: None, error: None, sending: None }
    }

    fn pick(&mut self, node: String, cx: &mut Context<Self>) {
        (self.picked, self.error) = (Some(node), None);
        cx.notify();
    }

    fn target<'a>(&self, choices: &'a [Choice]) -> Option<&'a Choice> {
        moves::target(choices, self.picked.as_deref().or(self.request.node.as_deref()))
    }

    /// The card goes once the server has recorded the answer.
    fn send(&mut self, answer: Task<Result<(), Refused>>, cx: &mut Context<Self>) {
        self.error = None;
        self.sending = Some(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.sending = None;
                if let Err(refused) = answer {
                    this.error = Some(refused.text);
                    this.nodes.update(cx, |nodes, cx| nodes.ask(cx));
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn accept(&mut self, cx: &mut Context<Self>) {
        let options = self.nodes.read(cx).options.as_ref();
        let Some(node) = options.and_then(|options| self.target(&options.options)).map(|target| target.environment_id.clone()) else { return };
        if self.sending.is_none() {
            let answer = self.live.read(cx).start_move(&self.thread, &node, Some(&self.request.item), cx);
            self.send(answer, cx);
        }
    }

    fn decline(&mut self, cx: &mut Context<Self>) {
        if self.sending.is_none() {
            let answer = self.live.read(cx).cancel_move(&self.thread, Some(&self.request.item), None, cx);
            self.send(answer, cx);
        }
    }
}

impl Render for Ask {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let muted = colors.muted_foreground;
        let may_answer = self.live.read(cx).may_operate(&self.thread);
        let off = self.sending.is_some() || !may_answer;
        let nodes = self.nodes.read(cx);
        let choices = nodes.options.as_ref().map_or(&[][..], |options| &options.options);
        let target = self.target(choices);
        let blocked = nodes.options.as_ref().and_then(|options| options.blocked.clone());
        let reason = blocked.or_else(|| target?.reason.clone());
        let label: SharedString = match target {
            Some(target) => target.label.clone().into(),
            None if nodes.options.is_none() && nodes.failure.is_none() => "Asking the nodes…".into(),
            None => "Choose a node".into(),
        };
        let this = cx.entity();
        let chosen = target.map(|target| target.environment_id.clone());
        let picker = web::select("node", label.clone(), 240., cx).accessibility_label(format!("Node to continue on: {label}")).disabled(off || choices.is_empty()).dropdown_menu(move |menu, _, cx| {
            let choices = this.read(cx).nodes.read(cx).options.as_ref().map(|options| options.options.clone()).unwrap_or_default();
            choices.into_iter().fold(menu.min_w(px(420.)).max_w(px(420.)), |menu, choice| {
                let (this, nodes, node) = (this.clone(), this.read(cx).nodes.clone(), choice.environment_id.clone());
                let (spoken, is_off) = (nodes.read(cx).spoken(&choice), choice.reason.is_some());
                let is_chosen = Some(&node) == chosen.as_ref();
                // Drawn anew with the menu, so the load in it stays current.
                let row = PopupMenuItem::element(move |_, cx| nodes.read(cx).line(&choice, cx).w(px(370.)).py_1());
                menu.item(row.accessibility_label(spoken).checked(is_chosen).disabled(is_off).on_click(move |_, _, cx| this.update(cx, |this, cx| this.pick(node.clone(), cx))))
            })
        });
        let load = target.filter(|target| target.reason.is_none()).map(|target| nodes.load(&target.environment_id, cx));
        let what = if self.live.read(cx).has_worktree(&self.thread) { super::MOVES_WORKTREE } else { super::MOVES };
        let warning = crate::theme::warning(cx);
        let note = match self.error.clone().or(nodes.failure.clone()) {
            Some(error) => Some(div().id("error").role(Role::Alert).aria_label(error.clone()).text_xs().text_color(colors.danger).child(error).into_any_element()),
            None if !may_answer => Some(div().text_xs().text_color(muted).child("Only someone who can run agents on this node can answer.").into_any_element()),
            None => reason.clone().map(|reason| super::obstacle(reason.into(), &self.nodes, warning, cx).text_xs().into_any_element()),
        };
        v_flex()
            .w_full()
            .gap(px(10.))
            .children(self.request.reason.clone().map(|reason| div().w_full().child(reason)))
            .child(h_flex().child(picker))
            .children(load)
            .child(div().text_xs().text_color(muted).child(what))
            .children(note)
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(Button::new("move").primary().small().label("Move").disabled(off || target.is_none() || reason.is_some()).on_click(cx.listener(|this, _, _, cx| this.accept(cx))))
                    .child(Button::new("not-now").ghost().small().label("Not now").disabled(off).on_click(cx.listener(|this, _, _, cx| this.decline(cx)))),
            )
    }
}
