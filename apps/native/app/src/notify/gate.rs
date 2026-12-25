//! Decides which changes to a thread are news: each request and each finished turn once.
use std::{collections::{HashMap, HashSet}, hash::Hash, time::Duration};

/// A final wake can start right after a progress wake.
pub const GRACE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum News {
    /// It needs the user.
    Attention,
    Finished,
    /// It finished, and is news if nothing changes for [`GRACE`]. Then call [`Gate::ripen`].
    Later(u64),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// What it needs the user for, and whether that is a request with an id.
    pub attention: Option<(String, bool)>,
    pub finished_at: Option<i64>,
    /// The turn answered background work, which may wake the agent again.
    pub is_wake: bool,
}

struct Ripening {
    at: i64,
    /// Which timer may end it; none while the connection is down.
    timer: Option<u64>,
}

pub struct Gate<K> {
    states: HashMap<K, State>,
    /// The newest result told of, or left out on purpose.
    handled: HashMap<K, i64>,
    ripening: HashMap<K, Ripening>,
    /// Requests told of since the thread last needed nothing.
    attended: HashMap<K, HashSet<String>>,
    timers: u64,
}

impl<K> Default for Gate<K> {
    fn default() -> Self {
        Self { states: HashMap::new(), handled: HashMap::new(), ripening: HashMap::new(), attended: HashMap::new(), timers: 0 }
    }
}

impl<K: Clone + Eq + Hash> Gate<K> {
    fn ripens(&mut self, key: &K, at: i64) -> Option<News> {
        self.timers += 1;
        self.ripening.insert(key.clone(), Ripening { at, timer: Some(self.timers) });
        Some(News::Later(self.timers))
    }

    fn handle(&mut self, key: &K, at: i64) {
        let held = self.handled.entry(key.clone()).or_insert(at);
        *held = at.max(*held);
    }

    fn attend(&mut self, key: &K, before: Option<&State>, next: &State) -> bool {
        let Some((attention, has_id)) = &next.attention else {
            self.attended.remove(key);
            return false;
        };
        if !has_id {
            return before.is_none_or(|before| before.attention != next.attention);
        }
        self.attended.entry(key.clone()).or_default().insert(attention.clone())
    }

    /// Takes in a thread as it is now. The first look at one is never news.
    pub fn observe(&mut self, key: &K, next: State, is_archived: bool, is_muted: bool) -> Option<News> {
        let before = self.states.insert(key.clone(), next.clone());
        let is_silent = is_archived || is_muted;
        if let Some(ripening) = self.ripening.get(key).filter(|ripening| !is_silent && Some(ripening.at) == next.finished_at) {
            return if ripening.timer.is_none() { self.ripens(key, ripening.at) } else { None };
        }
        self.ripening.remove(key);
        if let Some(at) = next.finished_at.filter(|_| before.is_none() || is_silent) {
            self.handle(key, at);
        }
        let is_fresh = self.attend(key, before.as_ref(), &next);
        if before.is_none() || is_archived {
            return None;
        }
        if is_fresh {
            return Some(News::Attention);
        }
        let at = next.finished_at.filter(|at| self.handled.get(key).is_none_or(|handled| at > handled))?;
        if next.is_wake {
            return self.ripens(key, at);
        }
        self.handle(key, at);
        Some(News::Finished)
    }

    /// Whether the result this timer waited for is still the newest.
    pub fn ripen(&mut self, key: &K, timer: u64) -> bool {
        let Some(ripening) = self.ripening.get(key).filter(|ripening| ripening.timer == Some(timer)) else { return false };
        let at = ripening.at;
        self.ripening.remove(key);
        self.handle(key, at);
        true
    }

    /// The connection is down, so what is known may be out of date.
    pub fn pause(&mut self) {
        self.ripening.values_mut().for_each(|ripening| ripening.timer = None);
    }

    /// Forgets the threads for which `keep` is false.
    pub fn retain(&mut self, keep: impl Fn(&K) -> bool) {
        self.states.retain(|key, _| keep(key));
        self.handled.retain(|key, _| keep(key));
        self.ripening.retain(|key, _| keep(key));
        self.attended.retain(|key, _| keep(key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(id: &str) -> State {
        State { attention: Some((id.into(), true)), ..Default::default() }
    }

    fn done(at: i64, is_wake: bool) -> State {
        State { finished_at: Some(at), is_wake, ..Default::default() }
    }

    #[test]
    fn each_event_is_told_once() {
        let mut gate = Gate::default();
        let mut see = |state: State, is_muted: bool| gate.observe(&"a", state, false, is_muted);
        assert_eq!(see(done(1, false), false), None, "what was so at the start");
        assert_eq!(see(State::default(), false), None);
        assert_eq!(see(ask("q1"), false), Some(News::Attention));
        assert_eq!(see(ask("q2"), false), Some(News::Attention));
        assert_eq!(see(ask("q1"), false), None, "the same request, shown again");
        assert_eq!(see(done(2, false), false), Some(News::Finished));
        assert_eq!(see(done(2, false), false), None, "the same rows after a reconnect");
        assert_eq!(see(done(3, false), true), None, "muted");
        assert_eq!(see(done(3, false), false), None, "no longer muted, but old");
        assert_eq!(see(done(4, false), false), Some(News::Finished), "finished while disconnected");
    }

    #[test]
    fn a_wake_is_told_only_if_nothing_follows() {
        let mut gate = Gate::default();
        gate.observe(&"a", State::default(), false, false);
        let Some(News::Later(first)) = gate.observe(&"a", done(1, true), false, false) else { panic!() };
        assert_eq!(gate.observe(&"a", State::default(), false, false), None);
        assert!(!gate.ripen(&"a", first), "another turn began");
        let Some(News::Later(second)) = gate.observe(&"a", done(2, true), false, false) else { panic!() };
        gate.pause();
        assert!(!gate.ripen(&"a", second), "nothing is known without a connection");
        let Some(News::Later(third)) = gate.observe(&"a", done(2, true), false, false) else { panic!() };
        assert!(gate.ripen(&"a", third));
        assert_eq!(gate.observe(&"a", done(2, true), false, false), None);
    }
}
