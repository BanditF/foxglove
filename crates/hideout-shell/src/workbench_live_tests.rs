// SPDX-License-Identifier: MIT
//! The Workbench's live conversations (A3 S3) as `hideout-workbench` builds them
//! (`hideout-panels/tests/vectors/workbench-live.json`, written by that crate's
//! `tests/live_vectors.rs`): starting with Stop, waiting for room, working, a file card waiting
//! and answered, a card Stop answered no, a conversation after a restart (closed, and a reply
//! the restart cut), a resume refused with no Retry, an engine that stopped, and the Workbench
//! page with its headings while the GPU is set aside. Through the real frame code with a mock
//! feed, window-free; the review pictures at 100% and 150% in both themes go to
//! `HIDEOUT_REVIEW_DIR` (files `a3-s3-*.png`).
//!
//! What must hold: every page is taken and says what it carries; each button's accessible name
//! is its visible words, exactly; the headings Workbench and Engines are drawn.

use super::*;

/// Room for a whole page, so that nothing is left out for being scrolled away.
const TALL: (u32, u32) = (1280, 3000);
/// The review pictures' window.
const REVIEW: (u32, u32) = (1100, 820);

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-live.json"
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
    let mut b = Bench::with(temp_dir(&format!("wblive-{name}")), v);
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
fn the_live_pages_are_taken_and_say_what_they_carry() {
    let pages = names();
    assert_eq!(pages.len(), 11, "{pages:?}");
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
fn the_workbench_page_draws_its_headings() {
    let b = shown("workbench_reserved", TALL);
    for heading in ["Workbench", "Engines"] {
        assert!(b.says(heading), "{heading} not in {:?}", b.said());
    }
}

#[test]
fn renders_the_live_pages_for_review() {
    for name in names() {
        let mut b = shown(&name, REVIEW);
        if !draw_for_review(&format!("a3-s3-{}", name.replace('_', "-")), &mut b) {
            return;
        }
    }
}
