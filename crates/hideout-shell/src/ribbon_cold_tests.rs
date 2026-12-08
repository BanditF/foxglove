// SPDX-License-Identifier: MIT
//! An app's ribbon items before it runs (#1743): the pages its file declares are on the ribbon
//! from Hideout's start unless the app is turned off; a press opens the hub-made page, which
//! is the `open` activation that starts the app; the page says it is starting, and a failed
//! start says what happened and what to do next. Window-free, through the real frame code.

use super::*;
use eframe::egui::{epaint, RawInput};
use serde_json::json;

/// Thicket's id; its file is the vendored vector (the AI page and the Workbench).
const AI: &str = "thicket";

fn temp_dir(name: &str) -> std::path::PathBuf {
    let d =
        crate::scratch::temp_dir().join(format!("hideout-ribbon-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn ctx() -> egui::Context {
    let ctx = egui::Context::default();
    if let Some(f) = hideout_panels::render::test_fonts() {
        ctx.set_fonts(f);
    }
    set_theme(&ctx, ThemeChoice::Dark);
    ctx.enable_accesskit();
    ctx
}

fn frames(ctx: &egui::Context, hub: &mut Hub) -> egui::FullOutput {
    let input = || RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1100.0, 700.0),
        )),
        ..Default::default()
    };
    for _ in 0..2 {
        let _ = ctx.run(input(), |c| hub.frame(c));
    }
    ctx.run(input(), |c| hub.frame(c))
}

fn drawn(out: &egui::FullOutput) -> Vec<String> {
    fn walk(s: &epaint::Shape, v: &mut Vec<String>) {
        match s {
            epaint::Shape::Text(t) => v.push(t.galley.text().to_string()),
            epaint::Shape::Vec(all) => all.iter().for_each(|s| walk(s, v)),
            _ => {}
        }
    }
    let mut v = Vec::new();
    for c in &out.shapes {
        walk(&c.shape, &mut v);
    }
    v
}

fn labels(out: &egui::FullOutput) -> Vec<String> {
    out.platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .filter_map(|(_, n)| n.label().map(|l| l.to_string()))
        .collect()
}

/// A Hideout just started: Thicket added from its file, not running (`state`), nothing of it
/// registered, on its own Home page.
fn hub(dir: &std::path::Path, state: &str) -> Hub {
    let shared = Arc::new(Shared {
        paths: HubPaths::in_folder(dir),
        prefs: Mutex::new(Prefs::default()),
        writer: Default::default(),
        paused: AtomicBool::new(false),
        hidden: AtomicBool::new(false),
        flyout_click: Mutex::new(None),
        flyout_dismiss: AtomicBool::new(false),
        start_normally: None,
        run_on_its_own: None,
        quit: QuitAsk::default(),
        tabs_unsaved: Default::default(),
    });
    let mut hub = Hub::new(shared, Vec::new(), None, None);
    let manifest = hideout_contract::module::Module::parse(
        include_str!("../../hideout-panels/tests/vectors/vulpes.module.toml"),
        &Default::default(),
    )
    .expect("Thicket's file parses");
    hub.panels.set_manifest(manifest);
    set_state(&mut hub, state);
    hub
}

fn set_state(hub: &mut Hub, state: &str) {
    hub.panels
        .set_fact(&format!("module.{AI}.state"), json!(state));
}

fn on_ribbon(hub: &Hub) -> Vec<TabId> {
    let (top, _) = hub.rail_entries();
    top.iter()
        .map(|e| e.target.clone())
        .filter(|t| *t == TabId::panel(AI, "page") || *t == TabId::panel(AI, "workbench"))
        .collect()
}

#[test]
fn the_workbench_item_is_on_the_ribbon_while_the_app_is_stopped() {
    let ctx = ctx();
    let dir = temp_dir("present");
    let mut hub = hub(&dir, "idle");
    assert_eq!(
        on_ribbon(&hub),
        [TabId::panel(AI, "page"), TabId::panel(AI, "workbench")]
    );
    let out = frames(&ctx, &mut hub);
    // Its accessible name starts with the page's visible title.
    assert!(
        labels(&out).iter().any(|l| l.starts_with("Workbench")),
        "{:?}",
        labels(&out)
    );
    // Nothing started it: no page came on screen.
    assert!(hub.panels.take_opened().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_press_starts_the_app_and_the_page_says_so_until_it_registers() {
    let ctx = ctx();
    let dir = temp_dir("press");
    let mut hub = hub(&dir, "idle");
    // The ribbon's press: the Workbench page comes on screen, which is the `open` activation
    // (§4.6) the router turns into a start, through the supervisor's Allow and program checks.
    hub.open(TabId::panel(AI, "workbench"));
    let _ = frames(&ctx, &mut hub);
    assert_eq!(hub.panels.take_opened(), [AI]);
    set_state(&mut hub, "starting");
    let t = drawn(&frames(&ctx, &mut hub));
    assert!(t.iter().any(|s| s == "Starting AI\u{2026}"), "{t:?}");
    // Thicket registers its page: the same tab shows it, no second press.
    let params = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "workbench", "slot": "page", "title": "Workbench", "icon": "chat",
         "tree": {"type": "column", "id": "root", "children": [
            {"type": "label", "id": "l", "props": {"text": "Thicket's own Workbench."}}]}}]}))
    .unwrap();
    hub.panels.register(AI, "AI", None, &params);
    set_state(&mut hub, "running");
    let t = drawn(&frames(&ctx, &mut hub));
    assert!(t.iter().any(|s| s == "Thicket's own Workbench."), "{t:?}");
    assert_eq!(hub.tabs.active_id(), Some(&TabId::panel(AI, "workbench")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_failed_start_says_what_happened_and_what_to_do_next() {
    let ctx = ctx();
    let dir = temp_dir("failed");
    let mut hub = hub(&dir, "idle");
    hub.open(TabId::panel(AI, "workbench"));
    let _ = frames(&ctx, &mut hub);
    hub.panels.set_fact(
        &format!("module.{AI}.reason"),
        json!("The program isn't the one you allowed."),
    );
    hub.panels
        .set_fact(&format!("module.{AI}.failed"), json!("launch"));
    set_state(&mut hub, "install-failed");
    let out = frames(&ctx, &mut hub);
    let t = drawn(&out);
    assert!(t.iter().any(|s| s.contains("Couldn't start AI")), "{t:?}");
    assert!(
        t.iter()
            .any(|s| s == "The program isn't the one you allowed."),
        "{t:?}"
    );
    assert!(t.iter().any(|s| s == "Try again"), "{t:?}");
    // The item stays, so the user can come back to it.
    assert!(on_ribbon(&hub).contains(&TabId::panel(AI, "workbench")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn only_an_app_turned_off_loses_the_item() {
    let dir = temp_dir("off");
    let mut hub = hub(&dir, "off");
    assert!(on_ribbon(&hub).is_empty(), "off");
    // Off, the choice not saved yet: state `off` and the `off` fact.
    hub.panels.set_fact(
        &format!("module.{AI}.off"),
        json!(hideout_supervisor::words::OffUnsaved::Unsaved.id()),
    );
    assert!(on_ribbon(&hub).is_empty(), "off, not saved yet");
    hub.panels
        .set_fact(&format!("module.{AI}.off"), serde_json::Value::Null);
    // Waiting for the user's OK (a rebuild changed the program): the greyed item stays, its
    // page says what to do.
    hub.panels
        .set_fact(&format!("module.{AI}.failed"), json!("ok"));
    set_state(&mut hub, "install-failed");
    assert_eq!(on_ribbon(&hub).len(), 2, "waits for the user's OK");
    let line = hub
        .panels
        .panel(&hideout_panels::PanelKey::new(AI, "workbench"))
        .and_then(|p| p.state.banner("AI"));
    assert_eq!(
        line.as_deref(),
        Some("AI needs your OK. Review it in the Apps page.")
    );
    hub.panels
        .set_fact(&format!("module.{AI}.failed"), serde_json::Value::Null);
    set_state(&mut hub, "idle");
    assert_eq!(on_ribbon(&hub).len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The rail item's rectangle, by its accessible name's start.
fn item_rect(out: &egui::FullOutput, name: &str) -> egui::Rect {
    let update = out.platform_output.accesskit_update.as_ref().unwrap();
    let b = update
        .nodes
        .iter()
        .find(|(_, n)| {
            n.role() == egui::accesskit::Role::Tab && n.label().is_some_and(|l| l.starts_with(name))
        })
        .and_then(|(_, n)| n.bounds())
        .unwrap_or_else(|| panic!("no {name} item"));
    egui::Rect::from_min_max(
        egui::pos2(b.x0 as f32, b.y0 as f32),
        egui::pos2(b.x1 as f32, b.y1 as f32),
    )
}

#[test]
fn a_click_on_the_item_opens_its_page_and_starts_the_app() {
    let ctx = ctx();
    let dir = temp_dir("click");
    let mut hub = hub(&dir, "idle");
    let at = item_rect(&frames(&ctx, &mut hub), "Workbench").center();
    let input = |events| RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1100.0, 700.0),
        )),
        events,
        ..Default::default()
    };
    let press = |down| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed: down,
        modifiers: egui::Modifiers::NONE,
    };
    let _ = ctx.run(input(vec![egui::Event::PointerMoved(at)]), |c| hub.frame(c));
    let _ = ctx.run(input(vec![press(true)]), |c| hub.frame(c));
    let _ = ctx.run(input(vec![press(false)]), |c| hub.frame(c));
    let _ = frames(&ctx, &mut hub);
    assert_eq!(hub.tabs.active_id(), Some(&TabId::panel(AI, "workbench")));
    assert_eq!(hub.panels.take_opened(), [AI], "the open activation");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Thicket's own Workbench page, as it registers it.
fn register_workbench(hub: &mut Hub) {
    let params = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "workbench", "slot": "page", "title": "Workbench", "icon": "chat",
         "tree": {"type": "column", "id": "root", "children": [
            {"type": "label", "id": "l", "props": {"text": "Thicket's own Workbench."}}]}}]}))
    .unwrap();
    hub.panels.register(AI, "AI", None, &params);
}

/// The label of the node AccessKit says has the focus.
fn focused_label(out: &egui::FullOutput) -> Option<String> {
    let u = out.platform_output.accesskit_update.as_ref()?;
    u.nodes
        .iter()
        .find(|(id, _)| *id == u.focus)
        .and_then(|(_, n)| n.label().map(str::to_string))
}

#[test]
fn from_the_keyboard_focus_stays_on_the_item_through_the_swap() {
    let ctx = ctx();
    let dir = temp_dir("keys");
    let mut hub = hub(&dir, "idle");
    let input = |events| RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1100.0, 700.0),
        )),
        events,
        ..Default::default()
    };
    let key = |k| egui::Event::Key {
        key: k,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let _ = frames(&ctx, &mut hub);
    // Tab along until the Workbench item has the focus, then Enter.
    let mut on_item = false;
    for _ in 0..40 {
        let out = ctx.run(input(vec![key(egui::Key::Tab)]), |c| hub.frame(c));
        if focused_label(&out).is_some_and(|l| l.starts_with("Workbench")) {
            on_item = true;
            break;
        }
    }
    assert!(on_item, "Tab reaches the Workbench item");
    // The item's own focus id (AccessKit just named it as focused).
    let focus = ctx.memory(|m| m.focused());
    assert!(focus.is_some());
    let _ = ctx.run(input(vec![key(egui::Key::Enter)]), |c| hub.frame(c));
    let _ = frames(&ctx, &mut hub);
    assert_eq!(hub.tabs.active_id(), Some(&TabId::panel(AI, "workbench")));
    assert_eq!(hub.panels.take_opened(), [AI], "the open activation");
    // Thicket registers its page: it replaces the cold one in place, focus is not dropped.
    register_workbench(&mut hub);
    set_state(&mut hub, "running");
    let out = frames(&ctx, &mut hub);
    assert!(drawn(&out).iter().any(|s| s == "Thicket's own Workbench."));
    assert_eq!(
        ctx.memory(|m| m.focused()),
        focus,
        "focus stays where it was"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
