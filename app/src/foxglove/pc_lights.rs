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
    /// Where leases' colours go and which boards are lease targets (`board_sources`); no sink,
    /// no lease targets.
    lease_sink: Option<Arc<dyn super::board_sources::Sink>>,
    leaseable: BTreeSet<String>,
    /// Each board a lease draws on, by key: its colours from before the lease.
    leased: BTreeMap<String, Vec<Option<Rgb>>>,
}

/// The Keyboard card's pick while a scene draws the held keyboard through Windows (#768).
const SCENE_FIRST: &str = "a scene is running; this look shows when it ends";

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
    /// vendor's app that is running sets (as of the last scan).
    pub fn woke(&mut self, paused: bool) -> usize {
        (self.dark, self.asleep) = (false, false);
        self.drivers.values_mut().for_each(Veiled::lift);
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
        if paused && matches!(msg, Msg::SceneFrame { .. } | Msg::LampChanged(_)) {
            return;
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
            self.say(
                place,
                Tone::Problem,
                super::pause::REFUSED.replace("the keyboard", "the lights"),
            );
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

    /// The card's pick on the keyboard's LampArray again (Windows gave it back, a scene
    /// ended), while Windows lets Foxglove drive it.
    fn keyboard_lamp_again(&mut self) {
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
mod tests;
