//! The Workbench's conversation pages in the states wave 2 adds, built from A0's real S1
//! transcript (`hideout-acp/tests/a0/acp-s1.jsonl`) and a few made-up cards, checked against the
//! panel contract, and kept as `hideout-panels/tests/vectors/workbench-acp.json` for the hub's
//! render tests (hideout-shell `workbench_acp_tests.rs`). `HIDEOUT_BLESS=1` writes the file
//! again; otherwise it must match.
//!
//! What must hold: every page passes the contract's checks; no hidden, control or direction
//! character reaches a tree outside a line break (engine text only through the client's display
//! accessors); Hideout's own words never say module, plugin, provider, runner, vendor,
//! adapter, ACP or session; the local route shows one model and no cost; a page with no
//! reading draws no number for it.

use std::path::PathBuf;

use hideout_acp::model::{Failure, Modes, TurnEnd};
use hideout_acp::scenario::{from_transcript, Step};
use hideout_acp::{CallError, EngineEvent};
use hideout_workbench::conversation::{Conversation, Ops, Phase};
use hideout_workbench::page::page;
use serde_json::{json, Value};

const S1: &str = include_str!("../../hideout-acp/tests/a0/acp-s1.jsonl");
const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-acp.json";

struct Fine;

impl Ops for Fine {
    fn reapply_safe(&self, _: &str) -> Result<(), CallError> {
        Ok(())
    }

    fn set_mode(&self, _: &str, _: &str) -> Result<(), CallError> {
        Ok(())
    }

    fn set_model(&self, _: &str, _: &str, _: &str) -> Result<(), CallError> {
        Ok(())
    }
}

struct Stuck;

impl Ops for Stuck {
    fn reapply_safe(&self, _: &str) -> Result<(), CallError> {
        Err(CallError::ModeNotSet)
    }

    fn set_mode(&self, _: &str, _: &str) -> Result<(), CallError> {
        Err(CallError::ModeNotSet)
    }

    fn set_model(&self, _: &str, _: &str, _: &str) -> Result<(), CallError> {
        Err(CallError::ModelNotSet)
    }
}

fn ev(update: &Value) -> EngineEvent {
    EngineEvent::Update {
        session: "s".into(),
        update: update.clone(),
    }
}

/// A conversation on A0's S1 session, opened on `route` ("local" or "key"): modes and models
/// as the engine listed them, filtered, pinned and named as the client does.
fn opened(route: &str) -> Conversation {
    let sc = &from_transcript(S1)[0];
    let spec = hideout_acp::claude_agent();
    let rule = &spec.routes[route];
    let mut models = Modes::models_of(&sc.session).unwrap();
    if let Some(pin) = &rule.pin {
        models.current = pin.clone();
    }
    let o = hideout_acp::Opened {
        session: "s".into(),
        raw: sc.session.clone(),
        modes: Modes::from_session(&sc.session).map(|mut m| {
            m.current = "default".into();
            m
        }),
        models: Some({
            let mut m = models.only(rule);
            if let Some(field) = &rule.model_name {
                m.named_by(&sc.session["configOptions"], "model", field);
            }
            m
        }),
        replayed: false,
    };
    let mut c = Conversation::new(PathBuf::from(r"C:\dev\fox-den"), spec.short(), "default");
    c.opened(&o, rule.cost);
    c
}

/// The first `turns` of S1, the last one cut after `steps` steps (None: whole).
fn s1(route: &str, turns: usize, steps: Option<usize>) -> Conversation {
    let sc = &from_transcript(S1)[0];
    let prompts = [
        "Read alpha.txt and beta.txt, then drop alpha.",
        "/compact",
        "/compact keep only the file list and the last decision",
        "Without using tools: which files have we touched so far, and what did we decide last?",
    ];
    let mut c = opened(route);
    for (n, turn) in sc.turns.iter().take(turns).enumerate() {
        c.send(prompts[n]);
        let last = n + 1 == turns;
        let take = if last {
            steps.unwrap_or(turn.len())
        } else {
            turn.len()
        };
        for step in &turn[..take] {
            match step {
                Step::Update(u) => c.on_event(&ev(u), &Fine),
                Step::Stop(r) => c.on_event(
                    &EngineEvent::TurnEnded {
                        session: "s".into(),
                        end: TurnEnd::Stopped(r.clone()),
                    },
                    &Fine,
                ),
                _ => {}
            }
        }
    }
    c
}

fn permission(c: &mut Conversation, ticket: u64, params: Value) {
    let mut params = params;
    params["sessionId"] = json!("s");
    c.on_event(
        &EngineEvent::Permission {
            session: "s".into(),
            ticket,
            params,
        },
        &Fine,
    );
}

/// A card's options, the always one with the engine's words for what it allows.
fn options(always: &str) -> Value {
    json!([{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
        {"optionId": "a2", "name": always, "kind": "allow_always"},
        {"optionId": "r1", "name": "Reject", "kind": "reject_once"}])
}

/// Two cards waiting: an edit with a crafted path and text, and a long two-line command.
fn cards() -> Conversation {
    let mut c = opened("local");
    c.send("Tidy the den: fix the greeting and list the files.");
    c.on_event(
        &ev(&json!({"sessionUpdate": "plan", "entries": [
            {"content": "Read greet.rs", "status": "completed", "priority": "high"},
            {"content": "Fix the greeting", "status": "in_progress", "priority": "high"},
            {"content": "List the files", "status": "pending", "priority": "low"}]})),
        &Fine,
    );
    let old = "fn main() {\n    greet(\"den\");\n}\n\nfn greet(name: &str) {\n    println!(\"hi {name}\");\n}\n";
    let new = old.replace("hi {name}", "Hello, {name}\u{1b}[31m\u{202E}!");
    permission(
        &mut c,
        1,
        json!({"toolCall": {"toolCallId": "e1", "title": "Edit src\\gre\u{202E}et.rs", "kind": "edit",
            "status": "pending", "content": [{"type": "diff", "path": "C:\\dev\\fox-den\\src\\gre\u{202E}et.rs",
            "oldText": old, "newText": new}]}, "options": options("Always allow edits in fox-den")}),
    );
    permission(
        &mut c,
        2,
        json!({"toolCall": {"toolCallId": "x1", "title": "dir /s", "kind": "execute",
            "status": "pending", "rawInput": {"command": format!("dir /s\nREM {}", "x".repeat(400))}},
            "options": options("Always allow dir commands in fox-den")}),
    );
    c
}

fn states() -> Vec<(&'static str, Conversation)> {
    let mut out = Vec::new();
    // S1 turn 2 (`/compact`) while its compact call runs: tool_call in progress.
    out.push(("local_compacting", s1("local", 2, Some(1))));
    out.push(("local_done", s1("local", 4, None)));
    out.push(("key_done", s1("key", 4, None)));

    let mut c = opened("local");
    c.session = None;
    c.models = None;
    c.modes = None;
    c.send("Hello");
    out.push(("starting_no_reading", c));

    let left = EngineEvent::ModeLeft {
        session: "s".into(),
        mode: "auto".into(),
    };
    let mut c = s1("local", 1, None);
    c.on_event(&left, &Fine);
    out.push(("mode_restored", c));
    let mut c = s1("local", 1, None);
    c.on_event(&left, &Stuck);
    out.push(("mode_held", c));
    // The engine moved to a model the local route doesn't serve and won't go back.
    let mut c = s1("local", 1, None);
    c.on_event(
        &EngineEvent::ModelLeft {
            session: "s".into(),
            model: "fable".into(),
        },
        &Stuck,
    );
    out.push(("model_paused", c));

    out.push(("cards_waiting", cards()));

    let mut c = cards();
    for ticket in [1, 2] {
        c.on_event(
            &EngineEvent::PermissionExpired {
                session: "s".into(),
                ticket,
            },
            &Fine,
        );
    }
    c.on_event(
        &EngineEvent::TurnEnded {
            session: "s".into(),
            end: TurnEnd::Stopped("end_turn".into()),
        },
        &Fine,
    );
    out.push(("cards_expired", c));

    let mut c = opened("local");
    c.send("Plan the cleanup first.");
    permission(
        &mut c,
        3,
        json!({"toolCall": {"toolCallId": "p1", "title": "Approve Plan", "kind": "switch_mode",
            "content": [{"type": "content", "content": {"type": "text",
                "text": "## Plan\n1. Read greet.rs\n2. Fix the greeting\r\n3. List the files\u{7}"}}]},
            "options": [{"optionId": "y", "name": "Yes, and auto-accept edits", "kind": "allow_always"},
                {"optionId": "a", "name": "Yes, and manually approve edits", "kind": "allow_once"},
                {"optionId": "n", "name": "No, keep planning", "kind": "reject_once"}]}),
    );
    out.push(("plan_approval", c));

    let mut c = opened("local");
    c.send("Hello");
    c.on_event(
        &EngineEvent::TurnEnded {
            session: "s".into(),
            end: TurnEnd::Failed(Failure::ModelNotSet),
        },
        &Fine,
    );
    out.push(("failed_model", c));
    out
}

fn panel(tree: &Value) -> hideout_contract::panel::Panel {
    serde_json::from_value(
        json!({"id": "workbench", "slot": "page", "title": "Workbench",
        "icon": "chat", "tree": tree}),
    )
    .unwrap()
}

/// Every string a node shows: `(node id, kind, words)`.
fn words(n: &Value, out: &mut Vec<(String, String, String)>) {
    let id = n["id"].as_str().unwrap_or_default().to_string();
    let kind = n["type"].as_str().unwrap_or_default().to_string();
    fn strings(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) => out.push(s.clone()),
            Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
            Value::Object(o) => o.values().for_each(|x| strings(x, out)),
            _ => {}
        }
    }
    let mut s = Vec::new();
    strings(&n["props"], &mut s);
    out.extend(s.into_iter().map(|w| (id.clone(), kind.clone(), w)));
    for c in n["children"].as_array().into_iter().flatten() {
        words(c, out);
    }
}

/// Hideout's own words (not the engine's text, titles or option names).
fn ours(id: &str) -> bool {
    id.starts_with("wb-")
        || [
            "-who", "-engine", "-wait", "-answer", "-undo", "-why", "-retry", "-file-0",
        ]
        .iter()
        .any(|s| id.ends_with(s))
}

#[test]
fn the_pages_pass_the_contract_and_say_only_what_they_may() {
    let mut all = serde_json::Map::new();
    for (name, c) in states() {
        let tree = page(&c);
        hideout_contract::panel::validate(&panel(&tree), &hideout_contract::panel::LIMITS)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let mut w = Vec::new();
        words(&tree, &mut w);
        for (id, kind, text) in &w {
            let bad: Vec<char> = text
                .chars()
                .filter(|ch| *ch != '\n' && hideout_acp::visible::hidden(*ch))
                .collect();
            assert!(bad.is_empty(), "{name} {id}: {bad:?} in {text:?}");
            if ours(id) {
                let lower = text.to_lowercase();
                for banned in [
                    "module", "plugin", "provider", "runner", "vendor", "adapter", "acp", "session",
                ] {
                    assert!(
                        !lower
                            .split(|c: char| !c.is_alphanumeric())
                            .any(|x| x == banned),
                        "{name} {id} ({kind}): {text:?}"
                    );
                }
            }
        }
        all.insert(name.into(), tree);
    }
    let v = json!({"reply": {"panel": "none", "text": ""}, "pages": all});
    let text = serde_json::to_string_pretty(&v).unwrap() + "\n";
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(VECTORS);
    if std::env::var_os("HIDEOUT_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let kept = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        kept.replace("\r\n", "\n") == text,
        "{} is not what the pages are now; run with HIDEOUT_BLESS=1 and review the diff",
        path.display()
    );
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

fn state(name: &str) -> Value {
    let (_, c) = states().into_iter().find(|(n, _)| *n == name).unwrap();
    page(&c)
}

#[test]
fn engine_state_meter_and_cost_follow_the_route() {
    let t = state("local_compacting");
    assert_eq!(
        find(&t, "wb-state").unwrap()["props"]["value"],
        "Compacting…"
    );
    let t = state("local_done");
    let meter = &find(&t, "wb-context").unwrap()["props"];
    assert_eq!(meter["text"], "Context: 42,286 of 262,144 tokens");
    assert_eq!(meter["tone"], "off", "quiet");
    assert!(find(&t, "wb-cost").is_none(), "a local route shows no cost");
    let model = find(&t, "wb-model").unwrap();
    assert_eq!(model["type"], "label", "one model: no choice, body text");
    assert_eq!(
        model["props"]["text"], "Model: qwen/qwen4-35b-a3b[1m]",
        "the server's model, not \"Default (recommended)\""
    );
    assert_eq!(
        find(&t, "wb-state").unwrap()["props"]["tone"],
        "off",
        "Ready is muted"
    );
    let t = state("key_done");
    assert_eq!(
        find(&t, "wb-cost").unwrap()["props"]["text"],
        "Cost so far: $0.96"
    );
    let model = &find(&t, "wb-model").unwrap()["props"];
    assert_eq!(model["options"].as_array().unwrap().len(), 5);
    assert!(model["options"]
        .as_array()
        .unwrap()
        .contains(&json!("Fable 5.2")));
    let t = state("starting_no_reading");
    let meter = &find(&t, "wb-context").unwrap()["props"];
    assert_eq!(
        meter["text"], "Context: no reading yet",
        "no reading is never 0"
    );
    assert_eq!(
        find(&t, "wb-state").unwrap()["props"]["value"],
        "Starting Claude…"
    );
}

#[test]
fn mode_left_and_expired_cards_say_what_happened_and_what_to_do() {
    let t = state("mode_restored");
    assert_eq!(
        find(&t, "wb-notice").unwrap()["props"]["text"],
        "Claude switched itself to Auto. Hideout switched it back to Manual."
    );
    assert_eq!(find(&t, "wb-mode").unwrap()["props"]["value"], "Manual");
    let t = state("mode_held");
    let words = find(&t, "wb-notice").unwrap()["props"]["text"]
        .as_str()
        .unwrap();
    assert_eq!(
        words,
        "Claude switched itself to Auto and wouldn't switch back to Manual, so Hideout won't \
         send messages until it does. Press Retry to switch it back."
    );
    assert_eq!(find(&t, "wb-retry").unwrap()["props"]["label"], "Retry");
    assert_eq!(
        find(&t, "wb-state").unwrap()["props"]["value"],
        "Messages paused"
    );
    let composer = &find(&t, "wb-composer").unwrap()["props"];
    assert!(composer.get("send").is_none(), "no Send while paused");
    let t = state("model_paused");
    assert_eq!(
        find(&t, "wb-notice").unwrap()["props"]["text"],
        "Claude switched itself to the model fable and wouldn't switch back to \
         qwen/qwen4-35b-a3b[1m], so Hideout won't send messages until it does. Press Retry to \
         switch it back."
    );
    assert!(find(&t, "wb-composer").unwrap()["props"]
        .get("send")
        .is_none());
    let t = state("cards_expired");
    let mut w = Vec::new();
    words_of(&t, &mut w);
    let expired = w
        .iter()
        .filter(|s| s.starts_with("No answer in 30 minutes, so Hideout said no for you."))
        .count();
    assert_eq!(expired, 2);
    assert!(
        find(&t, "t0-1-buttons").is_none(),
        "no buttons on an expired card"
    );
}

fn words_of(n: &Value, out: &mut Vec<String>) {
    let mut w = Vec::new();
    words(n, &mut w);
    out.extend(w.into_iter().map(|(_, _, s)| s));
}

#[test]
fn cards_draw_cleaned_diff_and_plan_text() {
    let t = state("cards_waiting");
    assert_eq!(
        find(&t, "wb-state").unwrap()["props"]["value"],
        "Waiting for you: 2 cards"
    );
    let path = find(&t, "t0-1-path-0").unwrap()["props"]["text"]
        .as_str()
        .unwrap();
    assert_eq!(path, "C:\\dev\\fox-den\\src\\gre\\u{202E}et.rs");
    // The diff's visible label is its accessible name.
    let label = &find(&t, "t0-1-file-0").unwrap()["props"]["text"];
    assert_eq!(label, &find(&t, "t0-1-d0").unwrap()["props"]["name"]);
    assert_eq!(label, "Changes to gre\\u{202E}et.rs");
    let lines = find(&t, "t0-1-d0").unwrap()["props"]["lines"].clone();
    assert!(lines.as_array().unwrap().contains(&json!([
        "add",
        "    println!(\"Hello, {name}[31m\\u{202E}!\");"
    ])));
    let cmd = find(&t, "t0-2-command").unwrap()["props"]["text"]
        .as_str()
        .unwrap();
    assert!(cmd.starts_with("dir /s\\u{000A}REM xxx"), "{cmd}");
    assert!(cmd.ends_with("more characters."), "{cmd}");
    let plan = find(&t, "t0-0").unwrap();
    let mut w = Vec::new();
    words_of(plan, &mut w);
    assert_eq!(
        w,
        [
            "Plan",
            "Done: Read greet.rs",
            "Doing: Fix the greeting",
            "To do: List the files"
        ]
    );
    let t = state("plan_approval");
    let plan = find(&t, "t0-0-plan").unwrap();
    assert_eq!(plan["type"], "markdown", "drawn, not \"## Plan\" as text");
    assert_eq!(
        plan["props"]["text"],
        "## Plan\n1. Read greet.rs\n2. Fix the greeting\n3. List the files"
    );
    let buttons: Vec<Value> = find(&t, "t0-0-buttons").unwrap()["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["props"]["label"].clone())
        .collect();
    assert_eq!(
        buttons,
        [
            json!("Yes, and auto-accept edits"),
            json!("Yes, and manually approve edits"),
            json!("No, keep planning")
        ]
    );
}

#[test]
fn a_working_page_has_stop_and_a_ready_one_does_not() {
    assert!(find(&state("cards_waiting"), "wb-stop").is_some());
    assert!(find(&state("local_done"), "wb-stop").is_none());
    let c = s1("local", 1, None);
    assert_eq!(c.phase, Phase::Ready);
}
