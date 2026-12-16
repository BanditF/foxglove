//! Other devices' lighting (#423): case lights, coolers and other lights that aren't the
//! keyboard, through the device layer's `pc_lighting` discovery and drivers.
//!
//! One worker thread owns the drivers and blocks on its queue. It scans when the app starts,
//! when a HID interface arrives or goes (`device_watch`), and when the Lights page opens; it
//! writes only for a click on the page or for "Match keyboard", which follows what the keyboard
//! reports it shows (its RGB_STATE report, #616), not a colour Foxglove meant to send it.
//! Nothing streams or polls.
//! The colours the user picks are saved in the store's `[pc_lighting]` and put back when the
//! board arrives (at startup too), unless an app its catalog entry names as a conflict (a
//! vendor's lighting tool) is running.
//! They are put back once more when the PC wakes (the display coming back on, `away`'s event:
//! a board that kept its interface through sleep can still have lost its colours), and one
//! more time a few seconds later for a controller that is ready late ([`WAKE_SETTLE`]).
//!
//! Each device carries what it can do (`LightCaps`): from the catalog, or from a LampArray's own
//! attributes, read through Windows when one arrives. Boards the catalog doesn't know can be
//! added by hand: the page lists them, a zone test lights one zone only on a click and puts it
//! back, and the entry goes into the user's `lighting-catalog.local.toml`.
//!
//! Every driver writes through its device's colour calibration (`pc_lighting::open` wraps it);
//! the colours here, saved and shown, are the palette's, before calibration.
//!
//! OpenRGB's controllers (#471) are light sources here too, once the user turns "Use OpenRGB's
//! devices" on (the store's `[openrgb]`, off by default): the worker connects to OpenRGB's SDK
//! server at start-up and when the setting changes, lists its controllers again on OpenRGB's
//! own DEVICE_LIST_UPDATED push, and (only if the user asked) tries again after OpenRGB goes, on
//! the crate's bounded backoff. Nothing polls; with the setting off there is no socket.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use foxglove_devices::pc_lighting::{
    self as pcl, openrgb, Catalog, CatalogDevice, Control, Found, HidWriter, LampArrayDesc,
    LampArrayInfo, LightCaps, LightingDevice, Protocol, Unknown,
};
use foxglove_devices::{DeviceError, Rgb};
use serde::{Deserialize, Serialize};

use super::lights_dark::{self, Light, SleepAsk, Veiled};

/// The `[pc_lighting]` section: per device (by [`Found::key`]), what the user chose.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub devices: BTreeMap<String, Saved>,
    /// Each device on "Match keyboard", by key: the last keyboard colour it followed
    /// (`#rrggbb`), for when there is none to follow (a start, a rainbow effect). Apart from
    /// [`Saved::colors`], the user's own; dropped when the device stops matching.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub followed: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    /// Zone id (the board's number) to `#rrggbb`.
    pub colors: BTreeMap<String, String>,
    pub match_keyboard: bool,
    /// The effect of its own the device plays (by its catalog name); `None`: steady colours.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect: Option<String>,
}

/// One device as the page shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub key: String,
    pub name: String,
    pub control: Control,
    /// Zone names and their colours as Foxglove last set (or saved) them.
    pub zones: Vec<(String, Option<[u8; 3]>)>,
    pub match_keyboard: bool,
    /// What the device can do.
    pub caps: LightCaps,
    /// The user's own catalog entry as TOML, to copy and share; `None` for bundled ones.
    pub entry: Option<String>,
    /// Each zone's id (the board's number), in the order of [`Self::zones`].
    pub zone_ids: Vec<String>,
    /// The model's default colour calibration, from the catalog.
    pub calibration: Option<foxglove_devices::calibration::Calibration>,
    /// The gains its first match starts from (linear light), from the catalog's hint for its
    /// model or class (#473); `None` starts neutral.
    pub calibration_hint: Option<[f32; 3]>,
    /// The user calibrated this device.
    pub calibrated: bool,
    /// Its front in millimetres and each zone's position on it (in zone order), from the
    /// catalog, for scenes' room map (#483).
    pub size: Option<[u16; 2]>,
    pub zone_positions: Vec<Option<[u16; 2]>>,
    /// Each zone's role in a scene (point or ambient), in zone order, from the catalog.
    pub zone_roles: Vec<foxglove_devices::pc_lighting::ZoneRole>,
    /// What it is, from the catalog.
    pub kind: foxglove_devices::pc_lighting::DeviceKind,
    /// How its thumbnail is drawn, when the catalog says (#803).
    pub shape: Option<foxglove_devices::pc_lighting::Shape>,
    /// The app that sets its own lights, when the catalog says (#1610).
    pub lighting_app: Option<String>,
    /// A Dynamic Lighting device Foxglove drives: whether Windows lets it now (#691).
    pub lamp_access: Option<pcl::LampAccess>,
    /// The effects it plays by itself that Foxglove can start, as its driver offers them.
    pub effects: Vec<pcl::OnboardEffect>,
    /// The one of them it is set to play; `None`: steady colours.
    pub effect: Option<String>,
}

/// An app the catalog names as a conflict for a found device, running now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflicting {
    /// The app's name.
    pub app: String,
    /// The device it may override: its name, and its key ([`Found::key`]).
    pub device: String,
    pub key: String,
    /// How to remove it or turn it off.
    pub hint: Option<String>,
}

/// What the page shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub devices: Vec<Row>,
    /// Apps running now that may put their own colours back on a found device (from the
    /// catalog's conflicts), one per app and device.
    pub conflicts: Vec<Conflicting>,
    /// The last action's result, wherever it shows: the local API's `status` (#617's readback
    /// names it when a write didn't take).
    pub status: Option<Status>,
    /// Each place's latest result, one per [`Place`], shown next to what was clicked: a result
    /// replaces only its own place's, so a row's problem outlives another row's confirmation.
    pub results: Vec<Status>,
    pub busy: bool,
    /// HID devices nothing recognises, for "Add a device".
    pub unknown: Vec<Unknown>,
    /// Where the user's own entries are saved.
    pub local_file: Option<String>,
    /// How the last write to each Dynamic Lighting device went, by key, for the health view
    /// (#691, [`super::lamp_health`]).
    pub lamp_applies: BTreeMap<String, super::lamp_health::Apply>,
    /// Keyboards that are also LampArrays (#754): Windows lists them under Dynamic Lighting,
    /// their own link drives them, so they aren't in [`Self::devices`]; the health view names
    /// them.
    pub keyboard_lamp_arrays: Vec<pcl::KeyboardLampArray>,
    /// "Use OpenRGB's devices" (#471): the user's settings and how the connection is.
    pub openrgb: OpenRgbView,
}

/// Where an action's result shows (ux-1105: feedback sits next to what was clicked).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// On the device's row in Other devices (its key).
    Row(String),
    /// On the Lights page's keyboard card: its picks drawn through Windows (#749 b).
    Keyboard,
    /// In More sources: Add a device, your own entries.
    Sources,
    /// The whole card: nothing narrower to put it on (your own catalog file that can't be
    /// saved). A refusal while paused goes where it was clicked ([`place_of`]).
    Card,
}

/// How a result reads, which decides how long it stays: a confirmation fades, the rest stays
/// until the next result replaces it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// It worked: a flat chip with a green dot that fades ([`DONE_FOR`]).
    Done,
    /// Nothing went wrong, but nothing changed either, and here is why (a scene draws the
    /// lights, a rainbow has no colour to copy): a muted info bar that stays.
    Note,
    /// It didn't work: an amber info bar that stays.
    Problem,
}

/// How long a confirmation stays on screen: the art strip's (#511), so the app has one pace.
pub const DONE_FOR: Duration = super::art_words::DONE_FOR;

/// The worker's last word: what it says, where, how it reads, and when.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub text: String,
    pub place: Place,
    pub tone: Tone,
    pub at: std::time::Instant,
}

impl Status {
    pub fn new(place: Place, tone: Tone, text: impl Into<String>) -> Status {
        Status {
            text: text.into(),
            place,
            tone,
            at: std::time::Instant::now(),
        }
    }

    /// A confirmation past [`DONE_FOR`] is gone; anything else stays.
    pub fn shown(&self) -> bool {
        self.tone != Tone::Done || self.at.elapsed() < DONE_FOR
    }
}

impl std::ops::Deref for Status {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}

/// A plain line for the whole card (tests and previews).
impl From<&str> for Status {
    fn from(text: &str) -> Status {
        Status::new(Place::Card, Tone::Note, text)
    }
}

/// Puts `st` in its place: it replaces that place's result and no other.
pub fn put(results: &mut Vec<Status>, st: Status) {
    results.retain(|r| r.place != st.place);
    results.push(st);
}

#[cfg(test)]
impl Snapshot {
    /// A result as the worker says it (previews and tests): in its place, and the last word.
    pub fn said(&mut self, st: Status) {
        put(&mut self.results, st.clone());
        self.status = Some(st);
    }
}

/// Where a request's result belongs: the device it names, the keyboard card, Add a device, or
/// the card.
pub fn place_of(msg: &Msg) -> Place {
    match msg {
        Msg::Set { key, .. }
        | Msg::Show { key, .. }
        | Msg::Off(key)
        | Msg::Identify(key)
        | Msg::Match(key, _)
        | Msg::Effect { key, .. }
        | Msg::Recalibrate(key) => Place::Row(key.clone()),
        Msg::KeyboardLamp { .. } | Msg::KeyboardLampRelease => Place::Keyboard,
        Msg::TestZone { .. } | Msg::SaveLocal(_) | Msg::RemoveLocal(..) => Place::Sources,
        _ => Place::Card,
    }
}

/// OpenRGB as the page shows it (#471).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpenRgbView {
    pub settings: openrgb::Settings,
    /// Connected now.
    pub connected: bool,
    /// How it went, for the line under the toggle; `None` while it's off.
    pub status: Option<String>,
}

/// A request to the worker.
#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Scan,
    /// Zone index (into the device's zones) and colour.
    Set {
        key: String,
        colors: Vec<(usize, [u8; 3])>,
    },
    Off(String),
    Identify(String),
    Match(String, bool),
    /// The effect of its own a device plays by itself (one of its [`Row::effects`], by name);
    /// `None`: steady colours again. Saved. A scene or a lease draws over it; it starts again
    /// at their end.
    Effect {
        key: String,
        effect: Option<String>,
    },
    /// A colour Foxglove is about to send the keyboard (the accent follower sends it). Ignored
    /// since #616: the push may not take (the keymap has no colour behavior) and an effect may
    /// hide it, so the case follows the keyboard's own report ([`Msg::Keyboard`]) instead.
    Follow([u8; 3]),
    /// What the keyboard reports it shows (its lighting state from RGB_STATE): what
    /// "Match keyboard" follows.
    Keyboard(KeyboardLights),
    /// Add a device: blink one zone of a board through a protocol, then put it back.
    TestZone {
        vid: u16,
        pid: u16,
        path: String,
        protocol: Protocol,
        zone: u8,
    },
    /// Add a device: save (or replace) the user's own catalog entry.
    SaveLocal(Box<CatalogDevice>),
    /// Remove the user's own entry for this VID/PID.
    RemoveLocal(u16, u16),
    /// Shows colours without saving them as the user's (the calibrator's steps, and putting
    /// the colours back after it). A burst for one device writes only the last.
    Show {
        key: String,
        colors: Vec<(usize, [u8; 3])>,
    },
    /// The device's calibration changed: its colours again, through the new calibration.
    Recalibrate(String),
    /// A scene takes the lights (#485): each board's colours now are kept for [`Msg::SceneEnd`].
    SceneStart,
    /// One scene frame for a board: every zone (index, colour); only changed zones are
    /// written. A burst for one board writes only the last; none while paused.
    SceneFrame {
        key: String,
        colors: Vec<(usize, [u8; 3])>,
    },
    /// The scene ended: each board gets back the colours from before it (or the ones the user
    /// picked meanwhile, or the keyboard's colour it follows).
    SceneEnd,
    /// Windows changed who may drive this Dynamic Lighting device (`AvailabilityChanged`,
    /// #691): its colours go back on when Foxglove may again.
    LampChanged(String),
    /// The user changed the OpenRGB settings (#471): saved, then connected (or closed) anew.
    OpenRgbSettings(openrgb::Settings),
    /// Connect to OpenRGB if it's on and not connected (start-up, a backoff try).
    OpenRgbConnect,
    /// OpenRGB's push or the connection's end, from the connection it numbers (an older one's
    /// news is dropped).
    OpenRgbEvent(u64, openrgb::Event),
    /// The Keyboard card's pick while Windows Dynamic Lighting holds the keyboard's lights
    /// (#749 b), drawn through the keyboard's own LampArray (`key`, from
    /// `scene_output::keyboard_lamp_key`) like any Dynamic Lighting device; `None` is lights
    /// off. Not saved: the keyboard keeps its own look over its link. `calibration` is the
    /// keyboard's calibration key (`devices::keyboard_key`): its colour calibration goes on the
    /// colour, as on the keyboard's own link. `animated`: the scene engine draws the pick
    /// (Breathe, Spectrum, Swirl, #768, `scene_card`), so the worker lets the LampArray go
    /// rather than show a steady colour over it.
    KeyboardLamp {
        key: String,
        look: Option<KeyboardLights>,
        calibration: Option<String>,
        animated: bool,
    },
    /// Windows let go of the keyboard's lights (its owner report): the keyboard's LampArray
    /// is let go too, and the link draws it again.
    KeyboardLampRelease,
    /// A lease draws on a board (`board_sources`, #1119): every zone (index, colour), written
    /// without saving them as the user's. The colours from before the first one are kept for
    /// [`Msg::LeaseEnd`].
    LeaseShow {
        key: String,
        colors: Vec<(usize, [u8; 3])>,
    },
    /// The last lease on a board ended (or Foxglove paused): its colours from before it go back.
    LeaseEnd(String),
    /// The PC woke (the display came back on): every board's saved colours again, as on its
    /// arrival. `settled`: the one later pass ([`WAKE_SETTLE`]), which asks for no further one.
    Woke {
        settled: bool,
    },
    /// The display is off and the PC awake ([`lights_dark`]): the lights Foxglove sets go
    /// dark until the next [`Msg::Woke`] with `settled` unset.
    Dark,
    /// The PC is going to sleep: the same dark, as far as the ask's time allows.
    Sleep(SleepAsk),
    /// Foxglove paused or resumed: while the display is off, a pause puts the lights back and
    /// a resume darkens them. Not dark, a resume writes what is still owed.
    PauseChanged,
    /// Foxglove is quitting ([`hand_back`]): no board is left dark.
    HandBack,
}

/// How long after a wake the saved colours go on a second (last) time: a controller can come
/// back after the display does and take its own default look then.
pub const WAKE_SETTLE: Duration = Duration::from_secs(5);

/// What a [`lights_dark`] edge asks of the worker: the end of the dark is the wake.
pub fn dark_msg(dark: bool) -> Msg {
    if dark {
        Msg::Dark
    } else {
        Msg::Woke { settled: false }
    }
}

/// The names of the devices Foxglove drives, as the page last had them.
fn driven_names(s: &Snapshot) -> Vec<String> {
    s.devices
        .iter()
        .filter(|r| r.control != Control::NotYet)
        .map(|r| r.name.clone())
        .collect()
}

/// Why a board didn't take its dark ([`Worker::darken_board`]).
#[derive(Debug)]
enum NotDark {
    /// Left as it is on purpose: nothing was sent.
    Left(String),
    /// The write failed.
    Failed(String),
}

impl std::fmt::Display for NotDark {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Left(why) | Self::Failed(why)) = self;
        f.write_str(why)
    }
}

/// What the tracker's news asks of the worker.
pub fn light_msg(light: Light) -> Msg {
    match light {
        Light::Dark => dark_msg(true),
        Light::Asleep(ask) => Msg::Sleep(ask),
        Light::Back => dark_msg(false),
    }
}

/// The order a suspend darkens in, quickest writes first: Foxglove's own boards, then Dynamic
/// Lighting devices, then OpenRGB's.
fn sleep_rank(control: Control) -> u8 {
    match control {
        Control::Driver(_) => 0,
        Control::LampArray => 1,
        Control::OpenRgb => 2,
        Control::NotYet => 3,
    }
}

/// Tells the worker the user paused or resumed (from [`super::pause::set`]).
pub fn pause_changed() {
    send(Msg::PauseChanged);
}

/// The card's line for a board whose colours didn't come back, after the second try too.
fn not_back(name: &str) -> String {
    format!(
        "{name}: its colours didn't come back after the display woke. Pick a colour and click \
         Apply colours to set them again."
    )
}

static SNAPSHOT: Mutex<Option<Snapshot>> = Mutex::new(None);

/// Writes the settings to the store.
pub type Saver = Box<dyn FnMut(&Settings) -> Result<(), String> + Send>;

/// A board's colours back after a scene: its key, its name and (zone index, colour) pairs.
type Restore = (String, String, Vec<(usize, Rgb)>);

/// An effect to start: its name, and each zone's colours for it.
type DueEffect = (String, Vec<(usize, Vec<Rgb>)>);

/// Each board's colours by key: (zone index, colour) pairs.
pub type BoardColours = BTreeMap<String, Vec<(usize, [u8; 3])>>;

/// Each board a scene holds, by key: the colours it gets back at the scene's end. Empty
/// without a scene.
static SCENE_OWN: Mutex<BoardColours> = Mutex::new(BTreeMap::new());

/// What each board a running scene holds gets back at its end: its own colours, which Screen
/// glow fades the case to while a full-screen game holds it (#1085).
pub fn scene_own_colours() -> BoardColours {
    SCENE_OWN.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
static QUEUE: OnceLock<Mutex<mpsc::Sender<Msg>>> = OnceLock::new();
static LAST_FRAME: Mutex<Option<u64>> = Mutex::new(None);
/// The settings window's context, to repaint it when the worker has news.
static CTX: OnceLock<egui::Context> = OnceLock::new();

/// Requests queued and requests the worker is done with (its snapshot published), so an API
/// call can wait for its own write (#617): `send` numbers each request under the queue's lock,
/// and the queue is in order. The waiter sleeps on the condvar; the timeout is only a fallback.
static TICKETS: (Mutex<(u64, u64)>, Condvar) = (Mutex::new((0, 0)), Condvar::new());

/// What the page shows now (empty before the first scan).
pub fn snapshot() -> Snapshot {
    SNAPSHOT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default()
}

/// One place's result alone, for the keyboard card (no device list cloned per frame).
#[cfg_attr(test, allow(dead_code))]
pub fn result(place: &Place) -> Option<Status> {
    SNAPSHOT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|s| s.results.iter().find(|r| &r.place == place).cloned())
}

/// The first device row `is` picks, with whether the worker is busy: the keyboard card's lights
/// for a focused LampArray keyboard and the switcher's tint (#825), without cloning the whole
/// list each frame. `None` before the first scan or with no such row.
pub fn find_row(is: impl Fn(&Row) -> bool) -> Option<(Row, bool)> {
    SNAPSHOT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|s| {
            s.devices
                .iter()
                .find(|r| is(r))
                .map(|r| (r.clone(), s.busy))
        })
}

/// Queues a request; a no-op before [`start`].
pub fn send(msg: Msg) {
    queue(msg);
}

/// [`send`], saying whether the worker took it (it didn't before [`start`]).
pub fn try_send(msg: Msg) -> bool {
    queue(msg).is_some()
}

/// Queues a request and waits until the worker has handled it and published its snapshot
/// (the local API's `pc_lighting.set_zone`, #617). `None`: no worker, or no answer in
/// `timeout`.
pub fn send_and_wait(msg: Msg, timeout: std::time::Duration) -> Option<Snapshot> {
    let ticket = queue(msg)?;
    handled(ticket, timeout).then(snapshot)
}

/// Waits (at most `timeout`) until the worker is done with the request numbered `ticket`.
fn handled(ticket: u64, timeout: std::time::Duration) -> bool {
    let (lock, done) = &TICKETS;
    let tickets = lock.lock().unwrap_or_else(|e| e.into_inner());
    let (tickets, _) = done
        .wait_timeout_while(tickets, timeout, |t| t.1 < ticket)
        .unwrap_or_else(|e| e.into_inner());
    tickets.1 >= ticket
}

/// The worker handled this many more requests and published the snapshot.
struct Handled(u64);

impl Drop for Handled {
    fn drop(&mut self) {
        let (lock, done) = &TICKETS;
        lock.lock().unwrap_or_else(|e| e.into_inner()).1 += self.0;
        done.notify_all();
    }
}

/// Queues a request and gives its ticket.
fn queue(msg: Msg) -> Option<u64> {
    let q = QUEUE.get()?;
    {
        if matches!(
            msg,
            Msg::Set { .. } | Msg::Off(_) | Msg::Identify(_) | Msg::TestZone { .. }
        ) {
            if let Some(s) = SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                s.busy = true;
            }
        }
        let q = q.lock().unwrap_or_else(|e| e.into_inner());
        ticketed(&q, msg)
    }
}

/// Sends on the worker's queue and numbers the request; every send goes through here, so the
/// numbers follow the queue's order.
fn ticketed(tx: &mpsc::Sender<Msg>, msg: Msg) -> Option<u64> {
    let mut tickets = TICKETS.0.lock().unwrap_or_else(|e| e.into_inner());
    tx.send(msg).ok()?;
    tickets.0 += 1;
    Some(tickets.0)
}

/// Called each frame the Lights page draws: the first frame after it wasn't shown scans again
/// (and checks for conflicting apps), so the page is current whenever it's opened.
pub fn page_shown(ctx: &egui::Context) {
    let _ = CTX.set(ctx.clone());
    let frame = ctx.cumulative_frame_nr();
    let mut last = LAST_FRAME.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_none_or(|l| frame > l + 1) {
        send(Msg::Scan);
    }
    *last = Some(frame);
}

/// What the keyboard reports it shows, in the palette's colours (hue 0-359, saturation and
/// brightness 0-100) with its effect: what "Match keyboard" follows (#616).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyboardLights {
    pub hue: u16,
    pub sat: u8,
    pub brightness: u8,
    /// The keyboard's effect: 0 solid, 1 breathe, 2 spectrum, 3 swirl (ZMK's underglow).
    pub effect: u8,
}

impl KeyboardLights {
    /// From a ZMK keyboard's reported lighting state; `None` for an effect it doesn't number.
    pub fn from_state(s: &foxglove_devices::LightingState) -> Option<Self> {
        Some(Self {
            hue: s.hue,
            sat: s.sat,
            brightness: s.brightness,
            effect: s.effect.id.parse().ok()?,
        })
    }

    /// From an RGB_STATE half (the left's: the half the PC talks to).
    pub fn from_half(h: &foxglove_link::protocol::RgbHalf) -> Self {
        Self {
            hue: h.hue,
            sat: h.sat,
            brightness: h.brightness,
            effect: h.effect,
        }
    }

    /// What a device of `zones` zones shows to match it, zone by zone, or `None` when it
    /// can't. An effect that shows the chosen colour (solid; breathe, one colour pulsing) gives
    /// that colour on every zone, steady. One that ignores it (Spectrum, Swirl: a rainbow;
    /// which ones is the effect table's data, `lights_page::EFFECT_TABLE`) gives `None`: no
    /// device driver here can run a rainbow effect from Foxglove yet, and the colour the
    /// keyboard was sent isn't on it, so there's nothing honest to copy.
    ///
    /// On/off isn't followed: the keyboard dims on its own idle timer, which a case shouldn't
    /// copy, and the report's on/off doesn't always match what is lit yet (#605).
    pub fn colors(&self, zones: usize) -> Option<Vec<[u8; 3]>> {
        let effect = super::lights_page::effect(self.effect)?;
        effect
            .uses_colour()
            .then(|| vec![hsv_rgb(self.hue, self.sat, self.brightness); zones])
    }

    /// The effect's name, for the status line (#670: just the name).
    fn effect_label(&self) -> String {
        super::lights_page::effect(self.effect)
            .map_or("an effect Foxglove doesn't know", |e| e.name)
            .to_string()
    }
}

/// The keyboard reported its lights (any RGB_STATE read or event): "Match keyboard" follows it.
pub fn keyboard_lights(s: &foxglove_devices::LightingState) {
    if let Some(k) = KeyboardLights::from_state(s) {
        send(Msg::Keyboard(k));
    }
}

/// An HSV colour (hue 0-359, saturation and value 0-100) as sRGB bytes.
pub fn hsv_rgb(hue: u16, sat: u8, value: u8) -> [u8; 3] {
    let h = f32::from(hue % 360) / 60.0;
    let s = f32::from(sat.min(100)) / 100.0;
    let v = f32::from(value.min(100)) / 100.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u8 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let byte = |f: f32| ((f + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [byte(r), byte(g), byte(b)]
}

pub fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

pub fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let s = s.strip_prefix('#')?;
    if s.len() != 6 {
        return None;
    }
    let n = u32::from_str_radix(s, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

fn rgb(c: [u8; 3]) -> Rgb {
    Rgb {
        r: c[0],
        g: c[1],
        b: c[2],
    }
}

/// Opens a HID path for writing (the hidapi writer, or a recording one in tests).
pub type Writers = Box<dyn Fn(&str) -> foxglove_devices::Result<Box<dyn HidWriter>> + Send>;

/// Reads every LampArray's attributes and lamps (Windows).
pub type LampArrays = Box<dyn FnMut() -> Vec<LampArrayDesc> + Send>;

/// Opens the host's handle on a found Dynamic Lighting device (#691): Windows' LampArray, or a
/// fake in tests. `None` when the host has none for it.
pub type LampOpener =
    Box<dyn FnMut(&Found) -> Option<Box<dyn foxglove_devices::pc_lighting::LampHandle>> + Send>;

/// Where OpenRGB's news goes: the connection's number and the event (the worker's own queue;
/// a channel in tests).
pub type OpenRgbEvents = Arc<dyn Fn(u64, openrgb::Event) + Send + Sync>;

/// OpenRGB's side of the worker (#471).
struct OpenRgb {
    settings: openrgb::Settings,
    client: Option<Arc<openrgb::Client>>,
    /// Numbers each connection, so a closed one's late news is told apart.
    conn: u64,
    /// Its controllers as last listed.
    sources: Vec<openrgb::Source>,
    status: Option<String>,
    /// The reconnect waits left, while trying again (only when the user asked for it).
    backoff: Option<openrgb::Backoff>,
    events: OpenRgbEvents,
}

impl OpenRgb {
    fn new(settings: openrgb::Settings, events: OpenRgbEvents) -> Self {
        Self {
            settings,
            client: None,
            conn: 0,
            sources: Vec::new(),
            status: None,
            backoff: None,
            events,
        }
    }

    fn at(&self) -> String {
        format!("{}:{}", self.settings.host.trim(), self.settings.port)
    }
}

/// The worker's state, apart from the OS: tests drive it with a mocked HID writer.
pub struct Worker {
    bundled: Catalog,
    local: Catalog,
    local_path: Option<PathBuf>,
    catalog: Catalog,
    writers: Writers,
    lamp_arrays: LampArrays,
    lamp_info: BTreeMap<(u16, u16), LampArrayDesc>,
    lamp_opener: LampOpener,
    /// Windows' background controller (package identity, #179): a device Windows gives
    /// Foxglove gets its resting look even when Foxglove set nothing on it yet.
    background: bool,
    found: Vec<Found>,
    unknown: Vec<Unknown>,
    /// Keyboards' own LampArrays, from the last scan (#754).
    keyboard_lamps: Vec<pcl::KeyboardLampArray>,
    /// The catalog changed: scan again, without putting colours back.
    pub rescan: bool,
    drivers: BTreeMap<String, Veiled>,
    /// The lights are to be dark ([`lights_dark`]).
    dark: bool,
    /// Dark because the PC is going to sleep: a device's `sleep` counts, not its `away`.
    asleep: bool,
    /// [`Msg::HandBack`] was handled: nothing goes dark any more.
    quitting: bool,
    pub settings: Settings,
    saver: Saver,
    /// [`Settings::followed`] as the store last took it: what a next start finds.
    followed_saved: BTreeMap<String, String>,
    /// What the keyboard last reported it shows ("Match keyboard" follows it).
    follow: Option<KeyboardLights>,
    conflicts: Vec<Conflicting>,
    /// The last result, wherever it shows ([`Snapshot::status`]).
    status: Option<Status>,
    /// Each place's latest result ([`Snapshot::results`]).
    results: Vec<Status>,
    /// Settings changed and need saving.
    pub dirty: bool,
    /// A scene holds the lights: each board's colours from before it, by key.
    scene: Option<BTreeMap<String, Vec<Option<Rgb>>>>,
    /// A scene write failed once already (logged once per scene).
    scene_error: bool,
    /// The last write to each Dynamic Lighting device, by key (#691's health signal).
    lamp_applies: BTreeMap<String, super::lamp_health::Apply>,
    /// The last HID enumeration, for placing OpenRGB's list beside it without another one.
    hid: Vec<pcl::HidEntry>,
    openrgb: OpenRgb,
    /// OpenRGB's list changed: place it again, with the HID devices as last enumerated.
    pub relist: bool,
    /// The OpenRGB settings changed and need saving (`[openrgb]`).
    pub openrgb_dirty: bool,
    /// Try connecting to OpenRGB again after this wait (the bounded backoff's next step).
    pub openrgb_retry: Option<Duration>,
    /// The keyboard's own LampArray, opened for the Keyboard card while Windows Dynamic
    /// Lighting holds the keyboard's lights (#749 b).
    keyboard_lamp: Option<KeyboardLamp>,
    /// Whether `foxglove.lights` is handed to another module: the keyboard is then not
    /// written ([`super::features`]).
    keyboard_released: fn() -> bool,
    /// Whether the worker is held only because `hideout.pclights` is handed off, with Foxglove
    /// not paused: no new writes, but the keyboard's lights are still put back (#1568).
    only_pc_lights_released: fn() -> bool,
    /// Where leases' colours go and which boards are lease targets (`board_sources`); no sink,
    /// no lease targets.
    lease_sink: Option<Arc<dyn super::board_sources::Sink>>,
    leaseable: BTreeSet<String>,
    /// Each board a lease draws on, by key: its colours from before the lease.
    leased: BTreeMap<String, Vec<Option<Rgb>>>,
}

/// The Keyboard card's pick while a scene draws the held keyboard through Windows (#768).
const SCENE_FIRST: &str = "a scene is running; this look shows when it ends";

/// The Keyboard card while an app in Hideout holds its lights, or the PC lights that hold the
/// worker's writes (#1568). At most [`super::theme::BAR_MAX_CHARS`].
const HIDEOUT_HAS_LIGHTS: &str = "An app in Hideout has the lights. Turn it off to set them.";

/// The keyboard's own LampArray as the Lights worker draws it (#749 b): the same host handle as
/// any Dynamic Lighting device's, opened by the same opener, one colour on every lamp.
struct KeyboardLamp {
    key: String,
    name: String,
    handle: Box<dyn pcl::LampHandle>,
    /// What Foxglove last set on it (the pick, before calibration), put back when Windows lets
    /// Foxglove drive it again.
    shown: Option<Rgb>,
    /// The keyboard's calibration key; `None` sends the pick as it is.
    calibration: Option<String>,
}

impl KeyboardLamp {
    /// A pick as the lamps are sent it: through the keyboard's colour calibration (as its
    /// host-link colour is), off left dark.
    fn sent(&self, pick: Rgb) -> Rgb {
        match &self.calibration {
            Some(cal) if pick != pcl::BLACK => rgb(super::calibrate::on_device(
                cal,
                None,
                [pick.r, pick.g, pick.b],
            )),
            _ => pick,
        }
    }
}

impl Worker {
    pub fn new(
        bundled: Catalog,
        local_path: Option<PathBuf>,
        settings: Settings,
        writers: Writers,
        lamp_arrays: LampArrays,
    ) -> Self {
        let local = local_path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|text| {
                Catalog::parse(&text).unwrap_or_else(|e| {
                    eprintln!("Foxglove: lighting-catalog.local.toml: {e}");
                    Catalog::default()
                })
            })
            .unwrap_or_default();
        Self {
            catalog: bundled.clone().with_local(&local),
            bundled,
            local,
            local_path,
            writers,
            lamp_arrays,
            lamp_info: BTreeMap::new(),
            lamp_opener: Box::new(|_| None),
            background: false,
            found: Vec::new(),
            unknown: Vec::new(),
            keyboard_lamps: Vec::new(),
            rescan: false,
            drivers: BTreeMap::new(),
            dark: false,
            asleep: false,
            quitting: false,
            followed_saved: settings.followed.clone(),
            settings,
            saver: Box::new(|_| Ok(())),
            follow: None,
            conflicts: Vec::new(),
            status: None,
            results: Vec::new(),
            dirty: false,
            scene: None,
            scene_error: false,
            lamp_applies: BTreeMap::new(),
            hid: Vec::new(),
            openrgb: OpenRgb::new(openrgb::Settings::default(), Arc::new(|_, _| {})),
            relist: false,
            openrgb_dirty: false,
            openrgb_retry: None,
            keyboard_lamp: None,
            keyboard_released: || super::features::is_off("foxglove.lights"),
            only_pc_lights_released: || {
                !super::pause::paused() && super::features::is_off("hideout.pclights")
            },
            lease_sink: None,
            leaseable: BTreeSet::new(),
            leased: BTreeMap::new(),
        }
    }

    /// Makes the boards a scan opens lease targets, drawing through `sink`.
    pub fn with_lease_sink(mut self, sink: Arc<dyn super::board_sources::Sink>) -> Self {
        self.lease_sink = Some(sink);
        self
    }

    /// Saves the settings through `saver` ([`Self::save`]); without one they stay in memory.
    pub fn with_saver(mut self, saver: Saver) -> Self {
        self.saver = saver;
        self
    }

    /// Writes the settings if they changed. A failed write is logged; the next change, or the
    /// next dark that needs a followed colour, tries again.
    pub fn save(&mut self) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        match (self.saver)(&self.settings) {
            Ok(()) => self.followed_saved = self.settings.followed.clone(),
            Err(e) => eprintln!("Foxglove: can't save the PC lighting settings: {e}"),
        }
    }

    /// Keeps [`Settings::followed`] current: the keyboard's colour for each device that
    /// matches it (an effect that can't be matched leaves the last one), none for the others.
    /// No new colour while a scene runs: the keyboard shows the scene's then.
    fn remember_followed(&mut self) {
        let own = self.follow.filter(|_| self.scene.is_none());
        let now = own.and_then(|k| k.colors(1));
        let now = now.and_then(|c| c.first().copied()).map(hex);
        let Settings { devices, followed } = &mut self.settings;
        let before = followed.len();
        followed.retain(|key, _| devices.get(key).is_some_and(|s| s.match_keyboard));
        let mut changed = followed.len() != before;
        if let Some(colour) = now {
            for (key, _) in devices.iter().filter(|(_, s)| s.match_keyboard) {
                if followed.get(key) != Some(&colour) {
                    followed.insert(key.clone(), colour.clone());
                    changed = true;
                }
            }
        }
        self.dirty |= changed;
    }

    /// OpenRGB's settings (the store's `[openrgb]`), and where its connection's news goes. It
    /// connects on [`Msg::OpenRgbConnect`], not here.
    pub fn with_openrgb(mut self, settings: openrgb::Settings, events: OpenRgbEvents) -> Self {
        self.openrgb = OpenRgb::new(settings, events);
        self
    }

    /// The OpenRGB settings as they are now (to save).
    pub fn openrgb_settings(&self) -> &openrgb::Settings {
        &self.openrgb.settings
    }

    /// Places OpenRGB's list again beside the HID devices as last enumerated (no new
    /// enumeration): arrivals get their saved colours back.
    pub fn relist(&mut self, running: &mut dyn FnMut(&[&str]) -> bool, paused: bool) {
        let hid = std::mem::take(&mut self.hid);
        self.scan(&hid, running, paused, true);
    }

    /// Connects when the setting is on (a connection already open stays, unless `fresh`);
    /// closes when it's off. The list follows on [`Self::relist`].
    fn openrgb_connect(&mut self, fresh: bool) {
        if self.openrgb.client.is_some() && !fresh {
            return;
        }
        let had = self.openrgb.client.take().is_some() || !self.openrgb.sources.is_empty();
        self.openrgb.sources.clear();
        self.openrgb.conn += 1;
        if !self.openrgb.settings.enabled {
            self.openrgb.status = None;
            self.openrgb.backoff = None;
            self.relist |= had;
            return;
        }
        // A lab run whose case didn't name the lights connects to no lighting server (#1528);
        // the worker's unit tests have their own fake one.
        if !cfg!(test) && !super::lab_run::lights() {
            self.openrgb.status = None;
            self.openrgb.backoff = None;
            self.relist |= had;
            return;
        }
        let conn = self.openrgb.conn;
        let events = Arc::clone(&self.openrgb.events);
        match openrgb::connect(&self.openrgb.settings, move |e| events(conn, e)) {
            Ok(Some(client)) => {
                self.openrgb.backoff = None;
                self.openrgb.client = Some(client);
                self.openrgb_list();
            }
            Ok(None) => {}
            Err(e) => {
                let why = format!("Can't reach OpenRGB at {} ({e})", self.openrgb.at());
                self.openrgb_failed(why);
            }
        }
        self.relist = true;
    }

    /// Reads OpenRGB's controllers. A list that changed while being read waits for the push
    /// that announced it.
    fn openrgb_list(&mut self) {
        let Some(client) = &self.openrgb.client else {
            return;
        };
        match openrgb::list(client) {
            Ok(sources) => {
                let n = sources.len();
                self.openrgb.sources = sources;
                self.openrgb.status = Some(format!(
                    "Connected to OpenRGB at {}: {n} device{}",
                    self.openrgb.at(),
                    if n == 1 { "" } else { "s" }
                ));
            }
            Err(DeviceError::Busy(_)) => {}
            Err(e) => {
                self.openrgb.status = Some(format!("OpenRGB's device list: {e}"));
            }
        }
        self.relist = true;
    }

    /// The connection failed or ended: says why, and tries again only if the user asked to,
    /// at most the backoff's few times.
    fn openrgb_failed(&mut self, why: String) {
        self.openrgb.client = None;
        if self.openrgb.backoff.is_none() {
            self.openrgb.backoff = self.openrgb.settings.backoff();
        }
        let wait = self.openrgb.backoff.as_mut().and_then(Iterator::next);
        self.openrgb.status = Some(match (wait, self.openrgb.settings.reconnect) {
            (Some(w), _) => format!("{why}; trying again in {} s", w.as_secs()),
            (None, true) => format!("{why}; stopped trying"),
            (None, false) => why,
        });
        self.openrgb_retry = wait;
    }

    /// OpenRGB's news, from the connection open now.
    fn openrgb_event(&mut self, conn: u64, event: openrgb::Event) {
        if conn != self.openrgb.conn || self.openrgb.client.is_none() {
            return;
        }
        match event {
            openrgb::Event::DeviceListUpdated => self.openrgb_list(),
            openrgb::Event::Disconnected => {
                self.openrgb.sources.clear();
                self.relist = true;
                self.openrgb_failed("OpenRGB closed the connection".into());
            }
        }
    }

    /// Drives Dynamic Lighting devices through `opener` (#691); without one they are listed only.
    /// As Windows' background light controller (package identity, #179).
    pub fn with_background(mut self, background: bool) -> Self {
        self.background = background;
        self
    }

    pub fn with_lamp_opener(mut self, opener: LampOpener) -> Self {
        self.lamp_opener = opener;
        self
    }

    /// A new enumeration: opens drivers for arrivals and puts their saved colours back (unless
    /// an app the catalog names as the device's conflict is running), and drops the ones that
    /// went. `running` says whether any of some exe names runs now; it is asked only here, for
    /// the found devices' conflicts.
    /// `restore`: false after a catalog change, which isn't a board arriving.
    pub fn scan(
        &mut self,
        hid: &[pcl::HidEntry],
        running: &mut dyn FnMut(&[&str]) -> bool,
        paused: bool,
        restore: bool,
    ) {
        let mut now = pcl::discover(&self.catalog, hid);
        self.hid = hid.to_vec();
        // OpenRGB's controllers, as last listed (#471).
        now.extend(self.openrgb.sources.iter().map(openrgb::found));
        // Each app's processes are looked for once a scan, however many devices name it.
        let mut asked: BTreeMap<Vec<String>, bool> = BTreeMap::new();
        let mut conflicts = Vec::new();
        // Only where Foxglove sets colours: an app can't override Foxglove on a device it can't
        // drive yet (the 45L cooler's LCD helper runs all the time, #614).
        for f in now.iter().filter(|f| f.control != Control::NotYet) {
            for c in &f.conflicts {
                let runs = *asked.entry(c.processes.clone()).or_insert_with(|| {
                    let names: Vec<&str> = c.processes.iter().map(String::as_str).collect();
                    running(&names)
                });
                if runs {
                    conflicts.push(Conflicting {
                        app: c.app.clone(),
                        device: f.name.clone(),
                        key: f.key.clone(),
                        hint: c.hint.clone(),
                    });
                }
            }
        }
        self.conflicts = conflicts;
        self.unknown = pcl::unknown(&self.catalog, hid);
        self.keyboard_lamps = pcl::keyboard_lamp_arrays(hid);
        // The keyboard's LampArray went (unplugged, or another keyboard): let it go.
        if self
            .keyboard_lamp
            .as_ref()
            .is_some_and(|k| self.keyboard_lamp_array(&k.key).is_none())
        {
            self.keyboard_lamp = None;
        }
        // A LampArray not read yet: read them all once (Windows), then reuse.
        let unread = now.iter().any(|f| {
            f.control == Control::LampArray && !self.lamp_info.contains_key(&(f.vid, f.pid))
        });
        if unread {
            for desc in (self.lamp_arrays)() {
                self.lamp_info.insert((desc.vid, desc.pid), desc);
            }
        }
        // Its lamps are its zones (#691): one each, named by purpose, at its position.
        for f in &mut now {
            if let (Control::LampArray, Some(desc)) =
                (f.control, self.lamp_info.get(&(f.vid, f.pid)))
            {
                f.caps = LightCaps::from_lamp_array(desc.info);
                f.zones = pcl::lamp_array::lamp_zones(&desc.lamps);
                f.size = desc.size;
            }
        }
        // Same device, same interface, same catalog entry: keep its driver.
        let same = |o: &Found, f: &Found| {
            o.key == f.key && o.path == f.path && o.zones == f.zones && o.control == f.control
        };
        self.drivers.retain(|key, _| {
            now.iter()
                .any(|f| &f.key == key && self.found.iter().any(|o| same(o, f)))
        });
        for f in &now {
            let arrived = !self.found.iter().any(|o| same(o, f));
            if !arrived || f.control == Control::NotYet {
                continue;
            }
            let opened = match f.control {
                // A Dynamic Lighting device, its lamps read: the host's handle on it (#691).
                Control::LampArray if f.zones.is_empty() => continue,
                Control::LampArray => match (self.lamp_opener)(f) {
                    Some(handle) => pcl::open_lamp_array(f, handle),
                    None => continue,
                },
                Control::OpenRgb => {
                    let source = self.openrgb.sources.iter().find(|s| s.key == f.key);
                    match (&self.openrgb.client, source) {
                        (Some(client), Some(s)) => openrgb::open(Arc::clone(client), s),
                        _ => continue,
                    }
                }
                _ => (self.writers)(&f.path).and_then(|w| pcl::open(f, w)),
            };
            match opened {
                Ok(driver) => {
                    self.drivers.insert(f.key.clone(), Veiled::new(driver));
                    let fought = self.conflicts.iter().any(|c| c.key == f.key);
                    // Arriving in the dark: dark first, so the restore only records what it
                    // comes back to.
                    if self.dark && !paused {
                        match self.darken_board(f) {
                            Ok(()) => eprintln!("Foxglove: PC lights: dark on arrival: {}", f.name),
                            Err(why) => {
                                eprintln!("Foxglove: PC lights: left alone: {} ({why})", f.name)
                            }
                        }
                    }
                    if restore && !fought && !paused {
                        self.restore(f);
                    }
                }
                Err(e) => eprintln!("Foxglove: can't open {}: {e}", f.name),
            }
        }
        // A device that went takes its row's result with it (the list stays one per place).
        self.results.retain(|r| match &r.place {
            Place::Row(key) => now.iter().any(|f| &f.key == key),
            _ => true,
        });
        self.found = now;
        self.leased.retain(|key, _| self.drivers.contains_key(key));
        if let Some(sink) = &self.lease_sink {
            let boards =
                super::board_sources::boards(&self.found, |k| self.drivers.contains_key(k));
            super::board_sources::sync(&mut self.leaseable, &boards, sink);
        }
    }

    /// The colour a board's zone shows now (by VID/PID and zone number), as sent: what
    /// Foxglove knows, else what the user saved for it, through the zone's calibration (the
    /// zone test writes it back raw).
    fn known_color(&self, vid: u16, pid: u16, zone: u8) -> Option<Rgb> {
        self.found
            .iter()
            .filter(|f| (f.vid, f.pid) == (vid, pid))
            .find_map(|f| {
                let i = f.zones.iter().position(|z| z.id == zone)?;
                let asked = self.drivers.get(&f.key)?.colors().get(i).copied().flatten();
                let asked = asked.or_else(|| self.saved_colors(f).get(i).copied().flatten())?;
                Some(foxglove_devices::calibration::global().rgb(
                    &f.key,
                    Some(&zone.to_string()),
                    f.calibration.as_ref(),
                    asked,
                ))
            })
    }

    /// The colours the user chose for a device, per zone. While it matches the keyboard: the
    /// keyboard's colour, or the last one followed when there is none to follow. Else the
    /// saved ones (`None` where nothing was saved).
    fn saved_colors(&self, f: &Found) -> Vec<Option<Rgb>> {
        if self.matching(&f.key) {
            if let Some(colors) = self.follow.and_then(|k| k.colors(f.zones.len())) {
                return colors.into_iter().map(|c| Some(rgb(c))).collect();
            }
            if let Some(c) = self.last_followed(&f.key) {
                return vec![Some(c); f.zones.len()];
            }
        }
        self.own_colors(f)
    }

    /// What a next start can put back, per zone: the last followed colour of a device that
    /// matches the keyboard, once the store has it, else the user's saved colours.
    fn stored_colors(&self, f: &Found) -> Vec<Option<Rgb>> {
        let key = &f.key;
        if self.matching(key) && self.settings.followed.get(key) == self.followed_saved.get(key) {
            if let Some(c) = self.last_followed(key) {
                return vec![Some(c); f.zones.len()];
            }
        }
        self.own_colors(f)
    }

    fn matching(&self, key: &str) -> bool {
        self.settings
            .devices
            .get(key)
            .is_some_and(|s| s.match_keyboard)
    }

    fn last_followed(&self, key: &str) -> Option<Rgb> {
        parse_hex(self.settings.followed.get(key)?).map(rgb)
    }

    /// The user's saved colours alone, per zone.
    fn own_colors(&self, f: &Found) -> Vec<Option<Rgb>> {
        let saved = self.settings.devices.get(&f.key);
        f.zones
            .iter()
            .map(|z| {
                let hex = saved?.colors.get(&z.id.to_string())?;
                parse_hex(hex).map(rgb)
            })
            .collect()
    }

    /// Puts an action's result where it was asked for ([`Status`]), replacing only that
    /// place's.
    fn say(&mut self, place: Place, tone: Tone, text: impl Into<String>) {
        let st = Status::new(place, tone, text);
        put(&mut self.results, st.clone());
        self.status = Some(st);
    }

    /// The display's state as the worker starts, before its first scan.
    fn read_display(&mut self, off: impl FnOnce() -> bool) {
        self.dark = off();
    }

    /// Writes the user's own catalog and rebuilds the merged one.
    fn save_local(&mut self) {
        self.catalog = self.bundled.clone().with_local(&self.local);
        self.rescan = true;
        let Some(path) = &self.local_path else {
            return;
        };
        let tmp = path.with_extension("toml.tmp");
        let result =
            std::fs::write(&tmp, self.local.to_toml()).and_then(|()| std::fs::rename(&tmp, path));
        if let Err(e) = result {
            self.say(
                Place::Card,
                Tone::Problem,
                format!("Can't save {}: {e}", path.display()),
            );
        }
    }

    /// Saved colours (or the followed colour) back on a board that just arrived.
    fn restore(&mut self, f: &Found) {
        let colors: Vec<(usize, Rgb)> = self
            .saved_colors(f)
            .into_iter()
            .enumerate()
            .filter_map(|(i, c)| Some((i, c?)))
            .collect();
        if !colors.is_empty() {
            if let Some(d) = self.drivers.get_mut(&f.key) {
                if let Err(e) = d.set_zones(&colors) {
                    eprintln!("Foxglove: {}: {e}", f.name);
                }
            }
        }
        self.effect_start(&f.key, Some(f));
    }

    /// Takes one board dark, keeping what it showed. `Err`: why it is left alone, or why the
    /// dark didn't take. Changes no setting; a followed colour the store lacks is saved first.
    fn darken_board(&mut self, f: &Found) -> Result<(), NotDark> {
        let left = |why: &str| Err(NotDark::Left(why.into()));
        if let Some(c) = self.conflicts.iter().find(|c| c.key == f.key) {
            return left(&format!("{} is running", c.app));
        }
        // A followed colour counts only once the store has it.
        if self.settings.followed.get(&f.key) != self.followed_saved.get(&f.key) {
            self.dirty = true;
            self.save();
        }
        let saved = self.stored_colors(f);
        let effect = self.saved_effect(&f.key).is_some();
        let leased = self.leased.contains_key(&f.key);
        let Some(d) = self.drivers.get_mut(&f.key) else {
            return left("not open");
        };
        let away = if self.asleep { f.sleep } else { f.away };
        let Some(mut colors) = pcl::dark_colours(away, &f.zones, d.zones().len()) else {
            // Held all the same: what is written meanwhile waits for the wake.
            d.hold();
            return left("left to its firmware");
        };
        let lamps = f.control == Control::LampArray;
        if lamps && !d.lamp_access().is_some_and(|a| a.available && a.enabled) {
            d.hold();
            return left("Windows doesn't let Foxglove drive it now");
        }
        // Only what a next start can bring back goes dark: a saved colour (a followed one
        // included), or every zone with a saved effect. A colour only in memory (a scene, a
        // preview) would be lost with the process, and the zone left black. The exception is a
        // leased board: its known colours go dark, and a quit writes them back
        // ([`Msg::HandBack`]).
        let known = d.colors();
        colors.retain(|&(i, _)| {
            effect
                || saved.get(i).is_some_and(Option::is_some)
                || (leased && known.get(i).is_some_and(Option::is_some))
        });
        if colors.is_empty() {
            d.hold();
            return left("no colours known to bring back");
        }
        d.darken(&colors)
            .map_err(|e| NotDark::Failed(e.to_string()))
    }

    /// The display is off after a sleep: a board `away` leaves to its firmware gets back what
    /// the sleep darkened, and is held again.
    fn give_back_own(&mut self) {
        let own: Vec<String> = self
            .driven()
            .into_iter()
            .filter(|f| f.away == pcl::DeviceAway::Own)
            .map(|f| f.key)
            .filter(|key| self.drivers.get(key).is_some_and(Veiled::owed))
            .collect();
        if own.is_empty() {
            return;
        }
        for key in &own {
            if let Some(d) = self.drivers.get_mut(key) {
                d.lift();
            }
        }
        self.write_back(true, "after the resume, the display still off");
        for key in &own {
            if let Some(d) = self.drivers.get_mut(key) {
                d.hold();
            }
        }
    }

    /// The display went off: every board Foxglove drives and can bring back goes dark, once.
    /// Gives the log line. Nothing is written while paused.
    pub fn go_dark(&mut self, paused: bool) -> String {
        if self.quitting {
            return "PC lights: nothing to darken (Foxglove is quitting)".into();
        }
        self.dark = true;
        if paused {
            return "PC lights: nothing to darken (Foxglove is paused)".into();
        }
        let (mut set, mut left) = (Vec::new(), Vec::new());
        for f in self.driven() {
            match self.darken_board(&f) {
                Ok(()) => set.push(f.name),
                Err(why) => left.push(format!("{} ({why})", f.name)),
            }
        }
        if set.is_empty() {
            if left.is_empty() {
                left.push("no device Foxglove drives".into());
            }
            return format!("PC lights: nothing to darken ({})", left.join(", "));
        }
        let mut line = format!(
            "PC lights: dark, the display is off: {} set ({})",
            set.len(),
            set.join(", ")
        );
        if !left.is_empty() {
            line.push_str(&format!("; left alone: {}", left.join(", ")));
        }
        line
    }

    /// The boards Foxglove drives now.
    fn driven(&self) -> Vec<Found> {
        self.found
            .iter()
            .filter(|f| f.control != Control::NotYet && self.drivers.contains_key(&f.key))
            .cloned()
            .collect()
    }

    /// The PC is going to sleep: [`Self::go_dark`] by each device's `sleep`, in
    /// [`sleep_rank`] order, while the ask's time lasts. A board the time runs out before is
    /// held and not written. The asker logs how far it got; this gives the line saying why
    /// boards weren't set, if any.
    pub fn go_sleep(&mut self, paused: bool, ask: &SleepAsk) -> Option<String> {
        let nothing = |why: &str| {
            ask.expect(Vec::new());
            ask.finish();
            Some(format!("PC lights: nothing to darken ({why})"))
        };
        if self.quitting {
            return nothing("Foxglove is quitting");
        }
        (self.dark, self.asleep) = (true, true);
        if paused {
            return nothing("Foxglove is paused");
        }
        let mut boards = self.driven();
        if boards.is_empty() {
            return nothing("no device Foxglove drives");
        }
        boards.sort_by_key(|f| sleep_rank(f.control));
        ask.expect(boards.iter().map(|f| f.name.clone()).collect());
        let mut left = Vec::new();
        for f in &boards {
            if ask.late() {
                if let Some(d) = self.drivers.get_mut(&f.key) {
                    d.hold();
                }
                continue;
            }
            match self.darken_board(f) {
                Ok(()) => ask.set(&f.name),
                Err(why) => {
                    match why {
                        NotDark::Left(_) => ask.left(&f.name),
                        NotDark::Failed(_) => ask.failed(&f.name),
                    }
                    left.push(format!("{} ({why})", f.name));
                }
            }
        }
        ask.finish();
        (!left.is_empty()).then(|| format!("PC lights: not set at sleep: {}", left.join(", ")))
    }

    /// The PC woke: every board Foxglove drives is written again, and how many took it. The
    /// board may have lost its look in sleep while the driver still holds what it last sent,
    /// so this writes whatever the driver says: the device's own effect if it is set to play
    /// one (started once, not drawn over first), else the colours Foxglove knows it shows (a
    /// preview or a followed colour included), else the saved ones. A board that was taken
    /// dark comes back from what is current, a running scene's frame or a lease's colours
    /// included; any other is left to its scene or lease. None while paused, or on one a
    /// vendor's app that is running sets (as of the last scan). The keyboard card's pick on
    /// the keyboard's LampArray also comes back while only PC lights are handed off.
    pub fn woke(&mut self, paused: bool) -> usize {
        (self.dark, self.asleep) = (false, false);
        self.drivers.values_mut().for_each(Veiled::lift);
        // The keyboard card's pick: its LampArray was drawn black with the display off or at
        // sleep (#1568). Not counted below, which is the other devices.
        self.keyboard_lamp_back(paused);
        if paused {
            return 0;
        }
        self.write_back(false, "after the display woke")
    }

    /// [`Self::woke`]'s writes; `only_owed`: just the boards taken dark, or with a write held
    /// back from them.
    fn write_back(&mut self, only_owed: bool, when: &str) -> usize {
        let scene = self.scene.is_some();
        let due: Vec<Found> = self
            .found
            .iter()
            .filter(|f| {
                let Some(d) = self.drivers.get(&f.key) else {
                    return false;
                };
                let free = !scene && !self.leased.contains_key(&f.key);
                f.control != Control::NotYet
                    && !d.held()
                    && (d.due() || (free && !only_owed))
                    && !self.conflicts.iter().any(|c| c.key == f.key)
            })
            .cloned()
            .collect();
        let mut written = 0;
        let mut back = Vec::new();
        for f in &due {
            let effect = self.effect_wanted(&f.key, Some(f), true);
            let saved = self.saved_colors(f);
            let Some(d) = self.drivers.get_mut(&f.key) else {
                continue;
            };
            let owed = d.owed();
            let result = if let Some((name, colors)) = effect {
                d.set_effect(&name, &colors)
            } else {
                let known = d.colors();
                let colors: Vec<(usize, Rgb)> = (0..f.zones.len())
                    .filter_map(|i| {
                        let c = known.get(i).copied().flatten();
                        Some((i, c.or(saved.get(i).copied().flatten())?))
                    })
                    .collect();
                // A darkened board is written even so: its zones fall back to white.
                if colors.is_empty() && !owed {
                    continue;
                }
                d.set_zones(&colors)
            };
            match result {
                Ok(()) => {
                    written += 1;
                    if owed {
                        back.push(f.name.clone());
                    }
                    self.came_back(&f.name);
                }
                Err(e) if owed => {
                    eprintln!(
                        "Foxglove: PC lights: back on {when}: {} failed: {e}",
                        f.name
                    )
                }
                Err(e) => eprintln!("Foxglove: {}: {e}", f.name),
            }
        }
        if !back.is_empty() {
            eprintln!("Foxglove: PC lights: back on {when}: {}", back.join(", "));
        }
        written
    }

    /// Clears the card's [`not_back`] line once a write to that board takes.
    fn came_back(&mut self, name: &str) {
        let line = not_back(name);
        self.results.retain(|r| **r != *line);
        if self.status.as_ref().is_some_and(|s| **s == *line) {
            self.status = None;
        }
    }

    /// Foxglove is quitting: no board is left dark, or waiting for a write it was held back
    /// from. A scene or a lease still on such a board ends first, recorded under the hold, so
    /// the one write puts on what the board goes back to. Nothing at all with nothing due.
    fn quit_dark(&mut self) {
        self.quitting = true;
        (self.dark, self.asleep) = (false, false);
        let due: Vec<String> = self
            .drivers
            .iter()
            .filter(|(_, d)| d.due())
            .map(|(key, _)| key.clone())
            .collect();
        if due.is_empty() {
            self.drivers.values_mut().for_each(Veiled::lift);
            return;
        }
        for key in &due {
            if let Some(d) = self.drivers.get_mut(key) {
                d.hold();
            }
        }
        if self
            .scene
            .as_ref()
            .is_some_and(|s| due.iter().any(|k| s.contains_key(k)))
        {
            self.scene_end();
        }
        for key in &due {
            let Some(before) = self.leased.remove(key) else {
                continue;
            };
            let saved = self
                .found
                .iter()
                .find(|f| &f.key == key)
                .map(|f| self.saved_colors(f))
                .unwrap_or_default();
            if let Some(d) = self.drivers.get_mut(key) {
                // Held: only recorded, so it can't fail.
                let _ = d.set_zones(&pcl::restore_colors(&before, &saved));
            }
        }
        self.drivers.values_mut().for_each(Veiled::lift);
        self.write_back(true, "for the quit");
    }

    /// After the second try: says which boards still lack their colours.
    fn say_not_back(&mut self) {
        let names: Vec<String> = self
            .drivers
            .iter()
            // One a vendor's app took over meanwhile is that app's now.
            .filter(|(key, d)| d.owed() && !self.conflicts.iter().any(|c| &c.key == *key))
            .map(|(_, d)| d.name().to_string())
            .collect();
        for name in names {
            self.say(Place::Card, Tone::Problem, not_back(&name));
        }
    }

    /// The effect of its own a device is set to play, if its driver offers it.
    fn saved_effect(&self, key: &str) -> Option<pcl::OnboardEffect> {
        let name = self.settings.devices.get(key)?.effect.as_ref()?;
        let offered = self.drivers.get(key)?.effects();
        offered.into_iter().find(|e| &e.name == name)
    }

    /// The effect a device is set to play but doesn't (a steady colour was written over it, or
    /// it just arrived), with each zone's colours for it: the zone's own colour, or the
    /// spectrum. `None` while a scene or a lease holds the lights: their end asks again.
    /// `arriving`: the device, while a scan is still listing it.
    fn effect_due(&self, key: &str, arriving: Option<&Found>) -> Option<DueEffect> {
        self.effect_wanted(key, arriving, false)
    }

    /// [`Self::effect_due`]; `again`: also when the driver says it plays already (a wake: the
    /// board may not).
    fn effect_wanted(&self, key: &str, arriving: Option<&Found>, again: bool) -> Option<DueEffect> {
        let effect = self.saved_effect(key)?;
        if self.scene.is_some() || self.leased.contains_key(key) {
            return None;
        }
        let d = self.drivers.get(key)?;
        if !again && d.effect().as_deref() == Some(effect.name.as_str()) {
            return None;
        }
        let colors = if effect.own_colours {
            let f = arriving.or_else(|| self.found.iter().find(|f| f.key == key))?;
            pcl::restore_colors(&d.colors(), &self.saved_colors(f))
                .into_iter()
                .map(|(i, c)| (i, vec![c]))
                .collect()
        } else {
            (0..d.zones().len())
                .map(|i| (i, pcl::SPECTRUM.to_vec()))
                .collect()
        };
        Some((effect.name, colors))
    }

    /// Starts the effect a device is set to play, if it isn't playing ([`Self::effect_due`]).
    /// `None`: nothing was due.
    fn effect_again(&mut self, key: &str) -> Option<foxglove_devices::Result<()>> {
        self.effect_start(key, None)
    }

    fn effect_start(
        &mut self,
        key: &str,
        arriving: Option<&Found>,
    ) -> Option<foxglove_devices::Result<()>> {
        let (name, colors) = self.effect_due(key, arriving)?;
        let d = self.drivers.get_mut(key)?;
        let result = d.set_effect(&name, &colors);
        if let Err(e) = &result {
            eprintln!("Foxglove: {}: {name}: {e}", d.name());
        }
        Some(result)
    }

    /// The devices whose own effect a request may have drawn over: asked again after it.
    fn effect_keys(&self, msg: &Msg) -> Vec<String> {
        let set = |all: bool| {
            self.settings
                .devices
                .iter()
                .filter(|(_, s)| s.effect.is_some() && (all || s.match_keyboard))
                .map(|(k, _)| k.clone())
                .collect()
        };
        match msg {
            Msg::Set { key, .. }
            | Msg::Off(key)
            | Msg::Identify(key)
            | Msg::Match(key, _)
            | Msg::Recalibrate(key)
            | Msg::LeaseEnd(key) => vec![key.clone()],
            Msg::SceneEnd => set(true),
            Msg::Keyboard(_) => set(false),
            _ => Vec::new(),
        }
    }

    /// Steady colours on a device that plays an effect of its own it isn't set to play any
    /// more: the colours Foxglove knows, else the saved ones. Nothing while a scene or a lease
    /// holds it (it shows steady colours already).
    fn steady(&mut self, key: &str) {
        let Some(d) = self.drivers.get(key) else {
            return;
        };
        if d.effect().is_none() || self.scene.is_some() || self.leased.contains_key(key) {
            return;
        }
        let saved = self
            .found
            .iter()
            .find(|f| f.key == key)
            .map(|f| self.saved_colors(f))
            .unwrap_or_default();
        let colors = pcl::restore_colors(&d.colors(), &saved);
        self.write(key, "Steady colours", |d| d.set_zones(&colors), false);
    }

    /// The user's pick of a device's own effect ([`Msg::Effect`]).
    fn pick_effect(&mut self, key: &str, effect: Option<String>) {
        let row = Place::Row(key.to_string());
        let Some(d) = self.drivers.get(key) else {
            self.say(row, Tone::Problem, "That device isn't connected now");
            return;
        };
        let dev = d.name().to_string();
        let offered = d.effects();
        let spec = match &effect {
            None => None,
            Some(name) => match offered.into_iter().find(|e| &e.name == name) {
                Some(spec) => Some(spec),
                None => {
                    let text = format!("{dev} has no effect of its own called {name}");
                    self.say(row, Tone::Problem, text);
                    return;
                }
            },
        };
        let saved = self.settings.devices.entry(key.to_string()).or_default();
        let before = saved.clone();
        saved.effect = effect;
        // An effect in colours of its own can't show the keyboard's.
        let mut unmatched = "";
        if spec.as_ref().is_some_and(|s| !s.own_colours) && saved.match_keyboard {
            saved.match_keyboard = false;
            unmatched = " (Match keyboard off)";
        }
        self.dirty = true;
        let Some(spec) = spec else {
            self.steady(key);
            // A write that failed says so itself.
            if self.drivers.get(key).is_some_and(|d| d.effect().is_none()) {
                self.say(row, Tone::Done, format!("{dev}: steady colours"));
            }
            return;
        };
        let name = spec.name;
        if self.scene.is_some() {
            let text = format!("{dev}: {name} starts when the scene ends");
            self.say(row, Tone::Note, text);
            return;
        }
        if self.leased.contains_key(key) {
            let text = format!("{dev}: {name} starts once nothing else draws on it");
            self.say(row, Tone::Note, text);
            return;
        }
        match self.effect_again(key) {
            Some(Err(e)) => {
                // Not started: the pick isn't kept.
                self.settings.devices.insert(key.to_string(), before);
                let text = match e {
                    DeviceError::Disconnected => format!("{dev}: not connected"),
                    e => format!("{dev}: {e}"),
                };
                self.say(row, Tone::Problem, text);
            }
            _ => self.say(row, Tone::Done, format!("{dev}: {name}{unmatched}")),
        }
    }

    /// Handles one request. `paused` refuses writes (#404); `wait` sleeps between identify
    /// steps.
    pub fn handle(&mut self, msg: Msg, paused: bool, wait: &mut dyn FnMut(std::time::Duration)) {
        let drawn_over = self.effect_keys(&msg);
        let gives_back = matches!(msg, Msg::SceneEnd | Msg::LeaseEnd(_));
        self.handle_inner(msg, paused, wait);
        self.remember_followed();
        // A device set to play an effect of its own plays it again once the steady colours
        // this request wrote are on. Paused, only what gives the lights back does (#404).
        if paused && !gives_back {
            return;
        }
        for key in drawn_over {
            self.effect_again(&key);
        }
    }

    fn handle_inner(&mut self, msg: Msg, paused: bool, wait: &mut dyn FnMut(std::time::Duration)) {
        // Scene frames stop quietly while paused; the scene's end gives the colours back even
        // then, as leases do (#404).
        if paused {
            match &msg {
                Msg::SceneFrame { .. } => return,
                Msg::LampChanged(key) => {
                    // Windows handing the keyboard's LampArray back, with only PC lights
                    // handed off (#1568).
                    if self.keyboard_lamp.as_ref().is_some_and(|k| k.key == *key) {
                        self.keyboard_lamp_back(paused);
                    }
                    return;
                }
                _ => {}
            }
        }
        let writes = !matches!(
            msg,
            Msg::Scan
                | Msg::Follow(_)
                | Msg::Keyboard(_)
                | Msg::Match(_, false)
                | Msg::SaveLocal(_)
                | Msg::RemoveLocal(..)
                | Msg::SceneStart
                | Msg::SceneEnd
                | Msg::OpenRgbSettings(_)
                | Msg::OpenRgbConnect
                | Msg::OpenRgbEvent(..)
                | Msg::KeyboardLampRelease
                | Msg::LeaseEnd(_)
                | Msg::Woke { .. }
                | Msg::Dark
                | Msg::Sleep(_)
                | Msg::PauseChanged
                | Msg::HandBack
        );
        if paused && writes {
            let place = place_of(&msg);
            // The card's pick held back by the hand-off of PC lights, not by a pause (#1568).
            if matches!(msg, Msg::KeyboardLamp { .. }) && (self.only_pc_lights_released)() {
                self.say(place, Tone::Note, HIDEOUT_HAS_LIGHTS);
            } else {
                self.say(
                    place,
                    Tone::Problem,
                    super::pause::REFUSED.replace("the keyboard", "the lights"),
                );
            }
            return;
        }
        match msg {
            Msg::Scan => {}
            // A second pass that finds the display off again does nothing.
            Msg::Woke { settled: true } if self.dark => {}
            Msg::Woke { settled } => {
                let boards = self.woke(paused);
                if boards > 0 {
                    eprintln!(
                        "Foxglove: the PC woke: saved colours again on {boards} light device(s)"
                    );
                }
                if settled && !paused {
                    self.say_not_back();
                }
            }
            Msg::Dark => {
                self.asleep = false;
                let line = self.go_dark(paused);
                eprintln!("Foxglove: {line}");
                if !paused && !self.quitting {
                    self.give_back_own();
                }
            }
            Msg::Sleep(ask) => {
                if let Some(line) = self.go_sleep(paused, &ask) {
                    eprintln!("Foxglove: {line}");
                }
            }
            // A resume (or the feature coming back) with the display on pays what a failed or
            // held-back write still owes.
            Msg::PauseChanged if !self.dark => {
                // The Keyboard card's pick too: a wake while paused left the keyboard black
                // (#1568).
                self.keyboard_lamp_back(paused);
                if !paused {
                    self.write_back(true, "after the resume");
                    self.say_not_back();
                }
            }
            Msg::PauseChanged if paused => {
                self.drivers.values_mut().for_each(Veiled::lift);
                self.write_back(true, "for the pause");
            }
            Msg::PauseChanged => {
                let line = self.go_dark(false);
                eprintln!("Foxglove: {line}");
            }
            Msg::HandBack => self.quit_dark(),
            Msg::OpenRgbSettings(settings) => {
                if settings != self.openrgb.settings {
                    self.openrgb.settings = settings;
                    self.openrgb.backoff = None;
                    self.openrgb_dirty = true;
                    self.openrgb_connect(true);
                }
            }
            Msg::OpenRgbConnect => self.openrgb_connect(false),
            Msg::OpenRgbEvent(conn, event) => self.openrgb_event(conn, event),
            Msg::Set { key, colors } => {
                if let Some(line) = self.set_colors(&key, colors) {
                    eprintln!("{line}");
                }
            }
            Msg::Off(key) => {
                let zones = self.drivers.get(&key).map_or(0, |d| d.zones().len());
                let dark: Vec<_> = (0..zones).map(|i| (i, pcl::BLACK)).collect();
                self.scene_keeps(&key, &dark);
                // Off is steady and dark: no effect of its own either.
                if self.write(&key, "Lights off", |d| d.off(), true) {
                    if let Some(saved) = self.settings.devices.get_mut(&key) {
                        saved.effect = None;
                    }
                }
            }
            Msg::Effect { key, effect } => self.pick_effect(&key, effect),
            Msg::SceneStart => {
                if self.scene.is_none() {
                    let before = self
                        .drivers
                        .iter()
                        .map(|(k, d)| (k.clone(), d.colors()))
                        .collect();
                    self.scene = Some(before);
                    self.scene_error = false;
                }
            }
            Msg::SceneFrame { key, colors } => self.scene_frame(&key, &colors),
            Msg::LampChanged(key) => self.lamp_changed(&key),
            Msg::KeyboardLamp {
                key,
                look,
                calibration,
                animated,
            } => self.keyboard_lamp_look(&key, look, calibration, animated),
            Msg::KeyboardLampRelease => {
                if let Some(k) = self.keyboard_lamp.take() {
                    eprintln!(
                        "Foxglove: {}: Windows let go of the keyboard's lights; its Dynamic \
                         Lighting device is let go",
                        k.name
                    );
                }
            }
            Msg::SceneEnd => {
                self.scene_end();
                scene_ended();
            }
            Msg::Show { key, colors } => {
                let colors: Vec<_> = colors.into_iter().map(|(i, c)| (i, rgb(c))).collect();
                self.write(&key, "Showing", |d| d.set_zones(&colors), false);
            }
            Msg::LeaseShow { key, colors } => {
                if let Some(d) = self.drivers.get(&key) {
                    self.leased.entry(key.clone()).or_insert_with(|| d.colors());
                }
                let colors: Vec<_> = colors.into_iter().map(|(i, c)| (i, rgb(c))).collect();
                self.write(&key, "Leased", |d| d.set_zones(&colors), false);
            }
            Msg::LeaseEnd(key) => {
                // What it showed before the lease, else what the user saved; never dark unless
                // that's what it had.
                let Some(before) = self.leased.remove(&key) else {
                    return;
                };
                let saved = self
                    .found
                    .iter()
                    .find(|f| f.key == key)
                    .map(|f| self.saved_colors(f))
                    .unwrap_or_default();
                let colors = pcl::restore_colors(&before, &saved);
                self.write(&key, "Lease ended", |d| d.set_zones(&colors), false);
            }
            Msg::Recalibrate(key) => {
                // The palette again: known colours, else saved ones, else white (never dark).
                let Some(d) = self.drivers.get(&key) else {
                    return;
                };
                let saved = self
                    .found
                    .iter()
                    .find(|f| f.key == key)
                    .map(|f| self.saved_colors(f))
                    .unwrap_or_default();
                let colors = pcl::restore_colors(&d.colors(), &saved);
                self.write(&key, "Calibration applied", |d| d.set_zones(&colors), false);
            }
            Msg::Identify(key) => {
                // A write-only board Foxglove hasn't set yet goes back to the saved colours.
                let fallback = self
                    .found
                    .iter()
                    .find(|f| f.key == key)
                    .map(|f| self.saved_colors(f))
                    .unwrap_or_default();
                self.write(
                    &key,
                    "Identified",
                    |d| d.identify_restoring(&fallback, wait),
                    false,
                );
            }
            Msg::Match(key, on) => {
                // An effect in colours of its own can't show the keyboard's: steady again.
                let fixed = on && self.saved_effect(&key).is_some_and(|e| !e.own_colours);
                let saved = self.settings.devices.entry(key.clone()).or_default();
                saved.match_keyboard = on;
                if fixed {
                    saved.effect = None;
                }
                self.dirty = true;
                // A scene holds the lights: its end puts the matched colours on.
                if on && self.scene.is_none() {
                    self.match_keyboard(&key, false);
                }
                if fixed {
                    self.steady(&key);
                    // The effect ended: say so, unless a write just said it failed.
                    if let Some(d) = self.drivers.get(&key).filter(|d| d.effect().is_none()) {
                        let text = format!("{}: matching the keyboard, steady", d.name());
                        self.say(Place::Row(key.clone()), Tone::Done, text);
                    }
                }
            }
            // Superseded by the keyboard's report (#616); see the variant.
            Msg::Follow(_) => {}
            Msg::Keyboard(k) => {
                // Paused: not taken, so the same report applies once Foxglove resumes.
                if paused || self.follow == Some(k) {
                    return;
                }
                self.follow = Some(k);
                if self.scene.is_some() {
                    return;
                }
                let keys: Vec<String> = self
                    .settings
                    .devices
                    .iter()
                    .filter(|(k, s)| s.match_keyboard && self.drivers.contains_key(*k))
                    .map(|(k, _)| k.clone())
                    .collect();
                for key in keys {
                    self.match_keyboard(&key, true);
                }
            }
            // It writes the board itself, so the dark can't hold it back.
            Msg::TestZone { .. } if self.dark => {
                eprintln!("Foxglove: PC lights: no zone test while the lights are dark");
            }
            Msg::TestZone {
                vid,
                pid,
                path,
                protocol,
                zone,
            } => {
                let restore = self.known_color(vid, pid, zone);
                let result = (self.writers)(&path)
                    .and_then(|w| pcl::test_zone(protocol, zone, restore, w, wait));
                let back = if restore.is_some() {
                    "back to its colour"
                } else {
                    "left white (no colour known for it)"
                };
                let (tone, text) = match result {
                    Ok(()) => (Tone::Done, format!("Zone {zone}: blinked, {back}")),
                    Err(DeviceError::Unsupported) => (
                        Tone::Problem,
                        "Foxglove can't light zones with an unknown protocol".into(),
                    ),
                    Err(e) => (Tone::Problem, format!("Zone {zone}: {e}")),
                };
                self.say(Place::Sources, tone, text);
            }
            Msg::SaveLocal(device) => {
                let saved = format!("{}: saved as your own device", device.name);
                self.say(Place::Sources, Tone::Done, saved);
                let mut device = CatalogDevice {
                    local: true,
                    ..*device
                };
                // Your own entry for a bundled board keeps what the bundled one knows of it:
                // its kind, the apps that fight Foxglove over it, its calibration hint and the
                // app that sets its own lights (what it does while the PC is away comes with
                // the catalog merge).
                if let Some(b) = self.bundled.find(device.vid, device.pid) {
                    if device.kind == pcl::DeviceKind::Other {
                        device.kind = b.kind;
                    }
                    if device.conflicts.is_empty() {
                        device.conflicts = b.conflicts.clone();
                    }
                    if device.calibration_hint.is_none() {
                        device.calibration_hint = b.calibration_hint.clone();
                    }
                    if device.lighting_app.is_none() {
                        device.lighting_app = b.lighting_app.clone();
                    }
                }
                self.local.put(device);
                self.save_local();
            }
            Msg::RemoveLocal(vid, pid) => {
                self.local.devices.retain(|d| (d.vid, d.pid) != (vid, pid));
                let removed = format!("{vid:04x}:{pid:04x}: your entry removed");
                self.say(Place::Sources, Tone::Done, removed);
                self.save_local();
            }
        }
    }

    /// Windows gave a Dynamic Lighting device back (#691): the colours Foxglove set on it go
    /// on again, unsaved (they are saved already), in case another app drew on it meanwhile.
    /// Nothing while a scene holds it (the scene's writer puts its frame back, and its end puts
    /// these back) or while Windows still keeps it from Foxglove.
    fn lamp_changed(&mut self, key: &str) {
        let keyboard = self.keyboard_lamp.as_ref().is_some_and(|k| k.key == key);
        // In the dark, a device Windows gives back gets the dark, not its colours.
        if self.dark && !keyboard {
            if let Some(f) = self.found.iter().find(|f| f.key == key).cloned() {
                if let Err(why) = self.darken_board(&f) {
                    eprintln!("Foxglove: PC lights: left alone: {} ({why})", f.name);
                }
            }
            return;
        }
        if self.scene.is_some() {
            return;
        }
        if self.keyboard_lamp.as_ref().is_some_and(|k| k.key == key) {
            self.keyboard_lamp_again();
            return;
        }
        // As the background controller (#179), a device Foxglove set nothing on yet gets the
        // resting look: its saved colours, else white (never dark, never left as it was).
        let saved = self
            .found
            .iter()
            .find(|f| f.key == key)
            .filter(|_| self.background)
            .map(|f| self.saved_colors(f));
        let Some(d) = self.drivers.get_mut(key) else {
            return;
        };
        if !d.lamp_access().is_some_and(|a| a.available && a.enabled) {
            return;
        }
        let mut colors: Vec<(usize, Rgb)> = d
            .colors()
            .into_iter()
            .enumerate()
            .filter_map(|(i, c)| Some((i, c?)))
            .collect();
        if colors.is_empty() {
            if let Some(saved) = saved {
                colors = pcl::restore_colors(&d.colors(), &saved);
            }
        }
        if colors.is_empty() {
            return;
        }
        let result = d.set_zones(&colors);
        if let Err(e) = &result {
            eprintln!(
                "Foxglove: {}: colours back after Windows gave it back: {e}",
                d.name()
            );
        }
        self.lamp_applied(key, &result);
    }

    /// Notes how a write to a Dynamic Lighting device went, for the health view (#691).
    fn lamp_applied(&mut self, key: &str, result: &foxglove_devices::Result<()>) {
        if !self
            .drivers
            .get(key)
            .is_some_and(|d| d.lamp_access().is_some())
        {
            return;
        }
        let apply = match result {
            Ok(()) => super::lamp_health::Apply::Ok,
            Err(e) => super::lamp_health::Apply::Failed(e.to_string()),
        };
        self.lamp_applies.insert(key.to_string(), apply);
    }

    /// The user's colours on some zones (the page's Apply, the API's `pc_lighting.set_zone`),
    /// saved; gives the log line (#617).
    fn set_colors(&mut self, key: &str, colors: Vec<(usize, [u8; 3])>) -> Option<String> {
        let colors: Vec<_> = colors.into_iter().map(|(i, c)| (i, rgb(c))).collect();
        let before = self.shown_colors(key);
        self.scene_keeps(key, &colors);
        self.write(key, "Colours set", |d| d.set_zones(&colors), true);
        self.set_line(key, &before, &colors)
    }

    /// Each zone's colour as the page shows it: what Foxglove set, else what was saved.
    fn shown_colors(&self, key: &str) -> Vec<Option<[u8; 3]>> {
        self.snapshot_row(key)
            .map(|r| r.zones.into_iter().map(|(_, c)| c).collect())
            .unwrap_or_default()
    }

    fn snapshot_row(&self, key: &str) -> Option<Row> {
        self.snapshot().devices.into_iter().find(|r| r.key == key)
    }

    /// The log line for a zone write (#617): each zone old → new, and how it went.
    fn set_line(
        &self,
        key: &str,
        before: &[Option<[u8; 3]>],
        colors: &[(usize, Rgb)],
    ) -> Option<String> {
        let row = self.snapshot_row(key)?;
        let word = |c: Option<[u8; 3]>| c.map_or_else(|| "unset".to_string(), hex);
        let zones: Vec<String> = colors
            .iter()
            .map(|&(i, c)| {
                let name = row.zones.get(i).map_or("?", |(n, _)| n.as_str());
                let id = row.zone_ids.get(i).map_or("?", String::as_str);
                format!(
                    "zone {id} ({name}) {} → {}",
                    word(before.get(i).copied().flatten()),
                    hex([c.r, c.g, c.b])
                )
            })
            .collect();
        Some(format!(
            "Foxglove: zone colours of {} ({key}): {}; {}",
            row.name,
            zones.join(", "),
            self.status.as_deref().unwrap_or("no status")
        ))
    }

    /// The user set colours on a board a scene holds: those go back on at the scene's end.
    fn scene_keeps(&mut self, key: &str, colors: &[(usize, Rgb)]) {
        let Some(before) = self.scene.as_mut().and_then(|s| s.get_mut(key)) else {
            return;
        };
        for &(i, c) in colors {
            if let Some(slot) = before.get_mut(i) {
                *slot = Some(c);
            }
        }
    }

    /// Writes the zones of a scene frame that differ from what the board shows. Ignored with
    /// no scene running.
    fn scene_frame(&mut self, key: &str, colors: &[(usize, [u8; 3])]) {
        let Some(scene) = self.scene.as_mut() else {
            return;
        };
        let Some(d) = self.drivers.get_mut(key) else {
            return;
        };
        let shown = d.colors();
        // A board that arrived during the scene: what it got on arrival comes back after.
        scene
            .entry(key.to_string())
            .or_insert_with(|| shown.clone());
        let changed: Vec<(usize, Rgb)> = colors
            .iter()
            .map(|&(i, c)| (i, rgb(c)))
            .filter(|&(i, c)| shown.get(i).copied().flatten() != Some(c))
            .collect();
        if changed.is_empty() {
            return;
        }
        if let Err(e) = d.set_zones(&changed) {
            if !std::mem::replace(&mut self.scene_error, true) {
                eprintln!("Foxglove: scene frame to {}: {e}", d.name());
            }
        }
    }

    /// What each board a scene holds gets back at its end: (key, the board's name, colours).
    fn scene_restore(&self) -> Vec<Restore> {
        let Some(scene) = &self.scene else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (key, before) in scene {
            let Some(f) = self.found.iter().find(|f| f.key == *key) else {
                continue;
            };
            let saved = self.saved_colors(f);
            let follows = self
                .settings
                .devices
                .get(key)
                .is_some_and(|s| s.match_keyboard)
                && self
                    .follow
                    .is_some_and(|k| k.colors(f.zones.len()).is_some());
            // Following the keyboard: what it shows now. Else the colours from before (white
            // where none was known: never dark).
            let colors = if follows {
                pcl::restore_colors(&saved, &[])
            } else {
                pcl::restore_colors(before, &saved)
            };
            out.push((key.clone(), f.name.clone(), colors));
        }
        out
    }

    /// Publishes [`scene_own_colours`]: what the boards a scene holds get back at its end.
    fn publish_scene_own(&self) {
        let own: BoardColours = self
            .scene_restore()
            .into_iter()
            .map(|(key, _, colors)| {
                let colors = colors
                    .into_iter()
                    .map(|(i, c)| (i, [c.r, c.g, c.b]))
                    .collect();
                (key, colors)
            })
            .collect();
        *SCENE_OWN.lock().unwrap_or_else(|e| e.into_inner()) = own;
    }

    /// Boards a scene holds now.
    fn scene_boards(&self) -> usize {
        self.scene.as_ref().map_or(0, BTreeMap::len)
    }

    /// The scene ended: each board it held gets its colours back.
    fn scene_end(&mut self) {
        let restore = self.scene_restore();
        if self.scene.take().is_none() {
            return;
        }
        for (key, name, colors) in restore {
            if let Some(d) = self.drivers.get_mut(&key) {
                if let Err(e) = d.set_zones(&colors) {
                    eprintln!("Foxglove: {name}: colours back after the scene: {e}");
                }
            }
        }
        // The scene drew the held keyboard through Windows too (#749 b): the card's pick again.
        self.keyboard_lamp_again();
    }

    /// The keyboard's own LampArray Windows lists for a pairing key (`vvvv:pppp`, #749 b).
    fn keyboard_lamp_array(&self, key: &str) -> Option<&pcl::KeyboardLampArray> {
        self.keyboard_lamps
            .iter()
            .find(|a| key == format!("{:04x}:{:04x}", a.vid, a.pid))
    }

    /// The Keyboard card's pick while Windows Dynamic Lighting holds the keyboard's lights
    /// (#749 b): through the keyboard's own LampArray, opened on the first pick like any
    /// Dynamic Lighting device. An effect the scene engine animates (`animated`, #768:
    /// `scene_card` draws it on the scene tick) lets the steady handle go, so the two never
    /// draw over each other. Otherwise an effect that shows the colour shows it steady (as
    /// "Match keyboard" copies it); a rainbow with nothing to draw it has no colour to show,
    /// so the lamps keep theirs and the status says why. A running scene draws the keyboard
    /// meanwhile: the pick is kept and shows at its end. The colour goes through the keyboard's
    /// calibration (`calibration`, its key).
    fn keyboard_lamp_look(
        &mut self,
        key: &str,
        look: Option<KeyboardLights>,
        calibration: Option<String>,
        animated: bool,
    ) {
        if (self.keyboard_released)() {
            self.say(Place::Keyboard, Tone::Note, HIDEOUT_HAS_LIGHTS);
            return;
        }
        if let Some(l) = look.filter(|_| animated) {
            let Some(name) = self.keyboard_lamp_array(key).map(|a| a.name.clone()) else {
                self.say(
                    Place::Keyboard,
                    Tone::Problem,
                    "The keyboard isn't listed under Dynamic Lighting now",
                );
                return;
            };
            self.keyboard_lamp = None;
            let (tone, text) = if self.scene.is_some() {
                (Tone::Note, format!("{name}: {SCENE_FIRST}"))
            } else {
                (
                    Tone::Done,
                    format!(
                        "{name}: {} runs through Windows Dynamic Lighting",
                        l.effect_label()
                    ),
                )
            };
            self.say(Place::Keyboard, tone, text);
            return;
        }
        if self.keyboard_lamp.as_ref().is_none_or(|k| k.key != key) {
            // Another keyboard's first: its devices are let go before these are claimed.
            self.keyboard_lamp = None;
            let Some(a) = self.keyboard_lamp_array(key).cloned() else {
                self.say(
                    Place::Keyboard,
                    Tone::Problem,
                    "The keyboard isn't listed under Dynamic Lighting now",
                );
                return;
            };
            let found = Found {
                key: key.to_string(),
                name: a.name.clone(),
                vid: a.vid,
                pid: a.pid,
                control: Control::LampArray,
                path: String::new(),
                zones: Vec::new(),
                caps: LightCaps::default(),
                local: false,
                calibration: None,
                calibration_hint: None,
                size: None,
                kind: pcl::DeviceKind::default(),
                shape: None,
                lighting_app: None,
                away: pcl::DeviceAway::default(),
                sleep: pcl::DeviceAway::default(),
                conflicts: Vec::new(),
            };
            let Some(handle) = (self.lamp_opener)(&found) else {
                let text = format!(
                    "{}: Windows has no Dynamic Lighting device for it now",
                    a.name
                );
                self.say(Place::Keyboard, Tone::Problem, text);
                return;
            };
            self.keyboard_lamp = Some(KeyboardLamp {
                key: key.to_string(),
                name: a.name,
                handle,
                shown: None,
                calibration: None,
            });
        }
        if let Some(k) = self.keyboard_lamp.as_mut() {
            k.calibration = calibration;
        }
        let colour = match look {
            None => pcl::BLACK,
            Some(l) => match l.colors(1) {
                Some(c) => rgb(c[0]),
                None => {
                    let name = self.keyboard_lamp.as_ref().map_or("", |k| &k.name);
                    let text = format!(
                        "{name}: {} is a rainbow the keyboard makes itself; through Windows \
                         Foxglove shows one colour, so the lights keep theirs",
                        l.effect_label()
                    );
                    self.say(Place::Keyboard, Tone::Note, text);
                    return;
                }
            },
        };
        let Some(k) = self.keyboard_lamp.as_mut() else {
            return;
        };
        if self.scene.is_some() {
            // The scene draws the keyboard through Windows (#761): its end puts this back.
            k.shown = Some(colour);
            let text = format!("{}: {SCENE_FIRST}", k.name);
            self.say(Place::Keyboard, Tone::Note, text);
            return;
        }
        let sent = k.sent(colour);
        let result = k.handle.set_all(sent);
        super::lamp_hold::check_display(); // black again after it, if the display is off
        let available = k.handle.access().available;
        if result.is_ok() {
            k.shown = Some(colour);
        }
        let name = k.name.clone();
        let (tone, text) = match &result {
            Ok(()) if available => (
                Tone::Done,
                format!("{name}: shown through Windows Dynamic Lighting"),
            ),
            Ok(()) => (
                Tone::Done,
                format!(
                    "{name}: set through Windows Dynamic Lighting; it shows while Foxglove's \
                     window is in front"
                ),
            ),
            Err(e) => (Tone::Problem, format!("{name}: {e}")),
        };
        self.say(Place::Keyboard, tone, text);
        let apply = match result {
            Ok(()) => super::lamp_health::Apply::Ok,
            Err(e) => super::lamp_health::Apply::Failed(e.to_string()),
        };
        self.lamp_applies.insert(key.to_string(), apply);
    }

    /// [`Self::keyboard_lamp_again`] after a wake or a resume: not during a scene, which draws
    /// the keyboard itself, and not while Foxglove is paused. PC lights handed off alone holds
    /// the worker too (`paused`), but not what the keyboard was showing (#1568).
    fn keyboard_lamp_back(&mut self, paused: bool) {
        if self.scene.is_none() && (!paused || (self.only_pc_lights_released)()) {
            self.keyboard_lamp_again();
        }
    }

    /// The card's pick on the keyboard's LampArray again (Windows gave it back, a scene
    /// ended, the lights came back), while Windows lets Foxglove drive it. Nothing while
    /// another module has the keyboard's lights.
    fn keyboard_lamp_again(&mut self) {
        if (self.keyboard_released)() {
            return;
        }
        let Some(k) = self.keyboard_lamp.as_mut() else {
            return;
        };
        let Some(colour) = k.shown else {
            return;
        };
        let access = k.handle.access();
        if !(access.available && access.enabled) {
            return;
        }
        let sent = k.sent(colour);
        if let Err(e) = k.handle.set_all(sent) {
            eprintln!(
                "Foxglove: {}: colour back through Dynamic Lighting: {e}",
                k.name
            );
        }
        super::lamp_hold::check_display(); // black again after it, if the display is off
    }

    /// Shows on one device what the keyboard last reported ("Match keyboard"), or says why it
    /// can't (no report yet; an effect that ignores the colour), leaving its colours as they
    /// are. Never the colour the keyboard was sent but doesn't show (#616). `auto`: the
    /// keyboard's report asked, not a click, so it shows no confirmation (only what's wrong).
    fn match_keyboard(&mut self, key: &str, auto: bool) {
        let Some(k) = self.follow else {
            self.say(
                Place::Row(key.to_string()),
                Tone::Note,
                "Match keyboard: waiting for the keyboard to report its lights",
            );
            return;
        };
        let Some(d) = self.drivers.get(key) else {
            return;
        };
        let Some(colors) = k.colors(d.zones().len()) else {
            let text = format!(
                "Match keyboard: the keyboard plays {}, which {} can't match from Foxglove, so \
                 it keeps its colours",
                k.effect_label(),
                d.name()
            );
            self.say(Place::Row(key.to_string()), Tone::Note, text);
            return;
        };
        let colors: Vec<(usize, Rgb)> = colors.into_iter().map(rgb).enumerate().collect();
        let row = Place::Row(key.to_string());
        let before = self.results.iter().find(|r| r.place == row).cloned();
        self.write(
            key,
            "Matching the keyboard",
            |d| d.set_zones(&colors),
            false,
        );
        // The keyboard's report asked, not a click: no green chip nobody clicked for. A click's
        // own confirmation on the row stays; an older note or problem there is out of date now,
        // so it goes. A problem from this write stays.
        let went = self
            .results
            .iter()
            .any(|r| r.place == row && r.tone == Tone::Done);
        if auto && went {
            self.results.retain(|r| r.place != row);
            self.results.extend(before.filter(|b| b.tone == Tone::Done));
        }
    }

    /// Runs one driver call; `manual` saves the colours and stops matching the keyboard.
    /// Whether it went.
    fn write(
        &mut self,
        key: &str,
        done: &str,
        call: impl FnOnce(&mut dyn LightingDevice) -> foxglove_devices::Result<()>,
        manual: bool,
    ) -> bool {
        let Some(d) = self.drivers.get_mut(key) else {
            self.say(
                Place::Row(key.to_string()),
                Tone::Problem,
                "That device isn't connected now",
            );
            return false;
        };
        let result = call(d);
        self.lamp_applied(key, &result);
        let Some(d) = self.drivers.get_mut(key) else {
            return result.is_ok();
        };
        // Under a scene, the other zones show its frame: the user's colours are the kept ones.
        let colors = match self.scene.as_ref().and_then(|s| s.get(key)) {
            Some(kept) if manual => kept.clone(),
            _ => d.colors(),
        };
        let name = d.name().to_string();
        // Its effects in colours of their own: the user's colours end one (they'd not show).
        let fixed: Vec<String> = d
            .effects()
            .into_iter()
            .filter(|e| !e.own_colours)
            .map(|e| e.name)
            .collect();
        // Colours picked over one of them: the row says the effect ended (Off says dark).
        let ends = manual
            && done != "Lights off"
            && self
                .settings
                .devices
                .get(key)
                .and_then(|s| s.effect.as_ref())
                .is_some_and(|e| fixed.contains(e));
        let steady = if ends { ", steady" } else { "" };
        let (tone, text) = match &result {
            Ok(()) => (
                Tone::Done,
                format!("{name}: {}{steady}", done.to_lowercase()),
            ),
            Err(DeviceError::Disconnected) => (Tone::Problem, format!("{name}: not connected")),
            Err(e) => (Tone::Problem, format!("{name}: {e}")),
        };
        self.say(Place::Row(key.to_string()), tone, text);
        if result.is_ok() {
            self.came_back(&name);
        }
        if result.is_err() || !manual {
            return result.is_ok();
        }
        let Some(found) = self.found.iter().find(|f| f.key == key) else {
            return true;
        };
        let saved = self.settings.devices.entry(key.to_string()).or_default();
        saved.match_keyboard = false;
        if saved.effect.as_ref().is_some_and(|e| fixed.contains(e)) {
            saved.effect = None;
        }
        for (zone, c) in found.zones.iter().zip(colors) {
            if let Some(c) = c {
                saved
                    .colors
                    .insert(zone.id.to_string(), hex([c.r, c.g, c.b]));
            }
        }
        self.dirty = true;
        true
    }

    pub fn snapshot(&self) -> Snapshot {
        let devices = self
            .found
            .iter()
            .map(|f| {
                let saved = self.settings.devices.get(&f.key);
                let known = self.drivers.get(&f.key).map(|d| d.colors());
                let zones = f
                    .zones
                    .iter()
                    .enumerate()
                    .map(|(i, z)| {
                        let set = known
                            .as_ref()
                            .and_then(|k| k.get(i).copied().flatten())
                            .map(|c| [c.r, c.g, c.b]);
                        let saved = saved
                            .and_then(|s| s.colors.get(&z.id.to_string()))
                            .and_then(|h| parse_hex(h));
                        (z.name.clone(), set.or(saved))
                    })
                    .collect();
                Row {
                    key: f.key.clone(),
                    name: f.name.clone(),
                    control: f.control,
                    zones,
                    match_keyboard: saved.is_some_and(|s| s.match_keyboard),
                    caps: f.caps.clone(),
                    entry: f
                        .local
                        .then(|| self.local.find(f.vid, f.pid).map(CatalogDevice::to_toml))
                        .flatten(),
                    zone_ids: f.zones.iter().map(|z| z.id.to_string()).collect(),
                    calibration: f.calibration.clone(),
                    calibration_hint: f.calibration_hint,
                    calibrated: foxglove_devices::calibration::global()
                        .device(&f.key)
                        .is_some(),
                    size: f.size,
                    zone_positions: f.zones.iter().map(|z| z.position).collect(),
                    zone_roles: f.zones.iter().map(|z| z.role).collect(),
                    kind: f.kind,
                    shape: f.shape,
                    lighting_app: f.lighting_app.clone(),
                    lamp_access: self.drivers.get(&f.key).and_then(|d| d.lamp_access()),
                    effects: self
                        .drivers
                        .get(&f.key)
                        .map(|d| d.effects())
                        .unwrap_or_default(),
                    effect: self.saved_effect(&f.key).map(|e| e.name),
                }
            })
            .collect();
        Snapshot {
            devices,
            conflicts: self.conflicts.clone(),
            status: self.status.clone(),
            results: self.results.clone(),
            busy: false,
            unknown: self.unknown.clone(),
            local_file: self.local_path.as_ref().map(|p| p.display().to_string()),
            lamp_applies: self.lamp_applies.clone(),
            keyboard_lamp_arrays: self.keyboard_lamps.clone(),
            openrgb: OpenRgbView {
                settings: self.openrgb.settings.clone(),
                connected: self.openrgb.client.is_some(),
                status: self
                    .openrgb
                    .settings
                    .enabled
                    .then(|| self.openrgb.status.clone())
                    .flatten(),
            },
        }
    }
}

/// The Dynamic Lighting devices' health now (#691), for the shared health view: found,
/// controllable, what Windows lets Foxglove do, and the last apply. Read from the worker's
/// snapshot; asks nothing of the devices.
pub fn lamp_health() -> Vec<super::lamp_health::LampHealth> {
    let s = snapshot();
    super::lamp_health::from_snapshot(&s, &s.lamp_applies, super::scene_lamps::identity())
}

/// Whether the worker refuses writes: the user's pause, or another module provides
/// `pc_lighting.*` and has the PC's lights (P9, [`super::features`]: no double writer).
fn write_hold() -> bool {
    super::pause::paused() || super::features::is_off("hideout.pclights")
}

/// Starts the worker, the HID arrival watch and the first scan.
pub fn start() {
    if super::repaint_trace::disabled("pc-lights") {
        return;
    }
    let (tx, rx) = mpsc::channel::<Msg>();
    if QUEUE.set(Mutex::new(tx.clone())).is_err() {
        return;
    }
    // The display and sleep, on Windows' own events: one message to this queue each.
    {
        let tx = Mutex::new(tx.clone());
        lights_dark::subscribe(move |light| {
            if let Light::Asleep(ask) = &light {
                // Named even if the worker is too busy to start on it.
                ask.expect(driven_names(&snapshot()));
            }
            let tx = tx.lock().unwrap_or_else(|e| e.into_inner());
            let _ = ticketed(&tx, light_msg(light));
        });
    }
    // Supervised (#587): the queue outlives a panicking attempt, so `QUEUE` stays good and
    // nothing queued is lost; a restart reloads the settings and scans again.
    let rx = Mutex::new(rx);
    let _ = super::services::spawn_supervised("pc-lights", move || {
        let rx = rx.lock().unwrap_or_else(|e| e.into_inner());
        let settings = super::store::section(STORE_OWNER, "pc_lighting")
            .try_load::<Settings>()
            .unwrap_or_default();
        // Off unless the user turned it on (#471).
        let openrgb_settings = super::store::section(STORE_OWNER, OPENRGB_SECTION)
            .try_load::<openrgb::Settings>()
            .unwrap_or_default();
        #[cfg(target_os = "windows")]
        let _watch = {
            let tx = tx.clone();
            super::device_watch::DeviceWatch::interfaces(
                true,
                Box::new(move |_path| {
                    let _ = ticketed(&tx, Msg::Scan);
                }),
            )
        };
        let writers: Writers = Box::new(|path: &str| {
            Ok(Box::new(pcl::hid::PathWriter::new(path)?) as Box<dyn HidWriter>)
        });
        let local_path =
            super::store::path().map(|p| p.with_file_name("lighting-catalog.local.toml"));
        let mut worker = Worker::new(
            Catalog::bundled(),
            local_path,
            settings,
            writers,
            Box::new(lamp_arrays),
        )
        .with_saver(Box::new(|settings| {
            super::store::section(STORE_OWNER, "pc_lighting")
                .save(settings)
                .map_err(|e| e.to_string())
        }))
        .with_background(super::scene_lamps::identity())
        .with_lease_sink(Arc::new(super::board_sources::WorkerSink))
        .with_lamp_opener({
            // Windows' AvailabilityChanged, on its thread: one message to this queue.
            let tx = tx.clone();
            super::scene_lamps::worker_opener(std::sync::Arc::new(move |key: &str| {
                let _ = ticketed(&tx, Msg::LampChanged(key.to_string()));
                // And a held scene tries the keyboard once (#749): Windows may have let go.
                super::lights_owner::retry(
                    "Windows changed a Dynamic Lighting device's availability",
                );
            }))
        })
        .with_openrgb(openrgb_settings, {
            // OpenRGB's push, on its reader thread: one message to this queue.
            let tx = Mutex::new(tx.clone());
            Arc::new(move |conn, event| {
                let tx = tx.lock().unwrap_or_else(|e| e.into_inner());
                let _ = ticketed(&tx, Msg::OpenRgbEvent(conn, event));
            })
        });
        // Started (or restarted) with the lights already to be dark: boards arrive dark.
        worker.read_display(lights_dark::dark);
        worker.asleep = lights_dark::asleep();
        let _ = ticketed(&tx, Msg::Scan);
        if worker.openrgb_settings().enabled {
            let _ = ticketed(&tx, Msg::OpenRgbConnect);
        }
        while let Ok(first) = rx.recv() {
            // A burst of arrivals (a hub with several interfaces) scans once.
            let mut batch = vec![first];
            batch.extend(rx.try_iter());
            // Counted when this round ends, also by a panic (the supervisor restarts it).
            let _handled = Handled(batch.len() as u64);
            let batch = latest_shows(batch);
            // Scene frames alone change no board's own colours, unless one arrived meanwhile.
            let own_may_change = batch.iter().any(|m| !matches!(m, Msg::SceneFrame { .. }));
            let boards = worker.scene_boards();
            let mut scanned = false;
            let mut woke = false;
            let mut settle = false;
            for msg in batch {
                if msg == Msg::Scan {
                    if !scanned {
                        scanned = true;
                        scan(&mut worker, true);
                    }
                    continue;
                }
                // A wake after the display went off again is a new one.
                if matches!(msg, Msg::Dark | Msg::Sleep(_)) {
                    woke = false;
                }
                if let Msg::Woke { settled } = msg {
                    settle |= !settled;
                    // Several edges in one round are one wake.
                    if !settled && std::mem::replace(&mut woke, true) {
                        continue;
                    }
                    // What is there now, and which vendor apps run, first. It stands in for
                    // any scan in this round, so it restores arrivals as that would.
                    if !scanned {
                        scanned = true;
                        scan(&mut worker, true);
                    }
                }
                worker.handle(msg, write_hold(), &mut std::thread::sleep);
            }
            if own_may_change || worker.scene_boards() != boards {
                worker.publish_scene_own();
            }
            // One later pass, [`WAKE_SETTLE`] after the newest wake, on one waiting thread.
            if settle && settling().woke(std::time::Instant::now()) {
                let tx = tx.clone();
                let waiter = std::thread::Builder::new().name("pc-lights-wake".into());
                let started = waiter.spawn(move || {
                    let mut wait = WAKE_SETTLE;
                    loop {
                        std::thread::sleep(wait);
                        // A newer wake: its own time isn't up yet.
                        let Some(left) = settling().left(std::time::Instant::now()) else {
                            break;
                        };
                        wait = left;
                    }
                    let _ = ticketed(&tx, Msg::Woke { settled: true });
                });
                // No thread, no later pass this time; the next wake asks again.
                if started.is_err() {
                    settling().waiting = false;
                }
            }
            if std::mem::take(&mut worker.rescan) {
                scan(&mut worker, false);
            }
            if std::mem::take(&mut worker.relist) {
                scanned = true;
                worker.relist(&mut |names| process_running(names), write_hold());
            }
            if std::mem::take(&mut worker.openrgb_dirty) {
                if let Err(e) = super::store::section(STORE_OWNER, OPENRGB_SECTION)
                    .save(worker.openrgb_settings())
                {
                    eprintln!("Foxglove: can't save the OpenRGB settings: {e}");
                }
            }
            // The user asked to try again after OpenRGB goes: one bounded wait per try, on the
            // crate's backoff (at most a few, then it stops).
            if let Some(wait) = worker.openrgb_retry.take() {
                let tx = tx.clone();
                let _ = super::services::spawn_named("openrgb-retry", move || {
                    std::thread::sleep(wait);
                    let _ = ticketed(&tx, Msg::OpenRgbConnect);
                });
            }
            worker.save();
            let snapshot = worker.snapshot();
            // The keyboards among the devices found, for the focus (#799).
            let lamp_keyboards = scanned
                .then(|| super::keyboard_focus::lamp_array_keyboards(&snapshot, &lamp_layouts()));
            *SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner()) = Some(snapshot);
            if let Some(ctx) = CTX.get() {
                ctx.request_repaint();
            }
            // A running scene places the boards found now (#485).
            if scanned {
                super::scene_run::devices_changed();
                // And Foxglove's hold on the keyboard's LampArrays (identity, #179).
                super::lamp_hold::devices_changed();
            }
            if let Some(seen) = lamp_keyboards {
                super::keyboard_focus::report(super::keyboard_focus::Source::LampArray, seen);
            }
        }
    });
}

/// The later pass a wake is owed ([`WAKE_SETTLE`]).
struct Settle {
    /// The newest wake.
    woke_at: Option<std::time::Instant>,
    /// A thread is waiting for it.
    waiting: bool,
}

impl Settle {
    /// A wake at `now`. Whether a waiter has to be started.
    fn woke(&mut self, now: std::time::Instant) -> bool {
        self.woke_at = Some(now);
        !std::mem::replace(&mut self.waiting, true)
    }

    /// The waiter's time is up: how much longer the newest wake needs, else it is done.
    fn left(&mut self, now: std::time::Instant) -> Option<std::time::Duration> {
        let left = self
            .woke_at
            .and_then(|at| (at + WAKE_SETTLE).checked_duration_since(now))
            .filter(|left| !left.is_zero());
        self.waiting = left.is_some();
        left
    }
}

static SETTLE: Mutex<Settle> = Mutex::new(Settle {
    woke_at: None,
    waiting: false,
});

fn settling() -> std::sync::MutexGuard<'static, Settle> {
    SETTLE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The store's section for the OpenRGB settings (#471).
pub const OPENRGB_SECTION: &str = "openrgb";

/// Drops every [`Msg::Show`] (and [`Msg::SceneFrame`]) a later one for the same device
/// replaces: the calibrator's sliders and a scene can ask faster than a board writes, and only
/// the newest colour matters.
pub fn latest_shows(batch: Vec<Msg>) -> Vec<Msg> {
    let mut seen = std::collections::BTreeSet::new();
    let mut frames = std::collections::BTreeSet::new();
    let mut out: Vec<Msg> = batch
        .into_iter()
        .rev()
        .filter(|m| match m {
            Msg::Show { key, .. } => seen.insert(key.clone()),
            Msg::SceneFrame { key, .. } => frames.insert(key.clone()),
            _ => true,
        })
        .collect();
    out.reverse();
    out
}

/// How many scene ends the worker has handled, for [`end_scene`] to wait on.
static SCENE_ENDS: (Mutex<u64>, std::sync::Condvar) = (Mutex::new(0), std::sync::Condvar::new());

fn scene_ended() {
    let (count, changed) = &SCENE_ENDS;
    *count.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    changed.notify_all();
}

/// For a quit: no board stays dark ([`Msg::HandBack`]). Waits at most `timeout`; false if the
/// worker didn't finish in time.
pub fn hand_back(timeout: std::time::Duration) -> bool {
    QUEUE.get().is_none() || send_and_wait(Msg::HandBack, timeout).is_some()
}

/// Ends a scene on the boards and waits (at most `timeout`) until their colours are back, so
/// quitting right after still restores them. False if it didn't finish in time.
pub fn end_scene(timeout: std::time::Duration) -> bool {
    QUEUE.get().is_none_or(|q| end_scene_on(q, timeout))
}

/// [`end_scene`] on the worker's queue.
fn end_scene_on(q: &Mutex<mpsc::Sender<Msg>>, timeout: std::time::Duration) -> bool {
    let (count, changed) = &SCENE_ENDS;
    let before = *count.lock().unwrap_or_else(|e| e.into_inner());
    if ticketed(&q.lock().unwrap_or_else(|e| e.into_inner()), Msg::SceneEnd).is_none() {
        return true;
    }
    let guard = count.lock().unwrap_or_else(|e| e.into_inner());
    let (_count, wait) = changed
        .wait_timeout_while(guard, timeout, |n| *n == before)
        .unwrap_or_else(|e| e.into_inner());
    !wait.timed_out()
}

fn scan(worker: &mut Worker, restore: bool) {
    // Unit tests see no real lights (#667); nor does a lab run whose case didn't name them
    // (#1528).
    let found = if cfg!(test) || !super::lab_run::lights() {
        Ok(Vec::new())
    } else {
        pcl::hid::enumerate()
    };
    match found {
        Ok(hid) => worker.scan(
            &hid,
            &mut |names| process_running(names),
            write_hold(),
            restore,
        ),
        Err(e) => eprintln!("Foxglove: lighting scan: {e}"),
    }
}

/// A LampArray's shape for scenes' room map (#483): its kind, its bounding box and each lamp's
/// position on it, in millimetres (x right, y down from the box's corner).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LampLayout {
    pub kind: u32,
    pub size_mm: [f32; 2],
    pub lamps: Vec<[f32; 2]>,
}

static LAMP_LAYOUTS: Mutex<BTreeMap<(u16, u16), LampLayout>> = Mutex::new(BTreeMap::new());

/// Each LampArray's shape by VID/PID, as the last read of its attributes found it. Two of one
/// model share an entry, as they share their attributes in [`Worker`]'s cache.
pub fn lamp_layouts() -> BTreeMap<(u16, u16), LampLayout> {
    LAMP_LAYOUTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Every LampArray's attributes and lamps, through Windows' Dynamic Lighting API: lamp count,
/// each lamp's position, purposes and whether it takes a colour, the update interval and kind.
/// Read once per new LampArray on a scan; nothing is written to it. Each one's shape is kept
/// for [`lamp_layouts`].
#[cfg(target_os = "windows")]
pub fn lamp_arrays() -> Vec<LampArrayDesc> {
    use windows::Devices::Enumeration::DeviceInformation;
    use windows::Devices::Lights::LampArray;
    // A lab run whose case didn't name the lights opens no Dynamic Lighting device (#1528).
    if !super::lab_run::lights() {
        return Vec::new();
    }
    let read = || -> windows::core::Result<Vec<LampArrayDesc>> {
        let selector = LampArray::GetDeviceSelector()?;
        let list = DeviceInformation::FindAllAsyncAqsFilter(&selector)?.join()?;
        let mut out = Vec::new();
        for info in &list {
            let Ok(lamps) = LampArray::FromIdAsync(&info.Id()?).and_then(|op| op.join()) else {
                continue;
            };
            let count = lamps.LampCount().unwrap_or(0).max(0);
            let infos: Vec<_> = (0..count.min(512))
                .map(|i| lamps.GetLampInfo(i).ok())
                .collect();
            // Windows gives metres.
            let at: Vec<_> = infos
                .iter()
                .map(|l| l.as_ref().and_then(|l| l.Position().ok()))
                .collect();
            let positions = at
                .iter()
                .flatten()
                .any(|p| p.X != 0.0 || p.Y != 0.0 || p.Z != 0.0);
            let kind = lamps.LampArrayKind().map_or(0, |k| k.0 as u32);
            let (vid, pid) = (lamps.HardwareVendorId()?, lamps.HardwareProductId()?);
            let size_mm = lamps
                .BoundingBox()
                .map_or([0.0; 2], |b| [b.X * 1000.0, b.Y * 1000.0]);
            let layout = LampLayout {
                kind,
                size_mm,
                lamps: at
                    .iter()
                    .map(|p| p.map_or([0.0; 2], |p| [p.X * 1000.0, p.Y * 1000.0]))
                    .collect(),
            };
            LAMP_LAYOUTS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert((vid, pid), layout);
            let mm = |m: f32| (m * 1000.0).round().clamp(0.0, f32::from(u16::MAX)) as u16;
            let lamp_list = infos
                .iter()
                .zip(&at)
                .map(|(l, p)| pcl::Lamp {
                    position: positions.then(|| p.map_or([0; 2], |p| [mm(p.X), mm(p.Y)])),
                    purposes: l
                        .as_ref()
                        .and_then(|l| l.Purposes().ok())
                        .map_or(0, |p| p.0),
                    colour: l.as_ref().is_some_and(|l| {
                        let levels = [l.RedLevelCount(), l.GreenLevelCount(), l.BlueLevelCount()];
                        let fixed = l.FixedColor().and_then(|c| c.Value()).is_ok();
                        !fixed && levels.into_iter().any(|n| n.unwrap_or(0) > 0)
                    }),
                })
                .collect();
            out.push(LampArrayDesc {
                vid,
                pid,
                info: LampArrayInfo {
                    lamp_count: count as u32,
                    positions,
                    // TimeSpan counts 100 ns.
                    min_update_us: lamps
                        .MinUpdateInterval()
                        .map_or(0, |t| (t.Duration.max(0) / 10) as u64),
                    kind,
                },
                size: (size_mm[0] > 0.0 && size_mm[1] > 0.0)
                    .then(|| [mm(size_mm[0] / 1000.0), mm(size_mm[1] / 1000.0)]),
                lamps: lamp_list,
            });
        }
        Ok(out)
    };
    read().unwrap_or_else(|e| {
        eprintln!("Foxglove: LampArray attributes: {e}");
        Vec::new()
    })
}

#[cfg(not(target_os = "windows"))]
pub fn lamp_arrays() -> Vec<LampArrayDesc> {
    Vec::new()
}

/// Whether a process with one of `names` runs now (a catalog conflict): one process snapshot,
/// taken only with a scan.
#[cfg(target_os = "windows")]
fn process_running(names: &[&str]) -> bool {
    any_process_running(names)
}

/// Whether a process with one of `names` (exe file names, any case) runs now: one snapshot,
/// taken when a caller asks (a scan, a Refresh or a change event), never on a timer.
#[cfg(target_os = "windows")]
pub(crate) fn any_process_running(names: &[&str]) -> bool {
    !process_ids(names).is_empty()
}

/// The ids of the processes with one of `names` (exe file names, any case), from one snapshot
/// taken when a caller asks.
#[cfg(target_os = "windows")]
pub(crate) fn process_ids(names: &[&str]) -> Vec<u32> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    // SAFETY: a process snapshot handle, closed below on every path.
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return Vec::new();
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    // SAFETY: `entry` is a valid PROCESSENTRY32W with dwSize set; `snap` is open.
    let mut more = unsafe { Process32FirstW(snap, &mut entry) }.is_ok();
    while more {
        let end = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
        if names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
            found.push(entry.th32ProcessID);
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(snap, &mut entry) }.is_ok();
    }
    // SAFETY: closes the snapshot opened above, once.
    let _ = unsafe { CloseHandle(snap) };
    found
}

#[cfg(not(target_os = "windows"))]
fn process_running(_names: &[&str]) -> bool {
    false
}

/// The feature that owns this file's store sections.
const STORE_OWNER: &str = "hideout.pclights";

#[cfg(test)]
mod tests {
    use super::*;
    use foxglove_devices::pc_lighting::{HidEntry, ZoneSpec};
    use std::sync::Arc;

    type Sent = Arc<Mutex<Vec<Vec<u8>>>>;

    /// The mocked HID writer: every report, in order.
    struct Recorder(Sent);

    impl HidWriter for Recorder {
        fn send(&mut self, reports: &[Vec<u8>]) -> foxglove_devices::Result<()> {
            self.0.lock().unwrap().extend(reports.iter().cloned());
            Ok(())
        }
    }

    fn worker(settings: Settings) -> (Worker, Sent) {
        worker_at(settings, None)
    }

    fn worker_at(settings: Settings, local: Option<PathBuf>) -> (Worker, Sent) {
        let sent: Sent = Arc::default();
        let s = sent.clone();
        let writers: Writers =
            Box::new(move |_path: &str| Ok(Box::new(Recorder(s.clone())) as Box<dyn HidWriter>));
        let lamps: LampArrays = Box::new(|| vec![g502()]);
        (
            Worker::new(Catalog::bundled(), local, settings, writers, lamps),
            sent,
        )
    }

    /// The mouse as Windows reports it: a mouse-kind array of 2 lamps, a logo and an accent.
    fn g502() -> LampArrayDesc {
        use foxglove_devices::pc_lighting::lamp_array::purpose;
        LampArrayDesc {
            vid: 0x046d,
            pid: 0xc332,
            info: LampArrayInfo {
                lamp_count: 2,
                positions: true,
                min_update_us: 33_000,
                kind: 2,
            },
            size: Some([68, 132]),
            lamps: vec![
                pcl::Lamp {
                    position: Some([34, 90]),
                    purposes: purpose::BRANDING,
                    colour: true,
                },
                pcl::Lamp {
                    position: Some([34, 30]),
                    purposes: purpose::ACCENT,
                    colour: true,
                },
            ],
        }
    }

    fn case_hid() -> Vec<HidEntry> {
        vec![
            HidEntry {
                vid: 0x103c,
                pid: 0x84fd,
                usage_page: 1,
                path: "tracer".into(),
                ..Default::default()
            },
            HidEntry {
                vid: 0x03f0,
                pid: 0x7397,
                usage_page: 1,
                path: "pump".into(),
                ..Default::default()
            },
            HidEntry {
                vid: 0x046d,
                pid: 0xc332,
                usage_page: 0x59,
                usage: 1,
                path: "vhf".into(),
                product: Some("G502 Proteus Spectrum".into()),
                ..Default::default()
            },
        ]
    }

    /// A colour saved on each of the 45L's five zones.
    fn case_saved() -> Settings {
        let mut settings = Settings::default();
        settings.devices.insert(
            CASE.into(),
            Saved {
                colors: ["1", "2", "5", "6", "7"]
                    .map(|z| (z.to_string(), format!("#11223{z}")))
                    .into(),
                match_keyboard: false,
                effect: None,
            },
        );
        settings
    }

    /// The reports for [`case_saved`]'s colours.
    fn case_saved_reports() -> Vec<Vec<u8>> {
        [1, 2, 5, 6, 7]
            .map(|z| report(z, [0x11, 0x22, 0x30 + z]))
            .into()
    }

    /// What the 45L is sent for the dark: the diamond white, every other zone black, through
    /// the same calibration as any colour.
    fn case_dark_reports() -> Vec<Vec<u8>> {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        let colors = (0..5)
            .map(|i| (i, if i == 0 { [255; 3] } else { [0; 3] }))
            .collect();
        let set = Msg::Set {
            key: CASE.into(),
            colors,
        };
        w.handle(set, false, &mut |_| {});
        take(&sent)
    }

    /// #1610: the display off darkens the case and keeps its diamond white; nothing is saved,
    /// nothing relights it while dark, and the wake puts the colours back.
    #[test]
    fn display_off_darkens_the_case_and_the_wake_puts_it_back() {
        let settings = case_saved();
        let (mut w, sent) = worker(settings.clone());
        w.scan(&case_hid(), &mut nothing(), false, true);
        assert_eq!(take(&sent), case_saved_reports(), "on arrival");
        w.handle(dark_msg(true), false, &mut |_| {});
        assert_eq!(take(&sent), case_dark_reports());
        for msg in [
            Msg::SceneStart,
            Msg::SceneFrame {
                key: CASE.into(),
                colors: vec![(1, [9, 9, 9])],
            },
            Msg::SceneEnd,
            Msg::LeaseShow {
                key: CASE.into(),
                colors: vec![(1, [8, 8, 8])],
            },
            Msg::LeaseEnd(CASE.into()),
            Msg::Recalibrate(CASE.into()),
            Msg::Woke { settled: true },
        ] {
            w.handle(msg, false, &mut |_| {});
        }
        w.scan(&case_hid(), &mut nothing(), false, true);
        assert!(take(&sent).is_empty(), "nothing lights it while dark");
        assert_eq!(
            w.drivers[CASE].colors()[1],
            Some(rgb([0x11, 0x22, 0x32])),
            "the page still shows its colour"
        );
        assert_eq!(
            toml::to_string(&w.settings).unwrap(),
            toml::to_string(&settings).unwrap()
        );
        w.handle(dark_msg(false), false, &mut |_| {});
        assert_eq!(take(&sent), case_saved_reports(), "back");
        w.handle(Msg::Woke { settled: true }, false, &mut |_| {});
        assert_eq!(take(&sent), case_saved_reports(), "and the second pass");
        assert!(w.snapshot().results.iter().all(|r| r.place != Place::Card));
    }

    /// #1610: a lease's colours come back if it is still on, and a colour picked in the dark
    /// is the one that comes back.
    #[test]
    fn the_wake_shows_what_is_current() {
        let (mut w, sent) = worker(case_saved());
        w.scan(&case_hid(), &mut nothing(), false, true);
        let lease = Msg::LeaseShow {
            key: CASE.into(),
            colors: vec![(1, [8, 8, 8])],
        };
        w.handle(lease, false, &mut |_| {});
        take(&sent);
        w.handle(Msg::Dark, false, &mut |_| {});
        assert_eq!(take(&sent), case_dark_reports(), "a leased board too");
        w.handle(dark_msg(false), false, &mut |_| {});
        assert!(take(&sent).contains(&report(2, [8, 8, 8])));
        w.handle(Msg::LeaseEnd(CASE.into()), false, &mut |_| {});
        w.handle(Msg::Dark, false, &mut |_| {});
        take(&sent);
        w.handle(Msg::Off(CASE.into()), false, &mut |_| {});
        assert!(take(&sent).is_empty());
        w.handle(dark_msg(false), false, &mut |_| {});
        let off: Vec<_> = [1, 2, 5, 6, 7].map(|z| report(z, [0; 3])).into();
        assert_eq!(take(&sent), off, "Lights off stays off");
        // An effect of its own is started again.
        w.handle(effect(Some("breathing")), false, &mut no_wait());
        w.handle(Msg::Dark, false, &mut |_| {});
        take(&sent);
        w.handle(dark_msg(false), false, &mut |_| {});
        assert!(!take(&sent).is_empty());
        assert_eq!(w.drivers[CASE].effect(), Some("breathing".into()));
        w.handle(Msg::Woke { settled: true }, false, &mut |_| {});
        assert!(w.snapshot().results.iter().all(|r| r.place != Place::Card));
    }

    /// #1610: no write while paused, under the vendor's app, or with nothing to bring back; a
    /// pause in the dark puts the lights back and a resume darkens them; a board arriving in
    /// the dark gets the dark.
    #[test]
    fn what_the_dark_leaves_alone() {
        // Nothing saved, nothing known.
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        let line = w.go_dark(false);
        assert!(line.contains("no colours known"), "{line}");
        w.handle(dark_msg(false), false, &mut |_| {});
        assert!(take(&sent).is_empty());
        // The vendor's app runs.
        let (mut w, sent) = worker(case_saved());
        w.scan(&case_hid(), &mut studio(), false, true);
        w.handle(Msg::Dark, false, &mut |_| {});
        w.handle(dark_msg(false), false, &mut |_| {});
        assert!(take(&sent).is_empty());
        // Paused.
        let (mut w, sent) = worker(case_saved());
        w.scan(&case_hid(), &mut nothing(), false, true);
        take(&sent);
        w.handle(Msg::Dark, true, &mut |_| {});
        assert!(take(&sent).is_empty());
        w.handle(Msg::PauseChanged, false, &mut |_| {});
        assert_eq!(take(&sent), case_dark_reports(), "resumed in the dark");
        w.handle(Msg::PauseChanged, true, &mut |_| {});
        assert_eq!(take(&sent), case_saved_reports(), "paused in the dark");
        w.handle(dark_msg(false), true, &mut |_| {});
        assert!(take(&sent).is_empty());
        // Arriving in the dark.
        let (mut w, sent) = worker(case_saved());
        w.dark = true;
        w.scan(&case_hid(), &mut nothing(), false, true);
        assert_eq!(take(&sent), case_dark_reports());
        w.handle(dark_msg(false), false, &mut |_| {});
        assert_eq!(take(&sent), case_saved_reports());
    }

    /// The HID writer that refuses while `fail` is set.
    struct Flaky(Sent, Arc<std::sync::atomic::AtomicBool>);

    impl HidWriter for Flaky {
        fn send(&mut self, reports: &[Vec<u8>]) -> foxglove_devices::Result<()> {
            if self.1.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(DeviceError::Disconnected);
            }
            self.0.lock().unwrap().extend(reports.iter().cloned());
            Ok(())
        }
    }

    /// The 45L's reports for one colour per zone, through the same path as any colour.
    fn case_reports(colors: &[(usize, [u8; 3])]) -> Vec<Vec<u8>> {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        let set = Msg::Set {
            key: CASE.into(),
            colors: colors.to_vec(),
        };
        w.handle(set, false, &mut |_| {});
        take(&sent)
    }

    fn case_white_reports() -> Vec<Vec<u8>> {
        case_reports(&[0, 1, 2, 3, 4].map(|i| (i, [255; 3])))
    }

    fn lease(colour: [u8; 3]) -> Msg {
        Msg::LeaseShow {
            key: CASE.into(),
            colors: (0..5).map(|i| (i, colour)).collect(),
        }
    }

    /// A next process on the same saved settings, as the first scan finds the case.
    fn restarted(before: &Worker, display_off: bool) -> (Worker, Sent) {
        let saved = toml::to_string(&before.settings).unwrap();
        let (mut w, sent) = worker(toml::from_str(&saved).unwrap());
        w.read_display(|| display_off);
        w.scan(&case_hid(), &mut nothing(), false, true);
        (w, sent)
    }

    /// #1610: a restart while saved boards are dark lights them again, with the display on at
    /// the start or only later.
    #[test]
    fn restart_parity_a_dark_board_comes_back() {
        for display_off in [false, true] {
            let (mut w, _sent) = worker(case_saved());
            w.scan(&case_hid(), &mut nothing(), false, true);
            w.handle(Msg::Dark, false, &mut |_| {});
            let (mut after, sent) = restarted(&w, display_off);
            if display_off {
                assert_eq!(take(&sent), case_dark_reports());
                after.handle(dark_msg(false), false, &mut |_| {});
            }
            assert_eq!(take(&sent), case_saved_reports(), "{display_off}");
        }
    }

    /// #1610: a board only a scene or a preview colours, with nothing saved, is never darkened,
    /// so no restart can leave it black.
    #[test]
    fn restart_parity_memory_only_colours_are_left_alone() {
        let preview = Msg::Show {
            key: CASE.into(),
            colors: (0..5).map(|i| (i, [7, 7, 7])).collect(),
        };
        let frame = Msg::SceneFrame {
            key: CASE.into(),
            colors: (0..5).map(|i| (i, [9, 9, 9])).collect(),
        };
        for msgs in [vec![preview], vec![Msg::SceneStart, frame]] {
            let (mut w, sent) = worker(Settings::default());
            w.scan(&case_hid(), &mut nothing(), false, true);
            for msg in msgs {
                w.handle(msg, false, &mut |_| {});
            }
            take(&sent);
            w.handle(Msg::Dark, false, &mut |_| {});
            w.handle(Msg::HandBack, false, &mut |_| {});
            assert!(take(&sent).is_empty());
            let (_after, sent) = restarted(&w, false);
            assert!(take(&sent).is_empty());
        }
    }

    /// #1610: a leased board with nothing saved goes dark, and a quit writes it back before
    /// the process goes, also while paused after a failed write-back; nothing darkens after.
    #[test]
    fn restart_parity_a_quit_writes_a_dark_leased_board_back() {
        for ended_in_the_dark in [false, true] {
            let (mut w, sent) = worker(Settings::default());
            w.scan(&case_hid(), &mut nothing(), false, true);
            w.handle(lease([8, 8, 8]), false, &mut |_| {});
            take(&sent);
            w.handle(Msg::Dark, false, &mut |_| {});
            assert_eq!(take(&sent), case_dark_reports());
            if ended_in_the_dark {
                w.handle(Msg::LeaseEnd(CASE.into()), false, &mut |_| {});
                assert!(take(&sent).is_empty());
            }
            w.handle(Msg::HandBack, false, &mut |_| {});
            // Nothing was known before the lease and nothing is saved: white.
            assert_eq!(take(&sent), case_white_reports(), "{ended_in_the_dark}");
            w.handle(Msg::Dark, false, &mut |_| {});
            assert!(take(&sent).is_empty(), "quitting: nothing goes dark");
        }
    }

    /// #1610: a board on "Match keyboard" with nothing saved goes dark with the diamond white,
    /// and the keyboard's colour comes back at the wake and at a quit.
    #[test]
    fn a_board_on_match_keyboard_goes_dark_and_comes_back() {
        for back in [dark_msg(false), Msg::HandBack] {
            let (mut w, sent) = worker(Settings::default());
            w.scan(&case_hid(), &mut nothing(), false, true);
            w.handle(Msg::Match(CASE.into(), true), false, &mut no_wait());
            w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
            take(&sent);
            w.handle(Msg::Dark, false, &mut |_| {});
            assert_eq!(take(&sent), case_dark_reports());
            w.handle(back, false, &mut |_| {});
            assert_eq!(
                take(&sent),
                case_reports(&[0, 1, 2, 3, 4].map(|i| (i, [0, 0, 255])))
            );
        }
    }

    /// What the store last took, as TOML.
    type Disk = Arc<Mutex<String>>;

    /// A worker saving to a fake store, which refuses while `fail` is set.
    fn stored_worker(fail: bool) -> (Worker, Sent, Disk, Arc<Mutex<usize>>) {
        let (w, sent) = worker(Settings::default());
        let disk = Disk::default();
        let saves: Arc<Mutex<usize>> = Arc::default();
        let (d, n) = (disk.clone(), saves.clone());
        let w = w.with_saver(Box::new(move |s| {
            if fail {
                return Err("disk full".into());
            }
            *d.lock().unwrap() = toml::to_string(s).unwrap();
            *n.lock().unwrap() += 1;
            Ok(())
        }));
        (w, sent, disk, saves)
    }

    /// The case matching a blue keyboard, nothing of the user's own saved, then dark.
    fn dark_on_match() -> (Worker, Sent, Disk) {
        let (mut w, sent, disk, _) = stored_worker(false);
        w.scan(&case_hid(), &mut nothing(), false, true);
        w.handle(Msg::Match(CASE.into(), true), false, &mut no_wait());
        w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
        take(&sent);
        w.handle(Msg::Dark, false, &mut |_| {});
        assert_eq!(take(&sent), case_dark_reports());
        (w, sent, disk)
    }

    fn case_blue_reports() -> Vec<Vec<u8>> {
        case_reports(&[0, 1, 2, 3, 4].map(|i| (i, [0, 0, 255])))
    }

    fn rainbow() -> Msg {
        Msg::Keyboard(KeyboardLights {
            effect: 2,
            ..solid(0)
        })
    }

    /// A next process on what the store holds.
    fn from_disk(disk: &Disk, display_off: bool) -> (Worker, Sent) {
        let (mut w, sent) = worker(toml::from_str(&disk.lock().unwrap()).unwrap());
        w.read_display(|| display_off);
        w.scan(&case_hid(), &mut nothing(), false, true);
        (w, sent)
    }

    /// #1610: a restart while a board on "Match keyboard" is dark brings the last followed
    /// colour back, with no keyboard report or with a rainbow one.
    #[test]
    fn restart_parity_a_dark_matching_board_comes_back() {
        for report in [None, Some(rainbow())] {
            for display_off in [false, true] {
                let (_before, _, disk) = dark_on_match();
                let (mut after, sent) = from_disk(&disk, display_off);
                let case = format!("{report:?}, {display_off}");
                if display_off {
                    assert_eq!(take(&sent), case_dark_reports(), "{case}");
                } else {
                    assert_eq!(take(&sent), case_blue_reports(), "{case}");
                }
                if let Some(msg) = report.clone() {
                    after.handle(msg, false, &mut no_wait());
                    assert!(take(&sent).is_empty(), "{case}");
                }
                if display_off {
                    after.handle(dark_msg(false), false, &mut |_| {});
                    assert_eq!(take(&sent), case_blue_reports(), "{case}");
                }
                assert!(after.settings.devices[CASE].colors.is_empty(), "{case}");
            }
        }
    }

    /// #1610: a matching board that arrives again in the dark, the keyboard on a rainbow,
    /// stays dark and comes back at the wake.
    #[test]
    fn restart_parity_a_matching_board_arriving_again_in_the_dark_comes_back() {
        let (mut w, sent, _) = dark_on_match();
        w.handle(rainbow(), false, &mut no_wait());
        w.scan(&[], &mut nothing(), false, true);
        w.scan(&case_hid(), &mut nothing(), false, true);
        assert_eq!(take(&sent), case_dark_reports());
        w.handle(dark_msg(false), false, &mut |_| {});
        assert_eq!(take(&sent), case_blue_reports());
    }

    /// #1610: the followed colour is saved when it changes only, and one the store refused
    /// darkens nothing.
    #[test]
    fn a_followed_colour_is_saved_once_and_must_be_saved_to_go_dark() {
        let (mut w, _sent, _, saves) = stored_worker(false);
        w.scan(&case_hid(), &mut nothing(), false, true);
        w.handle(Msg::Match(CASE.into(), true), false, &mut no_wait());
        for _ in 0..3 {
            w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
            w.save();
            w.handle(rainbow(), false, &mut no_wait());
            w.save();
        }
        w.handle(Msg::Dark, false, &mut |_| {});
        assert_eq!(*saves.lock().unwrap(), 1);

        let (mut w, sent, _, _) = stored_worker(true);
        w.scan(&case_hid(), &mut nothing(), false, true);
        w.handle(Msg::Match(CASE.into(), true), false, &mut no_wait());
        w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
        w.save();
        take(&sent);
        w.handle(Msg::Dark, false, &mut |_| {});
        assert!(take(&sent).is_empty());
    }

    /// #1610: what the keyboard shows during a scene is neither followed nor saved.
    #[test]
    fn a_scene_colour_is_not_saved_as_followed() {
        let (mut w, _sent, _, saves) = stored_worker(false);
        w.scan(&case_hid(), &mut nothing(), false, true);
        w.handle(Msg::Match(CASE.into(), true), false, &mut no_wait());
        w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
        w.save();
        w.handle(Msg::SceneStart, false, &mut no_wait());
        for hue in [0, 60, 120] {
            w.handle(Msg::Keyboard(solid(hue)), false, &mut no_wait());
            w.save();
        }
        assert_eq!(w.settings.followed[CASE], "#0000ff");
        assert_eq!(*saves.lock().unwrap(), 1);

        // The keyboard's own colour, reported after the scene, is followed again.
        w.handle(Msg::SceneEnd, false, &mut no_wait());
        w.handle(Msg::Keyboard(solid(0)), false, &mut no_wait());
        w.save();
        assert_eq!(w.settings.followed[CASE], "#ff0000");
    }

    /// #1610: "Match keyboard" turned off, by its box or by picking colours, drops the
    /// followed colour; the user's own stay.
    #[test]
    fn match_keyboard_off_drops_the_followed_colour() {
        let pick = Msg::Set {
            key: CASE.into(),
            colors: (0..5).map(|i| (i, [7, 7, 7])).collect(),
        };
        for off in [Msg::Match(CASE.into(), false), pick] {
            let (mut w, sent, disk) = dark_on_match();
            w.handle(dark_msg(false), false, &mut |_| {});
            w.handle(off.clone(), false, &mut no_wait());
            w.save();
            assert!(w.settings.followed.is_empty(), "{off:?}");
            take(&sent);
            let (after, sent) = from_disk(&disk, false);
            assert!(after.settings.followed.is_empty(), "{off:?}");
            let own = if after.settings.devices[CASE].colors.is_empty() {
                Vec::new()
            } else {
                case_reports(&[0, 1, 2, 3, 4].map(|i| (i, [7, 7, 7])))
            };
            assert_eq!(take(&sent), own, "{off:?}");
        }
    }

    /// A settings file from before the followed colours loads, and gains nothing unasked.
    #[test]
    fn settings_without_followed_colours_load() {
        let old = "[devices.\"103c:84fd\"]\nmatch_keyboard = true\n\
                   [devices.\"103c:84fd\".colors]\n1 = \"#112231\"\n";
        let s: Settings = toml::from_str(old).unwrap();
        assert!(s.followed.is_empty() && s.devices[CASE].match_keyboard);
        assert_eq!(s.devices[CASE].colors["1"], "#112231");
        assert!(!toml::to_string(&s).unwrap().contains("followed"));
    }

    /// A wait for a request sent after a scene end waits for that request: the scene end is
    /// numbered like any other. The only test that sends on a queue.
    #[test]
    fn a_wait_after_a_scene_end_waits_for_its_own_request() {
        let (tx, rx) = mpsc::channel();
        let q = Mutex::new(tx);
        let short = Duration::from_millis(10);
        // No worker takes it, so this only sends.
        end_scene_on(&q, Duration::ZERO);
        let later = ticketed(&q.lock().unwrap(), Msg::Scan).unwrap();
        assert_eq!(rx.recv().unwrap(), Msg::SceneEnd);
        drop(Handled(1));
        assert!(!handled(later, short), "only the scene end is done");
        assert_eq!(rx.recv().unwrap(), Msg::Scan);
        drop(Handled(1));
        assert!(handled(later, short));
    }

    /// #1610: a quit while dark puts a saved board's colours back, and a quit with the display
    /// on writes nothing.
    #[test]
    fn a_quit_leaves_no_board_dark() {
        let (mut w, sent) = worker(case_saved());
        w.scan(&case_hid(), &mut nothing(), false, true);
        take(&sent);
        w.handle(Msg::HandBack, false, &mut |_| {});
        assert!(take(&sent).is_empty());
        let (mut w, sent) = worker(case_saved());
        w.scan(&case_hid(), &mut nothing(), false, true);
        w.handle(Msg::Dark, false, &mut |_| {});
        take(&sent);
        w.handle(Msg::HandBack, true, &mut |_| {});
        assert_eq!(take(&sent), case_saved_reports());
    }

    /// #1610: with only the fans saved, the fans go dark and nothing is written to the diamond
    /// or the interior.
    #[test]
    fn only_the_saved_fans_go_dark() {
        let mut settings = case_saved();
        let saved = settings.devices.get_mut(CASE).unwrap();
        saved.colors.retain(|z, _| z != "1" && z != "2");
        let (mut w, sent) = worker(settings);
        w.scan(&case_hid(), &mut nothing(), false, true);
        take(&sent);
        w.handle(Msg::Dark, false, &mut |_| {});
        let dark: Vec<_> = [5, 6, 7].map(|z| report(z, [0; 3])).into();
        assert_eq!(take(&sent), dark);
        w.handle(dark_msg(false), false, &mut |_| {});
        assert_eq!(take(&sent), case_saved_reports()[2..]);
    }

    /// #1610: a lease that starts while dark shows at the wake, on a board that had nothing to
    /// darken; so does a write to a board left to its firmware.
    #[test]
    fn a_write_held_in_the_dark_arrives_at_the_wake() {
        for own in [false, true] {
            let (mut w, sent) = worker(Settings::default());
            w.scan(&case_hid(), &mut nothing(), false, true);
            if own {
                for f in &mut w.found {
                    f.away = pcl::DeviceAway::Own;
                }
            }
            w.handle(Msg::Dark, false, &mut |_| {});
            w.handle(lease([8, 8, 8]), false, &mut |_| {});
            assert!(take(&sent).is_empty(), "own: {own}");
            w.handle(dark_msg(false), false, &mut |_| {});
            let want = case_reports(&[0, 1, 2, 3, 4].map(|i| (i, [8, 8, 8])));
            assert_eq!(take(&sent), want, "own: {own}");
        }
    }

    /// #1610: a darkened board that has an effect saved, no colour, and a scene that doesn't
    /// draw it at the wake goes white rather than stay black.
    #[test]
    fn a_darkened_board_with_nothing_to_write_goes_white() {
        let mut settings = Settings::default();
        settings.devices.insert(
            CASE.into(),
            Saved {
                colors: Default::default(),
                match_keyboard: false,
                effect: Some("breathing".into()),
            },
        );
        let (mut w, sent) = worker(settings);
        w.scan(&case_hid(), &mut nothing(), false, true);
        // As after a restart in the dark: no colour is known.
        w.drivers.clear();
        w.found.clear();
        w.scene = Some(BTreeMap::from([(CASE.to_string(), vec![None; 5])]));
        w.dark = true;
        w.scan(&case_hid(), &mut nothing(), false, false);
        take(&sent);
        w.handle(dark_msg(false), false, &mut |_| {});
        assert_eq!(take(&sent), case_white_reports());
    }

    /// #1610: a write-back that failed for a pause is made at the resume, and the card says
    /// so if it fails again.
    #[test]
    fn a_resume_pays_what_is_still_owed() {
        use std::sync::atomic::Ordering::SeqCst;
        for works in [true, false] {
            let sent: Sent = Arc::default();
            let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (s, f) = (sent.clone(), fail.clone());
            let writers: Writers = Box::new(move |_path: &str| {
                Ok(Box::new(Flaky(s.clone(), f.clone())) as Box<dyn HidWriter>)
            });
            let lamps: LampArrays = Box::new(|| vec![g502()]);
            let mut w = Worker::new(Catalog::bundled(), None, case_saved(), writers, lamps);
            w.scan(&case_hid(), &mut nothing(), false, true);
            w.handle(Msg::Dark, false, &mut |_| {});
            take(&sent);
            fail.store(true, SeqCst);
            w.handle(Msg::PauseChanged, true, &mut |_| {});
            w.handle(dark_msg(false), true, &mut |_| {});
            fail.store(!works, SeqCst);
            w.handle(Msg::PauseChanged, false, &mut |_| {});
            let card = w.snapshot().results.iter().any(|r| r.place == Place::Card);
            assert_eq!(card, !works);
            if works {
                assert_eq!(take(&sent), case_saved_reports());
            }
        }
    }

    /// #1610: a second wake during the wait gets its own full wait, on the same waiter.
    #[test]
    fn a_newer_wake_is_waited_for() {
        let t = std::time::Instant::now();
        let ms = std::time::Duration::from_millis;
        let mut s = Settle {
            woke_at: None,
            waiting: false,
        };
        assert!(s.woke(t), "starts a waiter");
        assert!(!s.woke(t + ms(4900)), "the same one");
        assert_eq!(s.left(t + WAKE_SETTLE), Some(ms(4900)));
        assert_eq!(s.left(t + ms(4900) + WAKE_SETTLE), None);
        assert!(s.woke(t + ms(20_000)), "a new one");
    }

    /// #1610: the display state read at startup decides how the first boards arrive.
    #[test]
    fn a_start_reads_the_display_state() {
        for off in [true, false] {
            let (mut w, sent) = worker(case_saved());
            w.read_display(|| off);
            w.scan(&case_hid(), &mut nothing(), false, true);
            let want = if off {
                case_dark_reports()
            } else {
                case_saved_reports()
            };
            assert_eq!(take(&sent), want, "display off: {off}");
        }
    }

    /// #1610: a wake while the PC is still locked shows the saved colours (the lock released
    /// the scene), and the scene draws again after the unlock.
    #[test]
    fn a_wake_while_locked_shows_the_saved_colours() {
        let (mut w, sent) = worker(case_saved());
        w.scan(&case_hid(), &mut nothing(), false, true);
        let frame = || Msg::SceneFrame {
            key: CASE.into(),
            colors: vec![(1, [9, 9, 9])],
        };
        w.handle(Msg::SceneStart, false, &mut |_| {});
        w.handle(frame(), false, &mut |_| {});
        take(&sent);
        w.handle(Msg::Dark, false, &mut |_| {});
        assert_eq!(take(&sent), case_dark_reports());
        w.handle(Msg::SceneEnd, false, &mut |_| {});
        assert!(take(&sent).is_empty(), "the lock's release writes nothing");
        // Locking is no edge for the lights, so the display coming on is the wake.
        w.handle(dark_msg(false), false, &mut |_| {});
        assert_eq!(take(&sent), case_saved_reports());
        w.handle(Msg::SceneStart, false, &mut |_| {});
        w.handle(frame(), false, &mut |_| {});
        assert!(take(&sent).contains(&report(2, [9, 9, 9])), "unlocked");
    }

    /// #1610: a Dynamic Lighting device nothing was set on in Foxglove is left alone, at the
    /// dark and at the wake, though Windows would let Foxglove drive it.
    #[test]
    fn the_dark_leaves_a_lamp_array_not_set_up_alone() {
        let calls = LampCalls::default();
        let access = Arc::new(Mutex::new(pcl::LampAccess {
            available: true,
            enabled: true,
        }));
        let (w, _sent) = worker(Settings::default());
        let mut w = w.with_lamp_opener(fake_lamps_with(&calls, &access));
        w.scan(&case_hid(), &mut nothing(), false, true);
        assert!(w.drivers.contains_key("046d:c332"), "listed and open");
        let line = w.go_dark(false);
        assert!(line.contains("G502 Proteus Spectrum (no colours"), "{line}");
        w.handle(dark_msg(false), false, &mut |_| {});
        w.handle(Msg::Woke { settled: true }, false, &mut |_| {});
        assert!(calls.lock().unwrap().is_empty());
        assert!(w.snapshot().results.iter().all(|r| r.place != Place::Card));
    }

    /// A suspend's ask, handled on this thread; gives its log line.
    fn sleep(w: &mut Worker, paused: bool) -> String {
        let ask = SleepAsk::new(lights_dark::SLEEP_WAIT);
        w.handle(Msg::Sleep(ask.clone()), paused, &mut |_| {});
        ask.wait()
    }

    /// A tracker whose news lands in a queue, as the worker's does.
    fn tracked() -> (Arc<lights_dark::Tracker>, mpsc::Receiver<Msg>) {
        let tracker = Arc::new(lights_dark::Tracker::new());
        let (tx, rx) = mpsc::channel();
        tracker.subscribe(move |light| {
            let _ = tx.send(light_msg(light));
        });
        (tracker, rx)
    }

    /// Suspends on another thread (as Windows' callback) while this one is the worker.
    fn suspend_and_handle(
        tracker: &Arc<lights_dark::Tracker>,
        rx: &mpsc::Receiver<Msg>,
        w: &mut Worker,
    ) -> String {
        let t = tracker.clone();
        let callback = std::thread::spawn(move || t.suspend(lights_dark::SLEEP_WAIT));
        let msg = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        w.handle(msg, false, &mut |_| {});
        callback.join().unwrap().expect("asked")
    }

    /// #1610 A15: a suspend with the display on darkens the case (diamond white); the resume
    /// with the display on puts it back with no display edge.
    #[test]
    fn a_suspend_darkens_and_a_resume_with_the_display_on_restores() {
        let (mut w, sent) = worker(case_saved());
        w.scan(&case_hid(), &mut nothing(), false, true);
        take(&sent);
        let (tracker, rx) = tracked();
        let line = suspend_and_handle(&tracker, &rx, &mut w);
        assert!(
            line.starts_with("PC lights: dark for sleep: 1 set in "),
            "{line}"
        );
        assert!(line.ends_with("; not reached: none"), "{line}");
        assert_eq!(take(&sent), case_dark_reports());
        w.handle(Msg::Woke { settled: true }, false, &mut |_| {});
        assert!(
            take(&sent).is_empty(),
            "a settle pass in the sleep writes nothing"
        );
        tracker.resume(|| false);
        tracker.resume(|| false);
        let news: Vec<_> = rx.try_iter().collect();
        assert_eq!(
            news,
            [dark_msg(false)],
            "Windows' second resume says nothing"
        );
        w.handle(dark_msg(false), false, &mut |_| {});
        assert_eq!(take(&sent), case_saved_reports());
    }

    /// #1610 A15: both reasons must clear. A resume with the display off stays dark; a
    /// display edge while asleep waits for the resume.
    #[test]
    fn the_lights_come_back_only_when_neither_reason_holds() {
        let (mut w, sent) = worker(case_saved());
        w.scan(&case_hid(), &mut nothing(), false, true);
        take(&sent);
        let (tracker, rx) = tracked();
        tracker.display(true);
        w.handle(rx.try_recv().unwrap(), false, &mut |_| {});
        assert_eq!(take(&sent), case_dark_reports());
        suspend_and_handle(&tracker, &rx, &mut w);
        take(&sent);
        tracker.resume(|| true);
        let msg = rx.try_recv().unwrap();
        assert_eq!(msg, Msg::Dark, "still dark");
        w.handle(msg, false, &mut |_| {});
        assert_eq!(take(&sent), case_dark_reports(), "and written again");
        suspend_and_handle(&tracker, &rx, &mut w);
        take(&sent);
        tracker.display(true);
        tracker.heard(super::super::away::Change::Locked, || false);
        assert!(rx.try_recv().is_err(), "asleep: off and a lock say nothing");
        tracker.resume(|| false);
        w.handle(rx.try_recv().unwrap(), false, &mut |_| {});
        assert_eq!(take(&sent), case_saved_reports());
    }

    /// #1610: with no resume heard, a display coming on or an unlock ends the sleep; a resume
    /// after it changes nothing, and the next suspend asks again.
    #[test]
    fn a_missed_resume_is_made_up_by_the_display_or_an_unlock() {
        use super::super::away::Change;
        for change in [Change::DisplayOn, Change::Unlocked] {
            let (mut w, sent) = worker(case_saved());
            w.scan(&case_hid(), &mut nothing(), false, true);
            take(&sent);
            let (tracker, rx) = tracked();
            suspend_and_handle(&tracker, &rx, &mut w);
            take(&sent);
            tracker.heard(change, || false);
            assert!(!tracker.asleep(), "{change:?}");
            let news: Vec<_> = rx.try_iter().collect();
            assert_eq!(news, [dark_msg(false)], "{change:?}");
            w.handle(dark_msg(false), false, &mut |_| {});
            assert_eq!(take(&sent), case_saved_reports(), "{change:?}");
            assert!(!tracker.resume(|| false));
            tracker.heard(Change::Unlocked, || false);
            assert!(rx.try_recv().is_err(), "awake: nothing to say");
            suspend_and_handle(&tracker, &rx, &mut w);
            assert_eq!(take(&sent), case_dark_reports(), "{change:?}");
        }
    }

    /// #1610: `away = "own"` with `sleep = "dark"`: after a resume with the display off the
    /// board gets its colours back, once, and later writes wait for the wake.
    #[test]
    fn away_own_gets_its_colours_back_after_a_sleep() {
        let (mut w, sent) = worker(case_saved());
        w.scan(&case_hid(), &mut nothing(), false, true);
        for f in w.found.iter_mut().filter(|f| f.key == CASE) {
            (f.away, f.sleep) = (pcl::DeviceAway::Own, pcl::DeviceAway::Dark);
        }
        take(&sent);
        sleep(&mut w, false);
        assert_eq!(take(&sent), case_dark_reports());
        w.handle(Msg::Dark, false, &mut |_| {});
        assert_eq!(take(&sent), case_saved_reports());
        w.handle(Msg::Dark, false, &mut |_| {});
        assert!(take(&sent).is_empty(), "left to its firmware again");
        w.handle(lease([9, 9, 9]), false, &mut |_| {});
        assert!(take(&sent).is_empty(), "held until the wake");
    }

    /// #1610: a write that fails at sleep is named as not reached.
    #[test]
    fn a_failed_write_at_sleep_is_not_reached() {
        let sent: Sent = Arc::default();
        let fail: Arc<std::sync::atomic::AtomicBool> = Arc::default();
        let (s, f) = (sent.clone(), fail.clone());
        let writers: Writers = Box::new(move |_path: &str| {
            Ok(Box::new(Flaky(s.clone(), f.clone())) as Box<dyn HidWriter>)
        });
        let lamps: LampArrays = Box::new(Vec::new);
        let mut w = Worker::new(Catalog::bundled(), None, case_saved(), writers, lamps);
        w.scan(&case_hid(), &mut nothing(), false, true);
        fail.store(true, std::sync::atomic::Ordering::SeqCst);
        let line = sleep(&mut w, false);
        assert!(line.contains(": 0 set in "), "{line}");
        assert!(!line.ends_with("not reached: none"), "{line}");
    }

    /// #1610: `sleep = "own"` writes nothing at sleep, and the wake still ends as it should.
    /// With the display off after the resume, `away` counts again.
    #[test]
    fn sleep_own_leaves_a_device_to_its_firmware() {
        let (mut w, sent) = worker(case_saved());
        w.scan(&case_hid(), &mut nothing(), false, true);
        for f in w.found.iter_mut().filter(|f| f.key == CASE) {
            f.sleep = pcl::DeviceAway::Own;
        }
        take(&sent);
        let line = sleep(&mut w, false);
        assert!(line.contains(": 0 set in "), "{line}");
        assert!(line.ends_with("; not reached: none"), "{line}");
        assert!(take(&sent).is_empty());
        w.handle(Msg::Dark, false, &mut |_| {});
        assert_eq!(
            take(&sent),
            case_dark_reports(),
            "display off after the resume"
        );
        let line = sleep(&mut w, false);
        assert!(line.ends_with("; not reached: none"), "{line}");
        assert!(
            take(&sent).is_empty(),
            "stays as the display's dark left it"
        );
        w.handle(dark_msg(false), false, &mut |_| {});
        assert_eq!(take(&sent), case_saved_reports());
    }

    /// #1610: a suspend while paused or quitting writes nothing.
    #[test]
    fn a_suspend_paused_or_quitting_writes_nothing() {
        let (mut w, sent) = worker(case_saved());
        w.scan(&case_hid(), &mut nothing(), false, true);
        take(&sent);
        let line = sleep(&mut w, true);
        assert!(line.contains(": 0 set in "), "{line}");
        assert!(take(&sent).is_empty());
        w.handle(Msg::HandBack, false, &mut |_| {});
        take(&sent);
        sleep(&mut w, false);
        assert!(take(&sent).is_empty());
        let (tracker, rx) = tracked();
        tracker.quitting();
        assert_eq!(tracker.suspend(lights_dark::SLEEP_WAIT), None);
        assert!(rx.try_recv().is_err());
    }

    /// #1610: a worker that doesn't answer holds sleep back for the wait only, and an ask
    /// that old is not written.
    #[test]
    fn a_stale_ask_writes_nothing() {
        let (mut w, sent) = worker(case_saved());
        w.scan(&case_hid(), &mut nothing(), false, true);
        take(&sent);
        let ask = SleepAsk::new(Duration::ZERO);
        w.handle(Msg::Sleep(ask.clone()), false, &mut |_| {});
        assert!(take(&sent).is_empty());
        assert!(!ask.wait().ends_with("not reached: none"));
        let (tracker, _rx) = tracked();
        let line = tracker.suspend(Duration::from_millis(20)).unwrap();
        assert!(line.contains("not reached: every device"), "{line}");
    }

    /// A HID writer whose first write after it is armed waits to be released.
    struct Stuck(Sent, Arc<Mutex<Option<mpsc::Receiver<()>>>>);

    impl HidWriter for Stuck {
        fn send(&mut self, reports: &[Vec<u8>]) -> foxglove_devices::Result<()> {
            let held = self.1.lock().unwrap().take();
            if let Some(release) = held {
                let _ = release.recv_timeout(Duration::from_secs(10));
            }
            self.0.lock().unwrap().extend(reports.iter().cloned());
            Ok(())
        }
    }

    /// #1610 A16: a board that blocks holds sleep back no longer than the wait; it and the
    /// devices after it are named as not reached, and nothing more is written for that
    /// suspend.
    #[test]
    fn a_blocked_write_does_not_hold_sleep_back() {
        let sent: Sent = Arc::default();
        let arm: Arc<Mutex<Option<mpsc::Receiver<()>>>> = Arc::default();
        let (s, a) = (sent.clone(), arm.clone());
        let writers: Writers = Box::new(move |_path: &str| {
            Ok(Box::new(Stuck(s.clone(), a.clone())) as Box<dyn HidWriter>)
        });
        let lamps: LampArrays = Box::new(|| vec![g502()]);
        let mut settings = case_saved();
        settings.devices.insert(
            "046d:c332".into(),
            Saved {
                colors: [("0".to_string(), "#112233".to_string())].into(),
                match_keyboard: false,
                effect: None,
            },
        );
        let calls = LampCalls::default();
        let access = Arc::new(Mutex::new(pcl::LampAccess {
            available: true,
            enabled: true,
        }));
        let mut w = Worker::new(Catalog::bundled(), None, settings, writers, lamps)
            .with_lamp_opener(fake_lamps_with(&calls, &access));
        w.scan(&case_hid(), &mut nothing(), false, true);
        calls.lock().unwrap().clear();
        let (release, held) = mpsc::channel();
        *arm.lock().unwrap() = Some(held);
        let (tracker, rx) = tracked();
        let t = tracker.clone();
        let callback = std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let line = t.suspend(lights_dark::SLEEP_WAIT).unwrap();
            let took = started.elapsed();
            let _ = release.send(());
            (line, took)
        });
        let msg = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        w.handle(msg, false, &mut |_| {});
        let (line, took) = callback.join().unwrap();
        // The slack is for a loaded machine.
        assert!(
            took < lights_dark::SLEEP_WAIT + Duration::from_secs(2),
            "{took:?}"
        );
        assert!(line.contains(": 0 set in "), "{line}");
        let (_, missed) = line.split_once("not reached: ").unwrap();
        assert!(
            missed.contains(", "),
            "the stuck case and what follows: {line}"
        );
        assert!(missed.contains("G502"), "{line}");
        assert!(!missed.starts_with("G502"), "HID boards go first: {line}");
        assert!(
            calls.lock().unwrap().is_empty(),
            "nothing after the time ran out"
        );
    }

    /// #1610: Foxglove's own boards, then Dynamic Lighting, then OpenRGB.
    #[test]
    fn a_suspend_goes_quickest_first() {
        let mut order = [
            Control::OpenRgb,
            Control::LampArray,
            Control::Driver(Protocol::OmenTracer),
        ];
        order.sort_by_key(|c| sleep_rank(*c));
        assert!(matches!(
            order,
            [Control::Driver(_), Control::LampArray, Control::OpenRgb]
        ));
    }

    /// The 45L's report for one zone, built from #423's layout.
    fn report(zone: u8, c: [u8; 3]) -> Vec<u8> {
        let mut b = vec![0u8; 59];
        b[2] = 0x12;
        b[3] = 0x01;
        b[4] = 1;
        b[5] = 1;
        let at = 0x08 + 3 * usize::from(zone - 1);
        b[at..at + 3].copy_from_slice(&c);
        b[0x30] = 0x64;
        b[0x31] = 0x02;
        b[0x36] = zone;
        b[0x37] = 0x01;
        b
    }

    /// No conflicting app runs.
    fn nothing() -> impl FnMut(&[&str]) -> bool {
        |_| false
    }

    /// The 45L's vendor tool runs (the bundled catalog's conflict, by its exe name).
    fn studio() -> impl FnMut(&[&str]) -> bool {
        |names: &[&str]| {
            names
                .iter()
                .any(|n| n.eq_ignore_ascii_case("lightstudio.exe"))
        }
    }

    fn no_wait() -> impl FnMut(std::time::Duration) {
        |_| {}
    }

    #[test]
    fn a_scan_makes_a_board_a_lease_target_and_a_lease_gives_the_colours_back() {
        use super::super::api::AppDevices;
        use foxglove_plugin_host::Devices as _;
        struct Nop;
        impl super::super::board_sources::Sink for Nop {
            fn show(&self, _: &str, _: &[(usize, [u8; 3])]) -> foxglove_devices::Result<()> {
                Ok(())
            }
            fn release(&self, _: &str) {}
        }
        let (w, sent) = worker(Settings::default());
        let mut w = w.with_lease_sink(Arc::new(Nop));
        // A serial of its own: the registry is process-wide.
        let mut hid = case_hid();
        hid[0].serial = Some("S2WORKER".into());
        let key = "103c:84fd:S2WORKER";
        let id = super::super::board_sources::lease_id(key);
        let lease = |conn| {
            AppDevices.call_from(
                conn,
                "lighting.lease",
                serde_json::json!({"device": id, "priority": "normal",
                    "color": {"hue": 0, "saturation": 100, "brightness": 100}}),
            )
        };
        assert!(lease(7301).is_err());
        w.scan(&hid, &mut nothing(), false, true);
        assert!(
            w.drivers.contains_key(key),
            "{:?}",
            w.drivers.keys().collect::<Vec<_>>()
        );
        assert!(lease(7301).is_ok());
        // The pump cap (recognised, not controllable) and the mouse (S1's) are not boards.
        assert_eq!(w.leaseable.len(), 1);

        // The worker's side of a lease: colours before it come back at its end.
        w.handle(
            Msg::Set {
                key: key.into(),
                colors: vec![(0, [1, 2, 3])],
            },
            false,
            &mut no_wait(),
        );
        w.handle(
            Msg::LeaseShow {
                key: key.into(),
                colors: vec![(0, [255, 0, 0])],
            },
            false,
            &mut no_wait(),
        );
        assert_eq!(w.drivers[key].colors()[0], Some(rgb([255, 0, 0])));
        w.handle(Msg::LeaseEnd(key.into()), true, &mut no_wait());
        assert_eq!(w.drivers[key].colors()[0], Some(rgb([1, 2, 3])));
        drop(sent);

        w.scan(&[], &mut nothing(), false, false);
        assert!(w.leaseable.is_empty());
        assert!(lease(7301).is_err(), "gone with the board");
    }

    /// #617: a zone write logs one line, each zone old → new and the result; the saved
    /// colour is the old one before Foxglove wrote anything.
    #[test]
    fn a_zone_write_logs_old_and_new_colours() {
        let mut settings = Settings::default();
        settings.devices.insert(
            "103c:84fd".into(),
            Saved {
                colors: [("1".to_string(), "#a57500".to_string())].into(),
                match_keyboard: false,
                effect: None,
            },
        );
        let (mut w, _sent) = worker(settings);
        w.scan(&case_hid(), &mut nothing(), false, true);
        let line = w.set_colors("103c:84fd", vec![(0, [0xff, 0, 0]), (1, [0, 0, 0xff])]);
        let line = line.unwrap();
        assert!(
            line.starts_with(
                "Foxglove: zone colours of HP OMEN 45L case lights (103c:84fd): zone 1 ("
            ),
            "{line}"
        );
        assert!(line.contains(") #a57500 → #ff0000, zone "), "{line}");
        assert!(line.contains("unset → #0000ff"), "{line}");
        assert!(
            line.ends_with("; HP OMEN 45L case lights: colours set"),
            "{line}"
        );
        assert_eq!(
            w.settings.devices["103c:84fd"].colors["1"], "#ff0000",
            "saved as the user's"
        );
        // Not found: no line, nothing saved.
        assert_eq!(w.set_colors("dead:beef", vec![(0, [1, 2, 3])]), None);
    }

    #[test]
    fn the_page_lists_each_device_and_how_it_is_controlled() {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut studio(), false, true);
        let s = w.snapshot();
        let rows: Vec<_> = s
            .devices
            .iter()
            .map(|r| (r.name.as_str(), r.control, r.zones.len()))
            .collect();
        assert_eq!(
            rows,
            vec![
                (
                    "HP OMEN 45L case lights",
                    Control::Driver(pcl::Protocol::OmenTracer),
                    5
                ),
                // Its pump ring and radiator fans, listed but not driven (#614).
                ("HP OMEN liquid cooler", Control::NotYet, 2),
                ("G502 Proteus Spectrum", Control::LampArray, 2),
            ]
        );
        let names: Vec<_> = s
            .conflicts
            .iter()
            .map(|c| (c.app.as_str(), c.device.as_str(), c.key.as_str()))
            .collect();
        assert_eq!(
            names,
            [("OMEN Light Studio", "HP OMEN 45L case lights", "103c:84fd")],
            "the catalog's conflict for the 45L"
        );
        assert!(s.conflicts[0]
            .hint
            .as_deref()
            .is_some_and(|h| h.contains("Uninstall")));
        assert!(
            sent.lock().unwrap().is_empty(),
            "a scan alone writes nothing"
        );
    }

    #[test]
    fn a_colour_pick_writes_its_zones_and_is_saved() {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        w.handle(
            Msg::Set {
                key: "103c:84fd".into(),
                colors: vec![(0, [0xf0, 0x8a, 0x3c]), (4, [0, 0x80, 0x80])],
            },
            false,
            &mut no_wait(),
        );
        assert_eq!(
            *sent.lock().unwrap(),
            vec![report(1, [0xf0, 0x8a, 0x3c]), report(7, [0, 0x80, 0x80])]
        );
        assert!(w.dirty);
        let saved = &w.settings.devices["103c:84fd"];
        assert_eq!(saved.colors["1"], "#f08a3c");
        assert_eq!(saved.colors["7"], "#008080");
        let row = &w.snapshot().devices[0];
        assert_eq!(
            row.zones[0],
            ("Diamond display".into(), Some([0xf0, 0x8a, 0x3c]))
        );
        assert_eq!(row.zones[1].1, None, "never set");
    }

    #[test]
    fn saved_colours_come_back_on_arrival_unless_a_conflicting_app_runs() {
        let mut settings = Settings::default();
        settings.devices.insert(
            "103c:84fd".into(),
            Saved {
                colors: [("2".to_string(), "#112233".to_string())].into(),
                match_keyboard: false,
                effect: None,
            },
        );
        let (mut w, sent) = worker(settings.clone());
        w.scan(&case_hid(), &mut studio(), false, true);
        assert!(sent.lock().unwrap().is_empty(), "Light Studio is running");
        let (mut w, sent) = worker(settings);
        w.scan(&case_hid(), &mut nothing(), false, true);
        assert_eq!(*sent.lock().unwrap(), vec![report(2, [0x11, 0x22, 0x33])]);
        w.scan(&case_hid(), &mut nothing(), false, true);
        assert_eq!(
            sent.lock().unwrap().len(),
            1,
            "still there: no second write"
        );
        w.scan(&[], &mut nothing(), false, true);
        w.scan(&case_hid(), &mut nothing(), false, true);
        assert_eq!(sent.lock().unwrap().len(), 2, "replugged: put back again");
    }

    /// The display coming back on (the wake) puts the saved colours on again though the board
    /// never left; not while paused, during a scene, or while its vendor's app runs.
    #[test]
    fn a_wake_puts_the_saved_colours_back_on_a_board_that_stayed() {
        use super::super::away::Change;
        // The display is the only reason: a lock alone asks nothing of the lights.
        assert_eq!(lights_dark::edge(Change::DisplayOn), Some(false));
        assert_eq!(lights_dark::edge(Change::DisplayOff), Some(true));
        for c in [Change::Locked, Change::Unlocked] {
            assert_eq!(lights_dark::edge(c), None);
        }
        assert_eq!(dark_msg(true), Msg::Dark);
        let mut settings = Settings::default();
        settings.devices.insert(
            "103c:84fd".into(),
            Saved {
                colors: [("2".to_string(), "#112233".to_string())].into(),
                match_keyboard: false,
                effect: None,
            },
        );
        let wake = || dark_msg(false);
        let (mut w, sent) = worker(settings.clone());
        w.scan(&case_hid(), &mut nothing(), false, true);
        assert_eq!(sent.lock().unwrap().len(), 1, "on arrival");
        w.handle(wake(), false, &mut |_| {});
        assert_eq!(
            *sent.lock().unwrap(),
            vec![report(2, [0x11, 0x22, 0x33]); 2],
            "again at the wake"
        );
        w.handle(Msg::Woke { settled: true }, false, &mut |_| {});
        assert_eq!(sent.lock().unwrap().len(), 3, "and once after the wait");
        // Paused: nothing written, and nothing said about it.
        w.handle(wake(), true, &mut |_| {});
        assert_eq!(sent.lock().unwrap().len(), 3);
        assert!(w.snapshot().results.is_empty());
        // A scene has the boards: its frames draw them.
        w.handle(Msg::SceneStart, false, &mut |_| {});
        w.handle(wake(), false, &mut |_| {});
        assert_eq!(sent.lock().unwrap().len(), 3);
        // The vendor's app runs: it sets the board, as on arrival.
        let (mut w, sent) = worker(settings);
        w.scan(&case_hid(), &mut studio(), false, true);
        w.handle(wake(), false, &mut |_| {});
        assert!(sent.lock().unwrap().is_empty(), "Light Studio is running");
        // A board set to play its own effect, no colours saved: the effect is started again,
        // though the driver says it plays already, and with nothing steady written first.
        let mut settings = Settings::default();
        settings.devices.insert(
            "103c:84fd".into(),
            Saved {
                effect: Some("breathing".into()),
                ..Default::default()
            },
        );
        let (mut w, sent) = worker(settings);
        w.scan(&case_hid(), &mut nothing(), false, true);
        let arrival = take(&sent);
        assert!(!arrival.is_empty());
        w.handle(wake(), false, &mut |_| {});
        assert_eq!(take(&sent), arrival, "the same effect reports again");
        // A colour shown but not saved (a preview) is what goes back, not an older saved one.
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        assert_eq!(
            w.woke(false),
            0,
            "nothing known, nothing saved: nothing written"
        );
        assert!(take(&sent).is_empty());
    }

    /// The keyboard reports a solid colour at full saturation and brightness.
    fn solid(hue: u16) -> KeyboardLights {
        KeyboardLights {
            hue,
            sat: 100,
            brightness: 100,
            effect: 0,
        }
    }

    fn grey() -> KeyboardLights {
        KeyboardLights {
            hue: 0,
            sat: 0,
            brightness: 50,
            effect: 0,
        }
    }

    /// #616: the effect table says which effects show the chosen colour, and that decides what
    /// "Match keyboard" can copy.
    #[test]
    fn the_effect_table_decides_what_match_keyboard_copies() {
        use super::super::lights_page::{effect, EFFECTS};
        assert_eq!(EFFECTS, ["Solid", "Breathe", "Spectrum", "Swirl"]);
        let uses: Vec<bool> = (0..4).map(|n| effect(n).unwrap().uses_colour()).collect();
        assert_eq!(uses, [true, true, false, false]);
        assert_eq!(
            effect(3).unwrap().label(),
            "Swirl (rainbow; colour not used yet)"
        );
        assert_eq!(
            effect(2).unwrap().label(),
            "Spectrum (rainbow; colour not used yet)"
        );
        assert_eq!(effect(0).unwrap().label(), "Solid");
        // The match decision.
        let breathe = KeyboardLights {
            effect: 1,
            ..solid(240)
        };
        assert_eq!(
            breathe.colors(3),
            Some(vec![[0, 0, 255]; 3]),
            "its colour, steady"
        );
        for effect in [2, 3, 9] {
            assert_eq!(
                KeyboardLights {
                    effect,
                    ..solid(40)
                }
                .colors(5),
                None,
                "{effect}"
            );
        }
        // From the device layer's state (ZMK numbers its effects).
        let state = foxglove_devices::LightingState {
            on: true,
            hue: 40,
            sat: 100,
            brightness: 100,
            effect: foxglove_devices::Effect {
                id: "3".into(),
                params: vec![],
            },
            speed: 3,
            settled: true,
        };
        assert_eq!(
            KeyboardLights::from_state(&state),
            Some(KeyboardLights {
                effect: 3,
                ..solid(40)
            })
        );
    }

    /// #616, the sitting: the keyboard plays Swirl while its accent push failed. "Match
    /// keyboard" gave the case the accent (gold); now the accent is ignored, the case keeps its
    /// colours and the page says it can't match Swirl, and a solid colour is matched.
    #[test]
    fn match_keyboard_follows_the_keyboards_report_not_the_accent() {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        let key = "103c:84fd".to_string();
        // Matching before any report: nothing written, and the page says why.
        w.handle(Msg::Match(key.clone(), true), false, &mut no_wait());
        assert!(sent.lock().unwrap().is_empty());
        assert!(w.status.as_deref().unwrap_or_default().contains("waiting"));
        // The accent sent toward the keyboard isn't what the keyboard shows.
        w.handle(Msg::Follow([0x9c, 0x6f, 0x05]), false, &mut no_wait());
        assert!(sent.lock().unwrap().is_empty(), "the accent isn't followed");
        let swirl = KeyboardLights {
            hue: 40,
            sat: 100,
            brightness: 100,
            effect: 3,
        };
        w.handle(Msg::Keyboard(swirl), false, &mut no_wait());
        assert!(
            sent.lock().unwrap().is_empty(),
            "nothing to copy from a rainbow"
        );
        let status = w.status.as_deref().unwrap_or_default().to_string();
        assert!(
            status.contains("plays Swirl, which")
                && !status.contains("colour not used yet")
                && status.contains("can't match"),
            "{status}"
        );
        // The keyboard goes back to a solid colour: so does the case, on every zone.
        w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
        let wrote = sent.lock().unwrap().clone();
        assert_eq!(wrote.len(), 5);
        for (r, z) in wrote.iter().zip([1, 2, 5, 6, 7]) {
            assert_eq!(*r, report(z, [0, 0, 255]), "zone {z}");
        }
    }

    #[test]
    fn match_keyboard_follows_colour_changes_only() {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        let key = "103c:84fd".to_string();
        w.handle(Msg::Keyboard(solid(0)), false, &mut no_wait());
        assert!(sent.lock().unwrap().is_empty(), "not matching yet");
        w.handle(Msg::Match(key.clone(), true), false, &mut no_wait());
        assert_eq!(sent.lock().unwrap().len(), 5, "the current colour, once");
        assert_eq!(sent.lock().unwrap()[4], report(7, [255, 0, 0]));
        w.handle(Msg::Keyboard(solid(0)), false, &mut no_wait());
        assert_eq!(sent.lock().unwrap().len(), 5, "same colour: nothing");
        w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
        assert_eq!(sent.lock().unwrap().len(), 10);
        // A manual pick stops matching.
        w.handle(
            Msg::Set {
                key: key.clone(),
                colors: vec![(0, [1, 2, 3])],
            },
            false,
            &mut no_wait(),
        );
        assert!(!w.settings.devices[&key].match_keyboard);
        w.handle(Msg::Keyboard(solid(120)), false, &mut no_wait());
        assert_eq!(sent.lock().unwrap().len(), 11);
        // Paused: the colour waits, and comes through once resumed.
        w.handle(Msg::Match(key.clone(), true), false, &mut no_wait());
        assert_eq!(sent.lock().unwrap().len(), 16);
        w.handle(Msg::Keyboard(grey()), true, &mut no_wait());
        assert_eq!(sent.lock().unwrap().len(), 16);
        w.handle(Msg::Keyboard(grey()), false, &mut no_wait());
        assert_eq!(sent.lock().unwrap().len(), 21);
    }

    const CASE: &str = "103c:84fd";

    fn effect(name: Option<&str>) -> Msg {
        Msg::Effect {
            key: CASE.into(),
            effect: name.map(str::to_string),
        }
    }

    fn set(zone: usize, c: [u8; 3]) -> Msg {
        Msg::Set {
            key: CASE.into(),
            colors: vec![(zone, c)],
        }
    }

    /// One report of an effect of the board's own: the static one's layout with the effect,
    /// its colour count, this colour's number, type 0x0A and the slow speed.
    fn effect_report(zone: u8, mode: u8, count: u8, index: u8, c: [u8; 3]) -> Vec<u8> {
        let mut b = report(zone, c);
        b[3] = mode;
        b[4] = count;
        b[5] = index;
        b[0x31] = 0x0A;
        b[0x39] = 0x01;
        b
    }

    fn take(sent: &Sent) -> Vec<Vec<u8>> {
        std::mem::take(&mut *sent.lock().unwrap())
    }

    #[test]
    fn breathing_plays_the_zone_colours_and_follows_new_ones() {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        let row = w.snapshot_row(CASE).unwrap();
        let offered: Vec<_> = row.effects.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(offered, ["breathing", "colour cycle", "wave", "radial"]);
        assert_eq!(row.effect, None);
        // The cooler (not driven) and the mouse (Dynamic Lighting) offer none.
        let others = w.snapshot().devices;
        assert!(others
            .iter()
            .filter(|r| r.key != CASE)
            .all(|r| r.effects.is_empty()));
        w.handle(set(0, [1, 2, 3]), false, &mut no_wait());
        take(&sent);
        w.dirty = false;

        w.handle(effect(Some("breathing")), false, &mut no_wait());
        let got = take(&sent);
        assert_eq!(got.len(), 5, "one report a zone");
        assert_eq!(got[0], effect_report(1, 0x06, 1, 1, [1, 2, 3]));
        assert_eq!(got[4], effect_report(7, 0x06, 1, 1, [255, 255, 255]));
        assert_eq!(
            w.settings.devices[CASE].effect.as_deref(),
            Some("breathing")
        );
        assert!(w.dirty);
        let st = w.snapshot().status.unwrap();
        assert_eq!(
            (st.place.clone(), st.tone),
            (Place::Row(CASE.into()), Tone::Done)
        );
        assert!(st.ends_with(": breathing"), "{}", &*st);
        assert_eq!(
            w.snapshot_row(CASE).unwrap().effect.as_deref(),
            Some("breathing")
        );
        // Picked again: it plays already, nothing is sent.
        w.handle(effect(Some("breathing")), false, &mut no_wait());
        assert!(take(&sent).is_empty());

        // New colours: it breathes in them, and stays the pick.
        w.handle(set(0, [9, 9, 9]), false, &mut no_wait());
        let got = take(&sent);
        assert_eq!(got.len(), 6);
        assert_eq!(got[0], report(1, [9, 9, 9]));
        assert_eq!(got[1], effect_report(1, 0x06, 1, 1, [9, 9, 9]));
        assert_eq!(w.settings.devices[CASE].colors["1"], "#090909");
        assert_eq!(
            w.settings.devices[CASE].effect.as_deref(),
            Some("breathing")
        );
        // Identify blinks steady colours over it; it breathes again after.
        w.handle(Msg::Identify(CASE.into()), false, &mut no_wait());
        let got = take(&sent);
        assert_eq!(got[got.len() - 5], effect_report(1, 0x06, 1, 1, [9, 9, 9]));

        // Steady colours: the colours as they were, steady, and nothing more.
        w.handle(effect(None), false, &mut no_wait());
        let got = take(&sent);
        assert_eq!(got.len(), 5);
        assert_eq!(got[0], report(1, [9, 9, 9]));
        assert_eq!(w.settings.devices[CASE].effect, None);
        assert!(w.snapshot().status.unwrap().ends_with(": steady colours"));
        w.handle(effect(None), false, &mut no_wait());
        w.handle(set(1, [4, 4, 4]), false, &mut no_wait());
        assert_eq!(take(&sent), vec![report(2, [4, 4, 4])]);
    }

    #[test]
    fn an_effect_in_its_own_colours_plays_until_colours_are_picked() {
        let mut settings = Settings::default();
        settings.devices.insert(
            CASE.into(),
            Saved {
                match_keyboard: true,
                ..Default::default()
            },
        );
        let (mut w, sent) = worker(settings);
        w.scan(&case_hid(), &mut nothing(), false, true);
        take(&sent);
        let spectrum = [
            [255, 0, 0],
            [255, 255, 0],
            [0, 255, 0],
            [0, 255, 255],
            [0, 0, 255],
            [255, 0, 255],
        ];

        w.handle(effect(Some("wave")), false, &mut no_wait());
        let got = take(&sent);
        assert_eq!(got.len(), 30, "six colours a zone");
        for (i, c) in spectrum.iter().enumerate() {
            assert_eq!(got[i], effect_report(1, 0x09, 6, i as u8 + 1, *c));
            assert_eq!(got[24 + i], effect_report(7, 0x09, 6, i as u8 + 1, *c));
        }
        let saved = &w.settings.devices[CASE];
        assert_eq!(saved.effect.as_deref(), Some("wave"));
        assert!(!saved.match_keyboard, "it can't show the keyboard's colour");
        let st = w.snapshot().status.unwrap();
        assert!(st.ends_with(": wave (Match keyboard off)"), "{}", &*st);
        // The keyboard's report doesn't draw over it.
        w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
        assert!(take(&sent).is_empty());

        // Colours picked: steady, in them.
        w.handle(set(0, [1, 2, 3]), false, &mut no_wait());
        assert_eq!(take(&sent), vec![report(1, [1, 2, 3])]);
        assert_eq!(w.settings.devices[CASE].effect, None);
        assert_eq!(w.snapshot_row(CASE).unwrap().effect, None);
        let st = w.snapshot().status.unwrap();
        assert!(
            st.ends_with(", steady"),
            "the row says the effect ended: {}",
            &*st
        );

        // Off: dark and steady.
        w.handle(effect(Some("radial")), false, &mut no_wait());
        assert_eq!(take(&sent)[0][3], 0x0A);
        assert!(w.snapshot().status.unwrap().ends_with(": radial"));
        w.handle(Msg::Off(CASE.into()), false, &mut no_wait());
        assert!(w.snapshot().status.unwrap().ends_with(": lights off"));
        assert_eq!(
            take(&sent),
            (0..5)
                .map(|i| report([1, 2, 5, 6, 7][i], [0; 3]))
                .collect::<Vec<_>>()
        );
        assert_eq!(w.settings.devices[CASE].effect, None);

        // Match keyboard turned on: steady, in the keyboard's colour.
        w.handle(effect(Some("colour cycle")), false, &mut no_wait());
        assert_eq!(take(&sent)[0][3], 0x07);
        w.handle(Msg::Match(CASE.into(), true), false, &mut no_wait());
        let got = take(&sent);
        assert_eq!(got.len(), 5, "steady colours, once");
        assert!(got.iter().all(|r| r[3] == 0x01));
        let saved = &w.settings.devices[CASE];
        assert!(saved.match_keyboard && saved.effect.is_none());
        let st = w.snapshot().status.unwrap();
        assert!(st.ends_with(": matching the keyboard, steady"), "{}", &*st);
        assert_eq!(w.drivers[CASE].effect(), None);
    }

    #[test]
    fn breathing_with_match_keyboard_breathes_in_the_keyboards_colour() {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        w.handle(Msg::Keyboard(solid(0)), false, &mut no_wait());
        w.handle(Msg::Match(CASE.into(), true), false, &mut no_wait());
        w.handle(effect(Some("breathing")), false, &mut no_wait());
        assert!(
            w.settings.devices[CASE].match_keyboard,
            "breathing keeps it"
        );
        take(&sent);
        w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
        let got = take(&sent);
        assert_eq!(got.len(), 10, "the new colour, then breathing in it");
        assert_eq!(got[0][3], 0x01);
        assert_eq!(got[5][3], 0x06);
        assert_eq!(&got[5][0x08..0x0B], &got[0][0x08..0x0B]);
        // Paused: the report isn't taken, and nothing is written.
        w.handle(Msg::Keyboard(solid(120)), true, &mut no_wait());
        assert!(take(&sent).is_empty());
    }

    #[test]
    fn a_scene_and_a_lease_draw_over_the_effect_and_their_end_starts_it_again() {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        w.handle(set(0, [1, 2, 3]), false, &mut no_wait());
        w.handle(effect(Some("breathing")), false, &mut no_wait());
        take(&sent);
        let frame = |c: [u8; 3]| (0..5).map(|i| (i, c)).collect::<Vec<_>>();

        w.handle(Msg::SceneStart, false, &mut no_wait());
        w.handle(
            Msg::SceneFrame {
                key: CASE.into(),
                colors: frame([5, 5, 5]),
            },
            false,
            &mut no_wait(),
        );
        let got = take(&sent);
        assert!(
            got.iter().all(|r| r[3] == 0x01),
            "the scene's steady colours"
        );
        assert_eq!(w.drivers[CASE].effect(), None);
        // Picked while the scene runs: saved, started at its end.
        w.handle(effect(Some("wave")), false, &mut no_wait());
        assert!(take(&sent).is_empty());
        let st = w.snapshot().status.unwrap();
        assert_eq!(st.tone, Tone::Note);
        assert!(
            st.ends_with(": wave starts when the scene ends"),
            "{}",
            &*st
        );
        // Colours picked meanwhile don't start it either.
        w.handle(effect(Some("breathing")), false, &mut no_wait());
        w.handle(set(1, [7, 7, 7]), false, &mut no_wait());
        assert!(take(&sent).iter().all(|r| r[3] == 0x01));
        // The end gives the colours back, then the effect; also while paused.
        w.handle(Msg::SceneEnd, true, &mut no_wait());
        let got = take(&sent);
        assert_eq!(got.len(), 10);
        assert_eq!(got[0], report(1, [1, 2, 3]));
        assert_eq!(got[5], effect_report(1, 0x06, 1, 1, [1, 2, 3]));
        assert_eq!(got[6], effect_report(2, 0x06, 1, 1, [7, 7, 7]));

        // A lease: the same.
        w.handle(
            Msg::LeaseShow {
                key: CASE.into(),
                colors: frame([8, 8, 8]),
            },
            false,
            &mut no_wait(),
        );
        assert!(take(&sent).iter().all(|r| r[3] == 0x01));
        w.handle(effect(Some("radial")), false, &mut no_wait());
        assert!(take(&sent).is_empty());
        assert!(w
            .snapshot()
            .status
            .unwrap()
            .ends_with(": radial starts once nothing else draws on it"));
        w.handle(Msg::LeaseEnd(CASE.into()), true, &mut no_wait());
        let got = take(&sent);
        assert_eq!(got.len(), 5 + 30);
        assert_eq!(got[0], report(1, [1, 2, 3]));
        assert_eq!(got[5][3], 0x0A);
    }

    #[test]
    fn an_arriving_board_gets_its_colours_then_its_effect() {
        let mut settings = Settings::default();
        settings.devices.insert(
            CASE.into(),
            Saved {
                colors: [("1".to_string(), "#112233".to_string())].into(),
                effect: Some("breathing".into()),
                ..Default::default()
            },
        );
        // The vendor's app runs: nothing is written, as for colours.
        let (mut w, sent) = worker(settings.clone());
        w.scan(&case_hid(), &mut studio(), false, true);
        assert!(take(&sent).is_empty());
        // Paused: nothing either.
        let (mut w, sent) = worker(settings.clone());
        w.scan(&case_hid(), &mut nothing(), true, true);
        assert!(take(&sent).is_empty());
        w.handle(effect(Some("wave")), true, &mut no_wait());
        assert!(take(&sent).is_empty());
        assert!(w.snapshot().status.unwrap().contains("paused"));
        assert_eq!(
            w.settings.devices[CASE].effect.as_deref(),
            Some("breathing")
        );

        let (mut w, sent) = worker(settings);
        w.scan(&case_hid(), &mut nothing(), false, true);
        let got = take(&sent);
        assert_eq!(got.len(), 6);
        assert_eq!(got[0], report(1, [0x11, 0x22, 0x33]));
        assert_eq!(got[1], effect_report(1, 0x06, 1, 1, [0x11, 0x22, 0x33]));
        assert_eq!(
            w.snapshot_row(CASE).unwrap().effect.as_deref(),
            Some("breathing")
        );
        // A rescan with the board still there writes nothing.
        w.scan(&case_hid(), &mut nothing(), false, true);
        assert!(take(&sent).is_empty());
    }

    #[test]
    fn an_effect_the_board_lacks_is_refused_and_old_settings_load() {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        take(&sent);
        // Blinking is in the board's catalog entry, but Foxglove never starts it.
        for name in ["blinking", "strobe"] {
            w.handle(effect(Some(name)), false, &mut no_wait());
            let st = w.snapshot().status.unwrap();
            assert_eq!(st.tone, Tone::Problem);
            assert!(st.contains("no effect of its own called"), "{}", &*st);
        }
        assert!(take(&sent).is_empty());
        assert!(!w.dirty && !w.settings.devices.contains_key(CASE));
        // A device with none (the mouse), and one that's gone.
        for key in [MOUSE, "gone"] {
            w.handle(
                Msg::Effect {
                    key: key.into(),
                    effect: Some("breathing".into()),
                },
                false,
                &mut no_wait(),
            );
            assert_eq!(w.snapshot().status.unwrap().tone, Tone::Problem);
        }
        assert!(!w.dirty);

        // Settings from before the key load as steady colours, and steady saves no key.
        let old: Settings =
            toml::from_str("[devices.\"103c:84fd\"]\nmatch_keyboard = true\n").unwrap();
        assert_eq!(old.devices[CASE].effect, None);
        assert!(!toml::to_string(&old).unwrap().contains("effect"));
        let mut new = old.clone();
        new.devices.get_mut(CASE).unwrap().effect = Some("wave".into());
        let text = toml::to_string(&new).unwrap();
        assert!(text.contains("effect = \"wave\""), "{text}");
        assert_eq!(toml::from_str::<Settings>(&text).unwrap(), new);
    }

    #[test]
    fn off_identify_and_pause() {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        let key = "103c:84fd".to_string();
        w.handle(Msg::Off(key.clone()), true, &mut no_wait());
        assert!(sent.lock().unwrap().is_empty(), "paused: refused");
        let refused = w.snapshot().status.unwrap();
        assert!(refused.contains("paused"));
        // The refusal shows on the row that was clicked, not the card.
        assert_eq!(refused.place, Place::Row(key.clone()));
        assert_eq!(refused.tone, Tone::Problem);
        w.handle(Msg::Off(key.clone()), false, &mut no_wait());
        assert_eq!(sent.lock().unwrap()[0], report(1, [0, 0, 0]));
        sent.lock().unwrap().clear();
        let mut waits = 0;
        w.handle(Msg::Identify(key.clone()), false, &mut |_| waits += 1);
        assert_eq!(waits, pcl::IDENTIFY_STEPS);
        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 5 * pcl::IDENTIFY_STEPS + 5);
        assert_eq!(sent[sent.len() - 1], report(7, [0, 0, 0]), "back to off");
        w.handle(Msg::Off("gone".into()), false, &mut no_wait());
        assert!(w.snapshot().status.unwrap().contains("isn't connected"));
    }

    /// A3b: each request's result goes where it was asked for.
    #[test]
    fn place_of_names_where_a_result_shows() {
        let key = "103c:84fd".to_string();
        let row = Place::Row(key.clone());
        for msg in [
            Msg::Set {
                key: key.clone(),
                colors: vec![],
            },
            Msg::Show {
                key: key.clone(),
                colors: vec![],
            },
            Msg::Off(key.clone()),
            Msg::Identify(key.clone()),
            Msg::Match(key.clone(), true),
            Msg::Recalibrate(key.clone()),
        ] {
            assert_eq!(place_of(&msg), row, "{msg:?}");
        }
        let lamp = Msg::KeyboardLamp {
            key: "1d50:615e".into(),
            look: None,
            calibration: None,
            animated: false,
        };
        assert_eq!(place_of(&lamp), Place::Keyboard);
        assert_eq!(place_of(&Msg::KeyboardLampRelease), Place::Keyboard);
        assert_eq!(place_of(&Msg::RemoveLocal(1, 2)), Place::Sources);
        assert_eq!(
            place_of(&Msg::TestZone {
                vid: 1,
                pid: 2,
                path: "p".into(),
                protocol: Protocol::OmenTracer,
                zone: 0,
            }),
            Place::Sources
        );
        for msg in [
            Msg::Scan,
            Msg::SceneStart,
            Msg::SceneEnd,
            Msg::OpenRgbConnect,
        ] {
            assert_eq!(place_of(&msg), Place::Card, "{msg:?}");
        }
    }

    /// A3b review: the keyboard's report re-matches every "Match keyboard" device, and that
    /// automatic write used to replace the one shared result, so a keyboard-card problem went
    /// at once. Each place keeps its own now, and an automatic match shows no green chip.
    #[test]
    fn an_automatic_match_keeps_other_places_results() {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        let key = "103c:84fd".to_string();
        let row = Place::Row(key.clone());
        let at = |w: &Worker, place: &Place| {
            w.snapshot().results.into_iter().find(|r| &r.place == place)
        };
        w.handle(Msg::Match(key.clone(), true), false, &mut no_wait());
        assert!(at(&w, &row).unwrap().contains("waiting"));
        // The keyboard card's pick, with no keyboard under Dynamic Lighting: a problem there.
        w.handle(
            Msg::KeyboardLamp {
                key: "1d50:615e".into(),
                look: Some(solid(0)),
                calibration: None,
                animated: false,
            },
            false,
            &mut no_wait(),
        );
        let problem = at(&w, &Place::Keyboard).expect("the keyboard card's problem");
        assert_eq!(problem.tone, Tone::Problem);
        // The keyboard reports a colour: the matched case follows it.
        w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
        assert_eq!(sent.lock().unwrap().len(), 5, "the case matched");
        assert_eq!(
            at(&w, &Place::Keyboard).as_ref(),
            Some(&problem),
            "the keyboard card's problem still shows"
        );
        assert_eq!(
            at(&w, &row),
            None,
            "no chip nobody clicked for, and the stale note went"
        );
        // The local API's last word is unchanged: the write's own.
        assert!(w
            .snapshot()
            .status
            .unwrap()
            .contains("matching the keyboard"));
        // A click's own confirmation on the row outlives the next automatic match.
        w.handle(Msg::Match(key.clone(), true), false, &mut no_wait());
        let clicked = at(&w, &row).expect("the click's chip");
        assert_eq!(clicked.tone, Tone::Done);
        w.handle(Msg::Keyboard(solid(0)), false, &mut no_wait());
        assert_eq!(sent.lock().unwrap().len(), 15);
        assert_eq!(at(&w, &row), Some(clicked));
        assert_eq!(at(&w, &Place::Keyboard), Some(problem));
    }

    /// A3b review: two rows' results stand side by side, each replacing only its own; a row's
    /// result goes with its device.
    #[test]
    fn two_rows_results_stand_side_by_side() {
        let (mut w, _) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        let key = "103c:84fd".to_string();
        w.handle(Msg::Off("gone".into()), false, &mut no_wait());
        w.handle(Msg::Off(key.clone()), false, &mut no_wait());
        let results = w.snapshot().results;
        let of = |k: &str| {
            results
                .iter()
                .find(|r| r.place == Place::Row(k.into()))
                .cloned()
        };
        assert!(
            of("gone").unwrap().contains("isn't connected"),
            "{results:?}"
        );
        assert_eq!(of(&key).unwrap().tone, Tone::Done, "{results:?}");
        // Another result for the case replaces the case's alone.
        w.handle(Msg::Off(key.clone()), true, &mut no_wait());
        let results = w.snapshot().results;
        assert_eq!(results.len(), 2, "{results:?}");
        assert!(results
            .iter()
            .any(|r| r.place == Place::Row(key.clone()) && r.contains("paused")));
        // A scan without "gone" (never found) drops its row's result; the case's stays.
        w.scan(&case_hid(), &mut nothing(), false, false);
        let results = w.snapshot().results;
        assert_eq!(results.len(), 1, "{results:?}");
        assert_eq!(results[0].place, Place::Row(key));
        // The case unplugged: its result goes too.
        w.scan(&[], &mut nothing(), false, false);
        assert!(w.snapshot().results.is_empty());
    }

    #[test]
    fn identify_with_no_prior_state_restores_the_saved_colours() {
        // Saved colours, but the board arrived while Light Studio ran: nothing was written,
        // so Foxglove knows no colours for it.
        let mut settings = Settings::default();
        settings.devices.insert(
            "103c:84fd".into(),
            Saved {
                colors: [("1".to_string(), "#112233".to_string())].into(),
                match_keyboard: false,
                effect: None,
            },
        );
        let (mut w, sent) = worker(settings);
        w.scan(&case_hid(), &mut studio(), false, true);
        assert!(sent.lock().unwrap().is_empty());
        w.handle(Msg::Identify("103c:84fd".into()), false, &mut no_wait());
        let sent = sent.lock().unwrap().clone();
        let back = &sent[sent.len() - 5..];
        assert_eq!(back[0], report(1, [0x11, 0x22, 0x33]), "the saved colour");
        assert_eq!(
            back[1],
            report(2, [255, 255, 255]),
            "nothing saved: white, not dark"
        );
    }

    #[test]
    fn colours_go_through_the_calibration_and_a_palette_change_keeps_it() {
        use foxglove_devices::calibration::{self, Calibration, DeviceCalibration};
        let key = "103c:84fd:PCLIGHTS1";
        let mut hid = case_hid();
        hid[0].serial = Some("PCLIGHTS1".into());
        let (mut w, sent) = worker(Settings::default());
        w.scan(&hid, &mut nothing(), false, true);
        let warm = DeviceCalibration {
            device: Calibration {
                gain: [1.0, 0.8, 0.5],
                ..Default::default()
            },
            zones: [(
                "7".to_string(),
                Calibration {
                    brightness: 0.5,
                    ..Default::default()
                },
            )]
            .into(),
            ..Default::default()
        };
        calibration::global().set_device(key, Some(warm.clone()));
        let cal = |zone: &str, c: [u8; 3]| {
            let out = warm.zone(Some(zone)).apply_rgb(rgb(c));
            [out.r, out.g, out.b]
        };
        let orange = [0xf0, 0x8a, 0x3c];
        let pine = [0x5f, 0xc4, 0x8e];
        w.handle(
            Msg::Set {
                key: key.into(),
                colors: vec![(0, orange), (4, orange)],
            },
            false,
            &mut no_wait(),
        );
        // A new palette: other colours, the same calibration.
        w.handle(
            Msg::Set {
                key: key.into(),
                colors: vec![(0, pine), (4, pine)],
            },
            false,
            &mut no_wait(),
        );
        assert_eq!(
            *sent.lock().unwrap(),
            vec![
                report(1, cal("1", orange)),
                report(7, cal("7", orange)),
                report(1, cal("1", pine)),
                report(7, cal("7", pine)),
            ],
            "zone 7 has its own calibration"
        );
        assert_eq!(calibration::global().device(key), Some(warm));
        // Saved and shown: the palette's colours, not the calibrated ones.
        assert_eq!(w.settings.devices[key].colors["1"], "#5fc48e");
        assert_eq!(w.snapshot().devices[0].zones[0].1, Some(pine));
        // A new calibration: Recalibrate sends the same palette through it, saving nothing;
        // zones never set go white, never dark.
        sent.lock().unwrap().clear();
        w.dirty = false;
        calibration::global().set_device(key, None);
        w.handle(Msg::Recalibrate(key.into()), false, &mut no_wait());
        let white = [255, 255, 255];
        assert_eq!(
            *sent.lock().unwrap(),
            vec![
                report(1, pine),
                report(2, white),
                report(5, white),
                report(6, white),
                report(7, pine)
            ]
        );
        assert!(!w.dirty);
    }

    #[test]
    fn show_writes_without_saving_and_only_the_latest_of_a_burst() {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        let key = "103c:84fd".to_string();
        let show = |c: u8| Msg::Show {
            key: key.clone(),
            colors: vec![(0, [c, c, c])],
        };
        let batch = latest_shows(vec![show(1), Msg::Scan, show(2), show(3)]);
        assert_eq!(batch, vec![Msg::Scan, show(3)]);
        for m in batch.into_iter().filter(|m| *m != Msg::Scan) {
            w.handle(m, false, &mut no_wait());
        }
        assert_eq!(*sent.lock().unwrap(), vec![report(1, [3, 3, 3])]);
        assert!(
            !w.dirty && !w.settings.devices.contains_key(&key),
            "not saved"
        );
        w.handle(show(9), true, &mut no_wait());
        assert_eq!(sent.lock().unwrap().len(), 1, "paused: refused");
    }

    #[test]
    fn colours_convert() {
        assert_eq!(hsv_rgb(0, 100, 100), [255, 0, 0]);
        assert_eq!(hsv_rgb(120, 100, 100), [0, 255, 0]);
        assert_eq!(hsv_rgb(240, 100, 50), [0, 0, 128]);
        assert_eq!(hsv_rgb(26, 0, 100), [255, 255, 255]);
        assert_eq!(parse_hex(&hex([1, 0xab, 0xff])), Some([1, 0xab, 0xff]));
        assert_eq!(parse_hex("f08a3c"), None);
        assert_eq!(parse_hex("#f08a3"), None);
    }

    /// What a fake Dynamic Lighting device was asked: `None` index = every lamp.
    type LampWrites = Vec<(String, Option<usize>, [u8; 3])>;
    type LampCalls = Arc<Mutex<LampWrites>>;

    /// A fake LampArray of any vendor: records each write under its key.
    struct FakeLamps {
        key: String,
        count: usize,
        calls: LampCalls,
        access: Arc<Mutex<pcl::LampAccess>>,
    }

    impl pcl::LampHandle for FakeLamps {
        fn lamp_count(&self) -> usize {
            self.count
        }
        fn access(&self) -> pcl::LampAccess {
            *self.access.lock().unwrap()
        }
        fn set_all(&mut self, c: Rgb) -> foxglove_devices::Result<()> {
            let call = (self.key.clone(), None, [c.r, c.g, c.b]);
            self.calls.lock().unwrap().push(call);
            Ok(())
        }
        fn set_lamps(&mut self, lamps: &[(usize, Rgb)]) -> foxglove_devices::Result<()> {
            let mut calls = self.calls.lock().unwrap();
            for &(i, c) in lamps {
                calls.push((self.key.clone(), Some(i), [c.r, c.g, c.b]));
            }
            Ok(())
        }
    }

    /// Opens a fake for every Dynamic Lighting device, sized by its lamps.
    fn fake_lamps(calls: &LampCalls) -> LampOpener {
        fake_lamps_with(calls, &Arc::default())
    }

    /// The same, with what Windows lets Foxglove do with them set by the test.
    fn fake_lamps_with(calls: &LampCalls, access: &Arc<Mutex<pcl::LampAccess>>) -> LampOpener {
        let (calls, access) = (calls.clone(), access.clone());
        Box::new(move |f: &Found| {
            Some(Box::new(FakeLamps {
                key: f.key.clone(),
                count: f.zones.len(),
                calls: calls.clone(),
                access: access.clone(),
            }) as Box<dyn pcl::LampHandle>)
        })
    }

    /// A Dynamic Lighting device whose writes fail, as Windows' would for a device gone.
    struct BrokenLamps(usize);

    impl pcl::LampHandle for BrokenLamps {
        fn lamp_count(&self) -> usize {
            self.0
        }
        fn set_all(&mut self, _: Rgb) -> foxglove_devices::Result<()> {
            Err(DeviceError::Backend("the device is gone".into()))
        }
        fn set_lamps(&mut self, _: &[(usize, Rgb)]) -> foxglove_devices::Result<()> {
            Err(DeviceError::Backend("the device is gone".into()))
        }
    }

    /// #691's health signal: each Dynamic Lighting device reports found, controllable, what
    /// Windows lets Foxglove do and how the last apply went, and the rows change when they do.
    #[test]
    fn the_health_rows_follow_each_lamp_arrays_state() {
        use crate::foxglove::lamp_health::{from_snapshot, rows, Apply, Level};
        let calls = LampCalls::default();
        let access = Arc::new(Mutex::new(pcl::LampAccess::default()));
        let (w, _) = worker(Settings::default());
        let mut w = w.with_lamp_opener(fake_lamps_with(&calls, &access));
        w.scan(&case_hid(), &mut nothing(), false, true);
        let health = |w: &Worker| {
            let s = w.snapshot();
            from_snapshot(&s, &s.lamp_applies, false)
        };
        let h = health(&w);
        assert_eq!(h.len(), 1, "only the Dynamic Lighting device");
        assert_eq!(
            (h[0].lamps, h[0].controllable, h[0].last_apply.clone()),
            (2, true, None)
        );
        w.handle(Msg::Off(MOUSE.into()), false, &mut no_wait());
        assert_eq!(health(&w)[0].last_apply, Some(Apply::Ok));
        // Windows takes it: the Windows row warns.
        access.lock().unwrap().available = false;
        w.handle(Msg::LampChanged(MOUSE.into()), false, &mut no_wait());
        let r = rows(&health(&w)[0]);
        assert_eq!(r[2].level, Level::Warn, "{r:?}");
        // A device whose writes fail: the last apply fails, with the reason.
        let (w2, _) = worker(Settings::default());
        let mut w2 = w2.with_lamp_opener(Box::new(|f: &Found| {
            Some(Box::new(BrokenLamps(f.zones.len())) as Box<dyn pcl::LampHandle>)
        }));
        w2.scan(&case_hid(), &mut nothing(), false, true);
        w2.handle(Msg::Off(MOUSE.into()), false, &mut no_wait());
        let r = rows(&health(&w2)[0]);
        assert_eq!(r[3].level, Level::Fail);
        assert!(r[3].detail.contains("the device is gone"), "{r:?}");
        // The case board isn't a Dynamic Lighting device: no rows, no apply noted.
        w2.handle(Msg::Off("103c:84fd".into()), false, &mut no_wait());
        assert!(!w2.snapshot().lamp_applies.contains_key("103c:84fd"));
        // No handle: found, not controllable.
        let (mut bare, _) = worker(Settings::default());
        bare.scan(&case_hid(), &mut nothing(), false, true);
        let r = rows(&health(&bare)[0]);
        assert_eq!((r[1].level, r.len()), (Level::Warn, 3));
    }

    /// #754: a keyboard that is also a LampArray isn't a device here (its link drives it), but
    /// the snapshot names it, so the health view's Dynamic Lighting rows aren't silent on it.
    #[test]
    fn a_keyboards_lamp_array_is_named_but_not_driven() {
        let calls = LampCalls::default();
        let (w, _) = worker(Settings::default());
        let mut w = w.with_lamp_opener(fake_lamps(&calls));
        w.scan(&hid_with_corne(), &mut nothing(), false, true);
        let s = w.snapshot();
        assert!(
            s.devices.iter().all(|d| d.key != "1d50:615e"),
            "not driven here"
        );
        let k: Vec<_> = s
            .keyboard_lamp_arrays
            .iter()
            .map(|k| (k.key.as_str(), k.name.as_str(), k.bluetooth))
            .collect();
        assert_eq!(k, vec![("1d50:615e", "Eyelash Corne", false)]);
        let rows = crate::foxglove::lamp_health::keyboard_rows(&s.keyboard_lamp_arrays, false);
        assert_eq!(rows[0].item, "Eyelash Corne (keyboard) · Found");
    }

    /// The case's devices and a keyboard that is also a LampArray (#754).
    fn hid_with_corne() -> Vec<HidEntry> {
        let mut hid = case_hid();
        for (page, usage, path) in [
            (1, 6, "corne-keys"),
            (0xff60, 0x61, "corne-raw"),
            (0x59, 1, "corne-lamps"),
        ] {
            hid.push(HidEntry {
                vid: 0x1d50,
                pid: 0x615e,
                usage_page: page,
                usage,
                path: path.into(),
                product: Some("Eyelash Corne".into()),
                ..Default::default()
            });
        }
        hid
    }

    /// #749 b: while Windows Dynamic Lighting holds the keyboard's lights, the Keyboard card's
    /// picks go through the keyboard's own LampArray: opened once by the same opener as any
    /// Dynamic Lighting device, a colour on every lamp, dark for off, a rainbow left alone.
    /// Windows giving it back puts the pick back; the lights' release lets it go; nothing is
    /// saved as a device's colours, and nothing is written while paused.
    #[test]
    fn a_held_keyboards_picks_go_through_its_own_lamparray() {
        let calls = LampCalls::default();
        let access = Arc::new(Mutex::new(pcl::LampAccess::default()));
        let opened = Arc::new(Mutex::new(Vec::<String>::new()));
        let opener: LampOpener = {
            let (calls, access, opened) = (calls.clone(), access.clone(), opened.clone());
            Box::new(move |f: &Found| {
                opened.lock().unwrap().push(f.key.clone());
                Some(Box::new(FakeLamps {
                    key: f.key.clone(),
                    count: f.zones.len(),
                    calls: calls.clone(),
                    access: access.clone(),
                }) as Box<dyn pcl::LampHandle>)
            })
        };
        let (w, _) = worker(Settings::default());
        let mut w = w.with_lamp_opener(opener);
        w.scan(&hid_with_corne(), &mut nothing(), false, true);
        opened.lock().unwrap().clear();
        const KB: &str = "1d50:615e";
        let look = |w: &mut Worker, look: Option<KeyboardLights>| {
            w.handle(
                Msg::KeyboardLamp {
                    key: KB.into(),
                    look,
                    calibration: None,
                    animated: false,
                },
                false,
                &mut no_wait(),
            );
        };
        let drained = || calls.lock().unwrap().drain(..).collect::<Vec<_>>();
        look(&mut w, Some(solid(0)));
        assert_eq!(drained(), vec![(KB.to_string(), None, [255, 0, 0])]);
        assert_eq!(*opened.lock().unwrap(), [KB], "opened like any LampArray");
        assert_eq!(
            w.status.as_deref(),
            Some("Eyelash Corne: shown through Windows Dynamic Lighting")
        );
        // Breathe shows its colour steady; Spectrum has none to show: the lamps keep theirs.
        look(
            &mut w,
            Some(KeyboardLights {
                effect: 1,
                ..solid(240)
            }),
        );
        assert_eq!(drained(), vec![(KB.to_string(), None, [0, 0, 255])]);
        look(
            &mut w,
            Some(KeyboardLights {
                effect: 2,
                ..solid(0)
            }),
        );
        assert!(drained().is_empty());
        assert!(
            w.status
                .as_deref()
                .unwrap()
                .contains("Spectrum is a rainbow"),
            "{:?}",
            w.status
        );
        look(&mut w, None);
        assert_eq!(drained(), vec![(KB.to_string(), None, [0, 0, 0])]);
        assert_eq!(opened.lock().unwrap().len(), 1, "opened once");
        // Not in front: set, and Windows shows it when Foxglove may again (its event).
        access.lock().unwrap().available = false;
        look(&mut w, Some(solid(120)));
        assert!(w
            .status
            .as_deref()
            .unwrap()
            .contains("while Foxglove's window is in front"));
        drained();
        w.handle(Msg::LampChanged(KB.into()), false, &mut no_wait());
        assert!(drained().is_empty(), "Windows keeps it: nothing");
        access.lock().unwrap().available = true;
        w.handle(Msg::LampChanged(KB.into()), false, &mut no_wait());
        assert_eq!(drained(), vec![(KB.to_string(), None, [0, 255, 0])]);
        // Never a device row or saved colours: the keyboard keeps its own look.
        let s = w.snapshot();
        assert!(s.devices.iter().all(|d| d.key != KB));
        assert!(!w.settings.devices.contains_key(KB));
        assert_eq!(
            s.lamp_applies.get(KB),
            Some(&super::super::lamp_health::Apply::Ok)
        );
        // Paused (#404): refused.
        look(&mut w, Some(solid(0)));
        drained();
        w.handle(
            Msg::KeyboardLamp {
                key: KB.into(),
                look: None,
                calibration: None,
                animated: false,
            },
            true,
            &mut no_wait(),
        );
        assert!(drained().is_empty());
        // Windows let go: the LampArray goes; Windows giving it back later writes nothing,
        // and the next hold's pick opens it again.
        w.handle(Msg::KeyboardLampRelease, false, &mut no_wait());
        w.handle(Msg::LampChanged(KB.into()), false, &mut no_wait());
        assert!(drained().is_empty());
        look(&mut w, Some(solid(0)));
        assert_eq!(opened.lock().unwrap().len(), 2);
        // The keyboard unplugged: let go; a pick then says it isn't listed.
        drained();
        w.scan(&case_hid(), &mut nothing(), false, true);
        look(&mut w, Some(solid(0)));
        assert!(drained().is_empty());
        assert_eq!(
            w.status.as_deref(),
            Some("The keyboard isn't listed under Dynamic Lighting now")
        );
    }

    /// #1568: the keyboard's LampArray is drawn black while the display is off, so the wake
    /// puts the Keyboard card's pick back; not while paused or during a scene.
    #[test]
    fn a_wake_puts_the_keyboard_cards_pick_back() {
        let calls = LampCalls::default();
        let (w, _) = worker(Settings::default());
        let mut w = w.with_lamp_opener(fake_lamps(&calls));
        w.scan(&hid_with_corne(), &mut nothing(), false, true);
        let drained = || calls.lock().unwrap().drain(..).collect::<Vec<_>>();
        let wake = |w: &mut Worker, paused: bool| {
            w.handle(Msg::Woke { settled: false }, paused, &mut |_| {});
        };
        drained();
        wake(&mut w, false);
        assert!(drained().is_empty(), "nothing picked, nothing written");
        w.handle(
            Msg::KeyboardLamp {
                key: "1d50:615e".into(),
                look: Some(solid(120)),
                calibration: None,
                animated: false,
            },
            false,
            &mut no_wait(),
        );
        let picked = drained();
        assert_eq!(picked.len(), 1);
        wake(&mut w, false);
        assert_eq!(drained(), picked);
        wake(&mut w, true);
        assert!(drained().is_empty(), "paused");
        w.handle(Msg::SceneStart, false, &mut |_| {});
        wake(&mut w, false);
        assert!(drained().is_empty(), "the scene draws the keyboard");
    }

    /// #1568 with #1610: the dark, a late settle pass, a pause, a resume and a quit write
    /// nothing to the keyboard's LampArray (its hold draws the black); the display coming on
    /// writes the card's pick.
    #[test]
    fn only_the_display_coming_on_writes_the_keyboard_cards_pick() {
        let calls = LampCalls::default();
        let (w, _) = worker(Settings::default());
        let mut w = w.with_lamp_opener(fake_lamps(&calls));
        w.scan(&hid_with_corne(), &mut nothing(), false, true);
        let drained = || calls.lock().unwrap().drain(..).collect::<Vec<_>>();
        w.handle(
            Msg::KeyboardLamp {
                key: "1d50:615e".into(),
                look: Some(solid(120)),
                calibration: None,
                animated: false,
            },
            false,
            &mut no_wait(),
        );
        let picked = drained();
        w.handle(dark_msg(true), false, &mut |_| {});
        w.handle(Msg::Woke { settled: true }, false, &mut |_| {});
        w.handle(Msg::PauseChanged, true, &mut |_| {});
        w.handle(Msg::PauseChanged, false, &mut |_| {});
        assert!(drained().is_empty());
        w.handle(dark_msg(false), false, &mut |_| {});
        assert_eq!(drained(), picked);
        w.handle(dark_msg(true), false, &mut |_| {});
        w.handle(Msg::HandBack, false, &mut |_| {});
        assert!(drained().is_empty(), "the quit lets the holds go");
    }

    /// A worker with a pick on the Corne's LampArray, and what that wrote.
    fn picked(calls: &LampCalls) -> (Worker, LampWrites) {
        let (w, _) = worker(Settings::default());
        let mut w = w.with_lamp_opener(fake_lamps(calls));
        w.scan(&hid_with_corne(), &mut nothing(), false, true);
        w.handle(corne_pick(), false, &mut no_wait());
        let wrote = calls.lock().unwrap().drain(..).collect();
        (w, wrote)
    }

    fn corne_pick() -> Msg {
        Msg::KeyboardLamp {
            key: "1d50:615e".into(),
            look: Some(solid(120)),
            calibration: None,
            animated: false,
        }
    }

    /// #1568: a wake while paused writes nothing, so the resume puts the card's pick back;
    /// during a scene or in the dark it doesn't.
    #[test]
    fn a_resume_puts_the_keyboard_cards_pick_back_when_not_dark() {
        let calls = LampCalls::default();
        let (mut w, wrote) = picked(&calls);
        let drained = || calls.lock().unwrap().drain(..).collect::<Vec<_>>();
        w.handle(dark_msg(true), false, &mut |_| {});
        w.handle(Msg::PauseChanged, true, &mut |_| {});
        w.handle(dark_msg(false), true, &mut |_| {});
        w.handle(Msg::PauseChanged, true, &mut |_| {});
        assert!(drained().is_empty(), "still paused");
        w.handle(Msg::PauseChanged, false, &mut |_| {});
        assert_eq!(drained(), wrote);
        w.handle(Msg::SceneStart, false, &mut |_| {});
        drained();
        w.handle(Msg::PauseChanged, false, &mut |_| {});
        assert!(drained().is_empty(), "the scene draws the keyboard");
    }

    /// #1568: PC lights handed off alone holds the worker as a pause does, but the keyboard's
    /// lights are still Foxglove's: the wake, the settled pass, a resume and Windows handing the
    /// LampArray back put the card's pick back; not for a pause, a scene or a released keyboard.
    #[test]
    fn only_pc_lights_handed_off_still_puts_the_keyboard_cards_pick_back() {
        let calls = LampCalls::default();
        let (mut w, wrote) = picked(&calls);
        let drained = || calls.lock().unwrap().drain(..).collect::<Vec<_>>();
        let back = || {
            [
                dark_msg(false),
                Msg::Woke { settled: true },
                Msg::PauseChanged,
                Msg::LampChanged("1d50:615e".into()),
            ]
        };
        w.handle(dark_msg(true), true, &mut |_| {});
        for msg in back() {
            w.handle(msg, true, &mut |_| {});
        }
        assert!(drained().is_empty(), "paused");
        w.only_pc_lights_released = || true;
        w.handle(dark_msg(true), true, &mut |_| {});
        assert!(drained().is_empty(), "the holds draw the black");
        for (i, msg) in back().into_iter().enumerate() {
            w.handle(msg, true, &mut |_| {});
            assert_eq!(drained(), wrote, "message {i}");
        }
        w.keyboard_released = || true;
        for (i, msg) in back().into_iter().enumerate() {
            w.handle(msg, true, &mut |_| {});
            assert!(drained().is_empty(), "released, message {i}");
        }
        w.keyboard_released = || false;
        w.handle(Msg::SceneStart, true, &mut |_| {});
        drained();
        for (i, msg) in back().into_iter().enumerate() {
            w.handle(msg, true, &mut |_| {});
            assert!(drained().is_empty(), "scene, message {i}");
        }
    }

    /// #1568: a pick held back only by the hand-off of PC lights says who has the lights and
    /// what to do; a pause keeps its own line. Neither writes.
    #[test]
    fn a_pick_refused_by_the_hand_off_does_not_say_paused() {
        let calls = LampCalls::default();
        let (mut w, _) = picked(&calls);
        w.only_pc_lights_released = || false;
        w.handle(corne_pick(), true, &mut no_wait());
        assert_eq!(
            w.status.as_deref(),
            Some("Foxglove is paused: resume it to change the lights")
        );
        w.only_pc_lights_released = || true;
        w.handle(corne_pick(), true, &mut no_wait());
        assert_eq!(w.status.as_deref(), Some(HIDEOUT_HAS_LIGHTS));
        assert!(HIDEOUT_HAS_LIGHTS.chars().count() <= super::super::theme::BAR_MAX_CHARS);
        assert!(calls.lock().unwrap().is_empty());
    }

    /// #1568: while another module has the keyboard's lights, no wake, resume, scene end,
    /// hand-back by Windows or new pick writes them.
    #[test]
    fn a_released_keyboard_is_not_written() {
        let calls = LampCalls::default();
        let (mut w, _) = picked(&calls);
        // The other devices' writes are theirs to make.
        let keyboard = || {
            let mut wrote: LampWrites = calls.lock().unwrap().drain(..).collect();
            wrote.retain(|(key, ..)| key == "1d50:615e");
            wrote
        };
        w.keyboard_released = || true;
        for (i, msg) in [
            dark_msg(true),
            dark_msg(false),
            Msg::PauseChanged,
            Msg::LampChanged("1d50:615e".into()),
            Msg::SceneStart,
            Msg::SceneEnd,
            corne_pick(),
        ]
        .into_iter()
        .enumerate()
        {
            w.handle(msg, false, &mut no_wait());
            assert_eq!(keyboard(), [], "message {i}");
        }
    }

    /// #749 b follow-up: the Keyboard card's pick through the keyboard's LampArray goes through
    /// the keyboard's colour calibration (its key), as its host-link colour does, also when
    /// Windows gives the lamps back; off stays dark.
    #[test]
    fn a_held_keyboards_pick_goes_through_its_calibration() {
        use foxglove_devices::calibration::{self, Calibration, DeviceCalibration};
        let cal_key = "1d50:615e:CAL749D";
        let warm = DeviceCalibration {
            device: Calibration {
                gain: [1.0, 0.5, 0.25],
                ..Default::default()
            },
            ..Default::default()
        };
        calibration::global().set_device(cal_key, Some(warm.clone()));
        let calls = LampCalls::default();
        let access = Arc::new(Mutex::new(pcl::LampAccess::default()));
        let opener: LampOpener = {
            let (calls, access) = (calls.clone(), access.clone());
            Box::new(move |f: &Found| {
                Some(Box::new(FakeLamps {
                    key: f.key.clone(),
                    count: f.zones.len(),
                    calls: calls.clone(),
                    access: access.clone(),
                }) as Box<dyn pcl::LampHandle>)
            })
        };
        let (w, _) = worker(Settings::default());
        let mut w = w.with_lamp_opener(opener);
        w.scan(&hid_with_corne(), &mut nothing(), false, true);
        const KB: &str = "1d50:615e";
        let look = |w: &mut Worker, look: Option<KeyboardLights>| {
            w.handle(
                Msg::KeyboardLamp {
                    key: KB.into(),
                    look,
                    calibration: Some(cal_key.into()),
                    animated: false,
                },
                false,
                &mut no_wait(),
            );
        };
        let drained = || calls.lock().unwrap().drain(..).collect::<Vec<_>>();
        let yellow = warm.zone(None).apply_rgb(rgb([255, 255, 0]));
        let yellow = [yellow.r, yellow.g, yellow.b];
        assert_ne!(yellow, [255, 255, 0], "the calibration changes it");
        look(&mut w, Some(solid(60)));
        assert_eq!(drained(), vec![(KB.to_string(), None, yellow)]);
        // Windows gives the lamps back: the same pick, calibrated as now.
        w.handle(Msg::LampChanged(KB.into()), false, &mut no_wait());
        assert_eq!(drained(), vec![(KB.to_string(), None, yellow)]);
        look(&mut w, None);
        assert_eq!(drained(), vec![(KB.to_string(), None, [0, 0, 0])]);
        calibration::global().set_device(cal_key, None);
    }

    /// #768: an effect the scene engine animates (`scene_card`) lets the steady handle go and
    /// writes nothing here, so the two never draw over each other; the status names it. A
    /// running scene comes first: a steady pick is kept and shows at its end, and an animated
    /// one says it waits.
    #[test]
    fn an_animated_pick_lets_go_and_a_scene_comes_first() {
        let calls = LampCalls::default();
        let opened = Arc::new(Mutex::new(0));
        let opener: LampOpener = {
            let (calls, opened) = (calls.clone(), opened.clone());
            Box::new(move |f: &Found| {
                if f.key == "1d50:615e" {
                    *opened.lock().unwrap() += 1;
                }
                Some(Box::new(FakeLamps {
                    key: f.key.clone(),
                    count: f.zones.len(),
                    calls: calls.clone(),
                    access: Arc::default(),
                }) as Box<dyn pcl::LampHandle>)
            })
        };
        let (w, _) = worker(Settings::default());
        let mut w = w.with_lamp_opener(opener);
        w.scan(&hid_with_corne(), &mut nothing(), false, true);
        const KB: &str = "1d50:615e";
        let look = |w: &mut Worker, look: Option<KeyboardLights>, animated: bool| {
            w.handle(
                Msg::KeyboardLamp {
                    key: KB.into(),
                    look,
                    calibration: None,
                    animated,
                },
                false,
                &mut no_wait(),
            );
        };
        // The keyboard's writes only (a scene's end puts the other devices back too).
        let drained = || {
            calls
                .lock()
                .unwrap()
                .drain(..)
                .filter(|c| c.0 == KB)
                .collect::<Vec<_>>()
        };
        look(&mut w, Some(solid(0)), false);
        assert_eq!(drained(), vec![(KB.to_string(), None, [255, 0, 0])]);
        let spectrum = KeyboardLights {
            effect: 2,
            ..solid(0)
        };
        look(&mut w, Some(spectrum), true);
        assert!(drained().is_empty(), "the scene engine draws it");
        assert_eq!(
            w.status.as_deref(),
            Some("Eyelash Corne: Spectrum runs through Windows Dynamic Lighting")
        );
        // Let go: Windows giving the lamps back puts no steady colour over the effect.
        w.handle(Msg::LampChanged(KB.into()), false, &mut no_wait());
        assert!(drained().is_empty());
        // A scene runs: a steady pick is kept for its end; an animated one waits too.
        w.handle(Msg::SceneStart, false, &mut no_wait());
        look(&mut w, Some(solid(240)), false);
        assert!(drained().is_empty(), "the scene draws the keyboard");
        let waits = "Eyelash Corne: a scene is running; this look shows when it ends";
        assert_eq!(w.status.as_deref(), Some(waits));
        w.handle(Msg::SceneEnd, false, &mut no_wait());
        assert_eq!(drained(), vec![(KB.to_string(), None, [0, 0, 255])]);
        w.handle(Msg::SceneStart, false, &mut no_wait());
        look(&mut w, Some(spectrum), true);
        assert_eq!(w.status.as_deref(), Some(waits));
        w.handle(Msg::SceneEnd, false, &mut no_wait());
        assert!(
            drained().is_empty(),
            "the effect comes back from scene_card"
        );
        assert_eq!(*opened.lock().unwrap(), 2, "opened again after the let-go");
    }

    /// #691: "Match keyboard" on a Dynamic Lighting device follows the keyboard's report (so
    /// the accent or wallpaper it follows), a scene holds it without the worker writing, and
    /// the scene's end puts the matched colour back.
    #[test]
    fn a_lamp_array_matches_the_keyboard_and_comes_back_after_a_scene() {
        let calls = LampCalls::default();
        let (w, _) = worker(Settings::default());
        let mut w = w.with_lamp_opener(fake_lamps(&calls));
        w.scan(&case_hid(), &mut nothing(), false, true);
        w.handle(Msg::Keyboard(solid(0)), false, &mut no_wait());
        w.handle(Msg::Match(MOUSE.into(), true), false, &mut no_wait());
        let red = (MOUSE.to_string(), None, [255, 0, 0]);
        assert_eq!(
            calls.lock().unwrap().drain(..).collect::<Vec<_>>(),
            vec![red.clone()]
        );
        assert!(w.snapshot_row(MOUSE).unwrap().match_keyboard);
        // A scene takes the lights (its own writer draws on the device): the worker keeps out.
        w.handle(Msg::SceneStart, false, &mut no_wait());
        w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
        w.handle(Msg::LampChanged(MOUSE.into()), false, &mut no_wait());
        assert!(calls.lock().unwrap().is_empty(), "the scene holds it");
        // Its end: the colour the keyboard shows now.
        w.handle(Msg::SceneEnd, false, &mut no_wait());
        let back = calls.lock().unwrap().drain(..).collect::<Vec<_>>();
        assert_eq!(back, vec![(MOUSE.to_string(), None, [0, 0, 255])]);
    }

    /// #179: as Windows' background controller, a device Windows hands to Foxglove that it set
    /// nothing on yet gets the resting look (white without saved colours), not whatever another
    /// controller left; in front only, it is left alone as before.
    #[test]
    fn the_background_controller_gives_a_new_device_its_resting_look() {
        for background in [false, true] {
            let calls = LampCalls::default();
            let access = Arc::new(Mutex::new(pcl::LampAccess::default()));
            let (w, _) = worker(Settings::default());
            let mut w = w
                .with_background(background)
                .with_lamp_opener(fake_lamps_with(&calls, &access));
            w.scan(&case_hid(), &mut nothing(), false, true);
            calls.lock().unwrap().clear();
            w.handle(Msg::LampChanged(MOUSE.into()), false, &mut no_wait());
            let wrote = calls.lock().unwrap().clone();
            if background {
                assert!(!wrote.is_empty(), "the resting look");
                assert!(wrote
                    .iter()
                    .all(|(k, _, c)| k == MOUSE && *c == [255, 255, 255]));
            } else {
                assert!(wrote.is_empty(), "front only: nothing it didn't set");
            }
        }
    }

    /// #691: Windows takes the device (Foxglove's window went to the back, another app came
    /// first) and gives it back: on its event the colours go on again, and the page knows
    /// which it is. Nothing polls; nothing is written while Windows keeps it.
    #[test]
    fn a_lamp_array_gets_its_colours_back_when_windows_gives_it_back() {
        let calls = LampCalls::default();
        let access = Arc::new(Mutex::new(pcl::LampAccess::default()));
        let (w, _) = worker(Settings::default());
        let mut w = w.with_lamp_opener(fake_lamps_with(&calls, &access));
        w.scan(&case_hid(), &mut nothing(), false, true);
        let pine = [0x5f, 0xc4, 0x8e];
        w.handle(
            Msg::Set {
                key: MOUSE.into(),
                colors: vec![(0, pine)],
            },
            false,
            &mut no_wait(),
        );
        calls.lock().unwrap().clear();
        assert_eq!(
            w.snapshot_row(MOUSE).unwrap().lamp_access,
            Some(pcl::LampAccess::default())
        );
        access.lock().unwrap().available = false;
        w.handle(Msg::LampChanged(MOUSE.into()), false, &mut no_wait());
        assert!(
            calls.lock().unwrap().is_empty(),
            "Windows keeps it: nothing"
        );
        assert_eq!(
            w.snapshot_row(MOUSE)
                .unwrap()
                .lamp_access
                .map(|a| a.available),
            Some(false)
        );
        access.lock().unwrap().available = true;
        // Paused (#404): the event is dropped; the next one puts the colours back.
        w.handle(Msg::LampChanged(MOUSE.into()), true, &mut no_wait());
        assert!(calls.lock().unwrap().is_empty());
        w.handle(Msg::LampChanged(MOUSE.into()), false, &mut no_wait());
        assert_eq!(
            *calls.lock().unwrap(),
            vec![(MOUSE.to_string(), Some(0), pine)],
            "only the lamp Foxglove set"
        );
        // Turned off in Windows' settings: left alone.
        calls.lock().unwrap().clear();
        access.lock().unwrap().enabled = false;
        w.handle(Msg::LampChanged(MOUSE.into()), false, &mut no_wait());
        assert!(calls.lock().unwrap().is_empty());
        // A case board has no such state.
        assert_eq!(w.snapshot_row("103c:84fd").unwrap().lamp_access, None);
    }

    const MOUSE: &str = "046d:c332";

    /// #691: the mouse on Dynamic Lighting takes a colour on all its lamps or on one, goes
    /// dark, blinks and comes back, and its colours are saved like any device's.
    #[test]
    fn a_lamp_array_takes_colours_per_lamp_off_and_identify() {
        let calls = LampCalls::default();
        let (w, _) = worker(Settings::default());
        let mut w = w.with_lamp_opener(fake_lamps(&calls));
        w.scan(&case_hid(), &mut nothing(), false, true);
        assert!(
            calls.lock().unwrap().is_empty(),
            "nothing saved: nothing written"
        );
        let orange = [0xf0, 0x8a, 0x3c];
        w.handle(
            Msg::Set {
                key: MOUSE.into(),
                colors: vec![(0, orange), (1, orange)],
            },
            false,
            &mut no_wait(),
        );
        w.handle(
            Msg::Set {
                key: MOUSE.into(),
                colors: vec![(1, [0, 0, 255])],
            },
            false,
            &mut no_wait(),
        );
        assert_eq!(
            calls.lock().unwrap().drain(..).collect::<Vec<_>>(),
            vec![
                (MOUSE.to_string(), None, orange),
                (MOUSE.to_string(), Some(1), [0, 0, 255]),
            ],
            "one colour on every lamp is one call; one lamp is that lamp"
        );
        let row = w.snapshot_row(MOUSE).unwrap();
        assert_eq!(row.zones[0], ("Lamp 1 · Logo".to_string(), Some(orange)));
        assert_eq!(row.zones[1].1, Some([0, 0, 255]));
        assert_eq!(
            w.settings.devices[MOUSE].colors,
            BTreeMap::from([
                ("0".to_string(), "#f08a3c".to_string()),
                ("1".to_string(), "#0000ff".to_string())
            ])
        );
        assert_eq!(
            w.status.as_deref(),
            Some("G502 Proteus Spectrum: colours set")
        );
        w.handle(Msg::Off(MOUSE.into()), false, &mut no_wait());
        assert_eq!(
            calls.lock().unwrap().drain(..).collect::<Vec<_>>(),
            vec![(MOUSE.to_string(), None, [0, 0, 0])]
        );
        // Identify blinks the whole device, then puts back what it had (dark, after Off).
        w.handle(Msg::Identify(MOUSE.into()), false, &mut no_wait());
        let blink = calls.lock().unwrap().drain(..).collect::<Vec<_>>();
        assert_eq!(blink.len(), pcl::IDENTIFY_STEPS + 1);
        assert_eq!(blink[0], (MOUSE.to_string(), None, [255, 255, 255]));
        assert_eq!(*blink.last().unwrap(), (MOUSE.to_string(), None, [0, 0, 0]));
        // Paused (#404): refused, nothing written.
        w.handle(
            Msg::Set {
                key: MOUSE.into(),
                colors: vec![(0, orange)],
            },
            true,
            &mut no_wait(),
        );
        assert!(calls.lock().unwrap().is_empty());
    }

    /// #691: a Dynamic Lighting device's saved colours go back on when it arrives, as a case
    /// board's do, and one with no handle (Windows lists none) is listed only.
    #[test]
    fn a_lamp_arrays_saved_colours_come_back_on_arrival() {
        let calls = LampCalls::default();
        let mut settings = Settings::default();
        settings.devices.insert(
            MOUSE.into(),
            Saved {
                colors: BTreeMap::from([
                    ("0".into(), "#ff0000".into()),
                    ("1".into(), "#00ff00".into()),
                ]),
                match_keyboard: false,
                effect: None,
            },
        );
        let (w, _) = worker(settings.clone());
        let mut w = w.with_lamp_opener(fake_lamps(&calls));
        w.scan(&case_hid(), &mut nothing(), false, true);
        assert_eq!(
            *calls.lock().unwrap(),
            vec![
                (MOUSE.to_string(), Some(0), [255, 0, 0]),
                (MOUSE.to_string(), Some(1), [0, 255, 0]),
            ]
        );
        // The same scan again: not an arrival, nothing written.
        w.scan(&case_hid(), &mut nothing(), false, true);
        assert_eq!(calls.lock().unwrap().len(), 2);
        // No handle: listed, not driven.
        let (mut bare, _) = worker(settings);
        bare.scan(&case_hid(), &mut nothing(), false, true);
        bare.handle(Msg::Off(MOUSE.into()), false, &mut no_wait());
        assert_eq!(
            bare.status.as_deref(),
            Some("That device isn't connected now")
        );
        assert_eq!(bare.snapshot_row(MOUSE).unwrap().zones.len(), 2);
    }

    /// Systems, not products (#563): the second desk's 12-lamp lightbar, another vendor and
    /// kind, through the same code.
    #[test]
    fn any_lamp_array_takes_a_colour_per_lamp() {
        use crate::foxglove::fixtures::second_desk as desk;
        let calls = LampCalls::default();
        let writers: Writers =
            Box::new(|_path: &str| Ok(Box::new(Recorder(Arc::default())) as Box<dyn HidWriter>));
        let lamps: LampArrays = Box::new(|| vec![desk::lightbar_desc()]);
        let mut w = Worker::new(desk::catalog(), None, Settings::default(), writers, lamps)
            .with_lamp_opener(fake_lamps(&calls));
        w.scan(&desk::hid(), &mut nothing(), false, true);
        let key = w.snapshot().devices[1].key.clone();
        let colors: Vec<_> = (0..12).map(|i| (i, [i as u8 * 20, 0, 0])).collect();
        w.handle(
            Msg::Set {
                key: key.clone(),
                colors,
            },
            false,
            &mut no_wait(),
        );
        let calls = calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 12);
        assert_eq!(calls[11], (key, Some(11), [220, 0, 0]));
    }

    #[test]
    fn devices_carry_caps_and_lamp_arrays_are_read_once() {
        let (mut w, _) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        let s = w.snapshot();
        assert_eq!(
            s.devices[0].caps.chips(false),
            vec!["Per-zone RGB · 5 zones", "5 onboard effects", "Brightness"]
        );
        assert_eq!(
            s.devices[1].caps.chips(false),
            vec![
                "Per-zone RGB · 2 zones",
                "1 onboard effect",
                "Screen · images & animations"
            ]
        );
        assert_eq!(
            s.devices[2].caps.chips(false)[0],
            "Per-LED RGB · 2 lamps · up to 30 fps"
        );
        // #691: its lamps, by purpose and position, from what the device reports.
        let mouse = &s.devices[2];
        assert_eq!(
            mouse.zones,
            vec![
                ("Lamp 1 · Logo".to_string(), None),
                ("Lamp 2 · Accent".to_string(), None)
            ]
        );
        assert_eq!(mouse.zone_ids, vec!["0", "1"]);
        assert_eq!(mouse.zone_positions, vec![Some([34, 90]), Some([34, 30])]);
        assert_eq!(mouse.size, Some([68, 132]));
        assert!(s.unknown.is_empty(), "all three are placed");
    }

    /// The second desk (`fixtures`): another vendor's case board with no driver yet, and a
    /// lightbar on Dynamic Lighting, from the same scan code.
    #[test]
    fn the_second_desks_devices_are_found_and_described() {
        use crate::foxglove::fixtures::second_desk as desk;
        let sent: Sent = Arc::default();
        let s = sent.clone();
        let writers: Writers =
            Box::new(move |_path: &str| Ok(Box::new(Recorder(s.clone())) as Box<dyn HidWriter>));
        let lamps: LampArrays = Box::new(|| vec![desk::lightbar_desc()]);
        let mut w = Worker::new(desk::catalog(), None, Settings::default(), writers, lamps);
        w.scan(&desk::hid(), &mut nothing(), false, true);
        let snap = w.snapshot();
        let rows: Vec<_> = snap
            .devices
            .iter()
            .map(|r| (r.name.as_str(), r.control, r.zones.len()))
            .collect();
        assert_eq!(
            rows,
            vec![
                ("Nimbus Strata case lights", Control::NotYet, 4),
                ("Lumen desk lightbar", Control::LampArray, 12),
            ]
        );
        // Its lamps are its zones, at the positions it reports (#691).
        assert_eq!(snap.devices[1].zones[0].0, "Lamp 1 · Accent");
        assert_eq!(snap.devices[1].zone_ids[11], "11");
        assert_eq!(snap.devices[1].zone_positions[0], Some([16, 12]));
        assert_eq!(snap.devices[1].size, Some([400, 24]));
        assert_eq!(
            snap.devices[0].caps.chips(false),
            vec!["Per-zone RGB · 4 zones"]
        );
        assert_eq!(
            snap.devices[1].caps.chips(false)[0],
            "Per-LED RGB · 12 lamps · up to 50 fps"
        );
        assert_eq!(snap.devices[0].size, Some([230, 500]));
        assert!(snap.unknown.is_empty(), "both are placed");
        assert!(sent.lock().unwrap().is_empty(), "nothing written");
    }

    /// #558: the second desk's case names its own vendor tool; while it runs, the page warns
    /// about that app on that device and the case's saved colours wait. The 45L's tool doesn't
    /// matter here. The case is driven here (an OMEN-protocol board): a device Foxglove can't
    /// drive yet has no colours to override, so its tool isn't warned about (#614).
    #[test]
    fn a_conflict_comes_from_the_devices_catalog_entry() {
        use crate::foxglove::fixtures::second_desk as desk;
        let writers = || -> Writers {
            Box::new(|_path: &str| Ok(Box::new(Recorder(Arc::default())) as Box<dyn HidWriter>))
        };
        // Not controllable yet (its catalog entry as the fixture has it): no warning, and its
        // tool isn't looked for.
        let mut w = Worker::new(
            desk::catalog(),
            None,
            Settings::default(),
            writers(),
            Box::new(Vec::new),
        );
        let mut looked = false;
        w.scan(
            &desk::hid(),
            &mut |_: &[&str]| {
                looked = true;
                true
            },
            false,
            true,
        );
        assert_eq!(w.snapshot().devices[0].control, Control::NotYet);
        assert!(w.snapshot().conflicts.is_empty() && !looked);
        let mut catalog = desk::catalog();
        catalog.put(CatalogDevice {
            protocol: pcl::Protocol::OmenTracer,
            ..desk::case_entry()
        });
        let lamps: LampArrays = Box::new(Vec::new);
        let mut w = Worker::new(catalog, None, Settings::default(), writers(), lamps);
        let mut asked: Vec<Vec<String>> = Vec::new();
        let mut glow = |names: &[&str]| {
            asked.push(names.iter().map(|n| n.to_string()).collect());
            names.contains(&desk::CONFLICT_EXE)
        };
        w.scan(&desk::hid(), &mut glow, false, true);
        assert_eq!(
            asked,
            [vec![desk::CONFLICT_EXE.to_string()]],
            "only its own exe"
        );
        let s = w.snapshot();
        assert_eq!(s.conflicts.len(), 1);
        assert_eq!(s.conflicts[0].app, desk::CONFLICT_APP);
        assert_eq!(s.conflicts[0].device, "Nimbus Strata case lights");
        assert!(s.conflicts[0].hint.is_some());
        assert_eq!(
            s.devices[0].kind,
            foxglove_devices::pc_lighting::DeviceKind::Case
        );
        // The 45L's tool running changes nothing on this desk.
        w.scan(&desk::hid(), &mut studio(), false, true);
        assert!(w.snapshot().conflicts.is_empty());
    }

    /// #558: a conflict holds back only its own device's colours on arrival. A second driven
    /// board (another model on the same protocol, no conflict) gets its colours back while the
    /// 45L's tool runs; the 45L waits.
    #[test]
    fn a_conflict_holds_back_only_its_own_devices_colours() {
        let dir =
            crate::scratch::temp_dir().join(format!("foxglove-conflict-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let local = dir.join("lighting-catalog.local.toml");
        std::fs::write(
            &local,
            "[[device]]
name = \"Shelf\"
vid = 0x1234
pid = 0x5678
protocol = \"omen-tracer\"
kind = \"strip\"
zones = [{ id = 3, name = \"Logo\" }]
",
        )
        .unwrap();
        let mut settings = Settings::default();
        for key in ["103c:84fd", "1234:5678"] {
            settings.devices.insert(
                key.into(),
                Saved {
                    colors: [("3".to_string(), "#0000ff".to_string())].into(),
                    match_keyboard: false,
                    effect: None,
                },
            );
        }
        settings
            .devices
            .get_mut("103c:84fd")
            .unwrap()
            .colors
            .insert("2".into(), "#112233".into());
        let (mut w, sent) = worker_at(settings, Some(local));
        let mut hid = case_hid();
        hid.push(HidEntry {
            vid: 0x1234,
            pid: 0x5678,
            usage_page: 1,
            path: "shelf".into(),
            ..Default::default()
        });
        w.scan(&hid, &mut studio(), false, true);
        assert_eq!(
            *sent.lock().unwrap(),
            vec![report(3, [0, 0, 0xff])],
            "only the shelf's colour"
        );
        let s = w.snapshot();
        assert_eq!(s.conflicts.len(), 1, "the shelf names no conflict");
        assert_eq!(s.conflicts[0].key, "103c:84fd");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Your own entry for a bundled board keeps the bundled one's kind, conflicts and
    /// calibration hint, so the vendor tool's warning (and the calibrator's starting white)
    /// doesn't vanish when you rename its zones.
    #[test]
    fn your_own_entry_for_a_bundled_board_keeps_its_kind_and_conflicts() {
        let dir = crate::scratch::temp_dir().join(format!("foxglove-own-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let local = dir.join("lighting-catalog.local.toml");
        let (mut w, _) = worker_at(Settings::default(), Some(local.clone()));
        let mine = CatalogDevice::new(
            "My case".into(),
            0x103c,
            0x84fd,
            Protocol::OmenTracer,
            vec![ZoneSpec {
                id: 1,
                name: "Top".into(),
                position: None,
                role: Default::default(),
                away: Default::default(),
            }],
        );
        // No bundled model names a hint yet (#473): give this one a hint to keep.
        w.bundled
            .devices
            .iter_mut()
            .find(|d| (d.vid, d.pid) == (0x103c, 0x84fd))
            .unwrap()
            .calibration_hint = Some("typical-smd5050".into());
        w.handle(Msg::SaveLocal(Box::new(mine)), false, &mut no_wait());
        let saved = Catalog::parse(&std::fs::read_to_string(&local).unwrap()).unwrap();
        let d = &saved.devices[0];
        assert_eq!(d.kind, pcl::DeviceKind::Case);
        assert_eq!(d.calibration_hint.as_deref(), Some("typical-smd5050"));
        assert_eq!(
            d.conflicts,
            Catalog::bundled().find(0x103c, 0x84fd).unwrap().conflicts
        );
        w.scan(&case_hid(), &mut studio(), false, true);
        assert_eq!(w.snapshot().conflicts.len(), 1, "still warned about");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// #1610: your own entry over a bundled one keeps its `lighting_app`, and the row has it.
    #[test]
    fn your_own_entry_keeps_the_bundled_lighting_app() {
        let dir = crate::foxglove::store::test_config_dir().join("pc-lights-lighting-app");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let local = dir.join("lighting-catalog.local.toml");
        let (mut w, sent) = worker_at(Settings::default(), Some(local.clone()));
        // No bundled model names an app yet: give this one a made-up one to keep.
        w.bundled
            .devices
            .iter_mut()
            .find(|d| (d.vid, d.pid) == (0x103c, 0x84fd))
            .unwrap()
            .lighting_app = Some("Glow".into());
        let mine = CatalogDevice::new(
            "My case".into(),
            0x103c,
            0x84fd,
            Protocol::OmenTracer,
            vec![ZoneSpec {
                id: 1,
                name: "Top".into(),
                position: None,
                role: Default::default(),
                away: Default::default(),
            }],
        );
        assert_eq!(mine.lighting_app, None);
        w.handle(Msg::SaveLocal(Box::new(mine)), false, &mut no_wait());
        let saved = Catalog::parse(&std::fs::read_to_string(&local).unwrap()).unwrap();
        assert_eq!(saved.devices[0].lighting_app.as_deref(), Some("Glow"));
        w.scan(&case_hid(), &mut nothing(), false, true);
        let s = w.snapshot();
        let row = s.devices.iter().find(|r| r.name == "My case").unwrap();
        assert_eq!(row.lighting_app.as_deref(), Some("Glow"));
        assert!(sent.lock().unwrap().is_empty(), "saving writes nothing");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_hand_added_board_is_saved_found_and_tested_only_on_request() {
        let dir = crate::foxglove::store::test_config_dir().join("pc-lights-local");
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("lighting-catalog.local.toml");
        let _ = std::fs::remove_file(&file);
        let (mut w, sent) = worker_at(Settings::default(), Some(file.clone()));
        let strip = HidEntry {
            vid: 0x1209,
            pid: 0x0001,
            usage_page: 0xff00,
            path: "strip".into(),
            product: Some("Desk strip".into()),
            ..Default::default()
        };
        let mut hid = case_hid();
        hid.push(strip);
        w.scan(&hid, &mut nothing(), false, true);
        let s = w.snapshot();
        assert_eq!(s.unknown.len(), 1);
        assert_eq!(s.unknown[0].name, "Desk strip");
        assert!(sent.lock().unwrap().is_empty(), "listing writes nothing");

        // A zone test: one zone blinks, then goes white (nothing known for it), never dark.
        w.handle(
            Msg::TestZone {
                vid: 0x1209,
                pid: 0x0001,
                path: "strip".into(),
                protocol: Protocol::OmenTracer,
                zone: 2,
            },
            false,
            &mut no_wait(),
        );
        {
            let sent = sent.lock().unwrap();
            assert_eq!(sent.len(), pcl::IDENTIFY_STEPS + 1);
            assert_eq!(*sent.last().unwrap(), report(2, [255, 255, 255]));
        }
        assert!(w.snapshot().status.unwrap().contains("left white"));
        // Paused: refused.
        w.handle(
            Msg::TestZone {
                vid: 0x1209,
                pid: 0x0001,
                path: "strip".into(),
                protocol: Protocol::OmenTracer,
                zone: 1,
            },
            true,
            &mut no_wait(),
        );
        assert_eq!(sent.lock().unwrap().len(), pcl::IDENTIFY_STEPS + 1);

        let entry = CatalogDevice::new(
            "Desk strip".into(),
            0x1209,
            0x0001,
            Protocol::OmenTracer,
            vec![ZoneSpec {
                id: 2,
                name: "Shelf".into(),
                position: None,
                role: Default::default(),
                away: Default::default(),
            }],
        );
        w.handle(Msg::SaveLocal(Box::new(entry)), false, &mut no_wait());
        assert!(w.rescan);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("name = \"Shelf\""), "{text}");
        let before = sent.lock().unwrap().len();
        w.rescan = false;
        w.scan(&hid, &mut nothing(), false, false);
        let s = w.snapshot();
        let row = s.devices.iter().find(|r| r.name == "Desk strip").unwrap();
        assert!(row.entry.as_ref().unwrap().contains("vid = 0x1209"));
        assert_eq!(row.caps.chips(false), vec!["Per-zone RGB · 1 zone"]);
        assert!(s.unknown.is_empty());
        assert_eq!(sent.lock().unwrap().len(), before, "saving writes nothing");

        // A fresh worker reads the local file back.
        let (mut again, _) = worker_at(Settings::default(), Some(file.clone()));
        again.scan(&hid, &mut nothing(), false, true);
        assert!(again
            .snapshot()
            .devices
            .iter()
            .any(|r| r.name == "Desk strip"));
        again.handle(Msg::RemoveLocal(0x1209, 0x0001), false, &mut no_wait());
        assert!(!std::fs::read_to_string(&file)
            .unwrap()
            .contains("Desk strip"));
    }

    #[test]
    fn a_zone_test_on_a_known_board_puts_its_colour_back() {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        w.handle(
            Msg::Set {
                key: "103c:84fd".into(),
                colors: vec![(1, [9, 8, 7])],
            },
            false,
            &mut no_wait(),
        );
        sent.lock().unwrap().clear();
        w.handle(
            Msg::TestZone {
                vid: 0x103c,
                pid: 0x84fd,
                path: "tracer".into(),
                protocol: Protocol::OmenTracer,
                zone: 2,
            },
            false,
            &mut no_wait(),
        );
        assert_eq!(*sent.lock().unwrap().last().unwrap(), report(2, [9, 8, 7]));
    }
    /// Every zone of the 45L (zones 1, 2, 5, 6, 7) one colour, as a scene frame.
    fn frame(key: &str, c: [u8; 3]) -> Msg {
        Msg::SceneFrame {
            key: key.into(),
            colors: (0..5).map(|i| (i, c)).collect(),
        }
    }

    /// #485: a scene takes the case, writes only changed zones, and its end puts back the
    /// colours from before it; nothing is saved as the user's.
    #[test]
    fn a_scene_takes_the_case_and_gives_its_colours_back() {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        let key = "103c:84fd".to_string();
        w.handle(
            Msg::Set {
                key: key.clone(),
                colors: (0..5).map(|i| (i, [10, 20, 30])).collect(),
            },
            false,
            &mut no_wait(),
        );
        w.dirty = false;
        sent.lock().unwrap().clear();
        // No scene: a stray frame writes nothing.
        w.handle(frame(&key, [1, 1, 1]), false, &mut no_wait());
        assert!(sent.lock().unwrap().is_empty());
        w.handle(Msg::SceneStart, false, &mut no_wait());
        w.handle(frame(&key, [200, 100, 0]), false, &mut no_wait());
        assert_eq!(sent.lock().unwrap().len(), 5);
        // One zone changes: one report.
        let mut colors: Vec<(usize, [u8; 3])> = (0..5).map(|i| (i, [200, 100, 0])).collect();
        colors[4].1 = [255, 255, 0];
        w.handle(
            Msg::SceneFrame {
                key: key.clone(),
                colors,
            },
            false,
            &mut no_wait(),
        );
        assert_eq!(sent.lock().unwrap().len(), 6);
        assert_eq!(sent.lock().unwrap()[5], report(7, [255, 255, 0]));
        // Paused: frames stop quietly (no status line).
        let status = w.snapshot().status;
        w.handle(frame(&key, [9, 9, 9]), true, &mut no_wait());
        assert_eq!(sent.lock().unwrap().len(), 6);
        assert_eq!(w.snapshot().status, status);
        sent.lock().unwrap().clear();
        w.handle(Msg::SceneEnd, false, &mut no_wait());
        let back = sent.lock().unwrap().clone();
        assert_eq!(back.len(), 5);
        assert_eq!(back[0], report(1, [10, 20, 30]));
        assert_eq!(back[4], report(7, [10, 20, 30]));
        assert!(!w.dirty, "the scene's colours were never the user's");
        // Over: frames write nothing again, and a second end does nothing.
        sent.lock().unwrap().clear();
        w.handle(frame(&key, [1, 1, 1]), false, &mut no_wait());
        w.handle(Msg::SceneEnd, false, &mut no_wait());
        assert!(sent.lock().unwrap().is_empty());
    }

    /// While a scene runs, the user's pick is what comes back after it, the followed keyboard
    /// colour waits for its end, and a board with nothing known goes back to white, not dark.
    #[test]
    fn picks_and_follows_during_a_scene_come_back_after_it() {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        let key = "103c:84fd".to_string();
        w.handle(Msg::SceneStart, false, &mut no_wait());
        w.handle(frame(&key, [50, 50, 50]), false, &mut no_wait());
        w.handle(
            Msg::Set {
                key: key.clone(),
                colors: vec![(0, [1, 2, 3])],
            },
            false,
            &mut no_wait(),
        );
        assert_eq!(w.settings.devices[&key].colors["1"], "#010203", "saved");
        sent.lock().unwrap().clear();
        w.handle(Msg::SceneEnd, false, &mut no_wait());
        let back = sent.lock().unwrap().clone();
        assert_eq!(back[0], report(1, [1, 2, 3]), "the pick");
        assert_eq!(back[1], report(2, [255, 255, 255]), "unknown before: white");

        // Matching the keyboard: a colour change during the scene isn't written until it ends.
        w.handle(Msg::Match(key.clone(), true), false, &mut no_wait());
        w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
        w.handle(Msg::SceneStart, false, &mut no_wait());
        sent.lock().unwrap().clear();
        w.handle(Msg::Keyboard(solid(0)), false, &mut no_wait());
        assert!(
            sent.lock().unwrap().is_empty(),
            "the scene holds the lights"
        );
        // Paused at the end: the colours still go back, like leases.
        w.handle(Msg::SceneEnd, true, &mut no_wait());
        let back = sent.lock().unwrap().clone();
        assert_eq!(back.len(), 5);
        assert!(back
            .iter()
            .zip([1, 2, 5, 6, 7])
            .all(|(r, z)| *r == report(z, [255, 0, 0])));
    }

    /// A board that arrives during a scene gets its saved colours back at the end, and the
    /// user's Off during a scene is what comes back.
    #[test]
    fn a_board_arriving_mid_scene_and_off_during_one() {
        let mut settings = Settings::default();
        settings.devices.insert(
            "103c:84fd".into(),
            Saved {
                colors: (1..=7)
                    .map(|z| (z.to_string(), "#0a0b0c".to_string()))
                    .collect(),
                match_keyboard: false,
                effect: None,
            },
        );
        let (mut w, sent) = worker(settings);
        let key = "103c:84fd".to_string();
        w.handle(Msg::SceneStart, false, &mut no_wait());
        w.scan(&case_hid(), &mut nothing(), false, true);
        w.handle(frame(&key, [90, 90, 90]), false, &mut no_wait());
        sent.lock().unwrap().clear();
        w.handle(Msg::SceneEnd, false, &mut no_wait());
        assert_eq!(
            sent.lock().unwrap()[0],
            report(1, [10, 11, 12]),
            "its saved colour"
        );

        w.handle(Msg::SceneStart, false, &mut no_wait());
        w.handle(frame(&key, [90, 90, 90]), false, &mut no_wait());
        w.handle(Msg::Off(key.clone()), false, &mut no_wait());
        assert_eq!(w.settings.devices[&key].colors["7"], "#000000");
        sent.lock().unwrap().clear();
        w.handle(Msg::SceneEnd, false, &mut no_wait());
        assert!(sent
            .lock()
            .unwrap()
            .iter()
            .zip([1, 2, 5, 6, 7])
            .all(|(r, z)| *r == report(z, [0, 0, 0])));
    }

    #[test]
    fn a_burst_of_scene_frames_writes_only_the_newest() {
        let a = |c: u8| frame("a", [c, c, c]);
        let batch = latest_shows(vec![
            a(1),
            frame("b", [5, 5, 5]),
            Msg::SceneStart,
            a(2),
            a(3),
        ]);
        assert_eq!(batch, vec![frame("b", [5, 5, 5]), Msg::SceneStart, a(3)]);
        assert!(
            end_scene(std::time::Duration::from_millis(10)),
            "no worker: nothing to wait for"
        );
    }

    /// A fake OpenRGB server (#471) serving one four-LED memory module, and a worker pointed at
    /// it whose OpenRGB news lands in a channel.
    mod openrgb_fake {
        use super::*;
        use foxglove_devices::pc_lighting::openrgb::client::fake::{Answers, Fake};
        use foxglove_devices::pc_lighting::openrgb::wire::fixture::{controller, ZoneFx};

        pub const KEY: &str = "openrgb:Memory module:SN-1";

        pub fn server() -> Fake {
            Fake::start(
                Answers::Version(4),
                vec![Box::new(|v| {
                    controller(
                        v,
                        "Memory module",
                        "SN-1",
                        &[ZoneFx {
                            name: "Stick",
                            leds: 4,
                            matrix: None,
                            segments: vec![],
                        }],
                        |i| format!("LED {}", i + 1),
                        [0; 3],
                    )
                })],
            )
        }

        pub fn on(port: u16, reconnect: bool) -> openrgb::Settings {
            openrgb::Settings {
                enabled: true,
                port,
                reconnect,
                ..Default::default()
            }
        }

        pub type News = mpsc::Receiver<(u64, openrgb::Event)>;

        pub fn worker(settings: Settings, openrgb: openrgb::Settings) -> (Worker, News) {
            let (w, _) = super::worker(settings);
            let (tx, rx) = mpsc::channel();
            let tx = Mutex::new(tx);
            let events: OpenRgbEvents = Arc::new(move |conn, e| {
                let _ = tx.lock().unwrap().send((conn, e));
            });
            (w.with_openrgb(openrgb, events), rx)
        }

        /// The next news, handed to the worker, and the list placed again.
        pub fn next(w: &mut Worker, news: &News) -> openrgb::Event {
            let (conn, e) = news.recv_timeout(openrgb::TIMEOUT).expect("OpenRGB's news");
            w.handle(Msg::OpenRgbEvent(conn, e), false, &mut no_wait());
            if std::mem::take(&mut w.relist) {
                w.relist(&mut nothing(), false);
            }
            e
        }

        pub fn connect(w: &mut Worker) {
            w.handle(Msg::OpenRgbConnect, false, &mut no_wait());
            assert!(std::mem::take(&mut w.relist));
            w.relist(&mut nothing(), false);
        }
    }

    /// #471: off by default, nothing connects and no OpenRGB row shows; on, OpenRGB's
    /// controllers are rows beside the HID devices ("Through OpenRGB"), saved colours go back
    /// on when they arrive, scenes drive them, and OpenRGB's push lists them again.
    #[test]
    fn openrgb_controllers_are_light_sources_once_turned_on() {
        use foxglove_devices::pc_lighting::openrgb::wire::id;
        use openrgb_fake::*;
        // Off (the default): a connect request opens nothing.
        let (mut off, _news) = openrgb_fake::worker(Settings::default(), Default::default());
        off.scan(&case_hid(), &mut nothing(), false, true);
        off.handle(Msg::OpenRgbConnect, false, &mut no_wait());
        assert!(!off.relist && off.openrgb_retry.is_none());
        let s = off.snapshot();
        assert!(!s.openrgb.settings.enabled && !s.openrgb.connected);
        assert_eq!(s.openrgb.status, None);
        assert!(s.devices.iter().all(|r| r.control != Control::OpenRgb));

        let fake = server();
        let mut saved = Settings::default();
        saved.devices.insert(
            KEY.into(),
            Saved {
                colors: [("1".to_string(), "#ff0000".to_string())].into(),
                match_keyboard: false,
                effect: None,
            },
        );
        let (mut w, news) = openrgb_fake::worker(saved, on(fake.addr.port(), false));
        w.scan(&case_hid(), &mut nothing(), false, true);
        let hid_rows = w.snapshot().devices.len();
        connect(&mut w);
        let s = w.snapshot();
        assert!(s.openrgb.connected, "{:?}", s.openrgb);
        assert_eq!(
            s.openrgb.status.as_deref(),
            Some(
                format!(
                    "Connected to OpenRGB at 127.0.0.1:{}: 1 device",
                    fake.addr.port()
                )
                .as_str()
            )
        );
        assert_eq!(s.devices.len(), hid_rows + 1, "beside the HID devices");
        let row = s.devices.iter().find(|r| r.key == KEY).unwrap();
        assert_eq!(row.control, Control::OpenRgb);
        assert_eq!(row.name, "Memory module");
        assert_eq!(row.zone_ids, vec!["0", "1", "2", "3"]);
        assert_eq!(row.zones[1], ("LED 2".to_string(), Some([255, 0, 0])));

        // A scene drives it like any board.
        w.handle(Msg::SceneStart, false, &mut no_wait());
        w.handle(
            Msg::SceneFrame {
                key: KEY.into(),
                colors: (0..4).map(|i| (i, [0, 0, 255])).collect(),
            },
            false,
            &mut no_wait(),
        );
        // OpenRGB's push lists it again (a round trip: the fake has read every write).
        fake.push.send(Some(())).unwrap();
        assert_eq!(next(&mut w, &news), openrgb::Event::DeviceListUpdated);
        // Read in order: the saved colour on LED 2 alone, then the frame on every LED.
        assert!(
            !fake.sent(id::SETCUSTOMMODE).is_empty(),
            "custom mode first"
        );
        let zone = fake.sent(id::UPDATEZONELEDS);
        assert!(
            zone.first()
                .is_some_and(|p| p.payload[14..18] == [255, 0, 0, 0]),
            "the saved colour: {zone:?}"
        );
        let all = fake.sent(id::UPDATELEDS);
        assert!(
            all.first()
                .is_some_and(|p| p.payload[6..10] == [0, 0, 255, 0]),
            "the frame lit every LED: {all:?}"
        );
        assert!(
            w.snapshot().devices.iter().any(|r| r.key == KEY),
            "listed again"
        );

        // OpenRGB quits: its rows go, and (not asked to) nothing tries again.
        drop(fake);
        assert_eq!(next(&mut w, &news), openrgb::Event::Disconnected);
        let s = w.snapshot();
        assert!(s.devices.iter().all(|r| r.control != Control::OpenRgb));
        assert_eq!(s.devices.len(), hid_rows);
        assert_eq!(
            s.openrgb.status.as_deref(),
            Some("OpenRGB closed the connection")
        );
        assert!(!s.openrgb.connected && w.openrgb_retry.is_none());

        // Turned off: saved, no status line.
        w.handle(
            Msg::OpenRgbSettings(openrgb::Settings::default()),
            false,
            &mut no_wait(),
        );
        assert!(w.openrgb_dirty);
        assert_eq!(w.snapshot().openrgb.status, None);
    }

    /// #471: with nothing listening, the status says so; "try again" (its own opt-in) waits
    /// on the crate's bounded backoff, a connection's late news is dropped, and a new address
    /// connects anew.
    #[test]
    fn openrgb_retries_only_when_asked_and_on_a_bounded_backoff() {
        use openrgb_fake::*;
        // A port nothing listens on, held for the whole test (#1006): bound, never listening, so
        // every connect is refused. A listener dropped at once let the port be reused, by another
        // test's server or by the client's own source port (a self-connect echoing the request
        // back: "OpenRGB: short answer").
        let closed =
            socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
        closed
            .bind(&std::net::SocketAddr::from(([127, 0, 0, 1], 0)).into())
            .unwrap();
        let port = closed.local_addr().unwrap().as_socket().unwrap().port();
        let (mut w, _news) = openrgb_fake::worker(Settings::default(), on(port, false));
        connect(&mut w);
        let status = w.snapshot().openrgb.status.unwrap();
        assert!(
            status.starts_with(&format!("Can't reach OpenRGB at 127.0.0.1:{port}")),
            "{status}"
        );
        assert_eq!(w.openrgb_retry, None, "not asked to try again");

        w.handle(Msg::OpenRgbSettings(on(port, true)), false, &mut no_wait());
        assert!(w.openrgb_dirty);
        let mut waits = Vec::new();
        while let Some(wait) = w.openrgb_retry.take() {
            waits.push(wait.as_secs());
            w.handle(Msg::OpenRgbConnect, false, &mut no_wait());
        }
        assert_eq!(waits, vec![1, 2, 4, 8, 16, 30, 30, 30], "then it stops");
        assert!(
            w.snapshot()
                .openrgb
                .status
                .unwrap()
                .ends_with("stopped trying"),
            "says so"
        );

        // A server at another address: connected, and the old connection's news is dropped.
        let fake = server();
        w.handle(
            Msg::OpenRgbSettings(on(fake.addr.port(), true)),
            false,
            &mut no_wait(),
        );
        w.relist(&mut nothing(), false);
        assert!(w.snapshot().openrgb.connected);
        w.handle(
            Msg::OpenRgbEvent(0, openrgb::Event::Disconnected),
            false,
            &mut no_wait(),
        );
        assert!(w.snapshot().openrgb.connected, "an older connection's news");
        assert!(w.snapshot().devices.iter().any(|r| r.key == KEY));
    }
}
