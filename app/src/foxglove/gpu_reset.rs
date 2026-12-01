//! Foxglove (#346): coming back after the GPU resets.
//!
//! The overlay draws with OpenGL (eframe `glow`, the only backend that gives it a transparent
//! window, emilk/egui#4451). When the NVIDIA driver resets the GPU (a TDR) or is updated, it
//! logs "The GPU has been disconnected and this application may become unresponsive" for this
//! process, and the context is gone: eframe's context isn't created robust, so nothing in GL
//! reports the loss, and egui_glow can't rebuild a painter in place. The driver library loaded
//! in this process is also the old one after an update.
//!
//! So recovery is a fresh process: the Info screen and the art are handed back as on Quit, the
//! single-instance guard is released, the same exe starts again, and this one ends. Every GL
//! object, texture cache and driver library is new in the copy; the keyboard types throughout.
//!
//! What starts it (events only, no timer):
//! - the Windows event log: the NVIDIA OpenGL driver's event naming this process, or Windows'
//!   generic "display driver stopped responding and has recovered" (Display 4101), through a
//!   subscription the log calls back on;
//! - eframe's window loop ending in an error after the window was up (a failed swap or paint).
//!
//! A restart budget (3 in 10 minutes, passed to the copy in `FOXGLOVE_GPU_RESETS`) stops a
//! loop if the GPU keeps failing.
//!
//! In the hub's module mode (`--module`, #1143 P7) no copy is started: the reset is a planned
//! exit. The module hands everything back and ends with `PLANNED_EXIT_CODE` (contract crate);
//! the supervisor restarts it without counting a crash, and it registers again. The same budget
//! applies, kept in the settings store (`[gpu_resets]`) because no parent hands it down; once it
//! is spent the module doesn't exit planned, so the failure ends as a real crash and the
//! supervisor's own stop at five applies.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The copy's record of earlier restarts: unix seconds, comma-separated.
const ENV: &str = "FOXGLOVE_GPU_RESETS";
/// At most this many restarts within [`WINDOW_SECS`].
const BUDGET: usize = 3;
const WINDOW_SECS: u64 = 600;
/// A copy started after a reset whose window then fails to open tries again once after this
/// one-shot delay, in case the driver is still coming back.
const SETTLE: Duration = Duration::from_secs(3);

/// Set once the first frame is drawn: a window-loop error after this is a lost device, not a
/// failure to start.
static WINDOW_UP: AtomicBool = AtomicBool::new(false);
/// One restart per process, whichever event comes first.
static RESTARTING: AtomicBool = AtomicBool::new(false);

/// Called from each drawn frame (no wake-up of its own).
pub fn frame_drawn() {
    WINDOW_UP.store(true, Ordering::Relaxed);
}

/// The earlier restarts this process was started with (standalone: the environment; module
/// mode: the settings store, the recent ones).
fn history() -> Vec<u64> {
    if super::hub_link::module_mode() {
        let now = now();
        return stored_history()
            .into_iter()
            .filter(|&t| t <= now && now - t < WINDOW_SECS)
            .collect();
    }
    parse_history(std::env::var(ENV).ok().as_deref())
}

/// Module mode's record of earlier planned resets (the store section `[gpu_resets]`).
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Stored {
    at: Vec<u64>,
}

const SECTION: &str = "gpu_resets";

fn stored_history() -> Vec<u64> {
    super::store::section(STORE_OWNER, SECTION)
        .try_load::<Stored>()
        .map(|s| s.at)
        .unwrap_or_default()
}

/// How a reset ends this process.
#[derive(Debug, PartialEq, Eq)]
enum Exit {
    /// Standalone: start a fresh copy of the exe and end this one.
    Respawn,
    /// Module mode: a planned exit; the hub's supervisor starts the module again.
    Planned,
}

fn exit_plan(module_mode: bool) -> Exit {
    if module_mode {
        Exit::Planned
    } else {
        Exit::Respawn
    }
}

fn parse_history(value: Option<&str>) -> Vec<u64> {
    value
        .unwrap_or_default()
        .split(',')
        .filter_map(|t| t.trim().parse().ok())
        .collect()
}

fn format_history(history: &[u64]) -> String {
    history
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

/// The history to hand to the next copy, or `None` when the budget is spent.
fn next_history(previous: &[u64], now: u64) -> Option<Vec<u64>> {
    let mut recent: Vec<u64> = previous
        .iter()
        .copied()
        .filter(|&t| t <= now && now - t < WINDOW_SECS)
        .collect();
    if recent.len() >= BUDGET {
        return None;
    }
    recent.push(now);
    Some(recent)
}

/// What to do when the window loop ends in an error: restart after this delay, or `None` to
/// report it as a failure to start.
fn failure_plan(window_was_up: bool, after_reset: bool) -> Option<Duration> {
    if window_was_up {
        Some(Duration::ZERO)
    } else if after_reset {
        Some(SETTLE)
    } else {
        None
    }
}

/// From `startup::finish` when eframe returns an error. Restarts (and doesn't return) when the
/// error is a lost window and the budget allows; otherwise returns so the error is reported.
pub fn window_failed(error: &str) {
    let Some(delay) = failure_plan(WINDOW_UP.load(Ordering::Relaxed), !history().is_empty()) else {
        return;
    };
    // A one-shot wait on a path that is ending anyway; no UI or link waits on this thread.
    std::thread::sleep(delay);
    restart(&format!("the window loop ended: {error}"));
}

/// The message for a failure that is reported rather than restarted.
pub fn failure_note() -> Option<String> {
    let n = history().len();
    (n > 0).then(|| {
        format!(
            "The graphics driver was reset and Foxglove restarted itself {n} time(s) in the last \
             few minutes, so it stopped trying. Open Foxglove again from the Start menu once the \
             display has settled."
        )
    })
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// Starts a fresh copy and ends this one. Returns only when it can't before anything is handed
/// back (budget spent, a restart already under way); after that this process ends even if the
/// copy fails to start (#1646).
fn restart(reason: &str) {
    // A lab or test run never starts a copy of itself (#1526), whoever asks: the watcher
    // (`start` doesn't run it there) or a window loop that ended (`window_failed`).
    if super::lab_run::lab_run() {
        return;
    }
    if RESTARTING.swap(true, Ordering::SeqCst) {
        // The other restart hands back, then ends the process: a window loop that ended
        // meanwhile waits for that instead of reporting a failed start first.
        std::thread::sleep(super::quit::BUDGET + Duration::from_secs(1));
        return;
    }
    super::app_log::early(&format!("Foxglove: GPU reset ({reason})"));
    let Some(next) = next_history(&history(), now()) else {
        eprintln!(
            "Foxglove: restarted {BUDGET} times in {} minutes after GPU resets; not again",
            WINDOW_SECS / 60
        );
        return;
    };
    match exit_plan(super::hub_link::module_mode()) {
        Exit::Respawn => imp::restart(&format_history(&next)),
        Exit::Planned => {
            if let Err(e) = super::store::section(STORE_OWNER, SECTION).save(&Stored { at: next }) {
                // The budget can't be kept: a loop would be unbounded here, so end as a crash
                // (the supervisor's stop at five) rather than planned.
                eprintln!("Foxglove: can't record the GPU reset, not exiting planned: {e}");
                return;
            }
            super::hub_link::planned_exit("the graphics driver was reset");
        }
    }
}

/// Watches for the GPU being reset under this process. Windows only; elsewhere a no-op.
pub fn start() {
    // The hub's module (`--module`) never starts a plain copy of itself (it would draw a tray
    // and serve the pipe beside the hub): `restart` takes the planned exit instead (#1143 P7).
    // A lab or test run never starts a fresh copy of itself either (#1526): a GPU reset anywhere
    // on the PC would leave a second lab Foxglove behind, outside its harness.
    if super::lab_run::lab_run() {
        return;
    }
    imp::start();
}

/// The event-log query: the NVIDIA OpenGL driver's event for this process (it is logged from
/// inside the process, so `Execution/@ProcessID` is ours) and Windows' generic TDR event.
#[cfg_attr(not(windows), allow(dead_code))]
fn query(pid: u32) -> String {
    format!(
        "<QueryList>\
         <Query Id=\"0\" Path=\"Application\"><Select Path=\"Application\">\
         *[System[Provider[@Name='NVIDIA OpenGL Driver'] and Execution[@ProcessID='{pid}']]]\
         </Select></Query>\
         <Query Id=\"1\" Path=\"System\"><Select Path=\"System\">\
         *[System[Provider[@Name='Display'] and EventID=4101]]\
         </Select></Query>\
         </QueryList>"
    )
}

#[cfg(windows)]
mod imp {
    use std::sync::OnceLock;

    use windows::core::HSTRING;
    use windows::Win32::System::EventLog::{
        EvtSubscribe, EvtSubscribeActionDeliver, EvtSubscribeToFutureEvents, EVT_HANDLE,
        EVT_SUBSCRIBE_NOTIFY_ACTION,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

    /// The subscription, kept for the process's life (the log calls back on its own threads).
    struct Subscription(#[allow(dead_code)] EVT_HANDLE);
    // SAFETY: an event-log handle is a plain kernel-side value, usable from any thread.
    unsafe impl Send for Subscription {}
    unsafe impl Sync for Subscription {}
    static SUBSCRIPTION: OnceLock<Subscription> = OnceLock::new();

    pub(super) fn subscribe(
        query: &str,
        callback: windows::Win32::System::EventLog::EVT_SUBSCRIBE_CALLBACK,
    ) -> windows::core::Result<EVT_HANDLE> {
        // SAFETY: a structured XML query takes no channel path; no signal event, bookmark or
        // context pointer is passed, and `callback` is a plain function that lives forever.
        unsafe {
            EvtSubscribe(
                None,
                None,
                None,
                &HSTRING::from(query),
                None,
                None,
                callback,
                EvtSubscribeToFutureEvents.0,
            )
        }
    }

    unsafe extern "system" fn on_event(
        action: EVT_SUBSCRIBE_NOTIFY_ACTION,
        _context: *const core::ffi::c_void,
        _event: EVT_HANDLE,
    ) -> u32 {
        if action == EvtSubscribeActionDeliver {
            super::restart("the graphics driver reported it");
        } else {
            eprintln!("Foxglove: the GPU-reset watch got an error from the event log");
        }
        0
    }

    pub fn start() {
        match subscribe(&super::query(std::process::id()), Some(on_event)) {
            Ok(handle) => {
                let _ = SUBSCRIPTION.set(Subscription(handle));
            }
            Err(e) => eprintln!("Foxglove: can't watch for GPU resets: {e}"),
        }
    }

    pub fn restart(history: &str) {
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(e) => {
                eprintln!("Foxglove: can't restart after the GPU reset: {e}");
                return;
            }
        };
        // A quit or an update's install under way ends this process itself: no copy then.
        crate::foxglove::quit::leave_or_wait();
        // The keyboard and lights go back first, as on Quit and within its budget (#1646), so
        // the copy finds them free.
        crate::foxglove::quit::hand_back("the graphics driver was reset");
        crate::foxglove::single_instance::release();
        // No stdio handed down: the copy sets up its own.
        let null = std::process::Stdio::null;
        // In the tray: a copy started for a GPU reset doesn't throw Settings up.
        let mut copy = std::process::Command::new(exe);
        copy.arg(crate::foxglove::settings_open::TRAY_ARG)
            .env(super::ENV, history)
            .stdin(null())
            .stdout(null())
            .stderr(null());
        start_and_end(
            || copy.spawn().map(drop),
            // Written at once: TerminateProcess below ends the stderr pipe's reader too.
            crate::foxglove::app_log::early,
            // Ends without unloading DLLs: after a reset the GL driver may hold a lock on the
            // UI thread, and a normal exit would wait on it in its detach.
            // SAFETY: the pseudo-handle for this process needs no closing.
            |code| unsafe {
                let _ = TerminateProcess(GetCurrentProcess(), code);
            },
        );
    }

    /// The restart's last steps, after the hand-back (tests pass their own). The process ends
    /// whether or not the copy started: everything is given up, so there is nothing to go on
    /// with. A failed start ends it with a nonzero code (#1646).
    pub(super) fn start_and_end(
        start: impl FnOnce() -> std::io::Result<()>,
        log: impl FnOnce(&str),
        end: impl FnOnce(u32),
    ) {
        let code = match start() {
            Ok(()) => {
                log("Foxglove: started a fresh copy after the GPU reset");
                0
            }
            Err(e) => {
                log(&format!(
                    "Foxglove: can't restart after the GPU reset: {e}; exiting"
                ));
                1
            }
        };
        end(code);
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn start() {}
    pub fn restart(_history: &str) {}
}

/// The feature that owns this file's store sections.
const STORE_OWNER: &str = "core";

#[cfg(test)]
mod tests {
    use super::*;

    /// #1526: a lab or test run never starts a copy of itself. Both ways in (`window_failed`
    /// and the watcher) go through `restart`, which asks first, before anything is logged,
    /// counted or handed back.
    #[test]
    fn a_lab_run_never_restarts_itself() {
        let src = include_str!("gpu_reset.rs").replace("\r\n", "\n");
        let at = src.find("\nfn restart(reason: &str) {").unwrap();
        let body = &src[at..];
        let body = &body[..body.find("\n}\n").unwrap()];
        let asked = body.find("if super::lab_run::lab_run() {").unwrap();
        for later in [
            "RESTARTING.swap",
            "app_log::early",
            "imp::restart",
            "planned_exit",
        ] {
            assert!(asked < body.find(later).unwrap(), "{later}");
        }
        // The only caller of the spawn is `restart`.
        assert_eq!(src.matches("imp::restart(").count(), 2); // the call, and this line
                                                             // A test build is a lab run: this returns at once and leaves the flag alone.
        restart("a test");
        assert!(!RESTARTING.load(Ordering::SeqCst));
    }

    /// #1646: after the hand-back there is no going on, so a copy that doesn't start still
    /// ends this process, with a log line first and a nonzero code.
    #[cfg(windows)]
    #[test]
    fn a_copy_that_does_not_start_still_ends_the_process() {
        let run = |started: std::io::Result<()>| {
            let seen = std::cell::RefCell::new(Vec::new());
            imp::start_and_end(
                || started,
                |line| seen.borrow_mut().push(line.to_string()),
                |code| seen.borrow_mut().push(format!("end {code}")),
            );
            seen.into_inner()
        };
        assert_eq!(
            run(Err(std::io::Error::other("blocked"))),
            [
                "Foxglove: can't restart after the GPU reset: blocked; exiting",
                "end 1"
            ]
        );
        assert_eq!(
            run(Ok(())),
            [
                "Foxglove: started a fresh copy after the GPU reset",
                "end 0"
            ]
        );
    }

    #[test]
    fn history_round_trips_and_ignores_junk() {
        assert_eq!(parse_history(None), Vec::<u64>::new());
        assert_eq!(parse_history(Some("")), Vec::<u64>::new());
        assert_eq!(parse_history(Some("10, 20,x,30")), vec![10, 20, 30]);
        assert_eq!(format_history(&[10, 20, 30]), "10,20,30");
        assert_eq!(parse_history(Some(&format_history(&[1, 2]))), vec![1, 2]);
    }

    #[test]
    fn three_restarts_in_ten_minutes_then_none() {
        let now = 10_000;
        let one = next_history(&[], now).unwrap();
        let two = next_history(&one, now + 5).unwrap();
        let three = next_history(&two, now + 10).unwrap();
        assert_eq!(three, vec![now, now + 5, now + 10]);
        assert_eq!(
            next_history(&three, now + 15),
            None,
            "a fourth within ten minutes is refused"
        );
    }

    #[test]
    fn old_restarts_drop_out_of_the_budget() {
        let now = 10_000;
        let three = vec![now - 700, now - 650, now - 100];
        assert_eq!(next_history(&three, now), Some(vec![now - 100, now]));
        // A clock that went backwards doesn't count as recent.
        assert_eq!(
            next_history(&[now + 50, now + 60, now + 70], now),
            Some(vec![now])
        );
    }

    #[test]
    fn a_lost_window_restarts_and_a_failed_start_is_reported() {
        assert_eq!(failure_plan(true, false), Some(Duration::ZERO));
        assert_eq!(failure_plan(true, true), Some(Duration::ZERO));
        assert_eq!(
            failure_plan(false, true),
            Some(SETTLE),
            "a copy after a reset tries again once settled"
        );
        assert_eq!(
            failure_plan(false, false),
            None,
            "a first start that fails is reported as before"
        );
    }

    #[test]
    fn a_reset_in_module_mode_is_a_planned_exit_and_standalone_respawns() {
        assert_eq!(exit_plan(true), Exit::Planned);
        assert_eq!(exit_plan(false), Exit::Respawn);
        // The planned path is the one wired in `restart`, and `start` no longer skips module
        // mode (the watch is what notices the reset).
        let src = include_str!("gpu_reset.rs");
        assert!(src.contains("hub_link::planned_exit("));
        let start = &src[src.find("pub fn start()").unwrap()..];
        let start = &start[..start.find("imp::start();").unwrap()];
        assert!(!start.contains("module_mode()"), "{start}");
    }

    #[test]
    fn the_module_budget_is_the_same_three_in_ten_minutes() {
        // Module mode reads its history from the store but spends it with the same function.
        let now = 50_000;
        let one = next_history(&[], now).unwrap();
        let two = next_history(&one, now + 1).unwrap();
        let three = next_history(&two, now + 2).unwrap();
        assert_eq!(next_history(&three, now + 3), None);
        let text = toml::to_string(&Stored { at: three.clone() }).unwrap();
        let back: Stored = toml::from_str(&text).unwrap();
        assert_eq!(back.at, three);
    }

    #[test]
    fn the_query_names_this_process_and_both_channels() {
        let q = query(4242);
        assert!(q.contains("Execution[@ProcessID='4242']"));
        assert!(q.contains("Provider[@Name='NVIDIA OpenGL Driver']"));
        assert!(q.contains("Path=\"Application\"") && q.contains("Path=\"System\""));
        assert!(q.contains("EventID=4101"));
    }

    /// The event log accepts the query: a real subscription (no window), closed again. Nothing
    /// matches a made-up process id, so the callback never runs.
    #[cfg(windows)]
    #[test]
    fn the_event_log_accepts_the_query() {
        use windows::Win32::System::EventLog::{EvtClose, EVT_HANDLE, EVT_SUBSCRIBE_NOTIFY_ACTION};
        unsafe extern "system" fn never(
            _: EVT_SUBSCRIBE_NOTIFY_ACTION,
            _: *const core::ffi::c_void,
            _: EVT_HANDLE,
        ) -> u32 {
            0
        }
        let handle = imp::subscribe(&query(u32::MAX - 7), Some(never)).expect("query accepted");
        // SAFETY: the handle came from EvtSubscribe above and is closed once.
        unsafe { EvtClose(handle).expect("closed") };
    }
}
