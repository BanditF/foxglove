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
//! | `outcome` | out | `tool`, `state` (`unknown`, `done`, `not_done`, `unreadable`, `gone`), `why`, `at`: what the file check found for a step that was running when Hideout closed, written when the result changed (#2117) |
//! | `guard` | out | `back`: the Mode to give back once the card that asks again is answered, `name`: its name as the engine gave it (none: nothing to give back; cleared when an engine opens); written when a message went out in Manual in its place (#2117 slice 5) |
//! | `guard_clear` | out | `tool`, `why` (`answered`, `done`, `not_done`, `dismissed`): Hideout no longer asks again about that step (#2117 slice 5) |
//! | `note` | out | `text`: the note the next message to Claude started with, after an Undo (A3 S4) |
//!
//! Never in a line: a key, the engine's environment, the server's token.

use hideout_acp::model::{Answer, Item, Modes, Thread, Turn, TurnEnd, Update, INTERRUPTED};
use hideout_acp::{CallError, EngineEvent};
use serde_json::{json, Value};

use crate::conversation::{Conversation, Ops, Phase};
use crate::store::Record;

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

/// The note a message to Claude started with, after an Undo or Redo (A3 S4) or about steps that
/// were running when Hideout closed (#2117 slice 4): in the same line, the steps it told about
/// (`tools`) and those of them only counted (`counted`), so a restart doesn't tell them twice.
pub fn note_line(text: &str, tools: &[String], counted: &[String]) -> Value {
    let mut l = json!({"dir": "out", "kind": "note", "text": text});
    if !tools.is_empty() {
        l["tools"] = json!(tools);
    }
    if !counted.is_empty() {
        l["counted"] = json!(counted);
    }
    l
}

/// A message went out in Manual in place of the user's Mode `back`, which comes back once the
/// card that asks again is answered (#2117 slice 5); with none, there is nothing to give back.
pub fn guard_line(back: Option<&str>, name: Option<&str>) -> Value {
    json!({"dir": "out", "kind": "guard", "back": back, "name": name})
}

/// Hideout no longer asks again about step `tool`: its card was answered (`answered`), or a
/// check found the change there (`done`) or not made (`not_done`) (#2117 slice 5).
pub fn guard_clear_line(tool: &str, why: &str) -> Value {
    json!({"dir": "out", "kind": "guard_clear", "tool": tool, "why": why})
}

/// Hideout stopped the reply because Claude started step `tool` without asking, about a target
/// it is asked about again (#2117 slice 6). Written before the stop.
pub fn unasked_line(tool: &str, guards: &[String]) -> Value {
    json!({"dir": "out", "kind": "unasked", "tool": tool, "guards": guards})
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
        c.apply_update(&Update::parse(u));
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
            (Some("out"), "note") => {
                for t in l["tools"].as_array().into_iter().flatten() {
                    if let Some(t) = t.as_str() {
                        c.told.insert(t.to_string());
                    }
                }
                for t in l["counted"].as_array().into_iter().flatten() {
                    if let Some(t) = t.as_str() {
                        c.counted.insert(t.to_string());
                    }
                }
            }
            (Some("out"), "guard") => {
                c.back = l["back"].as_str().map(str::to_string);
                c.back_name = c
                    .back
                    .as_ref()
                    .and_then(|_| l["name"].as_str().map(str::to_string));
            }
            (Some("out"), "guard_clear") => {
                if let Some(t) = l["tool"].as_str() {
                    c.cleared.insert(t.to_string());
                }
            }
            (Some("out"), "unasked") => {
                if let Some(t) = l["tool"].as_str() {
                    c.unasked.insert(t.to_string());
                }
                for g in l["guards"].as_array().into_iter().flatten() {
                    if let Some(g) = g.as_str() {
                        c.stopped_guards.insert(g.to_string());
                    }
                }
            }
            (Some("out"), "outcome") => {
                if let Some((tool, k)) = crate::outcome::Checked::from_line(l) {
                    c.outcomes.insert(tool, k);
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

/// Past this a line with a picture in it is not parsed by [`Carried`].
const PICTURE_LINE: usize = 64 * 1024;

/// What a record says before the part of it that is read ([`crate::store::Store::read_record`]),
/// gathered a line at a time: how many turns and reply pictures came first, what the engine
/// runs cost, and the mode the user picked. Kept in [`Thread`]'s own terms, so that a page of
/// the newest part reads as the whole record's would. Holds one turn at most.
#[derive(Debug, Default)]
pub struct Carried {
    thread: Thread,
    /// Turns let go of.
    turns: usize,
    pick: Option<String>,
    /// (#2117 slice 5) What the part before kept about steps asked about again: the Mode to give
    /// back, the steps cleared, the results of the file checks.
    back: Option<(String, Option<String>)>,
    cleared: std::collections::HashSet<String>,
    unasked: std::collections::HashSet<String>,
    stopped_guards: std::collections::HashSet<String>,
    outcomes: std::collections::HashMap<String, crate::outcome::Checked>,
}

impl Carried {
    pub fn line(&mut self, raw: &[u8]) {
        let Ok(text) = std::str::from_utf8(raw) else {
            return;
        };
        if text.len() > PICTURE_LINE && text.contains(r#""type":"image""#) {
            if text.contains(r#""sessionUpdate":"agent_message_chunk""#) {
                self.thread.pictures_seen = self.thread.pictures_seen.saturating_add(1);
            }
            self.open_turn();
        } else if let Ok(l) = serde_json::from_str::<Value>(text) {
            self.event(&l);
        }
        self.trim();
    }

    fn event(&mut self, l: &Value) {
        let out = l["dir"] == "out";
        match l["kind"].as_str().unwrap_or_default() {
            "opened" => {
                self.thread.engine_began();
                if let Some(m) = l["mode"].as_str() {
                    self.thread.mode = Some(m.to_string());
                }
            }
            "prompt" if out => {
                if let Some(t) = l["text"].as_str() {
                    self.thread.send(t);
                }
            }
            "mode" if out => {
                if let Some(m) = l["mode"].as_str() {
                    self.pick = Some(m.to_string());
                    self.thread.mode = self.pick.clone();
                    self.back = None;
                }
            }
            "guard" if out => {
                self.back = l["back"]
                    .as_str()
                    .map(|b| (b.to_string(), l["name"].as_str().map(str::to_string)));
            }
            "guard_clear" if out => {
                if let Some(t) = l["tool"].as_str() {
                    self.cleared.insert(t.to_string());
                }
            }
            "unasked" if out => {
                if let Some(t) = l["tool"].as_str() {
                    self.unasked.insert(t.to_string());
                }
                for g in l["guards"].as_array().into_iter().flatten() {
                    if let Some(g) = g.as_str() {
                        self.stopped_guards.insert(g.to_string());
                    }
                }
            }
            "outcome" if out => {
                if let Some((tool, k)) = crate::outcome::Checked::from_line(l) {
                    self.outcomes.insert(tool, k);
                }
            }
            "update" => {
                let u = Update::parse(&l["update"]);
                if let Update::ConfigOptions(v) = &u {
                    if let Some(m) = Modes::from_config_options(v) {
                        self.thread.mode = Some(m.current);
                    }
                }
                self.thread.update(&u);
            }
            "permission" => self.open_turn(),
            "turn_end" if self.is_open() => {
                let end = serde_json::from_value::<TurnEnd>(l["end"].clone())
                    .unwrap_or_else(|_| TurnEnd::Stopped(INTERRUPTED.into()));
                self.thread.end(end);
            }
            _ => {}
        }
    }

    fn is_open(&self) -> bool {
        self.thread.turns.last().is_some_and(|t| t.end.is_none())
    }

    fn open_turn(&mut self) {
        if !self.is_open() {
            self.thread.send("");
        }
    }

    /// Only the newest turn, without its words, and its newest steps (a late word about one of
    /// them must find it).
    fn trim(&mut self) {
        let t = &mut self.thread.turns;
        if t.len() > 1 {
            self.turns += t.len() - 1;
            t.drain(..t.len() - 1);
        }
        if let Some(turn) = t.last_mut() {
            turn.user.clear();
            turn.items.drain(..turn.items.len().saturating_sub(32));
            for i in &mut turn.items {
                if let Item::Text(s) | Item::Thought(s) = i {
                    s.clear();
                }
            }
        }
    }

    /// Puts what came before into `c`, a conversation just made. Turns that are not read stand
    /// as empty, ended ones, so that every turn keeps its number in the whole record.
    /// `starts_at_prompt`: what is read begins with a message of the user's; if not, it goes
    /// on with the newest turn counted here.
    fn carry(&self, c: &mut Conversation, starts_at_prompt: bool) {
        let open = usize::from(!starts_at_prompt && self.is_open());
        let base = self.turns + self.thread.turns.len() - open;
        c.cut = true;
        c.turn_base = base;
        c.thread.turns = (0..base)
            .map(|_| Turn {
                end: Some(TurnEnd::Stopped("end_turn".into())),
                ..Turn::default()
            })
            .collect();
        c.thread.usage = self.thread.usage.clone();
        c.thread.cost_before = self.thread.cost_before;
        c.thread.cost_run = self.thread.cost_run;
        c.thread.pictures_seen = self.thread.pictures_seen;
        if let Some(m) = &self.pick {
            c.picked_mode(m);
        }
        if let Some((b, name)) = &self.back {
            c.back = Some(b.clone());
            c.back_name = name.clone();
        }
        c.cleared.extend(self.cleared.iter().cloned());
        c.unasked.extend(self.unasked.iter().cloned());
        c.stopped_guards.extend(self.stopped_guards.iter().cloned());
        c.outcomes
            .extend(self.outcomes.iter().map(|(t, k)| (t.clone(), *k)));
        c.thread.mode = self.thread.mode.clone();
    }
}

/// [`fold`] of a record as it was read: what came before its part first.
pub fn fold_record(c: &mut Conversation, record: &Record) {
    if let Some(before) = &record.before {
        let first = record.lines.first();
        before.carry(c, first.is_some_and(|l| l["kind"] == "prompt"));
    }
    fold(c, &record.lines);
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

    /// A record read from partway reads like the whole one: turn numbers, the cost of every
    /// engine run, the mode the user picked and the pictures' numbers.
    #[test]
    fn a_cut_record_keeps_what_the_whole_one_says_about_the_conversation() {
        use crate::store::Store;
        let root = crate::store::tests::scratch("carried");
        let mut st = Store::open(&root).0;
        let id = "0a1b2c3d4e5f60718293a4b5c6d7e8f9";
        let update = |u: Value| json!({"dir": "in", "kind": "update", "update": u});
        let cost = |amount: f64| {
            update(
                json!({"sessionUpdate": "usage_update", "used": 10, "size": 100,
                          "cost": {"amount": amount, "currency": "USD"}}),
            )
        };
        let picture = |data: String| {
            update(json!({"sessionUpdate": "agent_message_chunk",
                          "content": {"type": "image", "mimeType": "image/png", "data": data}}))
        };
        let end = || end_line(&TurnEnd::Stopped("end_turn".into()));
        let events = [
            opened_line("s", "new", Some("default")),
            prompt_line("one"),
            mode_line("plan"),
            picture("A".repeat(100_000)),
            cost(0.50),
            end(),
            opened_line("s", "load", Some("default")),
            prompt_line("two"),
            picture("AAAA".into()),
            cost(0.25),
            end(),
            prompt_line("three"),
            picture("BBBB".into()),
            cost(0.40),
            end(),
        ];
        for e in &events {
            st.append(id, e).unwrap();
        }
        let read = |st: &Store| {
            let mut c = Conversation::new(PathBuf::from("C:\\dev\\den"), "Claude", "default");
            c.show_cost = true;
            fold_record(&mut c, &st.read_record(id).unwrap());
            c
        };
        let whole = read(&st);
        assert_eq!(whole.user_mode.as_deref(), Some("plan"));
        let line = crate::page::cost_line(&whole).unwrap();
        assert_eq!(line["props"]["text"], "Cost so far: $0.90");
        // From the third message, from the second, and from partway into the second turn.
        let text = std::fs::read_to_string(st.transcript(id)).unwrap();
        let from = |needle: &str| {
            let at = text.find(needle).unwrap();
            (text.len() - text[..at].rfind('\n').unwrap() - 1) as u64
        };
        for (limit, base) in [
            (from(r#""text":"three""#), 2),
            (from(r#""text":"two""#), 1),
            (from(r#""data":"AAAA""#), 2),
            (from(r#""amount":0.4"#), 2),
        ] {
            st.set_record_limit(limit);
            let c = read(&st);
            assert!(c.cut);
            assert_eq!(c.turn_base, base, "{limit}");
            assert_eq!(c.user_mode, whole.user_mode);
            assert_eq!(c.intended_mode(), "plan");
            assert_eq!(crate::page::cost_line(&c), Some(line.clone()), "{limit}");
            assert_eq!(c.thread.pictures_seen, 3);
            if c.turn_base == 2 && c.thread.turns.len() == 3 {
                assert_eq!(c.thread.turns[2].items, whole.thread.turns[2].items);
            }
        }
        // No message of the user's in what is read: the page still passes as a page.
        st.set_record_limit(from(r#""data":"BBBB""#));
        let c = read(&st);
        assert_eq!((c.turn_base, c.thread.turns.len()), (2, 3));
        assert_eq!(c.thread.turns[2].items, whole.thread.turns[2].items);
        let _ = std::fs::remove_dir_all(&root);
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

    /// (#2117 slice 5) A record read from partway keeps the Mode to give back, the steps whose
    /// asking ended, and a user's own pick after the guard.
    #[test]
    fn a_cut_record_keeps_what_it_says_about_steps_asked_about_again() {
        use crate::store::Store;
        let root = crate::store::tests::scratch("carried-guard");
        let mut st = Store::open(&root).0;
        let id = "0a1b2c3d4e5f60718293a4b5c6d7e8f8";
        let end = || end_line(&TurnEnd::Stopped("end_turn".into()));
        let events = [
            opened_line("s", "new", Some("default")),
            prompt_line("one"),
            guard_line(Some("acceptEdits"), Some("Accept edits")),
            guard_clear_line("t1", "dismissed"),
            end(),
            prompt_line("two"),
            end(),
            prompt_line("three"),
            end(),
        ];
        for e in &events {
            st.append(id, e).unwrap();
        }
        let read = |st: &Store| {
            let mut c = Conversation::new(PathBuf::from("C:\\dev\\den"), "Claude", "default");
            fold_record(&mut c, &st.read_record(id).unwrap());
            c
        };
        let whole = read(&st);
        assert_eq!(whole.back.as_deref(), Some("acceptEdits"));
        let text = std::fs::read_to_string(st.transcript(id)).unwrap();
        let at = text.find(r#""text":"three""#).unwrap();
        st.set_record_limit((text.len() - text[..at].rfind('\n').unwrap() - 1) as u64);
        let c = read(&st);
        assert!(c.cut);
        assert_eq!(c.back.as_deref(), Some("acceptEdits"));
        assert_eq!(c.back_name.as_deref(), Some("Accept edits"));
        assert!(c.cleared.contains("t1"));
    }
}
