//! The changed files, with their conversations and the comments not sent yet.
use super::{Editing, Pending, Request, omitted};
use crate::forge::{
    api,
    diff::{Change, Changes, Diff, Event, Line, Note, Selection, icon},
    widgets::{empty, failure, muted, plural},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::Textarea,
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::forge::talk;
use crate::diffs::File;
use rs3_core::diff::Change as Kind;
use rs3_wire::{
    generated::{PullRequestDetail as Detail, PullRequestDiffSide as DiffSide, ViewedFiles},
    methods::{PullRequestsFilesViewed, PullRequestsSetFilesViewed},
};
use serde_json::{Value, json};
use std::{collections::HashSet, rc::Rc};

fn parse(patch: &str) -> Vec<File> {
    rs3_core::diff::parse(patch).into_iter().map(|file| File::new(file.path.clone(), file)).collect()
}

fn position(line: &Line) -> Value {
    match line.kind {
        Change::Added => json!({ "kind": "added", "newLine": line.new }),
        Change::Removed => json!({ "kind": "deleted", "oldLine": line.old }),
        Change::Context => json!({ "kind": "context", "side": "right", "oldLine": line.old, "newLine": line.new }),
    }
}

/// Where a comment stands: under its last line.
fn anchor(pending: &Pending, key: String) -> Note {
    let (side, number) = match pending.position["kind"].as_str() {
        Some("deleted") => (true, &pending.position["oldLine"]),
        _ => (false, &pending.position["newLine"]),
    };
    Note { key: key.into(), path: pending.path.clone(), old: side, line: number.as_u64().unwrap_or(0) as usize }
}

impl Request {
    pub(super) fn load_diff(&mut self, cx: &mut Context<Self>) {
        (self.cursor, self.withheld) = (None, vec![]);
        self.files = Rc::default();
        self.arrange_diff(cx);
        self.read_diff(true, cx);
        if self.detail.value.as_ref().is_some_and(|detail| detail.capabilities.viewed_files.is_some()) {
            self.read::<PullRequestsFilesViewed>(|this, answer, cx| if let Ok(answer) = answer {
                this.viewed = answer.files.into_iter().filter(|file| file.state.as_str() == "viewed").map(|file| file.path).collect();
                this.arrange_diff(cx);
            }, cx);
        }
    }

    fn read_diff(&mut self, starts: bool, cx: &mut Context<Self>) {
        let mut more = json!({});
        if let Some(cursor) = &self.cursor {
            more["cursor"] = cursor.clone().into();
        }
        if let Some(commit) = &self.commit {
            more["commit"] = commit.clone().into();
        }
        self.diff_state.is_loading = true;
        let answer = api::diff(&self.live, &self.target, self.head.clone(), more, cx);
        self.diff_read = Some(cx.spawn(async move |this, cx| {
            let answer = match answer.await {
                // Long diffs take a while to read.
                Ok(slice) => cx.background_spawn(async move { Ok((parse(&slice.patch), slice)) }).await,
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |this, cx| {
                match answer {
                    Ok((files, slice)) => {
                        let mut all = if starts { vec![] } else { this.files.to_vec() };
                        all.extend(files);
                        this.files = Rc::new(all);
                        this.withheld.extend(omitted(&slice));
                        this.cursor = slice.next_cursor.clone();
                        this.diff_state.take(Ok(()));
                    }
                    Err(error) => this.diff_state.take(Err(error)),
                }
                this.arrange_diff(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn read_file(&mut self, path: String, cx: &mut Context<Self>) {
        let commit = self.commit.clone();
        let head = self.head.clone();
        let mut more = json!({ "path": path });
        if let Some(oid) = &commit { more["commit"] = oid.clone().into(); }
        let answer = api::diff(&self.live, &self.target, head.clone(), more, cx);
        self.reads.push(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                if this.commit != commit || this.head != head { return; }
                match answer {
                    Ok(slice) => {
                        this.withheld.retain(|file| file.path != path);
                        this.files = Rc::new(this.files.iter().cloned().chain(parse(&slice.patch)).collect());
                    }
                    Err(error) => this.diff_state.error = Some(error),
                }
                this.arrange_diff(cx);
                cx.notify();
            });
        }));
    }

    fn can_comment(&self) -> bool {
        self.commit.is_none() && self.head.is_some() && self.detail.value.as_ref().is_some_and(|detail| detail.head_sha == self.head && detail.capabilities.review.inline_comment && detail.viewer_permissions.comment)
    }

    /// Hands the diff view what it shows.
    pub(super) fn arrange_diff(&mut self, cx: &mut Context<Self>) {
        let mut notes = vec![];
        if self.commit.is_none() {
            for thread in self.activity.value.iter().flat_map(|activity| &activity.review_threads) {
                let Some(line) = thread.line.filter(|_| !thread.is_outdated && (!thread.is_resolved || self.filter.resolved || self.opened.contains(&thread.id))) else { continue };
                notes.push(Note { key: format!("thread:{}", thread.id).into(), path: thread.path.clone(), old: thread.side == DiffSide::Left, line: line as usize });
            }
            notes.extend(self.pending.iter().map(|pending| anchor(pending, format!("pending:{}", pending.id))));
            if let Some((Editing::Lines(draft), _)) = &self.editing {
                notes.push(anchor(draft, "draft".into()));
            }
        }
        let ticks = self.detail.value.as_ref().is_some_and(|detail| detail.capabilities.viewed_files.is_some()) && self.commit.is_none();
        let changes = Changes { scope: format!("{:?}:{:?}", self.head, self.commit).into(), files: self.files.clone(), withheld: self.withheld.clone(), notes, viewed: ticks.then(|| self.viewed.clone()), can_comment: self.can_comment(), has_more: self.cursor.is_some() };
        self.diff.update(cx, |diff, cx| diff.set(changes, cx));
    }

    pub(super) fn hear_diff(&mut self, _: &Entity<Diff>, event: &Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Comment(selection) => if self.can_comment() { self.comment_on(selection, window, cx); },
            Event::Viewed { path, viewed } => {
                if *viewed { self.viewed.insert(path.clone()) } else { self.viewed.remove(path) };
                self.arrange_diff(cx);
                let answer = self.ask::<PullRequestsSetFilesViewed>(json!({ "files": [{ "path": path, "viewed": viewed }] }), cx);
                let (path, viewed) = (path.clone(), *viewed);
                cx.spawn_in(window, async move |this, cx| {
                    let Err(error) = answer.await else { return };
                    let _ = this.update_in(cx, |this, window, cx| {
                        if viewed { this.viewed.remove(&path) } else { this.viewed.insert(path) };
                        this.arrange_diff(cx);
                        super::told("The file could not be marked", error, true, window, cx);
                    });
                })
                .detach();
            }
            Event::Read(path) => self.read_file(path.clone(), cx),
            Event::More => self.read_diff(false, cx),
        }
    }

    fn comment_on(&mut self, selection: &Selection, window: &mut Window, cx: &mut Context<Self>) {
        let ranges = self.detail.value.as_ref().is_some_and(|detail| detail.capabilities.review.range_comment == Some(true));
        let start = (ranges && selection.start != selection.end).then(|| position(&selection.start));
        let draft = Pending {
            id: crate::live::new_id(),
            path: selection.path.clone(),
            old_path: (selection.old_path != selection.path).then(|| selection.old_path.clone()),
            body: String::new(),
            position: position(&selection.end),
            start_position: start,
        };
        self.edit(Editing::Lines(draft), "", window, cx);
        self.arrange_diff(cx);
    }

    /// Adds the written line comment to the review.
    pub(super) fn keep_line_comment(&mut self, mut draft: Pending, body: String, window: &mut Window, cx: &mut Context<Self>) {
        draft.body = body;
        self.pending.push(draft);
        (self.editing, self.reviewing) = (None, true);
        self.keep_drafts(cx);
        self.arrange_diff(cx);
        self.diff.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn drop_pending(&mut self, id: &str, cx: &mut Context<Self>) {
        self.pending.retain(|pending| pending.id != id);
        self.keep_drafts(cx);
        self.arrange_diff(cx);
        cx.notify();
    }

    /// Draws what the diff view shows under a line.
    pub(super) fn render_note(&mut self, key: &SharedString, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let card = || v_flex().w_full().max_w(px(720.)).gap_2().p_3().rounded(px(10.)).border_1().border_color(colors.border).bg(colors.popover).font_family(cx.theme().font_family.clone());
        if let Some((Editing::Lines(draft), input)) = self.editing.clone().filter(|_| key == "draft") {
            let count = draft.start_position.is_some();
            let is_empty = input.read(cx).value().trim().is_empty();
            return card()
                .child(muted(if count { "Comment on the selected lines" } else { "Comment on this line" }, cx).text_xs())
                .child(Textarea::new(&input).aria_label("Line comment"))
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(Button::new("cancel-line").ghost().small().label("Cancel").on_click(cx.listener(|this, _, _, cx| this.stop_editing(cx))))
                        .child(Button::new("add-line").primary().small().label("Add to review").disabled(is_empty).on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))),
                )
                .into_any_element();
        }
        if let Some(pending) = key.strip_prefix("pending:").and_then(|id| self.pending.iter().find(|pending| pending.id == id)).cloned() {
            let id = pending.id.clone();
            return card()
                .border_dashed()
                .child(h_flex().gap_2().child(Icon::new(IconName::MessageSquare).size(px(14.)).text_color(colors.muted_foreground)).child(muted("Pending. Sent when you submit the review", cx).text_xs().flex_1()).child(Button::new("discard").ghost().xsmall().icon(IconName::Trash).accessibility_label("Discard this comment").tooltip("Discard this comment").on_click(cx.listener(move |this, _, _, cx| this.drop_pending(&id, cx)))))
                .child(self.prose.draw(key.clone(), &pending.body, window, cx))
                .into_any_element();
        }
        let thread = key.strip_prefix("thread:").and_then(|id| talk::threads(self.activity.value.as_ref()?).into_iter().find(|thread| thread.id == id));
        match thread {
            Some(thread) => self.render_thread(&thread, true, window, cx),
            None => div().into_any_element(),
        }
    }

    pub(super) fn stop_editing(&mut self, cx: &mut Context<Self>) {
        let in_diff = matches!(self.editing.take(), Some((Editing::Lines(_) | Editing::Reply(_) | Editing::Comment { .. }, _)));
        if in_diff {
            self.arrange_diff(cx);
        }
        cx.notify();
    }

    pub(super) fn render_changes(&mut self, detail: &Detail, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let page = cx.entity();
        let commits: Vec<(String, String)> = self.activity.value.iter().flat_map(|activity| &activity.commits).map(|commit| (commit.oid.clone(), commit.message_headline.clone())).collect();
        let scope = self.commit.as_ref().map_or("All changes".into(), |oid| oid.chars().take(7).collect::<String>());
        let chosen = self.commit.clone();
        let scopes = Button::new("scope").outline().small().icon(IconName::GitCommitHorizontal).label(scope.clone()).accessibility_label(format!("Diff scope: {scope}")).dropdown_menu(move |menu, _, _| {
            let item = |label: SharedString, commit: Option<String>| {
                let page = page.clone();
                PopupMenuItem::new(label).checked(chosen == commit).on_click(move |_, _, cx| page.update(cx, |page, cx| {
                    page.commit = commit.clone();
                    page.load_diff(cx);
                }))
            };
            commits.iter().rev().fold(menu.max_h(px(360.)).scrollable(true).item(item("All changes".into(), None)).separator(), |menu, (oid, title)| menu.item(item(format!("{} {title}", &oid[..oid.len().min(7)]).into(), Some(oid.clone()))))
        });
        let diff = self.diff.clone();
        let paths: Vec<(String, Kind)> = self.files.iter().map(|file| (file.diff.path.clone(), file.diff.change)).chain(self.withheld.iter().map(|file| (file.path.clone(), Kind::Modified))).collect();
        let is_loaded = !paths.is_empty();
        let files = Button::new("files").outline().small().icon(IconName::Files).label(plural(paths.len(), "file")).tooltip("Go to a file").dropdown_menu(move |menu, _, cx| {
            paths.iter().fold(menu.max_h(px(420.)).scrollable(true), |menu, (path, kind)| {
                let (diff, target) = (diff.clone(), path.clone());
                menu.item(PopupMenuItem::new(path.clone()).icon(icon(*kind, cx)).on_click(move |_, _, cx| diff.update(cx, |diff, cx| diff.reveal(&target, cx))))
            })
        });
        let host_only = detail.capabilities.viewed_files == Some(ViewedFiles::Environment);
        let ticked = self.files.iter().filter(|file| self.viewed.contains(&file.diff.path)).collect::<Vec<_>>().len();
        let progress = (is_loaded && detail.capabilities.viewed_files.is_some() && self.commit.is_none()).then(|| muted(format!("{ticked} of {} viewed", self.files.len()), cx).text_xs().id("progress").when(host_only, |text| text.tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new("These ticks are kept here, not on the host").build(window, cx))));
        let outdated: HashSet<&str> = self.activity.value.iter().flat_map(|activity| &activity.review_threads).filter(|thread| thread.is_outdated && !thread.is_resolved).map(|thread| thread.id.as_str()).collect();
        let resolved = self.activity.value.iter().flat_map(|activity| &activity.review_threads).filter(|thread| thread.is_resolved).count();
        let shows = self.filter.resolved;
        let content = match (&self.diff_state.error, self.files.is_empty() && self.withheld.is_empty()) {
            (Some(error), true) => div().p_4().child(failure("diff-failed", error.clone(), cx, cx.listener(|this, _, _, cx| this.load_diff(cx)))).into_any_element(),
            (_, true) if self.diff_state.is_loading => empty("Loading changes…", "", cx).into_any_element(),
            (_, true) => empty("No changed files", "", cx).into_any_element(),
            (error, false) => v_flex()
                .size_full()
                .children(error.clone().map(|error| div().px_4().pb_2().child(failure("diff-stale", error, cx, cx.listener(|this, _, _, cx| this.load_diff(cx))))))
                .child(div().flex_1().min_h_0().px_4().child(self.diff.clone()))
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .flex_wrap()
                    .px_4()
                    .py_2()
                    .gap_2()
                    .child(scopes)
                    .when(is_loaded, |bar| bar.child(files))
                    .children(progress)
                    .when(resolved > 0 && self.commit.is_none(), |bar| {
                        bar.child(Button::new("resolved").ghost().small().label(if shows { "Hide resolved".to_owned() } else { format!("Show {resolved} resolved") }).on_click(cx.listener(|this, _, _, cx| {
                            this.filter.resolved = !this.filter.resolved;
                            this.arrange_diff(cx);
                            cx.notify();
                        })))
                    })
                    .when(!outdated.is_empty(), |bar| bar.child(muted(format!("{} on older versions, in Summary", plural(outdated.len(), "conversation")), cx).text_xs()))
                    .when(self.commit.is_some(), |bar| bar.child(muted("Line comments are written from the whole change", cx).text_xs())),
            )
            .child(div().flex_1().min_h_0().child(content))
    }
}
