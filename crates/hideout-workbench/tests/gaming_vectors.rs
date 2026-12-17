//! The Workbench page in each row of the gaming truth table (Engines line, search line), as the
//! hub draws it: checked against the panel contract and kept as
//! `hideout-panels/tests/vectors/workbench-gaming.json` for the hub's render tests.
//! `HIDEOUT_BLESS=1` writes the file again; otherwise it must match.
//!
//! What must hold: every page passes the contract's checks, every line is its own accessible name
//! (one text node), and the page never shows the old "while you're gaming" words next to a named
//! cause.

use std::path::PathBuf;

use hideout_workbench::engines;
use hideout_workbench::gaming::{Check, Games, Reading};
use hideout_workbench::long::{self, Hold, Long};
use hideout_workbench::route_local::Readiness;
use serde_json::{json, Value};

const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-gaming.json";

fn n(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| s.to_string()).collect()
}

fn reading(why: Option<&str>, check: Check, running: &[&str], aside: &[&str]) -> Reading {
    Reading {
        why: why.map(str::to_string),
        games: Some(Games {
            check,
            running: n(running),
            set_aside: n(aside),
        }),
    }
}

/// The Workbench page's stand-in: its heading, Engines and the search section.
fn page(on: bool, r: &Reading) -> Value {
    let cause = r.cause(on);
    let hold = if on { Hold::Gaming } else { Hold::None };
    let l = Long {
        search: true,
        ..Long::default()
    };
    json!({"type": "column", "id": "workbench", "children": [
        {"type": "markdown", "id": "wb-heading", "props": {"text": "# Workbench"}},
        engines::section_say(&Readiness::Ready, false, on, "Claude", None, None, &cause, r.note(on)),
        long::section_say(&l, hold, &long::Folders::default(), &cause),
    ]})
}

fn states() -> Vec<(&'static str, Value)> {
    let tarkov = ["Escape from Tarkov"];
    vec![
        ("off", page(false, &reading(None, Check::Ok, &[], &[]))),
        (
            "toggle",
            page(true, &reading(Some("toggle"), Check::Ok, &[], &[])),
        ),
        (
            "one_game",
            page(true, &reading(Some("game"), Check::Ok, &tarkov, &[])),
        ),
        (
            "toggle_and_game",
            page(true, &reading(Some("toggle"), Check::Ok, &tarkov, &[])),
        ),
        (
            "two_games",
            page(
                true,
                &reading(
                    Some("game"),
                    Check::Ok,
                    &["Escape from Tarkov", "Rust"],
                    &[],
                ),
            ),
        ),
        (
            "three_games",
            page(
                true,
                &reading(
                    Some("game"),
                    Check::Ok,
                    &["Escape from Tarkov", "Rust", "Arc Raiders"],
                    &[],
                ),
            ),
        ),
        (
            "set_aside",
            page(false, &reading(Some("not_gaming"), Check::Ok, &[], &tarkov)),
        ),
        (
            "checking",
            page(false, &reading(None, Check::Checking, &[], &[])),
        ),
        (
            "toggle_checking",
            page(true, &reading(Some("toggle"), Check::Checking, &[], &[])),
        ),
        (
            "unavailable",
            page(false, &reading(None, Check::Unavailable, &[], &[])),
        ),
        (
            "toggle_unavailable",
            page(true, &reading(Some("toggle"), Check::Unavailable, &[], &[])),
        ),
        // No permission, or an older hub: today's words.
        (
            "no_reading",
            page(
                true,
                &Reading {
                    why: None,
                    games: None,
                },
            ),
        ),
    ]
}

fn panel(tree: &Value) -> hideout_contract::panel::Panel {
    serde_json::from_value(
        json!({"id": "workbench", "slot": "page", "title": "Workbench",
        "icon": "chat", "tree": tree}),
    )
    .unwrap()
}

fn find<'a>(v: &'a Value, id: &str) -> Option<&'a Value> {
    if v["id"] == id {
        return Some(v);
    }
    v["children"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|c| find(c, id))
}

#[test]
fn the_pages_pass_the_contract_and_are_kept_for_the_hubs_render_tests() {
    let mut kept = serde_json::Map::new();
    for (name, tree) in states() {
        hideout_contract::panel::validate(&panel(&tree), &hideout_contract::panel::LIMITS)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        // The line is one text node: its words are its accessible name.
        if let Some(line) = find(&tree, engines::GAMING_LINE) {
            assert!(line["props"].get("label").is_none(), "{name}");
            assert!(line["props"]["text"]
                .as_str()
                .is_some_and(|t| !t.is_empty()));
        }
        kept.insert(name.into(), tree);
    }
    let v = json!({"reply": {"panel": "none", "text": ""}, "pages": kept});
    let text = serde_json::to_string_pretty(&v).unwrap() + "\n";
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(VECTORS);
    if std::env::var_os("HIDEOUT_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        on_disk.replace("\r\n", "\n") == text,
        "{} is not what the pages are now; run with HIDEOUT_BLESS=1 and review the diff",
        path.display()
    );
}

#[test]
fn a_named_cause_never_sits_beside_the_old_words() {
    for (name, tree) in states() {
        let line = find(&tree, engines::GAMING_LINE).map(|l| l["props"]["text"].to_string());
        let search = find(&tree, long::SEARCH_STATE).map(|l| l["props"]["text"].to_string());
        if name != "no_reading" {
            for t in line.iter().chain(search.iter()) {
                assert!(!t.contains("while you're gaming"), "{name}: {t}");
            }
        }
    }
}
