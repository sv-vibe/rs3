//! What the window does with side chats and subagents: where they open, and what happens to them.
use super::*;
use crate::{
    live::SideNews,
    panel::{Kind, Panel},
};
use gpui_kit::component::{WindowExt as _, button::ButtonVariant};
use serde_json::json;
use std::rc::Rc;

/// The web's kind and ids, as both keep the same panels.
const KIND: &str = "thread";

pub fn surface(thread: &str) -> Surface {
    let id = split(thread).1;
    Surface::new(format!("{KIND}:{id}"), KIND, json!({ "threadId": id }))
}

fn key(parent: &str, surface: &Surface) -> SharedString {
    format!("{}/{}", split(parent).0, surface.text("threadId").unwrap_or_default()).into()
}

pub(super) fn title(live: &Live, parent: &str, thread: &str) -> (SharedString, SideKind, Option<&'static str>) {
    let (title, kind, state) = live.side_state(parent, thread);
    (title.unwrap_or_else(|| if kind == SideKind::Chat { "Side chat" } else { "Subagent" }.into()), kind, state)
}

pub(super) fn icon(kind: SideKind) -> Icon {
    Icon::new(if kind == SideKind::Chat { IconName::MessagesSquare } else { IconName::Bot })
}

/// Adds the tab to the main window's panel. A window of one thread has no room for a second.
pub fn register(panel: &Entity<Panel>, live: Entity<Live>, model: &Entity<Model>, window: &Window, cx: &mut Context<Shell>) {
    let (shell, origin) = (cx.weak_entity(), window.window_handle());
    let (asked, named, starts) = (live.clone(), live.clone(), live);
    panel.update(cx, |panel, cx| {
        panel.names = Some(Rc::new(move |parent, surface, cx| {
            let (title, kind, state) = (surface.kind == KIND).then(|| title(named.read(cx), parent, &key(parent, surface)))?;
            Some((title, icon(kind), state))
        }));
        let mut shown = vec![];
        cx.subscribe(model, move |panel, _, change, cx| {
            if matches!(change, Change::Threads) {
                let now = panel.named(cx);
                if now != shown {
                    shown = now;
                    cx.notify();
                }
            }
        })
        .detach();
        panel.register(Kind {
            name: KIND,
            label: "Side chat",
            icon: IconName::MessagesSquare,
            letter: Some('S'),
            refused: Rc::new(move |thread, cx| asked.read(cx).side_chat_refused(thread)),
            // The tab comes once the server has made the thread.
            new: Rc::new(move |thread, cx| {
                starts.update(cx, |live, cx| live.start_side_chat(origin, thread, crate::live::SideStart::Empty, cx));
                Surface::default()
            }),
            build: Rc::new(move |parent, surface, window, cx| {
                let shell = shell.upgrade().expect("the panel is part of the window");
                let thread = key(parent, surface);
                Rc::new(cx.new(|cx| Side::new(&shell, parent.clone(), thread, window, cx)))
            }),
        });
    });
}

impl Shell {
    /// What shortcuts and commands act on: the conversation that has the keyboard, or the window's own.
    pub fn conversation(&self, window: &Window, cx: &App) -> Conversation {
        match focused(window, cx).filter(|_| !self.is_popped) {
            Some(side) => side.read(cx).conversation(),
            None => Conversation { thread: self.thread.clone(), timeline: self.timeline.clone(), composer: self.composer.clone(), pickers: self.pickers.clone() },
        }
    }

    /// A subagent its provider runs takes no messages, here as in a tab.
    pub fn runs_on_its_own(&self, cx: &App) -> bool {
        self.live.read(cx).side_kind(&self.thread) == Some(SideKind::Provider)
    }

    /// Nor does a copy whose thread went on to another node.
    pub fn takes_messages(&self, cx: &App) -> bool {
        !self.runs_on_its_own(cx) && !self.live.read(cx).is_closed(&self.thread)
    }

    /// Opens a thread named in `from`. A subagent or side chat goes where the user's setting says,
    /// and to the other place with Ctrl. One on a node this app is not connected to leads to where
    /// the user can connect to it.
    pub fn open_linked(&mut self, from: &str, thread: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        if !self.model.read(cx).knows(&thread) {
            return self.show_settings(crate::settings::Page::Environments, window, cx);
        }
        let live = self.live.read(cx);
        let fits = !self.is_popped && thread != self.thread && split(&thread).0 == split(&self.thread).0 && !live.is_popped(&thread);
        let prefers_main = crate::preferences::get(cx).client.get("sideThreadOpenTarget").is_some_and(|target| target == "main");
        if fits && live.is_side_thread(from, &thread) && prefers_main == window.modifiers().secondary(cx) {
            return self.show_beside(surface(&thread), window, cx);
        }
        self.open(thread, window, cx);
    }

    /// Shows a tab's thread in place of its parent. The tab goes, so the way back does not show it twice.
    pub fn open_in_main(&mut self, thread: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let parent = self.thread.clone();
        self.panel.update(cx, |panel, cx| panel.drop_tab(&parent, &surface(thread).id, window, cx));
        self.open(thread.clone(), window, cx);
    }

    pub fn close_beside(&mut self, _: &SharedString, thread: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.panel.update(cx, |panel, cx| panel.close(window, cx, |tabs| tabs.close(&[surface(thread).id])));
    }

    /// A closed side chat that nobody wrote in goes, unless something unsent waits in it.
    pub fn closed_beside(&mut self, parent: &str, surface: &Surface, cx: &mut Context<Self>) {
        let thread = key(parent, surface);
        let composer = composer(&thread, cx).unwrap_or_else(|| self.composer.clone());
        let composer = composer.read(cx);
        if surface.kind == KIND && composer.is_blank(&thread, cx) && composer.attachments.read(cx).is_blank(&thread) {
            self.live.update(cx, |live, cx| live.discard_if_unused(&thread, cx));
        }
    }

    /// Names the side chat in the next message of the window's own conversation.
    pub fn add_to_chat(&mut self, thread: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let title = title(self.live.read(cx), &self.thread, thread).0;
        let (environment, id) = split(thread);
        let record = json!({ "version": 1, "kind": "thread", "environmentId": environment, "threadId": id, "title": title.as_ref() });
        let reference = self.live.update(cx, |live, _| live.keep_record(record, &title));
        self.composer.update(cx, |composer, cx| composer.insert(&reference, window, cx));
    }

    pub fn delete_side_chat(&mut self, parent: &SharedString, thread: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let title = title(self.live.read(cx), parent, thread).0;
        let (view, parent, thread, handle) = (cx.weak_entity(), parent.clone(), thread.clone(), window.window_handle());
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, parent, thread) = (view.clone(), parent.clone(), thread.clone());
            dialog
                .title(format!("Delete side chat \"{title}\"?"))
                .description("This permanently clears its conversation history.")
                .ok_text("Delete")
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    let (view, parent, thread) = (view.clone(), parent.clone(), thread.clone());
                    let _ = view.clone().update(cx, |this, cx| {
                        this.live.update(cx, |live, cx| live.delete_side_chat(&thread.clone(), move |cx| {
                            cx.defer(move |cx| _ = handle.update(cx, |_, window, cx| view.update(cx, |this, cx| this.forget_side_chat(&parent, &thread, window, cx))));
                        }, cx));
                    });
                    true
                })
        });
    }

    fn forget_side_chat(&mut self, parent: &SharedString, thread: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        for composer in std::iter::once(self.composer.clone()).chain(composer(thread, cx)) {
            composer.update(cx, |composer, cx| composer.forget_thread(thread, cx));
        }
        self.panel.update(cx, |panel, cx| panel.drop_tab(parent, &surface(thread).id, window, cx));
    }

    pub fn hear_side(&mut self, news: &SideNews, window: &mut Window, cx: &mut Context<Self>) {
        match news {
            SideNews::Started { origin, parent, thread, draft } if *origin == window.window_handle() => {
                if let Some(text) = draft {
                    self.composer.update(cx, |composer, cx| composer.restore(thread, text, cx));
                }
                self.panel.update(cx, |panel, cx| panel.open_for(parent, surface(thread), window, cx));
            }
            SideNews::Unconfirmed { origin, attempt, reason } if *origin == window.window_handle() => {
                let (live, attempt, reason) = (self.live.clone(), attempt.clone(), reason.clone());
                window.open_alert_dialog(cx, move |dialog, _, _| {
                    let (live, attempt) = (live.clone(), attempt.clone());
                    let lines = ["Delivery is unconfirmed. The original message may still arrive.", "Your draft will stay here. If you forget this attempt, sending again starts a separate side chat."];
                    dialog
                        .title("Forget this send attempt?")
                        .description(v_flex().gap_2().children(lines).children(reason.clone()))
                        .ok_text("Forget")
                        .ok_variant(ButtonVariant::Danger)
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            live.update(cx, |live, _| live.forget_attempt(&attempt));
                            true
                        })
                });
            }
            _ => {}
        }
    }
}
