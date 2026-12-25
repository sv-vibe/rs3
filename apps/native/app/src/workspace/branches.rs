//! The branch control: the ref a thread is on or starts from, and the list to pick another.
use super::{GIT, Place, Workspace, call, card, choices::{Asked, Choice, Choices}};
use crate::{live::commands::{Outcome, on_thread}, model::split};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        list::{List, ListState},
        popover::Popover,
        switch::Switch,
        v_flex,
    },
    *,
};
use rs3_core::workspace::{branches::{self, Mode}, git::Term};
use rs3_wire::{
    generated::{VcsListRefsResult as Page, VcsRef},
    methods::{GitPreparePullRequestThread, OrchestrationGetThreadProjection, VcsCreateRef, VcsListRefs, VcsSwitchRef},
};
use serde_json::{Value, json};
use std::time::Duration;

const PAGE: i64 = 100;
const BUSY: &str = "Stop the current turn to switch worktrees.";

#[derive(Clone)]
enum Row {
    Create(String),
    /// Check out a merge request, here or in a new worktree.
    Request { reference: String, in_worktree: bool },
    Ref(VcsRef),
}

pub struct Branches {
    space: Entity<Workspace>,
    key: SharedString,
    /// Drawn as a row of the details card, not in the strip under the message box.
    in_card: bool,
    list: Entity<ListState<Choices>>,
    open: bool,
    query: String,
    rows: Vec<Row>,
    listed_in: String,
    refs: Vec<VcsRef>,
    next: Option<i64>,
    total: i64,
    /// Says what is happening instead of the ref while a switch runs.
    busy: Option<SharedString>,
    term: Term,
    _load: Task<()>,
}

/// The number or address of a merge request in `text`.
pub fn request_reference(text: &str) -> Option<String> {
    let text = text.trim();
    let number = |text: &str| (!text.is_empty() && text.len() < 12 && text.bytes().all(|b| b.is_ascii_digit()) && text.bytes().any(|b| b != b'0')).then(|| text.to_owned());
    if let Some(found) = text.strip_prefix(['#', '!']).and_then(number) {
        return Some(found);
    }
    let is_page = (text.starts_with("https://") || text.starts_with("http://")) && !text.contains(char::is_whitespace);
    let id = ["/merge_requests/", "/pull/", "/pulls/"].iter().find_map(|part| text.split_once(part)).filter(|_| is_page)?.1;
    number(id.split(['/', '?', '#']).next()?).map(|_| text.to_owned())
}

impl Branches {
    pub fn new(space: Entity<Workspace>, key: SharedString, in_card: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let view = cx.weak_entity();
        let ask = move |asked: Asked, window: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| match asked {
                Asked::Search(query) => this.search(query, window, cx),
                Asked::Pick(index) => this.pick(index, window, cx),
                Asked::More => this.load(true, Duration::ZERO, window, cx),
                Asked::Close => this.set_open(false, window, cx),
            });
        };
        let list = Choices::new("Loading refs...", ask, window, cx);
        Self { space, key, in_card, list, open: false, query: String::new(), listed_in: String::new(), rows: vec![], refs: vec![], next: None, total: 0, busy: None, term: rs3_core::workspace::git::term(None), _load: Task::ready(()) }
    }

    fn place(&self, cx: &App) -> Option<Place> {
        self.space.read(cx).place(&self.key, cx)
    }

    /// Whether a pick names the base of a worktree that does not exist yet.
    pub fn picks_base(place: &Place) -> bool {
        place.thread.is_none() && place.mode == Mode::Worktree && place.worktree.is_none()
    }

    fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open = open;
        if open {
            self.query.clear();
            self.refs.clear();
            self.list.update(cx, |list, cx| {
                list.set_query("", window, cx);
                list.focus(window, cx);
            });
            self.fill("Loading refs...", false, window, cx);
            self.load(false, Duration::ZERO, window, cx);
        }
        cx.notify();
    }

    fn search(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.open && query != self.query {
            self.query = query;
            self.rows.clear();
            self.load(false, Duration::from_millis(120), window, cx);
        }
    }

    fn load(&mut self, more: bool, after: Duration, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.place(cx) else { return };
        self.listed_in = place.cwd().to_owned();
        let mut input = json!({ "cwd": place.cwd(), "limit": PAGE, "includeMatchingRemoteRefs": true });
        let query = branches::sanitize(&self.query);
        if !query.is_empty() {
            input["query"] = Value::from(query);
        }
        if let Some(next) = self.next.filter(|_| more) {
            input["cursor"] = next.into();
        }
        let remote = place.remote;
        self._load = cx.spawn_in(window, async move |this, cx| {
            if !after.is_zero() {
                cx.background_executor().timer(after).await;
            }
            let page: Result<Page, String> = call::<VcsListRefs>(&remote, input).await;
            let _ = this.update_in(cx, |this, window, cx| match page {
                Ok(page) => {
                    if !more {
                        this.refs.clear();
                    }
                    this.refs.extend(page.refs);
                    (this.next, this.total) = (page.next_cursor, page.total_count);
                    this.fill("No refs found.", more, window, cx);
                }
                Err(error) => this.fill(error, more, window, cx),
            });
        });
    }

    fn fill(&mut self, empty: impl Into<SharedString>, more: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.place(cx) else { return };
        let is_base = Self::picks_base(&place);
        let typed = branches::sanitize(&self.query);
        let may = place.remote.may(GIT);
        self.rows.clear();
        if let Some(reference) = request_reference(&self.query).filter(|_| may) {
            self.rows.extend([false, true].map(|in_worktree| Row::Request { reference: reference.clone(), in_worktree }));
        } else if !typed.is_empty() && may && !is_base && !self.refs.iter().any(|found| found.name == typed) {
            self.rows.push(Row::Create(typed));
        }
        self.rows.extend(self.refs.iter().cloned().map(Row::Ref));
        let current = self.space.read(cx).draft(&self.key).branch.or(place.branch.clone());
        let root = place.project.workspace_root.clone();
        let term = self.term;
        let choices = self
            .rows
            .iter()
            .map(|row| match row {
                Row::Create(name) => Choice { label: format!("Create new ref \"{name}\"").into(), icon: Some(IconName::Plus), ..Default::default() },
                Row::Request { reference, in_worktree } => {
                    let name = if reference.starts_with("http") { reference.clone() } else { format!("{}{reference}", if term.short == "MR" { "!" } else { "#" }) };
                    Choice {
                        label: format!("Checkout {} {name}", term.long).into(),
                        detail: Some(if *in_worktree { "In a worktree" } else { "In the local checkout" }.into()),
                        icon: Some(IconName::GitPullRequest),
                        ..Default::default()
                    }
                }
                Row::Ref(found) => {
                    let badge = match () {
                        _ if found.current => Some("current"),
                        _ if found.worktree_path.as_ref().is_some_and(|path| *path != root) => Some("worktree"),
                        _ if found.is_remote == Some(true) => Some("remote"),
                        _ if found.is_default => Some("default"),
                        _ => None,
                    };
                    let checked = if is_base { current.as_ref() == Some(&found.name) } else { found.current };
                    Choice { label: found.name.clone().into(), badge: badge.map(Into::into), icon: Some(IconName::GitBranch), checked, disabled: !is_base && !may, ..Default::default() }
                }
            })
            .collect();
        let has_more = self.next.is_some();
        if more {
            self.list.update(cx, |list, _| list.delegate_mut().rows = choices);
        } else {
            Choices::show(&self.list, choices, empty.into(), !self.query.is_empty(), window, cx);
        }
        self.list.update(cx, |list, cx| {
            list.delegate_mut().has_more = has_more;
            cx.notify();
        });
        cx.notify();
    }

    fn pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(row), Some(place)) = (self.rows.get(index).cloned(), self.place(cx)) else { return };
        if self.busy.is_some() {
            return;
        }
        self.set_open(false, window, cx);
        if self.listed_in != place.cwd() {
            return self.space.update(cx, |space, cx| space.fail("The workspace changed", "Reopen the branch picker.", cx));
        }
        match row {
            Row::Ref(found) if Self::picks_base(&place) => {
                let (name, is_remote) = (found.name, found.is_remote == Some(true));
                self.space.update(cx, |space, cx| space.plan(&self.key, |draft| (draft.branch, draft.is_remote) = (Some(name), Some(is_remote)), cx));
            }
            Row::Ref(found) => self.switch(place, found, cx),
            Row::Create(name) => {
                let input = json!({ "cwd": place.cwd(), "refName": name, "switchRef": true });
                self.work(format!("Creating {name}..."), "Failed to create and switch ref.", place.clone(), cx, async move {
                    let made = call::<VcsCreateRef>(&place.remote, input).await?;
                    Ok((Some(made.ref_name), place.worktree))
                });
            }
            Row::Request { reference, in_worktree } => {
                if (in_worktree || place.worktree.is_some()) && place.thread.as_ref().is_some_and(|thread| thread.active_run_id.is_some()) {
                    self.space.update(cx, |space, cx| space.fail("Failed to prepare the checkout", BUSY, cx));
                    return;
                }
                let thread = place.thread.as_ref().map(|thread| thread.id.clone());
                let mut input = json!({ "cwd": place.project.workspace_root, "reference": reference, "mode": if in_worktree { "worktree" } else { "local" } });
                if let Some(thread) = thread {
                    input["threadId"] = thread.into();
                }
                let label = if in_worktree { "Preparing worktree..." } else { "Preparing local..." };
                self.work(label.into(), "Failed to prepare the checkout", place.clone(), cx, async move {
                    let ready = call::<GitPreparePullRequestThread>(&place.remote, input).await?;
                    Ok((Some(ready.branch), ready.worktree_path))
                });
            }
        }
    }

    /// Moves to a ref: into the worktree that holds it, or by checking it out.
    fn switch(&mut self, place: Place, found: VcsRef, cx: &mut Context<Self>) {
        let root = place.project.workspace_root.clone();
        self.work(format!("Switching to {}...", found.name), "Failed to switch ref.", place.clone(), cx, async move {
            let claimed = found.worktree_path.clone();
            if let Some(path) = &claimed {
                // Listed refs can be older than a checkout made elsewhere.
                let input = json!({ "cwd": path, "query": found.name, "refKind": "local", "limit": 100 });
                let page = call::<VcsListRefs>(&place.remote, input).await?;
                if !page.refs.iter().any(|now| now.name == found.name && now.is_remote != Some(true) && now.current) {
                    return Err("The checkout changed. Reopen the branch picker.".into());
                }
            }
            let target = branches::selection_target(&root, None, place.worktree.as_deref(), claimed.as_deref(), found.is_default);
            if !target.stays && place.thread.as_ref().is_some_and(|thread| thread.active_run_id.is_some()) {
                return Err(BUSY.into());
            }
            if target.reuses {
                return Ok((Some(found.name), target.worktree));
            }
            let switched = call::<VcsSwitchRef>(&place.remote, json!({ "cwd": target.checkout, "refName": found.name })).await?;
            Ok((switched.ref_name.or(Some(found.name)), target.worktree))
        });
    }

    /// Runs a change of ref and then records where the thread works.
    fn work(&mut self, label: String, failure: &'static str, place: Place, cx: &mut Context<Self>, work: impl Future<Output = Result<(Option<String>, Option<String>), String>> + 'static) {
        self.busy = Some(label.into());
        cx.notify();
        let (space, key) = (self.space.clone(), self.key.clone());
        cx.spawn(async move |this, cx| {
            let mut result = work.await;
            if let (Ok((_, worktree)), Some(thread)) = (&result, &place.thread)
                && *worktree != place.worktree
                && let Err(error) = detach(&place, &thread.id).await
            {
                result = Err(error);
            }
            space.update(cx, |space, cx| {
                match result {
                    Err(error) => space.fail(failure, error, cx),
                    Ok((branch, worktree)) if place.thread.is_some() => space.record(&place, json!({ "branch": branch, "worktreePath": worktree }), cx),
                    Ok((branch, worktree)) => space.plan(&key, |draft| {
                        draft.mode = Some(branches::mode_after_branch(worktree.as_deref(), draft.worktree.as_deref(), place.mode));
                        (draft.branch, draft.worktree, draft.is_remote) = (branch, worktree, Some(false));
                    }, cx),
                }
                space.folder(&place.remote, place.cwd(), cx).update(cx, |folder, cx| folder.refresh(cx));
            });
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                cx.notify();
            });
        })
        .detach();
    }
}

/// Lets go of the thread's agent, which holds on to the folder it started in.
async fn detach(place: &Place, thread: &str) -> Result<(), String> {
    let held = call::<OrchestrationGetThreadProjection>(&place.remote, json!({ "threadId": thread, "fields": ["providerSessions"] })).await?;
    for session in held.provider_sessions {
        let command = on_thread("provider-session.detach", split(&place.key).1, json!({ "providerSessionId": session.id, "reason": "client-requested" }));
        match place.remote.dispatch(command).await {
            Outcome::Done => {}
            Outcome::Refused(reason) => return Err(reason),
            _ => return Err("The connection dropped before the agent detached. Check the workspace before trying again.".into()),
        }
    }
    Ok(())
}

impl Render for Branches {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(place) = self.place(cx) else { return div().into_any_element() };
        let muted = cx.theme().muted_foreground;
        let status = self.space.update(cx, |space, cx| space.folder(&place.remote, place.cwd(), cx)).read(cx).status.clone();
        self.term = rs3_core::workspace::git::term(status.as_ref());
        if status.as_ref().is_some_and(|status| !status.is_repo) {
            return div().into_any_element();
        }
        let is_base = Self::picks_base(&place);
        let space = self.space.read(cx);
        let (draft, from_origin) = (space.draft(&self.key), space.starts_from_origin(&place));
        let on = status.as_ref().and_then(|status| status.ref_name.clone());
        let branch = if is_base { draft.branch.clone().or(on) } else { on.or(place.branch.clone()) };
        let label = match &self.busy {
            Some(busy) => busy.clone(),
            None => branches::trigger_label(place.worktree.as_deref(), place.mode, branch.as_deref(), draft.is_remote.or(Some(false)), from_origin && is_base).into(),
        };
        let trigger = if self.in_card {
            let counts = status.as_ref().map(|status| [(status.ahead_count, "↑"), (status.behind_count, "↓")]).into_iter().flatten().filter(|(count, _)| *count > 0);
            let counts: String = counts.map(|(count, sign)| format!("  {sign}{count}")).collect();
            card::button("branch", IconName::GitBranch, format!("{label}{counts}"), true, cx)
        } else {
            super::bar::chip("branch", IconName::GitBranch, label.clone(), cx)
        };
        let trigger = trigger.accessibility_label(format!("Branch: {label}")).disabled(self.busy.is_some());
        let origin = is_base.then(|| {
            let (space, key) = (self.space.clone(), self.key.clone());
            h_flex()
                .id("origin")
                .justify_between()
                .px_2()
                .py_1()
                .text_sm()
                .child("Start from remote")
                .child(Switch::new("from-origin").accessibility_label("Start from remote").tooltip("Fetches the branch first, so the worktree starts from its newest commit").checked(from_origin).on_change(move |on: &bool, _, cx| {
                    space.update(cx, |space, cx| space.plan(&key, |draft| draft.from_origin = Some(*on), cx));
                }))
        });
        let shown = self.refs.len() as i64;
        let count = (shown > 0 && self.total > shown).then(|| div().px_2().text_xs().text_color(muted).child(format!("Showing {shown} of {} refs", self.total)));
        let copy = branch.map(|branch| {
            Button::new("copy-branch").ghost().xsmall().icon(IconName::Copy).label("Copy branch name").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(branch.clone())))
        });
        let list = self.list.clone();
        let (view, focus) = (cx.entity(), self.list.focus_handle(cx));
        Popover::new("branch-picker")
            .anchor(if self.in_card { Anchor::TopRight } else { Anchor::BottomRight })
            .trigger(trigger)
            .track_focus(&focus)
            .open(self.open)
            .on_open_change(move |open, window, cx| view.update(cx, |this, cx| if *open != this.open { this.set_open(*open, window, cx) }))
            .p_1()
            .child(v_flex().w(px(340.)).gap_1().child(div().h(px(300.)).child(List::new(&list).search_placeholder("Search refs..."))).children(count).children(origin).children(copy))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::request_reference;

    #[test]
    fn a_number_or_page_names_a_merge_request() {
        for (text, found) in [("!12", Some("12")), (" #7 ", Some("7")), ("12", None), ("#0", None), ("https://git.example/a/b/-/merge_requests/9/diffs", Some("https://git.example/a/b/-/merge_requests/9/diffs")), ("https://git.example/a/b", None), ("fix/merge_requests/9", None)] {
            assert_eq!(request_reference(text).as_deref(), found, "{text}");
        }
    }
}
