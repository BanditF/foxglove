//! The Hideout-neutral conversation model (plan §2.1), in Codex's thread / turn / item /
//! approval shape. It is read from ACP's wire JSON (the `session/update` and
//! `session/request_permission` params, exactly as the transcript stores them), not from the
//! ACP crate's types, so a crate bump or a second engine changes the client, never the model
//! or the stored transcripts.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// What a tool call does (ACP `ToolKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Read,
    Edit,
    Delete,
    Move,
    Search,
    Execute,
    Think,
    Fetch,
    SwitchMode,
    Other,
}

impl ToolKind {
    fn parse(s: &str) -> ToolKind {
        match s {
            "read" => ToolKind::Read,
            "edit" => ToolKind::Edit,
            "delete" => ToolKind::Delete,
            "move" => ToolKind::Move,
            "search" => ToolKind::Search,
            "execute" => ToolKind::Execute,
            "think" => ToolKind::Think,
            "fetch" => ToolKind::Fetch,
            "switch_mode" => ToolKind::SwitchMode,
            _ => ToolKind::Other,
        }
    }

    /// Kinds that change files: their paths get a before-copy for Undo.
    pub fn changes_files(self) -> bool {
        matches!(self, ToolKind::Edit | ToolKind::Delete | ToolKind::Move)
    }
}

/// ACP `ToolCallStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
}

impl ToolStatus {
    fn parse(s: &str) -> Option<ToolStatus> {
        Some(match s {
            "pending" => ToolStatus::Pending,
            "in_progress" => ToolStatus::InProgress,
            "completed" => ToolStatus::Completed,
            "failed" => ToolStatus::Failed,
            _ => return None,
        })
    }
}

/// A `diff` content item: `old_text` absent means a new file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diff {
    pub path: String,
    pub old_text: Option<String>,
    pub new_text: String,
}

/// One tool call, as far as the updates so far tell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub title: String,
    pub kind: ToolKind,
    pub status: ToolStatus,
    pub diffs: Vec<Diff>,
    /// Text content items (command output and the like).
    pub text: Vec<String>,
    pub locations: Vec<String>,
    pub raw_input: Option<Value>,
}

impl ToolCall {
    fn new(id: &str) -> ToolCall {
        ToolCall {
            id: id.to_string(),
            title: String::new(),
            kind: ToolKind::Other,
            status: ToolStatus::Pending,
            diffs: vec![],
            text: vec![],
            locations: vec![],
            raw_input: None,
        }
    }

    /// Applies a `tool_call` or `tool_call_update` body: fields present replace, absent stay.
    pub fn apply(&mut self, v: &Value) {
        if let Some(t) = v.get("title").and_then(Value::as_str) {
            self.title = t.to_string();
        }
        if let Some(k) = v.get("kind").and_then(Value::as_str) {
            self.kind = ToolKind::parse(k);
        }
        if let Some(s) = v
            .get("status")
            .and_then(Value::as_str)
            .and_then(ToolStatus::parse)
        {
            self.status = s;
        }
        if let Some(items) = v.get("content").and_then(Value::as_array) {
            self.diffs.clear();
            self.text.clear();
            for c in items {
                match c.get("type").and_then(Value::as_str) {
                    Some("diff") => self.diffs.push(Diff {
                        path: str_of(c, "path"),
                        old_text: c.get("oldText").and_then(Value::as_str).map(str::to_string),
                        new_text: str_of(c, "newText"),
                    }),
                    Some("content") => {
                        if let Some(t) = c.get("content").and_then(block_text) {
                            self.text.push(t);
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(locs) = v.get("locations").and_then(Value::as_array) {
            self.locations = locs
                .iter()
                .filter_map(|l| l.get("path").and_then(Value::as_str).map(str::to_string))
                .collect();
        }
        if let Some(r) = v.get("rawInput") {
            self.raw_input = Some(r.clone());
        }
    }

    /// The paths this call changes: its diffs' paths, else its locations.
    pub fn paths(&self) -> Vec<String> {
        let mut out: Vec<String> = self.diffs.iter().map(|d| d.path.clone()).collect();
        if out.is_empty() {
            out = self.locations.clone();
        }
        out.dedup();
        out
    }

    /// The command of an `execute` call, from its raw input (`command`, a string or a list).
    pub fn command(&self) -> Option<String> {
        let c = self.raw_input.as_ref()?.get("command")?;
        match c {
            Value::String(s) => Some(s.clone()),
            Value::Array(a) => Some(
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            _ => None,
        }
    }
}

/// The longest title or path a card shows (the rest is cut with a count).
pub const SHOWN_LINE: usize = 300;

/// Display accessors (security review S6). The fields above keep the engine's text as
/// received, for the transcript and Undo; the UI draws a tool call only through these, which
/// write out control, direction and invisible characters and cut long values.
impl ToolCall {
    pub fn shown_title(&self) -> String {
        crate::visible::cut(&crate::visible::one_line(&self.title), SHOWN_LINE)
    }

    pub fn shown_paths(&self) -> Vec<String> {
        self.paths()
            .iter()
            .map(|p| crate::visible::cut(&crate::visible::one_line(p), SHOWN_LINE))
            .collect()
    }

    /// The command as one line, cut at `max` characters.
    pub fn shown_command(&self, max: usize) -> Option<String> {
        self.command()
            .map(|c| crate::visible::cut(&crate::visible::one_line(&c), max))
    }

    /// The text content items, line breaks kept.
    pub fn shown_text(&self) -> Vec<String> {
        self.text
            .iter()
            .map(|t| crate::visible::visible(t, true))
            .collect()
    }
}

fn str_of(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The text of a content block (`{"type":"text","text":..}`; a resource link shows its uri).
pub fn block_text(b: &Value) -> Option<String> {
    match b.get("type").and_then(Value::as_str) {
        Some("text") => b.get("text").and_then(Value::as_str).map(str::to_string),
        Some("resource_link") => b.get("uri").and_then(Value::as_str).map(str::to_string),
        _ => None,
    }
}

/// One `session/update`, read.
#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    UserText(String),
    AgentText(String),
    Thought(String),
    /// A new tool call (full body).
    ToolCall(Value),
    /// An update to a tool call by id (partial body).
    ToolUpdate(Value),
    Plan(Vec<String>),
    /// The engine switched mode by itself (`current_mode_update`).
    Mode(String),
    /// Config options changed (the mode list may live there).
    ConfigOptions(Value),
    /// Anything this model does not draw (commands list, session info...). Kept in the
    /// transcript as received.
    Other(String),
}

impl Update {
    /// Reads the `update` object of `session/update` params.
    pub fn parse(update: &Value) -> Update {
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or("");
        let text = || {
            update
                .get("content")
                .and_then(block_text)
                .unwrap_or_default()
        };
        match kind {
            "user_message_chunk" => Update::UserText(text()),
            "agent_message_chunk" => Update::AgentText(text()),
            "agent_thought_chunk" => Update::Thought(text()),
            "tool_call" => Update::ToolCall(update.clone()),
            "tool_call_update" => Update::ToolUpdate(update.clone()),
            "plan" => Update::Plan(
                update
                    .get("entries")
                    .and_then(Value::as_array)
                    .map(|e| {
                        e.iter()
                            .filter_map(|x| x.get("content").and_then(Value::as_str))
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default(),
            ),
            "current_mode_update" => Update::Mode(str_of(update, "currentModeId")),
            "config_option_update" => {
                Update::ConfigOptions(update.get("configOptions").cloned().unwrap_or(Value::Null))
            }
            other => Update::Other(other.to_string()),
        }
    }
}

/// ACP `PermissionOptionKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
}

/// One button of a card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalOption {
    pub id: String,
    /// The engine's own name for it.
    pub name: String,
    pub kind: OptionKind,
}

impl ApprovalOption {
    /// The button's words (plan §2.4): "Allow" and "Deny" for the once kinds; the engine's own
    /// name, which states the scope, for the always kinds.
    pub fn label(&self) -> String {
        match self.kind {
            OptionKind::AllowOnce => "Allow".into(),
            OptionKind::RejectOnce => "Deny".into(),
            _ => crate::visible::one_line(&self.name),
        }
    }
}

/// A permission request, read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Approval {
    pub tool: ToolCall,
    pub options: Vec<ApprovalOption>,
}

impl Approval {
    /// Reads `session/request_permission` params. `known` is the tool call as the updates so
    /// far drew it (the request's `toolCall` is an update to it).
    pub fn parse(params: &Value, known: Option<&ToolCall>) -> Option<Approval> {
        let tc = params.get("toolCall")?;
        let id = tc.get("toolCallId").and_then(Value::as_str)?;
        let mut tool = known.cloned().unwrap_or_else(|| ToolCall::new(id));
        tool.apply(tc);
        let options = params
            .get("options")?
            .as_array()?
            .iter()
            .filter_map(|o| {
                let kind = match o.get("kind")?.as_str()? {
                    "allow_once" => OptionKind::AllowOnce,
                    "allow_always" => OptionKind::AllowAlways,
                    "reject_once" => OptionKind::RejectOnce,
                    "reject_always" => OptionKind::RejectAlways,
                    _ => return None,
                };
                Some(ApprovalOption {
                    id: o.get("optionId")?.as_str()?.to_string(),
                    name: str_of(o, "name"),
                    kind,
                })
            })
            .collect::<Vec<_>>();
        if options.is_empty() {
            return None;
        }
        Some(Approval { tool, options })
    }

    /// Which card draws it.
    pub fn card(&self) -> Card {
        match self.tool.kind {
            k if k.changes_files() && !self.tool.diffs.is_empty() => Card::File,
            ToolKind::Execute => Card::Command,
            _ => Card::Plain,
        }
    }
}

/// The card shapes of plan §2.4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Card {
    File,
    Command,
    Plain,
}

/// The answer to a permission request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Answer {
    Selected(String),
    /// The turn was cancelled or Stop pressed: ACP requires this answer for a waiting card.
    Cancelled,
}

impl Answer {
    /// The `session/request_permission` result.
    pub fn to_json(&self) -> Value {
        match self {
            Answer::Selected(id) => json!({"outcome": {"outcome": "selected", "optionId": id}}),
            Answer::Cancelled => json!({"outcome": {"outcome": "cancelled"}}),
        }
    }
}

/// The engine's modes, from config options of category `mode` first, legacy modes second
/// (session modes are slated for removal).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modes {
    pub current: String,
    /// (id, name)
    pub available: Vec<(String, String)>,
    /// The config option id when the list came from config options; None for legacy modes.
    pub config_id: Option<String>,
}

impl Modes {
    /// Reads a `session/new`, `session/load` or `session/resume` result.
    pub fn from_session(result: &Value) -> Option<Modes> {
        result
            .get("configOptions")
            .and_then(Modes::from_config_options)
            .or_else(|| result.get("modes").and_then(Modes::from_legacy))
    }

    pub fn from_config_options(opts: &Value) -> Option<Modes> {
        let o = opts
            .as_array()?
            .iter()
            .find(|o| o.get("category").and_then(Value::as_str) == Some("mode"))?;
        let available = o
            .get("options")?
            .as_array()?
            .iter()
            .filter_map(|x| Some((x.get("value")?.as_str()?.to_string(), str_of(x, "name"))))
            .collect();
        Some(Modes {
            current: str_of(o, "currentValue"),
            available,
            config_id: Some(str_of(o, "id")),
        })
    }

    pub fn from_legacy(m: &Value) -> Option<Modes> {
        let available = m
            .get("availableModes")?
            .as_array()?
            .iter()
            .filter_map(|x| Some((x.get("id")?.as_str()?.to_string(), str_of(x, "name"))))
            .collect();
        Some(Modes {
            current: str_of(m, "currentModeId"),
            available,
            config_id: None,
        })
    }

    /// The chip's words: "Mode: {name}".
    pub fn chip(&self) -> String {
        let name = self
            .available
            .iter()
            .find(|(id, _)| *id == self.current)
            .map(|(_, n)| n.as_str())
            .unwrap_or(self.current.as_str());
        format!("Mode: {}", crate::visible::one_line(name))
    }
}

/// How a turn ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TurnEnd {
    /// ACP `stopReason` (`end_turn`, `max_tokens`, `refusal`, `cancelled`...).
    Stopped(String),
    Failed(Failure),
}

/// Why a turn or a start failed, one per refusal of plan §5.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Failure {
    /// Auth required, or no key saved.
    NeedsKey,
    /// The key was refused (401).
    KeyRefused,
    /// Out of credit (402 / credit balance).
    OutOfCredit,
    /// Anthropic could not be reached.
    Offline,
    /// The engine is missing or differs from its pins.
    NotInstalled,
    /// The engine process ended mid-turn.
    EngineStopped,
    /// The engine refused to pick the conversation up.
    ResumeRefused,
    /// The engine would not switch the session to its safe mode, so nothing was sent. Words
    /// (plan §5 style): "Claude Agent couldn't switch this conversation to ask before it acts,
    /// so your message wasn't sent. Press Retry; if it keeps failing, ask On-call to check the
    /// engine."
    ModeNotSet,
    /// Anything else, with the engine's message (shown as text only).
    Other(String),
}

/// ACP's auth-required error code.
pub const AUTH_REQUIRED: i64 = -32000;
/// ACP's resource-not-found error code (a `session/close` or `session/load` of an unknown id).
pub const NOT_FOUND: i64 = -32002;

impl Failure {
    /// Reads a JSON-RPC error the engine answered a prompt with.
    pub fn classify(code: i64, message: &str) -> Failure {
        let m = message.to_ascii_lowercase();
        let has = |w: &[&str]| w.iter().any(|x| m.contains(x));
        if code == AUTH_REQUIRED {
            Failure::NeedsKey
        } else if has(&["credit balance", "402", "billing", "insufficient credit"]) {
            Failure::OutOfCredit
        } else if has(&[
            "401",
            "invalid x-api-key",
            "authentication_error",
            "invalid api key",
        ]) {
            Failure::KeyRefused
        } else if has(&[
            "econnrefused",
            "enotfound",
            "etimedout",
            "econnreset",
            "fetch failed",
            "network",
            "connection error",
        ]) {
            Failure::Offline
        } else {
            Failure::Other(crate::visible::one_line(message))
        }
    }
}

/// One item of a turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Item {
    Text(String),
    Thought(String),
    Tool(ToolCall),
    Plan(Vec<String>),
    /// A card, with the answer once given.
    Approval {
        approval: Approval,
        answer: Option<Answer>,
    },
    /// The mode changed (by the engine or the user).
    Mode(String),
}

/// One turn: the user's message and what came back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Turn {
    pub user: String,
    pub items: Vec<Item>,
    pub end: Option<TurnEnd>,
}

/// A conversation as drawn: the fold of its transcript.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Thread {
    pub turns: Vec<Turn>,
    pub mode: Option<String>,
}

impl Thread {
    fn turn(&mut self) -> &mut Turn {
        if self.turns.last().is_none_or(|t| t.end.is_some()) {
            self.turns.push(Turn::default());
        }
        self.turns.last_mut().expect("pushed above")
    }

    /// The user sent `text`: a new turn.
    pub fn send(&mut self, text: &str) {
        self.turns.push(Turn {
            user: text.to_string(),
            ..Turn::default()
        });
    }

    /// The tool call `id` as drawn so far, newest first.
    pub fn tool(&self, id: &str) -> Option<&ToolCall> {
        self.turns
            .iter()
            .rev()
            .flat_map(|t| t.items.iter().rev())
            .find_map(|i| match i {
                Item::Tool(t) if t.id == id => Some(t),
                _ => None,
            })
    }

    fn tool_mut(&mut self, id: &str) -> Option<&mut ToolCall> {
        self.turns
            .iter_mut()
            .rev()
            .flat_map(|t| t.items.iter_mut().rev())
            .find_map(|i| match i {
                Item::Tool(t) if t.id == id => Some(t),
                _ => None,
            })
    }

    /// Folds one update in. Text chunks join the item before them when it is the same kind.
    pub fn update(&mut self, u: &Update) {
        match u {
            Update::UserText(t) => {
                let turn = self.turn();
                turn.user.push_str(t);
            }
            Update::AgentText(t) => {
                let turn = self.turn();
                match turn.items.last_mut() {
                    Some(Item::Text(s)) => s.push_str(t),
                    _ => turn.items.push(Item::Text(t.clone())),
                }
            }
            Update::Thought(t) => {
                let turn = self.turn();
                match turn.items.last_mut() {
                    Some(Item::Thought(s)) => s.push_str(t),
                    _ => turn.items.push(Item::Thought(t.clone())),
                }
            }
            Update::ToolCall(v) | Update::ToolUpdate(v) => {
                let Some(id) = v.get("toolCallId").and_then(Value::as_str) else {
                    return;
                };
                if let Some(t) = self.tool_mut(id) {
                    t.apply(v);
                } else {
                    let mut t = ToolCall::new(id);
                    t.apply(v);
                    self.turn().items.push(Item::Tool(t));
                }
            }
            Update::Plan(p) => self.turn().items.push(Item::Plan(p.clone())),
            Update::Mode(m) => {
                self.mode = Some(m.clone());
                self.turn().items.push(Item::Mode(m.clone()));
            }
            Update::ConfigOptions(v) => {
                if let Some(m) = Modes::from_config_options(v) {
                    self.mode = Some(m.current);
                }
            }
            Update::Other(_) => {}
        }
    }

    /// A card came.
    pub fn approval(&mut self, a: Approval) {
        if let Some(t) = self.tool_mut(&a.tool.id) {
            *t = a.tool.clone();
        }
        self.turn().items.push(Item::Approval {
            approval: a,
            answer: None,
        });
    }

    /// The card for tool call `tool_id` was answered.
    pub fn answered(&mut self, tool_id: &str, answer: Answer) {
        for t in self.turns.iter_mut().rev() {
            for i in t.items.iter_mut().rev() {
                if let Item::Approval {
                    approval,
                    answer: a @ None,
                } = i
                {
                    if approval.tool.id == tool_id {
                        *a = Some(answer);
                        return;
                    }
                }
            }
        }
    }

    /// The cards still waiting.
    pub fn waiting(&self) -> usize {
        self.turns
            .iter()
            .flat_map(|t| &t.items)
            .filter(|i| matches!(i, Item::Approval { answer: None, .. }))
            .count()
    }

    /// The running turn ended.
    pub fn end(&mut self, end: TurnEnd) {
        let cancelled = matches!(&end, TurnEnd::Stopped(r) if r == "cancelled")
            || matches!(end, TurnEnd::Failed(_));
        let turn = self.turn();
        if cancelled {
            for i in turn.items.iter_mut() {
                if let Item::Approval {
                    answer: a @ None, ..
                } = i
                {
                    *a = Some(Answer::Cancelled);
                }
            }
        }
        turn.end = Some(end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_values_write_hidden_characters_out_and_cut() {
        let mut t = ToolCall::new("t");
        t.apply(&json!({
            "title": "Edit a\u{202E}txt.exe",
            "locations": [{"path": "C:\\w\\a\u{200B}.rs"}],
            "rawInput": {"command": format!("echo hi\nrm -rf {}", "x".repeat(50))}
        }));
        assert_eq!(t.title, "Edit a\u{202E}txt.exe", "stored as received");
        assert_eq!(t.shown_title(), "Edit a\\u{202E}txt.exe");
        assert_eq!(t.shown_paths(), ["C:\\w\\a\\u{200B}.rs"]);
        let c = t.shown_command(20).unwrap();
        assert!(c.starts_with("echo hi\\u{000A}rm -r"), "{c}");
        assert!(c.ends_with("more characters."), "{c}");
    }

    fn upd(v: Value) -> Update {
        Update::parse(&v)
    }

    #[test]
    fn folds_text_tools_and_modes() {
        let mut th = Thread::default();
        th.send("make hello.txt");
        th.update(&upd(
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"On "}}),
        ));
        th.update(&upd(
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"it."}}),
        ));
        th.update(&upd(json!({"sessionUpdate":"tool_call","toolCallId":"t1","title":"Write hello.txt","kind":"edit","status":"pending",
            "content":[{"type":"diff","path":"C:\\w\\hello.txt","oldText":null,"newText":"hi"}]})));
        th.update(&upd(
            json!({"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed"}),
        ));
        th.update(&upd(
            json!({"sessionUpdate":"current_mode_update","currentModeId":"plan"}),
        ));
        th.end(TurnEnd::Stopped("end_turn".into()));
        let t = &th.turns[0];
        assert_eq!(t.user, "make hello.txt");
        assert_eq!(t.items[0], Item::Text("On it.".into()));
        let tool = th.tool("t1").unwrap();
        assert_eq!(tool.status, ToolStatus::Completed);
        assert_eq!(tool.kind, ToolKind::Edit);
        assert_eq!(tool.diffs[0].old_text, None);
        assert_eq!(tool.paths(), vec!["C:\\w\\hello.txt".to_string()]);
        assert_eq!(th.mode.as_deref(), Some("plan"));
    }

    #[test]
    fn approval_labels_and_answers() {
        let p = json!({"sessionId":"s","toolCall":{"toolCallId":"t2","title":"dir","kind":"execute","rawInput":{"command":"dir"}},
            "options":[{"optionId":"a1","name":"Allow","kind":"allow_once"},
                       {"optionId":"a2","name":"Always allow dir in this folder","kind":"allow_always"},
                       {"optionId":"r1","name":"Reject","kind":"reject_once"},
                       {"optionId":"r2","name":"Never allow dir","kind":"reject_always"}]});
        let a = Approval::parse(&p, None).unwrap();
        assert_eq!(a.card(), Card::Command);
        assert_eq!(a.tool.command().as_deref(), Some("dir"));
        let labels: Vec<String> = a.options.iter().map(ApprovalOption::label).collect();
        assert_eq!(
            labels,
            [
                "Allow",
                "Always allow dir in this folder",
                "Deny",
                "Never allow dir"
            ]
        );
        assert_eq!(
            Answer::Selected("a1".into()).to_json(),
            json!({"outcome":{"outcome":"selected","optionId":"a1"}})
        );
        let mut th = Thread::default();
        th.send("x");
        th.approval(a);
        assert_eq!(th.waiting(), 1);
        th.end(TurnEnd::Stopped("cancelled".into()));
        assert_eq!(
            th.waiting(),
            0,
            "a cancelled turn answers its cards cancelled"
        );
    }

    #[test]
    fn modes_prefer_config_options() {
        let r = json!({"sessionId":"s",
            "modes":{"currentModeId":"default","availableModes":[{"id":"default","name":"Manual"}]},
            "configOptions":[{"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":"acceptEdits",
                "options":[{"value":"default","name":"Manual"},{"value":"acceptEdits","name":"Accept edits"}]}]});
        let m = Modes::from_session(&r).unwrap();
        assert_eq!(m.config_id.as_deref(), Some("mode"));
        assert_eq!(m.chip(), "Mode: Accept edits");
        let legacy = json!({"modes":{"currentModeId":"plan","availableModes":[{"id":"plan","name":"Plan"}]}});
        let m = Modes::from_session(&legacy).unwrap();
        assert_eq!(m.config_id, None);
        assert_eq!(m.chip(), "Mode: Plan");
    }

    #[test]
    fn classifies_errors() {
        assert_eq!(
            Failure::classify(AUTH_REQUIRED, "Authentication required"),
            Failure::NeedsKey
        );
        assert_eq!(
            Failure::classify(-32603, "API Error: 401 invalid x-api-key"),
            Failure::KeyRefused
        );
        assert_eq!(
            Failure::classify(-32603, "Your credit balance is too low"),
            Failure::OutOfCredit
        );
        assert_eq!(
            Failure::classify(-32603, "fetch failed: ECONNREFUSED"),
            Failure::Offline
        );
        assert_eq!(
            Failure::classify(-32603, "odd\u{202E}"),
            Failure::Other("odd\\u{202E}".into())
        );
    }
}
