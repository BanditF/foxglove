//! A `launch` button (§4.11, §5.2): only the user's own press of an enabled button on an app's
//! `page` panel asks the hub to start something. Window-free.
use hideout_contract::panel::{register_known, Register, LIMITS};
use hideout_panels::{panel_ui, HubCall, PanelHost, PanelKey};
use serde_json::{json, Value};

const M: &str = "an.app";

fn params(slot: &str, button: Value) -> Register {
    serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": slot, "slot": slot, "title": "T", "icon": "mic", "tree":
            {"type": "column", "id": "root", "children": [
                {"type": "button", "id": "go", "props": button}]}}]}))
    .unwrap()
}

fn ids(of: &[&str]) -> Vec<String> {
    of.iter().map(|s| s.to_string()).collect()
}

fn refusals(slot: &str, button: Value, launches: &[&str]) -> Vec<String> {
    let (_, rejected) = register_known(
        &params(slot, button),
        None,
        Some(&ids(&["toggle"])),
        Some(&ids(launches)),
        &LIMITS,
    );
    rejected.into_iter().map(|r| format!("{r:?}")).collect()
}

#[test]
fn a_launch_button_is_for_the_page_names_a_declared_entry_and_does_one_thing() {
    let button = json!({"label": "Start", "launch": "web-ui"});
    assert!(refusals("page", button.clone(), &["web-ui"]).is_empty());
    let tile = refusals("tile", button.clone(), &["web-ui"]);
    assert!(tile.len() == 1 && tile[0].contains("ui.prop"), "{tile:?}");
    let unknown = refusals("page", button, &["other"]);
    assert!(
        unknown.len() == 1 && unknown[0].contains("ui.launch"),
        "{unknown:?}"
    );
    for second in [("action", "toggle"), ("opens", "page")] {
        let mut both = json!({"label": "Start", "launch": "web-ui"});
        both[second.0] = json!(second.1);
        assert_eq!(refusals("page", both, &["web-ui"]).len(), 1, "{second:?}");
    }
}

fn key() -> PanelKey {
    PanelKey::new(M, "page")
}

fn register(host: &mut PanelHost, button: Value) {
    let rejected = host.register(M, "An app", None, &params("page", button));
    assert!(rejected.is_empty(), "{rejected:?}");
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
            let r = panel_ui(host, ui, &key());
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

fn launches(host: &mut PanelHost) -> Vec<HubCall> {
    host.take_hub_calls()
        .into_iter()
        .filter(|c| matches!(c, HubCall::Launch { .. }))
        .collect()
}

#[test]
fn only_a_press_of_the_enabled_button_asks_for_a_start() {
    let Some(fonts) = hideout_panels::render::test_fonts() else {
        eprintln!("no system font; render test skipped");
        return;
    };
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts);
    let mut host = PanelHost::default();
    let button = json!({"label": "Start", "launch": "web-ui"});
    // Registering, drawing, registering again and drawing again start nothing.
    register(&mut host, button.clone());
    frame(&ctx, &mut host, vec![]);
    let at = frame(&ctx, &mut host, vec![]);
    register(&mut host, button.clone());
    frame(&ctx, &mut host, vec![]);
    frame(&ctx, &mut host, vec![]);
    assert!(launches(&mut host).is_empty());
    // One press, one request, and no `ui.event` to the app.
    click(&ctx, &mut host, at);
    frame(&ctx, &mut host, vec![]);
    assert_eq!(
        launches(&mut host),
        [HubCall::Launch {
            module: M.into(),
            launch: "web-ui".into(),
            panel: "page".into(),
            node: "go".into(),
            cold: false,
        }]
    );
    assert!(host.take_events().is_empty());
    // A disabled button, and a page whose app has stopped, take no press.
    register(
        &mut host,
        json!({"label": "Start", "launch": "web-ui", "disabled": true}),
    );
    frame(&ctx, &mut host, vec![]);
    click(&ctx, &mut host, at);
    assert!(launches(&mut host).is_empty());
    register(&mut host, button);
    frame(&ctx, &mut host, vec![]);
    host.module_gone(M, "stopped");
    frame(&ctx, &mut host, vec![]);
    click(&ctx, &mut host, at);
    assert!(launches(&mut host).is_empty());
}
