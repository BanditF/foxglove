// SPDX-License-Identifier: MIT
//! A `new` button (§5.2, §5.10, spec v1.40): on an app's `page` panel, or on one of its child
//! pages, it does what the list's New does, with the list's group when it names one. Window-free,
//! mock-only: no app runs, nothing is read from or written to the user's profile.
use hideout_contract::messages::{ChildFrom, ChildOpened, UiChildOpen, UiChildren};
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
    host.new_pressed(&page(), "go", None);
    let call = host.take_child_calls().pop().unwrap();
    assert_eq!(call.module, M);
    assert_eq!(call.params.panel, "chat");
    assert_eq!(call.params.new, Some(true));
    assert_eq!(call.params.group, None);
    // The list's own New makes the same call, but for `from` (v1.51), which only a button adds.
    host.child_result(M, call.seq, Err(Default::default()));
    host.new_child(&page());
    let same = host.take_child_calls().pop().unwrap();
    assert_eq!(same.params.from, None);
    assert_eq!(
        UiChildOpen {
            from: call.params.from.clone(),
            ..same.params
        },
        call.params
    );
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
    host.new_pressed(&child(), "go", Some("fox-den"));
    let call = host.take_child_calls().pop().unwrap();
    assert_eq!(call.params.panel, "chat");
    assert_eq!(call.params.new, Some(true));
    assert_eq!(call.params.group.as_deref(), Some("fox-den"));
}

#[test]
fn a_press_that_cannot_be_answered_sends_nothing_and_says_what_to_do() {
    // No list yet, a list without New, a group the list does not have, an app that is away.
    let mut none = host(button(), None);
    none.new_pressed(&page(), "go", None);
    assert_said(
        &mut none,
        &page(),
        "An app hasn't sent its list yet. Wait a moment, then press the button again.",
    );
    let mut plain = host(button(), Some(list(false)));
    plain.new_pressed(&page(), "go", None);
    assert_said(
        &mut plain,
        &page(),
        "An app can't start a new page from here. Restart An app, then press the button again.",
    );
    let mut odd = host(button(), Some(list(true)));
    let on_child = child_open(&mut odd);
    odd.new_pressed(&on_child, "go", Some("gone-folder"));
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
    away.new_pressed(&page(), "go", None);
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
    host.new_pressed(&on_child, "go", Some("gone-folder"));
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
    // (v1.51) A real press carries the page and the button, from the hub's own draw, and the group.
    assert_eq!(calls[0].params.from, Some(from("chat", "go")));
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

// ---- (v1.51) `from`: where a page `new` button press came from ----

fn from(panel: &str, node: &str) -> ChildFrom {
    ChildFrom {
        panel: panel.into(),
        node: node.into(),
    }
}

fn say(host: &PanelHost, key: &PanelKey) -> Option<String> {
    host.panel(key).unwrap().notice.clone()
}

#[test]
fn a_press_on_a_top_level_page_names_that_page_and_the_button() {
    let mut host = host(button(), Some(list(true)));
    host.new_pressed(&page(), "go", None);
    let call = host.take_child_calls().pop().unwrap();
    assert_eq!(call.params.panel, "chat");
    assert_eq!(call.params.from, Some(from("chat", "go")));
    assert_eq!(call.params.group, None);
}

#[test]
fn a_press_on_a_child_page_asks_the_parent_and_names_the_child_page() {
    let mut host = host(button(), Some(list(true)));
    let on_child = child_open(&mut host);
    host.new_pressed(&on_child, "go", None);
    let call = host.take_child_calls().pop().unwrap();
    assert_eq!(call.params.panel, "chat");
    assert_eq!(call.params.new, Some(true));
    assert_eq!(call.params.from, Some(from("chat.c1", "go")));
}

#[test]
fn the_group_and_from_both_go_out() {
    let mut host = host(button(), Some(list(true)));
    host.new_pressed(&page(), "go", Some("fox-den"));
    let call = host.take_child_calls().pop().unwrap();
    assert_eq!(call.params.group.as_deref(), Some("fox-den"));
    assert_eq!(call.params.from, Some(from("chat", "go")));
    // On the wire both are present, and `from` has only the two ids.
    let wire = serde_json::to_value(&call.params).unwrap();
    assert_eq!(
        wire,
        json!({"panel": "chat", "new": true, "group": "fox-den",
               "from": {"panel": "chat", "node": "go"}})
    );
}

#[test]
fn no_other_open_carries_from() {
    let mut host = host(button(), Some(list(true)));
    // The list's New, a group header's New, a row, a tile's page.
    host.new_child(&page());
    let one = host.take_child_calls().pop().unwrap();
    assert_eq!(one.params.from, None);
    host.child_result(M, one.seq, Err(Default::default()));
    host.new_child_in(&page(), Some("fox-den"));
    let two = host.take_child_calls().pop().unwrap();
    assert_eq!(two.params.group.as_deref(), Some("fox-den"));
    assert_eq!(two.params.from, None);
    host.child_result(M, two.seq, Err(Default::default()));
    assert!(host.open_child(&child(), "First"));
    let open = host.take_child_calls().pop().unwrap();
    assert_eq!(open.params.new, None);
    assert_eq!(open.params.from, None);
    // The wire form of each has no `from` key at all.
    for call in [one, two, open] {
        assert!(serde_json::to_value(&call.params)
            .unwrap()
            .get("from")
            .is_none());
    }
    // Try again on a page the app did not open asks the same call, with no `from`.
    host.retry_child(&child());
    for call in host.take_child_calls() {
        assert_eq!(call.params.from, None);
    }
}

#[test]
fn an_app_refusal_from_a_child_page_press_shows_on_both_pages_and_the_next_new_clears_it() {
    let mut host = host(button(), Some(list(true)));
    let on_child = child_open(&mut host);
    host.new_pressed(&on_child, "go", None);
    let call = host.take_child_calls().pop().unwrap();
    let said = hideout_panels::ChildError {
        id: None,
        reason: "That folder is gone.".into(),
    };
    host.child_result(M, call.seq, Err(said));
    assert_eq!(
        say(&host, &child()).as_deref(),
        Some("That folder is gone.")
    );
    assert_eq!(say(&host, &page()).as_deref(), Some("That folder is gone."));
    // The next New, from either page, clears both.
    host.new_pressed(&page(), "go", None);
    assert_eq!(host.take_child_calls().len(), 1);
    assert_eq!(say(&host, &child()), None);
    assert_eq!(say(&host, &page()), None);
}

#[test]
fn an_app_refusal_from_a_top_level_press_shows_once_and_no_words_gives_the_stock_line() {
    let mut host = host(button(), Some(list(true)));
    host.new_pressed(&page(), "go", None);
    let call = host.take_child_calls().pop().unwrap();
    let said = hideout_panels::ChildError {
        id: None,
        reason: "Not now.".into(),
    };
    host.child_result(M, call.seq, Err(said));
    assert_eq!(say(&host, &page()).as_deref(), Some("Not now."));
    // No words: the stock line, on a child page's press on both pages.
    let on_child = child_open(&mut host);
    host.new_pressed(&on_child, "go", None);
    let call = host.take_child_calls().pop().unwrap();
    host.child_result(M, call.seq, Err(Default::default()));
    for key in [child(), page()] {
        assert_eq!(
            say(&host, &key).as_deref(),
            Some(hideout_panels::CHILD_NO_ANSWER)
        );
    }
    // An answer that opens nothing is a no-answer on both pages as well.
    host.new_pressed(&on_child, "go", None);
    let call = host.take_child_calls().pop().unwrap();
    let nameless = ChildOpened {
        child: None,
        title: "New".into(),
        tree: json!({"type": "column", "id": "root"}),
    };
    host.child_result(M, call.seq, Ok(nameless));
    for key in [child(), page()] {
        assert_eq!(
            say(&host, &key).as_deref(),
            Some(hideout_panels::CHILD_NO_ANSWER)
        );
    }
}

#[test]
fn the_four_hub_refusals_still_send_nothing_and_say_the_same_words() {
    let mut none = host(button(), None);
    none.new_pressed(&page(), "go", None);
    assert_said(
        &mut none,
        &page(),
        "An app hasn't sent its list yet. Wait a moment, then press the button again.",
    );
    let mut plain = host(button(), Some(list(false)));
    plain.new_pressed(&page(), "go", None);
    assert_said(
        &mut plain,
        &page(),
        "An app can't start a new page from here. Restart An app, then press the button again.",
    );
    let mut odd = host(button(), Some(list(true)));
    odd.new_pressed(&page(), "go", Some("gone-folder"));
    assert_said(
        &mut odd,
        &page(),
        "That group is no longer in An app's list. Press New conversation at the top of the list \
         instead.",
    );
    let mut away = host(button(), Some(list(true)));
    away.module_gone(M, "off");
    away.new_pressed(&page(), "go", None);
    assert_said(
        &mut away,
        &page(),
        "An app isn't running. Start it, then try again.",
    );
}

#[test]
fn a_second_press_while_the_first_is_asked_sends_one_call_only() {
    let mut host = host(button(), Some(list(true)));
    host.new_pressed(&page(), "go", None);
    host.new_pressed(&page(), "go", None);
    let on_child_parent_same = host.take_child_calls();
    assert_eq!(on_child_parent_same.len(), 1);
    // From a child page of the same parent: still the one ask in flight.
    host.new_pressed(&child(), "go", None);
    assert!(host.take_child_calls().is_empty());
}

#[test]
fn a_node_id_that_is_not_an_id_to_send_makes_a_plain_new_without_from() {
    // The node id is the app's own text; `from.node` is an opaque id, but one that is empty, over
    // 128 bytes or holds a control, bidi or zero-width character is not sent: the hub sends the
    // plain New a hub of 1.17 sends, with no `from`, and no line on the page.
    let hostile = [
        "x".repeat(129),
        "x".repeat(300_000),
        "go\u{7}".to_string(),
        "go\nx".to_string(),
        "\u{0085}".to_string(),
        "go\u{202e}".to_string(),
        "go\u{200b}".to_string(),
        "go\u{2066}".to_string(),
        String::new(),
    ];
    for id in hostile {
        let mut host = host(button(), Some(list(true)));
        host.new_pressed(&page(), &id, Some("fox-den"));
        let call = host.take_child_calls().pop().expect("a plain New goes out");
        assert_eq!(call.params.from, None, "{:?}", id.len());
        assert_eq!(
            serde_json::to_value(&call.params).unwrap(),
            json!({"panel": "chat", "new": true, "group": "fox-den"})
        );
        assert_eq!(say(&host, &page()), None);
    }
    // From a child page the answer's refusal still shows on both pages.
    let mut h = host(button(), Some(list(true)));
    let on_child = child_open(&mut h);
    h.new_pressed(&on_child, "go\u{7}", None);
    let call = h.take_child_calls().pop().unwrap();
    assert_eq!(call.params.from, None);
    h.child_result(M, call.seq, Err(Default::default()));
    for key in [child(), page()] {
        assert!(say(&h, &key).is_some());
    }
    // Odd but plain text is only an id: it goes out as it is and nothing reads it as a path.
    for id in [r"\\?\C:\x", r"C:\Windows", "a/../b", &"x".repeat(128)] {
        let mut host = host(button(), Some(list(true)));
        host.new_pressed(&page(), id, None);
        let call = host.take_child_calls().pop().unwrap();
        assert_eq!(call.params.from, Some(from("chat", id)));
    }
}

#[test]
fn from_is_opaque_text_even_when_hostile_and_a_path_is_not_a_field() {
    // On the wire a `from` of any text parses as the two strings and nothing is made of them;
    // there is no folder field, and an extra key is dropped.
    let hostile = json!({"panel": "chat", "new": true, "from": {
        "panel": "\\\\?\\UNC\\evil\\share\\..\\x\u{0007}",
        "node": "x".repeat(300_000),
        "folder": "C:\\secret"}});
    let open: hideout_contract::messages::UiChildOpen = serde_json::from_value(hostile).unwrap();
    let from = open.from.unwrap();
    assert!(from.panel.starts_with("\\\\?"));
    assert_eq!(from.node.len(), 300_000);
    let back = serde_json::to_value(&from).unwrap();
    assert_eq!(back.as_object().unwrap().len(), 2);
}

#[test]
fn the_hub_code_for_a_new_press_touches_no_path_or_file() {
    // (v1.51) The hub carries ids, never a folder: the child-page code names no file or path API.
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/model/children.rs"
    ))
    .unwrap();
    for needle in [
        "std::fs",
        "fs::",
        "std::path",
        "Path",
        "File",
        "OpenOptions",
        "Command",
        "std::process",
        "canonicalize",
        "metadata(",
    ] {
        assert!(!src.contains(needle), "children.rs names {needle}");
    }
}
