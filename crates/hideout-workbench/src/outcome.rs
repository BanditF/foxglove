//! A step that was running when Hideout closed (#2117, UX plan `ux-plan-2117.md` §1, §1.8, §1.9).
//!
//! Slice 2: words only. Hideout does not check the result yet, so every step that changes
//! something and never ended reads "May not have finished: ..." and nothing says it finished,
//! failed or is blank. A read-only step "Stopped when Hideout closed". Opening the conversation
//! again never runs a step again: this module only reads the thread.
//!
//! The row note of a card that waits ("Waits for you: change hello.txt") is here too (slice 1).

use std::path::{Path, PathBuf};

use hideout_acp::model::{Answer, Approval, Item, OptionKind, ToolCall, ToolKind, Turn};
use hideout_acp::visible;
use serde_json::{json, Value};

use crate::conversation::Conversation;
use crate::page::{node, with_children};
use crate::undo;

/// The words of the open steps. One place, so the page and the tests read the same.
pub mod words {
    /// The lead of a step that may not have finished.
    pub const MAY_NOT: &str = "May not have finished: ";
    /// The lead of a step that only reads.
    pub const STOPPED: &str = "Stopped when Hideout closed: ";
    pub const SHOW_FILE: &str = "Show file";
    pub const SHOW_FOLDER: &str = "Show folder";
    /// The row note of a card that waits: "Waits for you: " and what.
    pub const WAITS_LEAD: &str = "Waits for you: ";

    /// The line under a turn that had open steps (`n` of them that change something).
    pub fn closed(n: usize) -> String {
        if n == 1 {
            "Hideout closed during this reply, while a change was running, so it may not have \
             finished. Send a message to continue. The conversation is kept."
                .into()
        } else {
            format!(
                "Hideout closed during this reply, while {n} changes were running, so they may \
                 not have finished. Send a message to continue. The conversation is kept."
            )
        }
    }

    /// The line under a file step that was running.
    pub const FILE: &str = "Hideout closed while this change was running, so it may not have \
                            finished. Press Show file to check it.";

    /// Show file found neither the file nor its folder.
    pub fn file_gone(file: &str) -> String {
        format!("{file} isn't there now, and neither is its folder. Ask Claude to make it again if you need it.")
    }

    /// Show folder found nothing.
    pub fn folder_gone(project: &str) -> String {
        format!("{project} isn't there now.")
    }

    /// Show file was given a path that is not on a drive of this PC.
    pub fn not_local(path: &str) -> String {
        format!("{path} isn't on a drive of this PC, so Hideout won't open it. Open it yourself to check it.")
    }

    /// The line under a command that was running.
    pub fn command(project: &str) -> String {
        format!(
            "Hideout closed while this command was running in {project}, so it may not have \
             finished. Hideout can't check what a command changed. Press Show folder to look."
        )
    }

    /// Show file or Show folder could not open Explorer.
    pub fn no_explorer(path: &str) -> String {
        format!("Couldn't open File Explorer. Open {path} yourself to check it.")
    }
}

/// What kind of step it was (plan §1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// A write or a new file.
    File,
    Move,
    Delete,
    /// A command, and any other step not known to only read.
    Command,
    /// Reads, searches, fetches, thinking, a mode switch: nothing to check or guard.
    ReadOnly,
}

impl Class {
    pub fn of(t: &ToolCall) -> Class {
        if t.is_compact() {
            return Class::ReadOnly;
        }
        match t.kind {
            ToolKind::Edit => Class::File,
            ToolKind::Move => Class::Move,
            ToolKind::Delete => Class::Delete,
            ToolKind::Execute | ToolKind::Other => Class::Command,
            ToolKind::Read
            | ToolKind::Search
            | ToolKind::Fetch
            | ToolKind::Think
            | ToolKind::SwitchMode => Class::ReadOnly,
        }
    }

    /// Whether the step may have changed something.
    pub fn changes(self) -> bool {
        self != Class::ReadOnly
    }
}

/// A step still open at the end of an interrupted turn.
#[derive(Clone, Debug)]
pub struct Open {
    pub tool: ToolCall,
    pub class: Class,
    /// The item that draws the step's line (a `Tool` item), if any.
    pub line: Option<usize>,
    /// The last item that draws the step (its card, when it had one): the rows go under it.
    pub last: usize,
}

/// The steps of `turn` that were running when Hideout closed, in the order they first appear.
/// A step is open when its line is still pending or in progress, or when its card was answered
/// Allow and nothing ended it. A card nobody answered is not open: Claude was told no.
pub fn open_steps(turn: &Turn) -> Vec<Open> {
    let mut out: Vec<Open> = Vec::new();
    for (i, item) in turn.items.iter().enumerate() {
        let tool = match item {
            Item::Tool(t) => t,
            Item::Approval { approval, .. } => &approval.tool,
            _ => continue,
        };
        let is_line = matches!(item, Item::Tool(_));
        match out.iter_mut().find(|o| o.tool.id == tool.id) {
            Some(o) => {
                o.last = i;
                // The step's own line is the truest reading; else the newest card's.
                if is_line {
                    o.line.get_or_insert(i);
                    o.tool = tool.clone();
                } else if o.line.is_none() {
                    o.tool = tool.clone();
                }
                o.class = Class::of(&o.tool);
            }
            None => out.push(Open {
                class: Class::of(tool),
                tool: tool.clone(),
                line: is_line.then_some(i),
                last: i,
            }),
        }
    }
    out.retain(|o| o.tool.running() && allowed(turn, &o.tool.id));
    out
}

/// Whether no card for `tool` stopped it: it had none, or its latest card was answered Allow.
fn allowed(turn: &Turn, tool: &str) -> bool {
    let card = turn.items.iter().rev().find_map(|i| match i {
        Item::Approval { approval, answer } if approval.tool.id == tool => Some((approval, answer)),
        _ => None,
    });
    match card {
        None => true,
        Some((a, Some(Answer::Selected(opt)))) => a.options.iter().any(|o| {
            &o.id == opt && matches!(o.kind, OptionKind::AllowOnce | OptionKind::AllowAlways)
        }),
        Some(_) => false,
    }
}

/// How many of `open` may have changed something.
pub fn consequential(open: &[Open]) -> usize {
    open.iter().filter(|o| o.class.changes()).count()
}

fn paths_of(t: &ToolCall) -> Vec<PathBuf> {
    t.paths().into_iter().map(PathBuf::from).collect()
}

/// The step's line as it reads after a restart: "May not have finished: Changes to hello.txt".
/// Its accessible name is the same text, prefix included.
pub fn title(o: &Open) -> String {
    let t = &o.tool;
    let paths = paths_of(t);
    let plain = {
        let s = t.shown_title();
        if s.is_empty() {
            "A step".to_string()
        } else {
            s
        }
    };
    let what = match o.class {
        Class::ReadOnly => return format!("{}{plain}", words::STOPPED),
        Class::File if !paths.is_empty() => format!("Changes to {}", undo::names(&paths)),
        Class::Delete if !paths.is_empty() => format!("Delete {}", undo::names(&paths)),
        Class::Move if paths.len() == 2 => format!(
            "Move {} to {}",
            undo::names(&paths[..1]),
            undo::names(&paths[1..])
        ),
        _ => plain,
    };
    format!("{}{what}", words::MAY_NOT)
}

/// The tone of the step's line: attention when it may not have finished, quiet when it only
/// stopped.
pub fn tone(o: &Open) -> &'static str {
    if o.class.changes() {
        "attention"
    } else {
        "off"
    }
}

/// Whether the step has a file for Show file to open. No disk is read.
pub fn has_files(o: &Open) -> bool {
    matches!(o.class, Class::File | Class::Delete | Class::Move) && !o.tool.paths().is_empty()
}

/// A path Claude gave, as one Show file may open: on a drive of this PC (`C:\...`, also written
/// `\\?\C:\...`), no `.` or `..` part. A relative path is taken below `folder`. Network paths,
/// device paths and rooted paths with no drive are refused.
pub fn local_path(folder: &Path, raw: &str) -> Option<PathBuf> {
    use std::path::{Component, Prefix};
    let raw = raw.trim();
    if raw.is_empty() || raw.contains('\0') {
        return None;
    }
    let p = Path::new(raw);
    let full = if p.is_relative() && !raw.starts_with(['\\', '/']) && !raw.contains(':') {
        folder.join(p)
    } else {
        p.to_path_buf()
    };
    let mut parts = full.components();
    match parts.next() {
        Some(Component::Prefix(x))
            if matches!(x.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) => {}
        _ => return None,
    }
    if parts.next() != Some(Component::RootDir) {
        return None;
    }
    parts
        .all(|c| matches!(c, Component::Normal(_)))
        .then_some(full)
}

/// A path as a line says it: hidden characters written out, cut in the middle keeping its end.
pub fn shown_path(p: &Path) -> String {
    cut_middle(
        &visible::one_line(&hideout_acp::mask_text(&p.display().to_string())),
        120,
    )
}

/// `s` cut to `max` characters with an ellipsis, never inside a written-out hidden character
/// (`\u{202E}`).
pub fn cut_safe(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        return s.to_string();
    }
    let mut end = max.saturating_sub(1);
    end = outside_escape(&chars, end, true);
    let mut out: String = chars[..end].iter().collect();
    out.push('\u{2026}');
    out
}

/// `s` cut in the middle to `max` characters, keeping the start and the end (the file's name).
pub fn cut_middle(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        return s.to_string();
    }
    let head = outside_escape(&chars, (max - 1) / 3, true);
    let tail = outside_escape(&chars, chars.len() - (max - 1 - (max - 1) / 3), false);
    let mut out: String = chars[..head].iter().collect();
    out.push('\u{2026}');
    out.extend(&chars[tail..]);
    out
}

/// Moves cut point `at` out of a `\u{...}` run: back to its start (`back`), else past its end.
fn outside_escape(chars: &[char], at: usize, back: bool) -> usize {
    let mut i = 0;
    while i + 2 < chars.len() {
        if chars[i] == '\\' && chars[i + 1] == 'u' && chars[i + 2] == '{' {
            if let Some(len) = chars[i..].iter().position(|c| *c == '}') {
                let end = i + len + 1;
                if at > i && at < end {
                    return if back { i } else { end };
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    at
}

/// The rows under an open step: its button and, for a command or after a press that failed, the
/// line. `id` is the item the rows go under: nodes are `{id}-o-show`, `-o-folder`, `-o-row` and
/// `-o-line`. The button hands the keyboard to the line (`focus_after`). A read-only step has
/// none.
pub fn rows(id: &str, o: &Open, c: &Conversation, said: Option<&str>) -> Vec<Value> {
    let line_id = format!("{id}-o-line");
    let button = |suffix: &str, w: &str| {
        node(
            "button",
            format!("{id}-o-{suffix}"),
            json!({"label": w, "focus_after": line_id}),
        )
    };
    let (buttons, line) = match o.class {
        Class::ReadOnly => return vec![],
        Class::Command => {
            let folder = c.folder.display().to_string();
            let project = visible::cut(&visible::one_line(&crate::page::file_name(&folder)), 120);
            (
                vec![button("folder", words::SHOW_FOLDER)],
                Some(words::command(&project)),
            )
        }
        _ if has_files(o) => (
            vec![button("show", words::SHOW_FILE)],
            Some(words::FILE.to_string()),
        ),
        _ => (vec![], None),
    };
    // A press that failed says so, in place of the line.
    let line = said.map(str::to_string).or(line);
    let mut out = Vec::new();
    if !buttons.is_empty() {
        out.push(with_children(
            node("row", format!("{id}-o-row"), json!({})),
            buttons,
        ));
    }
    if let Some(line) = line {
        out.push(node(
            "value",
            line_id,
            json!({"value": line, "tone": "attention", "live": true}),
        ));
    }
    out
}

// ---------------------------------------------------------------------------------------------
// The row note of a card that waits (slice 1).

/// What the waiting card asks, as the verb and its target: "change hello.txt", "move a.txt",
/// "delete a.txt", "run npm test", else "answer Claude". `room` is how many characters the row
/// has left: several files read "change 3 files" when their names do not fit.
fn ask(a: &Approval, engine: &str, room: usize) -> String {
    let t = &a.tool;
    let paths = paths_of(t);
    let file = |verb: &str| {
        if paths.is_empty() {
            return format!("answer {engine}");
        }
        let named = format!("{verb} {}", undo::names(&paths));
        if named.chars().count() > room && paths.len() > 1 {
            format!("{verb} {} files", paths.len())
        } else {
            named
        }
    };
    match t.kind {
        ToolKind::Edit => file("change"),
        ToolKind::Move => file("move"),
        ToolKind::Delete => file("delete"),
        ToolKind::Execute => match t.shown_command(crate::page::SHOWN_COMMAND) {
            Some(cmd) if !cmd.is_empty() => format!("run {cmd}"),
            _ => format!("answer {engine}"),
        },
        _ => format!("answer {engine}"),
    }
}

/// The words on a conversation's row while cards wait for the user, cut to the row's limit:
/// "Waits for you: change hello.txt", or "Waits for you: 2 questions" for two or more. None when
/// no card waits.
pub fn waits_note(c: &Conversation) -> Option<String> {
    let waiting: Vec<&Approval> = c
        .thread
        .turns
        .iter()
        .flat_map(|t| &t.items)
        .filter_map(|i| match i {
            Item::Approval {
                approval,
                answer: None,
            } => Some(approval),
            _ => None,
        })
        .collect();
    let what = match waiting.as_slice() {
        [] => return None,
        [one] => ask(
            one,
            &c.engine,
            hideout_contract::children::SAID_CHARS - words::WAITS_LEAD.len(),
        ),
        many => format!("{} questions", many.len()),
    };
    let note = format!("{}{what}", words::WAITS_LEAD);
    Some(cut_safe(
        &visible::one_line(hideout_acp::mask_text(&note).trim()),
        hideout_contract::children::SAID_CHARS,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn card(id: &str, kind: &str, extra: Value) -> Approval {
        let mut tc = json!({"toolCallId": id, "title": "T", "kind": kind});
        for (k, v) in extra.as_object().into_iter().flatten() {
            tc[k] = v.clone();
        }
        Approval::parse(
            &json!({"toolCall": tc, "options": [
                {"optionId": "a", "name": "Allow", "kind": "allow_once"},
                {"optionId": "r", "name": "Reject", "kind": "reject_once"}]}),
            None,
        )
        .unwrap()
    }

    fn conv(cards: Vec<Approval>) -> Conversation {
        let mut c = Conversation::new(PathBuf::from("C:\\dev\\P1"), "Claude", "default");
        c.thread.send("go");
        for a in cards {
            c.thread.approval(a);
        }
        c
    }

    #[test]
    fn two_cards_waiting_read_as_two_questions_and_one_by_what_it_asks() {
        let edit = card(
            "1",
            "edit",
            json!({"locations": [{"path": "C:\\dev\\P1\\hello.txt"}]}),
        );
        let c = conv(vec![edit.clone()]);
        assert_eq!(
            waits_note(&c).as_deref(),
            Some("Waits for you: change hello.txt")
        );
        let c = conv(vec![
            edit,
            card("2", "execute", json!({"rawInput": {"command": "npm test"}})),
        ]);
        assert_eq!(
            waits_note(&c).as_deref(),
            Some("Waits for you: 2 questions")
        );
        assert_eq!(waits_note(&conv(vec![])), None);
        // A card answered no longer waits.
        let mut c = conv(vec![card(
            "1",
            "execute",
            json!({"rawInput": {"command": "npm test"}}),
        )]);
        assert_eq!(
            waits_note(&c).as_deref(),
            Some("Waits for you: run npm test")
        );
        c.thread.answered("1", Answer::Selected("a".into()));
        assert_eq!(waits_note(&c), None);
    }

    #[test]
    fn words_never_say_what_the_user_does_not_know() {
        let all = [
            words::MAY_NOT.to_string(),
            words::STOPPED.to_string(),
            words::closed(1),
            words::closed(3),
            words::command("P1"),
            words::no_explorer("C:\\dev\\x.txt"),
            words::WAITS_LEAD.to_string(),
        ];
        for w in all {
            let w = w.to_lowercase();
            for bad in [
                "module",
                "plugin",
                "hash",
                "grant",
                "provider",
                "runner",
                "vendor",
                "token",
                "sdk",
                "acp",
                "hub",
                "lm studio",
                "vram",
            ] {
                assert!(!w.contains(bad), "{bad} in {w}");
            }
        }
    }
}
