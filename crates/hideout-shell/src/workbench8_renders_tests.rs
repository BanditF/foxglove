// SPDX-License-Identifier: MIT
//! The review pictures of slice 8 (#1700, F17; plan §3.5 and `ux-review-1742.md`): the host
//! strip in every row state, refusal and switch state, the log box, two programs on one app,
//! the crash bar with the strip and the Apps rows (Update in Hideout's lines), through the
//! real frame code with the fake control, window-free. Files `ux-workbench8-proposed-*.png`,
//! 1280x800 and 400x800 points at 100% and 150% in both themes, written only with
//! `HIDEOUT_REVIEW_DIR` set; what a screen reader is told of each scene goes beside them in
//! `ux-workbench8-proposed-names.txt`. The scenes are built and checked on every run.

use super::*;
use crate::modules_list::{
    app_file_changed_words, app_file_unreadable_words, host_words, page_ui_with, row, row_changed,
    Installed, Row, Top,
};
use crate::shell::tests::{rasterise_scaled, save_png, scaled};
use egui::accesskit::Role;

const WIDE: (u32, u32) = (1280, 800);
const SMALL: (u32, u32) = (400, 800);
const PREFIX: &str = "ux-workbench8-proposed";

fn all() -> bool {
    std::env::var_os("HIDEOUT_REVIEW_DIR").is_some()
}

/// An app file whose `[[launch]]` entries are all kept running: (id, label, port).
fn hosted(id: &str, name: &str, entries: &[(&str, Option<&str>, u16)]) -> Module {
    let mut toml = format!(
        "id = \"{id}\"\nname = \"{name}\"\nversion = \"0.1.0\"\nkind = \"adopted\"\n\
         family = \"vulpes\"\nhub = \"1.14\"\nrun = ['C:/dev/{name}/bin/{name}.exe']\n\
         permissions = []\n"
    );
    for (entry, label, port) in entries {
        toml.push_str(&format!("\n[[launch]]\nid = \"{entry}\"\n"));
        if let Some(l) = label {
            toml.push_str(&format!("label = \"{l}\"\n"));
        }
        toml.push_str(&format!(
            "run = ['C:/dev/{name}/bin/{name}.exe', 'serve']\nhosted = true\n\
             address = \"http://127.0.0.1:{port}/\"\n"
        ));
    }
    Module::parse(&toml, &Default::default()).expect("manifest parses")
}

/// A page of the app's own: `lines` labels, so a long page shows whether the strip pushes it.
fn own_page(name: &str, lines: usize) -> serde_json::Value {
    let mut children =
        vec![json!({"type": "label", "id": "l", "props": {"text": format!("{name}'s own page.")}})];
    for i in 1..lines {
        children.push(json!({"type": "label", "id": format!("l{i}"),
            "props": {"text": format!("Line {i} of {name}'s own page.")}}));
    }
    json!({"type": "column", "id": "root", "children": children})
}

/// The apps of a scene: hello (with `entries`) and Other.
struct Scene {
    entries: Vec<(&'static str, Option<&'static str>, u16)>,
    page_lines: usize,
    hello_state: &'static str,
}

impl Default for Scene {
    fn default() -> Self {
        Scene {
            entries: vec![("web", Some("Web page"), 43001)],
            page_lines: 1,
            hello_state: "running",
        }
    }
}

fn hub_of(
    dir: &std::path::Path,
    fake: &FakeHost,
    s: &Scene,
    facts: &[(&str, serde_json::Value)],
) -> Hub {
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
    });
    let mut hub = Hub::new(shared, Vec::new(), None, None);
    let apps = [(APP, "hello", "main"), (OTHER, "Other", "other")];
    for (id, name, panel) in apps {
        let lines = if id == APP { s.page_lines } else { 1 };
        let params = serde_json::from_value(json!({"instance": "i1", "panels": [
            {"id": panel, "slot": "page", "title": name, "icon": "x", "tree": own_page(name, lines)}]}))
        .unwrap();
        hub.panels.register(id, id, None, &params);
        let m = if id == APP {
            hosted(id, name, &s.entries)
        } else {
            hosted(id, name, &[])
        };
        hub.panels.set_manifest(m);
        let state = if id == APP { s.hello_state } else { "running" };
        hub.panels
            .set_fact(&format!("module.{id}.state"), json!(state));
    }
    for (k, v) in facts {
        hub.panels.set_fact(k, v.clone());
    }
    hub.host = Some(Box::new(fake.clone()));
    hub.tabs = Tabs::default();
    hub.open(TabId::panel(APP, "main"));
    hub
}

fn web(f: serde_json::Value) -> (&'static str, serde_json::Value) {
    ("module.vulpes.hello.launch.web", f)
}

/// The four pictures of a scene (100% and 150%, dark and light) of `size` points; `events[k]`
/// goes to frame `k`. False when there is no system font.
fn pictures(
    name: &str,
    size: (u32, u32),
    events: &[Vec<Event>],
    mut draw: impl FnMut(&egui::Context, bool),
) -> bool {
    if !all() {
        return true;
    }
    for (ppp, percent) in [(1.0, 100), (1.5, 150)] {
        for (theme, dark, tag) in [
            (ThemeChoice::Dark, true, "dark"),
            (ThemeChoice::Light, false, "light"),
        ] {
            let mut ev = events.to_vec();
            ev.resize(ev.len().max(16), Vec::new());
            let (w, h) = (scaled(size.0, ppp), scaled(size.1, ppp));
            let Some(rgba) = rasterise_scaled(theme, ppp, (w, h), ev, |c| draw(c, dark)) else {
                eprintln!("no system font; render test skipped");
                return false;
            };
            save_png(&format!("{PREFIX}-{name}-{percent}-{tag}.png"), w, h, rgba);
        }
    }
    true
}

/// The hub's frame in a window of `size`.
fn hub_pictures(name: &str, size: (u32, u32), hub: &mut Hub) -> bool {
    pictures(name, size, &[], |c, _| hub.frame(c))
}

/// What a screen reader is told of the scene: the strip, its rows, buttons, switches, live
/// lines and the ribbon's tabs.
fn names(out: &egui::FullOutput) -> Vec<String> {
    let keep = [
        Role::Region,
        Role::Group,
        Role::Splitter,
        Role::Tab,
        Role::Button,
        Role::CheckBox,
        Role::Status,
    ];
    let mut v: Vec<String> = nodes(out)
        .into_iter()
        .filter(|(r, _)| keep.contains(r))
        .map(|(r, l)| format!("{r:?}: {l}"))
        .collect();
    v.dedup();
    v
}

#[derive(Default)]
struct Names(Vec<String>);

impl Names {
    fn add(&mut self, scene: &str, out: &egui::FullOutput) {
        self.0.push(format!("## {scene}"));
        self.0
            .extend(names(out).into_iter().map(|n| format!("- {n}")));
        self.0.push(String::new());
    }

    fn save(&self) {
        if let Some(dir) = std::env::var_os("HIDEOUT_REVIEW_DIR") {
            let path = std::path::PathBuf::from(dir).join(format!("{PREFIX}-names.txt"));
            std::fs::write(path, self.0.join("\n")).unwrap();
        }
    }
}

/// A frame at `w` points wide, for the words and names it draws.
fn seen(ctx: &egui::Context, hub: &mut Hub, w: f32) -> egui::FullOutput {
    frames(ctx, hub, w, vec![])
}

fn has(out: &egui::FullOutput, text: &str) -> bool {
    drawn(out).iter().any(|t| t == text)
}

/// The log: 300 lines, one of 400 characters, a right-to-left line and one with a bidi override.
fn long_log() -> Vec<String> {
    let mut log: Vec<String> = (1..=297)
        .map(|i| {
            format!(
                "[14:02:{:02}] GET /page/{i} 200 ({} bytes)",
                i % 60,
                1000 + i
            )
        })
        .collect();
    log.insert(120, format!("[14:03:00] warning: {}", "x".repeat(380)));
    log.push("[14:07:12] \u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{5e2}\u{5d5}\u{5dc}\u{5dd} - \u{645}\u{631}\u{62d}\u{628}\u{627} \u{628}\u{627}\u{644}\u{639}\u{627}\u{644}\u{645}".into());
    log.push("[14:07:13] file evil\u{202E}txt.exe served".into());
    log.push("[14:07:14] Serving http://127.0.0.1:43001/".into());
    log
}

/// Every host strip scene: each row state, refusal and switch state, the log box, two programs,
/// the stage line, the crash bar, at 1280x800 and the narrow ones at 400x800.
#[test]
fn renders_the_host_strip_for_review() {
    let ctx = ctx();
    let mut said = Names::default();
    let running = |by: &str| fact("running", "14:02", None, by);
    let mut bad = Vec::new();

    // (scene, the fake, the scene, facts, words that must be drawn)
    type Setup = fn(&mut FakeHost);
    let none: Setup = |_| {};
    let rows: Vec<(&str, Setup, Option<serde_json::Value>, &str)> = vec![
        ("row-never", none, None, "Stopped"),
        ("row-never-log", |f| f.has_log = true, None, "Stopped"),
        (
            "row-starting",
            none,
            Some(fact("starting", "14:02", None, "you")),
            "Starting\u{2026}",
        ),
        (
            "row-running",
            none,
            Some(running("you")),
            "Running since 14:02",
        ),
        (
            "row-stopped-exit0",
            none,
            Some(fact("stopped", "14:10", Some(0), "you")),
            "Stopped at 14:10",
        ),
        (
            "row-stopped-exit1",
            |f| f.has_log = true,
            Some(fact("stopped", "14:10", Some(1), "you")),
            "Stopped at 14:10 \u{b7} exit code 1. Show the log to see why, then press Start.",
        ),
        (
            "row-stopped-by-stop",
            none,
            Some(fact("stopped", "14:10", None, "you")),
            "Stopped at 14:10",
        ),
    ];
    for (scene, setup, f, want) in rows {
        let dir = temp_dir(&format!("png-{scene}"));
        let mut fake = FakeHost::new();
        setup(&mut fake);
        let facts: Vec<_> = f.into_iter().map(web).collect();
        let mut hub = hub_of(&dir, &fake, &Scene::default(), &facts);
        let out = seen(&ctx, &mut hub, 1280.0);
        if !has(&out, want) {
            bad.push(format!("{scene}: {want:?} not in {:?}", drawn(&out)));
        }
        said.add(scene, &out);
        if !hub_pictures(scene, WIDE, &mut hub) {
            return;
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Stopped because hello is off.
    {
        let dir = temp_dir("png-off");
        let fake = FakeHost::new();
        let s = Scene {
            hello_state: "off",
            ..Scene::default()
        };
        let mut hub = hub_of(
            &dir,
            &fake,
            &s,
            &[web(fact("stopped", "14:10", None, "you"))],
        );
        let out = seen(&ctx, &mut hub, 1280.0);
        if !has(&out, &host::stopped_off("hello")) {
            bad.push(format!("row-off: {:?}", drawn(&out)));
        }
        said.add("row-off", &out);
        if !hub_pictures("row-off", WIDE, &mut hub) {
            return;
        }
    }

    // Refusals of a press, and of a start no press made (Start with Hideout when Hideout
    // started, held by safe mode).
    use hideout_supervisor::words as sw;
    let refusals: Vec<(&str, String)> = vec![
        (
            "refused-off",
            "The app is off. Turn it on, then try again.".into(),
        ),
        ("refused-safe-mode", sw::HOST_SAFE_MODE.into()),
        ("refused-new-build", sw::host_new_build("hello")),
        (
            "refused-held",
            "Windows won't let it run on its own. Start it yourself.".into(),
        ),
        ("refused-failed", "It didn't start. Try again.".into()),
        ("refused-lab", sw::HOST_LAB.into()),
    ];
    for (scene, line) in refusals {
        let dir = temp_dir(&format!("png-{scene}"));
        let mut fake = FakeHost::new();
        fake.notes.rows.insert(
            "web".into(),
            Note {
                text: line.clone(),
                error: true,
            },
        );
        let mut hub = hub_of(&dir, &fake, &Scene::default(), &[]);
        let out = seen(&ctx, &mut hub, 1280.0);
        if !has(&out, &line) {
            bad.push(format!("{scene}: {line:?} not in {:?}", drawn(&out)));
        }
        said.add(scene, &out);
        if !hub_pictures(scene, WIDE, &mut hub) {
            return;
        }
    }
    // Start with Hideout: off (default), Saving…, busy, failed.
    let switches: Vec<(&str, Setup)> = vec![
        ("switch-off", none),
        ("switch-saving", |f| {
            f.notes.saving.insert("web".into());
        }),
        ("switch-busy", |f| {
            f.notes.rows.insert(
                "web".into(),
                Note {
                    text: host::START_WITH_BUSY.into(),
                    error: true,
                },
            );
        }),
        ("switch-failed", |f| {
            f.notes.rows.insert(
                "web".into(),
                Note {
                    text: host::FAILED.into(),
                    error: true,
                },
            );
        }),
    ];
    for (scene, setup) in switches {
        let dir = temp_dir(&format!("png-{scene}"));
        let mut fake = FakeHost::new();
        setup(&mut fake);
        let mut hub = hub_of(&dir, &fake, &Scene::default(), &[]);
        let out = seen(&ctx, &mut hub, 1280.0);
        if !has(&out, host::START_WITH_LINE) {
            bad.push(format!("{scene}: no switch line {:?}", drawn(&out)));
        }
        said.add(scene, &out);
        if !hub_pictures(scene, WIDE, &mut hub) {
            return;
        }
    }

    // The log box: 300 lines with a long and a right-to-left line, following the end, over a
    // long page; empty; Copied. after its Copy.
    for (scene, size) in [("log-open", WIDE), ("log-open-400", SMALL)] {
        let dir = temp_dir(&format!("png-{scene}"));
        let mut fake = FakeHost::new();
        fake.log = long_log();
        fake.has_log = true;
        let s = Scene {
            page_lines: 60,
            ..Scene::default()
        };
        let mut hub = hub_of(&dir, &fake, &s, &[web(running("you"))]);
        let _ = click(&ctx, &mut hub, "Show log");
        let out = seen(&ctx, &mut hub, size.0 as f32);
        if !drawn(&out)
            .iter()
            .any(|t| t.contains("evil") && !t.contains('\u{202E}'))
        {
            bad.push(format!("{scene}: the log's last lines not drawn plain"));
        }
        said.add(scene, &out);
        if !hub_pictures(scene, size, &mut hub) {
            return;
        }
    }
    {
        let dir = temp_dir("png-log-empty");
        let mut fake = FakeHost::new();
        fake.has_log = true;
        let mut hub = hub_of(&dir, &fake, &Scene::default(), &[web(running("you"))]);
        let _ = click(&ctx, &mut hub, "Show log");
        let out = seen(&ctx, &mut hub, 1280.0);
        if !has(&out, host::LOG_EMPTY) {
            bad.push(format!("log-empty: {:?}", drawn(&out)));
        }
        said.add("log-empty", &out);
        if !hub_pictures("log-empty", WIDE, &mut hub) {
            return;
        }
    }
    {
        // Stopped with an exit code: no address, so the only Copy is the log's.
        let dir = temp_dir("png-log-copied");
        let mut fake = FakeHost::new();
        fake.log = long_log();
        fake.has_log = true;
        let mut hub = hub_of(
            &dir,
            &fake,
            &Scene::default(),
            &[web(fact("stopped", "14:10", Some(1), "you"))],
        );
        let _ = click(&ctx, &mut hub, "Show log");
        let _ = click(&ctx, &mut hub, "Copy");
        let out = seen(&ctx, &mut hub, 1280.0);
        if !has(&out, host::COPIED) {
            bad.push(format!("log-copied: {:?}", drawn(&out)));
        }
        said.add("log-copied", &out);
        if !hub_pictures("log-copied", WIDE, &mut hub) {
            return;
        }
    }
    {
        let dir = temp_dir("png-address-copied");
        let fake = FakeHost::new();
        let mut hub = hub_of(&dir, &fake, &Scene::default(), &[web(running("you"))]);
        let _ = click(&ctx, &mut hub, "Copy");
        let out = seen(&ctx, &mut hub, 1280.0);
        said.add("address-copied", &out);
        if !hub_pictures("address-copied", WIDE, &mut hub) {
            return;
        }
    }

    // Two programs on one app, one with no label ("Program"); and the narrow window.
    for (scene, size) in [
        ("two-programs", WIDE),
        ("two-programs-400", SMALL),
        ("running-400", SMALL),
    ] {
        let dir = temp_dir(&format!("png-{scene}"));
        let fake = FakeHost::new();
        let mut s = Scene::default();
        if scene.starts_with("two") {
            s.entries.push(("api", None, 43002));
        }
        let mut facts = vec![web(running("you"))];
        facts.push((
            "module.vulpes.hello.launch.api",
            fact("stopped", "14:10", Some(1), "you"),
        ));
        let mut hub = hub_of(&dir, &fake, &s, &facts);
        let out = seen(&ctx, &mut hub, size.0 as f32);
        if scene.starts_with("two") && !has(&out, host::PROGRAM) {
            bad.push(format!("{scene}: no Program row {:?}", drawn(&out)));
        }
        for want in ["Stop", "Show log"] {
            let r = text_rect(&out, want);
            if !r.is_some_and(|r| r.right() <= size.0 as f32) {
                bad.push(format!("{scene}: {want} at {r:?}"));
            }
        }
        if let Some(r) = text_rect(&out, "http://127.0.0.1:43001/") {
            if r.right() > size.0 as f32 {
                bad.push(format!("{scene}: the address at {r:?}"));
            }
        }
        said.add(scene, &out);
        if !hub_pictures(scene, size, &mut hub) {
            return;
        }
    }

    // The crash bar with the strip (follow-up 9: which one reads first).
    for (scene, size) in [("crash-bar", WIDE), ("crash-bar-400", SMALL)] {
        let dir = temp_dir(&format!("png-{scene}"));
        let mut fake = FakeHost::new();
        fake.has_log = true;
        let s = Scene {
            hello_state: "restarting",
            ..Scene::default()
        };
        let mut hub = hub_of(
            &dir,
            &fake,
            &s,
            &[
                web(fact("stopped", "14:10", Some(101), "you")),
                (
                    "module.vulpes.hello.restart",
                    json!({"delay_s": 5, "crash": 1, "of": 5}),
                ),
            ],
        );
        hub.panels.set_restart_since(
            APP,
            std::time::Instant::now() + std::time::Duration::from_secs(3600),
        );
        let out = seen(&ctx, &mut hub, size.0 as f32);
        if !drawn(&out)
            .iter()
            .any(|t| t.contains("stopped unexpectedly"))
        {
            bad.push(format!("{scene}: no crash bar {:?}", drawn(&out)));
        }
        said.add(scene, &out);
        if !hub_pictures(scene, size, &mut hub) {
            return;
        }
    }

    said.save();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

fn app(id: &str, name: &str, enabled: bool, dev: bool) -> Installed {
    Installed {
        id: id.into(),
        name: name.into(),
        version: "0.1.0".into(),
        enabled,
        adopted: dev,
        dev,
        dev_folder: dev.then(|| format!("C:\\Users\\fox\\dev\\{name}")),
    }
}

fn running_fact(k: &str) -> Option<serde_json::Value> {
    k.ends_with(".state").then(|| json!("running"))
}

fn apps_draw(c: &egui::Context, dark: bool, rows: &[Row]) {
    let t = crate::theme::tokens(dark);
    egui::CentralPanel::default().show(c, |ui| {
        let top = Top {
            can_remove: true,
            ..Top::default()
        };
        let _ = page_ui_with(ui, &t, rows, top);
    });
}

/// The Apps rows: "On · Web page running" and Update in Hideout's dev-row lines (PR 1737).
#[test]
fn renders_the_apps_rows_for_review() {
    let ctx = ctx();
    let mut said = Names::default();
    let other = row(&app(OTHER, "Other", true, false), &running_fact, None);
    let hello_running = || {
        let mut r = row(&app(APP, "hello", true, true), &running_fact, None);
        host_words(&mut r, &["Web page".into()]);
        r
    };
    let changed = |enabled: bool| {
        let fact = |k: &str| {
            k.ends_with(".state")
                .then(|| json!(if enabled { "running" } else { "off" }))
        };
        let mut r = row_changed(&app(APP, "hello", enabled, true), &[], &fact, None, true);
        app_file_changed_words(&mut r, None);
        r
    };
    let unreadable = |line: &str| {
        let mut r = row(&app(APP, "hello", true, true), &running_fact, None);
        app_file_unreadable_words(&mut r, line);
        r
    };
    // The words of `hideout::discover::words` (PR 1737), as the Apps page puts them under a row.
    let folder = "C:\\Users\\fox\\dev\\hello";
    let scenes: Vec<(&str, Vec<Row>)> = vec![
        ("apps-running", vec![hello_running(), other.clone()]),
        ("apps-dev-changed-on", vec![changed(true), other.clone()]),
        ("apps-dev-changed-off", vec![changed(false), other.clone()]),
        (
            "apps-dev-unreadable",
            vec![
                unreadable(&format!(
                    "Its app file in {folder} can't be read: line 4: expected a value. Fix it, then press Build."
                )),
                other.clone(),
            ],
        ),
        (
            "apps-dev-unusable",
            vec![
                unreadable(&format!(
                    "Its app file in {folder} can't be used: its address must be on this PC. Fix it, then press Build."
                )),
                other.clone(),
            ],
        ),
        (
            "apps-dev-no-program",
            vec![
                unreadable(&format!(
                    "Its app file in {folder} names a program that isn't there. Press Build, then press Update in Hideout."
                )),
                other.clone(),
            ],
        ),
        (
            "apps-dev-needs-newer",
            vec![
                unreadable("Its app file needs a newer Hideout. Update Hideout, then press Update in Hideout."),
                other.clone(),
            ],
        ),
    ];
    let mut bad = Vec::new();
    for (scene, rows) in &scenes {
        for (size, tag) in [(WIDE, ""), (SMALL, "-400")] {
            let name = format!("{scene}{tag}");
            let out = ctx.run(input(size.0 as f32, vec![]), |c| apps_draw(c, true, rows));
            let out2 = ctx.run(input(size.0 as f32, vec![]), |c| apps_draw(c, true, rows));
            let _ = out;
            if let Some(note) = rows[0].check_note.as_deref() {
                if !drawn(&out2).iter().any(|t| t == note) {
                    bad.push(format!("{name}: {note:?} not drawn whole"));
                }
            }
            said.add(&name, &out2);
            if !pictures(&name, size, &[], |c, dark| apps_draw(c, dark, rows)) {
                return;
            }
        }
    }
    if let Some(dir) = std::env::var_os("HIDEOUT_REVIEW_DIR") {
        let path = std::path::PathBuf::from(dir).join(format!("{PREFIX}-apps-names.txt"));
        std::fs::write(path, said.0.join("\n")).unwrap();
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
