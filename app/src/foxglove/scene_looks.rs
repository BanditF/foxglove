//! What the Scenes page (#487) chooses: a [`Look`] (one of the six effects and its colour or
//! palette, speed, direction and width) and the presets that name looks. Pure and saved:
//! - the chosen look in the store's `[scenes]` section, which a profile overrides (it is in
//!   `store::PROFILED`), so each profile keeps its own scene;
//! - the user's saved presets in `[scene_presets]`, the same in every profile.
//!
//! The built-in presets are [`built_in`]: first the looks of the wallpapers on this PC that
//! describe themselves to Foxglove (#562, [`wallpaper_presets`]), then one per effect. Nothing
//! about any wallpaper is built in: their looks, palettes and right-screen art come from each
//! wallpaper's `foxglove.json` (`wallpaper_manifest`, docs/wallpaper-manifest.md), gathered into
//! [`scenes`]. With none, only the effects show. Each look works with no wallpaper and no other
//! app: a look is only an effect and its colours. With Wallpaper Engine showing that wallpaper,
//! the scene's clock reaches it through wallpaper sync (#493) when the scene starts or its look
//! changes.
//!
//! The [`WALLPAPER`] palette (#40) follows whichever wallpaper is on screen: its manifest's
//! palette, else the colours of its picture (`wallpaper_image`). The wallpaper service sets it on
//! its change pass ([`set_wallpaper_palette`]); it reads the picture only once someone used the
//! palette, and a running scene with it takes the new colours (`scenes_ui`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use serde::{Deserialize, Serialize};

use foxglove_scene::{DeviceKind, Effect, Point, Rgb, RoomMap};

use super::art_cycle::Item;
use super::palette_file;

/// The store section with the chosen look (profiled).
pub const SECTION: &str = "scenes";
/// The store section with the user's saved presets (not profiled).
pub const SAVED_SECTION: &str = "scene_presets";

/// The six effects, as the page names them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    #[default]
    Scanline,
    Sweep,
    Ripple,
    Breathe,
    Gradient,
    /// A drifting noise field (the crate's `Noise`).
    Drift,
    /// The palette's two accents breathing in turn (the crate's `Tones`, #871).
    TwoTone,
    /// A slow wave of the palette's second accent (the crate's `Tide`, the bold tier, #871).
    Tide,
    /// The screens' edge colours (the crate's `Screen`, #496): reads the screen, so it needs
    /// the user's yes (`screen_glow`).
    ScreenGlow,
    /// A colour from a temperature reading ([`super::temperature`]): reads a
    /// sensor through the hub, so it needs the PC sensors app. The Scenes page offers it
    /// (slice 3); its lights are [`super::temperature_out`] (slice 4).
    Temperature,
    /// Brightness from how loud the PC is playing ([`super::sound`]): reads the output
    /// device's level, never the microphone. Its card is [`super::sound_card`], its lights
    /// [`super::sound_out`].
    Sound,
}

impl Kind {
    pub const ALL: [Kind; 11] = [
        Kind::Scanline,
        Kind::Sweep,
        Kind::Ripple,
        Kind::Breathe,
        Kind::Gradient,
        Kind::Drift,
        Kind::TwoTone,
        Kind::Tide,
        Kind::ScreenGlow,
        Kind::Temperature,
        Kind::Sound,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Scanline => "Scanline",
            Kind::Sweep => "Sweep",
            Kind::Ripple => "Ripple",
            Kind::Breathe => "Breathe",
            Kind::Gradient => "Gradient",
            Kind::Drift => "Drift",
            Kind::TwoTone => "Two-tone",
            // Tide is also a palette and a wallpaper: the effect says so (docs/palette.md).
            Kind::Tide => "Tide effect",
            Kind::ScreenGlow => super::screen_glow::NAME,
            Kind::Temperature => super::temperature::NAME,
            Kind::Sound => super::sound::NAME,
        }
    }

    /// One line on what it does, for the effect pills' hover.
    pub fn hint(self) -> &'static str {
        match self {
            Kind::Scanline => "A band of colour crosses the room",
            Kind::Sweep => "A palette scrolls across the room",
            Kind::Ripple => "Rings of colour grow from the keyboard",
            Kind::Breathe => "Every light fades in and out together",
            Kind::Gradient => "A still palette across the room",
            Kind::Drift => "Soft patches of a palette drift through the room",
            Kind::Tide => {
                "A slow wave of the palette's second accent rolls in from the outer keys and back, 12 s a loop; each key changes colour only at a soft dip"
            }
            Kind::TwoTone => {
                "The palette's two accents breathe in turn, once every 8 s: the thumbs against \
                 the letters on a per-key board, the whole board elsewhere"
            }
            Kind::ScreenGlow => super::screen_glow::DESCRIPTION,
            Kind::Temperature => super::temperature::DESCRIPTION,
            Kind::Sound => super::sound::DESCRIPTION,
        }
    }

    /// Takes one colour (and a background); the others take a palette.
    pub fn uses_colour(self) -> bool {
        matches!(self, Kind::Scanline | Kind::Ripple | Kind::Breathe)
    }

    pub fn uses_speed(self) -> bool {
        // Two-tone keeps the palette rule's 8 s loop (docs/palette.md).
        !matches!(
            self,
            Kind::Gradient
                | Kind::TwoTone
                | Kind::Tide
                | Kind::ScreenGlow
                | Kind::Temperature
                | Kind::Sound
        )
    }

    /// Takes a palette (the others take a colour, or, Screen glow, nothing at all).
    pub fn uses_palette(self) -> bool {
        // Temperature takes a palette too, as its Palette colours (`temp_colours`).
        !self.uses_colour() && self != Kind::ScreenGlow
    }

    /// Reads the screen: Screen glow (#496).
    pub fn reads_screen(self) -> bool {
        self == Kind::ScreenGlow
    }

    /// Reads a temperature from the hub's sensors: Temperature.
    pub fn reads_temperature(self) -> bool {
        self == Kind::Temperature
    }

    /// Reads how loud the PC is playing: Sound.
    pub fn reads_sound(self) -> bool {
        self == Kind::Sound
    }

    pub fn uses_direction(self) -> bool {
        matches!(self, Kind::Scanline | Kind::Sweep | Kind::Gradient)
    }

    pub fn uses_width(self) -> bool {
        matches!(self, Kind::Scanline | Kind::Ripple | Kind::Drift)
    }

    /// What the width slider is called for this effect.
    pub fn width_label(self) -> &'static str {
        if self == Kind::Drift {
            "Size"
        } else {
            "Width"
        }
    }
}

/// Which way a scanline, sweep or gradient runs, as the user sees the room.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// Top to bottom: from the monitors down to the keys.
    #[default]
    Down,
    Up,
    Right,
    Left,
}

impl Direction {
    pub const ALL: [Direction; 4] = [
        Direction::Down,
        Direction::Up,
        Direction::Right,
        Direction::Left,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Direction::Down => "Down",
            Direction::Up => "Up",
            Direction::Right => "Right",
            Direction::Left => "Left",
        }
    }

    /// The crate's angle: 0 runs left to right, 90 top to bottom.
    pub fn angle_deg(self) -> f32 {
        match self {
            Direction::Right => 0.0,
            Direction::Down => 90.0,
            Direction::Left => 180.0,
            Direction::Up => 270.0,
        }
    }
}

/// What a one-colour effect shows away from its colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Background {
    /// A dim blue, so the room never goes fully dark.
    #[default]
    Night,
    Off,
}

impl Background {
    pub const ALL: [Background; 2] = [Background::Night, Background::Off];

    pub fn label(self) -> &'static str {
        match self {
            Background::Night => "Night",
            Background::Off => "Off",
        }
    }

    pub fn rgb(self) -> Rgb {
        match self {
            // The bundled palette's `base` (docs/palette.md).
            Background::Night => palette_file::bandit().roles.base,
            Background::Off => Rgb::BLACK,
        }
    }
}

/// A named palette: (name, stops in sRGB).
pub type Stops = (&'static str, Vec<[u8; 3]>);

/// The palettes, by name. Bandit's stops are the bundled palette file's
/// (`resources/palettes/bandit.json`, docs/palette.md), then the bundled harmony palettes'
/// (`bandit-*.json`, #871), then Foxglove's other built-in ones.
pub static PALETTES: LazyLock<Vec<Stops>> = LazyLock::new(|| {
    let files = palette_file::bundled()
        .iter()
        .map(|p| (p.name.as_str(), p.stops.iter().map(|c| c.0).collect()));
    files
        .chain([
            (
                "Forest",
                vec![[0x5f, 0xc4, 0x8e], [0x1c, 0x4a, 0x33], [0xf0, 0xd2, 0x3c]],
            ),
            (
                "Steel",
                vec![[0x7f, 0xb0, 0xe0], [0x14, 0x22, 0x3c], [0xe6, 0xe6, 0xe6]],
            ),
            (
                "Ember",
                vec![[0xff, 0x5f, 0x3c], [0xf0, 0xd2, 0x3c], [0x5a, 0x10, 0x08]],
            ),
            (
                "Spectrum",
                vec![
                    [255, 40, 40],
                    [255, 220, 40],
                    [40, 220, 80],
                    [40, 200, 255],
                    [80, 60, 255],
                    [230, 40, 220],
                ],
            ),
        ])
        .collect()
});

/// The palette that follows the wallpaper on screen (#40): its manifest's palette, else its
/// picture's colours (`wallpaper_image::stops`). Offered after [`PALETTES`].
pub const WALLPAPER: &str = "Wallpaper";

/// What the [`WALLPAPER`] palette's pill says: it is a palette taken from the wallpaper, not a
/// wallpaper (docs/palette.md, "Glossary"). The saved name stays [`WALLPAPER`].
pub const WALLPAPER_LABEL: &str = "From wallpaper";

/// The hover of the [`WALLPAPER`] palette's pill.
pub const WALLPAPER_HINT: &str = "The colours of the wallpaper on screen: its Foxglove palette \
    (foxglove.json), else its picture's. A grey picture gives Bandit.";

/// Whether `name` is one of Foxglove's own palettes ([`PALETTES`] or [`WALLPAPER`]), so a
/// wallpaper's palette of that name is renamed.
pub fn is_foxglove_palette(name: &str) -> bool {
    name == WALLPAPER || PALETTES.iter().any(|(n, _)| *n == name)
}

/// What the wallpaper service last found for the [`WALLPAPER`] palette.
#[derive(Clone, Debug, PartialEq)]
pub enum OnScreen {
    /// Not looked at: nobody has asked for the palette yet, and the wallpaper on screen has no
    /// manifest palette.
    Unread,
    /// The wallpaper's colours, or `None` when it has none (a grey picture, no picture).
    Known(Option<Vec<Rgb>>),
}

static ON_SCREEN: Mutex<Option<OnScreen>> = Mutex::new(None);
/// Someone used the [`WALLPAPER`] palette, so the wallpaper service reads the picture on each
/// wallpaper change from now on.
static WANTED: AtomicBool = AtomicBool::new(false);

#[cfg(not(test))]
fn first_on_screen() -> OnScreen {
    OnScreen::Unread
}

/// Under test, a sunset picture's colours, so the previews show the palette.
#[cfg(test)]
fn first_on_screen() -> OnScreen {
    OnScreen::Known(Some(tests::sunset()))
}

fn on_screen() -> OnScreen {
    ON_SCREEN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(first_on_screen)
        .clone()
}

/// The wallpaper service's find for the [`WALLPAPER`] palette; true when it differs from before.
pub fn set_wallpaper_palette(found: OnScreen) -> bool {
    let mut g = ON_SCREEN.lock().unwrap_or_else(|e| e.into_inner());
    let before = g.get_or_insert_with(first_on_screen);
    if *before == found {
        return false;
    }
    *before = found;
    true
}

/// Whether the wallpaper service should read the picture on screen for the [`WALLPAPER`]
/// palette: someone used it.
pub fn wallpaper_palette_wanted() -> bool {
    WANTED.load(Ordering::Relaxed)
}

/// The [`WALLPAPER`] palette's stops now, if the wallpaper on screen gave any. The first use asks
/// the wallpaper service for one pass (an event, not a poll); until it answers, `None`.
pub fn wallpaper_palette() -> Option<Vec<Rgb>> {
    if !WANTED.swap(true, Ordering::Relaxed) {
        super::wallpaper::recheck_palette();
    }
    match on_screen() {
        OnScreen::Known(stops) => stops,
        OnScreen::Unread => None,
    }
}

/// A palette's stops: one of [`PALETTES`], the [`WALLPAPER`] palette, or a wallpaper's (its
/// manifest). An unknown name (a wallpaper since removed, or not gathered yet), and the
/// [`WALLPAPER`] palette without colours, show as the first.
pub fn palette(name: &str) -> Vec<Rgb> {
    if let Some((_, stops)) = PALETTES.iter().find(|(n, _)| *n == name) {
        return stops.iter().map(|c| Rgb(*c)).collect();
    }
    if name == WALLPAPER {
        if let Some(stops) = wallpaper_palette() {
            return stops;
        }
        return PALETTES[0].1.iter().map(|c| Rgb(*c)).collect();
    }
    if let Some(p) = scenes().palettes.iter().find(|p| p.name == name) {
        return p.stops.clone();
    }
    PALETTES[0].1.iter().map(|c| Rgb(*c)).collect()
}

/// Two-tone's loop (docs/palette.md: slow, 8 s) and the least its tones fall to (35 %).
pub const TWO_TONE_MS: u32 = 8_000;
pub const TWO_TONE_FLOOR: f32 = 0.35;
/// Tide's loop, the dip a key swaps colour at, and how long from full to the swap
/// (docs/palette.md, "Bold tier": 12 s, 40 %, at least 2 s).
pub const TIDE_MS: u32 = 12_000;
pub const TIDE_FLOOR: f32 = 0.4;
pub const TIDE_DIP_MS: u32 = 2_000;

/// The colours a Two-tone look breathes: a harmony palette's accent, second and third accents;
/// any other palette's first two stops.
pub fn tone_colours(palette_name: &str) -> Vec<Rgb> {
    if let Some(p) = palette_file::by_name(palette_name).filter(|p| p.roles.is_harmony()) {
        let r = p.roles;
        return vec![r.accent, r.second(), r.third()];
    }
    let stops = palette(palette_name);
    stops.into_iter().take(2).collect()
}

/// The slow sweep's speed for a palette (docs/palette.md): a harmony palette's at speed 1
/// (12 s a turn), a bold one's at speed 2 (9 s).
pub fn slow_sweep_speed(palette_name: &str) -> u8 {
    match palette_file::by_name(palette_name).map(|p| p.tier) {
        Some(palette_file::Tier::Bold) => 2,
        _ => 1,
    }
}

/// A palette's slow sweep: its stops left to right across the split, at
/// [`slow_sweep_speed`].
pub fn slow_sweep(palette_name: &str) -> Look {
    Look {
        kind: Kind::Sweep,
        palette: palette_name.into(),
        speed: slow_sweep_speed(palette_name),
        direction: Direction::Right,
        ..Look::default()
    }
}

/// The colour of a key-press ripple over a look (#489): a harmony palette's second accent for
/// the looks that take a palette (accent ripples, #871); `None` keeps the effect's own colour.
pub fn ripple_colour(look: &Look) -> Option<Rgb> {
    if look.kind.uses_colour() {
        return None;
    }
    palette_file::by_name(&look.palette)?.roles.accent2
}

/// Speed 1 (slowest) to 10: one cycle's length, in milliseconds. Speed 5 is the demo's 4 s.
const PERIODS: [u32; 10] = [
    12_000, 9_000, 7_000, 5_500, 4_000, 3_000, 2_200, 1_600, 1_200, 1_000,
];

pub const SPEEDS: std::ops::RangeInclusive<u8> = 1..=10;
/// The width (and Drift's size), in millimetres.
pub const WIDTHS: std::ops::RangeInclusive<u16> = 20..=400;

pub fn period_ms(speed: u8) -> u32 {
    PERIODS[usize::from(speed.clamp(1, 10) - 1)]
}

/// One look: an effect and every parameter the page offers. Parameters the effect doesn't use
/// are kept, so switching effects and back keeps them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub kind: Kind,
    pub colour: [u8; 3],
    pub background: Background,
    pub palette: String,
    pub speed: u8,
    pub direction: Direction,
    pub width_mm: u16,
    /// Screen glow's smoothing (#496); `None` until the user picks one: Even, or Calm when
    /// Windows' animation effects are off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub smoothing: Option<foxglove_scene::Smoothing>,
    /// Temperature's source: the sensor group it follows (`gpu`, the facts
    /// `sensor.gpu.temp_c` and `sensor.gpu.state`). Data, so a processor reading needs no code.
    #[serde(skip_serializing_if = "temp_source_is_default")]
    pub temp_source: String,
    /// Temperature's colours: the palette's, or the fixed Cool to hot ramp.
    #[serde(skip_serializing_if = "temp_colours_is_default")]
    pub temp_colours: super::temperature::Colours,
    /// Temperature's ends in whole degrees Celsius: the cool colour at and below `cool_c`, the
    /// hot colour at and above `hot_c`.
    #[serde(skip_serializing_if = "cool_is_default")]
    pub cool_c: u16,
    #[serde(skip_serializing_if = "hot_is_default")]
    pub hot_c: u16,
    /// Sound's smoothing: Calm, or Quick.
    #[serde(skip_serializing_if = "sound_smoothing_is_default")]
    pub sound_smoothing: super::sound::Smooth,
}

fn sound_smoothing_is_default(v: &super::sound::Smooth) -> bool {
    *v == super::sound::Smooth::default()
}

// Saved only when changed: a store written before Temperature stays byte for byte what it was,
// and a key that is missing loads as its default.
fn temp_source_is_default(v: &String) -> bool {
    v == super::temperature::DEFAULT_SOURCE
}
fn temp_colours_is_default(v: &super::temperature::Colours) -> bool {
    *v == super::temperature::Colours::default()
}
fn cool_is_default(v: &u16) -> bool {
    *v == super::temperature::DEFAULT_COOL_C
}
fn hot_is_default(v: &u16) -> bool {
    *v == super::temperature::DEFAULT_HOT_C
}

impl Default for Look {
    /// The demo's scanline (#485): Bandit orange (the bundled palette's `accent`), down the
    /// room, over night blue.
    fn default() -> Self {
        Look {
            kind: Kind::Scanline,
            colour: palette_file::bandit().roles.accent.0,
            background: Background::Night,
            palette: "Bandit".into(),
            speed: 5,
            direction: Direction::Down,
            width_mm: 80,
            smoothing: None,
            temp_source: super::temperature::DEFAULT_SOURCE.into(),
            temp_colours: super::temperature::Colours::default(),
            cool_c: super::temperature::DEFAULT_COOL_C,
            hot_c: super::temperature::DEFAULT_HOT_C,
            sound_smoothing: super::sound::Smooth::default(),
        }
    }
}

/// Where a ripple starts: the keyboard's middle, else the room's.
fn ripple_origin(room: &RoomMap) -> Point {
    let keys = room
        .devices
        .iter()
        .filter(|d| {
            matches!(
                d.kind,
                DeviceKind::Keyboard | DeviceKind::KeyboardLeft | DeviceKind::KeyboardRight
            )
        })
        .map(|d| d.rect)
        .reduce(|a, b| a.union(&b));
    keys.unwrap_or(room.bounds).centre()
}

impl Look {
    /// The parameters within the page's ranges (a hand-edited file may hold anything). The
    /// palette's name is kept: a wallpaper's palette is known only once its wallpaper is found,
    /// and an unknown one shows as the first ([`palette`]).
    pub fn clamped(mut self) -> Look {
        self.speed = self.speed.clamp(*SPEEDS.start(), *SPEEDS.end());
        self.width_mm = self.width_mm.clamp(*WIDTHS.start(), *WIDTHS.end());
        (self.cool_c, self.hot_c) = super::temperature::clamp_ends(self.cool_c, self.hot_c);
        self
    }

    /// Its effect takes the [`WALLPAPER`] palette, so it changes with the wallpaper.
    pub fn follows_wallpaper(&self) -> bool {
        self.kind.uses_palette() && self.palette == WALLPAPER
    }

    /// What Temperature's light output needs, for a Temperature look (`None` for any other).
    pub fn temperature(&self) -> Option<super::temperature_out::TempLook> {
        if self.kind != Kind::Temperature {
            return None;
        }
        let l = self.clone().clamped();
        Some(super::temperature_out::TempLook {
            cool_c: l.cool_c,
            hot_c: l.hot_c,
            ramp: super::temperature::ramp(l.temp_colours, &l.palette),
            fallback: super::temperature::fallback(l.temp_colours, &l.palette),
            background: l.background.rgb(),
            calm: !super::screen_glow::animations_on(),
        })
    }

    /// What Sound's light output needs, for a Sound look (`None` for any other).
    pub fn sound(&self) -> Option<super::sound_out::SoundLook> {
        if self.kind != Kind::Sound {
            return None;
        }
        Some(super::sound_out::SoundLook {
            colours: super::sound::colours(&self.palette),
            smooth: self.sound_smoothing,
            calm: !super::screen_glow::animations_on(),
        })
    }

    /// The effect this look runs, over `room` (a ripple starts at its keyboard).
    pub fn effect(&self, room: &RoomMap) -> Effect {
        let l = self.clone().clamped();
        let colour = Rgb(l.colour);
        let background = l.background.rgb();
        let period_ms = period_ms(l.speed);
        let width_mm = f32::from(l.width_mm);
        let angle_deg = l.direction.angle_deg();
        let stops = palette(&l.palette);
        match l.kind {
            Kind::Scanline => Effect::Scanline {
                colour,
                background,
                angle_deg,
                width_mm,
                period_ms,
            },
            Kind::Sweep => Effect::Sweep {
                stops,
                angle_deg,
                period_ms,
            },
            Kind::Ripple => Effect::Ripple {
                origin: ripple_origin(room),
                colour,
                background,
                width_mm,
                period_ms,
            },
            Kind::Breathe => Effect::Breathe {
                from: background,
                to: colour,
                period_ms,
            },
            Kind::Gradient => Effect::Gradient { stops, angle_deg },
            Kind::Drift => Effect::Noise {
                stops,
                scale_mm: width_mm,
                // Drift is slow at heart: one feature's worth takes four cycles.
                period_ms: period_ms.saturating_mul(4),
                seed: 7,
            },
            Kind::TwoTone => Effect::Tones {
                colours: tone_colours(&l.palette),
                tones: tones_for(room, &l.palette),
                period_ms: TWO_TONE_MS,
                floor: TWO_TONE_FLOOR,
            },
            Kind::Tide => {
                let (centre_x, inner_mm, outer_mm) = tide_span(room);
                Effect::Tide {
                    colours: tone_colours(&l.palette),
                    tones: tones_for(room, &l.palette),
                    period_ms: TIDE_MS,
                    centre_x,
                    inner_mm,
                    outer_mm,
                    floor: TIDE_FLOOR,
                    dip_ms: TIDE_DIP_MS,
                }
            }
            Kind::ScreenGlow => Effect::Screen {
                smoothing: super::screen_glow::smoothing_for(l.smoothing),
            },
            // The fallback look ("running, no reading"): a slow breathe, never a made-up
            // reading. The running look is [`Look::temperature`]'s driver, which draws the
            // colour itself; this is what a place without a reading (the wallpaper sync, the
            // facts) sees.
            Kind::Temperature => Effect::Breathe {
                from: background,
                to: super::temperature::fallback(l.temp_colours, &l.palette),
                period_ms: super::temperature::FALLBACK_MS,
            },
            // The light output is slice 4; until then, and wherever there is no level to show
            // (the wallpaper sync, the facts), Sound is its quiet look: the floor colour,
            // steady. Never a made-up level.
            Kind::Sound => {
                let floor = super::sound::colour_at(0.0, super::sound::colours(&l.palette));
                Effect::Breathe {
                    from: floor,
                    to: floor,
                    period_ms: super::temperature::FALLBACK_MS,
                }
            }
        }
    }
}

/// Tide's wave across the keyboard: its middle, and how far the inner and outer keys sit from
/// it (a split's halves roll in from their outer edges to the gap; a one-piece board from both
/// ends to its middle). The room's bounds without a keyboard.
fn tide_span(room: &RoomMap) -> (f32, f32, f32) {
    let rect = |k: DeviceKind| room.devices.iter().find(|d| d.kind == k).map(|d| d.rect);
    if let (Some(l), Some(r)) = (
        rect(DeviceKind::KeyboardLeft),
        rect(DeviceKind::KeyboardRight),
    ) {
        let (l, r) = if l.x <= r.x { (l, r) } else { (r, l) };
        let left = l.x;
        let right = r.x + r.w;
        let centre = (left + right) / 2.0;
        let inner = ((r.x - (l.x + l.w)) / 2.0).max(0.0);
        return (centre, inner, (right - left) / 2.0);
    }
    let b = rect(DeviceKind::Keyboard).unwrap_or(room.bounds);
    (b.x + b.w / 2.0, 0.0, b.w / 2.0)
}

/// The keyboard's tones (`scene_room::keyboard_tones`, in the palette's tier) for the LEDs
/// `room` has.
fn tones_for(room: &RoomMap, palette: &str) -> std::collections::BTreeMap<String, u8> {
    let tier = palette_file::by_name(palette).map_or(palette_file::Tier::Harmony, |p| p.tier);
    let mut tones = super::scene_room::keyboard_tones(tier);
    tones.retain(|k, _| {
        room.devices.iter().any(|d| {
            d.lights
                .iter()
                .any(|l| foxglove_scene::tone_key(&d.id, &l.id) == *k)
        })
    });
    tones
}

/// A named look.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub look: Look,
}

fn preset(name: &str, look: Look) -> Preset {
    Preset {
        name: name.into(),
        look,
    }
}

/// The presets Foxglove offers: the wallpapers' (#488, #562), then [`effect_presets`].
pub fn built_in() -> Vec<Preset> {
    let mut out = wallpaper_presets();
    out.extend(effect_presets());
    out
}

/// The presets that ship with Foxglove: one per effect.
pub fn effect_presets() -> Vec<Preset> {
    let swatch = |name: &str| {
        super::lights_page::SWATCHES
            .iter()
            .find(|(n, _)| *n == name)
            .map_or([255, 255, 255], |(_, c)| *c)
    };
    vec![
        preset("Bandit scanline", Look::default()),
        // The harmony palettes' slow looks (#871, docs/palette.md "Lights").
        preset(
            "Dusk two-tone",
            Look {
                kind: Kind::TwoTone,
                palette: "Bandit Dusk".into(),
                ..Look::default()
            },
        ),
        preset(
            "Dusk Bold tide",
            Look {
                kind: Kind::Tide,
                palette: "Bandit Dusk Bold".into(),
                ..Look::default()
            },
        ),
        preset("Ember sweep", slow_sweep("Bandit Ember")),
        preset("Ember Bold sweep", slow_sweep("Bandit Ember Bold")),
        preset(
            "Ripple from the keys",
            Look {
                kind: Kind::Ripple,
                speed: 6,
                width_mm: 60,
                ..Look::default()
            },
        ),
        preset(
            "Ember breathe",
            Look {
                kind: Kind::Breathe,
                colour: swatch("Ember"),
                background: Background::Off,
                speed: 3,
                ..Look::default()
            },
        ),
        preset(
            "Steel sweep",
            Look {
                kind: Kind::Sweep,
                palette: "Steel".into(),
                speed: 4,
                direction: Direction::Right,
                ..Look::default()
            },
        ),
        preset(
            "Forest drift",
            Look {
                kind: Kind::Drift,
                palette: "Forest".into(),
                speed: 3,
                width_mm: 250,
                ..Look::default()
            },
        ),
        preset(
            "Spectrum gradient",
            Look {
                kind: Kind::Gradient,
                palette: "Spectrum".into(),
                direction: Direction::Right,
                ..Look::default()
            },
        ),
        // Last (#496): it reads the screen, so its first Start asks.
        preset(
            super::screen_glow::NAME,
            Look {
                kind: Kind::ScreenGlow,
                ..Look::default()
            },
        ),
        // After it (slice 3): it reads a sensor through the PC sensors app, its colours the
        // palette's (Bandit orange), 40 to 80 degrees.
        preset(
            super::temperature::NAME,
            Look {
                kind: Kind::Temperature,
                ..Look::default()
            },
        ),
        // Last: it follows how loud the PC plays, in the palette's colours (Bandit orange), Calm.
        preset(
            super::sound::NAME,
            Look {
                kind: Kind::Sound,
                ..Look::default()
            },
        ),
    ]
}

/// The presets of the wallpapers found (#488, #562), in [`scenes`]' order.
pub fn wallpaper_presets() -> Vec<Preset> {
    scenes().looks.iter().map(|w| w.preset.clone()).collect()
}

/// The wallpaper look this is, if it is one.
pub fn wallpaper_look(look: &Look) -> Option<WallpaperLook> {
    scenes()
        .looks
        .iter()
        .find(|w| w.preset.look == *look)
        .cloned()
}

/// A wallpaper's right-screen art, tried in this order: the keyboard's built-in set (when the
/// firmware has one by that name, `art_manifest::known`), the file the wallpaper ships in its own
/// folder, its file in the art folder (bandit-wallpapers installs it there), the copy that ships
/// with Foxglove, then another built-in set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Art {
    pub builtin: Option<String>,
    /// A file in the wallpaper's folder, already resolved (the manifest's `art.file`).
    pub file: Option<PathBuf>,
    pub library: Option<String>,
    pub bundled: Option<String>,
    pub fallback: Option<String>,
}

impl Art {
    /// The art to show. `library` finds a file in the art folder; `bundled` copies a set that
    /// ships with Foxglove into it.
    pub fn item(
        &self,
        library: impl Fn(&str) -> Option<PathBuf>,
        bundled: impl Fn(&str) -> Option<PathBuf>,
    ) -> Option<Item> {
        if let Some(b) = self
            .builtin
            .as_ref()
            .filter(|b| super::art_manifest::known(b))
        {
            return Some(Item::BuiltIn(b.clone()));
        }
        self.file
            .clone()
            .filter(|p| p.is_file())
            .or_else(|| self.library.as_deref().and_then(library))
            .or_else(|| self.bundled.as_deref().and_then(bundled))
            .map(Item::File)
            .or_else(|| self.fallback.clone().map(Item::BuiltIn))
    }
}

/// One wallpaper's look (a motif in its manifest).
#[derive(Clone, Debug, PartialEq)]
pub struct WallpaperLook {
    /// The wallpaper's id, from its manifest.
    pub wallpaper: String,
    /// The wallpaper's title and its pack's name, for the preset's hover.
    pub title: String,
    pub pack: Option<String>,
    /// What the look takes from the wallpaper, for the preset's hover.
    pub motif: String,
    pub preset: Preset,
    pub art: Art,
}

impl WallpaperLook {
    /// The preset's hover: the motif, then where it comes from.
    pub fn hint(&self) -> String {
        let from = match &self.pack {
            Some(pack) => format!("{} ({pack})", self.title),
            None => self.title.clone(),
        };
        if self.motif.is_empty() {
            from
        } else {
            format!("{}. From {from}", self.motif.trim_end_matches('.'))
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NamedPalette {
    pub name: String,
    pub stops: Vec<Rgb>,
}

/// The wallpapers' palettes and looks, as gathered from their manifests.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scenes {
    pub palettes: Vec<NamedPalette>,
    pub looks: Vec<WallpaperLook>,
}

/// A look as a manifest writes it: colours in hex, and only what the effect uses. Fields it
/// doesn't know are skipped, so a newer manifest still reads.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct FileLook {
    pub kind: Kind,
    pub colour: Option<String>,
    pub background: Option<Background>,
    pub palette: Option<String>,
    pub speed: Option<u8>,
    pub direction: Option<Direction>,
    pub width_mm: Option<u16>,
}

pub fn hex(s: &str) -> Result<[u8; 3], String> {
    let h = s
        .strip_prefix('#')
        .filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| format!("{s:?} is not #rrggbb"))?;
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).map_err(|e| format!("{s:?}: {e}"));
    Ok([byte(0)?, byte(2)?, byte(4)?])
}

impl FileLook {
    /// The look, with the defaults for what the file leaves out; refused when out of range.
    pub fn look(&self) -> Result<Look, String> {
        let d = Look::default();
        let look = Look {
            kind: self.kind,
            colour: self
                .colour
                .as_deref()
                .map(hex)
                .transpose()?
                .unwrap_or(d.colour),
            background: self.background.unwrap_or(d.background),
            palette: self.palette.clone().unwrap_or(d.palette),
            speed: self.speed.unwrap_or(d.speed),
            direction: self.direction.unwrap_or(d.direction),
            width_mm: self.width_mm.unwrap_or(d.width_mm),
            smoothing: None,
            temp_source: d.temp_source,
            temp_colours: d.temp_colours,
            cool_c: d.cool_c,
            hot_c: d.hot_c,
            sound_smoothing: d.sound_smoothing,
        };
        if !SPEEDS.contains(&look.speed) || !WIDTHS.contains(&look.width_mm) {
            return Err("speed or width out of range".into());
        }
        Ok(look)
    }
}

/// The wallpapers gathered last; under test, the fake pack in `wallpaper_manifest::tests`.
static SCENES: Mutex<Option<Arc<Scenes>>> = Mutex::new(None);

#[cfg(not(test))]
fn first_scenes() -> Scenes {
    Scenes::default()
}

#[cfg(test)]
fn first_scenes() -> Scenes {
    super::wallpaper_manifest::tests::fake_scenes()
}

/// The wallpapers' palettes and looks: none until the wallpaper service gathers them.
pub fn scenes() -> Arc<Scenes> {
    SCENES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(|| Arc::new(first_scenes()))
        .clone()
}

/// The wallpaper service gathered `s`; true when it differs from before.
pub fn set_scenes(s: Scenes) -> bool {
    let mut g = SCENES.lock().unwrap_or_else(|e| e.into_inner());
    // Nothing gathered yet counts as none: an empty first gather is no change.
    let before = g.get_or_insert_with(|| Arc::new(first_scenes()));
    if **before == s {
        return false;
    }
    *g = Some(Arc::new(s));
    true
}

/// The `[scenes]` section: the chosen look.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Chosen {
    pub look: Look,
    /// A wallpaper's look also shows that wallpaper's right-screen art while it runs.
    pub with_art: bool,
    /// Triggers (#489): switching to this profile starts the scene.
    pub start_with_profile: bool,
    /// Each key press sends a ring of the scene's colour from that key.
    pub ripple_keys: bool,
    /// A layer change sends one sweep in the layer's overlay colour.
    pub sweep_layers: bool,
}

impl Chosen {
    /// The right-screen art a running scene of this look shows, if any.
    pub fn art(&self) -> Option<Art> {
        self.with_art
            .then(|| wallpaper_look(&self.look))
            .flatten()
            .map(|w| w.art)
    }
}

/// The `[scene_presets]` section: the user's own presets, in the order saved.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub presets: Vec<Preset>,
}

/// The longest preset name the page takes.
pub const NAME_MAX: usize = 40;

/// Why a name can't be saved, or `None` when it can.
pub fn name_problem(name: &str) -> Option<&'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Some("Type a name first");
    }
    if name.chars().count() > NAME_MAX {
        return Some("Keep the name to 40 letters");
    }
    if built_in().iter().any(|p| p.name.eq_ignore_ascii_case(name)) {
        return Some("A built-in look has that name");
    }
    None
}

impl Saved {
    /// Adds a preset, or replaces the one with that name. False when the name isn't allowed.
    pub fn save(&mut self, name: &str, look: &Look) -> bool {
        if name_problem(name).is_some() {
            return false;
        }
        let name = name.trim();
        let p = preset(name, look.clone());
        match self
            .presets
            .iter_mut()
            .find(|x| x.name.eq_ignore_ascii_case(name))
        {
            Some(old) => *old = p,
            None => self.presets.push(p),
        }
        true
    }

    pub fn remove(&mut self, name: &str) {
        self.presets.retain(|p| p.name != name);
    }
}

/// The preset this look is, if any: built-in first, then the user's.
pub fn named<'a>(look: &Look, built_in: &'a [Preset], saved: &'a [Preset]) -> Option<&'a str> {
    built_in
        .iter()
        .chain(saved)
        .find(|p| p.look == *look)
        .map(|p| p.name.as_str())
}

pub fn load_chosen() -> Chosen {
    let mut c: Chosen = super::store::section(STORE_OWNER, SECTION)
        .try_load()
        .unwrap_or_default();
    c.look = c.look.clamped();
    c
}

pub fn load_saved() -> Saved {
    let mut s: Saved = super::store::section(STORE_OWNER, SAVED_SECTION)
        .try_load()
        .unwrap_or_default();
    for p in &mut s.presets {
        p.look = p.look.clone().clamped();
    }
    s
}

/// Saves the "Sweep on layer change" switch alone, into the chosen scene as saved now, and
/// returns it. `Err` when it can't be read or saved.
pub fn save_sweep(on: bool) -> Result<Chosen, String> {
    let section = super::store::section(STORE_OWNER, SECTION);
    let mut c: Chosen = section.load()?.unwrap_or_default();
    c.look = c.look.clamped();
    c.sweep_layers = on;
    section.save(&c).map_err(|e| e.to_string())?;
    Ok(c)
}

pub fn save_chosen(c: &Chosen) {
    if let Err(e) = super::store::section(STORE_OWNER, SECTION).save(c) {
        eprintln!("Foxglove: can't save the scene: {e}");
    }
}

pub fn save_saved(s: &Saved) {
    if let Err(e) = super::store::section(STORE_OWNER, SAVED_SECTION).save(s) {
        eprintln!("Foxglove: can't save the scene presets: {e}");
    }
}

/// The feature that owns this file's store sections.
const STORE_OWNER: &str = "hideout.scenes";

#[cfg(test)]
mod tests {
    use super::*;
    use foxglove_scene::{DeviceInfo, Layout, SceneTime};

    /// The test wallpaper's colours (a sunset picture's): the [`WALLPAPER`] palette under test.
    pub(crate) fn sunset() -> Vec<Rgb> {
        vec![
            Rgb([0xe8, 0x6a, 0x3a]),
            Rgb([0x7a, 0x3e, 0x8c]),
            Rgb([0x1a, 0x1c, 0x3a]),
        ]
    }

    /// #40: the Wallpaper palette is the wallpaper's colours, reaches the effect, and marks the
    /// looks that change with the wallpaper; a wallpaper's own palette can't take its name.
    #[test]
    fn the_wallpaper_palette_follows_the_wallpaper() {
        assert_eq!(palette(WALLPAPER), sunset());
        assert!(
            wallpaper_palette_wanted(),
            "asked for, so the service reads the picture"
        );
        assert!(
            !set_wallpaper_palette(OnScreen::Known(Some(sunset()))),
            "the same colours are no change"
        );
        let sweep = Look {
            kind: Kind::Sweep,
            palette: WALLPAPER.into(),
            ..Look::default()
        };
        assert!(sweep.follows_wallpaper());
        match sweep.effect(&RoomMap::default()) {
            Effect::Sweep { stops, .. } => assert_eq!(stops, sunset()),
            e => panic!("{e:?}"),
        }
        let scan = Look {
            kind: Kind::Scanline,
            ..sweep.clone()
        };
        assert!(
            !scan.follows_wallpaper(),
            "a one-colour effect has no palette"
        );
        assert!(!Look::default().follows_wallpaper());
        assert!(is_foxglove_palette(WALLPAPER) && is_foxglove_palette("Steel"));
        assert!(!is_foxglove_palette("Reef"));
        assert!(!scenes().palettes.iter().any(|p| p.name == WALLPAPER));
    }

    #[test]
    fn the_wallpapers_come_first_then_the_demo_scene() {
        let room = RoomMap::default();
        let all = built_in();
        let n = wallpaper_presets().len();
        assert_eq!(all[..n], wallpaper_presets()[..]);
        assert_eq!(all[n].name, "Bandit scanline");
        assert_eq!(
            all[n].look.effect(&room),
            super::super::scene_run::demo_effect()
        );
    }

    /// The fake pack's looks are offered, each in range and runnable on its own, with no two
    /// presets sharing a name.
    #[test]
    fn the_wallpapers_looks_are_offered() {
        let s = scenes();
        let ids: Vec<&str> = s.looks.iter().map(|w| w.wallpaper.as_str()).collect();
        assert_eq!(ids, ["tidepool.reef", "tidepool.lighthouse"]);
        let room = RoomMap::default();
        for w in &s.looks {
            let look = &w.preset.look;
            assert_eq!(&look.clone().clamped(), look, "{}: in range", w.wallpaper);
            let effect = look.effect(&room);
            let _ = effect.colour(Point::new(10.0, 10.0), SceneTime(1234), &room.bounds);
            assert!(w.hint().contains("Tidepool"), "{}", w.hint());
        }
        assert_eq!(palette("Reef"), s.palettes[0].stops);
        let names: Vec<_> = built_in()
            .into_iter()
            .map(|p| p.name.to_lowercase())
            .collect();
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(names.len(), unique.len(), "no two built-ins share a name");
    }

    #[test]
    fn a_manifest_look_is_checked() {
        let f: FileLook =
            serde_json::from_str(r#"{"kind":"sweep","palette":"P","later":1}"#).unwrap();
        let l = f.look().unwrap();
        assert_eq!((l.palette.as_str(), l.speed), ("P", Look::default().speed));
        for bad in [
            r##"{"kind":"sweep","speed":11}"##,
            r##"{"kind":"ripple","width_mm":5}"##,
            r##"{"kind":"breathe","colour":"#fffff"}"##,
        ] {
            let f: FileLook = serde_json::from_str(bad).unwrap();
            assert!(f.look().is_err(), "{bad}");
        }
        assert!(serde_json::from_str::<FileLook>(r#"{"kind":"laser"}"#).is_err());
    }

    #[test]
    fn wallpaper_art_is_tried_in_order() {
        let none = |_: &str| None;
        let file = |n: &str| Some(PathBuf::from(format!("art/{n}")));
        let built = Art {
            builtin: Some("Bandit_Emblem".into()),
            library: Some("hud.bin".into()),
            ..Art::default()
        };
        assert_eq!(
            built.item(file, file),
            Some(Item::BuiltIn("Bandit_Emblem".into()))
        );
        // A built-in the firmware no longer has (#671: one built-in left) goes on to the file.
        let gone = Art {
            builtin: Some("Bandit_Idle".into()),
            library: Some("hud.bin".into()),
            ..Art::default()
        };
        assert_eq!(
            gone.item(file, file),
            Some(Item::File("art/hud.bin".into()))
        );
        let fury = Art {
            builtin: None,
            file: Some(PathBuf::from("no/such/right.bin")),
            library: Some("fury-chase.bin".into()),
            bundled: Some("fury.bin".into()),
            fallback: Some("Bandit_Emblem".into()),
        };
        assert_eq!(
            fury.item(file, file),
            Some(Item::File("art/fury-chase.bin".into())),
            "the wallpaper's own art when bandit-wallpapers installed it"
        );
        assert_eq!(
            fury.item(none, file),
            Some(Item::File("art/fury.bin".into())),
            "else the bundled copy"
        );
        assert_eq!(
            fury.item(none, none),
            Some(Item::BuiltIn("Bandit_Emblem".into()))
        );
        assert_eq!(Art::default().item(file, file), None);
        // The wallpaper's own file, when it is there, comes before the art folder.
        let dir =
            crate::scratch::temp_dir().join(format!("foxglove-art-own-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let own = dir.join("right.bin");
        std::fs::write(&own, b"NVA1").unwrap();
        let shipped = Art {
            file: Some(own.clone()),
            ..fury
        };
        assert_eq!(shipped.item(file, file), Some(Item::File(own)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_wallpaper_look_with_art_on_brings_art() {
        let reef = wallpaper_presets()[0].clone();
        let mut c = Chosen {
            look: reef.look.clone(),
            with_art: false,
            ..Chosen::default()
        };
        assert_eq!(c.art(), None, "off by default");
        c.with_art = true;
        assert_eq!(c.art(), Some(scenes().looks[0].art.clone()));
        assert_eq!(
            wallpaper_look(&reef.look).unwrap().wallpaper,
            "tidepool.reef"
        );
        c.look.speed = 9;
        assert_eq!(c.art(), None, "an edited look is the user's own");
    }

    #[test]
    fn every_effect_has_a_look_and_presets_cover_them_all() {
        let room = RoomMap::default();
        let kinds: Vec<Kind> = effect_presets().iter().map(|p| p.look.kind).collect();
        for k in Kind::ALL {
            assert!(kinds.contains(&k), "{k:?} has no preset");
            let look = Look {
                kind: k,
                ..Look::default()
            };
            let name = format!("{:?}", look.effect(&room));
            let want = match k {
                Kind::Drift => "Noise".to_string(),
                Kind::TwoTone => "Tones".to_string(),
                Kind::Tide => "Tide".to_string(),
                Kind::ScreenGlow => "Screen".to_string(),
                // Where the look has no reading to show (the facts), its fallback look.
                Kind::Temperature => "Breathe".to_string(),
                // Where there is no level to show, its quiet look: one steady colour.
                Kind::Sound => "Breathe".to_string(),
                k => format!("{k:?}"),
            };
            assert!(name.starts_with(&want), "{k:?}: {name}");
        }
        let names: Vec<_> = built_in().into_iter().map(|p| p.name).collect();
        let mut unique = names.clone();
        unique.dedup();
        assert_eq!(names, unique);
    }

    /// #871: the palette looks take the harmony palette's accents, keep their fixed slow
    /// loops whatever the speed, and ripples over a palette look are its second accent.
    #[test]
    fn palette_looks_use_the_accents_and_stay_slow() {
        let room = RoomMap::default();
        let dusk = palette_file::by_name("Bandit Dusk").unwrap().roles;
        let look = |kind: Kind, palette: &str| Look {
            kind,
            palette: palette.into(),
            speed: 10,
            ..Look::default()
        };
        let Effect::Tones {
            colours,
            period_ms,
            floor,
            ..
        } = look(Kind::TwoTone, "Bandit Dusk").effect(&room)
        else {
            panic!("two-tone is tones")
        };
        assert_eq!(colours, vec![dusk.accent, dusk.second(), dusk.third()]);
        assert_eq!((period_ms, floor), (TWO_TONE_MS, TWO_TONE_FLOOR));
        // A palette without a second accent: its first two stops.
        let Effect::Tones { colours, .. } = look(Kind::TwoTone, "Bandit").effect(&room) else {
            panic!()
        };
        assert_eq!(colours, palette("Bandit")[..2].to_vec());
        let Effect::Tide {
            period_ms,
            floor,
            dip_ms,
            ..
        } = look(Kind::Tide, "Bandit Dusk").effect(&room)
        else {
            panic!("tide")
        };
        assert_eq!((period_ms, floor, dip_ms), (12_000, 0.4, 2_000));
        assert!(!Kind::TwoTone.uses_speed() && !Kind::Tide.uses_speed());
        // Nothing faster than once per 2 s (docs/palette.md).
        const { assert!(TWO_TONE_MS / 2 >= 2_000 && TIDE_DIP_MS >= 2_000) };
        assert_eq!(
            ripple_colour(&look(Kind::Sweep, "Bandit Dusk")),
            dusk.accent2
        );
        assert_eq!(ripple_colour(&look(Kind::Sweep, "Bandit")), None);
        // The slow sweep: 12 s a turn for a harmony palette, 9 s for a bold one.
        assert_eq!(super::period_ms(slow_sweep("Bandit Ember").speed), 12_000);
        assert_eq!(
            super::period_ms(slow_sweep("Bandit Ember Bold").speed),
            9_000
        );
        assert_eq!(slow_sweep("Bandit Dusk Bold").direction, Direction::Right);
        assert_eq!(
            ripple_colour(&Look::default()),
            None,
            "a colour look keeps its colour"
        );
    }

    #[test]
    fn speed_direction_and_width_reach_the_effect() {
        let room = RoomMap::default();
        let look = Look {
            speed: 10,
            direction: Direction::Left,
            width_mm: 200,
            ..Look::default()
        };
        match look.effect(&room) {
            Effect::Scanline {
                angle_deg,
                width_mm,
                period_ms,
                ..
            } => assert_eq!((angle_deg, width_mm, period_ms), (180.0, 200.0, 1000)),
            e => panic!("{e:?}"),
        }
        assert_eq!(period_ms(1), 12_000);
        assert_eq!(period_ms(0), 12_000, "clamped");
        assert_eq!(period_ms(99), 1_000, "clamped");
        assert!(PERIODS.windows(2).all(|w| w[0] > w[1]), "faster each step");
    }

    #[test]
    fn a_ripple_starts_at_the_keyboard() {
        let devices = [
            DeviceInfo::whole("keyboard:left", "L", DeviceKind::KeyboardLeft),
            DeviceInfo::whole("keyboard:right", "R", DeviceKind::KeyboardRight),
        ];
        let room = RoomMap::build(&[], &devices, &Layout::default());
        let keys = room.devices[0].rect.union(&room.devices[1].rect).centre();
        let look = Look {
            kind: Kind::Ripple,
            ..Look::default()
        };
        match look.effect(&room) {
            Effect::Ripple { origin, .. } => assert_eq!(origin, keys),
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn a_hand_edited_look_is_brought_into_range() {
        let look: Look =
            toml::from_str("kind = \"drift\"\nspeed = 0\nwidth_mm = 9000\npalette = \"Gone\"")
                .unwrap();
        let l = look.clamped();
        assert_eq!((l.kind, l.speed, l.width_mm), (Kind::Drift, 1, 400));
        assert_eq!(l.palette, "Gone", "kept for when its wallpaper is back");
        assert_eq!(palette("Gone"), palette("Bandit"));
        let unknown: Result<Look, _> = toml::from_str("kind = \"laser\"");
        assert!(
            unknown.is_err(),
            "an unknown effect fails, and try_load falls back"
        );
    }

    #[test]
    fn saving_presets_replaces_by_name_and_refuses_bad_names() {
        let mut s = Saved::default();
        let a = Look::default();
        let b = Look {
            speed: 9,
            ..Look::default()
        };
        assert!(s.save("  Desk  ", &a));
        assert!(s.save("desk", &b), "the same name, any case, replaces");
        assert_eq!(s.presets.len(), 1);
        assert_eq!(
            (s.presets[0].name.as_str(), s.presets[0].look.speed),
            ("desk", 9),
            "the newest spelling"
        );
        assert!(!s.save("", &a));
        assert!(!s.save("Bandit scanline", &a), "built-in names are taken");
        assert!(!s.save(&"x".repeat(41), &a));
        assert_eq!(named(&b, &built_in(), &s.presets), Some("desk"));
        assert_eq!(named(&a, &built_in(), &s.presets), Some("Bandit scanline"));
        s.remove("desk");
        assert!(s.presets.is_empty());
    }

    /// One test for both sections: the store tests share one settings file. Which of them a
    /// profile overrides is `store::PROFILED`'s (its own tests cover the override itself).
    #[test]
    fn the_scene_is_profiled_and_saved_presets_are_not() {
        use super::super::store;
        let _dir = store::test_config_dir();
        let _one = super::super::scene_triggers::SCENE_TESTS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        assert!(store::PROFILED.contains(&SECTION));
        assert!(!store::PROFILED.contains(&SAVED_SECTION));
        let chosen = Chosen {
            look: Look {
                kind: Kind::Sweep,
                palette: "Reef".into(),
                ..Look::default()
            },
            with_art: true,
            start_with_profile: true,
            ripple_keys: true,
            sweep_layers: false,
        };
        save_chosen(&chosen);
        let mut saved = Saved::default();
        saved.save("Mine", &Look::default());
        save_saved(&saved);
        // A restart reads the file again.
        assert_eq!(load_chosen(), chosen);
        assert_eq!(load_saved(), saved);
        // The sweep's switch alone, as Hideout saves it.
        for on in [true, false] {
            super::super::scenes_ui::set_sweep(on).unwrap();
            assert_eq!(
                load_chosen(),
                Chosen {
                    sweep_layers: on,
                    ..chosen.clone()
                }
            );
            assert_eq!(super::super::scene_triggers::sweeping(), on);
        }
    }

    // ---- Temperature's saved keys (the effect's own look keys are additive) ----

    /// An old store (written before Temperature) loads with the defaults, and saving it again
    /// writes it byte for byte as it was; the new keys appear only when changed.
    #[test]
    fn an_old_look_loads_with_the_temperature_defaults_and_saves_unchanged() {
        let old = r#"{"kind":"sweep","colour":[232,106,58],"background":"night","palette":"Bandit","speed":5,"direction":"down","width_mm":80}"#;
        let look: Look = serde_json::from_str(old).unwrap();
        assert_eq!(look.temp_source, "gpu");
        assert_eq!(
            look.temp_colours,
            super::super::temperature::Colours::Palette
        );
        assert_eq!((look.cool_c, look.hot_c), (40, 80));
        let again = serde_json::to_value(&look).unwrap();
        assert_eq!(
            again,
            serde_json::from_str::<serde_json::Value>(old).unwrap()
        );
        let text = serde_json::to_string(&Look::default()).unwrap();
        for key in ["temp_source", "temp_colours", "cool_c", "hot_c"] {
            assert!(!text.contains(key), "{key} saved at its default: {text}");
        }
    }

    /// Changed keys round-trip, and only the changed ones are written.
    #[test]
    fn the_temperature_keys_round_trip() {
        let look = Look {
            kind: Kind::Temperature,
            temp_source: "cpu".into(),
            temp_colours: super::super::temperature::Colours::CoolToHot,
            cool_c: 30,
            hot_c: 90,
            ..Look::default()
        };
        let text = serde_json::to_string(&look).unwrap();
        assert!(text.contains(r#""kind":"temperature""#), "{text}");
        assert_eq!(serde_json::from_str::<Look>(&text).unwrap(), look);
        let half = Look {
            cool_c: 35,
            ..Look::default()
        };
        let text = serde_json::to_string(&half).unwrap();
        assert!(text.contains("cool_c") && !text.contains("hot_c"), "{text}");
        assert_eq!(serde_json::from_str::<Look>(&text).unwrap(), half);
        // The ends are kept apart whatever a file says.
        let odd = Look {
            cool_c: 95,
            hot_c: 20,
            ..Look::default()
        }
        .clamped();
        assert!(odd.hot_c >= odd.cool_c + super::super::temperature::MIN_GAP_C);
    }

    /// Temperature is offered (slice 3): the page's list ends with it, one built-in preset, and
    /// the looks that were there are as they were.
    #[test]
    fn temperature_is_offered_with_one_preset_and_the_others_are_unchanged() {
        assert_eq!(Kind::ALL[9], Kind::Temperature);
        assert_eq!(
            &Kind::ALL[..9],
            &[
                Kind::Scanline,
                Kind::Sweep,
                Kind::Ripple,
                Kind::Breathe,
                Kind::Gradient,
                Kind::Drift,
                Kind::TwoTone,
                Kind::Tide,
                Kind::ScreenGlow,
            ]
        );
        let ours: Vec<_> = built_in()
            .into_iter()
            .filter(|p| p.look.kind == Kind::Temperature)
            .collect();
        assert_eq!(ours.len(), 1);
        assert_eq!(ours[0].name, "Temperature");
        // The orange palette stays the default; the preset changes none of the other keys.
        assert_eq!(
            ours[0].look,
            Look {
                kind: Kind::Temperature,
                ..Look::default()
            }
        );
        assert!(Kind::Temperature.reads_temperature());
        assert!(!Kind::Scanline.reads_temperature());
        // Until its output lands it draws a calm breathe, never a colour from a missing reading.
        let e = Look {
            kind: Kind::Temperature,
            ..Look::default()
        }
        .effect(&RoomMap::default());
        assert!(matches!(e, Effect::Breathe { .. }), "{e:?}");
    }

    /// Sound's key: a store from before it loads Calm and saves without the key; Quick
    /// round-trips.
    #[test]
    fn the_sound_key_round_trips_and_old_stores_are_unchanged() {
        use super::super::sound::Smooth;
        let old = serde_json::to_string(&Look::default()).unwrap();
        assert!(!old.contains("sound"), "{old}");
        let back: Look = serde_json::from_str(&old).unwrap();
        assert_eq!(back.sound_smoothing, Smooth::Calm);
        assert_eq!(serde_json::to_string(&back).unwrap(), old);
        let look = Look {
            kind: Kind::Sound,
            sound_smoothing: Smooth::Quick,
            ..Look::default()
        };
        let text = serde_json::to_string(&look).unwrap();
        assert!(text.contains(r#""kind":"sound""#), "{text}");
        assert!(text.contains(r#""sound_smoothing":"quick""#), "{text}");
        assert_eq!(serde_json::from_str::<Look>(&text).unwrap(), look);
    }

    /// Sound is offered: the page's list ends with it, one built-in preset (Bandit orange,
    /// Calm), and the looks that were there are as they were. Where there is no level to show
    /// it is its quiet look, the palette's main colour at the floor, steady.
    #[test]
    fn sound_is_offered_with_one_preset_and_falls_back_to_its_quiet_look() {
        assert_eq!(Kind::ALL.len(), 11);
        assert_eq!(Kind::ALL[10], Kind::Sound);
        let ours: Vec<_> = built_in()
            .into_iter()
            .filter(|p| p.look.kind == Kind::Sound)
            .collect();
        assert_eq!(ours.len(), 1);
        assert_eq!(ours[0].name, "Sound");
        assert_eq!(
            ours[0].look,
            Look {
                kind: Kind::Sound,
                ..Look::default()
            }
        );
        assert_eq!(built_in().last().map(|p| p.name.as_str()), Some("Sound"));
        assert!(!Kind::Sound.uses_speed() && !Kind::Sound.uses_colour());
        assert!(Kind::Sound.uses_palette());
        assert!(Kind::Sound.reads_sound());
        assert!(!Kind::Temperature.reads_sound());
        assert!(!Kind::Sound.reads_temperature());
        assert_eq!(Kind::Sound.label(), "Sound");
        let look = Look {
            kind: Kind::Sound,
            ..Look::default()
        };
        let floor =
            super::super::sound::colour_at(0.0, super::super::sound::colours(&look.palette));
        match look.effect(&RoomMap::default()) {
            Effect::Breathe { from, to, .. } => {
                assert_eq!(from, floor);
                assert_eq!(to, floor);
            }
            e => panic!("{e:?}"),
        }
    }
}
