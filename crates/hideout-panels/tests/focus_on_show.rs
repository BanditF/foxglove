// SPDX-License-Identifier: MIT
//! `focus_on_show` (§5.2, v1.54, #2059) in egui's headless context: what appears is announced,
//! and takes the focus only when the keyboard is free, never a control.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use hideout_contract::panel::Register;
use hideout_panels::{egui, page_ui, PanelHost, PanelKey};
use serde_json::{json, Value};

use egui::accesskit::{Live, NodeId};

const M: &str = "example.module";
const Q: &str = "Download 2 GB?";

fn button(id: &str, label: &str) -> Value {
    json!({"type": "button", "id": id, "props": {"label": label}})
}

fn setup() -> Value {
    json!({"type": "button", "id": "setup", "props": {"label": "Set up", "focus_after": "state"}})
}

fn state() -> Value {
    json!({"type": "value", "id": "state", "props": {"value": "Looking", "live": true}})
}

fn heading(id: &str, words: &str) -> Value {
    json!({"type": "markdown", "id": id,
        "props": {"text": format!("## {words}"), "focus_on_show": true}})
}

fn card() -> Value {
    json!({"type": "column", "id": "card", "children": [
        heading("q", Q),
        {"type": "row", "id": "answers", "children": [
            button("download", "Download"), button("later", "Not now")]}]})
}

fn column(id: &str, children: Vec<Value>) -> Value {
    json!({"type": "column", "id": id, "children": children})
}

fn usual() -> Value {
    column("root", vec![setup(), state()])
}

fn add(parent: &str, tree: Value) -> Value {
    json!({"op": "insert", "node": parent, "tree": tree})
}

fn remove(node: &str) -> Value {
    json!({"op": "remove", "node": node})
}

struct Window {
    ctx: egui::Context,
    host: PanelHost,
    start: Instant,
    now: Instant,
    page: PanelKey,
    /// The window has the system focus.
    front: bool,
    /// A hub dialog is up.
    dialog: bool,
    /// A hub menu is open.
    menu: bool,
    /// The panel is in a pop-out, and the main window has the system focus.
    popout: bool,
    /// The focused node of the last frame and its name.
    focus: (NodeId, String),
    /// Each name a polite live region came up with, in order.
    heard: Vec<String>,
    live: HashSet<(NodeId, String)>,
}

impl Window {
    fn new(tree: Value) -> Option<Window> {
        let fonts = hideout_panels::render::test_fonts()?;
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.enable_accesskit();
        let now = Instant::now();
        let mut w = Window {
            ctx,
            host: PanelHost::default(),
            start: now,
            now,
            page: PanelKey::new(M, "main"),
            front: true,
            dialog: false,
            menu: false,
            popout: false,
            focus: (NodeId(0), String::new()),
            heard: Vec::new(),
            live: HashSet::new(),
        };
        w.register("inst-1", tree);
        w.settle();
        Some(w)
    }

    fn register(&mut self, instance: &str, tree: Value) {
        let params: Register = serde_json::from_value(json!({"instance": instance, "panels": [
            {"id": "main", "slot": "page", "title": "Main", "icon": "image", "tree": tree},
            {"id": "other", "slot": "page", "title": "Other", "icon": "image",
             "tree": column("other-root", vec![])}]}))
        .unwrap();
        assert!(self.host.register(M, "Example", None, &params).is_empty());
    }

    fn input(&self, events: Vec<egui::Event>, focused: bool) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 700.0),
            )),
            time: Some((self.now - self.start).as_secs_f64()),
            focused,
            events,
            ..Default::default()
        }
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.now += Duration::from_millis(100);
        let mut input = self.input(events, self.front);
        if self.popout {
            let main = self.input(vec![], true);
            let _ = self.ctx.run(main, |_| {});
            let id = egui::ViewportId::from_hash_of("popout");
            input.viewport_id = id;
            input.viewports.insert(id, Default::default());
            input.focused = false;
        }
        let (host, page) = (&mut self.host, &self.page);
        let (dialog, menu) = (self.dialog, self.menu);
        let out = self.ctx.run(input, |ctx| {
            if menu {
                egui::Popup::open_id(ctx, egui::Id::new("hub-menu"));
            }
            egui::CentralPanel::default().show(ctx, |ui| {
                page_ui(host, ui, page, false);
            });
            if dialog {
                egui::Modal::new(egui::Id::new("hub-dialog")).show(ctx, |ui| {
                    ui.label("Sure?");
                });
            }
        });
        let update = out.platform_output.accesskit_update.unwrap();
        let mut live = HashSet::new();
        let mut name = String::new();
        for (id, node) in &update.nodes {
            let words = node.label().or(node.value()).unwrap_or_default();
            if *id == update.focus {
                name = words.to_string();
            }
            if node.live() == Some(Live::Polite) {
                let entry = (*id, words.to_string());
                if !self.live.contains(&entry) {
                    self.heard.push(entry.1.clone());
                }
                live.insert(entry);
            }
        }
        self.live = live;
        self.focus = (update.focus, name);
    }

    fn settle(&mut self) {
        for _ in 0..8 {
            self.frame(vec![]);
        }
    }

    fn wait(&mut self, seconds: u64) {
        self.now += Duration::from_secs(seconds);
        self.settle();
    }

    fn key(key: egui::Key, pressed: bool, repeat: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn press(&mut self, key: egui::Key) {
        self.frame(vec![Self::key(key, true, false)]);
        self.frame(vec![Self::key(key, false, false)]);
        self.settle();
    }

    fn click(&mut self) {
        let at = egui::pos2(900.0, 650.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![egui::Event::PointerMoved(at), button(true)]);
        self.frame(vec![button(false)]);
        self.settle();
    }

    /// The last input is a key and the focus is nowhere.
    fn keyboard(&mut self) {
        self.press(egui::Key::Tab);
        self.press(egui::Key::Escape);
    }

    fn tab_to(&mut self, name: &str) {
        for _ in 0..12 {
            if self.focus.1 == name {
                return;
            }
            self.press(egui::Key::Tab);
        }
        panic!("Tab never reached {name}");
    }

    /// **Set up** from the keyboard: `focus_after` parks the focus on the state line.
    fn park(&mut self) {
        self.tab_to("Set up");
        self.press(egui::Key::Enter);
        assert_eq!(self.focus.1, "Looking");
        self.host.take_events();
        self.wait(2);
    }

    /// Applies `ops` without drawing.
    fn send(&mut self, ops: Vec<Value>) {
        self.now += Duration::from_millis(100);
        let patch = serde_json::from_value(json!({"panel": self.page.panel, "ops": ops})).unwrap();
        self.host.patch(M, &patch, self.now).unwrap();
    }

    fn patch(&mut self, ops: Vec<Value>) {
        self.send(ops);
        self.settle();
    }

    /// Whether a polite live region says `words` now.
    fn is_live(&self, words: &str) -> bool {
        self.live.iter().any(|(_, w)| w == words)
    }

    fn times_heard(&self, words: &str) -> usize {
        self.heard.iter().filter(|h| *h == words).count()
    }
}

macro_rules! window {
    ($tree:expr) => {
        match Window::new($tree) {
            Some(w) => w,
            None => {
                eprintln!("no system font; render test skipped");
                return;
            }
        }
    };
}

#[test]
fn a_question_that_appears_takes_the_parked_focus() {
    let mut w = window!(usual());
    w.park();
    w.patch(vec![add("root", card())]);
    assert_eq!(w.focus.1, Q);
    // The focus says it: a live region too would have it read twice.
    assert!(!w.is_live(Q));
    assert_eq!(w.times_heard(Q), 0);
    // From the question, Tab reaches the buttons in tree order.
    w.press(egui::Key::Tab);
    assert_eq!(w.focus.1, "Download");
}

#[test]
fn a_text_field_keeps_the_focus() {
    for typed in [false, true] {
        let field = json!({"type": "text_input", "id": "field", "props": {"label": "Name"}});
        let mut w = window!(column("root", vec![field]));
        w.press(egui::Key::Tab);
        if typed {
            w.frame(vec![egui::Event::Text("abc".into())]);
        }
        let had = w.focus.0;
        w.patch(vec![add("root", card())]);
        assert_eq!(w.focus.0, had, "typed: {typed}");
        assert_eq!(w.times_heard(Q), 1);
    }
}

#[test]
fn a_focus_the_user_moved_stays() {
    let mut w = window!(column("root", vec![setup(), state(), button("x", "Other")]));
    w.park();
    w.press(egui::Key::Tab);
    assert_eq!(w.focus.1, "Other");
    w.patch(vec![add("root", card())]);
    assert_eq!(w.focus.1, "Other");
    assert_eq!(w.times_heard(Q), 1);
}

#[test]
fn a_mouse_user_only_hears_it() {
    let mut w = window!(usual());
    w.park();
    w.click();
    let had = w.focus.0;
    w.patch(vec![add("root", card())]);
    assert_eq!(w.focus.0, had);
    assert_eq!(w.times_heard(Q), 1);
}

#[test]
fn a_window_without_the_system_focus_moves_nothing() {
    let mut w = window!(usual());
    w.park();
    w.front = false;
    let had = w.focus.0;
    w.patch(vec![add("root", card())]);
    assert_eq!(w.focus.0, had);
    w.front = true;
    w.settle();
    assert_eq!(w.focus.0, had);
}

#[test]
fn what_arrives_out_of_sight_stays_quiet() {
    let section =
        json!({"type": "section", "id": "more", "props": {"title": "More", "open": false}});
    let tabs = json!({"type": "tabs", "id": "tabs", "children": [
        column("one", vec![]), column("two", vec![])]});
    for (tree, parent) in [(section, "more"), (tabs, "two"), (usual(), "root")] {
        let mut w = window!(column("page", vec![tree]));
        w.keyboard();
        let hidden = parent == "root";
        if hidden {
            w.host.set_shown(Some(&w.page));
            w.page = PanelKey::new(M, "other");
            w.host.set_shown(Some(&w.page));
            w.settle();
        }
        let patch =
            serde_json::from_value(json!({"panel": "main", "ops": [add(parent, card())]})).unwrap();
        w.host.patch(M, &patch, w.now).unwrap();
        w.settle();
        // Shown later.
        if hidden {
            w.page = PanelKey::new(M, "main");
            w.host.set_shown(Some(&w.page));
        } else if parent == "more" {
            w.host.view_mut(&w.page).open.insert("more".into(), true);
        } else {
            w.host
                .view_mut(&w.page)
                .tab
                .insert("tabs".into(), "two".into());
        }
        w.wait(1);
        assert_ne!(w.focus.1, Q, "{parent}");
        assert_eq!(w.times_heard(Q), 0, "{parent}");
    }
}

#[test]
fn a_dialog_or_a_menu_keeps_the_focus() {
    for menu in [false, true] {
        let mut w = window!(usual());
        w.keyboard();
        w.dialog = !menu;
        w.menu = menu;
        w.settle();
        let had = w.focus.0;
        w.patch(vec![add("root", card())]);
        assert_eq!(w.focus.0, had, "menu: {menu}");
        assert_ne!(w.focus.1, Q, "menu: {menu}");
    }
}

#[test]
fn what_was_already_there_is_not_an_appearance() {
    // The first tree after start.
    let mut w = window!(column("root", vec![setup(), state(), card()]));
    w.keyboard();
    assert_eq!(w.times_heard(Q), 0);
    // Registered again, by the same instance and after a restart.
    for instance in ["inst-1", "inst-2"] {
        w.register(instance, column("root", vec![setup(), state(), card()]));
        w.wait(20);
        assert_ne!(w.focus.1, Q, "{instance}");
        assert_eq!(w.times_heard(Q), 0, "{instance}");
    }
    // A patch that only adds the prop.
    let plain = json!({"type": "markdown", "id": "p", "props": {"text": "# Plain"}});
    w.patch(vec![add("root", plain)]);
    w.patch(vec![
        json!({"op": "set", "node": "p", "props": {"focus_on_show": true}}),
    ]);
    assert_ne!(w.focus.1, "Plain");
    assert_eq!(w.times_heard("Plain"), 0);
}

#[test]
fn moves_and_announcements_are_limited() {
    let mut w = window!(usual());
    w.keyboard();
    let mut moves = 0;
    let again = |w: &mut Window, moves: &mut u32| {
        w.patch(vec![add("root", card())]);
        *moves += u32::from(w.focus.1 == Q);
        w.send(vec![remove("card")]);
        w.frame(vec![]);
    };
    for _ in 0..5 {
        again(&mut w, &mut moves);
    }
    assert_eq!(moves, 1);
    for _ in 0..3 {
        w.wait(10);
        again(&mut w, &mut moves);
    }
    assert_eq!(moves, 3, "the fourth is dropped");
    // The user's own key in the panel.
    w.keyboard();
    w.wait(10);
    again(&mut w, &mut moves);
    assert_eq!(moves, 4);
}

#[test]
fn announcements_are_limited() {
    let mut w = window!(usual());
    w.click();
    for _ in 0..4 {
        w.patch(vec![add("root", card())]);
        w.send(vec![remove("card")]);
        w.frame(vec![]);
    }
    assert_eq!(w.times_heard(Q), 1);
    w.wait(5);
    w.patch(vec![add("root", card())]);
    assert_eq!(w.times_heard(Q), 2);
}

#[test]
fn a_held_key_presses_nothing() {
    for key in [egui::Key::Enter, egui::Key::Space] {
        let mut w = window!(usual());
        w.tab_to("Set up");
        w.frame(vec![Window::key(key, true, false)]);
        assert_eq!(w.host.take_events().len(), 1);
        w.send(vec![add("root", card())]);
        for _ in 0..6 {
            w.frame(vec![Window::key(key, true, true)]);
        }
        assert_eq!(w.focus.1, Q, "{key:?}");
        w.press(key);
        let sent = w.host.take_events();
        assert!(sent.is_empty(), "{key:?}: {sent:?}");
    }
}

#[test]
fn of_two_in_one_draw_the_first_takes_the_focus() {
    let mut w = window!(usual());
    w.park();
    let two = column("two", vec![heading("a", "First?"), heading("b", "Second?")]);
    w.patch(vec![add("root", two)]);
    assert_eq!(w.focus.1, "First?");
    assert_eq!(w.times_heard("First?"), 0);
    assert_eq!(w.times_heard("Second?"), 1);
}

#[test]
fn it_wins_over_a_pending_focus_after() {
    // The question drawn before the state line, and after it.
    for place in ["top", "root"] {
        let tree = column("root", vec![column("top", vec![]), state(), setup()]);
        let mut w = window!(tree);
        w.tab_to("Set up");
        w.frame(vec![Window::key(egui::Key::Enter, true, false)]);
        w.send(vec![add(place, card())]);
        w.frame(vec![Window::key(egui::Key::Enter, false, false)]);
        w.settle();
        assert_eq!(w.focus.1, Q, "{place}");
    }
}

#[test]
fn other_nodes_and_other_values_are_ignored() {
    let mut w = window!(usual());
    w.park();
    let asks = |kind: &str, id: &str, mut props: Value, value: Value| {
        props["focus_on_show"] = value;
        json!({"type": kind, "id": id, "props": props})
    };
    let others = column(
        "others",
        vec![
            asks("button", "b", json!({"label": "Go"}), json!(true)),
            asks("value", "v", json!({"value": "Quiet"}), json!(true)),
            asks("label", "l", json!({"text": "Words"}), json!(true)),
            asks("markdown", "y", json!({"text": "# Yes"}), json!("yes")),
            asks(
                "markdown",
                "two",
                json!({"text": "# Two\nlines"}),
                json!(true),
            ),
        ],
    );
    let had = w.focus.0;
    let heard = w.heard.len();
    w.patch(vec![add("root", others)]);
    assert_eq!(w.focus.0, had);
    assert_eq!(w.heard.len(), heard, "{:?}", w.heard);
}

#[test]
fn a_pop_out_behind_the_main_window_moves_nothing() {
    let mut w = window!(usual());
    w.popout = true;
    w.settle();
    w.keyboard();
    let had = w.focus.0;
    w.patch(vec![add("root", card())]);
    assert_eq!(w.focus.0, had);
    assert_ne!(w.focus.1, Q);
    assert_eq!(w.times_heard(Q), 1);
}

fn status(id: &str, words: &str) -> Value {
    json!({"type": "value", "id": id,
        "props": {"value": words, "live": true, "focus_on_show": true}})
}

fn words(id: &str, words: &str) -> Value {
    json!({"op": "set", "node": id, "props": {"value": words}})
}

#[test]
fn a_live_value_takes_the_parked_focus() {
    let mut w = window!(usual());
    w.park();
    w.patch(vec![add("root", status("ask", "Ready to download"))]);
    assert_eq!(w.focus.1, "Ready to download");
    assert!(!w.is_live("Ready to download"));
    assert_eq!(w.times_heard("Ready to download"), 0);
    // New words are news.
    w.patch(vec![words("ask", "Downloading")]);
    assert_eq!(w.times_heard("Downloading"), 1);
}

#[test]
fn a_live_value_over_the_limit_is_quiet_until_its_words_change() {
    let mut w = window!(usual());
    w.click();
    w.patch(vec![add("root", status("a", "First"))]);
    assert_eq!(w.times_heard("First"), 1);
    w.patch(vec![add("root", status("b", "Second"))]);
    w.wait(20);
    assert!(!w.is_live("Second"));
    assert_eq!(w.times_heard("Second"), 0);
    w.patch(vec![words("b", "Third")]);
    assert_eq!(w.times_heard("Third"), 1);
}

#[test]
fn a_focused_question_never_turns_into_a_control() {
    for kind in ["button", "text_input"] {
        let mut w = window!(usual());
        w.park();
        w.patch(vec![add("root", status("ask", "Ready?"))]);
        assert_eq!(w.focus.1, "Ready?");
        let control = json!({"type": kind, "id": "ask", "props": {"label": "Download"}});
        w.register("inst-1", column("root", vec![setup(), state(), control]));
        w.settle();
        w.frame(vec![egui::Event::Text("typed".into())]);
        w.press(egui::Key::Enter);
        w.press(egui::Key::Space);
        let sent = w.host.take_events();
        assert!(sent.is_empty(), "{kind}: {sent:?}");
        let typed = w.host.view_mut(&w.page).text.get("ask").cloned();
        assert_eq!(typed.unwrap_or_default(), "", "{kind}");
    }
}
