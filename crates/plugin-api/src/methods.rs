//! Every method and event of API v1, with its params, result and the permission it needs.
//! [`METHODS`] is the table the app's dispatcher and the schema both come from.

use schemars::{schema_for, JsonSchema};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::permission::Permission;

/// A fact's value. Bytes travel as base64 under `{"base64": ...}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Fact {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Bytes { base64: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ClientInfo {
    pub name: String,
    pub version: String,
}

/// The first call on every connection; nothing else is accepted before it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct InitializeParams {
    /// The API version the client was built for, `major.minor`.
    pub api: String,
    pub client: ClientInfo,
    /// What an outside tool asks for; the user approves it once per tool. Plugins get what their
    /// manifest declares and leave this empty.
    #[serde(default)]
    pub permissions: Vec<Permission>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct InitializeResult {
    /// The API version the app speaks.
    pub api: String,
    /// The app's own version.
    pub app: String,
    /// What this connection may do.
    pub granted: Vec<Permission>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct KeyParams {
    pub key: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FactResult {
    pub value: Option<Fact>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SetFactParams {
    pub key: String,
    /// `null` removes the fact.
    pub value: Option<Fact>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SubscribeParams {
    /// An exact key, `prefix.*`, or `*`.
    pub pattern: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Subscription {
    pub subscription: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FactEntry {
    pub key: String,
    pub value: Fact,
}

/// The facts matching a pattern, sorted by key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FactList {
    pub facts: Vec<FactEntry>,
}

/// Event: a subscribed fact changed (`value` null = removed). Only future changes are sent;
/// read the current value with `facts.get`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FactChanged {
    pub subscription: u64,
    pub key: String,
    pub value: Option<Fact>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Device {
    /// Stable across reconnects; facts about it live under `device.<id>.*`.
    pub id: String,
    pub name: String,
    pub kind: String,
    pub backend: String,
    pub connected: bool,
    /// device capabilities: keymap, layers, behaviors, lighting, color_in, screens, power, settings.
    pub caps: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Devices {
    pub devices: Vec<Device>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DeviceParams {
    pub device: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LightingState {
    pub on: bool,
    /// 0-359.
    pub hue: u16,
    /// 0-100.
    pub saturation: u8,
    /// 0-100.
    pub brightness: u8,
    pub effect: String,
    pub speed: u8,
    /// Every part of the device shows this; false while a split keyboard's other half is still
    /// catching up (it can lag seconds). Older apps don't send it: then true.
    #[serde(default = "settled_default")]
    pub settled: bool,
}

fn settled_default() -> bool {
    true
}

/// Changes only what's given.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SetLightingParams {
    pub device: String,
    #[serde(default)]
    pub on: Option<bool>,
    #[serde(default)]
    pub color: Option<Hsb>,
    #[serde(default)]
    pub effect: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Hsb {
    pub hue: u16,
    pub saturation: u8,
    pub brightness: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Behavior {
    pub id: u32,
    pub param1: u32,
    pub param2: u32,
    pub name: String,
    /// Plugins can never invoke these; they need the user's click in Foxglove.
    pub needs_confirmation: bool,
    /// The ZMK behavior as a keymap names it, without the `&`: `rgb_ug`, `tog`, `to`, `sl`,
    /// `bl`, `ext_power`, `caps_word`, `studio_unlock` (API 1.9, #639). Left out when Foxglove
    /// doesn't know it (another kind of device, or an older app).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behavior: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Behaviors {
    pub behaviors: Vec<Behavior>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct InvokeParams {
    pub device: String,
    pub id: u32,
    pub param1: u32,
    pub param2: u32,
}

/// Draws over an info screen (the panel the PC draws) until `ttl_ms` passes (at most 60 000),
/// then it goes back to what Foxglove draws. `ttl_ms` 0 holds it until the plugin replaces it,
/// releases it (`screens.panel_release`) or its connection closes (API 1.3), so a steady screen
/// needs no re-sending (#281). A later override replaces an earlier one. `width` and `height`
/// are the screen's, from `screens.list` (API 1.4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PanelOverrideParams {
    pub device: String,
    pub width: u16,
    pub height: u16,
    /// 1 bit per pixel, rows MSB first, padded to whole bytes, 1 = ink; base64.
    pub bitmap: String,
    pub ttl_ms: u32,
    /// The info screen to draw on, by its `screens.list` id (API 1.4). Absent: the keyboard's
    /// first info screen, as before 1.4.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<u8>,
}

/// One of a device's screens (API 1.4, #560), named by what it is for, never by side.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScreenInfo {
    /// The id `screens.panel_override` takes.
    pub id: u8,
    /// `info` (the panel the PC draws; plugins draw here), `art` (where art plays) or `display`
    /// (one the keyboard's firmware draws itself).
    pub role: String,
    /// What Foxglove calls it: "Info screen", "Art screen", or the board profile's name.
    pub name: String,
    /// As the screen stores its picture.
    pub width: u16,
    pub height: u16,
    /// `1bit`; frames for other formats aren't taken yet.
    pub format: String,
    /// Quarter turns clockwise from upright to how it's stored (an art screen on its side: 1).
    pub rotation: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Screens {
    pub screens: Vec<ScreenInfo>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ArtStatus {
    /// The built-in set shown, by its manifest name when known.
    pub built_in: Option<String>,
    /// The flash slot shown.
    pub slot: Option<u8>,
    /// A pushed (RAM) set is shown.
    pub pushed: bool,
    pub flash_slots: u8,
    /// The piece shown, in the words the tray panel names it (API 1.6, #618).
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArtTarget {
    Random,
    /// A built-in set by its manifest name.
    BuiltIn(String),
    Slot(u8),
    /// An art blob file (NVA1) on this PC.
    File(String),
    /// The keyboard's next piece, as the tray panel's Next › (API 1.6, #618).
    Next,
    /// The piece before, as the tray panel's ‹ (API 1.6, #618).
    Previous,
}

/// Which way round a file's ink is (API 1.8, #666): `auto` finds its background, so the
/// drawing is the ink whichever way round it was drawn; `as_is` sends it as it is; `invert`
/// flips it. The keyboard's dark or light screens then decide how it looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArtPolarity {
    #[default]
    Auto,
    AsIs,
    Invert,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ArtSelectParams {
    pub device: String,
    pub target: ArtTarget,
    /// For a `file`: its polarity, kept for that file as the art picker's choice is (API 1.8,
    /// #666). Left out: the file's choice so far (auto unless one was made).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub polarity: Option<ArtPolarity>,
}

/// Foxglove's profiles and the active one (`None` = the base settings).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Profiles {
    pub names: Vec<String>,
    pub active: Option<String>,
}

/// One keyboard the focus knows (API 1.12, #799): every keyboard Foxglove found this run, a gone
/// one greyed (`connected` false) until the app restarts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FocusKeyboard {
    /// Stable across replugs; what `focus.set` takes.
    pub key: String,
    pub name: String,
    /// `host_link` (Foxglove's own link), `via` (read-only) or `lamp_array` (lights only).
    pub source: String,
    pub connected: bool,
    /// Foxglove can't change its keymap or firmware.
    pub read_only: bool,
    /// Its id in `devices.list`, when the device layer has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

/// The views that may pin their own keyboard (API 1.12): `null` follows the focus.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FocusPins {
    pub overlay: Option<String>,
    pub feed: Option<String>,
}

/// The keyboard Foxglove shows (API 1.12, #799): the focus's key (`null` before any keyboard was
/// found), every keyboard it can be, the pins, and "follow the keyboard I type on".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Focus {
    pub keyboard: Option<String>,
    pub keyboards: Vec<FocusKeyboard>,
    pub pins: FocusPins,
    pub follow_typing: bool,
}

/// A view that may pin a keyboard (API 1.12).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FocusView {
    Overlay,
    Feed,
}

/// Picks the focused keyboard by its key (API 1.12). With `view`, pins that view to `keyboard`
/// instead, or (`keyboard` null) lets it follow the focus again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SetFocusParams {
    #[serde(default)]
    pub keyboard: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<FocusView>,
}

/// Switches profile; `name` null = the base settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ActivateProfileParams {
    pub name: Option<String>,
}

/// Event (needs `key.events`): one key went down or up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct KeyEvent {
    pub device: String,
    pub row: u16,
    pub col: u16,
    pub pressed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Empty {}

/// Event: the user pressed the key bound to one of the plugin's actions (`[[actions]]` in
/// `plugin.toml`); sent only to that plugin (API 1.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ActionInvoked {
    pub action: String,
}

/// Asks to be told when a program's windows open and close (`apps.watch:<exe>`, API 1.3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AppsWatchParams {
    /// The program's file name, such as `obs64.exe`.
    pub exe: String,
}

/// A watched program's visible top-level windows: the answer to `apps.watch` (how many are open
/// now), and the `app.window.appeared` and `app.window.closed` events (how many are open after
/// it). `open` 0 after a close means the app has probably quit (API 1.3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AppWindows {
    pub exe: String,
    pub open: u32,
}

/// A plugin's settings (`[[settings]]` in `plugin.toml`): the answer to `settings.get` and the
/// `settings.changed` event, every setting with its current value (API 1.3).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SettingValues {
    pub values: serde_json::Map<String, serde_json::Value>,
}

/// What the Lights page's Keyboard card shows for the keyboard (API 1.7, #674), from the same
/// view-model the page draws, so a check runs with no window: the effect the keyboard reports,
/// and which colour controls are visible.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LightsPage {
    /// The effect the keyboard reports it shows ("Solid", "Swirl"); none before a report or for
    /// an effect Foxglove doesn't know.
    pub effect: Option<String>,
    /// The caption over the colour row: "Colour", or "Looks like" over the rainbow.
    pub colour_label: String,
    /// The rainbow preview shows in place of the swatches (an effect that makes its own colours).
    pub rainbow: bool,
    pub controls: LightsPageControls,
    /// "The keyboard shows X; Foxglove saved Y. …", when the page shows it.
    pub note: Option<String>,
}

/// Which of the Keyboard card's colour controls are visible (API 1.7, #674).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LightsPageControls {
    /// The colour swatches.
    pub swatches: bool,
    /// The Custom pill.
    pub custom: bool,
    /// The hue and saturation sliders (behind Custom).
    pub hue: bool,
    pub sat: bool,
    pub brightness: bool,
    pub speed: bool,
    /// "Follow the Windows accent colour".
    pub accent: bool,
}

/// What the Scenes page's Presets card lists (API 1.10, #618 batch H), from the same sources the
/// card draws, so a check reads it with no window: the wallpapers' looks (from the installed
/// wallpapers' manifests, #562/#571), the effects' presets and the user's own, in the card's order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScenesPage {
    /// The "Wallpapers" group; empty when no installed wallpaper describes itself (the card
    /// then has no such group).
    pub wallpapers: Vec<ScenesPageWallpaper>,
    /// The "Effects" group's names.
    pub effects: Vec<String>,
    /// The "Yours" group's names.
    pub yours: Vec<String>,
}

/// One row of the Presets card's "Wallpapers" group (API 1.10).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScenesPageWallpaper {
    /// The row's name, as the card shows it.
    pub name: String,
    /// The wallpaper's id, from its manifest.
    pub wallpaper: String,
    /// The row's "On screen" tag: the wallpaper is on a monitor now.
    pub on_screen: bool,
}

/// How a health row stands (API 1.11, #705).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum HealthLevel {
    Ok,
    Warn,
    Fail,
}

/// One line of the Keyboard health view: a feature, how it stands and why (API 1.11, #705).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HealthRow {
    pub subsystem: String,
    pub item: String,
    pub level: HealthLevel,
    pub detail: String,
    /// The row's error code, when it has one (docs/error-codes.toml, API 1.19).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// The keyboard's self-report, read now, and Foxglove's features' rows (API 1.11, #705).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Health {
    pub level: HealthLevel,
    pub rows: Vec<HealthRow>,
    /// What the active error codes say, one line each, where the trouble starts first
    /// (API 1.19). Absent when no code is active.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codes: Vec<String>,
}

/// The tray panel (API 1.6, #618): whether it's open, and where it was last drawn, in screen
/// pixels (left, top, right, bottom).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TrayPanel {
    pub open: bool,
    pub rect: Option<[i32; 4]>,
}

/// Opens or closes the tray panel, as a click on the tray icon does (API 1.6).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SetPanelParams {
    pub open: bool,
}

/// The overlay window as Windows has it (API 1.6, #612, #618). The tray panel draws inside it, so
/// a minimized overlay means a tray click opens nothing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OverlayWindow {
    /// Minimized (IsIconic).
    pub iconic: bool,
    /// Shown (IsWindowVisible).
    pub visible: bool,
    /// The outer rectangle in screen pixels (left, top, right, bottom).
    pub rect: Option<[i32; 4]>,
    /// The display it covers most (`\.\DISPLAY1`), none when it's on no live display.
    pub display: Option<String>,
    /// Shown, not minimized, and on a live display.
    pub on_screen: bool,
}

/// "Show layer overlay" (API 1.13): whether the layer overlay shows at all. Off hides it and
/// keeps its other settings. The Keyboard page's checkbox reads and writes the same setting.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OverlayShown {
    pub on: bool,
}

/// The scene and the keyboard's lights while it runs (API 1.16): what `foxglove-cli scene status`
/// prints. `state` is `none`, `running`, `paused` or `stopping`; `keyboard` is `lit`, `dark`,
/// `off` (the keyboard turned them off), `none` (no keyboard LampArray held) or `unknown`.
/// Times are local `hh:mm`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SceneStatus {
    pub state: String,
    pub scene: Option<String>,
    pub paused_for: Option<String>,
    pub keyboard: String,
    pub off_reason: Option<String>,
    pub dark_since: Option<String>,
    /// When the lights are put back (dark, waiting) or the next try runs (not recovered).
    pub next_try: Option<String>,
    pub putting_back: bool,
    /// Not put back: Repaint now is offered.
    pub failed: bool,
    pub darks: u64,
    pub recovered: u64,
    pub last_recovery: Option<String>,
    pub detail: Option<String>,
}

/// The answer of `scene.repaint` (API 1.16): the scene, and whether the keyboard is lit after.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SceneRepainted {
    pub scene: String,
    pub lit: bool,
}

/// The answer of `scene.stop` (API 1.16): the scene that was stopped, none when nothing ran.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SceneStopped {
    pub scene: Option<String>,
}

/// What `lights.status` answers (API 1.18): the running scene's look and the keyboard's lights in
/// one reply, for agents that check the lamps without a window. No secrets: only states, the look's
/// name, and (Temperature) the reading and the colour the lights were last told to show.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LightsStatus {
    /// `none`, `running`, `paused` or `stopping` (as `scene.status`).
    pub state: String,
    pub scene: Option<String>,
    /// The running look's kind (`temperature`, `scanline` ...), none when no scene runs.
    pub look: Option<String>,
    /// `lit`, `dark`, `off`, `none` or empty (as `scene.status`).
    pub keyboard: String,
    /// Present while the Temperature look runs.
    pub temperature: Option<TemperatureStatus>,
}

/// Temperature's side of `lights.status`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TemperatureStatus {
    /// The sensor group it follows (`gpu`).
    pub source: String,
    /// `ok` (a reading), `waiting`, `missing`, `no-report`, `not-allowed`, `app-off`,
    /// `app-stopped` or `no-hub`.
    pub reading_state: String,
    /// The reading in degrees Celsius, only with `ok`; never 0 for a missing one.
    pub temp_c: Option<f32>,
    /// The colour the lights were last told to show (`#RRGGBB`), none while the fallback shows
    /// or before the first target.
    pub target: Option<String>,
    /// The lights show the fallback look (no reading).
    pub fallback: bool,
}

/// `scene.start` (API 1.18): starts a look as the Scenes page's Start does. `look` is the
/// kind's name (`scanline`, `sweep`, `ripple`, `breathe`, `gradient`, `drift`, `two-tone`,
/// `tide`, `temperature`); `screen-glow` is always refused (only the user starts it, in the app). Unknown
/// names and unknown, out-of-range or inapplicable parameters are refused (code -32602).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneStartParams {
    pub look: String,
    #[serde(default)]
    pub params: Option<SceneStartLook>,
}

/// The look's own parameters; each is optional; one left out keeps what the user saved for that look (Foxglove's default for another look).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneStartLook {
    /// One of Foxglove's own palette names (not a wallpaper's).
    pub palette: Option<String>,
    /// 1 to 10.
    #[schemars(range(min = 1, max = 10))]
    pub speed: Option<u8>,
    /// `down`, `up`, `right` or `left`.
    pub direction: Option<String>,
    /// 20 to 400.
    #[schemars(range(min = 20, max = 400))]
    pub width_mm: Option<u16>,
    /// `#RRGGBB`, for the one-colour looks.
    pub colour: Option<String>,
    /// `night` or `off`.
    pub background: Option<String>,
    /// Temperature: the sensor group (`gpu`, lower case letters, digits, `_` or `-`, up to 24).
    pub source: Option<String>,
    /// Temperature: `palette` or `cool-to-hot`.
    pub colours: Option<String>,
    /// Temperature: the cool end in whole degrees C (20 to 100, multiples of 5).
    #[schemars(range(min = 20, max = 100))]
    pub cool_c: Option<u16>,
    /// Temperature: the hot end in whole degrees C (20 to 100, multiples of 5, at least 10 above `cool_c`).
    #[schemars(range(min = 20, max = 100))]
    pub hot_c: Option<u16>,
}

/// The answer of `scene.start`: the look that was started and the scene's name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SceneStarted {
    pub look: String,
    pub scene: Option<String>,
}

/// Turns "Show layer overlay" on or off (API 1.13), as the Keyboard page's checkbox does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SetOverlayShownParams {
    pub on: bool,
}

/// A split keyboard's "right half's lights follow the left", saved on the keyboard (#617, API 1.5):
/// the answer to `lighting.sync` and `lighting.set_sync`, read back from the keyboard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SyncState {
    pub device: String,
    pub on: bool,
}

/// Turns a split keyboard's lighting sync on or off (API 1.5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SetSyncParams {
    pub device: String,
    pub on: bool,
}

/// One zone of a PC lighting device (a case, a cooler): its id (the board's zone number), its
/// name, and the colour Foxglove last set or saved for it, `#rrggbb` (API 1.5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PcZone {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
}

/// A PC lighting device Foxglove found (not the keyboard). `device` is its stable key
/// (`vvvv:pppp`, plus the serial when it has one); `writable` is false for devices Foxglove
/// can't drive yet (API 1.5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PcDevice {
    pub device: String,
    pub name: String,
    pub writable: bool,
    pub match_keyboard: bool,
    pub zones: Vec<PcZone>,
}

/// The answer to `pc_lighting.list` and `pc_lighting.set_zone` (API 1.5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PcDevices {
    pub devices: Vec<PcDevice>,
    /// The last write's result, as the Lights page's status line shows it.
    pub status: Option<String>,
    /// Apps running now that may put their own colours back on a device (a vendor's lighting
    /// tool), as `<app> on <device>`.
    #[serde(default)]
    pub conflicts: Vec<String>,
}

/// Sets one zone of a PC lighting device, as the Lights page's Apply does: saved as the user's
/// colour, and "Match keyboard" stops (API 1.5). `zone` is the zone's id or its name;
/// `color` is `#rrggbb`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SetZoneParams {
    pub device: String,
    pub zone: String,
    pub color: String,
}

/// Mutes or unmutes the default communications microphone (#237, API 1.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SetMuteParams {
    pub muted: bool,
}

/// How much a lease matters against others on the same lights (#236).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum LeasePriority {
    /// Ambient light (a colour sync).
    Low,
    #[default]
    Normal,
    /// Alerts (the microphone is muted).
    High,
}

/// Holds a device's lights at a colour until released (#236, API 1.2). The highest-priority
/// lease shows, the newest among equals; when the last one ends the lights go back as they were.
/// A plugin's leases end with its connection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LeaseParams {
    pub device: String,
    pub color: Hsb,
    /// The effect while leased; the static colour (`"0"`) if absent.
    #[serde(default)]
    pub effect: Option<String>,
    #[serde(default)]
    pub priority: LeasePriority,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Lease {
    pub lease: u64,
}

/// Changes a held lease's colour (and effect) in place, for a stream of colours (a colour sync)
/// without taking a new lease each time (API 1.3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LeaseUpdate {
    pub lease: u64,
    pub color: Hsb,
    #[serde(default)]
    pub effect: Option<String>,
}

/// Holds Wallpaper Engine paused until released (#1120, API 1.15). The first lease pauses it; play
/// goes out only when the last one ends, and never over the user's own pause or with a
/// full-screen program in front. Leases end with the connection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WallpaperPauseParams {
    /// Why, at most 64 characters (shown as the fact `wallpaper_engine.paused_by`).
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WallpaperPaused {
    /// The lease's id (#1120): a string of at most 128 bytes that the hub's lease rules
    /// (contract section 8.5, v1.14) can route; give it back as it is.
    pub lease: String,
    /// `false`: Wallpaper Engine was paused already (the user's pause), so this lease will not
    /// play it.
    pub paused: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WallpaperReleaseParams {
    /// The id `wallpaper-engine.pause` answered.
    pub lease: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WallpaperReleased {
    /// `play` was sent.
    pub played: bool,
    /// Why not: `user-paused`, `fullscreen` or `held` (other leases remain).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WallpaperStatus {
    pub running: bool,
    /// Always `"foxglove"`: the app sends every Wallpaper Engine command.
    pub owner: String,
    pub leases: u32,
    pub paused_by_lease: bool,
}

/// One of the plugin's own secrets (#213, API 1.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SecretName {
    /// 1-64 of a-z, 0-9, - _ .
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SecretValue {
    /// `null` when it isn't set.
    pub value: Option<String>,
}

/// Saves a secret (`null` removes it); at most 2048 bytes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SetSecretParams {
    pub name: String,
    pub value: Option<String>,
}

/// The kind of connection `net.open` makes (API 1.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum NetKind {
    /// A TCP connection to `host`:`port`; needs a `net.connect` permission covering it.
    Tcp,
    /// Datagrams sent to 127.0.0.1:`port`; needs `net.listen:udp:127.0.0.1:<port>`.
    Udp,
    /// Accepts TCP connections on 127.0.0.1:`port` (API 1.3); needs
    /// `net.listen:tcp:127.0.0.1:<port>`. Each connection arrives as `net.accepted` with its own
    /// stream, then `net.data` and `net.closed` like any other; closing the listener's stream
    /// stops accepting.
    #[serde(rename = "tcp-listen")]
    TcpListen,
}

/// Opens a connection through Foxglove: the plugin stays sandboxed and only reaches what its
/// permissions name (API 1.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NetOpenParams {
    pub kind: NetKind,
    /// For `udp`, only `127.0.0.1`.
    pub host: String,
    pub port: u16,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NetStream {
    pub stream: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NetSendParams {
    pub stream: u64,
    /// Bytes, base64.
    pub data: String,
}

/// Event: bytes arrived on a stream (base64); `from` is the sender for `udp`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NetData {
    pub stream: u64,
    pub data: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

/// Event: a listener (`tcp-listen`) accepted a connection, which is the new `stream` (API 1.3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NetAccepted {
    pub listener: u64,
    pub stream: u64,
    /// The other side's address (always on this PC).
    pub from: String,
}

/// Event: a stream ended (the other side closed it, or an error).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NetClosed {
    pub stream: u64,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Client → app, answered.
    Call,
    /// App → client, unanswered.
    Event,
}

/// One row of the API: name, direction, the permission it needs (as written in a manifest;
/// `facts.*` methods are checked per key instead), and its schemas.
pub struct Method {
    pub name: &'static str,
    pub kind: Kind,
    pub permission: Option<&'static str>,
    pub params: fn() -> Value,
    pub result: Option<fn() -> Value>,
}

macro_rules! schema {
    ($t:ty) => {
        || serde_json::to_value(schema_for!($t)).unwrap()
    };
}

pub const METHODS: &[Method] = &[
    Method {
        name: "initialize",
        kind: Kind::Call,
        permission: None,
        params: schema!(InitializeParams),
        result: Some(schema!(InitializeResult)),
    },
    Method {
        name: "ping",
        kind: Kind::Call,
        permission: None,
        params: schema!(Empty),
        result: Some(schema!(Empty)),
    },
    Method {
        name: "facts.get",
        kind: Kind::Call,
        permission: None,
        params: schema!(KeyParams),
        result: Some(schema!(FactResult)),
    },
    Method {
        name: "facts.list",
        kind: Kind::Call,
        permission: None,
        params: schema!(SubscribeParams),
        result: Some(schema!(FactList)),
    },
    Method {
        name: "facts.set",
        kind: Kind::Call,
        permission: None,
        params: schema!(SetFactParams),
        result: Some(schema!(Empty)),
    },
    Method {
        name: "facts.subscribe",
        kind: Kind::Call,
        permission: None,
        params: schema!(SubscribeParams),
        result: Some(schema!(Subscription)),
    },
    Method {
        name: "facts.unsubscribe",
        kind: Kind::Call,
        permission: None,
        params: schema!(Subscription),
        result: Some(schema!(Empty)),
    },
    Method {
        name: "facts.changed",
        kind: Kind::Event,
        permission: None,
        params: schema!(FactChanged),
        result: None,
    },
    Method {
        name: "devices.list",
        kind: Kind::Call,
        permission: Some("devices.read"),
        params: schema!(Empty),
        result: Some(schema!(Devices)),
    },
    Method {
        name: "devices.changed",
        kind: Kind::Event,
        permission: Some("devices.read"),
        params: schema!(Devices),
        result: None,
    },
    Method {
        name: "lighting.state",
        kind: Kind::Call,
        permission: Some("devices.read"),
        params: schema!(DeviceParams),
        result: Some(schema!(LightingState)),
    },
    Method {
        name: "lighting.set",
        kind: Kind::Call,
        permission: Some("lighting.write"),
        params: schema!(SetLightingParams),
        result: Some(schema!(Empty)),
    },
    Method {
        name: "behaviors.list",
        kind: Kind::Call,
        permission: Some("devices.read"),
        params: schema!(DeviceParams),
        result: Some(schema!(Behaviors)),
    },
    Method {
        name: "behaviors.invoke",
        kind: Kind::Call,
        permission: Some("behaviors.invoke"),
        params: schema!(InvokeParams),
        result: Some(schema!(Empty)),
    },
    // A device's screens by role, id and size (API 1.4, #560).
    Method {
        name: "screens.list",
        kind: Kind::Call,
        permission: Some("devices.read"),
        params: schema!(DeviceParams),
        result: Some(schema!(Screens)),
    },
    Method {
        name: "screens.panel_override",
        kind: Kind::Call,
        permission: Some("screens.write"),
        params: schema!(PanelOverrideParams),
        result: Some(schema!(Empty)),
    },
    // Gives the panel back after a held override (API 1.3).
    Method {
        name: "screens.panel_release",
        kind: Kind::Call,
        permission: Some("screens.write"),
        params: schema!(DeviceParams),
        result: Some(schema!(Empty)),
    },
    // The Info screen names for the two calls above (API 1.14, Hideout H1.4 #922): same params,
    // result and permission. The `panel_*` names stay, deprecated.
    Method {
        name: "screens.info_override",
        kind: Kind::Call,
        permission: Some("screens.write"),
        params: schema!(PanelOverrideParams),
        result: Some(schema!(Empty)),
    },
    Method {
        name: "screens.info_release",
        kind: Kind::Call,
        permission: Some("screens.write"),
        params: schema!(DeviceParams),
        result: Some(schema!(Empty)),
    },
    Method {
        name: "art.status",
        kind: Kind::Call,
        permission: Some("devices.read"),
        params: schema!(DeviceParams),
        result: Some(schema!(ArtStatus)),
    },
    Method {
        name: "art.select",
        kind: Kind::Call,
        permission: Some("art.write"),
        params: schema!(ArtSelectParams),
        result: Some(schema!(ArtStatus)),
    },
    Method {
        name: "profiles.list",
        kind: Kind::Call,
        permission: None,
        params: schema!(Empty),
        result: Some(schema!(Profiles)),
    },
    Method {
        name: "profiles.activate",
        kind: Kind::Call,
        permission: Some("profiles.write"),
        params: schema!(ActivateProfileParams),
        result: Some(schema!(Profiles)),
    },
    // The focused keyboard (#799, API 1.12).
    Method {
        name: "focus.get",
        kind: Kind::Call,
        permission: Some("devices.read"),
        params: schema!(Empty),
        result: Some(schema!(Focus)),
    },
    Method {
        name: "focus.set",
        kind: Kind::Call,
        permission: Some("focus.write"),
        params: schema!(SetFocusParams),
        result: Some(schema!(Focus)),
    },
    Method {
        name: "key.event",
        kind: Kind::Event,
        permission: Some("key.events"),
        params: schema!(KeyEvent),
        result: None,
    },
    // Checked against the scoped net permissions by the host (API 1.2).
    Method {
        name: "net.open",
        kind: Kind::Call,
        permission: None,
        params: schema!(NetOpenParams),
        result: Some(schema!(NetStream)),
    },
    Method {
        name: "net.send",
        kind: Kind::Call,
        permission: None,
        params: schema!(NetSendParams),
        result: Some(schema!(Empty)),
    },
    Method {
        name: "net.close",
        kind: Kind::Call,
        permission: None,
        params: schema!(NetStream),
        result: Some(schema!(Empty)),
    },
    Method {
        name: "net.data",
        kind: Kind::Event,
        permission: None,
        params: schema!(NetData),
        result: None,
    },
    Method {
        name: "net.closed",
        kind: Kind::Event,
        permission: None,
        params: schema!(NetClosed),
        result: None,
    },
    Method {
        name: "net.accepted",
        kind: Kind::Event,
        permission: None,
        params: schema!(NetAccepted),
        result: None,
    },
    // The microphone, through Foxglove (#237); its state is the `mic.*` facts.
    Method {
        name: "audio.inputs.set_mute",
        kind: Kind::Call,
        permission: Some("audio.inputs.mute"),
        params: schema!(SetMuteParams),
        result: Some(schema!(Empty)),
    },
    // A split keyboard's lighting sync, read back from the keyboard (#617, API 1.5).
    Method {
        name: "lighting.sync",
        kind: Kind::Call,
        permission: Some("devices.read"),
        params: schema!(DeviceParams),
        result: Some(schema!(SyncState)),
    },
    Method {
        name: "lighting.set_sync",
        kind: Kind::Call,
        permission: Some("lighting.write"),
        params: schema!(SetSyncParams),
        result: Some(schema!(SyncState)),
    },
    // PC lighting devices (cases, coolers) and their zones (#617, API 1.5).
    Method {
        name: "pc_lighting.list",
        kind: Kind::Call,
        permission: Some("devices.read"),
        params: schema!(Empty),
        result: Some(schema!(PcDevices)),
    },
    Method {
        name: "pc_lighting.set_zone",
        kind: Kind::Call,
        permission: Some("lighting.write"),
        params: schema!(SetZoneParams),
        result: Some(schema!(PcDevices)),
    },
    // The keyboard's self-report and the features' health rows (#705, API 1.11).
    Method {
        name: "health.read",
        kind: Kind::Call,
        permission: Some("devices.read"),
        params: schema!(DeviceParams),
        result: Some(schema!(Health)),
    },
    // What the Lights page shows, for window-free checks (#674, API 1.7).
    Method {
        name: "lights.page",
        kind: Kind::Call,
        permission: Some("devices.read"),
        params: schema!(DeviceParams),
        result: Some(schema!(LightsPage)),
    },
    // What the Scenes page's Presets card lists, for window-free checks (#618 batch H, API 1.10).
    Method {
        name: "scenes.page",
        kind: Kind::Call,
        permission: Some("devices.read"),
        params: schema!(Empty),
        result: Some(schema!(ScenesPage)),
    },
    // The tray panel and the overlay window, as a sitting uses them (#618, API 1.6).
    Method {
        name: "tray.panel",
        kind: Kind::Call,
        permission: Some("devices.read"),
        params: schema!(Empty),
        result: Some(schema!(TrayPanel)),
    },
    Method {
        name: "tray.set_panel",
        kind: Kind::Call,
        permission: Some("app.windows"),
        params: schema!(SetPanelParams),
        result: Some(schema!(TrayPanel)),
    },
    Method {
        name: "overlay.window",
        kind: Kind::Call,
        permission: Some("devices.read"),
        params: schema!(Empty),
        result: Some(schema!(OverlayWindow)),
    },
    Method {
        name: "overlay.restore",
        kind: Kind::Call,
        permission: Some("app.windows"),
        params: schema!(Empty),
        result: Some(schema!(OverlayWindow)),
    },
    // "Show layer overlay", the Keyboard page's checkbox (API 1.13).
    Method {
        name: "overlay.shown",
        kind: Kind::Call,
        permission: Some("devices.read"),
        params: schema!(Empty),
        result: Some(schema!(OverlayShown)),
    },
    Method {
        name: "overlay.set_shown",
        kind: Kind::Call,
        permission: Some("app.windows"),
        params: schema!(SetOverlayShownParams),
        result: Some(schema!(OverlayShown)),
    },
    // The running scene and the keyboard's lights; repaint and stop it (API 1.16).
    Method {
        name: "scene.status",
        kind: Kind::Call,
        permission: Some("devices.read"),
        params: schema!(Empty),
        result: Some(schema!(SceneStatus)),
    },
    Method {
        name: "scene.repaint",
        kind: Kind::Call,
        permission: Some("lighting.write"),
        params: schema!(Empty),
        result: Some(schema!(SceneRepainted)),
    },
    Method {
        name: "scene.stop",
        kind: Kind::Call,
        permission: Some("lighting.write"),
        params: schema!(Empty),
        result: Some(schema!(SceneStopped)),
    },
    // Window-free readback and start of the lights (API 1.18, #1377).
    Method {
        name: "lights.status",
        kind: Kind::Call,
        permission: Some("devices.read"),
        params: schema!(Empty),
        result: Some(schema!(LightsStatus)),
    },
    Method {
        name: "scene.start",
        kind: Kind::Call,
        permission: Some("lighting.write"),
        params: schema!(SceneStartParams),
        result: Some(schema!(SceneStarted)),
    },
    // The hub asks a standalone copy to quit cleanly so it can start the app inside Hideout (API
    // 1.17, first-run FR5). Only a verified hideout.exe on the other end of the pipe is obeyed.
    Method {
        name: "app.hand_over",
        kind: Kind::Call,
        permission: Some("app.windows"),
        params: schema!(Empty),
        result: Some(schema!(Empty)),
    },
    // Hold and give back the lights (#236).
    Method {
        name: "lighting.lease",
        kind: Kind::Call,
        permission: Some("lighting.write"),
        params: schema!(LeaseParams),
        result: Some(schema!(Lease)),
    },
    Method {
        name: "lighting.release",
        kind: Kind::Call,
        permission: Some("lighting.write"),
        params: schema!(Lease),
        result: Some(schema!(Empty)),
    },
    Method {
        name: "lighting.update",
        kind: Kind::Call,
        permission: Some("lighting.write"),
        params: schema!(LeaseUpdate),
        result: Some(schema!(Empty)),
    },
    // One owner for Wallpaper Engine's pause (#1120, API 1.15).
    Method {
        name: "wallpaper-engine.pause",
        kind: Kind::Call,
        permission: Some("wallpaper.control"),
        params: schema!(WallpaperPauseParams),
        result: Some(schema!(WallpaperPaused)),
    },
    Method {
        name: "wallpaper-engine.release",
        kind: Kind::Call,
        permission: Some("wallpaper.control"),
        params: schema!(WallpaperReleaseParams),
        result: Some(schema!(WallpaperReleased)),
    },
    Method {
        name: "wallpaper-engine.status",
        kind: Kind::Call,
        permission: Some("wallpaper.control"),
        params: schema!(Empty),
        result: Some(schema!(WallpaperStatus)),
    },
    // A plugin's own secrets; outside tools get none (#213).
    Method {
        name: "secrets.get",
        kind: Kind::Call,
        permission: Some("secrets"),
        params: schema!(SecretName),
        result: Some(schema!(SecretValue)),
    },
    Method {
        name: "secrets.set",
        kind: Kind::Call,
        permission: Some("secrets"),
        params: schema!(SetSecretParams),
        result: Some(schema!(Empty)),
    },
    // Sent to one plugin when the key bound to its action is pressed (#212).
    Method {
        name: "action.invoked",
        kind: Kind::Event,
        permission: None,
        params: schema!(ActionInvoked),
        result: None,
    },
    // A plugin's own settings (#69): no permission, plugins only (API 1.3).
    Method {
        name: "settings.get",
        kind: Kind::Call,
        permission: None,
        params: schema!(Empty),
        result: Some(schema!(SettingValues)),
    },
    Method {
        name: "settings.changed",
        kind: Kind::Event,
        permission: None,
        params: schema!(SettingValues),
        result: None,
    },
    // Waiting for an app's windows instead of polling for it (#277); checked against the
    // scoped apps.watch permissions by the host (API 1.3).
    Method {
        name: "apps.watch",
        kind: Kind::Call,
        permission: None,
        params: schema!(AppsWatchParams),
        result: Some(schema!(AppWindows)),
    },
    Method {
        name: "app.window.appeared",
        kind: Kind::Event,
        permission: None,
        params: schema!(AppWindows),
        result: None,
    },
    Method {
        name: "app.window.closed",
        kind: Kind::Event,
        permission: None,
        params: schema!(AppWindows),
        result: None,
    },
];

pub fn find(name: &str) -> Option<&'static Method> {
    METHODS.iter().find(|m| m.name == name)
}

pub(crate) fn schema() -> Value {
    let rows: serde_json::Map<String, Value> = METHODS
        .iter()
        .map(|m| {
            let mut row = json!({
                "kind": match m.kind { Kind::Call => "call", Kind::Event => "event" },
                "params": (m.params)(),
            });
            if let Some(p) = m.permission {
                row["permission"] = json!(p);
            }
            if let Some(r) = m.result {
                row["result"] = r();
            }
            (m.name.to_string(), row)
        })
        .collect();
    json!({
        "api": crate::API_VERSION.to_string(),
        "transport": "JSON-RPC 2.0, one message per line",
        "methods": rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_consistent() {
        let mut names: Vec<_> = METHODS.iter().map(|m| m.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), METHODS.len(), "duplicate method names");
        for m in METHODS {
            if let Some(p) = m.permission {
                assert!(
                    Permission::try_from(p.to_string()).is_ok(),
                    "{}: bad permission {p}",
                    m.name
                );
            }
            assert_eq!(
                m.kind == Kind::Event,
                m.result.is_none(),
                "{}: events have no result",
                m.name
            );
        }
    }

    #[test]
    fn facts_carry_bytes_as_base64() {
        assert_eq!(serde_json::to_value(Fact::Int(3)).unwrap(), json!(3));
        let b: Fact = serde_json::from_value(json!({"base64": "AAE="})).unwrap();
        assert_eq!(
            b,
            Fact::Bytes {
                base64: "AAE=".into()
            }
        );
        let t: ArtTarget = serde_json::from_value(json!({"built_in": "ZMK_1"})).unwrap();
        assert_eq!(t, ArtTarget::BuiltIn("ZMK_1".into()));
        assert_eq!(
            serde_json::to_value(ArtTarget::Random).unwrap(),
            json!("random")
        );
    }
}
