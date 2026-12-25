//! Links the system opens with the app, and apps started a second time.
use super::windows;
use crate::app::Shell;
use gpui_kit::{component::WindowExt as _, *};
use rs3_core::{
    host::{
        instance::{self, Instance},
        links::{self, Link},
    },
    store::Store,
};
use std::{io, time::Duration};

const LOOK_EVERY: Duration = Duration::from_millis(100);
/// A link may come before the thread list has loaded.
const THREAD_LIMIT: Duration = Duration::from_secs(30);

/// The links this start brought.
#[derive(Default)]
pub struct Links(pub Vec<String>);

/// Finds out whether the app runs already. `None` if it does and has the links now.
pub fn claim(store: &io::Result<Store>) -> Option<(Option<Instance>, Links)> {
    let links: Vec<String> = std::env::args().skip(1).filter(|argument| links::parse(argument).is_some()).collect();
    // Without a folder of its own the app shows only an error.
    let Ok(store) = store else { return Some((None, Links(links))) };
    let instance = instance::claim(&store.directory, &links)?;
    Some((Some(instance), Links(links)))
}

pub fn init(instance: Option<Instance>, cx: &mut App) {
    links::register();
    let Some(instance) = instance else { return };
    let (sender, mut calls) = futures::channel::mpsc::unbounded();
    std::thread::spawn(move || {
        // All of it moves in here, because its lock holds the folder until the app ends.
        let instance = instance;
        while let Ok(links) = instance.calls.recv() {
            if sender.unbounded_send(links).is_err() {
                return;
            }
        }
    });
    cx.spawn(async move |cx| {
        use futures::StreamExt as _;
        while let Some(links) = calls.next().await {
            cx.update(|cx| open(Links(links), cx));
        }
    })
    .detach();
}

/// Shows the main window and does what the links ask for.
pub fn open(links: Links, cx: &mut App) {
    windows::with_main(cx, move |shell, window, cx| {
        window.activate_window();
        for link in links.0.iter().filter_map(|link| links::parse(link)) {
            follow(shell, link, window, cx);
        }
    });
}

fn follow(shell: &mut Shell, link: Link, window: &mut Window, cx: &mut Context<Shell>) {
    match link {
        Link::Pair { address, origin } => {
            let live = shell.live.clone();
            // Any page can offer such a link, and its code works only once.
            window.open_alert_dialog(cx, move |dialog, _, _| {
                let (live, address) = (live.clone(), address.clone());
                dialog.title(format!("Add the backend at {origin}?")).description("Its threads will appear in this app.").ok_text("Add").show_cancel(true).on_ok(move |_, _, cx| {
                    live.update(cx, |live, cx| live.pair(address.clone(), cx));
                    true
                })
            });
        }
        Link::New { prompt } => {
            let project = shell.model.read(cx).projects.first().map(|project| project.id.clone());
            match project {
                Some(project) => {
                    let draft = shell.live.update(cx, |live, cx| live.draft(&project, cx));
                    shell.open(draft, window, cx);
                    write(shell, prompt, window, cx);
                }
                None => window.push_notification(component::notification::Notification::error("Add a project first, then open the link again.").title("Could not open the link"), cx),
            }
        }
        Link::Thread { environment, thread, prompt } => {
            let key = SharedString::from(format!("{environment}/{thread}"));
            cx.spawn_in(window, async move |this, cx| {
                let mut waited = Duration::ZERO;
                loop {
                    let is_known = this.read_with(cx, |shell, cx| shell.model.read(cx).thread(&key).is_some()).unwrap_or(true);
                    if is_known || waited > THREAD_LIMIT {
                        break;
                    }
                    cx.background_executor().timer(LOOK_EVERY).await;
                    waited += LOOK_EVERY;
                }
                let _ = this.update_in(cx, |shell, window, cx| {
                    if shell.model.read(cx).thread(&key).is_none() {
                        return window.push_notification(component::notification::Notification::error("This device does not know that thread. Add its environment first.").title("Could not open the link"), cx);
                    }
                    if shell.live.read(cx).is_popped(&key) {
                        return windows::with_thread(&key, cx, move |shell, window, cx| {
                            window.activate_window();
                            write(shell, prompt, window, cx);
                        });
                    }
                    shell.open(key, window, cx);
                    write(shell, prompt, window, cx);
                });
            })
            .detach();
        }
    }
}

/// Puts a prompt in the message box for the user to read and send.
fn write(shell: &Shell, prompt: Option<String>, window: &mut Window, cx: &mut Context<Shell>) {
    let Some(prompt) = prompt.filter(|prompt| !prompt.trim().is_empty()) else { return };
    let visible: String = prompt.chars().filter(|char| *char == '\n' || *char == '\t' || !char.is_control()).collect();
    shell.composer.update(cx, |composer, cx| {
        if composer.input.read(cx).draft.is_blank() {
            composer.typed(&visible, window, cx);
        }
    });
}
