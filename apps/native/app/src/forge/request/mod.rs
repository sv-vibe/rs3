//! The page of one merge request.
mod changes;
mod guide;
mod head;
mod mentions;
mod summary;
mod write;

use super::{
    Event,
    api::{Answer, Target, ask},
    diff::Diff,
    prose::Prose,
    widgets::{Picker, empty, failure, keep, kept, state, told},
};
use crate::{live::Live, model::{Change, Link, Model}};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _,
        input::{InputEvent, TextareaState},
        tab::{Tab as TabItem, TabBar},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::{forge::{actions, talk}, net::PullRequestDiff};
use rs3_wire::{
    generated::{PullRequestAction as Action, PullRequestActivity as Activity, PullRequestDetail as Detail, PullRequestLinkedThreadsResultThread as LinkedThread, PullRequestMergeMethod as Method, PullRequestReviewGuideResult as Guide, PullRequestReviewVerdict as Verdict, PullRequestStack as Stack, PullRequestState as State},
    methods::*,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::{BTreeSet, HashSet}, rc::Rc, time::Duration};

/// How long a pressed button waits for its confirmation.
const CONFIRM_LIMIT: Duration = Duration::from_secs(3);
/// Checks move on without telling anyone.
const CHECKS_EVERY: Duration = Duration::from_secs(45);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tab {
    Summary,
    Code,
    Timeline,
    Guide,
}

/// A line comment that is sent with the review.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pending {
    id: String,
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    old_path: Option<String>,
    body: String,
    position: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_position: Option<Value>,
}

#[derive(Clone, Debug, PartialEq)]
enum Editing {
    Title,
    Body,
    Comment { id: String, kind: &'static str },
    Reply(String),
    /// A comment on lines of the diff.
    Lines(Pending),
}

struct Loaded<T> {
    value: Option<T>,
    error: Option<SharedString>,
    is_loading: bool,
}

impl<T> Default for Loaded<T> {
    fn default() -> Self {
        Self { value: None, error: None, is_loading: false }
    }
}

impl<T> Loaded<T> {
    fn take(&mut self, answer: Answer<T>) {
        self.is_loading = false;
        match answer {
            Ok(value) => (self.value, self.error) = (Some(value), None),
            Err(error) => self.error = Some(error),
        }
    }
}

pub struct Request {
    live: Entity<Live>,
    model: Entity<Model>,
    target: Target,
    tab: Tab,
    detail: Loaded<Detail>,
    activity: Loaded<Activity>,
    stack: Option<Stack>,
    threads: Vec<LinkedThread>,
    guide: Loaded<Guide>,
    prose: Rc<Prose>,
    /// The commit this page was read at. A review speaks about what was read, not about a later push.
    head: Option<String>,
    // The diff and what stands in it.
    diff: Entity<Diff>,
    files: Rc<Vec<crate::diffs::File>>,
    withheld: Vec<super::diff::Withheld>,
    diff_state: Loaded<()>,
    cursor: Option<String>,
    commit: Option<String>,
    viewed: HashSet<String>,
    // What is being written.
    pending: Vec<Pending>,
    editing: Option<(Editing, Entity<TextareaState>)>,
    mentions: mentions::Mentions,
    comment: Entity<TextareaState>,
    review: Entity<TextareaState>,
    reviewing: bool,
    verdict: Verdict,
    // What is folded away.
    filter: talk::Filter,
    oldest_first: bool,
    shown: usize,
    checks_open: bool,
    opened: HashSet<String>,
    reviewers: Entity<Picker>,
    labels: Entity<Picker>,
    /// Who was asked for a review when the picker opened.
    asked: BTreeSet<SharedString>,
    method: Option<Method>,
    confirming: Option<(Action, bool)>,
    release: Option<Task<()>>,
    /// The write that is under way, by the name of its button.
    busy: Option<SharedString>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    reads: Vec<Task<()>>,
    diff_read: Option<Task<()>>,
    guide_wait: Option<Task<()>>,
    _polls: Vec<Task<()>>,
}

impl EventEmitter<Event> for Request {}

impl Request {
    pub fn new(live: Entity<Live>, model: Entity<Model>, target: Target, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| this.keep_drafts(cx)).detach();
        let kept = kept(&live, "drafts", &target.key(), cx);
        let area = |placeholder: &'static str, text: &Value, window: &mut Window, cx: &mut Context<Self>| {
            let text = text.as_str().unwrap_or_default().to_owned();
            cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 10).submit_on_enter(false).placeholder(placeholder).default_value(text))
        };
        let comment = area("Leave a comment", &kept["comment"], window, cx);
        let review = area("Summarize your review (optional)", &kept["review"], window, cx);
        for input in [&comment, &review] {
            cx.subscribe_in(input, window, |this, input, event, window, cx| match event {
                InputEvent::PressEnter { secondary: true, .. } if this.reviewing => this.submit_review(window, cx),
                InputEvent::PressEnter { secondary: true, .. } => this.send_comment(None, window, cx),
                InputEvent::Change => { this.complete(&input, cx); cx.notify(); }
                InputEvent::Blur => this.keep_drafts(cx),
                _ => {}
            })
            .detach();
        }
        let reviewers = cx.new(|cx| Picker::new("Request a review", "Search people with access", false, window, cx));
        let labels = cx.new(|cx| Picker::new("Change labels", "Search labels", false, window, cx));
        let page = cx.entity().downgrade();
        let diff = cx.new(|cx| {
            Diff::new(window, move |key, window, cx| page.upgrade().map_or_else(|| div().into_any_element(), |page| page.update(cx, |page, cx| page.render_note(key, window, cx))), cx)
        });
        cx.subscribe_in(&diff, window, Self::hear_diff).detach();
        cx.subscribe_in(&model, window, |this, _, change, _, cx| if matches!(change, Change::Environments) && this.detail.value.is_none() && this.is_connected(cx) {
            this.load(cx);
        })
        .detach();
        let polls = vec![Self::follow(&live, &target, cx), Self::poll_checks(window, cx)];
        let mut this = Self {
            live,
            model,
            target,
            tab: Tab::Summary,
            detail: Loaded::default(),
            activity: Loaded::default(),
            stack: None,
            threads: vec![],
            guide: Loaded::default(),
            prose: Rc::default(),
            head: kept["head"].as_str().map(str::to_owned),
            diff,
            files: Rc::default(),
            withheld: vec![],
            diff_state: Loaded::default(),
            cursor: None,
            commit: None,
            viewed: HashSet::new(),
            pending: serde_json::from_value(kept["lines"].clone()).unwrap_or_default(),
            editing: None,
            mentions: Default::default(),
            comment,
            review,
            reviewing: false,
            verdict: Verdict::Comment,
            filter: talk::Filter::default(),
            oldest_first: false,
            shown: 10,
            checks_open: false,
            opened: HashSet::new(),
            reviewers,
            labels,
            asked: BTreeSet::new(),
            method: None,
            confirming: None,
            release: None,
            busy: None,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            reads: vec![],
            diff_read: None,
            guide_wait: None,
            _polls: polls,
        };
        this.load(cx);
        this
    }

    pub fn target(&self) -> &Target {
        &self.target
    }

    /// The icon and colour of its state, once that is known.
    pub fn mark(&self, cx: &App) -> (IconName, Hsla) {
        let (icon, tone, _) = self.detail.value.as_ref().map_or((IconName::GitPullRequest, cx.theme().muted_foreground, ""), |detail| state(&detail.state, detail.is_draft, None, cx));
        (icon, tone)
    }

    fn is_connected(&self, cx: &App) -> bool {
        self.model.read(cx).environment(&format!("{}/", self.target.environment)).is_some_and(|known| known.link == Link::Connected)
    }

    /// Reads the page again when the server says that something changed.
    fn follow(live: &Entity<Live>, target: &Target, cx: &mut Context<Self>) -> Task<()> {
        use futures::StreamExt as _;
        let Some(remote) = live.read(cx).remote(&format!("{}/", target.environment)) else { return Task::ready(()) };
        let runtime = live.read(cx).runtime().clone();
        let project = target.project.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let (tell, mut told) = futures::channel::mpsc::unbounded();
                let (remote, project) = (remote.clone(), project.clone());
                let task = runtime.spawn(async move {
                    let input = serde_json::from_value(json!({ "scoped": true })).ok()?;
                    let mut signals = remote.environment.stream::<PullRequestsSubscribeRefreshes>(&input).ok()?;
                    // The first one only says where the server is.
                    signals.next().await?.ok()?;
                    while let Some(Ok(signal)) = signals.next().await {
                        let signal = serde_json::to_value(&signal).unwrap_or_default();
                        let scope = &signal["scope"];
                        let names = |key: &str| scope[key].as_array().is_none_or(|projects| projects.iter().any(|held| *held == project));
                        if scope["projectId"].is_null() && names("projectIds") || scope["projectId"] == project {
                            tell.unbounded_send(()).ok()?;
                        }
                    }
                    Some(())
                });
                while told.next().await.is_some() {
                    cx.background_executor().timer(Duration::from_millis(400)).await;
                    while told.try_recv().is_ok() {}
                    if this.update(cx, |this, cx| this.load(cx)).is_err() {
                        return task.abort();
                    }
                }
                cx.background_executor().timer(Duration::from_secs(5)).await;
                if this.upgrade().is_none() {
                    return;
                }
            }
        })
    }

    fn poll_checks(window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(CHECKS_EVERY).await;
                let asked = this.update_in(cx, |this, window, cx| {
                    let is_open = this.detail.value.as_ref().is_some_and(|detail| detail.state == State::Open);
                    (is_open && window.is_window_active()).then(|| this.ask::<PullRequestsChecks>(json!({}), cx))
                });
                match asked {
                    Err(_) => return,
                    Ok(None) => {}
                    Ok(Some(answer)) => {
                        let Ok(Some(checks)) = answer.await else { continue };
                        let _ = this.update(cx, |this, cx| {
                            let Some(detail) = &mut this.detail.value else { return };
                            if detail.checks != checks.checks || detail.state != checks.state {
                                (detail.checks, detail.state) = (checks.checks, checks.state);
                                cx.notify();
                            }
                        });
                    }
                }
            }
        })
    }

    fn ask<M>(&self, more: Value, cx: &App) -> Task<Answer<M::Output>>
    where
        M: rs3_wire::Rpc + 'static,
        M::Input: serde::de::DeserializeOwned + Send + Sync,
        M::Output: Send,
        M::Error: Send + Serialize,
    {
        ask::<M>(&self.live, &self.target.environment, self.target.with(more), cx)
    }

    fn read<M>(&mut self, then: impl FnOnce(&mut Self, Answer<M::Output>, &mut Context<Self>) + 'static, cx: &mut Context<Self>)
    where
        M: rs3_wire::Rpc + 'static,
        M::Input: serde::de::DeserializeOwned + Send + Sync,
        M::Output: Send,
        M::Error: Send + Serialize,
    {
        let answer = self.ask::<M>(json!({}), cx);
        self.reads.push(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                then(this, answer, cx);
                cx.notify();
            });
        }));
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.reads.clear();
        (self.detail.is_loading, self.activity.is_loading) = (true, true);
        self.read::<PullRequestsDetail>(Self::take_detail, cx);
        self.read::<PullRequestsActivity>(|this, answer, cx| {
            this.activity.take(answer);
            this.arrange_diff(cx);
        }, cx);
        self.read::<PullRequestsLinkedThreads>(|this, answer, _| if let Ok(answer) = answer {
            this.threads = answer.threads;
        }, cx);
        cx.notify();
    }

    fn take_detail(&mut self, answer: Answer<Detail>, cx: &mut Context<Self>) {
        let success = answer.is_ok();
        self.detail.take(answer);
        let Some(detail) = &self.detail.value else { return };
        if success && self.head.is_none() {
            self.head = detail.head_sha.clone();
        }
        let (stacks, checks) = (detail.capabilities.stacks == Some(true), detail.checks.clone());
        if self.verdict != Verdict::Comment && !detail.viewer_permissions.verdicts.contains(&self.verdict) {
            self.verdict = Verdict::Comment;
        }
        self.checks_open |= actions::checks_state(&checks).is_some_and(|state| state.as_str() == "failing");
        if stacks {
            self.read::<PullRequestsStack>(|this, answer, _| if let Ok(stack) = answer {
                this.stack = stack;
            }, cx);
        }
        self.arrange_diff(cx);
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let forget = ask::<PullRequestsInvalidate>(&self.live, &self.target.environment, json!({ "reference": self.target.with(json!({})) }), cx);
        self.detail.is_loading = true;
        cx.notify();
        self.reads = vec![cx.spawn(async move |this, cx| {
            let _ = forget.await;
            let _ = this.update(cx, |this, cx| this.load(cx));
        })];
    }

    /// Takes what was pushed since as the version this page is about.
    fn load_new_head(&mut self, cx: &mut Context<Self>) {
        self.unconfirm(cx);
        self.head = self.detail.value.as_ref().and_then(|d| d.head_sha.clone());
        self.commit = None;
        self.viewed.clear();
        self.editing = None;
        self.load(cx);
        if self.tab == Tab::Code || !self.files.is_empty() {
            self.load_diff(cx);
        }
        if self.tab == Tab::Guide {
            self.load_guide(cx);
        }
    }

    /// Sends a write once, then reads the page again. `name` is the button that waits for it.
    fn write<M>(&mut self, name: impl Into<SharedString>, failed: &'static str, input: Value, then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static, window: &mut Window, cx: &mut Context<Self>)
    where
        M: rs3_wire::Rpc + 'static,
        M::Input: serde::de::DeserializeOwned + Send + Sync,
        M::Output: Send,
        M::Error: Send + Serialize,
    {
        if self.busy.is_some() {
            return;
        }
        let name = name.into();
        let operation = if name == "approve" { "review" } else { name.as_ref() };
        let key = format!("mr {} {operation}", self.target.key());
        if matches!(operation, "reply" | "review" | "comment") {
            self.keep_drafts(cx);
        }
        let Some(answer) = crate::forge::api::write::<M>(&self.live, &self.target.environment, key, self.target.with(input), window, cx) else { return };
        self.busy = Some(name);
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let check_review = answer.is_err() && this.is_busy("review");
                this.busy = None;
                match answer {
                    Ok(key) => {
                        then(this, window, cx);
                        keep(&this.live, "unconfirmed", key, Value::Null, cx);
                    }
                    Err(error) if error == crate::forge::api::UNCONFIRMED => told("No confirmation received", error, true, window, cx),
                    Err(error) => told(failed, error, true, window, cx),
                }
                if check_review { this.refresh(cx); } else { this.load(cx); }
            });
        })
        .detach();
        cx.notify();
    }

    fn is_busy(&self, name: &str) -> bool {
        self.busy.as_deref() == Some(name)
    }

    fn keep_reply(&self, cx: &App) {
        if let Some((Editing::Reply(thread), input)) = &self.editing {
            let text = input.read(cx).value();
            let value = if text.is_empty() { Value::Null } else { json!(text.as_ref()) };
            keep(&self.live, "replies", format!("{} {thread}", self.target.key()), value, cx);
        }
    }

    fn keep_drafts(&self, cx: &App) {
        self.keep_reply(cx);
        let (comment, review) = (self.comment.read(cx).value(), self.review.read(cx).value());
        let is_empty = comment.is_empty() && review.is_empty() && self.pending.is_empty();
        let value = if is_empty { Value::Null } else { json!({ "head": self.head, "comment": comment.as_ref(), "review": review.as_ref(), "lines": self.pending }) };
        keep(&self.live, "drafts", self.target.key(), value, cx);
    }

    fn edit(&mut self, editing: Editing, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_reply(cx);
        let text = match &editing {
            Editing::Reply(thread) => kept(&self.live, "replies", &format!("{} {thread}", self.target.key()), cx).as_str().unwrap_or(text).to_owned(),
            _ => text.to_owned(),
        };
        let rows = if editing == Editing::Title { 1 } else { 3 };
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(rows, 16).submit_on_enter(editing == Editing::Title).default_value(text));
        cx.subscribe_in(&input, window, |this, input, event, window, cx| match event {
            InputEvent::PressEnter { secondary, .. } if *secondary || matches!(this.editing, Some((Editing::Title, _))) => this.save(window, cx),
            InputEvent::Change => {
                this.complete(&input, cx);
                if matches!(this.editing, Some((Editing::Lines(_), _))) {
                    this.diff.update(cx, |diff, cx| diff.remeasure("draft", cx));
                }
                cx.notify();
            }
            _ => {}
        })
        .detach();
        input.focus_handle(cx).focus(window, cx);
        self.editing = Some((editing, input));
        cx.notify();
    }

    fn select_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.scroll.set_offset(point(px(0.), px(0.)));
        match tab {
            Tab::Code if self.files.is_empty() && !self.diff_state.is_loading => self.load_diff(cx),
            Tab::Guide => self.load_guide(cx),
            _ => {}
        }
        cx.notify();
    }

    fn tabs(&self, cx: &App) -> Vec<(Tab, String)> {
        let count = self.detail.value.as_ref().map_or(0, |detail| detail.changed_files);
        let guides = self.live.read(cx).remote(&format!("{}/", self.target.environment)).is_some_and(|remote| remote.setting("", "reviewGuidesEnabled") == true);
        let has_diff = self.detail.value.as_ref().is_some_and(|detail| detail.capabilities.diff);
        [(Tab::Summary, "Summary".into(), true), (Tab::Code, if count > 0 { format!("Code {count}") } else { "Code".into() }, has_diff), (Tab::Timeline, "Timeline".into(), true), (Tab::Guide, "Guide".into(), guides)]
            .into_iter()
            .filter(|(_, _, offered)| *offered)
            .map(|(tab, label, _)| (tab, label))
            .collect()
    }

    /// The project in the model, as `<environment>/<project>`.
    fn project(&self) -> SharedString {
        format!("{}/{}", self.target.environment, self.target.project).into()
    }

    fn start_thread(&self, text: String, cx: &mut Context<Self>) {
        cx.emit(Event::StartThread { project: self.project(), text });
    }
}

impl Focusable for Request {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// A column of readable width.
fn column() -> Div {
    v_flex().w_full().max_w(px(860.)).mx_auto().px_6()
}

impl Render for Request {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = v_flex().id("request").size_full().track_focus(&self.focus).on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| if event.keystroke.key == "escape" && this.confirming.is_some() {
            this.unconfirm(cx);
            cx.stop_propagation();
        }));
        let Some(detail) = self.detail.value.clone() else {
            return root.child(match self.detail.error.clone() {
                Some(error) => column().py_6().child(failure("detail-failed", error, cx, cx.listener(|this, _, _, cx| this.load(cx)))),
                None => empty("Loading merge request…", "", cx),
            });
        };
        let tabs = self.tabs(cx);
        let selected = tabs.iter().position(|(tab, _)| *tab == self.tab).unwrap_or(0);
        let picks: Vec<Tab> = tabs.iter().map(|(tab, _)| *tab).collect();
        let bar = TabBar::new("tabs").underline().selected_index(selected).children(tabs.into_iter().map(|(_, label)| TabItem::new().label(label))).on_click(cx.listener(move |this, index: &usize, _, cx| this.select_tab(picks[*index], cx)));
        let stale = self.detail.error.clone().map(|error| column().py_2().child(failure("detail-stale", error, cx, cx.listener(|this, _, _, cx| this.load(cx)))));
        let head = self.render_head(&detail, window, cx);
        let pushed = self.render_pushed(&detail, cx);
        let body = match self.tab {
            Tab::Code => self.render_changes(&detail, window, cx).into_any_element(),
            tab => {
                let content = match tab {
                    Tab::Timeline => self.render_timeline(&detail, window, cx),
                    Tab::Guide => self.render_guide(&detail, window, cx),
                    _ => self.render_summary(&detail, window, cx),
                };
                div().id("scroll").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(column().py_4().child(content)).into_any_element()
            }
        };
        let composer = self.render_composer(&detail, cx);
        root.child(column().flex_none().gap_2().child(head).children(pushed).child(bar))
            .children(stale)
            .child(div().flex_1().min_h_0().border_t_1().border_color(cx.theme().border).child(body))
            .when_some(composer, |page, composer| page.child(div().flex_none().border_t_1().border_color(cx.theme().border).py_3().child(column().child(composer))))
    }
}

/// Kept for the pages that show a diff's text without its lines.
fn omitted(diff: &PullRequestDiff) -> Vec<super::diff::Withheld> {
    diff.omitted_file_stats.iter().map(|file| super::diff::Withheld { path: file.path.clone(), additions: file.additions as i64, deletions: file.deletions as i64, readable: diff.withheld_files_readable }).collect()
}
