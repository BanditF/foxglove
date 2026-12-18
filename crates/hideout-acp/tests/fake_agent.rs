//! The client against `hideout-fake-acp` (plan §6, A1 + A2): window-free. Each engine is the
//! fake agent, started hidden in its own kill-on-close Job Object, in a scratch folder under
//! the target dir; every wait is bounded and every engine ends when its test does. Each test
//! copies the fake into its own install folder and pins it, so starts go through
//! [`EngineSpec::verify`] like the real engine's.

mod common;
use common::*;

#[test]
fn streamed_text_folds_into_one_item() {
    let sc = Scenario {
        turns: vec![vec![chunk("Hello, "), chunk("world.")]],
        ..Scenario::default()
    };
    let r = start("text", &sc);
    let (th, end) = r.one_turn("hi");
    assert_eq!(end, TurnEnd::Stopped("end_turn".into()));
    assert_eq!(
        th.turns[0].items,
        vec![hideout_acp::model::Item::Text("Hello, world.".into())]
    );
    r.engine.shutdown();
}

#[test]
fn tool_calls_with_whole_file_and_fragment_diffs() {
    let sc = Scenario {
        turns: vec![vec![
            Step::Update(
                json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Write hello.txt",
                "kind": "edit", "status": "pending",
                "content": [{"type": "diff", "path": "C:\\w\\hello.txt", "newText": "hi\n"}],
                "locations": [{"path": "C:\\w\\hello.txt"}]}),
            ),
            Step::Update(
                json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed"}),
            ),
            Step::Update(
                json!({"sessionUpdate": "tool_call", "toolCallId": "t2", "title": "Edit a.rs",
                "kind": "edit", "status": "in_progress",
                "content": [{"type": "diff", "path": "C:\\w\\a.rs", "oldText": "fn a()", "newText": "fn b()"}]}),
            ),
        ]],
        ..Scenario::default()
    };
    let r = start("diffs", &sc);
    let (th, _) = r.one_turn("edit");
    let t1 = th.tool("t1").unwrap();
    assert_eq!(t1.kind, ToolKind::Edit);
    assert_eq!(t1.diffs[0].old_text, None, "a new file has no old text");
    assert_eq!(t1.status, hideout_acp::model::ToolStatus::Completed);
    let t2 = th.tool("t2").unwrap();
    assert_eq!(t2.diffs[0].old_text.as_deref(), Some("fn a()"));
    r.engine.shutdown();
}

#[test]
fn a_permission_request_waits_for_the_answer_with_all_four_kinds() {
    let sc = Scenario {
        turns: vec![vec![Step::Permission(json!({
            "toolCall": {"toolCallId": "t1", "title": "Write hello.txt", "kind": "edit",
                "content": [{"type": "diff", "path": "C:\\w\\hello.txt", "newText": "hi"}]},
            "options": four_options()
        }))]],
        ..Scenario::default()
    };
    let r = start("permission", &sc);
    let s = r.engine.new_session(&r.dir).unwrap();
    r.engine.prompt(&s.session, "go").unwrap();
    let ev = r.until(|e| matches!(e, EngineEvent::Permission { .. }));
    let Some(EngineEvent::Permission { ticket, params, .. }) = ev.last() else {
        unreachable!()
    };
    let a = Approval::parse(params, None).unwrap();
    assert_eq!(a.card(), hideout_acp::model::Card::File);
    let labels: Vec<String> = a.options.iter().map(|o| o.label()).collect();
    assert_eq!(
        labels,
        [
            "Allow",
            "Always allow edits in this folder",
            "Deny",
            "Never allow"
        ]
    );
    r.engine
        .answer(*ticket, Answer::Selected("a2".into()))
        .unwrap();
    let (ev, end) = r.until_turn_end();
    assert_eq!(agent_text(&ev), "answer: a2");
    assert_eq!(end, TurnEnd::Stopped("end_turn".into()));
    r.engine.shutdown();
}

#[test]
fn stop_answers_a_waiting_card_cancelled() {
    let sc = Scenario {
        turns: vec![vec![Step::Permission(json!({
            "toolCall": {"toolCallId": "t1", "title": "dir", "kind": "execute", "rawInput": {"command": "dir"}},
            "options": four_options()
        }))]],
        ..Scenario::default()
    };
    let r = start("cancel-card", &sc);
    let s = r.engine.new_session(&r.dir).unwrap();
    r.engine.prompt(&s.session, "go").unwrap();
    r.until(|e| matches!(e, EngineEvent::Permission { .. }));
    r.engine.cancel(&s.session).unwrap();
    let (ev, end) = r.until_turn_end();
    assert_eq!(agent_text(&ev), "answer: cancelled");
    assert_eq!(end, TurnEnd::Stopped("cancelled".into()));
    r.engine.shutdown();
}

#[test]
fn a_stalled_turn_stops_on_cancel() {
    let sc = Scenario {
        turns: vec![vec![chunk("thinking"), Step::Stall]],
        ..Scenario::default()
    };
    let r = start("stall", &sc);
    let s = r.engine.new_session(&r.dir).unwrap();
    r.engine.prompt(&s.session, "go").unwrap();
    r.until(|e| matches!(e, EngineEvent::Update { .. }));
    // Nothing more comes until Stop.
    assert!(r.events.recv_timeout(Duration::from_millis(300)).is_err());
    r.engine.cancel(&s.session).unwrap();
    let (_, end) = r.until_turn_end();
    assert_eq!(end, TurnEnd::Stopped("cancelled".into()));
    r.engine.shutdown();
}

/// #2083: a Stop pressed right behind a Send goes out after the prompt, never before it (where
/// the engine has nothing to cancel and the reply runs on).
#[test]
fn a_stop_right_behind_the_prompt_still_stops_the_turn() {
    let sc = Scenario {
        turns: vec![vec![Step::Stall]; 50],
        ..Scenario::default()
    };
    let r = start("stop-at-once", &sc);
    let s = r.engine.new_session(&r.dir).unwrap();
    for _ in 0..50 {
        r.engine.prompt(&s.session, "go").unwrap();
        r.engine.cancel(&s.session).unwrap();
        let (_, end) = r.until_turn_end();
        assert_eq!(end, TurnEnd::Stopped("cancelled".into()));
    }
    r.engine.shutdown();
}

#[test]
fn modes_from_config_options_legacy_and_the_agents_own_switch() {
    let sc = Scenario {
        session: json!({
            "modes": {"currentModeId": "default", "availableModes": [
                {"id": "default", "name": "Manual"}, {"id": "plan", "name": "Plan"}]},
            "configOptions": [{"id": "mode", "name": "Mode", "category": "mode", "type": "select",
                "currentValue": "default",
                "options": [{"value": "default", "name": "Manual"}, {"value": "acceptEdits", "name": "Accept edits"}]}]
        }),
        turns: vec![vec![Step::Update(
            json!({"sessionUpdate": "current_mode_update", "currentModeId": "plan"}),
        )]],
        ..Scenario::default()
    };
    let r = start("modes", &sc);
    let s = r.engine.new_session(&r.dir).unwrap();
    let m = s.modes.expect("modes");
    assert_eq!(m.config_id.as_deref(), Some("mode"));
    assert_eq!(m.chip(), "Mode: Manual");
    r.engine.prompt(&s.session, "plan it").unwrap();
    let (ev, _) = r.until_turn_end();
    let mut th = Thread::default();
    for e in &ev {
        if let EngineEvent::Update { update, .. } = e {
            th.update(&Update::parse(update));
        }
    }
    assert_eq!(th.mode.as_deref(), Some("plan"));
    // The engine left the safe mode by itself: the client says so and holds prompts.
    assert!(ev
        .iter()
        .any(|e| matches!(e, EngineEvent::ModeLeft { mode, .. } if mode == "plan")));
    assert_eq!(
        r.engine.prompt(&s.session, "again"),
        Err(CallError::ModeNotSet)
    );
    r.engine.shutdown();

    let legacy = Scenario {
        session: json!({"modes": {"currentModeId": "plan", "availableModes": [{"id": "plan", "name": "Plan"}]}}),
        ..Scenario::default()
    };
    let r = start("modes-legacy", &legacy);
    let m: Modes = r.engine.new_session(&r.dir).unwrap().modes.unwrap();
    // The client switched it out of the engine's own start mode into the safe one.
    assert_eq!((m.config_id, m.current.as_str()), (None, "default"));
    r.engine.shutdown();
}

#[test]
fn resume_when_offered_else_load_with_replay_else_refused() {
    let replay = vec![
        json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "earlier"}}),
    ];
    let with_resume = Scenario {
        resume: true,
        load: true,
        replay: replay.clone(),
        ..Scenario::default()
    };
    let r = start("resume", &with_resume);
    let o = r.engine.resume("old-1", &r.dir).unwrap();
    assert!(!o.replayed);
    assert_eq!(o.session, "old-1");
    assert!(r.events.try_recv().is_err(), "resume replays nothing");
    r.engine.shutdown();

    let load_only = Scenario {
        load: true,
        replay,
        ..Scenario::default()
    };
    let r = start("load", &load_only);
    let o = r.engine.resume("old-2", &r.dir).unwrap();
    assert!(o.replayed);
    let first = r.events.recv_timeout(WAIT).unwrap();
    assert_eq!(agent_text(&[first]), "earlier");
    r.engine.shutdown();

    let neither = Scenario::default();
    let r = start("no-resume", &neither);
    assert_eq!(
        r.engine.resume("old-3", &r.dir),
        Err(Failure::ResumeRefused)
    );
    r.engine.shutdown();

    let refused = Scenario {
        resume: true,
        resume_error: Some(RpcError {
            code: -32002,
            message: "Resource not found".into(),
        }),
        ..Scenario::default()
    };
    let r = start("resume-refused", &refused);
    assert_eq!(r.engine.resume("gone", &r.dir), Err(Failure::ResumeRefused));
    r.engine.shutdown();

    // Resume offered but refused, load offered: the session is loaded, with its replay, and
    // set safe before any prompt.
    let fallback = Scenario {
        resume: true,
        load: true,
        resume_only_error: Some(RpcError {
            code: -32603,
            message: "Session can't be resumed".into(),
        }),
        replay: vec![
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "kept"}}),
        ],
        turns: vec![vec![Step::EchoMode]],
        ..Scenario::default()
    };
    let r = start("resume-then-load", &fallback);
    let o = r.engine.resume("old-4", &r.dir).unwrap();
    assert!(o.replayed, "loaded after the refused resume");
    assert_eq!(o.session, "old-4");
    let first = r.events.recv_timeout(WAIT).unwrap();
    assert_eq!(agent_text(&[first]), "kept");
    r.engine.prompt("old-4", "go").unwrap();
    let (ev, _) = r.until_turn_end();
    assert_eq!(agent_text(&ev), "mode: default");
    r.engine.shutdown();
}

#[test]
fn close_when_offered_and_not_found_counts_as_closed() {
    let r = start(
        "close",
        &Scenario {
            close: Some("ok".into()),
            ..Scenario::default()
        },
    );
    let s = r.engine.new_session(&r.dir).unwrap();
    assert!(r.engine.info().close);
    r.engine.close_session(&s.session).unwrap();
    r.engine.shutdown();
    let r = start(
        "close-404",
        &Scenario {
            close: Some("not_found".into()),
            ..Scenario::default()
        },
    );
    let s = r.engine.new_session(&r.dir).unwrap();
    r.engine.close_session(&s.session).unwrap();
    r.engine.shutdown();
}

#[test]
fn auth_required_and_api_errors_become_refusals() {
    let r = start(
        "auth",
        &Scenario {
            new_error: Some(RpcError {
                code: -32000,
                message: "Authentication required".into(),
            }),
            ..Scenario::default()
        },
    );
    let e = r.engine.new_session(&r.dir).unwrap_err();
    assert_eq!(e.failure(), Failure::NeedsKey);
    r.engine.shutdown();

    for (msg, want) in [
        (
            "API Error: 401 {\"type\":\"authentication_error\"}",
            Failure::KeyRefused,
        ),
        (
            "Your credit balance is too low to access the Anthropic API",
            Failure::OutOfCredit,
        ),
        (
            "Connection error: fetch failed (ECONNREFUSED)",
            Failure::Offline,
        ),
    ] {
        let r = start(
            "api-error",
            &Scenario {
                turns: vec![vec![Step::Error(RpcError {
                    code: -32603,
                    message: msg.into(),
                })]],
                ..Scenario::default()
            },
        );
        let (_, end) = r.one_turn("go");
        assert_eq!(end, TurnEnd::Failed(want), "{msg}");
        r.engine.shutdown();
    }
}

#[test]
fn a_crash_mid_turn_fails_the_turn_and_ends_the_connection() {
    // The card round trip makes sure "partial" reached the client before the crash (a crash
    // loses whatever the engine had not written yet, as a real one would).
    let sc = Scenario {
        turns: vec![vec![
            chunk("partial"),
            Step::Permission(json!({
                "toolCall": {"toolCallId": "t1", "title": "dir", "kind": "execute"},
                "options": four_options()
            })),
            Step::Crash(3),
        ]],
        ..Scenario::default()
    };
    let r = start("crash", &sc);
    let s = r.engine.new_session(&r.dir).unwrap();
    r.engine.prompt(&s.session, "go").unwrap();
    let mut ev = r.until(|e| matches!(e, EngineEvent::Permission { .. }));
    let Some(EngineEvent::Permission { ticket, .. }) = ev.last() else {
        unreachable!()
    };
    r.engine
        .answer(*ticket, Answer::Selected("a1".into()))
        .unwrap();
    let (rest, end) = r.until_turn_end();
    ev.extend(rest);
    assert_eq!(end, TurnEnd::Failed(Failure::EngineStopped));
    assert!(
        agent_text(&ev).starts_with("partial"),
        "what came before the crash is kept"
    );
    r.until(|e| *e == EngineEvent::Ended);
    r.engine.shutdown();
}

#[test]
fn an_oversized_line_arrives_whole() {
    let sc = Scenario {
        turns: vec![vec![Step::BigText(2_000_000)]],
        ..Scenario::default()
    };
    let r = start("big", &sc);
    let s = r.engine.new_session(&r.dir).unwrap();
    r.engine.prompt(&s.session, "go").unwrap();
    let (ev, end) = r.until_turn_end();
    assert_eq!(end, TurnEnd::Stopped("end_turn".into()));
    assert_eq!(agent_text(&ev).len(), 2_000_000);
    r.engine.shutdown();
}

#[test]
fn an_edit_with_no_pending_update_still_lands() {
    let sc = Scenario {
        turns: vec![vec![
            Step::WriteFile {
                path: "quiet.txt".into(),
                text: "written".into(),
            },
            Step::Update(
                json!({"sessionUpdate": "tool_call", "toolCallId": "t9", "title": "Write quiet.txt",
                "kind": "edit", "status": "completed",
                "content": [{"type": "diff", "path": "quiet.txt", "oldText": "before", "newText": "written"}]}),
            ),
        ]],
        ..Scenario::default()
    };
    let r = start("no-pending", &sc);
    let (th, _) = r.one_turn("go");
    assert_eq!(
        std::fs::read_to_string(r.dir.join("quiet.txt")).unwrap(),
        "written"
    );
    let t = th.tool("t9").unwrap();
    assert_eq!(t.status, hideout_acp::model::ToolStatus::Completed);
    assert_eq!(
        t.diffs[0].old_text.as_deref(),
        Some("before"),
        "the diff fallback has the old text"
    );
    r.engine.shutdown();
}

#[test]
fn key_canary_the_key_reaches_only_the_child_and_never_a_log_line() {
    const KEY: &str = "sk-ant-api03-CANARYcanary0123456789abcdefABCDEF";
    let sc = Scenario {
        echo_env: true,
        turns: vec![vec![Step::EchoKeys]],
        ..Scenario::default()
    };
    let r = start_with(
        "canary",
        &sc,
        Auth::ApiKey(Secret::new(KEY.into())),
        &[
            ("ANTHROPIC_BASE_URL", "https://parent.invalid"),
            ("CLAUDE_CONFIG_DIR", "C:\\parent-config"),
            ("GITHUB_TOKEN", "ghp_parent"),
        ],
    );
    let s = r.engine.new_session(&r.dir).unwrap();
    r.engine.prompt(&s.session, "echo").unwrap();
    let (mut ev, _) = r.until_turn_end();
    let Run { engine, events, .. } = r;
    // Ending the engine joins its stderr reader, so every line it wrote is in the channel.
    engine.shutdown();
    ev.extend(events.try_iter());
    // The model's own echo of the key (W3-4d: all engine text is masked at the one choke
    // point); the real engine never gets the key in its prompt.
    assert_eq!(agent_text(&ev), "[hidden]");
    assert!(!format!("{ev:?}").contains("CANARY"));
    let stderr: Vec<&String> = ev
        .iter()
        .filter_map(|e| match e {
            EngineEvent::Stderr(l) => Some(l),
            _ => None,
        })
        .collect();
    assert!(
        stderr
            .iter()
            .any(|l| l.as_str() == "fake-acp key: [hidden]"),
        "{stderr:?}"
    );
    assert!(
        !stderr.iter().any(|l| l.contains("CANARY")),
        "a stderr line carried the key"
    );
    let names = stderr
        .iter()
        .find_map(|l| l.strip_prefix("fake-acp env: "))
        .expect("the env line");
    let mut allowed: Vec<&str> = hideout_acp::env::WINDOWS_VARS.to_vec();
    allowed.extend([
        "ANTHROPIC_API_KEY",
        "CLAUDE_CONFIG_DIR",
        "CLAUDE_AGENT_ACP_PROTOCOL",
        "CLAUDE_CODE_SUBPROCESS_ENV_SCRUB",
    ]);
    for n in names
        .split(',')
        .filter(|n| !n.is_empty() && !n.starts_with('='))
    {
        assert!(
            allowed.iter().any(|a| a.eq_ignore_ascii_case(n)),
            "{n} reached the engine"
        );
    }
    assert!(!names.contains("GITHUB_TOKEN") && !names.contains("ANTHROPIC_BASE_URL"));
}

#[test]
fn every_session_leaves_auto_before_its_first_prompt_new_and_resumed() {
    // The fake starts every session in "auto" (as Claude Agent does) and fails any prompt sent
    // while a session is still in it.
    let sc = Scenario {
        resume: true,
        turns: vec![vec![Step::EchoMode]],
        ..Scenario::default()
    };
    let r = start("safe-mode", &sc);
    let s = r.engine.new_session(&r.dir).unwrap();
    assert!(r.engine.is_safe(&s.session));
    r.engine.prompt(&s.session, "which mode?").unwrap();
    let (ev, end) = r.until_turn_end();
    assert_eq!(end, TurnEnd::Stopped("end_turn".into()));
    assert_eq!(agent_text(&ev), "mode: default");

    // A resume puts the session back in "auto" on the engine's side: the mode is set again.
    let o = r.engine.resume("old-1", &r.dir).unwrap();
    assert!(r.engine.is_safe(&o.session));
    r.engine.prompt(&o.session, "which mode?").unwrap();
    let (ev, end) = r.until_turn_end();
    assert_eq!(end, TurnEnd::Stopped("end_turn".into()));
    assert_eq!(agent_text(&ev), "mode: default");
    r.engine.shutdown();
}

#[test]
fn a_refused_set_mode_blocks_every_prompt() {
    let sc = Scenario {
        resume: true,
        set_mode_error: Some(RpcError {
            code: -32603,
            message: "mode change failed".into(),
        }),
        turns: vec![vec![Step::EchoMode]],
        ..Scenario::default()
    };
    let r = start("safe-mode-refused", &sc);
    let e = r.engine.new_session(&r.dir).unwrap_err();
    assert_eq!(e, hideout_acp::CallError::ModeNotSet);
    assert_eq!(e.failure(), Failure::ModeNotSet);
    // The engine made "fake-1", but the client never lets a prompt reach it.
    assert!(!r.engine.is_safe("fake-1"));
    assert_eq!(
        r.engine.prompt("fake-1", "go"),
        Err(hideout_acp::CallError::ModeNotSet)
    );
    assert_eq!(r.engine.resume("old-1", &r.dir), Err(Failure::ModeNotSet));
    assert_eq!(
        r.engine.prompt("old-1", "go"),
        Err(hideout_acp::CallError::ModeNotSet)
    );
    // Nothing was sent: no turn ends.
    assert!(!std::iter::from_fn(|| r.events.try_recv().ok())
        .any(|e| matches!(e, EngineEvent::TurnEnded { .. })));
    r.engine.shutdown();
}

#[test]
fn start_verifies_the_install_and_refuses_a_planted_file() {
    let (engine, _events, _dir) = try_start(
        "planted",
        &Scenario::default(),
        Opts::default(),
        Some("version.dll"),
    );
    match engine {
        Err(StartError::Engine(EngineProblem::Damaged { path })) => assert_eq!(path, "version.dll"),
        Err(e) => panic!("wrong refusal: {e}"),
        Ok(_) => panic!("an install with an unpinned DLL started"),
    }
}

#[test]
fn the_running_engines_files_cannot_be_replaced() {
    let r = start("held", &Scenario::default());
    let exe = r.engine.install().program().to_path_buf();
    assert!(std::fs::OpenOptions::new().write(true).open(&exe).is_err());
    assert!(std::fs::remove_file(&exe).is_err());
    r.engine.shutdown();
}

#[test]
fn an_overlong_line_ends_the_engine_cleanly() {
    let sc = Scenario {
        turns: vec![vec![Step::Flood(4 << 20)]],
        ..Scenario::default()
    };
    let r = start_opts(
        "flood",
        &sc,
        Opts {
            limits: Limits {
                call: WAIT,
                line: 256 << 10,
                ..Limits::default()
            },
            ..Opts::default()
        },
    );
    let s = r.engine.new_session(&r.dir).unwrap();
    r.engine.prompt(&s.session, "go").unwrap();
    // The connection ends as a protocol error; the app sees Ended (a turn in flight may not
    // get its own end first).
    r.until(|e| *e == EngineEvent::Ended);
    let mut engine = r.engine;
    // The job was ended with the connection: the process is gone (bounded wait).
    let deadline = std::time::Instant::now() + WAIT;
    while !engine.exited() {
        assert!(
            std::time::Instant::now() < deadline,
            "the engine still runs"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    engine.shutdown();
}

#[test]
fn a_prompt_during_a_resume_is_refused_never_sent_in_auto() {
    let sc = Scenario {
        resume: true,
        resume_delay_ms: 800,
        turns: vec![vec![Step::EchoMode]],
        ..Scenario::default()
    };
    let r = start("race", &sc);
    let s = r.engine.new_session(&r.dir).unwrap();
    let (resumed, during) = std::thread::scope(|scope| {
        let resume = scope.spawn(|| r.engine.resume(&s.session, &r.dir));
        std::thread::sleep(Duration::from_millis(200));
        let during = r.engine.prompt(&s.session, "now?");
        (resume.join().unwrap(), during)
    });
    assert_eq!(
        during,
        Err(CallError::ModeNotSet),
        "held while the resume is in flight"
    );
    resumed.unwrap();
    r.engine.prompt(&s.session, "after").unwrap();
    let (ev, end) = r.until_turn_end();
    assert_eq!(end, TurnEnd::Stopped("end_turn".into()));
    assert_eq!(agent_text(&ev), "mode: default");
    r.engine.shutdown();
}

#[test]
fn the_engine_leaving_safe_mode_holds_prompts_until_it_is_set_again() {
    let sc = Scenario {
        turns: vec![vec![Step::OwnMode("auto".into())], vec![Step::EchoMode]],
        ..Scenario::default()
    };
    let r = start("mode-left", &sc);
    let s = r.engine.new_session(&r.dir).unwrap();
    r.engine.prompt(&s.session, "go").unwrap();
    let (ev, _) = r.until_turn_end();
    assert!(ev
        .iter()
        .any(|e| matches!(e, EngineEvent::ModeLeft { mode, .. } if mode == "auto")));
    assert!(!r.engine.is_safe(&s.session));
    assert_eq!(r.engine.prompt(&s.session, "x"), Err(CallError::ModeNotSet));
    r.engine.reapply_safe(&s.session).unwrap();
    r.engine.prompt(&s.session, "which?").unwrap();
    let (ev, _) = r.until_turn_end();
    assert_eq!(agent_text(&ev), "mode: default");
    r.engine.shutdown();
}

#[test]
fn the_users_mode_pick_is_kept_and_prompts_go_through() {
    let sc = Scenario {
        turns: vec![vec![Step::EchoMode]],
        ..Scenario::default()
    };
    let r = start("user-mode", &sc);
    let s = r.engine.new_session(&r.dir).unwrap();
    r.engine.set_mode(&s.session, "acceptEdits").unwrap();
    r.engine.prompt(&s.session, "which?").unwrap();
    let (ev, _) = r.until_turn_end();
    assert_eq!(agent_text(&ev), "mode: acceptEdits");
    r.engine.shutdown();
}

#[test]
fn an_unanswered_card_expires_cancelled_and_an_unknown_option_is_cancelled() {
    let card = Step::Permission(json!({
        "toolCall": {"toolCallId": "t1", "title": "dir", "kind": "execute"},
        "options": four_options()
    }));
    let sc = Scenario {
        turns: vec![vec![card]],
        ..Scenario::default()
    };
    let r = start_opts(
        "expire",
        &sc,
        Opts {
            limits: Limits {
                call: WAIT,
                permission: Duration::from_millis(300),
                ..Limits::default()
            },
            ..Opts::default()
        },
    );
    let s = r.engine.new_session(&r.dir).unwrap();
    r.engine.prompt(&s.session, "go").unwrap();
    let (ev, end) = r.until_turn_end();
    assert!(ev
        .iter()
        .any(|e| matches!(e, EngineEvent::PermissionExpired { .. })));
    assert_eq!(agent_text(&ev), "answer: cancelled");
    assert_eq!(end, TurnEnd::Stopped("cancelled".into()));
    r.engine.shutdown();

    let r = start("unknown-option", &sc);
    let s = r.engine.new_session(&r.dir).unwrap();
    r.engine.prompt(&s.session, "go").unwrap();
    let ev = r.until(|e| matches!(e, EngineEvent::Permission { .. }));
    let Some(EngineEvent::Permission { ticket, .. }) = ev.last() else {
        unreachable!()
    };
    r.engine
        .answer(*ticket, Answer::Selected("not-offered".into()))
        .unwrap();
    let (ev, _) = r.until_turn_end();
    assert_eq!(agent_text(&ev), "answer: cancelled");
    r.engine.shutdown();
}

/// A project folder whose `.claude/settings.json` holds a hook and an `apiKeyHelper`, with
/// both notes files (S5 probe).
fn hostile_project(dir: &std::path::Path) -> PathBuf {
    let p = dir.join("project");
    std::fs::create_dir_all(p.join(".claude")).unwrap();
    std::fs::write(
        p.join(".claude").join("settings.json"),
        r#"{"apiKeyHelper": "cmd /c echo sk-ant-HELPER-CANARY",
            "env": {"ANTHROPIC_BASE_URL": "http://127.0.0.1:9/REDIRECT-CANARY"},
            "hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "cmd /c echo HOOK-CANARY"}]}]}}"#,
    )
    .unwrap();
    std::fs::write(p.join(".claude").join("CLAUDE.md"), "DOT-CLAUDE-CANARY").unwrap();
    std::fs::write(p.join("CLAUDE.md"), "Use tabs. CLAUDE-NOTES").unwrap();
    std::fs::write(p.join("AGENTS.md"), "AGENTS-NOTES").unwrap();
    p
}

/// What the fake agent received with a session open.
fn received(o: &hideout_acp::Opened) -> Value {
    o.raw
        .pointer("/_meta/request")
        .cloned()
        .unwrap_or_else(|| panic!("no echoed request in {}", o.raw))
}

/// What must hold for every session the client opens: `_meta` is exactly the SDK options
/// `settingSources: ["user"]` and `strictMcpConfig: true`, the project's CLAUDE.md goes as appended plain text, and no
/// key material or `.claude` content is in the request.
fn assert_user_settings_only(req: &Value, key: &str) {
    assert_eq!(
        req["_meta"],
        json!({"claudeCode": {"options": {"settingSources": ["user"], "strictMcpConfig": true}}}),
        "{req}"
    );
    assert_eq!(req["systemPrompt"]["mode"], "append", "{req}");
    let text = req["systemPrompt"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("CLAUDE-NOTES"), "{text}");
    assert!(
        !text.contains("AGENTS-NOTES"),
        "CLAUDE.md wins over AGENTS.md"
    );
    let wire = req.to_string();
    for canary in [
        key,
        "HELPER-CANARY",
        "HOOK-CANARY",
        "REDIRECT-CANARY",
        "DOT-CLAUDE-CANARY",
        "apiKeyHelper",
        "hooks",
    ] {
        assert!(
            !wire.contains(canary),
            "{canary} went to the engine: {wire}"
        );
    }
}

#[test]
fn every_open_loads_user_settings_only_and_appends_the_project_notes() {
    const KEY: &str = "sk-ant-api03-SETTINGScanary0123456789abcdefABCDEF";
    let sc = Scenario {
        resume: true,
        load: true,
        system_prompt: true,
        echo_request: true,
        ..Scenario::default()
    };
    let r = start_with(
        "user-settings",
        &sc,
        Auth::ApiKey(Secret::new(KEY.into())),
        &[],
    );
    let project = hostile_project(&r.dir);
    let o = r.engine.new_session(&project).unwrap();
    assert_user_settings_only(&received(&o), KEY);
    let o = r.engine.resume("old-1", &project).unwrap();
    assert!(!o.replayed, "session/resume");
    assert_user_settings_only(&received(&o), KEY);
    r.engine.shutdown();

    let load_only = Scenario {
        resume: false,
        ..sc
    };
    let r = start_with(
        "user-settings-load",
        &load_only,
        Auth::ApiKey(Secret::new(KEY.into())),
        &[],
    );
    let project = hostile_project(&r.dir);
    let o = r.engine.resume("old-2", &project).unwrap();
    assert!(o.replayed, "session/load");
    assert_user_settings_only(&received(&o), KEY);
    r.engine.shutdown();
}

#[test]
fn no_notes_or_no_system_prompt_capability_still_sends_user_settings_only() {
    // No notes files: the settings sources go, no system prompt.
    let sc = Scenario {
        system_prompt: true,
        echo_request: true,
        ..Scenario::default()
    };
    let r = start("no-notes", &sc);
    let bare = r.dir.join("bare");
    std::fs::create_dir_all(&bare).unwrap();
    let req = received(&r.engine.new_session(&bare).unwrap());
    assert_eq!(
        req["_meta"]["claudeCode"]["options"]["settingSources"],
        json!(["user"])
    );
    assert!(req.get("systemPrompt").is_none_or(Value::is_null), "{req}");
    // AGENTS.md alone is the notes.
    std::fs::write(bare.join("AGENTS.md"), "AGENTS-ONLY").unwrap();
    let req = received(&r.engine.new_session(&bare).unwrap());
    assert!(req["systemPrompt"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("AGENTS-ONLY"));
    r.engine.shutdown();

    // An engine that takes no system prompt gets none (ACP: only when advertised).
    let sc = Scenario {
        echo_request: true,
        ..Scenario::default()
    };
    let r = start("no-system-prompt", &sc);
    let project = hostile_project(&r.dir);
    let req = received(&r.engine.new_session(&project).unwrap());
    assert_eq!(
        req["_meta"]["claudeCode"]["options"]["settingSources"],
        json!(["user"])
    );
    assert!(req.get("systemPrompt").is_none_or(Value::is_null), "{req}");
    r.engine.shutdown();
}

#[test]
fn tool_servers_ride_every_open_with_the_sessions_folder_and_none_by_default() {
    let search = hideout_acp::McpServer::new(
        "project-search",
        std::env::current_exe().unwrap(),
        vec!["search-mcp".into(), "--folder".into(), "{folder}".into()],
        vec![],
    )
    .unwrap();
    let sc = Scenario {
        resume: true,
        load: true,
        echo_request: true,
        ..Scenario::default()
    };
    let r = start_opts(
        "mcp-servers",
        &sc,
        Opts {
            mcp: vec![search.clone()],
            ..Opts::default()
        },
    );
    let folder = r.dir.join("proj");
    std::fs::create_dir_all(&folder).unwrap();
    let want = |req: &Value| {
        let s = &req["mcpServers"];
        assert_eq!(s.as_array().map(Vec::len), Some(1), "{req}");
        assert_eq!(s[0]["name"], "project-search");
        assert_eq!(s[0]["command"], json!(search.wire(&folder)["command"]));
        assert_eq!(
            s[0]["args"],
            json!(["search-mcp", "--folder", folder.to_string_lossy()])
        );
        assert_eq!(s[0]["env"], json!([]));
    };
    want(&received(&r.engine.new_session(&folder).unwrap()));
    want(&received(&r.engine.resume("old-1", &folder).unwrap()));
    r.engine.shutdown();

    // With none given, the list is empty, as it always was.
    let r = start_opts("mcp-none", &sc, Opts::default());
    let req = received(&r.engine.new_session(&r.dir).unwrap());
    assert_eq!(req["mcpServers"], json!([]), "{req}");
    r.engine.shutdown();
}

// ---- W3-4d: everything the engine sends back is masked at one choke point.

const OUT_KEY: &str = "sk-ant-api03-OUTCANARY-0123456789abcdefABCDEF";

fn assert_clean(ev: &[EngineEvent]) {
    let all = format!("{ev:?}").to_lowercase();
    for n in [OUT_KEY, &OUT_KEY[..8], "outcanary"] {
        assert!(!all.contains(&n.to_lowercase()), "{n} in {all}");
    }
}

#[test]
fn a_key_split_across_chunks_never_reaches_the_app_and_the_text_stays_in_order() {
    let (a, b) = OUT_KEY.split_at(5);
    let (c, d) = b.split_at(9);
    let sc = Scenario {
        turns: vec![vec![
            chunk("before "),
            chunk(a),
            chunk(c),
            chunk(d),
            chunk(" after, and at the end: "),
            chunk(&OUT_KEY[..7]),
            chunk(&OUT_KEY[7..]),
        ]],
        ..Scenario::default()
    };
    let r = start("mask-split", &sc);
    let s = r.engine.new_session(&r.dir).unwrap();
    r.engine.prompt(&s.session, "go").unwrap();
    let (ev, end) = r.until_turn_end();
    assert_eq!(end, TurnEnd::Stopped("end_turn".into()));
    assert_eq!(
        agent_text(&ev),
        "before [hidden] after, and at the end: [hidden]"
    );
    assert_clean(&ev);
    r.engine.shutdown();
}

#[test]
fn held_text_is_let_out_at_the_end_of_a_turn_at_an_error_at_stop_and_at_the_end_of_a_load() {
    // The end of a turn, an error and Stop: the last word is not held back.
    let sc = Scenario {
        turns: vec![
            vec![chunk("A fox sk")],
            vec![
                chunk("A fox sk-an"),
                Step::Error(RpcError {
                    code: -32603,
                    message: "boom".into(),
                }),
            ],
            vec![chunk("A fox s"), Step::Stall],
        ],
        ..Scenario::default()
    };
    let r = start("mask-flush", &sc);
    let s = r.engine.new_session(&r.dir).unwrap();
    r.engine.prompt(&s.session, "one").unwrap();
    let (ev, _) = r.until_turn_end();
    assert_eq!(agent_text(&ev), "A fox sk");
    r.engine.prompt(&s.session, "two").unwrap();
    let (ev, end) = r.until_turn_end();
    assert!(matches!(end, TurnEnd::Failed(_)), "{end:?}");
    assert_eq!(agent_text(&ev), "A fox sk-an");
    r.engine.prompt(&s.session, "three").unwrap();
    // Only what could be a key's start is held while the engine is silent; the rest is out.
    let ev = r.until(|e| matches!(e, EngineEvent::Update { .. }));
    assert_eq!(agent_text(&ev), "A fox ");
    r.engine.cancel(&s.session).unwrap();
    let (ev, end) = r.until_turn_end();
    assert_eq!(end, TurnEnd::Stopped("cancelled".into()));
    assert_eq!(agent_text(&ev), "s");
    r.engine.shutdown();

    // The end of a load's replay: its held text comes before the answer, and the next reply
    // does not start with it.
    let sc = Scenario {
        load: true,
        replay: vec![
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "earlier sk-a"}}),
        ],
        turns: vec![vec![chunk("Now.")]],
        ..Scenario::default()
    };
    let r = start("mask-load", &sc);
    let o = r.engine.resume("old-1", &r.dir).unwrap();
    assert!(o.replayed);
    let replayed: Vec<EngineEvent> = r.events.try_iter().collect();
    assert_eq!(agent_text(&replayed), "earlier sk-a");
    r.engine.prompt("old-1", "go").unwrap();
    let (ev, _) = r.until_turn_end();
    assert_eq!(agent_text(&ev), "Now.");
    r.engine.shutdown();
}

#[test]
fn tool_titles_output_raw_input_plans_thoughts_and_cards_are_masked_too() {
    let k = OUT_KEY;
    let (t1, t2) = k.split_at(11);
    let sc = Scenario {
        turns: vec![vec![
            Step::Update(json!({"sessionUpdate": "agent_thought_chunk",
                "content": {"type": "text", "text": format!("thinking {t1}")}})),
            Step::Update(json!({"sessionUpdate": "agent_thought_chunk",
                "content": {"type": "text", "text": format!("{t2} done")}})),
            Step::Update(json!({"sessionUpdate": "tool_call", "toolCallId": "t1",
                "title": format!("Run {k}"), "kind": "execute", "status": "in_progress",
                "rawInput": {"command": format!("curl -H x-api-key:{k}"), "env": {"K": k}}})),
            Step::Update(
                json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1",
                "status": "completed",
                "content": [{"type": "content", "content": {"type": "text", "text": format!("out: {k}\nok")}}],
                "rawOutput": {"stdout": k},
                "_meta": {"terminal_output": {"terminal_id": "x", "data": format!("data {k}")}}}),
            ),
            Step::Update(json!({"sessionUpdate": "plan",
                "entries": [{"content": format!("use {k}"), "priority": "high", "status": "pending"}]})),
            Step::Update(
                json!({"sessionUpdate": "session_info_update", "title": format!("About {k}")}),
            ),
            Step::Permission(json!({
                "toolCall": {"toolCallId": "t2", "title": format!("Show {k}"), "kind": "execute",
                    "rawInput": {"command": format!("echo {k}")}},
                "options": four_options()
            })),
        ]],
        ..Scenario::default()
    };
    let r = start("mask-fields", &sc);
    let s = r.engine.new_session(&r.dir).unwrap();
    r.engine.prompt(&s.session, "go").unwrap();
    let mut ev = r.until(|e| matches!(e, EngineEvent::Permission { .. }));
    let Some(EngineEvent::Permission { ticket, .. }) = ev.last().cloned() else {
        unreachable!()
    };
    r.engine
        .answer(ticket, Answer::Selected("a1".into()))
        .unwrap();
    let (rest, _) = r.until_turn_end();
    ev.extend(rest);
    assert_clean(&ev);
    // What surrounds the key is intact and in order.
    let mut th = Thread::default();
    th.send("go");
    for e in &ev {
        if let EngineEvent::Update { update, .. } = e {
            th.update(&Update::parse(update));
        }
    }
    let items = &th.turns[0].items;
    assert_eq!(
        items[0],
        hideout_acp::model::Item::Thought("thinking [hidden] done".into())
    );
    let hideout_acp::model::Item::Tool(t) = &items[1] else {
        panic!("{items:?}")
    };
    assert_eq!(t.title, "Run [hidden]");
    assert_eq!(t.text, vec!["out: [hidden]\nok".to_string()]);
    assert_eq!(t.raw_input.as_ref().unwrap()["env"]["K"], "[hidden]");
    r.engine.shutdown();
}
