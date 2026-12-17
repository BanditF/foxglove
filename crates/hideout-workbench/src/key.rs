//! The API-key row of the Engines section (W3-4a; plan `review\workbench\w34-ux-plan.md` §2):
//! the one place the user pastes a key for Claude with your API key, and what the app knows of
//! it. Nothing here starts a conversation with the key: that is W3-4b.
//!
//! What must hold:
//! - **The key is the user's alone, and goes one way.** It is typed into the hub's own `secret`
//!   field and arrives only as that field's `submit`. It is moved at once into a
//!   [`hideout_acp::Secret`] (zeroed when dropped), checked by [`hideout_acp::check_api_key`],
//!   and handed to the hub once, as the value of `secrets.set` ([`Call::Set`]). It is never in
//!   a page, a vector, a log line, an error line, a file, `Debug` text or a channel: the row
//!   keeps only a yes or no.
//! - **A read keeps a yes or no.** `secrets.get` is asked at start, after the user's Allow
//!   (`module.grants`), after a Save or Remove, and when the Workbench page comes into sight;
//!   the answer's string moves into a `Secret` and is dropped at once ([`Row::got`]).
//! - **A missing reading is never "saved" or "no key".** Before the first answer the row says
//!   it is checking; a hub that refuses, can't answer or doesn't know the call says so and what
//!   to do. A reply for a read that a later press made stale is let go.
//! - **No Allow of ours.** The app never answers the hub's card: when the hub says the app
//!   isn't allowed yet, the row says where the user presses Allow.
//! - Words say "app", "Claude", "Hideout" and "Anthropic". Every refusal says what to do next,
//!   and each control's accessible name is its visible text.

use hideout_acp::{check_api_key, KeyProblem, Secret};
use serde_json::{json, Value};

use crate::page::{node, toned, with_children};

/// The name of the one secret the Workbench keeps (`[[secrets]]` in `module.toml`).
pub const NAME: &str = "anthropic-api-key";

/// Every id of the key block starts with this.
pub const PREFIX: &str = "wb-engine-key";
/// The block's value: the state in words. The keyboard goes here after a Save.
pub const VALUE: &str = "wb-engine-key";
pub const LINE: &str = "wb-engine-key-line";
pub const FIELD: &str = "wb-engine-key-field";
pub const BUTTONS: &str = "wb-engine-key-buttons";
pub const REPLACE: &str = "wb-engine-key-replace";
pub const REMOVE: &str = "wb-engine-key-remove";
pub const REMOVE_YES: &str = "wb-engine-key-remove-yes";
pub const KEEP: &str = "wb-engine-key-keep";
pub const CANCEL: &str = "wb-engine-key-cancel";
pub const SAID: &str = "wb-engine-key-said";
pub const NOTE: &str = "wb-engine-key-note";

pub const LABEL: &str = "Claude with your API key";
pub const FIELD_LABEL: &str = "API key";
pub const FIELD_LABEL_NEW: &str = "New API key";
pub const HINT: &str = "Paste your key";
pub const DESCRIPTION: &str = "Kept by Hideout on this PC and never shown again.";

pub const CHECKING: &str = "Checking…";
pub const NEEDS_OK: &str = "Needs your OK in Hideout";
pub const NO_KEY: &str = "No key saved";
pub const KEY_SAVED: &str = "Key saved";
pub const NOT_ACCEPTED: &str = "Anthropic didn't accept this key";
pub const CANT_KEEP: &str = "Can't keep a key yet";
pub const CANT_TELL: &str = "Can't tell if a key is saved";

pub const LINE_NEEDS_OK: &str = "Before the app can keep your API key, Hideout asks you once. Press Allow on the Workbench's card on Hideout's Apps page, then come back here. If this still shows after you pressed Allow, restart Hideout.";
pub const LINE_NO_KEY: &str = "Paste an API key from your Claude Console account (platform.claude.com, under API keys), then press Save.";
pub const LINE_NOT_ACCEPTED: &str = "Anthropic didn't accept the saved key. It may have been deleted or turned off in your Claude Console account. Make a new key there (platform.claude.com, under API keys), press Replace key and paste it.";
pub const LINE_REPLACE_NEW: &str = "Paste a new key from your Claude Console account (platform.claude.com, under API keys), then press Save.";
pub const NOT_API_KEY: &str = "The saved key isn't an API key";
pub const LINE_NOT_API_KEY: &str = "Press Replace key and paste an API key from your Claude Console account (platform.claude.com, under API keys).";
pub const LINE_CONFIRM: &str = "Remove your API key from this PC? Conversations with Claude with your API key stop after any reply they're writing, until you paste a key again. The Claude Console shows a key only when it's made, so you may need a new one.";
pub const LINE_OLD_HIDEOUT: &str =
    "This version of Hideout can't keep an API key for the app. Update Hideout, then come back here.";
pub const LINE_CANT_TELL: &str = "Hideout didn't answer when the app asked whether an API key is saved. Close this page and open it again. If it still says this, restart Hideout.";

pub const SAID_SAVED: &str = "Claude with your API key uses your key from your next message.";
pub const SAID_REPLACED: &str = "Key replaced. Conversations use the new key from your next message; a reply being written finishes first.";
pub const SAID_REMOVED: &str = "Key removed.";
pub const SAID_EMPTY: &str = "Nothing was pasted. Paste your key, then press Save.";
pub const SAID_SIGN_IN: &str = "That is a Claude sign-in code, not an API key. The app takes only API keys, which Anthropic bills separately from a Claude plan. Make one in your Claude Console account (platform.claude.com, under API keys), then paste it.";
pub const SAID_SHAPE: &str = "That doesn't look like an API key. Copy the whole key from your Claude Console account (it starts with sk-ant-api), then paste it again.";
pub const SAID_SAVE_FAILED: &str = "Hideout couldn't save the key on this PC. Paste it again and press Save. If it fails again, restart Hideout.";
pub const SAID_REMOVE_FAILED: &str = "Hideout couldn't remove the key on this PC. Press Remove key to try again. If it fails again, restart Hideout.";
pub const SAID_BUSY: &str =
    "Hideout is still working on the key. Wait a moment, then paste or press again.";
pub const SAID_STALE: &str = "This row changed. Look at it again, then press the button you want.";

pub const NOTE_WORDS: &str = "Conversations with Claude with your API key send your messages, and the files and command output Claude reads, to Anthropic. Anthropic charges your account for each reply; the conversation shows the cost so far. Conversations with Claude on this PC stay on this PC.";

/// What the app knows of the saved key. Never the key itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// No answer yet: never "no key".
    Checking,
    /// The hub answers 5: the user hasn't pressed Allow on the Workbench's card.
    NotAllowed,
    NoKey,
    Saved,
    /// A value is saved (on Hideout's Apps page, say) that is not an API key.
    NotAnApiKey,
    /// The hub has no `secrets` calls.
    Unsupported,
    /// The hub failed or gave an answer the app can't read.
    Unreadable,
}

/// What a write was for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Save,
    Replace,
    Remove,
}

/// What the app asks the hub next. `Debug` names the call only, never the key.
pub enum Call {
    Get,
    /// A write of the key itself. Never cloned.
    Set(Secret, Op),
    /// `secrets.set` with `value: null`.
    Remove,
}

impl std::fmt::Debug for Call {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Call::Get => "Call::Get",
            Call::Set(..) => "Call::Set(..)",
            Call::Remove => "Call::Remove",
        })
    }
}

/// The method and the `params` of a call, built where it is sent. `value` is borrowed from the
/// `Secret`: no other copy is made here.
pub struct Wire<'a> {
    pub method: &'static str,
    name: &'static str,
    value: Option<Option<&'a str>>,
}

impl serde::Serialize for Wire<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(None)?;
        m.serialize_entry("name", self.name)?;
        if let Some(v) = self.value {
            m.serialize_entry("value", &v)?;
        }
        m.end()
    }
}

impl Call {
    pub fn wire(&self) -> Wire<'_> {
        match self {
            Call::Get => Wire {
                method: "secrets.get",
                name: NAME,
                value: None,
            },
            Call::Set(k, _) => Wire {
                method: "secrets.set",
                name: NAME,
                value: Some(Some(k.expose())),
            },
            Call::Remove => Wire {
                method: "secrets.set",
                name: NAME,
                value: Some(None),
            },
        }
    }

    /// What was sent, for the answer's id.
    pub fn kind(&self) -> Sent {
        match self {
            Call::Get => Sent::Get,
            Call::Set(_, op) => Sent::Set(*op),
            Call::Remove => Sent::Set(Op::Remove),
        }
    }
}

/// A call that went out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    Get,
    Set(Op),
}

const FLAG_KEY: &str = "refused";

/// Whether `file` says the key was refused. Anything else (missing, torn, odd) is "no".
fn read_flag(file: &std::path::Path) -> bool {
    let bytes = match std::fs::read(file) {
        Ok(b) => b,
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                log::warn!(
                    "workbench: couldn't read the refused-key note ({})",
                    e.kind()
                );
            }
            return false;
        }
    };
    match serde_json::from_slice::<serde_json::Value>(&bytes) {
        Ok(v) => v.get(FLAG_KEY).and_then(|b| b.as_bool()) == Some(true),
        Err(_) => {
            log::warn!("workbench: the refused-key note is damaged; ignoring it");
            false
        }
    }
}

/// The file's name inside the Workbench data folder.
pub const FLAG_FILE: &str = "key-refused.json";

/// The row's state.
#[derive(Debug)]
pub struct Row {
    access: Access,
    /// Anthropic refused the key (W3-4c sets it; a Save or Remove clears it).
    refused: bool,
    /// (#1898) Where the refusal is remembered across restarts: a small file in the Workbench
    /// data folder. It holds the flag and nothing else, never the key.
    flag_file: Option<std::path::PathBuf>,
    replacing: bool,
    confirming: bool,
    said: Option<&'static str>,
    /// The request id of the read in flight, and whether a press made its answer stale.
    get: Option<i64>,
    stale: bool,
    /// The write in flight.
    set: Option<(i64, Op)>,
    /// Calls not sent yet, in order.
    queue: Vec<Call>,
    /// (W3-4b) The hub took a Replace or a Remove: engines that hold the old key are let go.
    retired: bool,
}

impl Default for Row {
    fn default() -> Row {
        Row::new()
    }
}

impl Row {
    pub fn new() -> Row {
        Row {
            access: Access::Checking,
            refused: false,
            flag_file: None,
            replacing: false,
            confirming: false,
            said: None,
            get: None,
            stale: false,
            set: None,
            queue: Vec::new(),
            retired: false,
        }
    }

    /// (#1898) A row that remembers "Anthropic didn't accept this key" in `file` (in the data
    /// folder the app resolved). A missing or unreadable file is "not refused"; it never fails.
    pub fn remembering(file: std::path::PathBuf) -> Row {
        let mut row = Row::new();
        row.refused = read_flag(&file);
        row.flag_file = Some(file);
        row
    }

    /// Sets the refusal and keeps the file in step (written or removed only when it changes).
    fn set_refused(&mut self, on: bool) {
        if self.refused == on {
            return;
        }
        self.refused = on;
        let Some(file) = &self.flag_file else { return };
        if on {
            let text = format!("{{\"{FLAG_KEY}\":true}}");
            if let Err(e) = hideout_acl::write_replace(file, text.as_bytes()) {
                log::warn!(
                    "workbench: couldn't remember the refused API key ({})",
                    e.kind()
                );
            }
        } else if let Err(e) = std::fs::remove_file(file) {
            if e.kind() != std::io::ErrorKind::NotFound {
                log::warn!(
                    "workbench: couldn't forget the refused API key ({})",
                    e.kind()
                );
            }
        }
    }

    pub fn access(&self) -> Access {
        self.access
    }

    /// Whether a key is saved, as far as the app knows. Unknown is not saved.
    pub fn has_key(&self) -> bool {
        self.access == Access::Saved
    }

    /// Whether something is saved, usable or not: Replace and Remove apply to it.
    pub fn has_value(&self) -> bool {
        matches!(self.access, Access::Saved | Access::NotAnApiKey)
    }

    pub fn is_refused(&self) -> bool {
        self.refused && self.has_key()
    }

    pub fn said(&self) -> Option<&'static str> {
        self.said
    }

    /// Anthropic didn't accept the key (a conversation's turn ended that way): W3-4c.
    pub fn key_refused(&mut self) {
        if self.has_key() {
            self.set_refused(true);
        }
    }

    /// A conversation with the key worked: the refusal is over.
    pub fn key_worked(&mut self) {
        self.set_refused(false);
    }

    /// Asks for a read: at start, after an Allow, after a Save or Remove and when the page
    /// comes into sight. One in flight is made stale and read again when it answers.
    pub fn want_read(&mut self) {
        if self.get.is_some() {
            self.stale = true;
        } else if !self.queue.iter().any(|c| matches!(c, Call::Get)) {
            self.queue.push(Call::Get);
        }
    }

    fn busy(&self) -> bool {
        self.set.is_some()
            || self
                .queue
                .iter()
                .any(|c| matches!(c, Call::Set(..) | Call::Remove))
    }

    /// Whether a Replace or Remove was taken by the hub since the last ask (W3-4b): once.
    pub fn take_retired(&mut self) -> bool {
        std::mem::take(&mut self.retired)
    }

    /// The calls to send now.
    pub fn take_calls(&mut self) -> Vec<Call> {
        std::mem::take(&mut self.queue)
    }

    /// A call went out as request `id`.
    pub fn sent(&mut self, id: i64, kind: Sent) {
        match kind {
            Sent::Get => self.get = Some(id),
            Sent::Set(op) => self.set = Some((id, op)),
        }
    }

    /// Whether `id` is one of the row's own requests.
    pub fn owns(&self, id: i64) -> bool {
        self.get == Some(id) || self.set.is_some_and(|(s, _)| s == id)
    }

    /// The answer to `secrets.get`. Keeps a yes or no; the value is moved into a `Secret` and
    /// dropped. Returns whether the page changed.
    pub fn got(
        &mut self,
        id: i64,
        outcome: Result<Value, foxglove_plugin::hideout::RpcError>,
    ) -> bool {
        if self.get != Some(id) {
            return false;
        }
        self.get = None;
        if std::mem::take(&mut self.stale) {
            // A press happened since this was asked: its answer may be old.
            self.queue.push(Call::Get);
            return false;
        }
        let access = match outcome {
            Ok(mut v) => match v.get_mut("value").map(Value::take) {
                Some(Value::String(s)) => {
                    let k = Secret::new(s);
                    let shape = check_api_key(k.expose());
                    drop(k);
                    match shape {
                        Ok(()) => Access::Saved,
                        Err(KeyProblem::Empty) => Access::NoKey,
                        Err(_) => Access::NotAnApiKey,
                    }
                }
                Some(Value::Null) => Access::NoKey,
                _ => Access::Unreadable,
            },
            Err(e) => {
                // The code only: the message is the hub's and never the row's to repeat.
                log::info!(
                    "workbench: the hub's answer about the API key was an error ({})",
                    e.code
                );
                match e.code {
                    foxglove_plugin::hideout::code::DENIED => Access::NotAllowed,
                    foxglove_plugin::hideout::code::METHOD_NOT_FOUND => Access::Unsupported,
                    _ => Access::Unreadable,
                }
            }
        };
        self.settle(access);
        // What the hub says now is what counts: an answer that says otherwise ends the
        // sentence that said the opposite.
        let said_saved = matches!(self.said, Some(SAID_SAVED | SAID_REPLACED));
        if (!self.has_value() && said_saved)
            || (self.has_value() && self.said == Some(SAID_REMOVED))
        {
            self.said = None;
        }
        true
    }

    /// The answer to a write. Returns whether the page changed.
    pub fn set_answered(
        &mut self,
        id: i64,
        outcome: Result<Value, foxglove_plugin::hideout::RpcError>,
    ) -> bool {
        let Some((sent, op)) = self.set else {
            return false;
        };
        if sent != id {
            return false;
        }
        self.set = None;
        match outcome {
            Ok(_) => {
                self.said = Some(match op {
                    Op::Save => SAID_SAVED,
                    Op::Replace => SAID_REPLACED,
                    Op::Remove => SAID_REMOVED,
                });
                self.settle(if op == Op::Remove {
                    Access::NoKey
                } else {
                    Access::Saved
                });
                self.set_refused(false);
                self.replacing = false;
                self.confirming = false;
                self.retired = self.retired || op != Op::Save;
                // What the hub says now is what counts.
                self.want_read();
            }
            Err(e) => {
                log::info!("workbench: the hub refused the API key write ({})", e.code);
                match e.code {
                    foxglove_plugin::hideout::code::DENIED => {
                        self.said = None;
                        self.settle(Access::NotAllowed);
                    }
                    foxglove_plugin::hideout::code::METHOD_NOT_FOUND => {
                        self.said = None;
                        self.settle(Access::Unsupported);
                    }
                    _ => {
                        self.said = Some(if op == Op::Remove {
                            SAID_REMOVE_FAILED
                        } else {
                            SAID_SAVE_FAILED
                        });
                        self.confirming = false;
                    }
                }
            }
        }
        true
    }

    fn settle(&mut self, access: Access) {
        self.access = access;
        // Only a key that is really gone ends the refusal; a hub that can't answer yet leaves
        // what was remembered alone (#1898).
        if matches!(access, Access::NoKey | Access::NotAnApiKey) {
            self.set_refused(false);
        }
        if !self.has_value() {
            self.confirming = false;
            self.replacing = false;
        }
    }

    /// A press or a submit on the key block. `value` is the event's value: for `submit` it is
    /// the pasted text and is moved out and dropped here. Returns whether the page changed.
    pub fn event(&mut self, node: &str, kind: &str, value: Value) -> bool {
        match (node, kind) {
            (FIELD, "submit") => self.submitted(value),
            (REPLACE, "click") if self.has_value() && !self.replacing && !self.confirming => {
                self.said = None;
                self.replacing = true;
                true
            }
            (CANCEL, "click") if self.replacing => {
                self.said = None;
                self.replacing = false;
                true
            }
            (REMOVE, "click") if self.has_value() && !self.replacing && !self.confirming => {
                self.said = None;
                self.confirming = true;
                true
            }
            (KEEP, "click") if self.confirming => {
                self.said = None;
                self.confirming = false;
                true
            }
            (REMOVE_YES, "click") if self.confirming => {
                if self.busy() {
                    self.said = Some(SAID_BUSY);
                    return true;
                }
                self.said = None;
                self.confirming = false;
                self.queue.push(Call::Remove);
                true
            }
            // A button that isn't drawn now, or a control that isn't ours.
            _ => {
                drop(value);
                self.said = Some(SAID_STALE);
                true
            }
        }
    }

    /// The field's text arrived. Checked here, once; only the shape's problem is kept.
    fn submitted(&mut self, value: Value) -> bool {
        let shown = self.access == Access::NoKey || (self.has_value() && self.replacing);
        let secret = match value {
            Value::String(s) => Secret::new(s),
            _ => Secret::new(String::new()),
        };
        if self.access == Access::NotAllowed {
            // The line already says what to do.
            self.said = None;
            return true;
        }
        if !shown {
            self.said = Some(SAID_STALE);
            return true;
        }
        if self.busy() {
            self.said = Some(SAID_BUSY);
            return true;
        }
        match check_api_key(secret.expose()) {
            Err(KeyProblem::Empty) => self.said = Some(SAID_EMPTY),
            Err(KeyProblem::SignInCode) => self.said = Some(SAID_SIGN_IN),
            Err(KeyProblem::Shape) => self.said = Some(SAID_SHAPE),
            Ok(()) => {
                self.said = None;
                let op = if self.has_value() {
                    Op::Replace
                } else {
                    Op::Save
                };
                self.queue.push(Call::Set(secret.trimmed(), op));
            }
        }
        true
    }

    /// The rows, after the Memory rows of the Engines section.
    pub fn rows(&self) -> Vec<Value> {
        let (value, tone, line): (&str, &str, Option<(&str, &str)>) = match self.access {
            Access::Checking => (CHECKING, "active", None),
            Access::NotAllowed => (NEEDS_OK, "attention", Some((LINE_NEEDS_OK, "attention"))),
            Access::NoKey => (NO_KEY, "off", Some((LINE_NO_KEY, "off"))),
            Access::Saved | Access::NotAnApiKey => {
                let bad = self.access == Access::NotAnApiKey;
                let refused = bad || self.refused;
                let (value, tone) = if bad {
                    (NOT_API_KEY, "attention")
                } else if refused {
                    (NOT_ACCEPTED, "attention")
                } else {
                    (KEY_SAVED, "ok")
                };
                let line = if self.confirming {
                    Some((LINE_CONFIRM, "attention"))
                } else if refused && self.replacing {
                    Some((LINE_REPLACE_NEW, "attention"))
                } else if bad {
                    Some((LINE_NOT_API_KEY, "attention"))
                } else if refused {
                    Some((LINE_NOT_ACCEPTED, "attention"))
                } else {
                    None
                };
                (value, tone, line)
            }
            Access::Unsupported => (
                CANT_KEEP,
                "attention",
                Some((LINE_OLD_HIDEOUT, "attention")),
            ),
            Access::Unreadable => (CANT_TELL, "attention", Some((LINE_CANT_TELL, "attention"))),
        };
        let mut out = vec![node(
            "value",
            VALUE,
            json!({"label": LABEL, "value": value, "tone": tone, "live": true}),
        )];
        if let Some((text, tone)) = line {
            let mut l = toned(LINE, text, tone);
            // The Remove question is heard when it appears (the value beside it doesn't change).
            if self.confirming {
                l["props"]["live"] = json!(true);
            }
            out.push(l);
        }
        let field = |label: &str| {
            node(
                "text_input",
                FIELD,
                json!({"label": label, "hint": HINT, "description": DESCRIPTION,
                       "secret": true, "focus_after": VALUE}),
            )
        };
        let button = |id: &str, label: &str, focus: Option<&str>| {
            let mut p = json!({"label": label});
            if let Some(f) = focus {
                p["focus_after"] = json!(f);
            }
            node("button", id, p)
        };
        match self.access {
            Access::NoKey => out.push(field(FIELD_LABEL)),
            Access::Saved | Access::NotAnApiKey if self.replacing => {
                out.push(field(FIELD_LABEL_NEW));
                out.push(with_children(
                    node("row", BUTTONS, json!({})),
                    vec![button(CANCEL, "Cancel", Some(VALUE))],
                ));
            }
            Access::Saved | Access::NotAnApiKey if self.confirming => out.push(with_children(
                node("row", BUTTONS, json!({})),
                vec![
                    button(REMOVE_YES, "Remove key", Some(VALUE)),
                    button(KEEP, "Keep key", Some(VALUE)),
                ],
            )),
            Access::Saved | Access::NotAnApiKey => out.push(with_children(
                node("row", BUTTONS, json!({})),
                vec![
                    button(REPLACE, "Replace key", Some(VALUE)),
                    button(REMOVE, "Remove key", Some(VALUE)),
                ],
            )),
            _ => {}
        }
        if let Some(said) = self.said {
            // Good answers are quiet; a refusal or a failure stands out from the note below it.
            let good = matches!(said, SAID_SAVED | SAID_REPLACED | SAID_REMOVED);
            let mut l = toned(SAID, said, if good { "off" } else { "attention" });
            l["props"]["live"] = json!(true);
            out.push(l);
        }
        out.push(toned(NOTE, NOTE_WORDS, "off"));
        out
    }
}
