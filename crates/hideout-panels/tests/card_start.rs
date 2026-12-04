// SPDX-License-Identifier: MIT
//! A card that asks in a `follow_end` area, drawn in egui's headless context: a long one shows
//! its start before its buttons, once, and the area follows its end again when it is answered.

use std::time::{Duration, Instant};

use hideout_contract::panel::Register;
use hideout_panels::egui::{self, Shape};
use hideout_panels::{page_ui, PanelHost, PanelKey};
use serde_json::{json, Value};

const M: &str = "example.module";
const WIDE: f32 = 1000.0;
const HIGH: f32 = 400.0;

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

/// A column that asks: a heading, a command of `rows` lines and the two buttons.
fn card(rows: usize) -> Value {
    let command: Vec<String> = (0..rows).map(|i| format!("step {i}")).collect();
    json!({"type": "column", "id": "ask", "children": [
        label("heading", "Run this command?"),
        {"type": "text", "id": "command",
         "props": {"text": command.join("\n"), "mono": true}},
        {"type": "row", "id": "answers", "children": [
            {"type": "button", "id": "allow", "props": {"label": "Allow"}},
            {"type": "button", "id": "deny", "props": {"label": "Deny"}}]}]})
}

#[derive(Clone, Copy, PartialEq)]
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
    now: Instant,
    /// The words on screen in the last frame.
    seen: Vec<String>,
    /// Those words with their place and their rows.
    placed: Vec<(String, egui::Rect, usize)>,
    /// The last frame's accessibility tree.
    out: Option<egui::accesskit::TreeUpdate>,
    /// Whether the last frame asked for another one.
    again: bool,
}

impl Window {
    fn new(shape: Area, children: Vec<Value>) -> Option<Window> {
        let fonts = hideout_panels::render::test_fonts()?;
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.enable_accesskit();
        let mut host = PanelHost::default();
        let params: Register = serde_json::from_value(json!({"instance": "inst-1", "panels": [
            {"id": "main", "slot": "page", "title": "Main", "icon": "image",
             "tree": tree(shape, children)}]}))
        .unwrap();
        assert!(host.register(M, "Example", None, &params).is_empty());
        let mut w = Window {
            ctx,
            host,
            now: Instant::now(),
            seen: Vec::new(),
            placed: Vec::new(),
            out: None,
            again: false,
        };
        w.settle();
        Some(w)
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.now += Duration::from_millis(100);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(WIDE, HIGH),
            )),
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
        self.out = out.platform_output.accesskit_update.or(self.out.take());
        self.again = out
            .viewport_output
            .values()
            .any(|v| v.repaint_delay < Duration::from_secs(1));
    }

    /// Where the words `text` are painted, in the last frame.
    fn find(&self, text: &str) -> egui::Pos2 {
        self.painted(text)
            .unwrap_or_else(|| panic!("no {text:?}: {:?}", self.seen))
            .0
            .center()
    }

    fn painted(&self, text: &str) -> Option<(egui::Rect, usize)> {
        self.placed
            .iter()
            .find(|(t, ..)| t == text)
            .map(|(_, r, rows)| (*r, *rows))
    }

    fn rows(&self, text: &str) -> Option<usize> {
        self.painted(text).map(|p| p.1)
    }

    fn right(&self, text: &str) -> f32 {
        self.painted(text).unwrap().0.right()
    }

    /// Where the one text field is.
    fn field(&self) -> egui::Pos2 {
        let update = self.out.as_ref().unwrap();
        let b = update
            .nodes
            .iter()
            .find(|(_, n)| n.role() == egui::accesskit::Role::TextInput)
            .and_then(|(_, n)| n.bounds())
            .expect("a text field");
        egui::pos2((b.x0 + b.x1) as f32 / 2.0, (b.y0 + b.y1) as f32 / 2.0)
    }

    /// The frames of a click at `at`.
    fn click_events(&mut self, at: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![egui::Event::PointerMoved(at), button(true)]);
        self.frame(vec![button(false)]);
    }

    fn click(&mut self, at: egui::Pos2) {
        self.click_events(at);
        self.settle();
    }

    fn press(&mut self, text: &str) {
        let at = self.find(text);
        self.click(at);
    }

    fn settle(&mut self) {
        for _ in 0..40 {
            self.frame(vec![]);
        }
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

    fn remove(&mut self, id: &str) {
        self.patch(json!([{"op": "remove", "node": id}]));
    }

    fn shows(&self, text: &str) -> bool {
        self.seen.iter().any(|w| w == text)
    }

    fn at_end(&self) -> bool {
        self.host.view(&key()).unwrap().at_end
    }

    fn offset(&self, area: &str) -> f32 {
        self.host.view(&key()).unwrap().scroll[area][1]
    }
}

/// The texts that are wholly inside their clip, so on screen.
fn words(shape: &Shape, clip: egui::Rect, out: &mut Vec<(String, egui::Rect, usize)>) {
    match shape {
        Shape::Vec(all) => all.iter().for_each(|s| words(s, clip, out)),
        Shape::Text(t) => {
            let r = t.galley.rect.translate(t.pos.to_vec2());
            if clip.expand(1.0).contains_rect(r) {
                out.push((t.galley.text().to_string(), r, t.galley.rows.len()));
            }
        }
        _ => {}
    }
}

macro_rules! window {
    ($shape:expr, $children:expr) => {
        match Window::new($shape, $children) {
            Some(w) => w,
            None => {
                eprintln!("no system font; render test skipped");
                return;
            }
        }
    };
}

fn key_down(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

fn history_and(card: Value) -> Vec<Value> {
    let mut all = lines("h", 40);
    all.push(card);
    all
}

#[test]
fn a_long_card_opens_at_its_start_with_its_buttons_further_down() {
    for shape in [Area::Page, Area::Pane] {
        let mut w = window!(shape, history_and(card(60)));
        assert!(w.shows("Run this command?"), "{:?}", w.seen);
        assert!(!w.shows("Allow") && !w.at_end());
        assert!(!w.again, "nothing repaints while it waits");
        w.wheel(-5000.0);
        assert!(w.shows("Allow") && w.at_end());
        // Only once: the user stays at the buttons while the area grows.
        w.add(label("after", "More"));
        assert!(w.shows("Allow") && w.shows("More") && w.at_end());
    }
}

#[test]
fn a_long_card_that_arrives_while_following_shows_its_start() {
    for shape in [Area::Page, Area::Pane] {
        let mut w = window!(shape, lines("h", 40));
        assert!(w.at_end());
        w.add(card(60));
        assert!(w.shows("Run this command?"), "{:?}", w.seen);
        assert!(!w.shows("Allow"));
        assert!(!w.again);
        // Answered from where it is read: the area goes back to following.
        w.remove("ask");
        w.add(label("ran", "Ran"));
        assert!(w.shows("Ran") && w.at_end(), "{:?}", w.seen);
        assert!(!w.again);
    }
}

#[test]
fn a_window_that_draws_the_card_for_the_first_time_shows_its_start() {
    for shape in [Area::Page, Area::Pane] {
        let mut w = window!(shape, history_and(card(60)));
        w.wheel(-5000.0);
        assert!(w.shows("Allow"));
        let fonts = hideout_panels::render::test_fonts().unwrap();
        w.ctx = egui::Context::default();
        w.ctx.set_fonts(fonts);
        w.settle();
        assert!(w.shows("Run this command?"), "{:?}", w.seen);
        assert!(!w.shows("Allow") && !w.again);
    }
}

#[test]
fn an_answered_card_replaced_by_a_long_record_still_ends_at_the_end() {
    let mut w = window!(Area::Page, lines("h", 40));
    w.add(card(60));
    w.patch(json!([
        {"op": "remove", "node": "ask"},
        {"op": "insert", "node": "talk", "tree": {"type": "column", "id": "record",
         "children": lines("r", 60)}},
        {"op": "insert", "node": "talk", "tree": label("ran", "Ran")}]));
    assert!(w.shows("Ran") && w.at_end(), "{:?}", w.seen);
    assert!(!w.again);
}

#[test]
fn a_short_card_stays_at_the_end() {
    let mut w = window!(Area::Page, lines("h", 40));
    w.add(card(2));
    assert!(w.shows("Run this command?") && w.shows("Allow") && w.at_end());
}

#[test]
fn a_user_who_scrolled_up_is_left_there() {
    let mut w = window!(Area::Page, lines("h", 80));
    w.wheel(600.0);
    let at = w.offset("talk");
    w.add(card(60));
    assert_eq!(w.offset("talk"), at);
    // Read down to from above, its start has been on screen: it is not brought up.
    for _ in 0..30 {
        w.wheel(-150.0);
    }
    w.add(label("after", "More"));
    assert!(w.at_end() && w.shows("Allow"));
}

/// A second card, told apart by its heading.
fn second(rows: usize) -> Value {
    let mut c = card(rows);
    c["id"] = json!("ask2");
    c["children"][0] = label("heading2", "And this one?");
    c["children"][1]["id"] = json!("command2");
    c["children"][2] = json!({"type": "row", "id": "answers2", "children": [
        {"type": "button", "id": "allow2", "props": {"label": "Allow too"}}]});
    c
}

#[test]
fn a_card_that_waited_behind_another_shows_its_start() {
    // It comes while the first is read, or with it.
    for together in [false, true] {
        for shape in [Area::Page, Area::Pane] {
            let mut w = window!(shape, lines("h", 40));
            if together {
                w.patch(json!([
                    {"op": "insert", "node": "talk", "tree": card(60)},
                    {"op": "insert", "node": "talk", "tree": second(25)}]));
            } else {
                w.add(card(60));
                w.add(second(25));
            }
            // Whichever is shown first, answering it brings up the start of the other.
            let first = w.shows("Run this command?");
            let (answered, heading, button) = if first {
                ("ask", "And this one?", "Allow too")
            } else {
                ("ask2", "Run this command?", "Allow")
            };
            assert!(first || w.shows("And this one?"), "{:?}", w.seen);
            w.remove(answered);
            assert!(w.shows(heading), "{together}: {:?}", w.seen);
            assert!(!w.shows(button) && !w.again, "{together}: {:?}", w.seen);
        }
    }
}

#[test]
fn a_card_that_comes_back_under_the_same_id_shows_its_start() {
    let mut w = window!(Area::Page, lines("h", 40));
    w.add(card(60));
    w.remove("ask");
    w.add(card(60));
    assert!(
        w.shows("Run this command?") && !w.shows("Allow"),
        "{:?}",
        w.seen
    );
}

#[test]
fn a_node_asked_for_that_is_not_there_does_not_hold_cards_back() {
    for target in ["page#nowhere", "settings"] {
        let mut w = window!(Area::Page, lines("h", 40));
        w.host.navigate(M, target);
        w.settle();
        w.add(card(60));
        assert!(w.shows("Run this command?"), "{target}: {:?}", w.seen);
        assert!(!w.shows("Allow"), "{target}");
    }
}

#[test]
fn a_node_asked_for_wins_over_a_card_that_comes_with_it() {
    let mut w = window!(Area::Page, lines("h", 40));
    w.host.navigate(M, "page#h3");
    w.add(card(60));
    assert!(w.shows("Line 3") && !w.at_end(), "{:?}", w.seen);
}

#[test]
fn a_long_proposed_change_opens_at_its_start() {
    for shape in [Area::Page, Area::Pane] {
        let mut w = window!(shape, lines("h", 40));
        let changed: Vec<Value> = (0..60)
            .map(|i| json!(["add", format!("line {i}")]))
            .collect();
        let mut change = card(2);
        change["children"][1] = json!({"type": "diff", "id": "command",
            "props": {"name": "Changes", "lines": changed}});
        w.add(change);
        assert!(w.shows("Run this command?"), "{:?}", w.seen);
        assert!(!w.shows("Allow") && !w.at_end() && !w.again);
        w.wheel(-5000.0);
        assert!(w.shows("Allow") && w.at_end());
    }
}

const JUMP: &str = "Jump to latest";

#[test]
fn an_area_away_from_its_end_offers_the_way_there() {
    for shape in [Area::Page, Area::Pane] {
        let mut w = window!(shape, lines("h", 40));
        assert!(!w.shows(JUMP), "at the end");
        w.add(card(60));
        assert!(w.shows(JUMP) && !w.shows("Allow"), "{:?}", w.seen);
        w.press(JUMP);
        assert!(w.shows("Allow") && w.at_end(), "{:?}", w.seen);
        assert!(!w.shows(JUMP) && !w.again);
        // It follows again.
        w.add(label("after", "More"));
        assert!(w.shows("More") && w.at_end(), "{:?}", w.seen);
        w.wheel(600.0);
        assert!(w.shows(JUMP), "scrolled up");
    }
}

#[test]
fn a_jump_reaches_content_that_grew_with_it() {
    let mut w = window!(Area::Page, lines("h", 80));
    w.wheel(600.0);
    let at = w.find(JUMP);
    w.click_events(at);
    // Grows between the press and the draw that moves.
    let patch = serde_json::from_value(json!({"panel": "main", "ops":
        [{"op": "insert", "node": "talk",
          "tree": {"type": "column", "id": "grown", "children": lines("g", 30)}}]}))
    .unwrap();
    w.host.patch(M, &patch, w.now).unwrap();
    w.settle();
    assert!(w.at_end() && w.shows("Line 29"), "{:?}", w.seen);
    w.add(label("after", "More"));
    assert!(w.shows("More") && w.at_end(), "{:?}", w.seen);
}

fn field() -> Value {
    json!({"type": "text_input", "id": "message", "props": {"label": "Message"}})
}

#[test]
fn a_card_waits_while_the_user_types_below_it() {
    for shape in [Area::Page, Area::Pane] {
        for escape in [true, false] {
            let mut w = window!(shape, {
                let mut all = lines("h", 40);
                all.push(field());
                all
            });
            // A blinking caret asks for frames of its own.
            w.ctx.style_mut(|s| s.visuals.text_cursor.blink = false);
            let at = w.field();
            w.click(at);
            assert!(w.ctx.memory(|m| m.focused()).is_some());
            // Before the field, as an approval comes above the composer.
            w.patch(json!([{"op": "insert", "node": "talk", "index": 40, "tree": card(60)}]));
            assert!(w.at_end() && !w.shows("Run this command?"), "{:?}", w.seen);
            assert!(!w.again);
            if escape {
                w.frame(vec![key_down(egui::Key::Escape)]);
                w.settle();
            } else {
                w.click(egui::pos2(WIDE / 4.0, 30.0));
            }
            assert!(w.shows("Run this command?"), "{escape}: {:?}", w.seen);
            assert!(!w.shows("Allow") && !w.again);
        }
    }
}

#[test]
fn a_field_outside_the_area_does_not_hold_a_card_back() {
    let mut w = window!(Area::Pane, lines("h", 40));
    w.patch(json!([{"op": "insert", "node": "side", "tree": field()}]));
    let at = w.field();
    w.click(at);
    assert!(w.ctx.memory(|m| m.focused()).is_some());
    w.add(card(60));
    assert!(w.shows("Run this command?"), "{:?}", w.seen);
}

/// How many rows end with the mark of a line that goes on.
fn marks(w: &Window) -> usize {
    w.seen.iter().filter(|t| *t == "\u{21a9}").count()
}

#[test]
fn only_mono_text_that_wraps_gives_up_room_for_the_mark() {
    let mut w = window!(Area::Page, vec![]);
    // The widest line of one glyph that fits the whole width.
    let mut fits = 0;
    for n in 50..250 {
        w.patch(json!([{"op": "insert", "node": "talk", "tree":
            {"type": "text", "id": "wide", "props": {"text": "m".repeat(n), "mono": true}}}]));
        let whole = w.shows(&"m".repeat(n));
        let rows = w.rows(&"m".repeat(n));
        w.remove("wide");
        if rows != Some(1) {
            break;
        }
        assert!(whole && marks(&w) == 0);
        fits = n;
    }
    assert!(fits > 0);
    // The last one that fits used the room a mark would take.
    let right = {
        w.patch(json!([{"op": "insert", "node": "talk", "tree":
            {"type": "text", "id": "wide", "props": {"text": "m".repeat(fits), "mono": true}}}]));
        w.right(&"m".repeat(fits))
    };
    let glyph = right / fits as f32;
    assert!(WIDE - right < glyph + 24.0, "{fits}: {right}");
    w.remove("wide");
    w.add(json!({"type": "text", "id": "long",
        "props": {"text": "m".repeat(fits * 2), "mono": true}}));
    assert!(marks(&w) >= 1, "{:?}", w.seen);
}

#[test]
fn a_column_without_buttons_is_not_a_card() {
    let mut w = window!(Area::Page, lines("h", 40));
    w.add(json!({"type": "column", "id": "record", "children": lines("r", 60)}));
    assert!(w.at_end());
}
