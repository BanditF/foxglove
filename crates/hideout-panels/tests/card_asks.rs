// SPDX-License-Identifier: MIT
//! `asks` on a column in a `follow_end` area (spec v1.55, #2076), drawn in egui's headless
//! context. A module that declares `hub` 1.19 or later has a card only where a column says it
//! asks, with its buttons at any depth; an older one, or one with no manifest known, keeps the
//! layout rule (a column with a row of buttons of its own) and `asks` is ignored.

use std::time::{Duration, Instant};

use hideout_contract::module::{Context, Module};
use hideout_contract::panel::Register;
use hideout_panels::egui::{self, Shape};
use hideout_panels::{page_ui, PanelHost, PanelKey};
use serde_json::{json, Value};

const M: &str = "example.module";
const WIDE: f32 = 1000.0;
const HIGH: f32 = 400.0;

/// What the host holds of the module's manifest.
#[derive(Clone, Copy, Debug)]
enum Hub {
    /// No manifest (hub-owned pages, tests).
    Unknown,
    Declares(&'static str),
}

const NEW: Hub = Hub::Declares("1.19");
const OLD: [Hub; 3] = [Hub::Unknown, Hub::Declares("1.18"), Hub::Declares("1.0")];

fn manifest(hub: &str) -> Module {
    let text = format!(
        "id = \"{M}\"\nname = \"Example\"\nversion = \"1.0.0\"\nkind = \"service\"\n\
         family = \"third-party\"\nhub = \"{hub}\"\nrun = [\"example.exe\"]\n"
    );
    Module::parse(&text, &Context::default()).unwrap()
}

fn key() -> PanelKey {
    PanelKey::new(M, "main")
}

fn label(id: &str, text: &str) -> Value {
    json!({"type": "label", "id": id, "props": {"text": text}})
}

fn lines(prefix: &str, n: usize) -> Vec<Value> {
    (0..n)
        .map(|i| label(&format!("{prefix}{i}"), &format!("Line {i}")))
        .collect()
}

fn tall(id: &str, rows: usize) -> Value {
    let body: Vec<String> = (0..rows).map(|i| format!("step {i}")).collect();
    json!({"type": "text", "id": id, "props": {"text": body.join("\n"), "mono": true}})
}

fn buttons(id: &str, names: [&str; 2]) -> Value {
    json!({"type": "row", "id": id, "children": [
        {"type": "button", "id": format!("{id}-1"), "props": {"label": names[0]}},
        {"type": "button", "id": format!("{id}-2"), "props": {"label": names[1]}}]})
}

/// A picture with Save a copy and Show file in a row of its own, directly in its column.
fn picture(rows: usize) -> Value {
    json!({"type": "column", "id": "pic", "children": [
        tall("pic-body", rows), buttons("pic-actions", ["Save a copy", "Show file"])]})
}

/// An approval card that says it asks (`asks`, when given), the buttons in a row of their own.
fn card(rows: usize, asks: Option<bool>) -> Value {
    let props = asks.map_or(json!({}), |a| json!({"asks": a}));
    json!({"type": "column", "id": "ask", "props": props, "children": [
        label("heading", "Run this command?"),
        tall("ask-body", rows),
        buttons("answers", ["Allow", "Deny"])]})
}

/// An approval card whose buttons sit two columns down, with no row directly in it.
fn deep_card(rows: usize, asks: Option<bool>) -> Value {
    let mut c = card(rows, asks);
    c["children"][2] = json!({"type": "column", "id": "inner", "children": [
        {"type": "column", "id": "inner2", "children": [buttons("answers", ["Allow", "Deny"])]}]});
    c
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Area {
    Page,
    Pane,
}

fn tree(shape: Area, children: Vec<Value>) -> Value {
    let talk = json!({"type": "column", "id": "talk", "props": {"follow_end": true},
        "children": children});
    match shape {
        Area::Page => talk,
        Area::Pane => json!({"type": "column", "id": "root", "children": [
            {"type": "split", "id": "halves", "children": [
                talk,
                {"type": "column", "id": "side", "children": [label("s", "Side")]}]}]}),
    }
}

struct Window {
    ctx: egui::Context,
    host: PanelHost,
    shape: Area,
    now: Instant,
    seen: Vec<String>,
    placed: Vec<(String, egui::Rect)>,
}

impl Window {
    fn new(shape: Area, hub: Hub, children: Vec<Value>) -> Option<Window> {
        let fonts = hideout_panels::render::test_fonts()?;
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        let mut host = PanelHost::default();
        if let Hub::Declares(v) = hub {
            host.set_manifest(manifest(v));
            // A module the hub holds a manifest for draws live controls only while it runs.
            host.set_fact(&format!("module.{M}.state"), json!("running"));
        }
        let mut w = Window {
            ctx,
            host,
            shape,
            now: Instant::now(),
            seen: Vec::new(),
            placed: Vec::new(),
        };
        w.register(children);
        w.settle();
        Some(w)
    }

    /// Registers the whole page again, as an app does after a restart of its tree.
    fn register(&mut self, children: Vec<Value>) {
        let params: Register = serde_json::from_value(json!({"instance": "inst-1", "panels": [
            {"id": "main", "slot": "page", "title": "Main", "icon": "image",
             "tree": tree(self.shape, children)}]}))
        .unwrap();
        assert!(self.host.register(M, "Example", None, &params).is_empty());
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.now += Duration::from_millis(100);
        let modifiers = events
            .iter()
            .find_map(|e| match e {
                egui::Event::Key { modifiers, .. } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or_default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(WIDE, HIGH),
            )),
            modifiers,
            events,
            ..Default::default()
        };
        let host = &mut self.host;
        let out = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                page_ui(host, ui, &key(), false);
            });
        });
        self.placed.clear();
        for clipped in &out.shapes {
            words(&clipped.shape, clipped.clip_rect, &mut self.placed);
        }
        self.seen = self.placed.iter().map(|p| p.0.clone()).collect();
    }

    fn settle(&mut self) {
        for _ in 0..40 {
            self.frame(vec![]);
        }
    }

    fn key(&mut self, key: egui::Key) {
        let event = |pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![event(true)]);
        self.frame(vec![event(false)]);
        self.settle();
    }

    /// The wheel over the following area; positive `y` goes up.
    fn wheel(&mut self, y: f32) {
        let at = egui::pos2(200.0, 200.0);
        self.frame(vec![
            egui::Event::PointerMoved(at),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, y),
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        self.settle();
    }

    fn patch(&mut self, ops: Value) {
        self.now += Duration::from_secs(1);
        let patch = serde_json::from_value(json!({"panel": "main", "ops": ops})).unwrap();
        self.host.patch(M, &patch, self.now).unwrap();
        self.settle();
    }

    fn add(&mut self, tree: Value) {
        self.patch(json!([{"op": "insert", "node": "talk", "tree": tree}]));
    }

    fn shows(&self, text: &str) -> bool {
        self.seen.iter().any(|w| w == text)
    }

    fn at_end(&self) -> bool {
        self.host.view(&key()).unwrap().at_end
    }

    /// The words of the control that has the keyboard.
    fn focused(&self) -> Option<String> {
        let at = self.ctx.memory(|m| m.focused())?;
        let r = self.ctx.read_response(at)?;
        // A scroll area that overflows takes the keyboard first: that is no control.
        if r.rect.height() > 60.0 {
            return None;
        }
        self.placed
            .iter()
            .find(|(_, rect)| r.rect.contains(rect.center()))
            .map(|(t, _)| t.clone())
    }

    /// **Tab** until the control with `text` has the keyboard.
    fn tab_to(&mut self, text: &str) {
        for _ in 0..12 {
            if self.focused().as_deref() == Some(text) {
                return;
            }
            self.key(egui::Key::Tab);
        }
        panic!("Tab never reached {text}: {:?}", self.focused());
    }

    /// The nodes whose buttons sent an event since the last call.
    fn pressed(&mut self) -> Vec<String> {
        self.host
            .take_events()
            .into_iter()
            .map(|e| e.event.node)
            .collect()
    }
}

fn words(shape: &Shape, clip: egui::Rect, out: &mut Vec<(String, egui::Rect)>) {
    match shape {
        Shape::Vec(all) => all.iter().for_each(|s| words(s, clip, out)),
        Shape::Text(t) => {
            let r = t.galley.rect.translate(t.pos.to_vec2());
            if clip.expand(1.0).contains_rect(r) {
                out.push((t.galley.text().to_string(), r));
            }
        }
        _ => {}
    }
}

macro_rules! window {
    ($shape:expr, $hub:expr, $children:expr) => {
        match Window::new($shape, $hub, $children) {
            Some(w) => w,
            None => {
                eprintln!("no system font; render test skipped");
                return;
            }
        }
    };
}

const SHAPES: [Area; 2] = [Area::Page, Area::Pane];

/// Whether a draw showed `card` from its start: its heading, not yet its buttons, off the end.
fn at_its_start(w: &Window) -> bool {
    w.shows("Run this command?") && !w.shows("Allow") && !w.at_end()
}

/// Whether the page stayed at its end, with the card's buttons in sight.
fn followed(w: &Window) -> bool {
    w.shows("Allow") && w.at_end()
}

#[test]
fn a_picture_with_buttons_keeps_the_page_following_on_1_19() {
    for shape in SHAPES {
        let mut w = window!(shape, NEW, lines("h", 40));
        w.add(picture(60));
        assert!(
            w.shows("Save a copy") && w.at_end(),
            "{shape:?}: {:?}",
            w.seen
        );
        w.add(label("more", "More"));
        assert!(w.shows("More") && w.at_end(), "{shape:?}: {:?}", w.seen);
        // Save a copy, by the keyboard; then the line that says where it went arrives.
        w.tab_to("Save a copy");
        w.key(egui::Key::Enter);
        assert_eq!(w.pressed(), ["pic-actions-1"], "{shape:?}");
        w.add(label("saved", "Saved as a.png"));
        assert!(
            w.shows("Saved as a.png") && w.at_end(),
            "{shape:?}: {:?}",
            w.seen
        );
        assert_eq!(w.focused().as_deref(), Some("Save a copy"), "{shape:?}");
    }
}

#[test]
fn the_same_picture_is_a_card_for_an_older_module_or_none_known() {
    for hub in OLD {
        for shape in SHAPES {
            let mut w = window!(shape, hub, lines("h", 40));
            w.add(picture(60));
            assert!(
                !w.shows("Save a copy") && !w.at_end(),
                "{hub:?} {shape:?}: the page leaves its end: {:?}",
                w.seen
            );
        }
    }
}

#[test]
fn a_column_with_its_own_buttons_and_no_asks_is_no_card_on_1_19() {
    for asks in [None, Some(false)] {
        for shape in SHAPES {
            let mut w = window!(shape, NEW, lines("h", 40));
            w.add(card(60, asks));
            assert!(followed(&w), "{asks:?} {shape:?}: {:?}", w.seen);
            assert!(!w.shows("Jump to latest"));
        }
    }
}

#[test]
fn a_column_that_asks_is_a_card_on_1_19_with_its_buttons_at_any_depth() {
    for shape in SHAPES {
        for make in [card, deep_card] {
            let mut w = window!(shape, NEW, lines("h", 40));
            w.add(make(60, Some(true)));
            assert!(at_its_start(&w), "{shape:?}: {:?}", w.seen);
            // Once: the user reads on to the buttons and the page stays there while it grows.
            w.wheel(-5000.0);
            assert!(followed(&w), "{shape:?}: {:?}", w.seen);
            w.add(label("after", "More"));
            assert!(
                w.shows("Allow") && w.shows("More") && w.at_end(),
                "{shape:?}"
            );
        }
    }
}

#[test]
fn a_card_that_asks_right_after_a_picture_is_shown_from_its_start_once() {
    for shape in SHAPES {
        let mut w = window!(shape, NEW, lines("h", 40));
        w.add(picture(2));
        assert!(w.shows("Save a copy") && w.at_end(), "{shape:?}");
        w.add(card(60, Some(true)));
        assert!(at_its_start(&w), "{shape:?}: {:?}", w.seen);
        w.wheel(-5000.0);
        assert!(followed(&w));
        // The app registers its page again with the same ids: the card is not brought up twice.
        let mut all = lines("h", 40);
        all.extend([picture(2), card(60, Some(true))]);
        w.register(all);
        w.settle();
        assert!(w.shows("Allow") && w.at_end(), "{shape:?}: {:?}", w.seen);
    }
}

#[test]
fn tab_goes_from_the_pictures_buttons_to_the_cards_first_button() {
    for shape in SHAPES {
        let mut w = window!(shape, NEW, {
            let mut all = lines("h", 3);
            all.extend([picture(2), card(2, Some(true))]);
            all
        });
        assert!(
            w.shows("Save a copy") && w.shows("Allow"),
            "{shape:?}: {:?}",
            w.seen
        );
        w.tab_to("Save a copy");
        w.key(egui::Key::Tab);
        assert_eq!(w.focused().as_deref(), Some("Show file"), "{shape:?}");
        w.key(egui::Key::Tab);
        assert_eq!(w.focused().as_deref(), Some("Allow"), "{shape:?}");
    }
}

#[test]
fn bringing_a_card_into_view_leaves_the_keyboard_where_it_is() {
    for shape in SHAPES {
        let mut w = window!(shape, NEW, {
            let mut all = lines("h", 3);
            all.push(picture(2));
            all
        });
        w.tab_to("Save a copy");
        let had = w.ctx.memory(|m| m.focused());
        assert!(had.is_some());
        w.add(card(60, Some(true)));
        w.settle();
        // The move would take the control off screen, so the card waits (§5.2): the page stays
        // at its end, and the keyboard where it was.
        assert!(followed(&w), "{shape:?}: {:?}", w.seen);
        assert_eq!(w.ctx.memory(|m| m.focused()), had, "{shape:?}");
        // The press still reaches the app, whatever the page is doing.
        w.key(egui::Key::Enter);
        assert_eq!(w.pressed(), ["pic-actions-1"], "{shape:?}");
        // Once the keyboard leaves that control, the card comes into view from its start.
        let id = had.unwrap();
        w.ctx.memory_mut(|m| m.surrender_focus(id));
        w.settle();
        assert!(at_its_start(&w), "{shape:?}: {:?}", w.seen);
    }
}

#[test]
fn an_older_module_keeps_the_layout_rule_and_asks_is_ignored() {
    for hub in OLD {
        for shape in SHAPES {
            // A column with a row of its own is a card, whatever `asks` says.
            for asks in [None, Some(false), Some(true)] {
                let mut w = window!(shape, hub, lines("h", 40));
                w.add(card(60, asks));
                assert!(at_its_start(&w), "{hub:?} {shape:?} {asks:?}: {:?}", w.seen);
            }
            // A column that says it asks, with its buttons deeper, is none.
            let mut w = window!(shape, hub, lines("h", 40));
            w.add(deep_card(60, Some(true)));
            assert!(followed(&w), "{hub:?} {shape:?}: {:?}", w.seen);
        }
    }
}

#[test]
fn asks_below_the_area_or_on_another_node_makes_no_card() {
    for shape in SHAPES {
        // A column that asks inside another column is not a direct child of the area.
        let nested = json!({"type": "column", "id": "wrap", "children": [card(60, Some(true))]});
        let mut w = window!(shape, NEW, lines("h", 40));
        w.add(nested);
        assert!(followed(&w), "{shape:?}: {:?}", w.seen);
        // `asks` on a node that is not a column is ignored.
        let mut w = window!(shape, NEW, lines("h", 40));
        w.add(
            json!({"type": "row", "id": "r", "props": {"asks": true}, "children": [
            {"type": "button", "id": "go", "props": {"label": "Go"}}]}),
        );
        assert!(w.shows("Go") && w.at_end(), "{shape:?}: {:?}", w.seen);
    }
}
