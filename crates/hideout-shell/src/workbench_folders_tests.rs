// SPDX-License-Identifier: MIT
//! The Workbench page's folder toggles under the search switch (C4b) as `hideout-workbench`
//! builds them (`hideout-panels/tests/vectors/workbench-folders.json`, written by that crate's
//! `tests/long_vectors.rs`): three folders (ready, over the file limit, a whole drive), each
//! state, twelve folders, an older search program, hostile names, folders turned off. Through
//! the real frame code with a mock feed, window-free. The review pictures go to
//! `HIDEOUT_REVIEW_DIR` (files `c4b-*.png`): 100% and 150%, both themes, and a narrow window
//! of about 730 logical px.

use super::*;
use egui::accesskit::Toggled;

/// Room for a whole page, so that nothing is left out for being scrolled away.
const TALL: (u32, u32) = (1280, 4000);
/// The review pictures' window at 100% and 150%.
const REVIEW: (u32, u32) = (1100, 1500);
/// The narrow one, about 730 logical px wide.
const NARROW: (u32, u32) = (730, 2100);

fn folders() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-folders.json"
    ))
    .unwrap()
}

fn long_vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-long.json"
    ))
    .unwrap()
}

/// A hub of `size` with `page` as the Workbench's page, on screen.
fn shown(tag: &str, page: &Value, size: (u32, u32)) -> Bench {
    let mut v = long_vectors();
    v["own_page"] = page.clone();
    let mut b = Bench::with(temp_dir(&format!("wbfold-{tag}")), v);
    b.size = size;
    b.register("own_page");
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b
}

fn toggles(n: &Value, out: &mut Vec<(String, String, bool)>) {
    if n["type"] == "toggle" {
        out.push((
            n["id"].as_str().unwrap().into(),
            n["props"]["label"].as_str().unwrap().into(),
            n["props"]["value"].as_bool().unwrap(),
        ));
    }
    for c in n["children"].as_array().into_iter().flatten() {
        toggles(c, out);
    }
}

#[test]
fn the_folder_pages_are_taken_and_every_toggle_is_named_by_its_folder() {
    let v = folders();
    let pages = v["pages"].as_object().unwrap();
    assert_eq!(pages.len(), 8, "{:?}", pages.keys().collect::<Vec<_>>());
    for (name, page) in pages {
        let b = shown(name, page, TALL);
        assert!(!b.says("Needs a newer Hideout"), "{name}: {:?}", b.said());
        let mut texts = Vec::new();
        must_say(page, &mut texts);
        for text in texts {
            assert!(b.says(&text), "{name}: {text:?} not in {:?}", b.said());
        }
        let mut all = Vec::new();
        toggles(page, &mut all);
        for (id, label, value) in all {
            let (_, node) = b
                .control(&label)
                .unwrap_or_else(|| panic!("{name}: no toggle {label:?} ({id})"));
            let want = if value { Toggled::True } else { Toggled::False };
            assert_eq!(node.toggled(), Some(want), "{name}: {label}");
        }
    }
    // The three folders: the drive has words and no toggle.
    let b = shown("three", &pages["three"], TALL);
    assert!(b.says("Search these folders:"), "{:?}", b.said());
    assert!(b.says("More than 20,000 files, so it isn't searched. Raise Most files in a folder above to search it."));
    assert!(b.says(
        r"D:\: not searched, because it's a whole drive, a network share or your home folder."
    ));
    assert!(b.control(r"D:\").is_none());
    // Twelve: ten toggles and the count.
    let b = shown("twelve", &pages["twelve"], TALL);
    assert!(
        b.says("2 more folders, used less recently, keep their own setting. Start a conversation in one to list it here."),
        "{:?}",
        b.said()
    );
}

#[test]
fn a_folder_press_sends_its_change_and_a_refused_save_puts_it_back_with_the_reason() {
    let v = folders();
    let page = &v["pages"]["three"];
    let mut all = Vec::new();
    toggles(page, &mut all);
    let (id, label, _) = all[0].clone();
    let reason = long_vectors()["refusals"]["save"]
        .as_str()
        .unwrap()
        .to_string();
    let mut b = shown("press", page, TALL);
    let on = |b: &Bench| b.control(&label).and_then(|(_, n)| n.toggled());
    assert_eq!(on(&b), Some(Toggled::True));
    b.press(&label);
    let sent: Vec<_> = b
        .router
        .take()
        .into_iter()
        .filter_map(|o| match o {
            Outbound::Event(e) => Some(e),
            _ => None,
        })
        .collect();
    let change = sent
        .iter()
        .find(|e| e.event.node == id)
        .unwrap_or_else(|| panic!("nothing was sent: {:?}", b.said()));
    assert_eq!(change.event.kind, "change");
    assert_eq!(change.event.value, json!(false));
    assert_eq!(on(&b), Some(Toggled::False), "changed at once");
    b.router.push(Inbound::EventResult {
        seq: change.seq,
        result: Err(reason.clone()),
    });
    b.frames();
    assert_eq!(on(&b), Some(Toggled::True), "put back");
    assert!(b.says(&reason), "{:?}", b.said());
}

#[test]
fn renders_the_folder_pages_for_review() {
    let v = folders();
    for (name, page) in v["pages"].as_object().unwrap() {
        let mut b = shown(name, page, REVIEW);
        if !draw_for_review(&format!("c4b-{}", name.replace('_', "-")), &mut b) {
            return;
        }
    }
    // The narrow window the C4a review asked for: the page as it was (first run, the
    // reservation), and the folders (three, twelve) with their longer lines.
    let long = long_vectors();
    for (key, page) in [
        ("first-run", &long["pages"]["first_run"]),
        ("reserved", &long["pages"]["reserved"]),
        ("three", &v["pages"]["three"]),
        ("twelve", &v["pages"]["twelve"]),
        ("hostile", &v["pages"]["hostile"]),
    ] {
        let mut b = shown(&format!("narrow-{key}"), page, NARROW);
        if !draw_for_review(&format!("c4b-narrow-{key}"), &mut b) {
            return;
        }
    }
}
