// SPDX-License-Identifier: MIT
//! The hang watchdog (#2093): a hub whose UI thread stops answering must not stay on screen
//! blocking the user's clicks, and a hub whose loop spins must not burn the machine.
//!
//! **Hang.** The loop (`wake::Gate`) and the message hooks [`mark`] the UI thread's progress; a
//! turn ends with [`turn_done`]. A thread of its own sleeps until a mark arrives, then looks once
//! per [`SLICE`] while a turn or a message is unfinished, and sleeps again: an idle hub has no
//! poll. A turn that makes no mark for [`STALL_LIMIT`] is then confirmed with a bounded
//! `SendMessageTimeoutW(WM_NULL)`: a window that answers (any modal loop: a file picker, a drag,
//! a menu) is not hung. Only one that times out ([`no_answer`]) makes the hub log what it knows, hide its windows
//! without the UI thread, stop what stops with the app, start a new hub in the tray (once per
//! [`RESTART_PERIOD`], see [`claim_restart`]) and end its own process.
//!
//! **Time** is unbiased interrupt time (no sleep or hibernation), and each look adds at most
//! [`SLICE`]: time in which this process was frozen (Modern Standby, a suspended process) is
//! never counted. A debugger or Windows asking to end the session holds the count; a picker, a
//! drag or a menu raises the limit to [`MODAL_LIMIT`].
//!
//! **Spin.** More than [`SPIN_RATE`] turns a second for [`SPIN_SECONDS`] in a row is logged once
//! and the turns are spaced [`FRAME_GAP`] apart ([`Pacer`]) until the loop next rests.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering::SeqCst};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Observed, awake time without progress before the window is asked whether it still answers.
pub const STALL_LIMIT: Duration = Duration::from_secs(20);
/// The same while a picker, a drag or resize, or a menu is open (a folder on a dead share can
/// hold a picker a long while).
pub const MODAL_LIMIT: Duration = Duration::from_secs(120);
/// One look of an armed watchdog, and the most one look counts.
pub const SLICE: Duration = Duration::from_secs(1);
/// How long the confirming message may take.
const PROBE_MS: u32 = 5000;
/// A quit that has not ended the process by then is ended ([`quitting`]).
const QUIT_LIMIT: Duration = Duration::from_secs(60);
/// The notification of a restarted hub.
pub const RESTARTED: &str = "Hideout stopped responding and was restarted.";
/// Lab builds only, on a lab folder only: `<after_s>,<block_s>` blocks the UI thread once, and
/// lets that lab hub restart. The restarted hub inherits it, which forces the second hang.
#[cfg(feature = "lab-switches")]
pub const LAB_HANG: &str = "HIDEOUT_LAB_HANG";
/// At most one restart per this long.
pub const RESTART_PERIOD: Duration = Duration::from_secs(30 * 60);
/// Turns a second above which the loop counts as spinning.
pub const SPIN_RATE: u32 = 500;
/// How many seconds in a row it must stay above [`SPIN_RATE`].
pub const SPIN_SECONDS: u32 = 60;
/// The least time between turns of a capped loop (about 60 a second).
pub const FRAME_GAP: Duration = Duration::from_millis(16);
/// A rest this long between turns ends a cap and a spin count.
const SPIN_REST: Duration = Duration::from_millis(250);
/// The argument of a restarted hub: the pid of the hung one, to wait for.
pub const AFTER_HANG_ARG: &str = "--after-hang";
/// How long the restarted hub waits for the hung one to be gone.
const OLD_HUB_WAIT_MS: u32 = 30_000;

// ---- The decision ----------------------------------------------------------------------------

/// What holds or stretches the stall count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Hold {
    #[default]
    None,
    Modal,
    /// A debugger is attached, or Windows is asking to end the session.
    Full,
}

/// What one look sees.
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    /// Marks so far.
    pub beats: u64,
    /// A turn or message is unfinished.
    pub busy: bool,
    pub hold: Hold,
}

/// What to do after a look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing is pending: sleep until the next mark.
    Sleep,
    /// Look again in [`SLICE`].
    Watch,
    /// The limit is reached: ask the window.
    Probe,
}

/// The stall count.
#[derive(Debug, Default)]
pub struct Stall {
    beats: u64,
    seen_at: Duration,
    stalled: Duration,
}

impl Stall {
    /// One look at `now` (unbiased time).
    pub fn look(&mut self, now: Duration, s: Sample) -> Step {
        let passed = now.saturating_sub(self.seen_at).min(SLICE);
        let progressed = s.beats != self.beats;
        self.seen_at = now;
        self.beats = s.beats;
        if progressed || !s.busy || s.hold == Hold::Full {
            self.stalled = Duration::ZERO;
            return if s.busy || progressed {
                Step::Watch
            } else {
                Step::Sleep
            };
        }
        self.stalled += passed;
        let limit = if s.hold == Hold::Modal {
            MODAL_LIMIT
        } else {
            STALL_LIMIT
        };
        if self.stalled >= limit {
            Step::Probe
        } else {
            Step::Watch
        }
    }

    pub fn stalled(&self) -> Duration {
        self.stalled
    }
}

// ---- The frame cap ---------------------------------------------------------------------------

/// Counts turns by the second and spaces them once the loop has spun long enough.
#[derive(Debug, Default)]
pub struct Pacer {
    second: Option<Instant>,
    turns: u32,
    hot: u32,
    capped: bool,
    said: bool,
    last: Option<Instant>,
}

/// What a turn's end asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pace {
    /// Sleep this long before the next turn.
    pub wait: Duration,
    /// The first time the cap comes on: log it.
    pub say: bool,
}

impl Pacer {
    pub fn turn(&mut self, now: Instant) -> Pace {
        if self
            .last
            .is_some_and(|t| now.saturating_duration_since(t) >= SPIN_REST)
        {
            (self.second, self.turns, self.hot, self.capped) = (None, 0, 0, false);
        }
        let start = *self.second.get_or_insert(now);
        self.turns = self.turns.saturating_add(1);
        let span = now.saturating_duration_since(start);
        let mut say = false;
        if span >= Duration::from_secs(1) {
            let hot = f64::from(self.turns) / span.as_secs_f64() > f64::from(SPIN_RATE);
            self.hot = if hot { self.hot + 1 } else { 0 };
            (self.second, self.turns) = (Some(now), 0);
            if self.hot >= SPIN_SECONDS && !self.capped {
                self.capped = true;
                say = !std::mem::replace(&mut self.said, true);
            }
        }
        let wait = match self.last {
            Some(t) if self.capped => FRAME_GAP.saturating_sub(now.saturating_duration_since(t)),
            _ => Duration::ZERO,
        };
        self.last = Some(now + wait);
        Pace { wait, say }
    }

    pub fn capped(&self) -> bool {
        self.capped
    }
}

// ---- The restart limit -----------------------------------------------------------------------

/// Whether a restart may happen at `now_ms`, recording it in `path` first. No record allows it;
/// one that is recent, unreadable or cannot be written refuses it, so a fault never loops.
pub fn claim_restart(path: &Path, now_ms: u64) -> bool {
    let allowed = match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.get("restarted_ms")?.as_u64())
            // Either side of now: a clock set back does not open the limit.
            .map(|then| u128::from(now_ms.abs_diff(then)) >= RESTART_PERIOD.as_millis()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(true),
        Err(_) => Some(false),
    };
    // Recent: the record stays as it is, so the period runs from the restart itself.
    if allowed == Some(false) {
        return false;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = serde_json::json!({ "restarted_ms": now_ms }).to_string();
    let written = hideout_acl::write_replace(path, text.as_bytes()).is_ok();
    // A damaged record is rewritten and refuses this once.
    allowed == Some(true) && written
}

/// The new hub's command line: in the tray, told to wait for `old_pid`.
fn restart_command(exe: &Path, old_pid: u32) -> std::process::Command {
    let mut c = std::process::Command::new(exe);
    c.arg(crate::autostart::TRAY_ARG)
        .arg(AFTER_HANG_ARG)
        .arg(old_pid.to_string());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // CREATE_NO_WINDOW
    c
}

/// Whether a hung hub may start a new one at all: never one on an overridden (lab or test)
/// folder, unless a lab build's [`LAB_HANG`] asked for it.
fn may_restart(overridden: bool, lab_hang: bool) -> bool {
    !overridden || lab_hang
}

/// Looked at again right before a restart: not into a shut-down, not after a quit.
fn restart_now(may: bool, session_ending: bool, stopped: bool) -> bool {
    may && !session_ending && !stopped
}

/// The pid after [`AFTER_HANG_ARG`], if the command line has one.
fn old_pid(args: impl IntoIterator<Item = String>) -> Option<u32> {
    let mut args = args.into_iter();
    args.find(|a| a == AFTER_HANG_ARG)?;
    args.next()?.parse().ok()
}

/// The pid of the hung hub this one replaces, when a hang restarted it.
pub fn restarted_after() -> Option<u32> {
    old_pid(std::env::args())
}

/// For a restarted hub, before it claims anything: waits (bounded) for the hung one to end, so
/// its single-instance mutex, pipes and locks are free.
pub fn wait_for_old_hub() {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };
    let Some(pid) = restarted_after() else {
        return;
    };
    // SAFETY: a handle opened for waiting only, closed below; a gone pid fails to open.
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(h, OLD_HUB_WAIT_MS);
            let _ = CloseHandle(h);
        }
    }
}

// ---- What the UI thread tells the watchdog ---------------------------------------------------

/// Where the UI thread last was, for the log line.
#[derive(Clone, Copy, Debug)]
pub enum At {
    Message,
    NewEvents,
    UserEvent,
    WindowEvent,
    Redraw,
    AboutToWait,
    Picker,
}

const NAMES: [&str; 7] = [
    "a window message",
    "new_events",
    "user_event",
    "window_event",
    "a frame",
    "about_to_wait",
    "a picker",
];

static BEATS: AtomicU64 = AtomicU64::new(0);
static BUSY: AtomicBool = AtomicBool::new(false);
static ASLEEP: AtomicBool = AtomicBool::new(false);
static AT: AtomicU8 = AtomicU8::new(0);
static MESSAGE: AtomicU32 = AtomicU32::new(0);
static PICKERS: AtomicU32 = AtomicU32::new(0);
static MOVING: AtomicBool = AtomicBool::new(false);
static IN_MENU: AtomicBool = AtomicBool::new(false);
static SESSION_ENDING: AtomicBool = AtomicBool::new(false);
static CAPPED: AtomicBool = AtomicBool::new(false);
static STOPPED: AtomicBool = AtomicBool::new(false);
static THREAD: OnceLock<std::thread::Thread> = OnceLock::new();

/// The UI thread made progress and has not finished: arms a sleeping watchdog.
pub fn mark(at: At) {
    AT.store(at as u8, SeqCst);
    BEATS.fetch_add(1, SeqCst);
    BUSY.store(true, SeqCst);
    if ASLEEP.swap(false, SeqCst) {
        if let Some(t) = THREAD.get() {
            t.unpark();
        }
    }
}

/// The turn is over: the loop is about to wait.
pub fn turn_done() {
    BEATS.fetch_add(1, SeqCst);
    BUSY.store(false, SeqCst);
}

/// A message the UI thread's hooks saw, before its window handles it. `WM_NULL` is the
/// watchdog's own question and marks nothing.
pub fn note_message(msg: u32) {
    match msg {
        0x0000 => return,
        0x0231 => MOVING.store(true, SeqCst), // WM_ENTERSIZEMOVE
        0x0232 => MOVING.store(false, SeqCst), // WM_EXITSIZEMOVE
        0x0211 => IN_MENU.store(true, SeqCst), // WM_ENTERMENULOOP
        0x0212 => IN_MENU.store(false, SeqCst), // WM_EXITMENULOOP
        _ => {}
    }
    MESSAGE.store(msg, SeqCst);
    mark(At::Message);
}

/// Held while a Windows picker is up.
pub struct Picking;

impl Picking {
    pub fn begin() -> Picking {
        PICKERS.fetch_add(1, SeqCst);
        mark(At::Picker);
        Picking
    }
}

impl Drop for Picking {
    fn drop(&mut self) {
        PICKERS.fetch_sub(1, SeqCst);
        mark(At::Picker);
    }
}

/// Windows asked to end the session (`true`), or cancelled that (`false`): the session's own
/// watch ends a hung hub then, and nothing is restarted into a shut-down.
pub fn session_ending(on: bool) {
    SESSION_ENDING.store(on, SeqCst);
}

/// The hub is ending on purpose: nothing is probed or restarted any more, and a quit that
/// sticks still ends after [`QUIT_LIMIT`], so it cannot keep the single instance for good. Does
/// nothing where no watchdog runs (tests, a second hub).
pub fn quitting() {
    if STOPPED.swap(true, SeqCst) || THREAD.get().is_none() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("hideout-quit-limit".into())
        .spawn(|| {
            std::thread::sleep(QUIT_LIMIT);
            die();
        });
}

/// Spaces the turns of a spinning loop (called by the loop at each turn's end).
pub fn pace(pacer: &mut Pacer) {
    let p = pacer.turn(Instant::now());
    CAPPED.store(pacer.capped(), SeqCst);
    if p.say {
        log::warn!(
            "event loop: over {SPIN_RATE} wakes a second for {SPIN_SECONDS} s: capping the \
             frame rate until it rests (#2093)"
        );
    }
    if !p.wait.is_zero() {
        std::thread::sleep(p.wait);
    }
}

// ---- The lab's forced hang -------------------------------------------------------------------

static LAB_BLOCK_S: AtomicU64 = AtomicU64::new(0);

#[cfg(any(feature = "lab-switches", test))]
fn parse_hang(value: &str) -> Option<(u64, u64)> {
    let (after, block) = value.split_once(',')?;
    Some((after.trim().parse().ok()?, block.trim().parse().ok()?))
}

#[cfg(feature = "lab-switches")]
fn lab_hang() -> Option<(u64, u64)> {
    parse_hang(&std::env::var(LAB_HANG).ok()?)
}

/// The installed build has no forced hang.
#[cfg(not(feature = "lab-switches"))]
fn lab_hang() -> Option<(u64, u64)> {
    None
}

/// On a lab folder with [`LAB_HANG`]: after its delay, `wake` the loop so that [`lab_block`]
/// runs. Nothing otherwise.
pub fn arm_lab_hang(overridden: bool, wake: impl FnOnce() + Send + 'static) {
    let Some((after, block)) = lab_hang().filter(|_| overridden) else {
        return;
    };
    log::warn!("hang watchdog: lab hang of {block} s in {after} s");
    let _ = std::thread::Builder::new().spawn(move || {
        std::thread::sleep(Duration::from_secs(after));
        LAB_BLOCK_S.store(block, SeqCst);
        wake();
    });
}

/// Blocks the UI thread once when [`arm_lab_hang`] asked for it.
pub fn lab_block() {
    let block = LAB_BLOCK_S.swap(0, SeqCst);
    if block > 0 {
        log::warn!("hang watchdog: lab hang now, {block} s");
        std::thread::sleep(Duration::from_secs(block));
    }
}

// ---- The thread ------------------------------------------------------------------------------

/// Awake time since boot: no sleep, no hibernation.
fn unbiased() -> Duration {
    let mut t = 0u64;
    // SAFETY: writes one u64.
    let _ =
        unsafe { windows::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime(&mut t) };
    Duration::from_nanos(t.saturating_mul(100))
}

/// What holds or stretches the count, from the facts of one look.
fn hold_of(debugged: bool, session_ending: bool, pickers: u32, moving: bool, menu: bool) -> Hold {
    if debugged || session_ending {
        Hold::Full
    } else if pickers > 0 || moving || menu {
        Hold::Modal
    } else {
        Hold::None
    }
}

fn hold() -> Hold {
    // SAFETY: no arguments, reads a flag of this process.
    let debugged = unsafe { windows::Win32::System::Diagnostics::Debug::IsDebuggerPresent() };
    hold_of(
        debugged.as_bool(),
        SESSION_ENDING.load(SeqCst),
        PICKERS.load(SeqCst),
        MOVING.load(SeqCst),
        IN_MENU.load(SeqCst),
    )
}

fn sample() -> Sample {
    Sample {
        beats: BEATS.load(SeqCst),
        busy: BUSY.load(SeqCst),
        hold: hold(),
    }
}

/// Only a timeout says the window did not answer; any other failure (a window destroyed
/// meanwhile, say) must not end the hub.
fn no_answer(sent: isize, error: u32) -> bool {
    sent == 0 && error == windows::Win32::Foundation::ERROR_TIMEOUT.0
}

/// Whether the main window still answers (true before there is one). Waits [`PROBE_MS`] even
/// for a thread Windows already calls hung (`SMTO_NORMAL`), on the watchdog's thread.
fn window_answers() -> bool {
    use windows::Win32::Foundation::{
        GetLastError, SetLastError, HWND, LPARAM, WIN32_ERROR, WPARAM,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        IsWindow, SendMessageTimeoutW, SMTO_NORMAL, WM_NULL,
    };
    let h = HWND(crate::platform::main_hwnd() as *mut _);
    // SAFETY: a window handle of this process (or none) and a message without pointers.
    unsafe {
        if h.0.is_null() || !IsWindow(Some(h)).as_bool() {
            return true;
        }
        SetLastError(WIN32_ERROR(0));
        let sent = SendMessageTimeoutW(
            h,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_NORMAL,
            PROBE_MS,
            None,
        );
        !no_answer(sent.0, GetLastError().0)
    }
}

/// The step at the limit. `answers` asks the window; `recover` runs only when it did not, no
/// mark came meanwhile, and nothing has stopped or held the watchdog since.
fn probe_step(
    beats: &AtomicU64,
    busy: &AtomicBool,
    stopped: &AtomicBool,
    hold: impl Fn() -> Hold,
    answers: impl FnOnce() -> bool,
    recover: impl FnOnce(),
) {
    if stopped.load(SeqCst) {
        return;
    }
    let before = beats.load(SeqCst);
    let answered = answers();
    if beats.load(SeqCst) != before || stopped.load(SeqCst) {
        return;
    }
    if answered {
        // A modal loop, or a mark with no turn to end it: the thread is fine.
        busy.store(false, SeqCst);
    } else if hold() != Hold::Full {
        recover();
    }
}

/// Starts the watchdog. Call on the UI thread, once, by the hub that claimed the instance.
/// `record` holds the last restart ([`claim_restart`]); `overridden` is a lab or test folder,
/// whose hub ends without a restart ([`may_restart`]).
pub fn start(record: PathBuf, overridden: bool) {
    let restarts = may_restart(overridden, overridden && lab_hang().is_some());
    // SAFETY: reads this thread's id.
    let ui = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
    let spawned = std::thread::Builder::new()
        .name("hideout-watchdog".into())
        .spawn(move || watch(ui, record, restarts));
    match spawned {
        Ok(t) => {
            let _ = THREAD.set(t.thread().clone());
        }
        Err(e) => log::warn!("hang watchdog not started: {e}"),
    }
}

fn watch(ui: u32, record: PathBuf, restarts: bool) {
    let mut stall = Stall::default();
    loop {
        if STOPPED.load(SeqCst) {
            return;
        }
        match stall.look(unbiased(), sample()) {
            Step::Watch => std::thread::park_timeout(SLICE),
            Step::Sleep => {
                ASLEEP.store(true, SeqCst);
                // A mark between the look and here left `BUSY` set or unparks at once.
                if !BUSY.load(SeqCst) {
                    std::thread::park();
                }
                ASLEEP.store(false, SeqCst);
            }
            Step::Probe => {
                let stalled = stall.stalled();
                probe_step(
                    &BEATS,
                    &BUSY,
                    &STOPPED,
                    hold,
                    || {
                        let answered = window_answers();
                        if answered {
                            // Counted in a soak: an idle hub should see close to none.
                            bounded(Duration::from_secs(2), || {
                                log::info!("hang watchdog: probe answered");
                            });
                        }
                        answered
                    },
                    || recover(ui, &record, stalled, restarts),
                );
            }
        }
    }
}

/// Runs `f` on a thread of its own and waits at most `limit`: the hung UI thread may hold the
/// lock `f` needs (the log's).
fn bounded(limit: Duration, f: impl FnOnce() + Send + 'static) {
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().spawn(move || {
        f();
        let _ = tx.send(());
    });
    if spawned.is_ok() {
        let _ = rx.recv_timeout(limit);
    }
}

fn say(line: String) {
    bounded(Duration::from_secs(2), move || {
        log::error!("{line}");
        log::logger().flush();
    });
}

fn die() -> ! {
    use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    // SAFETY: this process's own handle. Not `exit`: a library's exit handlers could wait on the
    // hung thread.
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), 1) };
    std::process::abort()
}

/// Hides every visible window of the UI thread without waiting for it.
fn hide_windows(ui: u32) {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumThreadWindows, IsWindowVisible, ShowWindowAsync, SW_HIDE,
    };
    unsafe extern "system" fn each(h: HWND, _: LPARAM) -> windows::core::BOOL {
        if IsWindowVisible(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_HIDE);
        }
        true.into()
    }
    // SAFETY: `each` reads no data and only posts.
    let _ = unsafe { EnumThreadWindows(ui, Some(each), LPARAM(0)) };
}

fn recover(ui: u32, record: &Path, stalled: Duration, restarts: bool) {
    // Whatever below gets stuck, the process still ends.
    let _ = std::thread::Builder::new().spawn(|| {
        std::thread::sleep(Duration::from_secs(30));
        die();
    });
    let msg = MESSAGE.load(SeqCst);
    say(format!(
        "hang watchdog: the window has not answered for {} s (last in {}, last message {msg:#06x} \
         {}, {} marks, picker {}, moving {}, menu {}, frame cap {}): ending Hideout; unsaved page \
         edits are lost (#2093)",
        stalled.as_secs(),
        NAMES[usize::from(AT.load(SeqCst)).min(NAMES.len() - 1)],
        crate::platform::message_name(msg).unwrap_or("unnamed"),
        BEATS.load(SeqCst),
        PICKERS.load(SeqCst),
        MOVING.load(SeqCst),
        IN_MENU.load(SeqCst),
        CAPPED.load(SeqCst),
    ));
    hide_windows(ui);
    // The session's saves (a strip a failed save left, the window's place), then as a quit:
    // what stops with the app stops, and queued saves finish. All bounded.
    crate::session_end::save_now();
    crate::session_end::quit(crate::session_end::CONSOLE_WAIT);
    crate::settings_writer::Unfinished::process().wait(Duration::from_secs(3));
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let go = || restart_now(restarts, SESSION_ENDING.load(SeqCst), STOPPED.load(SeqCst));
    if !go() {
        say("hang watchdog: not restarting (a lab or test folder, a quit or a shut-down)".into());
    } else if !claim_restart(record, now_ms) {
        say("hang watchdog: not restarting (one restart per 30 minutes)".into());
    } else {
        // A restart is not an unclean close (`closes`, §7.10).
        bounded(Duration::from_secs(3), crate::exit_watch::clean_exit);
        // Again: a shut-down or a quit may have begun meanwhile.
        if go() {
            match std::env::current_exe()
                .and_then(|exe| restart_command(&exe, std::process::id()).spawn())
            {
                Ok(child) => say(format!(
                    "hang watchdog: started a new hub in the tray, pid {}",
                    child.id()
                )),
                Err(e) => say(format!("hang watchdog: no new hub: {e}")),
            }
        }
    }
    crate::exit_evidence::reason("hang watchdog ended the hub");
    die();
}

#[cfg(test)]
#[path = "watchdog_tests.rs"]
mod tests;
