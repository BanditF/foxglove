//! When the PC's lights are dark (#1610): one tracker of the reasons, which every consumer
//! asks and subscribes to ([`super::pc_lights`], and [`super::lamp_hold`] for the keyboard's
//! LampArrays, #1568), and [`Veiled`], the device handle that keeps what a board showed
//! while it is dark.
//!
//! There are two reasons, the display being off and the PC asleep, and the lights come back
//! only when neither holds. A resume, a display coming on or an unlock each end the sleep: all
//! three say the PC is awake, so one missed resume doesn't leave the lights dark. A lock alone
//! is no reason. Quitting while dark writes the boards back
//! ([`super::pc_lights::hand_back`]). It all runs on [`super::away`]'s display edges and on
//! Windows' suspend and resume notification: no poll, and the one timed wait is the suspend
//! callback's ([`SLEEP_WAIT`]). Where Windows sends no signal, nothing here happens; each one
//! heard is logged, so a run on real hardware shows which arrived.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use foxglove_devices::pc_lighting::{LampAccess, LightingDevice, OnboardEffect, WHITE};
use foxglove_devices::{Result, Rgb};

use super::away::{self, Change};

/// The most the suspend callback holds sleep back for the dark.
pub const SLEEP_WAIT: Duration = Duration::from_millis(1500);

/// Whether `change` turns the lights dark (`true`), back (`false`), or neither.
pub fn edge(change: Change) -> Option<bool> {
    match change {
        Change::DisplayOff => Some(true),
        Change::DisplayOn => Some(false),
        Change::Locked | Change::Unlocked => None,
    }
}

/// What the tracker tells a consumer.
#[derive(Clone, Debug)]
pub enum Light {
    /// The display is off, the PC awake.
    Dark,
    /// The PC is going to sleep: go dark within the ask's time.
    Asleep(SleepAsk),
    /// Neither reason holds.
    Back,
}

/// One suspend's request for the dark: until when it may be worked on, and how far it got.
/// Equal only to its own clones.
#[derive(Clone, Debug)]
pub struct SleepAsk(Arc<Ask>);

impl PartialEq for SleepAsk {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Debug)]
struct Ask {
    asked: Instant,
    wait: Duration,
    progress: Mutex<Progress>,
    done: Condvar,
}

#[derive(Debug, Default)]
struct Progress {
    /// The devices not dealt with yet, by name.
    pending: Vec<String>,
    /// Those whose write failed.
    failed: Vec<String>,
    set: usize,
    done: bool,
}

impl SleepAsk {
    pub fn new(wait: Duration) -> Self {
        Self(Arc::new(Ask {
            asked: Instant::now(),
            wait,
            progress: Mutex::default(),
            done: Condvar::new(),
        }))
    }

    fn progress(&self) -> MutexGuard<'_, Progress> {
        self.0.progress.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the time is up: nothing more is written for this suspend.
    pub fn late(&self) -> bool {
        self.0.asked.elapsed() >= self.0.wait
    }

    /// The devices there are to deal with.
    pub fn expect(&self, names: Vec<String>) {
        self.progress().pending = names;
    }

    fn dealt_with(p: &mut Progress, name: &str) {
        if let Some(i) = p.pending.iter().position(|n| n == name) {
            p.pending.remove(i);
        }
    }

    /// This device took the dark.
    pub fn set(&self, name: &str) {
        let mut p = self.progress();
        Self::dealt_with(&mut p, name);
        p.set += 1;
    }

    /// This device is meant to be left as it is.
    pub fn left(&self, name: &str) {
        Self::dealt_with(&mut self.progress(), name);
    }

    /// This device's write failed.
    pub fn failed(&self, name: &str) {
        let mut p = self.progress();
        Self::dealt_with(&mut p, name);
        p.failed.push(name.to_string());
    }

    /// Nothing more comes: the callback may return.
    pub fn finish(&self) {
        self.progress().done = true;
        self.0.done.notify_all();
    }

    /// Waits until [`Self::finish`] or the end of the time, and gives the log line.
    pub fn wait(&self) -> String {
        let left = self.0.wait.saturating_sub(self.0.asked.elapsed());
        let (p, _) = self
            .0
            .done
            .wait_timeout_while(self.progress(), left, |p| !p.done)
            .unwrap_or_else(|e| e.into_inner());
        let missed: Vec<&str> = p
            .failed
            .iter()
            .chain(&p.pending)
            .map(String::as_str)
            .collect();
        let missed = match (missed.is_empty(), p.done) {
            (false, _) => missed.join(", "),
            (true, true) => "none".into(),
            (true, false) => "every device (no answer in time)".into(),
        };
        format!(
            "PC lights: dark for sleep: {} set in {} ms; not reached: {missed}",
            p.set,
            self.0.asked.elapsed().as_millis()
        )
    }
}

type Listener = Box<dyn Fn(Light) + Send>;

/// The reasons, and who hears of them. The app has one ([`subscribe`]); tests make their own.
pub struct Tracker(Mutex<Reasons>);

struct Reasons {
    asleep: bool,
    quitting: bool,
    listeners: Vec<Listener>,
}

impl Reasons {
    fn tell(&self, light: Light) {
        for notify in &self.listeners {
            notify(light.clone());
        }
    }
}

impl Tracker {
    pub const fn new() -> Self {
        Self(Mutex::new(Reasons {
            asleep: false,
            quitting: false,
            listeners: Vec::new(),
        }))
    }

    fn reasons(&self) -> MutexGuard<'_, Reasons> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Calls `notify` at each change, for the tracker's life. It runs on a system thread with
    /// the tracker locked: only enqueue work there.
    pub fn subscribe(&self, notify: impl Fn(Light) + Send + 'static) {
        self.reasons().listeners.push(Box::new(notify));
    }

    pub fn asleep(&self) -> bool {
        self.reasons().asleep
    }

    /// One of [`away`]'s changes: a display edge, or an unlock, which like a resume says the
    /// PC is awake. A lock says nothing.
    pub fn heard(&self, change: Change, display_off: impl FnOnce() -> bool) {
        match (change, edge(change)) {
            (Change::Unlocked, _) => {
                if self.resume(display_off) {
                    eprintln!("Foxglove: PC lights: unlocked while asleep: taken as the resume");
                }
            }
            (_, Some(off)) => self.display(off),
            _ => {}
        }
    }

    /// A display edge. Asleep, "off" says nothing: the resume reads the display then. A display
    /// that comes on ends the sleep, whether or not a resume was heard.
    pub fn display(&self, off: bool) {
        let mut r = self.reasons();
        if off && r.asleep {
            return;
        }
        if std::mem::replace(&mut r.asleep, false) {
            eprintln!("Foxglove: PC lights: the display is on while asleep: taken as the resume");
        }
        r.tell(if off { Light::Dark } else { Light::Back });
    }

    /// The PC is going to sleep: asks for the dark and waits at most `wait` for it. Gives the
    /// log line; `None`, and nothing asked, while quitting or already asleep.
    pub fn suspend(&self, wait: Duration) -> Option<String> {
        let ask = {
            let mut r = self.reasons();
            if r.asleep || r.quitting {
                return None;
            }
            r.asleep = true;
            let ask = SleepAsk::new(wait);
            r.tell(Light::Asleep(ask.clone()));
            ask
        };
        // Unlocked: only the caller waits.
        Some(ask.wait())
    }

    /// The PC resumed. With the display still off the lights stay dark. Whether this ended a
    /// sleep: not when awake already (Windows can say so twice).
    pub fn resume(&self, display_off: impl FnOnce() -> bool) -> bool {
        let mut r = self.reasons();
        let slept = std::mem::replace(&mut r.asleep, false);
        if slept {
            r.tell(if display_off() {
                Light::Dark
            } else {
                Light::Back
            });
        }
        slept
    }

    /// Foxglove is quitting: a suspend from now on asks for nothing.
    pub fn quitting(&self) {
        self.reasons().quitting = true;
    }
}

impl Default for Tracker {
    fn default() -> Self {
        Self::new()
    }
}

static TRACKER: Tracker = Tracker::new();

/// Whether the lights belong dark now. Read it after [`subscribe`], so an edge between the two
/// isn't lost.
pub fn dark() -> bool {
    asleep() || away::display_off()
}

/// Whether the PC is going to sleep, or asleep.
pub fn asleep() -> bool {
    TRACKER.asleep()
}

/// See [`Tracker::quitting`].
pub fn quitting() {
    TRACKER.quitting();
}

/// [`Tracker::subscribe`] on the app's tracker. The first call starts following the display and
/// sleep, for the app's life.
pub fn subscribe(notify: impl Fn(Light) + Send + 'static) {
    TRACKER.subscribe(notify);
    static FOLLOW: std::sync::Once = std::sync::Once::new();
    FOLLOW.call_once(|| {
        std::mem::forget(away::subscribe_changes(|change| {
            if let Some(off) = edge(change) {
                eprintln!(
                    "Foxglove: PC lights: heard that the display is {}",
                    if off { "off" } else { "on" }
                );
            }
            TRACKER.heard(change, away::display_off);
        }));
        follow_sleep();
    });
}

/// Windows' suspend and resume, by callback (as the audio sessions follow a resume): no window,
/// no thread. Never in a test, and off with `FOXGLOVE_DISABLE=away` like the display's edges.
fn follow_sleep() {
    #[cfg(windows)]
    if !cfg!(test) && !super::repaint_trace::disabled("away") {
        sleep::register();
    }
}

#[cfg(windows)]
mod sleep {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Power::{
        PowerRegisterSuspendResumeNotification, DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
    };

    unsafe extern "system" fn on_sleep(
        _context: *const core::ffi::c_void,
        kind: u32,
        _setting: *const core::ffi::c_void,
    ) -> u32 {
        match kind {
            PBT_APMSUSPEND => {
                eprintln!("Foxglove: PC lights: heard that the PC is going to sleep");
                if let Some(line) = super::TRACKER.suspend(super::SLEEP_WAIT) {
                    eprintln!("Foxglove: {line}");
                }
            }
            PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                eprintln!("Foxglove: PC lights: heard that the PC resumed ({kind})");
                super::TRACKER.resume(super::away::display_off);
            }
            _ => {}
        }
        0
    }

    pub fn register() {
        // Process-lifetime registration: the parameters must outlive it, so they're leaked.
        let params = Box::leak(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(on_sleep),
            Context: std::ptr::null_mut(),
        }));
        let mut registration = std::ptr::null_mut();
        // SAFETY: with DEVICE_NOTIFY_CALLBACK the recipient is a pointer to the subscribe
        // parameters, which live for the rest of the process; `registration` is a valid out
        // pointer.
        let result = unsafe {
            PowerRegisterSuspendResumeNotification(
                DEVICE_NOTIFY_CALLBACK,
                HANDLE(std::ptr::from_mut(params).cast()),
                &mut registration,
            )
        };
        if result.is_err() {
            eprintln!("Foxglove: PC lights: can't follow sleep: {result:?}");
        }
    }
}

/// A driven device that can be held dark. While it is, nothing reaches the board: what is
/// written is kept as what it comes back to, so every path that lights a board (a scene, a
/// lease, a calibration, an arrival) updates that and lights nothing. [`Self::colors`] and
/// [`Self::effect`] answer with what was kept, never with the dark.
pub struct Veiled {
    inner: Box<dyn LightingDevice>,
    dark: bool,
    /// The colours standing for the board while it shows the dark instead, until a write puts
    /// them on again.
    kept: Option<Vec<Option<Rgb>>>,
    /// The zones sent the dark that nothing has taken on since.
    darkened: Vec<usize>,
    /// Something was written while the board was held, and hasn't reached it.
    pending: bool,
    /// The effect asked for while dark.
    kept_effect: Option<String>,
}

impl Veiled {
    pub fn new(inner: Box<dyn LightingDevice>) -> Self {
        Self {
            inner,
            dark: false,
            kept: None,
            darkened: Vec::new(),
            pending: false,
            kept_effect: None,
        }
    }

    /// Holds the device: from now on writes are kept, not sent. The board stays as it is until
    /// [`Self::darken`].
    pub fn hold(&mut self) {
        if self.dark {
            return;
        }
        self.kept_effect = self.inner.effect();
        self.kept = Some(self.colors());
        self.dark = true;
    }

    /// Holds the device and sends it its dark colours. What [`Self::colors`] says stays.
    pub fn darken(&mut self, colors: &[(usize, Rgb)]) -> Result<()> {
        self.hold();
        for &(i, _) in colors {
            if !self.darkened.contains(&i) {
                self.darkened.push(i);
            }
        }
        self.inner.set_zones(colors)
    }

    /// Lets writes through again. The kept colours stay until one of them takes.
    pub fn lift(&mut self) {
        self.dark = false;
        self.kept_effect = None;
    }

    /// Whether writes are kept now ([`Self::hold`]), not sent.
    pub fn held(&self) -> bool {
        self.dark
    }

    /// Whether the board was sent the dark and hasn't had its colours or effect back.
    pub fn owed(&self) -> bool {
        !self.darkened.is_empty()
    }

    /// Whether the board still has something coming: [`Self::owed`], or a write that was held
    /// back from it.
    pub fn due(&self) -> bool {
        self.owed() || self.pending
    }

    /// A write took: nothing is outstanding.
    fn settled(&mut self) {
        self.darkened.clear();
        self.pending = false;
    }
}

fn merge(into: &mut [Option<Rgb>], colors: &[(usize, Rgb)]) {
    for &(i, c) in colors {
        if let Some(slot) = into.get_mut(i) {
            *slot = Some(c);
        }
    }
}

impl LightingDevice for Veiled {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn zones(&self) -> Vec<String> {
        self.inner.zones()
    }

    fn colors(&self) -> Vec<Option<Rgb>> {
        match &self.kept {
            Some(kept) => kept.clone(),
            None => self.inner.colors(),
        }
    }

    /// Dark: kept for later. After the dark, the first write puts every kept colour back with
    /// it, and white on a darkened zone with no colour at all: none stays black.
    fn set_zones(&mut self, colors: &[(usize, Rgb)]) -> Result<()> {
        let Some(kept) = self.kept.as_mut() else {
            return self.inner.set_zones(colors);
        };
        if self.dark {
            merge(kept, colors);
            self.kept_effect = None;
            self.pending = true;
            return Ok(());
        }
        let mut all = kept.clone();
        merge(&mut all, colors);
        for &i in &self.darkened {
            if let Some(slot) = all.get_mut(i) {
                slot.get_or_insert(WHITE);
            }
        }
        let all: Vec<_> = all
            .into_iter()
            .enumerate()
            .filter_map(|(i, c)| Some((i, c?)))
            .collect();
        self.inner.set_zones(&all)?;
        self.kept = None;
        self.settled();
        Ok(())
    }

    fn lamp_access(&self) -> Option<LampAccess> {
        self.inner.lamp_access()
    }

    fn effects(&self) -> Vec<OnboardEffect> {
        self.inner.effects()
    }

    fn effect(&self) -> Option<String> {
        if self.dark {
            self.kept_effect.clone()
        } else {
            self.inner.effect()
        }
    }

    /// An effect leaves the colours as they were, so the kept ones stay.
    fn set_effect(&mut self, name: &str, colors: &[(usize, Vec<Rgb>)]) -> Result<()> {
        if self.dark {
            self.kept_effect = Some(name.to_string());
            self.pending = true;
            return Ok(());
        }
        self.inner.set_effect(name, colors)?;
        self.settled();
        Ok(())
    }
}
