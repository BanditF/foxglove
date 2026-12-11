//! A conversation's transcript lines (plan A3 §2.1): every event as received or sent, one JSON
//! object a line, append-only (`store::Store::append` adds `at`). The page is drawn from them
//! after a restart: [`fold`] reads them back through the same [`Conversation::on_event`] the
//! live events take, with operations that never act, so a conversation reads the same live and
//! from its file.
//!
//! | `kind` | `dir` | fields |
//! |---|---|---|
//! | `prompt` | out | `text` |
//! | `opened` | in | `session`, `how` (`new`, `resume`, `load`), `mode` (the mode it opened in) |
//! | `update` | in | `session`, `update` (the `session/update`'s update, as received) |
//! | `recovered` | in | `update`: one a load replayed that the transcript lacked (drawn in the turn before the open one) |
//! | `permission` | in | `session`, `ticket`, `params` (as received) |
//! | `answer` | out | `ticket`, `tool`, `option` (the option id, or null), `answer` |
//! | `expired` | in | `session`, `ticket` |
//! | `mode_left`, `model_left` | in | `session`, `mode` / `model` |
//! | `mode` | out | `mode` (the user's pick on the Mode chip) |
//! | `stop` | out | (the user pressed Stop) |
//! | `turn_end` | in | `stop` (the stop reason, `failed` or `interrupted`), `end` |
//! | `ended` | in | (the engine's process ended) |
//! | `undo`, `redo` | out | `tool`, `path`: the user undid (or redid) Claude's edit to that file (A3 S4) |
//! | `note` | out | `text`: the note the next message to Claude started with, after an Undo (A3 S4) |
//!
//! Never in a line: a key, the engine's environment, the server's token.

use hideout_acp::model::{Answer, TurnEnd, Update, INTERRUPTED};
use hideout_acp::{CallError, EngineEvent};
use serde_json::{json, Value};

use crate::conversation::{Conversation, Ops, Phase};

/// The line for something the engine sent; None for what isn't kept (its stderr).
pub fn event_line(ev: &EngineEvent) -> Option<Value> {
    Some(match ev {
        EngineEvent::Update { session, update } => {
            json!({"dir": "in", "kind": "update", "session": session, "update": update})
        }
        EngineEvent::Permission {
            session,
            ticket,
            params,
        } => {
            json!({"dir": "in", "kind": "permission", "session": session, "ticket": ticket,
                   "params": params})
        }
        EngineEvent::PermissionExpired { session, ticket } => {
            json!({"dir": "in", "kind": "expired", "session": session, "ticket": ticket})
        }
        EngineEvent::ModeLeft { session, mode } => {
            json!({"dir": "in", "kind": "mode_left", "session": session, "mode": mode})
        }
        EngineEvent::ModelLeft { session, model } => {
            json!({"dir": "in", "kind": "model_left", "session": session, "model": model})
        }
        EngineEvent::TurnEnded { end, .. } => end_line(end),
        EngineEvent::Ended => json!({"dir": "in", "kind": "ended"}),
        EngineEvent::Stderr(_) => return None,
    })
}

/// A turn's end.
pub fn end_line(end: &TurnEnd) -> Value {
    let stop = match end {
        TurnEnd::Stopped(r) => r.as_str(),
        TurnEnd::Failed(_) => "failed",
    };
    json!({"dir": "in", "kind": "turn_end", "stop": stop,
           "end": serde_json::to_value(end).unwrap_or(Value::Null)})
}

/// The user's message.
pub fn prompt_line(text: &str) -> Value {
    json!({"dir": "out", "kind": "prompt", "text": text})
}

/// The user's answer to card `ticket` (tool call `tool`).
pub fn answer_line(ticket: u64, tool: &str, answer: &Answer) -> Value {
    let option = match answer {
        Answer::Selected(id) => Value::String(id.clone()),
        _ => Value::Null,
    };
    json!({"dir": "out", "kind": "answer", "ticket": ticket, "tool": tool, "option": option,
           "answer": serde_json::to_value(answer).unwrap_or(Value::Null)})
}

/// The session the engine opened, how, and the mode it is in (the safe mode, set at open).
pub fn opened_line(session: &str, how: &str, mode: Option<&str>) -> Value {
    json!({"dir": "in", "kind": "opened", "session": session, "how": how, "mode": mode})
}

/// The user picked a mode on the chip.
pub fn mode_line(mode: &str) -> Value {
    json!({"dir": "out", "kind": "mode", "mode": mode})
}

/// The user pressed Stop.
pub fn stop_line() -> Value {
    json!({"dir": "out", "kind": "stop"})
}

/// The user undid (`redo` false) or redid Claude's edit of `path` in step `tool` (A3 S4).
pub fn undo_line(redo: bool, tool: &str, path: &std::path::Path) -> Value {
    let kind = if redo { "redo" } else { "undo" };
    json!({"dir": "out", "kind": kind, "tool": tool, "path": path})
}

/// The note a message to Claude started with, after an Undo or Redo (A3 S4).
pub fn note_line(text: &str) -> Value {
    json!({"dir": "out", "kind": "note", "text": text})
}

/// An update a load replayed that the transcript lacked.
pub fn recovered_line(update: &Value) -> Value {
    json!({"dir": "in", "kind": "recovered", "update": update})
}

/// What a load replayed that `lines` (the transcript) lacks (plan A3 §2.2.5): the history's
/// tail a power loss can take from the file while the engine kept it. Matched by what the page
/// shows, not byte for byte, since an engine may replay a reply in other chunks: Claude's
/// text that isn't in the transcript's text, and tool calls whose id it never saw. The user's
/// own messages (synced before they're sent), thoughts and figures are never taken.
pub fn missing(lines: &[Value], replayed: &[Value]) -> Vec<Value> {
    let kept: Vec<&Value> = lines
        .iter()
        .filter(|l| l["kind"] == "update" || l["kind"] == "recovered")
        .map(|l| &l["update"])
        .collect();
    let text: String = kept
        .iter()
        .filter(|u| u["sessionUpdate"] == "agent_message_chunk")
        .filter_map(|u| u["content"]["text"].as_str())
        .collect();
    let tools: std::collections::HashSet<&str> = kept
        .iter()
        .filter_map(|u| u["toolCallId"].as_str())
        .collect();
    replayed
        .iter()
        .filter(|u| match u["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" => u["content"]["text"]
                .as_str()
                .is_some_and(|t| !t.trim().is_empty() && !text.contains(t)),
            "tool_call" | "tool_call_update" => u["toolCallId"]
                .as_str()
                .is_some_and(|id| !tools.contains(id)),
            _ => false,
        })
        .cloned()
        .collect()
}

/// Draws recovered `updates` in the turn before the open one (the new message's), where they
/// were said. With no earlier turn they have nowhere to go and are left out.
pub fn recover(c: &mut Conversation, updates: &[Value]) {
    if c.thread.turns.len() < 2 || updates.is_empty() {
        return;
    }
    let open = c.thread.turns.pop();
    // The earlier turn has ended; its end is set aside while the updates go in, or the thread
    // would take them as a new turn's.
    let end = c.thread.turns.last_mut().and_then(|t| t.end.take());
    for u in updates {
        c.thread.update(&Update::parse(u));
    }
    if let Some(t) = c.thread.turns.last_mut() {
        t.end = end;
    }
    c.thread.turns.extend(open);
}

/// Operations that never act: a transcript is read, not replayed against an engine.
struct Never;

impl Ops for Never {
    fn reapply_safe(&self, _: &str) -> Result<(), CallError> {
        Err(CallError::Closed)
    }
    fn set_mode(&self, _: &str, _: &str) -> Result<(), CallError> {
        Err(CallError::Closed)
    }
    fn set_model(&self, _: &str, _: &str, _: &str) -> Result<(), CallError> {
        Err(CallError::Closed)
    }
}

/// Folds transcript `lines` into `c` (a conversation just made, with its session from the
/// index). The engine's own moves (a mode or model left) are history: the line about them was
/// for the moment, so nothing is said or set back.
pub fn fold(c: &mut Conversation, lines: &[Value]) {
    let never = Never;
    // The newest session the lines name (an `opened` line), else the index's.
    let mut known = c.session.clone();
    // Every line is this conversation's, whichever engine run wrote it: the events are folded
    // as the session the conversation holds while folding.
    let here = known.clone().unwrap_or_default();
    c.session = Some(here.clone());
    for l in lines {
        let session = here.clone();
        match (l["dir"].as_str(), l["kind"].as_str().unwrap_or_default()) {
            (_, "opened") => {
                c.thread.engine_began();
                known = l["session"].as_str().map(str::to_string).or(known);
                if let Some(m) = l["mode"].as_str() {
                    c.thread.mode = Some(m.to_string());
                }
            }
            (Some("out"), "prompt") => {
                if let Some(t) = l["text"].as_str() {
                    c.thread.send(t);
                }
            }
            (Some("out"), "answer") => {
                let answer = serde_json::from_value::<Answer>(l["answer"].clone()).ok();
                if let (Some(ticket), Some(a)) = (l["ticket"].as_u64(), answer) {
                    c.answered(ticket, a);
                }
            }
            (Some("out"), "mode") => {
                if let Some(m) = l["mode"].as_str() {
                    c.picked_mode(m);
                }
            }
            (_, "recovered") => recover(c, std::slice::from_ref(&l["update"])),
            (_, "update") => c.on_event(
                &EngineEvent::Update {
                    session,
                    update: l["update"].clone(),
                },
                &never,
            ),
            (_, "permission") => {
                if let Some(ticket) = l["ticket"].as_u64() {
                    c.on_event(
                        &EngineEvent::Permission {
                            session,
                            ticket,
                            params: l["params"].clone(),
                        },
                        &never,
                    );
                }
            }
            (_, "expired") => {
                if let Some(ticket) = l["ticket"].as_u64() {
                    c.on_event(&EngineEvent::PermissionExpired { session, ticket }, &never);
                }
            }
            (_, "turn_end") => {
                let end = serde_json::from_value::<TurnEnd>(l["end"].clone())
                    .unwrap_or_else(|_| TurnEnd::Stopped(INTERRUPTED.into()));
                // A line of a turn already ended (a second end) draws nothing new.
                if c.thread.turns.last().is_some_and(|t| t.end.is_none()) {
                    c.on_event(&EngineEvent::TurnEnded { session, end }, &never);
                }
            }
            _ => {}
        }
    }
    c.session = known.filter(|s| !s.is_empty());
    c.phase = Phase::Ready;
}

/// Whether the folded conversation's last turn has no end: the app stopped during it.
pub fn open_turn(c: &Conversation) -> bool {
    c.thread.turns.last().is_some_and(|t| t.end.is_none())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn a_transcript_folds_to_the_thread_it_was_drawn_from() {
        let mut live = Conversation::new(PathBuf::from("C:\\dev\\den"), "Claude", "default");
        live.session = Some("s1".into());
        live.send("Create hello.txt");
        let events = [
            EngineEvent::Update {
                session: "s1".into(),
                update: json!({"sessionUpdate": "agent_message_chunk",
                               "content": {"type": "text", "text": "Sure."}}),
            },
            EngineEvent::Permission {
                session: "s1".into(),
                ticket: 3,
                params: json!({"sessionId": "s1", "toolCall": {"toolCallId": "t1",
                    "title": "Write hello.txt", "kind": "edit"},
                    "options": [{"optionId": "a", "name": "Allow", "kind": "allow_once"}]}),
            },
        ];
        let mut lines = vec![
            prompt_line("Create hello.txt"),
            opened_line("s1", "new", None),
        ];
        for e in &events {
            live.on_event(e, &Never);
            lines.push(event_line(e).unwrap());
        }
        let a = Answer::Selected("a".into());
        live.answered(3, a.clone());
        lines.push(answer_line(3, "t1", &a));
        let end = EngineEvent::TurnEnded {
            session: "s1".into(),
            end: TurnEnd::Stopped("end_turn".into()),
        };
        live.on_event(&end, &Never);
        lines.push(event_line(&end).unwrap());

        let mut read = Conversation::new(PathBuf::from("C:\\dev\\den"), "Claude", "default");
        // Lines go through JSON text, as on disk.
        let lines: Vec<Value> = lines
            .iter()
            .map(|l| serde_json::from_str(&l.to_string()).unwrap())
            .collect();
        fold(&mut read, &lines);
        assert_eq!(read.thread, live.thread);
        assert_eq!(read.session.as_deref(), Some("s1"));
        assert!(!open_turn(&read));
        assert!(event_line(&EngineEvent::Stderr("x".into())).is_none());
    }

    #[test]
    fn an_open_turn_with_a_card_ends_as_interrupted() {
        let mut c = Conversation::new(PathBuf::from("C:\\dev\\den"), "Claude", "default");
        let lines = vec![
            prompt_line("Edit it"),
            json!({"dir": "in", "kind": "permission", "session": "s", "ticket": 1,
                "params": {"sessionId": "s", "toolCall": {"toolCallId": "t1", "title": "Edit a",
                "kind": "edit"}, "options": [{"optionId": "a", "name": "Allow",
                "kind": "allow_once"}]}}),
        ];
        fold(&mut c, &lines);
        assert!(open_turn(&c));
        assert_eq!(c.thread.waiting(), 1);
        fold(&mut c, &[end_line(&TurnEnd::Stopped(INTERRUPTED.into()))]);
        assert!(!open_turn(&c));
        assert_eq!(
            c.thread.waiting(),
            0,
            "the card was answered no for the user"
        );
    }
}
