//! The key preview: what is coloured, what stays an outline, the line that names it and the
//! caps. No window, no keyboard: a preview is a function of a look and a layout.

use foxglove_link::protocol::{RgbHalf, RgbState};
use hideout_contract::panel::LIMITS;

use super::*;
use crate::foxglove::key_layout::{self, KeyLayout};
use crate::foxglove::lights_live::{self, Report};

/// The user's split keyboard.
fn layout() -> KeyLayout {
    key_layout::resolve(
        Some(&crate::foxglove::fixtures::users_desk::board()),
        &[],
        0,
    )
}

fn half(effect: u8, brightness: u8) -> RgbHalf {
    RgbHalf {
        on: true,
        hue: 26,
        sat: 100,
        brightness,
        effect,
        speed: 3,
    }
}

fn both(h: RgbHalf) -> RgbState {
    RgbState {
        left: h,
        right: Some((h, 0)),
        colour_effects: None,
    }
}

fn live_on(rgb: Option<RgbState>, layout: KeyLayout) -> Live {
    let report = Report {
        connected: true,
        rgb,
        dim: [100, 100],
        windows: None,
        right_apart: false,
    };
    Live {
        look: lights_live::look(&report, None, None, None, None),
        layout,
        clock: None,
        line: String::new(),
        name: String::new(),
        animations: true,
        blocks: false,
    }
}

/// The preview of the keyboard reporting `rgb`.
pub fn sample(rgb: Option<RgbState>) -> Preview {
    of(&live_on(rgb, layout()), rgb.as_ref()).expect("a preview")
}

fn colours(p: &Preview, part: usize) -> Vec<Option<Color32>> {
    p.keys
        .iter()
        .filter(|k| k.part == part)
        .map(|k| k.colour)
        .collect()
}

fn outlines(p: &Preview) -> bool {
    p.keys.iter().all(|k| k.colour.is_none())
}

#[test]
fn a_read_keyboard_fills_every_key_with_its_colour() {
    let p = sample(Some(both(half(0, 68))));
    let board = layout();
    assert_eq!(p.keys.len(), board.part(0).len() + board.part(1).len());
    let first = p.keys[0].colour.expect("a colour");
    assert!(first.r() > first.g() && first.g() > first.b(), "{first:?}");
    assert!(p.keys.iter().all(|k| k.colour == Some(first)));
    assert_eq!(p.line, words::READ);
    // The well and one shape a key.
    assert_eq!(shapes(&p).len(), 1 + p.keys.len());
}

#[test]
fn every_key_is_on_the_canvas() {
    let p = sample(Some(both(half(0, 68))));
    let canvas = Rect::from_min_size(Pos2::ZERO, p.size);
    for k in &p.keys {
        assert!(canvas.contains_rect(k.rect), "{:?} in {canvas:?}", k.rect);
        assert!(k.rect.width() > 4.0 * EDGE, "{:?}", k.rect);
    }
    assert!(p.size.x <= WIDTH && p.size.y <= HEIGHT + 2.0 * PAD);
}

#[test]
fn a_half_nobody_read_is_outlines_only() {
    let mut s = both(half(0, 68));
    s.right = None;
    let p = sample(Some(s));
    assert!(colours(&p, 0).iter().all(Option::is_some));
    assert!(colours(&p, 1).iter().all(Option::is_none));
    assert_eq!(p.line, format!("{}{}", words::READ, words::PARTLY));
    let n = colours(&p, 1).len();
    let edges: Vec<Value> = shapes(&p)
        .into_iter()
        .filter(|s| s["id"].as_str().unwrap().starts_with("lt-preview-1-"))
        .collect();
    assert_eq!(edges.len(), 4 * n);
    assert!(edges
        .iter()
        .all(|e| e["type"] == "rect" && e["props"]["color"] == OUTLINE));
}

#[test]
fn a_brightness_no_keyboard_has_is_never_a_colour() {
    let p = sample(Some(both(half(0, 255))));
    assert!(outlines(&p));
    assert_eq!(p.line, words::NONE);
    let mut one = both(half(0, 68));
    one.right = Some((half(0, 255), 0));
    let p = sample(Some(one));
    assert!(colours(&p, 1).iter().all(Option::is_none));
    assert!(colours(&p, 0).iter().all(Option::is_some));
}

#[test]
fn no_report_is_outlines_only() {
    let p = sample(None);
    assert!(outlines(&p));
    assert_eq!(p.line, words::NONE);
    assert!(shapes(&p)
        .iter()
        .skip(1)
        .all(|s| s["type"] == "rect" && s["props"]["color"] == OUTLINE));
}

#[test]
fn lights_off_are_dark_keys_not_outlines() {
    let mut h = half(1, 68);
    h.on = false;
    let p = sample(Some(both(h)));
    assert!(p.keys.iter().all(|k| k.colour == Some(PLATE)));
    assert_eq!(p.line, words::OFF);
}

#[test]
fn a_moving_effect_is_one_still_picture_and_says_so() {
    let still = sample(Some(both(half(0, 68))));
    let breathe = sample(Some(both(half(1, 68))));
    // Breathe is drawn at its brightest, as bright as the still colour, not on its way down.
    let (peak, solid) = (
        breathe.keys[0].colour.unwrap(),
        still.keys[0].colour.unwrap(),
    );
    assert_eq!(peak.r(), solid.r(), "{peak:?} {solid:?}");
    assert_eq!(breathe.line, format!("{}{}", words::READ, words::MOVING));
    assert_eq!(breathe, sample(Some(both(half(1, 68)))), "no clock in it");
    let swirl = sample(Some(both(half(3, 68))));
    assert!(swirl.keys.iter().any(|k| k.colour != swirl.keys[0].colour));
    assert!(swirl.line.ends_with(words::MOVING));
}

#[test]
fn an_effect_foxglove_cant_draw_is_outlines_only() {
    let p = sample(Some(both(half(6, 68))));
    assert!(outlines(&p));
    assert_eq!(p.line, words::CANNOT_DRAW);
}

#[test]
fn the_line_names_the_drawing_and_is_read_under_it() {
    let p = sample(Some(both(half(0, 68))));
    let [canvas, line] = nodes(&p);
    assert_eq!(canvas["type"], "canvas");
    assert_eq!(canvas["props"]["label"], line["props"]["text"]);
    assert_eq!(line["props"]["text"], p.line.as_str());
    assert!(canvas["props"]["width"].as_f64().unwrap() > 0.0);
    assert!(canvas["props"]["height"].as_f64().unwrap() > 0.0);
}

#[test]
fn a_keyboard_with_no_drawing_has_no_preview() {
    let mut live = live_on(Some(both(half(0, 68))), layout());
    live.blocks = true;
    assert_eq!(of(&live, None), None);
    live.blocks = false;
    live.layout.parts = vec![Vec::new(), Vec::new()];
    assert_eq!(of(&live, None), None);
}

#[test]
fn the_canvas_stays_under_the_shape_cap() {
    assert_eq!(SHAPES, LIMITS.canvas_shapes);
    let mut big = layout();
    let key = big.parts[0][0].clone();
    big.parts = vec![vec![key; 128]; 2];
    // 256 coloured keys fit; as outlines they would not, so there is no preview.
    let rgb = Some(both(half(0, 68)));
    let p = of(&live_on(rgb, big.clone()), rgb.as_ref()).expect("coloured keys fit");
    assert!(shapes(&p).len() <= SHAPES);
    assert_eq!(of(&live_on(None, big), None), None);
}
