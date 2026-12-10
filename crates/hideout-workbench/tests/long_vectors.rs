//! The Long conversations section (C4a) in each of its states, as the hub draws it: checked
//! against the panel contract and kept as `hideout-panels/tests/vectors/workbench-long.json` for
//! the hub's render tests (hideout-shell `workbench_long_tests.rs`). `HIDEOUT_BLESS=1` writes the
//! file again; otherwise it must match.
//!
//! What must hold: every page passes the contract's checks; each control's words are its
//! accessible name and its note follows it; the section says "app" and "Claude", and Thicket only
//! in the one line about a missing program; every state that needs the user says what to do next.

use std::path::PathBuf;

use hideout_workbench::engines;
use hideout_workbench::long::{self, Hold, Long};
use hideout_workbench::route_local::Readiness;
use hideout_workbench::settings::Damage;
use serde_json::{json, Value};

const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-long.json";

/// The Workbench page's stand-in: its heading, Engines, and the section under test.
fn page(l: &Long, hold: Hold) -> Value {
    let gaming = hold == Hold::Gaming;
    let reserved = hold == Hold::Reserved;
    json!({"type": "column", "id": "workbench", "children": [
        {"type": "markdown", "id": "wb-heading", "props": {"text": "# Workbench"}},
        {"type": "label", "id": "wb-lead",
         "props": {"text": "Start a conversation with Claude about a folder on this PC."}},
        engines::section(&Readiness::Ready, reserved, gaming, "Claude"),
        long::section(l, hold),
    ]})
}

fn states() -> Vec<(&'static str, Value)> {
    let d = Long::default;
    vec![
        ("first_run", page(&d(), Hold::None)),
        (
            "everything_off",
            page(
                &Long {
                    auto_compact: false,
                    search: false,
                    ..d()
                },
                Hold::None,
            ),
        ),
        ("gaming", page(&d(), Hold::Gaming)),
        ("reserved", page(&d(), Hold::Reserved)),
        ("no_program", page(&d(), Hold::NoProgram)),
        (
            "damaged_field",
            page(
                &Long {
                    damage: Damage::Fields,
                    ..d()
                },
                Hold::None,
            ),
        ),
        (
            "damaged_file",
            page(
                &Long {
                    damage: Damage::File,
                    ..d()
                },
                Hold::None,
            ),
        ),
        (
            "set_aside",
            page(
                &Long {
                    aside: Some(PathBuf::from(
                        r"C:\Users\you\AppData\Local\Hideout\workbench\workbench.toml.unreadable-1765370000000",
                    )),
                    ..d()
                },
                Hold::None,
            ),
        ),
        (
            "set_by_hand",
            page(
                &Long {
                    max_files: 35_000,
                    max_text_mb: 2048,
                    ..d()
                },
                Hold::None,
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

fn find<'a>(n: &'a Value, id: &str) -> Option<&'a Value> {
    if n["id"] == id {
        return Some(n);
    }
    n["children"]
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
        kept.insert(name.into(), tree);
    }
    let v = json!({
        "reply": {"panel": "none", "text": ""},
        "pages": kept,
        // What the page answers when a save fails: the hub puts the control back and says it.
        "refusals": {
            "save": long::SAVE_FAILED,
            "save_locked": long::save_locked_words(std::path::Path::new(
                r"C:\Users\you\AppData\Local\Hideout\workbench\workbench.toml",
            )),
        },
    });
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
fn each_control_is_followed_by_its_note_and_the_keyboard_order_is_the_plans() {
    for (name, tree) in states() {
        let section = find(&tree, "wb-lc").unwrap();
        let kids: Vec<(&str, &str)> = section["children"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["id"].as_str().unwrap_or_default(),
                    c["type"].as_str().unwrap_or_default(),
                )
            })
            .collect();
        let controls: Vec<&str> = kids
            .iter()
            .filter(|(_, t)| matches!(*t, "toggle" | "choice"))
            .map(|(i, _)| *i)
            .collect();
        let want: &[&str] = if name == "everything_off" {
            &["wb-lc-summarize", "wb-lc-search"]
        } else {
            &[
                "wb-lc-summarize",
                "wb-lc-search",
                "wb-lc-max-files",
                "wb-lc-max-text",
            ]
        };
        assert_eq!(controls, want, "{name}");
        let at = |id: &str| kids.iter().position(|(i, _)| *i == id).unwrap();
        assert_eq!(
            at("wb-lc-summarize-note"),
            at("wb-lc-summarize") + 1,
            "{name}"
        );
        assert_eq!(at("wb-lc-history-note"), at("wb-lc-history") + 1, "{name}");
        assert_eq!(at("wb-lc-search-note"), at("wb-lc-search") + 1, "{name}");
        assert_eq!(kids.last().unwrap().0, "wb-lc-applies", "{name}");
        // The state line sits right under the search note, before the caps.
        if find(section, "wb-lc-search-state").is_some() {
            assert_eq!(
                at("wb-lc-search-state"),
                at("wb-lc-search-note") + 1,
                "{name}"
            );
            assert_eq!(
                at("wb-lc-max-files"),
                at("wb-lc-search-state") + 1,
                "{name}"
            );
        }
        // The damaged line is the first thing under the title.
        if name.starts_with("damaged") {
            assert_eq!(at("wb-lc-damaged"), 1, "{name}");
        }
        if name == "set_aside" {
            assert_eq!(at("wb-lc-aside"), 1, "{name}");
        }
        // The Engines section above says its own state; this one never repeats Gaming mode's
        // line for a conversation or draws a number it doesn't have.
        let text = serde_json::to_string(section).unwrap().to_lowercase();
        assert!(!text.contains(" 0 mb"), "{name}");
    }
}
