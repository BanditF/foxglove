// SPDX-License-Identifier: MIT
//! The plugin loop (#1699) as Thicket sends it (`hideout-panels/tests/vectors/workbench-plugins.json`,
//! see its `SOURCE.md`): the Workbench page's Plugin projects section, Build and Run tests in the
//! Terminal pane and Settings > Developer, through the real frame code, window-free. The review
//! pictures are `ux-workbench7-proposed-*.png`, 1280x800 points at 100% and 150% in both themes
//! (all of them with `HIDEOUT_REVIEW_DIR` set). Nothing is built or run.

use super::terminal::{shown_in, LONG, NARROW, ONE_360, SPLIT_360, TALL, WIDE};
use super::*;
use egui::accesskit::{Action, ActionRequest, Role};
use hideout_contract::messages::UiPatch;

/// A window whose page, one pane at a time with the list away, is under 360 points.
const SMALLEST: (u32, u32) = (400, 800);

fn vectors() -> Value {
    let plugins: Value = serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-plugins.json"
    ))
    .unwrap();
    let mut v = vector();
    for part in ["plugin_pages", "plugin_lists", "pages", "lists"] {
        v[part] = plugins[part].clone();
    }
    v
}

fn names(part: &str) -> Vec<String> {
    vectors()[part]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

/// A hub of `size` with the Workbench page on screen, its own content the captured `name`.
fn section(tag: &str, name: &str, size: (u32, u32)) -> Bench {
    let mut v = vectors();
    v["own_page"] = v["plugin_pages"][name].clone();
    let list = v["plugin_lists"][name].clone();
    let mut b = Bench::with(temp_dir(&format!("wbl-{tag}")), v);
    b.ctx.enable_accesskit();
    b.size = size;
    b.register("own_page");
    b.list(list);
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b.frames();
    b
}

fn node<'a>(tree: &'a Value, id: &str) -> Option<&'a Value> {
    if tree["id"] == id {
        return Some(tree);
    }
    tree["children"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|c| node(c, id))
}

/// The words of every label and button under `tree`.
fn drawn_words(tree: &Value, out: &mut Vec<(String, bool)>) {
    let props = &tree["props"];
    match tree["type"].as_str().unwrap_or_default() {
        "label" => out.extend(props["text"].as_str().map(|s| (s.to_string(), false))),
        "button" => out.extend(props["label"].as_str().map(|s| (s.to_string(), true))),
        _ => {}
    }
    for child in tree["children"].as_array().into_iter().flatten() {
        drawn_words(child, out);
    }
}

impl Bench {
    /// The words of the section that are not painted whole within the window's width: cut by
    /// the area they are in, elided, or past an edge.
    fn cut(&self, name: &str) -> Vec<String> {
        let tree = &self.v["plugin_pages"][name];
        let mut words = Vec::new();
        drawn_words(node(tree, "np-section").unwrap(), &mut words);
        let wide = self.size.0 as f32 + 0.5;
        words
            .into_iter()
            .map(|(w, _)| w)
            .filter(|w| {
                !self.clips(w).into_iter().any(|(clip, at)| {
                    at.left() >= clip.left() - 1.0
                        && at.right() <= clip.right() + 1.0
                        && at.left() >= 0.0
                        && at.right() <= wide
                })
            })
            .collect()
    }

    /// The field labelled `name`.
    fn field(&self, name: &str) -> Option<(egui::accesskit::NodeId, (f64, f64, f64, f64))> {
        let update = self.out.platform_output.accesskit_update.as_ref()?;
        let named = |id: &egui::accesskit::NodeId| {
            update
                .nodes
                .iter()
                .any(|(i, n)| i == id && (n.label() == Some(name) || n.value() == Some(name)))
        };
        update
            .nodes
            .iter()
            .filter(|(_, n)| matches!(n.role(), Role::TextInput | Role::MultilineTextInput))
            .filter(|(_, n)| n.label() == Some(name) || n.labelled_by().iter().any(named))
            .find_map(|(i, n)| n.bounds().map(|r| (*i, (r.x0, r.y0, r.x1, r.y1))))
    }

    /// What has the keyboard: its role and name.
    fn focused(&self) -> String {
        let Some(update) = self.out.platform_output.accesskit_update.as_ref() else {
            return "nothing".into();
        };
        update
            .nodes
            .iter()
            .find(|(i, _)| *i == update.focus)
            .map(|(_, n)| format!("{:?} {:?}", n.role(), n.label().or(n.value())))
            .unwrap_or_else(|| "nothing".into())
    }

    fn act(&mut self, events: Vec<Event>) {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        self.out = self.ctx.run(input(w, h, events), |c| self.hub.frame(c));
        self.frames();
    }
}

const SECTIONS: usize = 20;

fn sent_tree<'a>(b: &'a Bench, name: &str) -> &'a Value {
    &b.v["plugin_pages"][name]
}

#[test]
fn thickets_plugin_sections_are_taken_and_drawn_whole() {
    let states = names("plugin_pages");
    assert_eq!(states.len(), SECTIONS, "{states:?}");
    let mut bad = Vec::new();
    for name in states {
        let b = section(&name, &name, TALL);
        let sent = &b.v["plugin_pages"][&name];
        let held = &b.hub.panels.panel(&PanelKey::new(M, PAGE)).unwrap().tree;
        let sent: hideout_contract::panel::Node = serde_json::from_value(sent.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(held).unwrap(),
            serde_json::to_value(sent).unwrap(),
            "{name}: refused"
        );
        assert!(!b.says("Needs a newer Hideout"), "{name}");
        // A closed section (Thicket closes it once an app exists) draws only its heading.
        let closed = node(sent_tree(&b, &name), "np-section").unwrap()["props"]["open"] == false;
        let cut = if closed { Vec::new() } else { b.cut(&name) };
        if !cut.is_empty() {
            bad.push(format!("{name}: {cut:?} said {:?}", b.said()));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn done_and_open_apps_are_on_screen_and_long_words_never_widen_the_page() {
    let mut bad = Vec::new();
    for (size, tag) in [
        (WIDE, "wide"),
        (NARROW, "narrow"),
        (ONE_360, "one-360"),
        (SMALLEST, "smallest"),
    ] {
        for name in ["created", "created_long_path", "created_long_name"] {
            let b = section(&format!("done-{name}-{tag}"), name, size);
            for label in ["Open Apps", "Done"] {
                let at = b.bounds(label);
                println!("{name} {tag}: {label} {at:?}");
                let across = at.is_some_and(|r| r.0 >= 0.0 && r.2 <= f64::from(size.0));
                if !across || (size == WIDE && !b.in_area(label)) {
                    bad.push(format!("{name} {tag}: {label} {at:?}"));
                }
            }
        }
        for name in ["form_long_path", "form", "form_no_rust", "refused_write"] {
            let b = section(&format!("form-{name}-{tag}"), name, size);
            let choose = b.bounds("Choose folder\u{2026}");
            let field = b.field("Name").map(|f| f.1);
            let create = b.bounds("Create");
            println!("{name} {tag}: Name {field:?} Create {create:?} Choose {choose:?}");
            if !choose.is_some_and(|r| r.0 >= 0.0 && r.2 <= f64::from(size.0)) {
                bad.push(format!("{name} {tag}: Choose folder {choose:?}"));
            }
            match (field, create) {
                (Some(f), Some(c)) => {
                    let beside = c.1 < f.3 && c.3 > f.1 && c.0 >= f.2;
                    let below = c.1 >= f.3;
                    let inside = f.0 >= 0.0 && c.0 >= 0.0 && f.2.max(c.2) <= f64::from(size.0);
                    if !(inside && (beside || below) && f.2 - f.0 >= 120.0) {
                        bad.push(format!("{name} {tag}: Name {f:?} Create {c:?}"));
                    }
                }
                other => bad.push(format!("{name} {tag}: {other:?}")),
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// F4 of the T15 review: where the keyboard is after Create, when the field is gone.
#[test]
fn where_the_keyboard_is_after_create() {
    let mut b = section("focus", "form", WIDE);
    let (target, _) = b.field("Name").expect("a Name field");
    b.act(vec![Event::AccessKitActionRequest(ActionRequest {
        action: Action::Focus,
        target,
        data: None,
    })]);
    b.act(vec![Event::Text("hello".into())]);
    let _ = b.router.take();
    b.click("Create");
    for o in b.router.take() {
        if let Outbound::Event(e) = o {
            b.router.push(Inbound::EventResult {
                seq: e.seq,
                result: Ok(()),
            });
        }
    }
    let old = node(&b.v["plugin_pages"]["form"], "np-section").unwrap()["children"].clone();
    let new = node(&b.v["plugin_pages"]["created"], "np-section").unwrap()["children"].clone();
    let mut ops: Vec<Value> = old
        .as_array()
        .unwrap()
        .iter()
        .map(|n| json!({"op": "remove", "node": n["id"]}))
        .collect();
    ops.extend(
        new.as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(i, n)| json!({"op": "insert", "node": "np-section", "index": i, "tree": n})),
    );
    let patch: UiPatch = serde_json::from_value(json!({"panel": PAGE, "ops": ops})).unwrap();
    b.router.push(Inbound::Patch {
        module: M.into(),
        patch,
    });
    for _ in 0..4 {
        b.frames();
    }
    assert!(b.says("Created hello in"), "{:?}", b.said());
    println!("after Create the keyboard is on: {}", b.focused());
}

/// A hub with the Terminal page `name` of a plugin project open, its Terminal tab chosen, and
/// Project commands opened when `commands`.
fn pane(tag: &str, name: &str, size: (u32, u32), commands: bool) -> Bench {
    let mut b = shown_in(vectors(), tag, name, size);
    b.terminal();
    if commands {
        b.click("Project commands");
        for _ in 0..10 {
            b.frames();
        }
    }
    b
}

const PANES: usize = 21;

#[test]
fn thickets_plugin_terminal_pages_show_build_and_run_tests_inside_the_window() {
    let pages = names("pages");
    assert_eq!(pages.len(), PANES, "{pages:?}");
    let mut bad = Vec::new();
    for name in pages {
        for (size, tag) in [(WIDE, "wide"), (NARROW, "narrow"), (ONE_360, "one-360")] {
            let b = pane(&format!("quick-{name}-{tag}"), &name, size, false);
            let tree = &b.v["pages"][&name]["tree"];
            for (id, label) in [("term-build", "Build"), ("term-test", "Run tests")] {
                let sent = node(tree, id).is_some();
                let said = match id {
                    "term-build" => "Build hello",
                    _ => "Run the tests of hello",
                };
                let found = b.bounds(said).or_else(|| b.bounds(label));
                if sent && !found.is_some_and(|r| r.0 >= 0.0 && r.2 <= f64::from(size.0)) {
                    bad.push(format!("{name} {tag}: {label} {found:?} {:?}", b.said()));
                }
            }
            let state = node(tree, "term-state").unwrap()["props"]["value"]
                .as_str()
                .unwrap();
            if !b.says(state) {
                bad.push(format!("{name} {tag}: {state:?} not in {:?}", b.said()));
            }
        }
        let tree = vectors()["pages"][&name]["tree"].clone();
        if node(&tree, "term-project").is_none() {
            continue;
        }
        for (size, tag) in [((1280, 4000), "wide"), ((464, 4000), "one-360")] {
            let b = pane(&format!("open-{name}-{tag}"), &name, size, true);
            for field in ["Build command", "Test command"] {
                let at = b.field(field).map(|f| f.1);
                if !at.is_some_and(|r| r.0 >= 0.0 && r.2 <= f64::from(size.0) && r.2 - r.0 >= 120.0)
                {
                    bad.push(format!("{name} {tag}: {field} {at:?} {:?}", b.said()));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The accessible name of every `choice` under `tree`: its words and what it shows.
fn choices(tree: &Value, out: &mut Vec<String>) {
    if tree["type"] == "choice" {
        let words = |k: &str| tree["props"][k].as_str().unwrap_or_default().to_string();
        out.push(format!("{}, {}", words("label"), words("value")));
    }
    for child in tree["children"].as_array().into_iter().flatten() {
        choices(child, out);
    }
}

/// The conversation's choices are one `row` and the Engines page's are labelled lines: neither may
/// reach past the window, where the box would be cut and would widen what is under it.
#[test]
fn choices_go_to_the_next_line_where_they_dont_fit() {
    let mut bad = Vec::new();
    // Beside the side pane the conversation ends where the pane's Command field begins.
    let b = pane("choices-split", "plugin_saved_test", WIDE, false);
    let side = b.field("Command").expect("a Command field").1 .0;
    let mut names = Vec::new();
    choices(&b.v["pages"]["plugin_saved_test"]["tree"], &mut names);
    assert!(names.len() >= 4, "{names:?}");
    for name in &names {
        let at = b.bounds(name);
        println!("split: {name} {at:?}, the side pane's field at {side}");
        if !at.is_some_and(|r| r.0 >= 0.0 && r.2 <= side) {
            bad.push(format!("split: {name} {at:?}"));
        }
    }
    // The Engines section under Plugin projects, in a narrow window.
    for (size, tag) in [(ONE_360, "one-360"), (SMALLEST, "smallest")] {
        let b = section(&format!("choices-{tag}"), "form", (size.0, 4000));
        let mut names = Vec::new();
        choices(&b.v["plugin_pages"]["form"], &mut names);
        let mut seen = 0;
        for name in &names {
            let Some(at) = b.bounds(name) else { continue };
            seen += 1;
            println!("{tag}: {name} {at:?}");
            if at.0 < 0.0 || at.2 > f64::from(size.0) {
                bad.push(format!("{tag}: {name} {at:?}"));
            }
        }
        assert!(seen > 0, "{names:?}");
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The pictures of `b`, a wheel turned to the end at `wheel` first.
fn picture(name: &str, b: &mut Bench, wheel: Option<(f32, f32)>) -> bool {
    picture_as("ux-workbench7-proposed", name, b, wheel)
}

/// [`picture`] with the files' first part.
fn picture_as(prefix: &str, name: &str, b: &mut Bench, wheel: Option<(f32, f32)>) -> bool {
    for (ppp, percent) in [(1.0, 100), (1.5, 150)] {
        for (theme, tag) in [(ThemeChoice::Dark, "dark"), (ThemeChoice::Light, "light")] {
            let mut settled = vec![Vec::new(); 8];
            if let Some((x, y)) = wheel {
                settled.push(vec![
                    Event::PointerMoved(egui::pos2(x, y)),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, -100_000.0),
                        modifiers: Default::default(),
                    },
                ]);
            }
            settled.resize(60, Vec::new());
            let size = b.size;
            let (w, h) = (scaled(size.0, ppp), scaled(size.1, ppp));
            let draw = |c: &egui::Context| b.hub.frame(c);
            let Some(rgba) = rasterise_scaled(theme, ppp, (w, h), settled, draw) else {
                eprintln!("no system font; render test skipped");
                return false;
            };
            save_png(&format!("{prefix}-{name}-{percent}-{tag}.png"), w, h, rgba);
        }
    }
    true
}

/// Every scene is built; all are drawn only with `HIDEOUT_REVIEW_DIR` set.
#[test]
fn renders_the_plugin_loop_for_review() {
    let all = std::env::var_os("HIDEOUT_REVIEW_DIR").is_some();
    let drawn = |name: &str| all || ["wb-created-long-name", "term-commands-long"].contains(&name);

    // The Workbench page's section.
    let mut sections: Vec<(String, String, (u32, u32))> = names("plugin_pages")
        .into_iter()
        .map(|n| (format!("wb-{}", n.replace('_', "-")), n, WIDE))
        .collect();
    for name in ["form", "form_long_path", "created_long_name"] {
        for (size, tag) in [
            (NARROW, "narrow"),
            (ONE_360, "pane360"),
            ((400, 1000), "smallest"),
        ] {
            let scene = format!("wb-{}-{tag}", name.replace('_', "-"));
            sections.push((scene, name.to_string(), size));
        }
    }
    for (scene, name, size) in sections {
        let mut b = section(&format!("png-{scene}"), &name, size);
        if drawn(&scene) && !picture(&scene, &mut b, None) {
            return;
        }
    }

    // The Terminal pane.
    let mut panes: Vec<(String, &str, (u32, u32), bool)> = Vec::new();
    for (scene, page) in [
        ("none-saved", "plugin_none_saved"),
        ("build-only", "plugin_saved_build"),
        ("buttons", "plugin_saved_test"),
        ("building", "plugin_building"),
        ("built", "plugin_built"),
        ("testing", "plugin_testing"),
        ("tests-passed", "plugin_tests_passed"),
        ("build-failed", "plugin_build_failed"),
        ("tests-failed", "plugin_tests_failed"),
        ("busy", "plugin_busy"),
        ("stopped", "plugin_build_stopped"),
        ("limit", "plugin_build_limit"),
        ("thicket-ended", "plugin_thicket_ended"),
        ("no-powershell", "plugin_no_powershell"),
        ("folder-gone", "plugin_folder_gone"),
        ("hub111-buttons", "hub111_plugin_saved"),
    ] {
        panes.push((format!("term-{scene}"), page, WIDE, false));
    }
    for (scene, page) in [
        ("commands-empty", "plugin_none_saved"),
        ("commands-saved", "plugin_saved_test"),
        ("commands-saved-build", "plugin_saved_build"),
        ("commands-too-long", "plugin_save_too_long"),
        ("commands-unusable", "plugin_save_unusable"),
        ("commands-cleared", "plugin_cleared"),
        ("commands-long", "plugin_long_command"),
        ("hub111-commands-empty", "hub111_plugin_none_saved"),
        ("hub111-commands-saved", "hub111_plugin_saved"),
    ] {
        panes.push((format!("term-{scene}"), page, WIDE, true));
        panes.push((format!("term-{scene}-whole"), page, LONG, true));
    }
    for (scene, page, commands) in [
        ("buttons", "plugin_saved_test", false),
        ("build-failed", "plugin_build_failed", false),
        ("commands-long", "plugin_long_command", true),
        ("commands-empty", "plugin_none_saved", true),
    ] {
        panes.push((format!("term-narrow-{scene}"), page, NARROW, commands));
        panes.push((format!("term-pane360-{scene}"), page, ONE_360, commands));
    }
    panes.push((
        "term-split360-buttons".into(),
        "plugin_saved_test",
        SPLIT_360,
        false,
    ));
    for (scene, page, size, commands) in panes {
        let mut b = pane(&format!("png-{scene}"), page, size, commands);
        // Project commands is the last thing in the pane: a window that can't hold it all is
        // drawn at the pane's end.
        let end = (commands && size != LONG).then_some((size.0 as f32 - 100.0, 400.0));
        if drawn(&scene) && !picture(&scene, &mut b, end) {
            return;
        }
    }

    // Settings > Developer.
    use crate::dev_settings::Saving;
    for (scene, case, saving) in [
        ("dev-off-no-folders", "off", None),
        ("dev-off-folders", "off-listed", None),
        ("dev-on-folder-app", "ok", None),
        ("dev-turned-on", "turned-on", None),
        ("dev-turned-off", "turned-off", None),
        ("dev-saving", "off", Some(Saving::Folders)),
        ("dev-busy", "busy", None),
        ("dev-lab-env", "from-env", None),
    ] {
        if !all {
            break;
        }
        let mut view = dev_view(case);
        view.saving = saving;
        for (ppp, percent) in [(1.0, 100), (1.5, 150)] {
            for (theme, dark, tag) in [
                (ThemeChoice::Dark, true, "dark"),
                (ThemeChoice::Light, false, "light"),
            ] {
                let (w, h) = (scaled(WIDE.0, ppp), scaled(WIDE.1, ppp));
                let draw = |c: &egui::Context| {
                    draw_settings_with_dev(c, dark, &view);
                };
                let Some(rgba) = rasterise_scaled(theme, ppp, (w, h), Vec::new(), draw) else {
                    eprintln!("no system font; render test skipped");
                    return;
                };
                save_png(
                    &format!("ux-workbench7-proposed-{scene}-{percent}-{tag}.png"),
                    w,
                    h,
                    rgba,
                );
            }
        }
    }
}

/// Slice 8 (#1700, F17): the Workbench page's Apps you make section and the New app card with
/// Thicket's T16 words (`ux-workbench8-proposed-wb-*.png`): open and closed, the card on hub
/// 1.14 (six steps) and 1.13 (seven, with the update line), and the step 6 line at 400 points;
/// and the Terminal pane's changed words (`ux-workbench8-proposed-term-*.png`). Drawn with
/// `HIDEOUT_REVIEW_DIR` set; the words and the place of Done are checked on every run.
#[test]
fn renders_the_slice8_workbench_for_review() {
    let all = std::env::var_os("HIDEOUT_REVIEW_DIR").is_some();
    let prefix = "ux-workbench8-proposed";
    let mut bad = Vec::new();
    for (scene, name, size) in [
        ("wb-form", "form", WIDE),
        ("wb-closed", "after_done", WIDE),
        ("wb-created", "created", WIDE),
        ("wb-created-hub113", "hub113_created", WIDE),
        ("wb-created-second", "created_second", WIDE),
        ("wb-created-hub111", "hub111_created", WIDE),
        ("wb-created-long-name", "created_long_name", WIDE),
        ("wb-form-400", "form", (400, 800)),
        ("wb-closed-400", "after_done", (400, 800)),
        ("wb-created-400", "created", (400, 800)),
        ("wb-created-hub113-400", "hub113_created", (400, 800)),
        ("wb-created-long-name-400", "created_long_name", (400, 800)),
    ] {
        // Nothing cut or past the window's sides, in a window tall enough for all of it.
        if name != "after_done" {
            let tall = section(&format!("cut8-{scene}"), name, (size.0, 4000));
            let cut = tall.cut(name);
            if !cut.is_empty() {
                bad.push(format!("{scene}: cut {cut:?}"));
            }
        }
        let mut b = section(&format!("png8-{scene}"), name, size);
        let tree = &b.v["plugin_pages"][name];
        if node(tree, "np-step-web").is_some() && size == WIDE && !b.in_area("Done") {
            bad.push(format!("{scene}: Done off screen"));
        }
        if all && !picture_as(prefix, scene, &mut b, None) {
            return;
        }
    }
    for (scene, page, size, commands) in [
        ("term-commands-empty", "plugin_none_saved", WIDE, true),
        ("term-commands-too-long", "plugin_save_too_long", WIDE, true),
        (
            "term-hub111-commands-empty",
            "hub111_plugin_none_saved",
            WIDE,
            true,
        ),
        (
            "term-commands-empty-400",
            "plugin_none_saved",
            (400, 800),
            true,
        ),
    ] {
        let mut b = pane(&format!("png8-{scene}"), page, size, commands);
        let end = (size != LONG).then_some((size.0 as f32 - 100.0, 400.0));
        if all && !picture_as(prefix, scene, &mut b, end) {
            return;
        }
    }
    assert!(
        bad.is_empty(),
        "{}",
        bad.join(
            "
"
        )
    );
}
