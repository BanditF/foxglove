//! Talking to the keyboard's settings and actions off the UI thread, through its device-layer device:
//! the RGB sync switch, both halves' lights, and invoking any action from the keymap. Commands
//! go one at a time ([`super::lights_queue`]). Nothing here needs a window: a caller without one
//! passes no `egui::Context`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use foxglove_devices::{Device, Value};
use foxglove_link::protocol::RgbState;

use super::devices::{describe, device};
pub use super::lights_queue::Kind;
use super::lights_queue::{Offer, Queue};

/// What Foxglove knows about "right half's lights follow the left".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RgbSync {
    /// Not asked yet.
    Unknown,
    Asking,
    /// No keyboard with Foxglove's host link is connected.
    NoKeyboard,
    /// The keyboard's firmware doesn't have the setting (or didn't answer).
    NotSupported,
    Known {
        on: bool,
    },
}

static RGB_SYNC: Mutex<RgbSync> = Mutex::new(RgbSync::Unknown);

pub fn rgb_sync() -> RgbSync {
    *RGB_SYNC.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads the setting (`set` = `None`) or changes it, in the background; `ctx`, when there is
/// one, is asked to repaint when the answer is in.
pub fn ask_rgb_sync(set: Option<bool>, ctx: Option<egui::Context>) {
    // Paused (#404): read it, change nothing.
    let set = set.filter(|_| !super::pause::paused());
    *RGB_SYNC.lock().unwrap_or_else(|e| e.into_inner()) = RgbSync::Asking;
    let _ = super::services::spawn_supervised("keyboard-settings", move || {
        sync_now(device().as_deref(), set);
        repaint(ctx.as_ref());
        tell_listeners();
    });
}

/// Reads the setting (`set` = `None`) or changes it on `d` and reads it back, on the caller's
/// thread: the Lights page's worker and the local API's `lighting.set_sync` (#617) both come
/// here, so every change logs one line (#606). Keeps the answer for the page.
pub fn sync_now(
    d: Option<&foxglove_link::devices::FoxgloveLinkDevice>,
    set: Option<bool>,
) -> RgbSync {
    let state = match d {
        None => RgbSync::NoKeyboard,
        Some(d) => {
            let (state, line) = sync_on(d.settings(), set);
            if let Some(line) = line {
                eprintln!("{line}");
            }
            state
        }
    };
    *RGB_SYNC.lock().unwrap_or_else(|e| e.into_inner()) = state;
    state
}

/// The read or the change, through the keyboard's settings, and the log line for a change:
/// the value before, the one asked for, and what the keyboard reads back.
fn sync_on(
    settings: Option<&dyn foxglove_devices::DevSettings>,
    set: Option<bool>,
) -> (RgbSync, Option<String>) {
    let Some(s) = settings else {
        return (RgbSync::NotSupported, None);
    };
    let read = || match s.get("rgb_sync") {
        Ok(Some(Value::Bool(on))) => Some(on),
        _ => None,
    };
    let known = |v: Option<bool>| v.map_or(RgbSync::NotSupported, |on| RgbSync::Known { on });
    let Some(want) = set else {
        return (known(read()), None);
    };
    let before = read();
    let written = s.set("rgb_sync", Value::Bool(want));
    let after = read();
    let word = |v: Option<bool>| match v {
        Some(true) => "on",
        Some(false) => "off",
        None => "unknown",
    };
    let result = match (&written, after) {
        (Err(e), _) => format!("not written: {}", describe(e)),
        (Ok(()), Some(a)) if a == want => format!("read back {}", word(after)),
        (Ok(()), _) => format!("read back {} (not taken)", word(after)),
    };
    let line = format!(
        "Foxglove: lighting sync (right follows left): {} → {}, {result}",
        word(before),
        word(Some(want))
    );
    (known(after), Some(line))
}

/// The last action invoked from the app and how it went.
static LAST_ACTION: Mutex<Option<(String, String)>> = Mutex::new(None);
/// How the last lighting change that was sent ended.
static LIGHTS_RESULT: Mutex<Option<(String, Outcome)>> = Mutex::new(None);
static QUEUE: Mutex<Queue<Job>> = Mutex::new(Queue::new());

/// The words of a command on its way.
const SENDING: &str = "sending…";

/// How a keyboard command ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// Foxglove is paused: nothing was sent.
    Paused,
    NoKeyboard,
    /// The keyboard or its link said no, in [`describe`]'s words.
    Failed(String),
    /// Foxglove's own code failed while sending.
    Crashed,
}

impl Outcome {
    /// The words [`last_action`] reports.
    pub fn words(&self) -> String {
        match self {
            Outcome::Done => "done".into(),
            Outcome::Paused => super::pause::REFUSED.into(),
            Outcome::NoKeyboard => "no keyboard with Foxglove's firmware found".into(),
            Outcome::Failed(why) => why.clone(),
            Outcome::Crashed => "failed: Foxglove hit an internal error".into(),
        }
    }
}

/// What became of a command as it was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sending {
    /// It is being sent.
    Started,
    /// A lighting change behind another command: it is sent next, unless a newer one of its
    /// kind takes its place.
    Waiting,
    /// Another command is being sent and this one can't wait: dropped.
    Busy,
    /// Not sent.
    Refused(Outcome),
}

pub fn last_action() -> Option<(String, String)> {
    super::services::lock_or_reset(&LAST_ACTION).clone()
}

/// How lighting changes last ended, with the label: of those sent in one line the first that
/// failed, else the newest.
// The hub's Lighting page words failures from this (#1696, the next PR).
#[cfg_attr(not(test), allow(dead_code))]
pub fn lights_result() -> Option<(String, Outcome)> {
    super::services::lock_or_reset(&LIGHTS_RESULT).clone()
}

/// A command is being sent.
pub fn invoking() -> bool {
    super::services::lock_or_reset(&QUEUE).busy()
}

/// When a lighting change of `kind` that had to wait its turn went out (`now` while it still
/// waits): the keyboard can't have answered it before then.
pub fn sent_at(kind: Kind, now: Instant) -> Option<Instant> {
    super::services::lock_or_reset(&QUEUE).sent_at(kind, now)
}

/// Presses `binding` (behavior local id, param1, param2) on the keyboard as a key would. The
/// hold time comes from the action learned from the keymap. Risky actions reach here only after
/// the panel's confirmation, so they go out confirmed.
pub fn invoke(label: String, binding: (u16, u32, u32), ctx: egui::Context) {
    if !super::keyboard_actions::permitted(binding) {
        *super::services::lock_or_reset(&LAST_ACTION) =
            Some((label, "refused: unsafe or unknown behavior".into()));
        return;
    }
    let (id, p1, p2) = binding;
    run(label, None, Some(ctx), move |d| {
        let behaviors = d
            .behaviors()
            .ok_or(foxglove_devices::DeviceError::Unsupported)?;
        behaviors.invoke(id.into(), p1, p2, true)
    });
}

type Command = Box<
    dyn FnOnce(&foxglove_link::devices::FoxgloveLinkDevice) -> foxglove_devices::Result<()> + Send,
>;

struct Job {
    label: String,
    /// A lighting change's kind; `None` for any other command.
    kind: Option<Kind>,
    ctx: Option<egui::Context>,
    command: Command,
}

/// Sends one keyboard command in the background and reports it as the last action. While
/// another is being sent, a lighting change (`kind`) waits its turn and anything else is
/// dropped.
fn run(
    label: String,
    kind: Option<Kind>,
    ctx: Option<egui::Context>,
    command: impl FnOnce(&foxglove_link::devices::FoxgloveLinkDevice) -> foxglove_devices::Result<()>
        + Send
        + 'static,
) -> Sending {
    if paused() {
        *super::services::lock_or_reset(&LAST_ACTION) = Some((label, Outcome::Paused.words()));
        repaint(ctx.as_ref());
        return Sending::Refused(Outcome::Paused);
    }
    let job = Job {
        label,
        kind,
        ctx,
        command: Box::new(command),
    };
    let offer = super::services::lock_or_reset(&QUEUE).offer(kind, job);
    let job = match offer {
        Offer::Start(job) => job,
        Offer::Waiting => return Sending::Waiting,
        Offer::Busy => return Sending::Busy,
    };
    *super::services::lock_or_reset(&LAST_ACTION) = Some((job.label.clone(), SENDING.into()));
    #[cfg(test)]
    let test = super::devices::test_thread();
    super::services::spawn_named("keyboard-command", move || {
        #[cfg(test)]
        super::devices::act_for(test);
        let mut line = Line::default();
        let mut next = Some(job);
        while let Some(job) = next {
            next = send(job, &mut line);
        }
    });
    Sending::Started
}

/// The commands one worker sends back to back.
#[derive(Default)]
struct Line {
    /// The next job waited behind another.
    waiting: bool,
    /// The keyboard and connection a waiting job may go to: the first job's. `None` once it is
    /// gone, or when the first job found none.
    tied: Option<Tie>,
    /// The first command that did not end [`Outcome::Done`], and the first lighting one.
    failed: Option<(String, Outcome)>,
    lights_failed: Option<(String, Outcome)>,
}

/// One keyboard on one connection.
struct Tie {
    device: Arc<foxglove_link::devices::FoxgloveLinkDevice>,
    generation: u64,
}

impl Tie {
    fn to(device: &Arc<foxglove_link::devices::FoxgloveLinkDevice>) -> Self {
        Tie {
            device: device.clone(),
            generation: device.link().state().generation,
        }
    }

    fn connected(&self) -> bool {
        let state = self.device.link().state();
        state.connected.is_some() && state.generation == self.generation
    }

    /// The keyboard, if it is still the one in use, on the same connection. A lost connection
    /// answers without looking for a keyboard.
    fn device(&self) -> Option<Arc<foxglove_link::devices::FoxgloveLinkDevice>> {
        if !self.connected() {
            return None;
        }
        device().filter(|d| Arc::ptr_eq(d, &self.device) && self.connected())
    }
}

fn paused() -> bool {
    #[cfg(test)]
    if *super::services::lock_or_reset(&PAUSED_FOR) == Some(super::devices::test_thread()) {
        return true;
    }
    super::pause::paused()
}

/// The test whose keyboard commands see Foxglove as paused: the real pause is the whole
/// process's, so tests running beside it would see it too.
#[cfg(test)]
static PAUSED_FOR: Mutex<Option<std::thread::ThreadId>> = Mutex::new(None);

#[cfg(test)]
pub(crate) fn pause_for_this_test(paused: bool) {
    *super::services::lock_or_reset(&PAUSED_FOR) = paused.then(super::devices::test_thread);
}

/// Sends `job` on the caller's thread and hands back the one that waited behind it.
fn send(job: Job, line: &mut Line) -> Option<Job> {
    let Job {
        label,
        kind,
        ctx,
        command,
    } = job;
    // A panic in the command still frees the next one (#587). One that waited asks about a
    // pause again.
    let outcome = super::services::guard("keyboard-command", || {
        if paused() {
            return Outcome::Paused;
        }
        let found = if line.waiting {
            line.tied.as_ref().and_then(Tie::device)
        } else {
            let found = device();
            line.tied = found.as_ref().map(Tie::to);
            found
        };
        match found {
            None => Outcome::NoKeyboard,
            Some(d) => match command(&d) {
                Ok(()) => Outcome::Done,
                Err(e) => {
                    // The link answers this before it counts the next connection.
                    if matches!(e, foxglove_devices::DeviceError::Disconnected) {
                        line.tied = None;
                    }
                    Outcome::Failed(describe(&e))
                }
            },
        }
    })
    .unwrap_or(Outcome::Crashed);
    line.waiting = true;
    *super::services::lock_or_reset(&LAST_ACTION) = Some((label.clone(), outcome.words()));
    let ended = (label, outcome);
    if ended.1 != Outcome::Done {
        line.failed.get_or_insert_with(|| ended.clone());
        if kind.is_some() {
            line.lights_failed.get_or_insert_with(|| ended.clone());
        }
    }
    if kind.is_some() {
        *super::services::lock_or_reset(&LIGHTS_RESULT) =
            Some(line.lights_failed.clone().unwrap_or(ended));
    }
    let next = {
        let mut queue = super::services::lock_or_reset(&QUEUE);
        let next = queue.next(Instant::now());
        // An earlier failure stays the last word of its line. Written before the queue is
        // let go, so a command asked from now on reports after it.
        if let (None, Some((label, outcome))) = (&next, &line.failed) {
            *super::services::lock_or_reset(&LAST_ACTION) = Some((label.clone(), outcome.words()));
        }
        next
    };
    match &next {
        Some(n) => {
            *super::services::lock_or_reset(&LAST_ACTION) = Some((n.label.clone(), SENDING.into()));
        }
        // Show the effect right away: once, after the last of the line.
        None => refresh_rgb_state(),
    }
    if kind.is_some() {
        tell_listeners();
    }
    repaint(ctx.as_ref());
    next
}

/// Draws a frame of the window that asked; without one, of the tray panel, if it is up.
fn repaint(ctx: Option<&egui::Context>) {
    match ctx {
        Some(ctx) => ctx.request_repaint(),
        None => super::tray_panel::wake(),
    }
}

type LightsListener = (u64, Box<dyn Fn() + Send>);
static LIGHTS_LISTENERS: Mutex<Vec<LightsListener>> = Mutex::new(Vec::new());
static NEXT_LISTENER: AtomicU64 = AtomicU64::new(0);

/// Keeps a listener of [`on_lights_changed`]; dropping it removes the listener.
// Held by the hub link (#1696, the next PR).
#[cfg_attr(not(test), allow(dead_code))]
pub struct LightsSubscription(u64);

impl Drop for LightsSubscription {
    fn drop(&mut self) {
        super::services::lock_or_reset(&LIGHTS_LISTENERS).retain(|(id, _)| *id != self.0);
    }
}

/// Calls `notify` when the keyboard reports its lights switching, when a lighting change has
/// been sent (however it ended) and when the right half's sync setting has been answered, until
/// the subscription is dropped. It runs on whichever thread noticed, with the listener list
/// locked: only enqueue work there.
// The hub link wakes on this (#1696, the next PR).
#[cfg_attr(not(test), allow(dead_code))]
pub fn on_lights_changed(notify: impl Fn() + Send + 'static) -> LightsSubscription {
    let id = NEXT_LISTENER.fetch_add(1, Ordering::Relaxed);
    super::services::lock_or_reset(&LIGHTS_LISTENERS).push((id, Box::new(notify)));
    LightsSubscription(id)
}

fn tell_listeners() {
    for (_, notify) in super::services::lock_or_reset(&LIGHTS_LISTENERS).iter() {
        let _ = super::services::guard("lights-listener", notify);
    }
}

/// Both halves' lights, refreshed on request and after actions.
static RGB_STATE: Mutex<Option<RgbState>> = Mutex::new(None);
/// When [`RGB_STATE`] was read, so the right half's age keeps counting while it is shown
/// (it stayed at "8 s ago" however long the page was open).
static RGB_READ_AT: Mutex<Option<std::time::Instant>> = Mutex::new(None);
static RGB_REFRESH: AtomicBool = AtomicBool::new(true);
static RGB_POLLING: AtomicBool = AtomicBool::new(false);
/// The last read's keyboard sends the right half's changes as events (HELLO bit 20, #543).
static RIGHT_LIVE: AtomicBool = AtomicBool::new(false);

/// When the keyboard's lights were last read: a report newer than a change means it answered.
pub fn last_read() -> Option<std::time::Instant> {
    *RGB_READ_AT.lock().unwrap_or_else(|e| e.into_inner())
}

/// Both halves' lights as last read, without asking the keyboard.
pub fn cached_rgb_state() -> Option<RgbState> {
    *RGB_STATE.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn refresh_rgb_state() {
    RGB_REFRESH.store(true, Ordering::Relaxed);
}

/// The keyboard reported its lights switching (an RGB_STATE report): read them again on the
/// next frame, and draw one so whatever shows them (the tray panel, the Lights page) follows.
pub fn lights_changed() {
    refresh_rgb_state();
    super::tray_panel::wake();
    tell_listeners();
}

/// Both halves' lights, read from the keyboard; `RIGHT_LIVE` follows the reply.
fn read_rgb_state() -> Option<RgbState> {
    // Read from the link: the device layer's lighting state has no per-half age yet.
    // In the palette's colours: what Foxglove asked for, not its calibrated form.
    let read = || {
        device().and_then(|d| {
            let mut s = foxglove_link::settings::rgb_state(d.link().as_ref()).ok()?;
            d.asked_state(&mut s);
            adopt_keyboard_change(&d, &s);
            Some((s, d.right_events()))
        })
    };
    let first = read();
    let right_events = first.is_some_and(|(_, events)| events);
    let mut state = first.map(|(s, _)| s);
    // The right's half is the relay's last read, and each RGB_STATE starts a fresh one
    // that this reply can't carry (firmware art_relay_right_rgb). Firmware with HELLO
    // bit 20 (#543) sends RGB_STATE when that read changes anything, so the event
    // brings it (lights_changed). Older firmware: a stale or missing right half
    // ("off · 8 s ago" while it was lit, 2026-10-26) is asked once more, after the
    // relay read has had time to land. Bounded: two reads per refresh.
    if !right_events && state.as_ref().is_some_and(right_is_stale) {
        std::thread::sleep(RIGHT_READ_SETTLE);
        state = read().map(|(s, _)| s).or(state);
    }
    RIGHT_LIVE.store(right_events, Ordering::Relaxed);
    state
}

/// A look changed on the keyboard itself is the user's look from now on (#670): the lighting
/// arbiter adopts it, so no re-apply or lease puts the saved one back over it.
fn adopt_keyboard_change(d: &foxglove_link::devices::FoxgloveLinkDevice, s: &RgbState) {
    use foxglove_devices::Device as _;
    let id = d.info().id.to_string();
    let generation = d.link().state().generation;
    let now = foxglove_devices::LightingState {
        on: s.left.on,
        hue: s.left.hue,
        sat: s.left.sat,
        brightness: s.left.brightness,
        effect: foxglove_devices::Effect {
            id: s.left.effect.to_string(),
            params: vec![],
        },
        speed: s.left.speed,
        settled: true,
    };
    super::lighting_leases::try_with(|a| a.keyboard_reported(&id, generation, &now));
}

/// Reads both halves' lights now, on the caller's thread, into the cache the pages draw from:
/// the local API's `lights.page` answers from a fresh report (#674).
pub fn read_rgb_state_now() -> Option<RgbState> {
    let state = super::services::guard("rgb-state", read_rgb_state).flatten();
    *super::services::lock_or_reset(&RGB_STATE) = state;
    *RGB_READ_AT.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
    state.map(|s| shown(s, 0, RIGHT_LIVE.load(Ordering::Relaxed)))
}

/// Returns the cached state and reads it in the background when requested.
pub fn rgb_state(ctx: &egui::Context) -> Option<RgbState> {
    if RGB_REFRESH.load(Ordering::Relaxed) && !RGB_POLLING.swap(true, Ordering::Relaxed) {
        RGB_REFRESH.store(false, Ordering::Relaxed);
        let ctx = ctx.clone();
        super::services::spawn_named("rgb-state", move || {
            // A panic in the read still frees the next refresh (#587).
            let state = super::services::guard("rgb-state", read_rgb_state).flatten();
            *super::services::lock_or_reset(&RGB_STATE) = state;
            *RGB_READ_AT.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(std::time::Instant::now());
            RGB_POLLING.store(false, Ordering::Relaxed);
            ctx.request_repaint();
        });
    }
    let elapsed = RGB_READ_AT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .map_or(0, |at| at.elapsed().as_secs());
    let state = *RGB_STATE.lock().unwrap_or_else(|e| e.into_inner());
    state.map(|s| shown(s, elapsed, RIGHT_LIVE.load(Ordering::Relaxed)))
}

/// `s` as the UI shows it. With right-half events (HELLO bit 20) a change would have come as
/// an RGB_STATE event, so a known right half is current (age 0); otherwise it ages ([`aged`]).
fn shown(mut s: RgbState, elapsed_s: u64, right_events: bool) -> RgbState {
    if !right_events {
        return aged(s, elapsed_s);
    }
    if let Some((_, age)) = &mut s.right {
        *age = 0;
    }
    s
}

/// `s` as read `elapsed_s` seconds ago: the right half's age grows by that much (the UI adds
/// no timer for it; the age is right whenever the page is drawn).
fn aged(mut s: RgbState, elapsed_s: u64) -> RgbState {
    if let Some((_, age)) = &mut s.right {
        *age = u8::try_from(u64::from(*age) + elapsed_s)
            .unwrap_or(u8::MAX)
            .min(254);
    }
    s
}

/// How long a relay read of the right half takes to land after RGB_STATE asked for it: one
/// BLE status read between the halves, well under this.
const RIGHT_READ_SETTLE: std::time::Duration = std::time::Duration::from_millis(400);

/// The right half's data is older than the UI calls current ("· N s ago" past 3 s), or there
/// is none yet, while the left answered: one more read gets the relay's fresh one.
fn right_is_stale(s: &RgbState) -> bool {
    s.right.is_none_or(|(_, age)| age > STALE_AFTER_S)
}

/// The age (seconds) past which the Lights page shows "· N s ago".
pub const STALE_AFTER_S: u8 = 3;

/// One change to the lights from the user. While a lighting lease holds them (a scene, a
/// plugin's notification), `keep` puts the change into the lights that come back at its end,
/// as the case keeps the user's colours under a scene (#529).
fn lighting(
    label: &str,
    kind: Kind,
    ctx: Option<egui::Context>,
    change: impl FnOnce(&dyn foxglove_devices::Lighting) -> foxglove_devices::Result<()>
        + Send
        + 'static,
    keep: impl FnOnce(&mut foxglove_devices::LightingState) + Send + 'static,
) -> Sending {
    run(label.into(), Some(kind), ctx, move |d| {
        // An effect a quit left running (#542) would hide the change.
        super::scene_run::release_left_effect(d);
        let lights = d
            .lighting()
            .ok_or(foxglove_devices::DeviceError::Unsupported)?;
        change(lights)?;
        // Read back what the keyboard now shows (one RGB_STATE): that report, not this
        // command, is what the lighting facts and the case's "Match keyboard" follow (#605,
        // #616). A failed read leaves them at the last report.
        let _ = lights.state();
        use foxglove_devices::Device as _;
        let device = d.info().id.to_string();
        super::lighting_leases::with(|a| a.user_changed(&device, keep));
        Ok(())
    })
}

/// Lights on or off on both halves, through the keymap's `&rgb_ug`.
pub fn set_lights(on: bool, ctx: Option<egui::Context>) -> Sending {
    let label = if on { "Lights on" } else { "Lights off" };
    lighting(
        label,
        Kind::Lights,
        ctx,
        move |l| l.set_on(on),
        move |s| s.on = on,
    )
}

/// Colour: hue 0-359, saturation and brightness 0-100.
pub fn set_color(hue: u16, sat: u8, brightness: u8, ctx: Option<egui::Context>) -> Sending {
    lighting(
        "Set colour",
        Kind::Colour,
        ctx,
        move |l| l.set_color(hue, sat, brightness),
        move |s| (s.hue, s.sat, s.brightness) = (hue, sat, brightness),
    )
}

/// Effect: 0 solid, 1 breathe, 2 spectrum, 3 swirl.
pub fn set_effect(effect: u8, ctx: Option<egui::Context>) -> Sending {
    lighting(
        "Set effect",
        Kind::Effect,
        ctx,
        move |l| {
            l.set_effect(foxglove_devices::Effect {
                id: effect.to_string(),
                params: vec![],
            })
        },
        move |s| s.effect.id = effect.to_string(),
    )
}

/// Effect speed 1-5 (#387). ZMK only steps it, so the device steps toward it and reads back.
pub fn set_speed(speed: u8, ctx: Option<egui::Context>) -> Sending {
    lighting(
        "Set speed",
        Kind::Speed,
        ctx,
        move |l| l.set_speed(speed),
        move |s| s.speed = speed,
    )
}

/// Both halves' firmware builds (#132), read once per connection.
#[derive(Clone, Debug, PartialEq)]
pub enum Firmware {
    Unknown,
    Reading,
    /// No keyboard with the host link; read again once one connects.
    NoKeyboard,
    /// The firmware doesn't report its build.
    NotReported,
    Known {
        left: Result<foxglove_link::protocol::BuildInfo, String>,
        right: Result<foxglove_link::protocol::BuildInfo, String>,
    },
}

static FIRMWARE: Mutex<(Option<u64>, Firmware)> = Mutex::new((None, Firmware::Unknown));
/// Set when the settings window opens: a half that didn't answer is asked again (#353).
static RETRY_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The settings window opened. A half whose build read failed (the right one is often still
/// joining after a connect) is read again on the next look, not on a timer.
pub fn settings_opened() {
    RETRY_FAILED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// "Refresh" on the Firmware card (#386): forget the builds, so the next look reads them afresh.
/// A read already under way is left to finish.
pub fn read_firmware_again() {
    let mut cached = FIRMWARE.lock().unwrap_or_else(|e| e.into_inner());
    if cached.1 != Firmware::Reading {
        cached.1 = Firmware::Unknown;
    }
}

impl Firmware {
    fn failed(&self) -> bool {
        matches!(self, Firmware::Known { left, right } if left.is_err() || right.is_err())
    }
}

/// The cached builds; reads them in the background when there's a new connection.
pub fn firmware(ctx: &egui::Context) -> Firmware {
    let generation = super::devices::generation();
    let mut cached = FIRMWARE.lock().unwrap_or_else(|e| e.into_inner());
    let retry = cached.1.failed() && RETRY_FAILED.swap(false, std::sync::atomic::Ordering::Relaxed);
    let stale = cached.0 != generation || cached.1 == Firmware::Unknown || retry;
    if stale && cached.1 != Firmware::Reading {
        cached.1 = Firmware::Reading;
        // Only an opening after this read retries what it leaves failed.
        RETRY_FAILED.store(false, std::sync::atomic::Ordering::Relaxed);
        let ctx = ctx.clone();
        super::services::spawn_named("firmware-info", move || {
            let read = match device() {
                None => (None, Firmware::NoKeyboard),
                Some(d) => {
                    let link = d.link();
                    let state = link.state();
                    let caps = state
                        .connected
                        .and_then(|c| c.hello)
                        .map_or(0, |h| h.capabilities);
                    let firmware = if caps & foxglove_link::protocol::capabilities::BUILD_INFO == 0
                    {
                        Firmware::NotReported
                    } else {
                        let half = |n| {
                            foxglove_link::settings::build_info(link.as_ref(), n)
                                .map_err(|e| e.to_string())
                        };
                        Firmware::Known {
                            left: half(0),
                            right: half(1),
                        }
                    };
                    (Some(state.generation), firmware)
                }
            };
            *FIRMWARE.lock().unwrap_or_else(|e| e.into_inner()) = read;
            ctx.request_repaint();
        });
    }
    cached.1.clone()
}

#[cfg(test)]
mod rgb_state_tests {
    use foxglove_link::protocol::{RgbHalf, RgbState};

    fn with_right(right: Option<(bool, u8)>) -> RgbState {
        RgbState {
            left: RgbHalf {
                on: true,
                ..RgbHalf::default()
            },
            right: right.map(|(on, age)| {
                (
                    RgbHalf {
                        on,
                        ..RgbHalf::default()
                    },
                    age,
                )
            }),
            colour_effects: None,
        }
    }

    /// The live case: the right read as off 8 s ago while it was lit. That reply is stale, so
    /// the refresh asks once more; a fresh right half is taken as it is.
    #[test]
    fn the_right_half_keeps_ageing_while_shown() {
        let s = with_right(Some((false, 8)));
        assert_eq!(super::aged(s, 0).right.map(|(_, a)| a), Some(8));
        assert_eq!(super::aged(s, 30).right.map(|(_, a)| a), Some(38));
        assert_eq!(super::aged(s, 10_000).right.map(|(_, a)| a), Some(254));
        assert_eq!(super::aged(with_right(None), 30).right, None);
    }

    /// With HELLO bit 20 a change arrives as an event: a known right half shows as current,
    /// an unknown one stays unknown, and without the bit it ages as before.
    #[test]
    fn right_events_keep_a_known_right_half_current() {
        let s = with_right(Some((false, 8)));
        assert_eq!(super::shown(s, 30, true).right.map(|(_, a)| a), Some(0));
        assert_eq!(super::shown(s, 30, false).right.map(|(_, a)| a), Some(38));
        assert_eq!(super::shown(with_right(None), 30, true).right, None);
    }

    #[test]
    fn a_stale_or_missing_right_half_is_read_once_more() {
        assert!(super::right_is_stale(&with_right(Some((false, 8)))));
        assert!(super::right_is_stale(&with_right(None)));
        assert!(!super::right_is_stale(&with_right(Some((true, 0)))));
        assert!(!super::right_is_stale(&with_right(Some((
            false,
            super::STALE_AFTER_S
        )))));
    }
}

#[cfg(test)]
mod sync_tests {
    use super::{sync_on, RgbSync};
    use foxglove_devices::{DevSettings, Value};
    use std::cell::RefCell;

    /// A keyboard's settings: `rgb_sync`, or none; `takes` false drops writes.
    struct Board {
        sync: RefCell<Option<bool>>,
        takes: bool,
    }

    impl DevSettings for Board {
        fn get(&self, key: &str) -> foxglove_devices::Result<Option<Value>> {
            assert_eq!(key, "rgb_sync");
            Ok(self.sync.borrow().map(Value::Bool))
        }
        fn set(&self, _key: &str, value: Value) -> foxglove_devices::Result<()> {
            if let (true, Value::Bool(on)) = (self.takes, value) {
                *self.sync.borrow_mut() = Some(on);
            }
            Ok(())
        }
    }

    fn board(sync: Option<bool>, takes: bool) -> Board {
        Board {
            sync: RefCell::new(sync),
            takes,
        }
    }

    /// #606: every sync change logs one line, old → new and what the keyboard read back; a
    /// read logs nothing.
    #[test]
    fn a_sync_change_logs_one_line_with_the_readback() {
        let b = board(Some(true), true);
        assert_eq!(sync_on(Some(&b), None), (RgbSync::Known { on: true }, None));
        let (state, line) = sync_on(Some(&b), Some(false));
        assert_eq!(state, RgbSync::Known { on: false });
        assert_eq!(
            line.as_deref(),
            Some("Foxglove: lighting sync (right follows left): on → off, read back off")
        );
        let stuck = board(Some(true), false);
        let (state, line) = sync_on(Some(&stuck), Some(false));
        assert_eq!(state, RgbSync::Known { on: true });
        assert!(line.unwrap().ends_with("read back on (not taken)"));
        assert_eq!(
            sync_on(Some(&board(None, false)), None),
            (RgbSync::NotSupported, None)
        );
        assert_eq!(sync_on(None, Some(true)), (RgbSync::NotSupported, None));
    }
}

#[cfg(test)]
mod firmware_tests {
    use super::Firmware;

    #[test]
    fn only_a_failed_half_is_read_again() {
        let failed = Firmware::Known {
            left: Err("x".into()),
            right: Err("no reply from the keyboard".into()),
        };
        assert!(failed.failed());
        assert!(!Firmware::Unknown.failed());
        assert!(!Firmware::NotReported.failed());
        assert!(!Firmware::NoKeyboard.failed());
    }
}
