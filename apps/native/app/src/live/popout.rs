//! Threads in windows of their own, each kept current beside the main window's.
use super::*;

pub struct Popped {
    /// Closing it ends the thread's task.
    pub(super) ops: Option<mpsc::UnboundedSender<Op>>,
    pub(super) is_active: bool,
}

impl Live {
    pub(super) fn visible_on(&self, environment: &str) -> Vec<SharedString> {
        let beside = self.side.tabs.keys().filter(|key| !self.is_popped(key) && **key != self.open);
        self.popped.keys().chain(std::iter::once(&self.open).filter(|key| !self.is_popped(key))).chain(beside)
            .filter(|key| split(key).0 == environment).cloned().collect()
    }

    pub(super) fn is_open(&self, key: &str) -> bool {
        self.open == key || self.is_popped(key) || self.is_beside(key)
    }

    pub fn is_popped(&self, thread: &str) -> bool {
        self.popped.contains_key(thread)
    }

    /// Follows a thread for a window of its own.
    pub fn pop_out(&mut self, thread: SharedString, cx: &mut Context<Self>) {
        if self.popped.contains_key(&thread) {
            return;
        }
        // The main window's own task ends here, as one thread has one.
        let ops = if self.is_open(&thread) { self.ops_of(&thread).take() } else { None };
        let ops = ops.or_else(|| self.follow(&thread, cx));
        if thread != self.open { self.watch_children(thread.clone(), cx); }
        self.popped.insert(thread, Popped { ops, is_active: true });
        self.refresh_active();
        cx.notify();
    }

    /// The main window may show it again.
    pub fn pop_in(&mut self, thread: &SharedString, cx: &mut Context<Self>) {
        let Some(popped) = self.popped.remove(thread) else { return };
        if self.is_open(thread) {
            *self.ops_of(thread) = popped.ops;
        } else {
            self.children.remove(thread);
            self.visits.remove(thread);
        }
        self.refresh_active();
        cx.notify();
    }

    /// Tells which window the user looks at. The composer there offers its own thread's files.
    pub fn set_popped_active(&mut self, thread: &SharedString, active: bool, cx: &mut Context<Self>) {
        if let Some(popped) = self.popped.get_mut(thread) {
            popped.is_active = active;
        }
        self.refresh_active();
        if active {
            self.list_files(thread, cx);
            self.wake(Wake::Foreground);
        }
        self.visit(cx);
    }
}
