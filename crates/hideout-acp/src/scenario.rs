//! The fake agent's script (A2): what `hideout-fake-acp` answers, as JSON. Vectors follow the
//! ACP spec's own examples first; the engine probe's (A0) real transcripts replace them when
//! they land, in the same shape.
//!
//! ```json
//! { "session": {"modes": {...}, "configOptions": [...]},
//!   "resume": true, "load": true, "close": "ok",
//!   "replay": [ {"sessionUpdate": "..."} ],
//!   "turns": [ [ {"update": {...}}, {"permission": {...}}, {"stop": "end_turn"} ] ] }
//! ```
//!
//! [`from_transcript`] turns a recorded transcript of the real engine (A0) into the same
//! shape, so its message sequences replay through the fake.
//!
//! Turn `n` (0-based) of a session answers the `n`th prompt; past the last, the last repeats.
//!
//! Like Claude Agent (A0), every session starts in mode "auto", and a prompt to a session still in
//! "auto" fails: the client must set its safe mode first.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One fake agent's behaviour.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Scenario {
    /// Extra fields of the `session/new`, `session/load` and `session/resume` results (modes,
    /// config options).
    pub session: Value,
    /// Advertise `sessionCapabilities.resume`.
    pub resume: bool,
    /// Advertise `loadSession`.
    pub load: bool,
    /// Advertise `sessionCapabilities.close`; `"ok"` closes, `"not_found"` answers -32002.
    pub close: Option<String>,
    /// `session/new` fails with this error (auth required, for instance).
    pub new_error: Option<RpcError>,
    /// `session/resume` / `session/load` fail with this error.
    pub resume_error: Option<RpcError>,
    /// `session/resume` alone fails with this error; `session/load` still answers (the
    /// resume-then-load fallback).
    pub resume_only_error: Option<RpcError>,
    /// `session/set_mode` (and the mode config option) fail with this error (the client must
    /// then refuse to prompt).
    pub set_mode_error: Option<RpcError>,
    /// `session/set_mode` (and the mode config option) answer this many calls, then fail with
    /// `set_mode_error_later` (an engine that took the safe mode at its start and won't switch
    /// again).
    pub set_mode_ok_calls: Option<u32>,
    pub set_mode_error_later: Option<RpcError>,
    /// `session/set_config_option` of any other option (the model) fails with this error.
    pub config_error: Option<RpcError>,
    /// `session/resume` / `session/load` wait this long before they answer (the prompt-during-
    /// resume race test).
    pub resume_delay_ms: u64,
    /// What `session/load` replays before it answers.
    pub replay: Vec<Value>,
    /// One list of steps per prompt.
    pub turns: Vec<Vec<Step>>,
    /// Write every variable name of the agent's environment, and the value of any variable
    /// whose name ends in `_KEY`, to stderr at start (the key canary test).
    pub echo_env: bool,
    /// Advertise `sessionCapabilities.systemPrompt` (appended instructions).
    pub system_prompt: bool,
    /// Answer `session/new`, `session/load` and `session/resume` with the request as received
    /// in `_meta.request` (the settings-sources and project-notes tests).
    pub echo_request: bool,
    /// Keep each session as Claude Agent does (A0): ids are UUIDs, and opening a session writes
    /// `<CLAUDE_CONFIG_DIR>\projects\<key>\<id>.jsonl` and the project's `memory\` and holds
    /// the transcript open without delete sharing until the process ends (the delete-forever
    /// tests: a live engine's files can't go until it is closed).
    pub keep_sessions: bool,
    /// `session/close` waits this long before it answers (the delete-during-close test: an
    /// engine that is closing still holds its files).
    pub close_delay_ms: u64,
}

/// A JSON-RPC error to answer with.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

/// One thing the fake agent does during a turn.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    /// Send this `update` in a `session/update` notification.
    Update(Value),
    /// Ask `session/request_permission` with these params (without `sessionId`), wait for the
    /// answer, then say it as agent text: `answer: <optionId>` or `answer: cancelled`.
    Permission(Value),
    /// Answer the prompt with this error.
    Error(RpcError),
    /// Answer the prompt with this stop reason (the default at the end of the steps is
    /// `end_turn`).
    Stop(String),
    /// Exit the process with this code mid-turn.
    Crash(i32),
    /// Send nothing until the turn is cancelled, then answer `cancelled`.
    Stall,
    /// Send one agent text chunk of this many characters.
    BigText(usize),
    /// Write a file (relative to the session's folder) with no tool update first: the "edit
    /// with no pending update" case.
    WriteFile { path: String, text: String },
    /// Say the values of every variable whose name ends in `_KEY` as agent text (the model
    /// echoing its environment, for the canary test).
    EchoKeys,
    /// Say the session's current mode as agent text: `mode: <id>`.
    EchoMode,
    /// Say the prompt's text as agent text: `prompt: <text>` (the Workbench's note after an
    /// Undo, A3 S4).
    EchoPrompt,
    /// Say `env: NAME=value` (`NAME=-` when it is not set) for each named variable as agent text
    /// (the Workbench's context-settings tests, plan C1). A name outside a short fixed list is
    /// answered `NAME=(hidden)`.
    EchoEnv(Vec<String>),
    /// Say what the child itself was started with, as agent text, for the key route's tests
    /// (W3-4b): `names: A,B,...` (every environment variable's name, sorted), `args: ...` (its
    /// command line after the program, joined by a space) and `key: len=N fnv=HEX` for
    /// `ANTHROPIC_API_KEY` (a length and a one-way figure, never the key; `key: -` when there
    /// is none), and `scrub: <value>` for `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB` (`-` when not set).
    EchoChild,
    /// Move the session to this mode by itself and say so with a `current_mode_update`.
    OwnMode(String),
    /// Write this many bytes to stdout with no newline (the overlong-line test).
    Flood(usize),
}

/// A recorded ACP transcript (the engine probe's `acp-s*.jsonl`) as fake-agent scenarios,
/// one per engine run (each `initialize`). Each line is `> ` (client to engine) or `< ` (engine
/// to client) and one JSON-RPC message; a line that isn't whole JSON (the probe cut lines at
/// 8,000 bytes) is skipped, except that a cut `> ` line still starts a prompt when it names
/// `session/prompt`.
///
/// What is kept: the first `session/new` result's modes and config options as the session;
/// per prompt, every `session/update` and `session/request_permission` the engine sent, then
/// the stop reason (or error) of its answer. Updates outside a prompt (answers to set_mode,
/// sign-in status) are left out: the client under test makes its own calls.
pub fn from_transcript(text: &str) -> Vec<Scenario> {
    let mut runs: Vec<Scenario> = Vec::new();
    let mut turn: Option<Vec<Step>> = None;
    for line in text.lines() {
        let (dir, body) = match line.split_at_checked(2) {
            Some(("> ", b)) => ('>', b),
            Some(("< ", b)) => ('<', b),
            _ => continue,
        };
        let msg: Option<Value> = serde_json::from_str(body).ok();
        let method = msg
            .as_ref()
            .and_then(|m| m.get("method"))
            .and_then(Value::as_str)
            .map(str::to_string);
        if dir == '>' {
            if method.as_deref() == Some("initialize") || body.contains(r#""method": "initialize""#)
            {
                runs.push(Scenario::default());
                turn = None;
            } else if method.as_deref() == Some("session/prompt")
                || body.contains(r#""method": "session/prompt""#)
            {
                if let (Some(t), Some(run)) = (turn.take(), runs.last_mut()) {
                    run.turns.push(t);
                }
                turn = Some(Vec::new());
            }
            continue;
        }
        let (Some(msg), Some(run)) = (msg, runs.last_mut()) else {
            continue;
        };
        match method.as_deref() {
            Some("session/update") => {
                if let (Some(t), Some(u)) = (turn.as_mut(), msg.pointer("/params/update")) {
                    t.push(Step::Update(u.clone()));
                }
            }
            Some("session/request_permission") => {
                if let (Some(t), Some(Value::Object(p))) = (turn.as_mut(), msg.get("params")) {
                    let mut p = p.clone();
                    p.remove("sessionId");
                    t.push(Step::Permission(Value::Object(p)));
                }
            }
            Some(_) => {}
            None => {
                if let Some(r) = msg.get("result") {
                    if r.get("sessionId").is_some() && run.session.is_null() {
                        let mut v = serde_json::Map::new();
                        for k in ["modes", "configOptions"] {
                            if let Some(x) = r.get(k) {
                                v.insert(k.into(), x.clone());
                            }
                        }
                        run.session = Value::Object(v);
                    } else if let Some(stop) = r.get("stopReason").and_then(Value::as_str) {
                        if let Some(mut t) = turn.take() {
                            t.push(Step::Stop(stop.into()));
                            run.turns.push(t);
                        }
                    }
                } else if let Some(e) = msg.get("error") {
                    if let Some(mut t) = turn.take() {
                        t.push(Step::Error(RpcError {
                            code: e.get("code").and_then(Value::as_i64).unwrap_or(-32603),
                            message: e
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .into(),
                        }));
                        run.turns.push(t);
                    }
                }
            }
        }
    }
    if let (Some(t), Some(run)) = (turn, runs.last_mut()) {
        run.turns.push(t);
    }
    runs
}

impl Scenario {
    /// The steps that answer prompt `n`.
    pub fn turn(&self, n: usize) -> &[Step] {
        if self.turns.is_empty() {
            return &[];
        }
        &self.turns[n.min(self.turns.len() - 1)]
    }
}
