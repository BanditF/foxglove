//! The sleep setting and the wake words (SD3) as the hub draws them, checked against the panel
//! contract and kept as `hideout-panels/tests/vectors/workbench-sleep.json` for the hub's render
//! tests (hideout-shell `workbench_sleep_tests.rs`). `HIDEOUT_BLESS=1` writes the file again;
//! otherwise it must match.
//!
//! What must hold: every page passes the contract's checks; the sleep rows sit under Test and
//! before Long conversations, in the plan's order; the words say "app" and "Claude" and never an
//! internal one; every refusal says what to do next; each control's words are its accessible
//! name; no state says a sleep word the app doesn't know.

use std::path::{Path, PathBuf};

use hideout_acp::model::{Failure, TurnEnd, Usage};
use hideout_workbench::conversation::{Conversation, Phase};
use hideout_workbench::engines::{self, SleepView};
use hideout_workbench::long::{self, Hold, Long};
use hideout_workbench::page::{page, page_from};
use hideout_workbench::route_local::warm::{words as wake, Sleep, Warmth};
use hideout_workbench::route_local::Readiness;
use hideout_workbench::service::{Engine, Service};
use hideout_workbench::sleep::{self, Setting};
use hideout_workbench::store::Store;
use hideout_workbench::transcript::{self, end_line, opened_line, prompt_line};
use serde_json::{json, Value};

const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-sleep.json";
const FOLDER: &str = r"C:\dev\fox-den";
const MODEL: &str = "qwen/qwen4-35b-a3b";

fn setting(seconds: u64, damaged: bool) -> Setting {
    Setting { seconds, damaged }
}

/// The Workbench page's stand-in: its heading, the status line of the local route, the lead,
/// Engines with the sleep rows, and the top of Long conversations.
fn workbench(
    line: Option<(String, &'static str)>,
    r: &Readiness,
    state: Option<Sleep>,
    s: &Setting,
    hold: Hold,
) -> Value {
    let (reserved, gaming) = (hold == Hold::Reserved, hold == Hold::Gaming);
    let mut kids = vec![json!({"type": "markdown", "id": "wb-heading",
                               "props": {"text": "# Workbench"}})];
    if let Some((text, tone)) = line {
        // The Engines value announces the wake and the awake state; this line the rest.
        let live = !(text == hideout_workbench::route_local::warm::words::WAKING || tone == "off");
        kids.push(json!({"type": "value", "id": "wb-local",
                         "props": {"value": text, "tone": tone, "live": live}}));
    }
    kids.push(json!({"type": "label", "id": "wb-lead",
         "props": {"text": "Start a conversation with Claude about a folder on this PC."}}));
    kids.push(engines::section(
        r,
        reserved,
        gaming,
        "Claude",
        Some(&SleepView { state, setting: s }),
    ));
    kids.push(long::section(
        &Long::default(),
        hold,
        &long::Folders::default(),
    ));
    json!({"type": "column", "id": "workbench", "children": kids})
}

fn line(w: &Warmth, long: bool) -> Option<(String, &'static str)> {
    w.line(false, None, long).map(|l| (l.text, l.tone))
}

fn workbench_pages() -> Vec<(&'static str, Value)> {
    let ready = Readiness::Ready;
    let ten = setting(600, false);
    let model = || Warmth::Ready {
        model: MODEL.into(),
    };
    vec![
        (
            "asleep",
            workbench(None, &ready, Some(Sleep::Asleep), &ten, Hold::None),
        ),
        (
            "awake",
            workbench(
                line(&model(), false),
                &ready,
                Some(Sleep::Awake),
                &ten,
                Hold::None,
            ),
        ),
        (
            "waking",
            workbench(
                line(&Warmth::Starting, false),
                &ready,
                Some(Sleep::Waking),
                &ten,
                Hold::None,
            ),
        ),
        (
            "still_waking",
            workbench(
                line(&Warmth::Starting, true),
                &ready,
                Some(Sleep::Waking),
                &ten,
                Hold::None,
            ),
        ),
        (
            "hand_value",
            workbench(
                None,
                &ready,
                Some(Sleep::Asleep),
                &setting(45, false),
                Hold::None,
            ),
        ),
        (
            "damaged",
            workbench(
                None,
                &ready,
                Some(Sleep::Asleep),
                &setting(600, true),
                Hold::None,
            ),
        ),
        (
            "gaming",
            workbench(
                line(&Warmth::Gaming, false),
                &ready,
                None,
                &ten,
                Hold::Gaming,
            ),
        ),
    ]
}

/// A conversation with one finished turn, its engine running, a second message just sent.
fn after_a_reply() -> Conversation {
    let mut c = Conversation::new(FOLDER.into(), "Claude", "default");
    c.model_name = Some(MODEL.into());
    transcript::fold(
        &mut c,
        &[
            prompt_line("Add a second line to hello.txt."),
            opened_line("s1", "new", Some("default")),
            json!({"dir": "in", "kind": "update", "session": "s1", "update":
                {"sessionUpdate": "agent_message_chunk",
                 "content": {"type": "text", "text": "Done: hello.txt has a second line."}}}),
            end_line(&TurnEnd::Stopped("end_turn".into())),
        ],
    );
    c.phase = Phase::Ready;
    c.engine_live = true;
    // The real case always has a reading: the size the server says is loaded.
    c.thread.usage = Some(Usage {
        used: Some(42_286),
        size: Some(262_144),
        cost: None,
    });
    c.send("Now add a third line.");
    c
}

fn conversation_pages() -> Vec<(&'static str, Value)> {
    let waiting = |words: &str| {
        let mut c = after_a_reply();
        c.phase = Phase::Starting;
        c.preparing = Some(words.into());
        c
    };
    let mut gaming = waiting(wake::WAKING);
    gaming.refused(Failure::Gaming);
    gaming.engine_live = false;
    let mut ready_check = waiting(wake::WAKING);
    ready_check.refused(Failure::ReadyCheck);
    vec![
        ("conv_waking", page(&waiting(wake::WAKING))),
        ("conv_still_waking", page(&waiting(wake::STILL_WAKING_TURN))),
        ("conv_gaming", page(&gaming)),
        ("conv_ready_check", page_from(&ready_check, 0)),
        ("new_conv_waking", new_conversation()),
    ]
}

/// The new conversation's page with the local route waking: the app's own draft page, the
/// status line placed where `Service::draft_tree` puts it (after the route's line).
fn new_conversation() -> Value {
    let dir = scratch("new");
    let s = Service::new(Store::open(&dir).0, Engine::claude_local(MODEL), "i1");
    let mut tree = s.draft_tree(Some(FOLDER));
    let (text, tone) = line(&Warmth::Starting, false).unwrap();
    let at = tree["children"]
        .as_array()
        .unwrap()
        .iter()
        .position(|c| c["id"] == "wb-route")
        .unwrap()
        + 1;
    tree["children"].as_array_mut().unwrap().insert(
        at,
        json!({"type": "value", "id": "wb-local", "props":
            {"value": text, "tone": tone, "live": true}}),
    );
    let _ = std::fs::remove_dir_all(&dir);
    tree
}

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-sleepvec-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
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

fn words(n: &Value, out: &mut Vec<(String, String, String)>) {
    let id = n["id"].as_str().unwrap_or_default().to_string();
    let kind = n["type"].as_str().unwrap_or_default().to_string();
    for k in ["text", "label", "value", "hint", "send"] {
        if let Some(t) = n["props"][k].as_str() {
            out.push((id.clone(), kind.clone(), t.to_string()));
        }
    }
    for c in n["children"].as_array().into_iter().flatten() {
        words(c, out);
    }
}

#[test]
fn the_sleep_pages_pass_the_contract_and_are_kept_for_the_hubs_render_tests() {
    let mut kept = serde_json::Map::new();
    for (name, tree) in all() {
        hideout_contract::panel::validate(&panel(&tree), &hideout_contract::panel::LIMITS)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        kept.insert(name.into(), tree);
    }
    let v = json!({
        "reply": {"panel": "none", "text": ""},
        "pages": kept,
        // What the page answers when a save fails: the hub puts the box back and says it.
        "refusals": {
            "save_locked": long::save_locked_words(Path::new(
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
fn the_rows_sit_under_test_in_the_plans_order_and_say_what_the_plan_says() {
    for (name, tree) in workbench_pages() {
        let section = find(&tree, "wb-engines").unwrap();
        let ids: Vec<&str> = section["children"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["id"].as_str())
            .collect();
        let at = |id: &str| ids.iter().position(|i| *i == id);
        let (buttons, choice, note) = (
            at("wb-engine-buttons").unwrap(),
            at(sleep::CHOICE).unwrap(),
            at(sleep::NOTE).unwrap(),
        );
        assert!(buttons < choice && choice < note, "{name}: {ids:?}");
        // The damaged line is between the two, and only on the damaged page.
        assert_eq!(at(sleep::DAMAGED).is_some(), name == "damaged", "{name}");
        if let Some(d) = at(sleep::DAMAGED) {
            assert!(choice < d && d < note, "{name}");
        }
        // Long conversations follows Engines, as before.
        let top = tree["children"].as_array().unwrap();
        let engines_at = top.iter().position(|c| c["id"] == "wb-engines").unwrap();
        assert_eq!(top[engines_at + 1]["id"], "wb-lc", "{name}");
        let c = find(&tree, sleep::CHOICE).unwrap();
        assert_eq!(c["type"], "choice");
        assert_eq!(
            c["props"]["label"],
            "Claude on this PC sleeps when unused for"
        );
    }
    let by = |n: &str| {
        workbench_pages()
            .into_iter()
            .find(|(k, _)| *k == n)
            .unwrap()
            .1
    };
    let value = |t: &Value| find(t, "wb-engine-local").unwrap()["props"]["value"].clone();
    assert_eq!(value(&by("asleep")), "Ready, asleep");
    assert_eq!(value(&by("awake")), "Ready, awake");
    assert_eq!(value(&by("waking")), "Ready, waking…");
    assert_eq!(value(&by("still_waking")), "Ready, waking…");
    assert_eq!(
        value(&by("gaming")),
        "Paused",
        "no sleep word under Gaming mode"
    );
    // The line of the local route.
    let local = |n: &str| find(&by(n), "wb-local").map(|l| l["props"]["value"].clone());
    assert_eq!(local("asleep"), None, "no line while asleep");
    assert_eq!(
        local("awake"),
        Some(json!("Claude on this PC is awake: qwen/qwen4-35b-a3b."))
    );
    assert_eq!(local("waking"), Some(json!(wake::WAKING)));
    assert_eq!(local("still_waking"), Some(json!(wake::STILL_WAKING)));
    // The box reads what the file says, in its place in the list.
    let hand = by("hand_value");
    let c = find(&hand, sleep::CHOICE).unwrap();
    assert_eq!(c["props"]["value"], "45 seconds");
    assert_eq!(c["props"]["options"][1], "45 seconds");
    let dmg = by("damaged");
    assert_eq!(
        find(&dmg, sleep::DAMAGED).unwrap()["props"]["text"],
        "The saved sleep time couldn't be used, so Claude on this PC sleeps when unused for 10 \
         minutes. Pick a time above to save it again."
    );
    assert_eq!(
        find(&dmg, sleep::DAMAGED).unwrap()["props"]["tone"],
        "attention"
    );
    assert_eq!(
        find(&dmg, sleep::CHOICE).unwrap()["props"]["value"],
        "10 minutes"
    );
}

#[test]
fn the_conversation_pages_say_the_wake_and_the_refusals_with_the_next_step() {
    let pages: std::collections::HashMap<_, _> = conversation_pages().into_iter().collect();
    let state = |p: &str| find(&pages[p], "wb-state").unwrap()["props"]["value"].clone();
    assert_eq!(state("conv_waking"), wake::WAKING);
    assert_eq!(state("conv_still_waking"), wake::STILL_WAKING_TURN);
    for p in ["conv_waking", "conv_still_waking"] {
        assert!(find(&pages[p], "wb-stop").is_some(), "{p}: Stop is there");
        assert!(find(&pages[p], "wb-context").is_some(), "{p}");
        assert!(
            find(&pages[p], "wb-context").unwrap()["props"]["text"]
                .as_str()
                .unwrap()
                .contains("42,286 of 262,144"),
            "{p}: a real reading"
        );
    }
    // Gaming: the existing words and Retry, no waking line.
    assert_eq!(state("conv_gaming"), "Not running");
    assert_eq!(
        find(&pages["conv_gaming"], "t1-why").unwrap()["props"]["text"],
        "Paused while you're gaming. Turn off Gaming mode in the tray menu, then press Retry."
    );
    assert!(find(&pages["conv_gaming"], "t1-retry").is_some());
    // The check: the new words and Retry, the earlier turn intact.
    let why = find(&pages["conv_ready_check"], "t1-why").unwrap()["props"]["text"].clone();
    assert!(
        why.as_str()
            .unwrap()
            .starts_with("The app hit a problem while getting Claude on this PC ready"),
        "{why}"
    );
    assert!(find(&pages["conv_ready_check"], "t1-retry").is_some());
    assert!(
        find(&pages["conv_ready_check"], "t0-you").is_some(),
        "earlier turn"
    );
    // The new conversation's page.
    assert_eq!(
        find(&pages["new_conv_waking"], "wb-local").unwrap()["props"]["value"],
        wake::WAKING
    );
    for (name, tree) in pages {
        let mut w = Vec::new();
        words(&tree, &mut w);
        assert!(
            !w.iter()
                .any(|(_, _, t)| t.contains("first load can take") || t.contains("Starting local")),
            "{name}"
        );
    }
}

#[test]
fn the_pages_say_only_what_they_may() {
    for (name, tree) in all() {
        let mut w = Vec::new();
        words(&tree, &mut w);
        for (id, kind, text) in &w {
            // The conversation's own text is the user's and Claude's; the app's lines are
            // checked: a banned word is never one of the app's own.
            if matches!(id.as_str(), "t0-you" | "t1-you" | "t0-reply" | "wb-title") {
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
                "token",
                "daemon",
            ] {
                let hit = lower
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|x| x == banned)
                    || (banned.contains(' ') && lower.contains(banned));
                // The context line's unit is the app's established word.
                if banned == "token" && id == "wb-context" {
                    continue;
                }
                assert!(!hit, "{name} {id} ({kind}): {text:?}");
            }
            assert!(
                !lower.contains("asleep") || name != "gaming",
                "{name}: a sleep word under Gaming mode"
            );
        }
        // Each choice's words: the accessible name is the label and its value.
        if let Some(n) = find(&tree, sleep::CHOICE) {
            assert!(n["props"]["label"].as_str().is_some_and(|l| !l.is_empty()));
            assert!(n["props"]["options"]
                .as_array()
                .unwrap()
                .iter()
                .any(|o| o == &n["props"]["value"]));
        }
    }
}
