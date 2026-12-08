// SPDX-License-Identifier: MIT
//! The Workbench's conversation pages of step 3 wave 2 (the ACP client in use), as
//! `hideout-workbench` builds them (`hideout-panels/tests/vectors/workbench-acp.json`, written by
//! that crate's `tests/vectors.rs` from A0's real transcript): the engine's state (Starting,
//! Compacting…, Waiting for you), the context line with and without a reading, cost only on
//! the key route, the line after the engine left its mode or the route's model by itself (and
//! Send paused when it won't go back), expired and waiting cards
//! with cleaned diff, command and plan text. Through the real frame code with a mock feed,
//! window-free; the review pictures at 100% and 150% in both themes go to `HIDEOUT_REVIEW_DIR`
//! (files `acp-w2-*.png`).

use super::*;

/// Room for a whole page, so that nothing is left out for being scrolled away.
const TALL: (u32, u32) = (1280, 6000);
/// The review pictures' window.
const REVIEW: (u32, u32) = (1100, 820);

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-acp.json"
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

/// A hub of `size` with the conversation page `name` as the Workbench's page, on screen.
fn shown(name: &str, size: (u32, u32)) -> Bench {
    let mut v = vectors();
    v["own_page"] = v["pages"][name].clone();
    let mut b = Bench::with(temp_dir(&format!("wbacp-{name}")), v);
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
fn the_acp_pages_are_taken_and_say_what_they_carry() {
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
fn a_missing_reading_shows_words_and_no_number() {
    let b = shown("starting_no_reading", TALL);
    assert!(b.says("no reading yet"), "{:?}", b.said());
    assert!(
        !b.said().iter().any(|l| l.contains(" of ")),
        "{:?}",
        b.said()
    );
    let b = shown("local_done", TALL);
    assert!(b.says("42,286 of 262,144 tokens"), "{:?}", b.said());
    assert!(!b.says("Cost so far"), "no cost on the local route");
    let b = shown("key_done", TALL);
    assert!(b.says("Cost so far: $0.96"), "{:?}", b.said());
}

#[test]
fn renders_the_acp_pages_for_review() {
    for name in names() {
        let mut b = shown(&name, REVIEW);
        if !draw_for_review(&format!("acp-w2-{}", name.replace('_', "-")), &mut b) {
            return;
        }
    }
}
