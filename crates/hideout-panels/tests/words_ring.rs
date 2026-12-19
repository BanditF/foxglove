// SPDX-License-Identifier: MIT
//! Words that can hold the keyboard focus (a `live` or named `value`, a `focus_on_show` heading)
//! draw the focus ring of a row (#2106), in egui's headless context.

use hideout_contract::panel::Register;
use hideout_panels::render::RING_WIDTH;
use hideout_panels::{egui, page_ui, PanelHost, PanelKey};
use serde_json::json;

use egui::epaint::{ClippedShape, Shape};
use egui::{Color32, Rect};

const M: &str = "example.module";
/// The hub's accents, light and dark.
const ACCENTS: [(bool, Color32); 2] = [
    (false, Color32::from_rgb(0xb8, 0x4a, 0x00)),
    (true, Color32::from_rgb(0xff, 0x8a, 0x2a)),
];
const LONG: &str = "A line long enough that it has to wrap onto a second line in a narrow window, \
    and then a few words more so that it surely does.";

/// The focus rings among `shapes`: unfilled rects stroked at [`RING_WIDTH`] in `accent`, each
/// with what it covers and its clip.
fn rings(shapes: &[ClippedShape], accent: Color32) -> Vec<(Rect, Rect)> {
    shapes
        .iter()
        .filter_map(|c| match &c.shape {
            Shape::Rect(r) if r.stroke.color == accent && r.stroke.width == RING_WIDTH => {
                Some((r.visual_bounding_rect(), c.clip_rect))
            }
            _ => None,
        })
        .collect()
}

/// Where the words that start as `words` are drawn.
fn drawn(shapes: &[ClippedShape], words: &str) -> Rect {
    shapes
        .iter()
        .find_map(|c| match &c.shape {
            Shape::Text(t) if t.galley.text().starts_with(words) => Some(t.visual_bounding_rect()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{words:?} is not drawn"))
}

fn key(key: egui::Key, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn focused_words_wear_the_ring() {
    let Some(fonts) = hideout_panels::render::test_fonts() else {
        eprintln!("no system font; render test skipped");
        return;
    };
    let tree = json!({"type": "column", "id": "root", "children": [
        {"type": "button", "id": "setup", "props": {"label": "Set up", "focus_after": "state"}},
        {"type": "value", "id": "state", "props": {"value": "Looking", "live": true}},
        {"type": "value", "id": "named",
         "props": {"label": "Card", "value": "64 degrees", "name": "Card, 64 degrees"}},
        {"type": "markdown", "id": "q",
         "props": {"text": "## Download it?", "focus_on_show": true}},
        {"type": "value", "id": "long", "props": {"value": LONG, "live": true}},
    ]});
    let params: Register = serde_json::from_value(json!({"instance": "i", "panels": [
        {"id": "main", "slot": "page", "title": "Main", "icon": "image", "tree": tree}]}))
    .unwrap();
    for (dark, accent) in ACCENTS {
        for scale in [1.0_f32, 1.5] {
            let ctx = egui::Context::default();
            ctx.set_fonts(fonts.clone());
            ctx.set_theme(if dark {
                egui::Theme::Dark
            } else {
                egui::Theme::Light
            });
            ctx.all_styles_mut(|s| s.visuals.hyperlink_color = accent);
            let mut host = PanelHost::default();
            assert!(host.register(M, "Example", None, &params).is_empty());
            let page = PanelKey::new(M, "main");
            let mut frame = |events: Vec<egui::Event>| {
                let mut raw = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(420.0, 700.0),
                    )),
                    focused: true,
                    events,
                    ..Default::default()
                };
                raw.viewports
                    .entry(egui::ViewportId::ROOT)
                    .or_default()
                    .native_pixels_per_point = Some(scale);
                ctx.run(raw, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        page_ui(&mut host, ui, &page, false);
                    });
                })
                .shapes
            };
            let mut press = |k: egui::Key| {
                frame(vec![key(k, true)]);
                frame(vec![key(k, false)]);
                for _ in 0..6 {
                    frame(vec![]);
                }
                frame(vec![])
            };
            let check = |shapes: &[ClippedShape], words: &str| {
                let at = format!("{words:?}, dark {dark}, at {scale}");
                let found = rings(shapes, accent);
                assert_eq!(found.len(), 1, "one ring on {at}: {found:?}");
                let (ring, clip) = found[0];
                let text = drawn(shapes, words);
                assert!(ring.contains_rect(text), "{at}: {ring:?} around {text:?}");
                // Outside the words, so it crosses no letter.
                assert!(
                    ring.shrink(RING_WIDTH).contains_rect(text.shrink(1.0)),
                    "{at}: {ring:?} over {text:?}"
                );
                assert!(clip.contains_rect(ring), "{at}: {ring:?} cut by {clip:?}");
            };

            // Nothing has the focus: no ring.
            assert!(rings(&press(egui::Key::Escape), accent).is_empty());
            // The button's own focus is not this ring.
            assert!(rings(&press(egui::Key::Tab), accent).is_empty());
            // `focus_after` from the keyboard lands on the state line.
            check(&press(egui::Key::Enter), "Looking");
            check(&press(egui::Key::Tab), "64 degrees");
            check(&press(egui::Key::Tab), "Download it?");
            check(&press(egui::Key::Tab), "A line long");
        }
    }
}
