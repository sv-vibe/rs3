//! Settled threads the server left out of the list, read in pages. A port of `olderSettledThreads.ts`.
use super::{ListThread, millis};
use rs3_wire::generated::{OrchestrationV2OlderSettledCount as Count, OrchestrationV2OlderSettledThreads as Cut, OrchestrationV2ThreadShell as Shell};
use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    hash::{Hash as _, Hasher as _},
};

pub const PAGE: i64 = 25;

/// A place in settled order: newest first, equal times by id.
#[derive(Clone, Debug, PartialEq)]
pub struct Cursor {
    pub at: i64,
    /// `at` as the server wrote it.
    pub text: String,
    pub id: Option<String>,
}

/// What an environment's server left out, and how far the pages read reach.
#[derive(Clone, Debug, PartialEq)]
pub struct Older {
    pub cut: Cursor,
    /// By project, with the ones read since.
    counts: HashMap<String, i64>,
    /// Every thread above this is here. None once all of them are.
    pub frontier: Option<Cursor>,
    pub failed: bool,
    pub loading: bool,
}

impl Older {
    pub fn new(cut: &Cut) -> Self {
        let cursor = Cursor { at: millis(&cut.before), text: cut.before.clone(), id: None };
        Self { frontier: Some(cursor.clone()), cut: cursor, counts: by_project(&cut.counts), failed: false, loading: false }
    }

    pub fn set_counts(&mut self, counts: &[Count]) {
        self.counts = by_project(counts);
    }

    /// Takes in a page read at the frontier. A short one is the last.
    pub fn read(&mut self, page: &[Shell]) {
        (self.failed, self.loading) = (false, false);
        let last = page.last().filter(|_| page.len() as i64 >= PAGE);
        self.frontier = last.and_then(|shell| Some(Cursor { at: millis(shell.settled_at.as_deref()?), text: shell.settled_at.clone()?, id: Some(shell.id.clone()) }));
    }

    fn holds(&self, thread: &ListThread) -> bool {
        thread.settled && !thread.nested && thread.delegated_from.is_none() && thread.settled_at.is_some_and(|at| at < self.cut.at)
    }

    /// How many threads there are besides the ones here. `threads` are this environment's.
    pub fn unloaded<'a>(&self, threads: impl IntoIterator<Item = &'a ListThread>, projects: Option<&HashSet<&str>>) -> usize {
        let in_scope = |project: &str| projects.is_none_or(|projects| projects.contains(project));
        let all: i64 = self.counts.iter().filter(|(project, _)| in_scope(project)).map(|(_, count)| count).sum();
        let held = threads.into_iter().filter(|thread| in_scope(&thread.project) && self.holds(thread)).count();
        usize::try_from(all).unwrap_or(0).saturating_sub(held)
    }

    /// Changes whenever the counts may have: threads that went, came, settled, returned or moved.
    pub fn count_key(&self, threads: &[Shell], removed: &HashMap<String, i64>) -> u64 {
        let mut rows: Vec<(&str, &str, bool)> = Vec::new();
        for thread in threads {
            let listed = ListThread::new("", thread, None);
            let older = self.holds(&listed);
            if !listed.nested && (older || listed.created_at < self.cut.at) {
                rows.push((&thread.id, &thread.project_id, older));
            }
        }
        rows.sort_unstable();
        let mut hasher = DefaultHasher::new();
        (rows, removed.values().max()).hash(&mut hasher);
        hasher.finish()
    }

    /// Where a list of these environments has to stop: below it, a row could belong above one that
    /// is not loaded. An environment that failed holds no other back.
    pub fn shared_frontier<'a>(all: impl IntoIterator<Item = &'a Self>) -> Option<&'a Cursor> {
        let ends = all.into_iter().filter(|older| !older.failed).filter_map(|older| older.frontier.as_ref());
        ends.reduce(|highest, end| {
            let is_higher = end.at > highest.at
                || end.at == highest.at && end.id.as_ref().is_some_and(|id| highest.id.as_ref().is_none_or(|highest| id < highest));
            if is_higher { end } else { highest }
        })
    }
}

fn by_project(counts: &[Count]) -> HashMap<String, i64> {
    counts.iter().map(|count| (count.project_id.clone(), count.count)).collect()
}
