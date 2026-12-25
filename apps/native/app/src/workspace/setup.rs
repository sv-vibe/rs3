//! The card that follows a new worktree while it is made, and says what went wrong.
use super::{Mode, Place, THREADS, Workspace, call};
use crate::{live::{commands::on_thread, rows::millis}, model::{Change, now, split}};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::workspace::git::elapsed;
use rs3_wire::{
    generated::{
        OrchestrationV2RunStatus as RunStatus, OrchestrationV2ThreadLaunchWorkspaceStrategy as Strategy, ProjectCloneSnapshotPhase as Phase, WorktreeSetupSnapshot as Snapshot, WorktreeSetupStage as Stage,
        WorktreeSetupStageId as StageId, WorktreeSetupStageStatus as StageStatus, WorktreeSetupSubscribeInput,
    },
    methods::{SubscribeWorktreeSetup, WorktreeSetupCancel},
};
use serde_json::json;
use std::time::Duration;

/// How much of a script's output shows.
const TAIL: usize = 4;

pub struct Setup {
    space: Entity<Workspace>,
    key: SharedString,
    /// The newest state. The server forgets a finished one, so the last is kept.
    snapshot: Option<Snapshot>,
    shows_details: bool,
    dismissed: Option<i64>,
    _follow: Task<()>,
    ticking: Option<Task<()>>,
}

fn stage_label(stage: &Stage) -> &'static str {
    match stage.id {
        StageId::CheckProject => "Check project and base branch",
        StageId::Fetch => "Fetch base branch",
        StageId::Checkout => "Check out files",
        StageId::Submodules => "Init submodules",
        StageId::SetupScript => "Run setup script",
        StageId::Agent => "Start agent",
        _ => "Prepare the worktree",
    }
}

impl Setup {
    pub fn new(space: Entity<Workspace>, cx: &mut Context<Self>) -> Self {
        let model = space.read(cx).model.clone();
        // A message sent later puts the card away.
        cx.subscribe(&model, |this, _, change, cx| {
            if this.snapshot.is_some() && matches!(change, Change::Threads) {
                cx.notify();
            }
        })
        .detach();
        Self { space, key: "".into(), snapshot: None, shows_details: false, dismissed: None, _follow: Task::ready(()), ticking: None }
    }

    pub fn open(&mut self, key: SharedString, cx: &mut Context<Self>) {
        self.key = key.clone();
        (self.snapshot, self.shows_details, self.dismissed, self.ticking) = (None, false, None, None);
        self._follow = Task::ready(());
        cx.notify();
        let id = split(&key).1.to_owned();
        let Some(remote) = self.space.read(cx).remote(&key, cx).filter(|_| !id.is_empty() && !id.starts_with("new:")) else { return };
        let mut updates = remote.environment.subscribe::<SubscribeWorktreeSetup>(move || WorktreeSetupSubscribeInput::new(id.clone()));
        self._follow = cx.spawn(async move |this, cx| {
            while let Some(update) = updates.next().await {
                let Ok(snapshot) = update else { continue };
                if this.update(cx, |this, cx| this.receive(snapshot, cx)).is_err() {
                    break;
                }
            }
        });
    }

    /// `holdWorktreeSetupSnapshot`.
    fn receive(&mut self, latest: Option<Snapshot>, cx: &mut Context<Self>) {
        let runs = |snapshot: &Option<Snapshot>| snapshot.as_ref().is_some_and(|snapshot| snapshot.phase == Phase::Running);
        match latest {
            None if runs(&self.snapshot) => self.snapshot = None,
            None => return,
            Some(latest) if self.snapshot.as_ref().is_some_and(|held| held.attempt_id == latest.attempt_id && held.sequence > latest.sequence) => return,
            Some(latest) => self.snapshot = Some(latest),
        }
        if !runs(&self.snapshot) {
            self.ticking = None;
        } else if self.ticking.is_none() {
            self.ticking = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
        cx.notify();
    }

    fn place(&self, cx: &App) -> Option<Place> {
        self.space.read(cx).place(&self.key, cx)
    }

    /// `resolveVisibleWorktreeSetup`: a finished one stays only while it explains a failure.
    fn visible(&self, cx: &App) -> Option<&Snapshot> {
        let snapshot = self.snapshot.as_ref()?;
        if snapshot.phase == Phase::Running {
            return Some(snapshot);
        }
        let failed = snapshot.phase != Phase::Done || snapshot.stages.iter().any(|stage| stage.status == StageStatus::Failed);
        let ended = snapshot.ended_at.as_deref().map_or(0, millis);
        let started = millis(&snapshot.started_at);
        let place = self.place(cx)?;
        let spoken = place.thread.as_ref().and_then(|thread| thread.latest_user_message_at.as_deref()).map_or(0, millis);
        // The first message is sent with the launch, a moment before or after the setup starts.
        let is_answered = spoken > ended.max(started);
        (failed && !is_answered && self.dismissed != Some(snapshot.sequence)).then_some(snapshot)
    }

    fn cancel(&mut self, then_local: bool, cx: &mut Context<Self>) {
        let Some(place) = self.place(cx) else { return };
        let text = place.thread.as_ref().and_then(|_| {
            let space = self.space.read(cx);
            space.live.read(cx).projection(&self.key, |records| records.messages.iter().find(|message| message.role.as_str() == "user").map(|message| message.text.clone())).flatten()
        });
        let id = split(&self.key).1.to_owned();
        let draft: SharedString = format!("{}/new:{}", place.remote.id, place.project.id).into();
        let space = self.space.clone();
        cx.spawn(async move |_, cx| {
            let result = call::<WorktreeSetupCancel>(&place.remote, json!({ "threadId": id })).await;
            space.update(cx, |space, cx| match result {
                Err(error) => space.fail("Could not cancel the worktree setup", error, cx),
                Ok(result) if result.cancelled && then_local => {
                    // The thread stays with its cancelled turn; its message goes on in the checkout.
                    cx.emit(super::Event::New(place.project_key()));
                    space.plan(&draft, |plan| plan.mode = Some(Mode::Local), cx);
                    if let Some(text) = text {
                        cx.emit(super::Event::Send(draft, text.into()));
                    }
                }
                Ok(_) => {}
            });
        })
        .detach();
    }

    /// The turn that waits for its folder to be prepared again.
    fn retryable(&self, cx: &App) -> Option<String> {
        let read = |records: &rs3_core::state::Projection| {
            let run = records.runs.iter().rfind(|run| run.workspace_preparation.is_some())?;
            let is_stopped = run.status == RunStatus::Interrupted && run.started_at.is_none() && matches!(run.workspace_preparation, Some(Strategy::Worktree(_)));
            (run.status == RunStatus::Failed && run.started_at.is_none() || is_stopped).then(|| run.id.clone())
        };
        self.space.read(cx).live.read(cx).projection(&self.key, read).flatten()
    }

    fn retry(&mut self, run: String, cx: &mut Context<Self>) {
        let key = self.key.clone();
        let live = self.space.read(cx).live.clone();
        live.update(cx, |live, cx| live.command(&key, "retry the worktree setup", |id| on_thread("prepared-run.retry", id, json!({ "runId": run })), cx));
    }

    fn render_stage(&self, snapshot: &Snapshot, stage: &Stage, cx: &App) -> AnyElement {
        let colors = cx.theme().colors;
        let (icon, tone) = match stage.status {
            StageStatus::Done => (IconName::Check, colors.success),
            StageStatus::Failed => (IconName::CircleX, colors.danger),
            StageStatus::Running => (IconName::LoaderCircle, colors.foreground),
            StageStatus::Skipped => (IconName::Minus, colors.muted_foreground),
            _ => (IconName::Circle, colors.muted_foreground.opacity(0.5)),
        };
        let script = snapshot.setup_script.as_ref().filter(|_| stage.id == StageId::SetupScript);
        let label = script.map_or(stage_label(stage).to_owned(), |script| script.name.clone());
        let end = match (stage.status.clone(), stage.percent) {
            (StageStatus::Pending, _) => None,
            (StageStatus::Skipped, _) => Some(stage.detail.clone().unwrap_or_else(|| "skipped".into())),
            (StageStatus::Running, Some(percent)) if stage.id == StageId::Checkout => Some(format!("{percent}%")),
            _ => stage.detail.clone(),
        };
        let time = stage.started_at.as_deref().map(|started| elapsed(millis(started), stage.ended_at.as_deref().or(snapshot.ended_at.as_deref()).map_or_else(now, millis)));
        let tail = (stage.id == StageId::SetupScript && matches!(stage.status, StageStatus::Running | StageStatus::Failed) && !stage.tail.is_empty()).then(|| {
            let lines = stage.tail.iter().skip(stage.tail.len().saturating_sub(TAIL)).map(|line| div().truncate().child(line.clone()));
            v_flex().ml_6().p_2().rounded(px(6.)).bg(colors.muted).text_xs().font_family(cx.theme().mono_font_family.clone()).text_color(colors.muted_foreground).children(lines)
        });
        let state = stage.status.as_str().to_owned();
        v_flex()
            .child(
                h_flex()
                    .id(ElementId::Name(format!("stage-{}", stage.id.as_str()).into()))
                    .role(Role::ListItem)
                    .aria_label(format!("{label}, {state}{}", end.as_ref().map(|end| format!(", {end}")).unwrap_or_default()))
                    .gap_2()
                    .min_h(px(26.))
                    .child(Icon::new(icon).size_4().flex_none().text_color(tone))
                    .child(div().flex_1().min_w_0().truncate().when(stage.status == StageStatus::Pending, |name| name.text_color(colors.muted_foreground)).child(label))
                    .children(end.map(|end| div().min_w_0().max_w(px(260.)).truncate().text_xs().text_color(colors.muted_foreground).child(end)))
                    .children(time.filter(|_| stage.status != StageStatus::Skipped).map(|time| div().flex_none().text_xs().text_color(colors.muted_foreground).child(time))),
            )
            .children(tail)
            .into_any_element()
    }
}

impl Render for Setup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(snapshot) = self.visible(cx).cloned() else { return div().into_any_element() };
        let colors = cx.theme().colors;
        let runs = snapshot.phase == Phase::Running;
        let script_failed = snapshot.stages.iter().any(|stage| stage.status == StageStatus::Failed);
        let (title, tone) = match snapshot.phase {
            Phase::Running => ("Setting up worktree…", colors.foreground),
            Phase::Done if script_failed => ("Worktree ready, setup script failed", super::warning(cx)),
            Phase::Done => ("Worktree ready", colors.foreground),
            Phase::Cancelled => ("Worktree setup cancelled", colors.muted_foreground),
            _ => ("Worktree setup failed", colors.danger),
        };
        let checks = snapshot.stages.iter().any(|stage| stage.id == StageId::CheckProject && stage.status == StageStatus::Running);
        let place = self.place(cx);
        let may = place.as_ref().is_some_and(|place| place.remote.may(THREADS));
        let time = elapsed(millis(&snapshot.started_at), snapshot.ended_at.as_deref().map_or_else(now, millis));
        let retry = self.retryable(cx).filter(|_| !runs && may);
        let button = |id: &'static str, label: &'static str, icon: IconName| Button::new(id).ghost().xsmall().icon(icon).label(label);
        let facts = [
            ("Project", place.as_ref().map(|place| place.project.workspace_root.clone())),
            ("Branch", snapshot.branch.clone()),
            ("Base", snapshot.base_ref.clone()),
            ("Path", snapshot.worktree_path.clone()),
            ("Setup", snapshot.setup_script.as_ref().map(|script| script.command.clone())),
        ];
        let facts = facts.into_iter().filter_map(|(name, value)| Some((name, value?))).map(|(name, value)| {
            h_flex().items_start().gap_2().text_xs().child(div().w(px(56.)).flex_none().text_color(colors.muted_foreground).child(name)).child(div().min_w_0().flex_1().font_family(cx.theme().mono_font_family.clone()).child(value))
        });
        let sequence = snapshot.sequence;
        v_flex()
            .id("worktree-setup")
            .role(Role::Region)
            .aria_label("Worktree setup")
            .w_full()
            .gap_1()
            .px_3()
            .py_2()
            .rounded(px(12.))
            .border_1()
            .border_color(colors.border)
            .bg(colors.popover)
            .text_sm()
            .child(h_flex().id("setup-title").role(Role::Status).aria_label(title).gap_2().child(div().flex_1().font_weight(FontWeight::MEDIUM).text_color(tone).child(title)).child(div().text_xs().text_color(colors.muted_foreground).child(time)))
            .child(v_flex().id("stages").role(Role::List).aria_label("Steps").children(snapshot.stages.iter().map(|stage| self.render_stage(&snapshot, stage, cx)).collect::<Vec<_>>()))
            .children(snapshot.error.clone().filter(|_| !runs).map(|error| div().id("setup-error").role(Role::Alert).aria_label(error.clone()).text_xs().text_color(colors.danger).child(error)))
            .when(self.shows_details, |card| card.child(v_flex().gap_1().py_1().children(facts)))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(button("setup-details", "Details", if self.shows_details { IconName::ChevronDown } else { IconName::ChevronRight }).aria_expanded(self.shows_details).on_click(cx.listener(|this, _, _, cx| {
                        this.shows_details = !this.shows_details;
                        cx.notify();
                    })))
                    .when(runs && !checks && may, |line| {
                        line.child(button("work-locally", "Work locally", IconName::Laptop).tooltip("Stop the setup and send this message in the project's checkout").on_click(cx.listener(|this, _, _, cx| this.cancel(true, cx))))
                            .child(button("cancel-setup", "Cancel", IconName::Close).on_click(cx.listener(|this, _, _, cx| this.cancel(false, cx))))
                    })
                    .children(retry.map(|run| button("retry-setup", "Retry", IconName::RefreshCw).on_click(cx.listener(move |this, _, _, cx| this.retry(run.clone(), cx)))))
                    .when(!runs, |line| {
                        line.child(button("dismiss-setup", "Dismiss", IconName::Close).on_click(cx.listener(move |this, _, _, cx| {
                            this.dismissed = Some(sequence);
                            cx.notify();
                        })))
                    }),
            )
            .into_any_element()
    }
}
