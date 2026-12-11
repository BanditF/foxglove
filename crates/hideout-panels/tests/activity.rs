// SPDX-License-Identifier: MIT
//! The `activity` prop of a `text_input` and the `ui.activity` notification (§5.2, §5.3, spec
//! v1.46): what is accepted and refused (`ui.prop`) at the root, nested, and in a `ui.patch`; what
//! the host sends (one per field in 5 seconds on a hand-set clock, never text, only for a marked
//! field of a live, shown panel, only to its owner); and what a drawn field reports. Window-free,
//! mock-only; all text is made up.
use std::time::{Duration, Instant};

use egui::accesskit::NodeId;
use hideout_contract::messages::{check_params, ActivityKind, UiPatch};
use hideout_contract::panel::{register_known, Register, LIMITS};
use hideout_panels::{panel_ui, PanelHost, PanelKey, ACTIVITY_EVERY};
use serde_json::{json, Value};

const M: &str = "an.app";

fn field(props: Value) -> Value {
    let mut p = json!({"label": "Message", "multiline": true, "send": "Send"});
    for (k, v) in props.as_object().unwrap() {
        p[k] = v.clone();
    }
    json!({"type": "text_input", "id": "message", "props": p})
}

fn page(child: Value, wrap: Option<&str>) -> Register {
    let inner = match wrap {
        Some(kind) => json!({"type": kind, "id": "box", "children": [child]}),
        None => child,
    };
    serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "page", "slot": "page", "title": "Page", "icon": "mic", "tree":
            {"type": "column", "id": "root", "children": [inner]}}]}))
    .unwrap()
}

fn refusals(p: &Register) -> Vec<String> {
    let (_, rejected) = register_known(p, None, None, None, &LIMITS);
    rejected.into_iter().map(|r| format!("{r:?}")).collect()
}

fn key() -> PanelKey {
    PanelKey::new(M, "page")
}

/// A host with the page registered, its panel on screen and the prop as given.
fn host_with(props: Value) -> PanelHost {
    let mut host = PanelHost::default();
    let rejected = host.register(M, "An app", None, &page(field(props), None));
    assert!(rejected.is_empty(), "{rejected:?}");
    host.set_visible(&[key()]);
    let _ = host.take_visibility();
    host
}

#[test]
fn what_must_hold_for_the_prop_at_the_root_and_nested() {
    for wrap in [None, Some("row"), Some("group"), Some("section")] {
        for good in [json!(true), json!(false)] {
            let got = refusals(&page(field(json!({"activity": good})), wrap));
            assert!(got.is_empty(), "{wrap:?} {good}: {got:?}");
        }
        assert!(refusals(&page(field(json!({})), wrap)).is_empty());
        for bad in [
            json!("true"),
            json!("false"),
            json!(1),
            json!(0),
            json!(null),
            json!([true]),
            json!({}),
        ] {
            let got = refusals(&page(field(json!({"activity": bad})), wrap));
            assert!(
                got.len() == 1 && got[0].contains("ui.prop"),
                "{wrap:?} {bad}: {got:?}"
            );
        }
        // Not on a secret field: what is typed there is not for the hub to report on.
        let secret = json!({"type": "text_input", "id": "message",
            "props": {"label": "Key", "secret": true, "activity": true}});
        let got = refusals(&page(secret, wrap));
        assert!(got.len() == 1 && got[0].contains("ui.prop"), "{got:?}");
        let secret = json!({"type": "text_input", "id": "message",
            "props": {"label": "Key", "secret": true, "activity": false}});
        assert!(refusals(&page(secret, wrap)).is_empty());
    }
}

#[test]
fn another_node_type_ignores_the_prop() {
    for node in [
        json!({"type": "label", "id": "x", "props": {"text": "hi", "activity": 7}}),
        json!({"type": "toggle", "id": "x", "props": {"label": "T", "value": true, "activity": "yes"}}),
        json!({"type": "choice", "id": "x", "props": {"label": "C", "options": ["a"], "value": "a", "activity": null}}),
    ] {
        let got = refusals(&page(node.clone(), None));
        assert!(got.is_empty(), "{node}: {got:?}");
    }
    // And such a node never reports: nothing to mark.
    let mut host = PanelHost::default();
    let node = json!({"type": "label", "id": "message", "props": {"text": "hi", "activity": true}});
    assert!(host
        .register(M, "An app", None, &page(node, None))
        .is_empty());
    host.set_visible(&[key()]);
    host.note_activity(&key(), "message", ActivityKind::Typing, Instant::now());
    assert!(host.take_activity().is_empty());
}

#[test]
fn a_patch_cannot_set_a_bad_value_and_a_good_one_is_taken() {
    let mut host = host_with(json!({}));
    let now = Instant::now();
    let set = |v: Value| -> UiPatch {
        serde_json::from_value(json!({"panel": "page", "ops": [
            {"op": "set", "node": "message", "props": {"activity": v}}]}))
        .unwrap()
    };
    let at = |n: u64| now + Duration::from_secs(10 * n);
    for (n, bad) in [json!("true"), json!(1), json!([true])]
        .into_iter()
        .enumerate()
    {
        let err = host
            .patch(M, &set(bad.clone()), at(n as u64 + 1))
            .unwrap_err();
        assert!(format!("{err:?}").contains("UiProp"), "{bad}: {err:?}");
    }
    // The tree kept its old value: nothing is reported yet.
    host.note_activity(&key(), "message", ActivityKind::Focus, now);
    assert!(host.take_activity().is_empty());
    host.patch(M, &set(json!(true)), at(10)).unwrap();
    host.note_activity(&key(), "message", ActivityKind::Focus, now);
    assert_eq!(host.take_activity().len(), 1);
    // A null removes the prop, as for every prop; the field is quiet again.
    host.patch(M, &set(json!(null)), at(11)).unwrap();
    host.note_activity(
        &key(),
        "message",
        ActivityKind::Typing,
        now + Duration::from_secs(60),
    );
    assert!(host.take_activity().is_empty());
}

#[test]
fn at_most_one_per_field_in_five_seconds_and_nothing_is_kept_for_later() {
    let mut host = host_with(json!({"activity": true}));
    let t0 = Instant::now();
    let at = |ms: u64| t0 + Duration::from_millis(ms);
    host.note_activity(&key(), "message", ActivityKind::Focus, at(0));
    // Inside the window, either kind: dropped.
    host.note_activity(&key(), "message", ActivityKind::Typing, at(1));
    host.note_activity(&key(), "message", ActivityKind::Focus, at(2_000));
    host.note_activity(&key(), "message", ActivityKind::Typing, at(4_999));
    let sent = host.take_activity();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, M);
    assert_eq!(sent[0].1.kind, ActivityKind::Focus);
    // Nothing trails: with no new event, nothing more comes, however long it is.
    assert!(host.take_activity().is_empty());
    // The first event after the window is the next report (at exactly 5 s it is).
    host.note_activity(&key(), "message", ActivityKind::Typing, at(5_000));
    let sent = host.take_activity();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1.kind, ActivityKind::Typing);
    // The window counts from the one sent, not from the dropped ones.
    host.note_activity(&key(), "message", ActivityKind::Typing, at(9_999));
    assert!(host.take_activity().is_empty());
    host.note_activity(&key(), "message", ActivityKind::Typing, at(10_000));
    assert_eq!(host.take_activity().len(), 1);
    assert_eq!(ACTIVITY_EVERY, Duration::from_secs(5));
}

#[test]
fn each_field_has_its_own_window() {
    let mut host = PanelHost::default();
    let two = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "page", "slot": "page", "title": "Page", "icon": "mic", "tree":
            {"type": "column", "id": "root", "children": [
                {"type": "text_input", "id": "a", "props": {"label": "A", "activity": true}},
                {"type": "text_input", "id": "b", "props": {"label": "B", "activity": true}},
                {"type": "text_input", "id": "c", "props": {"label": "C"}}]}}]}))
    .unwrap();
    assert!(host.register(M, "An app", None, &two).is_empty());
    host.set_visible(&[key()]);
    let t = Instant::now();
    for node in ["a", "b", "c", "nope"] {
        host.note_activity(&key(), node, ActivityKind::Typing, t);
    }
    let nodes: Vec<String> = host
        .take_activity()
        .into_iter()
        .map(|(_, a)| a.node)
        .collect();
    assert_eq!(nodes, ["a", "b"], "c is not marked, nope is not a node");
}

#[test]
fn never_for_a_hidden_closed_stopped_or_unknown_panel_and_only_to_the_owner() {
    let t = Instant::now();
    // Hidden (another tab, minimised), then on screen again.
    let mut host = host_with(json!({"activity": true}));
    host.set_visible(&[]);
    host.note_activity(&key(), "message", ActivityKind::Focus, t);
    assert!(host.take_activity().is_empty(), "hidden");
    host.set_visible(&[key()]);
    host.note_activity(&key(), "message", ActivityKind::Focus, t);
    let sent = host.take_activity();
    assert_eq!(sent.len(), 1);
    // To the app that owns the panel: its id is the module, the panel is its own.
    assert_eq!(sent[0].0, M);
    assert_eq!(sent[0].1.panel, "page");
    // Another app's panel, a panel nobody registered: nothing.
    host.note_activity(
        &PanelKey::new("other.app", "page"),
        "message",
        ActivityKind::Typing,
        t,
    );
    host.note_activity(
        &PanelKey::new(M, "nope"),
        "message",
        ActivityKind::Typing,
        t,
    );
    assert!(host.take_activity().is_empty());
    // Closed: the same.
    let mut host = host_with(json!({"activity": true}));
    host.close_panel(&key());
    host.set_visible(&[]);
    host.note_activity(&key(), "message", ActivityKind::Typing, t);
    assert!(host.take_activity().is_empty(), "closed");
    // The app goes: what was queued and its windows go with it.
    let mut host = host_with(json!({"activity": true}));
    host.note_activity(&key(), "message", ActivityKind::Typing, t);
    host.module_removed(M);
    assert!(host.take_activity().is_empty());
}

#[test]
fn the_notification_carries_the_panel_the_node_and_the_kind_and_nothing_else() {
    let mut host = host_with(json!({"activity": true}));
    host.note_activity(&key(), "message", ActivityKind::Typing, Instant::now());
    let (_, activity) = host.take_activity().remove(0);
    let wire = serde_json::to_value(&activity).unwrap();
    assert_eq!(
        wire,
        json!({"panel": "page", "node": "message", "kind": "typing"})
    );
    assert!(check_params("ui.activity", &wire).is_ok());
    let focus = json!({"panel": "page", "node": "message", "kind": "focus"});
    assert!(check_params("ui.activity", &focus).is_ok());
    // A payload with text or its length is not a ui.activity.
    for extra in ["text", "value", "length", "len", "chars"] {
        let mut bad = wire.clone();
        bad[extra] = json!(5);
        assert!(check_params("ui.activity", &bad).is_err(), "{extra}");
    }
}

#[test]
fn the_transcript_fixture_is_made_of_valid_messages() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/hideout-vectors/transcripts/ui/activity.json");
    let t: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut seen = Vec::new();
    for step in t["steps"].as_array().unwrap() {
        let Some(msg) = step.get("msg") else { continue };
        if msg["method"] == "ui.activity" {
            assert_eq!(step["from"], "hub");
            assert_eq!(step["to"], "module");
            check_params("ui.activity", &msg["params"]).unwrap();
            let keys: Vec<&String> = msg["params"].as_object().unwrap().keys().collect();
            assert_eq!(keys.len(), 3, "{keys:?}: panel, node, kind only");
            seen.push(msg["params"]["kind"].as_str().unwrap().to_string());
        }
    }
    assert_eq!(seen, ["focus", "typing"]);
}

// What a drawn field reports (the renderer's half), with real key and pointer events.

struct Page {
    ctx: egui::Context,
    host: PanelHost,
    rects: std::collections::HashMap<String, egui::Rect>,
    time: f64,
    #[allow(dead_code)]
    focus: Option<NodeId>,
}

impl Page {
    fn new(props: Value) -> Option<Page> {
        let fonts = hideout_panels::render::test_fonts()?;
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        let mut page = Page {
            ctx,
            host: host_with(props),
            rects: Default::default(),
            time: 0.0,
            focus: None,
        };
        page.frame(vec![]);
        page.frame(vec![]);
        Some(page)
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 0.5;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 600.0),
            )),
            time: Some(self.time),
            focused: true,
            events,
            ..Default::default()
        };
        let mut report = None;
        let _ = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                report = Some(panel_ui(&mut self.host, ui, &key()));
            });
        });
        self.rects = report.unwrap().rects;
    }

    fn click_field(&mut self) {
        let at = self.rects["message#field"].center();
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

    fn type_text(&mut self, text: &str) {
        self.frame(vec![egui::Event::Text(text.into())]);
        self.frame(vec![]);
    }

    fn kinds(&mut self) -> Vec<ActivityKind> {
        self.host
            .take_activity()
            .into_iter()
            .map(|(_, a)| a.kind)
            .collect()
    }
}

#[test]
fn taking_the_field_reports_focus_and_typing_inside_the_window_is_dropped() {
    let Some(mut p) = Page::new(json!({"activity": true})) else {
        return;
    };
    assert!(p.kinds().is_empty(), "drawing alone reports nothing");
    p.click_field();
    assert_eq!(p.kinds(), [ActivityKind::Focus]);
    // Typing at once is inside the 5 seconds of that report: dropped, not kept.
    p.type_text("hello");
    assert!(p.kinds().is_empty());
    let sent = p.host.take_events();
    assert!(
        sent.is_empty(),
        "typing sends no ui.event, only the submit does"
    );
}

#[test]
fn a_field_without_the_prop_reports_nothing() {
    for props in [json!({}), json!({"activity": false})] {
        let Some(mut p) = Page::new(props) else {
            return;
        };
        p.click_field();
        p.type_text("hello");
        assert!(p.kinds().is_empty());
    }
}

#[test]
fn a_panel_the_app_was_never_told_is_visible_reports_nothing() {
    let t = Instant::now();
    // Registered, never on screen: no ui.visibility sent yet.
    let mut host = PanelHost::default();
    assert!(host
        .register(
            M,
            "An app",
            None,
            &page(field(json!({"activity": true})), None)
        )
        .is_empty());
    host.note_activity(&key(), "message", ActivityKind::Focus, t);
    assert!(host.take_activity().is_empty(), "never shown");
    host.set_visible(&[key()]);
    host.note_activity(&key(), "message", ActivityKind::Focus, t);
    assert_eq!(host.take_activity().len(), 1, "shown");
}

#[test]
fn a_new_instance_starts_with_a_fresh_window() {
    let t = Instant::now();
    let mut host = host_with(json!({"activity": true}));
    host.note_activity(&key(), "message", ActivityKind::Typing, t);
    assert_eq!(host.take_activity().len(), 1);
    let again = serde_json::from_value(json!({"instance": "i2", "panels": [
        {"id": "page", "slot": "page", "title": "Page", "icon": "mic", "tree":
            {"type": "column", "id": "root", "children": [field(json!({"activity": true}))]}}]}))
    .unwrap();
    assert!(host.register(M, "An app", None, &again).is_empty());
    host.set_visible(&[key()]);
    host.note_activity(
        &key(),
        "message",
        ActivityKind::Typing,
        t + Duration::from_secs(1),
    );
    assert_eq!(host.take_activity().len(), 1);
}
