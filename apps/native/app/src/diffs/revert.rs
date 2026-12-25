//! "Edit from here": takes a thread back to before a message, and its files too if asked.
use crate::{
    app::show,
    live::{Live, Notice, Rewind},
    model::Link,
};
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogFooter,
        v_flex,
    },
    *,
};
use rs3_core::diff::Restore;
use rs3_wire::methods::WorkspaceTaskFolder;
use serde_json::json;
use std::rc::Rc;

pub enum Step {
    Started,
    /// `text` goes back to the composer; None when nothing was rewound.
    Ended { thread: SharedString, text: Option<SharedString>, files: Vec<(crate::model::Attachment, Vec<u8>)> },
}

/// Puts the message back where it was written, if the thread went back.
pub fn give_back(step: Step, window: &mut Window, cx: &mut App) {
    let Step::Ended { thread, text: Some(text), files } = step else { return };
    let Some(composer) = crate::desktop::composer(&thread, cx) else { return };
    let attachments = composer.read(cx).attachments.clone();
    attachments.update(cx, |attachments, cx| attachments.return_files(&thread, files, cx));
    composer.update(cx, |composer, cx| composer.give_back(&thread, &text, window, cx));
}

fn refuse(text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    show(&Notice { title: "Could not edit from here".into(), text: text.into(), is_error: true, copy: None, open: None }, window, cx);
}

/// Why the thread cannot go back now. A turn can start, or the connection drop, while the question is open.
fn obstacle(live: &Entity<Live>, thread: &str, cx: &App) -> Option<String> {
    let model = live.read(cx).model.read(cx);
    match model.environment(thread) {
        Some(known) if known.link != Link::Connected => Some(format!("Reconnect {} before reverting checkpoints.", model.name(known))),
        None => Some("The environment is not connected.".into()),
        _ if model.thread(thread).is_some_and(|thread| thread.running) => Some("Interrupt the current turn before reverting checkpoints.".into()),
        _ => None,
    }
}

pub fn confirm(live: Entity<Live>, thread: SharedString, message: &str, window: &mut Window, cx: &mut App, tell: impl Fn(Step, &mut Window, &mut App) + 'static) {
    if let Some(reason) = obstacle(&live, &thread, cx) {
        return refuse(reason, window, cx);
    }
    let Some(rewind) = live.read(cx).rewind(&thread, message) else { return refuse("The thread has changed. Select a message to rewind again.", window, cx) };
    live.update(cx, |live, _| live.learn_comments(&thread, &rewind.message));
    let restore = cx.new(|_| rewind.restore);
    if let Some(folder) = &rewind.task_folder {
        let asked = live.read(cx).call::<WorkspaceTaskFolder>(&thread, json!({ "worktreePath": folder }), cx);
        let (restore, live, thread, number) = (restore.downgrade(), live.clone(), thread.clone(), rewind.number);
        window
            .spawn(cx, async move |cx| {
                let found = asked.await.ok().and_then(|found| serde_json::to_value(found).ok());
                let is_worktree = found.and_then(|found| found["taskFolder"]["projectIsWorktree"].as_bool());
                let _ = cx.update(|window, cx| {
                    let known = live.read(cx).restore_in(&thread, number, is_worktree);
                    let _ = restore.update(cx, |restore, _| *restore = known);
                    window.refresh();
                });
            })
            .detach();
    }
    let has_worktree = live.read(cx).has_worktree(&thread);
    let tell = Rc::new(tell);
    window.open_dialog(cx, move |dialog, _, cx| {
        let known = *restore.read(cx);
        let is_repositories = known == Some(Restore::Repositories);
        let text = if is_repositories {
            "Rewind chat to before this message. Your prompt returns to the composer. “Revert repositories too” also undoes your own edits in this thread’s repository worktrees. Files in the project folder itself stay as they are."
        } else {
            "Rewind chat to before this message. Your prompt returns to the composer. “Revert files too” also undoes your own edits."
        };
        let why = known.is_none().then_some(if has_worktree { "There is no snapshot of the files from before this message." } else { "Files can only be reverted in a thread that has its own worktree." });
        let act = |restores: bool| {
            let (live, thread, rewind, tell) = (live.clone(), thread.clone(), rewind.clone(), tell.clone());
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                window.close_dialog(cx);
                if let Some(reason) = obstacle(&live, &thread, cx) {
                    return refuse(reason, window, cx);
                }
                if restores && known.is_none() {
                    return;
                }
                run(&live, &thread, &rewind, if restores { known } else { None }, tell.clone(), window, cx);
            }
        };
        let footer = DialogFooter::new()
            .child(Button::new("cancel").outline().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
            .child(Button::new("revert-files").danger().outline().label(if is_repositories { "Revert repositories too" } else { "Revert files too" }).disabled(known.is_none()).on_click(act(true)))
            .child(Button::new("revert-chat").primary().label("Revert and keep changes").on_click(act(false)));
        dialog.title("Edit from here?").w(px(540.)).child(v_flex().gap_2().text_sm().text_color(cx.theme().muted_foreground).child(text).children(why)).footer(footer)
    });
}

fn run(live: &Entity<Live>, thread: &SharedString, rewind: &Rewind, restore: Option<Restore>, tell: Rc<impl Fn(Step, &mut Window, &mut App) + 'static>, window: &mut Window, cx: &mut App) {
    tell(Step::Started, window, cx);
    // A rollback can remove the only references to these assets. Fetch them first,
    // then recheck the checkpoint before dispatching the rollback.
    let server = live.read(cx).server(thread);
    let attachments = rewind.attachments.clone();
    let fetch = live.read(cx).runtime().spawn(async move {
        let mut files = vec![];
        for file in attachments {
            let server = server.clone().ok_or("The environment is not connected.")?;
            let bytes = crate::attachments::fetch(server, file.id.to_string(), file.name.to_string(), file.mime.to_string(), file.size).await?;
            files.push((file, bytes));
        }
        Ok::<_, String>(files)
    });
    let (live, rewind) = (live.clone(), rewind.clone());
    let text = rewind.text.clone();
    let thread = thread.clone();
    cx.spawn(async move |cx| {
        let ended = match fetch.await.unwrap_or_else(|error| Err(error.to_string())) {
            Ok(files) => {
                let work = cx.update(|cx| live.read(cx).take_back_to(&rewind, restore, cx));
                work.await.map(|left| (left, files))
            }
            Err(error) => Err(format!("Could not restore the attachments. {error}").into()),
        };
        let Some((owner, _)) = cx.update(|cx| crate::desktop::owner(&thread, cx)) else { return };
        let _ = owner.update(cx, |_, window, cx| match ended {
            Ok((left, files)) => {
                tell(Step::Ended { thread, text: Some(text), files }, window, cx);
                if !left.is_empty() {
                    let keeps = if left.len() == 1 { "it keeps" } else { "they keep" };
                    let text = format!("{} had no snapshot from before these turns, so {keeps} the changes. Check the uncommitted changes there.", names(&left));
                    show(&Notice { title: "Some repositories were not rewound".into(), text: text.into(), is_error: false, copy: None, open: None }, window, cx);
                }
            }
            Err(reason) => {
                tell(Step::Ended { thread, text: None, files: vec![] }, window, cx);
                refuse(reason, window, cx);
            }
        });
    })
    .detach();
}

fn names(names: &[String]) -> String {
    match names {
        [rest @ .., last] if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.concat(),
    }
}
