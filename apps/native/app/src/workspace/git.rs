//! The git actions of a folder: the button that offers the next one, its menu and its dialogs.
use super::{GIT, Workspace, counted, folder::{Folder, Next, Request, follow}, open_form, publish};
use crate::model::now;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        input::{Textarea, TextareaState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::workspace::git::{self, Entry, Kind, Quick};
use rs3_wire::generated::{GitStackedAction as Action, VcsRefreshStatusResult as Status, WorkingTreeFile as File};
use serde_json::json;
use std::{collections::HashSet, rc::Rc, time::Duration};

/// Whose folder this is: a thread's own, whose branch then follows it, or one more repository.
#[derive(Clone)]
pub struct Owner {
    pub name: SharedString,
    pub project: String,
    pub thread: Option<SharedString>,
    pub follows: bool,
}

pub struct GitActions {
    space: Entity<Workspace>,
    pub folder: Entity<Folder>,
    owner: Owner,
    /// Moves the time shown along while an action runs.
    ticking: Option<Task<()>>,
    _observer: Subscription,
}

impl GitActions {
    pub fn new(space: Entity<Workspace>, folder: Entity<Folder>, owner: Owner, cx: &mut Context<Self>) -> Self {
        let observer = cx.observe(&folder, |this, folder, cx| {
            let runs = folder.read(cx).is_busy();
            if !runs {
                this.ticking = None;
            } else if this.ticking.is_none() {
                this.ticking = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(Duration::from_secs(1)).await;
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            break;
                        }
                    }
                }));
            }
            cx.notify();
        });
        Self { space, folder, owner, ticking: None, _observer: observer }
    }

    fn may_write(&self, cx: &App) -> bool {
        self.folder.read(cx).remote.may(GIT)
    }

    fn request(&self, action: Action, cx: &App) -> Request {
        let branch = self.folder.read(cx).status.as_ref().and_then(|status| status.ref_name.clone());
        let thread = self.owner.thread.as_ref().map(|key| crate::model::split(key).1.to_owned()).filter(|id| !id.starts_with("new:"));
        Request { action, message: None, on_new_branch: false, files: None, branch, project: self.owner.project.clone(), thread }
    }

    /// Runs an action, after a question when it touches the default branch.
    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let request = self.request(action, cx);
        self.ask_or_run(request, window, cx);
    }

    fn ask_or_run(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        let status = self.folder.read(cx).status.clone();
        let Some(status) = status.filter(|status| !request.on_new_branch && git::needs_default_confirmation(&request.action, status.is_default_ref)) else { return self.run(request, cx) };
        let commits = matches!(request.action, Action::CommitPush | Action::CommitPushPr) && status.has_working_tree_changes;
        let branch = status.ref_name.clone().unwrap_or_default();
        let copy = git::default_branch_copy(&request.action, &branch, commits, git::term(Some(&status)));
        let refusal = git::feature_branch_refusal(&request.action, &branch, status.has_working_tree_changes);
        let view = cx.entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let choose = |on_new_branch: bool| {
                let (view, request) = (view.clone(), request.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    window.close_dialog(cx);
                    view.update(cx, |this, cx| this.run(Request { on_new_branch, ..request.clone() }, cx));
                }
            };
            let muted = cx.theme().muted_foreground;
            let buttons = h_flex()
                .flex_wrap()
                .justify_end()
                .gap_2()
                .child(Button::new("abort").outline().label("Abort").on_click(|_, window, cx| window.close_dialog(cx)))
                .child(Button::new("continue").outline().label(copy.proceed.clone()).on_click(choose(false)))
                .child(Button::new("feature").primary().label("Check out feature branch & continue").disabled(refusal.is_some()).on_click(choose(true)));
            let body = v_flex()
                .gap_3()
                .text_sm()
                .child(div().text_color(muted).child(copy.description.clone()))
                .children(refusal.clone().map(|reason| div().text_xs().text_color(muted).child(reason)))
                .child(buttons);
            dialog.title(copy.title.clone()).w(px(560.)).child(body)
        });
    }

    fn run(&mut self, request: Request, cx: &mut Context<Self>) {
        let (space, owner) = (self.space.clone(), self.owner.clone());
        let cwd = self.folder.read(cx).cwd.clone();
        self.folder.update(cx, |folder, cx| {
            folder.run(request, move |branch, cx| {
                let Some(key) = owner.thread.filter(|_| owner.follows) else { return };
                space.update(cx, |space, cx| {
                    if let Some(place) = space.place(&key, cx).filter(|place| place.thread.is_some() && place.cwd() == cwd && place.project.id == owner.project) {
                        space.record(&place, json!({ "branch": branch }), cx);
                    }
                });
            }, cx);
        });
    }

    fn choose(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        match kind {
            Kind::Commit => self.open_commit(window, cx),
            Kind::Push => self.act(Action::Push, window, cx),
            Kind::Request => self.act(Action::CreatePr, window, cx),
        }
    }

    fn quick(&mut self, quick: Quick, window: &mut Window, cx: &mut Context<Self>) {
        match quick {
            Quick::Run(action) => self.act(action, window, cx),
            Quick::Pull => self.folder.update(cx, |folder, cx| folder.pull(cx)),
            Quick::Publish => publish::open(self.folder.clone(), window, cx),
            Quick::Hint(_) | Quick::HintText(_) => {}
        }
    }

    fn open_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (actions, name, folder) = (cx.entity(), self.owner.name.clone(), self.folder.clone());
        let form = cx.new(|cx| Commit::new(actions, name, &folder, window, cx));
        let start = form.read(cx).message.focus_handle(cx);
        open_form("Commit changes", 520., form, Some(start), |_, _, _| {}, window, cx);
    }

    fn menu(menu: PopupMenu, view: &Entity<Self>, cx: &App) -> PopupMenu {
        let this = view.read(cx);
        let folder = this.folder.read(cx);
        let (status, busy, may) = (folder.status.as_ref(), folder.is_busy(), this.may_write(cx));
        let act = |act: Rc<dyn Fn(&mut Self, &mut Window, &mut Context<Self>)>| {
            let view = view.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| view.update(cx, |this, cx| act(this, window, cx))
        };
        let menu = git::menu(status, busy).into_iter().fold(menu.min_w(px(240.)).max_w(px(340.)), |menu, Entry { kind, label, disabled }| {
            let icon = match kind {
                Kind::Commit => IconName::GitCommitHorizontal,
                Kind::Push => IconName::CloudUpload,
                Kind::Request => IconName::GitPullRequest,
            };
            menu.item(entry(label, icon, if may { disabled } else { Some("This connection may not change repositories.".into()) }).on_click(act(Rc::new(move |this, window, cx| this.choose(kind, window, cx)))))
        });
        let Some(status) = status else { return menu.label(folder.error.clone().unwrap_or_else(|| "Git status is unavailable.".into())) };
        let term = git::term(Some(status));
        let menu = menu
            .when(status.behind_count > 0, |menu| {
                let reason = if status.ahead_count > 0 { Some("Branch has diverged from upstream. Rebase/merge first.".to_owned()) } else { (!may || busy).then(|| "Git action in progress.".to_owned()) };
                menu.item(entry("Pull".into(), IconName::CloudDownload, reason).on_click(act(Rc::new(|this, _, cx| this.folder.update(cx, |folder, cx| folder.pull(cx))))))
            })
            .when(!status.has_primary_remote && status.is_repo, |menu| {
                menu.item(PopupMenuItem::new("Publish repository...").icon(IconName::CloudUpload).disabled(busy || !may).on_click(act(Rc::new(|this, window, cx| publish::open(this.folder.clone(), window, cx)))))
            })
            .when_some(status.pr.clone(), |menu, pr| {
                let sign = if term.short == "MR" { "!" } else { "#" };
                menu.item(PopupMenuItem::new(format!("View {} {sign}{}", term.short, pr.number)).icon(IconName::ExternalLink).on_click(move |_, _, cx| crate::links::open(&pr.url, cx)))
            });
        match () {
            _ if status.ref_name.is_none() => menu.label(format!("Detached HEAD: create and check out a branch to enable push and {} actions.", term.long)),
            _ if !status.has_working_tree_changes && status.behind_count > 0 && status.ahead_count == 0 => menu.label("Behind upstream. Pull/rebase first."),
            _ => menu,
        }
    }

    fn render_menu(&self, is_alone: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        Button::new("git-menu")
            .outline()
            .small()
            .when(!is_alone, |button| button.rounded_l_none().border_l_0())
            .icon(IconName::ChevronDown)
            .accessibility_label("Git action options")
            .tooltip("Git action options")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
                let folder = view.read(cx).folder.clone();
                folder.update(cx, |folder, cx| folder.refresh(cx));
                // Edits in a terminal tell nobody, so the menu often opens before their status is known.
                let shown = |folder: &Folder| (serde_json::to_value(&folder.status).ok(), folder.is_busy());
                let (view, mut last) = (view.clone(), shown(folder.read(cx)));
                let built = Self::menu(menu, &view, cx);
                cx.observe_in(&folder, window, move |menu, folder, window, cx| {
                    let now = shown(folder.read(cx));
                    if now != last {
                        last = now;
                        menu.rebuild(window, cx, |menu, _, cx| Self::menu(menu, &view, cx));
                    }
                })
                .detach();
                built
            })
    }

    /// What stands in for the button while an action runs, and briefly after.
    fn render_progress(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let colors = cx.theme().colors;
        let folder = self.folder.read(cx);
        let line = |id: &'static str, label: String| h_flex().id(id).role(Role::Status).aria_label(label).gap_2().min_w_0().text_sm();
        if let Some(running) = &folder.running {
            let words = v_flex()
                .min_w_0()
                .child(div().truncate().child(running.label.clone()))
                .children(running.output.clone().map(|output| div().text_xs().truncate().text_color(colors.muted_foreground).child(output)));
            return Some(
                line("git-progress", running.label.to_string())
                    .child(Icon::new(IconName::LoaderCircle).size_4().flex_none().text_color(colors.muted_foreground))
                    .child(words)
                    .child(div().flex_none().text_xs().text_color(colors.muted_foreground).child(git::elapsed(running.started, now())))
                    .when(running.can_cancel, |line| line.child(Button::new("cancel-git").ghost().xsmall().label("Cancel").on_click(cx.listener(|this, _, _, cx| this.folder.update(cx, |folder, cx| folder.cancel(cx))))))
                    .into_any_element(),
            );
        }
        let done = folder.done.clone()?;
        let next = done.next.map(|(label, next)| {
            Button::new("git-next").outline().xsmall().label(label).on_click(cx.listener(move |this, _, window, cx| match &next {
                Next::Open(url) => crate::links::open(url, cx),
                Next::Run(action, branch) => {
                    let request = this.request(action.clone(), cx);
                    if request.branch.as_ref() == Some(branch) {
                        this.ask_or_run(request, window, cx);
                    } else {
                        this.space.update(cx, |space, cx| space.fail("The branch changed", "Check the current branch before continuing.", cx));
                    }
                }
            }))
        });
        let text = done.text.clone().unwrap_or_default();
        Some(
            line("git-done", format!("{}. {text}", done.title))
                .child(Icon::new(IconName::Check).size_4().flex_none().text_color(colors.success))
                .child(v_flex().min_w_0().child(div().truncate().child(done.title)).children(done.text.map(|text| div().text_xs().truncate().text_color(colors.muted_foreground).child(text))))
                .children(next)
                .child(self.render_menu(true, cx))
                .into_any_element(),
        )
    }
}

/// A menu entry that says below its name why it cannot be used.
fn entry(label: String, icon: IconName, disabled: Option<String>) -> PopupMenuItem {
    let Some(reason) = disabled else { return PopupMenuItem::new(label).icon(icon) };
    let name = format!("{label}. {reason}");
    PopupMenuItem::element(move |_, cx| v_flex().py_1().max_w(px(280.)).child(label.clone()).child(div().text_xs().whitespace_normal().text_color(cx.theme().muted_foreground).child(reason.clone()))).icon(icon).accessibility_label(name).disabled(true)
}

impl Render for GitActions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(progress) = self.render_progress(cx) {
            return progress;
        }
        let folder = self.folder.read(cx);
        let Some(status) = folder.status.as_ref() else {
            let text = if folder.error.is_some() { "Git status is unavailable." } else { "Loading git status..." };
            return div().text_xs().text_color(cx.theme().muted_foreground).child(text).into_any_element();
        };
        let may = self.may_write(cx);
        if !status.is_repo {
            return Button::new("git-init")
                .outline()
                .small()
                .icon(IconName::GitBranchPlus)
                .label("Initialize Git")
                .disabled(!may)
                .on_click(cx.listener(|this, _, _, cx| this.folder.update(cx, |folder, cx| folder.init(cx))))
                .into_any_element();
        }
        let (label, quick) = git::quick(Some(status), false);
        let hint = match &quick {
            Quick::Hint(hint) => Some(SharedString::from(*hint)),
            Quick::HintText(hint) => Some(hint.clone().into()),
            _ => None,
        };
        let icon = match &quick {
            Quick::Run(Action::Commit) | Quick::Hint(_) | Quick::HintText(_) => IconName::GitCommitHorizontal,
            Quick::Run(Action::CommitPushPr | Action::CreatePr) => IconName::GitPullRequest,
            Quick::Pull => IconName::CloudDownload,
            _ => IconName::CloudUpload,
        };
        h_flex()
            .id("git-actions")
            .role(Role::Group)
            .aria_label(format!("Git actions for {}", self.owner.name))
            .child(
                Button::new("git-quick")
                    .outline()
                    .small()
                    .rounded_r_none()
                    .icon(icon)
                    .label(label)
                    .disabled(hint.is_some() || !may)
                    .when_some(hint, |button, hint| button.tooltip(hint))
                    .on_click(cx.listener(move |this, _, window, cx| this.quick(quick.clone(), window, cx))),
            )
            .child(self.render_menu(false, cx))
            .into_any_element()
    }
}

/// The commit dialog's form.
struct Commit {
    actions: Entity<GitActions>,
    name: SharedString,
    message: Entity<TextareaState>,
    /// The folder's status with its list of files.
    status: Option<Status>,
    error: Option<String>,
    excluded: HashSet<String>,
    edits: bool,
    _status: Task<()>,
}

impl Commit {
    fn new(actions: Entity<GitActions>, name: SharedString, folder: &Entity<Folder>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| TextareaState::new(window, cx).placeholder("Leave empty to auto-generate"));
        let folder = folder.read(cx);
        let (remote, cwd) = (folder.remote.clone(), folder.cwd.clone());
        let status = follow(remote, &cwd, true, cx, |this: &mut Self, result, cx| {
            match result {
                Ok(status) => (this.status, this.error) = (status, None),
                Err(error) => this.error = Some(error),
            }
            cx.notify();
        });
        Self { actions, name, message, status: None, error: None, excluded: HashSet::new(), edits: false, _status: status }
    }

    fn files(&self) -> &[File] {
        self.status.as_ref().map_or(&[], |status| &status.working_tree.files)
    }

    fn submit(&mut self, on_new_branch: bool, window: &mut Window, cx: &mut Context<Self>) {
        let kept: Vec<String> = self.files().iter().map(|file| file.path.clone()).filter(|path| !self.excluded.contains(path)).collect();
        if kept.is_empty() {
            return;
        }
        let files = (kept.len() < self.files().len()).then_some(kept);
        let message = self.message.read(cx).value().trim().to_owned();
        let branch = self.status.as_ref().and_then(|status| status.ref_name.clone());
        window.close_dialog(cx);
        self.actions.update(cx, |actions, cx| {
            let request = actions.request(Action::Commit, cx);
            actions.run(Request { message: (!message.is_empty()).then_some(message), on_new_branch, files, branch, ..request }, cx);
        });
    }

    fn render_files(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let files = self.files();
        let kept = files.iter().filter(|file| !self.excluded.contains(&file.path));
        let (count, added, removed) = kept.fold((0, 0, 0), |(count, added, removed), file| (count + 1, added + file.insertions, removed + file.deletions));
        let counts = move |added: i64, removed: i64| h_flex().flex_none().gap_1().text_xs().child(div().text_color(colors.success).child(format!("+{added}"))).child(div().text_color(colors.danger).child(format!("-{removed}")));
        let all: Vec<String> = files.iter().map(|file| file.path.clone()).collect();
        let head = h_flex()
            .justify_between()
            .child(
                h_flex()
                    .gap_2()
                    .when(self.edits && !files.is_empty(), |head| {
                        head.child(Checkbox::new("all-files").accessibility_label("Include all files").checked(count == files.len()).indeterminate(count > 0 && count < files.len()).on_change(cx.listener(move |this, included: &bool, _, cx| {
                            this.excluded = if *included { HashSet::new() } else { all.iter().cloned().collect() };
                            cx.notify();
                        })))
                    })
                    .child(div().text_color(colors.muted_foreground).child("Files"))
                    .when(count < files.len(), |head| head.child(div().text_xs().text_color(colors.muted_foreground).child(format!("({count} of {})", files.len())))),
            )
            .when(!files.is_empty(), |head| {
                let label = if self.edits { "Done" } else { "Edit" };
                head.child(Button::new("edit-files").ghost().xsmall().label(label).on_click(cx.listener(|this, _, _, cx| {
                    this.edits = !this.edits;
                    cx.notify();
                })))
            });
        let rows: Vec<_> = files
            .iter()
            .enumerate()
            .map(|(index, file)| {
                let (path, included) = (file.path.clone(), !self.excluded.contains(&file.path));
                h_flex()
                    .id(("file", index))
                    .role(Role::ListItem)
                    .aria_label(format!("{path}, {} added, {} removed{}", file.insertions, file.deletions, if included { "" } else { ", excluded" }))
                    .gap_2()
                    .px_2()
                    .py_1()
                    .when(self.edits, |row| {
                        let path = path.clone();
                        row.child(Checkbox::new(("include", index)).accessibility_label(format!("Include {path}")).checked(included).on_change(cx.listener(move |this, included: &bool, _, cx| {
                            if *included { this.excluded.remove(&path) } else { this.excluded.insert(path.clone()) };
                            cx.notify();
                        })))
                    })
                    .child(div().flex_1().min_w_0().truncate().font_family(cx.theme().mono_font_family.clone()).text_xs().when(!included, |name| name.text_color(colors.muted_foreground)).child(path))
                    .child(if included { counts(file.insertions, file.deletions).into_any_element() } else { div().text_xs().text_color(colors.muted_foreground).child("Excluded").into_any_element() })
            })
            .collect();
        let empty = match (&self.status, &self.error) {
            (_, Some(error)) => Some(error.clone()),
            (None, None) => Some("Loading files...".into()),
            (Some(status), None) if status.working_tree.files.is_empty() => Some("none".into()),
            _ => None,
        };
        v_flex()
            .gap_1()
            .child(head)
            .children(empty.map(|text| div().text_color(colors.muted_foreground).child(text)))
            .when(!rows.is_empty(), |lines| {
                lines
                    .child(v_flex().id("commit-files").role(Role::List).aria_label("Files").max_h(px(200.)).overflow_y_scroll().rounded(px(8.)).border_1().border_color(colors.border).bg(colors.background).children(rows))
                    .child(h_flex().justify_between().child(div().text_xs().text_color(colors.muted_foreground).child(counted(count, "file"))).child(counts(added, removed)))
            })
    }
}

impl Render for Commit {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let branch = self.status.as_ref().and_then(|status| status.ref_name.clone());
        let is_default = self.status.as_ref().is_some_and(|status| status.is_default_ref);
        let is_ready = self.files().iter().any(|file| !self.excluded.contains(&file.path)) && !self.actions.read(cx).folder.read(cx).is_busy();
        let fact = |name: &'static str, value: String| h_flex().gap_2().child(div().w(px(56.)).flex_none().text_color(colors.muted_foreground).child(name)).child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(value));
        v_flex()
            .gap_3()
            .text_sm()
            .child(div().text_color(colors.muted_foreground).child("Review and confirm your commit. Leave the message blank to auto-generate one."))
            .child(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.muted)
                    .child(fact("Folder", self.name.to_string()))
                    .child(fact("Branch", branch.clone().unwrap_or_else(|| "(detached HEAD)".into())).when(is_default, |line| line.child(div().flex_1()).child(div().flex_none().text_xs().text_color(super::warning(cx)).child("Default branch"))))
                    .child(self.render_files(cx)),
            )
            .child(v_flex().gap_1().child(div().font_weight(FontWeight::MEDIUM).child("Commit message (optional)")).child(Textarea::new(&self.message).aria_label("Commit message (optional)").h(px(88.))))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(Button::new("cancel").outline().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("commit-new").outline().label("Commit on new branch").disabled(!is_ready).on_click(cx.listener(|this, _, window, cx| this.submit(true, window, cx))))
                    .child(Button::new("commit").primary().label("Commit").disabled(!is_ready).on_click(cx.listener(|this, _, window, cx| this.submit(false, window, cx)))),
            )
    }
}
