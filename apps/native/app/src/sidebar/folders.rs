//! A folder owns its thread order. A drag can move the workspace or quote the thread.
use super::{Dragged, Row, dialog, offers};
use crate::{composer::Composer, model::split};
use gpui_kit::*;
use rs3_core::state::list::{ListThread, ProjectOrder};
use std::sync::Arc;

enum Drop {
    Project(usize, usize),
    Thread(Arc<ListThread>, String),
}

impl Dragged {
    fn destination(&self, key: &str, cx: &App) -> Option<Drop> {
        let sidebar = self.sidebar.upgrade()?;
        let view = sidebar.read(cx);
        let to = view.groups.iter().position(|group| group.key == key)?;
        let group = &view.groups[to];
        if let Some(source) = self.key.strip_prefix("folder:") {
            let from = view.groups.iter().position(|group| group.key == source)?;
            let other = &view.groups[from];
            return (from != to && view.prefs.project_order == ProjectOrder::Manual && other.pinned == group.pinned && other.archived == group.archived).then_some(Drop::Project(from, to));
        }
        let thread = view.thread(&self.key)?;
        if !thread.can_archive() || !view.may_change(&thread) || !offers(&self.key, view, cx)?.move_project || view.targets(&thread.key).len() != 1 {
            return None;
        }
        if group.projects.iter().any(|key| split(key) == (thread.environment(), thread.project.as_str())) {
            return None;
        }
        let target = group.members.iter().map(|at| &view.projects[*at]).find(|project| project.environment() == thread.environment() && !project.archived && !project.is_scratch)?;
        Some(Drop::Thread(thread, split(&target.key).1.to_owned()))
    }

    pub(super) fn over(&self, key: &str, cx: &App) -> bool {
        self.destination(key, cx).is_some()
    }

    pub(super) fn drop_on(&self, key: &str, window: &mut Window, cx: &mut App) {
        let Some(sidebar) = self.sidebar.upgrade() else { return };
        match self.destination(key, cx) {
            Some(Drop::Thread(thread, project)) => dialog::move_to(thread, Some(project), &sidebar, window, cx),
            Some(Drop::Project(from, to)) => sidebar.update(cx, |view, cx| {
                let mut order: Vec<_> = view.groups.iter().map(|group| group.key.clone()).collect();
                let moved = order.remove(from);
                order.insert(to, moved);
                view.set_prefs(|prefs| prefs.manual_order = order, cx);
            }),
            None => {}
        }
        sidebar.update(cx, |view, cx| view.end_drag(cx));
    }

    pub fn insert_into(&self, composer: &mut Composer, window: &mut Window, cx: &mut Context<Composer>) {
        let Some(sidebar) = self.sidebar.upgrade() else { return };
        let view = sidebar.read(cx);
        let Some(at) = view.place(&self.key) else { return };
        let keys = match &*view.rows[at] {
            Row::Thread(row) => view.targets(&row.key),
            Row::Group(row) => row.members.clone(),
            _ => return,
        };
        let threads: Vec<_> = keys.iter().filter_map(|key| view.thread(key)).collect();
        let text = view.live.clone().update(cx, |live, _| threads.iter().map(|thread| {
            let title = if thread.title.trim().is_empty() { "Thread" } else { thread.title.trim() };
            let record = serde_json::json!({"version":1,"kind":"thread","environmentId":thread.environment(),"threadId":thread.id(),"title":title});
            live.keep_record(record, title)
        }).collect::<Vec<_>>().join(" "));
        if !text.is_empty() {
            composer.insert(&text, window, cx);
        }
        sidebar.update(cx, |view, cx| view.end_drag(cx));
    }
}
