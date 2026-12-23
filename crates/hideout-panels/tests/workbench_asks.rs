// SPDX-License-Identifier: MIT
//! The Workbench's own conversation pages under the hub's card rule (spec v1.55, #2076, slice 2),
//! drawn in egui's headless context from the page vectors the Workbench's tests keep
//! (`workbench-reply-pictures.json`, `workbench-acp.json`) and the real `module.toml` (hub 1.19):
//! a picture's Save a copy and Show file do not stop the page following its end, and a real card
//! that arrives right after a picture is brought into view once and stays in Tab order.

use std::time::{Duration, Instant};

use hideout_contract::module::{Context, Module};
use hideout_contract::panel::Register;
use hideout_panels::egui::{self, Shape};
use hideout_panels::{page_ui, PanelHost, PanelKey};
use serde_json::{json, Value};

const M: &str = "hideout.workbench";
const WIDE: f32 = 1000.0;
/// A short window, so that a card is longer than what the end shows of the page.
const SHORT: f32 = 300.0;
/// A tall one, where the picture and the card are both in sight.
const TALL: f32 = 900.0;

const MANIFEST: &str = include_str!("../../hideout-workbench/module.toml");

/// The Workbench's real manifest.
fn manifest() -> Module {
    Module::parse(MANIFEST, &Context::default()).unwrap()
}

/// The copy of module.toml an installed PC may still hold: the hub reads `hub` from the copy it
/// installed, which an update of a shipped app does not refresh while its version and program
/// stay the same (the real PC's says 1.16). It keeps the layout rule for cards.
fn stale_manifest() -> Module {
    // The real file's own words, with the hub the old copy declared and without what 1.16 had not
    // got (`stop = "end"` needs 1.17).
    assert!(MANIFEST.contains("\nhub = \"1.19\""));
    let old = format!(
        "id = \"{M}\"\nname = \"Workbench\"\nversion = \"0.1.0\"\nkind = \"service\"\n\
         family = \"hideout\"\nhub = \"1.16\"\nrun = [\"hideout-workbench.exe\"]\n"
    );
    Module::parse(&old, &Context::default()).unwrap()
}

/// Which manifest the hub holds for the Workbench.
#[derive(Clone, Copy, Debug)]
enum Held {
    /// The shipped file (hub 1.19): only `asks` makes a card.
    Shipped,
    /// An older installed copy (hub 1.16): the layout rule.
    Stale,
    /// None known: the layout rule.
    None,
}

const HELD: [Held; 3] = [Held::Shipped, Held::Stale, Held::None];

impl Held {
    fn module(self) -> Option<Module> {
        match self {
            Held::Shipped => Some(manifest()),
            Held::Stale => Some(stale_manifest()),
            Held::None => None,
        }
    }
}

fn key() -> PanelKey {
    PanelKey::new(M, "main")
}

fn vector(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The real page of the Workbench's picture vectors: a banner picture with Save a copy.
fn picture_page() -> Value {
    vector("workbench-reply-pictures.json")["pages"]["reply"]["tree"].clone()
}

/// The real card of the ACP vectors that waits for Allow or Deny on a file change, its ids moved
/// to turn 3 so they do not meet the picture page's.
fn approval_card() -> Value {
    let page = vector("workbench-acp.json")["pages"]["cards_waiting"].clone();
    let card = page["children"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "t0-1")
        .unwrap()
        .clone();
    assert_eq!(
        card["props"]["asks"], true,
        "the Workbench's card says it asks"
    );
    serde_json::from_str(&card.to_string().replace("\"t0-1", "\"t3-1")).unwrap()
}

struct Window {
    high: f32,
    ctx: egui::Context,
    host: PanelHost,
    now: Instant,
    seen: Vec<String>,
    placed: Vec<(String, egui::Rect)>,
}

impl Window {
    fn new(tree: Value, high: f32, held: Held) -> Option<Window> {
        let fonts = hideout_panels::render::test_fonts()?;
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        let mut host = PanelHost::default();
        if let Some(m) = held.module() {
            host.set_manifest(m);
            // A module the hub holds a manifest for draws live controls only while it runs.
            host.set_fact(&format!("module.{M}.state"), json!("running"));
        }
        let mut w = Window {
            high,
            ctx,
            host,
            now: Instant::now(),
            seen: Vec::new(),
            placed: Vec::new(),
        };
        let params: Register = serde_json::from_value(json!({"instance": "inst-1", "panels": [
            {"id": "main", "slot": "page", "title": "Main", "icon": "chat", "tree": tree}]}))
        .unwrap();
        assert!(w.host.register(M, "Workbench", None, &params).is_empty());
        w.settle();
        Some(w)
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
                egui::vec2(WIDE, self.high),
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

    fn add_at(&mut self, index: usize, tree: Value) {
        self.patch(json!([{"op": "insert", "node": "conversation", "index": index, "tree": tree}]));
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
    ($tree:expr, $high:expr, $held:expr) => {
        match Window::new($tree, $high, $held) {
            Some(w) => w,
            None => {
                eprintln!("no system font; render test skipped");
                return;
            }
        }
    };
}

/// Where a new card goes in the real page: before the state line, as the app puts it.
fn before_state(page: &Value) -> usize {
    page["children"]
        .as_array()
        .unwrap()
        .iter()
        .position(|c| c["id"] == "wb-state")
        .unwrap()
}

/// The page with a long run of earlier lines in front, so that the end is far from its start.
fn long_page() -> Value {
    let mut page = picture_page();
    let earlier: Vec<Value> = (0..40)
        .map(|i| json!({"type": "label", "id": format!("h{i}"), "props": {"text": format!("Line {i}")}}))
        .collect();
    let kids = page["children"].as_array_mut().unwrap();
    kids.splice(2..2, earlier);
    page
}

#[test]
fn the_workbench_declares_the_hub_that_reads_asks() {
    assert_eq!(manifest().hub, "1.19");
}

/// The picture's buttons sit in a column of their own, so a picture is no card by either rule:
/// whichever manifest the hub holds.
#[test]
fn a_pictures_buttons_do_not_stop_the_page_following_its_end() {
    for held in HELD {
        picture_buttons_keep_following(held);
    }
}

fn picture_buttons_keep_following(held: Held) {
    let mut w = window!(long_page(), SHORT, held);
    assert!(w.shows("Save a copy") && w.at_end(), "{:?}", w.seen);
    // Save a copy, by the keyboard; then the line that says where it went arrives.
    w.tab_to("Save a copy");
    w.key(egui::Key::Enter);
    assert_eq!(w.pressed(), ["t0-1-save"]);
    assert!(w.at_end(), "{:?}", w.seen);
    w.patch(json!([{"op": "insert", "node": "t0-1", "index": 2, "tree":
        {"type": "value", "id": "t0-1-saved", "props": {"value": "Saved as a.png", "tone": "off", "live": true}}}]));
    assert!(
        w.shows("Saved as a.png") && w.at_end() && !w.shows("Jump to latest"),
        "{:?}",
        w.seen
    );
}

/// The approval is a card by its `asks` (shipped manifest) and by its layout (a stale or no
/// manifest): it is brought into view once either way.
#[test]
fn a_real_card_right_after_a_picture_is_shown_once_and_stays_in_tab_order() {
    for held in HELD {
        card_after_a_picture(held);
    }
}

fn card_after_a_picture(held: Held) {
    let mut w = window!(long_page(), SHORT, held);
    assert!(w.shows("Save a copy") && w.at_end());
    let at = before_state(&picture_page()) + 40;
    w.add_at(at, approval_card());
    // The card's start is brought into view (its first line), and the page is off its end.
    let title = |w: &Window| w.seen.iter().any(|t| t.starts_with("Edit src"));
    assert!(title(&w) && !w.at_end(), "{:?}", w.seen);
    // Read on to the buttons: the page follows its end again and does not bring the card up twice.
    w.wheel(-5000.0);
    assert!(w.shows("Allow") && w.at_end(), "{:?}", w.seen);
    w.patch(
        json!([{"op": "insert", "node": "conversation", "index": at + 1, "tree":
        {"type": "label", "id": "later", "props": {"text": "Later line"}}}]),
    );
    assert!(w.shows("Allow") && w.at_end(), "{:?}", w.seen);
}

#[test]
fn tab_goes_from_the_pictures_button_to_the_real_cards_first_button() {
    for held in HELD {
        tab_to_the_card(held);
    }
}

fn tab_to_the_card(held: Held) {
    let page = picture_page();
    let at = before_state(&page);
    let mut w = window!(page, TALL, held);
    w.add_at(at, approval_card());
    assert!(w.shows("Save a copy") && w.shows("Allow"), "{:?}", w.seen);
    // Tab order is tree order: the picture's button, then the card's first button.
    w.tab_to("Save a copy");
    w.key(egui::Key::Tab);
    assert_eq!(w.focused().as_deref(), Some("Allow"), "{:?}", w.seen);
}
