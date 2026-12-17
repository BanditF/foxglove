// SPDX-License-Identifier: MIT
//! The Engines block "Pictures and videos on this PC" (G4d part 2, G4f part 2) as
//! `hideout-workbench` builds it (`hideout-panels/tests/vectors/workbench-maker.json`, written by
//! that crate's `tests/maker.rs` with fake folders and programs): every state through the real frame
//! code with a mock feed, window-free. The review pictures at 100% and 150% in both themes go to
//! `HIDEOUT_REVIEW_DIR` (files `g4-eng-*.png`; the narrow cases at 730 px are `g4-eng-narrow-*`).
//!
//! What must hold: every page is taken and says what the block carries; every button's accessible
//! name is its visible words.

use super::*;

const APP: &str = "hideout.workbench";
const REVIEW: (u32, u32) = (1100, 2400);
const NARROW: (u32, u32) = (730, 3000);

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-maker.json"
    ))
    .unwrap()
}

fn shown(name: &str, own: &str, size: (u32, u32)) -> Bench {
    let mut b = Bench::with(temp_dir(&format!("wbmk-{name}")), vectors());
    b.size = size;
    let tree = b.v["own"][own].clone();
    let params = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": PAGE, "slot": "page", "title": "Workbench", "icon": "chat", "tree": tree}]}))
    .unwrap();
    b.router.push(Inbound::Register {
        call: 1,
        module: APP.into(),
        name: "Workbench".into(),
        declared: None,
        actions: None,
        params,
    });
    b.frames();
    b.hub.open(TabId::panel(APP, PAGE));
    for _ in 0..6 {
        b.frames();
    }
    b
}

fn block(b: &Bench, own: &str) -> Value {
    fn find(n: &Value) -> Option<Value> {
        if n["id"] == "wb-engine-gen" {
            return Some(n.clone());
        }
        n["children"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(find)
    }
    find(&b.v["own"][own]).unwrap_or_else(|| panic!("{own}: no block"))
}

/// The block's lines that are drawn: a folded section shows only its title.
fn lines(node: &Value, out: &mut Vec<String>) {
    if node["type"] == "section" {
        out.extend(node["props"]["title"].as_str().map(str::to_string));
        return;
    }
    let props = &node["props"];
    let name = match node["type"].as_str().unwrap_or_default() {
        "label" | "text" => props["text"].as_str(),
        "button" => props["label"].as_str(),
        "value" => props["value"].as_str(),
        _ => None,
    };
    out.extend(name.map(str::to_string));
    for child in node["children"].as_array().into_iter().flatten() {
        lines(child, out);
    }
}

fn buttons(node: &Value, out: &mut Vec<String>) {
    if node["type"] == "button" {
        out.extend(node["props"]["label"].as_str().map(str::to_string));
    }
    for child in node["children"].as_array().into_iter().flatten() {
        buttons(child, out);
    }
}

/// The case names the vectors hold, as `own` keys.
fn names() -> Vec<String> {
    vectors()["own"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

#[test]
fn every_state_of_the_block_is_taken_and_says_what_it_carries() {
    let all = names();
    assert!(all.len() >= 30, "{all:?}");
    for own in &all {
        let b = shown(own, own, (1100, 3000));
        assert!(!b.says("Needs a newer Hideout"), "{own}: {:?}", b.said());
        let mut texts = Vec::new();
        lines(&block(&b, own), &mut texts);
        assert!(!texts.is_empty(), "{own}: {texts:?}");
        for text in texts {
            assert!(b.says(&text), "{own}: {text:?} not in {:?}", b.said());
        }
        let mut names = Vec::new();
        buttons(&block(&b, own), &mut names);
        for w in names {
            assert!(b.said().contains(&w), "{own}: {w:?} in {:?}", b.said());
        }
    }
}

#[test]
fn renders_every_state_for_review() {
    for own in names() {
        let file = own.replace('_', "-");
        let size = if file.contains("narrow") {
            NARROW
        } else {
            REVIEW
        };
        let mut b = shown(&format!("png-{own}"), &own, size);
        if !draw_for_review(&file, &mut b) {
            return;
        }
    }
}
