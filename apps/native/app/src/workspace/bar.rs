//! Where a thread works: rows of the details card, and until it starts also a strip under the message box.
use super::{Event, GIT, Mode, Place, TERMINAL, THREADS, Workspace, branches::Branches, call, card, folder::Folder, projects::Projects};
use crate::{live::commands::on_thread, model::split, requests::Modes};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        popover::Popover,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::workspace::{branches, git, repositories};
use rs3_wire::{generated::{WorktreeLayoutCommand, WorktreeLayoutCommandKind as LayoutKind}, methods::{WorkspaceApproveLayoutCommands, WorkspaceLayoutCommands}};
use serde_json::{Value, json};

pub struct Bar {
    space: Entity<Workspace>,
    projects: Entity<Projects>,
    key: SharedString,
    branches: Option<Entity<Branches>>,
    folder: Option<(Entity<Folder>, Subscription)>,
    /// Commands of the project's own worktree layout that wait for the user's approval.
    unapproved: Vec<WorktreeLayoutCommand>,
    /// The branch last recorded for the thread, so one move is recorded once.
    recorded: Option<String>,
    automatic: bool,
    balancing: Option<Task<()>>,
    /// The permissions a new thread starts with, shown at the end of the strip.
    modes: Option<Entity<Modes>>,
}

/// A control of the strip: quiet until the pointer is over it.
pub(super) fn chip(id: &'static str, icon: impl Into<Icon>, label: impl Into<SharedString>, cx: &App) -> Button {
    let words = h_flex().gap(px(6.)).text_xs().child(icon.into().size(px(12.)).flex_none()).child(div().min_w_0().max_w(px(240.)).truncate().child(label.into()));
    Button::new(id).ghost().h(px(24.)).px_2().text_color(cx.theme().muted_foreground).child(words)
}

impl Bar {
    pub fn new(space: Entity<Workspace>, projects: Entity<Projects>, cx: &mut Context<Self>) -> Self {
        cx.observe(&space, |this, _, cx| {
            this.follow(cx);
            cx.notify();
        })
        .detach();
        Self { automatic: false, balancing: None, modes: None, space, projects, key: "".into(), branches: None, folder: None, unapproved: vec![], recorded: None }
    }

    pub fn show_modes(&mut self, modes: Entity<Modes>, cx: &mut Context<Self>) {
        cx.observe(&modes, |_, _, cx| cx.notify()).detach();
        self.modes = Some(modes);
    }

    pub fn open(&mut self, key: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.manual();
        self.key = key.clone();
        self.recorded = None;
        self.unapproved.clear();
        self.branches = (!key.is_empty()).then(|| cx.new(|cx| Branches::new(self.space.clone(), key, false, window, cx)));
        self.folder = None;
        self.follow(cx);
        if let Some(place) = self.place(cx) {
            self.space.update(cx, |space, cx| space.load_repositories(&place, cx));
            if place.thread.is_none() {
                self.load_commands(&place, cx);
            }
        }
        cx.notify();
    }

    fn place(&self, cx: &App) -> Option<Place> {
        self.space.read(cx).place(&self.key, cx)
    }

    /// Follows the folder the thread is in now.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(place) = self.place(cx) else { return self.folder = None };
        let folder = self.space.update(cx, |space, cx| space.folder(&place.remote, place.cwd(), cx));
        if self.folder.as_ref().is_some_and(|(held, _)| *held == folder) {
            return;
        }
        let observer = cx.observe(&folder, |this, folder, cx| {
            this.record_branch(&folder, cx);
            let key = this.key.clone();
            this.space.update(cx, |space, cx| space.apply_plan(&key, cx));
            cx.notify();
        });
        self.folder = Some((folder.clone(), observer));
        self.record_branch(&folder, cx);
        let key = self.key.clone();
        self.space.update(cx, |space, cx| space.apply_plan(&key, cx));
    }

    /// Keeps the branch a thread is filed under in step with its checkout.
    fn record_branch(&mut self, folder: &Entity<Folder>, cx: &mut Context<Self>) {
        let Some(place) = self.place(cx).filter(|place| place.thread.is_some() && place.remote.may(THREADS)) else { return };
        let Some(branch) = folder.read(cx).status.as_ref().and_then(|status| git::live_branch(place.branch.as_deref(), status)) else { return };
        if self.recorded.as_ref() == Some(&branch) || place.cwd() != folder.read(cx).cwd {
            return;
        }
        self.recorded = Some(branch.clone());
        // Someone else may record it first, which the server refuses and nobody has to hear about.
        let command = on_thread("thread.metadata.update", split(&place.key).1, json!({ "branch": branch, "expectedBranch": place.branch, "expectedWorktreePath": place.worktree }));
        cx.background_executor().spawn(async move { drop(place.remote.dispatch(command).await) }).detach();
    }

    fn load_commands(&mut self, place: &Place, cx: &mut Context<Self>) {
        let (remote, project, key) = (place.remote.clone(), place.project.id.clone(), place.key.clone());
        cx.spawn(async move |this, cx| {
            let Ok(found) = call::<WorkspaceLayoutCommands>(&remote, json!({ "projectId": project })).await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.key != key { return; }
                this.unapproved = found.commands.into_iter().filter(|command| !command.approved).collect();
                cx.notify();
            });
        })
        .detach();
    }

    fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.key.clone();
        self.space.update(cx, |space, cx| {
            space.plan(&key, |draft| {
                // A base for a worktree and the branch of a checkout do not mean the same.
                (draft.mode, draft.worktree, draft.branch, draft.is_remote) = (Some(mode), None, None, None);
            }, cx);
        });
        if mode == Mode::Worktree && !self.unapproved.is_empty() {
            self.ask_approval(window, cx);
        }
    }

    fn ask_approval(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.place(cx) else { return };
        let (view, commands, title) = (cx.entity(), self.unapproved.clone(), place.project.title.clone());
        window.open_alert_dialog(cx, move |dialog, _, cx| {
            let colors = cx.theme().colors;
            let rows = commands.iter().map(|command| {
                let when = if command.kind == LayoutKind::Create { "Runs when a worktree thread starts, and when its folder is restored" } else { "Runs when a thread's worktree is removed" };
                v_flex()
                    .gap_1()
                    .child(div().text_xs().text_color(colors.muted_foreground).child(when))
                    .child(div().p_2().rounded(px(8.)).border_1().border_color(colors.border).bg(colors.muted).font_family(cx.theme().mono_font_family.clone()).text_xs().child(command.command.clone()))
            });
            let text = format!("{title} sets up worktree threads with its own commands from rs3.json. They run on this environment's machine with your permissions, outside any agent sandbox. You are asked again whenever their text changes.");
            let (view, commands, remote, project) = (view.clone(), commands.clone(), place.remote.clone(), place.project.id.clone());
            let key = place.key.clone();
            dialog
                .width(px(560.))
                .title("Let this project run its worktree commands?")
                .description(v_flex().gap_3().child(text).children(rows))
                .ok_text("Approve and continue")
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    let approvals: Vec<Value> = commands.iter().map(|command| json!({ "kind": command.kind, "command": command.command })).collect();
                    let key = key.clone();
                    let (remote, input) = (remote.clone(), json!({ "projectId": project, "approvals": approvals }));
                    view.update(cx, |_, cx| {
                        cx.spawn(async move |this, cx| {
                            let result = call::<WorkspaceApproveLayoutCommands>(&remote, input).await;
                            let _ = this.update(cx, |this, cx| {
                                match result {
                                    Ok(_) if this.key != key => return,
                                    Ok(now) => this.unapproved = now.commands.into_iter().filter(|command| !command.approved).collect(),
                                    Err(error) => this.space.update(cx, |space, cx| space.fail("Could not approve the worktree commands", error, cx)),
                                }
                                cx.notify();
                            });
                        })
                        .detach();
                    });
                    true
                })
        });
    }

    /// The same repository on the machines this device knows: the one shown first.
    fn machines(&self, place: &Place, cx: &App) -> Vec<(SharedString, SharedString)> {
        let space = self.space.read(cx);
        let model = space.model.read(cx);
        let identity = |project: &rs3_wire::generated::OrchestrationProjectShell| project.repository_identity.as_ref().and_then(Option::as_ref).map(|identity| identity.canonical_key.clone());
        let own = identity(&place.project);
        model
            .environments
            .iter()
            .filter_map(|known| {
                let name = model.name(known);
                if known.id == place.remote.id.as_str() {
                    return Some((place.project_key(), name));
                }
                let remote = space.remote(&format!("{}/", known.id), cx)?;
                let shell = remote.shell.lock().unwrap();
                let twin = shell.shell()?.projects.iter().find(|project| own.is_some() && identity(project) == own)?;
                Some((remote.key(&twin.id), name))
            })
            .collect()
    }

    pub(super) fn render_machine(&self, place: &Place, in_card: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let space = self.space.read(cx);
        let several = space.model.read(cx).environments.len() > 1;
        let machines = self.machines(place, cx);
        let (_, name) = machines.iter().find(|(project, _)| *project == place.project_key())?.clone();
        if place.thread.is_some() || !several {
            return in_card.then(|| card::fact("machine", IconName::Laptop, name.clone(), format!("Runs on {name}"), cx));
        }
        let auto = self.eligible(place, cx) && machines.len() > 1 && crate::preferences::get(cx).client.get("loadBalancingEnabled").is_some_and(|v| v == true);
        let (view, current, from) = (cx.entity(), place.project_key(), place.key.clone());
        let button = if in_card { card::button("machine", IconName::Laptop, name.clone(), true, cx) } else { chip("machine", IconName::Laptop, name.clone(), cx) };
        let button = button.accessibility_label(format!("Run on {name}"));
        let menu = button.dropdown_menu_with_anchor(if in_card { Anchor::TopLeft } else { Anchor::BottomLeft }, move |menu, _, _| {
            let menu = menu.label("Run on");
            let menu = if auto {
                let view = view.clone();
                menu.item(PopupMenuItem::new("Auto balance").on_click(move |_, _, cx| view.update(cx, |bar, cx| { bar.balance(true, None, cx); })))
            } else { menu };
            let menu = machines.iter().fold(menu, |menu, (project, name)| {
                let (view, project, is_current, from) = (view.clone(), project.clone(), *project == current, from.clone());
                menu.item(PopupMenuItem::new(name.clone()).checked(is_current).on_click(move |_, _, cx| {
                    view.update(cx, |bar, _| bar.manual());
                    if !is_current {
                        view.update(cx, |this, cx| this.space.update(cx, |_, cx| cx.emit(Event::Move { from: from.clone(), project: project.clone(), automatic: false, send: None })));
                    }
                }))
            });
            let (view, project) = (view.clone(), current.clone());
            menu.separator().item(PopupMenuItem::new("Add to another machine").icon(IconName::Plus).on_click(move |_, window, cx| {
                let projects = view.read(cx).projects.clone();
                projects.update(cx, |projects, cx| projects.open_copy(&project, window, cx));
            }))
        });
        Some(menu.into_any_element())
    }

    pub(super) fn render_workspace(&self, place: &Place, in_card: bool, cx: &mut Context<Self>) -> AnyElement {
        let worktree = place.worktree.as_deref();
        let icon = |worktree: bool| if worktree { IconName::FolderGit2 } else { IconName::Folder };
        if place.thread.is_some() {
            let label = branches::locked_label(worktree, place.mode);
            return card::fact("workspace", icon(worktree.is_some()), label, format!("Works in {}", place.cwd()), cx);
        }
        let label = match place.mode {
            Mode::Worktree if worktree.is_none() => branches::mode_label(Mode::Worktree),
            _ => branches::workspace_label(worktree),
        };
        let used = {
            let shell = place.remote.shell.lock().unwrap();
            let threads = shell.shell().map(|shell| shell.threads.iter().filter(|thread| thread.project_id == place.project.id).map(|thread| (thread.branch.clone(), thread.worktree_path.clone(), crate::live::rows::millis(&thread.updated_at))).collect::<Vec<_>>());
            branches::previous_worktree(threads.unwrap_or_default().into_iter(), worktree)
        };
        let (view, mode, has_worktree) = (cx.entity(), place.mode, worktree.is_some());
        let icon = icon(mode == Mode::Worktree);
        let button = if in_card { card::button("workspace", icon, label, true, cx) } else { chip("workspace", icon, label, cx) };
        button
            .accessibility_label(format!("Workspace: {label}"))
            .dropdown_menu_with_anchor(if in_card { Anchor::TopLeft } else { Anchor::BottomLeft }, move |menu, _, _| {
                let choose = |mode: Mode| {
                    let view = view.clone();
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| view.update(cx, |this, cx| this.set_mode(mode, window, cx))
                };
                let menu = menu.label("Workspace").when(has_worktree, |menu| menu.item(PopupMenuItem::new("Current worktree").icon(IconName::FolderGit2).checked(true)));
                let menu = menu
                    .item(PopupMenuItem::new("Current checkout").icon(IconName::Folder).checked(mode == Mode::Local && !has_worktree).on_click(choose(Mode::Local)))
                    .item(PopupMenuItem::new("New worktree").icon(IconName::FolderGit2).checked(mode == Mode::Worktree && !has_worktree).on_click(choose(Mode::Worktree)));
                let Some((branch, path)) = used.clone() else { return menu };
                let view = view.clone();
                menu.item(PopupMenuItem::new(branches::previous_label(branch.as_deref())).icon(IconName::Undo2).on_click(move |_, _, cx| {
                    view.update(cx, |this, cx| {
                        let (branch, path, key) = (branch.clone(), path.clone(), this.key.clone());
                        this.space.update(cx, |space, cx| space.plan(&key, |draft| (draft.mode, draft.worktree, draft.branch) = (Some(Mode::Worktree), Some(path), branch), cx));
                    });
                }))
            })
            .into_any_element()
    }

    /// Which of the project's repositories a new worktree takes.
    fn render_repositories(&self, place: &Place, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !Branches::picks_base(place) {
            return None;
        }
        let space = self.space.read(cx);
        let choices = repositories::choices(space.tracked.get(&place.project_key())?);
        if choices.is_empty() {
            return None;
        }
        let selection = repositories::select(Some(&choices), space.draft(&self.key).repositories.as_deref());
        let muted = cx.theme().muted_foreground;
        let trigger = chip("repositories", IconName::Library, selection.label.clone(), cx).accessibility_label(format!("Repositories: {}", selection.label));
        let rows: Vec<_> = choices
            .iter()
            .enumerate()
            .map(|(index, choice)| {
                let (space, key, path, selected, all) = (self.space.clone(), self.key.clone(), choice.path.clone(), selection.selected.clone(), choices.clone());
                Checkbox::new(("repository", index)).label(choice.name.clone()).checked(selection.selected.contains(&choice.path)).on_change(move |on: &bool, _, cx| {
                    let kept = all.iter().map(|choice| &choice.path).filter(|other| if **other == path { *on } else { selected.contains(other) }).cloned().collect();
                    space.update(cx, |space, cx| space.plan(&key, |draft| draft.repositories = Some(kept), cx));
                })
            })
            .collect();
        Some(
            Popover::new("repository-picker")
                .anchor(Anchor::BottomLeft)
                .trigger(trigger)
                .child(v_flex().w(px(260.)).gap_2().text_sm().child(div().text_xs().text_color(muted).child("Each gets its own worktree")).child(v_flex().id("repository-list").max_h(px(260.)).overflow_y_scroll().gap_2().children(rows)))
                .into_any_element(),
        )
    }
}

impl Render for Bar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A started thread shows this in its details.
        let Some(place) = self.place(cx).filter(|place| place.thread.is_none()) else { return div().into_any_element() };
        let status = self.folder.as_ref().and_then(|(folder, _)| folder.read(cx).status.clone());
        let tracks = self.space.read(cx).tracked.get(&place.project_key()).is_some_and(|folders| !repositories::choices(folders).is_empty());
        let has_git = status.as_ref().is_none_or(|status| status.is_repo);
        let asks = place.thread.is_none() && place.mode == Mode::Worktree && !self.unapproved.is_empty();
        let may_approve = place.remote.may(TERMINAL);
        let gutter = if crate::titlebar::room(window).width < px(640.) { 12. } else { 48. };
        let counts = status.as_ref().filter(|status| status.ahead_count > 0 || status.behind_count > 0).map(|status| {
            let label = format!("{} ahead, {} behind", status.ahead_count, status.behind_count);
            h_flex()
                .id("divergence")
                .role(Role::Label)
                .aria_label(label.clone())
                .gap_1()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .when(status.ahead_count > 0, |line| line.child(format!("↑{}", status.ahead_count)))
                .when(status.behind_count > 0, |line| line.child(format!("↓{}", status.behind_count)))
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(window, cx))
        });
        let line = h_flex()
            .id("context")
            .role(Role::Group)
            .aria_label("Workspace")
            .flex_wrap()
            .w_full()
            .max_w(px(crate::theme::CONTENT_WIDTH))
            .px_2()
            .gap_1()
            .children(self.render_machine(&place, false, cx))
            .children(self.render_limits(&place, cx))
            .when(has_git || tracks, |line| line.child(self.render_workspace(&place, false, cx)))
            .children(self.render_repositories(&place, cx))
            .when(asks, |line| {
                line.child(Button::new("approve").outline().xsmall().icon(IconName::TriangleAlert).label("Review worktree commands").tooltip(if may_approve { "The project's own worktree commands need your approval" } else { "This connection may not approve commands" }).on_click(cx.listener(move |this, _, window, cx| if may_approve { this.ask_approval(window, cx) })))
            })
            .child(div().flex_1())
            .children(counts)
            .children(self.branches.clone().filter(|_| has_git && (place.remote.may(GIT) || place.thread.is_none())))
            .children(self.modes.as_ref().filter(|modes| !modes.read(cx).is_empty()).map(|modes| {
                let (icon, name) = (modes.read(cx).icon(), modes.read(cx).name());
                Modes::popover(modes, chip("permissions", icon, name, cx).tooltip(crate::keys::hint("Permissions", "composer.mode", cx)), cx)
            }));
        div().w_full().flex().justify_center().px(px(gutter)).mt(px(-12.)).pb(px(20.)).child(line).into_any_element()
    }
}

/// Whether an id names a thread that has not started.
pub fn is_new(key: &str) -> bool {
    split(key).1.starts_with("new:")
}

impl Bar {
    fn eligible(&self, place: &Place, cx: &App) -> bool {
        let space = self.space.read(cx);
        let draft = space.draft(&place.key);
        place.thread.is_none() && place.worktree.is_none() && place.branch.is_none() && draft.repositories.is_none()
            && space.live.read(cx).configured(&place.remote.id).and_then(|config| config.scratch).as_ref() != Some(&place.project.workspace_root)
            && crate::preferences::get(cx).client.get("sidebarProjectGroupingMode").is_none_or(|m| m != "separate")
    }

    fn manual(&mut self) {
        self.automatic = false;
        self.balancing = None;
    }

    pub fn automatic(&mut self) {
        self.automatic = true;
    }

    pub fn balance(&mut self, explicit: bool, send: Option<String>, cx: &mut Context<Self>) -> bool {
        if send.is_some() && !self.automatic { return false; }
        let Some(place) = self.place(cx).filter(|place| self.eligible(place, cx)) else { return false };
        let machines = self.machines(&place, cx);
        if machines.len() < 2 { return false; }
        let space = self.space.read(cx);
        let live = space.live.read(cx);
        let Some(selection) = live.offer(&place.key, cx).map(|offer| offer.setup.selection) else { return false };
        self.automatic = true;
        let weights = crate::preferences::get(cx).client.get("loadBalancingWeights");
        let mut candidates = vec![];
        for (project, _) in machines {
            let (env, id) = split(&project);
            let weight = weights.and_then(|w| w[env].as_f64()).unwrap_or(50.);
            if weight <= 0. || !space.model.read(cx).environment(&project).is_some_and(|e| e.link == crate::model::Link::Connected) { continue; }
            let Some(remote) = live.remote(&project).filter(|remote| remote.may(THREADS)) else { continue };
            let always_on = {
                let facts = remote.facts.lock().unwrap();
                let Some(provider) = facts.providers.iter().find(|p| p.instance_id == selection.instance.as_ref()) else { continue };
                let enabled = facts.settings["projectSettingsOverrides"][id]["providerInstances"][&provider.instance_id]["enabled"].as_bool().unwrap_or(provider.enabled);
                if !enabled || !provider.installed || provider.status.as_str() == "error" || provider.auth.status.as_str() == "unauthenticated" || provider.availability.as_ref().is_some_and(|a| a.as_str() == "unavailable") { continue; }
                facts.always_on != Some(false)
            };
            candidates.push((project, remote, weight, always_on));
        }
        let read = live.runtime().spawn(async move {
            let reads = candidates.into_iter().map(|(project, remote, weight, stays)| async move {
                let resources = call::<rs3_wire::methods::ServerGetHostResources>(&remote, json!({}));
                let snapshot = tokio::time::timeout(std::time::Duration::from_secs(5), resources).await.ok()?.ok()?;
                let cpu = snapshot.cpu_utilization?.0;
                let memory = snapshot.available_memory_bytes as f64 / snapshot.total_memory_bytes as f64;
                if snapshot.cpu_count <= 0 || snapshot.total_memory_bytes <= 0 || cpu >= 0.95 || memory <= 0.05 { return None; }
                Some((project, stays, weight * snapshot.cpu_count as f64 * (1. - cpu) * memory))
            });
            let mut best = None;
            for (project, stays, score) in futures::future::join_all(reads).await.into_iter().flatten() {
                if best.as_ref().is_none_or(|(_, prior, value)| stays > *prior || stays == *prior && score > *value) {
                    best = Some((project, stays, score));
                }
            }
            best.map(|(project, _, _)| project)
        });
        self.balancing = Some(cx.spawn(async move |bar, cx| {
            let selected = read.await.ok().flatten();
            let _ = bar.update(cx, |bar, cx| {
                let Some(now) = bar.place(cx).filter(|p| p.key == place.key && p.mode == place.mode && bar.eligible(p, cx)) else { return };
                let space = bar.space.read(cx);
                if space.live.read(cx).offer(&now.key, cx).is_none_or(|offer| offer.setup.selection != selection) { return; }
                let selected = selected.filter(|project| space.model.read(cx).environment(project).is_some_and(|e| e.link == crate::model::Link::Connected));
                bar.space.update(cx, |space, cx| match selected {
                    Some(project) if send.is_some() || project != now.project_key() => {
                        cx.emit(Event::Move { from: now.key, project, automatic: true, send });
                    }
                    Some(_) if explicit => space.tell("Auto balance", "This machine is the best available choice.", cx),
                    None => space.fail("Auto balance unavailable", "No eligible machine reported enough free resources. Choose a machine manually.", cx),
                    _ => {}
                });
            });
        }));
        true
    }

    fn render_limits(&self, place: &Place, cx: &App) -> Option<AnyElement> {
        let selection = self.space.read(cx).live.read(cx).offer(&place.key, cx)?.setup.selection;
        let facts = place.remote.facts.lock().unwrap();
        let provider = facts.providers.iter().find(|p| p.instance_id == selection.instance.as_ref())?;
        let limits = provider.usage_limits.as_ref()?;
        let windows = limits.windows.iter().filter(|w| w.model_ids.as_ref().is_none_or(|ids| ids.is_empty() || ids.iter().any(|id| id == selection.model.as_ref())));
        let labels: Vec<_> = windows.map(|w| {
            let (percent, unit) = crate::forge::limit(w.used_percent.0, cx);
            format!("{} {percent}% {unit}", w.label)
        }).collect();
        let first = labels.first()?.clone();
        let tip = labels.join(" · ");
        drop(facts);
        Some(chip("thread-limits", IconName::Gauge, first, cx).tooltip(tip).on_click(|_, window, cx| crate::keys::run("usage.open", window, cx)).into_any_element())
    }
}
