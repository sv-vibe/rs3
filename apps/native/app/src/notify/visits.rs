//! When to tell the server that the open thread was seen, as the web's `threadVisits.ts` does.
use std::time::{Duration, Instant};

/// Each visit is a command and a broadcast to every client, and a running thread changes many times
/// a second.
const EVERY: Duration = Duration::from_secs(60);
const RETRY: Duration = Duration::from_secs(10);

/// The open thread as the server has it now, in its own times.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shown {
    pub updated_at: i64,
    pub visited_at: Option<i64>,
    pub finished_at: Option<i64>,
    /// When a snooze ended.
    pub woke_at: Option<i64>,
}

#[derive(Debug, PartialEq)]
pub enum Visit {
    Send { at: i64, is_open: bool },
    /// Look again then.
    Wait(Duration),
    Nothing,
}

/// The visits of one opened thread.
pub struct Visits {
    pub stays_unread: bool,
    /// The server has not heard yet that it was opened.
    opens: bool,
    /// The newest state a visit was sent for. It also keeps the open thread unread after the user
    /// marks it so, which changes nothing else.
    sent: Option<i64>,
    sent_at: Option<Instant>,
    has_failed: bool,
}

impl Default for Visits {
    fn default() -> Self {
        Self { stays_unread: false, opens: true, sent: None, sent_at: None, has_failed: false }
    }
}

impl Visits {
    /// What to do while the user looks at the thread.
    pub fn look(&mut self, shown: Shown, now: Instant) -> Visit {
        if self.stays_unread { return Visit::Nothing; }
        let at = shown.woke_at.map_or(shown.updated_at, |woke| woke.max(shown.updated_at));
        let since = self.sent_at.map_or(EVERY, |sent| now - sent);
        if self.has_failed && since < RETRY {
            return Visit::Wait(RETRY - since);
        }
        if self.opens {
            return self.send(at, true, now);
        }
        if shown.visited_at.is_some_and(|visited| visited >= at) {
            self.has_failed = false;
            self.sent = self.sent.max(Some(at));
            return Visit::Nothing;
        }
        if !self.has_failed && self.sent.is_some_and(|sent| sent >= at) {
            return Visit::Nothing;
        }
        let is_new = |time: Option<i64>, seen: Option<i64>| time.is_some_and(|time| seen.is_none_or(|seen| time > seen));
        if self.has_failed || is_new(shown.finished_at, shown.visited_at) || is_new(shown.woke_at, shown.visited_at.max(self.sent)) || since >= EVERY {
            return self.send(at, false, now);
        }
        Visit::Wait(EVERY - since)
    }

    fn send(&mut self, at: i64, is_open: bool, now: Instant) -> Visit {
        (self.opens, self.sent, self.sent_at, self.has_failed) = (false, Some(at), Some(now), false);
        Visit::Send { at, is_open }
    }

    /// The visit for `at` did not arrive, or no answer says whether it did.
    pub fn failed(&mut self, at: i64, is_open: bool) {
        if self.sent == Some(at) {
            self.has_failed = true;
            self.opens |= is_open;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn news_is_seen_at_once_and_progress_now_and_then() {
        let (mut visits, start) = (Visits::default(), Instant::now());
        let at = |seconds| start + Duration::from_secs(seconds);
        let running = |updated_at, visited_at| Shown { updated_at, visited_at: Some(visited_at), ..Default::default() };
        assert_eq!(visits.look(running(10, 5), at(0)), Visit::Send { at: 10, is_open: true });
        assert_eq!(visits.look(running(10, 5), at(1)), Visit::Nothing, "its echo is on the way");
        assert_eq!(visits.look(running(12, 10), at(20)), Visit::Wait(Duration::from_secs(40)));
        let finished = Shown { finished_at: Some(13), ..running(13, 10) };
        assert_eq!(visits.look(finished, at(21)), Visit::Send { at: 13, is_open: false });
        let marked_unread = Shown { visited_at: Some(12), ..finished };
        assert_eq!(visits.look(marked_unread, at(200)), Visit::Nothing);
        visits.failed(13, false);
        assert_eq!(visits.look(finished, at(25)), Visit::Wait(Duration::from_secs(6)));
        assert_eq!(visits.look(finished, at(40)), Visit::Send { at: 13, is_open: false });
    }
}
