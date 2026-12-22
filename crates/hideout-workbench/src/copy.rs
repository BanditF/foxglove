//! Copying a legacy conversation into the conversation layer (#2123 L3e, slice e1): reads the
//! conversation's transcript (the `conversations.json` entry says which one) and makes the
//! nodes, sent records and guard facts of a new chat-only conversation. Window-free, and it
//! writes nothing: [`read`] only opens the transcript to read it, so the source is never changed
//! or deleted. The write is one transaction on the layer's side
//! ([`hideout_converse::convo::Recorder::import_conversation`]).
//!
//! - **What is copied:** the user's messages, the replies' text, the notes sent with messages,
//!   the answers to cards, and each step as one line of text (its title and how it ended, as
//!   known now). **What is not:** Undo's copies of files, the engine's own record of the
//!   session, a reply's pictures, and anything that could run, check or undo a step.
//! - **Inert.** Steps, notes, answers, gaps and the "Hideout closed" line are `Role::Tool` nodes;
//!   no request is ever built from one. A step that was running when Hideout closed keeps its
//!   guard fact (the L4 contract) and is never run: reading it starts nothing.
//! - **Damage.** A line that doesn't read (a torn last line, a damaged one) is a gap: a marked
//!   gap node stands at its place, and the rest is copied. A transcript with no message that can
//!   be read at all, or no file, copies nothing. A source over the cap copies nothing.
//! - **Exact.** The text of a message is copied as it was written; masking happens as a page is
//!   drawn, as for every conversation.

use std::collections::{BTreeMap, HashSet};
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use hideout_acp::model::{Answer, Item, TurnEnd, INTERRUPTED};
use hideout_converse::convo::Delivery;
use hideout_converse::graph::{NodeId, Role};
use hideout_converse::guard::{ClearWhy, Record};
use hideout_converse::import::{Kind, NewNode, NewSent};
use serde_json::Value;

use crate::conversation::Conversation;
use crate::delete::Why;
use crate::outcome;
use crate::transcript;

/// The most text a copy may hold (messages, replies, steps, notes), in bytes. A source over it is
/// refused whole: a copy that is a part of a conversation without saying so would not be one.
pub const MAX_TEXT: usize = 16 * 1024 * 1024;
/// A transcript file over this many bytes is read as long: the confirm says copying may take a
/// minute.
pub const LONG_FILE: u64 = 8 * 1024 * 1024;
/// A transcript file over this is never read (it is the largest the page itself reads, see
/// [`crate::store::RECORD_BYTES`]).
pub const MAX_FILE: u64 = crate::store::RECORD_BYTES;
/// A line with a picture in it, over this, is not parsed (a reply's picture is not copied).
const PICTURE_LINE: usize = 64 * 1024;
/// The label of a reply whose model's name was not kept, or names the engine of the original.
pub const EARLIER_REPLY: &str = "Earlier reply";

/// Why nothing was copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failed {
    /// The transcript can't be opened or read now: why, in the delete words.
    Unreadable(Why),
    /// No message can be read: no file, an empty one, or nothing but damage.
    Nothing,
    /// The copy would hold more than [`MAX_TEXT`], or the file is over [`MAX_FILE`].
    TooLong,
    /// Hideout is closing or the copy was dropped.
    Cancelled,
}

/// A conversation as it is copied.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Read {
    pub nodes: Vec<NewNode>,
    pub sent: Vec<NewSent>,
    pub guards: Vec<Record>,
    /// Parts that could not be read, each marked by a gap node.
    pub gaps: u32,
    /// The label of each reply, by node.
    pub replies: BTreeMap<NodeId, String>,
    /// Whether a step was running when Hideout closed.
    pub open_step: bool,
}

impl Read {
    /// Messages of the user and replies (what a person counts), not notes and steps.
    pub fn messages(&self) -> usize {
        self.nodes.iter().filter(|n| n.role != Role::Tool).count()
    }
}

/// The label a reply of the original gets: the model's name as it was kept, or [`EARLIER_REPLY`]
/// when none was kept or it names the engine the legacy conversations ran on.
pub fn reply_label(stored: &str) -> String {
    let name = hideout_acp::visible::one_line(stored.trim());
    if name.is_empty() || name.to_lowercase().contains("claude") {
        EARLIER_REPLY.to_string()
    } else {
        name
    }
}

/// What the transcript file holds, line by line.
struct Lines {
    lines: Vec<Value>,
    /// Where each line that didn't read was: the number of good lines before it.
    gaps: Vec<usize>,
}

fn open_failed(e: &io::Error) -> Failed {
    if e.kind() == io::ErrorKind::NotFound {
        Failed::Nothing
    } else {
        Failed::Unreadable(crate::delete::plain_reason(e))
    }
}

/// What a read may take: the most bytes of the file, bytes of one line, and lines. A source over
/// any of them is refused whole (a part of a conversation without saying so is not a copy).
#[derive(Debug, Clone, Copy)]
pub struct Caps {
    pub file: u64,
    pub line: usize,
    pub lines: usize,
}

impl Default for Caps {
    fn default() -> Caps {
        Caps {
            file: MAX_FILE,
            line: MAX_LINE,
            lines: MAX_LINES,
        }
    }
}

/// The most bytes of one line that are kept; a longer line is a part that can't be read (or a
/// picture, when its start says so).
pub const MAX_LINE: usize = 16 * 1024 * 1024;
/// The most lines of a transcript.
pub const MAX_LINES: usize = 4_000_000;
/// How much of an over-long line is looked at for a picture.
const PICTURE_LOOK: usize = 1024 * 1024;

/// The next line of `r` into `buf` (at most `max` bytes of it kept; the rest of a longer one is
/// read and dropped). `Ok(None)`: the end. `Ok(Some(true))`: the line was longer than `max`.
fn next_line(r: &mut impl BufRead, buf: &mut Vec<u8>, max: usize) -> io::Result<Option<bool>> {
    buf.clear();
    let mut any = false;
    let mut over = false;
    loop {
        let chunk = r.fill_buf()?;
        if chunk.is_empty() {
            return Ok(any.then_some(over));
        }
        any = true;
        let (end, done) = match chunk.iter().position(|b| *b == b'\n') {
            Some(i) => (i + 1, true),
            None => (chunk.len(), false),
        };
        let room = max.saturating_sub(buf.len());
        if end > room {
            over = true;
        }
        buf.extend_from_slice(&chunk[..end.min(room)]);
        r.consume(end);
        if done {
            return Ok(Some(over));
        }
    }
}

/// Reads `path` line by line, at most `upto` bytes of it when given (what was there when the
/// copy was asked for: a line written after is not part of it, and nothing torn is counted).
/// Nothing is written; the file is opened for reading only.
fn read_lines(
    path: &Path,
    upto: Option<u64>,
    caps: Caps,
    cancel: &AtomicBool,
) -> Result<Lines, Failed> {
    let file = std::fs::File::open(path).map_err(|e| open_failed(&e))?;
    let len = file.metadata().map_err(|e| open_failed(&e))?.len();
    let len = upto.map_or(len, |u| len.min(u));
    if len > caps.file {
        return Err(Failed::TooLong);
    }
    let mut reader = io::BufReader::new(io::Read::take(file, len));
    let mut out = Lines {
        lines: Vec::new(),
        gaps: Vec::new(),
    };
    let mut raw = Vec::new();
    let mut n = 0usize;
    loop {
        n += 1;
        if n.is_multiple_of(512) && cancel.load(Ordering::SeqCst) {
            return Err(Failed::Cancelled);
        }
        let over = match next_line(&mut reader, &mut raw, caps.line) {
            Ok(None) => return Ok(out),
            Ok(Some(over)) => {
                // Only a line that was read counts: a file of exactly the cap is fine.
                if n > caps.lines {
                    return Err(Failed::TooLong);
                }
                over
            }
            Err(e) => {
                // Read as far as it went: what comes after is one part that couldn't be read.
                if out.lines.is_empty() {
                    return Err(open_failed(&e));
                }
                out.gaps.push(out.lines.len());
                return Ok(out);
            }
        };
        let text = raw.trim_ascii();
        if text.is_empty() {
            continue;
        }
        // A reply's picture is not copied (and a line that big isn't parsed for it).
        let big = over || text.len() > PICTURE_LINE;
        if big {
            let look = &text[..text.len().min(PICTURE_LOOK)];
            let has = if over {
                String::from_utf8_lossy(look).contains(r#""type":"image""#)
            } else {
                std::str::from_utf8(text).is_ok_and(|t| t.contains(r#""type":"image""#))
            };
            if has {
                continue;
            }
            if over {
                out.gaps.push(out.lines.len());
                continue;
            }
        }
        match serde_json::from_slice::<Value>(text) {
            Ok(v) if v.is_object() => out.lines.push(v),
            _ => out.gaps.push(out.lines.len()),
        }
    }
}

/// The gaps' places in the folded conversation: the turn they fall in (None: before the first)
/// and how many of its items came before.
fn fold_with_gaps(
    c: &mut Conversation,
    lines: &[Value],
    gaps: &[usize],
) -> Vec<(Option<usize>, usize)> {
    let mut at = 0;
    let mut places = Vec::new();
    for &g in gaps {
        let g = g.clamp(at, lines.len());
        transcript::fold(c, &lines[at..g]);
        at = g;
        places.push(match c.thread.turns.last() {
            Some(t) => (Some(c.thread.turns.len() - 1), t.items.len()),
            None => (None, 0),
        });
    }
    transcript::fold(c, &lines[at..]);
    places
}

/// The user's notes, by the turn of the message they went with.
fn notes_of(lines: &[Value]) -> Vec<(usize, String)> {
    let mut prompts = 0usize;
    let mut out = Vec::new();
    for l in lines {
        match (l["dir"].as_str(), l["kind"].as_str()) {
            (Some("out"), Some("prompt")) if l["text"].is_string() => prompts += 1,
            (Some("out"), Some("note")) => {
                if let Some(t) = l["text"].as_str().filter(|t| !t.trim().is_empty()) {
                    out.push((prompts.saturating_sub(1), t.to_string()));
                }
            }
            _ => {}
        }
    }
    out
}

/// The guard facts the lines say outside the turns: the clears, the stops, the Mode to give back
/// (a later `mode` line cancels it), in file order.
fn guard_lines(lines: &[Value]) -> (Vec<Record>, Vec<Record>, Option<Record>) {
    let (mut clears, mut unasked) = (Vec::new(), Vec::new());
    let mut back: Option<(String, Option<String>)> = None;
    for l in lines {
        if l["dir"] != "out" {
            continue;
        }
        match l["kind"].as_str().unwrap_or_default() {
            "guard_clear" => {
                if let (Some(key), Some(why)) = (
                    l["tool"].as_str(),
                    l["why"].as_str().and_then(ClearWhy::parse),
                ) {
                    clears.push(Record::Clear {
                        key: key.to_string(),
                        why,
                    });
                }
            }
            "unasked" => {
                if let Some(tool) = l["tool"].as_str() {
                    unasked.push(Record::Unasked { tool: tool.into() });
                    for g in l["guards"].as_array().into_iter().flatten() {
                        if let Some(g) = g.as_str() {
                            unasked.push(Record::StoppedGuard { key: g.into() });
                        }
                    }
                }
            }
            "guard" => {
                back = l["back"]
                    .as_str()
                    .map(|b| (b.to_string(), l["name"].as_str().map(str::to_string)));
            }
            "mode" => back = None,
            _ => {}
        }
    }
    let mode = back.map(|(b, name)| Record::ModeBack {
        back: Some(b),
        name,
    });
    (clears, unasked, mode)
}

/// The nodes of a copy as they are made.
struct Build {
    out: Read,
    last: Option<NodeId>,
    /// Bytes of text so far, against [`MAX_TEXT`].
    text: usize,
    /// Where the lines that didn't read fall (see [`fold_with_gaps`]).
    places: Vec<(Option<usize>, usize)>,
}

impl Build {
    /// Adds a node after the last one.
    fn push(&mut self, role: Role, body: String) -> Result<NodeId, Failed> {
        self.text += body.len();
        if self.text > MAX_TEXT {
            return Err(Failed::TooLong);
        }
        let id = self.out.nodes.len() as NodeId;
        self.out.nodes.push(NewNode {
            parent: self.last,
            role,
            text: body,
        });
        self.last = Some(id);
        Ok(id)
    }

    /// Marks each gap that falls at `(turn, items)`.
    fn gaps_at(&mut self, turn: Option<usize>, items: usize) -> Result<(), Failed> {
        let n = self.places.iter().filter(|p| **p == (turn, items)).count();
        for _ in 0..n {
            self.out.gaps += 1;
            self.push(Role::Tool, Kind::Gap.body(crate::layer_page::words::GAP))?;
        }
        Ok(())
    }
}

fn closed_line(n: usize) -> String {
    if n == 1 {
        crate::layer_page::words::closed_one().to_string()
    } else {
        crate::layer_page::words::closed_many(n)
    }
}

/// Reads conversation `transcript` (a legacy transcript file, its folder `folder`) into what a
/// copy holds. `cancel` is read as the file is: a quit or a dropped copy ends it ([`Failed::
/// Cancelled`]). The model's name as the original kept it is `model_name`.
pub fn read(
    transcript: &Path,
    folder: &str,
    model_name: &str,
    upto: Option<u64>,
    cancel: &AtomicBool,
) -> Result<Read, Failed> {
    read_with(
        transcript,
        folder,
        model_name,
        upto,
        Caps::default(),
        cancel,
    )
}

/// [`read`] with other caps (tests make them small).
pub fn read_with(
    transcript: &Path,
    folder: &str,
    model_name: &str,
    upto: Option<u64>,
    caps: Caps,
    cancel: &AtomicBool,
) -> Result<Read, Failed> {
    let Lines { lines, gaps } = read_lines(transcript, upto, caps, cancel)?;
    let mut c = Conversation::new(PathBuf::from(folder), "Claude", "default");
    let places = fold_with_gaps(&mut c, &lines, &gaps);
    let notes = notes_of(&lines);
    let label = reply_label(model_name);
    let mut b = Build {
        out: Read::default(),
        last: None,
        text: 0,
        places,
    };
    // The nodes a request would send (everything but the inert ones), in order.
    let mut kept: Vec<NodeId> = Vec::new();
    b.gaps_at(None, 0)?;
    let mut user_nodes: Vec<Option<NodeId>> = Vec::new();
    let turns = &c.thread.turns;
    for (n, turn) in turns.iter().enumerate() {
        let interrupted = matches!(&turn.end, Some(TurnEnd::Stopped(r)) if r == INTERRUPTED);
        let open = if interrupted {
            outcome::open_steps(turn)
        } else {
            Vec::new()
        };
        let user = if turn.user.is_empty() {
            None
        } else {
            let id = b.push(Role::User, turn.user.clone())?;
            kept.push(id);
            Some(id)
        };
        user_nodes.push(user);
        if let Some(u) = user {
            let confirmed = matches!(&turn.end, Some(TurnEnd::Stopped(r)) if r != INTERRUPTED);
            b.out.sent.push(NewSent {
                turn: u,
                refs: kept.clone(),
                delivery: if confirmed {
                    Delivery::ProviderConfirmed
                } else {
                    Delivery::HubSent
                },
            });
        }
        for (_, note) in notes.iter().filter(|(t, _)| *t == n) {
            b.push(Role::Tool, Kind::Note.body(note))?;
        }
        let changing = outcome::consequential(&open);
        if changing > 0 {
            b.push(Role::Tool, Kind::Closed.body(&closed_line(changing)))?;
        }
        if !open.is_empty() {
            b.out.open_step = true;
        }
        let mut named: HashSet<String> = HashSet::new();
        for (i, item) in turn.items.iter().enumerate() {
            b.gaps_at(Some(n), i)?;
            let (tool, answer) = match item {
                Item::Text(t) => {
                    if !t.trim().is_empty() {
                        let id = b.push(Role::Assistant, t.clone())?;
                        kept.push(id);
                        b.out.replies.insert(id, label.clone());
                    }
                    continue;
                }
                Item::Tool(t) => (t, None),
                Item::Approval { approval, answer } => (&approval.tool, Some((approval, answer))),
                _ => continue,
            };
            if named.insert(tool.id.clone()) {
                match open.iter().find(|o| o.tool.id == tool.id) {
                    Some(o) => b.push(Role::Tool, Kind::OpenStep.body(&outcome::title(o, &c)))?,
                    None => b.push(Role::Tool, Kind::Step.body(&crate::page::step_words(tool)))?,
                };
            }
            if let Some((approval, Some(answer))) = answer {
                let words = match answer {
                    Answer::Selected(opt) => {
                        let chosen = approval
                            .options
                            .iter()
                            .find(|o| &o.id == opt)
                            .map(|o| o.label())
                            .unwrap_or_else(|| "Deny".into());
                        format!("You chose {chosen}.")
                    }
                    Answer::Cancelled => crate::layer_page::words::NOT_ANSWERED.to_string(),
                    Answer::Expired => crate::layer_page::words::NO_ANSWER_IN_TIME.to_string(),
                };
                b.push(Role::Tool, Kind::Answer.body(&words))?;
            }
        }
        b.gaps_at(Some(n), turn.items.len())?;
    }
    // A gap after the last turn's items stands there too; one past the turns (never) too.
    for (turn, items) in b.places.clone() {
        if turn.is_some_and(|t| t >= turns.len()) {
            b.gaps_at(turn, items)?;
        }
    }
    let mut out = b.out;
    if out.messages() == 0 {
        return Err(Failed::Nothing);
    }
    // The guard facts, in the contract's order.
    for (n, turn) in turns.iter().enumerate() {
        if !matches!(&turn.end, Some(TurnEnd::Stopped(r)) if r == INTERRUPTED) {
            continue;
        }
        for o in outcome::open_steps(turn) {
            if !o.class.changes() {
                continue;
            }
            let detail = hideout_acp::visible::one_line(&format!(
                "{} {}",
                o.tool.shown_title(),
                o.tool
                    .raw_input
                    .as_ref()
                    .map(Value::to_string)
                    .unwrap_or_default()
            ));
            out.guards.push(Record::Open {
                key: o.tool.id.clone(),
                turn: user_nodes.get(n).copied().flatten(),
                class: outcome::import_class(o.class).to_string(),
                target: outcome::import_target(&c.folder, &o.tool, o.class),
                detail: hideout_acp::visible::cut(&detail, 600),
            });
        }
    }
    let (clears, unasked, mode) = guard_lines(&lines);
    out.guards.extend(clears);
    out.guards.extend(unasked);
    out.guards.extend(mode);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_is_labelled_by_the_name_kept_or_as_an_earlier_reply() {
        assert_eq!(reply_label("Qwen 27B"), "Qwen 27B");
        assert_eq!(reply_label("  "), EARLIER_REPLY);
        assert_eq!(reply_label(""), EARLIER_REPLY);
        assert_eq!(reply_label("Claude Sonnet"), EARLIER_REPLY);
        assert_eq!(reply_label("claude-sonnet-5"), EARLIER_REPLY);
    }
}
