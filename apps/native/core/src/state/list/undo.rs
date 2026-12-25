//! How to take back a settle, a snooze or an unpin. A port of `threadUndo.ts`.
use super::{ListThread, is_snoozed};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Undo {
    Settle,
    Snooze,
    Unpin,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// With the thread's earlier return from Settled, which places it in Active.
    Unsettle(Option<i64>),
    Unsnooze,
    Pin(Option<String>),
    MoveActive(String),
    Snooze(i64),
}

/// The steps for a thread as it was before the action, in the order the server accepts them.
pub fn plan(action: Undo, thread: &ListThread, now: i64) -> Vec<Step> {
    let snooze = thread.snoozed_until.filter(|_| is_snoozed(thread, now)).map(Step::Snooze);
    let pin = Step::Pin(thread.pin_key.clone());
    match action {
        Undo::Snooze => vec![snooze.unwrap_or(Step::Unsnooze)],
        // Pinning ends a snooze, so that comes last.
        Undo::Unpin => [pin].into_iter().chain(snooze).collect(),
        // The server refuses to move a pinned thread within Active.
        Undo::Settle => [Step::Unsettle(thread.unsettled_at)]
            .into_iter()
            .chain(thread.active_key.clone().map(Step::MoveActive))
            .chain(thread.is_pinned().then_some(pin))
            .chain(snooze)
            .collect(),
    }
}
