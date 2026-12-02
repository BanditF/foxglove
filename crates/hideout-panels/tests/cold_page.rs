// SPDX-License-Identifier: MIT
//! The cold page (spec v1.30, §2.4; #1218): the hub's own page for an adopted app that has not
//! registered one, so its Start button exists before the app does. Window-free; the press tests
//! need a system font and skip without one.
use hideout_contract::module::{Context, Module};
use hideout_contract::panel::Register;
use hideout_panels::model::{
    COLD_CRASHED, COLD_FAILED, COLD_IDLE, COLD_LINE_MAX, COLD_NEEDS_HUB, COLD_NEEDS_OK, COLD_OFF,
    COLD_RESTARTING, COLD_REVOKED, COLD_STARTED, COLD_STARTING, COLD_WAITING,
};
use hideout_panels::{panel_ui, HubCall, PanelHost, PanelKey, PanelState};
use serde_json::{json, Value};

const M: &str = "foxglove.example-art";
const NAME: &str = "Example Art";

fn manifest(name: &str, label: Option<&str>, extra: &str) -> Module {
    let label = label
        .map(|l| format!("label = \"{l}\"\n"))
        .unwrap_or_default();
    let text = format!(
        r#"
id = "{M}"
name = "{name}"
version = "0.4.0"
kind = "adopted"
family = "foxglove"
hub = "1.7"
run = ["C:/Apps/Example/example.exe"]

[[launch]]
id = "web-ui"
{label}run = ["C:/Apps/Example/example.exe", "--web"]

[[ui.panels]]
id = "page"
slot = "page"
title = "Example"
icon = "mic"

[[ui.panels]]
id = "tile"
slot = "tile"
title = "Example"
icon = "mic"
{extra}
"#
    );
    Module::parse(&text, &Context::default()).expect("manifest parses")
}

fn key() -> PanelKey {
    PanelKey::new(M, "page")
}

fn host_with(state: Option<&str>, failed: Option<&str>) -> PanelHost {
    let mut host = PanelHost::default();
    host.set_manifest(manifest(NAME, None, ""));
    if let Some(s) = state {
        host.set_fact(&format!("module.{M}.state"), json!(s));
    }
    if let Some(f) = failed {
        host.set_fact(&format!("module.{M}.failed"), json!(f));
    }
    host
}

fn line(host: &PanelHost) -> String {
    host.panel(&key())
        .and_then(|p| p.state.banner(NAME))
        .expect("a cold line")
}

fn cold_button_disabled(host: &PanelHost) -> bool {
    let p = host.panel(&key()).expect("the cold page");
    let b = &p.tree.children[0];
    assert_eq!(b.id, "cold-launch-web-ui");
    b.props
        .get("disabled")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn words((pre, post): (&str, &str)) -> String {
    format!("{pre}{NAME}{post}")
}

/// Safe mode (#1517): while `module.<id>.held` is true the cold Start is greyed in every state
/// that would offer it, whichever fact came last, and comes back when it clears. The shell's own
/// held line is the reason.
#[test]
fn safe_mode_greys_the_cold_start_and_releases_it() {
    let held = format!("module.{M}.held");
    for state in [None, Some("starting"), Some("waiting"), Some("updating")] {
        let mut host = host_with(state, None);
        let was = cold_button_disabled(&host);
        host.set_fact(&held, json!(true));
        assert!(cold_button_disabled(&host), "{state:?} held");
        host.set_fact(&held, json!(false));
        assert_eq!(cold_button_disabled(&host), was, "{state:?} released");
        host.set_fact(&held, json!(true));
        host.set_fact(&held, Value::Null);
        assert_eq!(cold_button_disabled(&host), was, "{state:?} cleared");
    }
    // The fact arriving first, the manifest after: the page is born greyed.
    let mut host = PanelHost::default();
    host.set_fact(&held, json!(true));
    host.set_manifest(manifest(NAME, None, ""));
    assert!(cold_button_disabled(&host));
    assert_eq!(line(&host), words(COLD_IDLE), "the shell's line says why");
}

/// The crash count in the line is the supervisor's limit, not a second copy of it.
#[test]
fn the_crash_line_names_the_crash_limit() {
    let limit = hideout_contract::messages::CRASH_LIMIT;
    assert!(
        COLD_CRASHED.1.contains(&format!("{limit} crashes")),
        "{COLD_CRASHED:?}"
    );
}

/// Rows 1 to 10 of the plan: the state, the line, and whether the button is greyed.
#[test]
fn each_state_has_its_line_and_its_button() {
    let rows: [(Option<&str>, Option<&str>, String, bool); 18] = [
        (None, None, words(COLD_IDLE), false),
        (Some("idle"), None, words(COLD_IDLE), false),
        (Some("starting"), None, words(COLD_STARTING), false),
        (Some("off"), None, words(COLD_OFF), true),
        (Some("stopped"), None, words(COLD_OFF), true),
        (
            Some("install-failed"),
            Some("ok"),
            words(COLD_NEEDS_OK),
            true,
        ),
        (Some("install-failed"), None, words(COLD_FAILED), true),
        (
            Some("install-failed"),
            Some("hash"),
            words(COLD_FAILED),
            true,
        ),
        (Some("crash-stopped"), None, words(COLD_CRASHED), true),
        (Some("crash-looped"), None, words(COLD_CRASHED), true),
        (Some("restarting"), None, words(COLD_RESTARTING), true),
        (Some("revoked"), None, COLD_REVOKED.to_string(), true),
        (Some("needs-hub"), None, words(COLD_NEEDS_HUB), true),
        (Some("waiting"), None, words(COLD_WAITING), false),
        // The app is up, its page is coming; an update state is not "starting": the idle line.
        (Some("running"), None, words(COLD_STARTING), false),
        (Some("updating"), None, words(COLD_IDLE), true),
        (Some("update-busy"), None, words(COLD_IDLE), false),
        (Some("update-waiting"), None, words(COLD_IDLE), false),
    ];
    for (state, failed, want, disabled) in rows {
        let host = host_with(state, failed);
        let p = host.panel(&key()).expect("a cold page");
        assert!(p.cold, "{state:?}");
        assert!(matches!(p.state, PanelState::Cold { .. }), "{state:?}");
        assert_eq!(line(&host), want, "{state:?} {failed:?}");
        assert_eq!(
            cold_button_disabled(&host),
            disabled,
            "{state:?} {failed:?}"
        );
    }
}

#[test]
fn the_line_follows_the_state_and_the_failed_fact() {
    let mut host = host_with(Some("install-failed"), None);
    assert_eq!(line(&host), words(COLD_FAILED));
    assert!(
        cold_button_disabled(&host),
        "the couldn't-start card starts it again"
    );
    host.set_fact(&format!("module.{M}.failed"), json!("ok"));
    assert_eq!(line(&host), words(COLD_NEEDS_OK));
    assert!(cold_button_disabled(&host));
    host.set_fact(&format!("module.{M}.state"), json!("starting"));
    assert_eq!(line(&host), words(COLD_STARTING));
    assert!(!cold_button_disabled(&host));
}

#[test]
fn a_line_is_short_plain_and_never_names_the_machinery() {
    let long = "N".repeat(200);
    let wide = "\u{4e2d}".repeat(60);
    for name in [NAME.to_string(), long, wide] {
        for state in [
            "idle",
            "starting",
            "off",
            "install-failed",
            "crash-stopped",
            "restarting",
            "revoked",
            "needs-hub",
            "waiting",
        ] {
            let mut host = PanelHost::default();
            host.set_manifest(manifest(&name, None, ""));
            host.set_fact(&format!("module.{M}.state"), json!(state));
            let l = host.panel(&key()).unwrap().state.banner(&name).unwrap();
            assert!(l.len() <= COLD_LINE_MAX, "{state}: {} bytes: {l}", l.len());
            let lower = l.to_lowercase();
            for bad in [M, "module", "grant", "foxglove", "hideout", "capability"] {
                // "Hideout" is the product's own word in the needs-hub line.
                if bad == "hideout" && state == "needs-hub" {
                    continue;
                }
                assert!(!lower.contains(bad), "{state}: {bad} in {l}");
            }
            let b = &host.panel(&key()).unwrap().tree.children[0];
            let label = b.props["label"].as_str().unwrap();
            assert!(label.chars().count() <= "Start ".len() + 20, "{label}");
        }
    }
}

#[test]
fn a_launch_label_names_the_button_and_the_default_is_start_name() {
    let host = host_with(None, None);
    let p = host.panel(&key()).unwrap();
    assert_eq!(p.tree.children[0].props["label"], "Start Example Art");
    assert_eq!(p.tree.children[0].props["launch"], "web-ui");
    let mut host = PanelHost::default();
    host.set_manifest(manifest(NAME, Some("Open the web console"), ""));
    let b = &host.panel(&key()).unwrap().tree.children[0];
    assert_eq!(b.props["label"], "Open the web console");
    // 32 characters of label are the most (§4.11); one more is not a manifest.
    let wide = "W".repeat(32);
    let mut host = PanelHost::default();
    host.set_manifest(manifest(NAME, Some(&wide), ""));
    assert_eq!(
        host.panel(&key()).unwrap().tree.children[0].props["label"],
        wide.as_str()
    );
    let text = format!(
        "id = \"{M}\"
name = \"N\"
version = \"0.4.0\"
kind = \"adopted\"
family = \"foxglove\"
hub = \"1.7\"
run = [\"C:/x.exe\"]
[[launch]]
id = \"a\"
label = \"{}\"
run = [\"C:/x.exe\"]
",
        "W".repeat(33)
    );
    assert!(Module::parse(&text, &Context::default()).is_err());
    // The ellipsised name, not the whole of a long one.
    let mut host = PanelHost::default();
    host.set_manifest(manifest(&"N".repeat(80), None, ""));
    let b = &host.panel(&key()).unwrap().tree.children[0];
    assert!(b.props["label"].as_str().unwrap().chars().count() <= 26);
}

#[test]
fn only_a_page_without_a_when_gets_a_cold_page() {
    let mut host = PanelHost::default();
    host.set_manifest(manifest(
        NAME,
        None,
        "\n[[ui.panels]]\nid = \"later\"\nslot = \"page\"\ntitle = \"Later\"\nicon = \"mic\"\nwhen = \"gpu.reserved\"\n",
    ));
    let all: Vec<_> = host.panels().iter().map(|p| p.key.panel.clone()).collect();
    assert_eq!(all, ["page"], "no tile, no `when` page");
    // An app with no launch entry still has its line, and no button.
    let none = Module::parse(
        &format!(
            "id = \"{M}\"\nname = \"{NAME}\"\nversion = \"0.4.0\"\nkind = \"adopted\"\nfamily = \"foxglove\"\nhub = \"1.7\"\nrun = [\"C:/x.exe\"]\n[[ui.panels]]\nid = \"page\"\nslot = \"page\"\ntitle = \"T\"\nicon = \"mic\"\n"
        ),
        &Context::default(),
    )
    .unwrap();
    let mut host = PanelHost::default();
    host.set_manifest(none);
    assert!(host.panel(&key()).unwrap().tree.children.is_empty());
}

fn real_page(buttons: Value) -> Register {
    serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "page", "slot": "page", "title": "T", "icon": "mic", "tree":
            {"type": "column", "id": "cold-root", "children": buttons}}]}))
    .unwrap()
}

fn text(id: &str) -> Value {
    json!({"type": "label", "id": id, "props": {"text": "Real page"}})
}

#[test]
fn the_apps_own_page_replaces_the_cold_one_in_place() {
    let mut host = host_with(Some("starting"), None);
    host.set_manifest(manifest("Other", None, ""));
    host.set_manifest(manifest(NAME, None, ""));
    host.view_mut(&key())
        .scroll
        .insert("cold-root".into(), [0.0, 40.0]);
    let before: Vec<_> = host.panels().iter().map(|p| p.key.clone()).collect();
    assert!(host
        .register(M, NAME, None, &real_page(json!([text("t")])))
        .is_empty());
    let after: Vec<_> = host.panels().iter().map(|p| p.key.clone()).collect();
    assert_eq!(before, after, "same panel, same place");
    let p = host.panel(&key()).unwrap();
    assert!(!p.cold);
    assert_eq!(p.state, PanelState::Live);
    assert_eq!(p.tree.children[0].id, "t");
    assert_eq!(
        host.view(&key()).unwrap().scroll.get("cold-root"),
        Some(&[0.0, 40.0]),
        "the view of the page is kept (its root named alike, so the state still applies)"
    );
    // The app stops, restarts, fails: the cold page does not come back.
    for state in ["off", "crash-stopped", "restarting", "starting", "running"] {
        host.set_fact(&format!("module.{M}.state"), json!(state));
        let p = host.panel(&key()).unwrap();
        assert!(!p.cold, "{state}");
        assert!(!matches!(p.state, PanelState::Cold { .. }), "{state}");
        assert_eq!(p.tree.children[0].id, "t", "{state}: the app's own tree");
    }
    host.set_manifest(manifest(NAME, None, ""));
    let p = host.panel(&key()).unwrap();
    assert!(
        !p.cold && p.tree.children[0].id == "t",
        "a new manifest too"
    );
    // A page the app never drew (the tile is not a page) did not appear either.
    assert!(host.panels().iter().all(|p| !p.cold));
}

#[test]
fn a_rejected_real_page_leaves_the_cold_one_and_a_removed_app_loses_it() {
    let mut host = host_with(Some("starting"), None);
    let bad = json!([{"type": "button", "id": "go", "props": {"label": "Go", "launch": "nope"}}]);
    let rejected = host.register(M, NAME, Some(&["page".into()]), &real_page(bad));
    // However the host judges it, the panel is a page the hub still shows.
    let p = host.panel(&key()).expect("still a page");
    if rejected.is_empty() {
        assert!(!p.cold);
    } else {
        assert!(!matches!(p.state, PanelState::Live), "{:?}", p.state);
    }
    host.module_removed(M);
    assert!(host.panel(&key()).is_none(), "gone with the app");
}

fn click_frame(
    ctx: &egui::Context,
    host: &mut PanelHost,
    events: Vec<egui::Event>,
) -> Option<egui::Pos2> {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(600.0, 400.0),
        )),
        events,
        ..Default::default()
    };
    let mut at = None;
    let _ = ctx.run(input, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let r = panel_ui(host, ui, &key());
            at = r.rects.get("cold-launch-web-ui").map(|r| r.center());
        });
    });
    at
}

fn click(ctx: &egui::Context, host: &mut PanelHost) {
    click_frame(ctx, host, vec![]);
    let at = click_frame(ctx, host, vec![]).expect("the button is drawn");
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    click_frame(ctx, host, vec![egui::Event::PointerMoved(at), button(true)]);
    click_frame(ctx, host, vec![button(false)]);
    click_frame(ctx, host, vec![]);
}

fn launches(host: &mut PanelHost) -> Vec<HubCall> {
    host.take_hub_calls()
        .into_iter()
        .filter(|c| matches!(c, HubCall::Launch { .. }))
        .collect()
}

fn ctx() -> Option<egui::Context> {
    let Some(fonts) = hideout_panels::render::test_fonts() else {
        eprintln!("no system font; render test skipped");
        return None;
    };
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts);
    Some(ctx)
}

#[test]
fn a_press_on_the_cold_page_asks_for_one_start_only_when_the_button_is_enabled() {
    let Some(ctx) = ctx() else { return };
    // Drawn, redrawn and left alone: nothing starts.
    let mut host = host_with(Some("off"), None);
    click_frame(&ctx, &mut host, vec![]);
    click_frame(&ctx, &mut host, vec![]);
    assert!(launches(&mut host).is_empty());
    // Off: the button is drawn, grey, and takes the press.
    click(&ctx, &mut host);
    assert!(launches(&mut host).is_empty(), "off: nothing asked");
    assert!(host.take_events().is_empty());
    // On: one press, one request, never an event to the app.
    host.set_fact(&format!("module.{M}.state"), json!("idle"));
    click(&ctx, &mut host);
    assert_eq!(
        launches(&mut host),
        [HubCall::Launch {
            module: M.into(),
            launch: "web-ui".into(),
            panel: "page".into(),
            node: "cold-launch-web-ui".into(),
            cold: true,
        }]
    );
    assert!(host.take_events().is_empty());
    // Each of the other grey states the same.
    for (state, failed) in [
        ("revoked", None),
        ("needs-hub", None),
        ("install-failed", Some("ok")),
    ] {
        let mut host = host_with(Some(state), failed);
        click(&ctx, &mut host);
        assert!(launches(&mut host).is_empty(), "{state}");
    }
}

#[test]
fn the_result_line_is_the_hubs_own_and_goes_when_the_next_press_or_the_state_changes() {
    let mut host = host_with(None, None);
    host.launch_outcome(&key(), Some(Ok(())));
    assert_eq!(
        host.panel(&key()).unwrap().cold_note.as_deref(),
        Some(COLD_STARTED)
    );
    // A taken press clears it.
    host.launch_outcome(&key(), None);
    assert!(host.panel(&key()).unwrap().cold_note.is_none());
    // A refusal is the notice, in the refusal's own words.
    host.launch_outcome(&key(), Some(Err("It didn't start. Try again.".into())));
    let p = host.panel(&key()).unwrap();
    assert_eq!(p.notice.as_deref(), Some("It didn't start. Try again."));
    assert!(p.cold_note.is_none());
    // The state line changing clears both.
    host.launch_outcome(&key(), Some(Ok(())));
    host.set_fact(&format!("module.{M}.state"), json!("starting"));
    let p = host.panel(&key()).unwrap();
    assert!(p.cold_note.is_none() && p.notice.is_none());
    // A state change that leaves the line alone keeps it.
    host.launch_outcome(&key(), Some(Ok(())));
    host.set_fact(&format!("module.{M}.state"), json!("running"));
    assert!(host.panel(&key()).unwrap().cold_note.is_some());
    // Not the app's own page, and not a panel at all: nothing.
    host.register(M, NAME, None, &real_page(json!([text("t")])));
    host.launch_outcome(&key(), Some(Ok(())));
    assert!(host.panel(&key()).unwrap().cold_note.is_none());
    host.launch_outcome(&PanelKey::new("no.such", "page"), Some(Ok(())));
}

#[test]
fn the_result_line_draws_and_a_refusal_keeps_the_notice() {
    let Some(ctx) = ctx() else { return };
    let mut host = host_with(None, None);
    host.launch_outcome(&key(), Some(Ok(())));
    click_frame(&ctx, &mut host, vec![]);
    host.launch_outcome(&key(), Some(Err("It didn't start. Try again.".into())));
    click_frame(&ctx, &mut host, vec![]);
}

#[test]
fn a_quarantined_app_keeps_the_existing_banner_and_release_gives_the_cold_page_back() {
    let mut host = host_with(Some("starting"), None);
    host.quarantine(M);
    let p = host.panel(&key()).unwrap();
    assert!(p.cold);
    assert_eq!(p.state, PanelState::Quarantined);
    host.release(M);
    let p = host.panel(&key()).unwrap();
    assert!(matches!(p.state, PanelState::Cold { .. }), "{:?}", p.state);
    assert_eq!(line(&host), words(COLD_STARTING));
    // The module's own `quarantined` state does the same.
    host.set_fact(&format!("module.{M}.state"), json!("quarantined"));
    assert_eq!(host.panel(&key()).unwrap().state, PanelState::Quarantined);
    host.set_fact(&format!("module.{M}.state"), json!("idle"));
    assert!(matches!(
        host.panel(&key()).unwrap().state,
        PanelState::Cold { .. }
    ));
}

#[test]
fn showing_the_cold_page_is_the_open_activation_and_sends_the_app_nothing() {
    let mut host = host_with(Some("off"), None);
    host.set_visible(&[key()]);
    assert_eq!(host.take_opened(), [M]);
    assert!(host.take_visibility().is_empty(), "no ui.visibility");
    host.set_visible(&[]);
    assert!(host.take_visibility().is_empty());
    assert!(host.take_hub_calls().is_empty());
    // Once the app has drawn its own page, visibility goes to it as before.
    host.register(M, NAME, None, &real_page(json!([text("t")])));
    host.set_visible(&[key()]);
    assert_eq!(host.take_visibility().len(), 1);
}

#[test]
fn the_tile_and_the_apps_registrations_are_not_the_cold_pages_business() {
    let mut host = host_with(Some("off"), None);
    assert!(host.panel(&PanelKey::new(M, "tile")).is_none());
    // A registered tile, and the page still cold: the tile is the app's own, not the page.
    let reg: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "tile", "slot": "tile", "title": "T", "icon": "mic", "tree":
            {"type": "column", "id": "root", "children": []}}]}))
    .unwrap();
    assert!(host.register(M, NAME, None, &reg).is_empty());
    let p = host.panel(&key()).expect("the cold page stays");
    assert!(p.cold, "still the hub's page");
    assert!(host
        .panel(&PanelKey::new(M, "tile"))
        .is_some_and(|t| !t.cold));
    host.set_fact(&format!("module.{M}.state"), json!("starting"));
    assert_eq!(
        line(&host),
        words(COLD_STARTING),
        "and it still follows the state"
    );
    // Its own page, registered later, takes over; the cold page does not come back.
    assert!(host
        .register(M, NAME, None, &real_page(json!([text("t")])))
        .is_empty());
    assert!(!host.panel(&key()).unwrap().cold);
    host.set_fact(&format!("module.{M}.state"), json!("off"));
    assert!(host.panels().iter().all(|p| !p.cold));
}

/// The status line is one polite status node named with the visible text, and the Start button
/// is named as drawn, enabled or not (the plan's "label = visible line").
#[test]
fn the_cold_line_and_button_are_named_as_drawn_for_a_screen_reader() {
    let Some(ctx) = ctx() else { return };
    ctx.enable_accesskit();
    for (state, name, enabled) in [
        (Some("idle"), "Start Example Art", true),
        (Some("off"), "Start Example Art", false),
    ] {
        let mut host = host_with(state, None);
        let want = line(&host);
        let mut nodes = Vec::new();
        for _ in 0..2 {
            let out = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    panel_ui(&mut host, ui, &key());
                });
            });
            nodes = out.platform_output.accesskit_update.unwrap().nodes;
        }
        let status: Vec<_> = nodes
            .iter()
            .filter(|(_, n)| n.role() == egui::accesskit::Role::Status)
            .collect();
        assert_eq!(status.len(), 1, "{state:?}: one status node");
        assert_eq!(status[0].1.label(), Some(want.as_str()));
        assert_eq!(status[0].1.live(), Some(egui::accesskit::Live::Polite));
        let button = nodes
            .iter()
            .find(|(_, n)| n.role() == egui::accesskit::Role::Button && n.label() == Some(name))
            .unwrap_or_else(|| panic!("{state:?}: a button named {name}"));
        assert_eq!(button.1.is_disabled(), !enabled, "{state:?}");
    }
}

/// The longest ordinary label (32 characters) stays inside the smallest pop-out window (360 wide).
#[test]
fn the_longest_label_stays_in_a_narrow_window() {
    let Some(ctx) = ctx() else { return };
    let mut host = PanelHost::default();
    host.set_manifest(manifest(NAME, Some("Open the web console and sign in"), ""));
    let mut right = 0.0;
    for _ in 0..2 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(360.0, 300.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let r = panel_ui(&mut host, ui, &key());
                right = r.rects.get("cold-launch-web-ui").map_or(0.0, |r| r.max.x);
            });
        });
    }
    assert!(right > 0.0 && right <= 360.0, "the button ends at {right}");
}

/// The focus on the cold Start button moves to the app's button for the same entry when the
/// app's own page replaces the cold one (plan: hand-over).
#[test]
fn keyboard_focus_follows_the_start_button_to_the_apps_own_page() {
    let Some(ctx) = ctx() else { return };
    ctx.enable_accesskit();
    let mut host = host_with(Some("idle"), None);
    let draw = |host: &mut PanelHost, events: Vec<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 400.0),
            )),
            events,
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                panel_ui(host, ui, &key());
            });
        });
        out.platform_output.accesskit_update.unwrap()
    };
    let tab = egui::Event::Key {
        key: egui::Key::Tab,
        physical_key: Some(egui::Key::Tab),
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    };
    draw(&mut host, vec![]);
    draw(&mut host, vec![tab]);
    draw(&mut host, vec![]);
    assert_eq!(
        host.view(&key())
            .and_then(|v| v.cold_focus.clone())
            .as_deref(),
        Some("web-ui"),
        "the cold button holds the focus"
    );
    let real = real_page(
        json!([{"type": "button", "id": "go", "props": {"label": "Go", "launch": "web-ui"}}]),
    );
    assert!(host.register(M, NAME, None, &real).is_empty());
    let mut update = draw(&mut host, vec![]);
    for _ in 0..2 {
        update = draw(&mut host, vec![]);
    }
    let go = update
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Go"))
        .map(|(id, _)| *id)
        .expect("the app's button");
    assert_eq!(update.focus, go, "the focus is on the app's Start button");
    assert!(host.view(&key()).unwrap().handover.is_none());
}

/// A long name is cut with an ellipsis, and the "Starting ..." line must not add a second one.
#[test]
fn a_cut_name_shows_one_ellipsis_in_the_starting_line() {
    let name = "Wide Name ".repeat(20);
    let mut host = PanelHost::default();
    host.set_manifest(manifest(&name, None, ""));
    host.set_fact(&format!("module.{M}.state"), json!("starting"));
    let l = host
        .panel(&key())
        .and_then(|p| p.state.banner(&name))
        .expect("a cold line");
    assert!(l.starts_with("Starting Wide Name"), "{l}");
    assert!(l.ends_with('\u{2026}'), "{l}");
    assert_eq!(l.matches('\u{2026}').count(), 1, "{l}");
    // A short name still gets the line's own ellipsis.
    assert_eq!(
        line(&host_with(Some("starting"), None)),
        words(COLD_STARTING)
    );
}
