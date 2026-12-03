//! The v1.31 slider, colour and button-target props (§5.2, §5.3, #1696). Window-free.
use std::collections::HashMap;

use egui::accesskit::{Node, Role};
use hideout_contract::panel::{register_known, Register, LIMITS};
use hideout_panels::{panel_ui, Go, PanelHost, PanelKey};
use serde_json::{json, Value};

const M: &str = "an.app";

fn params(nodes: Value) -> Register {
    serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "page", "slot": "page", "title": "T", "icon": "mic", "tree":
            {"type": "column", "id": "root", "children": nodes}},
        {"id": "lighting", "slot": "page", "title": "Lighting", "icon": "mic", "tree":
            {"type": "column", "id": "root2", "children": []}}]}))
    .unwrap()
}

fn key() -> PanelKey {
    PanelKey::new(M, "page")
}

struct Page {
    ctx: egui::Context,
    host: PanelHost,
    rects: HashMap<String, egui::Rect>,
    texts: Vec<String>,
    go: Vec<Go>,
    nodes: Vec<Node>,
    time: f64,
}

impl Page {
    fn new(nodes: Value) -> Option<Page> {
        let Some(fonts) = hideout_panels::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return None;
        };
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.enable_accesskit();
        let mut host = PanelHost::default();
        let rejected = host.register(M, "An app", None, &params(nodes));
        assert!(rejected.is_empty(), "{rejected:?}");
        let mut page = Page {
            ctx,
            host,
            rects: HashMap::new(),
            texts: Vec::new(),
            go: Vec::new(),
            nodes: Vec::new(),
            time: 0.0,
        };
        page.frame(vec![]);
        page.frame(vec![]);
        Some(page)
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        // Far enough apart that two presses are not a double click.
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
        let out = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                report = Some(panel_ui(&mut self.host, ui, &key()));
            });
        });
        let report = report.unwrap();
        self.rects = report.rects;
        self.texts = report.texts;
        self.go.extend(report.go);
        if let Some(update) = out.platform_output.accesskit_update {
            self.nodes = update.nodes.into_iter().map(|(_, n)| n).collect();
        }
    }

    /// The values of the `change` events sent since the last call, as `(node, value)`.
    fn sent(&mut self) -> Vec<(String, Value)> {
        self.host
            .take_events()
            .into_iter()
            .map(|o| {
                assert_eq!(o.event.kind, "change");
                (o.event.node, o.event.value)
            })
            .collect()
    }

    fn press(&mut self, at: egui::Pos2, pressed: bool) {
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

    fn click(&mut self, node: &str) {
        let at = self.rects[node].center();
        self.press(at, true);
        self.press(at, false);
        self.frame(vec![]);
    }

    fn key(&mut self, key: egui::Key) {
        let event = |pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Default::default(),
        };
        self.frame(vec![event(true)]);
        self.frame(vec![event(false)]);
    }

    fn named(&self, role: Role, name: &str) -> bool {
        self.nodes
            .iter()
            .any(|n| n.role() == role && n.label() == Some(name))
    }

    fn labels(&self) -> Vec<(Role, Option<&str>)> {
        self.nodes.iter().map(|n| (n.role(), n.label())).collect()
    }

    /// A point on the rail of a slider (100 points wide, at the left of its row).
    fn rail(&self, node: &str, along: f32) -> egui::Pos2 {
        let r = self.rects[node];
        egui::pos2(r.left() + 100.0 * along, r.center().y)
    }
}

fn slider(extra: Value) -> Value {
    let mut props = json!({"label": "Brightness", "min": 0, "max": 100, "value": 50, "step": 1});
    for (k, v) in extra.as_object().unwrap() {
        props[k] = v.clone();
    }
    json!([{"type": "slider", "id": "s", "props": props}])
}

#[test]
fn a_slider_with_no_value_says_so_and_has_no_handle() {
    for missing in [json!(null), json!("68")] {
        let Some(mut page) = Page::new(slider(json!({"value": missing}))) else {
            return;
        };
        assert_eq!(page.texts, ["Brightness: not reported yet"]);
        assert!(
            !page.nodes.iter().any(|n| n.role() == Role::Slider),
            "{:?}",
            page.labels()
        );
        let at = page.rail("s", 0.8);
        page.press(at, true);
        page.press(at, false);
        page.key(egui::Key::Tab);
        page.key(egui::Key::ArrowRight);
        assert_eq!(page.sent(), []);
    }
}

#[test]
fn a_release_slider_sends_once_when_let_go_and_once_a_key_step() {
    let Some(mut page) = Page::new(slider(json!({"commit": "release"}))) else {
        return;
    };
    assert_eq!(page.sent(), [], "drawing sends nothing");
    let (from, to) = (page.rail("s", 0.2), page.rail("s", 0.8));
    page.press(from, true);
    page.frame(vec![egui::Event::PointerMoved(page.rail("s", 0.5))]);
    page.frame(vec![egui::Event::PointerMoved(to)]);
    page.frame(vec![]);
    assert_eq!(page.sent(), [], "nothing while it is held");
    page.press(to, false);
    page.frame(vec![]);
    let sent = page.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    let v = sent[0].1.as_f64().unwrap();
    assert!(v > 60.0, "the value under the pointer: {v}");
    // A key step on the focused slider: one send each, of one step; a page key is five.
    page.key(egui::Key::Tab);
    page.frame(vec![]);
    assert_eq!(page.sent(), []);
    page.key(egui::Key::ArrowRight);
    assert_eq!(page.sent(), [("s".into(), json!(v + 1.0))]);
    page.key(egui::Key::PageDown);
    assert_eq!(page.sent(), [("s".into(), json!(v - 4.0))]);
    page.frame(vec![]);
    assert_eq!(page.sent(), []);
}

#[test]
fn a_slider_without_commit_sends_as_it_moves() {
    let Some(mut page) = Page::new(slider(json!({}))) else {
        return;
    };
    let from = page.rail("s", 0.2);
    page.press(from, true);
    page.frame(vec![egui::Event::PointerMoved(page.rail("s", 0.8))]);
    assert!(!page.sent().is_empty(), "sent before the release");
}

#[test]
fn an_off_step_reading_is_not_sent_back() {
    let Some(mut page) = Page::new(slider(json!({"value": 140.4, "step": 5}))) else {
        return;
    };
    page.frame(vec![]);
    assert_eq!(page.sent(), []);
}

#[test]
fn slider_and_colour_names_reach_a_screen_reader() {
    let Some(page) = Page::new(json!([
        {"type": "slider", "id": "s", "props":
            {"label": "Left", "name": "Left brightness", "value": 68, "min": 0, "max": 100,
             "suffix": " %"}},
        {"type": "color", "id": "c", "props": {"label": "Colour", "name": "Layer 1 colour",
            "value": "#ff7a00", "swatches": [
                {"name": "Bandit orange", "value": "#FF7A00"},
                {"name": "White", "value": "#ffffff"}]}}
    ])) else {
        return;
    };
    assert!(
        page.named(Role::Slider, "Left brightness"),
        "{:?}",
        page.labels()
    );
    assert!(
        page.named(Role::Button, "Bandit orange, selected"),
        "{:?}",
        page.labels()
    );
    assert!(page.named(Role::Button, "White"), "{:?}", page.labels());
    assert!(
        page.nodes
            .iter()
            .any(|n| n.label() == Some("Layer 1 colour")),
        "{:?}",
        page.labels()
    );
}

#[test]
fn a_swatch_press_sends_its_value_and_the_picker_can_be_left_out() {
    let Some(mut page) = Page::new(json!([
        {"type": "color", "id": "c", "props": {"label": "Colour", "picker": false,
            "swatches": [{"name": "White", "value": "#ffffff"}]}}
    ])) else {
        return;
    };
    assert!(!page.rects.contains_key("c#picker"));
    assert!(
        page.named(Role::Button, "White"),
        "none is selected without a value"
    );
    page.click("c#0");
    assert_eq!(page.sent(), [("c".into(), json!("#ffffff"))]);
    assert!(
        page.named(Role::Button, "White, selected"),
        "{:?}",
        page.labels()
    );
}

#[test]
fn apps_and_panel_targets_are_for_the_hub_to_open() {
    let Some(mut page) = Page::new(json!([
        {"type": "button", "id": "a", "props": {"label": "Open Apps", "opens": "apps"}},
        {"type": "button", "id": "b", "props": {"label": "Lighting", "opens": "panel:lighting"}}
    ])) else {
        return;
    };
    page.click("a");
    page.click("b");
    let open = |t: &str| Go::Open {
        module: M.into(),
        target: t.into(),
    };
    assert_eq!(page.go, [open("apps"), open("panel:lighting")]);
    assert_eq!(page.sent(), []);
    assert_eq!(page.host.navigate(M, "apps"), None, "the hub's own page");
    assert_eq!(
        page.host.navigate(M, "panel:lighting"),
        Some(PanelKey::new(M, "lighting"))
    );
    assert_eq!(page.host.navigate(M, "panel:nowhere"), None);
    assert_eq!(page.host.navigate("other.app", "panel:lighting"), None);
}

#[test]
fn a_prop_of_the_wrong_shape_is_ui_prop() {
    let refused = |kind: &str, props: Value| {
        let p = params(json!([{"type": kind, "id": "n", "props": props}]));
        let (_, rejected) = register_known(&p, None, None, None, &LIMITS);
        let said = format!("{rejected:?}");
        rejected.len() == 1 && said.contains("ui.prop")
    };
    for (kind, props) in [
        ("slider", json!({"name": 1})),
        ("slider", json!({"suffix": false})),
        ("slider", json!({"commit": 1})),
        ("slider", json!({"step": 0})),
        ("slider", json!({"step": "1"})),
        ("color", json!({"label": 1})),
        ("color", json!({"picker": "no"})),
        ("color", json!({"swatches": "white"})),
        ("color", json!({"swatches": [{"value": "#ffffff"}]})),
        (
            "color",
            json!({"swatches": [{"name": " ", "value": "#ffffff"}]}),
        ),
        (
            "color",
            json!({"swatches": [{"name": "White", "value": "#fff"}]}),
        ),
        ("button", json!({"label": "x", "opens": "panel:"})),
        ("button", json!({"label": "x", "opens": "panel:Not An Id"})),
        ("button", json!({"label": "x", "opens": "apps#row"})),
    ] {
        assert!(refused(kind, props.clone()), "{kind} {props}");
    }
}
