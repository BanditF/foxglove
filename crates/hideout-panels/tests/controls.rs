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
    shapes: Vec<egui::epaint::ClippedShape>,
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
            shapes: Vec::new(),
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
        self.shapes = out.shapes;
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

    /// Where each slider's rail starts and ends, in the page's order.
    fn rails(&self) -> Vec<(f32, f32)> {
        let mut rails: Vec<_> = self
            .nodes
            .iter()
            .filter(|n| n.role() == Role::Slider)
            .filter_map(|n| n.bounds())
            .collect();
        rails.sort_by(|a, b| a.y0.total_cmp(&b.y0));
        rails.iter().map(|b| (b.x0 as f32, b.x1 as f32)).collect()
    }

    /// How wide the page's first slider is; 100 where there is none to ask.
    fn rail_width(&self) -> f32 {
        self.rails().first().map_or(100.0, |(from, to)| to - from)
    }

    /// A point on the rail of the page's one slider, at `node`'s height; from the row's left
    /// where there is no rail.
    fn rail(&self, node: &str, along: f32) -> egui::Pos2 {
        let r = self.rects[node];
        let left = self.rails().first().map_or(r.left(), |(from, _)| *from);
        egui::pos2(left + self.rail_width() * along, r.center().y)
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
fn a_slider_takes_the_width_of_its_column_and_shares_a_row() {
    let Some(page) = Page::new(slider(json!({"suffix": " %"}))) else {
        return;
    };
    let column = page.rail_width();
    assert!(column > 350.0, "{column}");
    let right = page.rects["s"].right();
    assert!(right <= 600.0, "the words stay on the page: {right}");
    let row = json!([{"type": "row", "id": "r", "children": slider(json!({}))}]);
    let Some(page) = Page::new(row) else {
        return;
    };
    let shared = page.rail_width();
    assert!(shared < 150.0, "{shared}");
}

#[test]
fn sliders_in_a_column_have_their_words_on_the_left_and_rails_that_line_up() {
    let one = |id: &str, label: &str, extra: Value| {
        let mut s = slider(extra)[0].clone();
        s["id"] = json!(id);
        s["props"]["label"] = json!(label);
        s
    };
    let nodes = json!([
        one("a", "Brightness", json!({"suffix": " %"})),
        one("b", "Speed", json!({"max": 5, "value": 3})),
        {"type": "column", "id": "more", "children": [one("c", "Hue", json!({"max": 359}))]},
    ]);
    let Some(page) = Page::new(nodes) else {
        return;
    };
    let rails = page.rails();
    assert_eq!(rails.len(), 3);
    for (from, to) in &rails {
        assert!(
            (from - rails[0].0).abs() < 1.0 && (to - rails[0].1).abs() < 1.0,
            "{rails:?}"
        );
    }
    let left = page.rects["a"].left();
    assert!(rails[0].0 > left + 40.0, "the words come first: {rails:?}");

    // Words too long for their column wrap, and leave the rail most of the line.
    let long = "A slider whose words go on and on, far past what one line of a column can take";
    let Some(page) = Page::new(json!([one("a", long, json!({}))])) else {
        return;
    };
    assert!(page.rail_width() > 200.0, "{}", page.rail_width());
    assert!(page.rects["a"].right() <= 600.0);
    assert!(page.named(Role::Slider, long), "{:?}", page.labels());
}

#[test]
fn sliders_in_columns_side_by_side_all_stay_on_the_page() {
    let column = |c: &str, s: &str| {
        let mut slider = slider(json!({"suffix": " %"}))[0].clone();
        slider["id"] = json!(s);
        json!({"type": "column", "id": c, "children": [slider]})
    };
    for kind in ["row", "grid"] {
        let beside = json!([{"type": kind, "id": "r",
            "children": [column("a", "s"), column("b", "s2")]}]);
        let Some(page) = Page::new(beside) else {
            return;
        };
        for id in ["s", "s2"] {
            let r = page.rects[id];
            assert!(r.right() <= 600.0, "{kind} {id}: {r:?}");
        }
        assert!(page.rail_width() < 150.0, "{kind}: {}", page.rail_width());
    }
}

#[test]
fn a_slider_with_no_step_keeps_room_for_its_decimals() {
    let mut nodes = slider(json!({"max": 1, "value": 0, "suffix": " %", "commit": "release"}));
    nodes[0]["props"].as_object_mut().unwrap().remove("step");
    let Some(mut page) = Page::new(nodes) else {
        return;
    };
    let (from, to) = (page.rail("s", 0.1), page.rail("s", 0.637));
    page.press(from, true);
    page.frame(vec![egui::Event::PointerMoved(to)]);
    let said = page
        .nodes
        .iter()
        .find(|n| n.role() == Role::Slider)
        .and_then(|n| n.value())
        .unwrap_or_default()
        .to_string();
    assert!(
        said.len() >= "0.63 %".len(),
        "the drag shows decimals: {said}"
    );
    let right = page.rects["s"].right();
    assert!(right <= 600.0 - 8.0, "{said}: {right}");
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

/// A slider with a button after it, so Tab has somewhere to go.
fn slider_then_button(extra: Value) -> Value {
    let mut nodes = slider(extra);
    nodes.as_array_mut().unwrap().push(
        json!({"type": "button", "id": "after", "props": {"label": "After", "opens": "apps"}}),
    );
    nodes
}

#[test]
fn leaving_a_release_slider_after_a_page_key_keeps_the_users_value() {
    let Some(mut page) = Page::new(slider_then_button(
        json!({"commit": "release", "value": 40, "step": 5}),
    )) else {
        return;
    };
    assert!(
        !page.nodes.iter().any(|n| n.role() == Role::SpinButton),
        "no number box: {:?}",
        page.labels()
    );
    page.key(egui::Key::Tab);
    page.key(egui::Key::PageUp);
    assert_eq!(page.sent(), [("s".into(), json!(65.0))]);
    page.key(egui::Key::Tab);
    page.key(egui::Key::Tab);
    page.frame(vec![]);
    assert_eq!(page.sent(), []);
}

#[test]
fn leaving_a_slider_never_overwrites_a_newer_reading() {
    for commit in ["release", "move"] {
        let Some(mut page) = Page::new(slider_then_button(json!({"commit": commit, "value": 40})))
        else {
            return;
        };
        page.key(egui::Key::Tab);
        let patch = serde_json::from_value(json!({"instance": "i1", "panel": "page",
            "ops": [{"op": "set", "node": "s", "props": {"value": 80}}]}))
        .unwrap();
        page.host
            .patch(M, &patch, std::time::Instant::now())
            .unwrap();
        page.frame(vec![]);
        page.key(egui::Key::Tab);
        page.frame(vec![]);
        assert_eq!(page.sent(), []);
        assert!(
            page.nodes
                .iter()
                .any(|n| n.role() == Role::Slider && n.numeric_value() == Some(80.0)),
            "{:?}",
            page.labels()
        );
    }
}

#[test]
fn tabbing_through_a_reading_outside_the_range_sends_nothing() {
    for commit in ["release", "move"] {
        let Some(mut page) = Page::new(slider_then_button(
            json!({"commit": commit, "value": 140, "suffix": " %"}),
        )) else {
            return;
        };
        page.key(egui::Key::Tab);
        page.key(egui::Key::Tab);
        page.key(egui::Key::Tab);
        page.frame(vec![]);
        assert_eq!(page.sent(), []);
        assert!(
            page.nodes
                .iter()
                .any(|n| n.role() == Role::Slider && n.value() == Some("140 %")),
            "{:?}",
            page.labels()
        );
    }
}

#[test]
fn a_focused_swatch_wears_the_accent_ring_in_the_hubs_themes() {
    // The accent and the text on it, light and dark (hideout-shell's theme).
    for (dark, accent, on_accent) in [
        (false, (0xb8, 0x4a, 0x00), (0xff, 0xff, 0xff)),
        (true, (0xff, 0x8a, 0x2a), (0x1a, 0x0e, 0x04)),
    ] {
        let Some(mut page) = Page::new(json!([
            {"type": "color", "id": "c", "props": {"label": "Colour", "picker": false,
                "swatches": [{"name": "White", "value": "#ffffff"}]}}
        ])) else {
            return;
        };
        let accent = egui::Color32::from_rgb(accent.0, accent.1, accent.2);
        let mut v = if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        v.selection.bg_fill = accent;
        v.selection.stroke = egui::Stroke::new(
            1.0_f32,
            egui::Color32::from_rgb(on_accent.0, on_accent.1, on_accent.2),
        );
        page.ctx.set_visuals(v);
        let ring = |page: &Page| {
            page.shapes.iter().any(|s| {
                matches!(&s.shape, egui::Shape::Rect(r)
                    if r.stroke.width == 2.0 && r.stroke.color == accent)
            })
        };
        page.frame(vec![]);
        assert!(!ring(&page), "no ring without focus");
        page.key(egui::Key::Tab);
        page.frame(vec![]);
        assert!(ring(&page), "dark: {dark}");
    }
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

#[test]
fn a_still_canvas_is_named_and_shrinks_with_a_narrow_page() {
    for (wide, shown) in [(300.0, 1.0), (900.0, 0.0), (4000.0, 0.5)] {
        let Some(page) = Page::new(json!([
            {"type": "canvas", "id": "cv", "props": {"width": wide, "height": 100,
                "label": "Key preview"}, "children": []}
        ])) else {
            return;
        };
        assert!(
            page.named(Role::Image, "Key preview"),
            "{:?}",
            page.labels()
        );
        let r = page.rects["cv"];
        if shown > 0.0 {
            assert!((r.width() - wide * shown).abs() < 1.0, "{wide}: {r:?}");
        } else {
            // Shrunk to the page's 600 points or less, keeping its shape.
            assert!(r.width() > 450.0 && r.width() <= 600.0, "{wide}: {r:?}");
        }
        assert!((r.width() / r.height() - wide / 100.0).abs() < 0.1, "{r:?}");
    }
}
