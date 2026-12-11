//! The engine probe's (A0) real transcripts, replayed through the fake agent (A2 follow-up), and
//! each route's models (A0 MUST). `tests/a0/acp-s*.jsonl` are A0's `acp-s*.jsonl`
//! (`review\workbench\a0-run-20261207-1715`, claude-agent-acp 0.115.1 on a local model) with
//! the client's own lines cut to their method, lines the probe cut at 8,000 bytes dropped, and
//! the run folder's paths replaced (`C:\a0`); see `tests/a0/SOURCE.md`. With `HIDEOUT_A0_DIR`
//! naming the run folder, its raw files are replayed too.
//!
//! What must hold: what the client folds from the replay equals the recorded updates folded
//! directly, turn by turn, with Hideout's own calls (safe mode, model pin) made first.

mod common;
use common::*;

use hideout_acp::model::{Item, ToolStatus};
use hideout_acp::scenario::from_transcript;

const A0: [(&str, &str); 4] = [
    ("s1", include_str!("a0/acp-s1.jsonl")),
    ("s2", include_str!("a0/acp-s2.jsonl")),
    ("s3", include_str!("a0/acp-s3.jsonl")),
    ("s4", include_str!("a0/acp-s4.jsonl")),
];

fn local() -> Auth {
    Auth::Route {
        base_url: "http://127.0.0.1:9".into(),
    }
}

/// The recorded turns folded straight into a thread, as the transcript says.
fn folded(sc: &Scenario) -> Thread {
    let mut th = Thread::default();
    for (n, steps) in sc.turns.iter().enumerate() {
        th.send(&format!("prompt {n}"));
        for s in steps {
            match s {
                Step::Update(u) => th.update(&Update::parse(u)),
                Step::Stop(r) => th.end(TurnEnd::Stopped(r.clone())),
                other => panic!("A0 has no {other:?}"),
            }
        }
    }
    th
}

/// The same turns through the fake agent and the client, on the local route. Also says
/// whether the thread was compacting at some point while a turn ran.
fn replayed(name: &str, sc: &Scenario) -> (Thread, bool, hideout_acp::Opened) {
    let r = start_with(name, sc, local(), &[]);
    let opened = r.engine.new_session(&r.dir).expect("session/new");
    let mut th = Thread::default();
    let mut compacted = false;
    for n in 0..sc.turns.len() {
        let text = format!("prompt {n}");
        th.send(&text);
        r.engine.prompt(&opened.session, &text).unwrap();
        let (ev, end) = r.until_turn_end();
        for e in &ev {
            if let EngineEvent::Update { update, .. } = e {
                th.update(&Update::parse(update));
                compacted |= th.compacting();
            }
        }
        th.end(end);
    }
    r.engine.shutdown();
    (th, compacted, opened)
}

fn tools(th: &Thread, turn: usize) -> Vec<&hideout_acp::model::ToolCall> {
    th.turns[turn]
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Tool(t) => Some(t),
            _ => None,
        })
        .collect()
}

#[test]
fn a0_transcripts_replay_as_recorded() {
    for (name, text) in A0 {
        let runs = from_transcript(text);
        assert_eq!(runs.len(), if name == "s4" { 2 } else { 1 }, "{name}");
        for (i, sc) in runs.iter().enumerate() {
            assert!(!sc.turns.is_empty(), "{name}");
            let (th, _, opened) = replayed(&format!("a0-{name}-{i}"), sc);
            assert_eq!(th, folded(sc), "{name} run {i}");
            // A0 MUST: on the local route the engine's "Fable 5.2" is never offered, and the
            // session runs on the route's own model.
            let models = opened.models.expect("A0 lists models");
            assert_eq!(models.current, "default", "{name}");
            let ids: Vec<&str> = models.available.iter().map(|(id, _)| id.as_str()).collect();
            assert_eq!(ids, ["default"], "{name}");
            // Named by the server's model, as the route says (not "Default (recommended)").
            assert_eq!(models.name_of("default"), "qwen/qwen4-35b-a3b", "{name}");
        }
    }
}

#[test]
fn a0_s1_tool_steps_compaction_and_usage() {
    let sc = &from_transcript(A0[0].1)[0];
    assert_eq!(
        sc.turns.len(),
        4,
        "read and delete, /compact, /compact <words>, recall"
    );
    let (th, compacted, _) = replayed("a0-s1-facts", sc);
    let first = tools(&th, 0);
    let kinds: Vec<ToolKind> = first.iter().map(|t| t.kind).collect();
    assert_eq!(
        kinds,
        [
            ToolKind::Read,
            ToolKind::Read,
            ToolKind::Execute,
            ToolKind::Search
        ]
    );
    assert!(first.iter().all(|t| t.status == ToolStatus::Completed));
    assert_eq!(first[0].shown_title(), "Read alpha.txt");
    assert!(
        first[2].shown_title().starts_with("rm \""),
        "{}",
        first[2].shown_title()
    );
    for turn in [1, 2] {
        let t = tools(&th, turn);
        assert_eq!(t.len(), 1, "turn {turn}");
        assert!(t[0].is_compact() && t[0].status == ToolStatus::Completed);
        assert_eq!(t[0].tool_name.as_deref(), Some("compact"));
    }
    assert!(compacted, "Compacting… shows while the compact call runs");
    assert!(!th.compacting(), "and not after");
    let u = th.usage.clone().expect("usage reported");
    assert_eq!((u.used, u.size), (Some(42286), Some(262144)));
    // The engine's own cost figure arrives; the local route says it is not shown.
    assert!(u.cost.is_some());
    assert!(!hideout_acp::claude_agent().routes[hideout_acp::ROUTE_LOCAL].cost);
}

#[test]
fn a0_s3_auto_compaction_mid_turn() {
    let sc = &from_transcript(A0[2].1)[0];
    let (th, compacted, _) = replayed("a0-s3-facts", sc);
    let compacts = (0..th.turns.len())
        .flat_map(|t| tools(&th, t))
        .filter(|t| t.is_compact())
        .count();
    assert_eq!(compacts, 2, "the SDK compacted twice near 262K");
    assert!(compacted);
    // Over the size once (262,468 of 262,144): the reading is kept as reported.
    assert!(th.usage.unwrap().used.is_some());
}

#[test]
fn raw_a0_files_replay_when_the_run_folder_is_named() {
    let Some(dir) = std::env::var_os("HIDEOUT_A0_DIR") else {
        return;
    };
    for s in 1..=4 {
        let path = PathBuf::from(&dir).join(format!("acp-s{s}.jsonl"));
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let sc = &from_transcript(&text)[0];
        let (th, _, _) = replayed(&format!("a0-raw-{s}"), sc);
        assert_eq!(th, folded(sc), "{}", path.display());
    }
}

/// A0's session (modes and models as Claude Agent lists them) with one plain turn.
fn a0_session() -> Scenario {
    Scenario {
        session: from_transcript(A0[0].1)[0].session.clone(),
        turns: vec![vec![chunk("ok")]],
        ..Scenario::default()
    }
}

#[test]
fn the_key_route_offers_every_model_and_keeps_the_engines_pick() {
    let r = start_with(
        "models-key",
        &a0_session(),
        Auth::ApiKey(Secret::new("sk-ant-api03-test-0123456789abcdef".into())),
        &[],
    );
    let o = r.engine.new_session(&r.dir).unwrap();
    let m = o.models.unwrap();
    assert_eq!(m.current, "opus");
    assert_eq!(m.available.len(), 5);
    r.engine
        .set_model(&o.session, "model", "sonnet")
        .expect("any model on the key route");
    r.engine.prompt(&o.session, "hi").unwrap();
    assert_eq!(r.until_turn_end().1, TurnEnd::Stopped("end_turn".into()));
    r.engine.shutdown();
}

#[test]
fn the_local_route_refuses_other_models_and_holds_prompts_when_it_cant_pin() {
    let r = start_with("models-local", &a0_session(), local(), &[]);
    let o = r.engine.new_session(&r.dir).unwrap();
    assert_eq!(
        r.engine.set_model(&o.session, "model", "fable"),
        Err(CallError::ModelNotSet)
    );
    r.engine.prompt(&o.session, "hi").unwrap();
    let (ev, _) = r.until_turn_end();
    assert_eq!(agent_text(&ev), "ok");
    r.engine.shutdown();

    // The engine refuses the pin: no session to prompt.
    let mut sc = a0_session();
    sc.config_error = Some(RpcError {
        code: -32603,
        message: "no".into(),
    });
    let r = start_with("models-refused", &sc, local(), &[]);
    assert_eq!(
        r.engine.new_session(&r.dir).unwrap_err(),
        CallError::ModelNotSet
    );
    assert_eq!(
        CallError::ModelNotSet.failure(),
        hideout_acp::model::Failure::ModelNotSet
    );
    r.engine.shutdown();

    // The engine offers nothing the route serves.
    let mut sc = a0_session();
    for o in sc.session["configOptions"].as_array_mut().unwrap() {
        if o["category"] == "model" {
            o["options"] = json!([{"value": "fable", "name": "Fable 5.2"}]);
            o["currentValue"] = json!("fable");
        }
    }
    let r = start_with("models-none", &sc, local(), &[]);
    assert_eq!(
        r.engine.new_session(&r.dir).unwrap_err(),
        CallError::ModelNotSet
    );
    r.engine.shutdown();

    // The engine lists no models at all: nothing to check, so the route holds (fails closed).
    let mut sc = a0_session();
    sc.session["configOptions"]
        .as_array_mut()
        .unwrap()
        .retain(|o| o["category"] != "model");
    let r = start_with("models-unlisted", &sc, local(), &[]);
    assert_eq!(
        r.engine.new_session(&r.dir).unwrap_err(),
        CallError::ModelNotSet
    );
    r.engine.shutdown();
    // The key route has no rule: no model list is fine there.
    let r = start_with(
        "models-unlisted-key",
        &sc,
        Auth::ApiKey(Secret::new("sk-ant-api03-test-0123456789abcdef".into())),
        &[],
    );
    assert!(r.engine.new_session(&r.dir).is_ok());
    r.engine.shutdown();
}

/// Security re-check of 1758: on a route with a model rule, a session record the client makes
/// outside session/new (a mode switch after a close, a resume that failed) starts with its
/// model unset, so no prompt reaches a session whose model was never pinned.
#[test]
fn a_session_met_again_gets_no_prompt_until_its_model_is_pinned() {
    // After a close on an engine without session/close: the record is gone, the engine's
    // session is not, and a mode switch makes the record again.
    let r = start_with("models-closed", &a0_session(), local(), &[]);
    let o = r.engine.new_session(&r.dir).unwrap();
    r.engine.close_session(&o.session).unwrap();
    r.engine
        .set_mode(&o.session, "default")
        .expect("the engine still knows it");
    assert_eq!(
        r.engine.prompt(&o.session, "hi"),
        Err(CallError::ModelNotSet)
    );
    let cfg = o.models.unwrap().config_id.unwrap();
    r.engine.set_model(&o.session, &cfg, "default").unwrap();
    r.engine.prompt(&o.session, "hi").unwrap();
    assert_eq!(r.until_turn_end().1, TurnEnd::Stopped("end_turn".into()));
    r.engine.shutdown();

    // After a resume that failed.
    let mut sc = a0_session();
    sc.resume = true;
    sc.resume_error = Some(RpcError {
        code: -32603,
        message: "no".into(),
    });
    let r = start_with("models-resume-failed", &sc, local(), &[]);
    let o = r.engine.new_session(&r.dir).unwrap();
    assert!(r.engine.resume(&o.session, &r.dir).is_err());
    r.engine.set_mode(&o.session, "default").unwrap();
    assert_eq!(
        r.engine.prompt(&o.session, "hi"),
        Err(CallError::ModelNotSet)
    );
    r.engine.shutdown();

    // The key route has no rule: a met-again session only needs its mode.
    let r = start_with(
        "models-closed-key",
        &a0_session(),
        Auth::ApiKey(Secret::new("sk-ant-api03-test-0123456789abcdef".into())),
        &[],
    );
    let o = r.engine.new_session(&r.dir).unwrap();
    r.engine.close_session(&o.session).unwrap();
    r.engine.set_mode(&o.session, "default").unwrap();
    r.engine.prompt(&o.session, "hi").unwrap();
    r.engine.shutdown();
}
