//! Which engines live, and when an idle one closes (plan §2.3). Pure bookkeeping with the time
//! passed in, so tests drive it with a made-up clock and no sleeps.
//!
//! - Start on send: [`Lifecycle::admit`] says whether a conversation may start an engine now,
//!   must first close the longest-idle one, or must wait (every live engine is working).
//! - Idle close: one deadline per idle engine, reset by events ([`Lifecycle::set`],
//!   [`Lifecycle::touch`]). The owner arms one timer at [`Lifecycle::next_deadline`] and asks
//!   [`Lifecycle::due`] when it fires. No polling loop.
//! - Gaming: while the reservation is on, every idle engine is due at once; a running turn or
//!   a waiting card is never cut.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// What a live engine is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    /// No turn running, no card waiting: it may close at its deadline.
    Idle,
    /// A turn runs.
    Working,
    /// A permission card waits for the user.
    Waiting,
}

/// The answer to "may this conversation start its engine?".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admit {
    /// Its engine already runs.
    Live,
    /// Room for one more.
    Start,
    /// Close this idle engine first, then start.
    CloseFirst(String),
    /// Every live engine is busy: the message waits.
    Wait,
}

#[derive(Debug, Clone)]
struct Live {
    activity: Activity,
    since: Instant,
    /// (W3-4b) A small process that uses no graphics card (a conversation with the user's own
    /// key): Gaming mode and the reservation never close it. Only the idle time does.
    unaffected: bool,
}

/// The live engines of one app.
#[derive(Debug, Clone)]
pub struct Lifecycle {
    idle_after: Duration,
    max_live: usize,
    gaming: bool,
    live: BTreeMap<String, Live>,
}

/// The default idle time: the same as the local model's.
pub const IDLE_AFTER: Duration = Duration::from_secs(10 * 60);
/// The default live limit until the engine probe measures one.
pub const MAX_LIVE: usize = 3;

impl Default for Lifecycle {
    fn default() -> Self {
        Lifecycle::new(IDLE_AFTER, MAX_LIVE)
    }
}

impl Lifecycle {
    pub fn new(idle_after: Duration, max_live: usize) -> Lifecycle {
        Lifecycle {
            idle_after,
            max_live: max_live.max(1),
            gaming: false,
            live: BTreeMap::new(),
        }
    }

    pub fn max_live(&self) -> usize {
        self.max_live
    }

    pub fn live_count(&self) -> usize {
        self.live.len()
    }

    pub fn is_live(&self, id: &str) -> bool {
        self.live.contains_key(id)
    }

    pub fn activity(&self, id: &str) -> Option<Activity> {
        self.live.get(id).map(|l| l.activity)
    }

    /// See [`Admit`]. Changes nothing.
    pub fn admit(&self, id: &str) -> Admit {
        if self.live.contains_key(id) {
            return Admit::Live;
        }
        if self.live.len() < self.max_live {
            return Admit::Start;
        }
        self.live
            .iter()
            .filter(|(_, l)| l.activity == Activity::Idle)
            .min_by_key(|(_, l)| l.since)
            .map(|(k, _)| Admit::CloseFirst(k.clone()))
            .unwrap_or(Admit::Wait)
    }

    /// An engine started for `id` (it starts working on the message that started it).
    pub fn started(&mut self, id: &str, now: Instant) {
        self.set(id, Activity::Working, now);
    }

    /// An event changed what `id`'s engine does (a turn ended, a card came or was answered).
    /// Resets its deadline.
    pub fn set(&mut self, id: &str, activity: Activity, now: Instant) {
        let unaffected = self.live.get(id).is_some_and(|l| l.unaffected);
        self.live.insert(
            id.to_string(),
            Live {
                activity,
                since: now,
                unaffected,
            },
        );
    }

    /// (W3-4b) `id`'s engine uses no graphics card: Gaming mode and the reservation leave it
    /// alone ([`Lifecycle::set_gaming`]). Set after [`Lifecycle::started`]; ends with the engine.
    pub fn unaffected_by_gaming(&mut self, id: &str) {
        if let Some(l) = self.live.get_mut(id) {
            l.unaffected = true;
        }
    }

    /// The user typed in `id`: its deadline starts again. Unknown ids are ignored.
    pub fn touch(&mut self, id: &str, now: Instant) {
        if let Some(l) = self.live.get_mut(id) {
            l.since = now;
        }
    }

    /// `id`'s engine ended (closed, crashed or stopped).
    pub fn closed(&mut self, id: &str) {
        self.live.remove(id);
    }

    /// The gaming reservation turned on or off. Returns the engines to close now.
    pub fn set_gaming(&mut self, on: bool, now: Instant) -> Vec<String> {
        self.gaming = on;
        self.due(now)
    }

    /// When the next idle engine is due, if any.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.live
            .values()
            .filter(|l| l.activity == Activity::Idle)
            .map(|l| {
                if self.gaming && !l.unaffected {
                    l.since
                } else {
                    l.since + self.idle_after
                }
            })
            .min()
    }

    /// The idle engines whose deadline has passed at `now` (all idle ones while gaming).
    pub fn due(&self, now: Instant) -> Vec<String> {
        self.live
            .iter()
            .filter(|(_, l)| {
                l.activity == Activity::Idle
                    && ((self.gaming && !l.unaffected) || now >= l.since + self.idle_after)
            })
            .map(|(k, _)| k.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_secs(60);

    #[test]
    fn idle_engine_closes_at_its_deadline_and_events_reset_it() {
        let t0 = Instant::now();
        let mut l = Lifecycle::new(10 * MIN, 3);
        l.started("a", t0);
        assert_eq!(l.next_deadline(), None, "a working engine has no deadline");
        l.set("a", Activity::Idle, t0 + MIN);
        assert_eq!(l.next_deadline(), Some(t0 + 11 * MIN));
        assert!(l.due(t0 + 10 * MIN).is_empty());
        l.touch("a", t0 + 5 * MIN);
        assert!(l.due(t0 + 11 * MIN).is_empty(), "typing reset the deadline");
        assert_eq!(l.due(t0 + 15 * MIN), vec!["a".to_string()]);
        l.set("a", Activity::Waiting, t0 + 15 * MIN);
        assert!(
            l.due(t0 + 60 * MIN).is_empty(),
            "a waiting card is never closed"
        );
    }

    #[test]
    fn gaming_closes_idle_engines_and_leaves_running_ones() {
        let t0 = Instant::now();
        let mut l = Lifecycle::new(10 * MIN, 3);
        l.started("busy", t0);
        l.started("idle", t0);
        l.set("idle", Activity::Idle, t0);
        l.started("card", t0);
        l.set("card", Activity::Waiting, t0);
        assert_eq!(l.set_gaming(true, t0), vec!["idle".to_string()]);
        l.closed("idle");
        l.set("busy", Activity::Idle, t0 + MIN);
        assert_eq!(
            l.next_deadline(),
            Some(t0 + MIN),
            "due at once while gaming"
        );
        assert_eq!(l.due(t0 + MIN), vec!["busy".to_string()]);
        assert!(l.set_gaming(false, t0 + MIN).is_empty());
    }

    #[test]
    fn gaming_leaves_an_unaffected_engine_to_its_idle_time() {
        let t0 = Instant::now();
        let mut l = Lifecycle::new(10 * MIN, 3);
        l.started("key", t0);
        l.unaffected_by_gaming("key");
        l.started("local", t0);
        l.set("key", Activity::Idle, t0);
        l.set("local", Activity::Idle, t0);
        assert_eq!(l.set_gaming(true, t0), vec!["local".to_string()]);
        assert_eq!(l.next_deadline(), Some(t0), "the local one is due now");
        l.closed("local");
        assert_eq!(l.next_deadline(), Some(t0 + 10 * MIN));
        assert!(l.due(t0 + MIN).is_empty());
        assert_eq!(l.due(t0 + 10 * MIN), vec!["key".to_string()]);
        // The flag survives the engine's own events.
        l.set("key", Activity::Working, t0 + 11 * MIN);
        l.set("key", Activity::Idle, t0 + 12 * MIN);
        assert!(l.due(t0 + 13 * MIN).is_empty());
    }

    #[test]
    fn fourth_send_closes_the_longest_idle_or_waits() {
        let t0 = Instant::now();
        let mut l = Lifecycle::new(10 * MIN, 3);
        assert_eq!(l.admit("a"), Admit::Start);
        l.started("a", t0);
        l.started("b", t0);
        l.started("c", t0);
        assert_eq!(l.admit("a"), Admit::Live);
        assert_eq!(l.admit("d"), Admit::Wait);
        l.set("b", Activity::Idle, t0 + 2 * MIN);
        l.set("c", Activity::Idle, t0 + MIN);
        assert_eq!(l.admit("d"), Admit::CloseFirst("c".into()));
        l.closed("c");
        assert_eq!(l.admit("d"), Admit::Start);
    }
}
