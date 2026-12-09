// SPDX-License-Identifier: MIT
//! A `new` button (§5.2, §5.10, spec v1.40): on an app's `page` panel, or on one of its child
//! pages, it does what the list's New does, with the list's group when it names one. Window-free,
//! mock-only: no app runs, nothing is read from or written to the user's profile.
use hideout_contract::messages::{ChildOpened, UiChildren};
use hideout_contract::panel::{register_known, Register, LIMITS};
use hideout_panels::{panel_ui, ChildTab, PanelHost, PanelKey};
use serde_json::{json, Value};

const M: &str = "an.app";

fn page() -> PanelKey {
    PanelKey::new(M, "chat")
}

fn child() -> PanelKey {
    PanelKey::new(M, "chat.c1")
}

fn params(slot: &str, button: Value) -> Register {
    serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "chat", "slot": slot, "title": "Chat", "icon": "mic", "tree":
            {"type": "column", "id": "root", "children": [
                {"type": "button", "id": "go", "props": button}]}}]}))
    .unwrap()
}

fn refusals(slot: &str, button: Value) -> Vec<String> {
    let (_, rejected) = register_known(&params(slot, button), None, None, None, &LIMITS);
    rejected.into_iter().map(|r| format!("{r:?}")).collect()
}

fn list(new: bool) -> UiChildren {
    let mut list = json!({"panel": "chat", "groups": [
        {"id": "fox-den", "title": "fox-den", "rows": [{"id": "c1", "title": "First"}]}]});
    if new {
        list["new"] = json!("New conversation");
    }
    serde_json::from_value(list).unwrap()
}

fn host(button: Value, with_list: Option<UiChildren>) -> PanelHost {
    let mut host = PanelHost::default();
    let rejected = host.register(M, "An app", None, &params("page", button));
    assert!(rejected.is_empty(), "{rejected:?}");
    if let Some(l) = with_list {
        host.set_children(M, l);
    }
    host
}

fn button() -> Value {
    json!({"label": "New conversation", "new": true})
}

#[test]
fn what_must_hold_for_the_props() {
    assert!(refusals("page", button()).is_empty());
    let group = json!({"label": "Here", "new": true, "group": "fox-den"});
    assert!(refusals("page", group).is_empty());
    let bad = [
        ("tile", button()),
        ("page", json!({"label": "N", "new": false})),
        ("page", json!({"label": "N", "new": "yes"})),
        ("page", json!({"label": "N", "group": "fox-den"})),
        (
            "page",
            json!({"label": "N", "new": true, "group": "Fox Den"}),
        ),
        ("page", json!({"label": "N", "new": true, "group": 3})),
        ("page", json!({"label": "N", "new": true, "opens": "page"})),
        ("page", json!({"label": "N", "new": true, "pick": "folder"})),
    ];
    for (slot, props) in bad {
        let got = refusals(slot, props.clone());
        assert!(
            got.len() == 1 && got[0].contains("ui.prop"),
            "{props}: {got:?}"
        );
    }
}

#[test]
fn a_press_asks_as_the_lists_new_does_and_the_page_it_answers_opens() {
    let mut host = host(button(), Some(list(true)));
    host.new_pressed(&page(), None);
    let call = host.take_child_calls().pop().unwrap();
    assert_eq!(call.module, M);
    assert_eq!(call.params.panel, "chat");
    assert_eq!(call.params.new, Some(true));
    assert_eq!(call.params.group, None);
    // The list's own New makes the same call.
    host.child_result(M, call.seq, Err(Default::default()));
    host.new_child(&page());
    let same = host.take_child_calls().pop().unwrap();
    assert_eq!(same.params, call.params);
    let opened = ChildOpened {
        child: Some("n1".into()),
        title: "New".into(),
        tree: json!({"type": "column", "id": "root"}),
    };
    host.child_result(M, same.seq, Ok(opened));
    assert_eq!(
        host.take_child_tabs(),
        [ChildTab::Open(PanelKey::new(M, "chat.n1"))]
    );
}

#[test]
fn a_group_goes_with_the_call_and_a_child_page_asks_for_its_parents_list() {
    let mut host = host(button(), Some(list(true)));
    host.new_pressed(&child(), Some("fox-den"));
    let call = host.take_child_calls().pop().unwrap();
    assert_eq!(call.params.panel, "chat");
    assert_eq!(call.params.new, Some(true));
    assert_eq!(call.params.group.as_deref(), Some("fox-den"));
}

#[test]
fn a_press_that_cannot_be_answered_sends_nothing_and_says_what_to_do() {
    // No list yet, a list without New, a group the list does not have, an app that is away.
    let mut none = host(button(), None);
    none.new_pressed(&page(), None);
    assert_said(
        &mut none,
        &page(),
        "An app hasn't sent its list yet. Wait a moment, then press the button again.",
    );
    let mut plain = host(button(), Some(list(false)));
    plain.new_pressed(&page(), None);
    assert_said(
        &mut plain,
        &page(),
        "An app can't start a new page from here. Restart An app, then press the button again.",
    );
    let mut odd = host(button(), Some(list(true)));
    let on_child = child_open(&mut odd);
    odd.new_pressed(&on_child, Some("gone-folder"));
    for key in [page(), child()] {
        assert_said(
            &mut odd,
            &key,
            "That group is no longer in An app's list. Press New conversation at the top of the \
             list instead.",
        );
    }
    let mut away = host(button(), Some(list(true)));
    away.module_gone(M, "off");
    away.new_pressed(&page(), None);
    assert_said(
        &mut away,
        &page(),
        "An app isn't running. Start it, then try again.",
    );
}

/// No call went out, and `key`'s page says exactly `words`, with no stray spacing.
fn assert_said(host: &mut PanelHost, key: &PanelKey, words: &str) {
    assert!(host.take_child_calls().is_empty());
    assert_eq!(host.panel(key).unwrap().notice.as_deref(), Some(words));
    assert!(!words.contains("  "));
}

#[test]
fn a_refusal_on_a_child_page_goes_when_a_new_goes_out() {
    let mut host = host(button(), Some(list(true)));
    let on_child = child_open(&mut host);
    host.new_pressed(&on_child, Some("gone-folder"));
    assert!(host.panel(&child()).unwrap().notice.is_some());
    assert!(host.panel(&page()).unwrap().notice.is_some());
    // The list's own New goes out: both pages lose the words.
    host.new_child(&page());
    assert_eq!(host.take_child_calls().len(), 1);
    assert_eq!(host.panel(&child()).unwrap().notice, None);
    assert_eq!(host.panel(&page()).unwrap().notice, None);
}

/// Opens the child page `chat.c1` and answers it; returns its key.
fn child_open(host: &mut PanelHost) -> PanelKey {
    assert!(host.open_child(&child(), "First"));
    let call = host.take_child_calls().pop().unwrap();
    let opened = ChildOpened {
        child: None,
        title: "First".into(),
        tree: json!({"type": "column", "id": "root"}),
    };
    host.child_result(M, call.seq, Ok(opened));
    child()
}

/// One frame of the page; the button's centre.
fn frame(ctx: &egui::Context, host: &mut PanelHost, events: Vec<egui::Event>) -> egui::Pos2 {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(600.0, 400.0),
        )),
        events,
        ..Default::default()
    };
    let mut at = egui::Pos2::ZERO;
    let _ = ctx.run(input, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let r = panel_ui(host, ui, &page());
            if let Some(rect) = r.rects.get("go") {
                at = rect.center();
            }
        });
    });
    at
}

fn click(ctx: &egui::Context, host: &mut PanelHost, at: egui::Pos2) {
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    frame(ctx, host, vec![egui::Event::PointerMoved(at), button(true)]);
    frame(ctx, host, vec![button(false)]);
}

#[test]
fn only_the_users_press_of_the_enabled_button_asks_and_no_click_event_goes_out() {
    let Some(fonts) = hideout_panels::render::test_fonts() else {
        eprintln!("no system font; render test skipped");
        return;
    };
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts);
    let with_group = json!({"label": "New conversation here", "new": true, "group": "fox-den"});
    let mut host = host(with_group.clone(), Some(list(true)));
    // Drawing and registering again ask nothing.
    frame(&ctx, &mut host, vec![]);
    let at = frame(&ctx, &mut host, vec![]);
    assert!(host
        .register(M, "An app", None, &params("page", with_group.clone()))
        .is_empty());
    frame(&ctx, &mut host, vec![]);
    assert!(host.take_child_calls().is_empty());
    click(&ctx, &mut host, at);
    frame(&ctx, &mut host, vec![]);
    let calls = host.take_child_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].params.new, Some(true));
    assert_eq!(calls[0].params.group.as_deref(), Some("fox-den"));
    assert!(host.take_events().is_empty());
    // A disabled button takes no press.
    let mut off = with_group;
    off["disabled"] = json!(true);
    let mut host2 = self::host(off, Some(list(true)));
    frame(&ctx, &mut host2, vec![]);
    let at = frame(&ctx, &mut host2, vec![]);
    click(&ctx, &mut host2, at);
    assert!(host2.take_child_calls().is_empty());
    assert!(host2.take_events().is_empty());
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

#[test]
fn the_keyboard_presses_it_with_focus_and_enter_or_space() {
    let Some(fonts) = hideout_panels::render::test_fonts() else {
        eprintln!("no system font; render test skipped");
        return;
    };
    for press in [egui::Key::Enter, egui::Key::Space] {
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts.clone());
        let mut host = host(button(), Some(list(true)));
        frame(&ctx, &mut host, vec![]);
        frame(&ctx, &mut host, vec![key(egui::Key::Tab, true)]);
        frame(&ctx, &mut host, vec![key(egui::Key::Tab, false)]);
        assert!(
            host.take_child_calls().is_empty(),
            "focus alone asks nothing"
        );
        frame(&ctx, &mut host, vec![key(press, true)]);
        frame(&ctx, &mut host, vec![key(press, false)]);
        let calls = host.take_child_calls();
        assert_eq!(calls.len(), 1, "{press:?}");
        assert_eq!(calls[0].params.new, Some(true));
        assert!(host.take_events().is_empty());
    }
}
