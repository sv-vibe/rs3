//! What a merge request is and what can be done with it as a whole.
use super::{CONFIRM_LIMIT, Editing, Request};
use crate::forge::{
    api::{ask, command},
    prose,
    widgets::{ago, avatar, chip, green, login, plural, stat, state, told, violet},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        input::Textarea,
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::forge::{
    actions::{self, Primary, can, merge_methods},
    talk,
};
use rs3_wire::{
    generated::{PullRequestAction as Action, PullRequestDetail as Detail, PullRequestMergeMethod as Method, PullRequestReviewVerdict as Verdict, PullRequestState as State},
    methods::{GitPreparePullRequestThread, PullRequestsRunAction, PullRequestsSubmitReview},
};
use serde_json::json;

fn method_label(method: &Method) -> &'static str {
    match method {
        Method::Squash => "Squash and merge",
        Method::Rebase => "Rebase and merge",
        Method::FastForward => "Fast-forward merge",
        _ => "Merge",
    }
}

/// What the page asks before it acts, on the button that was pressed.
fn question(action: &Action) -> Option<&'static str> {
    match action {
        Action::Merge => Some("Confirm merge?"),
        Action::Close => Some("Confirm close?"),
        Action::EnableAutoMerge => Some("Confirm auto-merge?"),
        Action::Revert => Some("Confirm revert?"),
        _ => None,
    }
}

impl Request {
    fn method(&self, detail: &Detail) -> Option<Method> {
        let methods = merge_methods(detail);
        self.method.clone().filter(|method| methods.contains(method)).or_else(|| methods.first().cloned())
    }

    pub(super) fn unconfirm(&mut self, cx: &mut Context<Self>) {
        (self.confirming, self.release) = (None, None);
        cx.notify();
    }

    pub(super) fn reviewed_head(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        if self.commit.is_some() && self.commit != self.head {
            told("Review the latest commit", "Choose All changes in Code before continuing.", true, window, cx);
            return None;
        }
        if let Some(head) = &self.head
            && !head.is_empty() && !self.detail.is_loading && self.detail.error.is_none()
            && self.detail.value.as_ref().and_then(|detail| detail.head_sha.as_ref()) == Some(head)
        {
            return Some(head.clone());
        }
        told("Check the latest commit", "Load the new commits and review them before continuing.", true, window, cx);
        None
    }

    /// Asks on the button first if the action is one that asks. `approve` stands for an approval.
    fn press(&mut self, action: Action, approve: bool, window: &mut Window, cx: &mut Context<Self>) {
        let asks = approve || question(&action).is_some();
        if asks && self.confirming != Some((action.clone(), approve)) {
            self.confirming = Some((action, approve));
            self.release = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(CONFIRM_LIMIT).await;
                let _ = this.update(cx, |this, cx| this.unconfirm(cx));
            }));
            return cx.notify();
        }
        self.unconfirm(cx);
        if approve {
            if !self.detail.value.as_ref().is_some_and(|detail| self.approval(detail) == Some(false)) { return; }
            let Some(head) = self.reviewed_head(window, cx) else { return };
            let input = json!({ "verdict": "approve", "body": "", "comments": [], "expectedHeadSha": head });
            return self.write::<PullRequestsSubmitReview>("approve", "The review could not be submitted", input, |_, window, cx| told("Review submitted", "", false, window, cx), window, cx);
        }
        self.act(action, window, cx);
    }

    pub(super) fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail.value else { return };
        if !can(detail, &action) { return; }
        let mut input = json!({ "action": action, "replyWithSummary": true });
        if matches!(action, Action::Merge | Action::EnableAutoMerge) {
            input["mergeMethod"] = json!(self.method(detail));
        }
        // What was read is what gets merged, not what someone pushed meanwhile.
        if matches!(action, Action::Merge | Action::EnableAutoMerge | Action::UpdateBranch) {
            let Some(head) = self.reviewed_head(window, cx) else { return };
            input["expectedHeadSha"] = head.clone().into();
        }
        if action == Action::UpdateBranch {
            input["updateMethod"] = json!(actions::update_methods(detail).first());
        }
        let done = match &action {
            Action::Merge => "Merge request merged",
            Action::Close => "Merge request closed",
            Action::Reopen => "Merge request reopened",
            Action::Ready => "Ready for review",
            Action::Draft => "Converted to draft",
            Action::EnableAutoMerge => "Auto-merge enabled",
            Action::DisableAutoMerge => "Auto-merge disabled",
            Action::DeleteBranch => "Branch deleted",
            Action::Revert => "Revert opened",
            _ => "Done",
        };
        self.write::<PullRequestsRunAction>(action.as_str().to_owned(), "The action could not be completed", input, move |_, window, cx| told(done, "", false, window, cx), window, cx);
    }

    /// Says that the page is behind what was pushed.
    pub(super) fn render_pushed(&self, detail: &Detail, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (read, now) = (self.head.as_ref()?, detail.head_sha.as_ref()?);
        (read != now && detail.state == State::Open).then(|| {
            let text = if !self.pending.is_empty() || matches!(self.editing, Some((Editing::Lines(_), _))) {
                "New commits were pushed. Discard pending line comments before loading them.".to_owned()
            } else { format!("New commits were pushed. You reviewed {}. Load new commits before merging or submitting.", &read[..read.len().min(7)]) };
            h_flex()
                .id("pushed")
                .role(Role::Status)
                .aria_label(text.clone())
                .gap_3()
                .px_3()
                .py_2()
                .rounded(px(10.))
                .border_1()
                .border_color(cx.theme().border)
                .text_sm()
                .child(div().flex_1().min_w_0().child(text))
                .child(Button::new("load-new").outline().small().label("Load new commits").disabled(!self.pending.is_empty() || matches!(self.editing, Some((Editing::Lines(_), _)))).on_click(cx.listener(|this, _, _, cx| this.load_new_head(cx))))
        })
    }

    fn confirmable(&self, id: &'static str, label: impl Into<SharedString>, action: Action, approve: bool, cx: &mut Context<Self>) -> Div {
        let asking = self.confirming == Some((action.clone(), approve));
        let text = if asking { if approve { "Confirm approve?" } else { question(&action).unwrap_or_default() }.into() } else { label.into() };
        let name = if approve { "approve" } else { action.as_str() };
        let button = Button::new(id).small().loading(self.is_busy(name)).disabled(self.busy.is_some()).label(text);
        let button = match (asking, &action) {
            (true, Action::Close | Action::Revert) => button.danger(),
            (true, _) => button.primary(),
            (false, Action::Merge | Action::EnableAutoMerge) if !approve => button.primary(),
            _ => button.outline(),
        };
        // Anywhere else lets go of the question.
        div().when(asking, |wrap| wrap.on_mouse_down_out(cx.listener(|this, _, _, cx| this.unconfirm(cx)))).child(button.on_click(cx.listener(move |this, _, window, cx| this.press(action.clone(), approve, window, cx))))
    }

    fn render_primary(&self, detail: &Detail, cx: &mut Context<Self>) -> Option<AnyElement> {
        let badge = |icon: IconName, label: &'static str, tone: Hsla| h_flex().gap_1().h(px(28.)).text_sm().text_color(tone).child(Icon::new(icon).size_4()).child(label).into_any_element();
        let with_methods = |action: Action, id: &'static str, label: &'static str, cx: &mut Context<Self>| {
            let methods = merge_methods(detail);
            let (page, now) = (cx.entity(), self.method(detail));
            h_flex()
                .gap(px(1.))
                .child(self.confirmable(id, label, action, false, cx))
                .when(methods.len() > 1, |row| {
                    row.child(Button::new("merge-method").outline().small().icon(IconName::ChevronDown).accessibility_label("Merge method").tooltip("Merge method").dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                        methods.iter().fold(menu, |menu, method| {
                            let (page, method) = (page.clone(), method.clone());
                            menu.item(PopupMenuItem::new(method_label(&method)).checked(now.as_ref() == Some(&method)).on_click(move |_, _, cx| page.update(cx, |page, cx| {
                                page.method = Some(method.clone());
                                page.unconfirm(cx);
                            })))
                        })
                    }))
                })
                .into_any_element()
        };
        Some(match actions::primary(detail)? {
            Primary::Merged => badge(IconName::GitMerge, "Merged", violet(cx)),
            Primary::Closed => badge(IconName::GitPullRequestClosed, "Closed", cx.theme().danger),
            Primary::Resolve => Button::new("resolve").primary().small().label("Resolve conflicts").tooltip("Start a thread that resolves the conflicts").on_click(cx.listener(|this, _, _, cx| this.resolve_conflicts(cx))).into_any_element(),
            Primary::Ready => self.confirmable("ready", "Ready for review", Action::Ready, false, cx).into_any_element(),
            Primary::AutoMergeArmed => badge(IconName::Check, "Auto-merge enabled", green(cx)),
            Primary::EnableAutoMerge => with_methods(Action::EnableAutoMerge, "auto-merge", "Auto-merge", cx),
            Primary::Merge => with_methods(Action::Merge, "merge", self.method(detail).as_ref().map_or("Merge", method_label), cx),
        })
    }

    /// Whether the viewer can approve, and whether they already did.
    fn approval(&self, detail: &Detail) -> Option<bool> {
        let viewer = detail.viewer.as_ref()?.to_lowercase();
        let own = |name: &str| name.to_lowercase() == viewer;
        let offered = detail.state == State::Open && !detail.is_draft && detail.capabilities.review.verdicts.contains(&Verdict::Approve) && detail.viewer_permissions.verdicts.contains(&Verdict::Approve) && !detail.author.as_ref().is_some_and(|author| own(&author.login));
        // Without every review, an approval would read as missing.
        let activity = self.activity.value.as_ref().filter(|activity| !activity.comments_truncated || activity.current_approvers.is_some())?;
        offered.then(|| talk::reviews(activity).iter().any(|review| review.state == "APPROVED" && !review.is_outdated && review.author.as_ref().is_some_and(|author| own(&author.login))))
    }

    fn render_menu(&self, detail: &Detail, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (page, detail) = (cx.entity(), detail.clone());
        let shown = self.model.read(cx);
        let threads: Vec<(SharedString, SharedString)> = shown.threads.iter().filter(|thread| crate::model::split(&thread.id).0 == self.target.environment.as_ref()).take(40).map(|thread| (thread.id.clone(), thread.title.clone())).collect();
        let linked: Vec<String> = self.threads.iter().map(|thread| thread.id.clone()).collect();
        Button::new("actions").ghost().small().icon(IconName::Ellipsis).accessibility_label("More actions").tooltip("More actions").dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
            let item = |label: &'static str, run: fn(&mut Request, &mut Window, &mut Context<Request>)| {
                let page = page.clone();
                PopupMenuItem::new(label).on_click(move |_, window, cx| page.update(cx, |page, cx| run(page, window, cx)))
            };
            let (links, threads, linked) = (page.clone(), threads.clone(), linked.clone());
            let menu = menu
                .item(item("Refresh", |page, _, cx| page.refresh(cx)))
                .submenu("Link to thread", window, cx, move |menu, _, _| {
                    threads.iter().fold(menu.max_h(px(360.)).max_w(px(320.)).scrollable(true), |menu, (id, title)| {
                        let (page, id) = (links.clone(), id.clone());
                        let on = linked.iter().any(|held| *held == crate::model::split(&id).1);
                        menu.item(PopupMenuItem::new(title.clone()).checked(on).on_click(move |_, window, cx| page.update(cx, |page, cx| page.link(&id, !on, window, cx))))
                    })
                })
                .separator()
                .item(item("Ask a question", |page, _, cx| page.ask_about(cx)))
                .item(item("Explain this MR", |page, window, cx| page.explain(window, cx)))
                .item(item("Fix findings in a thread", |page, window, cx| page.fix_findings(window, cx)))
                .separator();
            let menu = check_out(menu, &page, window, cx);
            let actions: [(Action, &'static str, fn(&mut Request, &mut Window, &mut Context<Request>)); 9] = [
                (Action::Ready, "Ready for review", |page, window, cx| page.act(Action::Ready, window, cx)),
                (Action::Draft, "Convert to draft", |page, window, cx| page.act(Action::Draft, window, cx)),
                (Action::Merge, "Merge now…", |page, window, cx| page.confirm(Action::Merge, "Merge this merge request?", "Merge", ButtonVariant::Primary, window, cx)),
                (Action::EnableAutoMerge, "Enable auto-merge", |page, window, cx| page.confirm(Action::EnableAutoMerge, "Merge this once its checks pass?", "Enable auto-merge", ButtonVariant::Primary, window, cx)),
                (Action::DisableAutoMerge, "Disable auto-merge", |page, window, cx| page.act(Action::DisableAutoMerge, window, cx)),
                (Action::UpdateBranch, "Update branch", |page, window, cx| page.act(Action::UpdateBranch, window, cx)),
                (Action::Close, "Close merge request…", |page, window, cx| page.confirm(Action::Close, "Close this merge request?", "Close", ButtonVariant::Danger, window, cx)),
                (Action::Reopen, "Reopen merge request", |page, window, cx| page.act(Action::Reopen, window, cx)),
                (Action::Revert, "Revert changes…", |page, window, cx| page.confirm(Action::Revert, "Open a merge request that reverts this one?", "Revert", ButtonVariant::Danger, window, cx)),
            ];
            let menu = actions.into_iter().filter(|(action, ..)| can(&detail, action)).fold(menu.separator(), |menu, (_, label, run)| menu.item(item(label, run)));
            let menu = menu.when(can(&detail, &Action::DeleteBranch), |menu| {
                let page = page.clone();
                menu.item(PopupMenuItem::new("Delete branch…").danger().on_click(move |_, window, cx| page.update(cx, |page, cx| page.confirm(Action::DeleteBranch, "Delete this branch?", "Delete branch", ButtonVariant::Danger, window, cx))))
            });
            let (url, link, number) = (detail.url.clone(), detail.url.clone(), detail.number);
            menu.separator()
                .item(PopupMenuItem::new("Open on GitLab").on_click(move |_, _, cx| prose::open(&url, cx)))
                .item(PopupMenuItem::new("Copy link").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(link.clone()))))
                .item(PopupMenuItem::new("Copy MR number").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(format!("!{number}")))))
        })
    }

    fn confirm(&mut self, action: Action, title: &'static str, ok: &'static str, variant: ButtonVariant, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail.value else { return };
        let text = if action == Action::DeleteBranch {
            let repo = detail.head_repository_name_with_owner.as_ref().and_then(Option::as_ref).unwrap_or(&detail.repository);
            format!("This deletes {} from {repo}. Local branches and worktrees are not changed.", detail.head_branch)
        } else { format!("!{} {}", detail.number, detail.title) };
        let page = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (page, action) = (page.clone(), action.clone());
            dialog.title(title).description(text.clone()).ok_text(ok).ok_variant(variant).show_cancel(true).on_ok(move |_, window, cx| {
                page.update(cx, |page, cx| page.act(action.clone(), window, cx));
                true
            })
        });
    }

    pub(super) fn link(&mut self, thread: &str, link: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail.value else { return };
        let target = json!({ "host": self.target.host, "repository": self.target.repository, "number": self.target.number });
        let more = if link { crate::forge::api::merge(target, json!({ "url": detail.url, "source": "manual" })) } else { target };
        let kind = if link { "thread.pull-request.link" } else { "thread.pull-request.unlink" };
        let answer = command(&self.live, &self.target.environment, crate::live::on_thread(kind, crate::model::split(thread).1, more), cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| match answer {
                Ok(()) => this.load(cx),
                Err(error) => told("The thread could not be linked", error, true, window, cx),
            });
        })
        .detach();
    }

    pub(super) fn checkout(&mut self, mode: &'static str, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() { return; }
        let Some(detail) = &self.detail.value else { return };
        let Some(remote) = self.live.read(cx).remote(&self.project()) else { return };
        let Some(selection) = remote.defaults(&self.target.project).0 else {
            return told("Could not open a thread for the checkout", "Choose a default model first.", true, window, cx);
        };
        let id = crate::live::new_id();
        let target = self.target.clone();
        let url = detail.url.clone();
        let title = format!("!{} {}", detail.number, detail.title);
        let runtime = remote.setting(&target.project, "defaultRuntimeMode");
        let input = json!({ "cwd": detail.workspace_root, "reference": url, "mode": mode, "threadId": id });
        self.busy = Some("checkout".into());
        let answer = ask::<GitPreparePullRequestThread>(&self.live, &target.environment, input, cx);
        told("Preparing the merge request checkout…", detail.head_branch.clone(), false, window, cx);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let Ok(Some(created)) = this.update_in(cx, |page, window, cx| {
                page.busy = None;
                cx.notify();
                let done = match answer {
                    Ok(done) => done,
                    Err(error) => {
                        told("Could not prepare the merge request checkout", error, true, window, cx);
                        return None;
                    }
                };
                if done.pull_request.number != target.number || done.pull_request.url != url || done.is_on_pull_request_head == Some(false) || (mode == "worktree" && done.worktree_path.is_none()) {
                    told("Check the checkout", "The checkout does not match the merge request head. No thread was opened.", true, window, cx);
                    return None;
                }
                let more = json!({
                    "projectId": target.project, "title": title, "modelSelection": selection,
                    "runtimeMode": runtime.as_str().unwrap_or("full-access"), "interactionMode": "default",
                    "createdBy": "user", "creationSource": "web", "branch": done.branch, "worktreePath": done.worktree_path,
                    "reviewPullRequest": { "host": target.host, "repository": target.repository, "number": target.number, "url": url }
                });
                page.busy = Some("checkout".into());
                Some(command(&page.live, &target.environment, crate::live::on_thread("thread.create", &id, more), cx))
            }) else { return };
            let result = created.await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.busy = None;
                cx.notify();
                match result {
                    Ok(()) => cx.emit(super::Event::Prepared { thread: format!("{}/{}", target.environment, id).into(), text }),
                    Err(error) => told("Could not open a thread for the checkout", error, true, window, cx),
                }
            });
        }).detach();
    }

    pub(super) fn can_edit(detail: &Detail) -> bool {
        detail.capabilities.edit.as_ref().is_some_and(|edit| edit.change_request) && detail.viewer_permissions.edit_change_request != Some(false)
    }

    pub(super) fn render_head(&mut self, detail: &Detail, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let faint = colors.muted_foreground;
        let (icon, tone, label) = state(&detail.state, detail.is_draft, Some(&detail.mergeability), cx);
        let title = match self.editing.clone() {
            Some((Editing::Title, input)) => h_flex()
                .w_full()
                .gap_2()
                .child(div().flex_1().child(Textarea::new(&input).aria_label("Title")))
                .child(Button::new("cancel-title").ghost().small().label("Cancel").on_click(cx.listener(|this, _, _, cx| this.stop_editing(cx))))
                .child(Button::new("save-title").primary().small().label("Save").loading(self.is_busy("title")).on_click(cx.listener(|this, _, window, cx| this.save(window, cx))))
                .into_any_element(),
            _ => {
                let old = detail.title.clone();
                h_flex()
                    .w_full()
                    .items_start()
                    .gap_2()
                    .child(div().id("title").role(Role::Heading).aria_level(2).aria_label(detail.title.clone()).min_w_0().text_lg().line_height(px(26.)).font_weight(FontWeight::SEMIBOLD).child(detail.title.clone()))
                    .when(Self::can_edit(detail), |row| row.child(Button::new("edit-title").ghost().xsmall().icon(IconName::Pencil).accessibility_label("Edit title").tooltip("Edit title").on_click(cx.listener(move |this, _, window, cx| this.edit(Editing::Title, &old, window, cx)))))
                    .into_any_element()
            }
        };
        let branch = |id: &'static str, name: &str, said: &'static str| {
            let copied = name.to_owned();
            Button::new(id).ghost().xsmall().max_w(px(260.)).label(name.to_owned()).accessibility_label(format!("Copy {said} {name}")).tooltip(format!("Copy {said}")).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone())))
        };
        let author = login(detail.author.as_ref());
        let meta = h_flex()
            .flex_wrap()
            .gap(px(6.))
            .text_xs()
            .text_color(faint)
            .child(Icon::new(icon).size(px(14.)).text_color(tone))
            .child(div().text_color(tone).font_weight(FontWeight::MEDIUM).child(label))
            .child("·")
            .child(avatar(&author, cx))
            .child(author)
            .child("·")
            .child(format!("updated {}", ago(&detail.updated_at)))
            .child("·")
            .child(branch("base", &detail.base_branch, "base branch"))
            .child("←")
            .child(branch("head", &detail.head_branch, "head branch"))
            .when(detail.changed_files > 0, |row| row.child("·").child(plural(detail.changed_files as usize, "file")))
            .children(stat(detail.additions, detail.deletions, cx))
            .children(detail.behind_by.filter(|behind| *behind > 0).map(|behind| chip(&format!("{behind} behind"), None, cx)));
        let approval = self.approval(detail).map(|approved| {
            if approved {
                h_flex().gap_1().text_sm().text_color(green(cx)).child(Icon::new(IconName::CircleCheck).size_4()).child("You approved").into_any_element()
            } else if self.reviewing || !self.pending.is_empty() || !self.review.read(cx).value().trim().is_empty() {
                Button::new("finish").outline().small().label("Finish review").on_click(cx.listener(|this, _, window, cx| {
                    this.reviewing = true;
                    this.review.focus_handle(cx).focus(window, cx);
                    cx.notify();
                }))
                .into_any_element()
            } else {
                self.confirmable("approve", "Approve", Action::Other("approve".into()), true, cx).into_any_element()
            }
        });
        let primary = self.render_primary(detail, cx);
        let refresh = Button::new("refresh").ghost().small().icon(IconName::RefreshCw).loading(self.detail.is_loading || self.activity.is_loading).accessibility_label("Refresh").tooltip("Refresh").on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
        v_flex().w_full().gap_2().child(h_flex().w_full().items_start().gap_2().child(div().flex_1().min_w_0().child(title)).child(refresh).child(self.render_menu(detail, cx)).children(approval).children(primary)).child(meta)
    }
}

fn check_out(menu: PopupMenu, page: &Entity<Request>, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let page = page.clone();
    menu.submenu("Check out", window, cx, move |menu, _, _| {
        let item = |label: &'static str, mode: &'static str| {
            let page = page.clone();
            PopupMenuItem::new(label).on_click(move |_, window, cx| page.update(cx, |page, cx| page.checkout(mode, String::new(), window, cx)))
        };
        menu.item(item("In a separate worktree", "worktree")).item(item("In this repository", "local"))
    })
}
