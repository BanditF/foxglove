// SPDX-License-Identifier: MIT
//! The v1.32 `send` prop of a multiline `text_input` and the button target
//! `panel:<id>#<node id>` (§5.2, §5.3, #1711). Window-free; all text is made up.
use std::collections::HashMap;
use std::time::Instant;

use egui::accesskit::{Node, NodeId, Role};
use hideout_contract::messages::UiPatch;
use hideout_contract::panel::Register;
use hideout_panels::{panel_ui, Go, PanelHost, PanelKey};
use serde_json::{json, Value};

const M: &str = "an.app";
const NAME: &str = "Message";
const SAID: &str = "hello there";

fn composer() -> Value {
    json!({"type": "text_input", "id": "message",
        "props": {"label": NAME, "hint": "Write here", "multiline": true, "send": "Send"}})
}

fn params(instance: &str, children: Value) -> Register {
    serde_json::from_value(json!({"instance": instance, "panels": [
        {"id": "page", "slot": "page", "title": "T", "icon": "mic", "tree":
            {"type": "column", "id": "root", "children": children}}]}))
    .unwrap()
}

fn key() -> PanelKey {
    PanelKey::new(M, "page")
}

struct Page {
    ctx: egui::Context,
    host: PanelHost,
    width: f32,
    rects: HashMap<String, egui::Rect>,
    nodes: Vec<(NodeId, Node)>,
    focus: Option<NodeId>,
    go: Vec<Go>,
    time: f64,
}

impl Page {
    fn new(children: Value) -> Option<Page> {
        Page::wide(600.0, children)
    }

    fn wide(width: f32, children: Value) -> Option<Page> {
        let Some(fonts) = hideout_panels::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return None;
        };
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.enable_accesskit();
        let mut host = PanelHost::default();
        let rejected = host.register(M, "An app", None, &params("i1", children));
        assert!(rejected.is_empty(), "{rejected:?}");
        let mut page = Page {
            ctx,
            host,
            width,
            rects: HashMap::new(),
            nodes: Vec::new(),
            focus: None,
            go: Vec::new(),
            time: 0.0,
        };
        page.frame(vec![]);
        page.frame(vec![]);
        Some(page)
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        // Far enough apart that two presses are not a double click.
        self.time += 0.5;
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
                egui::vec2(self.width, 600.0),
            )),
            time: Some(self.time),
            focused: true,
            modifiers,
            events,
            ..Default::default()
        };
        let mut report = None;
        let out = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                report = Some(panel_ui(&mut self.host, ui, &key()));
            });
        });
        let report = report.unwrap();
        self.rects = report.rects;
        self.go.extend(report.go);
        if let Some(update) = out.platform_output.accesskit_update {
            self.focus = Some(update.focus);
            self.nodes = update.nodes;
        }
    }

    fn click(&mut self, rect: &str) {
        let at = self.rects[rect].center();
        for pressed in [true, false] {
            self.frame(vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ]);
        }
        self.frame(vec![]);
    }

    fn key_with(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        let event = |pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.frame(vec![event(true)]);
        self.frame(vec![event(false)]);
    }

    fn ctrl_enter(&mut self) {
        self.key_with(egui::Key::Enter, egui::Modifiers::COMMAND);
        self.frame(vec![]);
    }

    fn type_text(&mut self, text: &str) {
        self.frame(vec![egui::Event::Text(text.into())]);
        self.frame(vec![]);
    }

    fn write(&mut self, text: &str) {
        self.click("message#field");
        self.type_text(text);
    }

    fn typed(&self) -> &str {
        self.host
            .view(&key())
            .and_then(|v| v.text.get("message"))
            .map_or("", String::as_str)
    }

    /// The `(seq, kind, value)` of the events sent since the last call.
    fn sent(&mut self) -> Vec<(u64, String, Value)> {
        self.host
            .take_events()
            .into_iter()
            .map(|o| (o.seq, o.event.kind, o.event.value))
            .collect()
    }

    /// Writes [`SAID`], presses the send button and gives the event's `seq`.
    fn send_said(&mut self) -> u64 {
        self.write(SAID);
        self.click("message#send");
        let sent = self.sent();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!((sent[0].1.as_str(), &sent[0].2), ("submit", &json!(SAID)));
        assert_eq!(self.typed(), "", "the field empties once queued");
        sent[0].0
    }

    fn node(&self, role: Role) -> &Node {
        &self
            .nodes
            .iter()
            .find(|(_, n)| n.role() == role)
            .unwrap_or_else(|| panic!("no {role:?}"))
            .1
    }

    fn named_by(&self, node: &Node, words: &str) -> bool {
        node.labelled_by().iter().any(|id| {
            self.nodes
                .iter()
                .any(|(i, n)| i == id && (n.label() == Some(words) || n.value() == Some(words)))
        })
    }
}

#[test]
fn the_mouse_alone_sends_it_once() {
    let Some(mut page) = Page::new(json!([composer()])) else {
        return;
    };
    page.send_said();
    page.click("message#send");
    assert!(page.sent().is_empty(), "once");
}

#[test]
fn ctrl_enter_still_sends_it_and_enter_alone_does_not() {
    let Some(mut page) = Page::new(json!([composer()])) else {
        return;
    };
    page.write(SAID);
    page.key_with(egui::Key::Enter, Default::default());
    assert!(page.sent().is_empty(), "Enter is a new line");
    page.ctrl_enter();
    let sent = page.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].2.as_str().unwrap().starts_with(SAID));
    assert_eq!(page.typed(), "");
}

#[test]
fn with_blank_text_the_button_is_disabled_and_nothing_is_sent() {
    let Some(mut page) = Page::new(json!([composer()])) else {
        return;
    };
    assert!(page.node(Role::Button).is_disabled());
    page.click("message#send");
    page.write("   ");
    assert!(page.node(Role::Button).is_disabled());
    page.click("message#send");
    page.click("message#field");
    page.ctrl_enter();
    assert!(page.sent().is_empty());
    assert!(page.typed().starts_with("   "), "kept");
    page.type_text("x");
    assert!(!page.node(Role::Button).is_disabled());
}

#[test]
fn the_label_names_the_field_and_the_words_name_the_button() {
    let Some(page) = Page::new(json!([
        composer(),
        {"type": "text_input", "id": "title", "props": {"label": "Title"}}
    ])) else {
        return;
    };
    assert!(page.named_by(page.node(Role::MultilineTextInput), NAME));
    assert!(page.named_by(page.node(Role::TextInput), "Title"));
    assert_eq!(page.node(Role::Button).label(), Some("Send"));
    assert!(!page.rects.contains_key("title#send"));
}

/// (#2123 journey run 1) The chat-only conversation page's composer carries the same props as the
/// legacy page's (label, multiline, home, activity, hint, send), so it is the same node: a
/// multiline text field named by its visible "Message", with the Send button, also with a long
/// page of lines above it that pushes it past the bottom of the window. A lab's accessibility
/// tree that lists only the label and the button is the lab's view, not a missing node.
#[test]
fn the_chat_only_composer_is_a_multiline_field_named_by_its_label() {
    let mut chat_only = composer();
    chat_only["id"] = json!("wb-composer");
    chat_only["props"] = json!({"label": NAME, "multiline": true, "home": true, "activity": true,
        "hint": "Message Qwen 27B", "send": "Send"});
    let above: Vec<Value> = (0..60)
        .map(|i| json!({"type": "label", "id": format!("l{i}"), "props": {"text": format!("Line {i}")}}))
        .chain([chat_only])
        .collect();
    let Some(page) = Page::new(json!(above)) else {
        return;
    };
    let field = page.node(Role::MultilineTextInput);
    assert!(page.named_by(field, NAME));
    assert_eq!(page.node(Role::Button).label(), Some("Send"));
    assert!(page.rects.contains_key("wb-composer#field"));
}

#[test]
fn the_button_sits_beside_the_field_or_below_when_its_words_are_long() {
    let long = "Send this message to the assistant now";
    let mut wordy = composer();
    wordy["props"]["send"] = json!(long);
    for (width, field, beside) in [(600.0, composer(), true), (300.0, wordy, false)] {
        let Some(page) = Page::wide(width, json!([field])) else {
            return;
        };
        let (f, b) = (page.rects["message#field"], page.rects["message#send"]);
        if beside {
            assert!(b.left() >= f.right() && b.top() < f.bottom(), "{f} {b}");
        } else {
            assert!(b.top() >= f.bottom(), "{f} {b}");
        }
        assert!(b.right() <= width && f.right() <= width, "{f} {b}");
    }
}

#[test]
fn a_press_from_the_keyboard_leaves_the_focus_in_the_field() {
    let Some(mut page) = Page::new(json!([composer()])) else {
        return;
    };
    page.write(SAID);
    page.key_with(egui::Key::Tab, Default::default());
    page.key_with(egui::Key::Enter, Default::default());
    page.frame(vec![]);
    assert_eq!(page.sent().len(), 1);
    let focused = page.nodes.iter().find(|(i, _)| Some(*i) == page.focus);
    assert_eq!(
        focused.map(|(_, n)| n.role()),
        Some(Role::MultilineTextInput)
    );
}

#[test]
fn a_refused_send_keeps_the_text_and_shows_why() {
    let Some(mut page) = Page::new(json!([composer()])) else {
        return;
    };
    let seq = page.send_said();
    page.host.event_result(seq, Err("Busy. Wait.".into()));
    page.frame(vec![]);
    assert_eq!(page.typed(), SAID);
    assert_eq!(
        page.host.panel(&key()).unwrap().notice.as_deref(),
        Some("Busy. Wait.")
    );
    // The caret is at the end, and it can be sent again.
    page.click("message#send");
    assert_eq!(page.sent().len(), 1);
}

#[test]
fn newer_typing_stays_below_the_text_given_back() {
    let Some(mut page) = Page::new(json!([composer()])) else {
        return;
    };
    let seq = page.send_said();
    page.write("next");
    page.host.event_result(seq, Err("Busy. Wait.".into()));
    page.frame(vec![]);
    assert_eq!(page.typed(), format!("{SAID}\nnext"));
    page.click("message#field");
    page.key_with(egui::Key::End, egui::Modifiers::COMMAND);
    page.type_text("!");
    assert_eq!(page.typed(), format!("{SAID}\nnext!"));
}

#[test]
fn an_accepted_send_stays_gone() {
    let Some(mut page) = Page::new(json!([composer()])) else {
        return;
    };
    let seq = page.send_said();
    page.host.event_result(seq, Ok(()));
    page.host.module_gone(M, "stopped");
    page.frame(vec![]);
    assert_eq!(page.typed(), "");
}

#[test]
fn an_unanswered_send_comes_back_when_the_app_goes_or_is_replaced() {
    let Some(mut page) = Page::new(json!([composer()])) else {
        return;
    };
    page.send_said();
    page.host.module_gone(M, "stopped");
    assert_eq!(page.typed(), SAID);

    let Some(mut page) = Page::new(json!([composer()])) else {
        return;
    };
    let seq = page.send_said();
    page.host
        .register(M, "An app", None, &params("i2", json!([composer()])));
    assert_eq!(page.typed(), SAID);
    page.host.event_result(seq, Err("Late.".into()));
    assert_eq!(page.typed(), SAID, "given back once");
}

#[test]
fn the_same_instance_registering_while_it_answers_can_still_refuse() {
    let Some(mut page) = Page::new(json!([composer()])) else {
        return;
    };
    let seq = page.send_said();
    page.host
        .register(M, "An app", None, &params("i1", json!([composer()])));
    assert_eq!(page.typed(), "");
    page.host.event_result(seq, Err("Busy. Wait.".into()));
    page.frame(vec![]);
    assert_eq!(page.typed(), SAID);
}

#[test]
fn input_dropped_for_too_many_unanswered_events_stays_in_the_field() {
    let Some(mut page) = Page::new(json!([composer()])) else {
        return;
    };
    page.write(SAID);
    let mut queued = 0;
    while queued <= hideout_panels::model::MAX_PENDING_EVENTS {
        page.ctrl_enter();
        if page.sent().is_empty() {
            break;
        }
        queued += 1;
        page.type_text(SAID);
    }
    assert_eq!(queued, hideout_panels::model::MAX_PENDING_EVENTS);
    assert_eq!(page.typed(), SAID);
}

#[test]
fn a_field_without_send_sends_as_before() {
    let Some(mut page) = Page::new(json!([
        {"type": "text_input", "id": "message", "props": {"multiline": true}}
    ])) else {
        return;
    };
    assert!(!page.rects.contains_key("message#send"));
    page.write(SAID);
    page.ctrl_enter();
    let sent = page.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    page.host.event_result(sent[0].0, Err("No.".into()));
    page.frame(vec![]);
    assert_eq!(page.typed(), "", "only a field with send keeps it");
}

fn tabbed() -> Value {
    json!([
        {"type": "button", "id": "setup",
         "props": {"label": "Open Engines", "opens": "panel:page#model"}},
        {"type": "tabs", "id": "views", "children": [
            {"type": "column", "id": "talk", "props": {"title": "Talk"}, "children": [
                {"type": "label", "id": "said", "props": {"text": "Nothing yet"}}]},
            {"type": "column", "id": "engines", "props": {"title": "Engines"}, "children": [
                {"type": "section", "id": "more", "props": {"title": "More", "open": false},
                 "children": [
                    {"type": "label", "id": "model", "props": {"text": "No model yet"}}]}]}]}
    ])
}

#[test]
fn a_panel_target_with_a_node_selects_its_tab_once() {
    let Some(mut page) = Page::new(tabbed()) else {
        return;
    };
    assert!(!page.rects.contains_key("model"));
    page.click("setup");
    assert_eq!(
        page.go,
        [Go::Open {
            module: M.into(),
            target: "panel:page#model".into()
        }]
    );
    assert_eq!(
        page.host.navigate(M, "panel:page#model"),
        Some(key()),
        "the window opens that panel"
    );
    page.frame(vec![]);
    page.frame(vec![]);
    assert!(page.rects.contains_key("model"), "{:?}", page.rects.keys());
    let view = page.host.view(&key()).unwrap();
    assert_eq!(view.tab["views"], "engines");
    assert!(view.open["more"]);
    // The user can leave it again, also after the app patches the page.
    page.click("views#talk");
    let patch: UiPatch = serde_json::from_value(json!({"panel": "page", "ops":
        [{"op": "set", "node": "model", "props": {"text": "One model"}}]}))
    .unwrap();
    page.host.patch(M, &patch, Instant::now()).unwrap();
    page.frame(vec![]);
    assert!(page.rects.contains_key("said"));
    assert!(!page.rects.contains_key("model"));
}

#[test]
fn a_node_that_is_not_there_opens_the_panel_as_it_was() {
    let Some(mut page) = Page::new(tabbed()) else {
        return;
    };
    assert_eq!(page.host.navigate(M, "panel:page#nowhere"), Some(key()));
    page.frame(vec![]);
    assert!(page.rects.contains_key("said"));
    assert_eq!(page.host.navigate(M, "panel:nowhere#model"), None);
}

#[test]
fn the_wrong_shapes_are_ui_prop() {
    let refused = |node: Value| {
        let mut host = PanelHost::default();
        let rejected = host.register(M, "An app", None, &params("i1", json!([node])));
        rejected.len() == 1 && rejected[0].error == "ui.prop"
    };
    for props in [
        json!({"send": "Send", "secret": true}),
        json!({"send": "  "}),
        json!({"send": "  ", "multiline": true}),
        json!({"send": true, "multiline": true}),
        json!({"send": null, "multiline": true}),
    ] {
        assert!(
            refused(json!({"type": "text_input", "id": "n", "props": props})),
            "{props}"
        );
    }
    for opens in [
        "panel:page#",
        "panel:#node",
        "panel:page#a#b",
        "panel:Page#a",
    ] {
        assert!(
            refused(json!({"type": "button", "id": "n",
                "props": {"label": "Go", "opens": opens}})),
            "{opens}"
        );
    }
}

/// (#2123 journey run 2) A lab or screen reader that reads a node's own name, not its
/// `labelled_by` link, must find the composer's visible "Message" on the field itself, empty or
/// filled, one line or many.
#[test]
fn the_field_carries_its_label_as_its_own_name_empty_or_filled() {
    let Some(mut page) = Page::new(json!([
        composer(),
        {"type": "text_input", "id": "title", "props": {"label": "Title"}}
    ])) else {
        return;
    };
    assert_eq!(page.node(Role::MultilineTextInput).label(), Some(NAME));
    assert_eq!(page.node(Role::TextInput).label(), Some("Title"));
    page.write(SAID);
    assert_eq!(page.node(Role::MultilineTextInput).label(), Some(NAME));
    assert!(page.named_by(page.node(Role::MultilineTextInput), NAME));
}
