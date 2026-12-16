// SPDX-License-Identifier: MIT
//! The v1.34 page additions (§5.2, §5.3, #1695): `split`, `diff`, a folder button, `tabs` with
//! `report` and a field's `home`. Window-free; all text and paths are made up.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use egui::accesskit::{Node, Role};
use hideout_contract::panel::Register;
use hideout_panels::model::Picker;
use hideout_panels::{page_ui, PanelHost, PanelKey, FIRST_MIN};
use serde_json::{json, Value};

const M: &str = "an.app";
/// A made-up folder the mock picker answers with.
const FOLDER: &str = "X:\\example\\project";

fn key() -> PanelKey {
    PanelKey::new(M, "page")
}

fn params(instance: &str, tree: &Value) -> Register {
    serde_json::from_value(json!({"instance": instance, "panels": [
        {"id": "page", "slot": "page", "title": "T", "icon": "mic", "tree": tree}]}))
    .unwrap()
}

fn lines(prefix: &str, count: usize) -> Vec<Value> {
    (0..count)
        .map(|i| {
            json!({"type": "label", "id": format!("{prefix}{i}"),
                "props": {"text": format!("{prefix} line {i}")}})
        })
        .collect()
}

fn column(id: &str, title: &str, children: Vec<Value>) -> Value {
    json!({"type": "column", "id": id, "props": {"title": title}, "children": children})
}

fn split(first: Value, second: Value) -> Value {
    json!({"type": "split", "id": "panes", "props": {"name": "Resize changes", "hide": "changes"},
        "children": [first, second]})
}

fn long_split() -> Value {
    let mut talk = column("talk", "Conversation", lines("a", 80));
    talk["props"]["follow_end"] = json!(true);
    split(talk, column("side", "Changes", lines("b", 80)))
}

struct Page {
    ctx: egui::Context,
    host: PanelHost,
    width: f32,
    rects: HashMap<String, egui::Rect>,
    nodes: Vec<Node>,
    shapes: Vec<egui::epaint::ClippedShape>,
    time: f64,
    /// A dialog of the hub's own is up, drawn after the page.
    dialog: bool,
}

impl Page {
    fn new(width: f32, tree: Value) -> Option<Page> {
        let Some(fonts) = hideout_panels::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return None;
        };
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.enable_accesskit();
        let mut host = PanelHost::default();
        let rejected = host.register(M, "An app", None, &params("i1", &tree));
        assert!(rejected.is_empty(), "{rejected:?}");
        let mut page = Page {
            ctx,
            host,
            width,
            rects: HashMap::new(),
            nodes: Vec::new(),
            shapes: Vec::new(),
            time: 0.0,
            dialog: false,
        };
        page.settle();
        Some(page)
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        // Far enough apart that two presses are not a double click.
        self.time += 0.5;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.width, 600.0),
            )),
            time: Some(self.time),
            focused: true,
            events,
            ..Default::default()
        };
        let mut report = None;
        let out = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                report = Some(page_ui(&mut self.host, ui, &key(), false));
            });
            if self.dialog {
                self.dialog = !dialog(ctx);
            }
        });
        let report = report.unwrap();
        assert!(!report.panicked);
        self.rects = report.rects;
        self.shapes = out.shapes;
        if let Some(update) = out.platform_output.accesskit_update {
            self.nodes = update.nodes.into_iter().map(|(_, n)| n).collect();
        }
    }

    fn settle(&mut self) {
        for _ in 0..20 {
            self.frame(vec![]);
        }
    }

    fn button(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            },
        ]
    }

    fn click(&mut self, rect: &str) {
        let at = self.rects[rect].center();
        self.frame(Self::button(at, true));
        self.frame(Self::button(at, false));
        self.settle();
    }

    fn drag(&mut self, rect: &str, to_x: f32) {
        let from = self.rects[rect].center();
        let to = egui::pos2(to_x, from.y);
        self.frame(Self::button(from, true));
        self.frame(vec![egui::Event::PointerMoved(to)]);
        self.frame(vec![egui::Event::PointerMoved(to)]);
        self.frame(Self::button(to, false));
        self.settle();
    }

    fn press(&mut self, key: egui::Key) {
        for pressed in [true, false] {
            self.frame(vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Default::default(),
            }]);
        }
        self.frame(vec![]);
    }

    fn type_text(&mut self, text: &str) {
        self.frame(vec![egui::Event::Text(text.into())]);
        self.frame(vec![]);
    }

    /// The wheel at `at`; negative `y` goes down.
    fn wheel(&mut self, at: egui::Pos2, y: f32) {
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

    fn ratio(&self) -> Option<f64> {
        self.host.view(&key())?.split.get("panes")?.ratio
    }

    fn offset(&self, pane: &str) -> f32 {
        self.host.view(&key()).unwrap().panes[pane][1]
    }

    fn typed(&self, node: &str) -> &str {
        self.host
            .view(&key())
            .and_then(|v| v.text.get(node))
            .map_or("", String::as_str)
    }

    /// The `(kind, value)` of the events sent since the last call, each accepted.
    fn sent(&mut self) -> Vec<(String, Value)> {
        let events = self.host.take_events();
        events
            .into_iter()
            .map(|o| {
                self.host.event_result(o.seq, Ok(()));
                (o.event.kind, o.event.value)
            })
            .collect()
    }

    fn said(&self, words: &str) -> bool {
        self.nodes
            .iter()
            .any(|n| n.label() == Some(words) || n.value() == Some(words))
    }

    /// Every drawn text, with what it is clipped to.
    fn texts(&self) -> Vec<(egui::Rect, &egui::epaint::TextShape)> {
        fn add<'a>(
            clip: egui::Rect,
            shape: &'a egui::Shape,
            out: &mut Vec<(egui::Rect, &'a egui::epaint::TextShape)>,
        ) {
            match shape {
                egui::Shape::Text(t) => out.push((clip, t)),
                egui::Shape::Vec(v) => v.iter().for_each(|s| add(clip, s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for s in &self.shapes {
            add(s.clip_rect, &s.shape, &mut out);
        }
        out
    }

    fn named(&self, role: Role, words: &str) -> bool {
        self.nodes
            .iter()
            .any(|n| n.role() == role && n.label() == Some(words))
    }
}

/// A dialog as the hub's "close with unsaved changes" one is: its safe button takes the focus,
/// and **Esc** gives that answer. True once it closed.
fn dialog(ctx: &egui::Context) -> bool {
    let modal = egui::Modal::new(egui::Id::new("dialog")).show(ctx, |ui| {
        let keep = ui.button("Keep open");
        if !ui.ctx().memory(|m| m.focused().is_some()) {
            keep.request_focus();
        }
        let close = ui.button("Close anyway");
        keep.clicked() || close.clicked()
    });
    let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    modal.inner || modal.should_close() || esc
}

// ---- split ----

#[test]
fn a_split_page_shows_both_panes_and_the_handle_moves_by_drag_and_arrows() {
    let Some(mut page) = Page::new(1000.0, long_split()) else {
        return;
    };
    let handle = page.rects["panes#handle"];
    let whole = page.rects["panes"];
    let share = (handle.left() - whole.left()) / (whole.width() - handle.width());
    assert!((share - 0.6).abs() < 0.01, "{share}");
    assert!(page.named(Role::Splitter, "Resize changes"));
    assert!(page.named(Role::Button, "Hide changes"));

    page.drag("panes#handle", whole.left() + whole.width() * 0.5);
    let dragged = page.ratio().expect("the drag is kept");
    assert!((dragged - 0.5).abs() < 0.02, "{dragged}");

    // The handle has the focus after the drag.
    page.press(egui::Key::ArrowRight);
    let right = page.ratio().unwrap();
    assert!((right - dragged - 0.05).abs() < 0.001, "{right}");
    page.press(egui::Key::ArrowLeft);
    page.press(egui::Key::ArrowLeft);
    assert!((page.ratio().unwrap() - dragged + 0.05).abs() < 0.001);

    // Neither pane gets narrower than its least width.
    page.drag("panes#handle", whole.left());
    assert!(page.rects["panes#handle"].left() - whole.left() >= FIRST_MIN - 0.5);
}

#[test]
fn the_share_and_a_hidden_pane_survive_a_new_registration() {
    let Some(mut page) = Page::new(1000.0, long_split()) else {
        return;
    };
    page.drag("panes#handle", 520.0);
    let kept = page.ratio().unwrap();
    page.click("panes#hide");
    assert!(!page.rects.contains_key("panes#handle"));
    assert!(!page.rects.contains_key("b0"), "the second pane is gone");
    assert!(page.named(Role::Button, "Show changes"));

    page.host.module_gone(M, "restarting");
    assert!(page
        .host
        .register(M, "An app", None, &params("i2", &long_split()))
        .is_empty());
    page.settle();
    assert!(page.rects.contains_key("panes#show"), "still hidden");
    page.click("panes#show");
    assert!(page.rects.contains_key("panes#handle"));
    assert_eq!(page.ratio(), Some(kept));
}

#[test]
fn each_pane_scrolls_alone_and_the_first_one_follows_its_end() {
    let Some(mut page) = Page::new(1000.0, long_split()) else {
        return;
    };
    let end = page.offset("talk");
    assert!(end > 0.0, "the first pane opens at its end");
    assert_eq!(page.offset("side"), 0.0);
    let whole = page.rects["panes"];
    page.wheel(egui::pos2(whole.right() - 60.0, whole.center().y), -200.0);
    assert!(page.offset("side") > 0.0);
    assert_eq!(page.offset("talk"), end);
    let side = page.offset("side");
    page.wheel(egui::pos2(whole.left() + 60.0, whole.center().y), 200.0);
    assert!(page.offset("talk") < end);
    assert_eq!(page.offset("side"), side);

    // Both places come back after a new registration.
    let talk = page.offset("talk");
    page.host.module_gone(M, "restarting");
    assert!(page
        .host
        .register(M, "An app", None, &params("i2", &long_split()))
        .is_empty());
    page.settle();
    assert_eq!((page.offset("talk"), page.offset("side")), (talk, side));
}

#[test]
fn a_narrow_page_shows_one_pane_with_a_switch_named_by_the_titles() {
    let Some(mut page) = Page::new(600.0, long_split()) else {
        return;
    };
    assert!(!page.rects.contains_key("panes#handle"));
    assert!(page.said("Conversation") && page.said("Changes"));
    assert!(page.rects.contains_key("a79") && !page.rects.contains_key("b0"));
    page.click("panes#side");
    assert!(page.rects.contains_key("b0") && !page.rects.contains_key("a79"));

    // A node the page is about to show brings its pane with it.
    page.host.view_mut(&key()).focus = Some("a3".into());
    page.settle();
    assert!(page.rects.contains_key("a3"));
}

// ---- diff ----

#[test]
fn a_diff_says_what_each_line_is_and_hides_nothing() {
    let tree = column(
        "root",
        "T",
        vec![json!({"type": "diff", "id": "change", "props": {
            "name": "Changes in notes.txt", "start": [3, 3], "lines": [
                ["same", "first"], ["del", "old"], ["add", "new \u{202e}txt.exe"],
                ["gap", ""], ["add", "w".repeat(900)]]}})],
    );
    let Some(page) = Page::new(600.0, tree) else {
        return;
    };
    assert!(page.said("unchanged: first"));
    assert!(page.said("removed: old"));
    assert!(page.said("added: new \u{27e8}U+202E\u{27e9}txt.exe"));
    assert!(page.said("lines left out"));
    assert!(page.said("lines 3 to 4"));
    assert!(page.named(Role::Group, "Changes in notes.txt"));
    let cut = format!("added: {}\u{2026}", "w".repeat(399));
    assert!(page.said(&cut), "a long line is cut");
    // Every line is one row, however long.
    assert!(page.rects["change"].height() < 200.0);
}

// ---- the folder button ----

fn chooser() -> Value {
    column(
        "root",
        "T",
        vec![json!({"type": "button", "id": "choose", "props": {
            "label": "Choose a folder", "pick": "folder", "pick_title": "Choose the Project folder"}})],
    )
}

/// A picker that answers `answer` and notes the titles it was given.
fn picker(answer: Option<&str>) -> (Picker, Arc<Mutex<Vec<Option<String>>>>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    let answer = answer.map(String::from);
    let picker = Picker(Box::new(move |title: Option<&str>| {
        log.lock().unwrap().push(title.map(String::from));
        answer.clone()
    }));
    (picker, asked)
}

#[test]
fn a_folder_button_sends_the_chosen_folder_and_no_click() {
    let Some(mut page) = Page::new(600.0, chooser()) else {
        return;
    };
    let (p, asked) = picker(Some(FOLDER));
    page.host.folder_picker = Some(p);
    page.settle();
    assert!(
        asked.lock().unwrap().is_empty(),
        "no picker without a press"
    );
    page.click("choose");
    assert_eq!(page.sent(), [("picked".to_string(), json!(FOLDER))]);
    assert_eq!(
        *asked.lock().unwrap(),
        [Some("Choose the Project folder".to_string())]
    );
}

#[test]
fn a_closed_picker_or_none_sends_nothing() {
    let Some(mut page) = Page::new(600.0, chooser()) else {
        return;
    };
    page.click("choose");
    assert!(page.sent().is_empty(), "no picker");
    let (p, asked) = picker(None);
    page.host.folder_picker = Some(p);
    page.click("choose");
    assert_eq!(asked.lock().unwrap().len(), 1);
    assert!(page.sent().is_empty(), "the user closed it");
}

// ---- tabs with report ----

#[test]
fn reporting_tabs_tell_the_tab_once_per_sight_and_each_pick() {
    let tree = column(
        "root",
        "T",
        vec![
            json!({"type": "tabs", "id": "views", "props": {"report": true}, "children": [
            column("files", "Files", lines("a", 1)),
            column("notes", "Notes", lines("b", 1))]}),
        ],
    );
    let Some(mut page) = Page::new(600.0, tree) else {
        return;
    };
    assert!(page.sent().is_empty(), "not in sight yet");
    page.host.set_visible(&[key()]);
    page.settle();
    assert_eq!(page.sent(), [("tab".to_string(), json!("files"))]);
    page.settle();
    assert!(page.sent().is_empty(), "once");
    page.click("views#notes");
    assert_eq!(page.sent(), [("tab".to_string(), json!("notes"))]);
    page.click("views#notes");
    assert!(page.sent().is_empty(), "the same tab again");
    page.host.set_visible(&[]);
    page.settle();
    assert!(page.sent().is_empty());
    page.host.set_visible(&[key()]);
    page.settle();
    assert_eq!(page.sent(), [("tab".to_string(), json!("notes"))]);
}

#[test]
fn reporting_tabs_in_a_pane_that_leaves_the_screen_send_an_empty_tab_once() {
    let side = column(
        "side",
        "Changes",
        vec![
            json!({"type": "tabs", "id": "views", "props": {"report": true}, "children": [
            column("files", "Files", lines("a", 1)),
            column("notes", "Notes", lines("b", 1))]}),
        ],
    );
    let tree = split(column("talk", "Conversation", lines("c", 1)), side);
    let tab = |v: &str| [("tab".to_string(), json!(v))];
    // Beside each other: the hide button.
    let Some(mut page) = Page::new(1000.0, tree.clone()) else {
        return;
    };
    page.host.set_visible(&[key()]);
    page.settle();
    assert_eq!(page.sent(), tab("files"));
    page.click("panes#hide");
    assert_eq!(page.sent(), tab(""));
    page.settle();
    assert!(page.sent().is_empty(), "once");
    page.click("panes#show");
    assert_eq!(page.sent(), tab("files"));
    // Narrow: the switch.
    let Some(mut page) = Page::new(600.0, tree) else {
        return;
    };
    page.host.set_visible(&[key()]);
    page.settle();
    assert!(
        page.sent().is_empty(),
        "never on screen, nothing to take back"
    );
    page.click("panes#side");
    assert_eq!(page.sent(), tab("files"));
    page.click("panes#talk");
    assert_eq!(page.sent(), tab(""));
    page.click("panes#side");
    assert_eq!(page.sent(), tab("files"));
}

// ---- home ----

fn composer(id: &str, home: bool) -> Value {
    json!({"type": "text_input", "id": id,
        "props": {"label": id, "multiline": true, "send": "Send", "home": home}})
}

#[test]
fn esc_goes_to_the_home_field_from_the_page_but_first_leaves_another_field() {
    let tree = column(
        "root",
        "T",
        vec![composer("other", false), composer("say", true)],
    );
    let Some(mut page) = Page::new(600.0, tree) else {
        return;
    };
    page.press(egui::Key::Escape);
    page.type_text("one");
    assert_eq!(page.typed("say"), "one");

    page.click("other#field");
    page.type_text("x");
    // Esc in a field only leaves it.
    page.press(egui::Key::Escape);
    page.type_text("lost");
    assert_eq!((page.typed("other"), page.typed("say")), ("x", "one"));
    // The next one goes home, with the caret at the end.
    page.press(egui::Key::Escape);
    page.type_text(" two");
    assert_eq!(page.typed("say"), "one two");
}

#[test]
fn esc_belongs_to_a_dialog_over_the_page() {
    let tree = column("root", "T", vec![composer("say", true)]);
    let Some(mut page) = Page::new(600.0, tree) else {
        return;
    };
    // From a typed draft, and from nothing focused.
    for draft in [true, false] {
        if draft {
            page.click("say#field");
            page.type_text("draft");
        }
        page.ctx.memory_mut(|m| m.stop_text_input());
        page.settle();
        page.dialog = true;
        page.settle();
        page.press(egui::Key::Escape);
        page.settle();
        assert!(!page.dialog, "Esc answers the dialog");
        page.type_text(" lost");
        assert_eq!(page.typed("say"), "draft", "the field has no focus");
    }
    // With the dialog gone, Esc is the page's again.
    page.press(egui::Key::Escape);
    page.type_text(" kept");
    assert_eq!(page.typed("say"), "draft kept");
}

#[test]
fn esc_brings_the_pane_with_the_home_field() {
    let tree = split(
        column("talk", "Conversation", vec![composer("say", true)]),
        column("side", "Changes", lines("b", 3)),
    );
    let Some(mut page) = Page::new(600.0, tree) else {
        return;
    };
    page.click("panes#side");
    assert!(!page.rects.contains_key("say#field"));
    page.press(egui::Key::Escape);
    page.settle();
    page.type_text("back");
    assert_eq!(page.typed("say"), "back");
}

// ---- everything stays in its pane ----

const TITLE: &str = "Planting plan for the north beds, the greenhouse and the long herb border";
const PRESS: &str = "Put every changed file back the way it was before this reply";
const SOLID: &str = "allotment-planner/beds/north/greenhouse/seedlings/tomatoes.toml";
const OFF: &str = "Keep these changes and start the next part of the plan";

fn button(id: &str, label: &str) -> Value {
    json!({"type": "button", "id": id, "props": {"label": label}})
}

fn section(id: &str, title: &str, children: Vec<Value>) -> Value {
    json!({"type": "section", "id": id, "props": {"title": title}, "children": children})
}

fn crowded() -> Value {
    let mut off = button("off", OFF);
    off["props"]["disabled"] = json!(true);
    let mut keyed = button("keyed", PRESS);
    keyed["props"]["action"] = json!("undo");
    let row = json!({"type": "row", "id": "row", "children": [
        button("r0", "Show the whole file"), button("r1", "Open the folder"),
        button("r2", "Put this file back"), section("r3", "More about this file", vec![])]});
    let grid = json!({"type": "grid", "id": "grid", "props": {"columns": 2},
        "children": [button("g0", PRESS), button("g1", SOLID)]});
    let diff = json!({"type": "diff", "id": "change", "props": {
        "name": "Changes", "lines": [["add", "word ".repeat(60)]]}});
    let value = json!({"type": "value", "id": "where",
        "props": {"label": "File", "value": SOLID.repeat(2)}});
    split(
        column("talk", "Conversation", lines("a", 3)),
        column(
            "side",
            "Changes",
            vec![section(
                "outer",
                TITLE,
                vec![
                    section("inner", SOLID, vec![button("solid", SOLID), diff]),
                    value,
                    keyed,
                    off,
                    row,
                    grid,
                ],
            )],
        ),
    )
}

#[test]
fn every_control_stays_inside_its_pane() {
    // Wide, the usual share, and the side pane at its narrowest.
    for (width, drag) in [(1400.0, false), (1000.0, false), (1000.0, true)] {
        let Some(mut page) = Page::new(width, crowded()) else {
            return;
        };
        page.host.set_key(M, "undo", Some("Ctrl+Shift+F13".into()));
        page.settle();
        if drag {
            page.drag("panes#handle", width);
        }
        let handle = page.rects["panes#handle"];
        let right = page.rects["panes"].right();
        for id in [
            "outer", "inner", "solid", "change", "where", "keyed", "off", "row", "r0", "r1", "r2",
            "r3", "grid", "g0", "g1",
        ] {
            let r = page.rects[id];
            assert!(
                r.left() >= handle.right() - 0.5 && r.right() <= right + 0.5,
                "{id} at {width}: {r:?} is outside {}..{right}",
                handle.right()
            );
        }
        for (clip, t) in page.texts() {
            let r = t.galley.rect.translate(t.pos.to_vec2());
            assert!(
                r.right() <= clip.right() + 0.5,
                "at {width}, {:?} is cut at {}: {r:?}",
                t.galley.text(),
                clip.right()
            );
        }
        // Wrapped on screen, whole for a screen reader.
        for words in [PRESS, SOLID, OFF] {
            assert!(page.named(Role::Button, words), "{words} at {width}");
        }
        assert!(page.said(TITLE), "the section title at {width}");
        assert!(page.named(Role::Button, &format!("{PRESS}, Ctrl+Shift+F13")));
    }
}

#[test]
fn a_value_breaks_between_words() {
    let words = "seedlings tomatoes cucumbers marigolds ".repeat(6);
    let value = json!({"type": "value", "id": "crop",
        "props": {"label": "Growing", "value": words}});
    for width in [760.0, 800.0, 840.0] {
        let tree = split(
            column("talk", "Conversation", lines("a", 3)),
            column("side", "Changes", vec![value.clone()]),
        );
        let Some(page) = Page::new(width, tree) else {
            return;
        };
        let texts = page.texts();
        let (_, t) = texts
            .iter()
            .find(|(_, t)| t.galley.text() == words)
            .expect("the value is drawn");
        let rows = &t.galley.rows;
        assert!(rows.len() > 1);
        for row in &rows[..rows.len() - 1] {
            let row = row.text();
            assert!(
                row.is_empty() || row.ends_with(' '),
                "a word is cut at {width}: {row:?}"
            );
        }
    }
}

#[test]
fn a_long_path_in_a_row_leaves_what_follows_readable() {
    const PATH: &str = "recipes-from-everyone-who-ever-came-to-dinner-and-left-something-behind\\\
        new-the-family-recipe-for-the-slow-cooked-winter-stew-that-grandma-wrote-down-in-\
        nineteen-eighty-two.txt";
    const COUNTS: &str = "+2 \u{2212}0";
    const STATE: &str = "Changed again since";
    const READING: &str = "3 files";
    let row = json!({"type": "row", "id": "head", "children": [
        {"type": "text", "id": "path", "props": {"text": PATH}},
        {"type": "label", "id": "counts", "props": {"text": COUNTS}},
        {"type": "text", "id": "again", "props": {"text": PATH}},
        {"type": "text", "id": "state", "props": {"text": STATE, "mono": true}},
        {"type": "text", "id": "third", "props": {"text": PATH}},
        {"type": "value", "id": "reading", "props": {"label": "Left", "value": READING}},
        button("undo", "Undo")]});
    let diff = json!({"type": "diff", "id": "change", "props": {
        "name": "Changes", "lines": [["add", "leeks ".repeat(60)]]}});
    let tree = split(
        column("talk", "Conversation", lines("a", 3)),
        column(
            "side",
            "Changes",
            vec![section("reply", "Reply 1", vec![row, diff])],
        ),
    );
    // In steps, so that a path's last line ends near the pane's edge at some of the widths.
    for step in 0..=70 {
        let width = 760.0 + 10.0 * step as f32;
        let Some(page) = Page::new(width, tree.clone()) else {
            return;
        };
        let texts = page.texts();
        for (clip, t) in &texts {
            let r = t.galley.rect.translate(t.pos.to_vec2());
            assert!(
                r.right() <= clip.right() + 0.5,
                "at {width}, {:?} is cut at {}: {r:?}",
                t.galley.text(),
                clip.right()
            );
        }
        for words in [COUNTS, STATE, READING] {
            let (_, t) = texts
                .iter()
                .find(|(_, t)| t.galley.text() == words)
                .unwrap_or_else(|| panic!("{words:?} is not drawn at {width}"));
            assert_eq!(t.galley.rows.len(), 1, "{words:?} is broken up at {width}");
        }
        let (_, t) = texts
            .iter()
            .find(|(_, t)| t.galley.text().starts_with("+ leeks"))
            .expect("the changed line is drawn");
        let drawn: String = t.galley.rows.iter().map(|r| r.text()).collect();
        assert!(drawn.ends_with('\u{2026}'), "at {width}: {drawn:?}");
    }
}

/// #1940: lab control's `add-folder` goes through the picker's own path: the same `picked` event
/// from the same button, and none when the page has no such button.
#[test]
fn a_folder_given_by_lab_control_sends_what_the_picker_sends() {
    let Some(mut page) = Page::new(600.0, chooser()) else {
        return;
    };
    let (p, _) = picker(Some(FOLDER));
    page.host.folder_picker = Some(p);
    page.click("choose");
    let by_picker = page.sent();
    assert_eq!(page.host.pick_button(&key()).as_deref(), Some("choose"));
    page.host.pick_with(&key(), FOLDER).unwrap();
    let by_lab = page.sent();
    assert_eq!(by_picker, by_lab);
    assert_eq!(by_lab, [("picked".to_string(), json!(FOLDER))]);
    let Some(mut plain) = Page::new(600.0, column("root", "T", vec![])) else {
        return;
    };
    assert!(plain.host.pick_with(&key(), FOLDER).is_err());
    assert!(plain.sent().is_empty());
}
