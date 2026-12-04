//! The Lighting page's key preview (#1696): the keyboard's keys in the colours its lights have
//! now, on a small `canvas`. The colours are [`lights_live`]'s, on the keyboard's own layout; a
//! key with no reading is an outline only, never a colour. The page has no timer, so a moving
//! effect is drawn as one still picture and the line under the drawing says so. That line is also
//! the drawing's name for screen readers.
//!
//! [`lights_live`]: crate::foxglove::lights_live

use egui::{Color32, Pos2, Rect, Vec2};
use foxglove_link::protocol::{RgbHalf, RgbState};
use foxglove_plugin::ui;
use foxglove_scene::SceneTime;
use serde_json::{json, Value};

use crate::foxglove::led_map_ui::Geometry;
use crate::foxglove::lights_live::State;
use crate::foxglove::lights_live_ui::{lit, Live, PLATE};

pub const CANVAS: &str = "lt-preview";
pub const LINE: &str = "lt-preview-line";

/// The canvas's width, and the most height its keys may take, in the canvas's units.
const WIDTH: f32 = 440.0;
const HEIGHT: f32 = 220.0;
const PAD: f32 = 8.0;
/// How thick an outline's edge is.
const EDGE: f32 = 1.5;
/// The most shapes one canvas holds (contract §5.5).
const SHAPES: usize = 1000;
/// Behind the keys, the same in both themes: an unlit key and an outline both read on it.
const WELL: &str = "#34343c";
const OUTLINE: &str = "#a6a6ae";

pub mod words {
    pub const READ: &str = "Key preview: the lights as last read.";
    pub const OFF: &str = "Key preview: the lights are off.";
    pub const NONE: &str = "Key preview: no colours read, so the keys are outlines.";
    pub const CANNOT_DRAW: &str =
        "Key preview: Foxglove can't draw this effect here, so the keys are outlines.";
    pub const ANOTHER_APP: &str =
        "Key preview: another app sets these lights, so the keys are outlines.";
    pub const WINDOWS: &str = "Key preview: the colours drawn through Windows.";
    pub const PARTLY: &str = " Outlined keys have no reading.";
    pub const MOVING: &str = " The effect moves; this is a still picture.";

    pub fn scene(name: &str) -> String {
        format!("Key preview: the scene {name}.")
    }

    pub fn lease(who: &str) -> String {
        format!("Key preview: {who} shows over your lights.")
    }
}

/// One key: where it is on the canvas, and its colour; `None` with no reading.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub part: usize,
    pub at: usize,
    pub rect: Rect,
    pub colour: Option<Color32>,
}

/// What the preview draws.
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    pub size: Vec2,
    pub keys: Vec<Key>,
    pub line: String,
}

/// Which parts of the drawing the report can't colour. The keyboard's own lights need that half's
/// own report with a brightness a keyboard can have; Windows draws both halves from one pick.
fn unread(state: &State, rgb: Option<&RgbState>, split: bool) -> [bool; 2] {
    let bad = |h: &RgbHalf| h.on && super::percent(h).is_none();
    match (state, rgb) {
        (State::CannotDraw(_), _) => [true, true],
        (State::Keyboard, Some(s)) => [
            bad(&s.left),
            split && s.right.as_ref().is_none_or(|(h, _)| bad(h)),
        ],
        (State::ThroughWindows, Some(s)) => [bad(&s.left); 2],
        _ => [false; 2],
    }
}

fn line(state: &State, keys: &[Key], moving: bool) -> String {
    use words as w;
    if keys.iter().all(|k| k.colour.is_none()) {
        return match state {
            State::CannotDraw(_) => w::CANNOT_DRAW,
            State::AnotherApp => w::ANOTHER_APP,
            _ => w::NONE,
        }
        .into();
    }
    let dark = keys.iter().all(|k| k.colour.is_none_or(|c| c == PLATE));
    let named = |n: &str, otherwise: &str| super::plain(n).unwrap_or_else(|| otherwise.into());
    let mut line = match state {
        State::Lease(who) => w::lease(&named(who, "An app")),
        State::Scene(name) => w::scene(&named(name, "now running")),
        _ if dark => w::OFF.into(),
        State::ThroughWindows => w::WINDOWS.into(),
        _ => w::READ.into(),
    };
    if keys.iter().any(|k| k.colour.is_none()) {
        line.push_str(w::PARTLY);
    }
    if moving && !dark {
        line.push_str(w::MOVING);
    }
    line
}

/// The preview of `live`, drawn from the report `rgb`. `None` when the keyboard has no drawing of
/// its keys, or has more of them than one canvas holds.
pub fn of(live: &Live, rgb: Option<&RgbState>) -> Option<Preview> {
    let layout = &live.layout;
    if live.blocks || layout.parts.iter().all(Vec::is_empty) {
        return None;
    }
    let parts = layout.parts.len().clamp(1, 2);
    let within = Rect::from_min_size(Pos2::ZERO, Vec2::new(WIDTH, HEIGHT));
    let g = Geometry::new(layout, parts as u8, within);
    // The first frame: a breathe at its brightest, and the same drawing every time it is built.
    let colours = live.look.colours(layout, SceneTime(0));
    let unread = unread(&live.look.state, rgb, parts == 2);
    let mut keys = Vec::new();
    for (part, blank) in unread.into_iter().enumerate().take(parts) {
        for (at, k) in g.keys(layout, part).iter().enumerate() {
            let min = g.screen(part, [k.rect.min.x, k.rect.min.y]);
            let max = g.screen(part, [k.rect.max.x, k.rect.max.y]);
            // A canvas can't turn a shape: a turned key is drawn upright, on its centre.
            let rect = Rect::from_min_max(min, max).shrink(g.scale * 0.06);
            let colour = colours
                .get(part)
                .and_then(|c| c.get(at))
                .copied()
                .flatten()
                .filter(|_| !blank)
                .map(|c| if c == Color32::BLACK { PLATE } else { lit(c) });
            keys.push(Key {
                part,
                at,
                rect,
                colour,
            });
        }
    }
    let used = keys.iter().map(|k| k.rect).reduce(|a, b| a.union(b))?;
    let up = Vec2::new(0.0, PAD - used.min.y);
    for k in &mut keys {
        k.rect = k.rect.translate(up);
    }
    let preview = Preview {
        size: Vec2::new(WIDTH, (used.height() + 2.0 * PAD).ceil()),
        line: line(&live.look.state, &keys, live.look.next_frame().is_some()),
        keys,
    };
    (shapes(&preview).len() <= SHAPES).then_some(preview)
}

fn shape(kind: &str, id: String, r: Rect, colour: &str) -> Value {
    let n = |v: f32| (f64::from(v) * 10.0).round() / 10.0;
    json!({"type": kind, "id": id, "props": {
        "x": n(r.min.x), "y": n(r.min.y), "w": n(r.width()), "h": n(r.height()), "color": colour,
    }})
}

/// The canvas's shapes: the well, then a filled key, or the four edges of a key with no reading.
fn shapes(p: &Preview) -> Vec<Value> {
    let mut out = vec![shape(
        "key",
        format!("{CANVAS}-well"),
        Rect::from_min_size(Pos2::ZERO, p.size),
        WELL,
    )];
    for k in &p.keys {
        let id = format!("{CANVAS}-{}-{}", k.part, k.at);
        let r = k.rect;
        match k.colour {
            Some(c) => {
                let hex = super::hex([c.r(), c.g(), c.b()]);
                out.push(shape("key", id, r, &hex));
            }
            None => {
                let across = Vec2::new(r.width(), EDGE);
                let down = Vec2::new(EDGE, r.height());
                for (side, min, size) in [
                    ("top", r.min, across),
                    ("bottom", Pos2::new(r.min.x, r.max.y - EDGE), across),
                    ("left", r.min, down),
                    ("right", Pos2::new(r.max.x - EDGE, r.min.y), down),
                ] {
                    let edge = Rect::from_min_size(min, size);
                    out.push(shape("rect", format!("{id}-{side}"), edge, OUTLINE));
                }
            }
        }
    }
    out
}

/// The drawing, and the line under it that names it.
pub fn nodes(p: &Preview) -> [Value; 2] {
    let canvas = json!({
        "type": "canvas",
        "id": CANVAS,
        "props": {"width": p.size.x, "height": p.size.y, "label": p.line},
        "children": shapes(p),
    });
    [canvas, ui::label(LINE, &p.line)]
}

#[cfg(test)]
pub mod tests;
