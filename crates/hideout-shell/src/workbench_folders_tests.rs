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

// ---- The indent of a folder's state line (contract 1.43, #1788) ----

/// The bounds of the label node whose text is `text`, in logical points.
fn line_box(b: &Bench, text: &str) -> egui::accesskit::Rect {
    let nodes = &b
        .out
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes;
    nodes
        .iter()
        .filter(|(_, n)| n.value() == Some(text) || n.label() == Some(text))
        .find_map(|(_, n)| n.bounds())
        .unwrap_or_else(|| panic!("no node {text:?}: {:?}", b.said()))
}

/// A page of a toggle and a state line under it, with `props` on the line.
fn indent_page(props: Value) -> Value {
    json!({"type": "column", "id": "root", "props": {}, "children": [
        {"type": "label", "id": "head", "props": {"text": "Search these folders:"}},
        {"type": "toggle", "id": "t", "props": {"label": "work-folder", "value": true}},
        {"type": "label", "id": "line", "props": props}]})
}

const LINE: &str = "Search is on for this folder.";

#[test]
fn a_folders_state_line_stands_one_step_in_and_says_the_same_to_a_reader() {
    let page = &folders()["pages"]["three"];
    let mut lines = Vec::new();
    fn find(n: &Value, out: &mut Vec<(String, String)>) {
        if n["type"] == "label" && n["props"]["indent"] == 1 {
            out.push((
                n["id"].as_str().unwrap().into(),
                n["props"]["text"].as_str().unwrap().into(),
            ));
        }
        for c in n["children"].as_array().into_iter().flatten() {
            find(c, out);
        }
    }
    find(page, &mut lines);
    assert!(!lines.is_empty(), "the folder pages set the prop");
    let b = shown("indent-three", page, TALL);
    let step = 18.0 + 8.0;
    let title = line_box(&b, "Search these folders:").x0;
    for (id, text) in lines {
        assert!(id.ends_with("-line"), "{id}");
        // The node's name is the visible text, unchanged by the indent.
        assert!(b.says(&text), "{text:?} not in {:?}", b.said());
        let at = line_box(&b, &text).x0;
        assert!(
            (at - title - step).abs() < 1.5,
            "{text}: {at} vs {title} + {step}"
        );
    }
}

#[test]
fn an_older_hub_draws_the_line_at_the_margin_with_the_same_words_and_order() {
    let with = |props: Value| shown("indent-old", &indent_page(props), TALL);
    let one = with(json!({"text": LINE, "indent": 1}));
    let two = with(json!({"text": LINE, "indent": 2}));
    // An older hub ignores the prop: the line as it is drawn without it.
    let old = with(json!({"text": LINE}));
    let (x1, x2, x0) = (
        line_box(&one, LINE).x0,
        line_box(&two, LINE).x0,
        line_box(&old, LINE).x0,
    );
    assert!(
        (x1 - x0 - 26.0).abs() < 1.5 && (x2 - x0 - 52.0).abs() < 1.5,
        "{x0} {x1} {x2}"
    );
    // Same words, same order (the label takes no focus, so the keyboard order is the toggle's).
    let sorted = |b: &Bench| {
        let mut v = b.said();
        v.sort();
        v
    };
    assert_eq!(sorted(&one), sorted(&old));
    assert_eq!(sorted(&two), sorted(&old));
    let (t1, t0) = (line_box(&one, LINE), line_box(&old, LINE));
    assert!((t1.y0 - t0.y0).abs() < 0.5, "no change in height above it");
}

#[test]
fn a_long_line_wraps_inside_the_indent_and_stays_in_the_window() {
    let long = "More than 20,000 files, so it isn't searched. Raise Most files in a folder above \
        to search it, or open a smaller folder, and then look at this line again.";
    for (size, name) in [(NARROW, "narrow"), (REVIEW, "wide")] {
        let plain = shown(
            &format!("wrap0-{name}"),
            &indent_page(json!({"text": long})),
            size,
        );
        let b = shown(
            &format!("wrap2-{name}"),
            &indent_page(json!({"text": long, "indent": 2})),
            size,
        );
        let (p, i) = (line_box(&plain, long), line_box(&b, long));
        assert!((i.x0 - p.x0 - 52.0).abs() < 1.5, "{name}: {i:?} {p:?}");
        assert!(
            i.x1 <= f64::from(size.0) + 0.5,
            "{name}: inside the window {i:?}"
        );

        assert!(
            i.y1 - i.y0 >= p.y1 - p.y0,
            "{name}: wraps to at least as many lines"
        );
    }
    // At 730 logical px it is more than one line: a short line is the height of one.
    let one = shown(
        "wrap-one",
        &indent_page(json!({"text": LINE, "indent": 2})),
        NARROW,
    );
    let long2 = shown(
        "wrap-many",
        &indent_page(json!({"text": long, "indent": 2})),
        NARROW,
    );
    let (a, c) = (line_box(&one, LINE), line_box(&long2, long));
    assert!(c.y1 - c.y0 > 1.5 * (a.y1 - a.y0), "{a:?} {c:?}");
}

#[test]
fn renders_the_indent_for_review() {
    let v = folders();
    for (name, page) in [
        ("twelve", &v["pages"]["twelve"]),
        ("three", &v["pages"]["three"]),
        ("older-tool", &v["pages"]["older_tool"]),
    ] {
        let mut b = shown(&format!("ind-{name}"), page, REVIEW);
        if !draw_for_review(&format!("indent-{name}"), &mut b) {
            return;
        }
        let mut b = shown(&format!("ind-narrow-{name}"), page, NARROW);
        if !draw_for_review(&format!("indent-narrow-{name}"), &mut b) {
            return;
        }
    }
}
