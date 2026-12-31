//! The Machines panel: how busy the nodes of a group are. It only looks. It asks for the load
//! while it is open in the active window, and never otherwise.
mod card;
mod details;
mod graph;

use crate::{
    files::tree::natural,
    forge::widgets::{empty, failure},
    live::{Live, describe},
    model::{Change, Link, Model, now},
    settings::look as web,
};
use card::Card;
use futures::{StreamExt as _, channel::mpsc::{UnboundedReceiver, unbounded}};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, WindowExt as _, button::Button, h_flex, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::{machines::{EVERY, Range, Window as Steps, ago}, net::CallError};
use rs3_wire::{
    generated::{NodeLoadReading, NodeLoadReadingResult, NodeLoadsReadError, NodeLoadsReadErrorNodeLoadsReadErrorReason as Reason, NodeLoadsReadInput},
    methods::NodeLoadsRead,
};
use std::{collections::HashSet, time::Duration};

actions!(machines, [Close, Short, Medium, Hour]);

pub fn init(cx: &mut App) {
    crate::keys::local("machines:Close", "escape", "Machines", Close, cx);
    crate::keys::local("machines:Short", "mod+shift+1", "Machines", Short, cx);
    crate::keys::local("machines:Medium", "mod+shift+2", "Machines", Medium, cx);
    crate::keys::local("machines:Hour", "mod+shift+3", "Machines", Hour, cx);
}

/// A node answers for the others within a few seconds, so a longer silence is a lost answer.
const LIMIT: Duration = Duration::from_secs(30);

/// The connected environments that can be in a group.
pub fn able(live: &Live, model: &Model) -> Vec<SharedString> {
    model.environments.iter().filter(|known| known.link == Link::Connected && live.has_capability(&known.id, "nodeGroups")).map(|known| known.id.clone()).collect()
}

pub enum Event {
    Close,
    /// Shows where groups are made.
    Settings,
}

enum Answer {
    Node(Box<NodeLoadReading>),
    /// The environment is in no group.
    Alone,
    Failed(SharedString),
}

pub struct Machines {
    live: Entity<Live>,
    model: Entity<Model>,
    able: Vec<SharedString>,
    range: Range,
    steps: Steps,
    cards: Vec<Entity<Card>>,
    /// The step under the pointer, and the graph that has it.
    point: Option<(EntityId, usize, usize)>,
    /// Every environment has answered once.
    is_loaded: bool,
    failure: Option<SharedString>,
    polling: Option<Task<()>>,
    focus: FocusHandle,
}

impl EventEmitter<Event> for Machines {}

impl Focusable for Machines {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Machines {
    pub fn new(live: Entity<Live>, model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_activation(window, |this, window, cx| this.poll(window.is_window_active(), cx)).detach();
        cx.subscribe_in(&model, window, |this, _, change, window, cx| if matches!(change, Change::Environments) && able(this.live.read(cx), this.model.read(cx)) != this.able {
            this.poll(window.is_window_active(), cx);
        })
        .detach();
        let range = Range::default();
        let mut this = Self { live, model, able: vec![], range, steps: Steps::until(now(), range), cards: vec![], point: None, is_loaded: false, failure: None, polling: None, focus: cx.focus_handle() };
        this.poll(window.is_window_active(), cx);
        this
    }

    /// Asks now and then every few seconds, or stops asking.
    fn poll(&mut self, is_active: bool, cx: &mut Context<Self>) {
        self.able = able(self.live.read(cx), self.model.read(cx));
        cx.notify();
        self.polling = is_active.then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    let started = now();
                    if ask_all(&this, cx).await.is_none() {
                        return;
                    }
                    let left = (EVERY - (now() - started)).clamp(1_000, EVERY);
                    cx.background_executor().timer(Duration::from_millis(left as u64)).await;
                }
            })
        });
    }

    /// Reads the load of the environment's group. The task ends with the receiver.
    fn ask(&self, environment: &str, cx: &App) -> UnboundedReceiver<Answer> {
        let (tell, heard) = unbounded();
        let live = self.live.read(cx);
        let Some(remote) = live.remote(&format!("{environment}/")) else { return heard };
        let after = self.cards.iter().filter_map(|card| card.read(cx).machine.cursor()).collect();
        let input = NodeLoadsReadInput::new(after, true);
        live.runtime().spawn(async move {
            let read = async {
                let mut readings = remote.environment.stream::<NodeLoadsRead>(&input)?;
                while let Some(reading) = readings.next().await {
                    if tell.unbounded_send(Answer::Node(Box::new(reading?))).is_err() {
                        break;
                    }
                }
                Ok::<_, CallError<NodeLoadsReadError>>(())
            };
            let _ = match tokio::time::timeout(LIMIT, read).await {
                Ok(Ok(())) => return,
                Ok(Err(CallError::Failed(NodeLoadsReadError::NodeLoadsReadError(error)))) if error.reason == Reason::NoGroup => tell.unbounded_send(Answer::Alone),
                Ok(Err(error)) => tell.unbounded_send(Answer::Failed(describe(&error).into())),
                Err(_) => tell.unbounded_send(Answer::Failed("The server took too long to answer.".into())),
            };
        });
        heard
    }

    fn hear(&mut self, reading: NodeLoadReading, through: &SharedString, cx: &mut Context<Self>) {
        let steps = self.steps;
        if let Some(card) = self.cards.iter().find(|card| card.read(cx).machine.id == reading.environment_id) {
            return card.update(cx, |card, cx| card.hear(reading, through, &steps, cx));
        }
        let card = cx.new(|cx| Card::new(reading, through, self.range, &steps, cx));
        cx.subscribe(&card, |this, card, event, cx| match event {
            card::Event::Point { graph, step } => this.point_at(Some((card.entity_id(), *graph, *step)), cx),
            // The pointer may be on another graph already.
            card::Event::Leave { graph } => if this.point.is_some_and(|(at, on, _)| (at, on) == (card.entity_id(), *graph)) {
                this.point_at(None, cx);
            },
        })
        .detach();
        let label = |card: &Entity<Card>, cx: &App| card.read(cx).machine.label.clone();
        let at = self.cards.partition_point(|held| natural(&label(held, cx), &label(&card, cx)).is_le());
        self.cards.insert(at, card);
        cx.notify();
    }

    fn point_at(&mut self, point: Option<(EntityId, usize, usize)>, cx: &mut Context<Self>) {
        let step = point.map(|(_, _, step)| step);
        let is_new = self.point.map(|(_, _, step)| step) != step;
        self.point = point;
        if is_new {
            self.cards.iter().for_each(|card| card.update(cx, |card, cx| card.point_at(step, cx)));
            cx.notify();
        }
    }

    fn show(&mut self, range: Range, cx: &mut Context<Self>) {
        (self.range, self.point) = (range, None);
        self.lay_out(cx);
    }

    /// All cards show the same steps, so a moment is at one place on every graph.
    fn lay_out(&mut self, cx: &mut Context<Self>) {
        let (steps, range) = (Steps::until(now(), self.range), self.range);
        self.steps = steps;
        let step = self.point.map(|(_, _, step)| step);
        self.cards.iter().for_each(|card| card.update(cx, |card, cx| card.lay_out(range, &steps, step, cx)));
        cx.notify();
    }
}

/// One round over all groups. Any member answers for its whole group, so the others are not asked.
/// `None` once the panel is closed.
async fn ask_all(this: &WeakEntity<Machines>, cx: &mut AsyncApp) -> Option<()> {
    let able = this.update(cx, |this, cx| {
        this.lay_out(cx);
        this.able.clone()
    }).ok()?;
    let (mut answered, mut away, mut failed) = (HashSet::new(), HashSet::new(), None);
    for environment in able {
        if answered.contains(environment.as_ref()) {
            continue;
        }
        let mut answers = this.update(cx, |this, cx| this.ask(&environment, cx)).ok()?;
        while let Some(answer) = answers.next().await {
            match answer {
                Answer::Alone => {}
                Answer::Failed(why) => failed = Some(why),
                Answer::Node(reading) => {
                    let id = reading.environment_id.clone();
                    // One node may not reach another that this app reaches itself.
                    if matches!(reading.result, NodeLoadReadingResult::Ok(_)) {
                        answered.insert(id);
                    } else if answered.contains(&id) || !away.insert(id) {
                        continue;
                    }
                    this.update(cx, |this, cx| this.hear(*reading, &environment, cx)).ok()?;
                }
            }
        }
    }
    this.update(cx, |this, cx| {
        this.is_loaded = true;
        let model = this.model.read(cx);
        // Those that are on, connected or not.
        let known: Vec<(SharedString, SharedString)> = model.environments.iter().filter(|known| known.link != Link::Off).map(|known| (known.id.clone(), model.name(known))).collect();
        this.cards.retain(|card| {
            let (id, through) = (card.read(cx).machine.id.clone(), card.read(cx).through.clone());
            if answered.contains(&id) || away.contains(&id) {
                return true;
            }
            // Either the way to its group is lost, or it has left the group.
            let Some((_, name)) = known.iter().find(|(known, _)| *known == through) else { return false };
            let is_lost = !this.able.contains(&through);
            if is_lost {
                card.update(cx, |card, cx| card.lose(format!("Not connected to {name}."), cx));
            }
            is_lost || failed.is_some()
        });
        this.failure = failed;
        cx.notify();
    })
    .ok()
}

impl Render for Machines {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let ranges = Range::ALL.map(|(range, label)| (label, range == self.range));
        let page = cx.entity();
        let pick = web::segments("range", "Time shown", &ranges, move |index, _, cx| page.update(cx, |page, cx| page.show(Range::ALL[index].0, cx)), cx);
        let room = f32::from(crate::titlebar::room(window).width);
        let moment = self.point.map(|(_, _, step)| {
            let at = self.steps.start(step);
            format!("{}, {}", crate::timeline::time::clock(at), ago(now() - at))
        });
        let status = moment.unwrap_or_else(|| "Now".into());
        let body = if !self.cards.is_empty() {
            let columns = ((room.min(1280.) - 48.) / 380.).clamp(1., 3.) as u16;
            div().w_full().grid().grid_cols(columns.min(self.cards.len() as u16)).gap_4().children(self.cards.iter().cloned()).into_any_element()
        } else if self.able.is_empty() {
            empty("Connect an environment to see its machines.", "", cx).into_any_element()
        } else if !self.is_loaded {
            empty("Loading…", "", cx).into_any_element()
        } else if self.failure.is_some() {
            div().into_any_element()
        } else {
            let set_up = Button::new("set-up").outline().mt_3().label("Open settings").on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Settings)));
            empty("No node group", "Join machines in a group under Environments in Settings to see their load here.", cx).child(set_up).into_any_element()
        };
        let failed = self.failure.clone().filter(|_| !self.able.is_empty()).map(|why| failure("machines-failed", why, cx, cx.listener(|this, _, window, cx| this.poll(window.is_window_active(), cx))));
        v_flex()
            .size_full()
            .key_context("Machines")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &Close, _, cx| cx.emit(Event::Close)))
            .on_action(cx.listener(|this, _: &Short, _, cx| this.show(Range::Short, cx)))
            .on_action(cx.listener(|this, _: &Medium, _, cx| this.show(Range::Medium, cx)))
            .on_action(cx.listener(|this, _: &Hour, _, cx| this.show(Range::Hour, cx)))
            .child(
                h_flex()
                    .flex_none()
                    .pl_5()
                    .pr_2()
                    .h(px(48.))
                    .gap_3()
                    .border_b_1()
                    .border_color(colors.border)
                    .child(web::crumb("Machines", true, cx).flex_1())
                    .when(!self.cards.is_empty(), |line| line.child(div().flex_none().text_sm().text_color(colors.muted_foreground).child(status)).child(pick))
                    .child(web::icon_button("close-machines", IconName::X, "Close (Esc)").accessibility_label("Close").on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Close)))),
            )
            .child(div().id("machines-body").flex_1().min_h_0().overflow_y_scroll().child(v_flex().w_full().px_6().pt_6().pb(px(48.)).gap_4().children(failed).child(body)))
    }
}

/// Opens a node with all its GPUs. The view follows the card, so it stays up to date.
fn open(card: &Entity<Card>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| details::Details::new(card.clone(), cx));
    let title = card.read(cx).machine.label.clone();
    window.open_dialog(cx, move |dialog, _, _| dialog.title(title.clone()).w(px(640.)).child(view.clone()));
}
