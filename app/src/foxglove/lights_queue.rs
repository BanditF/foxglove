//! The line to the keyboard ([`super::keyboard_settings`]): one command is sent at a time, and
//! while it is, one lighting change of each kind waits its turn, the newest in place of the one
//! before it, so the last pick is never lost. Anything else asked meanwhile is turned away.
//!
//! Pure and in memory: no thread, no timer, nothing saved.

use std::time::Instant;

/// What a lighting change changes: at most one of each waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Lights,
    /// Hue, saturation and brightness go together.
    Colour,
    Effect,
    Speed,
}

const KINDS: usize = 4;

/// What became of a job offered to the line.
#[derive(Debug, PartialEq)]
pub enum Offer<J> {
    /// The line was free: send this one now, then ask [`Queue::next`].
    Start(J),
    /// It waits its turn.
    Waiting,
    /// A command is being sent and this one can't wait.
    Busy,
}

pub struct Queue<J> {
    busy: bool,
    /// In the order they go out.
    waiting: Vec<(Kind, J)>,
    /// When the last waiting change of each kind went out.
    went: [Option<Instant>; KINDS],
}

impl<J> Default for Queue<J> {
    fn default() -> Self {
        Queue::new()
    }
}

impl<J> Queue<J> {
    pub const fn new() -> Self {
        Queue {
            busy: false,
            waiting: Vec::new(),
            went: [None; KINDS],
        }
    }

    /// A command is being sent.
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// `kind` is a lighting change's; `None` for a command that can't wait.
    pub fn offer(&mut self, kind: Option<Kind>, job: J) -> Offer<J> {
        if !self.busy {
            self.busy = true;
            return Offer::Start(job);
        }
        let Some(kind) = kind else {
            return Offer::Busy;
        };
        // The newest of a kind takes the older one's place, at the back of the line: what was
        // asked last is sent last.
        self.waiting.retain(|(k, _)| *k != kind);
        self.waiting.push((kind, job));
        Offer::Waiting
    }

    /// The command being sent is done: the next one to send, or the line is free.
    pub fn next(&mut self, now: Instant) -> Option<J> {
        if self.waiting.is_empty() {
            self.busy = false;
            return None;
        }
        let (kind, job) = self.waiting.remove(0);
        self.went[kind as usize] = Some(now);
        Some(job)
    }

    /// When a change of `kind` that had to wait went out: `now` while it still waits, `None` if
    /// none ever waited.
    pub fn sent_at(&self, kind: Kind, now: Instant) -> Option<Instant> {
        if self.waiting.iter().any(|(k, _)| *k == kind) {
            return Some(now);
        }
        self.went[kind as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn busy_then_two_changes_sends_the_newest_once() {
        let mut q = Queue::new();
        let t = Instant::now();
        assert_eq!(q.offer(Some(Kind::Effect), 1), Offer::Start(1));
        assert_eq!(q.offer(Some(Kind::Effect), 2), Offer::Waiting);
        assert_eq!(q.offer(Some(Kind::Effect), 3), Offer::Waiting);
        assert_eq!(q.next(t), Some(3));
        assert!(q.busy());
        assert_eq!(q.next(t), None);
        assert!(!q.busy());
        assert_eq!(q.offer(Some(Kind::Effect), 4), Offer::Start(4));
    }

    #[test]
    fn each_kind_waits_and_goes_out_in_the_order_last_asked() {
        let mut q = Queue::new();
        let t = Instant::now();
        q.offer(Some(Kind::Speed), "first");
        q.offer(Some(Kind::Lights), "off");
        q.offer(Some(Kind::Effect), "effect");
        q.offer(Some(Kind::Colour), "colour");
        q.offer(Some(Kind::Speed), "speed");
        q.offer(Some(Kind::Lights), "on");
        let sent: Vec<_> = std::iter::from_fn(|| q.next(t)).collect();
        assert_eq!(sent, ["effect", "colour", "speed", "on"]);
    }

    #[test]
    fn a_command_that_cannot_wait_is_turned_away_while_busy() {
        let mut q = Queue::new();
        assert_eq!(q.offer(None, 1), Offer::Start(1));
        assert_eq!(q.offer(None, 2), Offer::Busy);
        // A lighting change waits behind it all the same.
        assert_eq!(q.offer(Some(Kind::Lights), 3), Offer::Waiting);
        assert_eq!(q.next(Instant::now()), Some(3));
    }

    #[test]
    fn a_change_that_waited_counts_from_when_it_went_out() {
        let mut q = Queue::new();
        let t = Instant::now();
        let later = t + Duration::from_secs(9);
        q.offer(Some(Kind::Effect), 1);
        assert_eq!(q.sent_at(Kind::Effect, t), None);
        q.offer(Some(Kind::Effect), 2);
        assert_eq!(q.sent_at(Kind::Effect, later), Some(later), "still waiting");
        assert_eq!(q.sent_at(Kind::Speed, later), None);
        q.next(later);
        assert_eq!(
            q.sent_at(Kind::Effect, later + Duration::from_secs(1)),
            Some(later)
        );
    }
}
