// SPDX-License-Identifier: MIT
//! The `gap` prop of a `column` (§5.2, spec v1.53): what is accepted, what is refused the way
//! every other bad prop is (`ui.prop`), and the space the hub leaves. Window-free, mock-only: no
//! app runs, nothing is read from or written to the user's profile.
use hideout_contract::messages::UiPatch;
use hideout_contract::panel::{register_known, validate, Panel, Register, LIMITS};
use hideout_panels::{panel_ui, PanelHost, PanelKey};
use serde_json::{json, Value};

const M: &str = "an.app";

fn params(tree: Value) -> Register {
    serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "page", "slot": "page", "title": "Page", "icon": "mic", "tree": tree}]}))
    .unwrap()
}

fn label(id: &str) -> Value {
    json!({"type": "label", "id": id, "props": {"text": id}})
}

fn column(id: &str, gap: Option<Value>, children: Vec<Value>) -> Value {
    let mut c = json!({"type": "column", "id": id, "children": children});
    if let Some(gap) = gap {
        c["props"] = json!({"gap": gap});
    }
    c
}

fn pair(id: &str, gap: Option<Value>) -> Value {
    column(
        id,
        gap,
        vec![label(&format!("{id}a")), label(&format!("{id}b"))],
    )
}

fn refusals(tree: Value) -> Vec<String> {
    let (_, rejected) = register_known(&params(tree), None, None, None, &LIMITS);
    rejected.into_iter().map(|r| format!("{r:?}")).collect()
}

fn tight() -> Option<Value> {
    Some(json!("tight"))
}

#[test]
fn what_must_hold_for_the_prop() {
    assert!(refusals(column("root", None, vec![pair("p", tight())])).is_empty());
    assert!(refusals(pair("root", tight())).is_empty());
    for bad in [
        json!("loose"),
        json!(""),
        json!("TIGHT"),
        json!(4),
        json!(true),
        json!([]),
        json!(null),
    ] {
        let p: Panel =
            serde_json::from_value(params(pair("root", Some(bad.clone()))).panels.remove(0))
                .unwrap();
        assert_eq!(
            validate(&p, &LIMITS).unwrap_err().to_string(),
            "ui.prop: page/root: gap on a column is \"tight\"; write it that way or leave gap out",
            "{bad}"
        );
    }
}

#[test]
fn another_node_type_ignores_the_prop_and_a_nested_column_is_checked_the_same() {
    for kind in ["label", "row"] {
        let node = json!({"type": kind, "id": "n", "props": {"text": "x", "gap": "loose"}});
        let got = refusals(column("root", None, vec![node]));
        assert!(got.is_empty(), "{kind}: {got:?}");
    }
    for kind in ["row", "group", "section"] {
        let inside = |gap: &str| {
            let box_ = json!({"type": kind, "id": "box",
                "children": [pair("p", Some(json!(gap)))]});
            refusals(column("root", None, vec![box_]))
        };
        assert!(inside("tight").is_empty(), "{kind}");
        let bad = inside("loose");
        assert!(
            bad.len() == 1 && bad[0].contains("ui.prop"),
            "{kind}: {bad:?}"
        );
    }
}

/// A headless page with the shell's gap of 8 points, its nodes' places by id.
struct Page {
    ctx: egui::Context,
    host: PanelHost,
    scale: f32,
}

impl Page {
    fn new(tree: Value, scale: f32) -> Option<Page> {
        let Some(fonts) = hideout_panels::render::test_fonts() else {
            eprintln!("no system font; layout test skipped");
            return None;
        };
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.all_styles_mut(|s| s.spacing.item_spacing = egui::vec2(8.0, 8.0));
        let mut host = PanelHost::default();
        let rejected = host.register(M, "An app", None, &params(tree));
        assert!(rejected.is_empty(), "{rejected:?}");
        Some(Page { ctx, host, scale })
    }

    fn places(&mut self) -> std::collections::HashMap<String, egui::Rect> {
        let mut rects = Default::default();
        for _ in 0..3 {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 600.0),
                )),
                ..Default::default()
            };
            input
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .native_pixels_per_point = Some(self.scale);
            let _ = self.ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    rects = panel_ui(&mut self.host, ui, &PanelKey::new(M, "page")).rects;
                });
            });
        }
        rects
    }
}

/// The space between the bottom of `a` and the top of `b` is `want` points.
#[track_caller]
fn apart(r: &std::collections::HashMap<String, egui::Rect>, a: &str, b: &str, want: f32) {
    let got = r[b].top() - r[a].bottom();
    assert!((got - want).abs() <= 0.5, "{a} to {b}: {got}, not {want}");
}

#[test]
fn a_tight_column_keeps_its_own_close_and_the_next_one_further() {
    for scale in [1.0, 1.5] {
        for (gap, within, after) in [(tight(), 4.0, 16.0), (None, 8.0, 8.0)] {
            let tree = column(
                "root",
                None,
                vec![
                    label("before"),
                    pair("p", gap.clone()),
                    pair("q", gap.clone()),
                    label("after"),
                ],
            );
            let Some(mut page) = Page::new(tree, scale) else {
                return;
            };
            let r = page.places();
            apart(&r, "before", "pa", 8.0);
            apart(&r, "pa", "pb", within);
            apart(&r, "pb", "qa", after);
            apart(&r, "qa", "qb", within);
            apart(&r, "qb", "after", after);
        }
    }
}

#[test]
fn what_is_inside_a_child_keeps_the_usual_gap_and_the_last_child_adds_nothing() {
    // A column inside a tight one, and a tight column that ends its parent.
    let tree = column(
        "root",
        None,
        vec![column(
            "outer",
            tight(),
            vec![pair("in", None), label("x"), pair("end", tight())],
        )],
    );
    let Some(mut page) = Page::new(tree, 1.0) else {
        return;
    };
    let r = page.places();
    apart(&r, "ina", "inb", 8.0);
    apart(&r, "inb", "x", 4.0);
    apart(&r, "enda", "endb", 4.0);
    let below = r["outer"].bottom() - r["endb"].bottom();
    assert!(below.abs() <= 0.5, "{below}");
}

#[test]
fn a_section_body_gets_the_space_and_a_row_does_not() {
    let section = json!({"type": "section", "id": "s", "props": {"title": "S"},
        "children": [pair("p", tight()), label("next")]});
    let row = json!({"type": "row", "id": "r", "children": [
        pair("l", tight()), pair("m", tight())]});
    let Some(mut page) = Page::new(column("root", None, vec![section, row]), 1.0) else {
        return;
    };
    let r = page.places();
    apart(&r, "pa", "pb", 4.0);
    apart(&r, "pb", "next", 16.0);
    apart(&r, "la", "lb", 4.0);
    apart(&r, "ma", "mb", 4.0);
    let across = r["m"].left() - r["l"].right();
    assert!((across - 8.0).abs() <= 0.5, "{across}");
}

#[test]
fn a_patch_is_checked_and_null_takes_the_gap_away() {
    let tree = column("root", None, vec![pair("p", tight()), label("next")]);
    let Some(mut page) = Page::new(tree, 1.0) else {
        return;
    };
    let set = |v: Value| -> UiPatch {
        serde_json::from_value(json!({"panel": "page", "ops": [
            {"op": "set", "node": "p", "props": {"gap": v}}]}))
        .unwrap()
    };
    let now = std::time::Instant::now();
    // Each patch lands in a slot of its own, so none is held back for the rate.
    let at = |n: u64| now + std::time::Duration::from_secs(10 * n);
    let err = page.host.patch(M, &set(json!("loose")), at(1)).unwrap_err();
    assert!(format!("{err:?}").contains("UiProp"), "{err:?}");
    apart(&page.places(), "pb", "next", 16.0);
    page.host.patch(M, &set(Value::Null), at(2)).unwrap();
    let r = page.places();
    apart(&r, "pa", "pb", 8.0);
    apart(&r, "pb", "next", 8.0);
}
