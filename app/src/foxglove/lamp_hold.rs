//! Foxglove as Windows' background light controller for the keyboard's own LampArrays (#179).
//!
//! With package identity Windows' "Background light control" order decides who drives each
//! Dynamic Lighting device while no app is in front. A device whose LampArray no app on the
//! list holds goes to Windows' own controller, which turns the keyboard's autonomous mode off,
//! and then the firmware refuses Foxglove's host link (it gives a LampArray the lights first).
//!
//! So while Foxglove runs with identity it **holds** every LampArray of the host-link keyboard
//! (over USB and over Bluetooth, which Windows lists as two devices). Holding writes nothing
//! (the one write of its own is the black of the dark, below):
//!
//! - **Hypothesis H1** (the lab case `dl-hold-keeps-windows-out`, tests/hil/dl-hold.toml): a
//!   LampArray held by the controller Windows ranks first, with no write, keeps every other
//!   controller out and leaves the keyboard on its host link, so scenes, effects, battery dim
//!   and the art keep their richer path. The firmware's take-over counter (D7 90) says whether
//!   it held.
//! - **Fallback if H1 fails** (the firmware says a LampArray took the lights although Foxglove
//!   holds it): the keyboard is drawn through Windows, the existing #749 b path
//!   (`lights_owner::through_windows`), and [`draw_on`] limits those writes to the transport
//!   the owner byte says has the lights (the firmware takes updates only there; the host link's
//!   while no LampArray has them); the other one stays held without writing. On 11/09 H1 failed
//!   on the real PC: both holds turned autonomous mode off, Bluetooth last, with the link on USB.
//!   Letting USB go and holding it again didn't move the lights (Windows sends autonomous mode
//!   off once per take-over), so the firmware prefers USB while both are off (`host_frames.c`).
//! - `lights_owner` asks [`holds`] so an owner byte saying "LampArray" over a transport
//!   Foxglove holds is Foxglove, not "Windows holds the lights".
//!
//! The holds follow events only: a keyboard connect (the devices bus) and the Lights worker's
//! scan of Dynamic Lighting devices ([`devices_changed`]) reopen them; a watch on the LampArrays
//! Windows lists ([`Watched`]) opens one that appears later (the Bluetooth one usually comes after
//! USB) and lets go of one that goes; a connect of the same keyboard opens a transport Windows
//! lists but Foxglove doesn't hold; `AvailabilityChanged` updates who has each one. Every open
//! logs what it held and missed per transport, and the health view warns about a listed one not
//! held (`lamp_health::unheld_rows`). Quit lets them go ([`stop`]), as does the process ending: Windows
//! then hands each device to the next controller. **Pause lets them go** too, as scenes do: the
//! user reads pause as hands off, so Windows' order decides meanwhile; resuming holds them again
//! ([`pause_changed`]). Away and lock keep them (letting go would hand the keyboard to Windows'
//! controller), and lock writes nothing.
//!
//! **The dark draws them black** (#1568, the one write here): the firmware keeps a LampArray
//! frame lit through its idle, so the keyboard would stay on the last one. When the lights are
//! dark (the display off, or the PC asleep) is [`super::lights_dark`]'s to say, as for the PC's
//! lights. Black goes to every held LampArray Windows lets Foxglove drive: on the edge, after a
//! restart or a change of who drives them while it is dark, and again after Foxglove's scene or
//! Keyboard card wrote the keyboard ([`check_display`]). The writer of a scene's or card
//! effect's frames writes nothing meanwhile ([`blacked`]). An edge that finds none to drive is
//! logged. A suspend only queues the black and doesn't wait for it, so it may not land before
//! the PC sleeps; a resume with the display off draws it again. The hold can't read colours
//! back, so what draws puts them back: a running scene or card effect is sent again when the
//! dark is over and once the user is back (unlocked, display on), and the PC lights write the
//! Keyboard card's pick. An API lease on the keyboard's LampArray (`lamp_sources`) is the exception: the black
//! goes over a steady lease's colour, which isn't sent again, and a lease write in the dark
//! shows until the next black.
//! Without identity none of this runs: an unpackaged Foxglove only drives LampArrays from the
//! front.

use super::health::{Because, Code};
use std::sync::{mpsc, Arc, Mutex};

use super::lights_dark::Light;
use super::scene_lamps::{Changed, LampDevice};
use foxglove_link::lights_owner::Owner;

/// What Foxglove holds now: per transport, `Some(available)` while it holds that LampArray.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Holds {
    pub usb: Option<bool>,
    pub ble: Option<bool>,
}

impl Holds {
    /// Foxglove holds the transport `owner` names, and Windows lets it drive it.
    pub fn ours(&self, owner: Owner) -> bool {
        match owner {
            Owner::LampArrayUsb => self.usb == Some(true),
            Owner::LampArrayBle => self.ble == Some(true),
            _ => false,
        }
    }
}

static HOLDS: Mutex<Holds> = Mutex::new(Holds {
    usb: None,
    ble: None,
});

/// What Foxglove holds now.
pub fn now() -> Holds {
    *HOLDS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The owner byte names a LampArray Foxglove itself holds (with Windows' leave to drive it).
pub fn holds(owner: Owner) -> bool {
    now().ours(owner)
}

/// One LampArray Foxglove holds.
pub struct HeldArray {
    /// Windows' device id.
    pub id: String,
    /// Over Bluetooth LE, not USB.
    pub ble: bool,
    pub device: Box<dyn LampDevice>,
}

/// What one open found.
#[derive(Default)]
pub struct Opened {
    /// The keyboard's LampArrays (its VID/PID).
    pub held: Vec<HeldArray>,
    /// The LampArrays Windows lists, any device's.
    pub listed: usize,
    /// Those skipped because they report another vendor and product.
    pub skipped: usize,
    /// Every listed LampArray not held, with why (another device, or Windows refused to open
    /// it): each gets its own log line, so an open is never silent.
    pub not_held: Vec<NotHeld>,
}

/// One LampArray Windows lists that an open didn't hold, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotHeld {
    /// Windows' device id.
    pub id: String,
    pub reason: String,
}

impl NotHeld {
    /// Windows listed this LampArray but answered its open with "Element not found"
    /// (0x80070490): the interface is in the device database but cannot be activated.
    pub fn is_not_found(&self) -> bool {
        self.reason.contains(NOT_FOUND_TEXT)
    }
}

/// HRESULT_FROM_WIN32(ERROR_NOT_FOUND): what `LampArray.FromIdAsync` returns for a listed
/// interface Windows cannot resolve to a live device.
pub const NOT_FOUND: i32 = 0x8007_0490_u32 as i32;

/// How the 0x80070490 shows in a [`NotHeld::reason`] (the error's own text carries the code).
pub const NOT_FOUND_TEXT: &str = "0x80070490";

/// Waits between re-list and retry rounds after a 0x80070490: two rounds, one second in all.
/// Bounded and event-free: it runs once per open on the opener's own worker thread (never the
/// UI or render thread), and the next retry waits for Windows' next device change.
pub const RETRY_BACKOFF: [std::time::Duration; 2] = [
    std::time::Duration::from_millis(250),
    std::time::Duration::from_millis(750),
];

/// One failed open: the HRESULT and Windows' text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenFail {
    pub code: i32,
    pub text: String,
}

/// What [`retry_not_found`] needs from Windows (or a fake).
pub trait Reopen {
    /// What an opened array is.
    type Item;
    /// The ids Windows lists now.
    fn list(&mut self) -> Result<Vec<String>, String>;
    /// Opens one id.
    fn open(&mut self, id: &str) -> Result<Self::Item, OpenFail>;
}

/// What [`retry_not_found`] settled.
pub struct Retried<T> {
    /// Opened on a retry.
    pub opened: Vec<(String, T)>,
    /// No longer listed: gone, not a failure.
    pub gone: Vec<String>,
    /// Still refused (0x80070490 after every round, or another error), with the last error.
    pub failed: Vec<(String, OpenFail)>,
}

/// Retries ids whose open answered 0x80070490: after each wait in `backoff` it lists again,
/// drops the ids no longer listed, and opens the rest. Another error is final at once. A
/// listing that fails keeps the ids for the next round. Bounded by `backoff`'s length; `sleep`
/// is the wait (a no-op in tests).
pub fn retry_not_found<R: Reopen>(
    src: &mut R,
    pending: Vec<(String, OpenFail)>,
    backoff: &[std::time::Duration],
    sleep: &mut dyn FnMut(std::time::Duration),
) -> Retried<R::Item> {
    let mut out = Retried {
        opened: Vec::new(),
        gone: Vec::new(),
        failed: Vec::new(),
    };
    let mut pending = pending;
    for wait in backoff {
        if pending.is_empty() {
            break;
        }
        sleep(*wait);
        if let Ok(listed) = src.list() {
            let (still, gone): (Vec<_>, Vec<_>) =
                pending.into_iter().partition(|(id, _)| listed.contains(id));
            out.gone.extend(gone.into_iter().map(|(id, _)| id));
            pending = still;
        }
        let mut next = Vec::new();
        for (id, _) in pending {
            match src.open(&id) {
                Ok(a) => out.opened.push((id, a)),
                Err(e) if e.code == NOT_FOUND => next.push((id, e)),
                Err(e) => out.failed.push((id, e)),
            }
        }
        pending = next;
    }
    out.failed.extend(pending);
    out
}

/// Finds the host-link keyboard's VID/PID when the holder has none yet (waiting for a
/// discovery in progress; on the holder's own thread only).
pub type Find = Box<dyn Fn() -> Option<(u16, u16)> + Send>;

/// Opens the LampArrays of one keyboard (Windows', or a fake in tests).
pub trait HoldOpener: Send {
    fn open(&mut self, vid: u16, pid: u16, changed: Changed) -> Opened;
}

/// Which transports Windows lists a LampArray of this keyboard on (the Lights worker's scan):
/// `(usb, ble)`.
pub type Listed = Box<dyn Fn(u16, u16) -> (bool, bool) + Send>;

/// The LampArray watch's events (`scene_lamps::watch_lamp_arrays`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Watched {
    /// The arrays already there are listed.
    Enumerated,
    /// One appeared (its device id).
    Added(String),
    /// One went.
    Removed(String),
}

enum Job {
    /// The host-link keyboard now (its VID/PID), or none.
    Keyboard(Option<(u16, u16)>),
    /// The Dynamic Lighting devices changed: open them afresh.
    Devices,
    /// Windows changed who may drive one of them.
    Changed,
    /// Windows lists a new LampArray (or finished listing them): open any not held.
    Listed,
    /// Windows no longer lists this LampArray: let it go.
    Gone(String),
    /// Foxglove paused (let every hold go) or resumed (hold them again).
    Paused(bool),
    /// The keyboard's owner byte changed (`lights_owner`): Bluetooth having the lights while
    /// the USB cable is in is logged once per connect ([`ble_with_cable_in`]).
    Owner(Option<Owner>),
    /// An event that may hide a silent loss (#925): read the held arrays again.
    Check(super::lamp_loss::Trigger),
    /// Another app came to the front (its exe, when known): a check too.
    Front(Option<String>),
    /// Heal step 2 (`lights_heal`): let the keyboard's LampArrays go and hold them again, then
    /// redraw the scene.
    Retake,
    /// An edge of [`super::lights_dark`]: dark (`true`) or back.
    Dark(bool),
    /// Something else wrote the keyboard ([`check_display`]): nothing to do but the black every
    /// batch draws while the lights are dark.
    Display,
    Stop,
}

/// The holder's state, driven one batch of jobs at a time (synchronously in tests).
struct Core {
    opener: Box<dyn HoldOpener>,
    keyboard: Option<(u16, u16)>,
    held: Vec<HeldArray>,
    /// The transports Windows lists the keyboard's LampArrays on.
    listed: Listed,
    /// The host-link keyboard, asked when an open comes before any keyboard event did.
    find: Find,
    tx: mpsc::Sender<Job>,
    holds: Holds,
    /// Foxglove is paused: nothing is held, and nothing is opened until it resumes.
    paused: bool,
    /// Told when what Foxglove holds changes (a held keyboard retries its host link once).
    notify: Arc<dyn Fn() + Send + Sync>,
    /// What the last open found, as logged.
    last: Option<String>,
    /// The not-held lines of the last open, so a repeat of the same set is not logged again.
    shown: Vec<NotHeld>,
    /// A 0x80070490 failure episode is under way (said once; its end is said once).
    refused: bool,
    /// An open came before the keyboard was known (at startup the watch's first listing and
    /// the Lights worker's scan run before discovery): said once, then quiet until the
    /// keyboard's connect opens them.
    waiting: bool,
    /// Bluetooth having the lights with the cable in was logged since the last connect, reopen
    /// or LampArray change (once each).
    told_ble: bool,
    /// Silent losses (#925): detected on [`Job::Check`]s, recovered once each.
    loss: super::lamp_loss::Tracker,
    /// The app in front, from the last foreground change.
    front: Option<String>,
    /// Redraws what draws through the held arrays (a running scene), after a recovery.
    redraw: Arc<dyn Fn() + Send + Sync>,
    /// Sends a running scene's colours again once the dark is over: a sleep can end with no
    /// display edge for the scene to hear.
    repaint: Box<dyn Fn() + Send>,
    /// Whether the lights belong dark now (`lights_dark::dark`).
    dark: Box<dyn Fn() -> bool + Send>,
    /// Says that a dark edge found no held LampArray to draw black (the log).
    undriven: Box<dyn Fn(&str) + Send>,
}

impl Core {
    /// Handles a batch; false once stopped.
    fn handle(&mut self, jobs: Vec<Job>) -> bool {
        use super::lamp_loss::Trigger;
        let mut reopen = false;
        // Open what isn't held, keeping what is.
        let mut fill = false;
        // Windows said something (AvailabilityChanged) in this batch: no loss is silent.
        let mut heard = false;
        let mut check: Option<Trigger> = None;
        let mut redraw = false;
        // The lights turned dark in this batch.
        let mut edge = false;
        // They came back in this batch.
        let mut back = false;
        for job in jobs {
            match job {
                Job::Keyboard(k) => {
                    self.told_ble = false;
                    if k != self.keyboard {
                        self.keyboard = k;
                        reopen = true;
                    } else {
                        // The same keyboard again: a transport Windows lists may have come
                        // since the first open.
                        let (usb, ble) = self.missing();
                        fill |= usb || ble;
                        check.get_or_insert(Trigger::Device);
                    }
                }
                Job::Devices => {
                    self.told_ble = false;
                    reopen = true;
                }
                Job::Changed => heard = true,
                Job::Listed => {
                    self.told_ble = false;
                    fill = true;
                    check.get_or_insert(Trigger::Device);
                }
                Job::Check(t) => {
                    check.get_or_insert(t);
                }
                Job::Front(exe) => {
                    if exe != self.front {
                        self.front = exe;
                        check.get_or_insert(Trigger::Foreground);
                    }
                }
                Job::Owner(o) => {
                    check.get_or_insert(Trigger::Owner);
                    if ble_with_cable_in(o, self.usb_ours()) && !self.told_ble {
                        self.told_ble = true;
                        // #902 let USB go and held it again here; on 11/09 that never moved the
                        // owner (twice): Windows turns autonomous mode off once per take-over, not
                        // per hold, so no hold can move the lights. Firmware that prefers USB
                        // (host_frames.c) never reports this; older firmware does.
                        eprintln!(
                            "Foxglove: keyboard LampArrays: Bluetooth has the lights while the USB \
                             cable is in and Foxglove holds USB; the scene draws over Bluetooth. \
                             Firmware that prefers USB moves them there by itself, so this \
                             keyboard's firmware predates that (once per connect)"
                        );
                    }
                }
                Job::Gone(id) => {
                    self.told_ble = false;
                    let before = self.held.len();
                    self.held.retain(|h| h.id != id);
                    fill |= self.held.len() != before;
                }
                Job::Paused(p) => {
                    self.told_ble = false;
                    if p != self.paused {
                        self.paused = p;
                        reopen = true;
                    }
                }
                Job::Retake => {
                    eprintln!(
                        "Foxglove: LampArrays: re-taking the holds (the keyboard stayed dark)"
                    );
                    self.held.clear();
                    reopen = true;
                    redraw = true;
                }
                Job::Dark(dark) => (edge, back) = (dark, !dark),
                Job::Display => {}
                Job::Stop => {
                    self.held.clear();
                    self.publish();
                    return false;
                }
            }
        }
        if reopen {
            // Let go first: one unplugged and back is a new device to Windows.
            self.held.clear();
        } else if let Some(t) = check.filter(|_| !heard && !self.paused) {
            if self.check_loss(std::time::Instant::now(), t) {
                // The recovery's open filled whatever was missing.
                fill = false;
            }
        }
        if reopen || fill {
            self.open(if reopen {
                "a reopen"
            } else {
                "a LampArray change"
            });
        }
        if redraw {
            (self.redraw)();
        }
        for id in self.loss.heard(&self.readings()) {
            eprintln!("Foxglove: LampArray {id}: available to Foxglove again (silent loss over)");
        }
        self.draw_dark(edge);
        if back && !(self.dark)() {
            (self.repaint)();
        }
        self.publish();
        true
    }

    /// While the lights are dark, black on every held LampArray Windows lets Foxglove drive
    /// (another app's are left alone). The keyboard takes only the transport that has its
    /// lights; the other's write lands nowhere. On the `edge` into the dark, says so when there
    /// is none to draw.
    fn draw_dark(&self, edge: bool) {
        if !(self.dark)() {
            return;
        }
        let mut driven = false;
        for h in self.held.iter().filter(|h| h.device.available()) {
            driven = true;
            let over = if h.ble { "Bluetooth" } else { "USB" };
            match h.device.set(&[[0, 0, 0]]) {
                Ok(()) => eprintln!("Foxglove: LampArray ({over}): black, the lights are dark"),
                Err(e) => {
                    eprintln!("Foxglove: LampArray ({over}): black for the dark failed: {e}")
                }
            }
        }
        if edge && !driven {
            let why = match self.held.len() {
                _ if self.paused => "Foxglove is paused".to_string(),
                0 => "none held".to_string(),
                n => format!("{n} held, Windows lets Foxglove drive none of them now"),
            };
            (self.undriven)(&format!(
                "LampArray: the lights are dark and no held LampArray can be driven ({why})"
            ));
        }
    }

    /// The held arrays' availability now.
    fn readings(&self) -> Vec<super::lamp_loss::Reading> {
        self.held
            .iter()
            .map(|h| super::lamp_loss::Reading {
                id: h.id.clone(),
                ble: h.ble,
                available: h.device.available(),
            })
            .collect()
    }

    /// Reads the held arrays again on `trigger` (#925); a silent loss is logged and its hold
    /// re-taken once (within the backoff), then the scene redrawn. True when it opened.
    fn check_loss(&mut self, now: std::time::Instant, trigger: super::lamp_loss::Trigger) -> bool {
        if !self.loss.due(now, trigger) {
            return false;
        }
        let front = self.front.clone();
        let in_front = front.as_deref().unwrap_or("not known");
        let out = self.loss.check(now, &self.readings(), front.as_deref());
        for r in &out.lost {
            eprintln!(
                "Foxglove: LampArray {} ({}): LOST without an AvailabilityChanged (seen on {}; \
                 app in front: {in_front}); {} (losses {}, recoveries {})",
                r.id,
                if r.ble { "Bluetooth" } else { "USB" },
                trigger.words(),
                match out.wait {
                    Some(w) if out.recover.is_empty() =>
                        format!("re-taking the hold after the backoff ({} s)", w.as_secs()),
                    _ => "re-taking the hold".into(),
                },
                self.loss.counts.losses,
                self.loss.counts.recoveries
            );
        }
        for id in &out.back {
            eprintln!("Foxglove: LampArray {id}: available to Foxglove again (silent loss over)");
        }
        if out.recover.is_empty() {
            return false;
        }
        // Let go and hold again: a fresh handle, as after a device change.
        self.held.retain(|h| !out.recover.contains(&h.id));
        self.open("a silent loss");
        let (ok, left) = self.loss.recovered(&out.recover, &self.readings());
        for id in &ok {
            eprintln!(
                "Foxglove: LampArray {id}: RECOVERED: held again and redrawn (losses {}, \
                 recoveries {})",
                self.loss.counts.losses, self.loss.counts.recoveries
            );
        }
        for id in &left {
            eprintln!(
                "Foxglove: LampArray {id}: still unavailable after re-taking the hold: Windows \
                 ranks another controller first (app in front: {in_front}); left to it until \
                 Windows gives it back"
            );
        }
        if !ok.is_empty() {
            (self.redraw)();
        }
        true
    }

    /// Opens the keyboard's LampArrays, adding those not held yet (the held ones stay as they
    /// are), and logs what each transport got.
    fn open(&mut self, why: &str) {
        if self.paused {
            self.record(format!(
                "keyboard LampArrays after {why}: none opened: Foxglove is paused"
            ));
            return;
        }
        if self.keyboard.is_none() {
            // An open (the watch's first listing, a device scan) before any keyboard event
            // reached the holder: ask for the keyboard rather than skip the open.
            self.keyboard = (self.find)();
        }
        let Some((vid, pid)) = self.keyboard else {
            // Not a miss: nothing is listed for a keyboard not found yet, and its connect
            // event (`job_for_event`) opens them. Said once per wait, not per open.
            if !std::mem::replace(&mut self.waiting, true) {
                self.record(format!(
                    "keyboard LampArrays after {why}: waiting for the host-link keyboard \
                     (discovery not done; its connect opens them)"
                ));
            }
            return;
        };
        self.waiting = false;
        let tx = self.tx.clone();
        let changed: Changed = Arc::new(move || {
            let _ = tx.send(Job::Changed);
        });
        // Windows can sit on an open for minutes: say so after [`OPEN_SLOW`], once.
        let started = std::time::Instant::now();
        // Quiet while Windows keeps refusing: those reopens say nothing new.
        let quiet = self.refused;
        if !quiet {
            eprintln!("Foxglove: keyboard LampArray open started (after {why})");
        }
        let waited = format!("open after {why}, no answer in {} s", OPEN_SLOW.as_secs());
        let opener = &mut self.opener;
        let opened = watched(
            OPEN_SLOW,
            move || {
                super::health::code_raise(Code::FoxLamp001, Because::Input("windows_open"), &waited)
            },
            || opener.open(vid, pid, changed),
        );
        if !quiet || started.elapsed() >= OPEN_SLOW {
            eprintln!(
                "Foxglove: keyboard LampArray open ended after {} ms",
                started.elapsed().as_millis()
            );
        }
        super::health::code_clear(Code::FoxLamp001);
        // One set of lines per change, not per reopen: the same refusals again are quiet.
        if opened.not_held != self.shown {
            for n in &opened.not_held {
                eprintln!("Foxglove: LampArray {}: not held: {}", n.id, n.reason);
            }
            self.shown = opened.not_held.clone();
        }
        let refused_now = opened.not_held.iter().any(NotHeld::is_not_found);
        for a in opened.held {
            // A second handle on one held is dropped (closed) here.
            if !self.held.iter().any(|h| h.id == a.id) {
                self.held.push(a);
            }
        }
        let (usb, ble) = (self.listed)(vid, pid);
        let line = format!(
            "keyboard LampArrays after {why}: USB {}, BLE {} ({} LampArrays listed, {} skipped \
             by VID/PID, {vid:04x}:{pid:04x} wanted)",
            claim_words(self.has(false), usb),
            claim_words(self.has(true), ble),
            opened.listed,
            opened.skipped
        );
        REFUSED.store(refused_now, std::sync::atomic::Ordering::Relaxed);
        match (self.refused, refused_now) {
            // The episode goes on: the health rows keep the newest line, the log stays quiet.
            (true, true) => {
                *LAST_OPEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(line.clone());
                self.last = Some(line);
            }
            (false, true) => {
                self.refused = true;
                super::health::code_raise(
                    Code::OutLamp002,
                    Because::Input("windows_refused"),
                    "Windows code 0x80070490",
                );
                eprintln!(
                    "Foxglove: Windows lists the keyboard's LampArray but won't open it \
                     (Element not found, 0x80070490): retried with a fresh listing, will try \
                     again on the next device change; quiet until it changes"
                );
                self.record(line);
            }
            (was, _) => {
                if was {
                    self.refused = false;
                    super::health::code_clear(Code::OutLamp002);
                    // Held again is a recovery; unplugged or another failure is only the
                    // end of the refusal.
                    if self.held.is_empty() {
                        eprintln!("Foxglove: the keyboard's LampArray is no longer refused");
                    } else {
                        eprintln!("Foxglove: the keyboard's LampArray opens again (recovered)");
                    }
                }
                self.record(line);
            }
        }
    }

    /// Logs an open's outcome and keeps it for [`last_open`].
    fn record(&mut self, line: String) {
        eprintln!("Foxglove: {line}");
        *LAST_OPEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(line.clone());
        self.last = Some(line);
    }

    /// Foxglove holds the keyboard's USB LampArray and Windows lets it drive it: the cable is in.
    fn usb_ours(&self) -> bool {
        !self.paused && self.held.iter().any(|h| !h.ble && h.device.available())
    }

    /// Holds one of this transport's arrays.
    fn has(&self, ble: bool) -> bool {
        self.held.iter().any(|h| h.ble == ble)
    }

    /// Per transport `(usb, ble)`: Windows lists the keyboard's LampArray there, and none is
    /// held. Nothing is missing while paused or without a keyboard.
    fn missing(&self) -> (bool, bool) {
        let Some((vid, pid)) = self.keyboard.filter(|_| !self.paused) else {
            return (false, false);
        };
        let (usb, ble) = (self.listed)(vid, pid);
        (usb && !self.has(false), ble && !self.has(true))
    }

    fn publish(&mut self) {
        PAUSED.store(self.paused, std::sync::atomic::Ordering::Relaxed);
        *LOSS.lock().unwrap_or_else(|e| e.into_inner()) = self.loss.counts.clone();
        let side = |ble: bool| {
            let mine: Vec<bool> = self
                .held
                .iter()
                .filter(|h| h.ble == ble)
                .map(|h| h.device.available())
                .collect();
            (!mine.is_empty()).then(|| mine.iter().any(|a| *a))
        };
        let holds = Holds {
            usb: side(false),
            ble: side(true),
        };
        let owner = super::lights_owner::lock(&super::lights_owner::shared()).owner();
        match contested(holds, owner, self.loss.counts.lost_now > 0) {
            Some(detail) => super::health::code_raise(
                Code::OutLamp003,
                Because::Input("windows_controller"),
                detail,
            ),
            None => super::health::code_clear(Code::OutLamp003),
        }
        if holds != self.holds {
            eprintln!(
                "Foxglove: keyboard LampArrays held: USB {}, BLE {}",
                words(holds.usb),
                words(holds.ble)
            );
            self.holds = holds;
            *HOLDS.lock().unwrap_or_else(|e| e.into_inner()) = holds;
            (self.notify)();
        }
    }
}

/// Another controller has the keyboard's lights: one Foxglove lost and Windows won't give
/// back, or a held one Windows calls unavailable while the keyboard says a LampArray over that
/// transport draws on it. The same cases the health rows warn about.
fn contested(holds: Holds, owner: Option<Owner>, lost: bool) -> Option<&'static str> {
    if lost {
        Some("lost, and not given back yet")
    } else if holds.usb == Some(false) && owner == Some(Owner::LampArrayUsb) {
        Some("another controller draws over USB")
    } else if holds.ble == Some(false) && owner == Some(Owner::LampArrayBle) {
        Some("another controller draws over Bluetooth")
    } else {
        None
    }
}

/// How long an open runs before Foxglove says Windows hasn't answered it.
const OPEN_SLOW: std::time::Duration = std::time::Duration::from_secs(30);

/// Runs `work`; if it is still running after `after`, calls `slow` once from a thread that
/// waits for exactly that and ends with `work`.
fn watched<T>(
    after: std::time::Duration,
    slow: impl FnOnce() + Send + 'static,
    work: impl FnOnce() -> T,
) -> T {
    let (done, ended) = mpsc::channel::<()>();
    let watch = std::thread::Builder::new()
        .name("lamp-open-watch".into())
        .spawn(move || {
            if ended.recv_timeout(after) == Err(mpsc::RecvTimeoutError::Timeout) {
                slow();
            }
        });
    let out = work();
    drop(done);
    if let Ok(w) = watch {
        // Joined, so a late `slow` can't follow what the caller does next.
        let _ = w.join();
    }
    out
}

/// The silent-loss counts (#925), for the health row.
static LOSS: Mutex<super::lamp_loss::Counts> = Mutex::new(super::lamp_loss::Counts {
    losses: 0,
    recoveries: 0,
    left: 0,
    lost_now: 0,
    front: None,
});

/// The silent losses and recoveries since start.
pub fn loss_counts() -> super::lamp_loss::Counts {
    LOSS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// What the last open found (its log line without the prefix), for the health rows.
static LAST_OPEN: Mutex<Option<String>> = Mutex::new(None);

/// What the last open found, as logged; `None` before the first.
pub fn last_open() -> Option<String> {
    LAST_OPEN.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether the holder lets go on purpose now (Foxglove paused): no hold is expected then.
pub fn paused() -> bool {
    PAUSED.load(std::sync::atomic::Ordering::Relaxed)
}

static PAUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the last open was refused by Windows (0x80070490) for the keyboard's LampArrays and
/// is still: the typed failure the health rows read, set and cleared with `Core::refused`.
pub fn refused() -> bool {
    REFUSED.load(std::sync::atomic::Ordering::Relaxed)
}

static REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// One transport in the open's log line: held, missed (Windows lists it, nothing held), or not
/// listed.
fn claim_words(held: bool, listed: bool) -> &'static str {
    match (held, listed) {
        (true, _) => "held",
        (false, true) => "MISSED (listed by Windows, not held)",
        (false, false) => "not listed",
    }
}

/// The transports Windows lists the keyboard `vid`:`pid`'s LampArrays on, from `arrays` (the
/// Lights worker's scan): `(usb, ble)`.
pub fn listed_in(
    arrays: &[foxglove_devices::pc_lighting::KeyboardLampArray],
    vid: u16,
    pid: u16,
) -> (bool, bool) {
    let of = |ble: bool| {
        arrays
            .iter()
            .any(|a| (a.vid, a.pid) == (vid, pid) && a.bluetooth == ble)
    };
    (of(false), of(true))
}

/// [`listed_in`] for the host-link keyboard now (`None` without one): what the health rows
/// compare the holds with.
pub fn listed_now() -> Option<(bool, bool)> {
    let (vid, pid) = keyboard()?;
    Some(listed_in(
        &super::pc_lights::snapshot().keyboard_lamp_arrays,
        vid,
        pid,
    ))
}

fn words(h: Option<bool>) -> &'static str {
    match h {
        None => "not held",
        Some(true) => "Foxglove's",
        Some(false) => "held, Windows ranks another controller first",
    }
}

/// The owner byte says Bluetooth has the keyboard's lights while Foxglove holds its USB
/// LampArray with Windows' leave (the cable is in). Firmware that prefers USB never says so:
/// with autonomous mode off on both transports it gives USB the lights, whichever Windows turned
/// off last. Nothing the app holds can change it (Windows sends autonomous mode off once per
/// take-over, not when a hold is let go and taken again), so the holder only says it.
pub fn ble_with_cable_in(owner: Option<Owner>, usb_ours: bool) -> bool {
    owner == Some(Owner::LampArrayBle) && usb_ours
}

/// The running holder's queue.
static TX: Mutex<Option<mpsc::Sender<Job>>> = Mutex::new(None);

fn send(job: Job) {
    if let Some(tx) = TX.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = tx.send(job);
    }
}

/// Whether the held LampArrays are drawn black now: the holder runs and the lights belong dark.
/// The scene's and the card effect's LampArray writer writes nothing meanwhile (#1568), and this
/// holder's repaint opens it again.
pub fn blacked() -> bool {
    // The queue's lock is let go before the tracker is read.
    let running = TX.lock().unwrap_or_else(|e| e.into_inner()).is_some();
    running && super::lights_dark::dark()
}

/// The holder thread with `opener`, its queue kept for [`send`].
fn spawn(
    opener: Box<dyn HoldOpener>,
    listed: Listed,
    find: Find,
    notify: Arc<dyn Fn() + Send + Sync>,
    redraw: Arc<dyn Fn() + Send + Sync>,
    repaint: Box<dyn Fn() + Send>,
) {
    let (tx, rx) = mpsc::channel();
    let paused = super::pause::paused();
    PAUSED.store(paused, std::sync::atomic::Ordering::Relaxed);
    let mut core = Core {
        opener,
        keyboard: None,
        held: Vec::new(),
        listed,
        find,
        tx: tx.clone(),
        holds: Holds::default(),
        paused,
        notify,
        last: None,
        shown: Vec::new(),
        refused: false,
        waiting: false,
        told_ble: false,
        loss: super::lamp_loss::Tracker::new(super::lamp_loss::Policy::default()),
        front: None,
        redraw,
        repaint,
        dark: Box::new(super::lights_dark::dark),
        undriven: Box::new(|line| eprintln!("Foxglove: {line}")),
    };
    *TX.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    super::services::spawn_named("lamp-hold", move || {
        // Blocks until a job; a burst is taken whole.
        while let Ok(job) = rx.recv() {
            let mut jobs = vec![job];
            jobs.extend(rx.try_iter());
            if !core.handle(jobs) {
                break;
            }
        }
    });
}

/// The host-link keyboard's VID/PID, without blocking (`None` while discovery holds the device:
/// the holder itself uses the events' ids and `devices::keyboard_ids`).
fn keyboard() -> Option<(u16, u16)> {
    let key = super::devices::keyboard_key()?;
    let mut parts = key.split(':');
    let vid = u16::from_str_radix(parts.next()?, 16).ok()?;
    let pid = u16::from_str_radix(parts.next()?, 16).ok()?;
    Some((vid, pid))
}

/// Starts holding the keyboard's LampArrays, with package identity only.
pub fn start() {
    if !super::scene_lamps::identity() || super::repaint_trace::disabled("lamp-hold") {
        return;
    }
    // A lab run holds nothing of the keyboard unless its case named both the keyboard and the
    // lights (#1528): the hold opens the keyboard's Dynamic Lighting devices.
    if !super::lab_run::keyboard() || !super::lab_run::lights() {
        return;
    }
    spawn(
        Box::new(super::scene_lamps::WindowsHolds),
        Box::new(|vid, pid| {
            listed_in(&super::pc_lights::snapshot().keyboard_lamp_arrays, vid, pid)
        }),
        Box::new(super::devices::keyboard_ids),
        Arc::new(|| {
            // Windows may have taken or given back the keyboard: a held scene tries its host
            // link once, and the pages repaint with the owner line.
            super::lights_owner::retry("Foxglove's hold on the keyboard's LampArrays changed");
            super::lights_owner::repaint();
            // Screen glow's reader holds only for someone else's hold (#1543).
            super::scene_run::owner_changed();
            super::lights_heal::context_changed();
        }),
        // After a recovered silent loss a running scene draws the keyboard in full again.
        Arc::new(super::scene_run::devices_changed),
        // After the dark its frames go again: the black is over them.
        Box::new(super::scene_run::repaint_lamps),
    );
    // Unlock and the display coming back (resume) may hide a silent loss (#925): one check
    // each, on the session's own events. Kept for the app's life.
    std::mem::forget(super::away::subscribe_changes(|c| {
        if let Some(t) = check_for(c) {
            send(Job::Check(t));
        }
    }));
    // The lights turning dark and back, as the PC's lights hear it (#1568), sleep included.
    // For the app's life; the state itself is read at each batch, so a start in the dark needs
    // no edge. Only queued: a suspend never waits for this holder.
    super::lights_dark::subscribe(|light| send(job_for_light(&light)));
    // Subscribed before the first ask, so a keyboard found in between still arrives as an event.
    let events = super::devices::bus().subscribe(false);
    watch();
    super::services::spawn_named("lamp-hold-events", move || {
        // Waits for a discovery in progress (this thread only): a keyboard found before the
        // subscription is held too.
        if let Some(k) = super::devices::keyboard_ids() {
            send(Job::Keyboard(Some(k)));
        }
        for e in events {
            if let Some(job) = job_for_event(&e) {
                send(job);
            }
        }
    });
}

/// The backend of the keyboard with Foxglove's host link (`devices::device`).
const HOST_KEYBOARD: &str = "zmk";

/// The holder's job for a device-bus event: the host-link keyboard connected, by the VID/PID
/// the event carries. Not `keyboard()`: the bus gets the first Connected while discovery still
/// holds the device's lock (`devices::device` builds the device under it, and the device's
/// link subscription replays "connected" at once), so a non-blocking look then finds no
/// keyboard, and the hold never opened (11/07, chain-6211).
fn job_for_event(e: &foxglove_devices::Event) -> Option<Job> {
    (e.event == foxglove_devices::DeviceEvent::Connected && e.device.backend.0 == HOST_KEYBOARD)
        .then_some(Job::Keyboard(Some((e.device.vid, e.device.pid))))
}

/// The watch on the LampArrays Windows lists, kept for the app's life (the process's end stops
/// it; after Quit the holder's queue is gone, so later events go nowhere).
fn watch() {
    #[cfg(target_os = "windows")]
    // Each device Windows lists is also a lease target (`lamp_sources`, H2.3). Opened on this
    // thread, in order, never on Windows' event thread (an open waits on Windows).
    let (sources, events) = mpsc::channel::<Watched>();
    super::services::spawn_named("lamp-sources", move || {
        for w in events {
            super::lamp_sources::watched(&w, &super::scene_lamps::WindowsArrays);
        }
    });
    let sources = Mutex::new(sources);
    match super::scene_lamps::watch_lamp_arrays(move |w| {
        let _ = sources
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(w.clone());
        send(job_for(w));
    }) {
        Ok(w) => std::mem::forget(w),
        Err(e) => eprintln!("Foxglove: can't watch the Dynamic Lighting devices: {e}"),
    }
}

/// The holder's job for the tracker's news. A suspend's ask is the PC lights' to answer: the
/// holder neither takes nor finishes it.
fn job_for_light(light: &Light) -> Job {
    Job::Dark(!matches!(light, Light::Back))
}

/// The holder's job for a watch event.
fn job_for(w: Watched) -> Job {
    match w {
        Watched::Enumerated | Watched::Added(_) => Job::Listed,
        Watched::Removed(id) => Job::Gone(id),
    }
}

/// The check (#925) an away change rides on: unlock and display on; none for lock and off.
fn check_for(c: super::away::Change) -> Option<super::lamp_loss::Trigger> {
    use super::away::Change;
    match c {
        Change::Unlocked => Some(super::lamp_loss::Trigger::Unlock),
        Change::DisplayOn => Some(super::lamp_loss::Trigger::DisplayOn),
        Change::Locked | Change::DisplayOff => None,
    }
}

/// Another app came to the front (the info panel's foreground hook; `exe` its file name): the
/// holder reads its arrays again once per change (#925).
pub fn foreground_changed(exe: Option<String>) {
    send(Job::Front(exe));
}

/// The Lights worker scanned the Dynamic Lighting devices: the holds are opened afresh.
pub fn devices_changed() {
    send(Job::Devices);
}

/// The keyboard's owner byte changed (`lights_owner`'s watch).
pub fn owner_changed(owner: Option<Owner>) {
    send(Job::Owner(owner));
}

/// Foxglove paused or resumed (`pause::set`): paused lets every hold go, resumed holds them
/// again.
pub fn pause_changed(paused: bool) {
    send(Job::Paused(paused));
}

/// Lets the keyboard's LampArrays go and holds them again, then redraws the scene (the heal's
/// second step).
pub fn retake() {
    send(Job::Retake);
}

/// Something of Foxglove's wrote the keyboard's LampArray (or let it go): while the lights are
/// dark the holds draw it black again, after that write.
pub fn check_display() {
    send(Job::Display);
}

/// The owner byte changed from `before` to `now`: back to a LampArray Foxglove holds (from
/// nobody, the other transport or another app). What the keyboard drew meanwhile is black (the
/// firmware blanks on each take-over), so the scene must be drawn in full whether or not the
/// drawing transport moved (11/13: USB, none, USB is no move).
pub fn owner_returned(before: Option<Owner>, now: Option<Owner>, holds: Holds) -> bool {
    now.is_some_and(|n| n.lamp_array() && holds.ours(n)) && before != now
}

/// Quit: lets every held LampArray go (Windows hands each to the next controller).
pub fn stop() {
    if let Some(tx) = TX.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = tx.send(Job::Stop);
    }
}

/// The transport to draw a LampArray key on: for the host-link keyboard's own LampArrays (its
/// VID/PID), only one (`Some(true)` Bluetooth, `Some(false)` USB), so the other stays held
/// without writing; `None` (every matching device) for any other key, or while neither is known.
///
/// The keyboard takes LampArray updates only on the transport that has its lights (the
/// firmware's owner byte, `owner`): the last one whose autonomous mode went off, which need not
/// be the host link's. Holding both, Foxglove turns both off, so the owner can be Bluetooth while
/// the host link is USB; frames written over USB then land nowhere and the keyboard stays dark
/// (11/09). So the owner's transport wins; the host link's only while no LampArray has them.
pub fn draw_filter(
    key: (u16, u16),
    keyboard: Option<(u16, u16)>,
    owner: Option<Owner>,
    host_link: Option<&str>,
) -> Option<bool> {
    if keyboard != Some(key) {
        return None;
    }
    match owner {
        Some(Owner::LampArrayBle) => return Some(true),
        Some(Owner::LampArrayUsb) => return Some(false),
        _ => {}
    }
    match host_link {
        Some("BLE") => Some(true),
        Some("USB") => Some(false),
        _ => None,
    }
}

/// [`draw_filter`] for the app now.
pub fn draw_on(key: (u16, u16)) -> Option<bool> {
    let owner = super::lights_owner::lock(&super::lights_owner::shared()).owner();
    draw_filter(key, keyboard(), owner, super::devices::host_link())
}

/// The transport the keyboard's own LampArray was last drawn on ([`draw_on`]); `None` until
/// first followed.
static DRAWN: Mutex<Option<Option<bool>>> = Mutex::new(None);

/// Whether what draws through the keyboard's own LampArray must reopen it: the transport to draw
/// on is `now`, and was `last` (`None`: not followed yet, so whatever is open may be stale).
pub fn draw_moved(last: Option<Option<bool>>, now: Option<bool>) -> bool {
    last != Some(now)
}

/// Follows the transport to draw the keyboard's LampArray on, on the two events that change it:
/// the owner byte (which LampArray has the lights) and a keyboard connect (the host link moved,
/// for example to Bluetooth with the USB cable out, or back to USB). When it changed, a running
/// scene reopens the LampArray there and draws it in full, and the Keyboard card lets go of the
/// old one (its next pick opens the new one). Never blocks on the keyboard.
pub fn follow_draw() {
    let Some(kb) = keyboard() else {
        return;
    };
    let now = draw_on(kb);
    let last = DRAWN.lock().unwrap_or_else(|e| e.into_inner()).replace(now);
    if !draw_moved(last, now) {
        return;
    }
    let words = |t: Option<bool>| match t {
        Some(true) => "Bluetooth",
        Some(false) => "USB",
        None => "every transport",
    };
    eprintln!(
        "Foxglove: the keyboard's LampArray is drawn on {} now (was {}); the scene draws it there in full",
        words(now),
        last.map_or("not drawn yet", words)
    );
    super::scene_run::devices_changed();
    super::pc_lights::send(super::pc_lights::Msg::KeyboardLampRelease);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foxglove::lights_dark::{Tracker, SLEEP_WAIT};

    #[test]
    fn an_open_that_takes_too_long_is_said_while_it_still_runs() {
        let (said, hear) = mpsc::channel();
        let out = watched(
            std::time::Duration::from_millis(1),
            move || said.send(()).expect("the work is waiting"),
            // Ends only once the watch has spoken.
            || hear.recv().is_ok(),
        );
        assert!(out);
        let (said, hear) = mpsc::channel::<()>();
        watched(
            std::time::Duration::from_secs(600),
            move || {
                let _ = said.send(());
            },
            || (),
        );
        assert!(hear.try_recv().is_err(), "an open that ended is not slow");
    }

    #[test]
    fn lights_are_contested_only_when_another_controller_has_them() {
        let held = |usb, ble| Holds { usb, ble };
        let usb = Some(Owner::LampArrayUsb);
        assert!(contested(held(Some(false), None), usb, false).is_some());
        assert!(contested(held(Some(true), None), usb, false).is_none());
        assert!(contested(held(Some(false), None), None, false).is_none());
        assert!(contested(held(None, None), None, true).is_some());
    }

    #[test]
    fn the_owner_coming_back_to_a_held_lamp_array_repaints_even_on_the_same_transport() {
        let held = Holds {
            usb: Some(true),
            ble: Some(true),
        };
        let (usb, none) = (Some(Owner::LampArrayUsb), None);
        assert!(owner_returned(none, usb, held), "USB, none, USB");
        assert!(owner_returned(Some(Owner::LampArrayBle), usb, held));
        assert!(!owner_returned(usb, none, held), "letting go is no return");
        assert!(!owner_returned(usb, usb, held));
        assert!(
            !owner_returned(
                none,
                usb,
                Holds {
                    usb: Some(false),
                    ble: None
                }
            ),
            "not ours"
        );
    }
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    #[derive(Default)]
    struct Fake {
        available: AtomicBool,
        writes: AtomicU32,
        /// The last frame written.
        frame: Mutex<Vec<[u8; 3]>>,
        dropped: AtomicU32,
        /// A fresh hold makes it available again (the silent loss was Windows losing track).
        back_on_open: AtomicBool,
    }

    struct FakeDevice(Arc<Fake>);

    impl LampDevice for FakeDevice {
        fn available(&self) -> bool {
            self.0.available.load(Ordering::SeqCst)
        }
        fn set(&self, colours: &[[u8; 3]]) -> Result<(), String> {
            self.0.writes.fetch_add(1, Ordering::SeqCst);
            *self.0.frame.lock().unwrap() = colours.to_vec();
            Ok(())
        }
    }

    impl Drop for FakeDevice {
        fn drop(&mut self) {
            self.0.dropped.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// The keyboard 1d50:615e over USB and BLE at once (BLE only while `ble_listed`, as when
    /// Windows publishes the Bluetooth LampArray after the first open).
    struct FakeOpener {
        usb: Arc<Fake>,
        ble: Arc<Fake>,
        opened: Arc<AtomicU32>,
        changed: Arc<Mutex<Option<Changed>>>,
        ble_listed: Arc<AtomicBool>,
    }

    impl HoldOpener for FakeOpener {
        fn open(&mut self, vid: u16, pid: u16, changed: Changed) -> Opened {
            if (vid, pid) != (0x1d50, 0x615e) {
                return Opened::default();
            }
            self.opened.fetch_add(1, Ordering::SeqCst);
            for f in [&self.usb, &self.ble] {
                if f.back_on_open.load(Ordering::SeqCst) {
                    f.available.store(true, Ordering::SeqCst);
                }
            }
            *self.changed.lock().unwrap() = Some(changed);
            let mut held = vec![HeldArray {
                id: "usb".into(),
                ble: false,
                device: Box::new(FakeDevice(self.usb.clone())),
            }];
            if self.ble_listed.load(Ordering::SeqCst) {
                held.push(HeldArray {
                    id: "ble".into(),
                    ble: true,
                    device: Box::new(FakeDevice(self.ble.clone())),
                });
            }
            let listed = held.len() + 1;
            Opened {
                held,
                listed,
                skipped: 1,
                not_held: vec![NotHeld {
                    id: "mouse".into(),
                    reason: "another device (046d:c08b)".into(),
                }],
            }
        }
    }

    /// A fake Windows: a listing, and an open that answers 0x80070490 a number of times.
    struct FakeWindows {
        listed: Vec<String>,
        /// Refusals left per id before an open succeeds; `u32::MAX` never succeeds.
        refusals: std::collections::BTreeMap<String, u32>,
        /// The ids listed from the second listing on (a call to `list`), when set.
        later: Option<Vec<String>>,
        lists: u32,
        opens: Vec<String>,
    }

    impl Reopen for FakeWindows {
        type Item = String;

        fn list(&mut self) -> Result<Vec<String>, String> {
            self.lists += 1;
            Ok(self.later.clone().unwrap_or_else(|| self.listed.clone()))
        }

        fn open(&mut self, id: &str) -> Result<String, OpenFail> {
            self.opens.push(id.into());
            match self.refusals.get_mut(id) {
                Some(n) if *n > 0 => {
                    if *n != u32::MAX {
                        *n -= 1;
                    }
                    Err(OpenFail {
                        code: NOT_FOUND,
                        text: "Element not found. (0x80070490)".into(),
                    })
                }
                _ => Ok(format!("array {id}")),
            }
        }
    }

    fn not_found() -> OpenFail {
        OpenFail {
            code: NOT_FOUND,
            text: "Element not found. (0x80070490)".into(),
        }
    }

    fn fake(listed: &[&str], refusals: &[(&str, u32)]) -> FakeWindows {
        FakeWindows {
            listed: listed.iter().map(|s| s.to_string()).collect(),
            refusals: refusals.iter().map(|(k, n)| (k.to_string(), *n)).collect(),
            later: None,
            lists: 0,
            opens: Vec::new(),
        }
    }

    fn run(w: &mut FakeWindows, pending: &[&str]) -> (Retried<String>, Vec<std::time::Duration>) {
        let mut waits = Vec::new();
        let r = retry_not_found(
            w,
            pending
                .iter()
                .map(|id| (id.to_string(), not_found()))
                .collect(),
            &RETRY_BACKOFF,
            &mut |d| waits.push(d),
        );
        (r, waits)
    }

    #[test]
    fn a_refused_open_that_then_succeeds_is_opened_on_the_retry() {
        let mut w = fake(&["usb", "ble"], &[("usb", 1)]);
        let (r, waits) = run(&mut w, &["usb"]);
        assert_eq!(r.opened, vec![("usb".to_string(), "array usb".to_string())]);
        assert!(r.gone.is_empty() && r.failed.is_empty());
        assert_eq!(
            waits.as_slice(),
            RETRY_BACKOFF,
            "refused once more, opened on the last round"
        );
        assert_eq!(w.lists, 2, "re-listed before each retry");
    }

    #[test]
    fn an_open_that_never_succeeds_stops_at_the_bound_and_fails_with_its_error() {
        let mut w = fake(&["usb"], &[("usb", u32::MAX)]);
        let (r, waits) = run(&mut w, &["usb"]);
        assert!(r.opened.is_empty() && r.gone.is_empty());
        assert_eq!(r.failed.len(), 1);
        assert_eq!(r.failed[0].1.code, NOT_FOUND);
        assert_eq!(
            waits.as_slice(),
            RETRY_BACKOFF,
            "every round waited, no more"
        );
        assert_eq!(
            w.opens.len(),
            RETRY_BACKOFF.len(),
            "one open per round, no loop"
        );
        let total: std::time::Duration = waits.iter().sum();
        assert!(total <= std::time::Duration::from_secs(2), "{total:?}");
    }

    #[test]
    fn an_id_that_vanishes_from_the_relisting_is_gone_not_failed() {
        let mut w = fake(&["usb", "ble"], &[("ble", u32::MAX)]);
        w.later = Some(vec!["usb".into()]);
        let (r, _) = run(&mut w, &["ble"]);
        assert_eq!(r.gone, vec!["ble".to_string()]);
        assert!(r.failed.is_empty() && r.opened.is_empty());
        assert!(w.opens.is_empty(), "a gone id is not opened again");
    }

    #[test]
    fn another_error_is_final_at_once() {
        struct Denied(u32);
        impl Reopen for Denied {
            type Item = ();
            fn list(&mut self) -> Result<Vec<String>, String> {
                Ok(vec!["usb".into()])
            }
            fn open(&mut self, _: &str) -> Result<(), OpenFail> {
                self.0 += 1;
                Err(OpenFail {
                    code: 0x8007_0005_u32 as i32,
                    text: "Access is denied.".into(),
                })
            }
        }
        let mut w = Denied(0);
        let r = retry_not_found(
            &mut w,
            vec![("usb".into(), not_found())],
            &RETRY_BACKOFF,
            &mut |_| {},
        );
        assert_eq!((r.failed.len(), w.0), (1, 1), "no second try");
    }

    #[test]
    fn a_listing_that_fails_keeps_the_ids_for_the_next_round() {
        struct Flaky(u32);
        impl Reopen for Flaky {
            type Item = ();
            fn list(&mut self) -> Result<Vec<String>, String> {
                self.0 += 1;
                if self.0 == 1 {
                    Err("busy".into())
                } else {
                    Ok(vec!["usb".into()])
                }
            }
            fn open(&mut self, _: &str) -> Result<(), OpenFail> {
                if self.0 < 2 {
                    Err(not_found())
                } else {
                    Ok(())
                }
            }
        }
        let r = retry_not_found(
            &mut Flaky(0),
            vec![("usb".into(), not_found())],
            &RETRY_BACKOFF,
            &mut |_| {},
        );
        assert_eq!(r.opened.len(), 1);
    }

    /// An opener that reports what it is told, for the episode log.
    struct Scripted(Arc<Mutex<Vec<NotHeld>>>);

    impl HoldOpener for Scripted {
        fn open(&mut self, _: u16, _: u16, _: Changed) -> Opened {
            Opened {
                held: Vec::new(),
                listed: 2,
                skipped: 0,
                not_held: self.0.lock().unwrap().clone(),
            }
        }
    }

    fn refusal(id: &str) -> NotHeld {
        NotHeld {
            id: id.into(),
            reason: "Windows didn't open it (LampArray.FromIdAsync: Element not found. \
                     (0x80070490)) after 2 retries"
                .into(),
        }
    }

    #[test]
    fn a_failure_episode_is_one_episode_and_ends_once() {
        let mut r = rig();
        let script = Arc::new(Mutex::new(vec![refusal("usb"), refusal("ble")]));
        r.core.opener = Box::new(Scripted(script.clone()));
        r.core.keyboard = Some(CORNE);
        assert!(!r.core.refused);
        r.core.open("start");
        assert!(r.core.refused, "the first refusal starts the episode");
        assert_eq!(r.core.shown.len(), 2);
        // The real path feeds the health row: the typed failure, not the log line.
        let rows = crate::foxglove::lamp_health::unheld_rows(
            Holds::default(),
            (true, true),
            false,
            r.core.last.as_deref(),
            r.core.refused,
        );
        assert!(
            rows[0].detail.contains("won't let Foxglove open it"),
            "{}",
            rows[0].detail
        );
        r.core.open("a reopen");
        r.core.open("another reopen");
        assert!(r.core.refused, "still the one episode");
        assert!(
            r.core.last.clone().unwrap().contains("another reopen"),
            "the health rows keep the newest line"
        );
        script.lock().unwrap().clear();
        r.core.open("a device change");
        assert!(!r.core.refused, "the recovery ends it");
        assert!(r.core.shown.is_empty());
    }

    struct Rig {
        core: Core,
        rx: mpsc::Receiver<Job>,
        usb: Arc<Fake>,
        ble: Arc<Fake>,
        opened: Arc<AtomicU32>,
        changed: Arc<Mutex<Option<Changed>>>,
        told: Arc<AtomicU32>,
        /// Windows lists the Bluetooth LampArray (the opener finds it, the scan names it).
        ble_listed: Arc<AtomicBool>,
        /// The keyboard `find` reports (the device layer's, once discovery is done).
        found: Arc<Mutex<Option<(u16, u16)>>>,
        /// Redraws after a recovered silent loss.
        redrawn: Arc<AtomicU32>,
        display_off: Arc<AtomicBool>,
        /// Scene repaints after the dark.
        repainted: Arc<AtomicU32>,
        /// The lines said for a dark edge with nothing to draw.
        undriven: Arc<Mutex<Vec<String>>>,
    }

    fn rig() -> Rig {
        let (usb, ble) = (Arc::new(Fake::default()), Arc::new(Fake::default()));
        let opened = Arc::new(AtomicU32::new(0));
        let changed = Arc::new(Mutex::new(None));
        let told = Arc::new(AtomicU32::new(0));
        let ble_listed = Arc::new(AtomicBool::new(true));
        let found = Arc::new(Mutex::new(None));
        let redrawn = Arc::new(AtomicU32::new(0));
        let display_off = Arc::new(AtomicBool::new(false));
        let undriven = Arc::new(Mutex::new(Vec::new()));
        let repainted = Arc::new(AtomicU32::new(0));
        let (tx, rx) = mpsc::channel();
        let t = told.clone();
        let l = ble_listed.clone();
        let core = Core {
            opener: Box::new(FakeOpener {
                usb: usb.clone(),
                ble: ble.clone(),
                opened: opened.clone(),
                changed: changed.clone(),
                ble_listed: ble_listed.clone(),
            }),
            keyboard: None,
            held: Vec::new(),
            listed: Box::new(move |vid, pid| {
                let ours = (vid, pid) == CORNE;
                (ours, ours && l.load(Ordering::SeqCst))
            }),
            find: {
                let f = found.clone();
                Box::new(move || *f.lock().unwrap())
            },
            tx,
            holds: Holds::default(),
            paused: false,
            notify: Arc::new(move || {
                t.fetch_add(1, Ordering::SeqCst);
            }),
            last: None,
            shown: Vec::new(),
            refused: false,
            waiting: false,
            told_ble: false,
            loss: crate::foxglove::lamp_loss::Tracker::new(Default::default()),
            front: None,
            redraw: {
                let d = redrawn.clone();
                Arc::new(move || {
                    d.fetch_add(1, Ordering::SeqCst);
                })
            },
            repaint: {
                let n = repainted.clone();
                Box::new(move || {
                    n.fetch_add(1, Ordering::SeqCst);
                })
            },
            dark: {
                let off = display_off.clone();
                Box::new(move || off.load(Ordering::SeqCst))
            },
            undriven: {
                let said = undriven.clone();
                Box::new(move |line| said.lock().unwrap().push(line.to_string()))
            },
        };
        Rig {
            display_off,
            repainted,
            undriven,
            redrawn,
            core,
            rx,
            usb,
            ble,
            opened,
            changed,
            told,
            ble_listed,
            found,
        }
    }

    impl Rig {
        /// Windows' AvailabilityChanged, as the device's handler sends it.
        fn windows_says(&mut self, usb: bool, ble: bool) {
            self.usb.available.store(usb, Ordering::SeqCst);
            self.ble.available.store(ble, Ordering::SeqCst);
            (self.changed.lock().unwrap().as_ref().unwrap())();
            let jobs: Vec<Job> = self.rx.try_iter().collect();
            self.core.handle(jobs);
        }
    }

    const CORNE: (u16, u16) = (0x1d50, 0x615e);

    /// Both held and Foxglove's, then Windows takes BLE without an AvailabilityChanged.
    fn silently_lost() -> Rig {
        let mut r = rig();
        r.usb.available.store(true, Ordering::SeqCst);
        r.ble.available.store(true, Ordering::SeqCst);
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        r.ble.available.store(false, Ordering::SeqCst);
        r
    }

    #[test]
    fn a_silent_loss_found_on_unlock_is_re_taken_and_redrawn_once() {
        use crate::foxglove::lamp_loss::Trigger;
        let mut r = silently_lost();
        r.ble.back_on_open.store(true, Ordering::SeqCst);
        let ble_drops = r.ble.dropped.load(Ordering::SeqCst);
        r.core.handle(vec![Job::Check(Trigger::Unlock)]);
        assert_eq!(r.core.loss.counts.losses, 1);
        assert_eq!(r.core.loss.counts.recoveries, 1);
        assert_eq!(
            r.ble.dropped.load(Ordering::SeqCst),
            ble_drops + 1,
            "BLE let go"
        );
        assert_eq!(r.opened.load(Ordering::SeqCst), 2, "and held again");
        // USB stays held: the open's second handle on it is dropped, the held one kept.
        assert_eq!(r.core.held.iter().filter(|h| !h.ble).count(), 1);
        assert_eq!(r.core.holds.usb, Some(true));
        assert_eq!(r.redrawn.load(Ordering::SeqCst), 1);
        assert_eq!(r.core.holds.ble, Some(true));
        assert_eq!(
            r.usb.writes.load(Ordering::SeqCst) + r.ble.writes.load(Ordering::SeqCst),
            0,
            "a hold is never written"
        );
    }

    #[test]
    fn a_controller_windows_ranks_first_keeps_the_lamps_after_one_re_take() {
        use crate::foxglove::lamp_loss::Trigger;
        let mut r = silently_lost();
        r.core.handle(vec![Job::Front(Some("game.exe".into()))]);
        assert_eq!(r.core.loss.counts.losses, 1);
        assert_eq!(r.core.loss.counts.left, 1);
        assert_eq!(r.core.loss.counts.front.as_deref(), Some("game.exe"));
        assert_eq!(r.redrawn.load(Ordering::SeqCst), 0);
        assert_eq!(r.opened.load(Ordering::SeqCst), 2);
        // Later events neither count it again nor re-take it.
        r.core.handle(vec![Job::Check(Trigger::DisplayOn)]);
        r.core.handle(vec![Job::Check(Trigger::Device)]);
        assert_eq!(r.opened.load(Ordering::SeqCst), 2, "not fought");
        assert_eq!(r.core.loss.counts.losses, 1);
        // Windows gives it back (its event): the loss is over.
        r.windows_says(true, true);
        assert_eq!(r.core.loss.counts.lost_now, 0);
    }

    #[test]
    fn an_availability_event_is_not_a_silent_loss() {
        use crate::foxglove::lamp_loss::Trigger;
        let mut r = silently_lost();
        r.core
            .handle(vec![Job::Changed, Job::Check(Trigger::Unlock)]);
        r.core.handle(vec![Job::Check(Trigger::Unlock)]);
        assert_eq!(r.core.loss.counts.losses, 0);
        assert_eq!(r.opened.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_same_app_in_front_again_is_no_check_and_pause_checks_nothing() {
        let mut r = silently_lost();
        r.core.front = Some("game.exe".into());
        r.core.handle(vec![Job::Front(Some("game.exe".into()))]);
        assert_eq!(r.core.loss.counts.losses, 0, "no change in front, no read");
        r.core.handle(vec![Job::Paused(true)]);
        r.core.handle(vec![Job::Check(
            crate::foxglove::lamp_loss::Trigger::Unlock,
        )]);
        assert_eq!(r.core.loss.counts.losses, 0, "paused: nothing held");
    }

    #[test]
    fn unlock_and_display_on_check_lock_and_off_do_not() {
        use super::super::away::Change;
        use crate::foxglove::lamp_loss::Trigger;
        assert_eq!(check_for(Change::Unlocked), Some(Trigger::Unlock));
        assert_eq!(check_for(Change::DisplayOn), Some(Trigger::DisplayOn));
        assert_eq!(check_for(Change::Locked), None);
        assert_eq!(check_for(Change::DisplayOff), None);
    }

    #[test]
    fn both_transports_are_held_and_never_written() {
        let mut r = rig();
        r.usb.available.store(true, Ordering::SeqCst);
        r.ble.available.store(true, Ordering::SeqCst);
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        assert_eq!(
            r.core.holds,
            Holds {
                usb: Some(true),
                ble: Some(true)
            }
        );
        assert!(r.core.holds.ours(Owner::LampArrayUsb) && r.core.holds.ours(Owner::LampArrayBle));
        assert!(!r.core.holds.ours(Owner::HostLink));
        // The same keyboard again (a reconnect's event) doesn't reopen them.
        r.core
            .handle(vec![Job::Keyboard(Some(CORNE)), Job::Changed]);
        assert_eq!(r.opened.load(Ordering::SeqCst), 1);
        assert_eq!(
            r.usb.writes.load(Ordering::SeqCst) + r.ble.writes.load(Ordering::SeqCst),
            0
        );
    }

    /// Writes so far, USB and Bluetooth.
    fn writes(r: &Rig) -> (u32, u32) {
        (
            r.usb.writes.load(Ordering::SeqCst),
            r.ble.writes.load(Ordering::SeqCst),
        )
    }

    #[test]
    fn display_off_draws_black_and_display_on_or_lock_writes_nothing() {
        let mut r = rig();
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        r.windows_says(true, true);
        // Lock's check, and any event with the display on.
        r.core.handle(vec![
            Job::Check(crate::foxglove::lamp_loss::Trigger::Unlock),
            Job::Display,
        ]);
        assert_eq!(writes(&r), (0, 0));
        r.display_off.store(true, Ordering::SeqCst);
        r.core.handle(vec![Job::Dark(true)]);
        assert_eq!(writes(&r), (1, 1));
        assert!(
            r.undriven.lock().unwrap().is_empty(),
            "there was one to draw"
        );
        assert_eq!(*r.usb.frame.lock().unwrap(), [[0, 0, 0]]);
        assert_eq!(*r.ble.frame.lock().unwrap(), [[0, 0, 0]]);
        // A scene's or the card's last write landed after: black again.
        r.core.handle(vec![Job::Display]);
        assert_eq!(writes(&r), (2, 2));
        assert_eq!(r.usb.dropped.load(Ordering::SeqCst), 0, "still held");
        r.display_off.store(false, Ordering::SeqCst);
        r.core.handle(vec![Job::Dark(false)]);
        assert_eq!(writes(&r), (2, 2), "what draws puts the colours back");
        assert_eq!(r.repainted.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_dark_edge_with_nothing_to_draw_is_said_once_per_edge() {
        let mut r = rig();
        r.display_off.store(true, Ordering::SeqCst);
        // No keyboard yet.
        r.core.handle(vec![Job::Dark(true)]);
        // What follows in the same dark says nothing more.
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        r.core.handle(vec![Job::Display, Job::Changed]);
        assert_eq!(r.undriven.lock().unwrap().len(), 1);
        assert!(r.undriven.lock().unwrap()[0].ends_with("(none held)"));
        r.display_off.store(false, Ordering::SeqCst);
        r.core.handle(vec![Job::Dark(false)]);
        // Held, but another app's.
        r.display_off.store(true, Ordering::SeqCst);
        r.core.handle(vec![Job::Dark(true)]);
        r.core.handle(vec![Job::Display]);
        assert_eq!(r.undriven.lock().unwrap().len(), 2);
        assert!(r.undriven.lock().unwrap()[1].contains("2 held"));
        assert_eq!(writes(&r), (0, 0));
        // Off and on again before the holder got to it: nothing to say.
        r.display_off.store(false, Ordering::SeqCst);
        r.core.handle(vec![Job::Dark(true), Job::Dark(false)]);
        assert_eq!(r.undriven.lock().unwrap().len(), 2);
    }

    /// The rig on a tracker of its own, wired as [`start`] wires it, beside a listener that
    /// answers a suspend as the PC lights do. The holder's queue is read only by
    /// [`take_jobs`].
    fn tracked(r: &mut Rig) -> (Arc<Tracker>, mpsc::Receiver<Job>) {
        let tracker = Arc::new(Tracker::new());
        let (tx, rx) = mpsc::channel();
        tracker.subscribe(move |light| {
            let _ = tx.send(job_for_light(&light));
        });
        tracker.subscribe(|light| {
            if let Light::Asleep(ask) = light {
                ask.finish();
            }
        });
        let (t, off) = (tracker.clone(), r.display_off.clone());
        r.core.dark = Box::new(move || t.asleep() || off.load(Ordering::SeqCst));
        (tracker, rx)
    }

    fn take_jobs(r: &mut Rig, rx: &mpsc::Receiver<Job>) {
        let jobs: Vec<_> = rx.try_iter().collect();
        assert!(!jobs.is_empty(), "the tracker said something");
        r.core.handle(jobs);
    }

    /// #1568 with #1610: a suspend returns before the holder has looked at its queue; the
    /// holder then draws black. A resume with the display on is back with no display edge:
    /// nothing is written here and the scene is sent again.
    #[test]
    fn a_sleep_draws_black_without_holding_up_the_suspend() {
        let mut r = rig();
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        r.windows_says(true, true);
        let (tracker, rx) = tracked(&mut r);
        let started = std::time::Instant::now();
        tracker.suspend(SLEEP_WAIT).expect("asked");
        assert!(
            started.elapsed() < SLEEP_WAIT,
            "nothing waits for the holder"
        );
        assert_eq!(writes(&r), (0, 0));
        take_jobs(&mut r, &rx);
        assert_eq!(writes(&r), (1, 1));
        assert_eq!(*r.usb.frame.lock().unwrap(), [[0, 0, 0]]);
        assert_eq!(*r.ble.frame.lock().unwrap(), [[0, 0, 0]]);
        assert_eq!(r.repainted.load(Ordering::SeqCst), 0);
        tracker.resume(|| false);
        take_jobs(&mut r, &rx);
        assert_eq!(writes(&r), (1, 1), "what draws puts the colours back");
        assert_eq!(r.repainted.load(Ordering::SeqCst), 1);
        assert_eq!(r.usb.dropped.load(Ordering::SeqCst), 0, "still held");
    }

    /// A resume with the display off stays dark and draws black again; the display coming on
    /// ends it, also when it is the only sign of the resume.
    #[test]
    fn a_resume_with_the_display_off_stays_black_until_the_display_is_on() {
        let mut r = rig();
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        r.windows_says(true, true);
        let (tracker, rx) = tracked(&mut r);
        r.display_off.store(true, Ordering::SeqCst);
        tracker.display(true);
        take_jobs(&mut r, &rx);
        tracker.suspend(SLEEP_WAIT).expect("asked");
        take_jobs(&mut r, &rx);
        assert_eq!(writes(&r), (2, 2));
        tracker.resume(|| true);
        take_jobs(&mut r, &rx);
        assert_eq!(writes(&r), (3, 3));
        assert_eq!(r.repainted.load(Ordering::SeqCst), 0);
        tracker.suspend(SLEEP_WAIT).expect("asked");
        take_jobs(&mut r, &rx);
        r.display_off.store(false, Ordering::SeqCst);
        tracker.display(false);
        take_jobs(&mut r, &rx);
        assert_eq!(writes(&r), (4, 4));
        assert_eq!(r.repainted.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_restart_while_the_display_is_off_takes_the_holds_and_draws_black() {
        let mut r = rig();
        r.display_off.store(true, Ordering::SeqCst);
        r.usb.available.store(true, Ordering::SeqCst);
        // No display event: the first open is enough.
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        assert_eq!(writes(&r), (1, 0), "only where Windows lets Foxglove drive");
        assert_eq!(*r.usb.frame.lock().unwrap(), [[0, 0, 0]]);
    }

    #[test]
    fn another_apps_lamps_are_left_alone_until_windows_gives_them_back() {
        let mut r = rig();
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        r.display_off.store(true, Ordering::SeqCst);
        r.core.handle(vec![Job::Dark(true)]);
        assert_eq!(writes(&r), (0, 0));
        r.windows_says(true, false); // AvailabilityChanged
        assert_eq!(writes(&r), (1, 0));
    }

    #[test]
    fn a_paused_foxglove_holds_nothing_to_draw_black() {
        let mut r = rig();
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        r.windows_says(true, true);
        r.core.handle(vec![Job::Paused(true)]);
        r.display_off.store(true, Ordering::SeqCst);
        r.core.handle(vec![Job::Dark(true)]);
        assert_eq!(writes(&r), (0, 0));
        assert!(r.undriven.lock().unwrap()[0].ends_with("(Foxglove is paused)"));
    }

    /// Windows ranks another controller above Foxglove for the BLE device: that one isn't ours,
    /// and each change is passed on once.
    #[test]
    fn availability_follows_windows_per_transport() {
        let mut r = rig();
        r.usb.available.store(true, Ordering::SeqCst);
        r.ble.available.store(true, Ordering::SeqCst);
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        let told = r.told.load(Ordering::SeqCst);
        r.windows_says(true, false);
        assert_eq!(r.core.holds.ble, Some(false));
        assert!(
            !r.core.holds.ours(Owner::LampArrayBle),
            "another controller has BLE"
        );
        assert!(r.core.holds.ours(Owner::LampArrayUsb));
        assert_eq!(r.told.load(Ordering::SeqCst), told + 1);
        r.windows_says(true, false);
        assert_eq!(
            r.told.load(Ordering::SeqCst),
            told + 1,
            "no change, no news"
        );
        r.windows_says(true, true);
        assert!(r.core.holds.ours(Owner::LampArrayBle));
    }

    #[test]
    fn a_device_change_reopens_and_stop_lets_go() {
        let mut r = rig();
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        r.core.handle(vec![Job::Devices]);
        assert_eq!(r.opened.load(Ordering::SeqCst), 2);
        assert_eq!(
            r.usb.dropped.load(Ordering::SeqCst),
            1,
            "the old one let go"
        );
        // Another keyboard (no LampArray): nothing held.
        r.core.handle(vec![Job::Keyboard(Some((0xfeed, 0x0001)))]);
        assert_eq!(r.core.holds, Holds::default());
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        assert!(!r.core.handle(vec![Job::Stop]));
        assert_eq!(r.usb.dropped.load(Ordering::SeqCst), 3);
        assert_eq!(r.ble.dropped.load(Ordering::SeqCst), 3);
        assert_eq!(r.core.holds, Holds::default());
    }

    /// The Hub's pick (11/07): pause is hands off, so the holds go as a scene's do, and come back
    /// on resume; while paused a reconnect or device change opens nothing.
    #[test]
    fn pause_lets_the_holds_go_and_resume_takes_them_again() {
        let mut r = rig();
        r.usb.available.store(true, Ordering::SeqCst);
        r.ble.available.store(true, Ordering::SeqCst);
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        let told = r.told.load(Ordering::SeqCst);
        r.core.handle(vec![Job::Paused(true)]);
        assert_eq!(r.core.holds, Holds::default(), "paused: nothing held");
        assert_eq!(r.usb.dropped.load(Ordering::SeqCst), 1);
        assert_eq!(r.ble.dropped.load(Ordering::SeqCst), 1);
        assert_eq!(
            r.told.load(Ordering::SeqCst),
            told + 1,
            "the owner line hears"
        );
        r.core.handle(vec![
            Job::Devices,
            Job::Keyboard(Some(CORNE)),
            Job::Paused(true),
        ]);
        assert_eq!(
            r.opened.load(Ordering::SeqCst),
            1,
            "nothing opened while paused"
        );
        r.core.handle(vec![Job::Paused(false)]);
        assert_eq!(r.opened.load(Ordering::SeqCst), 2);
        assert!(r.core.holds.ours(Owner::LampArrayUsb) && r.core.holds.ours(Owner::LampArrayBle));
        assert_eq!(
            r.usb.writes.load(Ordering::SeqCst) + r.ble.writes.load(Ordering::SeqCst),
            0
        );
    }

    /// The diagnosis' case (11/07): the first open finds only USB (Windows publishes the
    /// Bluetooth LampArray later); the watch's arrival opens BLE and keeps the USB hold as it is.
    #[test]
    fn a_lamp_array_that_appears_later_is_held_too() {
        let mut r = rig();
        r.usb.available.store(true, Ordering::SeqCst);
        r.ble.available.store(true, Ordering::SeqCst);
        r.ble_listed.store(false, Ordering::SeqCst);
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        assert_eq!(r.core.holds.ble, None);
        r.ble_listed.store(true, Ordering::SeqCst);
        r.core.handle(vec![job_for(Watched::Added("ble".into()))]);
        assert_eq!(r.core.holds.ble, Some(true));
        assert_eq!(r.core.holds.usb, Some(true));
        assert_eq!(
            r.usb.dropped.load(Ordering::SeqCst),
            1,
            "only the second USB handle closed: the first stays held"
        );
        assert_eq!(r.core.held.len(), 2);
        // It goes: let go of it alone, then hold it again when it comes back.
        r.ble_listed.store(false, Ordering::SeqCst);
        r.core.handle(vec![job_for(Watched::Removed("ble".into()))]);
        assert_eq!(r.core.holds.ble, None);
        assert_eq!(r.core.holds.usb, Some(true));
        assert_eq!(r.ble.dropped.load(Ordering::SeqCst), 1);
        assert_eq!(
            r.usb.writes.load(Ordering::SeqCst) + r.ble.writes.load(Ordering::SeqCst),
            0
        );
    }

    /// A connect of the same keyboard reopens only when Windows lists a transport not held.
    #[test]
    fn the_same_keyboard_again_opens_a_listed_transport_not_held() {
        let mut r = rig();
        r.ble_listed.store(false, Ordering::SeqCst);
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        assert_eq!(r.opened.load(Ordering::SeqCst), 1);
        // Nothing new listed: no open.
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        assert_eq!(r.opened.load(Ordering::SeqCst), 1);
        assert_eq!(r.core.missing(), (false, false));
        // The scan now lists BLE: the same keyboard's event opens it.
        r.ble_listed.store(true, Ordering::SeqCst);
        assert_eq!(r.core.missing(), (false, true));
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        assert_eq!(r.opened.load(Ordering::SeqCst), 2);
        assert!(r.core.holds.ble.is_some());
        assert_eq!(r.core.missing(), (false, false));
        // Paused: nothing is missing, nothing opens.
        r.core.handle(vec![Job::Paused(true)]);
        assert_eq!(r.core.missing(), (false, false));
    }

    /// The 11/07 bug (chain-6211): the keyboard's Connected reached the holder while discovery
    /// still held the device, so the non-blocking look found none, and every later open (the
    /// watch's listing, a device scan) skipped without a word. Now the bus event's own ids name
    /// the keyboard.
    #[test]
    fn the_connect_event_names_the_keyboard_by_its_own_ids() {
        use foxglove_devices::{BackendId, DeviceEvent, DeviceId, Event};
        let event = |backend: &str, event| Event {
            device: DeviceId::new(BackendId(backend.into()), 0x1d50, 0x615e, None, "1d50:615e"),
            event,
        };
        let job = job_for_event(&event("zmk", DeviceEvent::Connected));
        assert!(matches!(job, Some(Job::Keyboard(Some(CORNE)))));
        assert!(job_for_event(&event("openrgb", DeviceEvent::Connected)).is_none());
        let gone = DeviceEvent::Disconnected {
            reason: "unplugged".into(),
        };
        assert!(job_for_event(&event("zmk", gone)).is_none());
        // Driven through the holder: both transports held at once.
        let mut r = rig();
        r.usb.available.store(true, Ordering::SeqCst);
        r.ble.available.store(true, Ordering::SeqCst);
        r.core.handle(vec![
            job_for_event(&event("zmk", DeviceEvent::Connected)).unwrap()
        ]);
        assert!(r.core.holds.ours(Owner::LampArrayUsb) && r.core.holds.ours(Owner::LampArrayBle));
    }

    /// An open that comes before any keyboard event (the watch's first listing) asks for the
    /// keyboard instead of skipping; with none yet it waits (logged once, not as a miss), and
    /// the keyboard then opens both.
    #[test]
    fn an_open_before_the_keyboard_event_finds_it_or_waits() {
        let mut r = rig();
        r.core.handle(vec![job_for(Watched::Enumerated)]);
        assert_eq!(r.opened.load(Ordering::SeqCst), 0);
        let last = r.core.last.clone().unwrap();
        assert!(
            last.contains("waiting for the host-link keyboard"),
            "{last}"
        );
        assert!(!last.contains("none opened"), "not a miss: {last}");
        // The Lights worker's scan before discovery: no second line.
        r.core.last = None;
        r.core.handle(vec![Job::Devices]);
        assert_eq!(r.core.last, None, "said once per wait");
        // Discovery done: the next listing finds it without a keyboard event.
        *r.found.lock().unwrap() = Some(CORNE);
        r.core.handle(vec![job_for(Watched::Added("ble".into()))]);
        assert_eq!(r.opened.load(Ordering::SeqCst), 1);
        assert!(r.core.holds.usb.is_some() && r.core.holds.ble.is_some());
        let last = r.core.last.clone().unwrap();
        assert!(
            last.contains("USB held, BLE held") && last.contains("1d50:615e wanted"),
            "{last}"
        );
        assert!(last.contains("3 LampArrays listed, 1 skipped"), "{last}");
        // Paused: the open says why nothing was opened.
        r.core.handle(vec![Job::Paused(true)]);
        assert!(r.core.last.clone().unwrap().contains("Foxglove is paused"));
    }

    /// The 11/09 start (chain-dade): the watch's listing and the Lights scan ran before the
    /// keyboard's connect; the connect then held both, with no miss logged on the way.
    #[test]
    fn startup_opens_before_the_connect_end_with_both_held() {
        let mut r = rig();
        r.usb.available.store(true, Ordering::SeqCst);
        r.ble.available.store(true, Ordering::SeqCst);
        r.core.handle(vec![job_for(Watched::Enumerated)]);
        r.core.handle(vec![Job::Devices]);
        assert_eq!(r.core.holds, Holds::default());
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        assert!(r.core.holds.ours(Owner::LampArrayUsb) && r.core.holds.ours(Owner::LampArrayBle));
        assert_eq!(r.opened.load(Ordering::SeqCst), 1);
        assert!(!r.core.waiting);
        assert!(r.core.last.clone().unwrap().contains("USB held, BLE held"));
    }

    #[test]
    fn the_log_words_say_held_missed_or_not_listed() {
        assert_eq!(claim_words(true, true), "held");
        assert!(claim_words(false, true).starts_with("MISSED"));
        assert_eq!(claim_words(false, false), "not listed");
        let arr = |key: &str, ble| foxglove_devices::pc_lighting::KeyboardLampArray {
            key: key.into(),
            name: "Corne".into(),
            vid: 0x1d50,
            pid: 0x615e,
            bluetooth: ble,
        };
        assert_eq!(
            listed_in(&[arr("1d50:615e", false)], 0x1d50, 0x615e),
            (true, false)
        );
        assert_eq!(
            listed_in(&[arr("a", false), arr("b", true)], 0x1d50, 0x615e),
            (true, true)
        );
        assert_eq!(listed_in(&[arr("b", true)], 0xfeed, 1), (false, false));
    }

    #[test]
    fn the_keyboard_is_drawn_only_on_its_links_transport() {
        assert_eq!(
            draw_filter(CORNE, Some(CORNE), None, Some("USB")),
            Some(false)
        );
        assert_eq!(
            draw_filter(CORNE, Some(CORNE), None, Some("BLE")),
            Some(true)
        );
        assert_eq!(
            draw_filter(CORNE, Some(CORNE), None, None),
            None,
            "unknown: every one"
        );
        assert_eq!(
            draw_filter((0x046d, 0xc08b), Some(CORNE), None, Some("USB")),
            None,
            "a mouse: every matching device"
        );
        assert_eq!(draw_filter(CORNE, None, None, Some("USB")), None);
        // The host link's owners leave it to the link's transport.
        assert_eq!(
            draw_filter(CORNE, Some(CORNE), Some(Owner::HostLink), Some("BLE")),
            Some(true)
        );
    }

    /// 11/09: the link on USB, both held, Bluetooth's autonomous mode off last: the keyboard
    /// shows Bluetooth's LampArray, so that is the one drawn.
    #[test]
    fn the_keyboard_is_drawn_on_the_transport_that_has_its_lights() {
        assert_eq!(
            draw_filter(CORNE, Some(CORNE), Some(Owner::LampArrayBle), Some("USB")),
            Some(true)
        );
        assert_eq!(
            draw_filter(CORNE, Some(CORNE), Some(Owner::LampArrayUsb), Some("BLE")),
            Some(false)
        );
        assert_eq!(
            draw_filter(CORNE, Some(CORNE), Some(Owner::LampArrayUsb), None),
            Some(false)
        );
        assert_eq!(
            draw_filter(
                (0x046d, 0xc08b),
                Some(CORNE),
                Some(Owner::LampArrayBle),
                Some("USB")
            ),
            None,
            "another device: every matching one"
        );
    }

    /// Bluetooth having the lights counts only while Foxglove holds USB with Windows' leave.
    #[test]
    fn bluetooth_with_the_cable_in_needs_usb_ours_and_the_ble_owner() {
        assert!(ble_with_cable_in(Some(Owner::LampArrayBle), true));
        assert!(
            !ble_with_cable_in(Some(Owner::LampArrayBle), false),
            "cable out"
        );
        assert!(
            !ble_with_cable_in(Some(Owner::LampArrayUsb), true),
            "USB has them"
        );
        assert!(!ble_with_cable_in(Some(Owner::HostLink), true));
        assert!(!ble_with_cable_in(None, true));
    }

    /// 11/09: #902's USB re-claim (let USB go, hold it again) never moved the owner on the real
    /// PC, twice: Windows turns autonomous mode off once per take-over, not per hold. The firmware
    /// now prefers USB itself; the holder only logs Bluetooth having the lights with the cable in,
    /// once per connect, and never lets USB go or reopens for it.
    #[test]
    fn bluetooth_taking_the_lights_with_the_cable_in_is_logged_not_reclaimed() {
        let mut r = rig();
        r.usb.available.store(true, Ordering::SeqCst);
        r.ble.available.store(true, Ordering::SeqCst);
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        let opens = r.opened.load(Ordering::SeqCst);
        r.core.handle(vec![Job::Owner(Some(Owner::LampArrayBle))]);
        assert!(r.core.told_ble, "said once");
        assert_eq!(r.usb.dropped.load(Ordering::SeqCst), 0, "USB kept");
        assert_eq!(r.opened.load(Ordering::SeqCst), opens, "nothing reopened");
        assert!(r.core.has(false) && r.core.has(true));
        assert_eq!(r.usb.writes.load(Ordering::SeqCst), 0, "never written");
        // USB has them, then Bluetooth again in the same connect: still nothing reopened.
        r.core.handle(vec![Job::Owner(Some(Owner::LampArrayUsb))]);
        r.core.handle(vec![Job::Owner(Some(Owner::LampArrayBle))]);
        assert_eq!(r.opened.load(Ordering::SeqCst), opens);
        assert_eq!(r.usb.dropped.load(Ordering::SeqCst), 0);
        // A reconnect re-arms the line.
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        assert!(!r.core.told_ble);
        r.core.handle(vec![Job::Owner(Some(Owner::LampArrayBle))]);
        assert!(r.core.told_ble);
    }

    /// Cable out (Bluetooth only): Bluetooth having the lights is right, nothing said or
    /// reopened. Nor while Windows ranks another controller first for USB.
    #[test]
    fn bluetooth_with_the_cable_out_or_usb_not_ours_is_left() {
        let mut r = rig();
        r.usb.available.store(true, Ordering::SeqCst);
        r.ble.available.store(true, Ordering::SeqCst);
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        r.core.handle(vec![Job::Gone("usb".into())]);
        r.core.held.retain(|h| h.ble);
        let opens = r.opened.load(Ordering::SeqCst);
        r.core.handle(vec![Job::Owner(Some(Owner::LampArrayBle))]);
        assert_eq!(
            r.opened.load(Ordering::SeqCst),
            opens,
            "detached: Bluetooth stays"
        );
        assert!(!r.core.told_ble);

        let mut r = rig();
        r.ble.available.store(true, Ordering::SeqCst);
        r.core.handle(vec![Job::Keyboard(Some(CORNE))]);
        let opens = r.opened.load(Ordering::SeqCst);
        r.core.handle(vec![Job::Owner(Some(Owner::LampArrayBle))]);
        assert_eq!(
            r.opened.load(Ordering::SeqCst),
            opens,
            "USB not Foxglove's to drive"
        );
        assert!(!r.core.told_ble);
    }

    /// The steps of one change: the owner byte and the host link now, the transport drawn
    /// before; the transport drawn now and whether the scene reopens.
    fn step(last: Option<bool>, owner: Option<Owner>, link: &str) -> (Option<bool>, bool) {
        let now = draw_filter(CORNE, Some(CORNE), owner, Some(link));
        (now, draw_moved(Some(last), now))
    }

    #[test]
    fn a_move_of_the_drawing_transport_reopens_and_nothing_else_does() {
        assert!(draw_moved(None, Some(false)), "first followed: reopen");
        assert!(draw_moved(Some(Some(false)), Some(true)));
        assert!(draw_moved(Some(Some(true)), Some(false)));
        assert!(draw_moved(Some(None), Some(true)));
        assert!(!draw_moved(Some(Some(true)), Some(true)));
        // 11/09: the owner moved from the USB LampArray to the Bluetooth one, link on USB.
        assert_eq!(
            step(Some(false), Some(Owner::LampArrayBle), "USB"),
            (Some(true), true)
        );
    }

    /// The cable out (Bluetooth only), then back in, with the USB LampArray having the lights:
    /// the scene follows each move and stays put when nothing moved.
    #[test]
    fn the_cable_out_and_back_in_follows_the_keyboard_each_way() {
        use Owner::*;
        // Drawn on USB, which has the lights.
        let (t, _) = step(Some(false), Some(LampArrayUsb), "USB");
        assert_eq!(t, Some(false));
        // Cable out: the keyboard connects again over Bluetooth, its owner forgotten.
        let (t, moved) = step(t, None, "BLE");
        assert_eq!(
            (t, moved),
            (Some(true), true),
            "detached: Bluetooth, in full"
        );
        // Foxglove's Bluetooth hold takes the lights: same transport, nothing to reopen.
        let (t, moved) = step(t, Some(LampArrayBle), "BLE");
        assert_eq!((t, moved), (Some(true), false));
        // Cable back in: the link goes to USB, the owner forgotten until the keyboard says.
        let (t, moved) = step(t, None, "USB");
        assert_eq!((t, moved), (Some(false), true), "attached: USB, in full");
        // The keyboard says Bluetooth still has them: back there, in full.
        let (t, moved) = step(t, Some(LampArrayBle), "USB");
        assert_eq!((t, moved), (Some(true), true));
        // Then the USB hold turns autonomous mode off: USB, in full.
        let (t, moved) = step(t, Some(LampArrayUsb), "USB");
        assert_eq!((t, moved), (Some(false), true));
    }

    /// The cable out while the Bluetooth LampArray already had the lights (the 11/09 state):
    /// nothing moves, so the scene keeps drawing where it does.
    #[test]
    fn the_cable_out_with_bluetooth_drawing_already_keeps_it() {
        let (t, _) = step(Some(false), Some(Owner::LampArrayBle), "USB");
        assert_eq!(step(t, None, "BLE"), (Some(true), false));
        assert_eq!(
            step(Some(true), Some(Owner::HostLink), "BLE"),
            (Some(true), false)
        );
    }
}
