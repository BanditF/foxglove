//! The tray panel and the hub-drawn page sections, window-free (#991): which tiles show
//! (`when`, `apps.seen`, Edit tiles, off modules), the frame's state words from the supervisor's
//! facts, button navigation and `action.invoke`, and the settings form's calls.
use std::time::{Duration, Instant};

use hideout_contract::module::{Context, Module};
use hideout_contract::panel::Register;
use hideout_panels::tray::{last_seen_words, restart_words, tray_tiles};
use hideout_panels::{
    page_sections_ui, tile_ui_at, tray_panel_ui, Go, HubCall, PanelHost, PanelKey, TrayAction,
    TrayLayout,
};
use serde_json::json;

fn manifest(id: &str, when: Option<&str>) -> Module {
    let when = when
        .map(|w| format!("when = \"{w}\"\n"))
        .unwrap_or_default();
    let text = format!(
        r#"
id = "{id}"
name = "Name {id}"
version = "1.0.0"
kind = "service"
family = "foxglove"
hub = "1.1"
transport = "stdio"
api = {{ foxglove = "1.2" }}
run = ["x.exe"]
description = "An example."

[[ui.panels]]
id = "tile"
slot = "tile"
title = "Title {id}"
icon = "mic"
{when}
[[ui.panels]]
id = "page"
slot = "page"
title = "Title {id}"
icon = "mic"

[[actions]]
id = "toggle"
name = "Toggle it"

[[settings]]
name = "device"
label = "Device"
kind = "text"
default = ""
"#
    );
    Module::parse(&text, &Context::default()).expect("manifest parses")
}

fn register(host: &mut PanelHost, id: &str, button: serde_json::Value) {
    let params: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "tile", "slot": "tile", "title": "T", "icon": "mic", "tree":
            {"type": "column", "id": "tile", "children": [
                {"type": "value", "id": "glance", "props": {"value": "On"}},
                {"type": "button", "id": "go", "props": button}]}},
        {"id": "page", "slot": "page", "title": "T", "icon": "mic", "tree":
            {"type": "column", "id": "page", "children": [
                {"type": "section", "id": "connect", "props": {"title": "How to connect"},
                 "children": [{"type": "label", "id": "step", "props": {"text": "1."}}]}]}}]}))
    .unwrap();
    let declared = vec!["tile".to_string(), "page".to_string()];
    let actions = vec!["toggle".to_string()];
    let rejected = host.register_with(id, id, Some(&declared), Some(&actions), &params);
    assert!(rejected.is_empty(), "{rejected:?}");
}

/// Runs `draw` in a headless egui frame, `clicks` at the given points (in order, one frame
/// each after a first layout frame).
fn frame(mut draw: impl FnMut(&mut egui::Ui)) {
    let Some(fonts) = hideout_panels::render::test_fonts() else {
        return;
    };
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts);
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| draw(ui));
    });
}

#[test]
fn default_tiles_follow_when_and_apps_seen() {
    let mut host = PanelHost::default();
    host.set_manifest(manifest("a.always", None));
    host.set_manifest(manifest("b.enriches", Some("apps.seen.example-app")));
    let mut layout = TrayLayout::default();
    let shown = |host: &PanelHost, layout: &TrayLayout| -> Vec<String> {
        tray_tiles(host, layout)
            .into_iter()
            .filter(|t| t.shown)
            .map(|t| t.key.module)
            .collect()
    };
    assert_eq!(shown(&host, &layout), ["a.always"]);
    // The app has been seen on this PC: its tile shows (decision 2, §4.6).
    assert!(host.set_fact("apps.seen.example-app", json!(true)));
    assert_eq!(shown(&host, &layout), ["a.always", "b.enriches"]);
    // Hidden by the user, then shown again from Edit tiles though its app is gone.
    layout.hidden.insert("b.enriches/tile".into());
    assert_eq!(shown(&host, &layout), ["a.always"]);
    layout.hidden.clear();
    host.set_fact("apps.seen.example-app", serde_json::Value::Null);
    layout.shown.insert("b.enriches/tile".into());
    assert_eq!(shown(&host, &layout), ["a.always", "b.enriches"]);
    // An off module has no tile at all.
    host.set_fact("module.a.always.state", json!("off"));
    assert_eq!(shown(&host, &layout), ["b.enriches"]);
    // The user's order wins.
    host.set_fact("module.a.always.state", json!("running"));
    layout.order = vec!["b.enriches/tile".into(), "a.always/tile".into()];
    assert_eq!(shown(&host, &layout), ["b.enriches", "a.always"]);
}

#[test]
fn the_supervisor_facts_drive_the_tile_frame() {
    let mut host = PanelHost::default();
    host.set_manifest(manifest("m.one", None));
    register(
        &mut host,
        "m.one",
        json!({"label": "Toggle", "action": "toggle"}),
    );
    let key = PanelKey::new("m.one", "tile");
    assert!(host.panel(&key).unwrap().live());
    let t0 = Instant::now();
    host.set_fact("module.m.one.state", json!("restarting"));
    host.set_fact(
        "module.m.one.restart",
        json!({"delay_s": 4, "crash": 2, "of": 5}),
    );
    host.set_restart_since("m.one", t0);
    assert!(!host.panel(&key).unwrap().live());
    let r = host
        .restart("m.one", t0 + Duration::from_millis(1500))
        .unwrap();
    assert_eq!(
        restart_words(r.in_s, r.crash, r.of),
        "Restarting in 3 s, try 3 of 5"
    );
    assert!(host.last_seen("m.one", Instant::now()).is_some());
    assert_eq!(
        last_seen_words(Duration::from_secs(12)),
        "Last seen 12 s ago"
    );
    assert_eq!(
        last_seen_words(Duration::from_secs(185)),
        "Last seen 3 min ago"
    );
    // A new registration makes the tile live again.
    host.set_fact("module.m.one.restart", serde_json::Value::Null);
    host.set_fact("module.m.one.state", json!("starting"));
    register(
        &mut host,
        "m.one",
        json!({"label": "Toggle", "action": "toggle"}),
    );
    assert!(host.panel(&key).unwrap().live());
    // Every state draws without panicking, with no module name in the frame's state words.
    for state in [
        "running",
        "restarting",
        "crash-stopped",
        "needs-hub",
        "quarantined",
    ] {
        host.set_fact("module.m.one.state", json!(state));
        frame(|ui| {
            let r = tile_ui_at(&mut host, ui, &key, Instant::now());
            assert!(!r.draw.panicked, "{state}");
            if matches!(state, "crash-stopped" | "needs-hub") {
                assert!(!r.draw.rects.contains_key("go"), "{state}: body hidden");
            }
        });
    }
}

#[test]
fn buttons_navigate_or_invoke_and_never_send_ui_event() {
    let mut host = PanelHost::default();
    host.set_manifest(manifest("m.two", None));
    register(
        &mut host,
        "m.two",
        json!({"label": "How to", "opens": "page#connect"}),
    );
    let page = host.navigate("m.two", "page#connect").unwrap();
    assert_eq!(page, PanelKey::new("m.two", "page"));
    assert_eq!(host.view(&page).unwrap().focus.as_deref(), Some("connect"));
    assert_eq!(
        host.navigate("m.two", "settings")
            .map(|k| host.view(&k).unwrap().focus.clone()),
        Some(Some(hideout_panels::sections::SETTINGS_ID.to_string()))
    );
    host.invoke("m.two", "toggle");
    assert_eq!(
        host.take_hub_calls(),
        [HubCall::Invoke {
            module: "m.two".into(),
            action: "toggle".into()
        }]
    );
    assert!(
        host.take_events().is_empty(),
        "no ui.event for opens or action"
    );
    let _ = Go::Open {
        module: "m.two".into(),
        target: "page".into(),
    };
}

#[test]
fn the_settings_section_asks_once_and_sets_one_value() {
    let mut host = PanelHost::default();
    host.set_manifest(manifest("m.three", None));
    register(&mut host, "m.three", json!({"label": "Go"}));
    host.set_key("m.three", "toggle", Some("F13".into()));
    let page = PanelKey::new("m.three", "page");
    frame(|ui| page_sections_ui(&mut host, ui, &page));
    frame(|ui| page_sections_ui(&mut host, ui, &page));
    if hideout_panels::render::test_fonts().is_some() {
        assert_eq!(
            host.take_hub_calls(),
            [HubCall::SettingsGet {
                module: "m.three".into()
            }]
        );
    }
    let mut values = serde_json::Map::new();
    values.insert("device".into(), json!("K70"));
    host.settings_result("m.three", values);
    assert_eq!(host.settings_values("m.three")["device"], json!("K70"));
    host.take_hub_calls();
    host.set_setting("m.three", "device", json!("K95"));
    assert_eq!(
        host.take_hub_calls(),
        [HubCall::SettingsSet {
            module: "m.three".into(),
            name: "device".into(),
            value: json!("K95")
        }]
    );
    host.setting_refused("m.three", "No device by that name".into());
    assert_eq!(
        host.settings_notice.get("m.three").map(String::as_str),
        Some("No device by that name")
    );
}

#[test]
fn the_tray_panel_draws_and_edits() {
    let mut host = PanelHost::default();
    host.set_manifest(manifest("m.four", None));
    host.set_manifest(manifest("m.five", Some("apps.seen.other")));
    register(
        &mut host,
        "m.four",
        json!({"label": "Toggle", "action": "toggle"}),
    );
    let mut layout = TrayLayout::default();
    let mut editing = false;
    host.set_tray_open(true);
    frame(|ui| {
        let r = tray_panel_ui(&mut host, ui, &mut layout, &mut editing, Instant::now());
        assert!(!r.actions.contains(&TrayAction::LayoutChanged));
    });
    // The when-false tile is hidden from the module (`ui.visibility` only once visible).
    assert!(host.tile_hidden(&PanelKey::new("m.five", "tile")));
    assert!(!host.tile_hidden(&PanelKey::new("m.four", "tile")));
    let vis = host.take_visibility();
    assert!(
        vis.iter().any(|(m, v)| m == "m.four" && v.panel == "tile"),
        "{vis:?}"
    );
    editing = true;
    frame(|ui| {
        tray_panel_ui(&mut host, ui, &mut layout, &mut editing, Instant::now());
    });
}

#[test]
fn choose_file_uses_the_hubs_picker_with_the_filter_and_secrets_never_echo() {
    use std::sync::{Arc, Mutex};
    let mut host = PanelHost::default();
    let seen = Arc::new(Mutex::new(None::<Option<String>>));
    let s = seen.clone();
    assert_eq!(
        host.pick_file(Some("A*.dll")),
        None,
        "no picker: nothing opens"
    );
    host.picker = Some(hideout_panels::model::Picker(Box::new(move |f| {
        *s.lock().unwrap() = Some(f.map(String::from));
        Some(r"C:\sdk\A1.dll".into())
    })));
    assert_eq!(
        host.pick_file(Some("A*.dll")).as_deref(),
        Some(r"C:\sdk\A1.dll")
    );
    assert_eq!(*seen.lock().unwrap(), Some(Some("A*.dll".into())));
    // Secrets: the first look asks which are saved; saving marks it saved, value goes out once.
    assert!(!host.secret_saved("m.six", "pw"));
    assert_eq!(
        host.take_hub_calls(),
        [HubCall::SecretsStatus {
            module: "m.six".into()
        }]
    );
    host.set_secret("m.six", "pw", "hunter2".into());
    assert!(host.secret_saved("m.six", "pw"));
    assert_eq!(
        host.take_hub_calls(),
        [HubCall::SetSecret {
            module: "m.six".into(),
            name: "pw".into(),
            value: Some("hunter2".into())
        }]
    );
    host.secret_refused("m.six", "Hideout couldn't save it.".into());
    assert!(host.settings_notice.contains_key("m.six"));
}

#[test]
fn the_restart_strip_never_reads_zero_seconds_or_brackets() {
    // Crash counts that can show (the fifth crash stops the app), every second of the countdown.
    for crash in 1..=4u64 {
        for in_s in 0..=60u64 {
            let w = restart_words(in_s, crash, 5);
            assert!(w.starts_with("Restarting"), "{w:?}");
            assert!(!w.contains("in 0 s"), "{w:?}");
            assert!(!w.contains('(') && !w.contains(')'), "{w:?}");
            assert!(w.ends_with(&format!("try {} of 5", crash + 1)), "{w:?}");
        }
    }
    assert_eq!(restart_words(0, 2, 5), "Restarting, try 3 of 5");
}

/// What must hold: when the saved secrets can't be told, the form keeps the reason and asks
/// nothing by itself; a later answer clears it. The line about an earlier value shows only for
/// a secret with none saved.
#[test]
fn the_secret_form_says_why_it_cant_tell_and_which_earlier_value_isnt_used() {
    use hideout_panels::Inbound;
    let status = || HubCall::SecretsStatus {
        module: "m.six".into(),
    };
    let mut host = PanelHost::default();
    assert!(!host.secret_saved("m.six", "pw"));
    assert_eq!(host.take_hub_calls(), [status()]);
    let unread = Inbound::SecretsUnread {
        module: "m.six".into(),
        reason: "Hideout couldn't read it.".into(),
    };
    let before = Inbound::SecretsBefore {
        module: "m.six".into(),
        names: vec!["pw".into(), "key".into()],
    };
    let saved = Inbound::SecretsSaved {
        module: "m.six".into(),
        names: vec!["key".into()],
    };
    apply(&mut host, vec![unread.clone(), before.clone()]);
    assert_eq!(
        host.secrets_unread_reason("m.six"),
        Some("Hideout couldn't read it.")
    );
    assert!(!host.secret_used_before("m.six", "pw"), "unknown says none");
    for _ in 0..3 {
        assert!(!host.secret_saved("m.six", "pw"));
    }
    assert_eq!(host.take_hub_calls(), []);
    // Saving asks again, so an answer that works takes the reason away.
    host.set_secret("m.six", "pw", "v".into());
    assert_eq!(host.take_hub_calls().last(), Some(&status()));
    apply(&mut host, vec![saved.clone(), before.clone()]);
    assert_eq!(host.secrets_unread_reason("m.six"), None);
    assert!(host.secret_used_before("m.six", "pw"));
    assert!(!host.secret_used_before("m.six", "key"), "it is saved");
    assert!(!host.secret_used_before("m.other", "pw"));
    host.set_secret("m.six", "pw", "v".into());
    assert!(!host.secret_used_before("m.six", "pw"));
    // Each of these forgets the line: a good answer, a new addition, the app's removal.
    for forget in [
        saved.clone(),
        Inbound::SecretsStale {
            module: "m.six".into(),
        },
        Inbound::ModuleRemoved {
            module: "m.six".into(),
        },
    ] {
        apply(&mut host, vec![saved.clone(), before.clone()]);
        assert!(host.secret_used_before("m.six", "pw"));
        apply(&mut host, vec![forget]);
        assert!(!host.secret_used_before("m.six", "pw"));
    }
    apply(
        &mut host,
        vec![
            unread,
            Inbound::ModuleRemoved {
                module: "m.six".into(),
            },
        ],
    );
    assert_eq!(host.secrets_unread_reason("m.six"), None);
}

/// Hands `items` to the host as its feed would.
fn apply(host: &mut PanelHost, items: Vec<hideout_panels::Inbound>) {
    struct Once(Vec<hideout_panels::Inbound>);
    impl hideout_panels::PanelFeed for Once {
        fn drain(&mut self) -> Vec<hideout_panels::Inbound> {
            std::mem::take(&mut self.0)
        }
        fn send(&mut self, _: hideout_panels::Outbound) {}
        fn set_waker(&mut self, _: hideout_panels::feed::Waker) {}
    }
    let _ = host.pump(&mut Once(items), Instant::now());
}

/// What a draw of the secret form says, and the accessible descriptions it gives.
type Drawn = (Vec<String>, Vec<String>);

/// The page of an app with one saved secret, drawn without a window. `None` with no system font.
fn secret_form() -> Option<(PanelHost, impl Fn(&mut PanelHost) -> Drawn)> {
    let Some(fonts) = hideout_panels::render::test_fonts() else {
        eprintln!("no system font; render test skipped");
        return None;
    };
    let text = r#"
id = "m.six"
name = "Six"
version = "1.0.0"
kind = "service"
family = "third-party"
hub = "1.0"
visibility = "private"
run = ["x.exe"]
permissions = ["secrets"]
[[secrets]]
name = "pw"
label = "Password"
"#;
    let mut host = PanelHost::default();
    host.set_manifest(Module::parse(text, &Context::default()).expect("manifest parses"));
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts);
    ctx.enable_accesskit();
    let draw = move |host: &mut PanelHost| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 600.0),
            )),
            ..Default::default()
        };
        let mut out = None;
        // Two frames: the section opens in the first.
        for _ in 0..2 {
            out = Some(ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    page_sections_ui(host, ui, &PanelKey::new("m.six", "page"));
                });
            }));
        }
        let tree = out.unwrap().platform_output.accesskit_update;
        let nodes = tree.expect("accesskit is on").nodes;
        // A label's text runs repeat its text: only the widgets are counted.
        let said: Vec<String> = nodes
            .iter()
            .filter(|(_, n)| n.role() != egui::accesskit::Role::TextRun)
            .filter_map(|(_, n)| n.value().or(n.label()).map(String::from))
            .collect();
        let described: Vec<String> = nodes
            .iter()
            .filter_map(|(_, n)| n.description().map(String::from))
            .collect();
        (said, described)
    };
    Some((host, draw))
}

/// What must hold: the reason and the earlier-value line are drawn as they read, and the line
/// is also the empty field's description.
#[test]
fn the_drawn_secret_form_reads_its_lines_as_shown() {
    use hideout_panels::sections::SECRET_USED_BEFORE;
    let Some((mut host, draw)) = secret_form() else {
        return;
    };
    host.secrets_before("m.six", ["pw".to_string()].into());
    let (said, described) = draw(&mut host);
    assert!(said.iter().any(|s| s == SECRET_USED_BEFORE), "{said:?}");
    assert_eq!(described, [SECRET_USED_BEFORE]);
    assert!(!SECRET_USED_BEFORE.contains("  "), "{SECRET_USED_BEFORE}");
    host.secrets_unread("m.six", "Hideout couldn't read it.".into());
    host.setting_refused("m.six", "Hideout couldn't read it.".into());
    let (said, described) = draw(&mut host);
    let times = said.iter().filter(|s| *s == "Hideout couldn't read it.");
    assert_eq!(times.count(), 1, "{said:?}");
    assert!(!said.iter().any(|s| s == SECRET_USED_BEFORE), "{said:?}");
    assert!(described.is_empty(), "{described:?}");
}

/// What must hold (#1534): while Hideout knows it doesn't hand the app its saved secrets, the
/// form says so and what to do, and the line describes the field and "Change". With the app
/// served them, or nothing known, the form says neither.
#[test]
fn the_drawn_secret_form_says_when_the_app_isnt_given_what_is_saved() {
    use hideout_contract::capability::SecretsAccess;
    use hideout_panels::sections::SECRET_USED_BEFORE;
    use hideout_panels::Inbound;
    const LINE: &str = "Hideout doesn't give this to Six. Allow \u{201c}Keep its own \
                        secrets\u{201d} for it on the Apps page.";
    const NOT_YET: &str = "Hideout doesn't give this to Six yet. It gets it when it starts \
                           again: on the Apps page open More actions on its row, choose Turn \
                           off, then choose Turn on.";
    let Some((mut host, draw)) = secret_form() else {
        return;
    };
    let access = |access| Inbound::SecretsAccess {
        module: "m.six".into(),
        access,
    };
    let shows = |said: &[String]| said.iter().any(|s| s.starts_with("Hideout doesn't give"));
    // Nothing known.
    host.secrets_result("m.six", Default::default());
    let (said, described) = draw(&mut host);
    assert!(!shows(&said) && described.is_empty(), "{said:?}");
    // Waiting, declined and turned off all arrive as "not allowed".
    apply(&mut host, vec![access(SecretsAccess::NotAllowed)]);
    let (said, described) = draw(&mut host);
    assert!(said.iter().any(|s| s == LINE), "{said:?}");
    assert_eq!(described, [LINE]);
    host.secrets_before("m.six", ["pw".to_string()].into());
    let (_, described) = draw(&mut host);
    assert_eq!(described, [format!("{SECRET_USED_BEFORE} {LINE}")]);
    // Saved: the line stays, and describes "Change".
    host.secrets_result("m.six", ["pw".to_string()].into());
    let (said, described) = draw(&mut host);
    assert!(said.iter().any(|s| s == "Change"), "{said:?}");
    assert!(said.iter().any(|s| s == LINE), "{said:?}");
    assert_eq!(described, [LINE]);
    // Allowed, with a running copy that connected without it: what to do next.
    apply(&mut host, vec![access(SecretsAccess::NotYet)]);
    let (said, described) = draw(&mut host);
    assert!(said.iter().any(|s| s == NOT_YET), "{said:?}");
    assert!(!said.iter().any(|s| s == LINE), "{said:?}");
    assert_eq!(described, [NOT_YET]);
    apply(&mut host, vec![access(SecretsAccess::Allowed)]);
    let (said, described) = draw(&mut host);
    assert!(!shows(&said) && described.is_empty(), "{said:?}");
}

/// What must hold (#1835): what is typed in a secret row is held by the host; it is sent once
/// on Enter, and is gone once its page leaves the screen.
#[test]
fn a_typed_secret_row_is_sent_once_or_dropped_with_its_page() {
    use egui::accesskit::{Action, ActionData, ActionRequest};
    let Some((mut host, _)) = secret_form() else {
        return;
    };
    let ctx = egui::Context::default();
    let Some(fonts) = hideout_panels::render::test_fonts() else {
        return;
    };
    ctx.set_fonts(fonts);
    ctx.enable_accesskit();
    let page = PanelKey::new("m.six", "page");
    // Two frames with `events` in the first; answers the secret field's id and masked length.
    let draw = |host: &mut PanelHost, events: Vec<egui::Event>| {
        let mut events = Some(events);
        let mut field = None;
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 600.0),
                )),
                events: events.take().unwrap_or_default(),
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    page_sections_ui(host, ui, &page);
                });
            });
            let nodes = out.platform_output.accesskit_update.unwrap().nodes;
            field = nodes
                .iter()
                .find(|(_, n)| n.supports_action(Action::SetValue))
                .map(|(id, n)| (*id, n.value().unwrap_or_default().chars().count()));
        }
        field
    };
    let act = |target, action, data| {
        egui::Event::AccessKitActionRequest(ActionRequest {
            action,
            target,
            data,
        })
    };
    let typed = || Some(ActionData::Value("dummy".into()));
    let (id, _) = draw(&mut host, Vec::new()).expect("the secret field");
    host.take_hub_calls();
    let set = act(id, Action::SetValue, typed());
    assert_eq!(draw(&mut host, vec![set]).unwrap().1, 5);
    // The page is on screen, then leaves it: nothing typed is left.
    host.set_visible(std::slice::from_ref(&page));
    host.set_visible(&[]);
    assert_eq!(draw(&mut host, Vec::new()).unwrap().1, 0);
    let set = act(id, Action::SetValue, typed());
    draw(&mut host, vec![act(id, Action::Focus, None), set]);
    let enter = egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    assert!(draw(&mut host, vec![enter]).is_none(), "it reads Saved");
    assert_eq!(
        host.take_hub_calls(),
        [HubCall::SetSecret {
            module: "m.six".into(),
            name: "pw".into(),
            value: Some("dummy".into())
        }]
    );
}
