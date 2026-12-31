//! What a row says about its thread. A port of `threadStatus.ts`.
use super::{ListThread, Request, RunState, woke_at};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status {
    Connecting,
    Reconnecting,
    Offline,
    Approval,
    Input,
    NeedsYou,
    SettingUp,
    Working,
    Goal,
    Waiting,
    Limited,
    Failed,
    Woke,
    Done,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Connecting => "Connecting",
            Self::Reconnecting => "Reconnecting",
            Self::Offline => "Offline",
            Self::Approval => "Approval",
            Self::Input => "Input",
            Self::NeedsYou => "Needs you",
            Self::SettingUp => "Setting up",
            Self::Working => "Working",
            Self::Goal => "Goal",
            Self::Waiting => "Waiting",
            Self::Limited => "Limited",
            Self::Failed => "Failed",
            Self::Woke => "Woke",
            Self::Done => "Done",
        }
    }

    pub fn is_busy(self) -> bool {
        matches!(self, Self::SettingUp | Self::Working | Self::Goal | Self::Waiting)
    }
}

/// A run ended after the user last looked, and has something to show.
pub fn is_unread(thread: &ListThread) -> bool {
    let run = thread.run.as_ref().filter(|run| !matches!(run.state, RunState::Interrupted | RunState::Cancelled));
    let ended = run.filter(|_| !thread.quiet).and_then(|run| run.completed_at);
    ended.zip(thread.visited_at.flatten()).is_some_and(|(ended, seen)| ended > seen)
}

fn has_new_failure(thread: &ListThread) -> bool {
    let Some(run) = thread.run.as_ref().filter(|run| run.state == RunState::Failed) else { return true };
    match (thread.visited_at.flatten(), run.completed_at.or(run.started_at).or(run.requested_at)) {
        (Some(seen), Some(failed)) => failed > seen,
        _ => true,
    }
}

/// `connection` says what a working thread shows when its environment is not connected.
pub fn status(thread: &ListThread, connection: Option<Status>, now: i64) -> Option<Status> {
    let woke = || {
        let woke = woke_at(thread, now).filter(|_| !thread.settled)?;
        thread.visited_at?.is_none_or(|seen| seen < woke).then_some(Status::Woke)
    };
    of_run(thread, connection).or_else(woke).or_else(|| is_unread(thread).then_some(Status::Done))
}

fn of_run(thread: &ListThread, connection: Option<Status>) -> Option<Status> {
    if thread.approval || thread.child_request == Some(Request::Approval) {
        return Some(Status::Approval);
    }
    if thread.question || thread.child_request.is_some() {
        return Some(if thread.waits_on_user && thread.child_request.is_none() { Status::NeedsYou } else { Status::Input });
    }
    if thread.waits_elsewhere {
        return Some(Status::NeedsYou);
    }
    if thread.remote_working { return Some(Status::Working); }
    let is_active = thread.runtime.is_some_and(RunState::is_active);
    if let Some(connection) = connection.filter(|_| is_active || thread.runtime == Some(RunState::Idle)) {
        return Some(connection);
    }
    match thread.runtime {
        Some(RunState::Running) if thread.blocked => Some(Status::Waiting),
        Some(RunState::Preparing) => Some(Status::SettingUp),
        Some(_) if is_active => Some(if thread.goal { Status::Goal } else { Status::Working }),
        Some(RunState::Idle) => Some(Status::Waiting),
        Some(RunState::Failed) if thread.usage_limited => Some(Status::Limited),
        Some(RunState::Failed) if has_new_failure(thread) => Some(Status::Failed),
        _ => None,
    }
}

/// The most urgent state among hidden threads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Dot {
    Unread,
    Working,
    Failed,
    Attention,
}

pub fn dot<'a>(threads: impl IntoIterator<Item = &'a ListThread>, connection: impl Fn(&ListThread) -> Option<Status>) -> Option<Dot> {
    let status = |thread: &ListThread| of_run(thread, connection(thread)).or_else(|| is_unread(thread).then_some(Status::Done));
    let of = |thread: &ListThread| match status(thread)? {
        Status::Input | Status::NeedsYou | Status::Approval | Status::Limited => Some(Dot::Attention),
        Status::Failed => Some(Dot::Failed),
        Status::Working | Status::Goal | Status::SettingUp | Status::Waiting => Some(Dot::Working),
        Status::Done => Some(Dot::Unread),
        _ => None,
    };
    threads.into_iter().filter_map(of).max()
}
