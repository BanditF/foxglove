// SPDX-License-Identifier: MIT
//! The Workbench's project conversations (#1695, hub 1.11) as Thicket sends them
//! (`hideout-panels/tests/vectors/workbench-projects.json`, see its `SOURCE.md`), through the
//! real frame code with a mock feed, window-free: every page is taken and drawn, the tabs beside
//! the conversation report, and the review pictures are drawn at 100% and 150% in both themes
//! (all of them with `HIDEOUT_REVIEW_DIR` set, files `f6-*.png`).

use super::*;
use egui::accesskit::{Action, ActionRequest, Role};
use hideout_contract::messages::UiChildSet;
use hideout_panels::PanelKey;

const WIDE: (u32, u32) = (1280, 800);
/// A window whose page is under 720 points: one pane at a time.
const NARROW: (u32, u32) = (760, 600);
/// Room for a whole page, so that nothing is left out for being scrolled away.
const TALL: (u32, u32) = (1280, 6000);

/// The slice 2 vector (the Workbench page itself) with the project conversations' pages, lists
/// and reply in place of its own.
fn vectors() -> Value {
    let projects: Value = serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-projects.json"
    ))
    .unwrap();
    let mut v = vector();
    for part in ["pages", "lists", "reply"] {
        v[part] = projects[part].clone();
    }
    v
}

fn page_names() -> Vec<String> {
    vectors()["pages"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

/// A hub of `size` with the captured page `page` open and on screen.
fn shown(tag: &str, page: &str, size: (u32, u32)) -> Bench {
    let mut b = Bench::with(temp_dir(&format!("wbp-{tag}")), vectors());
    b.size = size;
    b.register("own_page");
    let list = if page.starts_with("long") {
        "long"
    } else {
        "waiting"
    };
    b.list(b.v["lists"][list].clone());
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b.open(page);
    b.frames();
    b
}

impl Bench {
    fn key(&self, page: &str) -> PanelKey {
        let child = words(&self.v["pages"][page], "child");
        PanelKey::new(M, format!("{PAGE}.{child}"))
    }

    /// `ui.child.set`: the open page of `from` gets the captured tree of `to`.
    fn set(&mut self, from: &str, to: &str) {
        let set = UiChildSet {
            panel: self.key(from).panel,
            title: None,
            tree: self.v["pages"][to]["tree"].clone(),
        };
        self.router.push(Inbound::ChildSet {
            module: M.into(),
            set,
        });
        self.frames();
    }

    pub(super) fn control(
        &self,
        label: &str,
    ) -> Option<(egui::accesskit::NodeId, egui::accesskit::Node)> {
        let update = self.out.platform_output.accesskit_update.as_ref()?;
        update
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label) && n.role() != Role::Label)
            .cloned()
    }

    /// Presses the control named `label`, as a screen reader would.
    pub(super) fn press(&mut self, label: &str) {
        let (target, _) = self
            .control(label)
            .unwrap_or_else(|| panic!("no control {label:?}: {:?}", self.said()));
        let request = ActionRequest {
            action: Action::Click,
            target,
            data: None,
        };
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let events = vec![Event::AccessKitActionRequest(request)];
        self.out = self.ctx.run(input(w, h, events), |c| self.hub.frame(c));
        self.frames();
    }

    /// The `(kind, node, value)` of the events sent since the last call, each accepted.
    pub(super) fn events(&mut self) -> Vec<(String, String, Value)> {
        self.frames();
        let sent: Vec<_> = self
            .router
            .take()
            .into_iter()
            .filter_map(|o| match o {
                Outbound::Event(e) => Some(e),
                _ => None,
            })
            .collect();
        let events = sent
            .into_iter()
            .map(|e| {
                self.router.push(Inbound::EventResult {
                    seq: e.seq,
                    result: Ok(()),
                });
                (e.event.kind, e.event.node, e.event.value)
            })
            .collect();
        self.frames();
        events
    }

    /// The whole of the button `label` is inside the window.
    pub(super) fn button_on_screen(&self, label: &str) -> bool {
        let Some(bounds) = self.control(label).and_then(|(_, n)| n.bounds()) else {
            return false;
        };
        bounds.x0 >= 0.0
            && bounds.y0 >= 0.0
            && bounds.x1 <= f64::from(self.size.0)
            && bounds.y1 <= f64::from(self.size.1)
    }
}

/// What a project page must put in front of the reader: as [`must_say`], and each line of a
/// `diff`. A closed section shows its title only, and `tabs` their names and the first one.
pub(super) fn must_draw(node: &Value, out: &mut Vec<String>) {
    let props = &node["props"];
    let kids = node["children"].as_array().cloned().unwrap_or_default();
    match node["type"].as_str().unwrap_or_default() {
        "label" | "text" if props["stream"].is_null() => {
            out.extend(props["text"].as_str().map(str::to_string));
        }
        "button" => out.extend(props["label"].as_str().map(str::to_string)),
        "value" => out.extend(props["value"].as_str().map(str::to_string)),
        "diff" => {
            for line in props["lines"].as_array().unwrap() {
                let text = line[1].as_str().unwrap().replace('\t', "    ");
                match line[0].as_str().unwrap() {
                    "add" => out.push(format!("added: {text}")),
                    "del" => out.push(format!("removed: {text}")),
                    "same" => out.push(format!("unchanged: {text}")),
                    _ => {}
                }
            }
        }
        "section" if props["open"] == json!(false) => {
            out.extend(props["title"].as_str().map(str::to_string));
            return;
        }
        "tabs" => {
            for child in &kids {
                out.extend(child["props"]["title"].as_str().map(str::to_string));
            }
            if let Some(first) = kids.first() {
                must_draw(first, out);
            }
            return;
        }
        _ => {}
    }
    for child in &kids {
        must_draw(child, out);
    }
}

fn has_split(tree: &Value) -> bool {
    tree["type"] == "split"
        || tree["children"]
            .as_array()
            .into_iter()
            .flatten()
            .any(has_split)
}

#[test]
fn thickets_project_pages_are_taken_and_drawn_as_sent() {
    let pages = page_names();
    assert_eq!(pages.len(), 22, "{pages:?}");
    for name in pages {
        let b = shown(&name, &name, TALL);
        let tree = b.v["pages"][&name]["tree"].clone();
        // The hub refusing a tree leaves its own words and a stand-in tree.
        let held = &b.hub.panels.panel(&b.key(&name)).unwrap().tree;
        assert_eq!(
            serde_json::to_value(held).unwrap(),
            serde_json::to_value(
                serde_json::from_value::<hideout_contract::panel::Node>(tree.clone()).unwrap()
            )
            .unwrap(),
            "{name}: refused"
        );
        assert!(!b.says("Needs a newer Hideout"), "{name}");
        let mut texts = Vec::new();
        must_draw(&tree, &mut texts);
        assert!(!texts.is_empty(), "{name}");
        let said = b.said();
        let missing: Vec<&String> = texts
            .iter()
            .filter(|t| !said.iter().any(|l| l.contains(t.as_str())))
            .collect();
        assert!(missing.is_empty(), "{name}: {missing:?} not in {said:?}");
        assert_eq!(b.says("Hide side panes"), has_split(&tree), "{name}");
    }
}

#[test]
fn thickets_project_lists_are_taken() {
    for (which, page) in [("waiting", "waiting"), ("long", "long_waiting")] {
        let b = shown(&format!("list-{which}"), page, TALL);
        for group in b.v["lists"][which]["groups"].as_array().unwrap() {
            assert!(b.says(words(group, "title")), "{which}: {:?}", b.said());
            if let Some(note) = group["note"].as_str() {
                assert!(b.says(note), "{which}: {note:?} {:?}", b.said());
            }
            for row in group["rows"].as_array().unwrap() {
                let name = format!("{}, {}", words(row, "title"), words(row, "said"));
                assert!(b.said().contains(&name), "{name:?}: {:?}", b.said());
            }
        }
    }
}

#[test]
fn the_tabs_beside_a_project_conversation_say_which_is_on_screen() {
    let tab = |v: &str| vec![("tab".to_string(), "wb-side".to_string(), json!(v))];
    // A page already on screen gets its tabs when a folder is picked: Thicket hears of them
    // without a pick.
    let mut b = shown("report", "no_project", WIDE);
    assert!(b.events().is_empty());
    b.set("no_project", "picked");
    assert_eq!(b.events(), tab("wb-changes"));
    b.press("Files");
    assert_eq!(b.events(), tab("wb-files"));
    // Thicket then sends the folder: the pick stays, and is not told twice.
    b.set("no_project", "files_root");
    assert!(b.says("README.md"), "{:?}", b.said());
    assert!(b.events().is_empty());
    b.press("Hide side panes");
    assert_eq!(b.events(), tab(""));
    assert!(!b.says("README.md"), "{:?}", b.said());
    b.press("Show side panes");
    assert_eq!(b.events(), tab("wb-files"));
}

#[test]
fn a_narrow_project_conversation_shows_one_pane_at_a_time() {
    let mut b = shown("narrow", "files_root", NARROW);
    assert!(!b.says("Hide side panes"), "{:?}", b.said());
    assert!(b.says("Open folder"), "{:?}", b.said());
    assert!(b.events().is_empty(), "the tabs were never on screen");
    // The switch names the tabs by their title.
    b.press("Side panes");
    assert!(!b.says("Open folder"), "{:?}", b.said());
    b.press("Files");
    assert!(b.says("README.md"), "{:?}", b.said());
}

#[test]
fn a_waiting_cards_buttons_are_on_screen() {
    for name in [
        "waiting",
        "waiting_long",
        "waiting_partial",
        "waiting_cant_show",
        "long_waiting",
    ] {
        for (size, tag) in [(WIDE, "wide"), (NARROW, "narrow")] {
            let mut b = shown(&format!("card-{name}-{tag}"), name, size);
            // A card the window can't hold opens at its start, its buttons further down.
            let tree = b.v["pages"][name]["tree"].clone();
            let title = card_title(&tree).unwrap_or_else(|| panic!("{name}: no card"));
            let at = b.words_at(&title).unwrap_or_else(|| panic!("{name} {tag}"));
            assert!(b.painted(&title), "{name} {tag}: the start, {at:?}");
            let whole = b.in_area("Deny");
            println!("{name} {tag}: whole {whole}");
            match name {
                "waiting" if tag == "wide" => assert!(whole),
                "waiting_cant_show" => assert!(whole, "{tag}"),
                "waiting_long" | "waiting_partial" => assert!(!whole, "{name} {tag}"),
                _ => {}
            }
            if !whole {
                assert!(!b.in_area("Allow"), "{name} {tag}");
                b.scroll_down((at.0 as f32 + 5.0, at.3 as f32 + 40.0));
            }
            assert!(b.in_area("Deny"), "{name} {tag}: {:?}", b.said());
            assert_eq!(
                b.in_area("Allow"),
                name != "waiting_cant_show",
                "{name} {tag}"
            );
        }
    }
}

/// The first words of the card that waits: a `column` whose title starts "Claude wants".
fn card_title(node: &Value) -> Option<String> {
    let text = node["props"]["text"].as_str();
    if let Some(t) = text.filter(|t| node["type"] == "label" && t.starts_with("Claude wants")) {
        return Some(t.to_string());
    }
    node["children"].as_array()?.iter().find_map(card_title)
}

/// What a Hideout older than 1.11 is sent: no split and no diff.
#[test]
fn the_page_for_an_older_hideout_has_no_split() {
    let b = shown("hub110", "hub110_waiting", TALL);
    let tree = &b.v["pages"]["hub110_waiting"]["tree"];
    assert!(!has_split(tree));
    assert!(!tree.to_string().contains("\"diff\""));
}

/// Name, page, window and the presses before the picture.
type Scene = (
    &'static str,
    &'static str,
    (u32, u32),
    &'static [&'static str],
);

/// The scenes of the review pictures.
const SCENES: &[Scene] = &[
    ("no-project", "no_project", WIDE, &[]),
    ("refused", "refused", WIDE, &[]),
    ("picked", "picked", WIDE, &[]),
    ("card-waiting", "waiting", WIDE, &[]),
    ("card-answered", "answered", WIDE, &[]),
    ("card-long", "waiting_long", WIDE, &[]),
    ("card-partial", "waiting_partial", WIDE, &[]),
    ("card-cant-show", "waiting_cant_show", WIDE, &[]),
    ("card-denied", "denied", WIDE, &[]),
    ("stopped", "stopped", WIDE, &[]),
    ("changes", "changed", WIDE, &[]),
    ("changes-states", "changes_states", WIDE, &[]),
    ("changes-undo-refused", "undo_refused", WIDE, &[]),
    ("files-root", "files_root", WIDE, &["Files"]),
    ("files-folder", "files_folder", WIDE, &["Files"]),
    ("files-view", "files_view", WIDE, &["Files"]),
    ("files-not-text", "files_not_text", WIDE, &["Files"]),
    ("side-hidden", "changed", WIDE, &["Hide side panes"]),
    ("mid-card", "waiting", (1040, 700), &[]),
    ("narrow-card", "waiting", NARROW, &[]),
    ("narrow-card-long", "waiting_long", NARROW, &[]),
    ("narrow-card-partial", "waiting_partial", NARROW, &[]),
    ("narrow-card-cant-show", "waiting_cant_show", NARROW, &[]),
    ("narrow-card-answered", "answered", NARROW, &[]),
    ("narrow-changes", "changes_states", NARROW, &["Side panes"]),
    (
        "narrow-files",
        "files_root",
        NARROW,
        &["Side panes", "Files"],
    ),
    (
        "narrow-files-view",
        "files_view",
        NARROW,
        &["Side panes", "Files"],
    ),
    ("long-card", "long_waiting", WIDE, &[]),
    ("long-changes", "long_changes", WIDE, &[]),
    ("long-files", "long_files", WIDE, &["Files"]),
    ("long-view", "long_view", WIDE, &["Files"]),
    ("long-narrow-card", "long_waiting", NARROW, &[]),
    (
        "long-narrow-changes",
        "long_changes",
        NARROW,
        &["Side panes"],
    ),
    (
        "long-narrow-files",
        "long_files",
        NARROW,
        &["Side panes", "Files"],
    ),
    ("hub110-card", "hub110_waiting", WIDE, &[]),
    ("hub110-narrow-card", "hub110_waiting", NARROW, &[]),
];

/// The scenes drawn when nobody asked for the pictures: all 36 take minutes in a debug build.
const SMOKE: &[&str] = &["narrow-card-partial", "narrow-files-view"];

/// Every scene is built and pressed through; all are drawn only with `HIDEOUT_REVIEW_DIR` set.
#[test]
fn renders_the_project_workbench_for_review() {
    let all = std::env::var_os("HIDEOUT_REVIEW_DIR").is_some();
    for (name, page, size, presses) in SCENES {
        let mut b = shown(&format!("png-{name}"), page, *size);
        for label in *presses {
            b.press(label);
        }
        if (all || SMOKE.contains(name)) && !draw_for_review(&format!("f6-{name}"), &mut b) {
            return;
        }
    }
}
