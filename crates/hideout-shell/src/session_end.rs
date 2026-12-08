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
    let (tx, done) = mpsc::channel();
    let n = stops.len();
    for (i, stop) in stops.into_iter().enumerate() {
        let tx = tx.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("hideout-session-stop-{i}"))
            .spawn(move || {
                stop(stop_wait);
                let _ = tx.send(());
            });
        if let Err(e) = spawned {
            log::warn!("session end: a stop could not start: {e}");
        }
    }
    drop(tx);
    let deadline = Instant::now() + stop_wait;
    let mut back = 0;
    while back < n {
        match done.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(()) => back += 1,
            Err(_) => break,
        }
    }
    Ended {
        saved,
        stopped: back == n,
        took: saving.since.elapsed(),
    }
}

static SAVES: Mutex<Vec<Save>> = Mutex::new(Vec::new());
static STOPS: Mutex<Vec<Stop>> = Mutex::new(Vec::new());

/// Adds a save for the session's end (the shell's tabs and window place).
pub fn on_save(s: Save) {
    SAVES.lock().unwrap_or_else(|e| e.into_inner()).push(s);
}

/// Adds a stop for the session's end (the hub's hosted programs).
pub fn on_stop(s: Stop) {
    STOPS.lock().unwrap_or_else(|e| e.into_inner()).push(s);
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
        finish(saving, stops(), SAVE_WAIT, STOP_WAIT)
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
}
