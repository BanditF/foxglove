// SPDX-License-Identifier: MIT
//! The keyboard on a card that asks, drawn in egui's headless context: the focus stays with a
//! card that stays, and never passes to a button of another card.

use std::time::{Duration, Instant};

use hideout_contract::messages::ChildOpened;
use hideout_contract::panel::Register;
use hideout_panels::{egui, page_ui, PanelHost, PanelKey};
use serde_json::{json, Value};

const M: &str = "example.module";

fn shaped(shape: Area, children: Vec<Value>) -> Value {
    let talk = json!({"type": "column", "id": "talk",
        "props": {"follow_end": shape != Area::Plain}, "children": children});
    match shape {
        Area::Page | Area::Plain => talk,
        Area::Pane => json!({"type": "column", "id": "root", "children": [
            {"type": "split", "id": "halves", "children": [
                talk,
                {"type": "column", "id": "side", "children": [label("s", "Side")]}]}]}),
    }
}

fn key() -> PanelKey {
    PanelKey::new(M, "main")
}

fn label(id: &str, text: &str) -> Value {
    json!({"type": "label", "id": id, "props": {"text": text}})
}

/// A column that asks, with the buttons `allow` and `deny`.
fn card(id: &str, allow: &str, deny: &str) -> Value {
    json!({"type": "column", "id": id, "children": [
        label(&format!("{id}-heading"), "Run this command?"),
        {"type": "row", "id": format!("{id}-answers"), "children": [
            {"type": "button", "id": allow, "props": {"label": "Allow"}},
            {"type": "button", "id": deny, "props": {"label": "Deny"}}]}]})
}

fn first() -> Value {
    card("a", "a-allow", "a-deny")
}

fn next() -> Value {
    card("b", "b-allow", "b-deny")
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Area {
    Page,
    Pane,
    /// A page that does not follow its end.
    Plain,
}

const ALL: [Area; 3] = [Area::Page, Area::Pane, Area::Plain];

struct Window {
    ctx: egui::Context,
    host: PanelHost,
    now: Instant,
    /// The page on screen.
    page: PanelKey,
}

impl Window {
    fn new(shape: Area, children: Vec<Value>) -> Option<Window> {
        let fonts = hideout_panels::render::test_fonts()?;
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        let mut w = Window {
            ctx,
            host: PanelHost::default(),
            now: Instant::now(),
            page: key(),
        };
        w.register("inst-1", shaped(shape, children));
        w.settle();
        Some(w)
    }

    fn register(&mut self, instance: &str, tree: Value) {
        let params: Register = serde_json::from_value(json!({"instance": instance, "panels": [
            {"id": "main", "slot": "page", "title": "Main", "icon": "image", "tree": tree}]}))
        .unwrap();
        assert!(self.host.register(M, "Example", None, &params).is_empty());
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.now += Duration::from_millis(100);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 400.0),
            )),
            events,
            ..Default::default()
        };
        let (host, page) = (&mut self.host, &self.page);
        let _ = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                page_ui(host, ui, page, false);
            });
        });
    }

    fn settle(&mut self) {
        for _ in 0..20 {
            self.frame(vec![]);
        }
    }

    fn event(key: egui::Key, pressed: bool, repeat: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn down(&mut self, key: egui::Key) {
        self.frame(vec![Self::event(key, true, false)]);
    }

    fn up(&mut self, key: egui::Key) {
        self.frame(vec![Self::event(key, false, false)]);
        self.settle();
    }

    fn press(&mut self, key: egui::Key) {
        self.down(key);
        self.up(key);
    }

    /// The nodes whose buttons sent a `click` since the last call.
    fn clicked(&mut self) -> Vec<String> {
        self.host
            .take_events()
            .into_iter()
            .map(|e| e.event.node)
            .collect()
    }

    /// Where the node `id` is drawn.
    fn rect(&mut self, id: &str) -> egui::Rect {
        let mut report = None;
        let (host, page) = (&mut self.host, &self.page);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 400.0),
            )),
            ..Default::default()
        };
        let _ = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                report = Some(page_ui(host, ui, page, false));
            });
        });
        report.unwrap().rects[id]
    }

    /// The node among `ids` whose button has the keyboard.
    fn focused(&mut self, ids: &[&str]) -> Option<String> {
        let at = self.ctx.memory(|m| m.focused())?;
        let r = self.ctx.read_response(at)?;
        if r.rect.height() > 60.0 {
            return None;
        }
        ids.iter()
            .find(|id| self.rect(id).contains(r.rect.center()))
            .map(|id| id.to_string())
    }

    /// **Tab** until the button of node `id` has the keyboard.
    fn tab_to(&mut self, id: &str) {
        for _ in 0..12 {
            if self.focused(&[id]).is_some() {
                return;
            }
            self.press(egui::Key::Tab);
        }
        panic!("Tab never reached {id}");
    }

    fn patch(&mut self, ops: Value) {
        self.now += Duration::from_secs(1);
        let patch = serde_json::from_value(json!({"panel": self.page.panel, "ops": ops})).unwrap();
        self.host.patch(M, &patch, self.now).unwrap();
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

fn replace(old: &str, new: Value) -> Value {
    json!([{"op": "remove", "node": old}, {"op": "insert", "node": "talk", "tree": new}])
}

const KEYS: [egui::Key; 2] = [egui::Key::Enter, egui::Key::Space];

#[test]
fn a_new_card_in_an_answered_ones_place_does_not_get_its_focus() {
    // With ids of its own, and with the answered card's ids used again.
    for new in [next(), first(), card("b", "a-allow", "a-deny")] {
        for shape in ALL {
            for press in KEYS {
                let allow = new["children"][1]["children"][0]["id"]
                    .as_str()
                    .unwrap()
                    .to_string();
                let mut w = window!(shape, vec![label("h", "History"), first()]);
                w.tab_to("a-allow");
                w.press(press);
                assert_eq!(w.clicked(), ["a-allow"]);
                w.patch(replace("a", new.clone()));
                // The first frame that draws the new card already has a press in it.
                w.press(press);
                let sent = w.clicked();
                assert!(sent.is_empty(), "{shape:?} {press:?} {allow}: {sent:?}");
                assert_eq!(w.focused(&[&allow]), None, "{shape:?}");
            }
        }
    }
}

#[test]
fn a_key_held_over_the_replacement_does_not_press_the_new_card() {
    for shape in ALL {
        for press in KEYS {
            let mut w = window!(shape, vec![first()]);
            w.tab_to("a-allow");
            w.down(press);
            assert_eq!(w.clicked(), ["a-allow"]);
            w.patch(replace("a", next()));
            for _ in 0..5 {
                w.frame(vec![Window::event(press, true, true)]);
            }
            w.up(press);
            let sent = w.clicked();
            assert!(sent.is_empty(), "{shape:?} {press:?}: {sent:?}");
        }
    }
}

#[test]
fn an_older_card_that_moves_into_the_place_does_not_get_the_focus() {
    for shape in ALL {
        let mut w = window!(shape, vec![first(), next()]);
        w.tab_to("a-allow");
        w.patch(json!([{"op": "remove", "node": "a"}]));
        w.press(egui::Key::Enter);
        let sent = w.clicked();
        assert!(sent.is_empty(), "{shape:?}: {sent:?}");
    }
}

#[test]
fn a_pointer_held_over_the_replacement_does_not_press_the_new_card() {
    for new in [next(), first()] {
        let mut w = window!(Area::Page, vec![first()]);
        let allow = new["children"][1]["children"][0]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let at = w.rect("a-allow").left_center() + egui::vec2(12.0, 0.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        w.frame(vec![egui::Event::PointerMoved(at), button(true)]);
        w.patch(replace("a", new));
        w.frame(vec![]);
        w.frame(vec![button(false)]);
        w.settle();
        let sent = w.clicked();
        assert!(sent.is_empty(), "{allow}: {sent:?}");
    }
}

#[test]
fn a_card_that_stays_keeps_the_focus_and_its_tab_order() {
    for shape in ALL {
        let mut w = window!(shape, vec![first()]);
        w.tab_to("a-allow");
        w.patch(json!([
            {"op": "set", "node": "a-heading", "props": {"text": "Still waiting"}},
            {"op": "insert", "node": "talk", "tree": next()}]));
        w.settle();
        assert_eq!(
            w.focused(&["a-allow"]).as_deref(),
            Some("a-allow"),
            "{shape:?}"
        );
        for id in ["a-deny", "b-allow", "b-deny"] {
            w.press(egui::Key::Tab);
            assert_eq!(w.focused(&[id]).as_deref(), Some(id), "{shape:?}");
        }
        // Moved there by the user after it appeared: the key answers it.
        w.press(egui::Key::Enter);
        assert_eq!(w.clicked(), ["b-deny"], "{shape:?}");
    }
}

#[test]
fn the_user_can_tab_to_a_card_that_replaced_another() {
    for new in [next(), first()] {
        let allow = new["children"][1]["children"][0]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let mut w = window!(Area::Page, vec![first()]);
        w.tab_to("a-allow");
        w.patch(replace("a", new));
        w.settle();
        w.tab_to(&allow);
        w.settle();
        w.press(egui::Key::Enter);
        assert_eq!(w.clicked(), [allow]);
    }
}

#[test]
fn a_new_registration_gives_a_new_card_no_focus() {
    // A new card id over the same button ids; and the same ids from a new instance.
    for (instance, new) in [
        ("inst-1", next()),
        ("inst-1", card("b", "a-allow", "a-deny")),
        ("inst-2", first()),
    ] {
        for shape in ALL {
            let allow = new["children"][1]["children"][0]["id"]
                .as_str()
                .unwrap()
                .to_string();
            let mut w = window!(shape, vec![first()]);
            w.tab_to("a-allow");
            w.register(instance, shaped(shape, vec![new.clone()]));
            w.press(egui::Key::Enter);
            let sent = w.clicked();
            assert!(sent.is_empty(), "{shape:?} {instance} {allow}: {sent:?}");
        }
    }
}

#[test]
fn a_card_registered_again_keeps_the_focus() {
    for shape in ALL {
        let mut w = window!(shape, vec![first()]);
        w.tab_to("a-allow");
        w.register("inst-1", shaped(shape, vec![first(), next()]));
        w.settle();
        w.press(egui::Key::Enter);
        assert_eq!(w.clicked(), ["a-allow"], "{shape:?}");
    }
}

/// A window on a child page of `main`, open with `children`.
fn child_page(shape: Area, children: Vec<Value>) -> Option<Window> {
    let mut w = Window::new(shape, vec![])?;
    w.page = PanelKey::new(M, "main.one");
    assert!(w.host.open_child(&w.page, "One"));
    w.answer(shaped(shape, children));
    Some(w)
}

impl Window {
    /// Answers the `ui.child.open` the host sent last with `tree`.
    fn answer(&mut self, tree: Value) {
        let call = self.host.take_child_calls().pop().unwrap();
        let opened = ChildOpened {
            child: None,
            title: "One".into(),
            tree,
        };
        self.host.child_result(M, call.seq, Ok(opened));
        self.settle();
    }

    /// `ui.child.set` of the page on screen.
    fn set(&mut self, tree: Value) {
        let set = serde_json::from_value(json!({"panel": self.page.panel, "tree": tree})).unwrap();
        self.host.set_child(M, &set);
    }
}

macro_rules! child {
    ($shape:expr, $children:expr) => {
        match child_page($shape, $children) {
            Some(w) => w,
            None => {
                eprintln!("no system font; render test skipped");
                return;
            }
        }
    };
}

/// A card under the first one's button ids, and one whose buttons moved under another parent.
fn reused() -> [Value; 2] {
    let moved = json!({"type": "column", "id": "a", "children": [
        label("a-heading", "Run this one?"),
        {"type": "row", "id": "other-answers", "children": [
            {"type": "button", "id": "a-allow", "props": {"label": "Allow"}},
            {"type": "button", "id": "a-deny", "props": {"label": "Deny"}}]}]});
    [card("b", "a-allow", "a-deny"), moved]
}

#[test]
fn a_child_page_set_with_a_new_card_gives_it_no_focus() {
    for new in reused() {
        for shape in ALL {
            for press in KEYS {
                let mut w = child!(shape, vec![first()]);
                w.tab_to("a-allow");
                w.down(press);
                assert_eq!(w.clicked(), ["a-allow"]);
                w.set(shaped(shape, vec![new.clone()]));
                w.frame(vec![Window::event(press, true, true)]);
                w.up(press);
                w.press(press);
                let sent = w.clicked();
                assert!(sent.is_empty(), "{shape:?} {press:?}: {sent:?}");
            }
        }
    }
}

#[test]
fn a_child_page_set_with_the_same_card_keeps_the_focus() {
    for shape in ALL {
        let mut w = child!(shape, vec![first()]);
        w.tab_to("a-allow");
        w.set(shaped(shape, vec![first(), next()]));
        w.settle();
        w.press(egui::Key::Enter);
        assert_eq!(w.clicked(), ["a-allow"], "{shape:?}");
    }
}

#[test]
fn a_new_instances_child_page_gets_no_focus() {
    for shape in ALL {
        let mut w = child!(shape, vec![first()]);
        w.tab_to("a-allow");
        // No frame between: nothing but the new tree itself can end the focus.
        w.host.module_gone(M, "restarting");
        w.register("inst-2", shaped(shape, vec![]));
        let call = w.host.take_child_calls().pop().unwrap();
        let opened = ChildOpened {
            child: None,
            title: "One".into(),
            tree: shaped(shape, vec![first()]),
        };
        w.host.child_result(M, call.seq, Ok(opened));
        w.press(egui::Key::Enter);
        let sent = w.clicked();
        assert!(sent.is_empty(), "{shape:?}: {sent:?}");
    }
}

#[test]
fn a_refused_queued_insert_leaves_the_focus_where_it_is() {
    let mut w = window!(Area::Page, vec![first()]);
    w.tab_to("a-allow");
    w.patch(json!([{"op": "set", "node": "a-heading", "props": {"text": "Still waiting"}}]));
    // The same moment: held back, and refused when its turn comes, as the card is there.
    let again = serde_json::from_value(json!({"panel": "main", "ops": [
        {"op": "insert", "node": "talk", "tree": first()}]}))
    .unwrap();
    w.host.patch(M, &again, w.now).unwrap();
    w.now += Duration::from_secs(1);
    w.host.flush(w.now);
    w.settle();
    w.press(egui::Key::Enter);
    assert_eq!(w.clicked(), ["a-allow"]);
}

#[test]
fn a_registration_after_a_refused_one_gives_no_focus() {
    let mut w = window!(Area::Page, vec![first()]);
    w.tab_to("a-allow");
    let twice: Register = serde_json::from_value(json!({"instance": "inst-2", "panels": [
        {"id": "main", "slot": "page", "title": "Main", "icon": "image",
         "tree": shaped(Area::Page, vec![first(), first()])}]}))
    .unwrap();
    assert!(!w.host.register(M, "Example", None, &twice).is_empty());
    w.register("inst-2", shaped(Area::Page, vec![first()]));
    w.press(egui::Key::Enter);
    let sent = w.clicked();
    assert!(sent.is_empty(), "{sent:?}");
}
