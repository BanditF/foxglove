//! The API-key row (W3-4a) as the hub draws it: the Engines section in each state of the row,
//! checked against the panel contract and kept as `hideout-panels/tests/vectors/workbench-key.json`
//! for the hub's render tests (hideout-shell `workbench_key_tests.rs`). `HIDEOUT_BLESS=1` writes the
//! file again; otherwise it must match.
//!
//! What must hold: every page passes the contract's checks; the block sits after the Memory rows
//! and before Long conversations; the field exists only where a key can be pasted (none, or
//! Replace); a saved key shows only "Key saved"; no page says a word the app doesn't use; the
//! fake key is in none of them.

use std::path::PathBuf;

use hideout_workbench::engines::{self, SleepView};
use hideout_workbench::key::{self, Op, Row, Sent};
use hideout_workbench::long::{self, Hold, Long};
use hideout_workbench::route_local::warm::Sleep;
use hideout_workbench::route_local::Readiness;
use hideout_workbench::sleep::Setting;
use serde_json::{json, Value};

const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-key.json";

fn fake_key() -> String {
    format!("sk-ant-api03-FAKE-CANARY-{}", "zQ9_x7-Lm2".repeat(4))
}

/// The Workbench page's stand-in: heading, lead, Engines (sleep rows, then the key block) and the
/// top of Long conversations.
fn workbench(row: &Row, hold: Hold) -> Value {
    let (reserved, gaming) = (hold == Hold::Reserved, hold == Hold::Gaming);
    let sleep = Setting {
        seconds: 600,
        damaged: false,
    };
    let state = if gaming { None } else { Some(Sleep::Awake) };
    let mut engines = engines::section_with(
        &Readiness::Ready,
        reserved,
        gaming,
        "Claude",
        Some(&SleepView {
            state,
            setting: &sleep,
        }),
        None,
    );
    engines["children"]
        .as_array_mut()
        .unwrap()
        .extend(row.rows());
    let kids = vec![
        json!({"type": "markdown", "id": "wb-heading", "props": {"text": "# Workbench"}}),
        json!({"type": "label", "id": "wb-lead",
               "props": {"text": "Start a conversation with Claude about a folder on this PC."}}),
        engines,
        long::section(&Long::default(), hold, &long::Folders::default()),
    ];
    json!({"type": "column", "id": "workbench", "children": kids})
}

fn rpc(code: i64) -> foxglove_plugin::hideout::RpcError {
    foxglove_plugin::hideout::RpcError::new(code, "the hub's words, never shown")
}

/// A row the hub answered: `None` is no key, `Some` the (fake) key, `Err` the hub's error code.
fn read(answer: Result<Option<String>, i64>) -> Row {
    let mut r = Row::new();
    r.sent(1, Sent::Get);
    r.got(1, answer.map(|v| json!({"value": v})).map_err(rpc));
    r
}

fn saved() -> Row {
    read(Ok(Some(fake_key())))
}

fn none() -> Row {
    read(Ok(None))
}

/// Pastes `text` into `r` and, when a write was queued, has the hub answer it.
fn paste(r: &mut Row, text: &str, answer: Option<Result<(), i64>>) {
    r.event(key::FIELD, "submit", json!(text));
    for c in r.take_calls() {
        r.sent(2, c.kind());
        if let Some(a) = &answer {
            r.set_answered(2, a.map(|()| json!({})).map_err(rpc));
        }
    }
}

fn pages() -> Vec<(&'static str, Value)> {
    let mut saved_answer = none();
    paste(&mut saved_answer, &fake_key(), Some(Ok(())));
    let mut replace = saved();
    replace.event(key::REPLACE, "click", Value::Null);
    let mut refused = saved();
    refused.key_refused();
    let mut confirm = saved();
    confirm.event(key::REMOVE, "click", Value::Null);
    let mut shape = none();
    paste(&mut shape, "my key", None);
    let mut signin = none();
    paste(
        &mut signin,
        &format!("sk-ant-oat01-{}", "q".repeat(60)),
        None,
    );
    let mut empty = none();
    paste(&mut empty, "   ", None);
    let mut failed = none();
    paste(&mut failed, &fake_key(), Some(Err(6)));
    let mut removed = saved();
    removed.event(key::REMOVE, "click", Value::Null);
    removed.event(key::REMOVE_YES, "click", Value::Null);
    for c in removed.take_calls() {
        removed.sent(3, c.kind());
        removed.set_answered(3, Ok(json!({})));
    }
    let mut refused_replace = saved();
    refused_replace.key_refused();
    refused_replace.event(key::REPLACE, "click", Value::Null);
    let not_api = read(Ok(Some(format!("sk-ant-oat01-{}", "o".repeat(60)))));
    vec![
        ("key_checking", workbench(&Row::new(), Hold::None)),
        ("key_not_allowed", workbench(&read(Err(5)), Hold::None)),
        ("key_none", workbench(&none(), Hold::None)),
        ("key_saved", workbench(&saved(), Hold::None)),
        ("key_saved_answer", workbench(&saved_answer, Hold::None)),
        ("key_replace", workbench(&replace, Hold::None)),
        ("key_refused", workbench(&refused, Hold::None)),
        (
            "key_refused_replace",
            workbench(&refused_replace, Hold::None),
        ),
        ("key_not_api_key", workbench(&not_api, Hold::None)),
        ("key_confirm_remove", workbench(&confirm, Hold::None)),
        ("key_removed", workbench(&removed, Hold::None)),
        ("key_save_shape", workbench(&shape, Hold::None)),
        ("key_save_signin", workbench(&signin, Hold::None)),
        ("key_save_empty", workbench(&empty, Hold::None)),
        ("key_save_failed", workbench(&failed, Hold::None)),
        ("key_old_hub", workbench(&read(Err(-32601)), Hold::None)),
        ("key_cant_tell", workbench(&read(Err(6)), Hold::None)),
        ("key_gaming", workbench(&saved(), Hold::Gaming)),
        ("lc_search_note", workbench(&saved(), Hold::None)),
    ]
}

fn panel(tree: &Value) -> hideout_contract::panel::Panel {
    serde_json::from_value(
        json!({"id": "workbench", "slot": "page", "title": "Workbench", "icon": "chat",
               "tree": tree}),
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

fn words(n: &Value, out: &mut Vec<(String, String)>) {
    let id = n["id"].as_str().unwrap_or_default().to_string();
    for k in ["text", "label", "value", "hint", "description", "send"] {
        if let Some(t) = n["props"][k].as_str() {
            out.push((id.clone(), t.to_string()));
        }
    }
    for c in n["children"].as_array().into_iter().flatten() {
        words(c, out);
    }
}

#[test]
fn the_key_pages_pass_the_contract_and_are_kept_for_the_hubs_render_tests() {
    let mut kept = serde_json::Map::new();
    for (name, tree) in pages() {
        hideout_contract::panel::validate(&panel(&tree), &hideout_contract::panel::LIMITS)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        kept.insert(name.into(), tree);
    }
    let v = json!({
        "reply": {"panel": "none", "text": ""},
        "pages": kept,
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
    // Neither the key nor a stretch of it is in the file, and nothing like a mask is drawn.
    let k = fake_key();
    for needle in [&k[..], &k[13..25]] {
        assert!(!text.contains(needle), "{needle}");
    }
    assert!(!text.contains('\u{2022}'));
}

#[test]
fn the_block_follows_the_memory_slot_and_the_field_is_drawn_only_where_a_key_can_be_pasted() {
    let all: std::collections::HashMap<_, _> = pages().into_iter().collect();
    for (name, tree) in &all {
        let engines = find(tree, "wb-engines").unwrap();
        let kids = engines["children"].as_array().unwrap();
        let at = |id: &str| kids.iter().position(|c| c["id"] == id);
        assert!(
            at(hideout_workbench::sleep::NOTE) < at(key::VALUE),
            "{name}"
        );
        assert_eq!(kids.last().unwrap()["id"], key::NOTE, "{name}");
        let top = tree["children"].as_array().unwrap();
        let e = top.iter().position(|c| c["id"] == "wb-engines").unwrap();
        assert_eq!(top[e + 1]["id"], "wb-lc", "{name}");
        let field = find(tree, key::FIELD);
        let pasteable = matches!(
            *name,
            "key_none"
                | "key_replace"
                | "key_refused_replace"
                | "key_save_shape"
                | "key_save_signin"
                | "key_save_empty"
                | "key_save_failed"
                | "key_removed"
        );
        assert_eq!(field.is_some(), pasteable, "{name}");
        if *name == "key_replace" {
            assert_eq!(field.unwrap()["props"]["label"], "New API key");
        }
        let said = find(tree, key::SAID).is_some();
        let answered = matches!(
            *name,
            "key_saved_answer"
                | "key_removed"
                | "key_save_shape"
                | "key_save_signin"
                | "key_save_empty"
                | "key_save_failed"
        );
        assert_eq!(said, answered, "{name}");
    }
    let value = |name: &str| {
        all[name]["children"].as_array().map(|_| {
            find(&all[name], key::VALUE).unwrap()["props"]["value"]
                .as_str()
                .unwrap()
                .to_string()
        })
    };
    assert_eq!(value("key_checking").unwrap(), "Checking…");
    assert_eq!(
        value("key_not_allowed").unwrap(),
        "Needs your OK in Hideout"
    );
    assert_eq!(value("key_none").unwrap(), "No key saved");
    assert_eq!(value("key_saved").unwrap(), "Key saved");
    assert_eq!(value("key_replace").unwrap(), "Key saved");
    assert_eq!(value("key_confirm_remove").unwrap(), "Key saved");
    assert_eq!(
        value("key_refused").unwrap(),
        "Anthropic didn't accept this key"
    );
    assert_eq!(value("key_save_failed").unwrap(), "No key saved");
    assert_eq!(value("key_not_api_key").unwrap(), key::NOT_API_KEY);
    assert_eq!(value("key_refused_replace").unwrap(), key::NOT_ACCEPTED);
    // Refusals are drawn in attention, good answers quiet; the Remove question is live.
    let tone = |n: &str| find(&all[n], key::SAID).unwrap()["props"]["tone"].clone();
    for n in [
        "key_save_shape",
        "key_save_signin",
        "key_save_empty",
        "key_save_failed",
    ] {
        assert_eq!(tone(n), "attention", "{n}");
    }
    for n in ["key_saved_answer", "key_removed"] {
        assert_eq!(tone(n), "off", "{n}");
    }
    assert_eq!(
        find(&all["key_confirm_remove"], key::LINE).unwrap()["props"]["live"],
        true
    );
    // Gaming mode changes the local rows only: the key row is as it was.
    assert_eq!(
        find(&all["key_gaming"], "wb-engine-local").unwrap()["props"]["value"],
        "Paused"
    );
    assert_eq!(value("key_gaming").unwrap(), "Key saved");
    assert!(find(&all["key_gaming"], key::REPLACE).is_some());
    // The confirm names its two buttons.
    let confirm = &all["key_confirm_remove"];
    assert_eq!(
        find(confirm, key::LINE).unwrap()["props"]["text"],
        key::LINE_CONFIRM
    );
    assert_eq!(
        find(confirm, key::REMOVE_YES).unwrap()["props"]["label"],
        "Remove key"
    );
    assert_eq!(
        find(confirm, key::KEEP).unwrap()["props"]["label"],
        "Keep key"
    );
    // The search note is reworded.
    for (name, tree) in &all {
        assert_eq!(
            find(tree, "wb-lc-search-note").unwrap()["props"]["text"],
            long::SEARCH_ON,
            "{name}"
        );
    }
    let _ = Op::Save;
}

#[test]
fn the_pages_say_only_what_they_may() {
    for (name, tree) in pages() {
        let mut w = Vec::new();
        words(&tree, &mut w);
        for (id, text) in &w {
            if id == "wb-title" {
                continue;
            }
            let lower = text.to_lowercase();
            for banned in [
                "module",
                "plugin",
                "hash",
                "grant",
                "provider",
                "runner",
                "vendor",
                "adapter",
                "acp",
                "thicket",
                "lm studio",
                "vram",
                "sdk",
                "daemon",
                "recall",
                "route",
                "token",
                "credential",
            ] {
                let hit = lower
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|x| x == banned)
                    || (banned.contains(' ') && lower.contains(banned));
                // The Memory note's own old word "token" is not part of these pages.
                assert!(!hit, "{name} {id}: {text:?}");
            }
            // "API" only inside "API key".
            if id.starts_with(key::PREFIX) {
                for (at, _) in text.match_indices("API") {
                    assert!(text[at..].starts_with("API key"), "{name} {id}: {text:?}");
                }
            }
        }
        // A button's words are what it is called, and the field's label names it.
        for id in [
            key::REPLACE,
            key::REMOVE,
            key::REMOVE_YES,
            key::KEEP,
            key::CANCEL,
        ] {
            if let Some(n) = find(&tree, id) {
                assert!(
                    !n["props"]["label"].as_str().unwrap().is_empty(),
                    "{name} {id}"
                );
            }
        }
    }
}
