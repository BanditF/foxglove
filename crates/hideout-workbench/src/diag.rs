//! The Workbench's own diagnostic lines (wake diagnosis): one bounded line each, to stderr,
//! which the hub keeps in `logs\hideout.<app id>.log` (the app's stderr, contract §7.5).
//!
//! What must hold:
//! - **No content.** A line names a hub method, an error's code and id, the hub's state word
//!   for a local service and the hub's own refusal or failure words for it. Never chat text, a
//!   prompt, a file's contents, a key or a token: the general call-failure line carries no
//!   message at all, only for `local.service.*` (whose words name the app and the program).
//! - **Bounded.** Each line is one line (control characters become spaces) of at most
//!   [`MAX_LINE`] characters.
//! - **Decisions once.** Why the warm-up did not ask the hub to start the server is said when
//!   the reason changes, never again while it stays the same ([`Decisions`]).

use std::sync::{Arc, Mutex};

use foxglove_plugin::hideout::RpcError;

/// Where the lines go: stderr in the app, a recorder in tests.
pub type Sink = Arc<dyn Fn(&str) + Send + Sync>;

/// The longest line, in characters.
pub const MAX_LINE: usize = 240;

/// Every line starts with this.
pub const PREFIX: &str = "workbench: ";

/// The app's sink: one line to stderr.
pub fn stderr() -> Sink {
    Arc::new(|line: &str| eprintln!("{line}"))
}

/// `text` as one line: the prefix, control characters as spaces, at most [`MAX_LINE`]
/// characters (cut with an ellipsis).
pub fn bounded(text: &str) -> String {
    bounded_to(text, MAX_LINE)
}

/// The longest line of an engine start's failure (#2015): it names two folders and a file.
pub const START_LINE: usize = 480;

/// [`bounded`] with its own limit `max`.
pub fn bounded_to(text: &str, max: usize) -> String {
    one_line(&format!("{PREFIX}{text}"), max)
}

/// The longest line the app hands the hub for `hideout.log` (`module.log`, contract 1.52): it
/// names up to three folders, the settings file and the variables seen. The hub cuts at the
/// same length.
pub const HUB_LINE: usize = 1000;

/// `text` as one line for the hub's log: no prefix (the hub names the app), control characters
/// as spaces, at most [`HUB_LINE`] characters.
pub fn hub_bounded(text: &str) -> String {
    one_line(text, HUB_LINE)
}

fn one_line(text: &str, max: usize) -> String {
    let line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if line.chars().count() <= max {
        return line;
    }
    let mut cut: String = line.chars().take(max - 1).collect();
    cut.push('…');
    cut
}

/// Whether `method` is one of the local-service calls, whose refusal words may be logged.
fn local_service(method: &str) -> bool {
    method.starts_with("local.service.")
}

/// The line for a hub call that failed: the method, the code and the error's id; for a
/// local-service call also the hub's words (its why).
pub fn call_failed(method: &str, e: &RpcError) -> String {
    let id = e
        .data
        .as_ref()
        .and_then(|d| d.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or("-");
    let mut text = format!("hub call {method} failed: code {} id {id}", e.code);
    if local_service(method) {
        let why = e
            .data
            .as_ref()
            .and_then(|d| d.get("reason"))
            .and_then(|v| v.as_str())
            .unwrap_or(&e.message);
        text.push_str(": ");
        text.push_str(why);
    }
    bounded(&text)
}

/// The line for the hub's word on the local server when it is a failure: its state and the
/// hub's reason, if it gave one.
pub fn server_failed(service: &str, state: &str, reason: Option<&str>) -> String {
    match reason {
        Some(why) => bounded(&format!("local service {service} {state}: {why}")),
        None => bounded(&format!("local service {service} {state}")),
    }
}

/// Why the warm-up did not ask the hub to start the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoStart {
    /// A warm-up already runs: it asks (or asked) itself.
    InFlight,
    /// The model the page wants is ready.
    Ready,
    /// The app's first read of Gaming mode isn't answered yet; it begins after.
    GamingRead,
    /// Gaming mode is on.
    Gaming,
    /// The graphics card is set aside for a game.
    Reserved,
    /// The server answers already: nothing to start.
    Answers,
    /// The server's tool isn't on this PC (its path, expanded, isn't a file).
    NoTool,
    /// A reply, a tool or a card holds the model.
    Turn,
    /// The model is going to sleep.
    Idling,
    /// The last wake failed: Retry or Send tries again, typing doesn't.
    Failed,
}

impl NoStart {
    pub fn words(self) -> &'static str {
        match self {
            NoStart::InFlight => "a wake already runs",
            NoStart::Ready => "the model is ready",
            NoStart::GamingRead => "waiting for the Gaming mode read",
            NoStart::Gaming => "Gaming mode is on",
            NoStart::Reserved => "the graphics card is set aside",
            NoStart::Answers => "the server answers already",
            NoStart::NoTool => "the server's tool isn't on this PC",
            NoStart::Turn => "a turn holds the model",
            NoStart::Idling => "the model is going to sleep",
            NoStart::Failed => "the last wake failed; Retry or Send tries again",
        }
    }
}

/// What the warm-up decided last about the hub's start: said only when it changes.
pub struct Decisions {
    sink: Mutex<Sink>,
    last: Mutex<Option<Option<NoStart>>>,
    /// (Gaming v2) What names the hold in a "Gaming mode is on" line: the game, or the toggle.
    gaming_note: Mutex<Option<String>>,
}

impl Decisions {
    pub fn new(sink: Sink) -> Decisions {
        Decisions {
            sink: Mutex::new(sink),
            last: Mutex::new(None),
            gaming_note: Mutex::new(None),
        }
    }

    /// (Gaming v2) The words that name the hold in the log, as last told.
    pub fn set_gaming_note(&self, note: String) {
        *self.gaming_note.lock().unwrap_or_else(|p| p.into_inner()) = Some(note);
    }

    /// Where the lines go from now.
    pub fn set_sink(&self, sink: Sink) {
        *self.sink.lock().unwrap_or_else(|p| p.into_inner()) = sink;
    }

    /// One line, now.
    pub fn say(&self, line: &str) {
        let sink = self.sink.lock().unwrap_or_else(|p| p.into_inner()).clone();
        sink(line);
    }

    /// The start was not asked, for `why`: one line when that differs from the last decision.
    pub fn no_start(&self, why: NoStart) {
        self.decided(Some(why));
    }

    /// The start was asked: one line when the last decision was another.
    pub fn start_asked(&self) {
        self.decided(None);
    }

    fn decided(&self, now: Option<NoStart>) {
        {
            let mut last = self.last.lock().unwrap_or_else(|p| p.into_inner());
            if *last == Some(now) {
                return;
            }
            *last = Some(now);
        }
        let line = match now {
            Some(NoStart::Gaming) => {
                let note = self.gaming_note.lock().unwrap_or_else(|p| p.into_inner());
                let words = note.as_deref().unwrap_or(NoStart::Gaming.words());
                bounded(&format!("local start not asked: {words}"))
            }
            Some(why) => bounded(&format!("local start not asked: {}", why.words())),
            None => bounded("local start asked"),
        };
        self.say(&line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn recorder() -> (Sink, Arc<Mutex<Vec<String>>>) {
        let got = Arc::new(Mutex::new(Vec::new()));
        let g = got.clone();
        (
            Arc::new(move |l: &str| g.lock().unwrap().push(l.to_string())),
            got,
        )
    }

    #[test]
    fn a_line_is_one_line_and_bounded() {
        assert_eq!(bounded("a\nb\rc\td"), "workbench: a b c d");
        let long = bounded(&"x".repeat(1000));
        assert_eq!(long.chars().count(), MAX_LINE);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn a_failed_call_names_method_code_and_id_and_only_a_local_service_its_words() {
        let e = RpcError {
            code: 5,
            message: "secret words of some file".into(),
            data: Some(json!({"id": "files.denied", "reason": "C:\\a\\b.txt: no"})),
        };
        let line = call_failed("files.read", &e);
        assert_eq!(
            line,
            "workbench: hub call files.read failed: code 5 id files.denied"
        );
        let e = RpcError {
            code: 5,
            message: String::new(),
            data: Some(json!({"id": "local.denied", "reason": "Workbench needs permission"})),
        };
        assert_eq!(
            call_failed("local.service.start", &e),
            "workbench: hub call local.service.start failed: code 5 id local.denied: \
             Workbench needs permission"
        );
        let bare = RpcError::new(-32601, "not served");
        assert_eq!(
            call_failed("local.service.stop", &bare),
            "workbench: hub call local.service.stop failed: code -32601 id -: not served"
        );
    }

    #[test]
    fn a_decision_is_said_once_until_it_changes() {
        let (sink, got) = recorder();
        let d = Decisions::new(sink);
        d.no_start(NoStart::Gaming);
        d.no_start(NoStart::Gaming);
        d.no_start(NoStart::Reserved);
        d.start_asked();
        d.start_asked();
        d.no_start(NoStart::Gaming);
        assert_eq!(
            *got.lock().unwrap(),
            vec![
                "workbench: local start not asked: Gaming mode is on",
                "workbench: local start not asked: the graphics card is set aside",
                "workbench: local start asked",
                "workbench: local start not asked: Gaming mode is on",
            ]
        );
    }
}
