//! What can be set for one project: its name, where its threads start and its repositories.
use super::{THREADS, TERMINAL, Workspace, browse::{Browse, Chosen}, call, open_form};
use crate::{live::{Remote, commands::new_id}, settings::dialogs::{SHARED_PROJECT, confirm_removal}};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        radio::RadioGroup,
        switch::Switch,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::workspace::paths;
use rs3_wire::{
    generated::{OrchestrationProjectShell as Project, ThreadEnvMode, WorkspaceFolder, WorkspaceFolderState as FolderState, WorktreeLayoutCommand},
    methods::{ProjectsMutate, WorkspaceApproveLayoutCommands, WorkspaceLayoutCommands, WorkspaceListFolders},
};
use serde_json::{Value, json};
use std::sync::Arc;

pub struct ProjectSettings {
    space: Entity<Workspace>,
    key: SharedString,
    name: Entity<InputState>,
    folders: Vec<WorkspaceFolder>,
    commands: Vec<WorktreeLayoutCommand>,
    /// The folder box, while one is added.
    adds: Option<Entity<Browse>>,
}

/// Opens the settings of a project, by its key.
pub fn open(space: Entity<Workspace>, key: SharedString, window: &mut Window, cx: &mut App) {
    let Some((_, project)) = space.read(cx).project(&key, cx) else { return };
    let form = cx.new(|cx| {
        cx.observe(&space, |_, _, cx| cx.notify()).detach();
        let mut this = ProjectSettings { space, key, name: cx.new(|cx| InputState::new(window, cx).default_value(project.title)), folders: vec![], commands: vec![], adds: None };
        this.load(cx);
        this
    });
    let start = form.read(cx).name.focus_handle(cx);
    open_form("Project settings", 560., form, Some(start), |this, _, cx| this.rename(cx), window, cx);
}

impl ProjectSettings {
    fn project(&self, cx: &App) -> Option<(Arc<Remote>, Project)> {
        self.space.read(cx).project(&self.key, cx)
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some((remote, project)) = self.project(cx) else { return };
        cx.spawn(async move |this, cx| {
            let input = json!({ "projectId": project.id });
            let folders = call::<WorkspaceListFolders>(&remote, input.clone()).await.map(|found| found.folders).unwrap_or_default();
            let commands = call::<WorkspaceLayoutCommands>(&remote, input).await.map(|found| found.commands).unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                (this.folders, this.commands) = (folders, commands);
                cx.notify();
            });
        })
        .detach();
    }

    fn change(&mut self, change: Value, failure: &'static str, cx: &mut Context<Self>) {
        let Some((remote, project)) = self.project(cx) else { return };
        let mut input = json!({ "type": "project.update", "commandId": new_id(), "projectId": project.id });
        if let (Some(input), Value::Object(change)) = (input.as_object_mut(), change) {
            input.extend(change);
        }
        let space = self.space.clone();
        cx.spawn(async move |this, cx| {
            let result = call::<ProjectsMutate>(&remote, input).await;
            if let Err(error) = result {
                space.update(cx, |space, cx| space.fail(failure, error, cx));
            }
            let _ = this.update(cx, |this, cx| this.load(cx));
        })
        .detach();
    }

    fn rename(&mut self, cx: &mut Context<Self>) {
        let title = self.name.read(cx).value().trim().to_owned();
        if title.is_empty() {
            return self.space.update(cx, |space, cx| space.fail("Project title cannot be empty", "", cx));
        }
        self.change(json!({ "title": title }), "Failed to rename project", cx);
    }

    fn approve(&mut self, command: &WorktreeLayoutCommand, cx: &mut Context<Self>) {
        let Some((remote, project)) = self.project(cx) else { return };
        let text = (!command.approved).then(|| command.command.clone());
        let failure = if command.approved { "Could not revoke the approval" } else { "Could not approve the command" };
        let input = json!({ "projectId": project.id, "approvals": [{ "kind": command.kind, "command": text }] });
        let space = self.space.clone();
        cx.spawn(async move |this, cx| {
            let result = call::<WorkspaceApproveLayoutCommands>(&remote, input).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(now) => {
                    this.commands = now.commands;
                    cx.notify();
                }
                Err(error) => space.update(cx, |space, cx| space.fail(failure, error, cx)),
            });
        })
        .detach();
    }

    fn track(&mut self, path: String, cx: &mut Context<Self>) {
        self.adds = None;
        let path = paths::dispatchable(&path, None, paths::is_drive(&path));
        self.change(json!({ "trackFolders": [{ "path": path, "name": paths::title(&path) }] }), "Failed to add folder", cx);
        cx.notify();
    }

    /// `planProjectRemoval`: the server refuses if threads appeared that the question did not count.
    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((remote, project)) = self.project(cx) else { return };
        let (threads, sequence) = {
            let shell = remote.shell.lock().unwrap();
            let Some(shell) = shell.shell() else { return };
            (shell.threads.iter().filter(|thread| thread.project_id == project.id).cloned().collect::<Vec<_>>(), shell.snapshot_sequence)
        };
        let is_listed = |thread: &&rs3_wire::generated::OrchestrationV2ThreadShell| thread.lineage.relationship_to_parent != Some(rs3_wire::generated::RelationshipToParent::Subagent) && thread.lineage.side_chat != Some(true);
        let count = threads.iter().filter(is_listed).count();
        let title = if count > 0 { format!("Remove project \"{}\" and delete its {}?", project.title, super::counted(count, "thread")) } else { format!("Remove project \"{}\"?", project.title) };
        let fate = if count > 0 { "Those threads and any archived threads are deleted from rs3. Provider sessions are kept." } else { "Any archived threads are deleted from rs3. Provider sessions are kept." };
        let ids: Vec<String> = threads.into_iter().map(|thread| thread.id).collect();
        let space = self.space.clone();
        let is_shared = project.shared_id.as_ref().is_some_and(Option::is_some);
        let mut lines = vec![format!("Path: {}", project.workspace_root), fate.into(), "This removes only the project entries, not the files on disk.".into(), "This action cannot be undone.".into()];
        let input = json!({ "type": "project.delete", "commandId": new_id(), "projectId": project.id, "force": true, "expectedThreadIds": ids, "snapshotSequence": sequence });
        let remove = move |everywhere: bool, window: &mut Window, cx: &mut App| {
            let (remote, mut input) = (remote.clone(), input.clone());
            if everywhere {
                input["onAllNodes"] = true.into();
            }
            space.update(cx, |_, cx| {
                cx.spawn(async move |this, cx| {
                    if let Err(error) = call::<ProjectsMutate>(&remote, input).await {
                        let _ = this.update(cx, |space, cx| space.fail("Failed to remove project", error, cx));
                    }
                })
                .detach();
            });
            window.close_all_dialogs(cx);
        };
        if is_shared {
            lines.insert(2, SHARED_PROJECT.into());
            return confirm_removal(title, lines.join("\n"), "Remove only here", remove, window, cx);
        }
        let remove = std::rc::Rc::new(remove);
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let remove = remove.clone();
            dialog.title(title.clone()).description(v_flex().gap_1().children(lines.clone())).ok_text("Remove project").ok_variant(ButtonVariant::Danger).show_cancel(true).on_ok(move |_, window, cx| {
                remove(false, window, cx);
                false
            })
        });
    }

    fn render_repositories(&self, may: bool, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let rows: Vec<_> = self
            .folders
            .iter()
            .enumerate()
            .map(|(index, folder)| {
                let state = match folder.state {
                    FolderState::Git => "Git",
                    FolderState::Missing => "Missing",
                    _ => "Folder",
                };
                let path = folder.path.clone();
                h_flex()
                    .gap_2()
                    .child(v_flex().flex_1().min_w_0().child(folder.name.clone()).child(div().truncate().text_xs().text_color(muted).child(folder.path.clone())))
                    .child(div().text_xs().text_color(muted).child(if folder.discovered == Some(true) { format!("{state}, found inside the project") } else { state.to_owned() }))
                    .when(folder.discovered != Some(true), |line| {
                        line.child(Button::new(("untrack", index)).outline().xsmall().label("Remove").accessibility_label(format!("Remove {} from the project", folder.name)).disabled(!may).on_click(cx.listener(move |this, _, _, cx| this.change(json!({ "untrackFolders": [path] }), "Failed to remove folder", cx))))
                    })
            })
            .collect();
        let add = match &self.adds {
            Some(browse) => v_flex().gap_2().child(div().text_xs().text_color(muted).child("Track a repository or folder anywhere on this project's machine.")).child(browse.clone()).child(h_flex().justify_end().gap_2().child(Button::new("cancel-folder").outline().small().label("Cancel").on_click(cx.listener(|this, _, _, cx| {
                this.adds = None;
                cx.notify();
            }))).child(Button::new("track-folder").primary().small().label("Add folder").on_click(cx.listener(|this, _, _, cx| {
                if let Some(path) = this.adds.as_ref().map(|browse| browse.read(cx).path.clone()) {
                    this.track(path, cx);
                }
            })))).into_any_element(),
            None => h_flex().child(Button::new("add-folder").outline().small().icon(IconName::Plus).label("Add folder").disabled(!may).on_click(cx.listener(|this, _, window, cx| {
                let Some((remote, _)) = this.project(cx) else { return };
                let browse = cx.new(|cx| Browse::new(remote, window, cx));
                cx.subscribe(&browse, |this, browse, _: &Chosen, cx| {
                    let path = browse.read(cx).path.clone();
                    this.track(path, cx);
                })
                .detach();
                this.adds = Some(browse);
                cx.notify();
            }))).into_any_element(),
        };
        v_flex().gap_2().child(heading("Repositories")).children(rows).child(add).into_any_element()
    }
}

fn heading(text: &'static str) -> Div {
    div().font_weight(FontWeight::MEDIUM).child(text)
}

impl Render for ProjectSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((remote, project)) = self.project(cx) else { return div().text_sm().child("This project is no longer available.").into_any_element() };
        let muted = cx.theme().muted_foreground;
        let (may, may_approve) = (remote.may(THREADS), remote.may(TERMINAL));
        let line = |title: &'static str, text: &'static str| h_flex().gap_3().child(v_flex().flex_1().min_w_0().child(heading(title)).child(div().text_xs().text_color(muted).child(text)));
        let mode = match project.default_thread_env_mode.clone().flatten() {
            Some(ThreadEnvMode::Local) => 1,
            Some(ThreadEnvMode::Worktree) => 2,
            _ => 0,
        };
        let pinned = project.pinned_at.as_ref().is_some_and(Option::is_some);
        let commands: Vec<_> = self
            .commands
            .iter()
            .enumerate()
            .map(|(index, command)| {
                let held = command.clone();
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(v_flex().flex_1().min_w_0().child(div().text_xs().text_color(muted).child(format!("{} · {}", command.kind.as_str(), if command.approved { "Approved" } else { "Needs approval" }))).child(div().font_family(cx.theme().mono_font_family.clone()).text_xs().child(command.command.clone())))
                    .child(Button::new(("approve", index)).outline().xsmall().label(if command.approved { "Revoke" } else { "Approve" }).disabled(!may_approve).on_click(cx.listener(move |this, _, _, cx| this.approve(&held, cx))))
            })
            .collect();
        v_flex()
            .id("project-settings")
            .max_h(px(560.))
            .overflow_y_scroll()
            .gap_5()
            .text_sm()
            .child(v_flex().gap_1().child(heading("Name")).child(h_flex().gap_2().child(Input::new(&self.name).aria_label("Project name").disabled(!may)).child(Button::new("rename-project").outline().label("Rename").disabled(!may).on_click(cx.listener(|this, _, _, cx| this.rename(cx))))))
            .child(line("Pin", "Pinned projects come first in project pickers.").child(Switch::new("pin").accessibility_label("Pin project").checked(pinned).disabled(!may).on_change(cx.listener(|this, on: &bool, _, cx| this.change(json!({ "pinned": on }), "Failed to pin project", cx)))))
            .child(line("Pull automatically", "Keeps the checkout's branch up to date with its remote while nothing works in it.").child(Switch::new("auto-pull").accessibility_label("Pull automatically").checked(project.auto_pull == Some(true)).disabled(!may).on_change(cx.listener(|this, on: &bool, _, cx| this.change(json!({ "autoPull": on }), "Failed to update the project", cx)))))
            .child(v_flex().gap_2().child(heading("New threads start in")).child(RadioGroup::vertical("default-mode").disabled(!may).selected_index(Some(mode)).child("The environment's default").child("Current checkout").child("New worktree").on_change(cx.listener(|this, index: &usize, _, cx| {
                let mode = [Value::Null, "local".into(), "worktree".into()][*index].clone();
                this.change(json!({ "defaultThreadEnvMode": mode }), "Failed to update the project", cx);
            }))))
            .child(self.render_repositories(may, cx))
            .when(!commands.is_empty(), |lines| lines.child(v_flex().gap_2().child(heading("Worktree layout")).children(commands)))
            .child(line("Archive", "Hides the project from project pickers. Threads and files are kept.").child(Button::new("archive-project").outline().small().label("Archive").disabled(!may).on_click(cx.listener(|this, _, window, cx| {
                this.change(json!({ "archived": true }), "Failed to archive project", cx);
                window.close_dialog(cx);
            }))))
            .child(line("Remove project", "Deletes the project entry and its threads. Files on disk are not touched.").child(Button::new("remove-project").danger().small().label("Remove project").disabled(!may).on_click(cx.listener(|this, _, window, cx| this.remove(window, cx)))))
            .into_any_element()
    }
}
