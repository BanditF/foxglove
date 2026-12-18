// SPDX-License-Identifier: MIT
//! DF2: a **Review...** or **Set up...** pressed on Settings > Developer asks the Modules page to
//! open that app's permission dialog; so does **Start again** on a tab card, for an app that needs
//! the user's OK first (#1553). The dialog lives there (it needs the page's supervisor and
//! first-run state), so the other surface only leaves a request here, from the user's own click,
//! and the Modules page takes it on its next frame. A request opens a dialog and nothing else:
//! the Allow in it is still the user's click.
#![cfg_attr(not(windows), allow(dead_code))]

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A request older than this was not made by a click on the page now showing: it is dropped, so
/// it can never open a dialog on a later, unrelated visit to the Modules page.
const LIFE: Duration = Duration::from_secs(5);

/// Which button was pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pressed {
    Review,
    SetUp,
    /// A tab card's: after Allow the app is turned on.
    StartAgain,
}

/// The requests waiting: (the app's id, the button, when it was asked). The app has one,
/// [`ASKS`]; a test makes its own, so no other test's click can change what it takes (#1915).
struct Queue(Mutex<Vec<(String, Pressed, Instant)>>);

static ASKS: Queue = Queue::new();

impl Queue {
    const fn new() -> Queue {
        Queue(Mutex::new(Vec::new()))
    }

    fn push_at(&self, id: &str, pressed: Pressed, at: Instant) {
        let mut a = self.0.lock().unwrap_or_else(|e| e.into_inner());
        a.clear();
        a.push((id.to_string(), pressed, at));
    }

    fn take_at(&self, now: Instant) -> Vec<(String, Pressed)> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(|e| e.into_inner()))
            .into_iter()
            .filter(|(_, _, at)| now.saturating_duration_since(*at) <= LIFE)
            .map(|(id, pressed, _)| (id, pressed))
            .collect()
    }
}

/// Leaves a request. Only the newest stands: a click replaces what was waiting.
pub fn push(id: &str, pressed: Pressed) {
    ASKS.push_at(id, pressed, Instant::now());
}

/// Takes the request left since the last take, if it is still fresh. One use only.
pub fn take() -> Vec<(String, Pressed)> {
    ASKS.take_at(Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_used_once_and_expires() {
        let q = Queue::new();
        let take = || q.take_at(Instant::now());
        q.push_at("a", Pressed::Review, Instant::now());
        q.push_at("b", Pressed::SetUp, Instant::now());
        // The newest stands, once.
        assert_eq!(take(), vec![("b".to_string(), Pressed::SetUp)]);
        assert!(take().is_empty());
        // Older than its life (the page was not shown right away): dropped, never opens later.
        let t0 = Instant::now();
        q.push_at("c", Pressed::Review, t0);
        assert!(q.take_at(t0 + LIFE + Duration::from_secs(1)).is_empty());
        // The stale one is gone for good, even when a later visit asks.
        assert!(take().is_empty());
        q.push_at("d", Pressed::StartAgain, t0);
        assert_eq!(
            q.take_at(t0 + LIFE),
            vec![("d".to_string(), Pressed::StartAgain)]
        );
    }
}
