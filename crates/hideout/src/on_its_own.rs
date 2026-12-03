// SPDX-License-Identifier: MIT
//! Giving an app back to run on its own (#1705, contract §8.6): the tray's one press.
//!
//! The app is saved off in the hub, the one inside the hub is stopped, and once nothing of it
//! runs the same program is started on its own. A notification says how it ended. The steps are
//! a small state machine ([`Flow`]) fed by events, and [`Doors`] is what it acts through, so the
//! tests drive it without a process. The wait for the app to close is one wait on the
//! supervisor's exit callback, bounded by the time a stop gets; nothing is polled.

use std::collections::BTreeSet;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hideout_supervisor::driver::{OnExit, Supervisor};
use hideout_supervisor::words;

use crate::handover::{Seen, Standalone};

/// What happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The off was saved (`true`), or couldn't be and nothing changed.
    Saved(bool),
    /// Nothing of the app runs inside the hub any more.
    Exited,
    /// It didn't close in the time a stop gets.
    TimedOut,
    /// The start on its own went through, or didn't.
    Started(bool),
}

/// What to do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    WaitExit,
    StartCopy,
    Say(Outcome),
}

/// How a press ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// A copy was open on its own already.
    AlreadyOwn,
    NotSaved,
    DidntClose,
    NotStarted,
}

impl Outcome {
    /// The notification's line for app `app`.
    pub fn line(self, app: &str) -> String {
        match self {
            Outcome::Done => words::on_its_own_done(app),
            Outcome::AlreadyOwn => words::on_its_own_already(app),
            Outcome::NotSaved => words::on_its_own_not_saved(app),
            Outcome::DidntClose => words::on_its_own_not_closed(app),
            Outcome::NotStarted => words::on_its_own_not_started(app),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum State {
    Saving,
    Stopping,
    Starting,
    Ended,
}

/// One press, from the save to the notification.
pub struct Flow {
    state: State,
    /// A copy was open on its own when it was pressed.
    copy_open: bool,
}

impl Flow {
    pub fn new(copy_open: bool) -> Flow {
        Flow {
            state: State::Saving,
            copy_open,
        }
    }

    /// The step that follows `event`; `None` for an event the press isn't waiting for.
    pub fn on(&mut self, event: Event) -> Option<Next> {
        let (state, next) = match (self.state, event) {
            (State::Saving, Event::Saved(false)) => (State::Ended, Next::Say(Outcome::NotSaved)),
            (State::Saving, Event::Saved(true)) if self.copy_open => {
                (State::Ended, Next::Say(Outcome::AlreadyOwn))
            }
            (State::Saving, Event::Saved(true)) => (State::Stopping, Next::WaitExit),
            (State::Stopping, Event::Exited) => (State::Starting, Next::StartCopy),
            (State::Stopping, Event::TimedOut) => (State::Ended, Next::Say(Outcome::DidntClose)),
            (State::Starting, Event::Started(true)) => (State::Ended, Next::Say(Outcome::Done)),
            (State::Starting, Event::Started(false)) => {
                (State::Ended, Next::Say(Outcome::NotStarted))
            }
            _ => return None,
        };
        self.state = state;
        Some(next)
    }
}

/// What a press acts through.
pub trait Doors {
    /// Whether a verified copy of the app is open on its own.
    fn copy_open(&self) -> bool;
    /// Saves the app off and stops it; on `Ok`, `exited` runs once nothing of it runs. On
    /// `Err` nothing changed.
    fn turn_off(&self, exited: OnExit) -> Result<(), String>;
    /// Starts the app on its own.
    fn start_copy(&self) -> Result<(), String>;
}

/// Carries one press through, waiting at most `limit` for the app to close.
pub fn run(doors: &impl Doors, limit: Duration) -> Outcome {
    let mut flow = Flow::new(doors.copy_open());
    let (tx, rx) = mpsc::channel();
    let saved = doors.turn_off(Box::new(move || {
        let _ = tx.send(());
    }));
    if let Err(e) = &saved {
        log::warn!("on its own: the off couldn't be saved: {e}");
    }
    let mut event = Event::Saved(saved.is_ok());
    loop {
        event = match flow.on(event) {
            Some(Next::Say(outcome)) => return outcome,
            Some(Next::WaitExit) => match rx.recv_timeout(limit) {
                Ok(()) => Event::Exited,
                Err(_) => Event::TimedOut,
            },
            Some(Next::StartCopy) => {
                let started = doors.start_copy();
                if let Err(e) = &started {
                    log::warn!("on its own: the copy didn't start: {e}");
                }
                Event::Started(started.is_ok())
            }
            // Each event above is the one its step waits for.
            None => unreachable!("an event the press isn't waiting for"),
        };
    }
}

/// The doors of the real hub, for one app.
struct HubDoors<'a> {
    sup: &'a Supervisor,
    copies: &'a dyn Standalone,
    id: &'a str,
}

impl Doors for HubDoors<'_> {
    fn copy_open(&self) -> bool {
        self.copies.seen(self.id) == Seen::Standalone
    }

    fn turn_off(&self, exited: OnExit) -> Result<(), String> {
        self.sup.turn_off_then(self.id, exited)
    }

    fn start_copy(&self) -> Result<(), String> {
        self.copies.start_copy(self.id)
    }
}

/// The apps with a press under way: a second press meanwhile does nothing.
#[derive(Clone, Default)]
pub struct Under(Arc<Mutex<BTreeSet<String>>>);

/// One press's place in [`Under`], given back on drop.
pub struct Place(Under, String);

impl Under {
    pub fn take(&self, id: &str) -> Option<Place> {
        let new = self.0.lock().unwrap().insert(id.to_string());
        new.then(|| Place(self.clone(), id.to_string()))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        (self.0).0.lock().unwrap().remove(&self.1);
    }
}

/// The tray's callback: carries a press for app `id` through on a thread of its own (the tray's
/// thread never waits), then shows how it ended.
pub fn on_press(sup: Supervisor, copies: Arc<dyn Standalone>) -> Arc<dyn Fn(String) + Send + Sync> {
    let under = Under::default();
    Arc::new(move |id: String| {
        let Some(place) = under.take(&id) else {
            return;
        };
        let (sup, copies) = (sup.clone(), copies.clone());
        let spawned = std::thread::Builder::new()
            .name("on-its-own".into())
            .spawn(move || {
                let _place = place;
                let app = sup.name_of(&id).unwrap_or_else(|| id.clone());
                let doors = HubDoors {
                    sup: &sup,
                    copies: &*copies,
                    id: &id,
                };
                let outcome = run(&doors, hideout_supervisor::policy::EXIT_AFTER_PIPE);
                log::info!("on its own: {id}: {outcome:?}");
                let line = outcome.line(&app);
                hideout_shell::notify::toast(
                    app,
                    line,
                    Vec::new(),
                    String::new(),
                    Arc::new(|_: &str| {}),
                );
            });
        if let Err(e) = spawned {
            log::error!("on its own: could not start: {e}");
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// A hub that only records. `exits` says whether the app closes.
    #[derive(Default)]
    struct Fake {
        copy_open: bool,
        busy: bool,
        stays: bool,
        broken: bool,
        steps: RefCell<Vec<&'static str>>,
        held: Cell<Option<OnExit>>,
    }

    impl Doors for Fake {
        fn copy_open(&self) -> bool {
            self.copy_open
        }

        fn turn_off(&self, exited: OnExit) -> Result<(), String> {
            if self.busy {
                return Err("the settings file is busy".into());
            }
            self.steps.borrow_mut().push("off");
            if self.stays {
                // Kept, never run: the app doesn't close.
                self.held.set(Some(exited));
            } else {
                self.steps.borrow_mut().push("exited");
                exited();
            }
            Ok(())
        }

        fn start_copy(&self) -> Result<(), String> {
            self.steps.borrow_mut().push("start");
            if self.broken {
                Err("no program".into())
            } else {
                Ok(())
            }
        }
    }

    const LIMIT: Duration = Duration::from_millis(20);

    #[test]
    fn off_is_saved_then_the_exit_then_one_start() {
        let f = Fake::default();
        assert_eq!(run(&f, LIMIT), Outcome::Done);
        assert_eq!(*f.steps.borrow(), ["off", "exited", "start"]);
    }

    #[test]
    fn nothing_starts_before_the_exit() {
        let mut flow = Flow::new(false);
        assert_eq!(flow.on(Event::Exited), None);
        assert_eq!(flow.on(Event::Started(true)), None);
        assert_eq!(flow.on(Event::Saved(true)), Some(Next::WaitExit));
        assert_eq!(flow.on(Event::Started(true)), None);
        assert_eq!(flow.on(Event::Exited), Some(Next::StartCopy));
        assert_eq!(flow.on(Event::Exited), None, "one start only");
        assert_eq!(
            flow.on(Event::Started(true)),
            Some(Next::Say(Outcome::Done))
        );
        assert_eq!(flow.on(Event::Exited), None);
    }

    #[test]
    fn a_save_that_fails_stops_and_starts_nothing() {
        let f = Fake {
            busy: true,
            ..Fake::default()
        };
        assert_eq!(run(&f, LIMIT), Outcome::NotSaved);
        assert!(f.steps.borrow().is_empty());
    }

    #[test]
    fn an_app_that_does_not_close_gets_no_copy_beside_it() {
        let f = Fake {
            stays: true,
            ..Fake::default()
        };
        assert_eq!(run(&f, LIMIT), Outcome::DidntClose);
        assert_eq!(*f.steps.borrow(), ["off"]);
    }

    #[test]
    fn a_start_that_fails_is_said() {
        let f = Fake {
            broken: true,
            ..Fake::default()
        };
        assert_eq!(run(&f, LIMIT), Outcome::NotStarted);
    }

    #[test]
    fn with_a_copy_open_already_the_off_is_saved_and_nothing_started() {
        let f = Fake {
            copy_open: true,
            stays: true,
            ..Fake::default()
        };
        assert_eq!(run(&f, LIMIT), Outcome::AlreadyOwn);
        assert_eq!(*f.steps.borrow(), ["off"]);
    }

    #[test]
    fn a_second_press_waits_for_the_first_to_end() {
        let under = Under::default();
        let first = under.take("foxglove").expect("free");
        assert!(under.take("foxglove").is_none());
        assert!(under.take("other").is_some());
        drop(first);
        assert!(under.take("foxglove").is_some());
    }

    #[test]
    fn each_line_names_a_next_step_in_plain_words() {
        for (outcome, step) in [
            (Outcome::Done, "turn it on in Apps"),
            (Outcome::AlreadyOwn, "turn it on in Apps"),
            (Outcome::NotSaved, "Try again"),
            (Outcome::DidntClose, "Quit Hideout from its tray"),
            (Outcome::NotStarted, "Start Foxglove from the Start menu"),
        ] {
            let line = outcome.line("Foxglove");
            assert!(line.contains(step), "{line}");
            let lower = line.to_lowercase();
            for word in ["module", "hash", "grant", "provider"] {
                assert!(!lower.contains(word), "{line}");
            }
        }
        assert_eq!(
            words::on_its_own_label("Foxglove"),
            "Run Foxglove on its own"
        );
    }
}
