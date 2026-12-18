// SPDX-License-Identifier: MIT
//! Windows ending the session (sign-out, restart, shut-down; #1746): Hideout saves, stops what
//! it hosts with a short wait and ends itself, well inside the time Windows gives, whatever the
//! window's own thread is doing.
//!
//! - **Save first.** `WM_QUERYENDSESSION` starts the saves at once (tabs, the window's place and
//!   what the session keeps), on a thread of their own; they run whether or not the end goes
//!   ahead, and change nothing a later start reads differently.
//! - **Then stop, bounded.** At the end (`WM_ENDSESSION` TRUE), the saves get what is left of
//!   [`SAVE_WAIT`], then every stop runs at once, all of them within [`STOP_WAIT`] together. A
//!   stop that doesn't come back in time is left: nothing waits on an app's reply or a child
//!   page's answer. Then the clean-end mark, and the process ends.
//! - **A window that doesn't answer.** Windows sends the end only once every window of the
//!   process answered the question. If no end (or cancel) comes within [`QUESTION_WAIT`] and the
//!   main window doesn't answer, Hideout ends the same way without it, so it is never the app
//!   Windows waits on.
//!
//! Nothing here polls: threads block on a channel with a deadline.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// At most this long for the saves, counted from the question.
pub const SAVE_WAIT: Duration = Duration::from_millis(1500);
/// At most this long for every stop together.
pub const STOP_WAIT: Duration = Duration::from_secs(2);
/// How long the question waits for the end (or its cancel) before it looks at the window.
pub const QUESTION_WAIT: Duration = Duration::from_secs(4);

/// A save made at the session's end (any thread).
pub type Save = Arc<dyn Fn() + Send + Sync>;
/// A stop made at the session's end, told how long it may take (any thread).
pub type Stop = Arc<dyn Fn(Duration) + Send + Sync>;

/// What the session's end did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ended {
    /// Every save came back within its wait.
    pub saved: bool,
    /// Every stop came back within its wait.
    pub stopped: bool,
    /// From the start of the saves to the end of the stops.
    pub took: Duration,
}

/// Saves running, started at the question.
pub struct Saving {
    since: Instant,
    done: mpsc::Receiver<()>,
}

/// Starts `saves`, in order, on a thread of their own. Returns at once.
pub fn start_saves(saves: Vec<Save>) -> Saving {
    let (tx, done) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("hideout-session-save".into())
        .spawn(move || {
            for s in saves {
                s();
            }
            let _ = tx.send(());
        });
    if let Err(e) = spawned {
        log::warn!("session end: the saves could not start: {e}");
    }
    Saving {
        since: Instant::now(),
        done,
    }
}

/// Waits for the saves (what is left of `save_wait` from their start), then runs every stop at
/// once and waits for them at most `stop_wait` together. Never longer than both waits.
pub fn finish(saving: Saving, stops: Vec<Stop>, save_wait: Duration, stop_wait: Duration) -> Ended {
    let left = save_wait.saturating_sub(saving.since.elapsed());
    let saved = !matches!(
        saving.done.recv_timeout(left),
        Err(RecvTimeoutError::Timeout)
    );
    let stopped = run_stops(stops, stop_wait);
    Ended {
        saved,
        stopped,
        took: saving.since.elapsed(),
    }
}

static SAVES: Mutex<Vec<Save>> = Mutex::new(Vec::new());
static STOPS: Mutex<Vec<Stop>> = Mutex::new(Vec::new());

/// Adds a save for the session's end (the shell's tabs and window place).
pub fn on_save(s: Save) {
    SAVES.lock().unwrap_or_else(|e| e.into_inner()).push(s);
}

/// The session's saves on their own (a hung hub's end, #2093), waited for at most
/// [`SAVE_WAIT`]; whether they came back.
pub fn save_now() -> bool {
    !matches!(
        start_saves(saves()).done.recv_timeout(SAVE_WAIT),
        Err(RecvTimeoutError::Timeout)
    )
}

/// Adds a stop for the session's end (the hub's hosted programs).
pub fn on_stop(s: Stop) {
    STOPS.lock().unwrap_or_else(|e| e.into_inner()).push(s);
}

/// How long a quit from the tray (or the window menu) waits for [`on_quit`] stops, together.
pub const QUIT_WAIT: Duration = Duration::from_secs(15);
/// The same on a console signal (Windows gives a closing console about 5 seconds).
pub const CONSOLE_WAIT: Duration = Duration::from_secs(4);

/// The stops of every way Hideout ends on purpose (v1.44: the hub's local services that stop
/// with the app), run once. The process has one ([`on_quit`], [`quit`]); a test makes its own.
pub struct Quit {
    stops: Mutex<Vec<Stop>>,
    once: std::sync::Once,
    /// What the one run returned, for every later call.
    result: OnceLock<bool>,
}

impl Quit {
    pub const fn new() -> Quit {
        Quit {
            stops: Mutex::new(Vec::new()),
            once: std::sync::Once::new(),
            result: OnceLock::new(),
        }
    }

    pub fn add(&self, s: Stop) {
        self.stops.lock().unwrap_or_else(|e| e.into_inner()).push(s);
    }

    pub fn len(&self) -> usize {
        self.stops.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Runs every stop at once, once (a second caller, or a quit and a session end together,
    /// waits for the first), and waits at most `within` for them together. Whether all came
    /// back in time: the first run's answer, whoever asks. Never longer than `within` for the
    /// first caller, whatever a stop does.
    pub fn run(&self, within: Duration) -> bool {
        self.once.call_once(|| {
            let stops = self.stops.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let all = stops.is_empty() || run_stops(stops, within);
            let _ = self.result.set(all);
        });
        self.result.get().copied().unwrap_or(false)
    }
}

impl Default for Quit {
    fn default() -> Self {
        Quit::new()
    }
}

static QUIT: Quit = Quit::new();

/// Adds a stop for every way Hideout ends on purpose: the tray's Quit, a console signal and the
/// session's end. It is told how long it may take.
pub fn on_quit(s: Stop) {
    QUIT.add(s);
}

/// How many stops [`on_quit`] holds.
pub fn quit_stops() -> usize {
    QUIT.len()
}

/// Runs every [`on_quit`] stop (see [`Quit::run`]).
pub fn quit(within: Duration) -> bool {
    QUIT.run(within)
}

/// `stops` and the quit's run, for the session's end (it rides in the same wait).
fn with_quit(mut stops: Vec<Stop>, q: &'static Quit) -> Vec<Stop> {
    stops.push(Arc::new(move |within| {
        q.run(within);
    }));
    stops
}

/// Runs `stops` at once and waits for them at most `wait` together; whether all came back.
fn run_stops(stops: Vec<Stop>, wait: Duration) -> bool {
    let (tx, done) = mpsc::channel();
    let n = stops.len();
    for (i, stop) in stops.into_iter().enumerate() {
        let tx = tx.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("hideout-session-stop-{i}"))
            .spawn(move || {
                stop(wait);
                let _ = tx.send(());
            });
        if let Err(e) = spawned {
            log::warn!("session end: a stop could not start: {e}");
        }
    }
    drop(tx);
    let deadline = Instant::now() + wait;
    let mut back = 0;
    while back < n {
        match done.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(()) => back += 1,
            Err(_) => break,
        }
    }
    back == n
}

fn saves() -> Vec<Save> {
    SAVES.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn stops() -> Vec<Stop> {
    STOPS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// What came after the question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// `WM_ENDSESSION` TRUE: the session ends.
    Ends,
    /// `WM_ENDSESSION` FALSE: the end was cancelled.
    Cancelled,
}

/// The one session end of this process.
struct Session {
    saving: Mutex<Option<Saving>>,
    answer: Mutex<Option<mpsc::Sender<Answer>>>,
}

static SESSION: OnceLock<Session> = OnceLock::new();

fn session() -> &'static Session {
    SESSION.get_or_init(|| Session {
        saving: Mutex::new(None),
        answer: Mutex::new(None),
    })
}

/// `WM_QUERYENDSESSION`: the saves start, and a watch for a window that doesn't answer. Returns
/// at once. `hung`: whether the main window doesn't answer; `end`: ends the process.
pub fn asked(hung: fn() -> bool, end: fn(Ended) -> !) {
    let s = session();
    {
        let mut saving = s.saving.lock().unwrap_or_else(|e| e.into_inner());
        if saving.is_none() {
            *saving = Some(start_saves(saves()));
        }
    }
    let (tx, rx) = mpsc::channel();
    *s.answer.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    let spawned = std::thread::Builder::new()
        .name("hideout-session-watch".into())
        .spawn(move || {
            if let Err(RecvTimeoutError::Timeout) = rx.recv_timeout(QUESTION_WAIT) {
                if hung() {
                    log::warn!(
                        "Windows is ending the session and the window doesn't answer: ending without it"
                    );
                    end(ends_now());
                }
            }
        });
    if let Err(e) = spawned {
        log::warn!("session end: no watch for the window: {e}");
    }
}

/// `WM_ENDSESSION` FALSE: the end was cancelled; Hideout runs on (what was saved stays saved).
pub fn cancelled() {
    let s = session();
    if let Some(tx) = s.answer.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = tx.send(Answer::Cancelled);
    }
    // The next question saves again.
    s.saving.lock().unwrap_or_else(|e| e.into_inner()).take();
}

/// `WM_ENDSESSION` TRUE (or a window that doesn't answer): the saves finish, the stops run,
/// each bounded. Returns what it did; the caller marks the end clean and ends the process.
/// Runs once: a second caller (the end and the watch at the same time) gets the first's result.
pub fn ends_now() -> Ended {
    static ONCE: OnceLock<Ended> = OnceLock::new();
    *ONCE.get_or_init(|| {
        let s = session();
        if let Some(tx) = s.answer.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send(Answer::Ends);
        }
        let saving = s
            .saving
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap_or_else(|| start_saves(saves()));
        // The quit stops (v1.44) ride along, within the same wait.
        finish(saving, with_quit(stops(), &QUIT), SAVE_WAIT, STOP_WAIT)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type Said = Arc<Mutex<Vec<&'static str>>>;

    fn said(s: &Said, what: &'static str) {
        s.lock().unwrap().push(what);
    }

    /// A stop that never comes back: an app that doesn't answer. It blocks on a channel whose
    /// sender the test keeps, so it is still waiting when the test ends.
    fn never_answers(s: Said, keep: &mut Vec<mpsc::Sender<()>>) -> Stop {
        let (tx, rx) = mpsc::channel::<()>();
        keep.push(tx);
        let rx = Mutex::new(rx);
        Arc::new(move |_within| {
            said(&s, "stop began");
            let _ = rx.lock().unwrap().recv();
        })
    }

    /// What must hold (#1746): with an app that never answers, the end is over within the
    /// waits, and the save happened before any stop began.
    #[test]
    fn an_app_that_never_answers_is_left_within_the_bound() {
        let s: Said = Arc::default();
        let mut keep = Vec::new();
        let (a, b) = (s.clone(), s.clone());
        let saves: Vec<Save> = vec![
            Arc::new(move || said(&a, "tabs saved")),
            Arc::new(move || said(&b, "session saved")),
        ];
        let c = s.clone();
        let quick: Stop = Arc::new(move |_| said(&c, "quick app stopped"));
        let stops = vec![never_answers(s.clone(), &mut keep), quick];
        let t0 = Instant::now();
        let ended = finish(start_saves(saves), stops, SAVE_WAIT, STOP_WAIT);
        let took = t0.elapsed();
        assert!(ended.saved && !ended.stopped, "{ended:?}");
        assert!(
            took >= STOP_WAIT,
            "it didn't give the apps their wait: {took:?}"
        );
        assert!(
            took < STOP_WAIT + Duration::from_millis(1500),
            "past the bound: {took:?}"
        );
        let s = s.lock().unwrap().clone();
        assert_eq!(&s[..2], ["tabs saved", "session saved"], "{s:?}");
        assert!(s[2..].contains(&"stop began") && s[2..].contains(&"quick app stopped"));
        drop(keep);
    }

    /// Apps that stop at once end it at once: nothing waits out the bound.
    #[test]
    fn apps_that_stop_at_once_end_it_at_once() {
        let stops: Vec<Stop> = vec![Arc::new(|_| {}), Arc::new(|_| {})];
        let t0 = Instant::now();
        let ended = finish(
            start_saves(vec![Arc::new(|| {})]),
            stops,
            SAVE_WAIT,
            STOP_WAIT,
        );
        assert!(ended.saved && ended.stopped, "{ended:?}");
        assert!(
            t0.elapsed() < Duration::from_millis(500),
            "{:?}",
            t0.elapsed()
        );
    }

    /// A save stuck on a held file gets its wait, then the stops run anyway.
    #[test]
    fn a_stuck_save_does_not_hold_the_stops() {
        let (tx, rx) = mpsc::channel::<()>();
        let rx = Mutex::new(rx);
        let save: Save = Arc::new(move || {
            let _ = rx.lock().unwrap().recv();
        });
        let ran: Said = Arc::default();
        let r = ran.clone();
        let stop: Stop = Arc::new(move |_| said(&r, "stopped"));
        let wait = Duration::from_millis(300);
        let t0 = Instant::now();
        let ended = finish(start_saves(vec![save]), vec![stop], wait, wait);
        assert!(!ended.saved && ended.stopped, "{ended:?}");
        assert!(t0.elapsed() < wait * 3, "{:?}", t0.elapsed());
        assert_eq!(*ran.lock().unwrap(), ["stopped"]);
        drop(tx);
    }

    fn leaked() -> &'static Quit {
        Box::leak(Box::new(Quit::new()))
    }

    /// (v1.44) A stop that never comes back doesn't hold the quit past its limit; the quick one
    /// beside it still ran.
    #[test]
    fn a_quit_stop_that_never_returns_is_left_within_the_limit() {
        let q = leaked();
        let s: Said = Arc::default();
        let mut keep = Vec::new();
        q.add(never_answers(s.clone(), &mut keep));
        let c = s.clone();
        q.add(Arc::new(move |_| said(&c, "quick stopped")));
        let within = Duration::from_millis(300);
        let t0 = Instant::now();
        assert!(!q.run(within), "one didn't come back");
        let took = t0.elapsed();
        assert!(took >= within && took < within * 4, "{took:?}");
        assert!(s.lock().unwrap().contains(&"quick stopped"));
    }

    /// A second call (a quit and the session's end, or a signal after the tray) runs nothing
    /// again, returns at once, and says what the first run said.
    #[test]
    fn a_second_quit_runs_nothing_again_and_repeats_the_first_answer() {
        let q = leaked();
        let s: Said = Arc::default();
        let c = s.clone();
        q.add(Arc::new(move |_| said(&c, "stopped")));
        assert!(q.run(Duration::from_secs(2)));
        let t0 = Instant::now();
        assert!(q.run(Duration::from_secs(2)));
        assert!(t0.elapsed() < Duration::from_millis(200));
        assert_eq!(*s.lock().unwrap(), ["stopped"], "ran once");

        // A first run that timed out is what a later call hears too.
        let q = leaked();
        let mut keep = Vec::new();
        q.add(never_answers(Arc::default(), &mut keep));
        assert!(!q.run(Duration::from_millis(100)));
        assert!(!q.run(Duration::from_secs(5)), "not a made-up true");
        // With nothing registered there is nothing to wait for.
        assert!(leaked().run(Duration::from_secs(5)));
    }

    /// The session's end carries the quit stops: the stops it runs include the quit's.
    #[test]
    fn the_session_end_runs_the_quit_stops_too() {
        let q = leaked();
        let s: Said = Arc::default();
        let (a, b) = (s.clone(), s.clone());
        q.add(Arc::new(move |_| said(&a, "quit stop")));
        let hosted: Stop = Arc::new(move |_| said(&b, "hosted stop"));
        let ended = finish(
            start_saves(Vec::new()),
            with_quit(vec![hosted], q),
            SAVE_WAIT,
            STOP_WAIT,
        );
        assert!(ended.stopped, "{ended:?}");
        let mut ran = s.lock().unwrap().clone();
        ran.sort();
        assert_eq!(ran, ["hosted stop", "quit stop"]);
    }

    /// Each way Hideout ends on purpose calls the quit: removing a call site fails here. The
    /// tray's Quit and the console signal live in this crate, the end of `main` and the
    /// session's end are checked at their source too.
    #[test]
    fn every_way_to_end_calls_the_quit() {
        let has = |src: &str, what: &str| src.matches(what).count();
        assert_eq!(
            has(
                include_str!("shell.rs"),
                "session_end::quit(crate::session_end::QUIT_WAIT)"
            ),
            1,
            "the tray's Quit"
        );
        assert_eq!(
            has(
                include_str!("exit_watch.rs"),
                "session_end::quit(crate::session_end::CONSOLE_WAIT)"
            ),
            1,
            "a console signal"
        );
        assert_eq!(
            has(
                include_str!("../../hideout/src/main.rs"),
                "hideout_shell::session_end::quit(hideout_shell::session_end::QUIT_WAIT)"
            ),
            1,
            "the end of main"
        );
        assert_eq!(
            has(
                include_str!("session_end.rs"),
                concat!("with_quit(stops(), ", "&QUIT)")
            ),
            1,
            "the session's end"
        );
    }
}
