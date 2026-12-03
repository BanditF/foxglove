// SPDX-License-Identifier: MIT
//! The hub's half of the sign-in hand-over wait (sign-in hand-over slice 3). A `foxglove.exe
//! --tray` that was told "Hideout starts you" waits, at most 30 s, on one named kernel event
//! (`hideout_acl::signin_event`). The hub sets it once it has decided about Foxglove's row: the
//! row is running as an app, or definitely not starting (safe mode, stopped, waiting for an
//! answer, off), or Foxglove is not an app in this hub at all. The event is a hint only: the
//! waiter then runs its own verified check. Only a `--tray` (sign-in) start in a normal hub
//! (never a `HIDEOUT_CONFIG_DIR` / `HIDEOUT_HOME` run) opens it. Event driven, no polling.

use hideout_router::Out;
use serde_json::Value;

/// The module the waiting copy is.
const MODULE: &str = crate::keyboard_actions::MODULE;

/// What the hub decided about Foxglove's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Running as an app.
    Running,
    /// Not starting, and why (the log's words).
    NotRunning(&'static str),
}

/// A router fact `key` = `value` as a decision, or `None` while the row is still deciding
/// (starting, restarting, updating) or the fact is not about this row.
pub fn decide(key: &str, value: &Value) -> Option<Decision> {
    if key == "hub.safe_mode" {
        return (value == &Value::Bool(true)).then_some(Decision::NotRunning("safe mode"));
    }
    if key != format!("module.{MODULE}.state") {
        return None;
    }
    // An enabled row that is resting (idle) publishes a null state: nothing will start it now.
    if value == &Value::Null {
        return Some(Decision::NotRunning("idle"));
    }
    Some(match value.as_str()? {
        // `waiting` (running, a dependency is down) and `update-waiting` (the old version keeps
        // running while an update waits) both have Foxglove running as an app.
        "running" | "waiting" | "update-waiting" => Decision::Running,
        "crash-stopped" | "crash-looped" => Decision::NotRunning("stopped after crashes"),
        "needs-hub" => Decision::NotRunning("waiting for an answer"),
        "off" => Decision::NotRunning("turned off in Hideout"),
        "install-failed" => Decision::NotRunning("could not install or update"),
        "revoked" => Decision::NotRunning("withdrawn"),
        "quarantined" => Decision::NotRunning("blocked"),
        _ => return None,
    })
}

/// Foxglove is not an app in this hub's inventory: nothing will start it, so answer at once.
pub fn decision_for_inventory(ids: &[String]) -> Option<Decision> {
    (!ids.iter().any(|i| i == MODULE)).then_some(Decision::NotRunning("runs on its own"))
}

/// The log line for a decision (`after`: time since the hub started).
pub fn line(d: &Decision, after: std::time::Duration) -> String {
    let s = format!("{:.1} s", after.as_secs_f64());
    match d {
        Decision::Running => {
            format!("sign-in: Foxglove running as an app after {s}; told a waiting copy")
        }
        Decision::NotRunning(why) => format!(
            "sign-in: Foxglove not started ({why}); told a waiting copy to start on its own"
        ),
    }
}

/// Where a decision goes (a kernel event on Windows; a fake in tests).
pub trait Sink: Send + Sync {
    fn set(&self) -> std::io::Result<()>;
}

impl Sink for hideout_acl::signin_event::SignInEvent {
    fn set(&self) -> std::io::Result<()> {
        hideout_acl::signin_event::SignInEvent::set(self)
    }
}

/// Tells the waiting copy once, at the first decision.
pub struct Signal {
    sink: Box<dyn Sink>,
    since: std::time::Instant,
    done: std::sync::atomic::AtomicBool,
}

impl Signal {
    pub fn new(sink: Box<dyn Sink>, since: std::time::Instant) -> Self {
        Self {
            sink,
            since,
            done: Default::default(),
        }
    }

    /// Sets the event for `d` (once); `log` gets the line.
    pub fn tell(&self, d: &Decision, now: std::time::Instant, log: impl FnOnce(&str)) {
        if self.done.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        match self.sink.set() {
            Ok(()) => log(&line(d, now.saturating_duration_since(self.since))),
            Err(e) => log(&format!("sign-in: could not tell a waiting copy: {e}")),
        }
    }
}

static SIGNAL: std::sync::OnceLock<Signal> = std::sync::OnceLock::new();

/// A sign-in (`--tray`) start of a normal hub opens the event. Anything else opens nothing.
pub fn install(tray_start: bool, overridden: bool) {
    if !tray_start || overridden {
        return;
    }
    match hideout_acl::signin_event::SignInEvent::open() {
        Ok(ev) => {
            if ev.existed() {
                log::info!("sign-in: the hand-over event already existed when the hub opened it");
            }
            let _ = SIGNAL.set(Signal::new(Box::new(ev), std::time::Instant::now()));
        }
        Err(e) => log::warn!("sign-in: the hand-over event could not be opened: {e}"),
    }
}

/// A copy is about to be started to run on its own (#1705). A hub that was not started at
/// sign-in never opened the event, and a `--tray` start told "Hideout starts you" would wait
/// out its limit on it: open it, set it, and keep it for this run.
#[cfg(windows)]
pub fn given_back() {
    static HELD: std::sync::OnceLock<hideout_acl::signin_event::SignInEvent> =
        std::sync::OnceLock::new();
    // A sign-in hub holds the event already, and has set it by the time a row is turned off.
    if SIGNAL.get().is_some() || HELD.get().is_some() {
        return;
    }
    match hideout_acl::signin_event::SignInEvent::open().and_then(|ev| ev.set().map(|()| ev)) {
        Ok(ev) => {
            let _ = HELD.set(ev);
        }
        Err(e) => log::warn!("sign-in: could not tell a copy started on its own: {e}"),
    }
}

/// A router event: the first fact that settles Foxglove's row sets the event.
pub fn on_event(o: &Out) {
    if let (Some(sig), Out::Fact { key, value }) = (SIGNAL.get(), o) {
        if let Some(d) = decide(key, value) {
            sig.tell(&d, std::time::Instant::now(), |l| log::info!("{l}"));
        }
    }
}

/// The inventory is read: Foxglove not being an app here settles its row too.
pub fn on_inventory(ids: &[String]) {
    if let (Some(sig), Some(d)) = (SIGNAL.get(), decision_for_inventory(ids)) {
        sig.tell(&d, std::time::Instant::now(), |l| log::info!("{l}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    fn state(v: &str) -> Option<Decision> {
        decide(&format!("module.{MODULE}.state"), &json!(v))
    }

    #[test]
    fn running_and_every_definite_no_settle_the_row() {
        assert_eq!(state("running"), Some(Decision::Running));
        assert_eq!(
            state("crash-stopped"),
            Some(Decision::NotRunning("stopped after crashes"))
        );
        assert_eq!(state("waiting"), Some(Decision::Running));
        assert_eq!(state("update-waiting"), Some(Decision::Running));
        assert_eq!(
            state("needs-hub"),
            Some(Decision::NotRunning("waiting for an answer"))
        );
        assert_eq!(state("crash-looped"), state("crash-stopped"));
        for (st, why) in [
            ("off", "turned off in Hideout"),
            ("install-failed", "could not install or update"),
            ("revoked", "withdrawn"),
            ("quarantined", "blocked"),
        ] {
            assert_eq!(state(st), Some(Decision::NotRunning(why)), "{st}");
            let l = line(&state(st).unwrap(), std::time::Duration::ZERO);
            assert_eq!(
                l,
                format!(
                    "sign-in: Foxglove not started ({why}); told a waiting copy to start on its own"
                )
            );
            assert!(!l.contains("(not started)"));
        }
    }

    #[test]
    fn a_row_still_deciding_settles_nothing() {
        for v in ["starting", "restarting", "updating", "update-busy"] {
            assert_eq!(state(v), None, "{v}");
        }
        // A null state is the idle row: nothing is starting it, so the copy is told at once.
        assert_eq!(
            decide(&format!("module.{MODULE}.state"), &Value::Null),
            Some(Decision::NotRunning("idle"))
        );
        assert_eq!(decide("module.other.state", &json!("running")), None);
    }

    #[test]
    fn safe_mode_answers_at_once_and_off_does_not() {
        assert_eq!(
            decide("hub.safe_mode", &json!(true)),
            Some(Decision::NotRunning("safe mode"))
        );
        assert_eq!(decide("hub.safe_mode", &json!(false)), None);
    }

    #[test]
    fn foxglove_missing_from_the_inventory_answers_at_once() {
        assert!(decision_for_inventory(&[]).is_some());
        assert_eq!(decision_for_inventory(&[MODULE.to_string()]), None);
    }

    #[test]
    fn the_lines_are_exact() {
        let t = std::time::Duration::from_millis(3800);
        assert_eq!(
            line(&Decision::Running, t),
            "sign-in: Foxglove running as an app after 3.8 s; told a waiting copy"
        );
        assert_eq!(
            line(&Decision::NotRunning("safe mode"), t),
            "sign-in: Foxglove not started (safe mode); told a waiting copy to start on its own"
        );
    }

    struct Count(Arc<Mutex<u32>>);
    impl Sink for Count {
        fn set(&self) -> std::io::Result<()> {
            *self.0.lock().unwrap() += 1;
            Ok(())
        }
    }

    #[test]
    fn only_the_first_decision_sets_the_event() {
        let n = Arc::new(Mutex::new(0));
        let t0 = std::time::Instant::now();
        let s = Signal::new(Box::new(Count(n.clone())), t0);
        let mut lines = Vec::new();
        s.tell(&Decision::Running, t0, |l| lines.push(l.to_string()));
        s.tell(&Decision::NotRunning("safe mode"), t0, |l| {
            lines.push(l.to_string())
        });
        assert_eq!(*n.lock().unwrap(), 1);
        assert_eq!(lines.len(), 1);
    }

    #[test]
    fn nothing_opens_without_a_sign_in_start_or_in_a_test_run() {
        install(false, false);
        install(true, true);
        assert!(SIGNAL.get().is_none());
    }
}
