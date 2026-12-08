//! One conversation as the engine's events fold it (step 3, wave 2). The Workbench feeds every
//! [`EngineEvent`] of the conversation's session in; this keeps the thread, the engine's state
//! (starting, working, compacting, waiting for the user), its context use, and the one line the
//! user must read when the engine did something by itself:
//!
//! - **Mode left** ([`EngineEvent::ModeLeft`]): the engine moved the session out of the mode it
//!   was in (Manual, or the user's pick). The client already holds prompts; this sets the mode
//!   back at once ([`Ops`]) and says so in one line. If the engine won't go back, the line says
//!   messages are held and offers Retry.
//! - **Card expired** ([`EngineEvent::PermissionExpired`]): the client answered a card nobody
//!   answered in time `cancelled`; the card says so and what to do.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use hideout_acp::model::{Answer, Approval, Failure, Modes, Thread, TurnEnd, Update};
use hideout_acp::{CallError, EngineEvent};

/// What the conversation asks of its engine when the engine moves by itself. The live
/// [`hideout_acp::Engine`] in the app; a recorder in tests.
pub trait Ops {
    /// Sets the engine's safe mode ("default", Manual) again.
    fn reapply_safe(&self, session: &str) -> Result<(), CallError>;
    /// Sets the mode the user picked again.
    fn set_mode(&self, session: &str, id: &str) -> Result<(), CallError>;
}

impl Ops for hideout_acp::Engine {
    fn reapply_safe(&self, session: &str) -> Result<(), CallError> {
        hideout_acp::Engine::reapply_safe(self, session)
    }

    fn set_mode(&self, session: &str, id: &str) -> Result<(), CallError> {
        hideout_acp::Engine::set_mode(self, session, id).map(|_| ())
    }
}

/// Where the engine of this conversation stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// No engine yet, or a turn has ended: the composer is the next step.
    Ready,
    /// Starting the engine or opening the session.
    Starting,
    /// A turn runs.
    Working,
    /// The engine was closed to save memory; the next Send picks it up again.
    Closed,
}

/// The one line about something the engine did by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// The engine left `left` by itself and is back in `back`.
    ModeRestored { left: String, back: String },
    /// The engine left for `left` and refused to go back to `back`: messages are held.
    ModeStuck { left: String, back: String },
}

/// One conversation.
#[derive(Debug, Clone)]
pub struct Conversation {
    /// The conversation's folder.
    pub folder: PathBuf,
    /// The engine's name ("Claude Agent").
    pub engine: String,
    pub session: Option<String>,
    pub thread: Thread,
    /// The engine's modes, current one as last known.
    pub modes: Option<Modes>,
    /// The models the route offers, current one set (from [`hideout_acp::Opened::models`]).
    pub models: Option<Modes>,
    /// The engine's safe mode id ("default").
    pub safe_mode: String,
    /// A mode the user picked on the chip; None while in the safe mode.
    pub user_mode: Option<String>,
    /// Whether this route's cost figures are shown ([`hideout_acp::RouteSpec::cost`]).
    pub show_cost: bool,
    pub phase: Phase,
    pub notice: Option<Notice>,
    /// How long a card waits before it is answered `cancelled`, for its words.
    pub card_limit: Duration,
    /// Held card ticket -> its tool call id.
    tickets: HashMap<u64, String>,
}

impl Conversation {
    pub fn new(folder: PathBuf, engine: &str, safe_mode: &str) -> Conversation {
        Conversation {
            folder,
            engine: engine.to_string(),
            session: None,
            thread: Thread::default(),
            modes: None,
            models: None,
            safe_mode: safe_mode.to_string(),
            user_mode: None,
            show_cost: false,
            phase: Phase::Ready,
            notice: None,
            card_limit: hideout_acp::Limits::default().permission,
            tickets: HashMap::new(),
        }
    }

    /// The session opened (new, resumed or loaded) on an engine whose route says `show_cost`.
    pub fn opened(&mut self, o: &hideout_acp::Opened, show_cost: bool) {
        self.session = Some(o.session.clone());
        self.modes = o.modes.clone();
        self.models = o.models.clone();
        self.show_cost = show_cost;
        if let Some(m) = &self.modes {
            self.thread.mode = Some(m.current.clone());
        }
    }

    /// The user pressed Send with `text`.
    pub fn send(&mut self, text: &str) {
        self.notice = self
            .notice
            .take()
            .filter(|n| matches!(n, Notice::ModeStuck { .. }));
        self.thread.send(text);
        self.phase = if self.session.is_some() {
            Phase::Working
        } else {
            Phase::Starting
        };
    }

    /// The user's mode pick was accepted by the engine.
    pub fn picked_mode(&mut self, id: &str) {
        self.user_mode = (id != self.safe_mode).then(|| id.to_string());
        self.set_current_mode(id);
    }

    fn set_current_mode(&mut self, id: &str) {
        if let Some(m) = self.modes.as_mut() {
            m.current = id.to_string();
        }
        self.thread.mode = Some(id.to_string());
    }

    /// The mode the conversation should be in: the user's pick, else the safe mode.
    pub fn intended_mode(&self) -> &str {
        self.user_mode.as_deref().unwrap_or(&self.safe_mode)
    }

    /// A mode's shown name.
    pub fn mode_name(&self, id: &str) -> String {
        self.modes
            .as_ref()
            .map(|m| m.name_of(id))
            .unwrap_or_else(|| hideout_acp::visible::one_line(id))
    }

    /// Retry on a held conversation: sets the intended mode again.
    pub fn retry_mode(&mut self, ops: &dyn Ops) {
        if let Some(Notice::ModeStuck { left, .. }) = self.notice.clone() {
            self.restore(ops, &left);
        }
    }

    fn restore(&mut self, ops: &dyn Ops, left: &str) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let back = self.intended_mode().to_string();
        let r = match &self.user_mode {
            Some(id) => ops.set_mode(&session, id),
            None => ops.reapply_safe(&session),
        };
        let (left, back_name) = (self.mode_name(left), self.mode_name(&back));
        self.notice = Some(match r {
            Ok(()) => {
                self.set_current_mode(&back);
                Notice::ModeRestored {
                    left,
                    back: back_name,
                }
            }
            Err(e) => {
                log::warn!("workbench: the engine would not go back to {back:?}: {e}");
                Notice::ModeStuck {
                    left,
                    back: back_name,
                }
            }
        });
    }

    /// One event of this conversation's engine. Events of other sessions are left alone.
    pub fn on_event(&mut self, ev: &EngineEvent, ops: &dyn Ops) {
        let mine = |s: &String| self.session.as_ref() == Some(s);
        match ev {
            EngineEvent::Update { session, update } if mine(session) => {
                let u = Update::parse(update);
                if let Update::Mode(m) = &u {
                    self.set_current_mode(m);
                }
                if let Update::ConfigOptions(v) = &u {
                    if let Some(m) = Modes::from_config_options(v) {
                        self.set_current_mode(&m.current);
                    }
                }
                self.thread.update(&u);
            }
            EngineEvent::Permission {
                session,
                ticket,
                params,
            } if mine(session) => {
                let known = params
                    .pointer("/toolCall/toolCallId")
                    .and_then(|v| v.as_str())
                    .and_then(|id| self.thread.tool(id));
                if let Some(a) = Approval::parse(params, known) {
                    self.tickets.insert(*ticket, a.tool.id.clone());
                    self.thread.approval(a);
                }
            }
            EngineEvent::PermissionExpired { session, ticket } if mine(session) => {
                if let Some(tool) = self.tickets.remove(ticket) {
                    self.thread.expired(&tool);
                }
            }
            EngineEvent::ModeLeft { session, mode } if mine(session) => {
                self.set_current_mode(mode);
                self.restore(ops, mode);
            }
            EngineEvent::TurnEnded { session, end } if mine(session) => {
                self.thread.end(end.clone());
                self.tickets.clear();
                self.phase = Phase::Ready;
            }
            EngineEvent::Ended => {
                if self.phase == Phase::Working {
                    self.thread.end(TurnEnd::Failed(Failure::EngineStopped));
                }
                self.tickets.clear();
                self.phase = Phase::Ready;
            }
            _ => {}
        }
    }

    /// The card answered by the user.
    pub fn answered(&mut self, ticket: u64, answer: Answer) {
        if let Some(tool) = self.tickets.remove(&ticket) {
            self.thread.answered(&tool, answer);
        }
    }

    /// The ticket of the waiting card for tool call `tool`, to answer it.
    pub fn ticket_of(&self, tool: &str) -> Option<u64> {
        self.tickets
            .iter()
            .find(|(_, t)| t.as_str() == tool)
            .map(|(k, _)| *k)
    }

    /// Prompts are held: the engine is out of the intended mode and won't go back.
    pub fn held(&self) -> bool {
        matches!(self.notice, Some(Notice::ModeStuck { .. }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Rec {
        calls: RefCell<Vec<String>>,
        refuse: bool,
    }

    impl Ops for Rec {
        fn reapply_safe(&self, s: &str) -> Result<(), CallError> {
            self.calls.borrow_mut().push(format!("safe {s}"));
            if self.refuse {
                Err(CallError::ModeNotSet)
            } else {
                Ok(())
            }
        }

        fn set_mode(&self, s: &str, id: &str) -> Result<(), CallError> {
            self.calls.borrow_mut().push(format!("mode {s} {id}"));
            if self.refuse {
                Err(CallError::ModeNotSet)
            } else {
                Ok(())
            }
        }
    }

    pub(crate) fn modes() -> Modes {
        Modes {
            current: "default".into(),
            available: [
                ("default", "Manual"),
                ("acceptEdits", "Accept edits"),
                ("auto", "Auto"),
            ]
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
            config_id: Some("mode".into()),
        }
    }

    fn open() -> Conversation {
        let mut c = Conversation::new(PathBuf::from("C:\\dev\\fox-den"), "Claude Agent", "default");
        c.session = Some("s".into());
        c.modes = Some(modes());
        c
    }

    #[test]
    fn a_mode_left_by_itself_is_set_back_and_said_once() {
        let mut c = open();
        let rec = Rec::default();
        c.on_event(
            &EngineEvent::ModeLeft {
                session: "s".into(),
                mode: "auto".into(),
            },
            &rec,
        );
        assert_eq!(rec.calls.borrow().as_slice(), ["safe s"]);
        assert_eq!(
            c.notice,
            Some(Notice::ModeRestored {
                left: "Auto".into(),
                back: "Manual".into()
            })
        );
        assert_eq!(c.modes.as_ref().unwrap().current, "default");
        assert!(!c.held());
        c.send("next");
        assert_eq!(c.notice, None, "said once: gone with the next message");

        // The user's own pick is what goes back.
        c.picked_mode("acceptEdits");
        c.on_event(
            &EngineEvent::ModeLeft {
                session: "s".into(),
                mode: "auto".into(),
            },
            &rec,
        );
        assert_eq!(rec.calls.borrow().last().unwrap(), "mode s acceptEdits");
        // Another session's events are not this conversation's.
        c.on_event(
            &EngineEvent::ModeLeft {
                session: "other".into(),
                mode: "auto".into(),
            },
            &rec,
        );
        assert_eq!(rec.calls.borrow().len(), 2);
    }

    #[test]
    fn a_mode_that_wont_go_back_holds_messages_until_retry() {
        let mut c = open();
        let stuck = Rec {
            refuse: true,
            ..Rec::default()
        };
        c.on_event(
            &EngineEvent::ModeLeft {
                session: "s".into(),
                mode: "auto".into(),
            },
            &stuck,
        );
        assert!(c.held());
        c.send("kept");
        assert!(c.held(), "a send does not clear a held conversation");
        c.retry_mode(&Rec::default());
        assert!(!c.held());
        assert!(matches!(c.notice, Some(Notice::ModeRestored { .. })));
    }

    #[test]
    fn an_expired_card_is_marked_by_its_ticket() {
        let mut c = open();
        c.send("edit");
        let params = json!({"sessionId": "s", "toolCall": {"toolCallId": "t1", "title": "Write a.txt",
            "kind": "edit"}, "options": [{"optionId": "a", "name": "Allow", "kind": "allow_once"}]});
        let rec = Rec::default();
        c.on_event(
            &EngineEvent::Permission {
                session: "s".into(),
                ticket: 7,
                params,
            },
            &rec,
        );
        assert_eq!(c.ticket_of("t1"), Some(7));
        assert_eq!(c.thread.waiting(), 1);
        c.on_event(
            &EngineEvent::PermissionExpired {
                session: "s".into(),
                ticket: 7,
            },
            &rec,
        );
        assert_eq!(c.thread.waiting(), 0);
        let answered = c.thread.turns[0].items.iter().any(|i| {
            matches!(
                i,
                hideout_acp::model::Item::Approval {
                    answer: Some(Answer::Expired),
                    ..
                }
            )
        });
        assert!(answered);
    }

    #[test]
    fn an_engine_that_stops_mid_turn_ends_the_turn() {
        let mut c = open();
        c.send("x");
        assert_eq!(c.phase, Phase::Working);
        c.on_event(&EngineEvent::Ended, &Rec::default());
        assert_eq!(c.phase, Phase::Ready);
        assert_eq!(
            c.thread.turns[0].end,
            Some(TurnEnd::Failed(Failure::EngineStopped))
        );
    }
}
