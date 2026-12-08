//! The Undo rows' states (plan A3 S4, §4.2 J) as the hub draws them, checked against the panel
//! contract and kept as `hideout-panels/tests/vectors/workbench-undo.json` for the hub's render
//! tests (hideout-shell `workbench_undo_tests.rs`). Each page is a conversation folded from
//! transcript lines (an edit announced, asked, allowed and completed), its Undo row set as the
//! app sets it from the journal. `HIDEOUT_BLESS=1` writes the file again; otherwise it must match.
//!
//! What must hold: every page passes the contract's checks; Hideout's own words never say
//! module, plugin, provider, runner, vendor, adapter, ACP, session or Thicket; every refusal says
//! what to do next; each button's words are its accessible name and hand the keyboard to the
//! step's line; the row sits under the step's card.

use std::path::PathBuf;

use hideout_acp::model::{Answer, Modes, TurnEnd};
use hideout_workbench::conversation::{Conversation, Phase};
use hideout_workbench::page::page;
use hideout_workbench::transcript::{self, end_line, opened_line, prompt_line};
use hideout_workbench::undo::{Reason, Refusal, StepState, StepView, Why};
use serde_json::{json, Value};

const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-undo.json";
const FOLDER: &str = r"C:\dev\fox-den";
const FILE: &str = r"C:\dev\fox-den\hello.txt";
/// The file Claude creates, in the "undone_new_file" page.
const NEW_FILE: &str = r"C:\dev\fox-den\notes.txt";
const MODEL: &str = "qwen/qwen4-35b-a3b";

fn update(u: Value) -> Value {
    json!({"dir": "in", "kind": "update", "session": "s1", "update": u})
}

fn text(t: &str) -> Value {
    update(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": t}}))
}

/// The step: an edit of hello.txt, or (`created`) a new notes.txt.
struct Step {
    file: &'static str,
    title: &'static str,
    prompt: &'static str,
    diff: Value,
}

fn step(created: bool) -> Step {
    if created {
        Step {
            file: NEW_FILE,
            title: "Write notes.txt",
            prompt: "Start a notes.txt with a first note.",
            diff: json!([{"type": "diff", "path": NEW_FILE, "oldText": null,
                          "newText": "First note.\n"}]),
        }
    } else {
        Step {
            file: FILE,
            title: "Edit hello.txt",
            prompt: "Add a second line to hello.txt.",
            diff: json!([{"type": "diff", "path": FILE, "oldText": "hello\n",
                          "newText": "hello\nand a second line\n"}]),
        }
    }
}

fn lines(s: &Step) -> Vec<Value> {
    vec![
        prompt_line(s.prompt),
        opened_line("s1", "new", Some("default")),
        text("I'll do that."),
        update(
            json!({"sessionUpdate": "tool_call", "toolCallId": "t-write",
                      "title": s.title, "kind": "edit", "status": "pending",
                      "content": s.diff, "locations": [{"path": s.file}]}),
        ),
        json!({"dir": "in", "kind": "permission", "session": "s1", "ticket": 1, "params": {
        "sessionId": "s1",
        "toolCall": {"toolCallId": "t-write", "title": s.title, "kind": "edit",
                     "content": s.diff},
        "options": [
            {"optionId": "a1", "name": "Allow", "kind": "allow_once"},
            {"optionId": "a2", "name": "Always allow edits in this folder",
             "kind": "allow_always"},
            {"optionId": "r1", "name": "Reject", "kind": "reject_once"}
        ]}}),
        transcript::answer_line(1, "t-write", &Answer::Selected("a1".into())),
        update(
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t-write",
                      "status": "completed"}),
        ),
        text("Done."),
        end_line(&TurnEnd::Stopped("end_turn".into())),
    ]
}

fn modes() -> Option<Modes> {
    Modes::from_session(&json!({"modes": {"currentModeId": "default",
        "availableModes": [{"id": "default", "name": "Manual"},
                           {"id": "acceptEdits", "name": "Accept edits"},
                           {"id": "plan", "name": "Plan"}]}}))
}

/// The conversation with its step's row in `state`, refused with `refusal`.
fn with(state: StepState, refusal: Option<Refusal>) -> Conversation {
    of(false, state, refusal)
}

/// The same, for the edit (`created`: a new file) the row is about.
fn of(created: bool, state: StepState, refusal: Option<Refusal>) -> Conversation {
    let s = step(created);
    let mut c = Conversation::new(FOLDER.into(), "Claude", "default");
    c.model_name = Some(MODEL.into());
    transcript::fold(&mut c, &lines(&s));
    c.phase = Phase::Ready;
    c.engine_live = true;
    c.modes = modes();
    let name = s.file.rsplit('\\').next().unwrap_or_default().to_string();
    c.undo.insert(
        "t-write".into(),
        StepView {
            state,
            name,
            files: 1,
            refusal,
        },
    );
    c
}

fn conversations() -> Vec<(&'static str, Conversation)> {
    let undone = StepState::Undone {
        created: false,
        redo: true,
    };
    let mut running = with(StepState::Ready, Some(Refusal::Running { redo: false }));
    running.thread.send("Now add a third line.");
    running.phase = Phase::Working;
    let file = || PathBuf::from(FILE);
    vec![
        ("undo_ready", with(StepState::Ready, None)),
        ("undone", with(undone.clone(), None)),
        (
            "undone_new_file",
            of(
                true,
                StepState::Undone {
                    created: true,
                    redo: true,
                },
                None,
            ),
        ),
        (
            "undone_no_redo",
            with(
                StepState::Undone {
                    created: false,
                    redo: false,
                },
                None,
            ),
        ),
        ("redone", with(StepState::Redone, None)),
        (
            "undo_refused_drift",
            with(
                StepState::Ready,
                Some(Refusal::Drift {
                    redo: false,
                    path: file(),
                }),
            ),
        ),
        (
            "undo_show_file_failed",
            with(
                StepState::Ready,
                Some(Refusal::RevealFailed {
                    redo: false,
                    path: file(),
                }),
            ),
        ),
        (
            "undo_refused_gone",
            with(
                StepState::Ready,
                Some(Refusal::Gone {
                    redo: false,
                    path: file(),
                }),
            ),
        ),
        (
            "redo_refused_drift",
            with(
                undone.clone(),
                Some(Refusal::Drift {
                    redo: true,
                    path: file(),
                }),
            ),
        ),
        (
            "redo_refused_gone",
            with(
                undone.clone(),
                Some(Refusal::Gone {
                    redo: true,
                    path: file(),
                }),
            ),
        ),
        ("undo_refused_running", running),
        (
            "undo_write_failed",
            with(
                StepState::Ready,
                Some(Refusal::WriteFailed {
                    redo: false,
                    path: file(),
                    reason: Reason::Busy,
                }),
            ),
        ),
        (
            "undo_write_failed_full",
            with(
                StepState::Ready,
                Some(Refusal::WriteFailed {
                    redo: false,
                    path: file(),
                    reason: Reason::Full,
                }),
            ),
        ),
        ("undo_no_copy", with(StepState::NoCopy(Why::Unknown), None)),
        (
            "undo_no_copy_outside",
            with(
                StepState::NoCopy(Why::Outside {
                    folder: "fox-den".into(),
                }),
                None,
            ),
        ),
        (
            "undo_no_copy_too_big",
            with(StepState::NoCopy(Why::TooBig), None),
        ),
        (
            "undo_no_copy_dropped",
            with(StepState::NoCopy(Why::Dropped), None),
        ),
    ]
}

fn panel(tree: &Value) -> hideout_contract::panel::Panel {
    serde_json::from_value(
        json!({"id": "workbench", "slot": "page", "title": "Workbench", "icon": "chat", "tree": tree}),
    )
    .unwrap()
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

fn ids(n: &Value, out: &mut Vec<String>) {
    if let Some(i) = n["id"].as_str() {
        out.push(i.to_string());
    }
    for c in n["children"].as_array().into_iter().flatten() {
        ids(c, out);
    }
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
fn the_undo_pages_pass_the_contract_and_say_only_what_they_may() {
    let mut kept = serde_json::Map::new();
    for (name, c) in conversations() {
        let tree = page(&c);
        hideout_contract::panel::validate(&panel(&tree), &hideout_contract::panel::LIMITS)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let mut w = Vec::new();
        words(&tree, &mut w);
        for (id, kind, text) in &w {
            let lower = text.to_lowercase();
            for banned in [
                "module", "plugin", "provider", "runner", "vendor", "adapter", "acp", "session",
                "thicket",
            ] {
                assert!(
                    !lower
                        .split(|c: char| !c.is_alphanumeric())
                        .any(|x| x == banned),
                    "{name} {id} ({kind}): {text:?}"
                );
            }
        }
        kept.insert(name.to_string(), tree);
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
fn the_row_sits_under_the_card_and_its_buttons_hand_the_keyboard_to_its_line() {
    for (name, c) in conversations() {
        let tree = page(&c);
        let mut all = Vec::new();
        ids(&tree, &mut all);
        // Turn 0: the reply's start (item 0), the step's line (1), its card (2).
        let card = all.iter().position(|i| i == "t0-2").expect("the card");
        let row = all
            .iter()
            .position(|i| i.starts_with("t0-2-u-undo") || i == "t0-2-u-line")
            .unwrap_or_else(|| panic!("{name}: no row in {all:?}"));
        assert!(row > card, "{name}: the row comes after the card");
        for b in ["t0-2-u-undo", "t0-2-u-redo", "t0-2-u-show"] {
            if let Some(n) = find(&tree, b) {
                assert_eq!(n["props"]["focus_after"], "t0-2-u-line", "{name}");
                assert!(!n["props"]["label"].as_str().unwrap().is_empty());
            }
        }
    }
}

#[test]
fn each_state_shows_its_buttons_and_its_line() {
    let pages: std::collections::HashMap<&str, Value> = conversations()
        .into_iter()
        .map(|(n, c)| (n, page(&c)))
        .collect();
    let label = |p: &str, id: &str| {
        find(&pages[p], id).map(|n| n["props"]["label"].as_str().unwrap().to_string())
    };
    let line = |p: &str| {
        let n = find(&pages[p], "t0-2-u-line").unwrap();
        n["props"]["value"]
            .as_str()
            .or(n["props"]["text"].as_str())
            .unwrap()
            .to_string()
    };
    assert_eq!(label("undo_ready", "t0-2-u-undo").as_deref(), Some("Undo"));
    assert!(find(&pages["undo_ready"], "t0-2-u-line").is_none());
    assert_eq!(label("undone", "t0-2-u-redo").as_deref(), Some("Redo"));
    assert_eq!(
        line("undone"),
        "Undone. hello.txt is back to how it was before Claude's edit."
    );
    assert_eq!(
        line("undone_new_file"),
        "Undone. notes.txt is removed; Claude had created it."
    );
    assert_eq!(
        line("undone_no_redo"),
        "Undone. hello.txt is back to how it was before Claude's edit. Redo isn't available: there was no room to keep Claude's version."
    );
    assert!(find(&pages["undone_no_redo"], "t0-2-u-redo").is_none());
    assert_eq!(line("redone"), "Claude's edit to hello.txt is back.");
    assert_eq!(label("redone", "t0-2-u-undo").as_deref(), Some("Undo"));
    assert_eq!(
        label("undo_refused_drift", "t0-2-u-show").as_deref(),
        Some("Show file")
    );
    assert!(line("undo_refused_drift").contains("Press Show file"));
    assert_eq!(
        label("undo_refused_drift", "t0-2-u-undo").as_deref(),
        Some("Undo"),
        "the press checks again"
    );
    assert_eq!(
        line("undo_show_file_failed"),
        format!("Hideout couldn't open Explorer. The file is at {FILE}.")
    );
    assert!(line("redo_refused_drift").contains("so Redo can't bring Claude's edit back safely"));
    assert!(line("redo_refused_gone").contains("Ask Claude to make the edit again"));
    assert!(line("undo_write_failed_full").contains("Free some space on it"));
    assert!(line("undo_no_copy_outside").contains("is outside fox-den"));
    assert!(line("undo_no_copy_too_big").contains("too big"));
    assert!(line("undo_no_copy_dropped").contains("newer edits needed the room"));
    assert!(line("undo_refused_gone").contains("Ask Claude to make it again"));
    assert!(line("undo_refused_running").contains("then press Undo"));
    assert!(line("undo_write_failed").contains("then press Undo again"));
    assert!(line("undo_no_copy").contains("Ask Claude to change it back"));
    assert!(find(&pages["undo_no_copy"], "t0-2-u-undo").is_none());
    for p in [
        "undo_refused_drift",
        "undo_show_file_failed",
        "undo_refused_gone",
        "redo_refused_drift",
        "redo_refused_gone",
        "undo_write_failed",
        "undo_write_failed_full",
    ] {
        assert_eq!(
            find(&pages[p], "t0-2-u-line").unwrap()["props"]["tone"],
            "attention",
            "{p}"
        );
    }
}
