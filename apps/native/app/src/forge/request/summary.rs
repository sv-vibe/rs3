//! What a merge request says, who looks at it, and what was said about it.
use super::{Editing, Request};
use crate::forge::{
    Event,
    prose,
    widgets::{Choice, ago, amber, avatar, check, chip, empty, failure, green, label, login, muted, person, plural, reactions, stat},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        popover::Popover,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::forge::{
    actions::summarize_checks,
    talk::{self, Item},
};
use rs3_wire::{
    generated::{IssueActor as Actor, IssueReaction as Reaction, PullRequestCheckStatus as Status, PullRequestComment as Comment, PullRequestCommentKind as Kind, PullRequestDetail as Detail, PullRequestReviewDecision as Decision},
    methods::*,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

impl Request {
    /// The merge request's comments and threads that the filters let through, oldest first.
    fn conversation(&self, detail: &Detail) -> (Vec<Item>, usize) {
        let all = self.activity.value.as_ref().map(talk::conversation).unwrap_or_default();
        let count = all.len();
        let kept = talk::filter(all, self.filter, &detail.provider);
        let hidden = count - kept.len();
        (kept, hidden)
    }

    fn react(&mut self, subject: Option<String>, content: &'static str, reacted: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Shown at once; the page is read again when the server has it.
        if let Some(activity) = &mut self.activity.value {
            let own = |held: &mut Option<Vec<Reaction>>| {
                let held = held.get_or_insert_default();
                match held.iter_mut().find(|reaction| reaction.content.as_str() == content) {
                    Some(reaction) => (reaction.count, reaction.viewer_has_reacted) = (reaction.count + if reacted { 1 } else { -1 }, reacted),
                    None => held.push(Reaction { actors: vec![], content: content.into(), count: 1, viewer_has_reacted: true }),
                }
                held.retain(|reaction| reaction.count > 0);
            };
            match &subject {
                None => own(&mut activity.reactions),
                Some(id) => {
                    activity.comments.iter_mut().filter(|comment| comment.id == *id).for_each(|comment| own(&mut comment.reactions));
                    activity.review_threads.iter_mut().flat_map(|thread| &mut thread.comments).filter(|comment| comment.id == *id).for_each(|comment| own(&mut comment.reactions));
                    activity.overview_threads.iter_mut().flatten().flat_map(|thread| &mut thread.comments).filter(|comment| comment.id == *id).for_each(|comment| own(&mut comment.reactions));
                }
            }
        }
        let mut input = json!({ "content": content, "reacted": reacted });
        if let Some(subject) = subject {
            input["subjectId"] = subject.into();
        }
        self.write::<PullRequestsSetReaction>("reaction", "The reaction could not be saved", input, |_, _, _| {}, window, cx);
    }

    fn reaction_bar(&self, id: String, subject: Option<String>, given: &[Reaction], can: bool, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let page = cx.entity();
        reactions(id, given, can, move |content, reacted, window, cx| page.update(cx, |page, cx| page.react(subject.clone(), content, reacted, window, cx)), cx)
    }

    fn open_reviewers(&mut self, cx: &mut Context<Self>) {
        self.asked = BTreeSet::new();
        self.reviewers.update(cx, |picker, _| picker.chosen.clear());
        self.read::<PullRequestsReviewerCandidates>(|this, answer, cx| match answer {
            Ok(list) => {
                this.asked = list.candidates.iter().filter(|person| person.is_requested).map(|person| person.id.clone().into()).collect();
                let choices = list.candidates.into_iter().map(|person| Choice { id: person.id.into(), label: person.login.into(), detail: person.name.unwrap_or_default().into(), color: None }).collect();
                this.reviewers.update(cx, |picker, cx| {
                    picker.chosen = this.asked.clone();
                    picker.offer(choices, cx);
                });
            }
            Err(error) => this.reviewers.update(cx, |picker, cx| picker.say(error, cx)),
        }, cx);
    }

    /// Asks for and withdraws reviews, once the picker closes.
    fn close_reviewers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.asked.clone();
        let now = self.reviewers.read(cx).chosen.clone();
        self.change_set::<PullRequestsRequestReviewers>("reviewers", "The reviewers could not be changed", before, now, |people, on| json!({ "requested": on, "reviewers": people.iter().map(|id| json!({ "kind": "user", "id": id.as_ref() })).collect::<Vec<_>>() }), window, cx);
    }

    fn change_set<M>(&mut self, name: &'static str, failed: &'static str, before: BTreeSet<SharedString>, now: BTreeSet<SharedString>, input: fn(&[SharedString], bool) -> Value, window: &mut Window, cx: &mut Context<Self>)
    where
        M: rs3_wire::Rpc + 'static,
        M::Input: serde::de::DeserializeOwned + Send + Sync,
        M::Output: Send,
        M::Error: Send + serde::Serialize,
    {
        if self.busy.is_some() { return; }
        let (added, removed): (Vec<_>, Vec<_>) = (now.difference(&before).cloned().collect(), before.difference(&now).cloned().collect());
        let batches = added.chunks(25).map(|names| input(names, true)).chain(removed.chunks(25).map(|names| input(names, false)));
        let answers: Vec<_> = batches.map(|input| self.ask::<M>(input, cx)).collect();
        if answers.is_empty() {
            return;
        }
        self.busy = Some(name.into());
        cx.spawn_in(window, async move |this, cx| {
            let answers = futures::future::join_all(answers).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                if let Some(error) = answers.into_iter().find_map(Result::err) {
                    super::told(failed, error, true, window, cx);
                }
                this.load(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn open_labels(&mut self, detail: &Detail, cx: &mut Context<Self>) {
        let now: BTreeSet<SharedString> = detail.labels.iter().map(|label| label.name.clone().into()).collect();
        self.labels.update(cx, |picker, _| picker.chosen = now);
        self.read::<PullRequestsLabelCandidates>(|this, answer, cx| this.labels.update(cx, |picker, cx| match answer {
            Ok(list) => picker.offer(list.candidates.into_iter().map(|label| Choice { id: label.name.clone().into(), label: label.name.into(), detail: label.description.unwrap_or_default().into(), color: label.color }).collect(), cx),
            Err(error) => picker.say(error, cx),
        }), cx);
    }

    fn render_people(&self, detail: &Detail, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let activity = self.activity.value.as_ref();
        let people: Vec<Actor> = activity.and_then(|activity| activity.reviewers.clone()).unwrap_or_else(|| detail.reviewers.clone());
        let reviews = activity.map(talk::reviews).unwrap_or_default();
        let mut names: Vec<String> = people.iter().map(|person| person.login.clone()).collect();
        for login in reviews.iter().filter_map(|review| review.author.as_ref()).map(|author| author.login.clone()) {
            if !names.iter().any(|name| name.eq_ignore_ascii_case(&login)) {
                names.push(login);
            }
        }
        let faint = cx.theme().muted_foreground;
        let rows = names.into_iter().map(|name| {
            let review = reviews.iter().find(|review| review.author.as_ref().is_some_and(|author| author.login.eq_ignore_ascii_case(&name)));
            let (text, tone) = match review.map(|review| (review.state.as_str(), review.is_outdated)) {
                Some(("APPROVED", false)) => ("Approved", green(cx)),
                Some(("APPROVED", true)) => ("Approved earlier changes", faint),
                Some(("CHANGES_REQUESTED", false)) => ("Changes requested", amber(cx)),
                Some(("CHANGES_REQUESTED", true)) => ("Changes requested earlier changes", faint),
                Some(_) => ("Commented", faint),
                None => ("Awaiting review", faint),
            };
            h_flex().id(ElementId::Name(format!("reviewer-{name}").into())).role(Role::ListItem).aria_label(format!("{name}, {text}")).gap(px(6.)).child(avatar(&name, cx)).child(div().text_sm().child(name)).child(div().text_xs().text_color(tone).child(text))
        });
        let rows: Vec<_> = rows.collect();
        let may_ask = detail.capabilities.reviewers.request && detail.capabilities.reviewers.list_candidates && detail.viewer_permissions.request_reviewers && detail.state.as_str() == "open";
        let (page, picker) = (cx.entity(), self.reviewers.clone());
        let pick = Popover::new("pick-reviewers").trigger(Self::plus("add-reviewer", "Request a review").loading(self.is_busy("reviewers"))).content(move |_, _, _| picker.clone()).on_open_change(move |open, window, cx| {
            page.update(cx, |page, cx| {
                if *open {
                    page.open_reviewers(cx);
                    page.reviewers.clone().update(cx, |picker, cx| picker.focus(window, cx));
                } else {
                    page.close_reviewers(window, cx);
                }
            })
        });
        let decision = detail.review_decision.iter().flatten().next().and_then(|decision| match decision {
            Decision::Approved => Some(("Approved", green(cx))),
            Decision::ChangesRequested => Some(("Changes requested", amber(cx))),
            Decision::ReviewRequired => Some(("Awaiting review", faint)),
            _ => None,
        });
        let decision = decision.map(|(text, tone)| div().text_xs().text_color(tone).child(text));
        v_flex().gap_2().child(Self::section("Reviewers", cx).children(decision).when(may_ask, |title| title.child(pick))).child(if rows.is_empty() { muted("No reviewers", cx).into_any_element() } else { h_flex().id("reviewers").role(Role::List).aria_label("Reviewers").flex_wrap().gap_4().children(rows).into_any_element() })
    }

    fn render_labels(&self, detail: &Detail, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let may = detail.capabilities.labels == Some(true) && detail.viewer_permissions.labels == Some(true);
        let (page, picker, held) = (cx.entity(), self.labels.clone(), detail.clone());
        let pick = Popover::new("pick-labels").trigger(Self::plus("add-label", "Change labels").loading(self.is_busy("labels"))).content(move |_, _, _| picker.clone()).on_open_change(move |open, window, cx| {
            page.update(cx, |page, cx| {
                if *open {
                    page.open_labels(&held, cx);
                    page.labels.clone().update(cx, |picker, cx| picker.focus(window, cx));
                } else {
                    let before = held.labels.iter().map(|label| label.name.clone().into()).collect();
                    let now = page.labels.read(cx).chosen.clone();
                    page.change_set::<PullRequestsSetLabels>("labels", "The labels could not be changed", before, now, |names, on| json!({ "applied": on, "labels": names.iter().map(|name| name.as_ref()).collect::<Vec<_>>() }), window, cx);
                }
            })
        });
        let chips: Vec<_> = detail.labels.iter().map(|held| label(held, cx)).collect();
        (may || !chips.is_empty()).then(|| v_flex().gap_2().child(Self::section("Labels", cx).when(may, |title| title.child(pick))).child(if chips.is_empty() { muted("No labels", cx).into_any_element() } else { h_flex().flex_wrap().gap(px(6.)).children(chips).into_any_element() }))
    }

    fn render_links(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        (!self.threads.is_empty()).then(|| {
            let rows = self.threads.iter().map(|thread| {
                let id: SharedString = format!("{}/{}", self.target.environment, thread.id).into();
                let open = id.clone();
                h_flex().id(ElementId::Name(id.clone())).gap_1()
                    .child(Button::new("open").ghost().small().icon(IconName::MessageSquare).label(thread.title.clone()).on_click(cx.listener(move |_, _, _, cx| cx.emit(Event::OpenThread(open.clone())))))
                    .child(Button::new("unlink").ghost().xsmall().label("Unlink").accessibility_label(format!("Unlink {}", thread.title)).tooltip("Unlink thread").on_click(cx.listener(move |this, _, window, cx| this.link(&id, false, window, cx))))
            });
            v_flex().items_start().gap_1().child(Self::section("Linked threads", cx)).children(rows.collect::<Vec<_>>())
        })
    }

    fn render_stack(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let stack = self.stack.as_ref()?;
        let rows = stack.layers.iter().rev().map(|layer| {
            let mut target = self.target.clone();
            target.number = layer.number;
            let here = layer.number == self.target.number;
            let title = layer.title.clone().unwrap_or_else(|| layer.head_branch.clone());
            Button::new(("layer", layer.number as usize)).ghost().small().icon(crate::forge::widgets::state(&layer.state, layer.is_draft == Some(true), None, cx).0).label(format!("!{} {title}", layer.number)).disabled(here).on_click(cx.listener(move |_, _, _, cx| cx.emit(Event::Go(crate::forge::Page::Request(target.clone())))))
        });
        Some(v_flex().items_start().gap_1().child(Self::section(format!("Stack on {}", stack.base), cx)).children(rows.collect::<Vec<_>>()))
    }

    fn render_checks(&self, detail: &Detail, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (open, count) = (self.checks_open, detail.checks.len());
        let rows = detail.checks.iter().enumerate().map(|(index, held)| {
            let (icon, tone, status) = check(&held.status, cx);
            let failed = matches!(held.status, Status::Failure | Status::Cancelled);
            let fixed = held.clone();
            h_flex()
                .id(("check", index))
                .role(Role::ListItem)
                .aria_label(format!("{}, {status}", held.name))
                .min_h(px(30.))
                .gap_2()
                .child(Icon::new(icon).size(px(14.)).flex_none().text_color(tone))
                .child(div().min_w_0().truncate().text_sm().child(held.name.clone()))
                .child(div().flex_1().min_w_0().truncate().text_xs().text_color(cx.theme().muted_foreground).child(status))
                .when(failed, |row| row.child(Button::new(("fix", index)).ghost().xsmall().icon(IconName::Hammer).label("Fix").tooltip("Fix in a thread").on_click(cx.listener(move |this, _, window, cx| this.fix_check(&fixed, window, cx)))))
                .children(held.url.clone().map(|url| Button::new(("details", index)).ghost().xsmall().icon(IconName::ExternalLink).label("Details").on_click(move |_, _, cx| prose::open(&url, cx))))
        });
        let rows: Vec<_> = if open { rows.collect() } else { vec![] };
        let toggle = Button::new("checks").ghost().small().px_1().icon(if open { IconName::ChevronDown } else { IconName::ChevronRight }).label(format!("Checks · {}", summarize_checks(&detail.checks))).disabled(count == 0).on_click(cx.listener(|this, _, _, cx| {
            this.checks_open = !this.checks_open;
            cx.notify();
        }));
        v_flex().items_start().gap_1().child(toggle).when(!rows.is_empty(), |list| list.child(v_flex().id("check-list").role(Role::List).aria_label("Checks").w_full().pl_2().children(rows)))
    }

    fn render_description(&self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let editing = matches!(self.editing, Some((Editing::Body, _)));
        let old = detail.body.clone();
        let title = Self::section("Description", cx).when(Self::can_edit(detail) && !editing, |title| title.child(Button::new("edit-body").ghost().xsmall().icon(IconName::Pencil).accessibility_label("Edit description").tooltip("Edit description").on_click(cx.listener(move |this, _, window, cx| this.edit(Editing::Body, &old, window, cx)))));
        let body = if editing {
            self.render_edit("body", "Description", "Save", cx).map(IntoElement::into_any_element)
        } else if detail.body.trim().is_empty() {
            Some(muted("No description provided.", cx).italic().into_any_element())
        } else {
            Some(self.prose.draw("description", &detail.body, window, cx))
        };
        let given = self.activity.value.as_ref().and_then(|activity| activity.reactions.clone()).unwrap_or_default();
        let can = detail.capabilities.reactions == Some(true) && self.activity.value.is_some();
        v_flex().w_full().gap_2().child(title).children(body).children(self.reaction_bar("reactions".into(), None, &given, can, cx))
    }

    fn render_comment(&self, comment: &Comment, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let id = comment.id.clone();
        let kind = if comment.kind == Kind::ReviewComment { "review-comment" } else { "issue-comment" };
        let editing = matches!(&self.editing, Some((Editing::Comment { id: held, .. }, _)) if *held == id);
        let can_edit = detail.capabilities.edit.as_ref().is_some_and(|edit| edit.comment) && comment.can_edit == Some(true) && !editing;
        // GitLab takes no reactions on the note of a review itself.
        let can_react = detail.capabilities.reactions == Some(true) && !(comment.kind == Kind::Review && detail.provider == "gitlab");
        let verdict = talk::verdict(comment.review_state.as_deref()).map(|verdict| match verdict {
            "Approved" => chip("Approved", Some("#10b981"), cx),
            "Changes requested" => chip("Changes requested", Some("#f59e0b"), cx),
            other => chip(other, None, cx),
        });
        let (edited, url) = (comment.edited_at.as_ref().is_some_and(Option::is_some), comment.url.clone());
        let (old, edit_id) = (comment.body.clone(), id.clone());
        let head = h_flex()
            .w_full()
            .gap_2()
            .child(person(comment.author.as_ref(), cx))
            .children(verdict)
            .child(muted(ago(&comment.created_at), cx).text_xs())
            .when(edited, |row| row.child(muted("edited", cx).text_xs()))
            .child(div().flex_1())
            .when(can_edit, |row| {
                row.child(Button::new(ElementId::Name(format!("edit-{id}").into())).ghost().xsmall().icon(IconName::Pencil).accessibility_label("Edit comment").tooltip("Edit comment").on_click(cx.listener(move |this, _, window, cx| {
                    this.edit(Editing::Comment { id: edit_id.clone(), kind }, &old, window, cx);
                    this.arrange_diff(cx);
                })))
            })
            .children(url.map(|url| Button::new(ElementId::Name(format!("open-{id}").into())).ghost().xsmall().icon(IconName::ExternalLink).accessibility_label("View on GitLab").tooltip("View on GitLab").on_click(move |_, _, cx| prose::open(&url, cx))));
        let body = if editing { self.render_edit("edit-comment", "Edit comment", "Save", cx).map(IntoElement::into_any_element) } else { (!comment.body.trim().is_empty()).then(|| self.prose.draw(format!("comment-{id}"), &comment.body, window, cx)) };
        let given = comment.reactions.clone().unwrap_or_default();
        v_flex().w_full().gap_1().child(head).children(body.map(|body| div().pl(px(24.)).child(body))).children(self.reaction_bar(format!("react-{id}"), Some(id), &given, can_react, cx).map(|bar| div().pl(px(24.)).child(bar)))
    }

    /// A conversation. In the diff it stands under its line, elsewhere it says where that is.
    pub(super) fn render_thread(&self, thread: &talk::Thread, in_diff: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(detail) = self.detail.value.clone() else { return div().into_any_element() };
        let colors = cx.theme().colors;
        let open = !thread.is_resolved || self.opened.contains(&thread.id);
        let replying = matches!(&self.editing, Some((Editing::Reply(held), _)) if *held == thread.id);
        let can_reply = detail.capabilities.review.reply && detail.viewer_permissions.comment;
        let can_resolve = detail.capabilities.review.resolve && detail.viewer_permissions.resolve && thread.can_resolve != Some(false);
        let id = |name: &str| ElementId::Name(format!("{name}-{}", thread.id).into());
        let place = match (&thread.path, thread.line) {
            _ if in_diff => None,
            (Some(path), Some(line)) => Some(format!("{path}:{line}")),
            (Some(path), None) => Some(path.clone()),
            _ => None,
        };
        let (resolved, resolve_id, reply_id, toggle_id, fixed) = (thread.is_resolved, thread.id.clone(), thread.id.clone(), thread.id.clone(), thread.clone());
        let path = thread.path.clone();
        let count = thread.comments.len() + thread.more_replies;
        let head = h_flex()
            .w_full()
            .gap_2()
            .child(Icon::new(if resolved { IconName::CircleCheck } else { IconName::Circle }).size(px(14.)).flex_none().text_color(if resolved { green(cx) } else { colors.muted_foreground }))
            .child(if !resolved { muted(format!("Open · {}", plural(count, "comment")), cx).text_xs().into_any_element() } else { Button::new(id("toggle")).ghost().xsmall().label(format!("Resolved · {}", plural(count, "comment"))).on_click(cx.listener(move |this, _, _, cx| {
                if !this.opened.remove(&toggle_id) {
                    this.opened.insert(toggle_id.clone());
                }
                this.arrange_diff(cx);
                cx.notify();
            })).into_any_element() })
            .when(thread.is_outdated, |row| row.child(chip("Outdated", None, cx)))
            .children(place.map(|place| {
                Button::new(id("place")).ghost().xsmall().min_w_0().label(place).tooltip("Show in the diff").on_click(cx.listener(move |this, _, _, cx| {
                    let Some(path) = path.clone() else { return };
                    this.select_tab(super::Tab::Code, cx);
                    this.diff.update(cx, |diff, cx| diff.reveal(&path, cx));
                }))
            }))
            .child(div().flex_1())
            .when(!resolved, |row| row.child(Button::new(id("fix")).ghost().xsmall().icon(IconName::Hammer).label("Fix in a thread").on_click(cx.listener(move |this, _, window, cx| this.fix_thread(&fixed, window, cx)))))
            .when(can_resolve, |row| {
                let name = format!("resolve-{resolve_id}");
                row.child(Button::new(id("resolve")).ghost().xsmall().label(if resolved { "Unresolve" } else { "Resolve" }).loading(self.is_busy(&name)).disabled(self.busy.is_some()).on_click(cx.listener(move |this, _, window, cx| {
                    let input = json!({ "threadId": resolve_id, "resolved": !resolved });
                    this.write::<PullRequestsSetThreadResolution>(name.clone(), "The conversation could not be updated", input, |_, _, _| {}, window, cx);
                })))
            });
        let comments: Vec<_> = if open { thread.comments.iter().map(|comment| self.render_comment(comment, &detail, window, cx)).collect() } else { vec![] };
        let more = thread.cursor.clone().filter(|_| open).map(|cursor| {
            let thread_id = thread.id.clone();
            Button::new(id("more")).ghost().xsmall().label(format!("{} more", plural(thread.more_replies.max(1), "comment"))).on_click(cx.listener(move |this, _, window, cx| this.load_replies(thread_id.clone(), cursor.clone(), window, cx)))
        });
        let reply = (open && can_reply).then(|| {
            if replying {
                return self.render_edit("reply", "Reply to this conversation", "Reply", cx).map_or_else(|| div().into_any_element(), IntoElement::into_any_element);
            }
            h_flex()
                .child(Button::new(id("reply")).ghost().xsmall().icon(IconName::Reply).label("Reply").on_click(cx.listener(move |this, _, window, cx| {
                    this.edit(Editing::Reply(reply_id.clone()), "", window, cx);
                    this.arrange_diff(cx);
                })))
                .into_any_element()
        });
        v_flex()
            .id(id("thread"))
            .role(Role::Group)
            .aria_label(format!("Conversation, {}", if resolved { "resolved" } else { "open" }))
            .w_full()
            .when(in_diff, |card| card.max_w(px(720.)).font_family(cx.theme().font_family.clone()))
            .gap_2()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(colors.border)
            .bg(colors.popover)
            .child(head)
            .children(comments)
            .children(more)
            .children(reply)
            .into_any_element()
    }

    fn load_replies(&mut self, thread: String, cursor: String, window: &mut Window, cx: &mut Context<Self>) {
        let answer = self.ask::<PullRequestsThreadComments>(json!({ "threadId": thread, "cursor": cursor }), cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match answer {
                    Err(error) => super::told("More comments could not be loaded", error, true, window, cx),
                    Ok(page) => {
                        let Some(activity) = &mut this.activity.value else { return };
                        if let Some(held) = activity.review_threads.iter_mut().find(|held| held.id == thread) {
                            let new: Vec<_> = page.comments.iter().filter(|comment| !held.comments.iter().any(|known| known.id == comment.id)).cloned().collect();
                            held.comments.extend(new);
                            held.next_comments_cursor = page.next_cursor.clone();
                        }
                        if let Some(held) = activity.overview_threads.iter_mut().flatten().find(|held| held.id == thread) {
                            let new: Vec<_> = page.comments.iter().filter(|comment| !held.comments.iter().any(|known| known.id == comment.id)).cloned().collect();
                            held.comments.extend(new);
                            held.next_comments_cursor = page.next_cursor;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_item(&self, item: &Item, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match item {
            Item::Thread(thread) => self.render_thread(thread, false, window, cx),
            Item::Comment(comment) => v_flex().id(ElementId::Name(format!("item-{}", comment.id).into())).role(Role::Article).aria_label(format!("{} commented", login(comment.author.as_ref()))).w_full().p_3().rounded(px(10.)).border_1().border_color(cx.theme().border).bg(cx.theme().popover).child(self.render_comment(comment, detail, window, cx)).into_any_element(),
        }
    }

    fn render_filters(&self, hidden: usize, cx: &mut Context<Self>) -> Div {
        h_flex()
            .gap_3()
            .flex_wrap()
            .child(Checkbox::new("bots").small().label("Bot comments").checked(self.filter.bots).on_click(cx.listener(|this, on: &bool, _, cx| {
                this.filter.bots = *on;
                cx.notify();
            })))
            .child(Checkbox::new("resolved-too").small().label("Resolved or dismissed").checked(self.filter.resolved).on_click(cx.listener(|this, on: &bool, _, cx| {
                this.filter.resolved = *on;
                this.arrange_diff(cx);
                cx.notify();
            })))
            .when(hidden > 0, |row| row.child(muted(format!("{hidden} hidden"), cx).text_xs()))
            .child(Button::new("order").ghost().xsmall().icon(IconName::ArrowUpDown).label(if self.oldest_first { "Oldest first" } else { "Newest first" }).on_click(cx.listener(|this, _, _, cx| {
                this.oldest_first = !this.oldest_first;
                cx.notify();
            })))
    }

    fn activity_state(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        match (&self.activity.error, &self.activity.value) {
            (Some(error), _) => Some(failure("activity-failed", error.clone(), cx, cx.listener(|this, _, _, cx| this.load(cx))).into_any_element()),
            (None, None) => Some(muted("Loading activity…", cx).into_any_element()),
            _ => None,
        }
    }

    pub(super) fn render_summary(&self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (items, hidden) = self.conversation(detail);
        let count = items.len();
        // The page holds the latest ones; which end they stand at is the reader's choice.
        let mut latest: Vec<&Item> = items.iter().skip(count.saturating_sub(self.shown)).collect();
        let older = count - latest.len();
        if !self.oldest_first {
            latest.reverse();
        }
        let rows: Vec<_> = latest.into_iter().map(|item| self.render_item(item, detail, window, cx)).collect();
        let more = (older > 0).then(|| Button::new("older").outline().small().label(format!("Show {} older conversations", older.min(10))).on_click(cx.listener(|this, _, _, cx| {
            this.shown += 10;
            cx.notify();
        })));
        let loaded = self.activity.value.is_some();
        let nothing = (loaded && count == 0).then(|| muted("No comments yet", cx));
        let truncated = self.activity.value.as_ref().is_some_and(|activity| activity.comments_truncated).then(|| muted("Older comments are only on GitLab.", cx).text_xs());
        let (above, below) = if self.oldest_first { (more, None) } else { (None, more) };
        v_flex()
            .w_full()
            .gap_5()
            .child(self.render_people(detail, cx))
            .children(self.render_labels(detail, cx))
            .children(self.render_links(cx))
            .children(self.render_stack(cx))
            .child(self.render_description(detail, window, cx))
            .child(self.render_checks(detail, cx))
            .child(
                v_flex()
                    .w_full()
                    .gap_3()
                    .child(h_flex().w_full().flex_wrap().gap_3().child(Self::section(format!("Comments ({count})"), cx).w_auto()).child(self.render_filters(hidden, cx)))
                    .children(self.activity_state(cx))
                    .children(above.map(|more| h_flex().child(more)))
                    .children(rows)
                    .children(below.map(|more| h_flex().child(more)))
                    .children(nothing)
                    .children(truncated),
            )
            .into_any_element()
    }

    pub(super) fn render_timeline(&self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(state) = self.activity_state(cx) {
            return state;
        }
        let (items, hidden) = self.conversation(detail);
        let commits = self.activity.value.as_ref().map(|activity| activity.commits.clone()).unwrap_or_default();
        let mut events = talk::timeline(detail, &commits, items);
        let total = events.len();
        events.truncate(self.shown * 5);
        let older = total - events.len();
        if self.oldest_first {
            events.reverse();
        }
        let faint = cx.theme().muted_foreground;
        let said = |icon: IconName, actor: Option<&Actor>, text: String, at: &str, cx: &App| {
            h_flex().gap_2().py_1().text_sm().child(Icon::new(icon).size(px(14.)).flex_none().text_color(faint)).children(actor.map(|actor| div().flex_none().font_weight(FontWeight::MEDIUM).child(actor.login.clone()))).child(div().min_w_0().truncate().child(text)).child(muted(ago(at), cx).text_xs().flex_none())
        };
        let rows: Vec<AnyElement> = events
            .iter()
            .map(|(at, event)| match event {
                talk::Event::Opened(actor) => said(IconName::GitPullRequest, actor.as_ref(), "opened this merge request".into(), at, cx).into_any_element(),
                talk::Event::Merged(actor) => said(IconName::GitMerge, actor.as_ref(), "Merge request merged".into(), at, cx).into_any_element(),
                talk::Event::Closed => said(IconName::GitPullRequestClosed, None, "Merge request closed".into(), at, cx).into_any_element(),
                talk::Event::Commit(commit) => {
                    let oid = commit.oid.clone();
                    let short: String = oid.chars().take(7).collect();
                    let author = commit.authors.as_ref().and_then(|authors| authors.first()).cloned();
                    said(IconName::GitCommitHorizontal, author.as_ref(), commit.message_headline.clone(), at, cx)
                        .children(stat(commit.additions.unwrap_or(0), commit.deletions.unwrap_or(0), cx))
                        .child(Button::new(ElementId::Name(format!("commit-{oid}").into())).ghost().xsmall().label(short.clone()).accessibility_label(format!("Show commit {short}")).tooltip("Show this commit's changes").on_click(cx.listener(move |this, _, _, cx| {
                            this.commit = Some(oid.clone());
                            this.files = Default::default();
                            this.select_tab(super::Tab::Code, cx);
                        })))
                        .into_any_element()
                }
                talk::Event::Item(item) => self.render_item(item, detail, window, cx),
            })
            .collect();
        if rows.is_empty() {
            return empty("Nothing here yet", "", cx).into_any_element();
        }
        v_flex()
            .w_full()
            .gap_3()
            .child(self.render_filters(hidden, cx))
            .children(rows)
            .when(older > 0, |list| list.child(h_flex().child(Button::new("older-events").outline().small().label(format!("Show {older} older")).on_click(cx.listener(|this, _, _, cx| {
                this.shown += 10;
                cx.notify();
            })))))
            .into_any_element()
    }
}
