//! Only a checkout with no other users can go away with its thread.
use super::{GIT, THREADS, Live, Remote, call, on_thread, split};
use crate::live::{Notice, commands::Outcome};
use gpui_kit::{component::{WindowExt as _, button::{Button, ButtonVariants as _}, h_flex}, *};
use rs3_core::{state::Shell, workspace::paths};
use rs3_wire::{generated::OrchestrationV2ShellStreamItem, methods::{OrchestrationGetArchivedShellSnapshot, OrchestrationSubscribeShell, VcsRemoveWorktree}};
use serde_json::json;
use std::{sync::Arc, time::Duration};

#[derive(Clone, PartialEq)]
struct Checkout {
    project: String,
    root: String,
    path: String,
}

impl Checkout {
    fn safe(&self, shell: &Shell, except: Option<&str>) -> bool {
        let inside = |path: &str| paths::relative_file(path, &self.path).is_some();
        paths::is_absolute(&self.path)
            && !paths::leaf(&self.path).is_empty()
            && shell.projects.iter().any(|project| project.id == self.project && project.workspace_root == self.root)
            && !shell.projects.iter().any(|project| inside(&project.workspace_root))
            && !shell.threads.iter().chain(&shell.archived_threads).any(|thread| {
                Some(thread.id.as_str()) != except && thread.deleted_at.is_none() && thread.worktree_path.as_deref().is_some_and(inside)
            })
    }

    fn of(shell: &Shell, id: &str) -> Option<Self> {
        let thread = shell.threads.iter().chain(&shell.archived_threads).find(|thread| thread.id == id && thread.deleted_at.is_none())?;
        let root = shell.projects.iter().find(|project| project.id == thread.project_id)?.workspace_root.clone();
        let checkout = Self { project: thread.project_id.clone(), root, path: thread.worktree_path.clone()? };
        checkout.safe(shell, Some(id)).then_some(checkout)
    }
}

async fn snapshot(remote: &Remote) -> Option<Shell> {
    let input = serde_json::from_value(json!({})).ok()?;
    let mut stream = remote.environment.stream::<OrchestrationSubscribeShell>(&input).ok()?;
    let OrchestrationV2ShellStreamItem::Snapshot(item) = stream.next().await?.ok()?.0 else { return None };
    let mut shell = item.snapshot;
    let archive = call::<OrchestrationGetArchivedShellSnapshot>(remote, json!({})).await.ok()?.0;
    shell.archived_threads.extend(archive.threads);
    shell.projects.extend(archive.projects);
    Some(shell)
}

async fn checked(remote: &Remote) -> Option<Shell> {
    tokio::time::timeout(Duration::from_secs(30), snapshot(remote)).await.ok()?
}

async fn delete(remote: Arc<Remote>, id: String, checkout: Option<Checkout>) -> Result<(), String> {
    if let Some(target) = &checkout {
        let now = checked(&remote).await.and_then(|shell| Checkout::of(&shell, &id));
        if now.as_ref() != Some(target) || !remote.may(GIT) {
            return Err("The worktree changed or could not be checked. Nothing was deleted.".into());
        }
    }
    match remote.dispatch(on_thread("thread.delete", &id, json!({}))).await {
        Outcome::Done => {}
        Outcome::Refused(error) => return Err(error),
        Outcome::Unknown => return Err("No answer to the deletion request. Check the thread list before trying again.".into()),
        Outcome::NotConnected => return Err("The environment is not connected.".into()),
    }
    if let Some(target) = checkout {
        if !remote.may(GIT) || !checked(&remote).await.is_some_and(|shell| target.safe(&shell, None)) {
            return Err("Thread deleted. The worktree was kept because it may still be in use.".into());
        }
        call::<VcsRemoveWorktree>(&remote, json!({"cwd": target.root, "path": target.path, "force": true})).await
            .map_err(|error| format!("Thread deleted. Could not remove its worktree. {error}"))?;
    }
    Ok(())
}

pub fn confirm_delete(live: Entity<Live>, key: SharedString, window: &mut Window, cx: &mut App) {
    let Some(remote) = live.read(cx).remote(&key).filter(|remote| remote.may(THREADS)) else { return };
    let id = split(&key).1.to_owned();
    let scratch = live.read(cx).configured(&remote.id).and_then(|config| config.scratch);
    let handle = live.read(cx).runtime();
    let check = {
        let (remote, id) = (remote.clone(), id.clone());
        handle.spawn(async move {
            if !remote.may(GIT) { return None; }
            let target = Checkout::of(&checked(&remote).await?, &id)?;
            let cleanup = remote.setting(&target.project, "worktreeCleanup");
            let automatic = match cleanup["mode"].as_str() {
                Some("off") => false,
                Some("custom") => cleanup["rules"]["worktreeOnDelete"] == true,
                _ => remote.setting(&target.project, "storageCleanup")["worktreeOnDelete"] == true,
            };
            (!automatic && scratch.as_deref().is_none_or(|path| paths::comparable(path) != paths::comparable(&target.root))).then_some(target)
        })
    };
    window.spawn(cx, async move |cx| {
        let checkout = check.await.ok().flatten();
        let _ = cx.update(|window, cx| window.open_dialog(cx, move |dialog, _, _| {
            let action = |target: Option<Checkout>| {
                let (remote, id, live, handle) = (remote.clone(), id.clone(), live.clone(), handle.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    window.close_dialog(cx);
                    let live = live.clone();
                    let task = handle.spawn(delete(remote.clone(), id.clone(), target.clone()));
                    cx.spawn(async move |cx| {
                        if let Err(message) = task.await.unwrap_or_else(|error| Err(error.to_string())) {
                            live.update(cx, |live, cx| live.notify(Notice::error("Thread deletion", message), cx));
                        }
                    }).detach();
                }
            };
            let buttons = h_flex().flex_wrap().gap_2().justify_end()
                .child(Button::new("cancel").label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                .child(Button::new("delete").danger().label("Delete thread").on_click(action(None)))
                .children(checkout.clone().map(|target| Button::new("delete-both").danger().label("Delete thread and worktree").on_click(action(Some(target)))));
            dialog.title("Delete thread?").w(px(560.)).child("This permanently deletes the conversation.")
                .children(checkout.as_ref().map(|target| div().py_2().child(format!("This thread alone uses {}. Removing the worktree also deletes any uncommitted changes there.", target.path))))
                .child(buttons)
        }));
    }).detach();
}
