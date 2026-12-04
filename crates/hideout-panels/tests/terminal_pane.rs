// SPDX-License-Identifier: MIT
//! The v1.35 page additions (§5.2, §5.4, #1698): `send` on a one-line field, `rows` on a
//! streamed text, `keys` on `tabs` and a button that opens `here#<node>`. Window-free; all text
//! is made up.
use std::collections::HashMap;

use egui::{Event, Key, Modifiers, Rect};
use hideout_contract::messages::ChildOpened;
use hideout_contract::panel::Register;
use hideout_panels::{page_ui, Go, PanelHost, PanelKey};
use serde_json::{json, Value};

const M: &str = "an.app";
/// A field of the hub's, outside the page.
const OUTSIDE: &str = "outside";

fn key() -> PanelKey {
    PanelKey::new(M, "page")
}

fn params(tree: &Value) -> Register {
    serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "page", "slot": "page", "title": "T", "icon": "mic", "tree": tree}]}))
    .unwrap()
}

fn field(id: &str, label: &str) -> Value {
    json!({"type": "text_input", "id": id, "props": {"label": label, "send": "Run"}})
}

fn column(id: &str, title: &str, children: Value) -> Value {
    json!({"type": "column", "id": id, "props": {"title": title}, "children": children})
}

/// Three tabs under a field that stands outside them; the third starts with the command field.
fn keyed() -> Value {
    json!({"type": "column", "id": "root", "children": [
        field("note", "Note"),
        {"type": "tabs", "id": "views", "props": {"keys": true, "report": true}, "children": [
            column("one", "One", json!([{"type": "label", "id": "l1", "props": {"text": "one"}}])),
            column("two", "Two", json!([{"type": "label", "id": "l2", "props": {"text": "two"}}])),
            column("three", "Three", json!([
                {"type": "label", "id": "l3", "props": {"text": "three"}},
                field("command", "Command"),
                field("second", "Second")])),
        ]},
        field("after", "After")]})
}

/// What the hub draws around the page in one frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Around {
    #[default]
    Nothing,
    Dialog,
    Menu,
}

struct Page {
    ctx: egui::Context,
    host: PanelHost,
    key: PanelKey,
    width: f32,
    height: f32,
    around: Around,
    outside: String,
    focus_outside: bool,
    rects: HashMap<String, Rect>,
    go: Vec<Go>,
    /// The digit keys the page left in the last frame's input.
    left: Vec<Key>,
    words: Vec<String>,
    time: f64,
}

impl Page {
    fn new(tree: Value) -> Option<Page> {
        let mut host = PanelHost::default();
        let rejected = host.register(M, "An app", None, &params(&tree));
        assert!(rejected.is_empty(), "{rejected:?}");
        Page::of(host, key())
    }

    fn of(mut host: PanelHost, key: PanelKey) -> Option<Page> {
        let Some(fonts) = hideout_panels::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return None;
        };
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.enable_accesskit();
        host.set_visible(std::slice::from_ref(&key));
        host.take_visibility();
        let mut page = Page {
            ctx,
            host,
            key,
            width: 900.0,
            height: 700.0,
            around: Around::Nothing,
            outside: String::new(),
            focus_outside: false,
            rects: HashMap::new(),
            go: Vec::new(),
            left: Vec::new(),
            words: Vec::new(),
            time: 0.0,
        };
        page.settle();
        page.host.take_events();
        Some(page)
    }

    fn frame(&mut self, events: Vec<Event>) {
        // Far enough apart that two presses are not a double click.
        self.time += 0.5;
        let modifiers = events
            .iter()
            .find_map(|e| match e {
                Event::Key { modifiers, .. } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or_default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.width, self.height),
            )),
            time: Some(self.time),
            focused: true,
            modifiers,
            events,
            ..Default::default()
        };
        let mut report = None;
        let out = self.ctx.run(input, |ctx| {
            egui::TopBottomPanel::top("hub").show(ctx, |ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut self.outside).id_salt(OUTSIDE));
                if std::mem::take(&mut self.focus_outside) {
                    r.request_focus();
                }
                if self.around == Around::Menu {
                    egui::Popup::from_response(&r)
                        .open_memory(Some(egui::SetOpenCommand::Bool(true)))
                        .show(|ui| ui.label("a menu"));
                }
            });
            egui::CentralPanel::default().show(ctx, |ui| {
                report = Some(page_ui(&mut self.host, ui, &self.key, false));
                self.left = ui.input(|i| {
                    i.events
                        .iter()
                        .filter_map(|e| match e {
                            Event::Key {
                                key, pressed: true, ..
                            } => Some(*key),
                            _ => None,
                        })
                        .collect()
                });
            });
            if self.around == Around::Dialog {
                egui::Modal::new(egui::Id::new("a dialog")).show(ctx, |ui| ui.label("Sure?"));
            }
        });
        let report = report.unwrap();
        self.rects = report.rects;
        self.go.extend(report.go);
        if let Some(update) = out.platform_output.accesskit_update {
            self.words = update
                .nodes
                .iter()
                .flat_map(|(_, n)| [n.label(), n.value()])
                .flatten()
                .map(String::from)
                .collect();
        }
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.frame(vec![]);
        }
    }

    fn click(&mut self, rect: &str) {
        let at = self.rects[rect].center();
        for pressed in [true, false] {
            self.frame(vec![
                Event::PointerMoved(at),
                Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ]);
        }
        self.settle();
    }

    /// A press as egui-winit gives it: the key, then the character it typed, if any.
    fn press(&mut self, key: Key, physical: Option<Key>, modifiers: Modifiers, typed: &str) {
        let event = |pressed| Event::Key {
            key,
            physical_key: physical,
            pressed,
            repeat: false,
            modifiers,
        };
        let mut down = vec![event(true)];
        if !typed.is_empty() {
            down.push(Event::Text(typed.into()));
        }
        self.frame(down);
        let left = self.left.clone();
        self.frame(vec![event(false)]);
        self.settle();
        self.left = left;
    }

    fn enter(&mut self) {
        self.press(Key::Enter, None, Modifiers::NONE, "");
    }

    fn alt(&mut self, key: Key, typed: &str) {
        self.press(key, Some(key), Modifiers::ALT, typed);
    }

    fn type_text(&mut self, text: &str) {
        self.frame(vec![Event::Text(text.into())]);
        self.frame(vec![]);
    }

    fn typed(&self, node: &str) -> &str {
        self.host
            .view(&self.key)
            .and_then(|v| v.text.get(node))
            .map_or("", String::as_str)
    }

    fn tab(&self, node: &str) -> &str {
        self.host
            .view(&self.key)
            .and_then(|v| v.tab.get(node))
            .map_or("", String::as_str)
    }

    /// The `(node, kind, value)` of the events sent since the last call.
    fn sent(&mut self) -> Vec<(String, String, Value)> {
        self.host
            .take_events()
            .into_iter()
            .map(|o| (o.event.node, o.event.kind, o.event.value))
            .collect()
    }
}

fn event(node: &str, kind: &str, value: Value) -> (String, String, Value) {
    (node.into(), kind.into(), value)
}

fn submit(node: &str, text: &str) -> (String, String, Value) {
    event(node, "submit", json!(text))
}

// ---- `send` on a one-line field ----

#[test]
fn a_one_line_send_keeps_the_focus_over_enter_and_its_button() {
    let tree = json!({"type": "column", "id": "root", "children": [field("command", "Command")]});
    let Some(mut page) = Page::new(tree) else {
        return;
    };
    let (f, b) = (page.rects["command#field"], page.rects["command#send"]);
    assert!(b.left() >= f.right(), "the button is beside: {f:?} {b:?}");
    page.click("command#field");
    for words in ["one", "two", "three"] {
        page.type_text(words);
        page.enter();
        assert_eq!(page.sent(), [submit("command", words)]);
        assert_eq!(page.typed("command"), "");
    }
    // Blank sends nothing, and the focus stays.
    page.enter();
    page.type_text("  ");
    page.enter();
    assert_eq!(page.sent(), []);
    page.type_text("four");
    assert_eq!(page.typed("command"), "  four");
    page.click("command#send");
    assert_eq!(page.sent(), [submit("command", "  four")]);
    page.type_text("five");
    assert_eq!(
        page.typed("command"),
        "five",
        "the focus is back in the field"
    );
}

#[test]
fn a_refused_one_line_send_gets_its_text_back_on_one_line() {
    let tree = json!({"type": "column", "id": "root", "children": [field("command", "Command")]});
    let Some(mut page) = Page::new(tree) else {
        return;
    };
    page.click("command#field");
    page.type_text("first");
    page.enter();
    let seq = page.host.take_events()[0].seq;
    page.host.event_result(seq, Err("Not now.".into()));
    assert_eq!(page.typed("command"), "first");
    page.settle();
    page.enter();
    let seq = page.host.take_events()[0].seq;
    page.type_text("newer");
    page.host.event_result(seq, Err("Not now.".into()));
    assert_eq!(page.typed("command"), "first newer");
}

// ---- `keys` on `tabs` ----

#[test]
fn alt_3_shows_the_third_tab_focuses_its_first_control_and_reports() {
    let Some(mut page) = Page::new(keyed()) else {
        return;
    };
    // From nowhere, and from a field of the page outside the tabs.
    for from_field in [false, true] {
        page.click("views#one");
        if from_field {
            page.click("note#field");
        }
        page.host.take_events();
        page.alt(Key::Num3, "3");
        assert_eq!(page.tab("views"), "three", "from a field: {from_field}");
        assert_eq!(page.sent(), [event("views", "tab", json!("three"))]);
        page.type_text("ls");
        assert_eq!(page.typed("command"), "ls");
        assert_eq!(page.typed("note"), "", "Alt+3 typed nothing");
        page.host.view_mut(&key()).text.remove("command");
    }
    // On the tab already shown it goes to the first control again, and tells nothing.
    page.click("second#field");
    page.host.take_events();
    page.alt(Key::Num3, "3");
    assert_eq!(page.sent(), []);
    page.type_text("x");
    assert_eq!(page.typed("command"), "x");
    assert_eq!(page.typed("second"), "");
}

#[test]
fn a_tab_without_a_control_leaves_the_focus_nowhere() {
    let Some(mut page) = Page::new(keyed()) else {
        return;
    };
    page.click("note#field");
    page.alt(Key::Num2, "2");
    assert_eq!(page.tab("views"), "two");
    page.type_text("x");
    for node in ["note", "after"] {
        assert_eq!(page.typed(node), "", "{node}");
    }
}

#[test]
fn only_alt_alone_with_one_of_the_tabs_digits_counts() {
    let Some(mut page) = Page::new(keyed()) else {
        return;
    };
    let alt_gr = Modifiers {
        alt: true,
        ctrl: true,
        command: true,
        ..Modifiers::NONE
    };
    let alt_shift = Modifiers {
        alt: true,
        shift: true,
        ..Modifiers::NONE
    };
    // Ctrl+3 is the Hideout tabs'; AltGr (a German keyboard's "{" is AltGr+7, "³" AltGr+3)
    // arrives as Ctrl+Alt.
    for (modifiers, typed) in [
        (Modifiers::COMMAND, ""),
        (alt_gr, "\u{b3}"),
        (alt_shift, ""),
        (Modifiers::NONE, "3"),
    ] {
        page.press(Key::Num3, Some(Key::Num3), modifiers, typed);
        assert_ne!(page.tab("views"), "three", "{modifiers:?}");
        assert!(page.left.contains(&Key::Num3), "{modifiers:?}: left alone");
    }
    // There is no fourth tab.
    page.alt(Key::Num4, "4");
    assert!(page.left.contains(&Key::Num4));
    assert_eq!(page.tab("views"), "one");
    // A layout whose digit row types something else without Shift (French).
    page.press(Key::Quote, Some(Key::Num3), Modifiers::ALT, "\"");
    assert_eq!(page.tab("views"), "three");
}

#[test]
fn a_dialog_a_menu_and_a_field_outside_the_page_keep_alt() {
    let Some(mut page) = Page::new(keyed()) else {
        return;
    };
    for around in [Around::Dialog, Around::Menu] {
        page.around = around;
        page.settle();
        page.alt(Key::Num3, "");
        assert_eq!(page.tab("views"), "one", "{around:?}");
        assert!(page.left.contains(&Key::Num3));
        page.around = Around::Nothing;
        page.settle();
    }
    page.focus_outside = true;
    page.settle();
    page.alt(Key::Num3, "3");
    assert_eq!(page.tab("views"), "one");
    assert_eq!(page.outside, "3", "the character reaches the hub's field");
    assert_eq!(page.sent(), []);
}

#[test]
fn the_tab_tooltip_names_its_key() {
    let Some(mut page) = Page::new(keyed()) else {
        return;
    };
    let at = page.rects["views#two"].center();
    page.frame(vec![Event::PointerMoved(at)]);
    page.settle();
    assert!(page.words.iter().any(|w| w == "Alt+2"), "{:?}", page.words);
}

/// A split page whose tabs sit in the second pane.
fn split_tabs() -> Value {
    json!({"type": "column", "id": "root", "children": [
    {"type": "split", "id": "halves", "children": [
        column("main", "Chat", json!([
            {"type": "button", "id": "go", "props": {"label": "Show", "opens": "here#deep"}}])),
        column("side", "Terminal", json!([
            {"type": "tabs", "id": "views", "props": {"keys": true}, "children": [
                column("one", "One", json!([field("a", "A")])),
                column("two", "Two", json!([field("b", "B")])),
                column("three", "Three", json!([
                    {"type": "label", "id": "deep", "props": {"text": "deep"}}])),
            ]}])),
    ]}]})
}

#[test]
fn on_a_narrow_split_page_the_keys_and_here_bring_their_pane() {
    let Some(mut page) = Page::new(split_tabs()) else {
        return;
    };
    page.width = 500.0;
    page.settle();
    assert!(!page.rects.contains_key("views#two"));
    page.alt(Key::Num2, "2");
    assert_eq!(page.tab("views"), "two");
    page.type_text("x");
    assert_eq!(page.typed("b"), "x");
    page.click("halves#main");
    page.click("go");
    assert_eq!(page.tab("views"), "three");
    assert!(page.rects.contains_key("deep"));
    assert_eq!(page.sent(), []);
}

// ---- `rows` on a streamed text ----

fn long_text() -> String {
    (0..90).map(|i| format!("line {i}\n")).collect()
}

#[test]
fn rows_sets_the_height_in_lines_of_the_face() {
    let text = |id: &str, rows: Option<u8>| {
        let mut props = json!({"stream": "tail", "label": "Output", "mono": true,
            "text": long_text()});
        if let Some(rows) = rows {
            props["rows"] = json!(rows);
        }
        json!({"type": "text", "id": id, "props": props})
    };
    for scale in [1.0_f32, 1.5] {
        let tree = json!({"type": "column", "id": "root", "children": [
            text("plain", None), text("six", Some(6)), text("full", Some(24))]});
        let Some(mut page) = Page::new(tree) else {
            return;
        };
        page.ctx.set_pixels_per_point(scale);
        page.height = 1600.0;
        page.settle();
        let face = egui::TextStyle::Monospace.resolve(&page.ctx.style());
        let line = page.ctx.fonts_mut(|f| f.row_height(&face));
        let tall = |id: &str| page.rects[id].height();
        let grown = tall("full") - tall("six");
        assert!(
            (grown - 18.0 * line).abs() <= 2.0,
            "at {scale}: {grown} for 18 lines of {line}"
        );
        let chrome = tall("six") - 6.0 * line;
        assert!(
            (tall("plain") - chrome - 240.0).abs() <= 2.0,
            "at {scale}: without rows it stays 240 px"
        );
    }
}

// ---- `opens: "here#<node>"` ----

/// A button above reporting tabs; the node it names is in a closed section of the second tab,
/// below a screenful of lines.
fn here() -> Value {
    let mut lines: Vec<Value> = (0..60)
        .map(|i| json!({"type": "label", "id": format!("f{i}"), "props": {"text": "line"}}))
        .collect();
    lines.push(
        json!({"type": "section", "id": "more", "props": {"title": "More", "open": false},
        "children": [{"type": "label", "id": "deep", "props": {"text": "deep"}}]}),
    );
    json!({"type": "column", "id": "root", "children": [
    {"type": "button", "id": "go", "props": {"label": "Show", "opens": "here#deep"}},
    {"type": "button", "id": "lost", "props": {"label": "Lost", "opens": "here#gone"}},
    {"type": "tabs", "id": "views", "props": {"report": true}, "children": [
        column("one", "One", json!([{"type": "label", "id": "l1", "props": {"text": "1"}}])),
        column("two", "Two", Value::Array(lines)),
    ]}]})
}

fn shown_deep(page: &Page) -> bool {
    page.rects
        .get("deep")
        .is_some_and(|r| r.top() >= 0.0 && r.bottom() <= page.height)
}

#[test]
fn here_shows_a_node_in_a_closed_section_of_a_hidden_tab() {
    let Some(mut page) = Page::new(here()) else {
        return;
    };
    page.click("lost");
    assert_eq!(page.tab("views"), "one");
    assert_eq!(page.sent(), [], "a missing node: nothing");
    assert!(page.go.is_empty());
    page.click("go");
    assert_eq!(page.tab("views"), "two");
    let view = page.host.view(&key()).unwrap();
    assert_eq!(view.open.get("more"), Some(&true));
    assert_eq!(view.focus, None, "it scrolls once");
    assert!(shown_deep(&page), "{:?}", page.rects.get("deep"));
    // The button itself sends nothing; the reporting tabs tell the tab it switched to.
    assert_eq!(page.sent(), [event("views", "tab", json!("two"))]);
    assert!(page.go.is_empty(), "the hub navigates nowhere");
}

#[test]
fn here_works_in_a_child_page() {
    let mut host = PanelHost::default();
    let register = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "art", "slot": "page", "title": "Art", "icon": "image",
         "tree": {"type": "column", "id": "root"}}]}))
    .unwrap();
    assert!(host.register(M, "Art", None, &register).is_empty());
    let child = PanelKey::new(M, "art.c1");
    assert!(host.open_child(&child, "One"));
    let call = host.take_child_calls().pop().unwrap();
    host.child_result(
        M,
        call.seq,
        Ok(ChildOpened {
            child: None,
            title: "One".into(),
            tree: here(),
        }),
    );
    let Some(mut page) = Page::of(host, child.clone()) else {
        return;
    };
    page.click("go");
    assert_eq!(page.tab("views"), "two");
    assert!(shown_deep(&page), "{:?}", page.rects.get("deep"));
    assert!(page.go.is_empty());
    assert!(page.sent().iter().all(|(node, ..)| node == "views"));
}
