// SPDX-License-Identifier: MIT
//! The Workbench's local route (A3 S2) as `hideout-workbench` builds it
//! (`hideout-panels/tests/vectors/workbench-local.json`, written by that crate's
//! `tests/local_vectors.rs`): the start's steps in the status line (loading the model, waiting
//! for the GPU), every local refusal with Retry or its unload press, the quiet fallback
//! line, and the Engines section with Test in each of its states. Through the real frame code
//! with a mock feed, window-free; the review pictures at 100% and 150% in both themes go to
//! `HIDEOUT_REVIEW_DIR` (files `a3-s2-*.png`).

use super::*;

/// Room for a whole page, so that nothing is left out for being scrolled away.
const TALL: (u32, u32) = (1280, 3000);
/// The review pictures' window.
const REVIEW: (u32, u32) = (1100, 820);

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-local.json"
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
    let mut b = Bench::with(temp_dir(&format!("wblocal-{name}")), v);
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
fn the_local_pages_are_taken_and_say_what_they_carry() {
    let pages = names();
    assert_eq!(pages.len(), 32, "{pages:?}");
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
        // Each button's accessible name is its visible words, exactly.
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
fn a_refusal_without_a_reading_draws_no_number() {
    let b = shown("refused_no_fit", TALL);
    assert!(b.says("27.6 GB"), "{:?}", b.said());
    let b = shown("engines_server_stopped", TALL);
    assert!(
        b.says(
            "LM Studio's server isn't running. Start it in LM Studio, or set it to start at login, then press Test."
        ),
        "{:?}",
        b.said()
    );
    assert!(!b.said().iter().any(|l| l.contains(" 0 GB")));
}

/// The narrowest the page is drawn for review: about 730 logical pixels (UX, PR 1792).
const NARROW: (u32, u32) = (730, 820);

#[test]
fn renders_the_shorter_memory_line_narrow_for_review() {
    for name in names()
        .into_iter()
        .filter(|n| n.starts_with("memory_short"))
    {
        let mut b = shown(&name, NARROW);
        if !draw_for_review(&format!("a3-s2-narrow-{}", name.replace('_', "-")), &mut b) {
            return;
        }
    }
}

/// (#1848) The cards about another program's model, narrow, for the UX review.
#[test]
fn renders_the_unload_cards_narrow_for_review() {
    for name in names()
        .into_iter()
        .filter(|n| n.contains("other") && n.starts_with("refused") || n.contains("unload"))
    {
        let mut b = shown(&name, NARROW);
        if !draw_for_review(&format!("a3-s2-narrow-{}", name.replace('_', "-")), &mut b) {
            return;
        }
    }
}

#[test]
fn renders_the_local_pages_for_review() {
    for name in names() {
        let mut b = shown(&name, REVIEW);
        if !draw_for_review(&format!("a3-s2-{}", name.replace('_', "-")), &mut b) {
            return;
        }
    }
}
