//! One diff view follows the active thread and subscribes only while visible.
use super::{DiffPanel, Event, Scope, revert};
use crate::{app::Shell, panel::{Panel, TabView, Kind}};
use gpui_kit::{component::Icon, *};
use rs3_core::panel::Surface;
use std::rc::Rc;
actions!(diffs, [ToggleDiff]);

impl TabView for DiffPanel {
    fn title(&self, _: &App) -> SharedString { Self::TITLE.into() }
    fn icon(&self, _: &App) -> Icon { Icon::new(Self::ICON) }
}

pub struct Side {
    panel: Entity<DiffPanel>,
    is_open: bool,
}

impl Side {
    pub fn new(panel: &Entity<Panel>, live: Entity<crate::live::Live>, window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let view = cx.new(|cx| DiffPanel::new(live, "".into(), window, cx));
        let tab = view.clone();
        panel.update(cx, |panel, _| panel.register(Kind {
            name: "diff", label: "Diff", icon: DiffPanel::ICON, letter: Some('D'),
            refused: Rc::new(|_, _| None),
            new: Rc::new(|_, _| Surface::single("diff")),
            build: Rc::new(move |_, _, _, _| Rc::new(tab.clone())),
        }));
        cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
            Event::OpenFile { folder, path } => {
                let full = if crate::live::is_absolute(path) { path.clone() } else { format!("{}/{path}", folder.trim_end_matches(['/', '\\'])) };
                let path = this.live.read(cx).workspace(&this.thread).and_then(|workspace| workspace.relative(&full)).unwrap_or(full);
                this.panel.update(cx, |panel, cx| panel.open_file(&path, None, false, window, cx));
            }
            Event::Comment(comment) => {
                this.live.update(cx, |live, _| live.keep_comment(comment.clone()));
                this.composer.update(cx, |composer, cx| composer.insert(&comment.reference(), window, cx));
            }
            Event::RemoveComment(id) => {
                let reference = this.live.read(cx).comment(id).map(|comment| comment.reference());
                if let Some(reference) = reference {
                    this.composer.update(cx, |composer, cx| composer.remove(&reference, cx));
                }
            }

        }).detach();
        Self { panel: view, is_open: false }
    }

    pub fn visible(&mut self, visible: bool, cx: &mut App) {
        self.is_open = visible;
        self.panel.update(cx, |panel, cx| panel.set_visible(visible, cx));
    }
}

impl Shell {
    pub fn toggle_diff(&mut self, _: &ToggleDiff, window: &mut Window, cx: &mut Context<Self>) {
        if self.changes.is_open {
            self.panel.update(cx, |panel, cx| panel.toggle(window, cx));
        } else {
            self.panel.update(cx, |panel, cx| panel.open(Surface::single("diff"), window, cx));
        }
    }

    pub fn show_step_diff(&mut self, item: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.panel.update(cx, |panel, cx| panel.open(Surface::single("diff"), window, cx));
        self.changes.panel.update(cx, |panel, cx| panel.show_scope(Scope::Step(item.to_string()), cx));
    }

    /// The same for a step of the conversation in a tab.
    pub fn show_diff_of(&mut self, thread: &SharedString, item: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.changes.panel.update(cx, |panel, cx| panel.open(thread.clone(), cx));
        self.show_step_diff(item, window, cx);
    }

    pub fn move_diff(&mut self, cx: &mut Context<Self>) {
        self.changes.panel.update(cx, |panel, cx| panel.open(self.thread.clone(), cx));
        self.note_comments(cx);
        self.note_rewinds(cx);
    }

    /// Shows the comments that wait in the message being written.
    pub fn note_comments(&mut self, cx: &mut Context<Self>) {
        let panel = &self.changes.panel;
        let live = self.live.read(cx);
        let comments = if live.has_comments() { live.comments_in(&self.composer.read(cx).input.read(cx).draft.value()) } else { vec![] };
        let view = panel.read(cx).view.clone();
        view.update(cx, |view, cx| view.set_comments(comments, cx));
    }

    pub fn note_rewinds(&mut self, cx: &mut Context<Self>) {
        let rewinds = self.live.read(cx).rewinds(&self.thread);
        self.timeline.update(cx, |timeline, cx| {
            let ids = rewinds.into_iter().flatten().collect();
            if timeline.rewinds != ids { timeline.rewinds = ids; cx.notify(); }
        });
    }

    pub fn edit_from(&mut self, message: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let (live, thread, view) = (self.live.clone(), self.thread.clone(), cx.entity().downgrade());
        revert::confirm(live, thread, message, window, cx, move |step, window, cx| {
            let _ = view.update(cx, |this, cx| this.timeline.update(cx, |timeline, cx| {
                timeline.rewinding = matches!(step, revert::Step::Started);
                cx.notify();
            }));
            revert::give_back(step, window, cx);
        });
    }

}
