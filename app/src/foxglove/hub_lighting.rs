//! Foxglove's **Lighting** page in Hideout (#1696, workbench slice 4): the `lighting` panel as
//! one pure function of a [`LightingView`]. It reads nothing and sends nothing, so every state
//! is tested with no window and no keyboard.
//!
//! The controls are the hub's own (§5.2): their ids are stable, so a new reading is a patch,
//! and a state that shows other controls registers the page again. A reading that is missing is
//! never drawn as a value. All the words are in [`words`].
//!
//! The view is filled and the controls are answered by [`super::hub_lights`].

use foxglove_link::protocol::{RgbHalf, RgbState};
use foxglove_plugin::ui;
use serde_json::{json, Value};

use super::effect_controls::{underglow_in, Showing};
use super::keyboard_settings::STALE_AFTER_S;
use super::lights_page as lp;
use super::lights_palette as pal;
use super::palette_file;

pub mod preview;

/// The panel's id, as `module.toml` declares it.
pub const PANEL: &str = "lighting";
/// Its title.
pub const TITLE: &str = "Lighting";
/// Its icon.
pub const ICON: &str = "lights";
/// The layers with a colour of their own; the last one stands for every layer from there up.
pub const LAYERS: usize = 8;

/// The button that opens the Keyboard page of Foxglove's settings.
pub const OPEN_KEYBOARD: &str = "lt-open-keyboard";
/// The button that opens the Lights page of Foxglove's settings.
pub const OPEN_LIGHTS: &str = "lt-open-lights";
/// "More in Foxglove settings": the Lights page.
pub const MORE: &str = "lt-more";

/// Every sentence and label of the page.
pub mod words {
    pub const INTRO: &str = "Changes show on the keyboard at once.";
    pub const WAITING: &str = "Waiting for the keyboard";
    pub const WAITING_LINE: &str = "This page updates once the keyboard reports.";
    pub const NOT_CONNECTED: &str = "Not connected";
    pub const TURN_ON: &str = "Turn it on or plug it in.";
    pub const OFF: &str = "Off";
    pub const OFF_LINE: &str = "The keyboard's lights are off.";
    /// A lit keyboard whose effect the app doesn't know.
    pub const ON: &str = "On";
    pub const NO_CONTROL: &str = "Can't change these lights";
    pub const NO_CONTROL_LINE: &str = "This keyboard's firmware has no lighting control \
         Foxglove can use. Updating its firmware adds it.";
    pub const NOT_REPORTED: &str = "Lights not reported";
    pub const NOT_REPORTED_LINE: &str =
        "This keyboard's firmware doesn't report its lights. Changes still go to it.";
    pub const SHOWN_ONLY: &str = "Not changed here";
    pub const SHOWN_ONLY_LINE: &str = "Foxglove can't change this keyboard's lights from \
         Hideout yet. Open Foxglove settings to change them.";
    pub const WINDOWS_THROUGH: &str =
        "Windows Dynamic Lighting is drawing the lights. Your changes show through it.";
    pub const WINDOWS_AFTER: &str =
        "Windows Dynamic Lighting is drawing the lights. Your changes show when it lets go.";
    pub const SCENE: &str =
        "A Foxglove scene is drawing the lights. Your change shows when it stops.";
    pub const STOP_SCENE: &str = "Stop scene";
    pub const OTHER_APP: &str = "Another app has the lights";
    pub const OTHER_APP_LINE: &str =
        "Another app in Hideout changes the keyboard's lights now. Change them in that app.";
    pub const PAUSED: &str = "Foxglove is paused, so it isn't changing the lights.";
    pub const RESUME: &str = "Resume Foxglove";
    pub const RESUME_TRAY: &str = "Resume Foxglove from its tray menu.";
    pub const NOT_ALLOWED: &str = "Not allowed";
    pub const NOT_ALLOWED_LINE: &str =
        "Hideout hasn't let Foxglove use the keyboard. Press Allow on Foxglove in Apps.";
    pub const OPEN_APPS: &str = "Open Apps";
    pub const NOT_KEPT: &str = "The keyboard didn't keep that change.";
    pub const TRY_AGAIN: &str = "Try again";
    pub const MORE: &str = "More in Foxglove settings";
    pub const KEYBOARD: &str = "Keyboard";
    pub const LIGHTS: &str = "Lights";
    pub const TURN_LIGHTS_ON: &str = "Turn lights on";
    pub const TURN_LIGHTS_OFF: &str = "Turn lights off";
    pub const EFFECT: &str = "Effect";
    pub const BRIGHTNESS: &str = "Brightness";
    pub const SPEED: &str = "Speed";
    pub const COLOUR: &str = "Colour";
    pub const CUSTOM: &str = "Custom colour";
    pub const HUE: &str = "Hue";
    pub const SATURATION: &str = "Saturation";
    pub const PALETTE: &str = "Palette";
    pub const PALETTE_HELP: &str = "Picks the colours the swatches and palette effects use.";
    pub const LAYERS: &str = "Layers";
    pub const LAYERS_HELP: &str = "Each layer's colour shows in the layer overlay and the \
         layer sweep.";
    pub const SWEEP: &str = "Sweep on layer change";
    pub const SWEEP_HELP: &str = "Shows while a scene runs.";
    pub const COLOUR_NOT_SAVED: &str = "Couldn't save the layer's colour. Try again.";
    pub const SWEEP_NOT_SAVED: &str = "Couldn't save the sweep switch. Try again.";
    /// A missing reading, as a hub before 1.8 is told it in a control's place.
    pub const MISSING: &str = "not reported yet";
    /// A change refused as it was asked: what the page's notice says.
    pub const REFUSED_AWAY: &str = "The keyboard isn't connected. Turn it on or plug it in.";
    pub const REFUSED_PAUSED: &str = "Foxglove is paused. Resume it, then try again.";
    pub const NOT_REPORTED_YET: &str = "The keyboard hasn't reported yet. Try again in a moment.";
    pub const NO_COLOUR: &str =
        "The keyboard hasn't reported its colour yet. Try again once it has.";
    pub const BUSY: &str = "Foxglove is still sending another change. Try again in a moment.";
    pub const UNKNOWN_CONTROL: &str = "That choice isn't on this page now. Pick again.";
    pub const NOTHING_TO_RETRY: &str = "There is nothing to try again. Make the change again.";

    /// A layer's line: "Layer 1 · Nav", or "Layer 2" without a name.
    pub fn layer(number: usize, name: Option<&str>) -> String {
        name.map_or_else(
            || format!("Layer {number}"),
            |name| format!("Layer {number} · {name}"),
        )
    }
    /// The last colour's line: it covers the layers above it too.
    pub fn layers_up(number: usize) -> String {
        format!("Layers {number} and up")
    }
    /// The line of the layer held now.
    pub fn held(line: &str) -> String {
        format!("{line} (now)")
    }
    pub fn own_colours(effect: &str) -> String {
        format!("{effect} makes its own colours. Brightness and speed still apply.")
    }
    pub fn keyboard_title(name: &str) -> String {
        format!("Keyboard: {name}")
    }
    pub fn failed(reason: &str) -> String {
        let reason = reason.trim().trim_end_matches('.');
        format!("Couldn't change the lights: {reason}.")
    }
    pub fn went_back(shows: &str) -> String {
        let shows = if shows == OFF {
            "its lights off"
        } else {
            shows
        };
        format!("{NOT_KEPT} It shows {shows} again.")
    }
    pub fn send_failed(reason: &str) -> String {
        format!("{} Try again.", failed(reason))
    }
}

/// Whether a hub of this version (`"1.8"`, as `initialize` gives it) takes the 1.8 props: a
/// button that `opens` Apps, and a slider with no value. An older hub refuses the whole panel
/// for the first and draws the second at its minimum, so neither is sent to it.
pub fn hub_takes_1_8(version: &str) -> bool {
    let mut parts = version.trim().split('.').map(|p| p.parse::<u32>().ok());
    match (parts.next().flatten(), parts.next().flatten()) {
        (Some(major), Some(minor)) => (major, minor) >= (1, 8),
        _ => false,
    }
}

/// Who draws the lights while Windows Dynamic Lighting holds them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Windows {
    /// Foxglove's picks go through the keyboard's LampArray, so they show at once.
    Through,
    /// Only the keyboard's link: they show when Windows lets go.
    After,
}

/// What became of the last change that didn't happen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The keyboard answered and doesn't show it.
    WentBack,
    /// It couldn't be sent, with the reason.
    Failed(String),
}

/// The layers' colours, as the overlay and the sweep use them.
#[derive(Clone, Debug, PartialEq)]
pub struct Layers {
    pub colours: [[u8; 3]; LAYERS],
    /// The keyboard's names, by layer.
    pub names: Vec<Option<String>>,
    /// The layer held now, if reported.
    pub current: Option<u8>,
    pub sweep: bool,
}

/// Everything the Lighting page says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightingView {
    /// The hub is 1.8 or newer ([`hub_takes_1_8`]).
    pub hub_1_8: bool,
    /// `None`: not reported yet.
    pub connected: Option<bool>,
    pub name: Option<String>,
    /// The app changes the lights from this page.
    pub changes: bool,
    /// The Lights page's own view of the keyboard, with any change on its way drawn in.
    pub card: Option<lp::View>,
    /// The lights have been asked for and answered, or not answered, at least once.
    pub read: bool,
    pub paused: bool,
    /// The page can resume Foxglove itself.
    pub resumable: bool,
    /// Hideout hasn't let Foxglove use the keyboard, and it can't be opened.
    pub declined: bool,
    /// The id of the app that drives the keyboard's lights in Foxglove's place. Never drawn.
    pub other_app: Option<String>,
    pub windows: Option<Windows>,
    /// A scene is drawing the lights.
    pub scene: bool,
    pub failed: Option<Failure>,
    /// The custom colour's sliders are open.
    pub custom_open: bool,
    /// `None`: no Layers section.
    pub layers: Option<Layers>,
    /// The keys in their colours now; `None`: no preview.
    pub preview: Option<preview::Preview>,
}

impl LightingView {
    /// The page from the facts alone, before it can change anything.
    pub fn facts(connected: Option<bool>, name: Option<String>) -> LightingView {
        LightingView {
            connected,
            name,
            ..LightingView::default()
        }
    }
}

/// What the keyboard's lights are, for the page.
enum Body<'a> {
    /// A state line and nothing to change.
    Only {
        value: String,
        tone: &'static str,
        line: String,
        next: Option<Value>,
    },
    Controls(&'a lp::View),
}

fn only(value: &str, tone: &'static str, line: &str, next: Option<Value>) -> Body<'static> {
    Body::Only {
        value: value.into(),
        tone,
        line: line.into(),
        next,
    }
}

fn body(v: &LightingView) -> Body<'_> {
    use words as w;
    // An older hub refuses the panel for `opens: "apps"`; the line names the step anyway.
    let apps = || {
        v.hub_1_8.then(|| {
            ui::button(
                "lt-apps",
                &ui::Button::new(w::OPEN_APPS, ui::Press::Opens("apps")),
            )
        })
    };
    if v.declined {
        return only(w::NOT_ALLOWED, "attention", w::NOT_ALLOWED_LINE, apps());
    }
    match v.connected {
        None => return only(w::WAITING, "neutral", w::WAITING_LINE, None),
        Some(false) => return only(w::NOT_CONNECTED, "off", w::TURN_ON, None),
        Some(true) => {}
    }
    if v.other_app.is_some() {
        return only(w::OTHER_APP, "neutral", w::OTHER_APP_LINE, apps());
    }
    let shown_only = || {
        let open = ui::event_button(OPEN_LIGHTS, super::hub_panels::OPEN);
        only(w::SHOWN_ONLY, "neutral", w::SHOWN_ONLY_LINE, Some(open))
    };
    if !v.changes {
        return shown_only();
    }
    let Some(card) = &v.card else {
        return only(w::WAITING, "neutral", w::WAITING_LINE, None);
    };
    if card.read_only().is_some() || card.lamp.is_some() {
        return shown_only();
    }
    if card.state.is_none() && !v.read {
        return only(w::WAITING, "neutral", w::WAITING_LINE, None);
    }
    if !card.controls {
        let open = ui::event_button(OPEN_KEYBOARD, super::hub_panels::OPEN);
        return only(w::NO_CONTROL, "attention", w::NO_CONTROL_LINE, Some(open));
    }
    Body::Controls(card)
}

/// A brightness the keyboard can have; anything else is no reading.
fn percent(h: &RgbHalf) -> Option<u8> {
    Some(h.brightness).filter(|b| *b <= 100)
}

/// A speed the keyboard can have.
fn speed(h: &RgbHalf) -> Option<u8> {
    Some(h.speed).filter(|s| (1..=5).contains(s))
}

/// The palette effect running as the scene, if one is.
fn palette_effect(card: &lp::View) -> Option<&'static str> {
    card.palette.running.map(pal::effect_label)
}

/// "Breathe · 68 %", "Off"; with no brightness, the effect alone.
fn summary(card: &lp::View, h: &RgbHalf, running: Option<&str>) -> String {
    if !h.on {
        return words::OFF.into();
    }
    let effect = running
        .or_else(|| underglow_in(card.state.as_ref(), h.effect).map(|e| e.name))
        .unwrap_or(words::ON);
    match percent(h) {
        Some(p) => format!("{effect} · {p} %"),
        None => effect.into(),
    }
}

/// The line about the other half, on a split; `None` when there's nothing to say.
fn halves(card: &lp::View, s: &RgbState) -> Option<String> {
    if !card.parts.is_split() {
        return None;
    }
    let other = card.parts.name(1);
    let Some((right, age)) = &s.right else {
        return Some(format!("{other}: not read yet"));
    };
    if *age > STALE_AFTER_S {
        return Some(format!("{other}: last read {age} s ago"));
    }
    let all = card.parts.all();
    let left = &s.left;
    let colour = |h: &RgbHalf| {
        underglow_in(Some(s), h.effect)
            .is_none_or(|e| e.uses_colour())
            .then_some((h.hue, h.sat))
    };
    let (a, b) = (summary(card, left, None), summary(card, right, None));
    if a != b {
        return Some(format!(
            "{}: {a}. {}: {b}.",
            card.parts.short(0),
            card.parts.short(1)
        ));
    }
    if left.on && colour(left) != colour(right) {
        return Some(format!("{} show different colours.", capital(&all)));
    }
    left.on.then(|| format!("{} match.", capital(&all)))
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|first| first.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// The `lighting` panel for `ui.register`.
pub fn panel(v: &LightingView) -> Value {
    ui::panel(PANEL, "page", TITLE, ICON, tree(v))
}

/// A `value` the hub announces when it changes.
fn live(mut node: Value) -> Value {
    node["props"]["live"] = json!(true);
    node
}

/// The page's tree, in reading order.
pub fn tree(v: &LightingView) -> Value {
    let mut kids = Vec::new();
    match body(v) {
        Body::Only {
            value,
            tone,
            line,
            next,
        } => {
            kids.push(live(ui::value("lt-state", &value, tone)));
            kids.push(ui::label("lt-why", &line));
            kids.extend(next);
            // A refusal while the keyboard is there still shows; another try couldn't work.
            if v.connected == Some(true) {
                result(v, None, false, &mut kids);
            }
        }
        Body::Controls(card) => controls(v, card, &mut kids),
    }
    ui::column("lt-page", kids)
}

/// The last change that didn't happen, and **Try again** where another try could work.
fn result(v: &LightingView, shows: Option<String>, retry: bool, kids: &mut Vec<Value>) {
    let Some(failed) = &v.failed else {
        return;
    };
    let line = match failed {
        Failure::WentBack => shows.map_or_else(|| words::NOT_KEPT.into(), |s| words::went_back(&s)),
        Failure::Failed(reason) => words::failed(reason),
    };
    kids.push(live(ui::value("lt-result", &line, "attention")));
    if !retry {
        return;
    }
    let mut retry = ui::event_button("lt-retry", words::TRY_AGAIN);
    retry["props"]["focus_after"] = json!("lt-result");
    kids.push(retry);
}

/// The page when the lights can be changed, or would be if Foxglove weren't paused.
fn controls(v: &LightingView, card: &lp::View, kids: &mut Vec<Value>) {
    use words as w;
    let state = card.state.as_ref();
    let left = state.map(|s| s.left);
    let running = palette_effect(card);
    let shows = state.map(|s| summary(card, &s.left, running));
    let off = left.is_some_and(|h| !h.on);
    if !v.paused {
        kids.push(ui::label("lt-intro", w::INTRO));
    }
    let (value, tone) = match &shows {
        None => (w::NOT_REPORTED.to_string(), "neutral"),
        Some(s) if off => (s.clone(), "off"),
        Some(s) => (s.clone(), "active"),
    };
    kids.push(live(ui::value("lt-state", &value, tone)));
    if let Some(line) = state.and_then(|s| halves(card, s)) {
        kids.push(ui::label("lt-halves", &line));
    }
    if v.paused {
        kids.push(ui::label("lt-why", w::PAUSED));
        kids.push(if v.resumable {
            ui::event_button("lt-resume", w::RESUME)
        } else {
            ui::label("lt-resume-help", w::RESUME_TRAY)
        });
        result(v, shows, false, kids);
        return;
    }
    if state.is_none() {
        kids.push(ui::label("lt-why", w::NOT_REPORTED_LINE));
    } else if off {
        kids.push(ui::label("lt-why", w::OFF_LINE));
    }
    if let Some(windows) = v.windows {
        let line = match windows {
            Windows::Through => w::WINDOWS_THROUGH,
            Windows::After => w::WINDOWS_AFTER,
        };
        kids.push(ui::label("lt-windows", line));
    }
    if v.scene {
        kids.push(ui::label("lt-scene", w::SCENE));
        kids.push(ui::event_button("lt-stop-scene", w::STOP_SCENE));
    }
    result(v, shows, true, kids);
    // A hub before 1.8 gets the page as it was.
    if let Some(p) = v.preview.as_ref().filter(|_| v.hub_1_8) {
        kids.extend(preview::nodes(p));
    }
    kids.push(keyboard(v, card));
    if let Some(layers) = &v.layers {
        kids.push(layer_section(layers, v.hub_1_8));
    }
    kids.push(ui::event_button(MORE, w::MORE));
}

/// The keyboard's own section.
fn keyboard(v: &LightingView, card: &lp::View) -> Value {
    use words as w;
    let title = v
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map_or_else(
            || w::KEYBOARD.to_string(),
            |n| w::keyboard_title(&cut(n, 40)),
        );
    let left = card.state.as_ref().map(|s| s.left);
    let mut kids = Vec::new();
    match left {
        Some(h) => kids.push(ui::toggle("lt-on", w::LIGHTS, h.on)),
        // A switch would claim on or off; two buttons claim neither.
        None => kids.push(ui::row(
            "lt-switch",
            vec![
                ui::event_button("lt-turn-on", w::TURN_LIGHTS_ON),
                ui::event_button("lt-turn-off", w::TURN_LIGHTS_OFF),
            ],
        )),
    }
    if left.is_none_or(|h| h.on) {
        lit(v, card, left.as_ref(), &mut kids);
    }
    ui::section("lt-keyboard", &title, kids)
}

/// The controls of lights that are on, or not reported.
fn lit(v: &LightingView, card: &lp::View, left: Option<&RgbHalf>, kids: &mut Vec<Value>) {
    use words as w;
    let showing = Showing::new(card.state.as_ref());
    let chosen = pal::of(&card.palette.chosen);
    let running = palette_effect(card);
    let mut effects: Vec<&str> = lp::EFFECTS.to_vec();
    effects.extend(pal::effects(chosen).into_iter().map(pal::effect_label));
    let selected = running
        .filter(|r| effects.contains(r))
        .or(showing.effect.map(|e| e.name));
    kids.push(ui::choice("lt-effect", w::EFFECT, selected, &effects));
    if showing.controls.brightness {
        let value = left.and_then(percent);
        kids.push(slider(
            v,
            "lt-brightness",
            w::BRIGHTNESS,
            value.map(f64::from),
            (0.0, 100.0),
            " %",
        ));
    }
    if showing.controls.speed {
        let value = left.and_then(speed);
        kids.push(slider(
            v,
            "lt-speed",
            w::SPEED,
            value.map(f64::from),
            (1.0, 5.0),
            " of 5",
        ));
    }
    match showing.effect.filter(|_| !showing.controls.colour()) {
        Some(e) => kids.push(ui::label("lt-colour-own", &w::own_colours(e.name))),
        None => colour(v, chosen, left, kids),
    }
    let palettes: Vec<String> = palette_file::bundled().iter().map(pal::short).collect();
    let palettes: Vec<&str> = palettes.iter().map(String::as_str).collect();
    kids.push(ui::choice(
        "lt-palette",
        w::PALETTE,
        Some(&pal::short(chosen)),
        &palettes,
    ));
    kids.push(ui::label("lt-palette-help", w::PALETTE_HELP));
}

/// The swatches, and the custom colour's switch and sliders.
fn colour(
    v: &LightingView,
    palette: &palette_file::PaletteFile,
    left: Option<&RgbHalf>,
    kids: &mut Vec<Value>,
) {
    use words as w;
    let swatches: Vec<(String, [u8; 3])> = pal::swatches(palette);
    let hexes: Vec<(&str, String)> = swatches
        .iter()
        .map(|(n, c)| (n.as_str(), hex(*c)))
        .collect();
    let offered: Vec<(&str, &str)> = hexes.iter().map(|(n, c)| (*n, c.as_str())).collect();
    // The keyboard rounds, so a colour near a swatch is that swatch and wears its ring.
    let current = left.filter(|h| h.hue < 360 && h.sat <= 100).map(|h| {
        swatches
            .iter()
            .find(|(_, c)| lp::is_swatch((h.hue, h.sat), *c))
            .map_or_else(|| hex(rgb(h.hue, h.sat)), |(_, c)| hex(*c))
    });
    // A hub before 1.8 draws no words for a colour, and black for one it isn't given.
    if v.hub_1_8 || current.is_some() {
        if !v.hub_1_8 {
            kids.push(ui::label("lt-colour-label", w::COLOUR));
        }
        kids.push(ui::color(
            "lt-colour",
            w::COLOUR,
            current.as_deref(),
            &offered,
            false,
        ));
    } else {
        kids.push(missing("lt-colour", w::COLOUR));
    }
    kids.push(ui::toggle("lt-custom", w::CUSTOM, v.custom_open));
    if v.custom_open {
        let hue = left.map(|h| h.hue).filter(|h| *h < 360);
        let sat = left.map(|h| h.sat).filter(|s| *s <= 100);
        kids.push(slider(
            v,
            "lt-hue",
            w::HUE,
            hue.map(f64::from),
            (0.0, 359.0),
            "°",
        ));
        kids.push(slider(
            v,
            "lt-sat",
            w::SATURATION,
            sat.map(f64::from),
            (0.0, 100.0),
            " %",
        ));
    }
}

/// A slider that sends when let go, in steps of one. With no reading, a hub before 1.8 gets the
/// words in its place: it would draw a handle at the minimum.
fn slider(
    v: &LightingView,
    id: &str,
    label: &str,
    value: Option<f64>,
    (min, max): (f64, f64),
    suffix: &str,
) -> Value {
    if value.is_none() && !v.hub_1_8 {
        return missing(id, label);
    }
    ui::on_release(ui::suffixed(
        ui::stepped(ui::slider(id, label, value, min, max), 1.0),
        suffix,
    ))
}

/// "Brightness: not reported yet", in the place of the control `id`.
fn missing(id: &str, label: &str) -> Value {
    let line = format!("{label}: {}", words::MISSING);
    ui::label(&format!("{id}-missing"), &line)
}

/// The layers' colours and the sweep's switch.
fn layer_section(l: &Layers, hub_1_8: bool) -> Value {
    use words as w;
    let mut kids = vec![ui::label("lt-layers-help", w::LAYERS_HELP)];
    for (i, colour) in l.colours.iter().enumerate() {
        let last = i == LAYERS - 1;
        let line = if last {
            w::layers_up(i)
        } else {
            let name = l.names.get(i).and_then(|n| n.as_deref()).and_then(plain);
            w::layer(i, name.as_deref())
        };
        let now = l
            .current
            .is_some_and(|c| usize::from(c) == i || (last && usize::from(c) > i));
        let line = if now { w::held(&line) } else { line };
        let id = format!("lt-layer-{i}");
        // A hub before 1.8 draws a colour without its words.
        if !hub_1_8 {
            kids.push(ui::label(&format!("{id}-label"), &line));
        }
        let node = ui::color(&id, &line, Some(&hex(*colour)), &[], true);
        // The picker is announced by the line it belongs to.
        kids.push(ui::named(node, &line));
    }
    kids.push(ui::toggle("lt-sweep", w::SWEEP, l.sweep));
    kids.push(ui::label("lt-sweep-help", w::SWEEP_HELP));
    ui::section("lt-layers", w::LAYERS, kids)
}

/// A layer's name as the keyboard stores it, made one short line of plain text: no control or
/// text-direction characters. `None` if nothing is left.
fn plain(name: &str) -> Option<String> {
    let kept: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect();
    let words: Vec<&str> = kept.split_whitespace().collect();
    Some(words.join(" "))
        .filter(|n| !n.is_empty())
        .map(|n| cut(&n, 20))
}

/// `s` cut to `max` characters, with an ellipsis.
fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The keyboard's hue and saturation as a colour at full brightness.
fn rgb(hue: u16, sat: u8) -> [u8; 3] {
    let c: egui::Color32 = egui::ecolor::HsvaGamma {
        h: f32::from(hue) / 360.0,
        s: f32::from(sat) / 100.0,
        v: 1.0,
        a: 1.0,
    }
    .into();
    [c.r(), c.g(), c.b()]
}

#[cfg(test)]
pub mod tests;
