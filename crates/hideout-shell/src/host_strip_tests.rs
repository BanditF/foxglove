// SPDX-License-Identifier: MIT
//! The host strip and the ribbon's In progress group (slice 8 F15, plan §3.1, §3.2), through
//! the real frame code with a fake control: each state's words and buttons from the facts,
//! the address only rebuilt and only while running, the switch's saves, the log box, the
//! ribbon's order and names, and what a screen reader hears. Window-free.

use super::*;
use crate::host_strip::{
    self as host, HostApps, HostClick, HostControl, HostNotes, Note, Phase, Waker,
};
use eframe::egui::{epaint, Event, RawInput};
use hideout_contract::module::{LaunchAddress, Module};
use serde_json::json;

const APP: &str = "vulpes.hello";
const OTHER: &str = "vulpes.other";

fn temp_dir(name: &str) -> std::path::PathBuf {
    let d = crate::scratch::temp_dir().join(format!("hideout-host-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// hello's app file: `web` (kept running, with an address) and `window` (only started).
fn manifest(id: &str, name: &str, address: &str) -> Module {
    let toml = format!(
        "id = \"{id}\"\nname = \"{name}\"\nversion = \"0.1.0\"\nkind = \"adopted\"\n\
         family = \"vulpes\"\nhub = \"1.14\"\nrun = ['C:/dev/hello/bin/hello.exe']\n\
         permissions = []\n\n[[launch]]\nid = \"web\"\nlabel = \"Web page\"\n\
         run = ['C:/dev/hello/bin/hello.exe', 'serve']\nhosted = true\naddress = \"{address}\"\n\n\
         [[launch]]\nid = \"window\"\nrun = ['C:/dev/hello/bin/hello.exe']\n"
    );
    Module::parse(&toml, &Default::default()).expect("manifest parses")
}

#[derive(Default)]
struct Seen {
    clicks: Vec<HostClick>,
    opened: Vec<String>,
}

#[derive(Clone)]
struct FakeHost {
    apps: HostApps,
    notes: HostNotes,
    can: bool,
    log: Vec<String>,
    has_log: bool,
    refusal: Option<String>,
    seen: Arc<Mutex<Seen>>,
}

impl FakeHost {
    fn new() -> FakeHost {
        FakeHost {
            apps: HostApps::default(),
            notes: HostNotes::default(),
            can: true,
            log: Vec::new(),
            has_log: false,
            refusal: None,
            seen: Arc::default(),
        }
    }
}

impl HostControl for FakeHost {
    fn apps(&mut self, _ids: &[String]) -> HostApps {
        self.apps.clone()
    }
    fn notes(&mut self, _id: &str) -> HostNotes {
        self.notes.clone()
    }
    fn can_start(&self) -> bool {
        self.can
    }
    fn has_log(&mut self, _: &str, _: &str) -> bool {
        self.has_log
    }
    fn refusal(&mut self, _: &str, _: &str) -> Option<String> {
        self.refusal.clone()
    }
    fn log(&mut self, _: &str, _: &str) -> Vec<String> {
        self.log.clone()
    }
    fn click(&mut self, c: HostClick) {
        self.seen.lock().unwrap().clicks.push(c);
    }
    fn open_address(&mut self, _: &str, _: &str, a: &LaunchAddress) {
        self.seen.lock().unwrap().opened.push(a.to_string());
    }
    fn on_answer(&mut self, _: Waker) {}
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

fn input(w: f32, events: Vec<Event>) -> RawInput {
    RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(w, 800.0),
        )),
        events,
        ..Default::default()
    }
}

/// A hub with hello's page open (and Other's beside it), its fact for `web` as given.
fn hub(dir: &std::path::Path, fake: &FakeHost, fact: Option<serde_json::Value>) -> Hub {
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
    });
    let mut hub = Hub::new(shared, Vec::new(), None, None);
    for (id, name, panel) in [(APP, "hello", "main"), (OTHER, "Other", "other")] {
        let params = serde_json::from_value(json!({"instance": "i1", "panels": [
            {"id": panel, "slot": "page", "title": name, "icon": "x",
             "tree": {"type": "column", "id": "root", "children": [
                {"type": "label", "id": "l", "props": {"text": format!("{name}'s own page.")}}]}}]}))
        .unwrap();
        hub.panels.register(id, id, None, &params);
        hub.panels
            .set_manifest(manifest(id, name, "http://127.0.0.1:43001/"));
        hub.panels
            .set_fact(&format!("module.{id}.state"), json!("running"));
    }
    if let Some(f) = fact {
        hub.panels.set_fact(&format!("module.{APP}.launch.web"), f);
    }
    hub.host = Some(Box::new(fake.clone()));
    hub.tabs = Tabs::default();
    hub.open(TabId::panel(APP, "main"));
    hub
}

fn frames(ctx: &egui::Context, hub: &mut Hub, w: f32, events: Vec<Event>) -> egui::FullOutput {
    for _ in 0..2 {
        let _ = ctx.run(input(w, vec![]), |c| hub.frame(c));
    }
    ctx.run(input(w, events), |c| hub.frame(c))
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

fn text_rect(out: &egui::FullOutput, text: &str) -> Option<egui::Rect> {
    fn walk(s: &epaint::Shape, text: &str) -> Option<egui::Rect> {
        match s {
            epaint::Shape::Text(t) if t.galley.text() == text => {
                Some(t.galley.rect.translate(t.pos.to_vec2()))
            }
            epaint::Shape::Vec(all) => all.iter().find_map(|s| walk(s, text)),
            _ => None,
        }
    }
    out.shapes.iter().find_map(|c| walk(&c.shape, text))
}

/// A click on the drawn text `text`; the frame of the release.
fn click(ctx: &egui::Context, hub: &mut Hub, text: &str) -> egui::FullOutput {
    let out = frames(ctx, hub, 1100.0, vec![]);
    let at = text_rect(&out, text)
        .unwrap_or_else(|| panic!("{text:?} not drawn: {:?}", drawn(&out)))
        .center();
    let press = |down| Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed: down,
        modifiers: Modifiers::NONE,
    };
    let _ = ctx.run(input(1100.0, vec![Event::PointerMoved(at)]), |c| {
        hub.frame(c)
    });
    let _ = ctx.run(input(1100.0, vec![press(true)]), |c| hub.frame(c));
    ctx.run(input(1100.0, vec![press(false)]), |c| hub.frame(c))
}

fn nodes(out: &egui::FullOutput) -> Vec<(egui::accesskit::Role, String)> {
    out.platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .filter_map(|(_, n)| n.label().map(|l| (n.role(), l.to_string())))
        .collect()
}

fn labels(out: &egui::FullOutput) -> Vec<String> {
    nodes(out).into_iter().map(|(_, l)| l).collect()
}

fn copied(out: &egui::FullOutput) -> Vec<String> {
    out.platform_output
        .commands
        .iter()
        .filter_map(|c| match c {
            egui::OutputCommand::CopyText(t) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

fn fact(state: &str, since: &str, exit: Option<u32>, by: &str) -> serde_json::Value {
    json!({"state": state, "since": since, "exit": exit, "by": by})
}

fn web() -> hideout_contract::module::ModuleLaunch {
    manifest(APP, "hello", "http://127.0.0.1:43001/").launches[0].clone()
}

fn dev(fake: &mut FakeHost) {
    fake.apps.dev.insert(APP.into(), "C:\\dev\\hello".into());
}

// ---- The rows' words and buttons, from the fact alone (plan §3.1). ----

/// Every state of the table: its words, colour and buttons. A missing or unreadable fact is
/// "Stopped", never a time or an exit code of 0 it was not given.
#[test]
fn every_state_has_its_words_and_buttons() {
    let l = web();
    let row = |f: Option<serde_json::Value>, off: bool, log: bool| {
        host::row_view(&l, "hello", f.as_ref(), off, log, false)
    };
    let b = |r: &host::RowView| {
        (
            r.start,
            r.stop,
            r.restart,
            r.show_log,
            r.open_apps,
            r.address.is_some(),
        )
    };
    // Never started.
    let r = row(None, false, false);
    assert_eq!(
        (r.line.as_str(), b(&r)),
        ("Stopped", (true, false, false, false, false, false))
    );
    assert_eq!(r.label, "Web page");
    assert!(row(None, false, true).show_log);
    // Unreadable facts: never started, nothing made up.
    for bad in [
        json!("running"),
        json!({"state": "running"}),
        json!({"state": "stopped", "since": "", "exit": null, "by": "you"}),
        json!({"state": "gone", "since": "14:02", "exit": null, "by": "you"}),
    ] {
        let r = row(Some(bad.clone()), false, false);
        assert_eq!(
            (r.phase.clone(), r.line.as_str()),
            (Phase::Never, "Stopped"),
            "{bad}"
        );
    }
    let r = row(Some(fact("starting", "14:02", None, "you")), false, true);
    assert_eq!(
        (r.line.as_str(), b(&r)),
        (
            "Starting\u{2026}",
            (false, false, false, false, false, false)
        )
    );
    let r = row(Some(fact("running", "14:02", None, "you")), false, false);
    assert_eq!(
        (r.line.as_str(), b(&r)),
        (
            "Running since 14:02",
            (false, true, true, true, false, true)
        )
    );
    assert_eq!(r.address.unwrap().to_string(), "http://127.0.0.1:43001/");
    let r = row(
        Some(fact("running", "09:12", None, "hideout")),
        false,
        false,
    );
    assert_eq!(r.line, "Running since 09:12 \u{b7} started with Hideout");
    let r = row(Some(fact("stopped", "14:10", Some(0), "you")), false, false);
    assert_eq!(
        (r.line.as_str(), b(&r), r.attention),
        (
            "Stopped at 14:10",
            (true, false, false, true, false, false),
            false
        )
    );
    let r = row(Some(fact("stopped", "14:10", Some(1), "you")), false, false);
    assert_eq!(
        (r.line.as_str(), b(&r), r.attention),
        (
            "Stopped at 14:10 \u{b7} exit code 1. Show the log to see why, then press Start.",
            (true, false, false, true, false, false),
            true
        )
    );
    // Stopped by Stop: no exit code, Start only.
    let r = row(Some(fact("stopped", "14:10", None, "you")), false, true);
    assert_eq!(
        (r.line.as_str(), b(&r)),
        (
            "Stopped at 14:10",
            (true, false, false, false, false, false)
        )
    );
    let r = row(Some(fact("stopped", "14:10", None, "you")), true, true);
    assert_eq!(
        (r.line.as_str(), b(&r)),
        (
            "Stopped because hello is off. Turn it on in Apps, then press Start.",
            (false, false, false, false, true, false)
        )
    );
    // An entry with no label is "Program".
    let mut bare = l.clone();
    bare.label = None;
    assert_eq!(
        host::row_view(&bare, "hello", None, false, false, false).label,
        "Program"
    );
}

/// What is said once for each change of a row.
#[test]
fn a_change_is_said_in_words_once() {
    assert_eq!(
        host::phase_of(Some(&fact("running", "14:02", None, "you")), false).said("Web page"),
        Some("Web page running".into())
    );
    assert_eq!(
        host::phase_of(Some(&fact("stopped", "14:10", Some(1), "you")), false).said("Web page"),
        Some("Web page stopped with exit code 1".into())
    );
    assert_eq!(
        host::phase_of(Some(&fact("stopped", "14:10", Some(0), "you")), false).said("Web page"),
        Some("Web page stopped".into())
    );
    assert_eq!(Phase::Never.said("Web page"), None);
    assert_eq!(Phase::Starting.said("Web page"), None);
}

/// Names, folders, times and log lines are drawn as plain text: nothing hides or reorders a
/// line, and each is capped.
#[test]
fn untrusted_text_is_plain_and_capped() {
    assert_eq!(
        host::plain("a\u{202E}b\u{200B}c\td\ne\u{7}", 100),
        "abc d e"
    );
    assert_eq!(host::plain(&"x".repeat(10), 4), "xxx\u{2026}");
    let many: Vec<String> = (0..1000).map(|i| format!("line {i}")).collect();
    let shown = host::log_lines(&many);
    assert_eq!(shown.len(), host::LOG_LINES);
    assert_eq!(shown[0], "line 600");
    let long = vec!["y".repeat(5000)];
    assert_eq!(
        host::log_lines(&long)[0].chars().count(),
        host::LOG_LINE_CHARS
    );
    // A label from the app file with a bidi override.
    let mut l = web();
    l.label = Some("Web\u{202E}egap".into());
    assert_eq!(
        host::row_view(&l, "x", None, false, false, false).label,
        "Webegap"
    );
    assert_eq!(
        host::stage_line("C:\\dev\\he\u{202E}llo"),
        "In progress, from C:\\dev\\hello"
    );
}

/// No word the product rule bans, in any line the strip or ribbon shows.
#[test]
fn no_banned_word_on_screen() {
    let lines = [
        host::IN_PROGRESS.to_string(),
        host::ADD_TO_RIBBON.into(),
        host::MOVE_TO_IN_PROGRESS.into(),
        host::START.into(),
        host::STOP.into(),
        host::RESTART.into(),
        host::SHOW_LOG.into(),
        host::HIDE_LOG.into(),
        host::OPEN_LOG_FILE.into(),
        host::COPY.into(),
        host::OPEN_IN_BROWSER.into(),
        host::OPEN_APPS.into(),
        host::START_WITH_HIDEOUT.into(),
        host::START_WITH_LINE.into(),
        host::PROGRAM.into(),
        host::STOPPED.into(),
        host::STARTING.into(),
        host::COPIED.into(),
        host::LOG_EMPTY.into(),
        host::START_WITH_BUSY.into(),
        host::START_LATER.into(),
        host::stage_line("C:\\dev\\hello"),
        host::on_ribbon("hello"),
        host::in_progress_again("hello"),
        host::ribbon_busy("hello"),
        host::region_name("hello"),
        host::in_progress_name("hello"),
        host::copy_name("Web page"),
        host::open_name("Web page"),
        host::running("09:12", true),
        host::stopped_at("14:10", Some(3)),
        host::stopped_off("hello"),
        host::said_running("Web page"),
        host::said_stopped("Web page", Some(1)),
        host::row_running("On", &["Web page".into()]),
    ];
    for l in &lines {
        let low = l.to_lowercase();
        for banned in [
            "module", "plugin", "provider", "runner", "grant", "hash", "host", "launch",
            "manifest", "sideload",
        ] {
            assert!(!low.contains(banned), "{l:?} says {banned:?}");
        }
    }
    // Every refusal says what to do next.
    for l in [host::START_WITH_BUSY, host::START_LATER, host::FAILED] {
        assert!(l.contains("Try again") || l.contains("try again"), "{l}");
    }
    assert!(host::ribbon_busy("hello").ends_with("Try again in a moment."));
}

/// The ribbon's order: the apps as today, then those added in the order they were added; the
/// dev-folder apps not added under In progress.
#[test]
fn the_ribbon_keeps_added_apps_above_and_in_progress_below() {
    let shown: Vec<String> = ["a", "d1", "b", "d2", "d3", "c"].map(String::from).to_vec();
    let mut apps = HostApps::default();
    assert_eq!(host::ribbon_order(&shown, &apps), (shown.clone(), vec![]));
    for d in ["d1", "d2", "d3"] {
        apps.dev.insert(d.into(), format!("C:\\dev\\{d}"));
    }
    let (above, under) = host::ribbon_order(&shown, &apps);
    assert_eq!(
        (above, under),
        (
            vec!["a".into(), "b".into(), "c".into()],
            vec!["d1".into(), "d2".into(), "d3".into()]
        )
    );
    apps.added = vec!["d3".into(), "d1".into(), "gone".into()];
    let (above, under) = host::ribbon_order(&shown, &apps);
    assert_eq!(above, ["a", "b", "c", "d3", "d1"]);
    assert_eq!(under, ["d2"]);
}

// ---- In the hub window. ----

/// A dev-folder app not on the ribbon: the stage line with Add to ribbon, its press reported as
/// the user's click; the strip is a region named for the app.
#[test]
fn the_stage_line_offers_add_to_ribbon() {
    let ctx = ctx();
    let dir = temp_dir("stage");
    let mut fake = FakeHost::new();
    dev(&mut fake);
    fake.can = false;
    let mut hub = hub(&dir, &fake, None);
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    let t = drawn(&out);
    assert!(
        t.contains(&"In progress, from C:\\dev\\hello".to_string()),
        "{t:?}"
    );
    assert!(t.contains(&"hello's own page.".to_string()));
    // No engine: no rows.
    assert!(!t.contains(&"Web page".to_string()));
    assert!(nodes(&out).contains(&(egui::accesskit::Role::Region, "hello in Hideout".into())));
    let _ = click(&ctx, &mut hub, "Add to ribbon");
    assert_eq!(
        fake.seen.lock().unwrap().clicks,
        [HostClick::AddToRibbon(APP.into())]
    );
    // An app that isn't from a dev folder and keeps nothing running has no strip.
    hub.open(TabId::panel(OTHER, "other"));
    hub.host = Some(Box::new(FakeHost {
        can: false,
        ..FakeHost::new()
    }));
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    assert!(!labels(&out).iter().any(|l| l.ends_with(" in Hideout")));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Running: the address as rebuilt text, Copy puts exactly it on the clipboard and says
/// "Copied."; Open in browser hands the parsed address over; the names say which row.
#[test]
fn a_running_row_shows_copies_and_opens_only_the_rebuilt_address() {
    let ctx = ctx();
    let dir = temp_dir("running");
    let fake = FakeHost::new();
    let mut hub = hub(&dir, &fake, Some(fact("running", "14:02", None, "you")));
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    let t = drawn(&out);
    for want in [
        "Web page",
        "Running since 14:02",
        "http://127.0.0.1:43001/",
        "Stop",
        "Restart",
        "Show log",
    ] {
        assert!(t.contains(&want.to_string()), "{want}: {t:?}");
    }
    // The other entry only starts: no row.
    assert!(!t.contains(&"Program".to_string()));
    let n = labels(&out);
    for want in [
        "Copy the address of Web page",
        "Open in browser: Web page",
        "Start with Hideout",
    ] {
        assert!(n.contains(&want.to_string()), "{want}: {n:?}");
    }
    let out = click(&ctx, &mut hub, "Copy");
    assert_eq!(copied(&out), ["http://127.0.0.1:43001/"]);
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    assert!(drawn(&out).contains(&"Copied.".to_string()));
    let _ = click(&ctx, &mut hub, "Open in browser");
    assert_eq!(
        fake.seen.lock().unwrap().opened,
        ["http://127.0.0.1:43001/"]
    );
    let _ = click(&ctx, &mut hub, "Stop");
    let _ = click(&ctx, &mut hub, "Restart");
    assert_eq!(
        fake.seen.lock().unwrap().clicks,
        [
            HostClick::Stop {
                id: APP.into(),
                entry: "web".into()
            },
            HostClick::Restart {
                id: APP.into(),
                entry: "web".into()
            },
        ]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Stopped: no address and no Open in browser; Start is the user's click.
#[test]
fn a_stopped_row_has_no_address_and_starts_on_the_press() {
    let ctx = ctx();
    let dir = temp_dir("stopped");
    let fake = FakeHost::new();
    let mut hub = hub(&dir, &fake, Some(fact("stopped", "14:10", Some(1), "you")));
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    let t = drawn(&out);
    assert!(t.contains(&host::stopped_at("14:10", Some(1))), "{t:?}");
    assert!(!t
        .iter()
        .any(|s| s.contains("43001") || s == "Open in browser"));
    let _ = click(&ctx, &mut hub, "Start");
    assert_eq!(
        fake.seen.lock().unwrap().clicks,
        [HostClick::Start {
            id: APP.into(),
            entry: "web".into()
        }]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The switch: off by default, a click reports the user's choice; Saving… while held; the busy
/// and failed lines from the control.
#[test]
fn the_switch_reports_the_click_and_shows_saving_busy_and_failed() {
    let ctx = ctx();
    let dir = temp_dir("switch");
    let fake = FakeHost::new();
    let mut hub = hub(&dir, &fake, None);
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    assert!(drawn(&out).contains(&host::START_WITH_LINE.to_string()));
    let _ = click(&ctx, &mut hub, "Start with Hideout");
    assert_eq!(
        fake.seen.lock().unwrap().clicks,
        [HostClick::StartWith {
            id: APP.into(),
            entry: "web".into(),
            on: true
        }]
    );
    let mut saving = fake.clone();
    saving.notes.saving.insert("web".into());
    hub.host = Some(Box::new(saving));
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    assert!(drawn(&out).contains(&host::SAVING.to_string()));
    for line in [host::START_WITH_BUSY, host::FAILED] {
        let mut said = fake.clone();
        said.notes.rows.insert(
            "web".into(),
            Note {
                text: line.into(),
                error: true,
            },
        );
        hub.host = Some(Box::new(said));
        let out = frames(&ctx, &mut hub, 1100.0, vec![]);
        assert!(drawn(&out).contains(&line.to_string()), "{line}");
        assert!(labels(&out).contains(&line.to_string()));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Show log opens the box under the row with the newest lines as plain text; Hide log closes
/// it; the box's Copy copies the lines; it stays open across frames (view state).
#[test]
fn the_log_box_shows_plain_lines_and_keeps_its_state() {
    let ctx = ctx();
    let dir = temp_dir("log");
    let mut fake = FakeHost::new();
    fake.log = (0..450).map(|i| format!("line {i}")).collect();
    fake.log.push("evil\u{202E}txt".into());
    let mut hub = hub(&dir, &fake, Some(fact("running", "14:02", None, "you")));
    let _ = click(&ctx, &mut hub, "Show log");
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    let t = drawn(&out);
    assert!(
        t.contains(&"eviltxt".to_string()),
        "the newest line is drawn plain"
    );
    assert!(!t.contains(&"line 0".to_string()) && !t.contains(&"line 50".to_string()));
    assert!(t.contains(&"Open log file".to_string()));
    assert!(labels(&out).contains(&"Copy the log of Web page".to_string()));
    let out = click(&ctx, &mut hub, "Copy");
    let c = copied(&out);
    // The first Copy drawn is the address's; the box's Copy follows it.
    assert!(
        c.iter()
            .all(|s| s == "http://127.0.0.1:43001/" || s.ends_with("eviltxt")),
        "{c:?}"
    );
    let _ = click(&ctx, &mut hub, "Open log file");
    assert!(fake
        .seen
        .lock()
        .unwrap()
        .clicks
        .contains(&HostClick::OpenLogFile {
            id: APP.into(),
            entry: "web".into()
        }));
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    assert!(drawn(&out).contains(&"eviltxt".to_string()), "still open");
    let _ = click(&ctx, &mut hub, "Hide log");
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    assert!(!drawn(&out).contains(&"eviltxt".to_string()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A start no press made (Start with Hideout, a restart after a build) that the engine refused
/// shows its reason on the row, with the row's own Start; a press's line gives way to it.
#[test]
fn a_refusal_no_press_made_shows_on_the_row() {
    let ctx = ctx();
    let dir = temp_dir("refused");
    let mut fake = FakeHost::new();
    let why = "A new build of hello is waiting. Restart hello in Apps, then press Start.";
    fake.refusal = Some(why.into());
    fake.notes.rows.insert(
        "web".into(),
        Note {
            text: "older line".into(),
            error: true,
        },
    );
    let mut hub = hub(&dir, &fake, None);
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    let t = drawn(&out);
    assert!(t.contains(&"Stopped".to_string()) && t.contains(&"Start".to_string()));
    assert!(t.contains(&why.to_string()), "{t:?}");
    assert!(!t.contains(&"older line".to_string()));
    assert!(
        labels(&out).contains(&why.to_string()),
        "said politely, as drawn"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A state change is said once, politely; never on first sight.
#[test]
fn state_changes_are_said_once() {
    let ctx = ctx();
    let dir = temp_dir("said");
    let fake = FakeHost::new();
    let mut hub = hub(&dir, &fake, None);
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    assert!(!labels(&out).iter().any(|l| l.starts_with("Web page ")));
    hub.panels.set_fact(
        &format!("module.{APP}.launch.web"),
        fact("running", "14:02", None, "you"),
    );
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    let said = nodes(&out)
        .into_iter()
        .filter(|(r, l)| *r == egui::accesskit::Role::Status && l == "Web page running")
        .count();
    assert_eq!(said, 1);
    hub.panels.set_fact(
        &format!("module.{APP}.launch.web"),
        fact("stopped", "14:10", Some(1), "you"),
    );
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    assert!(labels(&out).contains(&"Web page stopped with exit code 1".to_string()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Off: the row says why and offers Open Apps.
#[test]
fn an_app_turned_off_offers_open_apps() {
    let ctx = ctx();
    let dir = temp_dir("off");
    let fake = FakeHost::new();
    let mut hub = hub(&dir, &fake, Some(fact("stopped", "14:10", None, "you")));
    hub.panels
        .set_fact(&format!("module.{APP}.state"), json!("off"));
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    assert!(drawn(&out).contains(&host::stopped_off("hello")));
    let _ = click(&ctx, &mut hub, "Open Apps");
    assert_eq!(fake.seen.lock().unwrap().clicks, [HostClick::OpenApps]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The ribbon: an In progress app after a divider named "In progress", its icon named
/// "hello, in progress"; once added, above the divider with its plain name.
#[test]
fn the_ribbon_has_an_in_progress_group() {
    let ctx = ctx();
    let dir = temp_dir("ribbon");
    let mut fake = FakeHost::new();
    let mut hub = hub(&dir, &fake, None);
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    assert!(!nodes(&out)
        .iter()
        .any(|(r, _)| *r == egui::accesskit::Role::Splitter));
    dev(&mut fake);
    hub.host = Some(Box::new(fake.clone()));
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    let n = nodes(&out);
    assert!(
        n.contains(&(egui::accesskit::Role::Splitter, "In progress".into())),
        "{n:?}"
    );
    assert!(
        n.iter()
            .any(|(r, l)| *r == egui::accesskit::Role::Tab && l.starts_with("hello, in progress")),
        "{n:?}"
    );
    let (top, progress, _) = hub.rail_entries();
    let targets = |v: &[RailEntry]| v.iter().map(|e| e.target.clone()).collect::<Vec<_>>();
    assert!(targets(&top).contains(&TabId::panel(OTHER, "other")));
    assert!(!targets(&top).contains(&TabId::panel(APP, "main")));
    assert_eq!(targets(&progress), [TabId::panel(APP, "main")]);
    assert!(progress.iter().all(|e| e.in_progress));
    fake.apps.added = vec![APP.into()];
    hub.host = Some(Box::new(fake.clone()));
    let out = frames(&ctx, &mut hub, 1100.0, vec![]);
    let n = nodes(&out);
    assert!(!n.iter().any(|(r, _)| *r == egui::accesskit::Role::Splitter));
    assert!(!n.iter().any(|(_, l)| l.contains("in progress")), "{n:?}");
    let (top, progress, _) = hub.rail_entries();
    assert!(progress.is_empty());
    let last = top.last().map(|e| e.target.clone());
    assert_eq!(
        last,
        Some(TabId::panel(APP, "main")),
        "added apps come last"
    );
    // On the ribbon: no stage line.
    assert!(!drawn(&out)
        .iter()
        .any(|s| s.starts_with("In progress, from")));
    let _ = std::fs::remove_dir_all(&dir);
}

/// At 400 px the address wraps, Stop and Show log stay on screen.
#[test]
fn a_narrow_window_keeps_stop_and_show_log_on_screen() {
    let ctx = ctx();
    let dir = temp_dir("narrow");
    let fake = FakeHost::new();
    let mut hub = hub(&dir, &fake, Some(fact("running", "14:02", None, "you")));
    let out = frames(&ctx, &mut hub, 400.0, vec![]);
    for want in ["Stop", "Show log"] {
        let r = text_rect(&out, want).unwrap_or_else(|| panic!("{want}: {:?}", drawn(&out)));
        assert!(r.right() <= 400.0, "{want} at {r:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// An Apps row's second line names the entries that run now, from their facts only.
#[test]
fn the_apps_row_names_what_runs() {
    let mut apps = HostApps::default();
    apps.hosted.insert(
        APP.into(),
        vec![
            ("web".into(), "Web page".into()),
            ("api".into(), "Program".into()),
        ],
    );
    let facts = |k: &str| match k {
        "module.vulpes.hello.launch.web" => Some(fact("running", "14:02", None, "you")),
        "module.vulpes.hello.launch.api" => Some(fact("stopped", "14:02", Some(0), "you")),
        _ => None,
    };
    let running = apps.running(APP, facts);
    assert_eq!(running, ["Web page"]);
    assert_eq!(
        host::row_running("On", &running),
        "On \u{b7} Web page running"
    );
    assert!(apps.running(OTHER, facts).is_empty());
}

// The review pictures of slice 8 (F17): `ux-workbench8-proposed-*.png`.
#[path = "workbench8_renders_tests.rs"]
mod renders;
