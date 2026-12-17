// SPDX-License-Identifier: MIT
//! Accessibility `SetValue` on text fields (#1755): UI Automation's `ValuePattern.SetValue`
//! (voice input and other assistive tools) reaches the field the way typed text does, so the
//! draft, the Send button and the undo history follow. Window-free; all text is made up.
use std::collections::HashMap;

use egui::accesskit::{Action, ActionData, ActionRequest, Node, NodeId, Role};
use hideout_contract::panel::Register;
use hideout_panels::{panel_ui, Go, PanelHost, PanelKey};
use serde_json::{json, Value};

const M: &str = "an.app";
const NAME: &str = "Message";
const SAID: &str = "dictated words";

fn composer() -> Value {
    json!({"type": "text_input", "id": "message",
        "props": {"label": NAME, "hint": "Write here", "multiline": true, "send": "Send"}})
}

fn title() -> Value {
    json!({"type": "text_input", "id": "title", "props": {"label": "Title"}})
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

    fn type_text(&mut self, text: &str) {
        self.frame(vec![egui::Event::Text(text.into())]);
        self.frame(vec![]);
    }

    fn typed_in(&self, id: &str) -> &str {
        self.host
            .view(&key())
            .and_then(|v| v.text.get(id))
            .map_or("", String::as_str)
    }

    fn typed(&self) -> &str {
        self.typed_in("message")
    }

    fn node(&self, role: Role) -> &Node {
        &self
            .nodes
            .iter()
            .find(|(_, n)| n.role() == role)
            .unwrap_or_else(|| panic!("no {role:?}"))
            .1
    }

    /// What UIA's `ValuePattern.SetValue` becomes: an AccessKit `SetValue` aimed at the node.
    fn set_value(&mut self, role: Role, value: &str) {
        let target = self
            .nodes
            .iter()
            .find(|(_, n)| n.role() == role)
            .unwrap_or_else(|| panic!("no {role:?}"))
            .0;
        self.frame(vec![egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::SetValue,
            target,
            data: Some(ActionData::Value(value.into())),
        })]);
        self.frame(vec![]);
    }

    fn send_off(&self) -> bool {
        self.node(Role::Button).is_disabled()
    }
}

#[test]
fn set_value_fills_the_message_box_and_turns_send_on() {
    let Some(mut page) = Page::new(json!([composer()])) else {
        return;
    };
    assert!(page.send_off());
    assert!(page
        .node(Role::MultilineTextInput)
        .supports_action(Action::SetValue));
    page.set_value(Role::MultilineTextInput, SAID);
    assert_eq!(page.typed(), SAID);
    assert!(!page.send_off(), "Send is on");
    assert_eq!(page.node(Role::MultilineTextInput).value(), Some(SAID));
    // The same send path as typed text.
    page.click("message#send");
    let sent: Vec<_> = page
        .host
        .take_events()
        .into_iter()
        .map(|o| o.event.value)
        .collect();
    assert_eq!(sent, vec![json!(SAID)]);
    assert_eq!(page.typed(), "");
}

#[test]
fn set_value_replaces_typed_text_and_goes_into_the_undo_history() {
    let Some(mut page) = Page::new(json!([composer()])) else {
        return;
    };
    page.click("message#field");
    page.type_text("typed first");
    // Let the typed text settle as its own undo point, as a pause does between two edits.
    for _ in 0..6 {
        page.frame(vec![]);
    }
    page.set_value(Role::MultilineTextInput, SAID);
    assert_eq!(page.typed(), SAID);
    for _ in 0..6 {
        page.frame(vec![]);
    }
    page.key_with(egui::Key::Z, egui::Modifiers::COMMAND);
    page.frame(vec![]);
    assert_eq!(page.typed(), "typed first", "Ctrl+Z undoes the set");
    // The caret sits at the end of what was set: more typing follows it.
    page.set_value(Role::MultilineTextInput, SAID);
    page.type_text("!");
    assert_eq!(page.typed(), format!("{SAID}!"));
}

#[test]
fn an_empty_value_clears_the_box_and_turns_send_off() {
    let Some(mut page) = Page::new(json!([composer()])) else {
        return;
    };
    page.set_value(Role::MultilineTextInput, SAID);
    assert!(!page.send_off());
    page.set_value(Role::MultilineTextInput, "");
    assert_eq!(page.typed(), "");
    assert!(page.send_off());
}

#[test]
fn an_oversized_value_is_refused_and_the_draft_stays() {
    let Some(mut page) = Page::new(json!([composer()])) else {
        return;
    };
    page.set_value(Role::MultilineTextInput, SAID);
    let over = "x".repeat(hideout_panels::render::MAX_SET_VALUE_BYTES + 1);
    page.set_value(Role::MultilineTextInput, &over);
    assert_eq!(page.typed(), SAID, "refused whole, not cut");
    // Exactly the cap is taken.
    let cap = "y".repeat(hideout_panels::render::MAX_SET_VALUE_BYTES);
    page.set_value(Role::MultilineTextInput, &cap);
    assert_eq!(page.typed().len(), cap.len());
}

#[test]
fn a_one_line_field_takes_set_value_with_line_breaks_as_spaces() {
    let Some(mut page) = Page::new(json!([composer(), title()])) else {
        return;
    };
    page.set_value(Role::TextInput, "one\r\ntwo\nthree");
    assert_eq!(page.typed_in("title"), "one  two three");
    assert_eq!(page.typed(), "", "the other field is untouched");
}
