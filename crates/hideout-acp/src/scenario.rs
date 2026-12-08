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
    /// `session/set_mode` (and the mode config option) fail with this error (the client must
    /// then refuse to prompt).
    pub set_mode_error: Option<RpcError>,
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
    /// Move the session to this mode by itself and say so with a `current_mode_update`.
    OwnMode(String),
    /// Write this many bytes to stdout with no newline (the overlong-line test).
    Flood(usize),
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
