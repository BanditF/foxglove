//! The Memory picker (W3-3) as the hub draws it: the Engines rows in each state and the
//! conversation's header, lines and refusals, checked against the panel contract and kept as
//! `hideout-panels/tests/vectors/workbench-memory.json` for the hub's render tests (hideout-shell
//! `workbench_memory_tests.rs`). `HIDEOUT_BLESS=1` writes the file again; otherwise it must match.
//!
//! What must hold: every page passes the contract's checks; no Long box or text is drawn without an
//! offer; the box sits after the sleep note and before Long conversations; a value that could not
//! be used is shown with its line and the way to save it again; each refusal says what to do next;
//! no page says a word the app doesn't use.

use std::path::{Path, PathBuf};

use hideout_acp::model::Usage;
use hideout_workbench::conversation::{Conversation, Phase};
use hideout_workbench::engines::{self, SleepView};
use hideout_workbench::long::{self, Hold, Long};
use hideout_workbench::memory::{self, Header, Offer, Stored, View};
use hideout_workbench::page::page_from;
use hideout_workbench::route_local::ladder::{short_words, Cause, Short};
use hideout_workbench::route_local::warm::Sleep;
use hideout_workbench::route_local::{Memory, Readiness};
use hideout_workbench::sleep::Setting;
use serde_json::{json, Value};

const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-memory.json";
const FOLDER: &str = r"C:\dev\fox-den";
const MODEL: &str = "qwen/qwen4-35b-a3b";
const EVERYDAY: u64 = 262_144;
const LONG: u64 = 1_048_576;

fn offer() -> Offer {
    Offer {
        model: MODEL.into(),
        pattern: "*qwen4-35b-a3b*".into(),
        everyday: EVERYDAY,
        long: LONG,
    }
}

fn stored(choice: Memory, damaged: bool) -> Stored {
    Stored {
        choice,
        damaged,
        says_long: choice == Memory::Long,
    }
}

/// The Workbench page's stand-in: heading, lead, Engines with the sleep rows and the Memory
/// rows, and the top of Long conversations.
fn workbench(view: Option<View>, hold: Hold) -> Value {
    let (reserved, gaming) = (hold == Hold::Reserved, hold == Hold::Gaming);
    let sleep = Setting {
        seconds: 600,
        damaged: false,
    };
    let state = if gaming { None } else { Some(Sleep::Awake) };
    let kids = vec![
        json!({"type": "markdown", "id": "wb-heading", "props": {"text": "# Workbench"}}),
        json!({"type": "label", "id": "wb-lead",
               "props": {"text": "Start a conversation with Claude about a folder on this PC."}}),
        engines::section_with(
            &Readiness::Ready,
            reserved,
            gaming,
            "Claude",
            Some(&SleepView {
                state,
                setting: &sleep,
            }),
            view.as_ref(),
        ),
        long::section(&Long::default(), hold, &long::Folders::default()),
    ];
    json!({"type": "column", "id": "workbench", "children": kids})
}

fn view(choice: Memory, damaged: bool) -> View {
    View {
        offers: vec![(offer(), stored(choice, damaged))],
        gone: vec![],
    }
}

fn workbench_pages() -> Vec<(&'static str, Value)> {
    vec![
        ("engines_no_long", workbench(None, Hold::None)),
        (
            "engines_everyday",
            workbench(Some(view(Memory::Everyday, false)), Hold::None),
        ),
        (
            "engines_long",
            workbench(Some(view(Memory::Long, false)), Hold::None),
        ),
        (
            "engines_damaged",
            workbench(Some(view(Memory::Everyday, true)), Hold::None),
        ),
        (
            "engines_gone",
            workbench(
                Some(View {
                    offers: vec![],
                    gone: vec![(MODEL.into(), EVERYDAY)],
                }),
                Hold::None,
            ),
        ),
        (
            "engines_gaming",
            workbench(Some(view(Memory::Long, false)), Hold::Gaming),
        ),
    ]
}

/// A conversation with one finished turn, its engine running, `size` the window the server says.
fn conversation(memory: Option<Memory>, used: u64, size: u64) -> Conversation {
    let mut c = Conversation::new(FOLDER.into(), "Claude", "default");
    c.model_name = Some(MODEL.into());
    c.send("Add a second line to hello.txt.");
    c.phase = Phase::Ready;
    c.engine_live = true;
    c.thread.usage = Some(Usage {
        used: Some(used),
        size: Some(size),
        cost: None,
    });
    c.memory = memory.map(|value| Header {
        everyday: EVERYDAY,
        long: LONG,
        value,
    });
    c
}

fn conversation_pages() -> Vec<(&'static str, Value)> {
    let page = |c: &Conversation| page_from(c, 0);
    let mut next_long = conversation(Some(Memory::Long), 42_286, EVERYDAY);
    next_long.memory_next = Some(memory::next_words(Memory::Long, EVERYDAY, LONG, false));
    let mut summarize = conversation(Some(Memory::Everyday), 300_000, LONG);
    summarize.memory_next = Some(memory::next_words(Memory::Everyday, EVERYDAY, LONG, true));
    let short = |cause| {
        let mut c = conversation(Some(Memory::Long), 42_286, EVERYDAY);
        c.memory_short = Some(short_words(&Short {
            asked: LONG,
            got: EVERYDAY,
            cause,
        }));
        c
    };
    let mut other = conversation(Some(Memory::Long), 20_000, 32_768);
    other.memory_short = Some(short_words(&Short {
        asked: LONG,
        got: 32_768,
        cause: Cause::Loaded,
    }));
    // A reply running here (Stop on screen): where the "wait for Claude" refusal is drawn.
    let mut running = conversation(Some(Memory::Everyday), 42_286, EVERYDAY);
    running.phase = Phase::Working;
    // Above Everyday, on Long: where the "too long for Everyday" refusal is drawn.
    let too_long = conversation(Some(Memory::Long), 300_000, LONG);
    vec![
        ("conv_no_long", page(&conversation(None, 42_286, EVERYDAY))),
        (
            "conv_header",
            page(&conversation(Some(Memory::Everyday), 42_286, EVERYDAY)),
        ),
        ("conv_next_long", page(&next_long)),
        ("conv_will_summarize", page(&summarize)),
        (
            "conv_long_loaded",
            page(&conversation(Some(Memory::Long), 42_286, LONG)),
        ),
        ("conv_long_short", page(&short(Cause::Memory))),
        ("conv_long_other_app", page(&other)),
        ("conv_busy", page(&short(Cause::Busy))),
        ("conv_long_failed", page(&short(Cause::LongFailed))),
        ("conv_running", page(&running)),
        ("conv_too_long", page(&too_long)),
    ]
}

fn all() -> Vec<(&'static str, Value)> {
    let mut out = workbench_pages();
    out.extend(conversation_pages());
    out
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
    for k in ["text", "label", "value", "hint", "send"] {
        if let Some(t) = n["props"][k].as_str() {
            out.push((id.clone(), t.to_string()));
        }
    }
    for c in n["children"].as_array().into_iter().flatten() {
        words(c, out);
    }
}

#[test]
fn the_memory_pages_pass_the_contract_and_are_kept_for_the_hubs_render_tests() {
    let mut kept = serde_json::Map::new();
    for (name, tree) in all() {
        hideout_contract::panel::validate(&panel(&tree), &hideout_contract::panel::LIMITS)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        kept.insert(name.into(), tree);
    }
    let v = json!({
        "reply": {"panel": "none", "text": ""},
        "pages": kept,
        // What the page answers when a save or a change is refused: the hub puts the box back.
        "refusals": {
            "save_locked": long::save_locked_words(Path::new(
                r"C:\Users\you\AppData\Local\Hideout\workbench\workbench.toml",
            )),
            "running": memory::REFUSE_RUNNING,
            "too_long": memory::REFUSE_TOO_LONG,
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
fn the_rows_sit_after_the_sleep_note_and_nothing_is_drawn_without_an_offer() {
    let pages: std::collections::HashMap<_, _> = workbench_pages().into_iter().collect();
    for (name, tree) in &pages {
        let ids: Vec<&str> = find(tree, "wb-engines").unwrap()["children"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["id"].as_str())
            .collect();
        let at = |id: &str| ids.iter().position(|i| *i == id);
        let offered = matches!(
            *name,
            "engines_everyday" | "engines_long" | "engines_damaged" | "engines_gaming"
        );
        assert_eq!(at(memory::CHOICE).is_some(), offered, "{name}: {ids:?}");
        assert_eq!(at(memory::NOTE).is_some(), offered, "{name}");
        assert_eq!(
            at(memory::DAMAGED).is_some(),
            *name == "engines_damaged",
            "{name}"
        );
        assert_eq!(
            at(memory::GONE).is_some(),
            *name == "engines_gone",
            "{name}"
        );
        if offered {
            assert!(
                at(hideout_workbench::sleep::NOTE) < at(memory::CHOICE),
                "{name}"
            );
            assert!(at(memory::CHOICE) < at(memory::NOTE), "{name}");
        }
        let top = tree["children"].as_array().unwrap();
        let e = top.iter().position(|c| c["id"] == "wb-engines").unwrap();
        assert_eq!(top[e + 1]["id"], "wb-lc", "{name}");
    }
    let long = &pages["engines_long"];
    let c = find(long, memory::CHOICE).unwrap();
    assert_eq!(c["props"]["label"], "Memory for new conversations");
    assert_eq!(c["props"]["value"], "Long (1M)");
    let dmg = &pages["engines_damaged"];
    assert_eq!(find(dmg, memory::CHOICE).unwrap()["props"]["repick"], true);
    assert_eq!(
        find(dmg, memory::DAMAGED).unwrap()["props"]["tone"],
        "attention"
    );
    assert_eq!(
        find(&pages["engines_gone"], memory::GONE).unwrap()["props"]["tone"],
        "off"
    );
    // Gaming mode: Paused, both choices still drawn.
    let g = &pages["engines_gaming"];
    assert_eq!(
        find(g, "wb-engine-local").unwrap()["props"]["value"],
        "Paused"
    );
    assert_eq!(
        find(g, memory::CHOICE).unwrap()["props"]["options"],
        json!(["Everyday (262K)", "Long (1M)"])
    );
}

#[test]
fn the_conversation_pages_say_the_header_the_next_step_and_the_shorter_memory() {
    let pages: std::collections::HashMap<_, _> = conversation_pages().into_iter().collect();
    assert!(find(&pages["conv_no_long"], memory::HEADER).is_none());
    for p in pages.keys().filter(|p| **p != "conv_no_long") {
        let h = find(&pages[p], memory::HEADER).unwrap_or_else(|| panic!("{p}"));
        assert_eq!(h["type"], "choice");
        assert_eq!(h["props"]["label"], "Context size");
        let ids: Vec<&str> = pages[p]["children"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["id"].as_str())
            .collect();
        let at = |i: &str| ids.iter().position(|x| *x == i).unwrap();
        assert!(at("wb-model") < at(memory::HEADER), "{p}: {ids:?}");
    }
    assert_eq!(
        find(&pages["conv_next_long"], memory::NEXT).unwrap()["props"]["text"],
        "Claude starts with Long memory, 1M, at your next message."
    );
    assert_eq!(
        find(&pages["conv_next_long"], memory::NEXT).unwrap()["props"]["live"],
        true
    );
    assert_eq!(
        find(&pages["conv_will_summarize"], memory::NEXT).unwrap()["props"]["text"],
        "Claude summarizes this conversation at your next message, to fit Everyday memory, 262K."
    );
    // Long got: the context's window is the whole load and nothing is said to be short.
    assert!(find(&pages["conv_long_loaded"], "wb-memory-short").is_none());
    assert!(
        find(&pages["conv_long_loaded"], "wb-context").unwrap()["props"]["text"]
            .as_str()
            .unwrap()
            .contains("of 1,048,576")
    );
    for p in [
        "conv_long_short",
        "conv_long_other_app",
        "conv_busy",
        "conv_long_failed",
    ] {
        let l = find(&pages[p], "wb-memory-short").unwrap();
        assert_eq!(l["props"]["tone"], "attention", "{p}");
        assert_eq!(l["props"]["live"], true, "{p}");
    }
    assert!(
        find(&pages["conv_busy"], "wb-memory-short").unwrap()["props"]["text"]
            .as_str()
            .unwrap()
            .contains("because Claude was answering in another conversation")
    );
    // After a failed Long load the step is the one that works: restart the app.
    let failed = find(&pages["conv_long_failed"], "wb-memory-short").unwrap()["props"]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(failed.contains("restart the app") && !failed.contains("free graphics memory"));
    // The refusals are drawn in the state that refuses: a reply running with Stop on screen, and a
    // reading above Everyday.
    assert!(find(&pages["conv_running"], "wb-stop").is_some());
    assert!(
        find(&pages["conv_too_long"], "wb-context").unwrap()["props"]["text"]
            .as_str()
            .unwrap()
            .contains("300,000 of 1,048,576")
    );
}

#[test]
fn the_pages_say_only_what_they_may() {
    for (name, tree) in all() {
        let mut w = Vec::new();
        words(&tree, &mut w);
        for (id, text) in &w {
            if matches!(id.as_str(), "t0-you" | "wb-title") {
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
            ] {
                let hit = lower
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|x| x == banned)
                    || (banned.contains(' ') && lower.contains(banned));
                assert!(!hit, "{name} {id}: {text:?}");
            }
        }
        for id in [memory::CHOICE, memory::HEADER] {
            if let Some(n) = find(&tree, id) {
                assert!(n["props"]["options"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|o| o == &n["props"]["value"]));
            }
        }
    }
}
