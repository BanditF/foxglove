// SPDX-License-Identifier: MIT
//! The `opens` prop of an `image` (§5.2, spec v1.49): `child:<id>` makes a picture's click or
//! Enter open a page of the same app's own list. What is accepted and refused (with the next step
//! in the words), that a hub which lacks it draws the picture as always, and that the hub finds the
//! row only in the list of the app that drew the picture. Window-free, mock-only: no app runs,
//! nothing is read from or written to the user's profile.
use base64::Engine;
use hideout_contract::messages::{ChildOpened, UiAssetPut, UiChildSet, UiChildren, UiPatch};
use hideout_contract::panel::{register_known, validate, Panel, Register, LIMITS};
use hideout_panels::{panel_ui, Go, PanelHost, PanelKey};
use serde_json::{json, Value};

const M: &str = "an.app";
const OTHER: &str = "other.app";
const HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const JOB: &str = "g-0123456789abcdef";

fn page_key(module: &str) -> PanelKey {
    PanelKey::new(module, "page")
}

fn params(slot: &str, props: Value) -> Register {
    serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "page", "slot": slot, "title": "Page", "icon": "image", "tree":
            {"type": "column", "id": "root", "children": [
                {"type": "image", "id": "pic", "props": props}]}}]}))
    .unwrap()
}

fn tile(opens: Option<&str>) -> Value {
    let mut p = json!({"hash": HASH, "aspect": 1.0, "width": 160, "label": "A sunset"});
    if let Some(o) = opens {
        p["opens"] = json!(o);
    }
    p
}

fn refusals(slot: &str, props: Value) -> Vec<String> {
    let (_, rejected) = register_known(&params(slot, props), None, None, None, &LIMITS);
    rejected.into_iter().map(|r| format!("{r:?}")).collect()
}

#[test]
fn what_must_hold_for_the_prop() {
    for ok in [
        format!("child:{JOB}"),
        "child:a".into(),
        format!("child:{}", "a".repeat(64)),
    ] {
        let got = refusals("page", tile(Some(&ok)));
        assert!(got.is_empty(), "{ok}: {got:?}");
    }
    let too_long = format!("child:{}", "a".repeat(65));
    for bad in [
        "g-1",
        "child:",
        "child:G-1",
        "child:a b",
        "child:../x",
        "child:a/b",
        "child:a.b",
        "child:C:\\x",
        "child:https://example.com/x",
        "https://example.com/x",
        "file:///c:/x",
        "panel:g-1",
        "child:other.app.g-1",
        "page",
        "Child:g-1",
        " child:g-1",
        &too_long,
    ] {
        let got = refusals("page", tile(Some(bad)));
        assert!(
            got.len() == 1 && got[0].contains("ui.prop"),
            "{bad}: {got:?}"
        );
    }
    for bad in [json!(7), json!(null), json!(true), json!(["child:g-1"])] {
        let mut p = tile(None);
        p["opens"] = bad.clone();
        let got = refusals("page", p);
        assert!(
            got.len() == 1 && got[0].contains("ui.prop"),
            "{bad}: {got:?}"
        );
    }
}

#[test]
fn a_refusal_says_the_shape_and_the_next_step() {
    let why = |slot: &str, props: Value| -> String {
        let p: Panel = serde_json::from_value(params(slot, props).panels.remove(0)).unwrap();
        validate(&p, &LIMITS).unwrap_err().to_string()
    };
    assert_eq!(
        why("page", tile(Some("child:../x"))),
        concat!(
            "ui.prop: page/pic: opens on an image is child:<id>, with an id of 1 to 64 of a-z, ",
            "0-9 and -; write it that way or leave opens out"
        )
    );
    assert_eq!(
        why("tile", tile(Some(&format!("child:{JOB}")))),
        "ui.prop: page/pic: opens on an image is for a page panel; leave opens out here"
    );
    let streamed: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "page", "slot": "page", "title": "Page", "icon": "image", "tree":
            {"type": "column", "id": "root", "children": [
                {"type": "image", "id": "pic", "stream": "cam",
                 "props": {"label": "Camera", "opens": format!("child:{JOB}")}}]}}]}))
    .unwrap();
    let got = validate(
        &serde_json::from_value::<Panel>(streamed.panels[0].clone()).unwrap(),
        &LIMITS,
    )
    .unwrap_err()
    .to_string();
    assert_eq!(
        got,
        "ui.prop: page/pic: opens is for a still picture, not a stream; leave opens out"
    );
}

/// The rule the older-hub fallback rests on: a prop a hub does not know on a node is not read
/// and not refused, and `opens` on a node that is not an image or a button is the same.
#[test]
fn an_unknown_prop_is_ignored_and_another_node_type_ignores_opens() {
    let tree = |kind: &str, props: Value| -> Register {
        serde_json::from_value(json!({"instance": "i1", "panels": [
            {"id": "page", "slot": "page", "title": "Page", "icon": "image", "tree":
                {"type": "column", "id": "root", "children": [
                    {"type": kind, "id": "n", "props": props}]}}]}))
        .unwrap()
    };
    for p in [
        tree(
            "image",
            json!({"hash": HASH, "label": "x", "not_a_prop_yet": "child:g-1"}),
        ),
        tree("label", json!({"text": "x", "opens": "child:g-1"})),
        tree("value", json!({"value": "x", "opens": "not a child"})),
    ] {
        let (_, rejected) = register_known(&p, None, None, None, &LIMITS);
        assert!(rejected.is_empty(), "{rejected:?}");
    }
}

fn png() -> String {
    let img = image::RgbaImage::from_pixel(40, 40, image::Rgba([200, 80, 20, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    base64::engine::general_purpose::STANDARD.encode(out.into_inner())
}

fn list(panel: &str, rows: &[&str]) -> UiChildren {
    let rows: Vec<Value> = rows
        .iter()
        .map(|r| json!({"id": r, "title": format!("Job {r}")}))
        .collect();
    serde_json::from_value(json!({"panel": panel, "groups": [
        {"id": "gen", "title": "Made", "rows": rows}]}))
    .unwrap()
}

fn host(module: &str, props: Value) -> PanelHost {
    let mut host = PanelHost::default();
    let rejected = host.register(module, "An app", None, &params("page", props));
    assert!(rejected.is_empty(), "{rejected:?}");
    host.assets
        .put(&UiAssetPut {
            hash: HASH.into(),
            mime: "image/png".into(),
            data: png(),
        })
        .unwrap();
    host
}

fn frame(
    ctx: &egui::Context,
    host: &mut PanelHost,
    module: &str,
    events: Vec<egui::Event>,
) -> (egui::Pos2, Vec<Go>) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(600.0, 400.0),
        )),
        events,
        ..Default::default()
    };
    let (mut at, mut go) = (egui::Pos2::ZERO, Vec::new());
    let _ = ctx.run(input, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let r = panel_ui(host, ui, &page_key(module));
            if let Some(rect) = r.rects.get("pic") {
                at = rect.center();
            }
            go = r.go;
        });
    });
    (at, go)
}

fn pointer(at: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    }
}

/// A click on the picture: what the hub was told to do, over all its frames.
fn click(ctx: &egui::Context, host: &mut PanelHost, module: &str) -> Vec<Go> {
    frame(ctx, host, module, vec![]);
    let (at, _) = frame(ctx, host, module, vec![]);
    let (_, mut go) = frame(
        ctx,
        host,
        module,
        vec![egui::Event::PointerMoved(at), pointer(at, true)],
    );
    go.extend(frame(ctx, host, module, vec![pointer(at, false)]).1);
    go
}

fn key(k: egui::Key, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key: k,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Default::default(),
    }
}

fn context() -> Option<egui::Context> {
    let fonts = hideout_panels::render::test_fonts()?;
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts);
    Some(ctx)
}

#[test]
fn a_click_or_enter_asks_for_the_own_child_and_the_picture_does_not_open_larger() {
    let Some(base) = context() else {
        eprintln!("no system font; render test skipped");
        return;
    };
    let want = vec![Go::Child {
        module: M.into(),
        panel: "page".into(),
        child: JOB.into(),
    }];
    let props = tile(Some(&format!("child:{JOB}")));
    let mut host = host(M, props.clone());
    assert_eq!(click(&base, &mut host, M), want);
    assert!(host.take_events().is_empty(), "no ui.event goes out");
    // Enter on the focused picture does the same, once.
    let ctx = base.clone();
    let mut host = self::host(M, props);
    frame(&ctx, &mut host, M, vec![]);
    frame(&ctx, &mut host, M, vec![key(egui::Key::Tab, true)]);
    frame(&ctx, &mut host, M, vec![key(egui::Key::Tab, false)]);
    let (_, none) = frame(&ctx, &mut host, M, vec![]);
    assert!(none.is_empty(), "focus alone opens nothing");
    let mut got = frame(&ctx, &mut host, M, vec![key(egui::Key::Enter, true)]).1;
    got.extend(frame(&ctx, &mut host, M, vec![key(egui::Key::Enter, false)]).1);
    assert_eq!(got, want);
    // Space is the same.
    let mut host = self::host(M, tile(Some(&format!("child:{JOB}"))));
    frame(&ctx, &mut host, M, vec![]);
    frame(&ctx, &mut host, M, vec![key(egui::Key::Tab, true)]);
    frame(&ctx, &mut host, M, vec![key(egui::Key::Tab, false)]);
    let mut got = frame(&ctx, &mut host, M, vec![key(egui::Key::Space, true)]).1;
    got.extend(frame(&ctx, &mut host, M, vec![key(egui::Key::Space, false)]).1);
    assert_eq!(got, want);
}

/// A tile whose picture is still coming, never came or cannot be shown is still a way to the page:
/// focusable and clickable, named as before.
#[test]
fn a_tile_opens_its_page_in_every_state_of_its_picture() {
    let Some(ctx) = context() else {
        eprintln!("no system font; render test skipped");
        return;
    };
    let want = vec![Go::Child {
        module: M.into(),
        panel: "page".into(),
        child: JOB.into(),
    }];
    let opens = format!("child:{JOB}");
    // Coming: the asset was never put. Bad: bytes that do not decode.
    for state in ["coming", "bad"] {
        let mut host = PanelHost::default();
        let rejected = host.register(M, "An app", None, &params("page", tile(Some(&opens))));
        assert!(rejected.is_empty(), "{rejected:?}");
        if state == "bad" {
            host.assets
                .put(&UiAssetPut {
                    hash: HASH.into(),
                    mime: "image/png".into(),
                    data: base64::engine::general_purpose::STANDARD.encode(b"not a picture"),
                })
                .unwrap();
        }
        assert_eq!(click(&ctx, &mut host, M), want, "{state}: click");
        let mut host2 = PanelHost::default();
        host2.register(M, "An app", None, &params("page", tile(Some(&opens))));
        if state == "bad" {
            host2
                .assets
                .put(&UiAssetPut {
                    hash: HASH.into(),
                    mime: "image/png".into(),
                    data: base64::engine::general_purpose::STANDARD.encode(b"not a picture"),
                })
                .unwrap();
        }
        frame(&ctx, &mut host2, M, vec![]);
        frame(&ctx, &mut host2, M, vec![key(egui::Key::Tab, true)]);
        frame(&ctx, &mut host2, M, vec![key(egui::Key::Tab, false)]);
        let mut got = frame(&ctx, &mut host2, M, vec![key(egui::Key::Enter, true)]).1;
        got.extend(frame(&ctx, &mut host2, M, vec![key(egui::Key::Enter, false)]).1);
        assert_eq!(got, want, "{state}: Enter");
    }
}

/// What an older hub does: it does not read `opens`, so the same tree draws and acts as one
/// without the prop, and the picture opens larger.
#[test]
fn without_the_prop_the_tile_is_drawn_and_acts_as_before() {
    let Some(ctx) = context() else {
        eprintln!("no system font; render test skipped");
        return;
    };
    let mut host = host(M, tile(None));
    let go = click(&ctx, &mut host, M);
    assert!(go.is_empty(), "{go:?}");
    // Its larger view is open: the Close button is drawn.
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(600.0, 400.0),
        )),
        ..Default::default()
    };
    let out = ctx.run(input, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            panel_ui(&mut host, ui, &page_key(M));
        });
    });
    let said_close = out
        .shapes
        .iter()
        .any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Close"));
    assert!(said_close, "the picture opens larger as it always did");
}

#[test]
fn the_name_is_the_label_with_or_without_opens() {
    let Some(ctx) = context() else {
        eprintln!("no system font; render test skipped");
        return;
    };
    ctx.enable_accesskit();
    let names = |opens: Option<&str>| {
        let mut host = host(M, tile(opens));
        let mut last = None;
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 400.0),
                )),
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    panel_ui(&mut host, ui, &page_key(M));
                });
            });
            last = out.platform_output.accesskit_update;
        }
        let update = last.expect("accesskit");
        let mut names: Vec<String> = update
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == egui::accesskit::Role::Image)
            .filter_map(|(_, n)| n.label().map(str::to_string))
            .collect();
        names.sort();
        names
    };
    let with = names(Some(&format!("child:{JOB}")));
    assert_eq!(with, ["A sunset"]);
    assert_eq!(with, names(None));
}

#[test]
fn a_patch_cannot_set_a_bad_opens() {
    let mut host = host(M, tile(None));
    let now = std::time::Instant::now();
    let set = |v: Value| -> UiPatch {
        serde_json::from_value(json!({"panel": "page", "ops": [
            {"op": "set", "node": "pic", "props": {"hash": HASH, "opens": v}}]}))
        .unwrap()
    };
    let at = |n: u64| now + std::time::Duration::from_secs(10 * n);
    for (n, bad) in [json!("child:../x"), json!(5), json!("g-1")]
        .into_iter()
        .enumerate()
    {
        let err = host
            .patch(M, &set(bad.clone()), at(n as u64 + 1))
            .unwrap_err();
        assert!(format!("{err:?}").contains("UiProp"), "{bad}: {err:?}");
    }
    host.patch(M, &set(json!(format!("child:{JOB}"))), at(10))
        .unwrap();
}

/// The hub finds the row only in the list of the app that drew the picture.
#[test]
fn the_row_is_found_in_the_apps_own_list_only() {
    let mut host = PanelHost::default();
    for m in [M, OTHER] {
        let rejected = host.register(m, "An app", None, &params("page", tile(None)));
        assert!(rejected.is_empty(), "{rejected:?}");
    }
    // Only the other app lists the job.
    host.set_children(OTHER, list("page", &[JOB]));
    host.set_children(M, list("page", &["g-ffffffffffffffff"]));

    let from = page_key(M);
    assert_eq!(host.tile_child(&from, JOB), None);
    let said = host.panel(&from).unwrap().notice.clone().unwrap();
    assert!(
        said.contains("no longer lists that page. Open it from the list instead."),
        "{said}"
    );
    // The other app's own tile finds it, under the other app's own page.
    let got = host.tile_child(&page_key(OTHER), JOB).unwrap();
    assert_eq!(got.0, page_key(OTHER));
    assert_eq!(got.1, format!("Job {JOB}"));
    // Its own row is found, and the entry is its own page, never another app's.
    let own = host.tile_child(&from, "g-ffffffffffffffff").unwrap();
    assert_eq!(own.0, page_key(M));
    // A tile on a child page resolves in the list of the child's parent.
    let child = PanelKey::new(M, "page.g-ffffffffffffffff");
    let sibling = host.tile_child(&child, "g-ffffffffffffffff").unwrap();
    assert_eq!(sibling.0, page_key(M));
    // Anything that is not an id finds nothing, whatever the lists hold.
    for bad in ["", "../page", "other.app", "page.g-1", "G-1", "a b"] {
        assert_eq!(host.tile_child(&from, bad), None, "{bad}");
    }
}

fn said(host: &PanelHost, key: &PanelKey) -> Option<String> {
    host.panel(key).unwrap().notice.clone()
}

/// A list that has not come is not a row that is gone, and a line goes when it stops being true.
#[test]
fn the_line_tells_a_list_not_sent_from_a_gone_row_and_goes_when_untrue() {
    let still = "An app is still sending its list. Try again in a moment.";
    let gone = "An app no longer lists that page. Open it from the list instead.";
    let from = page_key(M);
    let mut host = PanelHost::default();
    assert!(host
        .register(M, "An app", None, &params("page", tile(None)))
        .is_empty());
    // No list yet.
    assert_eq!(host.tile_child(&from, JOB), None);
    assert_eq!(said(&host, &from).as_deref(), Some(still));
    // Any list that arrives makes it untrue.
    host.set_children(M, list("page", &["g-ffffffffffffffff"]));
    assert_eq!(said(&host, &from), None);
    // A list without the row: gone.
    assert_eq!(host.tile_child(&from, JOB), None);
    assert_eq!(said(&host, &from).as_deref(), Some(gone));
    // Another list still without the row keeps the line; one with it clears it.
    host.set_children(
        M,
        list("page", &["g-ffffffffffffffff", "g-eeeeeeeeeeeeeeee"]),
    );
    assert_eq!(said(&host, &from).as_deref(), Some(gone));
    host.set_children(M, list("page", &[JOB]));
    assert_eq!(said(&host, &from), None);
    // A later tile that opens clears the line too.
    host.set_children(M, list("page", &["g-ffffffffffffffff"]));
    assert_eq!(host.tile_child(&from, JOB), None);
    assert!(said(&host, &from).is_some());
    assert!(host.tile_child(&from, "g-ffffffffffffffff").is_some());
    assert_eq!(said(&host, &from), None);
    // So does a row that opens.
    assert_eq!(host.tile_child(&from, JOB), None);
    assert!(said(&host, &from).is_some());
    assert!(host.open_child(&PanelKey::new(M, "page.g-ffffffffffffffff"), "Job"));
    assert_eq!(said(&host, &from), None);
    // A line of another kind is not taken away by a list.
    assert_eq!(host.tile_child(&from, JOB), None);
    host.new_pressed(&from, "go", None);
    let other = said(&host, &from).unwrap();
    assert!(other.contains("can't start a new page"), "{other}");
    host.set_children(M, list("page", &[JOB]));
    assert_eq!(said(&host, &from), Some(other));
}

/// The tree of a child page is checked as a whole: a bad `opens` in `ui.child.set` is refused and
/// the page keeps its tree.
#[test]
fn a_child_pages_tree_is_checked_for_a_bad_opens_too() {
    let mut host = PanelHost::default();
    assert!(host
        .register(M, "An app", None, &params("page", tile(None)))
        .is_empty());
    host.set_children(M, list("page", &[JOB]));
    let child = PanelKey::new(M, format!("page.{JOB}"));
    assert!(host.open_child(&child, "Job"));
    let call = host.take_child_calls().pop().unwrap();
    let pic = |opens: &str| {
        json!({"type": "column", "id": "root", "children": [
            {"type": "image", "id": "pic", "props": {"hash": HASH, "opens": opens}}]})
    };
    let opened = ChildOpened {
        child: None,
        title: "Job".into(),
        tree: pic("child:g-ffffffffffffffff"),
    };
    host.child_result(M, call.seq, Ok(opened));
    let before = format!("{:?}", host.panel(&child).unwrap().tree);
    assert!(before.contains("child:g-ffffffffffffffff"), "{before}");
    let set = |opens: &str| UiChildSet {
        panel: child.panel.clone(),
        title: None,
        tree: pic(opens),
    };
    for bad in ["child:../x", "g-1", "child:"] {
        host.set_child(M, &set(bad));
        assert_eq!(
            format!("{:?}", host.panel(&child).unwrap().tree),
            before,
            "{bad}"
        );
    }
    host.set_child(M, &set(&format!("child:{JOB}")));
    assert!(format!("{:?}", host.panel(&child).unwrap().tree).contains(JOB));
}
