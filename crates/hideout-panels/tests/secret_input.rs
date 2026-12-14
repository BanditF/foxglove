//! The v1.31 `secret` prop of `text_input` (§5.2, #1693): masked, kept in memory for the field
//! only, sent once, and dropped when its panel hides, closes or is registered again. Window-free;
//! the typed key is made up.
use std::collections::HashMap;
use std::time::Instant;

use egui::accesskit::{Node, NodeId, Role};
use hideout_contract::messages::UiPatch;
use hideout_contract::panel::Register;
use hideout_panels::{panel_ui, PanelHost, PanelKey};
use serde_json::{json, Value};

const M: &str = "an.app";
const KEY: &str = "fake-key-Qz7Wv9Kp";
const NAME: &str = "Example API key";
const HELP: &str = "Saved on this PC. Never shown again.";

fn params(slot: &str, extra: Value) -> Register {
    let mut props = json!({"label": NAME, "secret": true, "hint": "Paste your key",
        "description": HELP, "focus_after": "status"});
    for (k, v) in extra.as_object().unwrap() {
        props[k] = v.clone();
    }
    serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "page", "slot": slot, "title": "T", "icon": "mic", "tree":
            {"type": "column", "id": "root", "children": [
                {"type": "text_input", "id": "key", "props": props},
                {"type": "value", "id": "status",
                 "props": {"label": "Status", "value": "No key yet", "live": true}}]}}]}))
    .unwrap()
}

fn key() -> PanelKey {
    PanelKey::new(M, "page")
}

struct Page {
    ctx: egui::Context,
    host: PanelHost,
    rects: HashMap<String, egui::Rect>,
    nodes: Vec<(NodeId, Node)>,
    focus: Option<NodeId>,
    /// Everything egui asked the platform to do in the last frame (the clipboard among it).
    commands: Vec<egui::OutputCommand>,
    /// Every AccessKit update, platform output and painted shape since the start, as text.
    seen: String,
    time: f64,
}

impl Page {
    fn new(slot: &str, extra: Value) -> Option<Page> {
        let Some(fonts) = hideout_panels::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return None;
        };
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.enable_accesskit();
        let mut host = PanelHost::default();
        let rejected = host.register(M, "An app", None, &params(slot, extra));
        assert!(rejected.is_empty(), "{rejected:?}");
        let mut page = Page {
            ctx,
            host,
            rects: HashMap::new(),
            nodes: Vec::new(),
            focus: None,
            commands: Vec::new(),
            seen: String::new(),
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
                egui::vec2(600.0, 600.0),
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
        self.seen.push_str(&format!("{:?}", report.texts));
        self.seen.push_str(&format!(
            "{:?}{:?}",
            out.platform_output.events, out.platform_output.commands
        ));
        // The painted text, glyph by glyph as laid out.
        for s in &out.shapes {
            if let egui::Shape::Text(t) = &s.shape {
                self.seen.push_str(t.galley.text());
                self.seen.extend(
                    t.galley
                        .rows
                        .iter()
                        .flat_map(|r| r.glyphs.iter().map(|g| g.chr)),
                );
            }
        }
        self.commands = out.platform_output.commands.clone();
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

    fn key(&mut self, key: egui::Key) {
        self.key_with(key, Default::default());
    }

    fn type_text(&mut self, text: &str) {
        self.frame(vec![egui::Event::Text(text.into())]);
        self.frame(vec![]);
    }

    fn type_key(&mut self) {
        self.click("key#field");
        self.type_text(KEY);
        assert!(self.host.holds_secret(&key(), "key"));
    }

    /// The `(node, kind, value)` of the events sent since the last call.
    fn sent(&mut self) -> Vec<(String, String, Value)> {
        self.host
            .take_events()
            .into_iter()
            .map(|o| (o.event.node, o.event.kind, o.event.value))
            .collect()
    }

    fn submitted() -> Vec<(String, String, Value)> {
        vec![("key".into(), "submit".into(), json!(KEY))]
    }

    /// Nothing the host keeps, prints or has drawn holds the typed key.
    fn assert_not_kept(&self) {
        let view = format!("{:?}", self.host.view(&key()));
        assert!(!view.contains(KEY), "view state: {view}");
        assert!(
            !format!("{:?}", self.host).contains(KEY),
            "the host's Debug"
        );
        // What a panel cache would be written from: the trees.
        for p in self.host.panels() {
            let bytes = serde_json::to_vec(&p.tree).unwrap();
            assert!(!String::from_utf8(bytes).unwrap().contains(KEY), "the tree");
        }
        assert!(!self.seen.contains(KEY), "drawn or told to the platform");
        let nodes = format!("{:?}", self.nodes);
        assert!(!nodes.contains(KEY), "AccessKit: {nodes}");
    }

    fn field(&self) -> &Node {
        &self
            .nodes
            .iter()
            .find(|(_, n)| n.role() == Role::PasswordInput)
            .expect("a password field")
            .1
    }
}

#[test]
fn what_is_typed_stays_out_of_view_state_debug_trees_paint_and_accesskit() {
    let Some(mut page) = Page::new("page", json!({})) else {
        return;
    };
    page.type_key();
    page.frame(vec![]);
    page.assert_not_kept();
    assert!(page.sent().is_empty(), "typing sends nothing");
    // The field is named by its visible label and carries the description.
    let field = page.field();
    assert_eq!(field.description(), Some(HELP));
    let named = field.labelled_by().iter().any(|id| {
        page.nodes
            .iter()
            .any(|(i, n)| i == id && (n.label() == Some(NAME) || n.value() == Some(NAME)))
    });
    assert!(named, "labelled by the visible label: {field:?}");
}

#[test]
fn enter_sends_it_once_clears_the_field_and_moves_to_focus_after() {
    let Some(mut page) = Page::new("page", json!({})) else {
        return;
    };
    page.type_key();
    page.key(egui::Key::Enter);
    page.frame(vec![]);
    let outgoing = page.host.take_events();
    assert_eq!(outgoing.len(), 1);
    // Neither the event nor the message it becomes prints what was typed.
    assert!(!format!("{outgoing:?}").contains(KEY));
    assert_eq!(outgoing[0].event.kind, "submit");
    assert_eq!(outgoing[0].event.value, json!(KEY));
    assert!(!page.host.holds_secret(&key(), "key"));
    let focused = page.nodes.iter().find(|(i, _)| Some(*i) == page.focus);
    let focused = format!("{focused:?}");
    assert!(focused.contains("No key yet"), "focus: {focused}");
    page.host
        .event_result(outgoing[0].seq, Err("Try again.".into()));
    page.frame(vec![]);
    page.key(egui::Key::Enter);
    assert!(page.sent().is_empty(), "once");
    page.assert_not_kept();
}

#[test]
fn the_save_button_sends_it_once_and_only_when_something_is_typed() {
    let Some(mut page) = Page::new("page", json!({})) else {
        return;
    };
    page.click("key#save");
    page.click("key#field");
    page.key(egui::Key::Enter);
    assert!(page.sent().is_empty(), "nothing typed, nothing sent");
    page.type_key();
    page.click("key#save");
    assert_eq!(page.sent(), Page::submitted());
    assert!(!page.host.holds_secret(&key(), "key"));
    page.click("key#save");
    assert!(page.sent().is_empty());
    page.assert_not_kept();
}

#[test]
fn copy_and_cut_give_nothing_and_undo_brings_nothing_back() {
    let Some(mut page) = Page::new("page", json!({})) else {
        return;
    };
    page.type_key();
    // Long enough at rest that egui's undo history would take a point if it kept one.
    for _ in 0..6 {
        page.frame(vec![]);
    }
    page.type_text("x");
    page.key(egui::Key::Backspace);
    for event in [egui::Event::Copy, egui::Event::Cut] {
        page.key_with(egui::Key::A, egui::Modifiers::COMMAND);
        page.frame(vec![event]);
        assert!(
            !page
                .commands
                .iter()
                .any(|c| matches!(c, egui::OutputCommand::CopyText(t) if !t.is_empty())),
            "{:?}",
            page.commands
        );
    }
    // Cut still empties the field; there is no undo history to bring the text back from.
    page.frame(vec![]);
    page.key_with(egui::Key::Z, egui::Modifiers::COMMAND);
    page.frame(vec![]);
    assert!(!page.host.holds_secret(&key(), "key"));
    page.key(egui::Key::Enter);
    assert!(page.sent().is_empty());
    page.assert_not_kept();
}

#[test]
fn registering_again_drops_it() {
    let Some(mut page) = Page::new("page", json!({})) else {
        return;
    };
    page.type_key();
    page.host
        .register(M, "An app", None, &params("page", json!({})));
    assert!(!page.host.holds_secret(&key(), "key"));
    page.frame(vec![]);
    page.click("key#save");
    assert!(page.sent().is_empty(), "the new field is empty");
    page.assert_not_kept();
}

#[test]
fn hiding_closing_and_the_module_going_drop_it() {
    type Drop = fn(&mut PanelHost);
    let ways: [(&str, Drop); 5] = [
        ("the page leaves the screen", |h| h.set_visible(&[])),
        ("the page closes", |h| h.close_panel(&key())),
        ("the module goes", |h| h.module_gone(M, "stopped")),
        ("the module is removed", |h| h.module_removed(M)),
        ("the panels are quarantined", |h| h.quarantine(M)),
    ];
    for (way, drop) in ways {
        let Some(mut page) = Page::new("page", json!({})) else {
            return;
        };
        page.host.set_visible(&[key()]);
        page.type_key();
        // Still on screen: kept.
        page.host.set_visible(&[key()]);
        assert!(page.host.holds_secret(&key(), "key"));
        drop(&mut page.host);
        assert!(!page.host.holds_secret(&key(), "key"), "{way}");
        page.assert_not_kept();
    }
}

#[test]
fn a_tile_drops_it_when_the_tray_closes_or_the_tile_is_hidden() {
    type Drop = fn(&mut PanelHost);
    let ways: [Drop; 2] = [
        |h| h.set_tray_open(false),
        |h| h.set_tile_hidden(&key(), true),
    ];
    for drop in ways {
        let Some(mut page) = Page::new("tile", json!({})) else {
            return;
        };
        page.host.set_tray_open(true);
        page.type_key();
        drop(&mut page.host);
        assert!(!page.host.holds_secret(&key(), "key"));
    }
}

#[test]
fn a_patch_that_removes_the_field_or_its_secret_drops_it() {
    for ops in [
        json!([{"op": "remove", "node": "key"}]),
        json!([{"op": "set", "node": "key", "props": {"secret": null}}]),
    ] {
        let Some(mut page) = Page::new("page", json!({})) else {
            return;
        };
        page.type_key();
        let patch: UiPatch = serde_json::from_value(json!({"panel": "page", "ops": ops})).unwrap();
        page.host.patch(M, &patch, Instant::now()).unwrap();
        assert!(!page.host.holds_secret(&key(), "key"));
        page.frame(vec![]);
        page.assert_not_kept();
    }
}

#[test]
fn a_patch_elsewhere_keeps_it_and_a_value_patched_in_is_refused() {
    let Some(mut page) = Page::new("page", json!({})) else {
        return;
    };
    page.type_key();
    let t = Instant::now();
    let patch = |ops: Value| -> UiPatch {
        serde_json::from_value(json!({"panel": "page", "ops": ops})).unwrap()
    };
    page.host
        .patch(
            M,
            &patch(json!([{"op": "set", "node": "status", "props": {"value": "Waiting"}}])),
            t,
        )
        .unwrap();
    assert!(page.host.holds_secret(&key(), "key"));
    let refused = page.host.patch(
        M,
        &patch(json!([{"op": "set", "node": "key", "props": {"value": "x"}}])),
        t + std::time::Duration::from_secs(1),
    );
    assert!(refused.is_err(), "{refused:?}");
}

#[test]
fn a_secret_node_with_a_value_multiline_or_a_non_boolean_secret_is_ui_prop() {
    for extra in [
        json!({"value": "x"}),
        json!({"value": null}),
        json!({"multiline": true}),
        json!({"secret": "yes"}),
        json!({"secret": 1}),
    ] {
        let mut host = PanelHost::default();
        // `value: null` must stay a present key.
        let rejected = host.register(M, "An app", None, &params("page", extra.clone()));
        assert_eq!(rejected.len(), 1, "{extra}");
        assert_eq!(rejected[0].error, "ui.prop", "{extra}");
    }
    for extra in [
        json!({"multiline": false}),
        json!({"secret": false, "value": "x"}),
    ] {
        let mut host = PanelHost::default();
        let rejected = host.register(M, "An app", None, &params("page", extra.clone()));
        assert!(rejected.is_empty(), "{extra}: {rejected:?}");
    }
}

/// (#1806) The most a `secret` field sends: 4 KiB, well above the 2,048 bytes an app accepts.
const CAP: usize = hideout_contract::panel::MAX_SECRET_SUBMIT_BYTES;

fn submit(host: &mut PanelHost, node: &str, value: Value) -> Vec<(String, Value)> {
    host.emit(hideout_panels::model::Interaction {
        key: key(),
        node: node.into(),
        kind: "submit".into(),
        value,
        optimistic: false,
    });
    host.take_events()
        .into_iter()
        .map(|o| (o.event.node, o.event.value))
        .collect()
}

#[test]
fn the_host_refuses_a_secret_over_the_cap_and_sends_nothing() {
    let mut host = PanelHost::default();
    assert!(host
        .register(M, "An app", None, &params("page", json!({})))
        .is_empty());
    // Fake text of the sizes around the cap; nothing real.
    let at = "k".repeat(CAP);
    assert_eq!(
        submit(&mut host, "key", json!(at.clone())),
        [("key".into(), json!(at))]
    );
    assert!(host.panels()[0].notice.is_none());
    let over = "k".repeat(CAP + 1);
    assert!(
        submit(&mut host, "key", json!(over)).is_empty(),
        "refused at the hub"
    );
    let huge = "k".repeat(300 * 1024);
    assert!(submit(&mut host, "key", json!(huge)).is_empty());
    let said = host.panels()[0]
        .notice
        .clone()
        .expect("a line under the panel says why");
    assert_eq!(said, hideout_panels::model::SECRET_TOO_LONG);
    assert!(said.ends_with("paste it again.") && !said.contains("kkkkkkkk"));
    // The refusal is not in flight: nothing waits for an answer, and the next input goes.
    let ok = submit(&mut host, "key", json!(KEY));
    assert_eq!(ok, [("key".to_string(), json!(KEY))]);
    assert!(
        host.panels()[0].notice.is_none(),
        "the next input clears the line"
    );
}

#[test]
fn only_a_secret_field_has_the_cap() {
    let mut host = PanelHost::default();
    let tree: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "page", "slot": "page", "title": "T", "icon": "mic", "tree":
            {"type": "column", "id": "root", "children": [
                {"type": "text_input", "id": "plain", "props": {"label": "Plain"}}]}}]}))
    .unwrap();
    assert!(host.register(M, "An app", None, &tree).is_empty());
    let long = "n".repeat(CAP + 1);
    assert_eq!(
        submit(&mut host, "plain", json!(long)).len(),
        1,
        "a plain field is unchanged"
    );
}

#[test]
fn a_paste_over_the_cap_typed_into_the_field_is_refused_and_the_field_empties() {
    let Some(mut page) = Page::new("page", json!({})) else {
        return;
    };
    page.click("key#field");
    page.type_text(&"z".repeat(CAP + 1));
    assert!(page.host.holds_secret(&key(), "key"));
    page.key(egui::Key::Enter);
    page.frame(vec![]);
    assert!(page.sent().is_empty(), "nothing goes to the app");
    assert!(
        !page.host.holds_secret(&key(), "key"),
        "the paste is let go"
    );
    assert!(page.host.panels()[0].notice.is_some());
}
