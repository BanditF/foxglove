//! The **Lighting** page's wiring (#1696, workbench slice 4): what each control of
//! [`super::hub_lighting`] asks of the keyboard, and when the page reads the lights again.
//!
//! A control becomes the same [`Intent`] the Settings Lights page makes and goes through
//! [`super::lights_act::act`]; a refusal is answered in the user's words, and the hub puts the
//! control back. The lights are read when the page comes on screen, when the app says they
//! changed ([`ks::on_lights_changed`]) and when the keyboard comes back, one read at a time and
//! none while the page is closed. Nothing here repeats on a clock.
//!
//! The Layers section changes Foxglove's own settings, not the keyboard: a layer's colour goes
//! through the overlay settings' save ([`super::overlay_profile::set_layer_colour`]), the
//! sweep's switch into the chosen scene ([`super::scenes_ui::set_sweep`]).

use std::sync::Arc;
use std::time::Instant;

use foxglove_link::protocol::{RgbHalf, RgbState};
use serde_json::Value;

use super::hub_lighting::preview::{self, Preview};
use super::hub_lighting::{words as w, Failure, Layers, LightingView, Windows, LAYERS};
use super::hub_panels::Source;
use super::keyboard_settings as ks;
use super::lights_act::Acted;
use super::lights_draft::{self, Change, Outcome as Settled, GIVE_UP, ONE_TRIP};
use super::lights_page::{self as lp, Draft, Intent};
use super::lights_palette as pal;
use super::palette_file;

/// Wakes the link thread once a read has ended.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// What the page needs of the app: the app's own ([`App`]), or a test's.
pub trait Desk: Send {
    /// The Lights page's view of the keyboard, from what is already read.
    fn view(&self) -> lp::View;
    fn paused(&self) -> bool;
    fn resume(&self);
    /// The keys in the colours the report `rgb` and whoever holds the lights give them, from
    /// what is already read.
    fn preview(&self, rgb: Option<&RgbState>) -> Option<Preview>;
    /// The keyboard is open, whatever the hub's record says.
    fn openable(&self) -> bool;
    /// Foxglove's picks show through Windows Dynamic Lighting.
    fn windows_through(&self) -> bool;
    /// [`super::lights_act::act`], with no window to repaint.
    fn act(&self, intent: Intent, view: &lp::View, draft: &mut Draft) -> Acted;
    fn result(&self) -> Option<(String, ks::Outcome)>;
    fn invoking(&self) -> bool;
    fn last_read(&self) -> Option<Instant>;
    fn sent_at(&self, kind: ks::Kind, now: Instant) -> Option<Instant>;
    /// Reads the lights once, off the caller's thread and not before `not_before`, then wakes.
    fn read(&self, not_before: Option<Instant>, wake: Wake);
    /// The layers' colours, names and sweep switch as saved, with no layer held (the facts say
    /// that); `None` while the colours can't be read.
    fn layers(&self) -> Option<Layers>;
    fn set_layer_colour(&self, layer: usize, colour: [u8; 3]) -> Result<(), String>;
    fn set_sweep(&self, on: bool) -> Result<(), String>;
}

/// The running app.
pub struct App;

impl Desk for App {
    fn view(&self) -> lp::View {
        lp::live_view(ks::shown_rgb_state())
    }
    fn paused(&self) -> bool {
        ks::paused()
    }
    fn resume(&self) {
        super::pause::set(false);
    }
    fn preview(&self, rgb: Option<&RgbState>) -> Option<Preview> {
        let live = super::lights_live_ui::live_now(rgb, super::key_layout::current());
        preview::of(&live, rgb)
    }
    fn openable(&self) -> bool {
        super::devices::keyboard_key().is_some()
    }
    fn windows_through(&self) -> bool {
        super::lights_owner::through_windows().is_some()
    }
    fn act(&self, intent: Intent, view: &lp::View, draft: &mut Draft) -> Acted {
        super::lights_act::act(intent, view, draft, None)
    }
    fn result(&self) -> Option<(String, ks::Outcome)> {
        ks::lights_result()
    }
    fn invoking(&self) -> bool {
        ks::invoking()
    }
    fn last_read(&self) -> Option<Instant> {
        ks::last_read()
    }
    fn sent_at(&self, kind: ks::Kind, now: Instant) -> Option<Instant> {
        ks::sent_at(kind, now)
    }
    fn read(&self, not_before: Option<Instant>, wake: Wake) {
        #[cfg(test)]
        let test = super::devices::test_thread();
        super::services::spawn_named("hub-lights-read", move || {
            #[cfg(test)]
            super::devices::act_for(test);
            // One bounded wait: the keyboard can't have answered a change sooner.
            if let Some(at) = not_before {
                std::thread::sleep(at.saturating_duration_since(Instant::now()).min(ONE_TRIP));
            }
            ks::read_rgb_state_now();
            wake();
        });
    }
    fn layers(&self) -> Option<Layers> {
        let colours = super::overlay_profile::layer_colours()?;
        Some(Layers {
            colours: colours.map(|c| [c.r, c.g, c.b]),
            names: super::layer_names::remembered(),
            current: None,
            sweep: super::scene_looks::load_chosen().sweep_layers,
        })
    }
    fn set_layer_colour(&self, layer: usize, colour: [u8; 3]) -> Result<(), String> {
        super::overlay_profile::set_layer_colour(layer, colour).map_err(|e| e.to_string())
    }
    fn set_sweep(&self, on: bool) -> Result<(), String> {
        super::scenes_ui::set_sweep(on)
    }
}

/// What Hideout last said about the page (`ui.visibility`, contract §5.9). A hub that never says
/// leaves it hidden, which reads on changes like a visible one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Shown {
    #[default]
    Hidden,
    Visible,
    Closed,
}

/// One connection's Lighting page.
pub struct Lights {
    /// `None`: the page is drawn from the facts alone (tests that give no desk).
    desk: Option<Box<dyn Desk>>,
    wake: Option<Wake>,
    /// The hub is 1.8 or newer.
    pub hub_1_8: bool,
    /// The hub lets this module use the keyboard.
    pub allowed: bool,
    /// The app that drives the lights in Foxglove's place.
    other_app: Option<String>,
    connected: Option<bool>,
    name: Option<String>,
    source: Option<Source>,
    /// The layer held now.
    layer: Option<u8>,
    shown: Shown,
    draft: Draft,
    /// Changes on their way, the newest of each kind, drawn until the keyboard answers.
    pending: Vec<Change>,
    /// What Try again sends.
    last: Option<Intent>,
    failed: Option<Failure>,
    /// A change was sent and its end hasn't been looked at.
    awaiting: bool,
    custom_open: bool,
    reading: bool,
    /// Another read was asked for while one ran.
    again: bool,
    read_once: bool,
    stale: bool,
    /// The page as last built, kept while it is closed.
    built: Option<LightingView>,
}

impl Default for Lights {
    fn default() -> Self {
        #[cfg(not(test))]
        let desk: Option<Box<dyn Desk>> = Some(Box::new(App));
        #[cfg(test)]
        let desk: Option<Box<dyn Desk>> = None;
        Lights {
            desk,
            wake: None,
            hub_1_8: false,
            // Until the hub says otherwise.
            allowed: true,
            other_app: None,
            connected: None,
            name: None,
            source: None,
            layer: None,
            shown: Shown::default(),
            draft: Draft::default(),
            pending: Vec::new(),
            last: None,
            failed: None,
            awaiting: false,
            custom_open: false,
            reading: false,
            again: false,
            read_once: false,
            stale: false,
            built: None,
        }
    }
}

impl Lights {
    #[cfg(test)]
    pub fn set_desk(&mut self, desk: Box<dyn Desk>) {
        self.desk = Some(desk);
    }

    pub fn set_wake(&mut self, wake: Wake) {
        self.wake = Some(wake);
    }

    /// The page should be drawn again.
    pub fn take_stale(&mut self) -> bool {
        std::mem::take(&mut self.stale)
    }

    pub fn set_other_app(&mut self, app: Option<String>) {
        if self.other_app != app {
            self.other_app = app;
            self.stale = true;
        }
    }

    /// The page for the facts' `connected`, `name`, who draws the lights and the layer held;
    /// `None` with no desk.
    pub fn page(
        &mut self,
        connected: Option<bool>,
        name: Option<String>,
        source: Option<Source>,
        layer: Option<u8>,
    ) -> Option<LightingView> {
        self.desk.as_ref()?;
        let was = std::mem::replace(&mut self.connected, connected);
        self.name = name;
        self.source = source;
        self.layer = layer;
        if connected != Some(true) {
            // Nothing on its way survives the keyboard going.
            self.forget();
        } else if was != Some(true) {
            self.want_read();
        }
        if self.shown != Shown::Closed || self.built.is_none() {
            self.built = self.build();
        }
        self.built.clone()
    }

    fn forget(&mut self) {
        self.draft.sent = None;
        self.pending.clear();
        self.last = None;
        self.failed = None;
        self.awaiting = false;
        self.read_once = false;
    }

    fn build(&self) -> Option<LightingView> {
        let desk = self.desk.as_ref()?;
        let mut card = desk.view();
        // From the report alone: a change on its way is no reading of the keys.
        let preview = (self.connected == Some(true))
            .then(|| desk.preview(card.state.as_ref()))
            .flatten();
        if let Some(state) = &mut card.state {
            draw(state, &self.pending);
        }
        Some(LightingView {
            hub_1_8: self.hub_1_8,
            connected: self.connected,
            name: self.name.clone(),
            changes: true,
            card: Some(card),
            read: self.read_once,
            paused: desk.paused(),
            resumable: true,
            declined: !self.allowed && !desk.openable(),
            other_app: self.other_app.clone(),
            windows: (self.source == Some(Source::Windows)).then(|| {
                if desk.windows_through() {
                    Windows::Through
                } else {
                    Windows::After
                }
            }),
            scene: self.source == Some(Source::Scene),
            failed: self.failed.clone(),
            custom_open: self.custom_open,
            layers: (self.connected == Some(true))
                .then(|| desk.layers())
                .flatten()
                .map(|l| Layers {
                    current: self.layer,
                    ..l
                }),
            preview,
        })
    }

    /// A control of the page was used. `Err` is what the user is told; the hub then puts the
    /// control back.
    pub fn event(&mut self, node: &str, kind: &str, value: &Value) -> Result<(), String> {
        let Some(page) = self.build() else {
            return Ok(());
        };
        // The preview is a picture: a click on it asks for nothing.
        if node == preview::CANVAS {
            return Ok(());
        }
        // Whatever the answer, the page may have been behind.
        self.stale = true;
        if (node, kind) == ("lt-custom", "change") {
            self.custom_open = value.as_bool().ok_or(w::UNKNOWN_CONTROL)?;
            return Ok(());
        }
        let resume = (node, kind) == ("lt-resume", "click");
        let card = refusal(&page, resume)?;
        let Some(desk) = self.desk.as_ref() else {
            return Ok(());
        };
        if resume {
            desk.resume();
            return Ok(());
        }
        // Foxglove's settings, not the keyboard's: nothing is sent, and nothing to try again.
        if let Some(saved) = save_layers(desk.as_ref(), &page, node, kind, value) {
            return saved;
        }
        let intent = if (node, kind) == ("lt-retry", "click") {
            self.last.clone().ok_or(w::NOTHING_TO_RETRY)?
        } else {
            intent(node, kind, value, card)?
        };
        let before = self.draft.sent;
        match desk.act(intent.clone(), card, &mut self.draft) {
            Acted::Sent(ks::Sending::Refused(why)) => {
                self.draft.sent = before;
                return Err(match why {
                    ks::Outcome::Paused => w::REFUSED_PAUSED.into(),
                    ks::Outcome::NoKeyboard => w::REFUSED_AWAY.into(),
                    other => w::send_failed(&other.words()),
                });
            }
            Acted::Sent(ks::Sending::Busy) => {
                self.draft.sent = before;
                return Err(w::BUSY.into());
            }
            Acted::Sent(ks::Sending::Started | ks::Sending::Waiting) => {
                if let Some(change) = lights_draft::change_of(&intent) {
                    self.pending.retain(|c| c.kind() != change.kind());
                    self.pending.push(change);
                }
                self.awaiting = true;
            }
            Acted::Done => {}
            // No control of this page asks for a window.
            Acted::Window(_) => return Ok(()),
        }
        self.last = Some(intent);
        self.failed = None;
        Ok(())
    }

    /// `ui.visibility` for the page: `visible`, `hidden` or `closed`.
    pub fn visibility(&mut self, state: &str) {
        let now = match state {
            "visible" => Shown::Visible,
            "hidden" => Shown::Hidden,
            "closed" => Shown::Closed,
            _ => return,
        };
        let was = std::mem::replace(&mut self.shown, now);
        if now == Shown::Closed {
            self.again = false;
            return;
        }
        if now == Shown::Visible {
            self.stale = true;
            self.want_read();
        } else if was == Shown::Closed {
            self.stale = true;
        }
    }

    /// The app says the lights changed, or a change ended.
    pub fn lights_changed(&mut self) {
        self.want_read();
    }

    fn want_read(&mut self) {
        if self.shown == Shown::Closed {
            return;
        }
        if self.reading {
            self.again = true;
            return;
        }
        let Some(desk) = self.desk.as_ref() else {
            return;
        };
        self.reading = true;
        self.again = false;
        let now = Instant::now();
        let not_before = self
            .draft
            .sent
            .map(|s| s.at + ONE_TRIP)
            .filter(|t| *t > now);
        let wake = self.wake.clone().unwrap_or_else(|| Arc::new(|| {}));
        desk.read(not_before, wake);
    }

    /// A read ended: the change on its way is judged, and the page drawn again.
    pub fn read_done(&mut self) {
        self.reading = false;
        self.read_once = true;
        if self.shown == Shown::Closed {
            return;
        }
        self.stale = true;
        self.judge(Instant::now());
        if std::mem::take(&mut self.again) {
            self.want_read();
        }
    }

    fn judge(&mut self, now: Instant) {
        let Some(desk) = self.desk.as_ref() else {
            return;
        };
        // Still sending: its end says so itself.
        if desk.invoking() {
            return;
        }
        let Some(sent) = &mut self.draft.sent else {
            return;
        };
        // A change that waited behind another went out later than it was asked.
        if let Some(at) = desk.sent_at(sent.change.kind(), now) {
            sent.at = sent.at.max(at);
        }
        let read = desk.last_read();
        let early = read.is_none_or(|r| r.saturating_duration_since(sent.at) < ONE_TRIP);
        if early && now.saturating_duration_since(sent.at) < GIVE_UP {
            // This read may carry the lights from before the change: one more, later.
            self.again = true;
            return;
        }
        let state = desk.view().state;
        let outcome = lights_draft::settle(&mut self.draft, read, now, state.as_ref());
        if outcome == Settled::Waiting {
            return;
        }
        self.pending.clear();
        if !std::mem::take(&mut self.awaiting) {
            return;
        }
        match desk.result() {
            Some((_, end)) if end != ks::Outcome::Done => {
                self.failed = Some(Failure::Failed(end.words()));
            }
            _ if outcome == Settled::Refused && self.connected == Some(true) => {
                self.failed = Some(Failure::WentBack);
            }
            _ => {}
        }
    }
}

/// `changes` drawn onto both halves of `state`.
fn draw(state: &mut RgbState, changes: &[Change]) {
    for c in changes {
        state.left = c.apply(state.left);
        if let Some((right, _)) = &mut state.right {
            *right = c.apply(*right);
        }
    }
}

/// Why `page` can't change anything now, in the order the page itself says it; else its card.
fn refusal(page: &LightingView, resuming: bool) -> Result<&lp::View, String> {
    if page.declined {
        return Err(w::NOT_ALLOWED_LINE.into());
    }
    if page.connected != Some(true) {
        return Err(w::REFUSED_AWAY.into());
    }
    if page.other_app.is_some() {
        return Err(w::OTHER_APP_LINE.into());
    }
    if page.paused && !resuming {
        return Err(w::REFUSED_PAUSED.into());
    }
    let Some(card) = &page.card else {
        return Err(w::NOT_REPORTED_YET.into());
    };
    if card.read_only().is_some() || card.lamp.is_some() {
        return Err(w::SHOWN_ONLY_LINE.into());
    }
    if card.state.is_none() && !page.read {
        return Err(w::NOT_REPORTED_YET.into());
    }
    if !card.controls {
        return Err(w::NO_CONTROL_LINE.into());
    }
    Ok(card)
}

/// What the control `node` asks for with `value`, on the card the page shows.
fn intent(node: &str, kind: &str, value: &Value, card: &lp::View) -> Result<Intent, String> {
    let unknown = || w::UNKNOWN_CONTROL.to_string();
    let number = |max: u16| {
        value
            .as_f64()
            .map(f64::round)
            .filter(|n| (0.0..=f64::from(max)).contains(n))
            .map(|n| n as u16)
            .ok_or_else(unknown)
    };
    // The colour the keyboard has, to change one part of it.
    let colour = || {
        card.state
            .as_ref()
            .map(|s| s.left)
            .filter(|h: &RgbHalf| h.hue < 360 && h.sat <= 100 && h.brightness <= 100)
            .ok_or_else(|| w::NO_COLOUR.to_string())
    };
    let apply = |hue, sat, brightness| Intent::Apply {
        hue,
        sat,
        brightness,
    };
    Ok(match (node, kind) {
        ("lt-on", "change") => Intent::Lights(value.as_bool().ok_or_else(unknown)?),
        ("lt-turn-on", "click") => Intent::Lights(true),
        ("lt-turn-off", "click") => Intent::Lights(false),
        ("lt-effect", "change") => effect(value.as_str().ok_or_else(unknown)?, card)?,
        ("lt-speed", "change") => match number(5)? {
            0 => return Err(unknown()),
            n => Intent::Speed(n as u8),
        },
        ("lt-brightness", "change") => {
            let to = number(100)? as u8;
            let h = colour()?;
            apply(h.hue, h.sat, to)
        }
        ("lt-hue", "change") => {
            let to = number(359)?;
            let h = colour()?;
            apply(to, h.sat, h.brightness)
        }
        ("lt-sat", "change") => {
            let to = number(100)? as u8;
            let h = colour()?;
            apply(h.hue, to, h.brightness)
        }
        ("lt-colour", "change") => {
            let [r, g, b] = value.as_str().and_then(parse_hex).ok_or_else(unknown)?;
            let (hue, sat) = super::accent::hue_sat(r, g, b);
            apply(hue, sat, colour()?.brightness)
        }
        ("lt-palette", "change") => {
            let picked = value.as_str().ok_or_else(unknown)?;
            let palette = palette_file::bundled()
                .iter()
                .find(|p| pal::short(p) == picked)
                .ok_or_else(unknown)?;
            Intent::Palette(palette.name.clone())
        }
        ("lt-stop-scene", "click") => Intent::PaletteStop,
        _ => return Err(unknown()),
    })
}

/// An effect by the name the page offers: the keyboard's own, or one of the palette's.
fn effect(name: &str, card: &lp::View) -> Result<Intent, String> {
    if let Some(i) = lp::EFFECTS.iter().position(|e| *e == name) {
        return u8::try_from(i)
            .map(Intent::Effect)
            .map_err(|_| w::UNKNOWN_CONTROL.into());
    }
    pal::effects(pal::of(&card.palette.chosen))
        .into_iter()
        .find(|k| pal::effect_label(*k) == name)
        .map(Intent::PaletteEffect)
        .ok_or_else(|| w::UNKNOWN_CONTROL.into())
}

/// A control of the Layers section, saved; `None` for any other control.
fn save_layers(
    desk: &dyn Desk,
    page: &LightingView,
    node: &str,
    kind: &str,
    value: &Value,
) -> Option<Result<(), String>> {
    let sweep = node == "lt-sweep";
    let layer = node
        .strip_prefix("lt-layer-")
        .and_then(|n| (0..LAYERS).find(|i| i.to_string() == n));
    if kind != "change" || (!sweep && layer.is_none()) {
        return None;
    }
    let unknown = || w::UNKNOWN_CONTROL.to_string();
    // No section on the page: nothing there to change.
    if page.layers.is_none() {
        return Some(Err(unknown()));
    }
    let (saved, words) = match layer {
        Some(layer) => {
            let Some(colour) = value.as_str().and_then(parse_hex) else {
                return Some(Err(unknown()));
            };
            (desk.set_layer_colour(layer, colour), w::COLOUR_NOT_SAVED)
        }
        None => {
            let Some(on) = value.as_bool() else {
                return Some(Err(unknown()));
            };
            (desk.set_sweep(on), w::SWEEP_NOT_SAVED)
        }
    };
    Some(saved.map_err(|why| {
        eprintln!("Foxglove: Hideout's Lighting page: {why}");
        words.into()
    }))
}

/// `#rrggbb`.
fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let digits = text.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let part = |at: usize| u8::from_str_radix(&digits[at..at + 2], 16).ok();
    Some([part(0)?, part(2)?, part(4)?])
}
