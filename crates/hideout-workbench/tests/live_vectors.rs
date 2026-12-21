//! The live conversations' states (plan A3 S3, §4.2 E and the restart path) as the hub draws
//! them, checked against the panel contract and kept as
//! `hideout-panels/tests/vectors/workbench-live.json` for the hub's render tests (hideout-shell
//! `workbench_live_tests.rs`). Each page is folded from transcript lines the way the app reads
//! a conversation back ([`transcript::fold`]); the live ones then take the phase the app gives
//! them. `HIDEOUT_BLESS=1` writes the file again; otherwise it must match.
//!
//! What must hold: every page passes the contract's checks; Hideout's own words never say
//! module, plugin, provider, runner, vendor, adapter, ACP, session or Thicket; every refusal and
//! every state that needs the user says what to do next; each button's accessible name is its
//! words; a working or starting page has Stop, a page at rest has none.

use std::path::PathBuf;

use hideout_acp::model::{Answer, EngineFilesWhy, Failure, Modes, TurnEnd, INTERRUPTED};
use hideout_workbench::conversation::{Conversation, Phase};
use hideout_workbench::page::page;
use hideout_workbench::service::{Engine, Service};
use hideout_workbench::store::Store;
use hideout_workbench::transcript::{self, end_line, opened_line, prompt_line};
use serde_json::{json, Value};

const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-live.json";
const FOLDER: &str = r"C:\dev\fox-den";
const MODEL: &str = "qwen/qwen4-35b-a3b";

fn update(u: Value) -> Value {
    json!({"dir": "in", "kind": "update", "session": "s1", "update": u})
}

fn text(t: &str) -> Value {
    update(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": t}}))
}

fn card(ticket: u64) -> Value {
    json!({"dir": "in", "kind": "permission", "session": "s1", "ticket": ticket, "params": {
    "sessionId": "s1",
    "toolCall": {"toolCallId": "t-write", "title": "Write hello.txt", "kind": "edit",
        "content": [{"type": "diff", "path": r"C:\dev\fox-den\hello.txt",
                     "oldText": "hello\n", "newText": "hello\nand a second line\n"}]},
    "options": [
        {"optionId": "a1", "name": "Allow", "kind": "allow_once"},
        {"optionId": "a2", "name": "Always allow edits in this folder", "kind": "allow_always"},
        {"optionId": "r1", "name": "Reject", "kind": "reject_once"},
        {"optionId": "r2", "name": "Never allow", "kind": "reject_always"}
    ]}})
}

fn answer(ticket: u64, option: &str) -> Value {
    transcript::answer_line(ticket, "t-write", &Answer::Selected(option.into()))
}

/// A conversation read from `lines`, its engine running (`live`) or not.
fn folded(lines: &[Value], live: Option<Phase>) -> Conversation {
    let mut c = Conversation::new(FOLDER.into(), "Claude", "default");
    c.model_name = Some(MODEL.into());
    transcript::fold(&mut c, lines);
    if let Some(p) = live {
        c.phase = p;
        c.engine_live = true;
        c.modes = Modes::from_session(&json!({"modes": {"currentModeId": "default",
            "availableModes": [{"id": "default", "name": "Manual"},
                               {"id": "acceptEdits", "name": "Accept edits"},
                               {"id": "plan", "name": "Plan"}]}}));
    } else if c.session.is_some() {
        c.phase = Phase::Closed;
    }
    c
}

fn first() -> Vec<Value> {
    vec![
        prompt_line("Add a second line to hello.txt."),
        opened_line("s1", "new", Some("default")),
    ]
}

fn conversations() -> Vec<(&'static str, Conversation)> {
    let mut working = first();
    working.push(text("I'll read hello.txt first, then add the line."));
    let mut waiting = working.clone();
    waiting.push(card(1));
    let mut allowed = waiting.clone();
    allowed.push(answer(1, "a1"));
    allowed.push(text("Done: hello.txt has a second line."));
    allowed.push(end_line(&TurnEnd::Stopped("end_turn".into())));
    let mut stopped = waiting.clone();
    stopped.push(json!({"dir": "out", "kind": "stop"}));
    stopped.push(end_line(&TurnEnd::Stopped("cancelled".into())));
    let mut interrupted = waiting.clone();
    interrupted.push(end_line(&TurnEnd::Stopped(INTERRUPTED.into())));
    // (#2117) The Allowed step was running when Hideout closed: a file change, a command, a read.
    let running = |id: &str, kind: &str, title: &str, extra: Value| {
        let mut u = json!({"sessionUpdate": "tool_call_update", "toolCallId": id,
                           "title": title, "kind": kind, "status": "in_progress"});
        for (k, v) in extra.as_object().into_iter().flatten() {
            u[k] = v.clone();
        }
        update(u)
    };
    let mut open_file = waiting.clone();
    open_file.push(answer(1, "a1"));
    open_file.push(running(
        "t-write",
        "edit",
        "Write hello.txt",
        json!({"content": [{"type": "diff", "path": r"C:\dev\fox-den\src\hello.txt",
                            "oldText": null, "newText": "hello\n"}]}),
    ));
    open_file.push(end_line(&TurnEnd::Stopped(INTERRUPTED.into())));
    let mut open_command = first();
    open_command.push(running(
        "t-run",
        "execute",
        "Run npm test",
        json!({"rawInput": {"command": "npm test"}}),
    ));
    open_command.push(end_line(&TurnEnd::Stopped(INTERRUPTED.into())));
    let mut open_read = first();
    open_read.push(running("t-run", "read", "Read notes.txt", json!({})));
    open_read.push(end_line(&TurnEnd::Stopped(INTERRUPTED.into())));
    let mut resume_refused = allowed.clone();
    resume_refused.push(prompt_line("Now add a third line."));
    resume_refused.push(end_line(&TurnEnd::Failed(Failure::ResumeRefused)));
    let mut engine_stopped = working.clone();
    engine_stopped.push(end_line(&TurnEnd::Failed(Failure::EngineStopped)));

    // (#2015) A start that failed on the engine's files, one page per check that failed.
    let files = |why: EngineFilesWhy| {
        let mut l = first();
        l.push(end_line(&TurnEnd::Failed(Failure::EngineFiles(why))));
        l
    };
    let no_folder = files(EngineFilesWhy::NoFolder);
    let no_program = files(EngineFilesWhy::NoProgram);
    let saved_gone = files(EngineFilesWhy::SavedGone);
    let blocked = files(EngineFilesWhy::Blocked);
    let not_pinned = files(EngineFilesWhy::NotPinned);
    let changed = files(EngineFilesWhy::Changed {
        file: "claude.exe".into(),
    });
    let cant_start = files(EngineFilesWhy::CantStart);

    let mut starting = Conversation::new(FOLDER.into(), "Claude", "default");
    starting.model_name = Some(MODEL.into());
    transcript::fold(
        &mut starting,
        &[prompt_line("Add a second line to hello.txt.")],
    );
    starting.phase = Phase::Starting;
    let mut room = starting.clone();
    room.waiting_room = true;
    vec![
        ("live_starting", starting),
        ("live_waiting_room", room),
        ("live_working", folded(&working, Some(Phase::Working))),
        ("live_card_file", folded(&waiting, Some(Phase::Working))),
        ("live_card_allowed", folded(&allowed, Some(Phase::Ready))),
        ("live_card_stopped", folded(&stopped, Some(Phase::Ready))),
        ("after_restart_closed", folded(&allowed, None)),
        ("after_restart_interrupted", folded(&interrupted, None)),
        ("after_restart_open_file", folded(&open_file, None)),
        ("after_restart_open_command", folded(&open_command, None)),
        ("after_restart_open_read", folded(&open_read, None)),
        ("resume_refused", folded(&resume_refused, None)),
        ("engine_stopped", folded(&engine_stopped, None)),
        ("engine_files_no_folder", folded(&no_folder, None)),
        ("engine_files_no_program", folded(&no_program, None)),
        ("engine_files_saved_gone", folded(&saved_gone, None)),
        ("engine_files_blocked", folded(&blocked, None)),
        ("engine_files_not_pinned", folded(&not_pinned, None)),
        ("engine_files_changed", folded(&changed, None)),
        ("engine_files_cant_start", folded(&cant_start, None)),
    ]
}

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-livevec-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The Workbench page while the GPU is set aside for a game.
fn workbench_reserved() -> Value {
    // A store of its own per call: the tests run at once, and a second store in one folder
    // would read as another Workbench's.
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = scratch(&format!("reserved-{n}"));
    let mut s = Service::new(
        Store::open(&dir).0,
        Engine::claude_local("qwen/qwen4-35b-a3b"),
        "i1",
    );
    s.set_reserved(true);
    let tree = s.page_tree();
    let _ = std::fs::remove_dir_all(&dir);
    tree
}

fn all() -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = conversations()
        .into_iter()
        .map(|(n, c)| (n.to_string(), page(&c)))
        .collect();
    out.push(("workbench_reserved".into(), workbench_reserved()));
    out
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
fn the_live_pages_pass_the_contract_and_say_only_what_they_may() {
    let mut kept = serde_json::Map::new();
    for (name, tree) in all() {
        hideout_contract::panel::validate(&panel(&tree), &hideout_contract::panel::LIMITS)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let mut w = Vec::new();
        words(&tree, &mut w);
        for (id, kind, text) in &w {
            let lower = text.to_lowercase();
            for banned in [
                "module", "plugin", "provider", "runner", "vendor", "adapter", "acp", "session",
                "thicket", "hash", "grant", "token", "sdk", "hub", "vram", "lm",
            ] {
                assert!(
                    !lower
                        .split(|c: char| !c.is_alphanumeric())
                        .any(|x| x == banned),
                    "{name} {id} ({kind}): {text:?}"
                );
            }
        }
        kept.insert(name, tree);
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
fn stop_shows_while_a_reply_runs_or_starts_and_the_marks_follow() {
    use hideout_workbench::service::RowMark;
    for (name, c) in conversations() {
        let busy = matches!(c.phase, Phase::Working | Phase::Starting);
        assert_eq!(find(&page(&c), "wb-stop").is_some(), busy, "{name}");
        let want = if c.thread.waiting() > 0 {
            RowMark::Waits
        } else if busy && !c.waiting_room {
            RowMark::Working
        } else {
            RowMark::None
        };
        assert_eq!(RowMark::of(&c), want, "{name}");
    }
}

#[test]
fn the_restart_and_refusal_lines_say_what_to_do_next() {
    let pages: std::collections::HashMap<String, Value> = all().into_iter().collect();
    let says = |page: &str, id: &str| -> String {
        let p = &find(&pages[page], id).unwrap()["props"];
        p["text"]
            .as_str()
            .or_else(|| p["value"].as_str())
            .unwrap()
            .to_string()
    };
    assert!(says("after_restart_interrupted", "t0-closed").contains("Send a message"));
    assert!(says("after_restart_interrupted", "t0-1-answer").contains("Send your message again"));
    // (#2117) A step that was running says it may not have finished, with the way to look.
    assert_eq!(
        says("after_restart_open_file", "t0-2"),
        "May not have finished: Changes to hello.txt"
    );
    assert!(says("after_restart_open_file", "t0-closed").contains("Send a message to continue"));
    assert!(says("after_restart_open_command", "t0-0-o-line").contains("Press Show folder to look"));
    assert_eq!(
        says("after_restart_open_read", "t0-0"),
        "Stopped when Hideout closed: Read notes.txt"
    );
    assert!(says("resume_refused", "t1-why").contains("Start a new conversation"));
    assert!(find(&pages["resume_refused"], "t1-retry").is_none());
    assert!(find(&pages["engine_stopped"], "t0-retry").is_some());
    // A refusal's status line isn't "Ready" under it (review 1761 S8).
    let state = find(&pages["engine_stopped"], "wb-state").unwrap()["props"]["value"].clone();
    assert_eq!(state, "Not running");
    let room = find(&pages["live_waiting_room"], "wb-state").unwrap()["props"]["value"].clone();
    assert!(
        room.as_str().unwrap().contains("press Stop in one of them"),
        "{room}"
    );
    // After a restart that cut a reply, nothing runs: not "Closed to save memory" (review 1764
    // M2); a clean restart keeps it.
    let state = |page: &str| find(&pages[page], "wb-state").unwrap()["props"]["value"].clone();
    assert_eq!(state("after_restart_interrupted"), "Not running");
    assert_eq!(
        state("after_restart_closed"),
        "Closed to save memory. Send a message to pick it up again."
    );
    // The page says which model runs (plan §4.2 G).
    assert_eq!(
        find(&pages["live_working"], "wb-model").unwrap()["props"]["text"],
        "Model: qwen/qwen4-35b-a3b"
    );
}

/// (#2015) A start that failed on the engine's files says which check failed and what to do
/// next; the line is the turn's one failure line, and nothing in it is a file name or a path.
#[test]
fn an_engine_start_that_fails_says_what_to_do_next() {
    let pages: std::collections::HashMap<String, Value> = all().into_iter().collect();
    let mut lines = Vec::new();
    for (name, next) in [
        ("engine_files_no_folder", "ask whoever set up Hideout"),
        ("engine_files_no_program", "ask whoever set up Hideout"),
        ("engine_files_saved_gone", "back in that folder"),
        ("engine_files_blocked", "security software"),
        ("engine_files_not_pinned", "Update or reinstall Hideout"),
        ("engine_files_changed", "matching files"),
        ("engine_files_cant_start", "restart Hideout"),
    ] {
        let mut w = Vec::new();
        words(&pages[name], &mut w);
        let why = w
            .iter()
            .find(|(id, _, _)| id == "t0-why")
            .unwrap_or_else(|| panic!("{name}: no failure line in {w:?}"));
        assert!(
            why.2.contains("your message wasn't sent"),
            "{name}: {}",
            why.2
        );
        assert!(why.2.contains(next), "{name}: {}", why.2);
        // Reinstalling Hideout doesn't bring Claude's program: only a cause it can fix (this
        // build has no pins) sends the user there.
        if name != "engine_files_not_pinned" {
            assert!(
                !why.2.to_lowercase().contains("reinstall"),
                "{name}: {}",
                why.2
            );
        }
        assert!(why.2.contains("Retry"), "{name}: {}", why.2);
        assert!(
            !why.2.contains("claude.exe") && !why.2.contains('\\'),
            "{}",
            why.2
        );
        lines.push(why.2.clone());
        assert!(find(&pages[name], "t0-retry").is_some(), "{name}");
        let state = find(&pages[name], "wb-state").unwrap()["props"]["value"].clone();
        assert_eq!(state, "Not running", "{name}");
    }
    lines.sort();
    lines.dedup();
    // No folder and no program at the default place are one case for the user: not set up.
    assert_eq!(
        lines.len(),
        6,
        "the six different causes are told apart: {lines:?}"
    );
}
