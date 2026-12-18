//! "Still waiting for Anthropic" (W3-4e): one deadline per conversation that runs with the
//! user's own key and has heard nothing from its engine for [`STILL_WAITING_AFTER`]. Pure
//! bookkeeping with the time passed in, so tests drive it with a made-up clock and no sleeps
//! (the shape of `hideout_acp::Lifecycle`).
//!
//! - The service arms a conversation's deadline whenever the rule holds (key route, working,
//!   not paused, no card waiting, no tool running) and clears it whenever it doesn't; arming
//!   again moves it. The app's loop folds [`Quiet::next`] into its one wait: no thread, no tick.
//! - A deadline that passes is **removed** by [`Quiet::due`]: it fires once, and none is left
//!   until the next engine event arms one again. Nothing is written to the disk.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How long a key conversation's reply may stay silent before the status line says so.
/// A code constant, beside the local route's `LONG_WAKE`.
pub const STILL_WAITING_AFTER: Duration = Duration::from_secs(45);

/// The status line's one new string: "Still waiting" is all the app knows (the engine's own
/// retries are inside it), "the reply may still come" is true in every case, and Stop's real
/// cost is named. Visible text and accessible text are this same string.
pub const STILL_WAITING: &str = "Still waiting for Anthropic. The reply may still come. \
                                 To give up, press Stop; your message stays here.";

/// The deadlines of the key conversations that are working with nothing heard.
#[derive(Debug, Clone, Default)]
pub struct Quiet {
    at: HashMap<String, Instant>,
}

impl Quiet {
    /// `id` has heard something (or just began): its deadline is `now` + [`STILL_WAITING_AFTER`].
    pub fn arm(&mut self, id: &str, now: Instant) {
        self.at.insert(id.to_string(), now + STILL_WAITING_AFTER);
    }

    /// `id` has no deadline.
    pub fn clear(&mut self, id: &str) {
        self.at.remove(id);
    }

    /// `id`'s deadline, if it has one.
    pub fn deadline(&self, id: &str) -> Option<Instant> {
        self.at.get(id).copied()
    }

    /// The soonest deadline, for the loop's one wait.
    pub fn next(&self) -> Option<Instant> {
        self.at.values().min().copied()
    }

    /// The conversations whose deadline has come at `now`, the earliest first and by id when
    /// two share one. Each is removed: it fires once.
    pub fn due(&mut self, now: Instant) -> Vec<String> {
        let mut due: Vec<(Instant, String)> = self
            .at
            .iter()
            .filter(|(_, at)| **at <= now)
            .map(|(id, at)| (*at, id.clone()))
            .collect();
        due.sort();
        for (_, id) in &due {
            self.at.remove(id);
        }
        due.into_iter().map(|(_, id)| id).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn a_deadline_fires_once_at_45_seconds_and_a_rearm_moves_it() {
        let t0 = Instant::now();
        let mut q = Quiet::default();
        q.arm("a", t0);
        assert_eq!(q.next(), Some(t0 + secs(45)));
        assert!(q.due(t0 + secs(44)).is_empty());
        assert_eq!(q.next(), Some(t0 + secs(45)), "not yet: still armed");
        assert_eq!(q.due(t0 + secs(45)), vec!["a".to_string()]);
        assert_eq!(q.next(), None, "fired once: nothing is left");
        assert!(q.due(t0 + secs(500)).is_empty());

        q.arm("a", t0);
        q.arm("a", t0 + secs(30));
        assert_eq!(q.deadline("a"), Some(t0 + secs(75)));
        assert!(q.due(t0 + secs(60)).is_empty());
        q.clear("a");
        assert_eq!(q.next(), None);
        assert!(q.due(t0 + secs(500)).is_empty());
    }

    #[test]
    fn the_soonest_of_several_is_next() {
        let t0 = Instant::now();
        let mut q = Quiet::default();
        q.arm("a", t0 + secs(10));
        q.arm("b", t0);
        assert_eq!(q.next(), Some(t0 + secs(45)));
        assert_eq!(q.due(t0 + secs(45)), vec!["b".to_string()]);
        assert_eq!(q.next(), Some(t0 + secs(55)));
    }

    #[test]
    fn due_comes_earliest_first_then_by_id() {
        let t0 = Instant::now();
        let mut q = Quiet::default();
        q.arm("c", t0);
        q.arm("b", t0 + secs(5));
        q.arm("a", t0 + secs(5));
        q.arm("z", t0 + secs(1));
        q.arm("late", t0 + secs(100));
        assert_eq!(q.due(t0 + secs(60)), ["c", "z", "a", "b"]);
        assert_eq!(q.next(), Some(t0 + secs(145)));
    }
}
