// SPDX-License-Identifier: MIT
//! The `opens` prop of a page `button` (§5.2, spec v1.56): `child:<id>` opens the child page of
//! the same app's own list row, as a picture's `opens` does (v1.49). What is accepted and refused
//! (with the next step in the words), that a press asks the hub for the row, and that the row is
//! found only in the list of the app that drew the button (a child page looks in its parent's
//! list). Window-free, mock-only: no app runs, nothing is read from or written to the profile.
use hideout_contract::messages::{ChildOpened, UiChildren};
use hideout_contract::panel::{register_known, validate, Panel, Register, LIMITS};
use hideout_panels::{panel_ui, Go, PanelHost, PanelKey};
use serde_json::{json, Value};

const M: &str = "an.app";
const OTHER: &str = "other.app";
const COPY: &str = "g-0123456789abcdef";
const ORIGINAL: &str = "g-fedcba9876543210";

fn params(slot: &str, props: Value) -> Register {
    serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "page", "slot": slot, "title": "Page", "icon": "chat", "tree":
            {"type": "column", "id": "root", "children": [
                {"type": "button", "id": "b", "props": props}]}}]}))
    .unwrap()
}

fn open(target: &str) -> Value {
    json!({"label": "Open copy", "opens": target})
}

fn refusals(slot: &str, props: Value) -> Vec<String> {
    let (_, rejected) = register_known(&params(slot, props), None, None, None, &LIMITS);
    rejected.into_iter().map(|r| format!("{r:?}")).collect()
}

fn why(slot: &str, props: Value) -> String {
    let p: Panel = serde_json::from_value(params(slot, props).panels.remove(0)).unwrap();
    validate(&p, &LIMITS).unwrap_err().to_string()
}

#[test]
fn a_page_button_may_open_a_child_and_nothing_else_changes() {
    for ok in [
        format!("child:{COPY}"),
        "child:a".into(),
        format!("child:{}", "a".repeat(64)),
        // The older forms, as before.
        "page".into(),
        "settings".into(),
        "apps".into(),
        "panel:other".into(),
        "page#node".into(),
    ] {
        let got = refusals("page", open(&ok));
        assert!(got.is_empty(), "{ok}: {got:?}");
    }
    let too_long = format!("child:{}", "a".repeat(65));
    for bad in [
        "child:",
        "child:G-1",
        "child:a b",
        "child:../x",
        "child:a/b",
        "child:C:\\x",
        "child:https://example.com/x",
        "Child:g-1",
        " child:g-1",
        &too_long,
    ] {
        let got = refusals("page", open(bad));
        assert!(
            got.len() == 1 && got[0].contains("ui.prop"),
            "{bad}: {got:?}"
        );
    }
}

#[test]
fn a_refusal_says_the_shape_and_the_next_step() {
    assert_eq!(
        why("page", open("child:../x")),
        "ui.prop: page/b: opens \"child:../x\" is not page, page#<node>, here#<node>, settings, \
         apps, panel:<id>[#<node>] or child:<id>"
    );
    assert_eq!(
        why("tile", open(&format!("child:{COPY}"))),
        "ui.prop: page/b: opens child:<id> is for a page panel; leave opens out here"
    );
    let mut both = open(&format!("child:{COPY}"));
    both["action"] = json!("toggle");
    assert_eq!(
        why("page", both),
        "ui.prop: page/b: a button has one of opens, action, launch, pick and new"
    );
}

fn list(panel: &str, rows: &[&str]) -> UiChildren {
    let rows: Vec<Value> = rows
        .iter()
        .map(|r| json!({"id": r, "title": format!("Conversation {r}")}))
        .collect();
    serde_json::from_value(json!({"panel": panel, "groups": [
        {"id": "all", "title": "All", "rows": rows}]}))
    .unwrap()
}

fn frame(
    ctx: &egui::Context,
    host: &mut PanelHost,
    key: &PanelKey,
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
            let r = panel_ui(host, ui, key);
            if let Some(rect) = r.rects.get("b") {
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

fn click(ctx: &egui::Context, host: &mut PanelHost, key: &PanelKey) -> Vec<Go> {
    frame(ctx, host, key, vec![]);
    let (at, _) = frame(ctx, host, key, vec![]);
    let (_, mut go) = frame(
        ctx,
        host,
        key,
        vec![egui::Event::PointerMoved(at), pointer(at, true)],
    );
    go.extend(frame(ctx, host, key, vec![pointer(at, false)]).1);
    go
}

fn context() -> Option<egui::Context> {
    let fonts = hideout_panels::render::test_fonts()?;
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts);
    Some(ctx)
}

/// A copy's page (a child page of the app's list) with "Open original" on it.
fn host_with_child_page(module: &str) -> (PanelHost, PanelKey) {
    let mut host = PanelHost::default();
    let rejected = host.register(
        module,
        "An app",
        None,
        &params("page", json!({"label": "x"})),
    );
    assert!(rejected.is_empty(), "{rejected:?}");
    host.set_children(module, list("page", &[COPY, ORIGINAL]));
    let child = PanelKey::new(module, format!("page.{COPY}"));
    assert!(host.open_child(&child, "Copy"));
    let call = host.take_child_calls().pop().unwrap();
    host.child_result(
        module,
        call.seq,
        Ok(ChildOpened {
            child: None,
            title: "Copy".into(),
            tree: json!({"type": "column", "id": "root", "children": [
                {"type": "button", "id": "b",
                 "props": open(&format!("child:{ORIGINAL}"))}]}),
        }),
    );
    (host, child)
}

#[test]
fn a_press_on_a_child_page_asks_for_the_row_of_the_apps_own_list() {
    let Some(ctx) = context() else {
        eprintln!("no system font; render test skipped");
        return;
    };
    let (mut host, child) = host_with_child_page(M);
    let go = click(&ctx, &mut host, &child);
    assert_eq!(
        go,
        vec![Go::Child {
            module: M.into(),
            panel: child.panel.clone(),
            child: ORIGINAL.into(),
        }]
    );
    assert!(host.take_events().is_empty(), "no ui.event goes out");
    // The hub then finds the row in the parent's list, as the row itself opens it.
    let (entry, title) = host.tile_child(&child, ORIGINAL).unwrap();
    assert_eq!(entry, PanelKey::new(M, "page"));
    assert_eq!(title, format!("Conversation {ORIGINAL}"));
}

#[test]
fn a_button_on_the_apps_page_opens_a_child_too_and_a_missing_row_says_what_to_do() {
    let Some(ctx) = context() else {
        eprintln!("no system font; render test skipped");
        return;
    };
    let mut host = PanelHost::default();
    let key = PanelKey::new(M, "page");
    assert!(host
        .register(
            M,
            "An app",
            None,
            &params("page", open(&format!("child:{COPY}")))
        )
        .is_empty());
    let want = vec![Go::Child {
        module: M.into(),
        panel: "page".into(),
        child: COPY.into(),
    }];
    assert_eq!(click(&ctx, &mut host, &key), want);
    // No list yet, a list without the row, a list with it: the same lines as for a picture.
    assert_eq!(host.tile_child(&key, COPY), None);
    assert_eq!(
        host.panel(&key).unwrap().notice.as_deref(),
        Some("An app is still sending its list. Try again in a moment.")
    );
    host.set_children(M, list("page", &[ORIGINAL]));
    assert_eq!(host.tile_child(&key, COPY), None);
    assert_eq!(
        host.panel(&key).unwrap().notice.as_deref(),
        Some("An app no longer lists that page. Open it from the list instead.")
    );
    host.set_children(M, list("page", &[COPY]));
    assert!(host.tile_child(&key, COPY).is_some());
}

#[test]
fn another_apps_list_is_never_looked_in() {
    let mut host = PanelHost::default();
    for m in [M, OTHER] {
        assert!(host
            .register(
                m,
                "An app",
                None,
                &params("page", open(&format!("child:{COPY}")))
            )
            .is_empty());
    }
    host.set_children(OTHER, list("page", &[COPY]));
    host.set_children(M, list("page", &[ORIGINAL]));
    assert_eq!(host.tile_child(&PanelKey::new(M, "page"), COPY), None);
    assert!(host
        .tile_child(&PanelKey::new(OTHER, "page"), COPY)
        .is_some());
}

/// A child page's tree is checked as a whole: `child:<id>` on a button is accepted there, a bad
/// one is refused and the page keeps its tree.
#[test]
fn a_child_pages_tree_takes_the_form_and_refuses_a_bad_one() {
    let (mut host, child) = host_with_child_page(M);
    let before = format!("{:?}", host.panel(&child).unwrap().tree);
    assert!(before.contains(ORIGINAL), "{before}");
    let set = |opens: &str| hideout_contract::messages::UiChildSet {
        panel: child.panel.clone(),
        title: None,
        tree: json!({"type": "column", "id": "root", "children": [
            {"type": "button", "id": "b", "props": open(opens)}]}),
    };
    for bad in ["child:../x", "child:", "child:G-1"] {
        host.set_child(M, &set(bad));
        assert_eq!(
            format!("{:?}", host.panel(&child).unwrap().tree),
            before,
            "{bad}"
        );
    }
    host.set_child(M, &set(&format!("child:{COPY}")));
    assert!(format!("{:?}", host.panel(&child).unwrap().tree).contains(COPY));
}
