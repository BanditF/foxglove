// SPDX-License-Identifier: MIT
//! The Workbench's Undo rows (A3 S4) as `hideout-workbench` builds them
//! (`hideout-panels/tests/vectors/workbench-undo.json`, written by that crate's
//! `tests/undo_vectors.rs`): Undo ready under an allowed edit, undone (a changed file and a
//! created one) with Redo or without it, redone, Undo and Redo refused because the file changed
//! (with Show file) or is gone, Show file failing, a reply running, Windows not writing it, and
//! a step with no copy (and why: outside the folder, too big, dropped for room). Through the
//! real frame code with a mock feed, window-free; the review pictures at 100% and 150% in both
//! themes go to `HIDEOUT_REVIEW_DIR` (files `a3-s4-*.png`).
//!
//! What must hold: every page is taken and says what it carries; each button's accessible name
//! is its visible words, exactly.

use super::*;

/// Room for a whole page, so that nothing is left out for being scrolled away.
const TALL: (u32, u32) = (1280, 3000);
/// The review pictures' window.
const REVIEW: (u32, u32) = (1100, 820);

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-undo.json"
    ))
    .unwrap()
}

fn names() -> Vec<String> {
    vectors()["pages"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

/// A hub of `size` with the page `name` as the Workbench's page, on screen.
fn shown(name: &str, size: (u32, u32)) -> Bench {
    let mut v = vectors();
    v["own_page"] = v["pages"][name].clone();
    let mut b = Bench::with(temp_dir(&format!("wbundo-{name}")), v);
    b.size = size;
    b.register("own_page");
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b
}

fn buttons(node: &Value, out: &mut Vec<String>) {
    if node["type"] == "button" {
        out.extend(node["props"]["label"].as_str().map(str::to_string));
    }
    for child in node["children"].as_array().into_iter().flatten() {
        buttons(child, out);
    }
}

#[test]
fn the_undo_pages_are_taken_and_say_what_they_carry() {
    let pages = names();
    assert_eq!(pages.len(), 17, "{pages:?}");
    for name in pages {
        let b = shown(&name, TALL);
        assert!(!b.says("Needs a newer Hideout"), "{name}: {:?}", b.said());
        let tree = b.v["pages"][&name].clone();
        let mut texts = Vec::new();
        must_say(&tree, &mut texts);
        assert!(!texts.is_empty(), "{name}");
        for text in texts {
            assert!(b.says(&text), "{name}: {text:?} not in {:?}", b.said());
        }
        let mut words = Vec::new();
        buttons(&tree, &mut words);
        for w in words {
            assert!(
                b.said().contains(&w),
                "{name}: button {w:?} in {:?}",
                b.said()
            );
        }
    }
}

#[test]
fn renders_the_undo_pages_for_review() {
    for name in names() {
        let mut b = shown(&name, REVIEW);
        if !draw_for_review(&format!("a3-s4-{}", name.replace('_', "-")), &mut b) {
            return;
        }
    }
}
