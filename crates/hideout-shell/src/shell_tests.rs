// SPDX-License-Identifier: MIT
//! Window-free tests of the hub window with tabs: visibility emission, keyboard switching and
//! restore through the real frame code, and the headless PNGs for review (`HIDEOUT_REVIEW_DIR`).

use super::*;
use eframe::egui::{epaint, Event, RawInput, TextureId};
use hideout_contract::messages::{Badge, UiBadge, Visibility};
use hideout_panels::feed::{channel, Inbound, Outbound, RouterEnd};
use std::collections::HashMap;
use std::path::PathBuf;

struct FakePage(&'static str, &'static str);

impl Page for FakePage {
    fn id(&self) -> &str {
        self.0
    }
    fn title(&self) -> &str {
        self.1
    }
    /// Each hub page its own glyph (#953 F4): Settings the gear, the others the module icon.
    fn icon(&self) -> &str {
        if self.0 == "settings" {
            "gear"
        } else {
            "module"
        }
    }
    fn ui(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        ui.label(egui::RichText::new(self.1).size(20.0).color(c(t.text)));
        ui.label(egui::RichText::new("A hub page.").color(c(t.text_muted)));
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let d = crate::scratch::temp_dir().join(format!("hideout-shell-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn hub_in(dir: &std::path::Path, feed: Option<Box<dyn PanelFeed>>) -> Hub {
    hub_with_pages(
        dir,
        feed,
        vec![
            Box::new(FakePage("modules", "Modules")),
            Box::new(FakePage("settings", "Settings")),
        ],
    )
}

/// A hub on its first page. A first start opens Home ([`hub_raw`]); these tests were written
/// from the first hub page and count tabs from it, so a first start is put there.
fn hub_with_pages(
    dir: &std::path::Path,
    feed: Option<Box<dyn PanelFeed>>,
    pages: Vec<Box<dyn Page>>,
) -> Hub {
    let first = pages.first().map(|p| TabId::page(p.id()));
    let mut hub = hub_raw(dir, feed, pages);
    if hub.tabs.len() == 1 && hub.tabs.active_id() == Some(&TabId::page(HOME)) {
        if let Some(first) = first {
            hub.tabs = Tabs::default();
            hub.tabs.open(first);
        }
    }
    hub
}

/// The hub as it starts.
fn hub_raw(
    dir: &std::path::Path,
    feed: Option<Box<dyn PanelFeed>>,
    pages: Vec<Box<dyn Page>>,
) -> Hub {
    let paths = HubPaths::in_folder(dir);
    let shared = Arc::new(Shared {
        paths,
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
    Hub::new(shared, pages, feed, None)
}

fn register(module: &str, name: &str, panel: &str, title: &str) -> Inbound {
    let params = serde_json::from_value(serde_json::json!({"instance": "i1", "panels": [
        {"id": panel, "slot": "page", "title": title, "icon": "x",
         "tree": {"type": "column", "id": "root", "children": [
            {"type": "label", "id": "l", "props": {"text": format!("{title} page from {name}.")}}]}}]}))
    .unwrap();
    Inbound::Register {
        call: 1,
        module: module.into(),
        name: name.into(),
        declared: None,
        actions: None,
        params,
    }
}

fn ctx() -> egui::Context {
    let ctx = egui::Context::default();
    if let Some(f) = hideout_panels::render::test_fonts() {
        ctx.set_fonts(f);
    }
    set_theme(&ctx, ThemeChoice::Dark);
    ctx
}

fn input(w: f32, h: f32, events: Vec<Event>) -> RawInput {
    RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(w, h),
        )),
        events,
        ..Default::default()
    }
}

fn key(k: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key: k,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn visibility(router: &RouterEnd) -> Vec<(String, Visibility)> {
    router
        .take()
        .into_iter()
        .filter_map(|o| match o {
            Outbound::Visibility { visibility, .. } => Some((visibility.panel, visibility.state)),
            _ => None,
        })
        .collect()
}

#[test]
fn visibility_follows_switch_close_and_the_tray() {
    let dir = temp_dir("vis");
    let (router, feed) = channel();
    let mut hub = hub_in(&dir, Some(Box::new(feed)));
    let ctx = ctx();
    router.push(register("mod.chat", "Chat", "chat", "Chat"));
    router.push(register("mod.art", "Art", "art", "Art"));
    let _ = ctx.run(input(1100.0, 640.0, vec![]), |c| hub.frame(c));
    let first = visibility(&router);
    assert!(
        first.contains(&("chat".into(), Visibility::Hidden)),
        "{first:?}"
    );
    assert!(first.contains(&("art".into(), Visibility::Hidden)));
    hub.open(TabId::panel("mod.chat", "chat"));
    hub.open(TabId::panel("mod.art", "art"));
    let _ = ctx.run(input(1100.0, 640.0, vec![]), |c| hub.frame(c));
    assert_eq!(visibility(&router), [("art".into(), Visibility::Visible)]);
    // Ctrl+Shift+Tab: back to Chat (strip order: Modules, Chat, Art).
    let ev = vec![key(Key::Tab, Modifiers::COMMAND | Modifiers::SHIFT)];
    let _ = ctx.run(input(1100.0, 640.0, ev), |c| hub.frame(c));
    let v = visibility(&router);
    assert!(v.contains(&("chat".into(), Visibility::Visible)), "{v:?}");
    assert!(v.contains(&("art".into(), Visibility::Hidden)));
    assert_eq!(hub.tabs.active(), Some(1));
    // Ctrl+W closes Chat; Art is to its right and comes up.
    let _ = ctx.run(
        input(1100.0, 640.0, vec![key(Key::W, Modifiers::COMMAND)]),
        |c| hub.frame(c),
    );
    let v = visibility(&router);
    assert!(v.contains(&("chat".into(), Visibility::Closed)), "{v:?}");
    assert!(v.contains(&("art".into(), Visibility::Visible)));
    // Closed to the tray: hidden. Back: visible. No repeats when nothing changed.
    hub.shared.hidden.store(true, Ordering::Release);
    let _ = ctx.run(input(1100.0, 640.0, vec![]), |c| hub.frame(c));
    assert_eq!(visibility(&router), [("art".into(), Visibility::Hidden)]);
    hub.shared.hidden.store(false, Ordering::Release);
    let _ = ctx.run(input(1100.0, 640.0, vec![]), |c| hub.frame(c));
    let _ = ctx.run(input(1100.0, 640.0, vec![]), |c| hub.frame(c));
    assert_eq!(visibility(&router), [("art".into(), Visibility::Visible)]);
    // Ctrl+Shift+T brings Chat back at its old place.
    let ev = vec![key(Key::T, Modifiers::COMMAND | Modifiers::SHIFT)];
    let _ = ctx.run(input(1100.0, 640.0, ev), |c| hub.frame(c));
    assert_eq!(
        hub.tabs.active_id(),
        Some(&TabId::panel("mod.chat", "chat"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_first_start_opens_home() {
    let dir = temp_dir("first-start");
    let hub = hub_raw(&dir, None, vec![Box::new(FakePage("modules", "Modules"))]);
    assert_eq!(hub.tabs.active_id(), Some(&TabId::page(HOME)));
    assert_eq!(hub.tabs.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn order_is_saved_in_the_hub_folder_and_restored() {
    let dir = temp_dir("restore");
    let ctx = ctx();
    {
        let mut hub = hub_in(&dir, None);
        assert_eq!(
            hub.tabs.active_id(),
            Some(&TabId::page("modules")),
            "first start"
        );
        hub.open(TabId::page("settings"));
        hub.panels
            .register("mod.chat", "Chat", None, &params("chat", "Chat"));
        hub.open(TabId::panel("mod.chat", "chat"));
        hub.tabs.move_tab(2, 0);
        hub.tabs.activate(2);
        let _ = ctx.run(input(1100.0, 640.0, vec![]), |c| hub.frame(c));
    }
    assert!(dir.join("tabs.toml").exists());
    let hub = hub_in(&dir, None);
    let ids: Vec<&TabId> = hub.tabs.tabs().iter().map(|t| &t.id).collect();
    assert_eq!(
        ids,
        [
            &TabId::panel("mod.chat", "chat"),
            &TabId::page("modules"),
            &TabId::page("settings")
        ]
    );
    assert_eq!(hub.tabs.active(), Some(2));
    // Before Chat registers again it keeps its name and reads "Starting".
    let l = hub.look(0);
    assert_eq!(l.title, "Chat");
    assert_eq!(l.state, TabState::Busy("Starting".into()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_dirty_tab_asks_and_keep_open_is_the_default() {
    let dir = temp_dir("dirty");
    let ctx = ctx();
    let mut hub = hub_in(&dir, None);
    hub.panels
        .register("mod.scenes", "Scenes", None, &params("scenes", "Scenes"));
    hub.open(TabId::panel("mod.scenes", "scenes"));
    hub.panels.set_badge(
        "mod.scenes",
        &UiBadge {
            panel: "scenes".into(),
            badge: Badge::Dirty,
            count: None,
        },
    );
    let _ = ctx.run(
        input(1100.0, 640.0, vec![key(Key::W, Modifiers::COMMAND)]),
        |c| hub.frame(c),
    );
    assert!(hub.asking.is_some() && hub.tabs.len() == 2);
    let _ = ctx.run(
        input(1100.0, 640.0, vec![key(Key::Escape, Modifiers::NONE)]),
        |c| hub.frame(c),
    );
    assert!(
        hub.asking.is_none() && hub.tabs.len() == 2,
        "Esc keeps it open"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn params(panel: &str, title: &str) -> hideout_contract::panel::Register {
    match register("m", title, panel, title) {
        Inbound::Register { params, .. } => params,
        _ => unreachable!(),
    }
}

fn badge(hub: &mut Hub, module: &str, panel: &str, b: Badge, count: Option<u32>) {
    hub.panels.set_badge(
        module,
        &UiBadge {
            panel: panel.into(),
            badge: b,
            count,
        },
    );
}

/// The many-tabs hub of the mockups: every badge and state.
fn mock_hub(dir: &std::path::Path) -> Hub {
    let mut hub = hub_in(dir, None);
    for (m, p, title) in [
        ("mod.keyboard", "keyboard", "Keyboard"),
        ("mod.lights", "lights", "Lights"),
        ("mod.scenes", "scenes", "Scenes"),
        ("mod.screens", "screens", "Screens"),
        ("mod.art", "art", "Art"),
        ("mod.chat", "chat", "Chat"),
        ("mod.images", "images", "Images"),
    ] {
        hub.panels.register(m, title, None, &params(p, title));
        hub.open(TabId::panel(m, p));
    }
    hub.tabs.close_now(&[TabId::page("modules")]);
    badge(&mut hub, "mod.chat", "chat", Badge::Count, Some(3));
    badge(&mut hub, "mod.scenes", "scenes", Badge::Dirty, None);
    badge(&mut hub, "mod.lights", "lights", Badge::Attention, None);
    hub.panels.module_gone("mod.screens", "updating");
    hub.panels.module_gone("mod.art", "crash-stopped");
    let images = hub
        .tabs
        .position(&TabId::panel("mod.images", "images"))
        .unwrap();
    hub.tabs.pop_out(images);
    hub
}

/// Draws a few frames of `hub` and rasterises the last one (premultiplied, nearest texel).
fn render(hub: &mut Hub, w: u32, h: u32, setup: impl Fn(&mut Hub)) -> Option<Vec<u8>> {
    rasterise(w, h, |c| {
        setup(hub);
        hub.frame(c)
    })
}

/// Draws a few frames of `draw` on the hub's dark theme and fonts and rasterises the last one.
fn rasterise(w: u32, h: u32, draw: impl FnMut(&egui::Context)) -> Option<Vec<u8>> {
    rasterise_events(w, h, Vec::new(), draw)
}

/// [`rasterise`] with input: `events[k]` goes to frame `k` (of at least three).
fn rasterise_events(
    w: u32,
    h: u32,
    events: Vec<Vec<Event>>,
    draw: impl FnMut(&egui::Context),
) -> Option<Vec<u8>> {
    rasterise_in(ThemeChoice::Dark, w, h, events, draw)
}

/// [`rasterise_events`] on the given theme.
pub(super) fn rasterise_in(
    theme: ThemeChoice,
    w: u32,
    h: u32,
    events: Vec<Vec<Event>>,
    draw: impl FnMut(&egui::Context),
) -> Option<Vec<u8>> {
    rasterise_scaled(theme, 1.0, (w, h), events, draw)
}

/// [`rasterise_in`] at a display scale: a window of `size` pixels, laid out in `size / scale`
/// points.
pub(super) fn rasterise_scaled(
    theme: ThemeChoice,
    scale: f32,
    (w, h): (u32, u32),
    mut events: Vec<Vec<Event>>,
    mut draw: impl FnMut(&egui::Context),
) -> Option<Vec<u8>> {
    hideout_panels::render::test_fonts()?;
    let ctx = egui::Context::default();
    // The shell's own fonts (Segoe UI plus Segoe UI Symbol for the marks), as the hub draws.
    install_fonts(&ctx);
    set_theme(&ctx, theme);
    let mut textures: HashMap<TextureId, epaint::ColorImage> = HashMap::new();
    let mut last = None;
    let n = events.len().max(3);
    events.resize(n, Vec::new());
    for ev in events {
        let mut raw = input(w as f32 / scale, h as f32 / scale, ev);
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(scale);
        let out = ctx.run(raw, &mut draw);
        for (id, delta) in &out.textures_delta.set {
            let epaint::ImageData::Color(img) = &delta.image;
            match delta.pos {
                None => {
                    textures.insert(*id, (**img).clone());
                }
                Some([x0, y0]) => {
                    if let Some(t) = textures.get_mut(id) {
                        for y in 0..img.size[1] {
                            for x in 0..img.size[0] {
                                t.pixels[(y0 + y) * t.size[0] + x0 + x] =
                                    img.pixels[y * img.size[0] + x];
                            }
                        }
                    }
                }
            }
        }
        last = Some(ctx.tessellate(out.shapes, out.pixels_per_point));
    }
    // The pixel loop is its own crate so that the test profile can optimise it (#2093).
    Some(hideout_raster::paint(last?, &textures, scale, (w, h)))
}

/// Points to pixels.
fn scaled(points: u32, ppp: f32) -> u32 {
    (points as f32 * ppp).round() as u32
}

/// Writes into `HIDEOUT_REVIEW_DIR`, else into `<target>\tmp\review`, never a folder other
/// builds share.
pub(super) fn save_png(name: &str, w: u32, h: u32, rgba: Vec<u8>) {
    let dir = std::env::var_os("HIDEOUT_REVIEW_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(crate::scratch::review_dir);
    std::fs::create_dir_all(&dir).unwrap();
    let img = image::RgbaImage::from_raw(w, h, rgba).unwrap();
    img.save(dir.join(name)).unwrap();
}

#[test]
fn renders_the_three_review_states() {
    // 1. Many tabs, every badge and state, Chat active (count 3).
    let dir = temp_dir("png1");
    let mut hub = mock_hub(&dir);
    let chat = hub
        .tabs
        .position(&TabId::panel("mod.chat", "chat"))
        .unwrap();
    hub.tabs.activate(chat);
    let Some(rgba) = render(&mut hub, 1280, 520, |_| {}) else {
        eprintln!("no system font; render test skipped");
        return;
    };
    // The active tab's top edge is the accent.
    assert!(rgba.chunks(4).any(|p| p[..3] == [0xff, 0x8a, 0x2a]));
    save_png("built-strip-states.png", 1280, 520, rgba);

    // 2. Overflow: twelve tabs in a narrow window, the last one active (kept in view).
    let dir = temp_dir("png2");
    let mut hub = mock_hub(&dir);
    for (m, p, title) in [
        ("mod.notes", "notes", "Notes"),
        ("mod.macros", "macros", "Macros"),
        ("mod.sensors", "sensors", "Sensors"),
        ("mod.layouts", "layouts", "Layouts with a long title"),
    ] {
        hub.panels.register(m, title, None, &params(p, title));
        let last = hub.tabs.len().saturating_sub(1);
        hub.tabs.activate(last);
        hub.open(TabId::panel(m, p));
    }
    hub.open(TabId::page("settings"));
    let rgba = render(&mut hub, 1000, 520, |_| {}).unwrap();
    save_png("built-overflow.png", 1000, 520, rgba);

    // 3. A stopped module active, a popped-out tab, and closing Scenes with unsaved work.
    let dir = temp_dir("png3");
    let mut hub = mock_hub(&dir);
    let art = hub.tabs.position(&TabId::panel("mod.art", "art")).unwrap();
    hub.tabs.activate(art);
    hub.asking = Some(vec![TabId::panel("mod.scenes", "scenes")]);
    let rgba = render(&mut hub, 1280, 520, |_| {}).unwrap();
    assert!(hub.asking.is_some(), "the ask stays until answered");
    save_png("built-stopped-popout-close.png", 1280, 520, rgba);
}

/// The idle hub draws once and then asks for nothing: no repaint, no repaint-after. A frame
/// that asked again would keep eframe out of `ControlFlow::Wait` (#935, ported from #962).
#[test]
fn an_idle_frame_requests_no_repaint() {
    let ctx = egui::Context::default();
    install_fonts(&ctx);
    set_theme(&ctx, ThemeChoice::System);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    ctx.set_request_repaint_callback(move |info| log.lock().unwrap().push(info.delay));
    let mut hub = hub_in(&temp_dir("idle"), None);
    let input = || RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            placement::DEFAULT_SIZE.into(),
        )),
        ..Default::default()
    };
    // egui settles layout and fonts over the first passes.
    for _ in 0..4 {
        let _ = ctx.run(input(), |ctx| hub.frame(ctx));
    }
    asked.lock().unwrap().clear();
    for pass in 0..3 {
        let out = ctx.run(input(), |ctx| hub.frame(ctx));
        let vp = &out.viewport_output[&egui::ViewportId::ROOT];
        assert_eq!(
            vp.repaint_delay,
            std::time::Duration::MAX,
            "idle pass {pass} asked for a repaint"
        );
    }
    assert!(
        asked.lock().unwrap().is_empty(),
        "{:?}",
        asked.lock().unwrap()
    );
}

/// Closed to the tray, a frame asks for nothing either: a hidden window gets no frame for it,
/// and only `wake::Gate` would keep eframe's Poll from spinning (#935).
#[test]
fn a_hidden_frame_requests_no_repaint() {
    let ctx = egui::Context::default();
    install_fonts(&ctx);
    set_theme(&ctx, ThemeChoice::System);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    ctx.set_request_repaint_callback(move |info| log.lock().unwrap().push(info.delay));
    let mut hub = hub_in(&temp_dir("hidden-idle"), None);
    let input = || RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            placement::DEFAULT_SIZE.into(),
        )),
        ..Default::default()
    };
    for _ in 0..4 {
        let _ = ctx.run(input(), |ctx| hub.frame(ctx));
    }
    hub.shared.hidden.store(true, Ordering::Release);
    // The first hidden pass sends the visibility change; after that nothing.
    let _ = ctx.run(input(), |ctx| hub.frame(ctx));
    asked.lock().unwrap().clear();
    for pass in 0..3 {
        let out = ctx.run(input(), |ctx| hub.frame(ctx));
        let vp = &out.viewport_output[&egui::ViewportId::ROOT];
        assert_eq!(
            vp.repaint_delay,
            std::time::Duration::MAX,
            "hidden pass {pass} asked for a repaint"
        );
    }
    assert!(
        asked.lock().unwrap().is_empty(),
        "{:?}",
        asked.lock().unwrap()
    );
}

/// Closed to the tray with live modules (#1000): a module restarting (its countdown, its state
/// facts) wakes the hub once per router event, and the hidden frames that brings ask for no
/// repaint and no repaint-after. Only a shown page or the open flyout may count down.
#[test]
fn a_hidden_hub_with_a_restarting_module_requests_no_repaint() {
    let ctx = ctx();
    let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (router, mut feed) = channel();
    let w = wakes.clone();
    let wake_ctx = ctx.clone();
    feed.set_waker(Box::new(move || {
        w.fetch_add(1, Ordering::Relaxed);
        wake_ctx.request_repaint();
    }));
    let mut hub = hub_in(&temp_dir("hidden-restart"), Some(Box::new(feed)));
    router.push(register("mod.chat", "Chat", "chat", "Chat"));
    for _ in 0..4 {
        quiet_frame(&ctx, &mut hub, vec![]);
    }
    hub.open(TabId::panel("mod.chat", "chat"));
    for _ in 0..4 {
        quiet_frame(&ctx, &mut hub, vec![]);
    }
    hub.shared.hidden.store(true, Ordering::Release);
    for _ in 0..2 {
        quiet_frame(&ctx, &mut hub, vec![]);
    }
    let before = wakes.load(Ordering::Relaxed);
    // The supervisor's restart while hidden: state, restart countdown, then running again.
    let fact = |name: &str, value: serde_json::Value| Inbound::Fact {
        name: name.into(),
        value,
    };
    router.push(fact(
        "module.mod.chat.state",
        serde_json::json!("restarting"),
    ));
    router.push(fact(
        "module.mod.chat.restart",
        serde_json::json!({"delay_s": 8, "crash": 2, "of": 5}),
    ));
    assert_eq!(
        wakes.load(Ordering::Relaxed),
        before + 2,
        "one wake per event"
    );
    // The frame the wake brings takes the events in (egui's own second frame of a wake).
    quiet_frame(&ctx, &mut hub, vec![]);
    for pass in 0..4 {
        assert!(
            !quiet_frame(&ctx, &mut hub, vec![]),
            "hidden pass {pass} with a restarting module asked for a repaint"
        );
    }
    router.push(fact("module.mod.chat.state", serde_json::json!("running")));
    quiet_frame(&ctx, &mut hub, vec![]);
    for pass in 0..3 {
        assert!(
            !quiet_frame(&ctx, &mut hub, vec![]),
            "hidden pass {pass} after the restart asked for a repaint"
        );
    }
}

/// The footprint gate's case (#1000), window-free: a hidden hub with no flyout and a mock feed.
/// Each loop wake eframe would get is egui's repaint callback (its `RequestRepaint` user event).
/// A burst of feed events while hidden is one wake, and the hidden frames that follow ask for no
/// repaint: the loop then waits until the next event, so it stays under 1 wake/s.
#[test]
fn a_hidden_hub_with_a_busy_feed_wakes_the_loop_once_per_burst() {
    let ctx = ctx();
    let loop_wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let lw = loop_wakes.clone();
    ctx.set_request_repaint_callback(move |_| {
        lw.fetch_add(1, Ordering::Relaxed);
    });
    let (router, mut feed) = channel();
    let wake_ctx = ctx.clone();
    feed.set_waker(Box::new(move || wake_ctx.request_repaint()));
    let mut hub = hub_in(&temp_dir("hidden-burst"), Some(Box::new(feed)));
    router.push(register("mod.chat", "Chat", "chat", "Chat"));
    for _ in 0..4 {
        quiet_frame(&ctx, &mut hub, vec![]);
    }
    hub.shared.hidden.store(true, Ordering::Release);
    for _ in 0..3 {
        quiet_frame(&ctx, &mut hub, vec![]);
    }
    assert!(hub.flyout.is_none(), "no flyout in this case");
    for round in 0..3 {
        let before = loop_wakes.load(Ordering::Relaxed);
        for i in 0..20 {
            router.push(Inbound::Fact {
                name: format!("apps.seen.tool{i}"),
                value: serde_json::json!(round),
            });
        }
        assert_eq!(
            loop_wakes.load(Ordering::Relaxed),
            before + 1,
            "round {round}: 20 feed events while hidden are one loop wake"
        );
        // The frame the wake brings drains the feed; the hidden hub then asks for nothing.
        quiet_frame(&ctx, &mut hub, vec![]);
        for pass in 0..3 {
            assert!(
                !quiet_frame(&ctx, &mut hub, vec![]),
                "round {round}: hidden pass {pass} asked for a repaint"
            );
        }
    }
}

/// The tray panel's tiles for the review (H2.8): every module in tests/hideout-vectors/modules,
/// each state as a tile, plus the first module stopped after its crashes and restarting, and the
/// first state's page of the module whose vector file sorts first. The hub names no module: it
/// draws whatever vectors are there.
#[test]
fn renders_the_module_tiles_for_review() {
    use hideout_contract::panel::Register;
    use hideout_panels::{panel_ui, tile_ui, PanelHost, PanelKey};
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/hideout-vectors/modules");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    let mut host = PanelHost::default();
    let mut rows: Vec<Vec<PanelKey>> = Vec::new();
    let mut page: Option<(PanelKey, String)> = None;
    for f in &files {
        let doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(f).unwrap()).unwrap();
        let module = doc["module"].as_str().unwrap();
        let name = doc["name"].as_str().unwrap();
        let mut row = Vec::new();
        for (i, st) in doc["states"].as_array().unwrap().iter().enumerate() {
            // One host entry per state: the module id with the state's index.
            let id = format!("{module}#{i}");
            let params: Register = serde_json::from_value(
                serde_json::json!({"instance": "i1", "panels": st["panels"]}),
            )
            .unwrap();
            host.register(&id, name, None, &params);
            // A module's tiles are the ones its panels declare (ids are its own).
            let tiles: Vec<PanelKey> = host
                .panels()
                .iter()
                .filter(|p| p.key.module == id && p.slot == hideout_panels::Slot::Tile)
                .map(|p| p.key.clone())
                .collect();
            for key in tiles {
                row.push(key);
                if row.len() == 4 {
                    rows.push(std::mem::take(&mut row));
                }
            }
            if page.is_none() && st["panels"].to_string().contains("\"connect\"") {
                page = Some((PanelKey::new(&id, "page"), name.to_string()));
            }
        }
        if !row.is_empty() {
            rows.push(row);
        }
    }
    // The supervisor's states on the first module's first tile (hub-drawn, §7.8).
    if let Some(first) = rows.first().and_then(|r| r.first()).cloned() {
        let doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&files[0]).unwrap()).unwrap();
        let params: Register = serde_json::from_value(
            serde_json::json!({"instance": "i1", "panels": doc["states"][0]["panels"]}),
        )
        .unwrap();
        let mut extra = Vec::new();
        for state in ["restarting", "crash-stopped", "revoked"] {
            let id = format!("{}#{state}", first.module);
            host.register(&id, doc["name"].as_str().unwrap(), None, &params);
            host.module_gone(&id, state);
            extra.push(PanelKey::new(&id, first.panel.clone()));
        }
        rows.push(extra);
    }
    let (w, h) = (1040u32, 150 * rows.len() as u32 + 40);
    let Some(rgba) = rasterise(w, h, |c| {
        egui::CentralPanel::default().show(c, |ui| {
            for row in &rows {
                ui.horizontal_top(|ui| {
                    for key in row {
                        tile_ui(&mut host, ui, key);
                    }
                });
                ui.add_space(8.0);
            }
        });
    }) else {
        eprintln!("no system font; review render skipped");
        return;
    };
    save_png("built-module-tiles.png", w, h, rgba);
    if let Some((key, _)) = page {
        let (w, h) = (720u32, 900u32);
        let rgba = rasterise(w, h, |c| {
            egui::CentralPanel::default().show(c, |ui| {
                panel_ui(&mut host, ui, &key);
            });
        })
        .unwrap();
        save_png("built-module-page.png", w, h, rgba);
    }
}

/// The modules' manifests next to their vectors (#991): every `crates/*/module.toml` whose id
/// has a vectors file, with that file's first state registered. The hub names none of them.
fn review_modules() -> (hideout_panels::PanelHost, Vec<String>) {
    use hideout_contract::module::{Context, Module};
    use hideout_contract::panel::Register;
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut states = HashMap::new();
    for e in std::fs::read_dir(root.join("tests/hideout-vectors/modules")).unwrap() {
        let doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(e.unwrap().path()).unwrap()).unwrap();
        states.insert(doc["module"].as_str().unwrap().to_string(), doc);
    }
    let mut host = hideout_panels::PanelHost::default();
    let mut ids = Vec::new();
    let mut crates: Vec<PathBuf> = std::fs::read_dir(root.join("crates"))
        .unwrap()
        .map(|e| e.unwrap().path().join("module.toml"))
        .filter(|p| p.exists())
        .collect();
    crates.sort();
    for p in crates {
        let Ok(m) = Module::parse(&std::fs::read_to_string(&p).unwrap(), &Context::default())
        else {
            continue;
        };
        let Some(doc) = states.get(&m.id) else {
            continue;
        };
        let params: Register = serde_json::from_value(
            serde_json::json!({"instance": "i1", "panels": doc["states"][0]["panels"]}),
        )
        .unwrap();
        let declared: Vec<String> = m.panels.iter().map(|p| p.id.clone()).collect();
        let actions: Vec<String> = m.actions.iter().map(|a| a.decl.id.clone()).collect();
        host.register_with(&m.id, &m.name, Some(&declared), Some(&actions), &params);
        ids.push(m.id.clone());
        host.set_manifest(m);
    }
    (host, ids)
}

/// The tray panel for the review (#991): the default tiles; every tile with a restarting and a
/// stopped one; and one page with the hub's Keys and Settings sections.
#[test]
fn renders_the_tray_panel_for_review() {
    use hideout_panels::{page_sections_ui, panel_ui, tray_panel_ui, TrayLayout};
    use std::time::{Duration, Instant};
    let (mut host, ids) = review_modules();
    if ids.is_empty() {
        eprintln!("no module vectors; tray review skipped");
        return;
    }
    let now = Instant::now();
    let draw_tray = |host: &mut hideout_panels::PanelHost, name: &str, h: u32| {
        let mut layout = TrayLayout::default();
        let mut editing = false;
        let w = 520u32;
        let Some(rgba) = rasterise(w, h, |c| {
            egui::CentralPanel::default().show(c, |ui| {
                tray_panel_ui(host, ui, &mut layout, &mut editing, now);
            });
        }) else {
            return false;
        };
        save_png(name, w, h, rgba);
        true
    };
    // 1. Default tiles: only those with no `when` (no app seen yet).
    if !draw_tray(&mut host, "built-tray-default.png", 260) {
        eprintln!("no system font; tray review skipped");
        return;
    }
    // 2. Every app seen: all tiles; the last module restarting, the one before it stopped.
    let whens: Vec<String> = host
        .manifests()
        .flat_map(|m| m.panels.iter().filter_map(|p| p.when.clone()))
        .collect();
    for w in whens {
        host.set_fact(w.trim_start_matches('!'), serde_json::json!(true));
    }
    let n = ids.len();
    if n >= 2 {
        let restarting = &ids[n - 1];
        host.module_gone_at(restarting, "restarting", now - Duration::from_secs(12));
        host.set_fact(
            &format!("module.{restarting}.restart"),
            serde_json::json!({"delay_s": 8, "crash": 2, "of": 5}),
        );
        host.set_restart_since(restarting, now - Duration::from_millis(3500));
        host.set_fact(
            &format!("module.{restarting}.state"),
            serde_json::json!("restarting"),
        );
        let stopped = &ids[n - 2];
        host.set_fact(
            &format!("module.{stopped}.state"),
            serde_json::json!("crash-stopped"),
        );
    }
    draw_tray(&mut host, "built-tray-all.png", 600);
    // 3. Pages with the hub's sections: the first module with actions (Keys, one key bound)
    // and the first with settings (Settings), side by side.
    let first = |host: &hideout_panels::PanelHost,
                 f: &dyn Fn(&hideout_contract::module::Module) -> bool| {
        ids.iter()
            .find(|id| host.manifest(id).is_some_and(f))
            .cloned()
    };
    let keys = first(&host, &|m| !m.actions.is_empty());
    let settings = first(&host, &|m| {
        m.settings
            .iter()
            .any(|s| s.kind == hideout_contract::module::ModuleSettingKind::File)
    });
    let secrets = first(&host, &|m| !m.secrets.is_empty());
    // Choose file shows with a picker; the review never opens a real one.
    host.picker = Some(hideout_panels::model::Picker(Box::new(|_| None)));
    // Secrets answer as not saved yet (the masked field).
    if let Some(id) = &secrets {
        host.secrets_result(id, Default::default());
    }
    let mut pages = Vec::new();
    for id in [keys, settings, secrets].into_iter().flatten() {
        let first_action = host
            .manifest(&id)
            .and_then(|m| m.actions.first().map(|a| a.decl.id.clone()));
        if let Some(a) = first_action {
            host.set_key(&id, &a, Some("F13".into()));
        }
        host.set_fact(&format!("module.{id}.state"), serde_json::json!("running"));
        if let Some(page) = host.navigate(&id, "page") {
            pages.push(page);
        }
    }
    let (w, h) = (1600u32, 760u32);
    let rgba = rasterise(w, h, |c| {
        egui::CentralPanel::default().show(c, |ui| {
            ui.columns(pages.len().max(1), |cols| {
                for (ui, page) in cols.iter_mut().zip(&pages) {
                    ui.push_id(&page.module, |ui| {
                        panel_ui(&mut host, ui, page);
                        page_sections_ui(&mut host, ui, page);
                    });
                }
            });
        });
    })
    .unwrap();
    save_png("built-page-keys-settings.png", w, h, rgba);
}

/// A frame with no input on the hub's own context, returning whether it asked for a repaint.
fn quiet_frame(ctx: &egui::Context, hub: &mut Hub, events: Vec<Event>) -> bool {
    let out = ctx.run(input(960.0, 640.0, events), |ctx| hub.frame(ctx));
    out.viewport_output[&egui::ViewportId::ROOT].repaint_delay != std::time::Duration::MAX
}

fn tray_click(hub: &Hub) {
    let icon = placement::Rect {
        x: 1800,
        y: 1044,
        w: 24,
        h: 24,
    };
    *hub.shared.flyout_click.lock().unwrap() = Some((icon, std::time::Instant::now()));
}

/// The tray flyout with the main window hidden (#991, #935): a tray click opens it in the next
/// frame, it then settles (no repaint asked, so `wake::Gate` stops running frames), Esc closes
/// it and the frame after that drops it; a click while it is open closes it.
#[test]
fn the_flyout_opens_settles_and_closes_while_the_hub_is_hidden() {
    let ctx = ctx();
    let mut hub = hub_in(&temp_dir("flyout"), None);
    hub.shared.hidden.store(true, Ordering::Release);
    for _ in 0..3 {
        quiet_frame(&ctx, &mut hub, vec![]);
    }
    assert!(hub.flyout.is_none());
    tray_click(&hub);
    quiet_frame(&ctx, &mut hub, vec![]);
    assert!(hub.flyout.is_some(), "a tray click opens the flyout");
    // Its first frames look for its window (none here) and then show it where it is.
    for _ in 0..6 {
        quiet_frame(&ctx, &mut hub, vec![]);
    }
    for pass in 0..3 {
        assert!(
            !quiet_frame(&ctx, &mut hub, vec![]),
            "open flyout pass {pass} asked for a repaint"
        );
    }
    assert!(hub.flyout.is_some(), "it stays open without input");
    quiet_frame(&ctx, &mut hub, vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(hub.flyout.is_none(), "Esc closes it");
    for _ in 0..2 {
        quiet_frame(&ctx, &mut hub, vec![]);
    }
    assert!(
        !quiet_frame(&ctx, &mut hub, vec![]),
        "the closed flyout leaves a hidden hub that asks for nothing"
    );
    // A click opens it, the next click closes it.
    tray_click(&hub);
    quiet_frame(&ctx, &mut hub, vec![]);
    assert!(hub.flyout.is_some());
    tray_click(&hub);
    quiet_frame(&ctx, &mut hub, vec![]);
    assert!(hub.flyout.is_none());
    // Closed by focus loss a moment ago: that click was the same click, so it stays closed.
    hub.flyout_closed_by_focus = Some(std::time::Instant::now());
    tray_click(&hub);
    quiet_frame(&ctx, &mut hub, vec![]);
    assert!(hub.flyout.is_none());
}

/// #997 / #1076 (design review of #1080): a double click on the tray icon takes the flyout away
/// in its own handler, before Hideout shows. An open not drawn yet never appears; one already
/// shown is gone by the next frame and doesn't read as closed by focus (so the next single
/// click opens it again at once). Flyout open, then a double click: the first click closes it,
/// the double click keeps it closed, and it doesn't come back.
#[test]
fn a_double_click_takes_the_flyout_away_before_hideout_shows() {
    let ctx = ctx();
    let mut hub = hub_in(&temp_dir("flyout-dbl"), None);
    hub.shared.hidden.store(true, Ordering::Release);
    quiet_frame(&ctx, &mut hub, vec![]);
    // The first up's open, not drawn yet, then the double click.
    tray_click(&hub);
    on_tray(tray::Command::DoubleClick, &hub.shared, &ctx);
    assert!(
        hub.shared.flyout_click.lock().unwrap().is_none(),
        "the pending open survived the double click"
    );
    for _ in 0..3 {
        quiet_frame(&ctx, &mut hub, vec![]);
        assert!(
            hub.flyout.is_none(),
            "a flyout was drawn after the double click"
        );
    }
    // Shown already (a slow double click): gone at the next frame, not a focus close.
    hub.shared.hidden.store(true, Ordering::Release);
    tray_click(&hub);
    quiet_frame(&ctx, &mut hub, vec![]);
    assert!(hub.flyout.is_some());
    on_tray(tray::Command::DoubleClick, &hub.shared, &ctx);
    for _ in 0..3 {
        quiet_frame(&ctx, &mut hub, vec![]);
        assert!(
            hub.flyout.is_none(),
            "the shown flyout stayed after the double click"
        );
    }
    assert!(hub.flyout_closed_by_focus.is_none());
    // A single click afterwards opens it at once.
    tray_click(&hub);
    quiet_frame(&ctx, &mut hub, vec![]);
    assert!(
        hub.flyout.is_some(),
        "the next single click didn't open the flyout"
    );
    // Flyout open, then a double click: the first click closes it, the double click opens
    // Hideout, and the flyout stays closed.
    tray_click(&hub);
    quiet_frame(&ctx, &mut hub, vec![]);
    assert!(hub.flyout.is_none());
    on_tray(tray::Command::DoubleClick, &hub.shared, &ctx);
    for _ in 0..3 {
        quiet_frame(&ctx, &mut hub, vec![]);
        assert!(
            hub.flyout.is_none(),
            "the flyout came back after the double click"
        );
    }
}

/// #1019: the main window closed to the tray, then a tray click. The frame that hid the window
/// asked egui for a repaint (`CancelClose`) that eframe can never answer, as a hidden window gets
/// no `RedrawRequested`; egui then holds that request and calls eframe's repaint callback only for
/// a sooner one, so the click's own `request_repaint` never reaches eframe and its flow stays
/// `Wait`. On main the gate ran a hidden frame only for `Poll`: the flyout stayed open and never
/// drawn. Now the click kicks the first frame, and from there the flyout's own requests reach
/// eframe: it is placed and shown, then settles and the loop waits again.
#[test]
fn a_tray_click_draws_the_flyout_while_the_main_window_is_hidden() {
    use std::sync::atomic::AtomicUsize;
    use winit::event_loop::ControlFlow;
    let ctx = ctx();
    // eframe's side, in miniature: each callback schedules a frame (its flow turns `Poll`).
    let asked = Arc::new(AtomicUsize::new(0));
    let a = asked.clone();
    ctx.set_request_repaint_callback(move |_| {
        a.fetch_add(1, Ordering::AcqRel);
    });
    let mut hub = hub_in(&temp_dir("flyout-hidden-root"), None);
    for _ in 0..3 {
        quiet_frame(&ctx, &mut hub, vec![]);
    }
    // The close-to-tray frame: CancelClose asks for a repaint, and the window hides.
    let _ = ctx.run(input(960.0, 640.0, vec![]), |ctx| {
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        hub.shared.hidden.store(true, Ordering::Release);
        hub.frame(ctx)
    });
    // eframe took that request; the hidden window's redraw never comes, so no frame follows.
    let mut seen = asked.load(Ordering::Acquire);
    let icon = placement::Rect {
        x: 1800,
        y: 1044,
        w: 24,
        h: 24,
    };
    on_tray(tray::Command::Flyout(icon), &hub.shared, &ctx);
    assert_eq!(
        asked.load(Ordering::Acquire),
        seen,
        "egui passes the click's repaint on (the stale request is gone?)"
    );
    // The gate's turns after the click (the flyout is live from the click on; read as a literal
    // because other tests' frames flip the process-wide flag).
    let mut frames = 0;
    let mut streak = 0;
    let mut kicked = flyout::take_kick();
    for _ in 0..crate::wake::HIDDEN_STREAK * 2 {
        let now = asked.load(Ordering::Acquire);
        let flow = if now > seen {
            ControlFlow::Poll
        } else {
            ControlFlow::Wait
        };
        seen = now;
        if kicked {
            streak = 0;
        }
        if !crate::wake::hidden_pass(flow, false, crate::wake::side_frames(true, streak), kicked) {
            break;
        }
        kicked = false;
        streak += 1;
        frames += 1;
        quiet_frame(&ctx, &mut hub, vec![]);
    }
    assert!(
        frames > 0,
        "no frame ran after the tray click with the main window hidden"
    );
    let fly = hub
        .flyout
        .as_ref()
        .expect("the tray click opens the flyout");
    assert!(
        fly.placed.is_some(),
        "the flyout was placed and shown in {frames} frames"
    );
    assert!(
        frames < crate::wake::HIDDEN_STREAK as usize,
        "the flyout settles: {frames} hidden frames"
    );
    // Esc closes it (an event on its window: a frame), and the hidden hub asks for nothing.
    quiet_frame(&ctx, &mut hub, vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(hub.flyout.is_none());
    quiet_frame(&ctx, &mut hub, vec![]);
    assert!(!quiet_frame(&ctx, &mut hub, vec![]));
    assert!(!flyout::take_kick(), "one kick per click");
}

/// A frame whose flyout window says it lacks the focus (Windows refused the hand-off).
fn unfocused_frame(ctx: &egui::Context, hub: &mut Hub) -> bool {
    let mut raw = input(960.0, 640.0, vec![]);
    raw.viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .focused = Some(false);
    let out = ctx.run(raw, |ctx| hub.frame(ctx));
    out.viewport_output[&egui::ViewportId::ROOT].repaint_delay != std::time::Duration::MAX
}

/// A flyout shown without ever getting the focus (#1000) can't close on focus loss: it asks for
/// one look when the grace ends and closes then, so the hidden hub goes back to waiting.
#[test]
fn a_flyout_that_never_got_the_focus_closes() {
    let ctx = ctx();
    let mut hub = hub_in(&temp_dir("flyout-nofocus"), None);
    hub.shared.hidden.store(true, Ordering::Release);
    tray_click(&hub);
    for _ in 0..8 {
        unfocused_frame(&ctx, &mut hub);
    }
    let shown = hub.flyout.as_ref().and_then(|f| f.shown_at);
    assert!(shown.is_some(), "the flyout is up and shown");
    // Within the grace: it stays, with one look asked for (a repaint-after, not a loop).
    assert!(unfocused_frame(&ctx, &mut hub), "it asks for the look");
    assert!(hub.flyout.is_some());
    // The grace is over: it closes, and the hidden hub asks for nothing after that.
    if let Some(f) = hub.flyout.as_mut() {
        f.shown_at = Some(std::time::Instant::now() - flyout::FOCUS_GRACE);
    }
    unfocused_frame(&ctx, &mut hub);
    assert!(
        hub.flyout.is_none(),
        "a flyout that never got the focus closes"
    );
    for _ in 0..2 {
        unfocused_frame(&ctx, &mut hub);
    }
    assert!(!unfocused_frame(&ctx, &mut hub));
    assert!(
        hub.flyout_closed_by_focus.is_none(),
        "not a focus-loss toggle"
    );
}

/// An open flyout that has the focus settles: frames after the first few ask for nothing, so
/// `wake::Gate` stops running hidden frames (#1000).
#[test]
fn an_idle_open_flyout_settles_to_no_repaint() {
    let ctx = ctx();
    let mut hub = hub_in(&temp_dir("flyout-idle"), None);
    hub.shared.hidden.store(true, Ordering::Release);
    tray_click(&hub);
    let focused = |ctx: &egui::Context, hub: &mut Hub| {
        let mut raw = input(960.0, 640.0, vec![]);
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .focused = Some(true);
        let out = ctx.run(raw, |ctx| hub.frame(ctx));
        out.viewport_output[&egui::ViewportId::ROOT].repaint_delay != std::time::Duration::MAX
    };
    for _ in 0..8 {
        focused(&ctx, &mut hub);
    }
    for pass in 0..crate::wake::HIDDEN_STREAK {
        assert!(
            !focused(&ctx, &mut hub),
            "idle flyout pass {pass} asked for a repaint"
        );
    }
    assert!(hub.flyout.is_some(), "a focused flyout stays open");
}

/// The tile layout (order, hidden, shown) lives in `hideout.toml` `[tray]` and comes back with
/// the next hub; other keys stay.
#[test]
fn the_tile_layout_is_saved_in_hideout_toml() {
    let dir = temp_dir("tray-layout");
    let hub = {
        let mut hub = hub_in(&dir, None);
        hub.tray_layout.order = vec!["b.m/tile".into(), "a.m/tile".into()];
        hub.tray_layout.hidden.insert("c.m/tile".into());
        hub.tray_layout.shown.insert("d.m/tile".into());
        hub.save_tray_layout();
        hub
    };
    let file = hub.shared.paths.prefs_file();
    let (prefs, err) = Prefs::load(&file);
    assert_eq!(err, None);
    assert_eq!(prefs.tray.order, ["b.m/tile", "a.m/tile"]);
    assert_eq!(prefs.tray.hidden, ["c.m/tile"]);
    assert_eq!(prefs.tray.shown, ["d.m/tile"]);
    let shared = Arc::new(Shared {
        paths: hub.shared.paths.clone(),
        prefs: Mutex::new(prefs),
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
    let again = Hub::new(shared, Vec::new(), None, None);
    assert_eq!(again.tray_layout, hub.tray_layout);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The flyout for the review (#991): the default tiles, the same with the keyboard focus on the
/// first tile (as it opens), all five once their apps were seen, and Edit tiles, each at the
/// size the flyout opens with. Each module's first action has a key bound, so its button shows
/// the key chip.
#[test]
fn renders_the_flyout_for_review() {
    let (mut host, ids) = review_modules();
    if ids.is_empty() {
        eprintln!("no module vectors; flyout review skipped");
        return;
    }
    let bound: Vec<(String, String)> = host
        .manifests()
        .filter_map(|m| m.actions.first().map(|a| (m.id.clone(), a.decl.id.clone())))
        .collect();
    for (i, (m, a)) in bound.iter().enumerate() {
        host.set_key(m, a, Some(format!("F{}", 13 + i)));
    }
    let t = theme::tokens(true);
    let w = flyout::WIDTH as u32;
    let needs = std::cell::Cell::new(false);
    let draw = |host: &mut hideout_panels::PanelHost, name: &str, editing: bool, focus: bool| {
        let n = needs.get().then(|| FlyoutNeeds {
            first: "Mic mute".into(),
            more: 1,
        });
        let mut layout = TrayLayout::default();
        // Measure first, then draw at the height the flyout would take.
        let mut height = flyout::FIRST_HEIGHT;
        let mut ed = editing;
        rasterise(w, 900, |c| {
            egui::CentralPanel::default()
                .frame(flyout_frame(&t))
                .show(c, |ui| {
                    height = flyout_panel(ui, host, &mut layout, &mut ed, &t, n.as_ref()).1
                });
        })?;
        let h = height.ceil() as u32;
        let mut ed = editing;
        let rgba = rasterise(w, h, |c| {
            if focus {
                hideout_panels::tray::focus_first_tile(c, host, &layout, true);
            }
            egui::CentralPanel::default()
                .frame(flyout_frame(&t))
                .show(c, |ui| {
                    flyout_panel(ui, host, &mut layout, &mut ed, &t, n.as_ref())
                });
        })?;
        save_png(name, w, h, rgba);
        Some(())
    };
    if draw(&mut host, "built-flyout-default.png", false, false).is_none() {
        eprintln!("no system font; flyout review skipped");
        return;
    }
    draw(&mut host, "built-flyout-keyboard.png", false, true);
    let whens: Vec<String> = host
        .manifests()
        .flat_map(|m| m.panels.iter().filter_map(|p| p.when.clone()))
        .collect();
    for w in whens {
        host.set_fact(w.trim_start_matches('!'), serde_json::json!(true));
    }
    for id in &ids {
        host.set_fact(&format!("module.{id}.state"), serde_json::json!("running"));
    }
    draw(&mut host, "built-flyout-all.png", false, false);
    draw(&mut host, "built-flyout-edit.png", true, false);
    needs.set(true);
    draw(&mut host, "built-flyout-needs.png", false, false);
}

/// The flyout's needs-you line names the first app and counts the rest.
#[test]
fn the_flyout_needs_line_reads_right() {
    let n = FlyoutNeeds {
        first: "Mic mute".into(),
        more: 2,
    };
    assert_eq!(flyout_needs_line(&n), "Mic mute needs you");
    assert_eq!(flyout_more_line(n.more), "and 2 more");
}

// ---- The supervisor's surfaces (#983): crash bar, stopped card, Couldn't start ----

use std::time::Duration;

/// What the ladder's buttons asked of the supervisor, and the line a **Start again** of an
/// app stopped with its Off not saved is refused with (#1553).
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<String>>>, Arc<Mutex<Option<String>>>);

impl TabHooks for Asked {
    fn start_again(&mut self, m: &str) {
        self.0.lock().unwrap().push(format!("start-again {m}"));
    }
    fn start_with_defaults(&mut self, m: &str) {
        self.0.lock().unwrap().push(format!("defaults {m}"));
    }
    fn go_back(&mut self, m: &str) {
        self.0.lock().unwrap().push(format!("go-back {m}"));
    }
    fn turn_off(&mut self, m: &str) {
        self.0.lock().unwrap().push(format!("turn-off {m}"));
    }
    fn turn_on(&mut self, m: &str) -> Result<(), String> {
        self.0.lock().unwrap().push(format!("turn-on {m}"));
        self.1.lock().unwrap().clone().map_or(Ok(()), Err)
    }
    fn check_for_updates(&mut self, m: &str) {
        self.0.lock().unwrap().push(format!("check {m}"));
    }
    fn update_hub(&mut self) {
        self.0.lock().unwrap().push("update-hub".into());
    }
    fn update_hub_for(&mut self, m: &str) {
        self.0.lock().unwrap().push(format!("update-hub {m}"));
    }
    fn force_update(&mut self, m: &str) {
        self.0.lock().unwrap().push(format!("force {m}"));
    }
    fn not_now(&mut self, m: &str) {
        self.0.lock().unwrap().push(format!("not-now {m}"));
    }
    fn quarantine(&mut self, m: &str) {
        self.0.lock().unwrap().push(format!("quarantine {m}"));
    }
}

const SUP: &str = "mod.art";

/// Art's manifest: its `name` is what every supervisor surface says.
fn art_manifest() -> hideout_contract::module::Module {
    let toml = format!(
        r#"
id = "{SUP}"
name = "Art"
version = "0.5.0"
kind = "service"
family = "third-party"
hub = "1.0"
run = ["art.exe"]
description = "Art."
"#
    );
    hideout_contract::module::Module::parse(&toml, &Default::default()).expect("manifest parses")
}

/// One module page, Art, active, with these facts (`null` leaves one out). Registered as the
/// hub's feed registers it, under the module's id only; the manifest gives the name (#1013).
fn supervised(dir: &std::path::Path, facts: &[(&str, serde_json::Value)]) -> (Hub, Asked) {
    let mut hub = hub_in(dir, None);
    let asked = Asked::default();
    hub.hooks = Some(Box::new(asked.clone()));
    hub.panels.register(SUP, SUP, None, &params("art", "Art"));
    hub.panels.set_manifest(art_manifest());
    hub.open(TabId::panel(SUP, "art"));
    for (k, v) in facts {
        hub.panels.set_fact(&format!("module.{SUP}.{k}"), v.clone());
    }
    (hub, asked)
}

fn restarting(dir: &std::path::Path, delay: u64, crash: u64, ago: Duration) -> (Hub, Asked) {
    let (mut hub, asked) = supervised(
        dir,
        &[
            (
                "restart",
                serde_json::json!({"delay_s": delay, "crash": crash, "of": 5}),
            ),
            // The frozen reason: never drawn for `restarting`.
            (
                "reason",
                serde_json::json!("Art stopped unexpectedly. Restarting in 4 s, try 1 of 5."),
            ),
            ("state", serde_json::json!("restarting")),
        ],
    );
    hub.panels
        .set_restart_since(SUP, std::time::Instant::now() - ago);
    (hub, asked)
}

fn stopped(dir: &std::path::Path, step: &str, previous: Option<&str>) -> (Hub, Asked) {
    supervised(
        dir,
        &[
            ("state", serde_json::json!("crash-stopped")),
            (
                "reason",
                serde_json::json!("Art crashed 5 times in 10 minutes."),
            ),
            ("recovery", serde_json::json!(step)),
            (
                "previous",
                previous.map_or(serde_json::Value::Null, |v| serde_json::json!(v)),
            ),
        ],
    )
}

/// A note in a publisher's own words, 300 characters with a bidi override, a newline and a
/// zero-width character (the cleaning rule's test input, #1026).
fn long_note() -> String {
    let mut n = String::from(
        "This build can send your screen\u{202e}captures\u{202c} to a test server.\n\n\
         Please update to 0.5.1.\u{200b} https://example.test/notes ",
    );
    while n.chars().count() < 300 {
        n.push_str("More words from the publisher. ");
    }
    n
}

/// Art 0.5.0 withdrawn (state `revoked`), with the router's fact, a check status and the Go
/// back version.
fn withdrawn(
    dir: &std::path::Path,
    reason: &str,
    check: Option<&str>,
    previous: Option<&str>,
) -> (Hub, Asked) {
    supervised(
        dir,
        &[
            ("state", serde_json::json!("revoked")),
            ("reason", serde_json::json!(words::WITHDRAWN_LINE)),
            (
                "revoked",
                serde_json::json!({"version": "0.5.0", "reason": reason}),
            ),
            (
                "check",
                check.map_or(serde_json::Value::Null, |v| serde_json::json!(v)),
            ),
            (
                "previous",
                previous.map_or(serde_json::Value::Null, |v| serde_json::json!(v)),
            ),
        ],
    )
}

fn launch_failed(dir: &std::path::Path, reason: &str) -> (Hub, Asked) {
    supervised(
        dir,
        &[
            ("state", serde_json::json!("install-failed")),
            ("reason", serde_json::json!(reason)),
            ("failed", serde_json::json!("launch")),
        ],
    )
}

/// Every text the frame drew.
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

/// Where a drawn text starts (x).
fn text_x(out: &egui::FullOutput, text: &str) -> Option<f32> {
    fn walk(s: &epaint::Shape, text: &str) -> Option<f32> {
        match s {
            epaint::Shape::Text(t) if t.galley.text() == text => Some(t.pos.x),
            epaint::Shape::Vec(all) => all.iter().find_map(|s| walk(s, text)),
            _ => None,
        }
    }
    out.shapes.iter().find_map(|c| walk(&c.shape, text))
}

/// A few frames; the last one's output.
fn frames(ctx: &egui::Context, hub: &mut Hub, events: Vec<Event>) -> egui::FullOutput {
    for _ in 0..2 {
        let _ = ctx.run(input(1100.0, 640.0, vec![]), |c| hub.frame(c));
    }
    ctx.run(input(1100.0, 640.0, events), |c| hub.frame(c))
}

fn repaint_delay(out: &egui::FullOutput) -> Duration {
    out.viewport_output[&egui::ViewportId::ROOT].repaint_delay
}

#[test]
fn the_crash_bar_counts_down_from_the_restart_fact() {
    let ctx = ctx();
    let dir = temp_dir("bar");
    // 8 s, 2.5 s ago: 5.5 s left, rounded up.
    let (mut hub, _) = restarting(&dir, 8, 2, Duration::from_millis(2500));
    let out = frames(&ctx, &mut hub, vec![]);
    let t = drawn(&out);
    assert!(
        t.iter()
            .any(|s| s == "Art stopped unexpectedly. Restarting in 6 s, try 3 of 5."),
        "{t:?}"
    );
    assert!(t.iter().any(|s| s == words::PLACE_KEPT));
    assert!(t.iter().any(|s| s == words::OPEN_LOG));
    assert!(!t.iter().any(|s| s.contains("Restart now")));
    // Neither the frozen reason nor the greyed banner is drawn.
    assert!(!t.iter().any(|s| s.contains("in 4 s, try 1 of 5")), "{t:?}");
    assert!(!t.iter().any(|s| s.starts_with("Art: ")), "{t:?}");
    // Repainted once a second while shown.
    assert!(repaint_delay(&out) <= Duration::from_secs(1));

    // At 0: "Restarting…", and no more repaints.
    let (mut hub, _) = restarting(&dir, 2, 3, Duration::from_secs(5));
    let out = frames(&ctx, &mut hub, vec![]);
    assert!(
        drawn(&out)
            .iter()
            .any(|s| s == "Art stopped unexpectedly. Restarting, try 4 of 5."),
        "{:?}",
        drawn(&out)
    );
    assert_eq!(repaint_delay(&out), Duration::MAX);

    // Never past 60 s.
    let (mut hub, _) = restarting(&dir, 300, 1, Duration::ZERO);
    let out = frames(&ctx, &mut hub, vec![]);
    assert!(drawn(&out).iter().any(|s| s.contains("Restarting in 60 s")));

    // Closed to the tray: the countdown asks for no frame (#935, #967).
    let (mut hub, _) = restarting(&dir, 8, 2, Duration::ZERO);
    hub.shared.hidden.store(true, Ordering::Release);
    let out = frames(&ctx, &mut hub, vec![]);
    assert_eq!(repaint_delay(&out), Duration::MAX);

    // Back: the bar goes, with no message.
    let (mut hub, _) = restarting(&dir, 8, 2, Duration::ZERO);
    let _ = frames(&ctx, &mut hub, vec![]);
    hub.panels
        .set_fact(&format!("module.{SUP}.restart"), serde_json::Value::Null);
    hub.panels
        .set_fact(&format!("module.{SUP}.state"), serde_json::json!("running"));
    // Registered again under its id: the manifest's name still wins.
    hub.panels.register(SUP, SUP, None, &params("art", "Art"));
    let out = frames(&ctx, &mut hub, vec![]);
    let t = drawn(&out);
    assert!(
        !t.iter()
            .any(|s| s.contains("stopped unexpectedly") || s.contains("Restarting")),
        "{t:?}"
    );
    assert_eq!(repaint_delay(&out), Duration::MAX);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_crash_bar_is_announced_once_and_the_countdown_never() {
    let ctx = ctx();
    ctx.enable_accesskit();
    let dir = temp_dir("live");
    let (mut hub, _) = restarting(&dir, 8, 2, Duration::ZERO);
    let live = |out: &egui::FullOutput| -> Vec<String> {
        out.platform_output
            .accesskit_update
            .as_ref()
            .map(|u| {
                u.nodes
                    .iter()
                    .filter(|(_, n)| n.live().is_some_and(|l| l != egui::accesskit::Live::Off))
                    .map(|(_, n)| n.label().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default()
    };
    let first = live(&frames(&ctx, &mut hub, vec![]));
    assert_eq!(
        first,
        vec!["Art stopped unexpectedly, restarting".to_string()]
    );
    // Two seconds on: the countdown moved, the live region's words didn't.
    hub.panels
        .set_restart_since(SUP, std::time::Instant::now() - Duration::from_secs(2));
    let later = live(&frames(&ctx, &mut hub, vec![]));
    assert_eq!(later, first);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_stopped_card_offers_one_step_and_its_button_has_the_focus() {
    let ctx = ctx();
    let dir = temp_dir("card");
    for (step, prev, main, line, asked) in [
        ("start-again", None, "Start again", None, "start-again"),
        (
            "defaults",
            None,
            "Start with default settings",
            Some("Starting again didn't help last time."),
            "defaults",
        ),
        (
            "go-back",
            Some("0.4.2"),
            "Go back to 0.4.2",
            Some("Art 0.4.2 worked before."),
            "go-back",
        ),
        ("last", None, "Turn off Art", None, "turn-off"),
    ] {
        let (mut hub, rec) = stopped(&dir, step, prev);
        let out = frames(&ctx, &mut hub, vec![]);
        let t = drawn(&out);
        assert!(
            t.iter().any(|s| s == "\u{26A0} Stopped after 5 crashes"),
            "{t:?}"
        );
        assert!(t.iter().any(|s| s == "Art crashed 5 times in 10 minutes."));
        assert!(t.iter().any(|s| s == main), "{step}: {t:?}");
        if let Some(l) = line {
            assert!(t.iter().any(|s| s == l), "{step}: {t:?}");
        }
        // One main button: the other steps aren't offered.
        for other in ["Start again", "Start with default settings", "Turn off Art"] {
            if other != main {
                assert!(!t.iter().any(|s| s == other), "{step} offers {other}");
            }
        }
        // Copy diagnostics is last.
        let copy = text_x(&out, "Copy diagnostics").unwrap();
        assert!(copy > text_x(&out, main).unwrap(), "{step}");
        // Esc does nothing: the main button keeps the focus, and Enter presses it.
        let _ = frames(&ctx, &mut hub, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(rec.0.lock().unwrap().is_empty());
        assert_eq!(hub.tabs.len(), 2, "Esc closed something");
        let _ = frames(&ctx, &mut hub, vec![key(Key::Enter, Modifiers::NONE)]);
        assert_eq!(
            *rec.0.lock().unwrap(),
            vec![format!("{asked} {SUP}")],
            "{step}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// #1553: while the Off is saving, the card's buttons do nothing.
#[test]
fn a_saving_off_card_takes_no_second_choice() {
    use crate::modules_list::TURN_OFF;
    use hideout_supervisor::words::{off_unsaved_line, OffUnsaved};
    let ctx = ctx();
    let dir = temp_dir("off-saving");
    let (mut hub, rec) = supervised(
        &dir,
        &[
            ("state", serde_json::json!("off")),
            ("off", serde_json::json!(OffUnsaved::Saving.id())),
        ],
    );
    let folder = hub.shared.paths.root.display().to_string();
    let line = off_unsaved_line(OffUnsaved::Saving, &folder);
    let t = drawn(&frames(&ctx, &mut hub, vec![]));
    for s in [line.as_str(), TURN_OFF] {
        assert!(t.iter().any(|d| d == s), "{s:?}: {t:?}");
    }
    // Enter would press the main button, were it enabled.
    let _ = frames(&ctx, &mut hub, vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(rec.0.lock().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// #1553: an app stopped with its Off not saved has its own card and is never drawn Off.
/// **Turn off** (focused) saves it again; **Start again** turns it on, and a refusal shows its
/// line, announced.
#[test]
fn an_unsaved_off_card_offers_turn_off_and_start_again() {
    use crate::modules_list::{START_AGAIN_ON, TURN_OFF};
    use hideout_supervisor::words::{off_unsaved_line, OffUnsaved, START_AGAIN_BUSY};
    fn at(out: &egui::FullOutput, text: &str) -> egui::Pos2 {
        fn walk(s: &epaint::Shape, text: &str) -> Option<egui::Pos2> {
            match s {
                epaint::Shape::Text(t) if t.galley.text() == text => Some(t.pos),
                epaint::Shape::Vec(all) => all.iter().find_map(|s| walk(s, text)),
                _ => None,
            }
        }
        let pos = out.shapes.iter().find_map(|c| walk(&c.shape, text));
        pos.expect(text) + egui::vec2(4.0, 4.0)
    }
    fn said(out: &egui::FullOutput) -> Vec<String> {
        let nodes = &out.platform_output.accesskit_update.as_ref().unwrap().nodes;
        nodes
            .iter()
            .filter(|(_, n)| n.live() == Some(egui::accesskit::Live::Polite))
            .filter_map(|(_, n)| n.label().map(String::from))
            .collect()
    }
    let ctx = ctx();
    ctx.enable_accesskit();
    let dir = temp_dir("off-unsaved");
    let (mut hub, rec) = supervised(
        &dir,
        &[
            ("state", serde_json::json!("off")),
            ("off", serde_json::json!(OffUnsaved::Busy.id())),
        ],
    );
    let folder = hub.shared.paths.root.display().to_string();
    let line = off_unsaved_line(OffUnsaved::Busy, &folder);
    let out = frames(&ctx, &mut hub, vec![]);
    let t = drawn(&out);
    for s in ["Art isn't running", line.as_str(), TURN_OFF, START_AGAIN_ON] {
        assert!(t.iter().any(|d| d == s), "{s:?}: {t:?}");
    }
    assert!(said(&out).contains(&line), "{:?}", said(&out));
    let i = hub.tabs.position(&TabId::panel(SUP, "art")).unwrap();
    assert!(hub.look(i).state != TabState::Off);

    // The main button has the focus.
    let _ = frames(&ctx, &mut hub, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(*rec.0.lock().unwrap(), vec![format!("turn-off {SUP}")]);

    // Start again, refused.
    *rec.1.lock().unwrap() = Some(START_AGAIN_BUSY.into());
    let pos = at(&out, START_AGAIN_ON);
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let _ = frames(&ctx, &mut hub, vec![Event::PointerMoved(pos)]);
    let _ = frames(&ctx, &mut hub, vec![button(true)]);
    let _ = frames(&ctx, &mut hub, vec![button(false)]);
    let out = frames(&ctx, &mut hub, vec![]);
    assert_eq!(
        *rec.0.lock().unwrap(),
        vec![format!("turn-off {SUP}"), format!("turn-on {SUP}")]
    );
    assert!(
        drawn(&out).iter().any(|d| d == START_AGAIN_BUSY),
        "{:?}",
        drawn(&out)
    );
    assert!(said(&out).iter().any(|d| d == START_AGAIN_BUSY));

    // Off saved: the card goes, and its refusal with it.
    hub.panels
        .set_fact(&format!("module.{SUP}.off"), serde_json::Value::Null);
    let t = drawn(&frames(&ctx, &mut hub, vec![]));
    assert!(!t.iter().any(|d| d == START_AGAIN_BUSY), "{t:?}");
    assert!(!t.iter().any(|d| d == "Art isn't running"), "{t:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #1553: the Apps row, the tab card and the done card of an app stopped with its Off not saved,
/// both themes (`HIDEOUT_REVIEW_DIR`, files `ux-1553-*.png`).
#[test]
fn renders_the_unsaved_off_surfaces_for_review() {
    use crate::done_card::{card_ui, Done, Inputs};
    use crate::modules_list::{off_unsaved_words, page_ui, row, Installed};
    use hideout_supervisor::words::OffUnsaved;
    let fact = |k: &str| -> Option<serde_json::Value> {
        match k {
            "module.art.state" => Some("off".into()),
            "module.art.off" => Some(OffUnsaved::Busy.id().into()),
            _ => None,
        }
    };
    let app = Installed {
        id: "art".into(),
        name: "Art".into(),
        version: "1.0.0".into(),
        enabled: true,
        dev: false,
        dev_folder: None,
        adopted: false,
    };
    let mut done = Done::default();
    done.show_for("art");
    for (dark, theme, tag) in [
        (true, ThemeChoice::Dark, "dark"),
        (false, ThemeChoice::Light, "light"),
    ] {
        let t = crate::theme::tokens(dark);
        let mut r = row(&app, &fact, None);
        off_unsaved_words(&mut r, r"C:\Hideout");
        let rows = [r];
        let Some(rgba) = rasterise_in(theme, 1000, 260, Vec::new(), |c| {
            egui::CentralPanel::default().show(c, |ui| {
                page_ui(ui, &t, &rows, None);
            });
        }) else {
            eprintln!("no system font; render test skipped");
            return;
        };
        save_png(&format!("ux-1553-apps-row-{tag}.png"), 1000, 260, rgba);

        let dir = temp_dir("off-unsaved-png");
        let (mut hub, _) = supervised(
            &dir,
            &[
                ("state", serde_json::json!("off")),
                ("off", serde_json::json!(OffUnsaved::Busy.id())),
            ],
        );
        if let Some(rgba) = rasterise_in(theme, 1100, 520, Vec::new(), |c| hub.frame(c)) {
            save_png(&format!("ux-1553-tab-card-{tag}.png"), 1100, 520, rgba);
        }
        let _ = std::fs::remove_dir_all(&dir);

        if let Some(rgba) = rasterise_in(theme, 760, 200, Vec::new(), |c| {
            egui::CentralPanel::default().show(c, |ui| {
                let i = Inputs {
                    name: "Art",
                    facts: &fact,
                    identify: None,
                    hint: None,
                    has_page: true,
                    sharing_open: false,
                    more: Vec::new(),
                    search_stop: false,
                };
                if let Some(card) = done.card(&i) {
                    card_ui(ui, &t, &card);
                }
            });
        }) {
            save_png(&format!("ux-1553-done-card-{tag}.png"), 760, 200, rgba);
        }
    }
}

#[test]
fn a_launch_failure_reads_couldnt_start() {
    let ctx = ctx();
    let dir = temp_dir("couldnt");
    let (mut hub, rec) = launch_failed(&dir, words::DIDNT_START);
    let t = drawn(&frames(&ctx, &mut hub, vec![]));
    assert!(
        t.iter().any(|s| s == "\u{26A0} Couldn't start Art"),
        "{t:?}"
    );
    assert!(t.iter().any(|s| s == words::DIDNT_START));
    let i = hub.tabs.position(&TabId::panel(SUP, "art")).unwrap();
    assert_eq!(
        hub.look(i).state,
        TabState::Stopped("Couldn't start Art".into())
    );
    assert!(rec.0.lock().unwrap().is_empty());
    // Without the fact it is the install failure's words.
    hub.panels
        .set_fact(&format!("module.{SUP}.failed"), serde_json::Value::Null);
    assert_eq!(
        hub.look(i).state,
        TabState::Stopped("Couldn't install or update".into())
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// "Never shown" (docs/hideout-supervisor-ux.md) over every string the supervisor's surfaces
/// draw: words.rs, `state_words`, the tab lines, and what the frames really drew in each state.
/// No module id, state id, error id, pid or hash.
#[test]
fn no_drawn_string_shows_an_id() {
    let ctx = ctx();
    let dir = temp_dir("never");
    let mut all = words::every_string();
    for s in [
        "starting",
        "updating",
        "restarting",
        "crash-stopped",
        "crash-looped",
        "waiting",
        "needs-hub",
        "install-failed",
        "off",
        "running",
        "revoked",
    ] {
        all.push(hideout_panels::state_words(s).into());
    }
    let mut hubs = vec![
        withdrawn(&dir, "", None, Some("0.4.2")).0,
        withdrawn(&dir, "", Some("checking"), None).0,
        withdrawn(&dir, "", Some("none"), None).0,
        withdrawn(&dir, "", Some("failed"), None).0,
        restarting(&dir, 8, 2, Duration::from_secs(1)).0,
        restarting(&dir, 1, 4, Duration::from_secs(9)).0,
        launch_failed(&dir, words::FILES_DONT_MATCH).0,
    ];
    for (step, prev) in [
        ("start-again", None),
        ("defaults", None),
        ("go-back", Some("0.4.2")),
        ("last", None),
    ] {
        hubs.push(stopped(&dir, step, prev).0);
    }
    for mut hub in hubs {
        all.extend(drawn(&frames(&ctx, &mut hub, vec![])));
        for i in 0..hub.tabs.len() {
            let l = hub.look(i);
            all.push(l.tooltip());
            all.push(l.accessible_name());
        }
    }
    let mut never: Vec<&str> = words::NEVER_SHOWN.to_vec();
    never.extend([SUP, "go-back", "start-again", "recovery", "State:"]);
    for s in &all {
        for n in &never {
            assert!(
                !s.to_lowercase().contains(&n.to_lowercase()),
                "{s:?} shows {n:?}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The withdrawn card (#1026, docs/hideout-revoked-ux.md): title with the version, Hideout's
/// line, the publisher's note cleaned and capped, Check for updates focused (Enter presses
/// it), Go back only with a version, Turn off, Copy diagnostics last.
#[test]
fn the_withdrawn_card_offers_its_ways_out() {
    let ctx = ctx();
    let dir = temp_dir("withdrawn");
    let note = long_note();
    let (mut hub, rec) = withdrawn(&dir, &note, None, Some("0.4.2"));
    let out = frames(&ctx, &mut hub, vec![]);
    let t = drawn(&out);
    assert!(
        t.iter().any(|s| s == "\u{26A0} Art 0.5.0 was withdrawn"),
        "{t:?}"
    );
    assert!(t.iter().any(|s| s == words::WITHDRAWN_LINE));
    assert!(t.iter().any(|s| s == words::PUBLISHERS_NOTE));
    let shown = t
        .iter()
        .find(|s| s.starts_with('\u{201C}'))
        .expect("the note is drawn");
    let inner = shown
        .trim_start_matches('\u{201C}')
        .trim_end_matches('\u{201D}');
    assert_eq!(inner, words::clean_note(&note));
    assert!(inner.chars().count() <= words::NOTE_MAX && inner.ends_with('\u{2026}'));
    assert!(!inner.contains('\u{202e}') && !inner.contains('\n') && !inner.contains('\u{200b}'));
    for b in [
        "Check for updates",
        "Go back to 0.4.2",
        "Turn off Art",
        "Copy diagnostics",
    ] {
        assert!(t.iter().any(|s| s == b), "{b}: {t:?}");
    }
    // Never Start again or Turn on.
    assert!(
        !t.iter().any(|s| s == "Start again" || s == "Turn on"),
        "{t:?}"
    );
    let x = |s| text_x(&out, s).unwrap();
    assert!(x("Check for updates") < x("Go back to 0.4.2"));
    assert!(x("Go back to 0.4.2") < x("Turn off Art"));
    // The tab: the red mark and "withdrawn by its publisher".
    let art = hub.tabs.position(&TabId::panel(SUP, "art")).unwrap();
    assert!(hub.look(art).tooltip().contains(words::WITHDRAWN_TAB));
    assert_eq!(hub.look(art).shown(), crate::tabs::Shown::Stopped);
    // Esc does nothing; Enter presses the focused Check for updates.
    let _ = frames(&ctx, &mut hub, vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(rec.0.lock().unwrap().is_empty());
    let _ = frames(&ctx, &mut hub, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(*rec.0.lock().unwrap(), [format!("check {SUP}")]);

    // No note: the note lines are left out. No previous version: no Go back.
    let (mut hub, _) = withdrawn(&dir, " \u{200b}\n ", None, None);
    let t = drawn(&frames(&ctx, &mut hub, vec![]));
    assert!(!t.iter().any(|s| s == words::PUBLISHERS_NOTE), "{t:?}");
    assert!(!t.iter().any(|s| s.starts_with("Go back")), "{t:?}");

    // Checking: the button reads Checking… and the status line names the source.
    let (mut hub, rec) = withdrawn(&dir, "", Some("checking"), None);
    let t = drawn(&frames(
        &ctx,
        &mut hub,
        vec![key(Key::Enter, Modifiers::NONE)],
    ));
    assert!(t.iter().any(|s| s == words::CHECKING), "{t:?}");
    assert!(
        t.iter().any(|s| s == "Checking Art's source\u{2026}"),
        "{t:?}"
    );
    assert!(!t.iter().any(|s| s == "Check for updates"));
    assert!(rec.0.lock().unwrap().is_empty(), "pressed while checking");
    for (check, line) in [
        ("none", words::NOTHING_NEWER),
        ("failed", words::COULDNT_CHECK),
    ] {
        let (mut hub, _) = withdrawn(&dir, "", Some(check), None);
        let t = drawn(&frames(&ctx, &mut hub, vec![]));
        assert!(t.iter().any(|s| s == line), "{check}: {t:?}");
    }

    // Turned off: "Off · 0.5.0 was withdrawn" and Check for updates, never Turn on.
    let (mut hub, rec) = withdrawn(&dir, &note, None, None);
    hub.panels
        .set_fact(&format!("module.{SUP}.state"), serde_json::json!("off"));
    let t = drawn(&frames(&ctx, &mut hub, vec![]));
    assert!(
        t.iter().any(|s| s == "Off \u{b7} 0.5.0 was withdrawn"),
        "{t:?}"
    );
    assert!(t.iter().any(|s| s == "Check for updates"));
    assert!(
        !t.iter()
            .any(|s| s == "Turn on" || s == words::PUBLISHERS_NOTE),
        "{t:?}"
    );
    let _ = frames(&ctx, &mut hub, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(*rec.0.lock().unwrap(), [format!("check {SUP}")]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The note is on the card only: never in the tab's tooltip or accessible name, and never in
/// the live announcement.
#[test]
fn the_publishers_note_stays_on_the_card() {
    let ctx = ctx();
    ctx.enable_accesskit();
    let dir = temp_dir("withdrawn-note");
    let (mut hub, _) = withdrawn(&dir, "Secret words", None, None);
    let out = frames(&ctx, &mut hub, vec![]);
    let art = hub.tabs.position(&TabId::panel(SUP, "art")).unwrap();
    let l = hub.look(art);
    assert!(!l.tooltip().contains("Secret") && !l.accessible_name().contains("Secret"));
    let live: Vec<String> = out
        .platform_output
        .accesskit_update
        .iter()
        .flat_map(|u| u.nodes.iter())
        .filter(|(_, n)| n.live().is_some_and(|l| l != egui::accesskit::Live::Off))
        .filter_map(|(_, n)| n.label().map(String::from))
        .collect();
    assert!(
        live.iter()
            .any(|s| s == "Art 0.5.0 was withdrawn by its publisher and stopped"),
        "{live:?}"
    );
    assert!(live.iter().all(|s| !s.contains("Secret")), "{live:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The check ends: Check for updates has the focus again (the disabled "Checking…" button
/// dropped it), on the card and on the Off card; never when the user moved the focus to another
/// button meanwhile (#1048 review nit 1).
#[test]
fn check_for_updates_takes_the_focus_back_when_the_check_ends() {
    let ctx = ctx();
    ctx.enable_accesskit();
    let dir = temp_dir("withdrawn-refocus");
    let check = format!("module.{SUP}.check");
    for off in [false, true] {
        let (mut hub, _) = withdrawn(&dir, "", None, None);
        if off {
            hub.panels
                .set_fact(&format!("module.{SUP}.state"), serde_json::json!("off"));
        }
        let out = frames(&ctx, &mut hub, vec![]);
        assert_eq!(
            focused_label(&out).as_deref(),
            Some("Check for updates"),
            "off {off}"
        );
        hub.panels.set_fact(&check, serde_json::json!("checking"));
        let out = frames(&ctx, &mut hub, vec![]);
        assert_ne!(
            focused_label(&out).as_deref(),
            Some("Check for updates"),
            "off {off}"
        );
        hub.panels.set_fact(&check, serde_json::json!("none"));
        let out = frames(&ctx, &mut hub, vec![]);
        assert_eq!(
            focused_label(&out).as_deref(),
            Some("Check for updates"),
            "off {off}"
        );
    }

    // Moved to Turn off while checking: it stays there when the check ends.
    let (mut hub, _) = withdrawn(&dir, "", None, None);
    let _ = frames(&ctx, &mut hub, vec![]);
    hub.panels.set_fact(&check, serde_json::json!("checking"));
    let mut out = frames(&ctx, &mut hub, vec![]);
    for _ in 0..40 {
        if focused_label(&out).as_deref() == Some("Turn off Art") {
            break;
        }
        out = frames(&ctx, &mut hub, vec![key(Key::Tab, Modifiers::NONE)]);
    }
    assert_eq!(focused_label(&out).as_deref(), Some("Turn off Art"));
    hub.panels.set_fact(&check, serde_json::json!("failed"));
    let out = frames(&ctx, &mut hub, vec![]);
    assert_eq!(focused_label(&out).as_deref(), Some("Turn off Art"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The withdrawn, Off and stopped cards are regions named by their titles (#1048 review nit 2).
#[test]
fn the_cards_are_regions_named_by_their_titles() {
    let ctx = ctx();
    ctx.enable_accesskit();
    let dir = temp_dir("card-regions");
    let regions = |out: &egui::FullOutput| -> Vec<String> {
        out.platform_output
            .accesskit_update
            .iter()
            .flat_map(|u| u.nodes.iter())
            .filter(|(_, n)| n.role() == egui::accesskit::Role::Region)
            .filter_map(|(_, n)| n.label().map(String::from))
            .collect()
    };
    let (mut hub, _) = withdrawn(&dir, "Secret words", None, None);
    let r = regions(&frames(&ctx, &mut hub, vec![]));
    assert!(r.iter().any(|s| s == "Art 0.5.0 was withdrawn"), "{r:?}");
    assert!(r.iter().all(|s| !s.contains("Secret")), "{r:?}");
    hub.panels
        .set_fact(&format!("module.{SUP}.state"), serde_json::json!("off"));
    let r = regions(&frames(&ctx, &mut hub, vec![]));
    assert!(
        r.iter().any(|s| s == "Off \u{b7} 0.5.0 was withdrawn"),
        "{r:?}"
    );
    let (mut hub, _) = stopped(&dir, "start-again", None);
    let r = regions(&frames(&ctx, &mut hub, vec![]));
    assert!(r.iter().any(|s| s == words::STOPPED), "{r:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The tray tile's withdrawn words are the supervisor's: hideout-panels can't depend on the
/// supervisor, so this keeps the two from drifting apart (#1048 review nit 3).
#[test]
fn the_tray_tile_says_the_supervisors_withdrawn_words() {
    assert_eq!(hideout_panels::tray::TILE_WITHDRAWN, words::TILE_WITHDRAWN);
}

/// Review renders (#1026): the withdrawn card with a long note, with none and no previous
/// version, while checking, after nothing newer, and turned off.
#[test]
fn renders_the_withdrawn_states_for_review() {
    let dir = temp_dir("png-withdrawn");
    let note = long_note();
    type Make<'a> = Box<dyn Fn() -> Hub + 'a>;
    let shots: Vec<(&str, Make)> = vec![
        (
            "built-withdrawn-card.png",
            Box::new(|| withdrawn(&dir, &note, None, Some("0.4.2")).0),
        ),
        (
            "built-withdrawn-no-note-no-previous.png",
            Box::new(|| withdrawn(&dir, "", None, None).0),
        ),
        (
            "built-withdrawn-checking.png",
            Box::new(|| withdrawn(&dir, &note, Some("checking"), Some("0.4.2")).0),
        ),
        (
            "built-withdrawn-nothing-newer.png",
            Box::new(|| withdrawn(&dir, &note, Some("none"), Some("0.4.2")).0),
        ),
        (
            "built-withdrawn-off.png",
            Box::new(|| {
                let (mut hub, _) = withdrawn(&dir, &note, None, None);
                hub.panels
                    .set_fact(&format!("module.{SUP}.state"), serde_json::json!("off"));
                hub
            }),
        ),
    ];
    for (name, make) in shots {
        let mut hub = make();
        let Some(rgba) = render(&mut hub, 1100, 520, |_| {}) else {
            eprintln!("no system font; withdrawn review skipped");
            return;
        };
        save_png(name, 1100, 520, rgba);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review renders (#983): the restarting page, the stopped card at each ladder step and the
/// no-previous-version last step, Couldn't start, and the tray glyphs.
#[test]
fn renders_the_supervisor_states_for_review() {
    let dir = temp_dir("png-sup");
    type Make<'a> = Box<dyn Fn() -> Hub + 'a>;
    let shots: Vec<(&str, Make)> = vec![
        (
            "built-sup-restarting.png",
            Box::new(|| restarting(&dir, 8, 2, Duration::from_millis(3500)).0),
        ),
        (
            "built-sup-restarting-0s.png",
            Box::new(|| restarting(&dir, 1, 4, Duration::from_secs(3)).0),
        ),
        (
            "built-sup-stopped-1-start-again.png",
            Box::new(|| stopped(&dir, "start-again", Some("0.4.2")).0),
        ),
        (
            "built-sup-stopped-2-defaults.png",
            Box::new(|| stopped(&dir, "defaults", Some("0.4.2")).0),
        ),
        (
            "built-sup-stopped-3-go-back.png",
            Box::new(|| stopped(&dir, "go-back", Some("0.4.2")).0),
        ),
        (
            "built-sup-stopped-3-last-no-previous.png",
            Box::new(|| stopped(&dir, "last", None).0),
        ),
        (
            "built-sup-couldnt-start.png",
            Box::new(|| launch_failed(&dir, words::FILES_DONT_MATCH).0),
        ),
    ];
    for (name, make) in shots {
        let mut hub = make();
        let Some(rgba) = render(&mut hub, 1100, 520, |_| {}) else {
            eprintln!("no system font; supervisor review skipped");
            return;
        };
        save_png(name, 1100, 520, rgba);
    }
    // The tray icon at 4x: normal, a red dot (stopped, needs a newer Hideout), amber (safe
    // mode), paused.
    let states = [
        crate::icon::State::Normal,
        crate::icon::State::NeedsYou,
        crate::icon::State::SafeMode,
        crate::icon::State::Paused,
    ];
    let (s, pad) = (128u32, 16u32);
    let w = states.len() as u32 * (s + pad) + pad;
    let h = s + 2 * pad;
    let mut img = vec![0u8; (w * h * 4) as usize];
    for p in img.chunks_mut(4) {
        p.copy_from_slice(&[0x20, 0x1d, 0x1b, 0xff]);
    }
    for (i, st) in states.iter().enumerate() {
        let g = crate::icon::rgba(s, *st);
        let x0 = pad + i as u32 * (s + pad);
        for y in 0..s {
            for x in 0..s {
                let src = &g[((y * s + x) * 4) as usize..][..4];
                let a = src[3] as u32;
                let d = &mut img[(((y + pad) * w + x0 + x) * 4) as usize..][..4];
                for k in 0..3 {
                    d[k] = ((src[k] as u32 * a + d[k] as u32 * (255 - a)) / 255) as u8;
                }
            }
        }
    }
    save_png("built-sup-tray-icons.png", w, h, img);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review renders (#1640): the cards of a copy its source no longer lists, or can't be asked
/// about now.
#[test]
fn renders_the_unlisted_copy_states_for_review() {
    let dir = temp_dir("png-unlisted");
    let with = |kind: &str, (mut hub, _): (Hub, Asked)| {
        hub.panels
            .set_fact(&format!("module.{SUP}.{kind}"), serde_json::json!("0.4.2"));
        hub
    };
    let searched = words::cant_go_back_try("0.4.2");
    let unasked = words::cant_check_back_try("0.4.2");
    let shots = [
        (
            "ux-1640-proposed-crash-stopped.png",
            with("unlisted", stopped(&dir, "last", None)),
        ),
        (
            "ux-1640-proposed-withdrawn.png",
            with("unlisted", withdrawn(&dir, &long_note(), None, None)),
        ),
        (
            "ux-1640-proposed-launch-refusal.png",
            launch_failed(&dir, words::NOT_LISTED).0,
        ),
        (
            "ux-1640-proposed-crash-stopped-unchecked.png",
            with("unchecked", stopped(&dir, "last", None)),
        ),
        (
            "ux-1640-proposed-withdrawn-unchecked.png",
            with("unchecked", withdrawn(&dir, &long_note(), None, None)),
        ),
        (
            "ux-1640-proposed-needs-hub-unchecked.png",
            with("unchecked", states_surfaces::needs_hub(&dir, None)),
        ),
        (
            "ux-1640-proposed-quarantined-unlisted.png",
            with("unlisted", states_surfaces::quarantined(&dir, None)),
        ),
        (
            "ux-1640-proposed-quarantined-unchecked.png",
            with("unchecked", states_surfaces::quarantined(&dir, None)),
        ),
        (
            "ux-1640-proposed-launch-refusal-unchecked.png",
            launch_failed(&dir, words::NOT_CHECKED).0,
        ),
        (
            "ux-1640-proposed-search-refusal.png",
            launch_failed(&dir, &searched).0,
        ),
        (
            "ux-1640-proposed-search-refusal-unchecked.png",
            launch_failed(&dir, &unasked).0,
        ),
    ];
    for (name, mut hub) in shots {
        let Some(rgba) = render(&mut hub, 1100, 520, |_| {}) else {
            eprintln!("no system font; unlisted copy review skipped");
            return;
        };
        save_png(name, 1100, 520, rgba);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Esc belongs to the palette (and the close dialog) when one is open over a stopped card: it
/// closes the palette, the card's button doesn't take the focus, and Enter presses nothing.
#[test]
fn esc_over_a_stopped_card_closes_the_palette_first() {
    let ctx = ctx();
    let dir = temp_dir("card-palette");
    let (mut hub, rec) = stopped(&dir, "last", None);
    let _ = frames(&ctx, &mut hub, vec![]);
    hub.palette.toggle();
    assert!(hub.palette.open);
    let _ = frames(&ctx, &mut hub, vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(!hub.palette.open, "Esc didn't close the palette");
    assert!(rec.0.lock().unwrap().is_empty());
    // The close dialog too: Esc keeps the tab open and presses no card button.
    hub.asking = Some(vec![TabId::panel(SUP, "art")]);
    hub.panels.set_badge(
        SUP,
        &UiBadge {
            panel: "art".into(),
            badge: Badge::Dirty,
            count: None,
        },
    );
    let _ = frames(&ctx, &mut hub, vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(hub.asking.is_none(), "Esc didn't answer the dialog");
    assert_eq!(hub.tabs.len(), 2);
    assert!(
        rec.0.lock().unwrap().is_empty(),
        "{:?}",
        rec.0.lock().unwrap()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Couldn't start has one main button, Try again, with the stopped card's focus and Esc rule.
#[test]
fn couldnt_start_focuses_try_again() {
    let ctx = ctx();
    let dir = temp_dir("couldnt-focus");
    let (mut hub, rec) = launch_failed(&dir, words::FILES_DONT_MATCH);
    let out = frames(&ctx, &mut hub, vec![]);
    assert!(text_x(&out, "Try again").unwrap() < text_x(&out, "Open log").unwrap());
    let _ = frames(&ctx, &mut hub, vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(rec.0.lock().unwrap().is_empty());
    let _ = frames(&ctx, &mut hub, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(*rec.0.lock().unwrap(), vec![format!("start-again {SUP}")]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Going to another page and back focuses the card's main button again.
#[test]
fn coming_back_to_a_stopped_page_focuses_its_button_again() {
    let ctx = ctx();
    let dir = temp_dir("card-return");
    let (mut hub, rec) = stopped(&dir, "start-again", None);
    let _ = frames(&ctx, &mut hub, vec![]);
    // The focus moves off the button (Tab), then the user goes to Modules and back.
    let _ = frames(&ctx, &mut hub, vec![key(Key::Tab, Modifiers::NONE)]);
    hub.open(TabId::page("modules"));
    let _ = frames(&ctx, &mut hub, vec![]);
    hub.open(TabId::panel(SUP, "art"));
    let _ = frames(&ctx, &mut hub, vec![]);
    let _ = frames(&ctx, &mut hub, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(*rec.0.lock().unwrap(), vec![format!("start-again {SUP}")]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_restarting_tab_says_which_crash_and_the_sidebar_marks_a_stopped_one() {
    let ctx = ctx();
    let dir = temp_dir("tab-words");
    let (hub, _) = restarting(&dir, 8, 2, Duration::ZERO);
    let i = hub.tabs.position(&TabId::panel(SUP, "art")).unwrap();
    assert_eq!(hub.look(i).tooltip(), "Art\nRestarting, try 3 of 5");
    // The sidebar entry of a stopped module carries the red mark and its words.
    ctx.enable_accesskit();
    let (mut hub, _) = stopped(&dir, "start-again", None);
    hub.open(TabId::page("modules"));
    let out = frames(&ctx, &mut hub, vec![]);
    assert!(drawn(&out).iter().any(|s| s == "\u{26A0}"));
    let names: Vec<String> = out
        .platform_output
        .accesskit_update
        .unwrap()
        .nodes
        .iter()
        .filter_map(|(_, n)| n.label().map(String::from))
        .collect();
    assert!(
        names.iter().any(|n| n == "Art, stopped after 5 crashes"),
        "{names:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_toast_icon_is_a_png_of_the_glyph() {
    let bytes = crate::icon::png(64, crate::icon::State::Normal);
    let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
    assert_eq!(img.dimensions(), (64, 64));
    assert_eq!(
        img.into_raw(),
        crate::icon::rgba(64, crate::icon::State::Normal)
    );
}
/// Lab capture (#1002), window-free. With the switch on and nothing asked, a frame carries no
/// read-back and asks for no repaint (the capture costs nothing while unused); an asked capture
/// adds exactly one read-back to that one frame; a flyout read-back asked while the flyout is
/// closed is dropped, not kept for later.
#[test]
fn a_capture_adds_one_readback_only_to_the_frame_that_answers_it() {
    use crate::capture::{Job, Slot};
    let ctx = ctx();
    let mut hub = hub_in(&temp_dir("cap"), None);
    let slot = Arc::new(Slot::default());
    hub.capture = Some(slot.clone());
    let readbacks = |out: &egui::FullOutput| {
        out.shapes
            .iter()
            .filter(|s| matches!(s.shape, epaint::Shape::Callback(_)))
            .count()
    };
    let run = |hub: &mut Hub| ctx.run(input(800.0, 600.0, vec![]), |c| hub.frame(c));
    for _ in 0..4 {
        let _ = run(&mut hub);
    }
    let out = run(&mut hub);
    assert_eq!(readbacks(&out), 0);
    let vp = &out.viewport_output[&egui::ViewportId::ROOT];
    assert_eq!(vp.repaint_delay, std::time::Duration::MAX);

    let (tx, rx) = std::sync::mpsc::channel();
    slot.put(Job {
        main: true,
        flyout: true,
        popouts: 0,
        shots: tx,
    });
    assert_eq!(
        readbacks(&run(&mut hub)),
        1,
        "the flyout is closed: main only"
    );
    assert_eq!(
        readbacks(&run(&mut hub)),
        0,
        "a later frame reads nothing back"
    );
    // Headless frames paint no callbacks; the frame holds the only sender left, in its shape.
    drop(rx);
}

/// The read-back's PNG writer on a real hub frame: rendered headless (as the review images
/// are), passed through `capture::write_png`, read back from disk unchanged and opaque.
#[test]
fn a_rendered_frame_goes_through_the_capture_png_writer() {
    let dir = temp_dir("cappng");
    let mut hub = mock_hub(&dir);
    let (w, h) = (960u32, 540u32);
    let Some(rgba) = render(&mut hub, w, h, |_| {}) else {
        eprintln!("no system font; capture png test skipped");
        return;
    };
    let pixels = rgba
        .chunks(4)
        .map(|p| Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3]))
        .collect();
    let image = egui::ColorImage::new([w as usize, h as usize], pixels);
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("capture.png");
    crate::capture::write_png(&out, &image).unwrap();
    assert!(!dir.join("capture.png.tmp").exists());
    let back = image::open(&out).unwrap().to_rgba8();
    assert_eq!(back.dimensions(), (w, h));
    for (a, b) in back.pixels().zip(rgba.chunks(4)) {
        assert_eq!(a.0, [b[0], b[1], b[2], 255]);
    }
    // The hub's accent survives the trip.
    assert!(back.pixels().any(|p| p.0[..3] == [0xff, 0x8a, 0x2a]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[path = "popout_tests.rs"]
mod popouts;

#[path = "shell_column_tests.rs"]
mod column_tests;

#[path = "workbench_review_tests.rs"]
mod workbench_review;

// Waiting, needs-hub, quarantined and the update states on every surface (#983, #1049).
#[path = "states_tests.rs"]
mod states_surfaces;

/// Lab control (#1003) through the real hub frame, window-free: `state` lists the tabs and the
/// active page as drawn, `key ctrl+tab` goes through the hub's own shortcut code, and
/// `focus <tab>` (an AccessKit click on the tab) switches back.
#[test]
fn lab_control_drives_the_tabs_through_the_hub_frame() {
    use crate::lab_control::{self, Lab};
    struct Host(egui::Context);
    impl lab_control::Host for Host {
        fn wake(&self) {
            self.0.request_repaint();
        }
        fn arm(&self) {
            self.0.enable_accesskit();
        }
        fn windows(&self) -> (bool, bool, bool) {
            (true, false, false)
        }
        fn post_tray(&self, _: u32) -> Result<(), String> {
            Err("no tray in tests".into())
        }
        fn close_main(&self) -> Result<(), String> {
            Ok(())
        }
        fn foreground(&self) -> &'static str {
            "main"
        }
        fn menu(&self) -> Option<Vec<lab_control::MenuItem>> {
            None
        }
        fn menu_key(&self, _: u16) -> Result<(), String> {
            Ok(())
        }
        fn menu_pick(&self, _: u32) -> Result<(), String> {
            Ok(())
        }
    }
    let ctx = ctx();
    let lab = Arc::new(Lab::new(flyout_id()));
    ctx.add_plugin(lab_control::Plugin::new(lab.clone(), || (true, false)));
    let dir = temp_dir("lab-control");
    let mut hub = hub_in(&dir, None);
    hub.open(TabId::page("settings"));
    let host = Arc::new(Host(ctx.clone()));
    let pass = |hub: &mut Hub| {
        let _ = ctx.run(input(960.0, 640.0, vec![]), |ctx| hub.frame(ctx));
    };
    // One request on a worker thread (as the pipe thread does) while this thread runs the hub's
    // passes.
    let ask = |hub: &mut Hub, line: &str| -> serde_json::Value {
        let worker = {
            let (lab, host, line) = (lab.clone(), host.clone(), line.to_string());
            std::thread::spawn(move || lab_control::answer(&line, &lab, &*host))
        };
        while !worker.is_finished() {
            pass(hub);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        pass(hub);
        let r = worker.join().unwrap();
        assert!(lab_control::answer_ok(&r), "{line}: {r}");
        serde_json::from_str(r.trim()).unwrap()
    };
    ask(&mut hub, "state");
    let s = ask(&mut hub, "state");
    let tabs: Vec<&str> = s["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(tabs.len(), 3, "{s}"); // Home, Modules, Settings: the rail's entries
    assert!(
        s["active_page"].as_str().unwrap().starts_with("Settings"),
        "{s}"
    );
    ask(&mut hub, "key ctrl+tab");
    let s = ask(&mut hub, "state");
    assert!(
        s["active_page"].as_str().unwrap().starts_with("Modules"),
        "{s}"
    );
    ask(&mut hub, "focus Settings");
    let s = ask(&mut hub, "state");
    assert!(
        s["active_page"].as_str().unwrap().starts_with("Settings"),
        "{s}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The Modules page's rows (#983, #1029) through the real hub frame, for review: every row
/// state the supervisor UX plan's column M names with its one main button, the needs-you rows
/// first and Off last; then the same hub in safe mode with the banner. No drawn id.
#[test]
fn renders_the_modules_page_for_review() {
    use crate::modules_list::{order, page_ui, row, Installed, Row};
    struct ModulesPage(Vec<Row>, bool);
    impl Page for ModulesPage {
        fn id(&self) -> &str {
            "hub.modules"
        }
        fn title(&self) -> &str {
            "Modules"
        }
        fn ui(&mut self, ui: &mut egui::Ui, t: &Tokens) {
            page_ui(
                ui,
                t,
                &self.0,
                self.1.then_some(hideout_supervisor::words::SAFE_MODE_LINE),
            );
        }
    }
    let facts: HashMap<String, serde_json::Value> = [
        ("module.m.beat.state", serde_json::json!("restarting")),
        ("module.m.chat.state", serde_json::json!("crash-stopped")),
        ("module.m.chat.recovery", serde_json::json!("defaults")),
        ("module.m.dock.state", serde_json::json!("install-failed")),
        ("module.m.dock.failed", serde_json::json!("launch")),
        ("module.m.lamp.state", serde_json::json!("starting")),
        ("module.m.art.state", serde_json::json!("running")),
        ("module.m.kiln.state", serde_json::json!("needs-hub")),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    let fact = |k: &str| facts.get(k).cloned();
    let m = |id: &str, name: &str, version: &str, enabled| Installed {
        adopted: false,
        dev: false,
        dev_folder: None,
        id: id.into(),
        name: name.into(),
        version: version.into(),
        enabled,
    };
    let rows: Vec<Row> = [
        (m("m.art", "Art", "0.5.0", true), None),
        (m("m.beat", "Beat", "1.2.0", true), Some((4, 2))),
        (m("m.chat", "Chat", "0.3.1", true), None),
        (m("m.dock", "Dock", "2.0.0", true), None),
        (m("m.lamp", "Lamp", "0.9.4", true), None),
        (m("m.notes", "Notes", "0.1.0", false), None),
        (m("m.kiln", "Kiln", "1.0.0", true), None),
    ]
    .iter()
    .map(|(i, r)| row(i, &fact, *r))
    .collect();
    let mut rows = rows;
    order(&mut rows);
    for r in &rows {
        let mut drawn = vec![r.state.clone(), r.label.clone()];
        drawn.extend(r.primary.iter().map(|p| p.label.clone()));
        for s in &drawn {
            for never in hideout_supervisor::words::NEVER_SHOWN {
                assert!(!s.contains(never), "{never} drawn: {s}");
            }
            assert!(!s.contains(&r.id), "{} drawn", r.id);
        }
    }
    let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        ["Chat", "Dock", "Kiln", "Art", "Beat", "Lamp", "Notes"]
    );
    // Safe mode: nothing started, every enabled module "On · not started in safe mode".
    let safe_facts = |k: &str| (k == "hub.safe_mode").then_some(serde_json::Value::Bool(true));
    let safe_rows: Vec<Row> = [
        m("m.art", "Art", "0.5.0", true),
        m("m.beat", "Beat", "1.2.0", true),
        m("m.notes", "Notes", "0.1.0", false),
    ]
    .iter()
    .map(|i| row(i, &safe_facts, None))
    .collect();
    let dir = temp_dir("png-modules");
    let paths = HubPaths::in_folder(&dir);
    let shared = Arc::new(Shared {
        paths,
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
    let pages: Vec<Box<dyn Page>> = vec![Box::new(ModulesPage(rows, false))];
    let mut hub = Hub::new(shared.clone(), pages, None, None);
    let Some(rgba) = render(&mut hub, 1000, 720, |_| {}) else {
        eprintln!("no system font; render test skipped");
        return;
    };
    save_png("built-modules-page.png", 1000, 720, rgba);
    let pages: Vec<Box<dyn Page>> = vec![Box::new(ModulesPage(safe_rows, true))];
    let mut hub = Hub::new(shared, pages, None, None);
    if let Some(rgba) = render(&mut hub, 1000, 640, |_| {}) {
        save_png("built-modules-safe-mode.png", 1000, 640, rgba);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Finding the app that breaks Hideout (#1033): a search whose view the test sets, and
/// whose buttons it records.
#[derive(Default)]
struct FakeFinder {
    view: Mutex<Option<hideout_supervisor::bisect::View>>,
    acts: Mutex<Vec<hideout_supervisor::bisect::Act>>,
}

impl Finder for FakeFinder {
    fn view(&self) -> Option<hideout_supervisor::bisect::View> {
        self.view.lock().unwrap().clone()
    }
    fn act(&self, act: hideout_supervisor::bisect::Act) {
        self.acts.lock().unwrap().push(act);
    }
    fn diagnostics(&self) -> String {
        "diagnostics".into()
    }
    fn set_waker(&self, _: Box<dyn Fn() + Send + Sync>) {}
}

/// Six modules, A–Z; `steps` moves the search on (`'f'` fine, `'c'` a close and the next
/// round, `'x'` a close only, `'q'` a clean quit, `'u'` an end it can't read).
fn search_after(steps: &str) -> hideout_supervisor::bisect::Search {
    use hideout_supervisor::bisect::{entries, Candidate, Exit, Search};
    let c: Vec<Candidate> = ["Art", "Beat", "Chat", "Dock", "Echo", "Fern"]
        .iter()
        .map(|n| Candidate {
            id: format!("m.{}", n.to_lowercase()),
            name: n.to_string(),
            needs: vec![],
        })
        .collect();
    let mut s = Search::new(entries(&c)).unwrap();
    for step in steps.chars() {
        match step {
            'f' => {
                s.fine(true);
            }
            'c' => {
                s.after_exit(Exit::Unclean);
                s.start_next();
            }
            'x' => s.after_exit(Exit::Unclean),
            'q' => s.after_exit(Exit::Clean),
            'u' => s.after_exit(Exit::Unknown),
            _ => unreachable!(),
        }
    }
    s
}

fn fake_finder(
    s: &hideout_supervisor::bisect::Search,
    seq: u64,
    previous: Option<&str>,
) -> Arc<FakeFinder> {
    let left =
        (s.phase == hideout_supervisor::bisect::Phase::Running).then_some(Duration::from_secs(239));
    let mut v = hideout_supervisor::bisect::view(s, left, previous);
    v.seq = seq;
    Arc::new(FakeFinder {
        view: Mutex::new(Some(v)),
        ..Default::default()
    })
}

/// The accessible tree's focused node's label.
fn focused_label(out: &egui::FullOutput) -> Option<String> {
    let u = out.platform_output.accesskit_update.as_ref()?;
    u.nodes
        .iter()
        .find(|(id, _)| *id == u.focus)
        .and_then(|(_, n)| n.label().map(String::from))
}

/// The bar is a landmark region named for the search and first in tab order (before the
/// sidebar); its words are said once in the polite live region; Tab then Enter is It's fine;
/// a round's bar takes no focus by itself (#1033, "Keyboard and screen reader").
#[test]
fn the_search_bar_is_a_landmark_first_in_tab_order_and_said_once() {
    use hideout_supervisor::bisect::{words as w, Act};
    let ctx = ctx();
    ctx.enable_accesskit();
    let dir = temp_dir("bisect-bar");
    let mut hub = hub_in(&dir, None);
    let f = fake_finder(&search_after("f"), 7, None);
    hub.search = Some(f.clone());
    let out = frames(&ctx, &mut hub, vec![]);
    let nodes = &out.platform_output.accesskit_update.as_ref().unwrap().nodes;
    assert!(
        nodes.iter().any(|(_, n)| n.role() == egui::accesskit::Role::Region
            && n.label() == Some(w::REGION)),
        "no landmark region"
    );
    let live: Vec<String> = nodes
        .iter()
        .filter(|(_, n)| n.live() == Some(egui::accesskit::Live::Polite))
        .filter_map(|(_, n)| n.label().map(String::from))
        .collect();
    assert_eq!(
        live,
        ["Round 1 was fine. Round 2 of 4 started. Dock and Echo are on."]
    );
    let t = drawn(&out);
    for s in [
        "Finding the app that breaks Hideout \u{b7} Round 2 of 4",
        "2 of 6 apps are on: Dock, Echo.",
        "This round ends in 4 min if Hideout stays open.",
    ] {
        assert!(t.iter().any(|x| x == s), "{s} not drawn: {t:?}");
    }
    assert_ne!(focused_label(&out).as_deref(), Some(w::ITS_FINE));
    // The first Tab lands on It's fine, before the sidebar's pages.
    let out = ctx.run(
        input(1100.0, 640.0, vec![key(Key::Tab, Modifiers::NONE)]),
        |c| hub.frame(c),
    );
    assert_eq!(focused_label(&out).as_deref(), Some(w::ITS_FINE));
    let out = ctx.run(
        input(1100.0, 640.0, vec![key(Key::Tab, Modifiers::NONE)]),
        |c| hub.frame(c),
    );
    assert_eq!(focused_label(&out).as_deref(), Some(w::IT_CLOSED));
    // Shift+Tab back, Enter: It's fine.
    let _ = ctx.run(
        input(1100.0, 640.0, vec![key(Key::Tab, Modifiers::SHIFT)]),
        |c| hub.frame(c),
    );
    let _ = ctx.run(
        input(1100.0, 640.0, vec![key(Key::Enter, Modifiers::NONE)]),
        |c| hub.frame(c),
    );
    let _ = ctx.run(input(1100.0, 640.0, vec![]), |c| hub.frame(c));
    assert_eq!(*f.acts.lock().unwrap(), [Act::Fine]);
    // The same view again is not said again.
    let before = hub.announce.as_ref().map(|a| a.n);
    let _ = frames(&ctx, &mut hub, vec![]);
    assert_eq!(hub.announce.as_ref().map(|a| a.n), before);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The between-rounds card, the questions and the result take the focus on their primary
/// button when they appear; Esc does nothing; Enter is the primary (#1033).
#[test]
fn a_search_card_focuses_its_primary_and_esc_does_nothing() {
    use hideout_supervisor::bisect::Act;
    let ctx = ctx();
    ctx.enable_accesskit();
    let dir = temp_dir("bisect-card");
    for (steps, primary, act) in [
        ("x", "Start round 2", Act::StartNext),
        ("q", "Go on with round 1", Act::GoOn),
        ("u", "It closed", Act::Closed),
        ("ccx", "Turn off Art", Act::TurnOff),
        ("ffff", "Start normally", Act::StartNormally),
        ("xx", "Copy diagnostics", Act::CopyDiagnostics),
    ] {
        let mut hub = hub_in(&dir, None);
        let s = search_after(steps);
        let f = fake_finder(&s, 3, None);
        hub.search = Some(f.clone());
        let out = frames(&ctx, &mut hub, vec![]);
        assert_eq!(
            focused_label(&out).as_deref(),
            Some(primary),
            "{steps}: {s:?}"
        );
        let out = ctx.run(
            input(1100.0, 640.0, vec![key(Key::Escape, Modifiers::NONE)]),
            |c| hub.frame(c),
        );
        assert_eq!(
            focused_label(&out).as_deref(),
            Some(primary),
            "{steps}: Esc"
        );
        assert!(f.acts.lock().unwrap().is_empty(), "{steps}: Esc acted");
        let _ = ctx.run(
            input(1100.0, 640.0, vec![key(Key::Enter, Modifiers::NONE)]),
            |c| hub.frame(c),
        );
        let _ = ctx.run(input(1100.0, 640.0, vec![]), |c| hub.frame(c));
        assert_eq!(*f.acts.lock().unwrap(), [act], "{steps}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The search through the real hub frame, for review (#1033, docs/hideout-safe-mode-ux.md):
/// the banner with the link, a round (bar, Modules rows, the lock line), between rounds, the
/// paused and asked questions and the three results.
#[test]
fn renders_the_search_for_review() {
    use crate::modules_list::{
        order, page_ui_with, row, search_words, Banner, Find, Installed, Row, Top,
    };
    use hideout_supervisor::bisect::{words as w, Search};
    struct ModulesPage(Vec<Row>, Top<'static>);
    impl Page for ModulesPage {
        fn id(&self) -> &str {
            "hub.modules"
        }
        fn title(&self) -> &str {
            "Modules"
        }
        fn ui(&mut self, ui: &mut egui::Ui, t: &Tokens) {
            page_ui_with(ui, t, &self.0, self.1);
        }
    }
    let safe = |k: &str| (k == "hub.safe_mode").then_some(serde_json::Value::Bool(true));
    let rows_for = |s: Option<&Search>| {
        let mut rows: Vec<Row> = ["Art", "Beat", "Chat", "Dock", "Echo", "Fern", "Notes"]
            .iter()
            .map(|n| {
                let m = Installed {
                    adopted: false,
                    dev: false,
                    dev_folder: None,
                    id: format!("m.{}", n.to_lowercase()),
                    name: n.to_string(),
                    version: "1.0.0".into(),
                    enabled: *n != "Notes",
                };
                let mut r = row(&m, &safe, None);
                if let Some(s) = s.filter(|s| s.active()) {
                    let on = s
                        .all_ids()
                        .contains(&m.id)
                        .then(|| s.on_ids().contains(&m.id));
                    search_words(&mut r, on);
                }
                r
            })
            .collect();
        order(&mut rows);
        rows
    };
    let dir = temp_dir("png-bisect");
    let shots: Vec<(&str, Option<Search>, Option<&str>)> = vec![
        ("built-bisect-banner.png", None, None),
        ("built-bisect-round.png", Some(search_after("f")), None),
        ("built-bisect-between.png", Some(search_after("x")), None),
        ("built-bisect-paused.png", Some(search_after("q")), None),
        ("built-bisect-asked.png", Some(search_after("u")), None),
        (
            "built-bisect-found.png",
            Some(search_after("ccx")),
            Some("0.4.2"),
        ),
        (
            "built-bisect-not-found.png",
            Some(search_after("ffff")),
            None,
        ),
        (
            "built-bisect-hideout-itself.png",
            Some(search_after("xx")),
            None,
        ),
    ];
    for (name, s, previous) in shots {
        let top = match &s {
            None => Top {
                banner: Some(Banner {
                    line: hideout_supervisor::words::SAFE_MODE_LINE,
                    note: Some(w::STOPPED),
                    find: Find::Link(w::FIND),
                }),
                locked: false,
                remove: None,
                stored: None,
                choice: Default::default(),
                no_choice: None,
                leftovers: None,
                can_remove: true,
            },
            Some(s) => Top {
                banner: None,
                locked: s.active(),
                remove: None,
                stored: None,
                choice: Default::default(),
                no_choice: None,
                leftovers: None,
                can_remove: true,
            },
        };
        let mut hub = hub_in(&dir, None);
        hub.pages = vec![Box::new(ModulesPage(rows_for(s.as_ref()), top))];
        hub.tabs = Tabs::default();
        hub.tabs.open(TabId::page("hub.modules"));
        if let Some(s) = &s {
            hub.search = Some(fake_finder(s, 1, previous));
        }
        let Some(rgba) = render(&mut hub, 1000, 760, |_| {}) else {
            eprintln!("no system font; render test skipped");
            return;
        };
        save_png(name, 1000, 760, rgba);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Set key (#991, #1087): while a Keys row waits for a key, the window's key presses are its:
/// Ctrl+W is refused (one modifier; it stays the apps') rather than closing the tab, and
/// Ctrl+Shift+W binds and is saved in `hideout.toml`'s `[keys]`. Esc ends the next capture.
#[test]
fn set_key_takes_the_press_from_the_window_and_saves_it() {
    let ctx = ctx();
    let dir = temp_dir("set-key");
    let mut hub = hub_in(&dir, None);
    hub.panels.set_manifest(keys_manifest());
    quiet_frame(&ctx, &mut hub, vec![]);
    let tabs = hub.tabs.len();
    let ctrl = Modifiers {
        ctrl: true,
        command: true,
        ..Modifiers::NONE
    };
    hub.panels.start_capture(SUP, "toggle");
    quiet_frame(&ctx, &mut hub, vec![key(Key::W, ctrl)]);
    assert_eq!(
        hub.tabs.len(),
        tabs,
        "Ctrl+W went to the row; no tab closed"
    );
    assert_eq!(hub.panels.key(SUP, "toggle"), None);
    assert_eq!(
        hub.panels.key_note(SUP, "toggle"),
        Some(hideout_panels::keys::NEEDS_MODIFIER)
    );
    quiet_frame(&ctx, &mut hub, vec![key(Key::W, ctrl | Modifiers::SHIFT)]);
    assert_eq!(hub.panels.key(SUP, "toggle"), Some("Ctrl+Shift+W"));
    assert_eq!(hub.panels.capturing(), None);
    let saved = Prefs::load(&hub.shared.paths.prefs_file()).0;
    assert_eq!(
        saved.keys.get(&format!("{SUP}/toggle")).map(String::as_str),
        Some("Ctrl+Shift+W")
    );
    hub.panels.start_capture(SUP, "toggle");
    quiet_frame(&ctx, &mut hub, vec![key(Key::Escape, Modifiers::NONE)]);
    assert_eq!(hub.panels.capturing(), None);
    assert_eq!(hub.panels.key(SUP, "toggle"), Some("Ctrl+Shift+W"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// `opens = "apps"` (v1.31): the Apps page, asked to focus Open on the app's own row.
#[test]
fn an_apps_target_opens_the_apps_page_at_the_apps_row() {
    let ctx = ctx();
    let dir = temp_dir("opens-apps");
    let mut hub = hub_in(&dir, None);
    let go = hideout_panels::Go::Open {
        module: SUP.into(),
        target: "apps".into(),
    };
    hub.go(&ctx, vec![go]);
    assert_eq!(hub.tabs.active_id(), Some(&TabId::page("hub.modules")));
    let row = ctx.data(|d| d.get_temp::<String>(crate::modules_list::focus_open_id()));
    assert_eq!(row.as_deref(), Some(SUP));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A module with one action, for the Set key tests.
fn keys_manifest() -> hideout_contract::module::Module {
    let toml = format!(
        r#"
id = "{SUP}"
name = "Art"
version = "0.5.0"
kind = "service"
family = "third-party"
hub = "1.0"
run = ["art.exe"]
description = "Art."

[[actions]]
id = "toggle"
name = "Toggle it"
"#
    );
    hideout_contract::module::Module::parse(&toml, &Default::default()).unwrap()
}

/// The capture ends when its row isn't on screen (#1087): a frame with another page up (the
/// module's page isn't drawn) ends it, so Ctrl+K and text fields work again.
#[test]
fn a_capture_ends_when_its_row_is_not_drawn() {
    let ctx = ctx();
    let dir = temp_dir("set-key-off");
    let mut hub = hub_in(&dir, None);
    hub.panels.set_manifest(keys_manifest());
    quiet_frame(&ctx, &mut hub, vec![]);
    hub.panels.start_capture(SUP, "toggle");
    // The active tab is a hub page, not the module's: the row isn't drawn. (The frame that
    // starts a capture counts as drawn: Set key was clicked in it.)
    quiet_frame(&ctx, &mut hub, vec![]);
    quiet_frame(&ctx, &mut hub, vec![]);
    assert_eq!(hub.panels.capturing(), None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review image of the Keys rows (#991): a bound key with Change and Remove, Set key, and a row
/// waiting for a key that was just refused, on the first real module with three actions.
#[test]
fn renders_the_keys_rows_for_review() {
    let (mut host, ids) = review_modules();
    let Some(id) = ids
        .iter()
        .find(|id| host.manifest(id).is_some_and(|m| m.actions.len() >= 3))
        .cloned()
    else {
        return;
    };
    let actions: Vec<String> = host
        .manifest(&id)
        .unwrap()
        .actions
        .iter()
        .map(|a| a.decl.id.clone())
        .collect();
    host.set_key(&id, &actions[0], Some("Ctrl+Shift+M".into()));
    host.start_capture(&id, &actions[2]);
    host.capture_press(hideout_panels::keys::Chord::press(Key::M, Modifiers::CTRL));
    host.set_fact(&format!("module.{id}.state"), serde_json::json!("running"));
    let Some(page) = host.navigate(&id, "page") else {
        return;
    };
    let (w, h) = (640u32, 260u32);
    let rgba = rasterise(w, h, |c| {
        egui::CentralPanel::default().show(c, |ui| {
            hideout_panels::page_sections_ui(&mut host, ui, &page)
        });
    })
    .unwrap();
    save_png("built-keys-rows.png", w, h, rgba);
}

/// Review image of the Settings page (#1087): Privacy with Forget seen apps (pressed, so its
/// line shows), then About.
#[test]
fn renders_the_settings_page_for_review() {
    let t = theme::tokens(true);
    let (w, h) = (720u32, 300u32);
    let rgba = rasterise(w, h, |c| {
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(t.bg.0, t.bg.1, t.bg.2))
                    .inner_margin(egui::Margin::same(24)),
            )
            .show(c, |ui| {
                crate::settings_view::settings_ui(ui, &t, "0.3.0", true);
            });
    })
    .unwrap();
    save_png("built-settings-page.png", w, h, rgba);
}

/// Review images of the Access page: a sensitive thing open, everyday things folded, both
/// themes, and the page with nothing asked (`built-access-*.png`).
#[test]
fn renders_the_access_page_for_review() {
    use crate::access_view::{access_ui, group, ThingGroup};
    use crate::permission_dialog::{Group, ItemWord, Section, SectionItem};
    use hideout_supervisor::contain::Held;

    let section = |id: &str, name: &str, items: &[(&str, &str, Group, ItemWord)]| Section {
        id: id.into(),
        name: name.into(),
        items: items
            .iter()
            .map(|(raw, line, group, word)| SectionItem {
                stream: None,
                raw: (*raw).into(),
                line: (*line).into(),
                group: *group,
                word: *word,
                answered: false,
            })
            .collect(),
        allowed_on: None,
        history: Vec::new(),
        kept_void: None,
        keep: None,
        can_change: true,
        note: None,
        held: Held::Off,
        info_held: hideout_supervisor::contain::Held::Unsaid,
    };
    let sections = [
        section(
            "m.mic",
            "Mic mute",
            &[
                (
                    "audio.inputs.mute",
                    "Mute and unmute your microphones",
                    Group::MakeChanges,
                    ItemWord::Allowed,
                ),
                (
                    "provide:tray.panel",
                    "What its tray tile shows",
                    Group::AnswerQuestions,
                    ItemWord::Allowed,
                ),
            ],
        ),
        section(
            "m.broadcast",
            "Broadcast status",
            &[
                (
                    "net.connect:127.0.0.1:4455",
                    "Connect to 127.0.0.1 port 4455 on this PC",
                    Group::Sensitive,
                    ItemWord::Allowed,
                ),
                (
                    "audio.inputs.read",
                    "See whether your microphones are muted",
                    Group::MakeChanges,
                    ItemWord::Waits,
                ),
                (
                    "apps.watch:obs64.exe",
                    "See whether obs64.exe is running",
                    Group::MakeChanges,
                    ItemWord::Off,
                ),
                ("net", "Go online", Group::Sensitive, ItemWord::Off),
            ],
        ),
        section(
            "m.keys",
            "Keyboard",
            &[
                (
                    "key.events",
                    "See the keys you press in every app",
                    Group::Sensitive,
                    ItemWord::Allowed,
                ),
                (
                    "lighting.write",
                    "Set the keyboard's lights",
                    Group::MakeChanges,
                    ItemWord::Allowed,
                ),
                (
                    "device.hid:keyboard",
                    "Talk to your keyboard (USB)",
                    Group::Sensitive,
                    ItemWord::Allowed,
                ),
                (
                    "secrets",
                    "Keep its own secrets",
                    Group::MakeChanges,
                    ItemWord::Allowed,
                ),
            ],
        ),
    ];
    let groups = group(&sections);
    // The same apps with the setting on and nothing that takes one out of it.
    let kept: Vec<Section> = sections
        .iter()
        .cloned()
        .map(|mut s| {
            let devices = s.items.iter().any(|i| i.raw.starts_with("device.hid:"));
            s.held = if devices {
                Held::ContainedDevices
            } else {
                Held::Contained
            };
            s
        })
        .collect();
    let kept = group(&kept);
    let none: Vec<ThingGroup> = Vec::new();
    let off = Some(false);
    for (dark, groups, contains, note, h, file) in [
        (true, &groups, off, None, 1250u32, "built-access-page.png"),
        (
            false,
            &groups,
            off,
            None,
            1250,
            "built-access-page-light.png",
        ),
        (
            true,
            &groups,
            off,
            Some("Turned off, but the change couldn't be saved."),
            1250,
            "built-access-page-note.png",
        ),
        (
            true,
            &kept,
            Some(true),
            None,
            1250,
            "built-access-page-on.png",
        ),
        (true, &none, off, None, 420, "built-access-empty.png"),
    ] {
        let t = theme::tokens(dark);
        let choice = if dark {
            ThemeChoice::Dark
        } else {
            ThemeChoice::Light
        };
        let w = 760u32;
        let rgba = rasterise_in(choice, w, h, Vec::new(), |c| {
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(t.bg.0, t.bg.1, t.bg.2))
                        .inner_margin(egui::Margin::same(24)),
                )
                .show(c, |ui| {
                    access_ui(ui, &t, groups, contains, note, false);
                });
        })
        .unwrap();
        save_png(file, w, h, rgba);
    }
}

/// Review images of the "Not limited" states (#1529), both themes
/// (`built-not-limited-*.png`): the Allow dialog with the setting off, with it on, with it on
/// while the app asks for a device, and with it on while it asks for the network and files; and
/// the Permissions section in each of those states. They go to `HIDEOUT_REVIEW_DIR`, or the
/// build's target folder without it.
#[test]
fn renders_the_not_limited_states_for_review() {
    use crate::permission_dialog::{
        Group, ItemWord, Keep, KeyboardChoice, ListItem, Reach, Section, SectionItem,
    };
    use crate::permission_dialog_ui::{perm_dialog_ui, section_ui};
    use hideout_supervisor::contain::Held;

    // (permission, the registry's line for it, its group)
    const EVERY: [(&str, &str, Group); 7] = [
        (
            "device.hid:keyboard",
            "Talk to your keyboard (USB)",
            Group::Sensitive,
        ),
        ("key.events", "See every key you press", Group::Sensitive),
        ("net", "Go online", Group::Sensitive),
        (
            "audio.inputs.mute",
            "Mute and unmute your microphones",
            Group::MakeChanges,
        ),
        ("files", "Read and write your files", Group::MakeChanges),
        ("secrets", "Keep its own secrets", Group::MakeChanges),
        ("ui.window", "Open a window", Group::MakeChanges),
    ];
    // The same without the network, the files and the device.
    const NOTHING_OUT: [(&str, &str, Group); 4] = [EVERY[1], EVERY[3], EVERY[5], EVERY[6]];
    // With the device and still without the network and the files.
    const DEVICE: [(&str, &str, Group); 5] = [EVERY[0], EVERY[1], EVERY[3], EVERY[5], EVERY[6]];

    let dialog = |rows: &[(&str, &str, Group)], held: Held| {
        let mut d = keep_test_dialog(0, Some(Keep::offered()));
        d.items = rows
            .iter()
            .map(|(raw, line, group)| {
                let sensitive = *group == Group::Sensitive;
                ListItem {
                    stream: None,
                    raw: (*raw).into(),
                    line: (*line).into(),
                    group: *group,
                    allowable: true,
                    sensitive,
                    reason: None,
                    checked: !sensitive,
                    confirmed: false,
                    new: false,
                    before: false,
                    asked: false,
                    kept: false,
                    info: false,
                }
            })
            .collect();
        d.keyboard = Some(KeyboardChoice {
            on: false,
            expanded: true,
        });
        d.view.everyday_open = true;
        d.reach = Reach {
            held,
            online: false,
        };
        d
    };
    let section = |name: &str, rows: &[(&str, &str, Group)], held: Held| {
        let items = rows
            .iter()
            .map(|(raw, line, group)| SectionItem {
                stream: None,
                raw: (*raw).into(),
                line: (*line).into(),
                group: *group,
                word: if *raw == "net" {
                    ItemWord::Off
                } else {
                    ItemWord::Allowed
                },
                answered: false,
            })
            .collect();
        Section {
            id: name.into(),
            name: name.into(),
            items,
            allowed_on: Some("Allowed in Hideout on 28 Nov 2026".into()),
            history: Vec::new(),
            kept_void: None,
            keep: None,
            can_change: true,
            note: None,
            held,
            info_held: hideout_supervisor::contain::Held::Unsaid,
        }
    };
    for (dark, tag) in [(true, "dark"), (false, "light")] {
        let t = theme::tokens(dark);
        let choice = if dark {
            ThemeChoice::Dark
        } else {
            ThemeChoice::Light
        };
        for (state, rows, held) in [
            ("off", &EVERY[..], Held::Off),
            ("on", &NOTHING_OUT[..], Held::Contained),
            ("on-devices", &DEVICE[..], Held::Contained),
            ("on-asks", &EVERY[..], Held::Contained),
        ] {
            let mut d = dialog(rows, held);
            let (w, h) = (760u32, 1500u32);
            let Some(rgba) = rasterise_in(choice, w, h, Vec::new(), |ctx| {
                ctx.style_mut(|s| s.animation_time = 0.0);
                egui::CentralPanel::default().show(ctx, |_| {});
                perm_dialog_ui(ctx, &t, &mut d, true);
            }) else {
                eprintln!("no system font; render test skipped");
                return;
            };
            save_png(
                &format!("built-not-limited-dialog-{state}-{tag}.png"),
                w,
                h,
                rgba,
            );
        }
        let shown = [
            section("Ordinary app", &EVERY, Held::Off),
            section("Kept app", &NOTHING_OUT, Held::Contained),
            section("Device app", &DEVICE, Held::ContainedDevices),
        ];
        let (w, h) = (760u32, 1500u32);
        let rgba = rasterise_in(choice, w, h, Vec::new(), |ctx| {
            ctx.style_mut(|s| s.animation_time = 0.0);
            egui::CentralPanel::default().show(ctx, |ui| {
                for s in &shown {
                    section_ui(ui, &t, s, true);
                    ui.add_space(24.0);
                }
            });
        })
        .unwrap();
        save_png(&format!("built-not-limited-section-{tag}.png"), w, h, rgba);
    }
}

/// The Start with Windows section with its dialog open, for the UX review (H5.2).
#[test]
fn renders_the_start_with_windows_dialog_for_review() {
    let t = theme::tokens(true);
    let (w, h) = (720u32, 600u32);
    for (status, replaces, apps, file) in [
        (
            crate::startup_switch::STATUS_OFF,
            false,
            false,
            "built-settings-start-with-windows.png",
        ),
        (
            crate::startup_switch::STATUS_FOREIGN,
            true,
            false,
            "built-settings-start-with-windows-replaces.png",
        ),
        (
            crate::startup_switch::STATUS_OFF,
            false,
            true,
            "built-settings-start-with-windows-apps.png",
        ),
        (
            crate::startup_switch::STATUS_FOREIGN,
            true,
            true,
            "built-settings-start-with-windows-apps-replaces.png",
        ),
    ] {
        let row = crate::startup_switch::Row {
            status: status.to_string(),
            apps,
            dialog: Some(replaces),
            ..Default::default()
        };
        let rgba = rasterise(w, h, |c| {
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(t.bg.0, t.bg.1, t.bg.2))
                        .inner_margin(egui::Margin::same(24)),
                )
                .show(c, |ui| {
                    crate::settings_view::settings_ui_with(ui, &t, "0.3.0", false, Some(&row));
                });
        })
        .unwrap();
        save_png(file, w, h, rgba);
    }
}

/// The keyboard grant's dialog (#1155-B), window-free: Esc answers Not now, no key answers
/// nothing, Enter on the opening focus answers Not now (it never allows by itself).
#[test]
fn the_grant_dialog_answers_not_now_to_esc_and_enter() {
    use crate::keyboard_grant::{Answer, Dialog};
    let d = Dialog::open(r"C:\Program Files\Foxglove\foxglove.exe", false);
    let t = crate::theme::tokens(true);
    let run = |frames: Vec<Vec<Event>>| {
        let ctx = egui::Context::default();
        let mut answers = Vec::new();
        for (i, ev) in frames.into_iter().enumerate() {
            let _ = ctx.run(input(800.0, 600.0, ev), |c| {
                answers.push(crate::keyboard_grant_ui::dialog_ui(c, &t, &d, i == 0));
            });
        }
        answers
    };
    let none = run(vec![vec![], vec![], vec![]]);
    assert!(none.iter().all(|a| a.is_none()), "{none:?}");
    let esc = run(vec![vec![], vec![key(Key::Escape, Modifiers::NONE)]]);
    assert_eq!(esc.last().unwrap(), &Some(Answer::NotNow));
    let enter = run(vec![vec![], vec![], vec![key(Key::Enter, Modifiers::NONE)]]);
    assert!(
        enter.iter().all(|a| *a != Some(Answer::Allow)),
        "Enter must never allow: {enter:?}"
    );
}

/// Tab stays inside the dialog: from Not now to Allow and back, never out to the page behind;
/// the dialog is a Dialog node named by its title.
#[test]
fn the_grant_dialog_keeps_tab_inside_and_is_named() {
    use crate::keyboard_grant::{Dialog, DIALOG_TITLE};
    let d = Dialog::open(r"C:\Program Files\Foxglove\foxglove.exe", false);
    let t = crate::theme::tokens(true);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let tab = key(Key::Tab, Modifiers::NONE);
    let mut ids = [egui::Id::NULL; 2];
    let mut first_focus = None;
    let mut seen = std::collections::HashSet::new();
    for i in 0..8 {
        let ev = if i < 2 { vec![] } else { vec![tab.clone()] };
        let out = ctx.run(input(800.0, 600.0, ev), |c| {
            // A button behind the dialog, which Tab must not reach.
            egui::CentralPanel::default().show(c, |ui| {
                let _ = ui.button("behind");
            });
            ids = crate::keyboard_grant_ui::dialog_ids(c, &t, &d, i == 0).1;
        });
        let f = ctx.memory(|m| m.focused());
        if i == 1 {
            first_focus = f;
        }
        if i >= 1 {
            assert!(
                f.is_some_and(|f| ids.contains(&f)),
                "frame {i}: focus left the dialog: {f:?} not in {ids:?}"
            );
            seen.insert(f);
        }
        let dialog = out.platform_output.accesskit_update.as_ref().and_then(|u| {
            u.nodes
                .iter()
                .find(|(_, n)| n.role() == egui::accesskit::Role::Dialog)
                .map(|(_, n)| n.label().map(str::to_owned))
        });
        if i >= 1 {
            assert_eq!(dialog, Some(Some(DIALOG_TITLE.to_string())));
        }
    }
    assert_eq!(first_focus, Some(ids[1]), "Not now is focused on open");
    assert_eq!(seen.len(), 2, "Tab reaches both buttons: {seen:?}");
}

/// Review images of the Done card (first-run FR4): running with a keyboard, running with none,
/// stopped, with and without the offers, both themes, wide and narrow (`HIDEOUT_REVIEW_DIR`,
/// files `built-done-card-*.png`).
#[test]
fn renders_the_done_card_for_review() {
    use crate::done_card::{card_ui, Done, Inputs};
    use serde_json::{json, Value};
    let with_kb = |k: &str| -> Option<Value> {
        match k {
            "module.foxglove.state" => Some(json!("running")),
            "keyboard.connected" => Some(json!(true)),
            "keyboard.name" => Some(json!("Eyelash Corne")),
            "keyboard.layer_name" => Some(json!("Base")),
            "keyboard.left.battery" => Some(json!(82)),
            "keyboard.right.battery" => Some(json!(91)),
            _ => None,
        }
    };
    let no_kb = |k: &str| -> Option<Value> {
        match k {
            "module.foxglove.state" => Some(json!("running")),
            "keyboard.connected" => Some(json!(false)),
            _ => None,
        }
    };
    let stopped = |k: &str| -> Option<Value> {
        (k == "module.foxglove.state").then(|| json!("crash-stopped"))
    };
    let mut done = Done::default();
    done.show_for("foxglove");
    for (dark, name) in [(true, "dark"), (false, "light")] {
        let t = crate::theme::tokens(dark);
        let choice = if dark {
            ThemeChoice::Dark
        } else {
            ThemeChoice::Light
        };
        for (w, tag) in [(760u32, "wide"), (400u32, "narrow")] {
            let h = 760u32;
            let Some(rgba) = rasterise(w, h, |ctx| {
                set_theme(ctx, choice);
                egui::CentralPanel::default().show(ctx, |ui| {
                    for (f, identify, tail) in [
                        (
                            &with_kb as &dyn Fn(&str) -> Option<Value>,
                            Some("Show the lights"),
                            true,
                        ),
                        (&no_kb, None, true),
                        (&stopped, None, false),
                    ] {
                        let mut i = Inputs {
                            name: "Foxglove",
                            facts: f,
                            identify: identify.map(String::from),
                            hint: Some("Press a layer key to see the layer overlay.".into()),
                            has_page: true,
                            sharing_open: tail,
                            more: if tail {
                                vec![("vulpes".into(), "Vulpes".into())]
                            } else {
                                Vec::new()
                            },
                            search_stop: false,
                        };
                        i.sharing_open = tail;
                        if let Some(c) = done.card(&i) {
                            card_ui(ui, &t, &c);
                        }
                        ui.add_space(14.0);
                    }
                });
            }) else {
                eprintln!("no system font; render test skipped");
                return;
            };
            save_png(&format!("built-done-card-{tag}-{name}.png"), w, h, rgba);
        }
    }
}

/// Review images of the keyboard grant (#1155-B): the dialog (plain and after a change) and the
/// header lines and Permissions rows of every state, both themes (`HIDEOUT_REVIEW_DIR`).
#[test]
fn renders_the_keyboard_grant_for_review() {
    use crate::keyboard_grant::{header, row, Dialog, Situation};
    use crate::keyboard_grant_ui::{dialog_ui, header_ui, row_ui};
    let at = "2026-11-12T10:00:00Z".to_string();
    let states = vec![
        Situation::NotAsked {
            started_without_act: true,
        },
        Situation::Granted { at: at.clone() },
        Situation::Declined,
        Situation::Revoked,
        Situation::Changed { at, moved: false },
    ];
    let path = r"C:\Program Files\Foxglove\foxglove.exe";
    for (dark, name) in [(true, "dark"), (false, "light")] {
        let t = crate::theme::tokens(dark);
        let choice = if dark {
            ThemeChoice::Dark
        } else {
            ThemeChoice::Light
        };
        let (w, h) = (720u32, 900u32);
        let Some(rgba) = rasterise(w, h, |ctx| {
            set_theme(ctx, choice);
            egui::CentralPanel::default().show(ctx, |ui| {
                for s in &states {
                    if let Some(hd) = header(s) {
                        header_ui(ui, &t, &hd);
                        ui.add_space(6.0);
                    }
                    if let Some(r) = row(s) {
                        row_ui(ui, &t, &r);
                    }
                    ui.add_space(18.0);
                }
            });
        }) else {
            eprintln!("no system font; render test skipped");
            return;
        };
        save_png(&format!("built-keyboard-grant-rows-{name}.png"), w, h, rgba);
        let long = r"C:\Users\someone-with-a-long-name\AppData\Local\Programs\Bandit Fox Labs\Foxglove\current-release\bin\x86_64-pc-windows-msvc\foxglove.exe";
        for (after_change, long_path, tag) in [
            (false, false, "dialog"),
            (true, false, "dialog-changed"),
            (false, true, "dialog-long-path"),
        ] {
            let d = Dialog::open(if long_path { long } else { path }, after_change);
            let (w, h) = (720u32, 560u32);
            let rgba = rasterise(w, h, |ctx| {
                set_theme(ctx, choice);
                // No fade-in: the picture is the settled dialog, over the page behind it.
                ctx.style_mut(|s| s.animation_time = 0.0);
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.label(egui::RichText::new("Modules").size(24.0).strong());
                    ui.add_space(12.0);
                    if let Some(r) = row(&Situation::Granted {
                        at: "2026-11-12T10:00:00Z".into(),
                    }) {
                        row_ui(ui, &t, &r);
                    }
                });
                dialog_ui(ctx, &t, &d, true);
            })
            .unwrap();
            save_png(
                &format!("built-keyboard-grant-{tag}-{name}.png"),
                w,
                h,
                rgba,
            );
        }
    }
}

/// Review images of the module permission dialog (#1178): the pending list, the list that
/// changed while it was open, a voided grant, and the granted state with its header line and
/// Permissions section, both themes (`HIDEOUT_REVIEW_DIR`, files `built-permission-*.png`).
#[test]
fn renders_the_permission_dialog_for_review() {
    use crate::permission_dialog::{
        header, Group, HeaderKind, ItemWord, KeyboardChoice, ListItem, PermDialog, Reason, Section,
        SectionItem,
    };
    use crate::permission_dialog_ui::{perm_dialog_ui, perm_header_ui, section_ui};

    // The 16 `foxglove` lines (#1238: with the three wallpaper-engine ones), a sensitive one and
    // one that can't be allowed.
    let rows: [(&str, &str, Group); 16] = [
        (
            "facts.write:keyboard.*",
            "Share all of your keyboard's status (layer, battery, lights and more)",
            Group::ShareStatus,
        ),
        (
            "facts.read:module.*",
            "See every app Hideout runs and whether it is running",
            Group::ShareStatus,
        ),
        (
            "provide:health.read",
            "The keyboard's health report",
            Group::AnswerQuestions,
        ),
        (
            "provide:lights.page",
            "What the Lights page shows",
            Group::AnswerQuestions,
        ),
        (
            "provide:scenes.page",
            "Which scenes and wallpaper looks are listed",
            Group::AnswerQuestions,
        ),
        (
            "provide:overlay.window",
            "Where the layer overlay window is",
            Group::AnswerQuestions,
        ),
        (
            "provide:overlay.shown",
            "Whether the layer overlay is on",
            Group::AnswerQuestions,
        ),
        (
            "provide:tray.panel",
            "Whether the tray panel is open",
            Group::AnswerQuestions,
        ),
        (
            "provide:pc_lighting.list",
            "Your PC's lighting zones",
            Group::AnswerQuestions,
        ),
        (
            "provide:overlay.restore",
            "Bring the layer overlay back on screen",
            Group::MakeChanges,
        ),
        (
            "provide:overlay.set_shown",
            "Turn the layer overlay on or off",
            Group::MakeChanges,
        ),
        (
            "provide:tray.set_panel",
            "Open or close the tray panel",
            Group::MakeChanges,
        ),
        (
            "provide:pc_lighting.set_zone",
            "Change a PC lighting zone's colour",
            Group::MakeChanges,
        ),
        (
            "provide:wallpaper-engine.pause",
            "Pause your live wallpaper",
            Group::MakeChanges,
        ),
        (
            "provide:wallpaper-engine.release",
            "Let your live wallpaper play again",
            Group::MakeChanges,
        ),
        (
            "provide:wallpaper-engine.status",
            "Whether your live wallpaper is paused",
            Group::AnswerQuestions,
        ),
    ];
    let dialog = |reason: Option<Reason>, extra: bool| {
        let mut items: Vec<ListItem> = rows
            .iter()
            .map(|(raw, line, g)| ListItem {
                stream: None,
                raw: (*raw).into(),
                line: (*line).into(),
                group: *g,
                allowable: true,
                sensitive: false,
                reason: None,
                checked: true,
                confirmed: false,
                new: false,
                before: false,
                asked: false,
                kept: false,
                info: false,
            })
            .collect();
        if extra {
            items.push(ListItem {
                stream: None,
                raw: "key.events".into(),
                line: "See every key you press".into(),
                group: Group::Sensitive,
                allowable: true,
                sensitive: true,
                reason: None,
                checked: false,
                confirmed: false,
                new: false,
                before: false,
                asked: false,
                kept: false,
                info: false,
            });
            items.push(ListItem {
                stream: None,
                raw: "modules.manage".into(),
                line: "Turn other modules on and off".into(),
                group: Group::CantBeAllowed,
                allowable: false,
                sensitive: false,
                reason: Some("Hideout never allows this for this module.".into()),
                checked: false,
                confirmed: false,
                new: false,
                before: false,
                asked: false,
                kept: false,
                info: false,
            });
        }
        items.sort_by_key(|i| (i.group, i.raw.clone()));
        PermDialog {
            id: "foxglove".into(),
            name: "Foxglove".into(),
            code: "7f3a91c20b4e55d1".into(),
            path: r"C:\Program Files\Foxglove\foxglove.exe".into(),
            args: Vec::new(),
            one_run: None,
            items,
            reason,
            keyboard: Some(KeyboardChoice {
                on: false,
                expanded: false,
            }),
            keep: None,
            removed: Vec::new(),
            same_place: false,
            view: Default::default(),
            reach: crate::permission_dialog::Reach {
                held: hideout_supervisor::contain::Held::Off,
                online: false,
            },
            error: None,
        }
    };
    // Every item the list has: the status item and the sensitive one Off, one that can't be
    // allowed, the rest Allowed (15 allowed, as the command-line header says).
    let section_items = || {
        let mut v: Vec<SectionItem> = rows
            .iter()
            .enumerate()
            .map(|(i, (raw, line, g))| SectionItem {
                stream: None,
                raw: (*raw).into(),
                line: (*line).into(),
                group: *g,
                word: if i == 0 {
                    ItemWord::Off
                } else {
                    ItemWord::Allowed
                },
                answered: false,
            })
            .chain([
                SectionItem {
                    stream: None,
                    raw: "key.events".into(),
                    line: "See every key you press".into(),
                    group: Group::Sensitive,
                    word: ItemWord::Off,
                    answered: false,
                },
                SectionItem {
                    stream: None,
                    raw: "modules.manage".into(),
                    line: "Turn other modules on and off".into(),
                    group: Group::CantBeAllowed,
                    word: ItemWord::CantBeAllowed,
                    answered: false,
                },
            ])
            .collect();
        v.sort_by_key(|i| (i.group, i.raw.clone()));
        v
    };
    let section = || Section {
        id: "foxglove".into(),
        name: "Foxglove".into(),
        items: section_items(),
        allowed_on: Some("Allowed from the command line on 13 Nov 2026".into()),
        history: vec!["Updated to 0.3.1 on 14 Nov 2026. Your OK stayed.".into()],
        can_change: true,
        kept_void: None,
        keep: None,
        note: crate::permission_dialog::status_note("Foxglove", &section_items()),
        held: hideout_supervisor::contain::Held::Off,
        info_held: hideout_supervisor::contain::Held::Unsaid,
    };
    for (dark, name) in [(true, "dark"), (false, "light")] {
        let t = crate::theme::tokens(dark);
        let choice = if dark {
            ThemeChoice::Dark
        } else {
            ThemeChoice::Light
        };
        // The text that carries meaning draws at 3:1 or better on the window and the cards.
        assert!(crate::theme::contrast(t.text_muted, t.bg) >= 3.0);
        assert!(crate::theme::contrast(t.text_muted, t.surface) >= 3.0);
        for (tag, reason) in [
            ("pending", None),
            ("list-changed", Some(Reason::ListChanged)),
            ("voided", Some(Reason::Void)),
        ] {
            let mut d = dialog(reason, true);
            match tag {
                "pending" => {
                    // 18 things, 1 can't be allowed, All 17, Allow 16 (the sensitive one is off).
                    assert!(d.intro().contains("these 18 things. 1 can't be allowed."));
                    assert_eq!(
                        (d.all_label().as_str(), d.allow_label().as_str()),
                        ("All 16 other items", "Allow 16")
                    );
                }
                "list-changed" => {
                    // The list the user saw had one more line and lacked one: new code, marks.
                    let old = d.clone();
                    d.items.retain(|i| i.raw != "provide:pc_lighting.list");
                    d.items.push(ListItem {
                        stream: None,
                        raw: "provide:lights.set_effect".into(),
                        line: "Change which lighting effect plays".into(),
                        group: Group::MakeChanges,
                        allowable: true,
                        sensitive: false,
                        reason: None,
                        checked: true,
                        confirmed: false,
                        new: false,
                        before: false,
                        asked: false,
                        kept: false,
                        info: false,
                    });
                    d.items.sort_by_key(|i| (i.group, i.raw.clone()));
                    d.code = "c41e07ab92d3f6a8".into();
                    d.mark_changes(&old);
                    assert_ne!(d.code, old.code);
                    assert_eq!(d.removed, ["Your PC's lighting zones"]);
                }
                _ => {
                    // The grant was: everything but the sensitive item and one change item.
                    d.set_checked("provide:pc_lighting.set_zone", false);
                    assert_eq!(d.allow_label(), "Allow 15");
                    assert_eq!(d.all_label(), "All 16 other items");
                }
            }
            let (w, h) = (760u32, 1000u32);
            let Some(rgba) = rasterise(w, h, |ctx| {
                set_theme(ctx, choice);
                ctx.style_mut(|s| s.animation_time = 0.0);
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.label(egui::RichText::new("Modules").size(24.0).strong());
                    let h = header(
                        if reason == Some(Reason::Void) {
                            HeaderKind::Changed
                        } else {
                            HeaderKind::Ask
                        },
                        "foxglove",
                        "Foxglove",
                        None,
                    );
                    perm_header_ui(ui, &t, &h);
                });
                perm_dialog_ui(ctx, &t, &mut d, true);
            }) else {
                eprintln!("no system font; render test skipped");
                return;
            };
            save_png(&format!("built-permission-{tag}-{name}.png"), w, h, rgba);
        }
        // Granted: the CLI header line, then the section with one item off.
        let (w, h) = (760u32, 900u32);
        let s = section();
        let hd = header(
            HeaderKind::Cli,
            "foxglove",
            "Foxglove",
            Some((15, "13 Nov 2026")),
        );
        let rgba = rasterise(w, h, |ctx| {
            set_theme(ctx, choice);
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.label(egui::RichText::new("Modules").size(24.0).strong());
                ui.add_space(8.0);
                perm_header_ui(ui, &t, &hd);
                ui.add_space(12.0);
                section_ui(ui, &t, &s, true);
            });
        })
        .unwrap();
        save_png(&format!("built-permission-granted-{name}.png"), w, h, rgba);
    }
}

/// Review images for the #1238 "asks for more" header, from the real renderer (no window).
#[test]
fn renders_the_grants_more_header_for_review() {
    use crate::permission_dialog::{
        header, Group, HeaderKind, ItemWord, ListItem, PermDialog, Reason, Section, SectionItem,
    };
    use crate::permission_dialog_ui::{perm_dialog_ui, perm_header_ui, section_ui};
    let old: [(&str, &str, Group); 13] = [
        (
            "facts.write:keyboard.*",
            "Share all of your keyboard's status (layer, battery, lights and more)",
            Group::ShareStatus,
        ),
        (
            "facts.read:module.*",
            "See every app Hideout runs and whether it is running",
            Group::ShareStatus,
        ),
        (
            "provide:health.read",
            "The keyboard's health report",
            Group::AnswerQuestions,
        ),
        (
            "provide:lights.page",
            "What the Lights page shows",
            Group::AnswerQuestions,
        ),
        (
            "provide:scenes.page",
            "Which scenes and wallpaper looks are listed",
            Group::AnswerQuestions,
        ),
        (
            "provide:overlay.window",
            "Where the layer overlay window is",
            Group::AnswerQuestions,
        ),
        (
            "provide:overlay.shown",
            "Whether the layer overlay is on",
            Group::AnswerQuestions,
        ),
        (
            "provide:tray.panel",
            "Whether the tray panel is open",
            Group::AnswerQuestions,
        ),
        (
            "provide:pc_lighting.list",
            "Your PC's lighting zones",
            Group::AnswerQuestions,
        ),
        (
            "provide:overlay.restore",
            "Bring the layer overlay back on screen",
            Group::MakeChanges,
        ),
        (
            "provide:overlay.set_shown",
            "Turn the layer overlay on or off",
            Group::MakeChanges,
        ),
        (
            "provide:tray.set_panel",
            "Open or close the tray panel",
            Group::MakeChanges,
        ),
        (
            "provide:pc_lighting.set_zone",
            "Change a PC lighting zone's colour",
            Group::MakeChanges,
        ),
    ];
    let new: [(&str, &str, Group); 3] = [
        (
            "provide:wallpaper-engine.pause",
            "Pause your live wallpaper",
            Group::MakeChanges,
        ),
        (
            "provide:wallpaper-engine.release",
            "Let your live wallpaper play again",
            Group::MakeChanges,
        ),
        (
            "provide:wallpaper-engine.status",
            "Whether your live wallpaper is paused",
            Group::AnswerQuestions,
        ),
    ];
    let section = |n_new: usize| {
        let mut items: Vec<SectionItem> = old
            .iter()
            .map(|(raw, line, g)| SectionItem {
                stream: None,
                raw: (*raw).into(),
                line: (*line).into(),
                group: *g,
                word: ItemWord::Allowed,
                answered: false,
            })
            .chain(new.iter().take(n_new).map(|(raw, line, g)| SectionItem {
                stream: None,
                raw: (*raw).into(),
                line: (*line).into(),
                group: *g,
                word: ItemWord::Waits,
                answered: false,
            }))
            .collect();
        items.sort_by_key(|i| (i.group, i.raw.clone()));
        Section {
            id: "foxglove".into(),
            name: "Foxglove".into(),
            items,
            allowed_on: Some("Allowed in Hideout on 13 Nov 2026".into()),
            history: vec![if n_new == 0 {
                "Updated to 0.3.2 on 16 Nov 2026. Your OK stayed.".to_string()
            } else {
                format!("Updated to 0.3.2 on 16 Nov 2026. Your OK stayed; {n_new} new thing{} wait{} for it.",
                    if n_new == 1 { "" } else { "s" }, if n_new == 1 { "s" } else { "" })
            }],
            can_change: true,
            kept_void: None,
            keep: None,
            note: None,
            held: hideout_supervisor::contain::Held::Off,
            info_held: hideout_supervisor::contain::Held::Unsaid,
        }
    };
    let page =
        |name: &str, dark: bool, hdr: Option<(usize, &str)>, n_new: usize, open: bool, h: u32| {
            let t = crate::theme::tokens(dark);
            let choice = if dark {
                ThemeChoice::Dark
            } else {
                ThemeChoice::Light
            };
            let s = section(n_new);
            let w = 760u32;
            let Some(rgba) = rasterise(w, h, |ctx| {
                set_theme(ctx, choice);
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.label(egui::RichText::new("Modules").size(24.0).strong());
                    ui.add_space(8.0);
                    if let Some(c) = hdr {
                        perm_header_ui(
                            ui,
                            &t,
                            &header(HeaderKind::More, "foxglove", "Foxglove", Some(c)),
                        );
                        ui.add_space(12.0);
                    }
                    section_ui(ui, &t, &s, open);
                });
            }) else {
                eprintln!("no system font; render test skipped");
                return;
            };
            save_png(name, w, h, rgba);
        };
    for (dark, tag) in [(true, "dark"), (false, "light")] {
        page(
            &format!("grants-1-header-many-{tag}.png"),
            dark,
            Some((3, "Pause your live wallpaper")),
            3,
            true,
            900,
        );
    }
    page(
        "grants-2-header-one-dark.png",
        true,
        Some((1, "Pause your live wallpaper")),
        1,
        false,
        330,
    );
    page("grants-4-not-now-dark.png", true, None, 3, true, 820);
    page("grants-5-answered-dark.png", true, None, 0, false, 260);
    // The Review… dialog: only what the update added, each marked New.
    for (dark, tag) in [(true, "dark"), (false, "light")] {
        let t = crate::theme::tokens(dark);
        let choice = if dark {
            ThemeChoice::Dark
        } else {
            ThemeChoice::Light
        };
        let mut items: Vec<ListItem> = new
            .iter()
            .map(|(raw, line, g)| ListItem {
                stream: None,
                raw: (*raw).into(),
                line: (*line).into(),
                group: *g,
                allowable: true,
                sensitive: false,
                reason: None,
                checked: true,
                confirmed: false,
                new: true,
                before: false,
                asked: false,
                kept: false,
                info: false,
            })
            .collect();
        items.sort_by_key(|i| (i.group, i.raw.clone()));
        let mut d = PermDialog {
            id: "foxglove".into(),
            name: "Foxglove".into(),
            code: "5be0c7d21a9f4e36".into(),
            path: r"C:\Program Files\Foxglove\foxglove.exe".into(),
            args: Vec::new(),
            one_run: None,
            items,
            reason: Some(Reason::More),
            keyboard: None,
            keep: None,
            removed: Vec::new(),
            same_place: false,
            view: Default::default(),
            reach: crate::permission_dialog::Reach {
                held: hideout_supervisor::contain::Held::Off,
                online: false,
            },
            error: None,
        };
        let (w, h) = (760u32, 720u32);
        let Some(rgba) = rasterise(w, h, |ctx| {
            set_theme(ctx, choice);
            ctx.style_mut(|s| s.animation_time = 0.0);
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.label(egui::RichText::new("Modules").size(24.0).strong());
                perm_header_ui(
                    ui,
                    &t,
                    &header(
                        HeaderKind::More,
                        "foxglove",
                        "Foxglove",
                        Some((3, "Pause your live wallpaper")),
                    ),
                );
            });
            perm_dialog_ui(ctx, &t, &mut d, true);
        }) else {
            return;
        };
        save_png(&format!("grants-3-review-{tag}.png"), w, h, rgba);
    }
}

/// Review images for the re-ask that starts at the user's last answer (window-free): the
/// non-sensitive items allowed before are checked and marked, the sensitive one is not.
#[test]
fn renders_the_reask_with_allowed_before_for_review() {
    use crate::permission_dialog::{Group, ListItem, PermDialog, Reason};
    use crate::permission_dialog_ui::perm_dialog_ui;
    let it = |raw: &str, line: &str, g, sensitive: bool, before: bool| ListItem {
        stream: None,
        raw: raw.into(),
        line: line.into(),
        group: g,
        allowable: true,
        sensitive,
        reason: None,
        checked: before,
        confirmed: false,
        new: false,
        before,
        asked: false,
        kept: false,
        info: false,
    };
    for (dark, tag) in [(true, "dark"), (false, "light")] {
        let t = crate::theme::tokens(dark);
        let choice = if dark {
            ThemeChoice::Dark
        } else {
            ThemeChoice::Light
        };
        let mut items = vec![
            it("net", "Use the network", Group::Sensitive, true, false),
            it(
                "provide:overlay.shown",
                "Whether the layer overlay is on",
                Group::AnswerQuestions,
                false,
                true,
            ),
            it(
                "provide:tray.set_panel",
                "Open or close the tray panel",
                Group::MakeChanges,
                false,
                true,
            ),
            it(
                "provide:wallpaper-engine.pause",
                "Pause your live wallpaper",
                Group::MakeChanges,
                false,
                false,
            ),
        ];
        items[3].new = true;
        items.sort_by_key(|i| (i.group, i.raw.clone()));
        let mut d = PermDialog {
            id: "foxglove".into(),
            name: "Foxglove".into(),
            code: "5be0c7d21a9f4e36".into(),
            path: r"C:\Program Files\Foxglove\foxglove.exe".into(),
            args: Vec::new(),
            one_run: None,
            items,
            reason: Some(Reason::Void),
            keyboard: None,
            keep: None,
            removed: Vec::new(),
            same_place: false,
            view: Default::default(),
            reach: crate::permission_dialog::Reach {
                held: hideout_supervisor::contain::Held::Off,
                online: false,
            },
            error: None,
        };
        assert_eq!(d.allow_label(), "Allow 2");
        let (w, h) = (760u32, 720u32);
        let Some(rgba) = rasterise(w, h, |ctx| {
            set_theme(ctx, choice);
            ctx.style_mut(|s| s.animation_time = 0.0);
            perm_dialog_ui(ctx, &t, &mut d, true);
        }) else {
            eprintln!("no system font; render test skipped");
            return;
        };
        save_png(&format!("reask-allowed-before-{tag}.png"), w, h, rgba);
    }
}

/// "Waits for your OK" is drawn in the attention tone (#1238); its words carry the meaning, the
/// colour only has to stay readable on the card and the page in both themes.
#[test]
fn the_waits_word_keeps_its_contrast_in_both_themes() {
    for dark in [true, false] {
        let t = crate::theme::tokens(dark);
        for bg in [t.surface, t.bg] {
            let r = crate::theme::contrast(t.attention, bg);
            assert!(r >= 4.5, "attention on {bg:?} in dark={dark}: {r:.2}");
        }
    }
}

/// #1784 (WCAG 1.4.11): the edge of an unchecked toggle, from the real tokens and the panel
/// renderer's own pick, reaches 3:1 on the page, the card, the strip and the box's own fill, at
/// rest and under the pointer, in both themes. The theme's plain border does not (the cause).
#[test]
fn an_unchecked_toggles_edge_reaches_three_to_one_in_both_themes() {
    use crate::kit::raised;
    let rgb = |c: egui::Color32| crate::theme::Rgb(c.r(), c.g(), c.b());
    for dark in [true, false] {
        let t = crate::theme::tokens(dark);
        let v = visuals(&t);
        // The three strokes the box really draws with: rest, hover, and focus or a press (the
        // `active` style, which the kit gives the plain border).
        let ctx = egui::Context::default();
        ctx.set_visuals(v.clone());
        let mut got = None;
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                hideout_panels::render::toggle_box(ui, |ui| {
                    let w = &ui.visuals().widgets;
                    got = Some((
                        w.inactive.bg_stroke.color,
                        w.hovered.bg_stroke.color,
                        w.active.bg_stroke.color,
                    ));
                });
            });
        });
        let (edge, hover, active) = got.map(|(a, b, c)| (rgb(a), rgb(b), rgb(c))).unwrap();
        let plain = crate::theme::contrast(t.border, t.surface);
        assert!(plain < 3.0, "dark={dark}: the plain border is {plain:.2}");
        for (what, bg) in [
            ("page", t.bg),
            ("card", t.surface),
            ("strip", t.chrome),
            ("own fill", raised(&t)),
        ] {
            for (state, colour) in [("rest", edge), ("hover", hover), ("active", active)] {
                let r = crate::theme::contrast(colour, bg);
                assert!(r >= 3.0, "dark={dark} {state} edge on {what}: {r:.2}");
            }
        }
        eprintln!(
            "toggle edge dark={dark}: {edge:?} (min {:.2}:1; border was {:.2}:1 on the page)",
            [t.bg, t.surface, t.chrome, raised(&t)]
                .iter()
                .map(|b| crate::theme::contrast(edge, *b))
                .fold(f64::MAX, f64::min),
            crate::theme::contrast(t.border, t.bg)
        );
    }
}

/// 1797 must-fix 3 (WCAG 1.4.11): the edge of a choice's combo button, from the real tokens and
/// the panel renderer's own pick, reaches 3:1 on the page, the card, the strip and the button's
/// own fill at rest, and is the text colour (far above 3:1) under the pointer, with focus or a
/// press, and while the list is open, in both themes. The list's own items keep the plain
/// styles. The theme's plain border does not reach 3:1 (the cause).
#[test]
fn a_choices_edge_reaches_three_to_one_at_rest_hover_focus_press_and_open() {
    use crate::kit::raised;
    let rgb = |c: egui::Color32| crate::theme::Rgb(c.r(), c.g(), c.b());
    for dark in [true, false] {
        let t = crate::theme::tokens(dark);
        let v = visuals(&t);
        let ctx = egui::Context::default();
        ctx.set_visuals(v.clone());
        let mut got = None;
        let mut plain_inside = None;
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                hideout_panels::render::choice_box(ui, |ui, plain| {
                    let w = &ui.visuals().widgets;
                    got = Some([
                        w.inactive.bg_stroke,
                        w.hovered.bg_stroke,
                        w.active.bg_stroke,
                        w.open.bg_stroke,
                    ]);
                    plain_inside = Some([
                        plain.inactive.bg_stroke,
                        plain.hovered.bg_stroke,
                        plain.active.bg_stroke,
                        plain.open.bg_stroke,
                    ]);
                });
            });
        });
        let strokes = got.unwrap();
        // The popup's items keep the kit's plain 1 px look from before 1799 (the quiet border,
        // a quarter of the way to the text under the pointer), not the control edge.
        let border = egui::Stroke::new(1.0_f32, c(t.border));
        let hover = c(crate::kit::mix(t.border, t.text, 0.25));
        let items = plain_inside.unwrap();
        for i in [0, 2, 3] {
            assert_eq!(items[i], border, "dark={dark} list state {i}");
        }
        assert_eq!(items[1].width, 1.0, "dark={dark}");
        for (a, b) in items[1].color.to_array().into_iter().zip(hover.to_array()) {
            assert!(
                a.abs_diff(b) <= 1,
                "dark={dark}: hover {:?} vs {hover:?}",
                items[1]
            );
        }
        let plain = crate::theme::contrast(t.border, t.surface);
        assert!(plain < 3.0, "dark={dark}: the plain border is {plain:.2}");
        for (what, bg) in [
            ("page", t.bg),
            ("card", t.surface),
            ("strip", t.chrome),
            ("own fill", raised(&t)),
        ] {
            for (state, stroke) in ["rest", "hover", "focus or press", "open"]
                .into_iter()
                .zip(strokes)
            {
                assert!(stroke.width >= 1.5, "dark={dark} {state}: {}", stroke.width);
                let r = crate::theme::contrast(rgb(stroke.color), bg);
                assert!(r >= 3.0, "dark={dark} {state} edge on {what}: {r:.2}");
            }
        }
        let text = v.text_color();
        for stroke in &strokes[1..] {
            assert_eq!(stroke.color, text, "dark={dark}");
        }
    }
}

/// 1799 (WCAG 1.4.11): the edge of a text field and of a button (the API-key row's field and its
/// Save), from the real tokens and the panel renderer's own pick, reaches 3:1 on the page, the
/// card, the strip and the control's own fill in every state (rest, hover, press, focus, open),
/// in both themes. The width is 1.5 px in every state and `expansion` is 0, so nothing shifts.
/// What a field and a button really paint at rest is read back from the shapes.
#[test]
fn a_text_fields_and_buttons_edge_reaches_three_to_one_in_every_state() {
    use crate::kit::raised;
    let rgb = |c: egui::Color32| crate::theme::Rgb(c.r(), c.g(), c.b());
    for dark in [true, false] {
        let t = crate::theme::tokens(dark);
        let v = visuals(&t);
        let text = v.text_color();
        // What the kit gives every button and field, and what a field's focus draws.
        let w = &v.widgets;
        let mut states = vec![
            ("button rest", w.inactive.bg_stroke),
            ("button hover", w.hovered.bg_stroke),
            ("button press or focus", w.active.bg_stroke),
            ("button open", w.open.bg_stroke),
        ];
        let ctx = egui::Context::default();
        ctx.set_visuals(v.clone());
        let mut field = None;
        let mut painted = Vec::new();
        let mut text_buf = String::from("key");
        let out = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                hideout_panels::render::field_box(ui, |ui| {
                    let w = &ui.visuals().widgets;
                    field = Some([
                        w.inactive.bg_stroke,
                        w.hovered.bg_stroke,
                        w.active.bg_stroke,
                        egui::Stroke::new(w.inactive.expansion, text),
                    ]);
                    // The selection stroke is the colour of selected text: left alone.
                    assert_eq!(ui.visuals().selection.stroke, v.selection.stroke);
                    ui.add(egui::Button::new("Save"));
                    ui.add(egui::TextEdit::singleline(&mut text_buf))
                });
            });
        });
        let field = field.unwrap();
        assert_eq!(field[3].width, 0.0, "dark={dark}: expansion");
        for (name, s) in ["field rest", "field hover", "field press"]
            .into_iter()
            .zip(field)
        {
            states.push((name, s));
        }
        for clipped in &out.shapes {
            if let egui::epaint::Shape::Rect(r) = &clipped.shape {
                painted.push((r.fill, r.stroke));
            }
        }
        // The field and the button drew the edge, 1.5 px, in the 3:1 colour.
        let edge = hideout_panels::render::toggle_edge(&v);
        let drawn = painted
            .iter()
            .filter(|(_, s)| s.width == 1.5 && s.color == w.inactive.bg_stroke.color)
            .count();
        assert!(
            drawn >= 2,
            "dark={dark}: {drawn} edges painted of {painted:?}"
        );
        assert_eq!(w.inactive.bg_stroke.color, edge, "dark={dark}");
        let plain = crate::theme::contrast(t.border, t.surface);
        assert!(plain < 3.0, "dark={dark}: the plain border is {plain:.2}");
        let mut worst = f64::MAX;
        for (what, bg) in [
            ("page", t.bg),
            ("card", t.surface),
            ("strip", t.chrome),
            ("own fill", raised(&t)),
        ] {
            for (state, stroke) in &states {
                assert_eq!(stroke.width, 1.5, "dark={dark} {state}");
                let r = crate::theme::contrast(rgb(stroke.color), bg);
                worst = worst.min(r);
                assert!(r >= 3.0, "dark={dark} {state} edge on {what}: {r:.2}");
            }
        }
        for (name, s) in states.iter().filter(|(n, _)| !n.ends_with("rest")) {
            assert_eq!(s.color, text, "dark={dark} {name}");
        }
        eprintln!(
            "field and button edge dark={dark}: rest {:?} (min {worst:.2}:1; border was {:.2}:1 on the page)",
            rgb(edge),
            crate::theme::contrast(t.border, t.bg)
        );
    }
}

/// 1799 review B1 (WCAG 1.4.3): selecting the text of a field leaves the selected glyphs the
/// colour for text on the accent (egui takes it from `selection.stroke`, so the field must not
/// override it), and a focused field draws the text colour at 1.5 px over its edge.
#[test]
fn selected_text_in_a_field_keeps_its_colour_and_focus_draws_the_edge() {
    let rgb = |c: egui::Color32| crate::theme::Rgb(c.r(), c.g(), c.b());
    for dark in [true, false] {
        let t = crate::theme::tokens(dark);
        let v = visuals(&t);
        let on_accent = c(t.on_accent);
        if hideout_panels::render::test_fonts().is_none() {
            eprintln!("no system font; selection test skipped");
            return;
        }
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        ctx.set_visuals(v.clone());
        let mut text_buf = String::from("api key text");
        let id = egui::Id::new("1799.field");
        let mut out = None;
        for events in [
            Vec::new(),
            Vec::new(),
            vec![key(Key::A, Modifiers::COMMAND)],
            Vec::new(),
        ] {
            out = Some(ctx.run(input(400.0, 200.0, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let r = hideout_panels::render::field_box(ui, |ui| {
                        ui.add(egui::TextEdit::singleline(&mut text_buf).id(id))
                    });
                    if !ui.memory(|m| m.has_focus(id)) {
                        r.request_focus();
                    }
                });
            }));
        }
        let out = out.unwrap();
        let mut glyphs = Vec::new();
        let mut edges = 0;
        for clipped in &out.shapes {
            match &clipped.shape {
                egui::epaint::Shape::Text(t) => {
                    for row in &t.galley.rows {
                        let range = row.row.visuals.glyph_vertex_range.clone();
                        glyphs.extend(row.row.visuals.mesh.vertices[range].iter().map(|v| v.color));
                    }
                }
                egui::epaint::Shape::Rect(r)
                    if r.stroke.width == 1.5 && r.stroke.color == v.text_color() =>
                {
                    edges += 1
                }
                _ => {}
            }
        }
        assert!(!glyphs.is_empty(), "dark={dark}: no glyphs drawn");
        assert!(
            glyphs.iter().all(|g| *g == on_accent),
            "dark={dark}: selected glyphs are {:?}, wanted {on_accent:?}",
            glyphs.iter().take(4).collect::<Vec<_>>()
        );
        let ratio = crate::theme::contrast(rgb(on_accent), t.accent);
        assert!(ratio >= 4.5, "dark={dark}: selected text is {ratio:.2}:1");
        assert_eq!(edges, 1, "dark={dark}: the focus edge is drawn once");
    }
}

/// 1799 review S1: the rows of a list, the tabs, the palette and the split's switch keep the
/// plain 1 px look (a selected or hovered row is not framed like a button): `plain_rows` gives
/// the quiet border, and a quarter of the way to the text under the pointer.
#[test]
fn plain_rows_keep_the_quiet_one_pixel_border_not_the_control_edge() {
    for dark in [true, false] {
        let t = crate::theme::tokens(dark);
        let v = visuals(&t);
        let ctx = egui::Context::default();
        ctx.set_visuals(v.clone());
        let mut got = None;
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                hideout_panels::render::plain_rows(ui);
                let w = &ui.visuals().widgets;
                got = Some([
                    w.inactive.bg_stroke,
                    w.hovered.bg_stroke,
                    w.active.bg_stroke,
                    w.open.bg_stroke,
                ]);
            });
        });
        let border = c(t.border);
        for (i, s) in got.unwrap().iter().enumerate() {
            assert_eq!(s.width, 1.0, "dark={dark} state {i}");
            if i != 1 {
                assert_eq!(s.color, border, "dark={dark} state {i}");
            }
            assert!(
                crate::theme::contrast(
                    crate::theme::Rgb(s.color.r(), s.color.g(), s.color.b()),
                    t.surface
                ) < 3.0,
                "dark={dark} state {i} is a control edge"
            );
        }
    }
}

/// 1799 review S2: the dense surfaces, for the UX review (`dense-*.png`): the command palette with
/// its selected row and a hovered row (light and dark, 100% and 150%), the modules page, the
/// settings form with its text, file and key rows, the Settings page and a permission dialog
/// (light and dark, 100%).
#[test]
fn renders_the_dense_surfaces_for_review() {
    use crate::modules_list::{page_ui_with, row, Installed, Row, Top};
    use hideout_panels::{page_sections_ui, panel_ui};
    struct ModulesPage(Vec<Row>);
    impl Page for ModulesPage {
        fn id(&self) -> &str {
            "hub.modules"
        }
        fn title(&self) -> &str {
            "Modules"
        }
        fn ui(&mut self, ui: &mut egui::Ui, t: &Tokens) {
            let top = Top {
                banner: None,
                locked: false,
                remove: None,
                stored: None,
                choice: Default::default(),
                no_choice: None,
                leftovers: None,
                can_remove: true,
            };
            page_ui_with(ui, t, &self.0, top);
        }
    }
    let on = |k: &str| (k == "hub.safe_mode").then_some(serde_json::Value::Bool(false));
    for (choice, tag) in [(ThemeChoice::Dark, "dark"), (ThemeChoice::Light, "light")] {
        let dark = tag == "dark";
        let t = theme::tokens(dark);
        let dir = temp_dir(&format!("dense-{tag}"));
        // The palette, at both scales: the first row selected, the second under the pointer.
        for (ppp, percent) in [(1.0_f32, 100), (1.5, 150)] {
            let (w, h) = ((960.0 * ppp) as u32, (640.0 * ppp) as u32);
            let mut hub = hub_in(&dir, None);
            hub.palette.toggle();
            let over = egui::pos2(300.0, 361.0);
            // Settled before the picture is taken (1819): about 20 frames, and no fade-in below.
            let mut frames = vec![Vec::new(), Vec::new(), vec![Event::PointerMoved(over)]];
            frames.resize(24, Vec::new());
            let Some(rgba) = rasterise_scaled(choice, ppp, (w, h), frames, |c| {
                // No fade-in: the picture is the settled palette, as the dialog's is.
                c.style_mut(|s| s.animation_time = 0.0);
                hub.frame(c)
            }) else {
                eprintln!("no system font; render test skipped");
                return;
            };
            save_png(&format!("dense-palette-{percent}-{tag}.png"), w, h, rgba);
        }
        // The modules page.
        let rows: Vec<Row> = ["Art", "Beat", "Chat", "Dock", "Echo", "Fern", "Notes"]
            .iter()
            .map(|n| {
                let m = Installed {
                    adopted: false,
                    dev: false,
                    dev_folder: None,
                    id: format!("m.{}", n.to_lowercase()),
                    name: n.to_string(),
                    version: "1.0.0".into(),
                    enabled: *n != "Notes",
                };
                row(&m, &on, None)
            })
            .collect();
        let mut hub = hub_in(&dir, None);
        hub.pages = vec![Box::new(ModulesPage(rows))];
        hub.tabs = Tabs::default();
        hub.tabs.open(TabId::page("hub.modules"));
        let (w, h) = (1000u32, 640u32);
        if let Some(rgba) = rasterise_scaled(choice, 1.0, (w, h), Vec::new(), |c| hub.frame(c)) {
            save_png(&format!("dense-modules-100-{tag}.png"), w, h, rgba);
        }
        // The settings form (text, file and key rows) and the Settings page.
        let (mut host, ids) = review_modules();
        host.picker = Some(hideout_panels::model::Picker(Box::new(|_| None)));
        let mut pages = Vec::new();
        for id in &ids {
            let wanted = host.manifest(id).is_some_and(|m| {
                !m.secrets.is_empty()
                    || m.settings
                        .iter()
                        .any(|s| s.kind == hideout_contract::module::ModuleSettingKind::File)
            });
            if wanted && pages.len() < 2 {
                if !host.manifest(id).unwrap().secrets.is_empty() {
                    host.secrets_result(id, Default::default());
                }
                host.set_fact(&format!("module.{id}.state"), serde_json::json!("running"));
                if let Some(page) = host.navigate(id, "page") {
                    pages.push(page);
                }
            }
        }
        let (w, h) = (1300u32, 560u32);
        let mut fill = egui::Frame::new()
            .fill(c(t.bg))
            .inner_margin(egui::Margin::same(16));
        fill.stroke = egui::Stroke::NONE;
        if let Some(rgba) = rasterise_scaled(choice, 1.0, (w, h), Vec::new(), |ctx| {
            egui::CentralPanel::default().frame(fill).show(ctx, |ui| {
                ui.columns(pages.len().max(1), |cols| {
                    for (ui, page) in cols.iter_mut().zip(&pages) {
                        ui.push_id(&page.module, |ui| {
                            panel_ui(&mut host, ui, page);
                            page_sections_ui(&mut host, ui, page);
                        });
                    }
                });
            });
        }) {
            save_png(&format!("dense-settings-form-100-{tag}.png"), w, h, rgba);
        }
        let (w, h) = (720u32, 300u32);
        if let Some(rgba) = rasterise_scaled(choice, 1.0, (w, h), Vec::new(), |ctx| {
            egui::CentralPanel::default().frame(fill).show(ctx, |ui| {
                crate::settings_view::settings_ui(ui, &t, "0.3.0", true)
            });
        }) {
            save_png(&format!("dense-settings-page-100-{tag}.png"), w, h, rgba);
        }
        // A permission dialog.
        let mut d = keep_test_dialog(6, None);
        let (w, h) = (760u32, 620u32);
        if let Some(rgba) = rasterise_scaled(choice, 1.0, (w, h), Vec::new(), |ctx| {
            ctx.style_mut(|s| s.animation_time = 0.0);
            crate::permission_dialog_ui::perm_dialog_ui(ctx, &t, &mut d, true);
        }) {
            save_png(&format!("dense-permission-100-{tag}.png"), w, h, rgba);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Review images for #1134: the dialog for a module that asks to be the GPU manager, from the
/// real renderer (no window). The "I understand" line names the module.
#[test]
fn renders_the_gpu_manager_dialog_for_review() {
    use crate::permission_dialog::{Group, ListItem, PermDialog};
    use crate::permission_dialog_ui::perm_dialog_ui;
    for (dark, tag) in [(true, "dark"), (false, "light")] {
        let t = crate::theme::tokens(dark);
        let choice = if dark {
            ThemeChoice::Dark
        } else {
            ThemeChoice::Light
        };
        let it = |raw: &str, line: &str, g, sensitive, confirmed| ListItem {
            stream: None,
            raw: raw.into(),
            line: line.into(),
            group: g,
            allowable: true,
            sensitive,
            reason: None,
            checked: true,
            confirmed,
            new: false,
            before: false,
            asked: false,
            kept: false,
            info: false,
        };
        let mut d = PermDialog {
            id: "example.gpu-helper".into(),
            name: "GPU Helper".into(),
            code: "9c41e07b3a5d8f26".into(),
            path: r"C:\Program Files\GPU Helper\gpu-helper.exe".into(),
            args: Vec::new(),
            one_run: None,
            items: vec![
                it(
                    "provide:gpu.*",
                    "Act as the GPU manager for all apps",
                    Group::Sensitive,
                    true,
                    false,
                ),
                it(
                    "provide:wallpaper-engine.status",
                    "Whether your live wallpaper is paused",
                    Group::AnswerQuestions,
                    false,
                    false,
                ),
            ],
            reason: None,
            keyboard: None,
            keep: None,
            removed: Vec::new(),
            same_place: false,
            view: Default::default(),
            reach: crate::permission_dialog::Reach {
                held: hideout_supervisor::contain::Held::Off,
                online: false,
            },
            error: None,
        };
        let (w, h) = (760u32, 620u32);
        let Some(rgba) = rasterise(w, h, |ctx| {
            set_theme(ctx, choice);
            ctx.style_mut(|s| s.animation_time = 0.0);
            perm_dialog_ui(ctx, &t, &mut d, true);
        }) else {
            return;
        };
        save_png(&format!("gpu-manager-{tag}.png"), w, h, rgba);
    }
}

/// A dialog with `n` allowable items for the keep-box tests.
fn keep_test_dialog(
    n: usize,
    keep: Option<crate::permission_dialog::Keep>,
) -> crate::permission_dialog::PermDialog {
    use crate::permission_dialog::{Group, ListItem, PermDialog};
    let items = (0..n)
        .map(|i| ListItem {
            stream: None,
            raw: format!("answer:thing.{i:02}"),
            line: format!("Answer question number {i}"),
            group: Group::AnswerQuestions,
            allowable: true,
            sensitive: false,
            reason: None,
            checked: true,
            confirmed: false,
            new: false,
            before: false,
            asked: false,
            kept: false,
            info: false,
        })
        .collect();
    PermDialog {
        id: "foxglove".into(),
        name: "Foxglove".into(),
        code: "7f3a91c20b4e55d1".into(),
        path: r"C:\Program Files\Foxglove\foxglove.exe".into(),
        args: Vec::new(),
        one_run: None,
        items,
        reason: None,
        keyboard: None,
        keep,
        removed: Vec::new(),
        same_place: false,
        view: crate::permission_dialog::View {
            starts: false,
            handover: false,
            held_copy_open: false,
            cannot_close: false,
            everyday_open: true,
            args_open: false,
            group_ack: None,
        },
        reach: Default::default(),
        error: None,
    }
}

/// The dialog has no keep box: Tab order is All, Hide, the items, Allow and Not now; the binding
/// lines say the Allow carries to new builds, and nothing says "I understand" for it; Tab stays
/// inside.
#[test]
fn the_dialog_says_new_builds_keep_the_ok_and_has_no_keep_box() {
    use crate::permission_dialog::{Keep, KEEP_BINDING_2, KEEP_BINDING_3, KEEP_LABEL};
    use crate::permission_dialog_ui::perm_dialog_ids;
    let t = crate::theme::tokens(true);
    let mut d = keep_test_dialog(3, Some(Keep::offered()));
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut ids = Vec::new();
    let mut last = None;
    for i in 0..3 {
        last = Some(ctx.run(input(800.0, 900.0, vec![]), |c| {
            ids = perm_dialog_ids(c, &t, &mut d, i == 0).1;
        }));
    }
    // All, Hide, 3 items, Allow, Not now.
    assert_eq!(ids.len(), 2 + 3 + 2, "{ids:?}");
    let last = last.unwrap();
    let texts = drawn_texts(&last);
    for line in [KEEP_BINDING_2, KEEP_BINDING_3] {
        assert!(texts.iter().any(|x| x == line), "{line} in {texts:?}");
    }
    assert!(!texts.iter().any(|x| x.contains(KEEP_LABEL)), "{texts:?}");
    let upd = last.platform_output.accesskit_update.unwrap();
    assert!(!upd.nodes.iter().any(|(_, n)| n
        .label()
        .is_some_and(|l| l.starts_with("I understand: any app saved"))));
    assert!(!d.allowed().keep);
    let tab = key(Key::Tab, Modifiers::NONE);
    for _ in 0..(ids.len() + 3) {
        let _ = ctx.run(input(800.0, 900.0, vec![tab.clone()]), |c| {
            ids = perm_dialog_ids(c, &t, &mut d, false).1;
        });
        let f = ctx.memory(|m| m.focused());
        assert!(f.is_some_and(|f| ids.contains(&f)), "focus left: {f:?}");
    }
}

/// An Allow that can't carry says why and what to do, for each cause, and adds nothing to Tab
/// order.
#[test]
fn a_refused_keep_says_why_and_adds_nothing_to_tab_order() {
    use crate::permission_dialog::{Keep, KeepCause};
    use crate::permission_dialog_ui::perm_dialog_ids;
    let t = crate::theme::tokens(true);
    for c in [
        KeepCause::Drive,
        KeepCause::Synced,
        KeepCause::SyncUnknown,
        KeepCause::OpenToOthers,
    ] {
        let mut d = keep_test_dialog(2, Some(Keep::refused(c)));
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut ids = Vec::new();
        let mut out = None;
        for i in 0..3 {
            out = Some(ctx.run(input(800.0, 900.0, vec![]), |cx| {
                ids = perm_dialog_ids(cx, &t, &mut d, i == 0).1;
            }));
        }
        assert_eq!(ids.len(), 2 + 2 + 2, "{ids:?}");
        let texts = drawn_texts(&out.unwrap());
        for line in [c.why(), c.next()] {
            assert!(texts.iter().any(|x| x == line), "{line} in {texts:?}");
        }
        assert!(!d.allowed().keep);
    }
}

/// On a 720 px high window a long list scrolls inside and Allow / Not now stay on screen (the
/// binding lines are the tallest the fixed part gets).
#[test]
fn the_binding_lines_leave_the_buttons_on_a_720_px_window() {
    use crate::permission_dialog::Keep;
    use crate::permission_dialog_ui::perm_dialog_ids;
    let t = crate::theme::tokens(true);
    for n in [3usize, 30] {
        let mut d = keep_test_dialog(n, Some(Keep::offered()));
        let ctx = egui::Context::default();
        let mut ids = Vec::new();
        for i in 0..6 {
            let _ = ctx.run(input(900.0, 720.0, vec![]), |c| {
                ids = perm_dialog_ids(c, &t, &mut d, i == 0).1;
            });
        }
        let n_ids = ids.len();
        for id in &ids[n_ids - 2..] {
            let r = ctx.read_response(*id).expect("drawn").rect;
            assert!(r.bottom() <= 720.0, "n={n}: button bottom {}", r.bottom());
            assert!(r.top() >= 0.0);
        }
    }
}

/// The window's close button answers an open dialog like Esc: Not now for the Allow dialog and
/// the first-run dialog, Cancel for the keep confirm. A frame without it answers nothing.
#[test]
fn the_windows_close_button_answers_not_now() {
    use crate::permission_dialog::{KeepAnswer, KeepConfirm, PermAnswer};
    use crate::permission_dialog_ui::{
        first_run_dialog_ids, keep_confirm_ids, perm_dialog_ids, FirstRunAnswer,
    };
    let t = crate::theme::tokens(true);
    let closing = || {
        let mut raw = input(900.0, 720.0, vec![]);
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        raw
    };
    // Two quiet frames, then the close request.
    let frames = || {
        [
            input(900.0, 720.0, vec![]),
            input(900.0, 720.0, vec![]),
            closing(),
        ]
    };

    let mut d = keep_test_dialog(3, None);
    let ctx = egui::Context::default();
    let mut got = Vec::new();
    for (i, raw) in frames().into_iter().enumerate() {
        let _ = ctx.run(raw, |c| got.push(perm_dialog_ids(c, &t, &mut d, i == 0).0));
    }
    assert_eq!(got, [None, None, Some(PermAnswer::NotNow)]);

    let mut d = first_run_test_dialog();
    let ctx = egui::Context::default();
    let mut got = Vec::new();
    for (i, raw) in frames().into_iter().enumerate() {
        let _ = ctx.run(raw, |c| {
            got.push(first_run_dialog_ids(c, &t, &mut d, i == 0).0)
        });
    }
    assert_eq!(got, [None, None, Some(FirstRunAnswer::NotNow)]);

    let k = KeepConfirm {
        id: "foxglove".into(),
        name: "Foxglove".into(),
        file: "foxglove.exe".into(),
        folder: r"C:\Apps\Fox".into(),
        code: "7f3a91c20b4e55d1".into(),
        error: None,
    };
    let ctx = egui::Context::default();
    let mut got = Vec::new();
    for (i, raw) in frames().into_iter().enumerate() {
        let _ = ctx.run(raw, |c| got.push(keep_confirm_ids(c, &t, &k, i == 0).0));
    }
    assert_eq!(got, [None, None, Some(KeepAnswer::Cancel)]);
}

/// The same for the keyboard-sharing dialog (Not now) and the dev-folder Remove confirm
/// (Cancel: nothing is sent and the confirm is gone).
#[test]
fn the_windows_close_button_answers_the_other_dialogs_too() {
    use crate::keyboard_grant::{Answer, Dialog};
    let closing = |w: f32, h: f32| {
        let mut raw = input(w, h, vec![]);
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        raw
    };
    let t = crate::theme::tokens(true);
    let d = Dialog::open(r"C:\Program Files\Foxglove\foxglove.exe", false);
    let ctx = egui::Context::default();
    let mut got = Vec::new();
    let frames = [
        input(800.0, 600.0, vec![]),
        input(800.0, 600.0, vec![]),
        closing(800.0, 600.0),
    ];
    for (i, raw) in frames.into_iter().enumerate() {
        let _ = ctx.run(raw, |c| {
            got.push(crate::keyboard_grant_ui::dialog_ui(c, &t, &d, i == 0));
        });
    }
    assert_eq!(got, [None, None, Some(Answer::NotNow)]);

    let mut d = DevDriver::new("ok");
    d.press(&crate::dev_settings::remove_name(FOX));
    assert!(d.dialog_open());
    let (view, dark) = (d.view.clone(), d.dark);
    let mut sent = 0;
    let _ = d.ctx.run(closing(d.w, 1400.0), |c| {
        sent += usize::from(draw_settings_with_dev(c, dark, &view).dev.is_some());
    });
    d.frames(2, vec![]);
    assert_eq!(sent, 0);
    assert!(d.sent.is_empty());
    assert!(!d.dialog_open());
}

/// The Modules confirm: Cancel is focused on open, Enter does not keep, Esc cancels, Tab stays
/// inside, and the dialog is named and described.
#[test]
fn the_keep_confirm_answers_cancel_by_default_and_traps_tab() {
    use crate::permission_dialog::{KeepAnswer, KeepConfirm, KEEP_CONFIRM_TITLE};
    use crate::permission_dialog_ui::keep_confirm_ids;
    let k = KeepConfirm {
        id: "foxglove".into(),
        name: "Foxglove".into(),
        file: "foxglove.exe".into(),
        folder: r"C:\Apps\Fox".into(),
        code: "7f3a91c20b4e55d1".into(),
        error: None,
    };
    let t = crate::theme::tokens(true);
    let run = |frames: Vec<Vec<Event>>| {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut got = Vec::new();
        let mut ids = Vec::new();
        let mut last = None;
        for (i, ev) in frames.into_iter().enumerate() {
            last = Some(ctx.run(input(800.0, 600.0, ev), |c| {
                let (a, v) = keep_confirm_ids(c, &t, &k, i == 0);
                got.push(a);
                ids = v;
            }));
        }
        (got, ids, ctx, last.unwrap())
    };
    let (got, ids, ctx, out) = run(vec![vec![], vec![], vec![key(Key::Enter, Modifiers::NONE)]]);
    assert_eq!(
        ctx.memory(|m| m.focused()),
        Some(ids[1]),
        "Cancel is focused"
    );
    assert!(got.iter().all(|a| *a != Some(KeepAnswer::Keep)), "{got:?}");
    let dialog = out
        .platform_output
        .accesskit_update
        .unwrap()
        .nodes
        .into_iter()
        .find(|(_, n)| n.role() == egui::accesskit::Role::Dialog)
        .map(|(_, n)| {
            (
                n.label().map(str::to_owned),
                n.description().map(str::to_owned),
            )
        })
        .unwrap();
    assert_eq!(dialog.0.as_deref(), Some(KEEP_CONFIRM_TITLE));
    assert_eq!(dialog.1.as_deref(), Some(k.said().as_str()));
    let (got, _, _, _) = run(vec![vec![], vec![key(Key::Escape, Modifiers::NONE)]]);
    assert_eq!(got.last().unwrap(), &Some(KeepAnswer::Cancel));
    let tab = key(Key::Tab, Modifiers::NONE);
    let (_, ids, ctx, _) = run(vec![
        vec![],
        vec![],
        vec![tab.clone()],
        vec![tab.clone()],
        vec![tab],
    ]);
    let f = ctx.memory(|m| m.focused());
    assert!(f.is_some_and(|f| ids.contains(&f)));
}

/// Two apps for the first-run review (UX cut 3): each with its own list and its own sensitive item.
fn first_run_test_dialog() -> crate::permission_dialog::FirstRun {
    use crate::permission_dialog::{FirstRun, Group, ListItem, PermDialog};
    let it = |raw: &str, line: &str, g, sensitive| ListItem {
        stream: None,
        raw: raw.into(),
        line: line.into(),
        group: g,
        allowable: true,
        sensitive,
        reason: None,
        checked: !sensitive,
        confirmed: false,
        new: false,
        before: false,
        asked: false,
        kept: false,
        info: false,
    };
    let sec = |id: &str, name: &str, code: &str, items| PermDialog {
        id: id.into(),
        name: name.into(),
        code: code.into(),
        path: format!(r"C:\Program Files\{name}\{id}.exe"),
        args: Vec::new(),
        one_run: None,
        items,
        reason: None,
        keyboard: None,
        keep: None,
        removed: Vec::new(),
        same_place: false,
        view: Default::default(),
        reach: crate::permission_dialog::Reach {
            held: hideout_supervisor::contain::Held::Off,
            online: false,
        },
        error: None,
    };
    FirstRun {
        sections: vec![
            sec(
                "foxglove",
                "Foxglove",
                "7f3a91c20b4e55d1",
                vec![
                    it(
                        "hub.notify",
                        "Show notifications",
                        Group::MakeChanges,
                        false,
                    ),
                    it("net", "Use the network", Group::Sensitive, true),
                ],
            ),
            sec(
                "vulpes",
                "Vulpes",
                "11c0d4e9a8b73f02",
                vec![
                    it(
                        "screens.write",
                        "Change its screens",
                        Group::MakeChanges,
                        false,
                    ),
                    it(
                        "device.hid:lighting",
                        "Talk to your lighting devices",
                        Group::Sensitive,
                        true,
                    ),
                ],
            ),
        ],
        error: None,
    }
}

/// Foxglove's real kind of list (three HID classes, the network, notifications, the keyboard
/// choice, the Keep box) next to a second, smaller app.
fn first_run_realistic_dialog() -> crate::permission_dialog::FirstRun {
    use crate::permission_dialog::{Group, Keep, KeyboardChoice, ListItem};
    let mut d = first_run_test_dialog();
    let it = |raw: &str, line: &str, g, sensitive| ListItem {
        stream: None,
        raw: raw.into(),
        line: line.into(),
        group: g,
        allowable: true,
        sensitive,
        reason: None,
        checked: !sensitive,
        confirmed: false,
        new: false,
        before: false,
        asked: false,
        kept: false,
        info: false,
    };
    let fox = &mut d.sections[0];
    fox.items = vec![
        it(
            "device.hid:keyboard",
            "Talk to your keyboards",
            Group::Sensitive,
            true,
        ),
        it(
            "device.hid:lighting",
            "Talk to your lighting devices",
            Group::Sensitive,
            true,
        ),
        it(
            "device.hid:vendor",
            "Talk to devices in their own way",
            Group::Sensitive,
            true,
        ),
        it("net", "Use the network", Group::Sensitive, true),
        it(
            "hub.notify",
            "Show notifications",
            Group::MakeChanges,
            false,
        ),
        it("ui.window", "Open a window", Group::MakeChanges, false),
    ];
    fox.keyboard = Some(KeyboardChoice {
        on: false,
        expanded: false,
    });
    fox.keep = Some(Keep::offered());
    d
}

/// Review images for UX cut 3: the one first-run dialog with a section per app, real renderer.
#[test]
fn renders_the_first_run_dialog_for_review() {
    use crate::permission_dialog_ui::first_run_dialog_ui;
    for (dark, tag) in [(true, "dark"), (false, "light")] {
        let t = crate::theme::tokens(dark);
        let choice = if dark {
            ThemeChoice::Dark
        } else {
            ThemeChoice::Light
        };
        let mut d = first_run_realistic_dialog();
        let (w, h) = (760u32, 720u32);
        let Some(rgba) = rasterise_events(w, h, vec![Vec::new(); 10], |ctx| {
            set_theme(ctx, choice);
            ctx.style_mut(|s| s.animation_time = 0.0);
            first_run_dialog_ui(ctx, &t, &mut d, true);
        }) else {
            return;
        };
        save_png(&format!("firstrun-1-dialog-{tag}.png"), w, h, rgba);
    }
}

/// Tab stays inside, every section has its own boxes, Allow and Not now stay on a 720 px
/// window, and the dialog is named and described.
#[test]
fn the_first_run_dialog_traps_tab_names_itself_and_keeps_its_buttons_on_screen() {
    use crate::permission_dialog_ui::first_run_dialog_ids;
    let t = crate::theme::tokens(true);
    let mut d = first_run_test_dialog();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut ids = Vec::new();
    let mut out = None;
    for i in 0..6 {
        out = Some(ctx.run(input(900.0, 720.0, vec![]), |c| {
            ids = first_run_dialog_ids(c, &t, &mut d, i == 0).1;
        }));
    }
    // Per app: its All box and two items; then Allow and Not now.
    assert_eq!(ids.len(), 2 * 3 + 2, "{ids:?}");
    for id in &ids[ids.len() - 2..] {
        let r = ctx.read_response(*id).expect("drawn").rect;
        assert!(r.bottom() <= 720.0 && r.top() >= 0.0, "{r:?}");
    }
    let upd = out.unwrap().platform_output.accesskit_update.unwrap();
    assert!(upd.nodes.iter().any(|(_, n)| {
        n.role() == egui::accesskit::Role::Dialog && n.label() == Some("Let 2 apps run in Hideout?")
    }));
}

/// Esc and Not now grant nothing; Allow carries one entry per app with its own list code, and
/// a sensitive item that is ticked but not understood is not in it.
#[test]
fn the_first_run_dialog_answers_per_app_and_counts_only_understood_sensitive_items() {
    let mut d = first_run_test_dialog();
    d.sections[0].set_checked("net", true);
    let a = d.allowed();
    assert_eq!(a.len(), 2);
    assert_eq!(a[0].1.code, "7f3a91c20b4e55d1");
    assert_eq!(a[1].1.code, "11c0d4e9a8b73f02");
    assert!(!a[0].1.chosen.iter().any(|r| r == "net"));
    d.sections[0]
        .items
        .iter_mut()
        .find(|i| i.raw == "net")
        .unwrap()
        .confirmed = true;
    assert!(d.allowed()[0].1.chosen.iter().any(|r| r == "net"));
    // The other app's sensitive item is untouched.
    assert!(!d.allowed()[1]
        .1
        .chosen
        .iter()
        .any(|r| r == "device.hid:lighting"));
    // Esc answers Not now.
    use crate::permission_dialog_ui::{first_run_dialog_ids, FirstRunAnswer};
    let t = crate::theme::tokens(true);
    let ctx = egui::Context::default();
    let mut ans = None;
    for i in 0..3 {
        let ev = if i == 2 {
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]
        } else {
            vec![]
        };
        let _ = ctx.run(input(900.0, 800.0, ev), |c| {
            ans = first_run_dialog_ids(c, &t, &mut d, i == 0).0;
        });
    }
    assert_eq!(ans, Some(FirstRunAnswer::NotNow));
}

/// The Start with Windows dialog opens with Not now focused: Enter never turns it on.
#[test]
fn the_start_with_windows_dialog_opens_on_not_now() {
    use crate::startup_switch::{Click, Row};
    let t = theme::tokens(true);
    let row = Row {
        status: crate::startup_switch::STATUS_OFF.to_string(),
        dialog: Some(false),
        ..Default::default()
    };
    let ctx = egui::Context::default();
    let mut clicks = Vec::new();
    for i in 0..4 {
        let ev = if i == 3 {
            vec![key(Key::Enter, Modifiers::NONE)]
        } else {
            vec![]
        };
        let _ = ctx.run(input(800.0, 600.0, ev), |c| {
            egui::CentralPanel::default().show(c, |ui| {
                let a = crate::settings_view::settings_ui_with(ui, &t, "0.3.0", false, Some(&row));
                clicks.push(a.startup);
            });
        });
    }
    assert!(
        clicks.iter().all(|c| *c != Some(Click::Confirm)),
        "{clicks:?}"
    );
    assert_eq!(clicks.last().unwrap(), &Some(Click::Cancel), "{clicks:?}");
}

/// The first-run dialog of the plan (FR2): 4 sensitive asks and 17 everyday ones, as the plan
/// counts them.
fn fr2_test_dialog() -> crate::permission_dialog::PermDialog {
    use crate::permission_dialog::{Group, ListItem, PermDialog, View};
    let mk = |raw: String, line: &str, group, sensitive: bool| ListItem {
        stream: None,
        raw,
        line: line.into(),
        group,
        allowable: true,
        sensitive,
        reason: None,
        checked: !sensitive,
        confirmed: false,
        new: false,
        before: false,
        asked: false,
        kept: false,
        info: false,
    };
    let mut items = vec![
        mk(
            "device.hid:keyboard".into(),
            "Talk to your keyboard (USB)",
            Group::Sensitive,
            true,
        ),
        mk(
            "device.hid:lighting".into(),
            "Talk to your PC's lighting devices",
            Group::Sensitive,
            true,
        ),
        mk(
            "device.hid:vendor".into(),
            "Talk to other devices from the same maker",
            Group::Sensitive,
            true,
        ),
        mk("net".into(), "Go online", Group::Sensitive, true),
    ];
    for i in 0..17 {
        items.push(mk(
            format!("provide:gizmo.m{i:02}"),
            &format!("Answer question number {i}"),
            Group::AnswerQuestions,
            false,
        ));
    }
    PermDialog {
        id: "gizmo-keys".into(),
        name: "Gizmo Keys".into(),
        code: "7f3a91c20b4e55d1".into(),
        path: r"C:\Users\someone\Programs\Gizmo\gizmo.exe".into(),
        args: Vec::new(),
        one_run: None,
        items,
        reason: None,
        keyboard: None,
        keep: None,
        removed: Vec::new(),
        same_place: false,
        view: View {
            starts: true,
            handover: false,
            held_copy_open: false,
            cannot_close: false,
            everyday_open: false,
            args_open: false,
            group_ack: Some(false),
        },
        reach: crate::permission_dialog::Reach {
            held: hideout_supervisor::contain::Held::Off,
            online: false,
        },
        error: None,
    }
}

/// On a 720 px window the first-run dialog keeps Allow and Not now on screen, collapsed and
/// with the everyday items shown; Show lists the 17 items without granting anything, and the
/// 4 sensitive items stay unticked until the user ticks them. Review images for both.
#[test]
fn the_first_run_dialog_collapses_the_everyday_items_on_a_720_px_window() {
    use crate::permission_dialog_ui::perm_dialog_ids;
    let t = crate::theme::tokens(true);
    for open in [false, true] {
        let mut d = fr2_test_dialog();
        d.view.everyday_open = open;
        let ctx = egui::Context::default();
        let mut ids = Vec::new();
        for i in 0..6 {
            let _ = ctx.run(input(900.0, 720.0, vec![]), |c| {
                ids = perm_dialog_ids(c, &t, &mut d, i == 0).1;
            });
        }
        // The group I understand (the 4 sensitive boxes are greyed and out of Tab order until
        // it is ticked), the everyday box, [Hide|Show], [17 items], Allow, Not now.
        assert_eq!(
            ids.len(),
            1 + 1 + 1 + if open { 17 } else { 0 } + 2,
            "open={open}"
        );
        for id in &ids[ids.len() - 2..] {
            let r = ctx.read_response(*id).expect("drawn").rect;
            assert!(r.bottom() <= 720.0 && r.top() >= 0.0, "open={open}: {r:?}");
        }
        // Not "and start" while the sensitive items are unticked: the app is not limited.
        assert_eq!(d.allow_label(), "Allow 17");
        d.set_group_ack(true);
        assert_eq!(d.allow_label(), "Allow and start");
        d.set_group_ack(false);
        assert_eq!(
            d.count(),
            17,
            "the sensitive items are not granted until understood"
        );
        // A kept app asking to go online has the longest line under the list.
        use hideout_supervisor::contain::Held;
        for (w, held) in [760.0, 480.0]
            .into_iter()
            .flat_map(|w| [(w, Held::Off), (w, Held::Contained)])
        {
            let mut d = fr2_test_dialog();
            d.view.everyday_open = open;
            d.reach.held = held;
            let ctx = egui::Context::default();
            let mut ids = Vec::new();
            for i in 0..6 {
                let _ = ctx.run(input(w, 720.0, vec![]), |c| {
                    ids = perm_dialog_ids(c, &t, &mut d, i == 0).1;
                });
            }
            let ack = ctx.read_response(ids[0]).expect("drawn");
            assert!(
                ack.interact_rect.height() >= ack.rect.height() - 0.5,
                "open={open} w={w} {held:?}: I understand is cut off: {:?} of {:?}",
                ack.interact_rect,
                ack.rect
            );
            for id in &ids[ids.len() - 2..] {
                let r = ctx.read_response(*id).expect("drawn").rect;
                assert!(
                    r.bottom() <= 720.0 && r.top() >= 0.0,
                    "open={open} w={w} {held:?}: {r:?}"
                );
            }
            d.set_group_ack(true);
            for _ in 0..2 {
                let _ = ctx.run(input(w, 720.0, vec![]), |c| {
                    ids = perm_dialog_ids(c, &t, &mut d, false).1;
                });
            }
            // Tab order is the order on screen: the box, then the four items it covers.
            let tops: Vec<f32> = ids[..5]
                .iter()
                .map(|id| ctx.read_response(*id).expect("drawn").rect.top())
                .collect();
            assert!(
                tops.windows(2).all(|p| p[0] < p[1]),
                "w={w} {held:?}: {tops:?}"
            );
        }
        let tag = if open { "shown" } else { "collapsed" };
        // Dark 760 px as before, plus light, and a narrow 480 px window where lines wrap.
        for (suffix, dark, w, understood) in [
            ("", true, 760, false),
            ("-light", false, 760, false),
            ("-narrow", true, 480, false),
            ("-understood", true, 760, true),
            ("-understood-light", false, 760, true),
            ("-understood-narrow", true, 480, true),
        ] {
            let tk = crate::theme::tokens(dark);
            let Some(rgba) = rasterise(w, 720, |ctx| {
                set_theme(
                    ctx,
                    if dark {
                        ThemeChoice::Dark
                    } else {
                        ThemeChoice::Light
                    },
                );
                ctx.style_mut(|s| s.animation_time = 0.0);
                let mut d = fr2_test_dialog();
                d.view.everyday_open = open;
                d.set_group_ack(understood);
                crate::permission_dialog_ui::perm_dialog_ui(ctx, &tk, &mut d, true);
            }) else {
                continue;
            };
            save_png(&format!("first-run-fr3-{tag}{suffix}.png"), w, 720, rgba);
        }
    }
}

/// Show lists the everyday items and Hide closes them again; the box over them still ticks and
/// clears all 17 at once.
#[test]
fn show_and_hide_open_the_everyday_items() {
    use crate::permission_dialog_ui::perm_dialog_ids;
    let t = crate::theme::tokens(true);
    let mut d = fr2_test_dialog();
    let ctx = egui::Context::default();
    let mut ids = Vec::new();
    for i in 0..3 {
        let _ = ctx.run(input(900.0, 900.0, vec![]), |c| {
            ids = perm_dialog_ids(c, &t, &mut d, i == 0).1;
        });
    }
    let show = ids[2];
    let r = ctx.read_response(show).expect("drawn").rect;
    let click = |p: egui::Pos2| {
        vec![
            Event::PointerMoved(p),
            Event::PointerButton {
                pos: p,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos: p,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ]
    };
    let _ = ctx.run(input(900.0, 900.0, click(r.center())), |c| {
        ids = perm_dialog_ids(c, &t, &mut d, false).1;
    });
    assert!(d.view.everyday_open, "Show opens the list");
    assert_eq!(d.count(), 17, "Show grants and changes nothing");
    d.toggle_all();
    assert_eq!(d.count(), 0);
    d.toggle_all();
    assert_eq!(d.count(), 17);
}

/// The group "I understand": one click ticks and confirms the four sensitive items (nothing
/// counts before it), each item can still be unticked by itself, an item ticked again while the
/// box is on is covered by it, and clearing the box takes all four back.
#[test]
fn the_group_i_understand_confirms_every_sensitive_item_and_each_stays_untickable() {
    use crate::permission_dialog_ui::perm_dialog_ids;
    let t = crate::theme::tokens(true);
    let mut d = fr2_test_dialog();
    let ctx = egui::Context::default();
    let mut ids = Vec::new();
    for i in 0..3 {
        let _ = ctx.run(input(900.0, 900.0, vec![]), |c| {
            ids = perm_dialog_ids(c, &t, &mut d, i == 0).1;
        });
    }
    assert_eq!(d.count(), 17, "nothing sensitive counts before the click");
    // Greyed until the click: only the group box, the everyday box, Show, Allow, Not now.
    assert_eq!(
        ids.len(),
        5,
        "the sensitive boxes are not tabbable before the click"
    );
    let click = |p: egui::Pos2| {
        let b = |pressed| Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        vec![Event::PointerMoved(p), b(true), b(false)]
    };
    let ack = ctx.read_response(ids[0]).expect("drawn").rect;
    let _ = ctx.run(input(900.0, 900.0, click(ack.center())), |c| {
        ids = perm_dialog_ids(c, &t, &mut d, false).1;
    });
    assert!(d.group_understood());
    assert_eq!(d.count(), 21, "one click confirms the four");
    assert!(d
        .items
        .iter()
        .filter(|i| i.sensitive)
        .all(|i| i.checked && i.confirmed));
    // The next frame draws the four boxes live: the group box, 4 items, everyday, Show, 2.
    let _ = ctx.run(input(900.0, 900.0, vec![]), |c| {
        ids = perm_dialog_ids(c, &t, &mut d, false).1;
    });
    assert_eq!(ids.len(), 4 + 5);
    // One item off by itself: it stops counting, the rest stay.
    d.set_checked("net", false);
    assert_eq!(d.count(), 20);
    assert_eq!(d.allow_label(), "Allow 20");
    // The same item ticked again by hand (the UI marks it covered while the box is on).
    let _ = ctx.run(input(900.0, 900.0, vec![]), |c| {
        ids = perm_dialog_ids(c, &t, &mut d, false).1;
    });
    let net = ctx.read_response(ids[4]).expect("drawn").rect;
    let _ = ctx.run(input(900.0, 900.0, click(net.center())), |c| {
        ids = perm_dialog_ids(c, &t, &mut d, false).1;
    });
    assert_eq!(d.count(), 21);
    // Unticking all four one by one clears the group box by itself.
    for raw in SENSITIVE_RAWS {
        d.set_checked(raw, false);
    }
    let _ = ctx.run(input(900.0, 900.0, vec![]), |c| {
        ids = perm_dialog_ids(c, &t, &mut d, false).1;
    });
    assert!(!d.group_understood(), "no item ticked, no I understand");
    assert_eq!(d.count(), 17);
    // Ticking the box again, then clearing it, takes all four back.
    d.set_group_ack(true);
    d.set_group_ack(false);
    assert!(d
        .items
        .iter()
        .filter(|i| i.sensitive)
        .all(|i| !i.checked && !i.confirmed));
}

const SENSITIVE_RAWS: [&str; 4] = [
    "device.hid:keyboard",
    "device.hid:lighting",
    "device.hid:vendor",
    "net",
];

/// In the group form the risk sentence of every item the group note does not say stays on
/// screen: every key press, the GPU manager, AI requests, stored secrets. Devices and the
/// network are in the note, so they add no line.
#[test]
fn the_group_form_keeps_the_risk_sentence_of_items_the_note_does_not_say() {
    use crate::permission_dialog::{Group, ListItem};
    let mk = |raw: &str| ListItem {
        stream: None,
        raw: raw.into(),
        line: "line".into(),
        group: Group::Sensitive,
        allowable: true,
        sensitive: true,
        reason: None,
        checked: false,
        confirmed: false,
        new: false,
        before: false,
        asked: false,
        kept: false,
        info: false,
    };
    for raw in SENSITIVE_RAWS {
        assert_eq!(mk(raw).group_risk_line("Gizmo Keys"), None, "{raw}");
    }
    for (raw, says) in [
        ("key.events", "see every key you press"),
        ("provide:gpu.broker", "see every AI request from every app"),
        ("ai.ask:chat", "send questions to an AI service"),
        ("secrets.ref:token", "use a secret you stored"),
        (
            "something.new",
            "do something Hideout can't describe in a line",
        ),
    ] {
        let line = mk(raw).group_risk_line("Gizmo Keys").expect(raw);
        assert!(
            line.starts_with("This lets Gizmo Keys ") && line.contains(says),
            "{raw}: {line}"
        );
    }
}

/// A re-ask or any dialog without the group box keeps one "I understand" per sensitive item.
#[test]
fn without_the_group_box_each_sensitive_item_keeps_its_own_i_understand() {
    let mut d = fr2_test_dialog();
    d.view.group_ack = None;
    d.set_group_ack(true);
    assert_eq!(d.count(), 17, "no group box, no group confirm");
    assert!(!d.group_understood());
}

/// A page that hands the shell words to announce (a rebuild restart finishing, say).
struct SaysPage(Arc<Mutex<Vec<String>>>);

impl Page for SaysPage {
    fn id(&self) -> &str {
        "modules"
    }
    fn title(&self) -> &str {
        "Modules"
    }
    fn ui(&mut self, ui: &mut egui::Ui, _t: &Tokens) {
        ui.label("A hub page.");
    }
    fn take_said(&mut self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

/// The words a page hands over are said once through the polite announcement, and later
/// frames do not say them again.
#[test]
fn a_pages_words_are_announced_once_politely() {
    let ctx = ctx();
    ctx.enable_accesskit();
    let dir = temp_dir("page-says");
    let queue = Arc::new(Mutex::new(Vec::new()));
    let mut hub = hub_with_pages(&dir, None, vec![Box::new(SaysPage(queue.clone()))]);
    let _ = frames(&ctx, &mut hub, vec![]);
    assert!(hub.announce.is_none());
    queue
        .lock()
        .unwrap()
        .push("Foxglove rebuilt and restarted".into());
    let said = |out: &egui::FullOutput| -> Vec<egui::accesskit::NodeId> {
        out.platform_output
            .accesskit_update
            .iter()
            .flat_map(|u| u.nodes.iter())
            .filter(|(_, n)| {
                n.live() == Some(egui::accesskit::Live::Polite)
                    && n.label() == Some("Foxglove rebuilt and restarted")
            })
            .map(|(id, _)| *id)
            .collect()
    };
    let first = ctx.run(input(1100.0, 640.0, vec![]), |c| hub.frame(c));
    let second = ctx.run(input(1100.0, 640.0, vec![]), |c| hub.frame(c));
    // One node, one id: the screen reader says it when it appears and not again.
    let (a, b) = (said(&first), said(&second));
    assert_eq!(a.len(), 1, "one polite node on the first frame");
    assert_eq!(a, b, "the same node (same id) on the next frame");
    let n = hub.announce.as_ref().map(|a| a.n);
    assert!(n.is_some());
    assert!(queue.lock().unwrap().is_empty());
    let _ = ctx.run(input(1100.0, 640.0, vec![]), |c| hub.frame(c));
    assert_eq!(hub.announce.as_ref().map(|a| a.n), n);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review images of the plain-words fact lines (L3 of sec-1332): the sensors app's dialog (a
/// wide write, one exact read), a wider read beside an exact one, and two keys no table knows.
/// Light, dark and a narrow window (`HIDEOUT_REVIEW_DIR`, files `built-consent-*.png`).
#[test]
fn renders_the_consent_copy_for_review() {
    use crate::permission_dialog::{Group, ListItem, PermDialog};
    use crate::permission_dialog_ui::perm_dialog_ui;
    use hideout_contract::permission::fact_words;

    let up = |s: String| {
        let mut c = s.chars();
        c.next().map_or_else(String::new, |f| {
            f.to_uppercase().chain(c).collect::<String>()
        })
    };
    let item = |raw: &str, line: String| ListItem {
        stream: None,
        raw: raw.into(),
        line,
        group: Group::ShareStatus,
        allowable: true,
        sensitive: false,
        reason: None,
        checked: false,
        confirmed: false,
        new: false,
        before: false,
        asked: false,
        kept: false,
        info: false,
    };
    let dialog = || {
        let mut items: Vec<ListItem> = [
            ("facts.write:sensor.*", false, "sensor.*"),
            ("facts.read:keyboard.game_mode", true, "keyboard.game_mode"),
            ("facts.read:keyboard.*", true, "keyboard.*"),
            ("facts.write:weather.temp", false, "weather.temp"),
            ("facts.read:weather.*", true, "weather.*"),
        ]
        .into_iter()
        .map(|(raw, read, key)| item(raw, up(fact_words(read, key))))
        .collect();
        items.sort_by_key(|i| i.raw.clone());
        PermDialog {
            id: "sensors".into(),
            name: "Sensors".into(),
            code: "7f3a91c20b4e55d1".into(),
            path: r"C:\Program Files\Foxglove\sensors.exe".into(),
            args: Vec::new(),
            one_run: None,
            items,
            reason: None,
            keyboard: None,
            keep: None,
            removed: Vec::new(),
            same_place: false,
            view: Default::default(),
            reach: crate::permission_dialog::Reach {
                held: hideout_supervisor::contain::Held::Off,
                online: false,
            },
            error: None,
        }
    };
    for (dark, name) in [(true, "dark"), (false, "light")] {
        let t = crate::theme::tokens(dark);
        let choice = if dark {
            ThemeChoice::Dark
        } else {
            ThemeChoice::Light
        };
        for (size, w, h) in [("wide", 760u32, 760u32), ("narrow", 420, 900)] {
            let mut d = dialog();
            d.view.everyday_open = true;
            let Some(rgba) = rasterise(w, h, |ctx| {
                set_theme(ctx, choice);
                ctx.style_mut(|s| s.animation_time = 0.0);
                perm_dialog_ui(ctx, &t, &mut d, true);
            }) else {
                eprintln!("no system font; render test skipped");
                return;
            };
            save_png(&format!("built-consent-{size}-{name}.png"), w, h, rgba);
        }
    }
}

// ---- R5: Settings > Developer ---------------------------------------------------------------

fn dev_view(case: &str) -> crate::dev_settings::DevView {
    use crate::dev_settings::{AppState, DevApp, DevRow, DevView, Note, Problem};
    let app = |name: &str, state| DevApp {
        id: name.to_lowercase().replace(' ', "-"),
        name: name.into(),
        state,
    };
    let ok = DevRow {
        path: r"D:\dev\foxglove".into(),
        apps: vec![
            app("Foxglove", AppState::Running),
            app("Vulpes", AppState::NeedsOk),
            app("Gizmo Keys", AppState::NotKept),
            app("Tally", AppState::NotAllowed),
        ],
        problem: None,
        also_inside: None,
    };
    match case {
        "off" => DevView::default(),
        "off-listed" => DevView {
            on: false,
            folders: vec![DevRow {
                path: r"D:\dev\foxglove".into(),
                apps: vec![],
                problem: None,
                also_inside: None,
            }],
            ..Default::default()
        },
        "empty" => DevView {
            on: true,
            restart: true,
            ..Default::default()
        },
        "turned-on" => DevView {
            on: true,
            restart: true,
            switch_note: Some(Note {
                text: crate::dev_settings::TURNED_ON.into(),
                error: false,
            }),
            ..Default::default()
        },
        "turned-off" => DevView {
            folders: vec![DevRow {
                path: r"D:\dev\foxglove".into(),
                apps: vec![],
                problem: None,
                also_inside: None,
            }],
            switch_note: Some(Note {
                text: crate::dev_settings::TURNED_OFF.into(),
                error: false,
            }),
            ..Default::default()
        },
        "busy" => DevView {
            switch_note: Some(Note {
                text: crate::dev_settings::USE_BUSY.into(),
                error: true,
            }),
            ..Default::default()
        },
        "from-env" => DevView {
            on: true,
            from_env: true,
            restart: true,
            folders: vec![ok],
            ..Default::default()
        },
        "problem" => DevView {
            on: true,
            restart: false,
            folders: vec![
                ok,
                DevRow {
                    path: r"D:\shared\tools".into(),
                    apps: vec![
                        app("Relay", AppState::Ignored),
                        app("Probe", AppState::Ignored),
                    ],
                    problem: Some(Problem::FolderOpen),
                    also_inside: None,
                },
                DevRow {
                    path: r"D:\dev\new-app".into(),
                    apps: vec![
                        app("Sensor Hub", AppState::Off),
                        app("Beacon", AppState::Restarting),
                        app("Lamp", AppState::Stopped),
                    ],
                    problem: None,
                    also_inside: None,
                },
            ],
            note: Some(Note {
                text: Problem::Profile.line().into(),
                error: true,
            }),
            ..Default::default()
        },
        // DF3/DF4: each way a listed folder stops qualifying, and a folder held by another one.
        "df34" => DevView {
            on: true,
            restart: true,
            folders: vec![
                DevRow {
                    path: r"D:\dev\app".into(),
                    apps: vec![app("Foxglove", AppState::Running)],
                    problem: None,
                    also_inside: None,
                },
                DevRow {
                    path: r"D:\dev\app\tools".into(),
                    apps: vec![],
                    problem: None,
                    also_inside: Some(r"D:\dev\app".into()),
                },
                DevRow {
                    path: r"E:\usb\app".into(),
                    apps: vec![app("Relay", AppState::Ignored)],
                    problem: Some(Problem::PlugIn),
                    also_inside: None,
                },
                DevRow {
                    path: r"\\nas\share\app".into(),
                    apps: vec![],
                    problem: Some(Problem::NetworkDrive),
                    also_inside: None,
                },
                DevRow {
                    path: r"C:\Users\me\Sync\app".into(),
                    apps: vec![app("Probe", AppState::Ignored)],
                    problem: Some(Problem::Cloud),
                    also_inside: None,
                },
                DevRow {
                    path: r"F:\mounted\app".into(),
                    apps: vec![],
                    problem: Some(Problem::VirtualDrive),
                    also_inside: None,
                },
                DevRow {
                    path: r"C:\Users\me\Unsure\app".into(),
                    apps: vec![app("Beacon", AppState::Ignored)],
                    problem: Some(Problem::CloudUnknown),
                    also_inside: None,
                },
            ],
            note: Some(Note {
                text: Problem::Cloud.line().into(),
                error: true,
            }),
            ..Default::default()
        },
        "inside" => DevView {
            on: true,
            restart: true,
            folders: vec![ok],
            note: Some(Note {
                text: crate::dev_settings::inside_line(r"D:\dev\foxglove"),
                error: false,
            }),
            ..Default::default()
        },
        "added" => DevView {
            on: true,
            restart: true,
            folders: vec![ok],
            note: Some(Note {
                text: crate::dev_settings::added_line(&["Vulpes".into(), "Gizmo Keys".into()]),
                error: false,
            }),
            ..Default::default()
        },
        _ => DevView {
            on: true,
            restart: true,
            folders: vec![ok],
            note: Some(Note {
                text: crate::dev_settings::ADDED.into(),
                error: false,
            }),
            ..Default::default()
        },
    }
}

fn draw_settings_with_dev(
    c: &egui::Context,
    dark: bool,
    view: &crate::dev_settings::DevView,
) -> crate::settings_view::Actions {
    let t = theme::tokens(dark);
    let mut acts = None;
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(egui::Color32::from_rgb(t.bg.0, t.bg.1, t.bg.2))
                .inner_margin(egui::Margin::same(24)),
        )
        .show(c, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                acts = Some(crate::settings_view::settings_ui_full(
                    ui,
                    &t,
                    "0.3.0",
                    false,
                    None,
                    Some(view),
                ));
            });
        });
    acts.unwrap()
}

/// The Developer section, light, dark and narrow, dev on with a problem row and dev off, for the
/// UX review. Images go to `HIDEOUT_REVIEW_DIR`.
#[test]
fn renders_the_developer_settings_for_review() {
    for (case, dark, w, h, file) in [
        ("ok", true, 720u32, 760u32, "r5-developer-dark.png"),
        ("ok", false, 720, 760, "r5-developer-light.png"),
        ("problem", true, 720, 980, "r5-developer-problem-dark.png"),
        ("problem", false, 720, 980, "r5-developer-problem-light.png"),
        ("empty", false, 720, 640, "r5-developer-empty-light.png"),
        ("ok", true, 360, 1100, "r5-developer-narrow-dark.png"),
        ("ok", false, 360, 1100, "r5-developer-narrow-light.png"),
        (
            "problem",
            false,
            360,
            1400,
            "r5-developer-problem-narrow-light.png",
        ),
        ("off-listed", true, 720, 520, "r5-developer-off-dark.png"),
        ("off-listed", false, 720, 520, "r5-developer-off-light.png"),
        ("off-listed", true, 720, 520, "df5-off-dark.png"),
        ("off-listed", false, 720, 520, "df5-off-light.png"),
        ("off-listed", false, 360, 760, "df5-off-narrow-light.png"),
        ("ok", false, 720, 760, "df2-apps-light.png"),
        ("added", false, 720, 760, "df2-added-light.png"),
        ("added", true, 720, 760, "df2-added-dark.png"),
        ("added", false, 360, 1200, "df2-added-narrow-light.png"),
        ("ok", true, 720, 760, "df2-apps-dark.png"),
        ("ok", false, 360, 1200, "df2-apps-narrow-light.png"),
        ("problem", false, 720, 1100, "df2-states-light.png"),
        ("problem", true, 720, 1100, "df2-states-dark.png"),
        ("problem", false, 360, 1500, "df2-states-narrow-light.png"),
        ("df34", false, 720, 1300, "df34-refusals-light.png"),
        ("df34", true, 720, 1300, "df34-refusals-dark.png"),
        ("df34", false, 360, 2100, "df34-refusals-narrow-light.png"),
        ("inside", false, 720, 760, "df34-inside-light.png"),
        ("off", false, 720, 420, "f10-off-light.png"),
        ("off", true, 720, 420, "f10-off-dark.png"),
        ("off", false, 360, 560, "f10-off-narrow-light.png"),
        ("turned-on", false, 720, 720, "f10-turned-on-light.png"),
        ("turned-off", false, 720, 560, "f10-turned-off-light.png"),
        ("busy", true, 720, 480, "f10-busy-dark.png"),
        ("from-env", false, 720, 800, "f10-from-env-light.png"),
    ] {
        let view = dev_view(case);
        let choice = if dark {
            ThemeChoice::Dark
        } else {
            ThemeChoice::Light
        };
        let Some(rgba) = rasterise_in(choice, w, h, Vec::new(), |c| {
            draw_settings_with_dev(c, dark, &view);
        }) else {
            eprintln!("no system font; render test skipped");
            return;
        };
        save_png(file, w, h, rgba);
    }
}

type Seen = Vec<(
    egui::accesskit::Role,
    Option<String>,
    Option<egui::accesskit::Live>,
)>;

fn accesskit_nodes(view: &crate::dev_settings::DevView) -> Seen {
    let ctx = ctx();
    ctx.enable_accesskit();
    let mut last = None;
    for _ in 0..3 {
        last = Some(ctx.run(input(720.0, 900.0, vec![]), |c| {
            draw_settings_with_dev(c, true, view);
        }));
    }
    last.unwrap()
        .platform_output
        .accesskit_update
        .iter()
        .flat_map(|u| u.nodes.iter())
        .map(|(_, n)| {
            (
                n.role(),
                n.label().or(n.value()).map(String::from),
                n.live(),
            )
        })
        .collect()
}

/// #1553: while a save waits, "Saving..." is said once, politely, at its control, and every
/// saving control keeps its name and its saved position and is off.
#[test]
fn a_waiting_save_says_saving_and_turns_the_saving_controls_off() {
    use crate::dev_settings::{Saving, ADD, RESTART_SWITCH, SAVING, USE_SWITCH};
    use egui::accesskit::{Live, Role, Toggled};
    let remove = r"Remove dev folder D:\dev\foxglove";
    for saving in [
        None,
        Some(Saving::Folders),
        Some(Saving::Add),
        Some(Saving::Remove(r"D:\dev\foxglove".into())),
        Some(Saving::Restart),
    ] {
        let mut view = dev_view("problem");
        view.note = None;
        view.saving = saving.clone();
        let ctx = ctx();
        ctx.enable_accesskit();
        let mut last = None;
        for _ in 0..3 {
            last = Some(ctx.run(input(720.0, 900.0, vec![]), |c| {
                draw_settings_with_dev(c, true, &view);
            }));
        }
        let nodes = last
            .unwrap()
            .platform_output
            .accesskit_update
            .unwrap()
            .nodes;
        let named = |name: &str| {
            let found = nodes
                .iter()
                .map(|(_, n)| n)
                .filter(|n| n.role() != Role::TextRun && n.label().or(n.value()) == Some(name));
            found.collect::<Vec<_>>()
        };
        let said = named(SAVING);
        assert_eq!(said.len(), usize::from(saving.is_some()), "{saving:?}");
        assert!(said.iter().all(|n| n.live() == Some(Live::Polite)));
        for name in [remove, ADD, RESTART_SWITCH] {
            let control = named(name);
            assert_eq!(control.len(), 1, "{name}: {saving:?}");
            assert_eq!(
                control[0].is_disabled(),
                saving.is_some(),
                "{name}: {saving:?}"
            );
        }
        assert_eq!(named(RESTART_SWITCH)[0].toggled(), Some(Toggled::False));
        // Dev folders are on: no switch (slice 8b), except at its own save that waits, where it
        // keeps its saved position and is off.
        let switch = named(USE_SWITCH);
        if saving == Some(Saving::Folders) {
            assert_eq!(switch.len(), 1);
            assert!(switch[0].is_disabled());
            assert_eq!(switch[0].toggled(), Some(Toggled::True));
        } else {
            assert!(switch.is_empty(), "{saving:?}");
        }
    }
}

/// What a screen reader gets: the Remove buttons are named with their folder, the switch is a
/// checkbox with its words, the note is a polite live region, and dev off has nothing to act on.
#[test]
fn the_developer_section_reads_well_to_a_screen_reader() {
    use egui::accesskit::{Live, Role};
    let on = accesskit_nodes(&dev_view("problem"));
    let button = |name: &str| {
        on.iter()
            .any(|(r, l, _)| *r == Role::Button && l.as_deref() == Some(name))
    };
    assert!(button(r"Remove dev folder D:\dev\foxglove"), "{on:?}");
    assert!(button(r"Remove dev folder D:\shared\tools"), "{on:?}");
    assert!(button(crate::dev_settings::ADD), "{on:?}");
    assert!(
        on.iter().any(|(r, l, _)| *r == Role::CheckBox
            && l.as_deref() == Some(crate::dev_settings::RESTART_SWITCH)),
        "{on:?}"
    );
    assert!(
        on.iter().any(|(_, l, live)| {
            l.as_deref() == Some(crate::dev_settings::Problem::Profile.line())
                && live.is_some_and(|x| x != Live::Off)
        }),
        "the note is a live region: {on:?}"
    );
    // DF3/DF4: every row line, and "Also inside", is text a screen reader reaches.
    let df = accesskit_nodes(&dev_view("df34"));
    for want in [
        crate::dev_settings::Problem::PlugIn.row_line().to_string(),
        crate::dev_settings::Problem::NetworkDrive
            .row_line()
            .to_string(),
        crate::dev_settings::Problem::Cloud.row_line().to_string(),
        crate::dev_settings::Problem::VirtualDrive
            .row_line()
            .to_string(),
        crate::dev_settings::Problem::CloudUnknown
            .row_line()
            .to_string(),
        crate::dev_settings::also_inside_line(r"D:\dev\app"),
    ] {
        assert!(
            df.iter()
                .any(|(_, l, _)| l.as_deref() == Some(want.as_str())),
            "{want}: {df:?}"
        );
    }
    assert!(
        df.iter().any(|(_, l, live)| {
            l.as_deref() == Some(crate::dev_settings::Problem::Cloud.line())
                && live.is_some_and(|x| x != Live::Off)
        }),
        "the refusal is a live region: {df:?}"
    );
    // Off with folders listed: the switch, the off line and the paths, no control of the list.
    let off = accesskit_nodes(&dev_view("off-listed"));
    let has = |nodes: &Seen, want: &str| nodes.iter().any(|(_, l, _)| l.as_deref() == Some(want));
    let switch = |nodes: &Seen| {
        nodes.iter().any(|(r, l, _)| {
            *r == Role::CheckBox && l.as_deref() == Some(crate::dev_settings::USE_SWITCH)
        })
    };
    assert!(switch(&off), "{off:?}");
    assert!(has(&off, crate::dev_settings::MODE_OFF), "{off:?}");
    assert!(has(&off, r"D:\dev\foxglove"), "{off:?}");
    let no_controls = |nodes: &Seen| {
        !nodes.iter().any(|(role, l, _)| {
            *role != Role::TextRun
                && l.as_deref().is_some_and(|l| {
                    l.starts_with("Remove dev folder")
                        || l == crate::dev_settings::ADD
                        || l == crate::dev_settings::RESTART_SWITCH
                })
        })
    };
    assert!(no_controls(&off), "{off:?}");
    // Off and nothing listed: the switch and its line only.
    let bare = accesskit_nodes(&dev_view("off"));
    assert!(switch(&bare), "{bare:?}");
    assert!(has(&bare, crate::dev_settings::HEADING), "{bare:?}");
    assert!(has(&bare, crate::dev_settings::USE_SUB), "{bare:?}");
    for gone in [
        crate::dev_settings::MODE_OFF,
        crate::dev_settings::FOLDERS_HEADING,
        crate::dev_settings::EMPTY,
        crate::dev_settings::INTRO,
    ] {
        assert!(!has(&bare, gone), "{gone}: {bare:?}");
    }
    assert!(no_controls(&bare), "{bare:?}");
    // On (the default, slice 8b): the section's line, no switch and no off line.
    assert!(!has(&on, crate::dev_settings::MODE_OFF), "{on:?}");
    assert!(has(&on, crate::dev_settings::INTRO), "{on:?}");
    assert!(!switch(&on), "{on:?}");
}

/// F10, slice 8b: only while dev folders are off is there a switch, a checkbox named by its line
/// and described by the line under it; a click on it turns them on and asks nothing else. On
/// (the default) there is no switch to turn them off.
#[test]
fn the_use_dev_folders_switch_only_turns_them_on() {
    use crate::dev_settings::{self as w, DevClick};
    use egui::accesskit::Role;
    let mut d = DevDriver::new("off");
    assert!(d.sent.is_empty(), "drawing asks for nothing");
    let id = d.id_of(Role::CheckBox, w::USE_SWITCH).expect("the switch");
    assert_eq!(d.names[&id].2, w::USE_SUB);
    d.press(w::USE_SWITCH);
    assert_eq!(d.sent, [DevClick::Folders(true)]);
    let d = DevDriver::new("empty");
    assert!(d.id_of(Role::CheckBox, w::USE_SWITCH).is_none());
    assert!(d.names.values().any(|(_, l, _)| l == w::INTRO));
}

/// F10, slice 8b: started with the path on, as with dev folders on by default: no switch and no
/// line that tells the user to turn it off; the list and Add are there.
#[test]
fn started_with_the_path_on_there_is_no_switch() {
    use crate::dev_settings as w;
    use egui::accesskit::Role;
    let ctx = ctx();
    ctx.enable_accesskit();
    let view = dev_view("from-env");
    let mut last = None;
    for _ in 0..3 {
        last = Some(ctx.run(input(720.0, 900.0, vec![]), |c| {
            draw_settings_with_dev(c, true, &view);
        }));
    }
    let nodes = last
        .unwrap()
        .platform_output
        .accesskit_update
        .unwrap()
        .nodes;
    assert!(!nodes
        .iter()
        .any(|(_, n)| n.role() == Role::CheckBox && n.label() == Some(w::USE_SWITCH)));
    let has = |want: &str| {
        nodes
            .iter()
            .any(|(_, n)| n.label().or(n.value()) == Some(want))
    };
    assert!(has(w::INTRO) && has(w::ADD));
}

/// F10: a change of the saved state is said once, politely; opening the page says nothing, and
/// the line shown after turning it is not announced a second time. A refusal is announced.
#[test]
fn a_change_of_the_switch_is_said_once() {
    use crate::dev_settings as w;
    use egui::accesskit::{Live, Role};
    let said = |d: &mut DevDriver| {
        d.names.clear();
        d.frames(1, vec![]);
        let of = |r: Role| {
            let found = d
                .names
                .values()
                .filter(|(role, l, _)| *role == r && (l == w::SAID_ON || l == w::SAID_OFF));
            found.map(|(_, l, _)| l.clone()).collect::<Vec<_>>()
        };
        of(Role::Status)
    };
    let mut d = DevDriver::new("off");
    assert!(said(&mut d).is_empty(), "opening the page says nothing");
    d.view = dev_view("turned-on");
    d.frames(2, vec![]);
    assert_eq!(said(&mut d), [w::SAID_ON]);
    // Long after: gone, with no frame asked for in between.
    d.frames(200, vec![]);
    assert!(said(&mut d).is_empty());
    d.view = dev_view("turned-off");
    d.frames(2, vec![]);
    assert_eq!(said(&mut d), [w::SAID_OFF]);
    let live = |view: &crate::dev_settings::DevView, text: &str| {
        accesskit_nodes(view)
            .iter()
            .any(|(_, l, live)| l.as_deref() == Some(text) && live == &Some(Live::Polite))
    };
    assert!(!live(&dev_view("turned-on"), w::TURNED_ON));
    assert!(!live(&dev_view("turned-off"), w::TURNED_OFF));
    assert!(live(&dev_view("busy"), w::USE_BUSY));
    // After turning off, the off line is not repeated under the note that says the same.
    assert!(accesskit_nodes(&dev_view("turned-off"))
        .iter()
        .all(|(_, l, _)| l.as_deref() != Some(w::MODE_OFF)));
}

/// F10: turning it never moves the focus, and Tab goes list rows, Add, restart switch (dev
/// folders on: no switch, slice 8b).
#[test]
fn tab_goes_through_the_list_and_turning_moves_no_focus() {
    use crate::dev_settings as w;
    let mut d = DevDriver::new("ok");
    let mut seen = vec![];
    for _ in 0..40 {
        d.frames(1, vec![key(Key::Tab, Modifiers::NONE)]);
        let Some(f) = d.focused() else { continue };
        let done = f == w::RESTART_SWITCH;
        seen.push(f);
        if done {
            break;
        }
    }
    let at = |name: &str| {
        seen.iter()
            .position(|n| n == name)
            .unwrap_or_else(|| panic!("{name}: {seen:?}"))
    };
    let order = [
        w::remove_name(FOX),
        w::ADD.to_string(),
        w::RESTART_SWITCH.to_string(),
    ];
    let found: Vec<usize> = order.iter().map(|n| at(n)).collect();
    assert!(found.windows(2).all(|p| p[0] < p[1]), "{seen:?}");
    // The state changing under a page nobody focused leaves it unfocused.
    let mut d = DevDriver::new("off");
    d.view = dev_view("turned-on");
    d.frames(3, vec![]);
    assert_eq!(d.focused(), None);
}

/// One page the tests drive frame by frame: a persistent context, a view they may change, and
/// the accessibility names of what was drawn.
struct DevDriver {
    ctx: egui::Context,
    view: crate::dev_settings::DevView,
    dark: bool,
    w: f32,
    names: HashMap<egui::accesskit::NodeId, (egui::accesskit::Role, String, String)>,
    sent: Vec<crate::dev_settings::DevClick>,
}

impl DevDriver {
    fn new(case: &str) -> Self {
        let ctx = ctx();
        ctx.enable_accesskit();
        let mut d = Self {
            ctx,
            view: dev_view(case),
            dark: true,
            w: 720.0,
            names: HashMap::new(),
            sent: Vec::new(),
        };
        d.frames(3, vec![]);
        d
    }

    fn frames(&mut self, n: usize, events: Vec<Event>) {
        let mut events = Some(events);
        for _ in 0..n {
            let raw = input(self.w, 1400.0, events.take().unwrap_or_default());
            let view = self.view.clone();
            let dark = self.dark;
            let sent = &mut self.sent;
            let out = self.ctx.run(raw, |c| {
                if let Some(d) = draw_settings_with_dev(c, dark, &view).dev {
                    sent.push(d);
                }
            });
            if let Some(u) = &out.platform_output.accesskit_update {
                for (id, n) in &u.nodes {
                    self.names.insert(
                        *id,
                        (
                            n.role(),
                            n.label().or(n.value()).unwrap_or_default().to_string(),
                            n.description().unwrap_or_default().to_string(),
                        ),
                    );
                }
            }
        }
    }

    fn id_of(&self, role: egui::accesskit::Role, label: &str) -> Option<egui::accesskit::NodeId> {
        self.names
            .iter()
            .find(|(_, (r, l, _))| *r == role && l == label)
            .map(|(id, _)| *id)
    }

    /// Presses the named button (by its accessible name), then lets the page settle.
    fn press(&mut self, label: &str) {
        self.press_only(label);
        self.frames(2, vec![]);
    }

    /// The click frame alone: the hub changes the view before the next frame draws.
    fn press_only(&mut self, label: &str) {
        let id = self
            .id_of(egui::accesskit::Role::Button, label)
            .or_else(|| self.id_of(egui::accesskit::Role::CheckBox, label))
            .or_else(|| self.id_of(egui::accesskit::Role::Link, label))
            .unwrap_or_else(|| panic!("no button {label}"));
        let req = egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target: id,
            data: None,
        };
        self.frames(1, vec![Event::AccessKitActionRequest(req)]);
    }

    fn has_button(&self, label: &str) -> bool {
        self.id_of(egui::accesskit::Role::Button, label).is_some()
    }

    fn dialog_open(&mut self) -> bool {
        // Names of nodes that are gone from the page stay in the map: read a fresh frame.
        self.names.clear();
        self.frames(1, vec![]);
        self.names.values().any(|(r, l, _)| {
            *r == egui::accesskit::Role::Dialog && l == crate::dev_settings::CONFIRM_TITLE
        })
    }

    /// The accessible name of the focused widget.
    fn focused(&mut self) -> Option<String> {
        self.names.clear();
        self.frames(1, vec![]);
        let f = self.ctx.memory(|m| m.focused())?;
        self.names
            .get(&egui::accesskit::NodeId(f.value()))
            .map(|(_, l, _)| l.clone())
    }
}

const FOX: &str = r"D:\dev\foxglove";

/// DF2: each app is one line with its state in words, a screen reader hears it as one label,
/// the link names its app, and a row Hideout ignores still lists what was stored.
#[test]
fn app_lines_say_their_state_in_words() {
    let d = DevDriver::new("problem");
    let has = |label: &str| d.names.values().any(|(_, l, _)| l == label);
    for l in [
        "Foxglove, running",
        "Vulpes, needs your OK",
        "Gizmo Keys, not kept over rebuilds yet",
        "Tally, not allowed yet",
        "Relay, not kept while Hideout ignores this folder",
        "Sensor Hub, off",
        "Beacon, restarting",
        "Lamp, stopped",
    ] {
        assert!(has(l), "{l}: {:?}", d.names.values().collect::<Vec<_>>());
    }
    for (role, l) in [
        (egui::accesskit::Role::Link, "Review Vulpes"),
        (egui::accesskit::Role::Link, "Review Gizmo Keys"),
        (egui::accesskit::Role::Link, "Set up Tally"),
    ] {
        assert!(d.id_of(role, l).is_some(), "{l}");
    }
    // No link for a running, off, restarting, stopped or ignored app.
    for l in [
        "Review Foxglove",
        "Review Relay",
        "Review Beacon",
        "Set up Lamp",
    ] {
        assert!(d.id_of(egui::accesskit::Role::Link, l).is_none(), "{l}");
    }
    // A row with apps does not also say there are none.
    assert!(!has(crate::dev_settings::NO_APPS) || d.view.folders.iter().any(|r| r.apps.is_empty()));
}

/// DF2: Review... and Set up... send the app's id, once, and nothing else.
#[test]
fn review_and_set_up_send_their_app() {
    use crate::dev_settings::DevClick;
    let mut d = DevDriver::new("ok");
    d.press("Review Vulpes");
    assert_eq!(d.sent, vec![DevClick::Review("vulpes".into())]);
    d.sent.clear();
    d.press("Review Gizmo Keys");
    assert_eq!(d.sent, vec![DevClick::Review("gizmo-keys".into())]);
    d.sent.clear();
    d.press("Set up Tally");
    assert_eq!(d.sent, vec![DevClick::SetUp("tally".into())]);
    d.frames(3, vec![]);
    assert_eq!(d.sent.len(), 1);
}

/// Each click the section makes. Add carries no path (the hub opens the picker itself). Remove
/// sends nothing until the confirm is answered: a count of two clicks.
#[test]
fn the_developer_section_sends_its_clicks() {
    use crate::dev_settings::{self as w, DevClick};
    let mut d = DevDriver::new("ok");
    d.press(w::ADD);
    assert_eq!(d.sent, vec![DevClick::Add]);
    d.sent.clear();
    d.press(w::RESTART_SWITCH);
    assert_eq!(d.sent, vec![DevClick::Restart(false)]);
    d.sent.clear();
    // Remove: click 1 asks and sends nothing; click 2 (Remove folder) sends exactly one.
    d.press(&w::remove_name(FOX));
    assert!(d.sent.is_empty(), "Remove... only asks: {:?}", d.sent);
    assert!(d.dialog_open());
    d.press(w::CONFIRM_OK);
    assert_eq!(d.sent, vec![DevClick::Remove(FOX.into())]);
    // Nothing else is sent by the settling frames, and the dialog is closed.
    d.frames(3, vec![]);
    assert_eq!(d.sent.len(), 1);
    assert!(!d.dialog_open());
}

/// Cancel and Esc send nothing and put the focus back on the same Remove...
#[test]
fn the_remove_confirm_cancels_with_the_button_and_with_escape() {
    use crate::dev_settings::{self as w};
    let mut d = DevDriver::new("ok");
    // Cancel is what has the focus when the confirm opens.
    d.press(&w::remove_name(FOX));
    assert!(d.dialog_open());
    assert_eq!(d.focused().as_deref(), Some(w::CONFIRM_CANCEL));
    d.press(w::CONFIRM_CANCEL);
    assert!(d.sent.is_empty());
    assert!(!d.dialog_open());
    assert_eq!(d.focused(), Some(w::remove_name(FOX)));
    // Escape does the same.
    d.press(&w::remove_name(FOX));
    assert!(d.dialog_open());
    d.frames(1, vec![key(Key::Escape, Modifiers::NONE)]);
    d.frames(2, vec![]);
    assert!(d.sent.is_empty());
    assert!(!d.dialog_open());
    assert_eq!(d.focused(), Some(w::remove_name(FOX)));
    // Enter on the opening focus is Cancel: it never removes.
    d.press(&w::remove_name(FOX));
    d.frames(1, vec![key(Key::Enter, Modifiers::NONE)]);
    d.frames(2, vec![]);
    assert!(d.sent.is_empty(), "{:?}", d.sent);
}

/// A click outside the dialog is Cancel too: nothing is sent, the dialog closes, and the focus
/// goes back to the same Remove...
#[test]
fn a_click_outside_the_remove_confirm_cancels_it() {
    use crate::dev_settings::{self as w};
    let mut d = DevDriver::new("ok");
    d.press(&w::remove_name(FOX));
    assert!(d.dialog_open());
    let at = egui::pos2(4.0, 1390.0);
    let b = |pressed| Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    d.frames(1, vec![Event::PointerMoved(at)]);
    d.frames(1, vec![b(true)]);
    d.frames(1, vec![b(false)]);
    d.frames(3, vec![]);
    assert!(d.sent.is_empty(), "{:?}", d.sent);
    assert!(!d.dialog_open());
    assert_eq!(d.focused(), Some(w::remove_name(FOX)));
}

/// After Remove folder the focus goes to the next row's Remove..., else the previous one's, else
/// Add a folder....
#[test]
fn focus_after_a_removal_goes_to_the_next_row_then_the_previous_then_add() {
    use crate::dev_settings::{self as w, DevRow};
    let row = |p: &str| DevRow {
        path: p.into(),
        apps: vec![],
        problem: None,
        also_inside: None,
    };
    let rows = [r"D:\a", r"D:\b", r"D:\c"];
    let view = |list: &[&str]| crate::dev_settings::DevView {
        on: true,
        restart: true,
        folders: list.iter().map(|p| row(p)).collect(),
        ..Default::default()
    };
    // Middle row: the next one (c).
    let mut d = DevDriver::new("empty");
    d.view = view(&rows);
    d.frames(3, vec![]);
    d.press(&w::remove_name(r"D:\b"));
    d.press_only(w::CONFIRM_OK);
    d.view = view(&[r"D:\a", r"D:\c"]);
    d.frames(3, vec![]);
    assert_eq!(d.focused(), Some(w::remove_name(r"D:\c")));
    // Last row: the previous one (a).
    d.press(&w::remove_name(r"D:\c"));
    d.press_only(w::CONFIRM_OK);
    d.view = view(&[r"D:\a"]);
    d.frames(3, vec![]);
    assert_eq!(d.focused(), Some(w::remove_name(r"D:\a")));
    // The only row: Add a folder...
    d.press(&w::remove_name(r"D:\a"));
    d.press_only(w::CONFIRM_OK);
    d.view = view(&[]);
    d.frames(3, vec![]);
    assert_eq!(d.focused().as_deref(), Some(w::ADD));
    // A save that failed leaves the row: the focus stays on its own Remove....
    let mut d = DevDriver::new("empty");
    d.view = view(&[r"D:\a", r"D:\b"]);
    d.frames(3, vec![]);
    d.press(&w::remove_name(r"D:\a"));
    d.press(w::CONFIRM_OK);
    d.frames(3, vec![]);
    assert_eq!(d.focused(), Some(w::remove_name(r"D:\a")));
}

/// A row that goes while its confirm is open (removed elsewhere) takes the confirm with it.
#[test]
fn a_confirm_for_a_folder_that_went_closes() {
    use crate::dev_settings::{self as w};
    let mut d = DevDriver::new("ok");
    d.press(&w::remove_name(FOX));
    assert!(d.dialog_open());
    d.view = dev_view("empty");
    d.frames(3, vec![]);
    assert!(!d.dialog_open());
    assert!(d.sent.is_empty());
}

/// What a screen reader gets from the dialog: its title names it, its body describes it, and it
/// says the running copy stays and the next build asks.
#[test]
fn the_remove_confirm_reads_well_to_a_screen_reader() {
    use crate::dev_settings::{self as w};
    let mut d = DevDriver::new("ok");
    d.press(&w::remove_name(FOX));
    d.names.clear();
    d.frames(2, vec![]);
    let (_, label, desc) = d
        .names
        .values()
        .find(|(r, ..)| *r == egui::accesskit::Role::Dialog)
        .cloned()
        .expect("a dialog");
    assert_eq!(label, w::CONFIRM_TITLE);
    assert!(desc.contains(FOX), "{desc}");
    assert!(desc.contains("keeps running"), "{desc}");
    assert!(desc.contains("next build asks for your OK again"), "{desc}");
    assert!(d.has_button(w::CONFIRM_CANCEL));
    assert!(d.has_button(w::CONFIRM_OK));
}

/// The confirm, light, dark and narrow, with apps and without, for the UX review.
#[test]
fn renders_the_remove_confirm_for_review() {
    for (case, dark, width, h, file) in [
        ("ok", true, 720u32, 640u32, "df1-remove-confirm-dark.png"),
        ("ok", false, 720, 640, "df1-remove-confirm-light.png"),
        ("ok", true, 360, 900, "df1-remove-confirm-narrow-dark.png"),
        ("ok", false, 360, 900, "df1-remove-confirm-narrow-light.png"),
        (
            "empty-app",
            false,
            720,
            640,
            "df1-remove-confirm-noapps-light.png",
        ),
    ] {
        let path = if case == "empty-app" {
            r"D:\dev\new-app"
        } else {
            FOX
        };
        let view = dev_view(if case == "empty-app" { "problem" } else { case });
        let choice = if dark {
            ThemeChoice::Dark
        } else {
            ThemeChoice::Light
        };
        let mut opened = false;
        let Some(rgba) = rasterise_in(choice, width, h, vec![Vec::new(); 12], |c| {
            if !opened {
                opened = true;
                crate::settings_view::open_remove_confirm(c, path);
            }
            draw_settings_with_dev(c, dark, &view);
        }) else {
            eprintln!("no system font; render test skipped");
            return;
        };
        save_png(file, width, h, rgba);
    }
}

#[test]
fn the_empty_lines_say_app_never_module() {
    for line in [EMPTY_PALETTE, hideout_panels::tray::EMPTY_TILES_LINE] {
        assert!(!line.to_lowercase().contains("module"), "{line:?}");
    }
    assert_eq!(
        EMPTY_PALETTE,
        "No commands yet. Apps add their actions and pages here."
    );
}

/// A page with rows in Home's Connected section (the keyboard's and the outside programs', as
/// the Apps page hands them over; the two the shell draws from its facts stand beside them).
struct ConnPage(bool);

impl Page for ConnPage {
    fn id(&self) -> &str {
        "modules"
    }
    fn title(&self) -> &str {
        "Apps"
    }
    fn ui(&mut self, ui: &mut egui::Ui, _t: &Tokens) {
        ui.label("A hub page.");
    }
    fn connected(&mut self, ui: &mut egui::Ui, t: &Tokens) -> usize {
        use crate::connected::{row_ui, Row};
        if !self.0 {
            return 0;
        }
        let rows = [
            Row {
                title: crate::connected::WALLPAPERS,
                state: None,
                line: "Paused by Arete.",
                button: crate::connected::RESUME,
                button_name: crate::connected::RESUME_NAME,
                main: false,
            },
            Row {
                title: "Keyboard",
                state: Some(("On", t.ok)),
                line: "Allowed on 3 May.",
                button: "Turn off",
                button_name: "Turn off",
                main: false,
            },
            Row {
                title: "Programs outside Hideout",
                state: None,
                line: "obs-cli.exe and 2 more. 1 waits for your answer.",
                button: crate::connected::MANAGE,
                button_name: "Manage programs outside Hideout",
                main: false,
            },
            Row {
                title: crate::connected::SEEN,
                state: None,
                line: "obs64.exe and 2 more",
                button: crate::connected::MANAGE,
                button_name: crate::connected::SEEN_NAME,
                main: false,
            },
        ];
        for r in &rows {
            let _ = row_ui(ui, t, r);
        }
        rows.len()
    }
}

fn node_labels(out: &egui::FullOutput) -> Vec<String> {
    out.platform_output
        .accesskit_update
        .iter()
        .flat_map(|u| u.nodes.iter())
        .flat_map(|(_, n)| [n.label(), n.value()])
        .flatten()
        .map(str::to_string)
        .collect()
}

/// Home's Connected section draws the rows its pages hand over, each a named group with a
/// named button; with none it says so.
#[test]
fn home_lists_what_its_pages_say_is_connected() {
    for (rows, tag) in [(true, "conn-rows"), (false, "conn-none")] {
        let ctx = ctx();
        ctx.enable_accesskit();
        let dir = temp_dir(tag);
        let mut hub = hub_raw(&dir, None, vec![Box::new(ConnPage(rows))]);
        assert_eq!(hub.tabs.active_id(), Some(&TabId::page(HOME)));
        let out = frames(&ctx, &mut hub, vec![]);
        let said = node_labels(&out);
        let has = |s: &str| said.iter().any(|l| l == s);
        assert!(has(crate::connected::HEADING), "{said:?}");
        assert_eq!(has("Keyboard, On. Allowed on 3 May."), rows, "{said:?}");
        assert_eq!(has("Turn off"), rows);
        assert_eq!(has("Manage programs outside Hideout"), rows);
        assert_eq!(has(crate::connected::NONE), !rows, "{said:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Review images of Home with its Connected section: rows in both themes, and nothing
/// connected (`HIDEOUT_REVIEW_DIR`, files `built-home-connected*.png`).
#[test]
fn renders_home_connected_for_review() {
    for (rows, theme, h, file) in [
        (true, ThemeChoice::Dark, 900u32, "built-home-connected.png"),
        (
            true,
            ThemeChoice::Light,
            900,
            "built-home-connected-light.png",
        ),
        (
            false,
            ThemeChoice::Dark,
            640,
            "built-home-connected-none.png",
        ),
    ] {
        let dir = temp_dir("conn-png");
        let mut hub = hub_raw(&dir, None, vec![Box::new(ConnPage(rows))]);
        let Some(rgba) = rasterise_in(theme, 944, h, Vec::new(), |c| hub.frame(c)) else {
            eprintln!("no system font; render test skipped");
            return;
        };
        save_png(file, 944, h, rgba);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Every text the dialog drew this frame, as a screen reader gets it.
fn drawn_texts(out: &egui::FullOutput) -> Vec<String> {
    let upd = out.platform_output.accesskit_update.as_ref().unwrap();
    upd.nodes
        .iter()
        .flat_map(|(_, n)| [n.label(), n.value(), n.description()])
        .flatten()
        .map(str::to_owned)
        .collect()
}

/// #1452, checklist 2 and 11: a long argument list shows its first four and a "Show all" link
/// that is in Tab order, opens the whole list from the keyboard, and Tab still stays inside.
#[test]
fn the_show_all_link_of_the_arguments_is_reached_and_used_from_the_keyboard() {
    use crate::permission_dialog_ui::perm_dialog_ids;
    let t = crate::theme::tokens(true);
    let mut d = keep_test_dialog(3, None);
    d.args = (1..=6).map(|i| format!("--arg-{i}")).collect();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut ids = Vec::new();
    let mut last = None;
    for i in 0..3 {
        last = Some(ctx.run(input(800.0, 900.0, vec![]), |c| {
            ids = perm_dialog_ids(c, &t, &mut d, i == 0).1;
        }));
    }
    // The link, All, Hide, 3 items, Allow, Not now.
    assert_eq!(ids.len(), 1 + 2 + 3 + 2, "{ids:?}");
    let texts = drawn_texts(last.as_ref().unwrap());
    let has = |texts: &[String], l: &str| texts.iter().any(|x| x == l);
    assert!(has(&texts, "Runs with 6 arguments:"), "{texts:?}");
    assert!(has(&texts, "\u{201c}--arg-4\u{201d}"));
    assert!(!has(&texts, "\u{201c}--arg-5\u{201d}"), "collapsed");
    assert!(has(&texts, "Show all 6 arguments"), "the link is named");
    // Collapsed or not, the dialog speaks every argument.
    let spoken = texts
        .iter()
        .find(|x| x.contains("Runs with 6 arguments: "))
        .expect("the dialog says the arguments");
    assert!(spoken.contains("\u{201c}--arg-6\u{201d}"), "{spoken}");
    // Tab reaches the link and stays inside.
    let link = ids[0];
    let tab = key(Key::Tab, Modifiers::NONE);
    let mut reached = false;
    for _ in 0..(ids.len() + 3) {
        let _ = ctx.run(input(800.0, 900.0, vec![tab.clone()]), |c| {
            ids = perm_dialog_ids(c, &t, &mut d, false).1;
        });
        let f = ctx.memory(|m| m.focused());
        assert!(f.is_some_and(|f| ids.contains(&f)), "focus left: {f:?}");
        reached |= f == Some(link);
    }
    assert!(reached, "Tab reaches the link");
    // Space on the focused link opens the list.
    for _ in 0..(ids.len() + 1) {
        if ctx.memory(|m| m.focused()) == Some(link) {
            break;
        }
        let _ = ctx.run(input(800.0, 900.0, vec![tab.clone()]), |c| {
            ids = perm_dialog_ids(c, &t, &mut d, false).1;
        });
    }
    assert_eq!(ctx.memory(|m| m.focused()), Some(link));
    let mut answer = None;
    for events in [vec![key(Key::Space, Modifiers::NONE)], vec![], vec![]] {
        last = Some(ctx.run(input(800.0, 900.0, events), |c| {
            let (a, i) = perm_dialog_ids(c, &t, &mut d, false);
            answer = answer.take().or(a);
            ids = i;
        }));
    }
    assert!(answer.is_none(), "the link answers nothing");
    assert!(d.view.args_open);
    let texts = drawn_texts(last.as_ref().unwrap());
    for i in 1..=6 {
        assert!(has(&texts, &format!("\u{201c}--arg-{i}\u{201d}")), "{i}");
    }
    assert!(has(&texts, "Show fewer"));
    assert!(!has(&texts, "Show fewer arguments"));
    assert_eq!(ids[0], link, "the link keeps its place");
    for _ in 0..(ids.len() + 3) {
        let _ = ctx.run(input(800.0, 900.0, vec![tab.clone()]), |c| {
            ids = perm_dialog_ids(c, &t, &mut d, false).1;
        });
        let f = ctx.memory(|m| m.focused());
        assert!(f.is_some_and(|f| ids.contains(&f)), "focus left: {f:?}");
    }
}

/// #1452, checklist 1, 3, 5 and 6 as drawn: no arguments draw nothing; an argument with
/// characters that can't be shown gets the note; an empty one is marked; a one-run app has no
/// keep box and neither "this copy" line.
#[test]
fn the_dialog_draws_the_arguments_and_the_one_run_lines() {
    use crate::permission_dialog::{Keep, ARGS_NOTE, KEEP_LABEL};
    use crate::permission_dialog_ui::perm_dialog_ids;
    use hideout_contract::permission::OneRun;
    let t = crate::theme::tokens(true);
    let draw = |d: &mut crate::permission_dialog::PermDialog| {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut ids = Vec::new();
        let mut last = None;
        for i in 0..3 {
            last = Some(ctx.run(input(800.0, 900.0, vec![]), |c| {
                ids = perm_dialog_ids(c, &t, d, i == 0).1;
            }));
        }
        (drawn_texts(&last.unwrap()), ids.len())
    };
    let (plain, n_plain) = draw(&mut keep_test_dialog(2, Some(Keep::offered())));
    assert!(
        !plain.iter().any(|x| x.starts_with("Runs with")),
        "{plain:?}"
    );
    assert!(plain.iter().any(|x| x.contains("(the file above)")));

    let mut d = keep_test_dialog(2, Some(Keep::offered()));
    d.args = vec!["a\u{201d}\nb".into(), String::new()];
    let (texts, n) = draw(&mut d);
    assert_eq!(n, n_plain, "two arguments add nothing to Tab order");
    assert!(texts.iter().any(|x| x == "Runs with 2 arguments:"));
    assert!(
        texts.iter().any(|x| x == "\u{201c}a'b\u{201d}"),
        "{texts:?}"
    );
    assert!(texts.iter().any(|x| x == "\u{201c}\u{201d} (empty)"));
    assert!(texts.iter().any(|x| x == ARGS_NOTE));
    assert!(texts
        .iter()
        .any(|x| x.contains("(the file and arguments above)")));

    // A long argument is cut while the list is closed, with a link that opens it whole.
    let long: String = ('a'..='z').cycle().take(300).collect();
    let mut c = keep_test_dialog(2, Some(Keep::offered()));
    c.args = vec!["--config".into(), long.clone()];
    let (texts, n) = draw(&mut c);
    assert_eq!(n, n_plain + 1, "the link is in Tab order");
    let cut = crate::permission_dialog::arg_line_cut(&long);
    assert!(cut.contains("more characters)"), "{cut}");
    assert!(texts.contains(&cut), "{texts:?}");
    // Drawn cut, spoken whole.
    let whole = format!("\u{201c}{long}\u{201d}");
    assert!(!texts.contains(&whole), "{texts:?}");
    assert!(texts.iter().any(|x| x.contains(&whole)), "{texts:?}");
    assert!(
        texts.iter().any(|x| x == "Show whole arguments"),
        "{texts:?}"
    );
    c.view.args_open = true;
    let (texts, n) = draw(&mut c);
    assert_eq!(n, n_plain + 1);
    assert!(texts.contains(&whole), "{texts:?}");
    assert!(!texts.iter().any(|x| x.contains("more characters)")));
    assert!(texts.iter().any(|x| x == "Show fewer"), "{texts:?}");

    let mut r = keep_test_dialog(2, None);
    r.path = r"C:\Python312\python.exe".into();
    r.args = vec!["-m".into(), "fox".into()];
    r.one_run = Some(OneRun::Scripts);
    let (texts, n) = draw(&mut r);
    assert_eq!(n, n_plain, "no keep box either way");
    for line in r.binding_text() {
        assert!(texts.contains(&line), "{line} in {texts:?}");
    }
    assert!(!texts
        .iter()
        .any(|x| x.contains("this copy") || x.contains(KEEP_LABEL)));
}

/// A few frames of `add` in a panel, with what a screen reader gets from the last.
fn read_panel(mut add: impl FnMut(&mut egui::Ui)) -> egui::FullOutput {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut last = None;
    for _ in 0..3 {
        last = Some(ctx.run(input(900.0, 1200.0, vec![]), |c| {
            egui::CentralPanel::default().show(c, |ui| add(ui));
        }));
    }
    last.unwrap()
}

/// The names of everything that can take the focus, sorted.
fn focusable_names(out: &egui::FullOutput) -> Vec<String> {
    let upd = out.platform_output.accesskit_update.as_ref().unwrap();
    let mut names: Vec<String> = upd
        .nodes
        .iter()
        .filter(|(_, n)| n.supports_action(egui::accesskit::Action::Focus))
        .map(|(_, n)| n.label().unwrap_or_default().to_owned())
        .collect();
    names.sort();
    names
}

fn alpha_section(
    items: &[(
        &str,
        &str,
        crate::permission_dialog::Group,
        crate::permission_dialog::ItemWord,
    )],
    held: hideout_supervisor::contain::Held,
) -> crate::permission_dialog::Section {
    use crate::permission_dialog::{Section, SectionItem};
    Section {
        id: "m.a".into(),
        name: "Alpha".into(),
        items: items
            .iter()
            .map(|(raw, line, group, word)| SectionItem {
                stream: None,
                raw: (*raw).into(),
                line: (*line).into(),
                group: *group,
                word: *word,
                answered: false,
            })
            .collect(),
        allowed_on: None,
        history: Vec::new(),
        kept_void: None,
        keep: None,
        can_change: true,
        note: None,
        held,
        info_held: held,
    }
}

/// #1534, checks 2, 3, 4 and 6 as drawn on an app's page: a row with no switch says so and has
/// nothing to press or to focus; the rows with a switch keep theirs.
#[test]
fn a_row_with_no_switch_is_drawn_without_anything_to_press() {
    use crate::permission_dialog::{Group, ItemWord, CHANGE, NO_SWITCH_ROW, TURN_ALL_OFF};
    use crate::permission_dialog_ui::section_ui;
    use hideout_supervisor::contain::Held;
    let t = crate::theme::tokens(true);
    let window = (
        "ui.window",
        "Open a window",
        Group::MakeChanges,
        ItemWord::NoSwitch,
    );
    let secret = (
        "secrets.ref:vault",
        "A secret kept elsewhere",
        Group::Sensitive,
        ItemWord::NoSwitch,
    );
    let s = alpha_section(
        &[
            ("net", "Go online", Group::Sensitive, ItemWord::Off),
            (
                "files",
                "Read and write your files",
                Group::MakeChanges,
                ItemWord::Allowed,
            ),
            window,
            secret,
            (
                "screens.write",
                "Change its screens",
                Group::MakeChanges,
                ItemWord::Waits,
            ),
        ],
        Held::Off,
    );
    let out = read_panel(|ui| {
        section_ui(ui, &t, &s, true);
    });
    let texts = drawn_texts(&out);
    let has = |l: &str| texts.iter().any(|x| x == l);
    assert!(
        has("Alpha \u{b7} Permissions, 1 allowed, 2 with no switch"),
        "{texts:?}"
    );
    for i in &s.items {
        assert!(has(&s.row_said(i)), "{} in {texts:?}", i.raw);
        // Every line under a row that is spoken is drawn too.
        if let Some(under) = s.row_line(i) {
            assert!(has(&under), "{under} in {texts:?}");
        }
    }
    assert!(has(
        "Make changes when an app asks: Open a window, No switch. Not limited: Alpha can do \
         this on its own."
    ));
    // The one Turn off is the allowed item's; no switch has no Change either.
    let mut names = vec![
        CHANGE.to_string(),
        "Show each permission".to_string(),
        "Turn off: Read and write your files".to_string(),
        TURN_ALL_OFF.to_string(),
    ];
    names.sort();
    assert_eq!(focusable_names(&out), names);

    // Only rows with no switch: nothing to turn off at all.
    let mut s = alpha_section(&[window, secret], Held::Contained);
    s.can_change = false;
    let out = read_panel(|ui| {
        section_ui(ui, &t, &s, true);
    });
    let texts = drawn_texts(&out);
    let has = |l: &str| texts.iter().any(|x| x == l);
    assert!(
        has("Alpha \u{b7} Permissions, 2 with no switch"),
        "{texts:?}"
    );
    assert!(has(NO_SWITCH_ROW), "{texts:?}");
    assert!(!texts.iter().any(|x| x.contains("allowed")), "{texts:?}");
    assert_eq!(focusable_names(&out), ["Show each permission"]);
}

/// #1534, checks 5 and 6 as drawn on the Access page: a row with no switch reads as drawn and
/// has no button.
#[test]
fn the_access_page_has_no_button_where_nothing_is_switched() {
    use crate::access_view::{access_ui, group};
    use crate::permission_dialog::{Group, ItemWord};
    use hideout_supervisor::contain::Held;
    let t = crate::theme::tokens(true);
    let s = alpha_section(
        &[
            ("net", "Go online", Group::Sensitive, ItemWord::Off),
            (
                "secrets.ref:vault",
                "A secret kept elsewhere",
                Group::Sensitive,
                ItemWord::NoSwitch,
            ),
            (
                "ui.window",
                "Open a window",
                Group::Sensitive,
                ItemWord::NoSwitch,
            ),
        ],
        Held::Contained,
    );
    let groups = group(&[s]);
    let out = read_panel(|ui| {
        access_ui(ui, &t, &groups, None, None, false);
    });
    let texts = drawn_texts(&out);
    let has = |l: &str| texts.iter().any(|x| x == l);
    for g in &groups {
        for r in &g.rows {
            assert!(has(&r.said(g.thing)), "{} in {texts:?}", r.raw);
            assert!(has(r.word.word()), "{texts:?}");
            if let Some(under) = r.row_line() {
                assert!(has(&under), "{under} in {texts:?}");
            }
        }
    }
    assert_eq!(
        focusable_names(&out),
        [
            "Change what Alpha is allowed: Go online",
            "Files and saved secrets, Sensitive \u{b7} 1 app, 1 with no switch",
            "Network, Sensitive \u{b7} 1 app, nothing allowed",
            "Windows on screen, Sensitive \u{b7} 1 app, 1 with no switch, 1 not limited",
        ]
    );
}

/// #1534, checks 6 and 7 as drawn: the items with no switch are their own group before "Can't
/// be allowed", plain text with no box, no "I understand" and nothing in the Tab order.
#[test]
fn the_dialog_lists_items_with_no_switch_as_plain_text() {
    use crate::permission_dialog::{
        Group, ListItem, PermDialog, NOT_LIMITED_ITEM, NO_SWITCH, NO_SWITCH_LINE,
    };
    use crate::permission_dialog_ui::perm_dialog_ids;
    use egui::accesskit::{Action, Role};
    use hideout_supervisor::contain::Held;
    let t = crate::theme::tokens(true);
    let item = |raw: &str, line: &str, group: Group| ListItem {
        stream: None,
        raw: raw.into(),
        line: line.into(),
        group,
        allowable: group != Group::CantBeAllowed,
        sensitive: group == Group::Sensitive,
        reason: None,
        checked: false,
        confirmed: false,
        new: false,
        before: false,
        asked: false,
        kept: false,
        info: false,
    };
    let dialog = |with: bool| -> PermDialog {
        let mut d = keep_test_dialog(0, None);
        d.reach.held = Held::Off;
        let mut mute = item(
            "audio.inputs.mute",
            "Mute your microphone",
            Group::MakeChanges,
        );
        mute.checked = true;
        d.items = vec![
            item("net", "Go online", Group::Sensitive),
            mute,
            item("hid.raw", "Raw device data", Group::CantBeAllowed),
        ];
        if with {
            let mut secret = item(
                "secrets.ref:vault",
                "A secret kept elsewhere",
                Group::Sensitive,
            );
            // Ticked or not, it asks for no "I understand".
            secret.checked = true;
            let mut window = item("ui.window", "Open a window", Group::MakeChanges);
            window.checked = true;
            window.new = true;
            d.items.push(secret);
            d.items.push(window);
        }
        d
    };
    let draw = |d: &mut PermDialog| {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut ids = Vec::new();
        let mut last = None;
        for i in 0..3 {
            last = Some(ctx.run(input(800.0, 1200.0, vec![]), |c| {
                ids = perm_dialog_ids(c, &t, d, i == 0).1;
            }));
        }
        // Tab stays on the widgets listed.
        let tab = key(Key::Tab, Modifiers::NONE);
        for _ in 0..(ids.len() + 3) {
            let _ = ctx.run(input(800.0, 1200.0, vec![tab.clone()]), |c| {
                ids = perm_dialog_ids(c, &t, d, false).1;
            });
            let f = ctx.memory(|m| m.focused());
            assert!(f.is_some_and(|f| ids.contains(&f)), "focus left: {f:?}");
        }
        (last.unwrap(), ids.len())
    };
    let (_, without) = draw(&mut dialog(false));
    let (out, with) = draw(&mut dialog(true));
    assert_eq!(with, without, "nothing added to the Tab order");

    let texts = drawn_texts(&out);
    let has = |l: &str| texts.iter().any(|x| x == l);
    for line in [
        NO_SWITCH,
        NO_SWITCH_LINE,
        "No switch, 2 items",
        "A secret kept elsewhere",
        "Open a window",
        "New",
        NOT_LIMITED_ITEM,
    ] {
        assert!(has(line), "{line} in {texts:?}");
    }
    assert!(
        !texts.iter().any(|x| x.contains("use a secret you stored")),
        "{texts:?}"
    );

    let nodes = &out.platform_output.accesskit_update.as_ref().unwrap().nodes;
    let top = |heading: &str| {
        nodes
            .iter()
            .find(|(_, n)| n.role() == Role::Label && n.value() == Some(heading))
            .and_then(|(_, n)| n.bounds())
            .unwrap_or_else(|| panic!("no heading {heading}: {texts:?}"))
            .y0
    };
    let changes = top("Make changes when an app asks");
    let none = top(NO_SWITCH);
    let cant = top("Can't be allowed");
    assert!(changes < none && none < cant, "{changes} {none} {cant}");

    let boxes: Vec<&str> = nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::CheckBox)
        .map(|(_, n)| n.label().unwrap_or_default())
        .collect();
    assert!(
        boxes.iter().any(|b| b.contains("Mute your microphone")),
        "{boxes:?}"
    );
    assert!(
        !boxes
            .iter()
            .any(|b| b.contains("Open a window") || b.contains("A secret kept elsewhere")),
        "{boxes:?}"
    );
    let focus = focusable_names(&out);
    assert!(
        focus.iter().any(|f| f.contains("Mute your microphone")),
        "{focus:?}"
    );
    for (_, n) in nodes {
        let drawn = n.value().or_else(|| n.label()).unwrap_or_default();
        if [NO_SWITCH_LINE, "Open a window", "A secret kept elsewhere"].contains(&drawn) {
            assert!(!n.supports_action(Action::Focus), "{drawn}");
        }
    }
}

/// #2062: a network item nobody answered is a plain row in the dialog (no box, no "I
/// understand", not a Tab stop); one with a saved answer keeps its box.
#[test]
fn a_network_item_never_answered_is_information_in_the_dialog() {
    use crate::permission_dialog::{Group, ListItem, PermDialog, NETWORK_INFO, NOT_LIMITED_ITEM};
    use crate::permission_dialog_ui::perm_dialog_ids;
    use egui::accesskit::{Action, Role};
    use hideout_supervisor::contain::Held;
    const NET: &str = "net.connect:api.example.com:443";
    const NET2: &str = "net.connect:127.0.0.1:4455";
    let t = crate::theme::tokens(true);
    let item = |raw: &str, line: &str| ListItem {
        stream: None,
        raw: raw.into(),
        line: line.into(),
        group: Group::Sensitive,
        allowable: true,
        sensitive: true,
        reason: None,
        checked: false,
        confirmed: false,
        new: raw == NET,
        before: false,
        asked: false,
        kept: false,
        info: false,
    };
    // `saved`: the other network item has a saved decline, so it keeps its box.
    let dialog = |with: bool| -> PermDialog {
        let mut d = keep_test_dialog(0, None);
        d.reach.held = Held::Off;
        d.items = vec![item("net", "Use any network")];
        if with {
            let mut a = item(NET, "Connect to api.example.com on port 443");
            a.info = Held::Off.network_info(NET, false);
            let mut b = item(NET2, "Connect to 127.0.0.1 on port 4455");
            b.info = Held::Off.network_info(NET2, true);
            d.items.push(a);
            d.items.push(b);
        }
        d
    };
    let draw = |d: &mut PermDialog| {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut ids = Vec::new();
        let mut last = None;
        for i in 0..3 {
            last = Some(ctx.run(input(800.0, 1200.0, vec![]), |c| {
                ids = perm_dialog_ids(c, &t, d, i == 0).1;
            }));
        }
        let tab = key(Key::Tab, Modifiers::NONE);
        for _ in 0..(ids.len() + 3) {
            let _ = ctx.run(input(800.0, 1200.0, vec![tab.clone()]), |c| {
                ids = perm_dialog_ids(c, &t, d, false).1;
            });
            let f = ctx.memory(|m| m.focused());
            assert!(f.is_some_and(|f| ids.contains(&f)), "focus left: {f:?}");
        }
        (last.unwrap(), ids.len())
    };
    // The saved-decline row alone adds one Tab stop; the information row adds none.
    let (_, base) = draw(&mut dialog(false));
    let mut d = dialog(true);
    assert!(d.items.iter().any(|i| i.raw == NET && i.info));
    assert!(d.items.iter().any(|i| i.raw == NET2 && !i.info));
    let (out, with) = draw(&mut d);
    assert_eq!(with, base + 1, "only the answered row is a new Tab stop");

    let texts = drawn_texts(&out);
    let has = |l: &str| texts.iter().any(|x| x == l);
    for line in [
        "Connect to api.example.com on port 443",
        "New",
        NETWORK_INFO,
        &crate::permission_dialog::turn_these_off(&d.name),
    ] {
        assert!(has(line), "{line} in {texts:?}");
    }
    // It has a switch in Apps after Allow: it is not listed under "No switch".
    assert!(
        !texts.iter().any(|x| x.starts_with("No switch")),
        "{texts:?}"
    );
    // The row that keeps its box is marked as before, not as information.
    assert!(has(NOT_LIMITED_ITEM), "{texts:?}");
    assert!(
        !texts
            .iter()
            .any(|x| x.contains("api.example.com") && x.contains("I understand")),
        "{texts:?}"
    );
    let nodes = &out.platform_output.accesskit_update.as_ref().unwrap().nodes;
    let boxes: Vec<&str> = nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::CheckBox)
        .map(|(_, n)| n.label().unwrap_or_default())
        .collect();
    assert!(
        !boxes.iter().any(|b| b.contains("api.example.com")),
        "{boxes:?}"
    );
    assert!(
        boxes.iter().any(|b| b.contains("127.0.0.1")),
        "the answered row keeps its box: {boxes:?}"
    );
    for (_, n) in nodes {
        let drawn = n.value().or_else(|| n.label()).unwrap_or_default();
        if [NETWORK_INFO, "Connect to api.example.com on port 443"].contains(&drawn) {
            assert!(!n.supports_action(Action::Focus), "{drawn}");
        }
    }
}

/// #2062: on the app's page and the Access page a network item nobody answered keeps its word
/// (it waits for an Allow) with the information line under it and no "No switch"; a saved
/// decline keeps Off and its button; it is left out of the Sensitive and "not limited" counts.
#[test]
fn a_network_item_never_answered_reads_the_information_line_on_both_pages() {
    use crate::access_view::{access_ui, group};
    use crate::permission_dialog::{Group, ItemWord, NETWORK_INFO};
    use crate::permission_dialog_ui::section_ui;
    use hideout_supervisor::contain::Held;
    let t = crate::theme::tokens(true);
    let rows = [
        ("net", "Use any network", Group::Sensitive, ItemWord::Off),
        (
            "net.connect:api.example.com:443",
            "Connect to api.example.com on port 443",
            Group::Sensitive,
            ItemWord::Waits,
        ),
        (
            "net.connect:127.0.0.1:4455",
            "Connect to 127.0.0.1 on port 4455",
            Group::Sensitive,
            ItemWord::Off,
        ),
    ];
    let s = alpha_section(&rows, Held::Off);
    let info = &s.items[1];
    assert!(s.info(info) && !s.info(&s.items[2]) && !s.info(&s.items[0]));
    assert_eq!(
        s.row_said(info),
        format!(
            "Make changes when an app asks: Connect to api.example.com on port 443, {}. {NETWORK_INFO}",
            ItemWord::Waits.word()
        )
    );
    assert!(!s.row_said(info).contains("No switch"));
    assert_eq!(s.counts_text(), "0 allowed");
    let out = read_panel(|ui| {
        section_ui(ui, &t, &s, true);
    });
    let texts = drawn_texts(&out);
    assert!(texts.iter().any(|x| *x == s.row_said(info)), "{texts:?}");
    assert!(texts.iter().any(|x| x == NETWORK_INFO), "{texts:?}");
    assert!(!texts.iter().any(|x| x.contains("No switch")), "{texts:?}");
    // How it runs now never decides it: the grants alone do.
    let mut s = alpha_section(&rows, Held::Off);
    s.held = Held::Contained;
    assert!(s.info(&s.items[1]));
    let mut s = alpha_section(&rows, Held::Contained);
    s.held = Held::Outside;
    assert!(!s.info(&s.items[1]));
    for held in [Held::Contained, Held::Unchecked, Held::Unsaid] {
        let s = alpha_section(&rows, held);
        assert!(!s.info(&s.items[1]), "{held:?}");
    }

    // The Access page.
    let groups = group(&[alpha_section(&rows, Held::Off)]);
    let rows_drawn: Vec<_> = groups.iter().flat_map(|g| g.rows.iter()).collect();
    let row = rows_drawn.iter().find(|r| r.info).unwrap();
    assert_eq!(row.word, ItemWord::Waits);
    assert!(!row.sensitive && row.open.is_none());
    assert!(row.said(groups[0].thing).ends_with(NETWORK_INFO));
    let out = read_panel(|ui| {
        access_ui(ui, &t, &groups, None, None, false);
    });
    let texts = drawn_texts(&out);
    assert!(!texts.iter().any(|x| x.contains("No switch")), "{texts:?}");
    for g in &groups {
        for r in &g.rows {
            assert!(
                texts.iter().any(|x| *x == r.said(g.thing)),
                "{} in {texts:?}",
                r.raw
            );
        }
    }
    let names = focusable_names(&out);
    assert!(
        names.iter().any(|n| n.contains("127.0.0.1")),
        "the saved decline keeps its button: {names:?}"
    );
}

/// #2062, for review (`HIDEOUT_REVIEW_DIR`, files `ux-2062-now-*.png`, `ux-2062-proposed-*.png`
/// and `ux-2062-saved-decline-*.png`): the permission dialog, an app's Permissions section and
/// the Access page, both themes. "now" is how a waiting network item reads today (a box, "I
/// understand", "Not limited"); "proposed" is the information row next to boxes that are not
/// network items; "saved-decline" is an app with a saved network answer, where every network row
/// is a box. Only states the code can produce. Drawn off-screen: no window.
#[test]
fn renders_the_network_information_surfaces_for_review() {
    use crate::access_view::{access_ui, group};
    use crate::permission_dialog::{Group, ItemWord, ListItem};
    use crate::permission_dialog_ui::section_ui;
    use hideout_supervisor::contain::Held;
    const NEW: &str = "net.connect:api.anthropic.com:443";
    const SAVED: &str = "net.connect:127.0.0.1:4455";
    let line = |raw: &str| match raw {
        NEW => "Connect to api.anthropic.com on port 443",
        SAVED => "Connect to 127.0.0.1 on port 4455",
        "audio.inputs.mute" => "Mute your microphone",
        _ => "Read and write your files",
    };
    // (tag, rows as the section shows them, information rows on, any saved network answer)
    type Rows = [(&'static str, ItemWord); 3];
    let cases: [(&str, Rows, bool, bool); 3] = [
        (
            "now",
            [
                (NEW, ItemWord::Waits),
                ("audio.inputs.mute", ItemWord::Waits),
                ("files", ItemWord::Waits),
            ],
            false,
            false,
        ),
        (
            "proposed",
            [
                (NEW, ItemWord::Waits),
                ("audio.inputs.mute", ItemWord::Waits),
                ("files", ItemWord::Waits),
            ],
            true,
            false,
        ),
        (
            "saved-decline",
            [
                (NEW, ItemWord::Off),
                (SAVED, ItemWord::Off),
                ("files", ItemWord::Waits),
            ],
            true,
            true,
        ),
    ];
    for (tag, rows, info_on, saved) in cases {
        for (dark, theme, mode) in [
            (true, ThemeChoice::Dark, "dark"),
            (false, ThemeChoice::Light, "light"),
        ] {
            let t = crate::theme::tokens(dark);
            // The dialog: what is still unanswered, as boxes or as the information row.
            let net = |raw: &str| raw.starts_with("net.");
            let mut d = keep_test_dialog(0, None);
            d.name = "Workbench".into();
            d.reach.held = Held::Off;
            // The saved-decline app is asked again (its program changed).
            d.reason = saved.then_some(crate::permission_dialog::Reason::Void);
            d.items = rows
                .iter()
                .map(|(raw, _)| ListItem {
                    stream: None,
                    raw: (*raw).into(),
                    line: line(raw).into(),
                    group: if net(raw) {
                        Group::Sensitive
                    } else {
                        Group::MakeChanges
                    },
                    allowable: true,
                    sensitive: net(raw),
                    reason: None,
                    checked: false,
                    confirmed: false,
                    new: *raw == NEW && !saved,
                    before: false,
                    asked: false,
                    kept: false,
                    info: info_on && Held::Off.network_info(raw, saved),
                })
                .collect();
            let Some(run) = short_run(&mut d, dark, 1.0, (760, 1000), vec![Vec::new(); 6]) else {
                eprintln!("no system font; render test skipped");
                return;
            };
            save_png(
                &format!("ux-2062-{tag}-dialog-{mode}.png"),
                run.size.0,
                run.size.1,
                run.rgba,
            );

            // The app's Permissions section and the Access page.
            let section_rows: Vec<_> = rows
                .iter()
                .map(|(raw, word)| {
                    let group = if net(raw) {
                        Group::Sensitive
                    } else {
                        Group::MakeChanges
                    };
                    (*raw, line(raw), group, *word)
                })
                .collect();
            let mut s = alpha_section(&section_rows, Held::Off);
            s.name = "Workbench".into();
            s.info_held = if info_on { Held::Off } else { Held::Unsaid };
            for i in &mut s.items {
                i.answered = saved;
            }
            let Some(rgba) = rasterise_in(theme, 900, 520, Vec::new(), |c| {
                egui::CentralPanel::default().show(c, |ui| {
                    section_ui(ui, &t, &s, true);
                });
            }) else {
                eprintln!("no system font; render test skipped");
                return;
            };
            save_png(&format!("ux-2062-{tag}-section-{mode}.png"), 900, 520, rgba);
            let groups = group(&[s]);
            if let Some(rgba) = rasterise_in(theme, 900, 700, Vec::new(), |c| {
                egui::CentralPanel::default().show(c, |ui| {
                    access_ui(ui, &t, &groups, Some(false), None, false);
                });
            }) {
                save_png(&format!("ux-2062-{tag}-access-{mode}.png"), 900, 700, rgba);
            }
        }
    }
}

/// #1553: the focus move after a Remove that had to wait never takes the focus from where the
/// user went meanwhile; left alone, it is made once the save ends.
#[test]
fn a_remove_that_waited_moves_the_focus_only_if_nothing_else_has_it() {
    use crate::dev_settings::{self as w, DevRow, Saving};
    let view = |list: &[&str], saving: Option<Saving>| crate::dev_settings::DevView {
        on: true,
        restart: true,
        folders: list
            .iter()
            .map(|p| DevRow {
                path: (*p).into(),
                apps: vec![],
                problem: None,
                also_inside: None,
            })
            .collect(),
        saving,
        ..Default::default()
    };
    for moved in [false, true] {
        let mut d = DevDriver::new("empty");
        d.view = view(&[r"D:\a", r"D:\b"], None);
        d.frames(3, vec![]);
        d.press(&w::remove_name(r"D:\a"));
        d.press_only(w::CONFIRM_OK);
        d.view = view(&[r"D:\a", r"D:\b"], Some(Saving::Remove(r"D:\a".into())));
        d.frames(3, vec![]);
        if moved {
            d.frames(1, vec![key(Key::Tab, Modifiers::NONE)]);
            d.frames(2, vec![]);
        }
        let went = d.focused();
        let next = w::remove_name(r"D:\b");
        assert_eq!(went.is_some(), moved, "{went:?}");
        assert_ne!(went.as_ref(), Some(&next));
        d.view = view(&[r"D:\b"], None);
        d.frames(3, vec![]);
        let want = if moved { went } else { Some(next) };
        assert_eq!(d.focused(), want, "moved: {moved}");
    }
}

/// #1553: close to tray with the settings file held. Nothing waits on the window's thread, and
/// the writer thread still makes the save once the file is free.
#[cfg(windows)]
#[test]
fn close_to_tray_leaves_a_held_save_to_the_writer_thread() {
    use std::sync::mpsc;
    // Only ends a test that would otherwise hang.
    let stuck = std::time::Duration::from_secs(60);
    let dir = temp_dir("tray-held");
    std::fs::create_dir_all(&dir).unwrap();
    let shared = hub_raw(&dir, None, vec![]).shared.clone();
    let file = shared.paths.prefs_file();
    shared
        .prefs
        .lock()
        .unwrap()
        .keys
        .insert("a.b/toggle".into(), "tray".into());

    let (held, is_held) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let holding = file.clone();
    let holder = std::thread::spawn(move || {
        hideout_acl::hold_hub_file(&holding, hideout_acl::HUB_FILE_WAIT, |_| {
            held.send(()).unwrap();
            let _ = released.recv();
            Ok::<_, std::io::Error>((None, ()))
        })
        .unwrap();
    });
    is_held.recv().unwrap();
    let (queued, who) = mpsc::channel();
    let (go, gone) = mpsc::channel::<()>();
    let (queued, gone) = (Mutex::new(queued), Mutex::new(gone));
    hideout_acl::hub_file_probes::on_queued(&file, move || {
        let name = std::thread::current().name().map(String::from);
        let _ = queued.lock().map(|q| q.send(name));
        let _ = gone.lock().map(|g| g.recv_timeout(stuck));
    });
    let (woke, wakes) = mpsc::channel();
    shared.writer.set_waker(Arc::new(move || {
        let _ = woke.send(());
    }));

    shared.close_to_tray();
    let name = who.recv_timeout(stuck).expect("no save waited");
    assert_eq!(name.as_deref(), Some("hideout-prefs-writer"));
    assert!(shared.hidden.load(Ordering::Acquire));
    release.send(()).unwrap();
    holder.join().unwrap();
    go.send(()).unwrap();
    wakes.recv_timeout(stuck).expect("no answer");
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.contains("a.b/toggle"), "{saved}");
}

/// #1553: quitting waits for a pending save, for a bounded time.
#[test]
fn quitting_waits_for_a_save_and_gives_up_after_its_bound() {
    let saves: std::sync::Arc<crate::settings_writer::Unfinished> = Arc::default();
    let save = saves.begin();
    assert_eq!(
        finish_saves_of(&saves, std::time::Duration::from_millis(10)),
        1
    );
    // Ends well after the next wait has begun, so a quit that doesn't wait leaves it.
    let saver = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(save);
    });
    assert_eq!(
        finish_saves_of(&saves, std::time::Duration::from_secs(30)),
        0
    );
    saver.join().unwrap();
}

/// An adopted app with a `page` panel and a launch entry: the hub makes its cold page (v1.30).
fn cold_manifest() -> hideout_contract::module::Module {
    let toml = r#"
id = "foxglove.cold-art"
name = "Cold Art"
version = "0.4.0"
kind = "adopted"
family = "foxglove"
hub = "1.7"
run = ["C:/Apps/Art/art.exe"]

[[launch]]
id = "web-ui"
run = ["C:/Apps/Art/art.exe", "--web"]

[[ui.panels]]
id = "page"
slot = "page"
title = "Cold Art"
icon = "mic"
"#;
    hideout_contract::module::Module::parse(toml, &Default::default()).expect("manifest parses")
}

#[test]
fn a_cold_page_is_not_counted_in_what_needs_you_and_hands_over_to_the_real_one() {
    const COLD: &str = "foxglove.cold-art";
    let dir = temp_dir("cold-needs");
    let mut hub = hub_in(&dir, None);
    hub.panels.set_manifest(cold_manifest());
    let key = hideout_panels::PanelKey::new(COLD, "page");
    let cold = hub.panels.panel(&key).expect("the cold page");
    assert!(cold.cold);
    assert!(matches!(hub.panel_look(cold, false).state, TabState::Live));
    // A state the hub's own look calls Stopped: not a count on Home for a page the hub made.
    hub.panels.set_fact(
        &format!("module.{COLD}.state"),
        serde_json::json!("needs-hub"),
    );
    let cold = hub.panels.panel(&key).unwrap();
    assert!(matches!(
        hub.panel_look(cold, false).state,
        TabState::Stopped(_)
    ));
    assert!(hub.home_needs().is_empty());
    assert_eq!(hub.home_look(false).mark, Mark::None);
    // The app's own page, in the same state, counts as it always did.
    hub.panels
        .register(COLD, "Cold Art", None, &params("page", "Cold Art"));
    assert!(!hub.panels.panel(&key).unwrap().cold);
    assert_eq!(hub.home_needs().len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// An off app's cold tab reads off like a greyed page's (UX review of #1218), and goes back to
/// live when the app is on.
#[test]
fn an_off_apps_cold_tab_looks_off() {
    const COLD: &str = "foxglove.cold-art";
    let dir = temp_dir("cold-off-tab");
    let mut hub = hub_in(&dir, None);
    hub.panels.set_manifest(cold_manifest());
    let key = hideout_panels::PanelKey::new(COLD, "page");
    let state = format!("module.{COLD}.state");
    hub.panels.set_fact(&state, serde_json::json!("off"));
    let cold = hub.panels.panel(&key).expect("the cold page");
    assert!(cold.cold);
    assert!(matches!(hub.panel_look(cold, false).state, TabState::Off));
    hub.panels.set_fact(&state, serde_json::json!("idle"));
    let cold = hub.panels.panel(&key).unwrap();
    assert!(matches!(hub.panel_look(cold, false).state, TabState::Live));
    let _ = std::fs::remove_dir_all(&dir);
}

const AI: &str = "thicket";

/// A hub on Thicket's page, from its golden vector (the idle state), with the meter at `used`
/// of 32563 MiB.
fn ai_hub(dir: &std::path::Path, used: u32, words: &str) -> Hub {
    let v: serde_json::Value = serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/vulpes.json"
    ))
    .unwrap();
    let manifest = hideout_contract::module::Module::parse(
        include_str!("../../hideout-panels/tests/vectors/vulpes.module.toml"),
        &Default::default(),
    )
    .expect("Thicket's manifest parses");
    let mut panels = v["states"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["state"] == "idle")
        .unwrap()["panels"]
        .clone();
    fn set_meter(n: &mut serde_json::Value, used: u32, words: &str) {
        if n["type"] == "meter" {
            n["props"]["value"] = used.into();
            n["props"]["max"] = 32563.into();
            n["props"]["label"] = words.into();
        }
        let children = n.get_mut("children").and_then(|c| c.as_array_mut());
        for c in children.into_iter().flatten() {
            set_meter(c, used, words);
        }
    }
    for p in panels.as_array_mut().unwrap() {
        set_meter(&mut p["tree"], used, words);
    }
    let declared: Vec<String> = serde_json::from_value(v["declared"].clone()).unwrap();
    let actions: Vec<String> = serde_json::from_value(v["actions"].clone()).unwrap();
    let params =
        serde_json::from_value(serde_json::json!({"instance": "i1", "panels": panels})).unwrap();
    let mut hub = hub_in(dir, None);
    hub.panels.set_manifest(manifest);
    hub.panels
        .set_fact(&format!("module.{AI}.state"), serde_json::json!("running"));
    let rejected = hub
        .panels
        .register_with(AI, "AI", Some(&declared), Some(&actions), &params);
    assert!(rejected.is_empty(), "{rejected:?}");
    hub.open(TabId::panel(AI, "page"));
    hub
}

/// The pointer over the page area and the wheel turned far down.
fn wheel_to_the_end() -> Vec<Event> {
    vec![
        Event::PointerMoved(egui::pos2(500.0, 300.0)),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -2000.0),
            modifiers: Default::default(),
        },
    ]
}

/// Review images of Thicket's page and tile with its VRAM meter (#1117), in the sizes of the
/// real capture, dark and light, the meter nearly empty and nearly full.
#[test]
fn renders_the_meter_review_images() {
    let themes = [
        (ThemeChoice::Dark, true, "dark"),
        (ThemeChoice::Light, false, "light"),
    ];
    let fills = [
        (1500, "VRAM 1.5 of 31.8 GiB", "low"),
        (9000, "VRAM 8.8 of 31.8 GiB", "mid"),
        (30000, "VRAM 29.3 of 31.8 GiB", "high"),
    ];
    for (theme, dark, mode) in themes {
        for (used, words, level) in fills {
            let dir = temp_dir(&format!("meter-{mode}-{level}"));
            let mut hub = ai_hub(&dir, used, words);
            let Some(rgba) = rasterise_in(theme, 944, 601, Vec::new(), |c| hub.frame(c)) else {
                eprintln!("no system font; render test skipped");
                return;
            };
            save_png(&format!("meter-page-{mode}-{level}.png"), 944, 601, rgba);
            // The same page scrolled to its end: About, then the hub's Keys.
            let mut events = vec![Vec::new(); 40];
            events[2] = wheel_to_the_end();
            let Some(rgba) = rasterise_in(theme, 944, 601, events, |c| hub.frame(c)) else {
                return;
            };
            save_png(
                &format!("meter-page-end-{mode}-{level}.png"),
                944,
                601,
                rgba,
            );
            let t = theme::tokens(dark);
            let mut layout = TrayLayout::default();
            let mut editing = false;
            let w = flyout::WIDTH as u32;
            let Some(rgba) = rasterise_in(theme, w, 360, Vec::new(), |c| {
                egui::CentralPanel::default()
                    .frame(flyout_frame(&t))
                    .show(c, |ui| {
                        flyout_panel(ui, &mut hub.panels, &mut layout, &mut editing, &t, None)
                    });
            }) else {
                return;
            };
            save_png(&format!("meter-flyout-{mode}-{level}.png"), w, 360, rgba);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// Every text drawn in `out`: its words, place, clip and the colour it is painted in.
fn painted_texts(out: &egui::FullOutput) -> Vec<(String, egui::Pos2, egui::Rect, egui::Color32)> {
    fn walk(
        s: &epaint::Shape,
        clip: egui::Rect,
        into: &mut Vec<(String, egui::Pos2, egui::Rect, egui::Color32)>,
    ) {
        match s {
            epaint::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, into)),
            epaint::Shape::Text(t) => {
                let own = t.galley.job.sections.first().map(|s| s.format.color);
                let colour = t
                    .override_text_color
                    .or(own.filter(|c| *c != egui::Color32::PLACEHOLDER))
                    .unwrap_or(t.fallback_color);
                into.push((t.galley.text().to_string(), t.pos, clip, colour));
            }
            _ => {}
        }
    }
    let mut into = Vec::new();
    for s in &out.shapes {
        walk(&s.shape, s.clip_rect, &mut into);
    }
    into
}

/// The filled rectangles of `out`.
fn drawn_rects(out: &egui::FullOutput) -> Vec<(egui::Rect, egui::Color32)> {
    fn walk(s: &epaint::Shape, into: &mut Vec<(egui::Rect, egui::Color32)>) {
        match s {
            epaint::Shape::Vec(v) => v.iter().for_each(|s| walk(s, into)),
            epaint::Shape::Rect(r) => into.push((r.rect, r.fill)),
            _ => {}
        }
    }
    let mut into = Vec::new();
    for s in &out.shapes {
        walk(&s.shape, &mut into);
    }
    into
}

/// The meter's words in `out` are readable wherever the fill ends: at least 4.5:1 on the fill
/// left of its edge and on the track right of it, and no other visible copy.
fn assert_meter_readable(out: &egui::FullOutput, words: &str, accent: Rgb, track: Rgb, at: &str) {
    let painted: Vec<_> = painted_texts(out)
        .into_iter()
        .filter(|(s, _, _, colour)| s == words && *colour != egui::Color32::TRANSPARENT)
        .collect();
    assert_eq!(painted.len(), 2, "{at}: {painted:?}");
    let rects = drawn_rects(out);
    let bar = rects
        .iter()
        .find(|(r, f)| *f == c(track) && r.contains(painted[0].1 + egui::vec2(1.0, 1.0)))
        .unwrap_or_else(|| panic!("{at}: no track"))
        .0;
    let fill = rects
        .iter()
        .find(|(r, f)| *f == c(accent) && r.min == bar.min && r.height() == bar.height())
        .unwrap_or_else(|| panic!("{at}: no fill"))
        .0;
    for (_, _, clip, colour) in &painted {
        let on_fill = clip.left() < fill.right() - 0.5;
        let under = if on_fill { accent } else { track };
        if on_fill {
            assert!(
                clip.right() <= fill.right() + 0.5,
                "{at}: {clip:?} {fill:?}"
            );
        } else {
            assert!(clip.left() >= fill.right() - 0.5, "{at}: {clip:?} {fill:?}");
        }
        let ratio = theme::contrast(Rgb(colour.r(), colour.g(), colour.b()), under);
        assert!(ratio >= 4.5, "{at}, on the fill {on_fill}: {ratio:.2}");
    }
}

/// The VRAM meter's words on the page and on the tray tile, dark and light (#1117). The hub has
/// no theme of its own for Windows high contrast.
#[test]
fn a_meters_words_are_readable_over_its_fill_and_its_track() {
    for (theme, dark) in [(ThemeChoice::Dark, true), (ThemeChoice::Light, false)] {
        let t = theme::tokens(dark);
        for used in [0, 1500, 9000, 30000, 32563] {
            let words = "VRAM 8.8 of 31.8 GiB";
            let dir = temp_dir(&format!("meter-contrast-{dark}-{used}"));
            let mut hub = ai_hub(&dir, used, words);
            let ctx = ctx();
            set_theme(&ctx, theme);
            let mut out = Default::default();
            for _ in 0..3 {
                out = ctx.run(input(944.0, 700.0, vec![]), |c| hub.frame(c));
            }
            let at = format!("page, dark {dark}, {used}");
            assert_meter_readable(&out, words, t.accent, theme::meter_track(&t, t.bg), &at);
            let mut layout = TrayLayout::default();
            let mut editing = false;
            for _ in 0..3 {
                out = ctx.run(input(flyout::WIDTH, 360.0, vec![]), |ctx| {
                    egui::CentralPanel::default()
                        .frame(flyout_frame(&t))
                        .show(ctx, |ui| {
                            flyout_panel(ui, &mut hub.panels, &mut layout, &mut editing, &t, None)
                        });
                });
            }
            let at = format!("tile, dark {dark}, {used}");
            let track = theme::meter_track(&t, t.surface);
            assert_meter_readable(&out, words, t.accent, track, &at);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// A page taller than the window scrolls as one: the hub's Keys section sits under the module's
/// last section inside the same area, and can be scrolled to (#1117: About showed no body and
/// Keys lay past the window's bottom edge).
#[test]
fn the_hubs_sections_scroll_with_the_modules_page() {
    const ABOUT: &str = "Local AI on this PC: who holds the GPU, chat profile and web UI.";
    const LAST: &str = "Release GPU reservation";
    let dir = temp_dir("page-scroll");
    let mut hub = ai_hub(&dir, 1500, "VRAM 1.5 of 31.8 GiB");
    let ctx = ctx();
    let size = (944.0, 601.0);
    let mut out = Default::default();
    for _ in 0..3 {
        out = ctx.run(input(size.0, size.1, vec![]), |c| hub.frame(c));
    }
    let find = |out: &egui::FullOutput, words: &str| {
        painted_texts(out)
            .into_iter()
            .find(|(s, ..)| s == words)
            .map(|(_, p, clip, _)| (p, clip))
    };
    let area = find(&out, "Web UI").expect("a section above the fold").1;
    let _ = ctx.run(input(size.0, size.1, wheel_to_the_end()), |c| hub.frame(c));
    for _ in 0..60 {
        out = ctx.run(input(size.0, size.1, vec![]), |c| hub.frame(c));
    }
    // The hub's heading is cut by the page's own area, not by what is left under it.
    let (_, clip) = find(&out, "Keys").expect("Keys is painted");
    assert_eq!(
        clip.bottom(),
        area.bottom(),
        "Keys is outside the page's area"
    );
    for words in [ABOUT, "Keys", LAST] {
        let (p, clip) = find(&out, words).unwrap_or_else(|| panic!("{words} not drawn"));
        assert!(
            p.y >= clip.top() && p.y + 16.0 <= clip.bottom(),
            "{words} at {p:?} in {clip:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A refusal shows wherever the page is scrolled to: the hub's lines sit above the page's scroll
/// area, not at the top of what scrolls (#1117).
#[test]
fn a_refusal_shows_on_a_page_scrolled_to_its_end() {
    const WHY: &str = "The GPU is busy. Try again after this job.";
    let dir = temp_dir("page-scroll-refusal");
    let mut hub = ai_hub(&dir, 1500, "VRAM 1.5 of 31.8 GiB");
    let ctx = ctx();
    let size = (944.0, 601.0);
    for _ in 0..3 {
        let _ = ctx.run(input(size.0, size.1, vec![]), |c| hub.frame(c));
    }
    let _ = ctx.run(input(size.0, size.1, wheel_to_the_end()), |c| hub.frame(c));
    let mut out = Default::default();
    for _ in 0..60 {
        out = ctx.run(input(size.0, size.1, vec![]), |c| hub.frame(c));
    }
    let end = |out: &egui::FullOutput| {
        painted_texts(out)
            .into_iter()
            .find(|(s, ..)| s == "Release GPU reservation")
            .expect("the end of the page")
            .1
            .y
    };
    let before = end(&out);
    hub.panels.emit(hideout_panels::model::Interaction {
        key: hideout_panels::PanelKey::new(AI, "page"),
        node: "root".into(),
        kind: "click".into(),
        value: serde_json::Value::Null,
        optimistic: false,
    });
    let seq = hub.panels.take_events()[0].seq;
    hub.panels.event_result(seq, Err(WHY.into()));
    for _ in 0..3 {
        out = ctx.run(input(size.0, size.1, vec![]), |c| hub.frame(c));
    }
    let texts = painted_texts(&out);
    let (_, p, clip, _) = texts
        .iter()
        .find(|(s, ..)| s == WHY)
        .expect("the refusal is painted");
    assert!(
        p.y >= clip.top() && p.y + 16.0 <= clip.bottom(),
        "{p:?} in {clip:?}"
    );
    // The page did not jump to show it: its end only moved down by the new line.
    let moved = end(&out) - before;
    assert!((0.0..60.0).contains(&moved), "moved {moved}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A meter's track is `extreme_bg_color` where a page or the flyout draws; text inputs keep
/// their own fill there: the surface on a page, the page colour on the flyout (#1689).
#[test]
fn text_inputs_keep_their_fill_where_the_track_is_set() {
    for t in [theme::LIGHT, theme::DARK] {
        let mut v = visuals(&t);
        v.extreme_bg_color = c(theme::meter_track(&t, t.bg));
        assert_eq!(v.text_edit_bg_color(), c(t.surface));
        let ctx = ctx();
        let mut panels = PanelHost::default();
        let (mut layout, mut editing) = (TrayLayout::default(), false);
        let mut fill = None;
        let _ = ctx.run(input(flyout::WIDTH, 360.0, vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                flyout_panel(ui, &mut panels, &mut layout, &mut editing, &t, None);
                fill = Some(ui.visuals().text_edit_bg_color());
            });
        });
        assert_eq!(fill, Some(c(t.bg)));
    }
}

/// #2031: the change dialog with rows from an earlier version (window-free). Four cases: only
/// current items; kept and allowable; kept and never; mixed. Prints the intro and each row's
/// accessible text, and renders both themes at 100% and 150% (`HIDEOUT_REVIEW_DIR`).
#[test]
fn renders_the_change_dialog_with_earlier_rows_for_review() {
    use crate::permission_dialog::{Group, ListItem, PermDialog, Reason};
    use crate::permission_dialog_ui::perm_dialog_ui;
    let it = |raw: &str, line: &str, g, kept: bool, allowable: bool| ListItem {
        stream: None,
        raw: raw.into(),
        line: line.into(),
        group: g,
        allowable,
        sensitive: false,
        reason: (!allowable).then(|| hideout_registry::permission::REASON_NEVER.into()),
        checked: false,
        confirmed: false,
        new: false,
        before: false,
        asked: false,
        kept,
        info: false,
    };
    let cur = || {
        vec![
            it(
                "provide:overlay.shown",
                "Whether the layer overlay is on",
                Group::AnswerQuestions,
                false,
                true,
            ),
            it(
                "provide:tray.set_panel",
                "Open or close the tray panel",
                Group::MakeChanges,
                false,
                true,
            ),
        ]
    };
    let kept_ok = || {
        it(
            "provide:wallpaper-engine.pause",
            "Pause your live wallpaper",
            Group::MakeChanges,
            true,
            true,
        )
    };
    let kept_never = || {
        it(
            "apps.list",
            "See which apps are installed",
            Group::CantBeAllowed,
            true,
            false,
        )
    };
    let cases: Vec<(&str, Vec<ListItem>)> = vec![
        ("current", cur()),
        ("kept-allowable", {
            let mut v = cur();
            v.push(kept_ok());
            v
        }),
        ("kept-never", {
            let mut v = cur();
            v.push(kept_never());
            v
        }),
        ("mixed", {
            let mut v = cur();
            v.push(kept_ok());
            v.push(kept_never());
            v
        }),
        ("only-never", vec![kept_never()]),
        ("kept-overlap", {
            let mut v = cur();
            v.push(ListItem {
                reason: Some(hideout_registry::permission::REASON_OVERLAP.into()),
                ..it(
                    "provide:overlay.hidden",
                    "Whether the overlay is hidden",
                    Group::CantBeAllowed,
                    true,
                    false,
                )
            });
            v
        }),
    ];
    for (case, items) in cases {
        for (dark, tag) in [(true, "dark"), (false, "light")] {
            for (ppp, pct, wide, wtag) in [
                (1.0f32, 100u32, 760u32, ""),
                (1.5, 150, 760, ""),
                (1.0, 100, 480, "-narrow"),
            ] {
                let t = crate::theme::tokens(dark);
                let choice = if dark {
                    ThemeChoice::Dark
                } else {
                    ThemeChoice::Light
                };
                let mut items = items.clone();
                items.sort_by_key(|i| (i.group, i.raw.clone()));
                let mut d = PermDialog {
                    id: "foxglove".into(),
                    name: "Foxglove".into(),
                    code: "5be0c7d21a9f4e36".into(),
                    path: r"C:\Program Files\Foxglove\foxglove.exe".into(),
                    args: Vec::new(),
                    one_run: None,
                    items,
                    reason: Some(Reason::Kept),
                    keyboard: None,
                    keep: None,
                    removed: Vec::new(),
                    same_place: false,
                    view: Default::default(),
                    reach: crate::permission_dialog::Reach {
                        held: hideout_supervisor::contain::Held::Off,
                        online: false,
                    },
                    error: None,
                };
                d.view.everyday_open = true;
                if tag == "dark" && pct == 100 {
                    eprintln!("CASE {case}: {}", d.intro());
                    for i in &d.items {
                        eprintln!("  ROW {}", i.said());
                    }
                }
                let (w, h) = (wide, 1000u32);
                let Some(rgba) = rasterise_scaled(
                    choice,
                    ppp,
                    (scaled(w, ppp), scaled(h, ppp)),
                    vec![Vec::new(); 6],
                    |ctx| {
                        ctx.style_mut(|s| s.animation_time = 0.0);
                        perm_dialog_ui(ctx, &t, &mut d, true);
                    },
                ) else {
                    eprintln!("no system font; render test skipped");
                    return;
                };
                save_png(
                    &format!("change-{case}-{tag}-{pct}{wtag}.png"),
                    scaled(w, ppp),
                    scaled(h, ppp),
                    rgba,
                );
            }
        }
    }
}

/// The mixed change dialog (current, kept-allowable and kept-never rows), as the #2031 review
/// draws it, for the short-canvas tests of #2041.
fn mixed_change_dialog() -> crate::permission_dialog::PermDialog {
    use crate::permission_dialog::{Group, ListItem, PermDialog, Reason};
    let it = |raw: &str, line: &str, g, kept: bool, allowable: bool| ListItem {
        stream: None,
        raw: raw.into(),
        line: line.into(),
        group: g,
        allowable,
        sensitive: false,
        reason: (!allowable).then(|| hideout_registry::permission::REASON_NEVER.into()),
        checked: false,
        confirmed: false,
        new: false,
        before: false,
        asked: false,
        kept,
        info: false,
    };
    let mut items = vec![
        it(
            "provide:overlay.shown",
            "Whether the layer overlay is on",
            Group::AnswerQuestions,
            false,
            true,
        ),
        it(
            "provide:tray.set_panel",
            "Open or close the tray panel",
            Group::MakeChanges,
            false,
            true,
        ),
        it(
            "provide:wallpaper-engine.pause",
            "Pause your live wallpaper",
            Group::MakeChanges,
            true,
            true,
        ),
        it(
            "apps.list",
            "See which apps are installed",
            Group::CantBeAllowed,
            true,
            false,
        ),
    ];
    items.sort_by_key(|i| (i.group, i.raw.clone()));
    let mut d = PermDialog {
        id: "foxglove".into(),
        name: "Foxglove".into(),
        code: "5be0c7d21a9f4e36".into(),
        path: r"C:\Program Files\Foxglove\foxglove.exe".into(),
        args: Vec::new(),
        one_run: None,
        items,
        reason: Some(Reason::Kept),
        keyboard: None,
        keep: None,
        removed: Vec::new(),
        same_place: false,
        view: Default::default(),
        reach: crate::permission_dialog::Reach {
            held: hideout_supervisor::contain::Held::Off,
            online: false,
        },
        error: None,
    };
    d.view.everyday_open = true;
    d
}

/// #2041: the mixed change dialog on a canvas too short for its list, both themes at 100% and
/// 150% (`HIDEOUT_REVIEW_DIR`). The list scrolls inside; this is the render the reviewer looks at.
#[test]
fn renders_the_overflowing_change_dialog_for_review() {
    use crate::permission_dialog_ui::perm_dialog_ui;
    for (dark, tag) in [(true, "dark"), (false, "light")] {
        for (ppp, pct) in [(1.0f32, 100u32), (1.5, 150)] {
            for h in [700u32, 1000] {
                let t = crate::theme::tokens(dark);
                let choice = if dark {
                    ThemeChoice::Dark
                } else {
                    ThemeChoice::Light
                };
                let mut d = mixed_change_dialog();
                let w = 760u32;
                let Some(rgba) = rasterise_scaled(
                    choice,
                    ppp,
                    (scaled(w, ppp), scaled(h, ppp)),
                    vec![Vec::new(); 6],
                    |ctx| {
                        ctx.style_mut(|s| s.animation_time = 0.0);
                        perm_dialog_ui(ctx, &t, &mut d, true);
                    },
                ) else {
                    eprintln!("no system font; render test skipped");
                    return;
                };
                save_png(
                    &format!("overflow-{h}-{tag}-{pct}.png"),
                    scaled(w, ppp),
                    scaled(h, ppp),
                    rgba,
                );
            }
        }
    }
}

/// One run of the change dialog for the #2041 tests.
struct OverflowRun {
    rgba: Vec<u8>,
    size: (u32, u32),
    /// Whether the list reported an overflow after the last frame.
    over: bool,
    /// How far the list was scrolled (points) after each frame.
    offsets: Vec<f32>,
}

impl OverflowRun {
    fn offset(&self) -> f32 {
        *self.offsets.last().unwrap()
    }
}

/// Renders the dialog on a `w` x `h` point canvas at `ppp`, with `events` for the frames. The
/// first frame is the dialog's first (Not now takes the focus).
fn overflow_run(
    d: &mut crate::permission_dialog::PermDialog,
    dark: bool,
    ppp: f32,
    (w, h): (u32, u32),
    events: Vec<Vec<Event>>,
) -> Option<OverflowRun> {
    let t = crate::theme::tokens(dark);
    let choice = if dark {
        ThemeChoice::Dark
    } else {
        ThemeChoice::Light
    };
    let (mut over, mut offsets, mut first) = (false, Vec::new(), true);
    let size = (scaled(w, ppp), scaled(h, ppp));
    let rgba = rasterise_scaled(choice, ppp, size, events, |ctx| {
        ctx.style_mut(|s| {
            s.animation_time = 0.0;
            s.scroll_animation = egui::style::ScrollAnimation::none();
        });
        crate::permission_dialog_ui::perm_dialog_ui(ctx, &t, d, first);
        first = false;
        over = ctx
            .data(|m| m.get_temp::<bool>(egui::Id::new(crate::permission_dialog_ui::LIST_OVERFLOW)))
            .unwrap_or(false);
        offsets.push(
            ctx.data(|m| {
                m.get_temp::<f32>(egui::Id::new(crate::permission_dialog_ui::LIST_OFFSET))
            })
            .unwrap_or(0.0),
        );
    })?;
    Some(OverflowRun {
        rgba,
        size,
        over,
        offsets,
    })
}

/// The longest run of pixels of exactly `want` down one column at or right of `x0` (pixels):
/// a drawn scroll handle. Returns (length, column, first row).
fn handle_run(
    rgba: &[u8],
    (w, h): (u32, u32),
    x0: u32,
    want: crate::theme::Rgb,
) -> (u32, u32, u32) {
    let mut best = (0, 0, 0);
    for x in x0..w {
        let mut run = 0;
        for y in 0..h {
            let i = ((y * w + x) * 4) as usize;
            let hit = rgba[i..i + 3] == [want.0, want.1, want.2];
            run = if hit { run + 1 } else { 0 };
            if run > best.0 {
                best = (run, x, y + 1 - run);
            }
        }
    }
    best
}

/// #2041: a list taller than its cap shows a drawn scroll bar, in the text colour and on a
/// visible track, and reports the overflow; a list that fits shows neither. Both themes, 100%
/// and 150%; the mixed list on the 1000 pt canvas (cut by one line, the #2031 case) counts.
#[test]
fn the_change_dialog_list_shows_a_bar_only_when_it_overflows() {
    for dark in [true, false] {
        let t = crate::theme::tokens(dark);
        for ppp in [1.0f32, 1.5] {
            for h in [700u32, 1000] {
                let mut d = mixed_change_dialog();
                let Some(run) = overflow_run(&mut d, dark, ppp, (760, h), vec![Vec::new(); 6])
                else {
                    eprintln!("no system font; render test skipped");
                    return;
                };
                assert!(run.over, "the mixed list on {h} pt overflows");
                let x0 = scaled(660, ppp);
                let (len, ..) = handle_run(&run.rgba, run.size, x0, t.text_muted);
                assert!(
                    len >= scaled(30, ppp),
                    "a bar at {h} pt {ppp} dark={dark}: {len}"
                );
                // The track is drawn: a run of it above or below the handle.
                let track = crate::theme::meter_track(&t, t.surface);
                let (tl, ..) = handle_run(&run.rgba, run.size, x0, track);
                assert!(tl >= 8, "a visible track at {h} pt {ppp} dark={dark}: {tl}");
            }
            // One row fits on 1000 pt: no overflow, no bar.
            let mut d = mixed_change_dialog();
            d.items.truncate(1);
            let run = overflow_run(&mut d, dark, ppp, (760, 1000), vec![Vec::new(); 6]).unwrap();
            assert!(!run.over, "one row fits");
            let (len, ..) = handle_run(&run.rgba, run.size, scaled(660, ppp), t.text_muted);
            assert!(len < scaled(30, ppp), "no bar when it fits: {len}");
        }
    }
}

/// The bar stays readable on hover and while dragged: the text colour, 3:1 or better on the
/// surface, in both themes.
#[test]
fn the_list_bar_keeps_its_contrast_on_hover_and_drag() {
    use egui::{Event, PointerButton, Pos2};
    for dark in [true, false] {
        let t = crate::theme::tokens(dark);
        for want in [t.text_muted, t.text] {
            assert!(crate::theme::contrast(want, t.surface) >= 3.0);
        }
        let mut d = mixed_change_dialog();
        let size = (760u32, 700u32);
        let Some(rest) = overflow_run(&mut d, dark, 1.0, size, vec![Vec::new(); 6]) else {
            eprintln!("no system font; render test skipped");
            return;
        };
        let (len, x, y) = handle_run(&rest.rgba, rest.size, 660, t.text_muted);
        assert!(len >= 30);
        let at = Pos2::new(x as f32 + 1.0, (y + len / 2) as f32);
        let mut ev = vec![Vec::new(); 6];
        ev.push(vec![Event::PointerMoved(at)]);
        ev.push(Vec::new());
        let mut d = mixed_change_dialog();
        let hover = overflow_run(&mut d, dark, 1.0, size, ev.clone()).unwrap();
        assert!(
            handle_run(&hover.rgba, hover.size, 660, t.text).0 >= 30,
            "hover dark={dark}"
        );
        ev.push(vec![Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        ev.push(Vec::new());
        let mut d = mixed_change_dialog();
        let drag = overflow_run(&mut d, dark, 1.0, size, ev).unwrap();
        assert!(
            handle_run(&drag.rgba, drag.size, 660, t.text).0 >= 30,
            "drag dark={dark}"
        );
    }
}

/// Page Down scrolls the list down and Page Up back to the top; with Ctrl held (the tab
/// strip's shortcut) the list stays where it is. Tab to a row below the fold scrolls it into view.
#[test]
fn the_change_dialog_list_scrolls_by_key_and_follows_the_focus() {
    let size = (760u32, 700u32);
    let run = |events: Vec<Vec<Event>>| {
        let mut d = mixed_change_dialog();
        overflow_run(&mut d, true, 1.0, size, events)
    };
    let settle = || vec![Vec::new(); 6];
    let Some(still) = run(settle()) else {
        eprintln!("no system font; render test skipped");
        return;
    };
    assert_eq!(still.offset(), 0.0);
    let mut ev = settle();
    ev.push(vec![key(Key::PageDown, Modifiers::NONE)]);
    ev.push(Vec::new());
    let down = run(ev.clone()).unwrap();
    assert!(down.offset() > 20.0, "Page Down: {}", down.offset());
    ev.push(vec![key(Key::PageUp, Modifiers::NONE)]);
    ev.push(Vec::new());
    assert_eq!(run(ev).unwrap().offset(), 0.0, "Page Up goes back");
    let mut ev = settle();
    ev.push(vec![key(Key::PageDown, Modifiers::CTRL)]);
    ev.push(Vec::new());
    assert_eq!(run(ev).unwrap().offset(), 0.0, "Ctrl+Page Down is not ours");
    // Shift+Tab from Not now walks back through the rows; the last one is past the fold.
    let mut ev = settle();
    for _ in 0..14 {
        ev.push(vec![key(Key::Tab, Modifiers::SHIFT)]);
    }
    ev.push(Vec::new());
    let walked = run(ev).unwrap();
    let most = walked.offsets.iter().cloned().fold(0.0, f32::max);
    assert!(most > 20.0, "Tab brought a hidden row into view: {most}");
}

/// #2041: the review render of the mixed list, with the pointer on the bar and with the last
/// row focused by Tab (`HIDEOUT_REVIEW_DIR`).
#[test]
fn renders_the_list_bar_states_for_review() {
    use egui::{Event, Pos2};
    for (dark, tag) in [(true, "dark"), (false, "light")] {
        for (ppp, pct) in [(1.0f32, 100u32), (1.5, 150)] {
            let mut d = mixed_change_dialog();
            let size = (760u32, 700u32);
            let Some(rest) = overflow_run(&mut d, dark, ppp, size, vec![Vec::new(); 6]) else {
                eprintln!("no system font; render test skipped");
                return;
            };
            let t = crate::theme::tokens(dark);
            let (len, x, y) = handle_run(&rest.rgba, rest.size, scaled(660, ppp), t.text_muted);
            let at = Pos2::new((x as f32 + 1.0) / ppp, (y + len / 2) as f32 / ppp);
            let mut ev = vec![Vec::new(); 6];
            ev.push(vec![Event::PointerMoved(at)]);
            let mut d = mixed_change_dialog();
            let hover = overflow_run(&mut d, dark, ppp, size, ev).unwrap();
            let name = |what: &str| format!("overflow-{what}-{tag}-{pct}.png");
            save_png(&name("700-hover"), hover.size.0, hover.size.1, hover.rgba);
            let mut ev = vec![Vec::new(); 6];
            for _ in 0..6 {
                ev.push(vec![key(Key::Tab, Modifiers::SHIFT)]);
            }
            ev.push(Vec::new());
            let mut d = mixed_change_dialog();
            let tabbed = overflow_run(&mut d, dark, ppp, size, ev).unwrap();
            save_png(
                &name("700-tabbed"),
                tabbed.size.0,
                tabbed.size.1,
                tabbed.rgba,
            );
        }
    }
}

/// The three change-dialog cases the #2046 review looks at, built from the mixed list.
fn short_window_cases() -> Vec<(&'static str, crate::permission_dialog::PermDialog)> {
    let mixed = mixed_change_dialog();
    let mut only_never = mixed_change_dialog();
    only_never.items.retain(|i| i.raw == "apps.list");
    let mut overlap = mixed_change_dialog();
    overlap
        .items
        .retain(|i| i.raw != "provide:wallpaper-engine.pause");
    for i in overlap.items.iter_mut().filter(|i| i.raw == "apps.list") {
        i.raw = "provide:overlay.hidden".into();
        i.line = "Whether the overlay is hidden".into();
        i.reason = Some(hideout_registry::permission::REASON_OVERLAP.into());
    }
    overlap.items.sort_by_key(|i| (i.group, i.raw.clone()));
    vec![
        ("mixed", mixed),
        ("only-never", only_never),
        ("kept-overlap", overlap),
    ]
}

/// What a short-window run saw after its last frame, in points.
struct ShortRun {
    screen: egui::Rect,
    allow: egui::Rect,
    not_now: egui::Rect,
    modal: egui::Rect,
    offsets: Vec<f32>,
    /// Whether the list and the body overflowed (the flag both modes share).
    over: bool,
    /// Which scroll was live: the whole body (true) or the list (false).
    body_mode: bool,
    /// The pinned error line, where the body ended, and the row that had the focus.
    error: Option<egui::Rect>,
    body_bottom: f32,
    focused: Option<egui::Rect>,
    rgba: Vec<u8>,
    size: (u32, u32),
}

fn short_run(
    d: &mut crate::permission_dialog::PermDialog,
    dark: bool,
    ppp: f32,
    (w, h): (u32, u32),
    events: Vec<Vec<Event>>,
) -> Option<ShortRun> {
    let t = crate::theme::tokens(dark);
    let choice = if dark {
        ThemeChoice::Dark
    } else {
        ThemeChoice::Light
    };
    let size = (scaled(w, ppp), scaled(h, ppp));
    let (mut first, mut offsets) = (true, Vec::new());
    let mut seen = (
        egui::Rect::NOTHING,
        egui::Rect::NOTHING,
        egui::Rect::NOTHING,
    );
    let mut screen = egui::Rect::NOTHING;
    let mut over = false;
    let (mut body_mode, mut error, mut body_bottom, mut focused) = (false, None, 0.0, None);
    let rgba = rasterise_scaled(choice, ppp, size, events, |ctx| {
        ctx.style_mut(|s| {
            s.animation_time = 0.0;
            s.scroll_animation = egui::style::ScrollAnimation::none();
        });
        let (_, ids) = crate::permission_dialog_ui::perm_dialog_ids(ctx, &t, d, first);
        first = false;
        screen = ctx.content_rect();
        let rect = |id: egui::Id| {
            ctx.read_response(id)
                .map_or(egui::Rect::NOTHING, |r| r.rect)
        };
        seen = (
            rect(ids[ids.len() - 2]),
            rect(ids[ids.len() - 1]),
            ctx.memory(|m| m.area_rect(egui::Id::new("hideout.permission-dialog")))
                .unwrap_or(egui::Rect::NOTHING),
        );
        over = ctx
            .data(|m| m.get_temp::<bool>(egui::Id::new(crate::permission_dialog_ui::LIST_OVERFLOW)))
            .unwrap_or(false);
        body_mode = ctx
            .data(|m| m.get_temp::<bool>(egui::Id::new(crate::permission_dialog_ui::MODE_BODY)))
            .unwrap_or(false);
        error = ctx.data(|m| {
            m.get_temp::<egui::Rect>(egui::Id::new(crate::permission_dialog_ui::ERROR_RECT))
        });
        body_bottom = ctx
            .data(|m| m.get_temp::<f32>(egui::Id::new(crate::permission_dialog_ui::BODY_BOTTOM)))
            .unwrap_or(0.0);
        focused = ctx
            .memory(|m| m.focused())
            .filter(|f| ids[..ids.len() - 2].contains(f))
            .and_then(|f| ctx.read_response(f))
            .map(|r| r.rect);
        offsets.push(
            ctx.data(|m| {
                m.get_temp::<f32>(egui::Id::new(crate::permission_dialog_ui::LIST_OFFSET))
            })
            .unwrap_or(0.0),
        );
    })?;
    Some(ShortRun {
        screen,
        allow: seen.0,
        not_now: seen.1,
        modal: seen.2,
        offsets,
        over,
        body_mode,
        error,
        body_bottom,
        focused,
        rgba,
        size,
    })
}

/// #2046: the three change-dialog cases on a 760x500 and a 700x400 window and on 1000 pt, both
/// themes, 100% and 150% (`HIDEOUT_REVIEW_DIR`, files `short-<case>-<h>-<theme>-<pct>.png`).
#[test]
fn renders_the_short_window_change_dialog_for_review() {
    for (case, d0) in short_window_cases() {
        for (dark, tag) in [(true, "dark"), (false, "light")] {
            for (ppp, pct) in [(1.0f32, 100u32), (1.5, 150)] {
                for (w, h) in [(760u32, 500u32), (700, 400), (760, 1000)] {
                    let mut d = d0.clone();
                    let Some(run) = short_run(&mut d, dark, ppp, (w, h), vec![Vec::new(); 6])
                    else {
                        eprintln!("no system font; render test skipped");
                        return;
                    };
                    save_png(
                        &format!("short-{case}-{w}x{h}-{tag}-{pct}.png"),
                        run.size.0,
                        run.size.1,
                        run.rgba,
                    );
                }
            }
        }
    }
}

/// An error long enough to wrap on a narrow window at 150%.
const LONG_ERROR: &str = "Could not save the list. The permissions file is locked by another program, so nothing was changed. Close that program and try again, or choose Not now to leave the list as it is.";

/// #2046: on a window too short for the dialog (760x500, 700x400, and 360 pt tall, the smallest
/// we design for) the whole body scrolls (not the list), and the whole dialog stays on screen:
/// both footer buttons and, when there is one, the wrapped error line above them are inside the
/// window and clear of the body; Page Down moves the body and the footer does not move. On 800
/// and 1000 pt the list scrolls on its own and the body does not. Both themes, 100% and 150%.
#[test]
fn the_change_dialog_keeps_its_buttons_on_a_short_window() {
    let settle = || vec![Vec::new(); 6];
    for (case, d0) in short_window_cases() {
        for with_error in [false, true] {
            for dark in [true, false] {
                for ppp in [1.0f32, 1.5] {
                    for (w, h) in [(760u32, 500u32), (700, 400), (700, 360)] {
                        let mut d = d0.clone();
                        d.error = with_error.then(|| LONG_ERROR.to_string());
                        let Some(run) = short_run(&mut d, dark, ppp, (w, h), settle()) else {
                            eprintln!("no system font; render test skipped");
                            return;
                        };
                        let inside = |r: egui::Rect| {
                            run.screen.contains_rect(r) && r.width() > 10.0 && r.height() > 10.0
                        };
                        let what = format!("{case} {w}x{h} ppp {ppp} dark={dark} err={with_error}");
                        assert!(inside(run.allow), "Allow inside the window: {what}");
                        assert!(inside(run.not_now), "Not now inside the window: {what}");
                        assert!(
                            run.screen.contains_rect(run.modal),
                            "the whole dialog inside the window: {what}: {:?} in {:?}",
                            run.modal,
                            run.screen
                        );
                        if with_error {
                            let e = run.error.expect("the error line is drawn");
                            assert!(run.screen.contains_rect(e), "error inside: {what}");
                            assert!(e.height() > 30.0, "the error wraps: {what}: {e:?}");
                            assert!(e.max.y <= run.allow.min.y, "error above Allow: {what}");
                            assert!(e.max.y <= run.not_now.min.y, "error above Not now: {what}");
                            assert!(
                                run.body_bottom <= e.min.y + 0.5,
                                "the body ends above the error: {what}"
                            );
                        }
                        // The mixed list is cut on all of these: the body is what scrolls.
                        if case == "mixed" {
                            assert!(run.body_mode, "the whole body is live: {what}");
                            assert!(run.over, "the body overflows: {what}");
                            let mut ev = settle();
                            ev.push(vec![key(Key::PageDown, Modifiers::NONE)]);
                            ev.push(Vec::new());
                            let mut d = d0.clone();
                            d.error = with_error.then(|| LONG_ERROR.to_string());
                            let down = short_run(&mut d, dark, ppp, (w, h), ev).unwrap();
                            assert!(down.body_mode, "{what}");
                            assert!(*down.offsets.last().unwrap() > 10.0, "body scrolls: {what}");
                            assert_eq!(down.not_now, run.not_now, "footer pinned: {what}");
                        }
                    }
                }
            }
        }
    }
    // 800 and 1000 pt: the list scrolls by itself, the body never does, and the dialog fits.
    for h in [800u32, 1000] {
        let mut d = mixed_change_dialog();
        let tall = short_run(&mut d, true, 1.0, (760, h), settle()).unwrap();
        assert!(!tall.body_mode, "the list scrolls on {h} pt");
        assert!(tall.over, "the mixed list is cut on {h} pt");
        assert!(tall.screen.contains_rect(tall.modal) && tall.screen.contains_rect(tall.not_now));
    }
    // Shift+Tab walks from Not now back up through the rows and controls: the buttons stay in
    // view and each row that has the focus ends inside the window, above the footer.
    for (h, steps, want_body) in [(500u32, 14usize, true), (500, 6, true), (800, 14, false)] {
        for dark in [true, false] {
            let mut ev = settle();
            for _ in 0..steps {
                ev.push(vec![key(Key::Tab, Modifiers::SHIFT)]);
            }
            ev.push(Vec::new());
            let mut d = mixed_change_dialog();
            let walked = short_run(&mut d, dark, 1.0, (760, h), ev).unwrap();
            let what = format!("{h} pt, {steps} steps, dark={dark}");
            assert_eq!(walked.body_mode, want_body, "{what}");
            let most = walked.offsets.iter().cloned().fold(0.0, f32::max);
            assert!(
                most > 10.0,
                "Tab brought a hidden row into view: {most} ({what})"
            );
            assert!(walked.screen.contains_rect(walked.not_now), "{what}");
            let f = walked.focused.expect("a row has the focus");
            assert!(
                f.min.y >= walked.screen.min.y && f.max.y <= walked.allow.min.y,
                "the focused row is visible above the footer: {f:?} ({what})"
            );
        }
    }
}

/// #2046: the review render of the pinned error line on a short window, both themes at 150%.
#[test]
fn renders_the_short_window_change_dialog_with_an_error_for_review() {
    for (dark, tag) in [(true, "dark"), (false, "light")] {
        for (w, h) in [(700u32, 400u32), (700, 360)] {
            let mut d = mixed_change_dialog();
            d.error = Some(LONG_ERROR.to_string());
            let Some(run) = short_run(&mut d, dark, 1.5, (w, h), vec![Vec::new(); 6]) else {
                eprintln!("no system font; render test skipped");
                return;
            };
            save_png(
                &format!("short-error-{w}x{h}-{tag}-150.png"),
                run.size.0,
                run.size.1,
                run.rgba,
            );
        }
    }
}
