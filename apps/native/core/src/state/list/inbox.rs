//! Which threads work now, and when the others came back. Active lists a thread at the top when its
//! work ends, so this remembers ends it saw that the server's rows do not date.
use super::{ListThread, RunState, active_order_key_at, is_snoozed, order::Placing};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// A run can end moments before its continuation starts, so a thread keeps reading as working.
const EXIT_GRACE: i64 = 2_000;
/// Work that ended this long ago has no continuation about to start.
const STALE_EXIT: i64 = 60_000;
const CLOCK_SKEW: i64 = 60_000;

pub fn is_working(thread: &ListThread) -> bool {
    if thread.approval || thread.question || thread.child_request.is_some() {
        return false;
    }
    if thread.remote_working { return true; }
    if !thread.runtime.is_some_and(|state| state.is_active() || state == RunState::Idle) {
        return false;
    }
    let run_ended = thread.run.as_ref().is_some_and(|run| !run.state.is_active() && !run.is_active);
    !(thread.plan_waits && run_ended)
}

#[derive(Clone, Debug, PartialEq)]
struct Place {
    archived: bool,
    pinned_at: Option<i64>,
    settled: bool,
    settled_at: Option<i64>,
    snoozed_at: Option<i64>,
    snoozed_until: Option<i64>,
    active_key: Option<String>,
}

#[derive(Clone, Debug)]
struct Track {
    working: bool,
    /// When the grace ends, and when the run did.
    pending: Option<(i64, Option<i64>)>,
    place: Option<Place>,
    ended_at: Option<i64>,
    ordered_at: Option<i64>,
}

#[derive(Debug, Default)]
pub struct Inbox {
    tracks: HashMap<Arc<str>, Track>,
    returns: HashMap<Arc<str>, i64>,
    /// A group's first thread and when the group formed, with the return it had then. The server
    /// keeps only the latest run, so a later one hides it.
    origins: RefCell<HashMap<(Arc<str>, i64), i64>>,
}

impl Inbox {
    /// Takes in the rows as they are at `now`. Returns when to call again if nothing changes.
    pub fn observe<'a>(&mut self, threads: impl IntoIterator<Item = &'a ListThread>, now: i64) -> Option<i64> {
        let mut seen: HashSet<Arc<str>> = HashSet::with_capacity(self.tracks.len());
        let mut next = None::<i64>;
        for thread in threads {
            seen.insert(thread.key.clone());
            let previous = self.tracks.get(&thread.key);
            let actual = is_working(thread);
            let was_working = previous.is_some_and(|track| track.working);
            let place = (actual || was_working).then(|| Place {
                archived: thread.archived,
                pinned_at: thread.pinned_at,
                settled: thread.settled,
                settled_at: thread.settled_at,
                snoozed_at: thread.snoozed_at,
                snoozed_until: thread.snoozed_until,
                active_key: thread.active_key.clone(),
            });
            let ended_at = thread.run.as_ref().and_then(|run| run.completed_at);
            let (mut pending, mut completed_at) = (None, None);
            if let Some(previous) = previous.filter(|_| was_working && !actual) {
                let ends_anew = ended_at != previous.ended_at;
                completed_at = if ends_anew { ended_at } else { previous.pending.and_then(|(_, at)| at) };
                let failed = thread.has_error && thread.runtime.is_some() || thread.run.as_ref().is_some_and(|run| run.state == RunState::Failed);
                let asks = thread.approval || thread.question || thread.child_request.is_some() || thread.plan_waits;
                let has_left = thread.archived || thread.is_pinned() || thread.settled || is_snoozed(thread, now);
                let ended_long_ago = ends_anew && ended_at.is_some_and(|at| at <= now - STALE_EXIT);
                if !failed && !asks && !has_left && !ended_long_ago && previous.place == place {
                    pending = Some((previous.pending.map_or(now + EXIT_GRACE, |(deadline, _)| deadline), completed_at));
                }
            }
            let working = actual || pending.is_some_and(|(deadline, _)| deadline > now);
            if was_working && !working {
                self.returns.insert(thread.key.clone(), completed_at.unwrap_or(now));
            }
            // A move seen after the return replaces it, whatever the clocks say.
            if previous.is_some_and(|track| track.ordered_at != thread.active_order_at) {
                self.returns.remove(&thread.key);
            }
            let pending = pending.filter(|_| working);
            next = next.into_iter().chain(pending.map(|(deadline, _)| deadline)).min();
            self.tracks.insert(thread.key.clone(), Track { working, pending, place, ended_at, ordered_at: thread.active_order_at });
        }
        self.tracks.retain(|key, _| seen.contains(key));
        self.returns.retain(|key, _| seen.contains(key));
        next
    }

    pub fn is_working(&self, thread: &ListThread) -> bool {
        self.tracks.get(&thread.key).map_or_else(|| is_working(thread), |track| track.working)
    }
}

/// Active with the Working section on: a thread goes to the top when it comes back.
impl Placing for Inbox {
    fn key(&self, thread: &ListThread) -> String {
        let run = thread.run.as_ref();
        let of_run = [run.and_then(|run| run.requested_at), run.and_then(|run| run.completed_at)];
        let returned_at = of_run.into_iter().flatten().chain(thread.unsettled_at).fold(thread.created_at, i64::max);
        // One still held is newer than the last move: `observe` drops it when it sees a later move.
        match self.returns.get(&thread.key) {
            Some(seen) => active_order_key_at(returned_at.max(*seen)),
            None => self.arranged(thread, returned_at).unwrap_or_else(|| active_order_key_at(returned_at)),
        }
    }

    fn arranged(&self, thread: &ListThread, since: i64) -> Option<String> {
        let (key, ordered_at) = (thread.active_key.clone()?, thread.active_order_at?);
        if since > ordered_at {
            return None;
        }
        // A key halfway to the top can sort years ahead. A later return must still beat it.
        Some(key.max(active_order_key_at(ordered_at + CLOCK_SKEW)))
    }

    fn origin(&self, thread: &ListThread, formed_at: Option<i64>) -> i64 {
        let run = thread.run.as_ref();
        let requested_at = run.and_then(|run| run.requested_at).unwrap_or(0);
        let returned_at = run.and_then(|run| run.completed_at).unwrap_or(0).max(requested_at);
        let Some(formed_at) = formed_at else { return returned_at };
        let origin = (thread.key.clone(), formed_at);
        if returned_at > formed_at {
            return self.origins.borrow().get(&origin).copied().unwrap_or(formed_at);
        }
        self.origins.borrow_mut().insert(origin, returned_at);
        returned_at
    }
}
