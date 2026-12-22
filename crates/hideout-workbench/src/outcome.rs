//! A step that was running when Hideout closed (#2117, UX plan `ux-plan-2117.md` §1, §1.8, §1.9).
//!
//! Slice 2: a step that changes something and never ended reads "May not have finished: ...",
//! never finished, failed or blank. A read-only step "Stopped when Hideout closed". Opening the
//! conversation again never runs a step again: this module only reads the thread.
//!
//! Slice 3: the file check (plan section 2). Of a file change, a move or a delete, Hideout reads
//! the target (only the step's own paths, local drives only, at most [`undo::FILE_CAP`] each,
//! never written) and compares it with the copy Undo keeps. [`check`] does the reading and is
//! run on a thread of its own, once when the conversation is opened and once per press on
//! Check again; the page only reads the result ([`Checked`]). A command is never checked.
//!
//! The row note of a card that waits ("Waits for you: change hello.txt") is here too (slice 1).

use std::path::{Path, PathBuf};

use hideout_acp::model::{
    Answer, Approval, Item, OptionKind, ToolCall, ToolKind, Turn, TurnEnd, INTERRUPTED,
};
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
    /// The lead of a step that only reads, in a reply Hideout stopped.
    pub const STOPPED_REPLY: &str = "Stopped with this reply: ";
    pub const SHOW_FILE: &str = "Show file";
    pub const SHOW_FOLDER: &str = "Show folder";
    /// The row note of a card that waits: "Waits for you: " and what.
    pub const WAITS_LEAD: &str = "Waits for you: ";

    pub const CHECK_AGAIN: &str = "Check again";
    /// The lead of a step the check found was not made.
    pub const DIDNT: &str = "Didn't happen: ";
    /// Added to a line when Check again found what it said before.
    pub const CHECKED_AGAIN: &str = " (checked again just now)";

    /// The line under a turn whose open steps each say whether they finished.
    pub fn closed_checked(n: usize) -> String {
        if n == 1 {
            "Hideout closed during this reply, while a change was running. The step below says \
             whether it finished. Send a message to continue. The conversation is kept."
                .into()
        } else {
            format!(
                "Hideout closed during this reply, while {n} changes were running. Each one \
                 below says whether it finished. Send a message to continue. The conversation \
                 is kept."
            )
        }
    }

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

    /// A file change: the change is there.
    pub fn file_done(file: &str, told: bool) -> String {
        format!(
            "Hideout closed while this change was running. It checked {file} afterwards: the \
             change is there{}",
            if told {
                "; Claude is told not to make it again."
            } else {
                "."
            }
        )
    }

    /// A file change: the file is as it was.
    pub fn file_not_done(file: &str) -> String {
        format!("Hideout closed before this change was made. {file} is as it was before.")
    }

    /// A file change: the file is neither.
    pub fn file_unknown(file: &str) -> String {
        format!(
            "Hideout closed while this change was running, and {file} matches neither how it \
             was before nor the change. Press Show file to check it."
        )
    }

    /// A file change: the file is outside the project, with no copy.
    pub fn file_outside(file: &str, project: &str) -> String {
        format!(
            "Hideout closed while this change was running. {file} is outside {project}, so \
             Hideout can only compare it with the change itself. Press Show file to check it."
        )
    }

    /// A file change: the file was there before and isn't now.
    pub fn file_missing(file: &str) -> String {
        format!(
            "Hideout closed while this change was running, and {file} isn't there now. Ask \
             Claude to make it again if you need it."
        )
    }

    /// Windows refused the read: what and what to do.
    pub fn unreadable(file: &str, why: super::Why) -> String {
        let (reason, fix) = match why {
            super::Why::Denied => (
                "Windows denied access",
                "Check the file's permissions in File Explorer",
            ),
            _ => ("another app has it open", "Close that app"),
        };
        format!(
            "Hideout couldn't read {file} to check it: {reason}. {fix}, then press Check again."
        )
    }

    /// Hideout could not read the file, for a reason of its own: `what` is "this change was
    /// running" or "this move was running" or "this was being deleted".
    pub fn cant_check(what: &str, file: &str, why: super::Why) -> String {
        let reason = match why {
            super::Why::Big => "it's over 16 MB",
            super::Why::Folder => "it's a folder now",
            super::Why::Link => "it's a link",
            super::Why::Online => "it's stored online only",
            super::Why::ProjectLink => "the project folder is reached through a link",
            _ => "Windows wouldn't let Hideout read it",
        };
        format!(
            "Hideout closed while {what}, so it may not have finished. Hideout can't check \
             {file}: {reason}. Press Show file to check it."
        )
    }

    /// Several files, some with the change and some as they were.
    pub fn file_half(a: &str, b: &str) -> String {
        format!(
            "Hideout closed while this change was running, and only some of its files changed: \
             {a} has the change, {b} is as it was before. Press Show file to check them."
        )
    }

    /// The line while Check again reads the files.
    pub fn checking(file: &str) -> String {
        format!("Checking {file}\u{2026}")
    }

    pub fn move_done(a: &str, b: &str, told: bool) -> String {
        format!(
            "Hideout closed while this move was running. It checked afterwards: {a} is now \
             {b}{}",
            if told {
                "; Claude is told not to move it again."
            } else {
                "."
            }
        )
    }

    pub fn move_not_done(a: &str) -> String {
        format!("Hideout closed before this move was made. {a} is where it was.")
    }

    pub fn move_both(a: &str, b: &str) -> String {
        format!(
            "Hideout closed while this move was running, and both {a} and {b} are there now. \
             Press Show file to check them."
        )
    }

    pub fn move_neither(a: &str, b: &str) -> String {
        format!(
            "Hideout closed while this move was running, and neither {a} nor {b} is there now. \
             Press Show file to check them."
        )
    }

    pub fn move_other(b: &str) -> String {
        format!(
            "Hideout closed while this move was running, and {b} is there but isn't the file \
             that was moved. Press Show file to check it."
        )
    }

    pub fn delete_done(file: &str, told: bool) -> String {
        format!(
            "Hideout closed while this was being deleted. It checked afterwards: {file} is \
             gone{}",
            if told {
                "; Claude is told not to delete it again."
            } else {
                "."
            }
        )
    }

    pub fn delete_not_done(file: &str) -> String {
        format!("Hideout closed before {file} was deleted. It's still there.")
    }

    pub fn delete_changed(file: &str) -> String {
        format!(
            "Hideout closed while this was being deleted, and {file} is there but has changed. \
             Press Show file to check it."
        )
    }

    /// The note to Claude about one step (the plan's section 5): what it was, and what Hideout
    /// knows of it. `look` is the quoted file or files, `many` whether there are several.
    pub(super) fn note_one(p: &super::Part, project: &str) -> String {
        use super::{Class, Said};
        let (what, look, many) = (&p.what, &p.look, p.many);
        match (p.said, p.class) {
            (Said::May, Class::File) => format!(
                "Hideout closed while your {what} was running, so it may not have finished. \
                 Read {} before changing {} again.",
                if many { "the files" } else { "the file" },
                if many { "them" } else { "it" },
            ),
            (Said::May, Class::Move) => format!(
                "Hideout closed while your {what} was running, so it may not have finished. \
                 Check where the file is before moving it again."
            ),
            (Said::May, Class::Delete) => format!(
                "Hideout closed while your {what} was running, so it may not have finished. \
                 Check whether {} before deleting {} again.",
                if many {
                    "the files are there"
                } else {
                    "the file is there"
                },
                if many { "them" } else { "it" },
            ),
            (Said::May, _) => format!(
                "Hideout closed while your {what} was running in {project}, so it may not have \
                 finished. Check its results before running it again."
            ),
            (Said::Done, Class::File) => format!(
                "Hideout closed while your {what} was running; when Hideout opened again it \
                 checked {look} and the change was there. Don't make it again."
            ),
            (Said::Done, Class::Move) => format!(
                "Hideout closed while your {what} was running; when Hideout opened again it \
                 checked and the move was there. Don't move it again."
            ),
            (Said::Done, Class::Delete) => format!(
                "Hideout closed while your {what} was running; when Hideout opened again it \
                 checked and {} gone. Don't delete {} again.",
                if many {
                    "the files were"
                } else {
                    "the file was"
                },
                if many { "them" } else { "it" },
            ),
            (Said::NotDone, Class::Delete) => format!(
                "Hideout closed before your {what} ran; {} still there.",
                if many { "the files are" } else { "the file is" },
            ),
            (Said::NotDone, Class::Move) => {
                format!("Hideout closed before your {what} ran; the file is where it was.")
            }
            (Said::NotDone, _) => format!(
                "Hideout closed before your {what} was made; {} as {} was before.",
                if many { "the files are" } else { "the file is" },
                if many { "they" } else { "it" },
            ),
            // A command is never checked.
            (Said::Done, _) => format!(
                "Hideout closed while your {what} was running in {project}, so it may not have \
                 finished. Check its results before running it again."
            ),
        }
    }

    /// One step's sentence in a note about several, starting "your ...".
    pub(super) fn note_part(p: &super::Part) -> String {
        use super::{Class, Said};
        let what = &p.what;
        match (p.said, p.class) {
            (Said::May, _) | (Said::Done, Class::Command) | (Said::NotDone, Class::Command) => {
                format!("your {what} may not have finished.")
            }
            (Said::Done, Class::Move) => {
                format!("your {what} was there when Hideout opened again; don't move it again.")
            }
            (Said::Done, Class::Delete) => {
                format!("your {what} was done when Hideout opened again; don't delete it again.")
            }
            (Said::Done, _) => {
                format!("your {what} was there when Hideout opened again; don't make it again.")
            }
            (Said::NotDone, Class::File) => format!("your {what} was not made."),
            (Said::NotDone, _) => format!("your {what} did not run."),
        }
    }

    /// Show file or Show folder could not open Explorer.
    pub fn no_explorer(path: &str) -> String {
        format!("Couldn't open File Explorer. Open {path} yourself to check it.")
    }

    // -----------------------------------------------------------------------------------------
    // (#2117 slice 5) The card that asks again, and the message that goes out in Manual.

    /// The label of the block that says what was asked last time.
    pub const LAST_TIME: &str = "Last time:";

    /// The first line of a card that asks again (the plan's section 3.3).
    pub fn again_line(class: super::Class) -> String {
        use super::Class;
        match class {
            Class::Command => "Asking again: Hideout closed while this command was running last \
                               time, and it can't tell what it did."
                .into(),
            Class::Move => "Asking again: Hideout closed while this move was running last time, \
                            and it can't tell whether it finished."
                .into(),
            Class::Delete => "Asking again: Hideout closed while this was being deleted last \
                              time, and it can't tell whether it finished."
                .into(),
            _ => "Asking again: Hideout closed while this change was running last time, and it \
                  can't tell whether it finished."
                .into(),
        }
    }

    /// The first line of a card that asks again about a step Hideout stopped the reply for.
    pub fn again_line_stopped(class: super::Class) -> String {
        use super::Class;
        match class {
            Class::Command => "Asking again: Hideout stopped the last reply while this command \
                               was running, and it can't tell what it did."
                .into(),
            Class::Move => "Asking again: Hideout stopped the last reply while this move was \
                            running, and it can't tell whether it finished."
                .into(),
            Class::Delete => "Asking again: Hideout stopped the last reply while this was being \
                              deleted, and it can't tell whether it finished."
                .into(),
            _ => "Asking again: Hideout stopped the last reply while this change was running, \
                  and it can't tell whether it finished."
                .into(),
        }
    }

    /// The line before the buttons, only when the Mode or an earlier choice would not have
    /// asked: the Mode as the engine names it (`mode`), and/or an earlier Always allow.
    pub fn again_why(class: super::Class, mode: Option<&str>, always: bool) -> String {
        let end = if class == super::Class::Command {
            "this command may already have run"
        } else {
            "this change may already have happened"
        };
        let chose = match (mode, always) {
            (Some(m), false) => format!("You chose {m} before."),
            (Some(m), true) => format!("You chose {m} and Always allow before."),
            _ => "You chose Always allow before.".to_string(),
        };
        format!("{chose} Hideout asks this once anyway, because {end}.")
    }

    /// The press that ends the asking about a step.
    pub const DISMISS: &str = "Don't ask about this again";

    /// The line of a card that asks again when the engine sent no Allow or Deny for it.
    pub fn no_buttons(engine: &str) -> String {
        format!(
            "{engine} sent no Allow or Deny for this. Press Stop, then send your message again."
        )
    }

    /// The lead of "Last time" for a command.
    pub fn last_run(project: &str) -> String {
        format!("Run in {project}:")
    }

    /// What the notice says the last step was: "the last change to hello.txt", "the last
    /// command", "2 earlier steps".
    pub fn because_of(file: Option<&str>, class: super::Class, n: usize) -> String {
        if n > 1 {
            return format!("{n} earlier steps");
        }
        match (class, file) {
            (super::Class::Command, _) | (_, None) => "the last command".into(),
            (super::Class::Move, Some(f)) => format!("the last move of {f}"),
            (super::Class::Delete, Some(f)) => format!("the last delete of {f}"),
            (_, Some(f)) => format!("the last change to {f}"),
        }
    }

    /// What "after you answer about ..." names.
    pub fn about_of(file: Option<&str>, n: usize) -> String {
        if n > 1 {
            "them".into()
        } else {
            file.unwrap_or("that command").to_string()
        }
    }

    /// (#2117 slice 6) The line under a reply Hideout stopped because Claude started a step it
    /// is asked about again without asking. `what` is the target as the line says it
    /// ("changing hello.txt", "running npm test").
    pub fn unasked(what: &str, class: super::Class, gone: bool) -> String {
        let end = match class {
            _ if gone => "Press Check again, then send a message to go on.",
            super::Class::Command => "Press Show folder to look, then send a message to go on.",
            super::Class::Delete => {
                "Check whether it is still there, then send a message to go on."
            }
            _ => "Press Show file to check it, then send a message to go on.",
        };
        format!("Claude started {what} again without asking, so Hideout stopped this reply. {end}")
    }

    /// The short refusal of a message that was not sent because Manual could not be set
    /// (`engine`: its name in sentences, `manual`: its safe Mode's name).
    pub fn not_manual(engine: &str, manual: &str) -> String {
        format!("{engine} didn't switch to {manual}. Press Send again.")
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

/// What the file check found, if it ran and the step is one it can check.
fn found<'a>(o: &Open, c: &'a Conversation) -> Option<&'a Checked> {
    matches!(o.class, Class::File | Class::Move | Class::Delete)
        .then(|| c.outcomes.get(&o.tool.id))
        .flatten()
}

/// The step's line as it reads after a restart: "May not have finished: Changes to hello.txt",
/// "Changes to hello.txt" when the check found the change there, "Didn't happen: Changes to
/// hello.txt" when it found it was not made. Its accessible name is the same text, prefix
/// included.
pub fn title(o: &Open, c: &Conversation) -> String {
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
        Class::ReadOnly if stopped_step(c, &t.id) => {
            return format!("{}{plain}", words::STOPPED_REPLY)
        }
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
    match found(o, c).map(|k| k.verdict) {
        Some(Verdict::Done) => what,
        Some(Verdict::NotDone) => format!("{}{what}", words::DIDNT),
        _ => format!("{}{what}", words::MAY_NOT),
    }
}

/// The tone of the step's line: attention when it may not have finished, quiet when it only
/// stopped or the check settled it.
pub fn tone(o: &Open, c: &Conversation) -> &'static str {
    match found(o, c).map(|k| k.verdict) {
        Some(Verdict::Done | Verdict::NotDone) => "off",
        _ if o.class.changes() => "attention",
        _ => "off",
    }
}

/// The line under a turn with open steps: each step says whether it finished once every step
/// the check covers has its result; until then the words say it may not have.
pub fn closed_words(open: &[Open], c: &Conversation) -> Option<String> {
    let n = consequential(open);
    if n == 0 {
        return None;
    }
    // "Each one below says whether it finished" only when each one does: every step that
    // changes something has a result that settles it (done, or not made). A command, a step not
    // read, one unknown or unreadable keeps the words that say it may not have finished.
    let settled = open.iter().filter(|o| o.class.changes()).all(|o| {
        matches!(
            found(o, c).map(|k| k.verdict),
            Some(Verdict::Done | Verdict::NotDone)
        )
    });
    Some(if settled {
        words::closed_checked(n)
    } else {
        words::closed(n)
    })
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

/// The project's name as a line says it.
fn project_of(c: &Conversation) -> String {
    visible::cut(
        &visible::one_line(&crate::page::file_name(&c.folder.display().to_string())),
        120,
    )
}

/// The words of what the check found, for the line under the step.
pub fn found_line(o: &Open, c: &Conversation, k: &Checked) -> String {
    let paths = paths_of(&o.tool);
    let one = |i: usize| undo::names(paths.get(i..=i).unwrap_or(&[]));
    let all = undo::names(&paths);
    let at = one(k.at.min(paths.len().saturating_sub(1)));
    let generic = words::FILE.to_string();
    let what = match o.class {
        Class::Move => "this move was running",
        Class::Delete => "this was being deleted",
        _ => "this change was running",
    };
    match (o.class, k.verdict, k.why) {
        (_, Verdict::Unknown, Why::NotRead) => generic,
        (
            _,
            Verdict::Unknown,
            w @ (Why::Big | Why::Folder | Why::Link | Why::Online | Why::Cant | Why::ProjectLink),
        ) => words::cant_check(what, &at, w),
        (Class::File, Verdict::Done, _) => words::file_done(&all, named(c, &o.tool.id)),
        (Class::File, Verdict::NotDone, _) => words::file_not_done(&all),
        (Class::File, Verdict::Gone, _) => words::file_missing(&at),
        (Class::File, Verdict::Unreadable, w) => words::unreadable(&at, w),
        (Class::File, Verdict::Unknown, Why::Half) => words::file_half(&one(k.at), &one(k.also)),
        (Class::File, Verdict::Unknown, Why::Outside) => words::file_outside(&at, &project_of(c)),
        (Class::File, Verdict::Unknown, _) => words::file_unknown(&at),
        (Class::Move, Verdict::Done, _) => words::move_done(&one(0), &one(1), named(c, &o.tool.id)),
        (Class::Move, Verdict::NotDone, _) => words::move_not_done(&one(0)),
        (Class::Move, Verdict::Unknown, Why::Both) => words::move_both(&one(0), &one(1)),
        (Class::Move, Verdict::Unknown, Why::Neither) => words::move_neither(&one(0), &one(1)),
        (Class::Move, Verdict::Unknown, Why::NotMoved) => words::move_other(&one(1)),
        (Class::Delete, Verdict::Done, _) => words::delete_done(&all, named(c, &o.tool.id)),
        (Class::Delete, Verdict::NotDone, _) => words::delete_not_done(&all),
        (Class::Delete, Verdict::Unknown, Why::Changed) => words::delete_changed(&at),
        (Class::Move | Class::Delete, Verdict::Unreadable, w) => words::unreadable(&at, w),
        _ => generic,
    }
}

/// The rows under an open step: its buttons and its line. `id` is the item the rows go under:
/// nodes are `{id}-o-show`, `-o-folder`, `-o-check`, `-o-row` and `-o-line`. A button hands the
/// keyboard to the line (`focus_after`). A read-only step has none. `latest`: this is the newest
/// turn, the only one Check again may read the files for (a later message may have changed
/// them). `undo`: the step's Undo row, drawn after these: what it says, and the Show file it
/// has, are not said twice. The line is announced (`live`) only after a press in this session
/// (Check again, or a Show file that failed), never on first draw.
pub fn rows(
    id: &str,
    o: &Open,
    c: &Conversation,
    said: Option<&str>,
    latest: bool,
    undo: Option<&undo::StepView>,
) -> Vec<Value> {
    let line_id = format!("{id}-o-line");
    let button = |suffix: &str, w: &str| {
        node(
            "button",
            format!("{id}-o-{suffix}"),
            json!({"label": w, "focus_after": line_id}),
        )
    };
    let tool = &o.tool.id;
    let pressed = c.pressed.contains(tool);
    let checking = c.checking.contains(tool);
    // (slice 5) A step still asked about again may be checked again whatever turn it is in,
    // and the asking may be ended by hand.
    let asked = guarded(c, tool);
    let latest = latest
        || (asked
            && !matches!(
                c.phase,
                crate::conversation::Phase::Starting | crate::conversation::Phase::Working
            ));
    let (buttons, line, tone) = match o.class {
        Class::ReadOnly => return vec![],
        Class::Command => (
            vec![button("folder", words::SHOW_FOLDER)],
            Some(words::command(&project_of(c))),
            "attention",
        ),
        _ if !has_files(o) => (vec![], None, "attention"),
        _ => match found(o, c) {
            None => {
                let mut b = vec![button("show", words::SHOW_FILE)];
                if latest && !checking {
                    b.push(button("check", words::CHECK_AGAIN));
                }
                (b, Some(words::FILE.to_string()), "attention")
            }
            Some(k) => {
                let show = !matches!(
                    (o.class, k.verdict),
                    (Class::Delete, Verdict::Done) | (_, Verdict::Gone)
                );
                let check = latest
                    && !checking
                    && k.why != Why::NotRead
                    && matches!(
                        k.verdict,
                        Verdict::Unknown | Verdict::Unreadable | Verdict::Gone
                    );
                let mut b = Vec::new();
                if show {
                    b.push(button("show", words::SHOW_FILE));
                }
                if check {
                    b.push(button("check", words::CHECK_AGAIN));
                }
                let mut line = found_line(o, c, k);
                if c.rechecked.contains(tool) {
                    line.push_str(words::CHECKED_AGAIN);
                }
                let tone = if matches!(k.verdict, Verdict::Done | Verdict::NotDone) {
                    "off"
                } else {
                    "attention"
                };
                (b, Some(line), tone)
            }
        },
    };
    // A press that failed says so, in place of the line; a check on its way says so first, so
    // every press changes the line and is announced.
    let mut line = said.map(str::to_string).or(line);
    // A reply Hideout stopped did not close with Hideout.
    if stopped_step(c, tool) {
        line = line.map(|l| stopped_words(&l));
    }
    let mut tone = if said.is_some() { "attention" } else { tone };
    if checking && pressed {
        line = Some(words::checking(&undo::names(&paths_of(&o.tool))));
        tone = "off";
    }
    let mut buttons = buttons;
    if asked {
        buttons.push(button("dismiss", words::DISMISS));
    }
    if let Some(v) = undo {
        // The Undo row says what became of the change, and has its own Show file when it was
        // refused: neither is said twice.
        let undone = matches!(
            v.state,
            undo::StepState::Undone { .. } | undo::StepState::Redone
        );
        if undone || v.refusal.is_some() {
            line = None;
        }
        if v.refusal.is_some() {
            buttons.retain(|b| b["id"] != format!("{id}-o-show"));
        }
    }
    let mut out = Vec::new();
    if !buttons.is_empty() {
        out.push(with_children(
            node("row", format!("{id}-o-row"), json!({})),
            buttons,
        ));
    }
    if let Some(line) = line {
        let live = pressed || said.is_some();
        out.push(node(
            "value",
            line_id,
            json!({"value": line, "tone": tone, "live": live}),
        ));
    }
    out
}

// ---------------------------------------------------------------------------------------------
// The file check (slice 3, plan section 2).

/// What the check found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Neither the change nor the copy from before (or it can't be told).
    Unknown,
    /// The change is there.
    Done,
    /// The file is as it was before.
    NotDone,
    /// Windows refused the read.
    Unreadable,
    /// The file is not there, and it was before (or there is no copy to say).
    Gone,
}

/// What the words say besides the verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    General,
    /// The file is outside the project, with no copy.
    Outside,
    /// A path Hideout does not read at all: not on a fixed drive of this PC, or a link on the
    /// way. Nothing was compared, and the words say only that it may not have finished.
    NotRead,
    /// Not read: the file is over the cap / is a folder now / is a link / is stored online only
    /// / Windows wouldn't let it be read.
    Big,
    Folder,
    Link,
    Online,
    Cant,
    /// The project folder is reached through a link (or a drive made with `subst`): files in it
    /// are not read.
    ProjectLink,
    /// A move: both places are there / neither / the destination isn't the moved file.
    Both,
    Neither,
    NotMoved,
    /// A delete: the file is there but has changed.
    Changed,
    /// Several files: some have the change and some are as they were.
    Half,
    /// Unreadable: another app has it open / Windows denied access.
    Busy,
    Denied,
}

/// The result of one check, as kept in the transcript (`outcome` line) and read by the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Checked {
    pub verdict: Verdict,
    pub why: Why,
    /// The step's file the words name (an index into its paths).
    pub at: usize,
    /// A second file the words name (half done: the one that is as it was).
    pub also: usize,
}

const VERDICTS: [(Verdict, &str); 5] = [
    (Verdict::Unknown, "unknown"),
    (Verdict::Done, "done"),
    (Verdict::NotDone, "not_done"),
    (Verdict::Unreadable, "unreadable"),
    (Verdict::Gone, "gone"),
];
const WHYS: [(Why, &str); 16] = [
    (Why::General, "general"),
    (Why::Outside, "outside"),
    (Why::NotRead, "not_read"),
    (Why::Big, "big"),
    (Why::Folder, "folder"),
    (Why::Link, "link"),
    (Why::Online, "online"),
    (Why::Cant, "cant"),
    (Why::ProjectLink, "project_link"),
    (Why::Both, "both"),
    (Why::Neither, "neither"),
    (Why::NotMoved, "not_moved"),
    (Why::Changed, "changed"),
    (Why::Half, "half"),
    (Why::Busy, "busy"),
    (Why::Denied, "denied"),
];

impl Checked {
    fn new(verdict: Verdict, why: Why, at: usize) -> Checked {
        Checked {
            verdict,
            why,
            at,
            also: 0,
        }
    }

    /// The transcript line for this result of the check of step `tool`.
    pub fn line(&self, tool: &str) -> Value {
        let state = VERDICTS
            .iter()
            .find(|(v, _)| *v == self.verdict)
            .map(|x| x.1);
        let why = WHYS.iter().find(|(w, _)| *w == self.why).map(|x| x.1);
        json!({"dir": "out", "kind": "outcome", "tool": tool, "state": state,
               "why": why, "at": self.at, "also": self.also})
    }

    /// A result read back from an `outcome` line; None when the line isn't one this reads.
    pub fn from_line(l: &Value) -> Option<(String, Checked)> {
        let tool = l["tool"].as_str()?.to_string();
        let verdict = VERDICTS
            .iter()
            .find(|(_, n)| Some(*n) == l["state"].as_str())?
            .0;
        let why = WHYS
            .iter()
            .find(|(_, n)| Some(*n) == l["why"].as_str())
            .map_or(Why::General, |x| x.0);
        let at = l["at"].as_u64().unwrap_or(0).min(64) as usize;
        let also = l["also"].as_u64().unwrap_or(0).min(64) as usize;
        Some((
            tool,
            Checked {
                verdict,
                why,
                at,
                also,
            },
        ))
    }
}

/// Everything [`check`] needs, taken from the page's thread so the check reads no state of
/// the app: the step, its folder and the copies the journal keeps of it.
#[derive(Clone, Debug)]
pub struct Spec {
    pub tool: ToolCall,
    pub class: Class,
    pub folder: PathBuf,
    pub kept: Vec<undo::Kept>,
    /// Whether a path outside the folder is on a fixed drive of this PC (tests put another
    /// answer here; the app puts [`crate::pictures::fixed_drive`]).
    pub fixed: fn(&Path) -> bool,
}

/// A result, with the files as Claude left them where the change is there (the journal's mark,
/// so Undo works).
#[derive(Clone, Debug)]
pub struct Report {
    pub checked: Checked,
    pub after: Vec<(PathBuf, undo::State)>,
}

/// One file's result.
struct One {
    verdict: Verdict,
    why: Why,
    after: Option<undo::State>,
}

impl One {
    fn of(verdict: Verdict, why: Why) -> One {
        One {
            verdict,
            why,
            after: None,
        }
    }
}

/// A file as the check found it.
enum Now {
    Absent,
    Bytes(Vec<u8>),
    /// Windows refused the read: another app has it open / access denied.
    Refused(Why),
    /// Not read, and why: too big, a folder, a link, online only, or any other refusal.
    NotRead(Why),
}

/// The attributes of a file that is not read: a link or junction, a cloud file that would be
/// fetched on a read or an open, an offline file.
const REPARSE: u32 = 0x400;
const RECALL: u32 = 0x0004_0000 | 0x0040_0000 | 0x1000;

/// Why an error from Windows stopped a read.
fn classify(e: &std::io::Error) -> Now {
    match e.raw_os_error() {
        Some(32 | 33) => Now::Refused(Why::Busy),
        Some(5) => Now::Refused(Why::Denied),
        _ => Now::NotRead(Why::Cant),
    }
}

/// What the attributes of a file say about reading it, if they say no.
#[cfg(windows)]
fn kind_of(meta: &std::fs::Metadata) -> Option<Why> {
    use std::os::windows::fs::MetadataExt;
    let a = meta.file_attributes();
    if a & RECALL != 0 {
        Some(Why::Online)
    } else if a & REPARSE != 0 || meta.file_type().is_symlink() {
        Some(Why::Link)
    } else if meta.is_dir() {
        Some(Why::Folder)
    } else if !meta.is_file() {
        Some(Why::Cant)
    } else if meta.len() > undo::FILE_CAP {
        Some(Why::Big)
    } else {
        None
    }
}

/// Reads `p` for the check: never a link or a cloud file (looked at before the open, since an
/// open would fetch it), opened without following a link at it, the attributes looked at again
/// on the handle, the path Windows opened confirmed against the path asked for, at most
/// [`undo::FILE_CAP`] bytes.
#[cfg(windows)]
fn read_now(p: &Path) -> Now {
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    // An open that must not fetch a cloud file or folder.
    const FILE_FLAG_OPEN_NO_RECALL: u32 = 0x0010_0000;
    let meta = match std::fs::symlink_metadata(p) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Now::Absent,
        Err(e) => return classify(&e),
    };
    if let Some(why) = kind_of(&meta) {
        return Now::NotRead(why);
    }
    let f = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL)
        .open(p)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Now::Absent,
        Err(e) => return classify(&e),
    };
    match f.metadata() {
        Ok(m) => {
            if let Some(why) = kind_of(&m) {
                return Now::NotRead(why);
            }
        }
        Err(e) => return classify(&e),
    }
    // The file Windows opened is the file asked for: no folder on the way led elsewhere.
    let same = crate::pictures::final_path(&f).is_some_and(|at| {
        crate::pictures::key(&at) == crate::pictures::key(&crate::pictures::long_names(p))
    });
    if !same {
        return Now::NotRead(Why::Link);
    }
    // A file with another name somewhere is not one Hideout can say it read as itself.
    if crate::pictures::names(&f) != Some(1) {
        return Now::NotRead(Why::Link);
    }
    let mut buf = Vec::new();
    match f.take(undo::FILE_CAP + 1).read_to_end(&mut buf) {
        Ok(_) if buf.len() as u64 > undo::FILE_CAP => Now::NotRead(Why::Big),
        Ok(_) => Now::Bytes(buf),
        Err(e) => classify(&e),
    }
}

#[cfg(not(windows))]
fn read_now(p: &Path) -> Now {
    match undo::read_file(p, undo::FILE_CAP) {
        undo::Fetched::Absent => Now::Absent,
        undo::Fetched::Bytes(b) => Now::Bytes(b),
        undo::Fetched::Failed(e) => classify(&e),
        undo::Fetched::TooBig => Now::NotRead(Why::Big),
        undo::Fetched::NotFile => Now::NotRead(Why::Folder),
        undo::Fetched::Link => Now::NotRead(Why::Link),
    }
}

/// `p` as Windows names it: no `\\?\`, the 8.3 short names of the part that exists written as
/// their long names (the part that does not is kept as given).
fn normal(p: &Path) -> PathBuf {
    let plain = PathBuf::from(hideout_contract::path::strip_verbatim(
        &p.display().to_string(),
    ));
    #[cfg(windows)]
    {
        let mut tail = Vec::new();
        let mut cur = plain.clone();
        loop {
            if std::fs::symlink_metadata(&cur).is_ok() {
                let mut base = crate::pictures::long_names(&cur);
                for t in tail.iter().rev() {
                    base.push(t);
                }
                return base;
            }
            match (cur.file_name(), cur.parent()) {
                (Some(n), Some(par)) => {
                    tail.push(n.to_os_string());
                    cur = par.to_path_buf();
                }
                _ => return plain,
            }
        }
    }
    #[cfg(not(windows))]
    plain
}

/// A Windows device name (`NUL`, `COM1`, `LPT2`...), with or without an extension: never opened.
fn is_device(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|d| {
        stem.strip_prefix(d)
            .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"))
    })
}

/// Whether `p` or a folder above it, down from the drive to `stop` (or all the way), is a cloud
/// file or folder that opening would fetch: looked at by its attributes only, nothing opened.
fn recalled(p: &Path, stop: Option<&Path>) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        for a in p.ancestors() {
            if let Ok(m) = std::fs::symlink_metadata(a) {
                if m.file_attributes() & RECALL != 0 {
                    return true;
                }
            }
            if stop.is_some_and(|s| undo::same_path(a, s)) {
                break;
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (p, stop);
    false
}

/// Whether the project folder itself is reached through a link, junction or `subst` drive.
fn folder_linked(folder: &Path) -> bool {
    if folder
        .ancestors()
        .any(|a| std::fs::symlink_metadata(a).is_ok_and(|m| m.file_type().is_symlink()))
    {
        return true;
    }
    std::fs::canonicalize(folder)
        .is_ok_and(|c| crate::pictures::key(&c) != crate::pictures::key(&normal(folder)))
}

/// A file's place: on a drive of this PC, and when it is below the conversation's folder, no link
/// on the way and no way out of it (the Undo journal's rule). Outside the folder it must be on a
/// fixed drive with no link or junction above it. Inside or outside is told on the long-name
/// form (`\\?\C:\proj\x` and `C:\PROJEC~1\x` are inside `C:\proj`). Cloud files and folders
/// are found by their attributes before anything is opened (the Undo journal's `inside` opens
/// each folder it walks). `Err`: not read, and the reason the words give. Ok: the path, and
/// whether it is outside the folder.
fn place(spec: &Spec, raw: &str) -> Result<(PathBuf, bool), Why> {
    let folder = normal(&spec.folder);
    let p = normal(&local_path(&spec.folder, raw).ok_or(Why::NotRead)?);
    if p.components()
        .any(|c| is_device(&c.as_os_str().to_string_lossy()))
    {
        return Err(Why::NotRead);
    }
    if undo::lower(&p).starts_with(&undo::lower(&folder)) {
        if recalled(&p, Some(&folder)) {
            return Err(Why::Online);
        }
        undo::inside(&spec.folder, &p).map_err(|_| Why::NotRead)?;
        Ok((p, false))
    } else {
        if !(spec.fixed)(&p) {
            return Err(Why::NotRead);
        }
        if recalled(&p, None) {
            return Err(Why::Online);
        }
        match crate::pictures::no_links_above(&p) {
            Ok(()) | Err(crate::pictures::Refused::Missing) => {}
            Err(_) => return Err(Why::NotRead),
        }
        Ok((p, true))
    }
}

/// [`read_now`] for a file of the step: a link found below a project folder that is itself
/// reached through a link says so, not "it's a link".
fn read_in(spec: &Spec, p: &Path, outside: bool) -> Now {
    match read_now(p) {
        Now::NotRead(Why::Link) if !outside && folder_linked(&spec.folder) => {
            Now::NotRead(Why::ProjectLink)
        }
        n => n,
    }
}

/// The copy the journal kept of `p`, found on the long-name form of both.
fn kept_of<'a>(spec: &'a Spec, p: &Path) -> Option<&'a undo::Kept> {
    spec.kept
        .iter()
        .find(|k| undo::same_path(&normal(&k.path), p))
}

/// `text` as bytes, and with `\r\n` for `\n` too (a Windows editor may have written it so).
fn variants(text: &str) -> Vec<Vec<u8>> {
    let mut v = vec![text.as_bytes().to_vec()];
    if text.contains('\n') && !text.contains('\r') {
        v.push(text.replace('\n', "\r\n").into_bytes());
    }
    v
}

/// What the file should read as when the change is there: from the copy from before and the
/// step's one diff of it, else from the diff alone when it is the whole file. Empty: can't say.
/// A diff names the file as the step did: a relative path is the same file as its place below
/// the folder.
fn intended(spec: &Spec, p: &Path, kept: Option<&undo::Kept>) -> Vec<Vec<u8>> {
    let diffs: Vec<_> = spec
        .tool
        .diffs
        .iter()
        .filter(|d| {
            local_path(&spec.folder, &d.path).is_some_and(|x| undo::same_path(&normal(&x), p))
        })
        .collect();
    let [d] = diffs[..] else {
        return Vec::new();
    };
    let Some(old) = &d.old_text else {
        // A whole file, written new or over what was there.
        return variants(&d.new_text);
    };
    // A part of the file, or all of it: needs the copy from before, checked against what was kept.
    let Some(k) = kept else {
        return Vec::new();
    };
    let undo::State::File { size, .. } = &k.before else {
        return Vec::new();
    };
    if *size > undo::FILE_CAP {
        return Vec::new();
    }
    let undo::Fetched::Bytes(before) = undo::read_file(&k.file, undo::FILE_CAP) else {
        return Vec::new();
    };
    if undo::State::of(Some(&before)) != k.before {
        return Vec::new();
    }
    let Ok(before) = String::from_utf8(before) else {
        return Vec::new();
    };
    let (old, new) = match undo::crlf(&d.new_text, &before) {
        Some(n) => (undo::crlf(old, &before).unwrap_or_else(|| old.clone()), n),
        None => (old.clone(), d.new_text.clone()),
    };
    if before == old {
        variants(&new)
    } else if !old.is_empty() && before.matches(old.as_str()).count() == 1 {
        vec![before.replacen(old.as_str(), &new, 1).into_bytes()]
    } else {
        Vec::new()
    }
}

fn check_file(spec: &Spec, raw: &str) -> One {
    let (p, outside) = match place(spec, raw) {
        Ok(x) => x,
        Err(why) => return One::of(Verdict::Unknown, why),
    };
    let kept = kept_of(spec, &p);
    let unknown = || {
        One::of(
            Verdict::Unknown,
            if outside { Why::Outside } else { Why::General },
        )
    };
    match read_in(spec, &p, outside) {
        Now::Refused(why) => One::of(Verdict::Unreadable, why),
        Now::NotRead(why) => One::of(Verdict::Unknown, why),
        Now::Absent => match kept.map(|k| &k.before) {
            Some(undo::State::Absent) => One::of(Verdict::NotDone, Why::General),
            _ => One::of(Verdict::Gone, Why::General),
        },
        Now::Bytes(b) => {
            if intended(spec, &p, kept).contains(&b) {
                One {
                    after: Some(undo::State::of(Some(&b))),
                    ..One::of(Verdict::Done, Why::General)
                }
            } else if kept.is_some_and(|k| k.before == undo::State::of(Some(&b))) {
                One::of(Verdict::NotDone, Why::General)
            } else {
                unknown()
            }
        }
    }
}

fn check_delete(spec: &Spec, raw: &str) -> One {
    let (p, outside) = match place(spec, raw) {
        Ok(x) => x,
        Err(why) => return One::of(Verdict::Unknown, why),
    };
    let kept = kept_of(spec, &p);
    match read_in(spec, &p, outside) {
        Now::Refused(why) => One::of(Verdict::Unreadable, why),
        Now::Absent => One {
            after: Some(undo::State::Absent),
            ..One::of(Verdict::Done, Why::General)
        },
        // It is there, as far as anything says; with no copy and no way to look, it is not
        // known to still be there, and "It's still there" would be a claim.
        Now::NotRead(why) => match (kept, why) {
            (Some(_), _) | (None, Why::Cant) => One::of(Verdict::Unknown, why),
            (None, _) => One::of(Verdict::NotDone, Why::General),
        },
        Now::Bytes(b) => match kept {
            None => One::of(Verdict::NotDone, Why::General),
            Some(k) if k.before == undo::State::of(Some(&b)) => {
                One::of(Verdict::NotDone, Why::General)
            }
            Some(_) => One::of(Verdict::Unknown, Why::Changed),
        },
    }
}

/// Whether a path is there: no read of it, and a link counts as there.
fn there(p: &Path) -> Result<bool, Now> {
    match std::fs::symlink_metadata(p) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(classify(&e)),
    }
}

fn check_move(spec: &Spec, paths: &[String]) -> Checked {
    let unknown = |why| Checked::new(Verdict::Unknown, why, 0);
    let refused = |n: Now, at: usize| match n {
        Now::Refused(w) => Checked::new(Verdict::Unreadable, w, at),
        Now::NotRead(w) => Checked::new(Verdict::Unknown, w, at),
        _ => Checked::new(Verdict::Unknown, Why::Cant, at),
    };
    let [a, b] = paths else {
        return unknown(Why::General);
    };
    let ((a, _), (b, out_b)) = match (place(spec, a), place(spec, b)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(w), _) => return Checked::new(Verdict::Unknown, w, 0),
        (_, Err(w)) => return Checked::new(Verdict::Unknown, w, 1),
    };
    let (ta, tb) = match (there(&a), there(&b)) {
        (Err(n), _) => return refused(n, 0),
        (_, Err(n)) => return refused(n, 1),
        (Ok(x), Ok(y)) => (x, y),
    };
    match (ta, tb) {
        (true, false) => Checked::new(Verdict::NotDone, Why::General, 0),
        (true, true) => unknown(Why::Both),
        (false, false) => unknown(Why::Neither),
        (false, true) => {
            let copy = kept_of(spec, &a).map(|k| &k.before);
            // What the destination is, looked at without following a link or fetching a cloud
            // file.
            let Ok(meta) = std::fs::symlink_metadata(&b) else {
                return unknown(Why::Cant);
            };
            let kind = kind_of(&meta);
            if matches!(kind, Some(Why::Link | Why::Online | Why::Cant)) {
                let why = kind.unwrap_or(Why::Cant);
                return Checked::new(Verdict::Unknown, why, 1);
            }
            // The file the move was of, where the destination is: the destination itself, or
            // inside it when it is a folder (a move into a folder).
            let (at_b, into) = match (kind, a.file_name()) {
                (Some(Why::Folder), Some(n)) => (b.join(n), true),
                (Some(Why::Folder), None) => return unknown(Why::General),
                _ => (b.clone(), false),
            };
            match copy {
                Some(want @ undo::State::File { .. }) => match read_in(spec, &at_b, out_b) {
                    Now::Bytes(x) if &undo::State::of(Some(&x)) == want => {
                        Checked::new(Verdict::Done, Why::General, 0)
                    }
                    Now::Refused(w) => Checked::new(Verdict::Unreadable, w, 1),
                    Now::NotRead(w) if w != Why::Folder => Checked::new(Verdict::Unknown, w, 1),
                    Now::Absent if into => unknown(Why::General),
                    _ => unknown(Why::NotMoved),
                },
                // No copy to compare with: a file that went and a file that is there is a move
                // (the plan's rule); into a folder, a file that went could as well be gone.
                _ if into => unknown(Why::General),
                _ => Checked::new(Verdict::Done, Why::General, 0),
            }
        }
    }
}

/// Of each file's result, the step's: Done only when every file is, Not done only when every
/// file is, the first file that is neither when there is one, else (some done, some as they
/// were) half done, naming the first of each.
fn together(ones: Vec<One>, spec: &Spec, paths: &[String]) -> Report {
    let checked = if ones.is_empty() {
        Checked::new(Verdict::Unknown, Why::General, 0)
    } else if ones.iter().all(|o| o.verdict == Verdict::Done) {
        Checked::new(Verdict::Done, Why::General, 0)
    } else if ones.iter().all(|o| o.verdict == Verdict::NotDone) {
        Checked::new(Verdict::NotDone, Why::General, 0)
    } else if let Some((i, o)) = ones
        .iter()
        .enumerate()
        .find(|(_, o)| !matches!(o.verdict, Verdict::Done | Verdict::NotDone))
    {
        Checked::new(o.verdict, o.why, i)
    } else {
        let at = ones.iter().position(|o| o.verdict == Verdict::Done);
        let also = ones.iter().position(|o| o.verdict == Verdict::NotDone);
        Checked {
            also: also.unwrap_or(0),
            ..Checked::new(Verdict::Unknown, Why::Half, at.unwrap_or(0))
        }
    };
    let after = if checked.verdict == Verdict::Done {
        ones.into_iter()
            .zip(paths)
            .filter_map(|(o, raw)| Some((local_path(&spec.folder, raw)?, o.after?)))
            .collect()
    } else {
        Vec::new()
    };
    Report { checked, after }
}

/// Checks a file change, a move or a delete (plan section 2). Reads the step's own paths only
/// (bounded, fixed local drives only, links and cloud files refused) and writes nothing. A
/// command, or a read-only step, is never checked: it is always unknown.
pub fn check(spec: &Spec) -> Report {
    let paths = spec.tool.paths();
    match spec.class {
        Class::File => {
            let ones = paths.iter().map(|p| check_file(spec, p)).collect();
            together(ones, spec, &paths)
        }
        Class::Delete => {
            let ones = paths.iter().map(|p| check_delete(spec, p)).collect();
            together(ones, spec, &paths)
        }
        Class::Move => Report {
            checked: check_move(spec, &paths),
            after: Vec::new(),
        },
        Class::Command | Class::ReadOnly => Report {
            checked: Checked::new(Verdict::Unknown, Why::General, 0),
            after: Vec::new(),
        },
    }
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

// ---------------------------------------------------------------------------------------------
// The note that starts the next message to Claude (slice 4, plan section 5).

/// The lead of every note to Claude from Hideout (Undo's too).
pub const NOTE_LEAD: &str = "Note from Hideout: ";

/// The most steps a note names one by one.
pub const NOTE_STEPS: usize = 6;

/// The note about steps that were running when Hideout closed, with the steps it tells about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepNote {
    /// The words after [`NOTE_LEAD`]: one plain line. Empty when every step was undone or
    /// redone since: they are marked told and nothing more is said.
    pub body: String,
    /// The steps it tells about, by tool call id, named or counted.
    pub tools: Vec<String>,
    /// Those of them only counted ("2 more steps were running"), never named.
    pub counted: Vec<String>,
}

/// What Hideout can tell Claude of one open step.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Said {
    /// It may not have finished (unknown, unreadable, gone, a command, not checked yet).
    May,
    /// The check found the change there.
    Done,
    /// The check found it was not made.
    NotDone,
}

/// One step as the note says it.
pub struct Part {
    /// "change to `src\hello.txt`", "command `npm test`".
    what: String,
    /// The quoted file or files.
    look: String,
    many: bool,
    said: Said,
    class: Class,
}

/// `s` as a code span: the fence is longer than any run of backticks inside, so no file name
/// or command can end the span and read as Hideout's own words.
pub fn span(s: &str) -> String {
    let (mut run, mut most) = (0, 0);
    for ch in s.chars() {
        if ch == '`' {
            run += 1;
            most = most.max(run);
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat(most + 1);
    let pad = if s.starts_with('`') || s.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{s}{pad}{fence}")
}

/// A path as Claude is told it, in both halves of a note (Undo's too): relative to the
/// conversation's folder when inside it, else as given; one line, hidden characters written
/// out, cut in the middle so the file name stays, and quoted as a code span.
pub fn told_path(folder: &Path, raw: &str) -> String {
    let shown = match Path::new(raw).strip_prefix(folder) {
        Ok(rel) if !rel.as_os_str().is_empty() => rel.display().to_string(),
        _ => raw.to_string(),
    };
    let one = visible::one_line(hideout_acp::mask_text(&shown).trim());
    span(&cut_middle(&one, 200))
}

fn told_paths(folder: &Path, raw: &[String]) -> String {
    let all: Vec<String> = raw.iter().map(|r| told_path(folder, r)).collect();
    match all.as_slice() {
        [] => String::new(),
        [a] => a.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// `s` as one quoted line cut to `max` characters; the cut marker sits outside the span.
fn told_text(s: &str, max: usize) -> String {
    let one = visible::one_line(hideout_acp::mask_text(s).trim());
    if one.chars().count() <= max {
        return span(&one);
    }
    let mut cut = cut_safe(&one, max);
    if cut.ends_with('\u{2026}') {
        cut.pop();
    }
    format!("{}\u{2026}", span(&cut))
}

/// The steps of the newest turn the close stopped that the next message must tell Claude about:
/// those that change something and weren't told yet, with the turn's index. Turns after it that
/// Claude said nothing in (a Stop before the message went, a close while it started, a send
/// that failed) delivered nothing, so they are walked back over; a turn with anything in it
/// did, and the note is not due. None when no step waits.
fn pending(c: &Conversation) -> Option<(usize, Vec<Open>)> {
    let (at, turn) = c
        .thread
        .turns
        .iter()
        .enumerate()
        .rev()
        .find(|(_, t)| !t.items.is_empty())?;
    if !matches!(turn.end.as_ref(), Some(TurnEnd::Stopped(r)) if r == INTERRUPTED) {
        return None;
    }
    let steps: Vec<Open> = open_steps(turn)
        .into_iter()
        .filter(|o| o.class.changes() && !c.told.contains(&o.tool.id))
        .collect();
    (!steps.is_empty()).then_some((at, steps))
}

/// Whether Claude was told of step `tool` (or will be named in the next note): a step past
/// [`NOTE_STEPS`] is only counted, never named, and the page doesn't say Claude is told.
pub fn named(c: &Conversation, tool: &str) -> bool {
    (c.told.contains(tool) && !c.counted.contains(tool))
        || pending(c).is_some_and(|(_, s)| s.iter().take(NOTE_STEPS).any(|o| o.tool.id == tool))
}

/// The note: see [`pending`]. Steps in `skip` are marked told but not named: the user undid or
/// redid them since, and the note about that says what is true.
pub fn note(c: &Conversation, skip: &[String]) -> Option<StepNote> {
    let (at, steps) = pending(c)?;
    let project = told_text(
        &crate::page::file_name(&c.folder.display().to_string()),
        120,
    );
    let tools = steps.iter().map(|o| o.tool.id.clone()).collect();
    let steps: Vec<Open> = steps
        .into_iter()
        .filter(|o| !skip.contains(&o.tool.id))
        .collect();
    if steps.is_empty() {
        return Some(StepNote {
            body: String::new(),
            tools,
            counted: Vec::new(),
        });
    }
    let parts: Vec<Part> = steps
        .iter()
        .map(|o| {
            let paths = o.tool.paths();
            let said = match found(o, c).map(|k| k.verdict) {
                Some(Verdict::Done) => Said::Done,
                Some(Verdict::NotDone) => Said::NotDone,
                _ => Said::May,
            };
            let look = told_paths(&c.folder, &paths);
            let many = paths.len() > 1;
            let (what, class) = match o.class {
                Class::File if !paths.is_empty() => (format!("change to {look}"), Class::File),
                Class::Delete if !paths.is_empty() => (format!("delete of {look}"), Class::Delete),
                Class::Move if paths.len() == 2 => (
                    format!(
                        "move of {} to {}",
                        told_paths(&c.folder, &paths[..1]),
                        told_paths(&c.folder, &paths[1..])
                    ),
                    Class::Move,
                ),
                _ => (
                    match command_of(&c.thread.turns[at], o) {
                        Some(cmd) => format!("command {}", told_text(&cmd, 120)),
                        None => format!("step {}", told_text(&o.tool.shown_title(), 80)),
                    },
                    Class::Command,
                ),
            };
            Part {
                what,
                look,
                many: many && class != Class::Move,
                said: if class == Class::Command {
                    Said::May
                } else {
                    said
                },
                class,
            }
        })
        .collect();
    let mut body = match parts.as_slice() {
        [one] => words::note_one(one, &project),
        many => {
            let mut s = String::from("Hideout closed during your last reply.");
            for (i, p) in many.iter().take(NOTE_STEPS).enumerate() {
                let sentence = words::note_part(p);
                s.push(' ');
                if i == 0 {
                    s.push_str(&capital_first(&sentence));
                } else {
                    s.push_str("Also, ");
                    s.push_str(&sentence);
                }
            }
            if many.len() > NOTE_STEPS {
                let n = many.len() - NOTE_STEPS;
                if n == 1 {
                    s.push_str(
                        " Also, 1 more step was running; check it before changing anything again.",
                    );
                } else {
                    s.push_str(&format!(
                        " Also, {n} more steps were running; check them before changing anything again."
                    ));
                }
            }
            s
        }
    };
    body.retain(|c| c != '\r' && c != '\n');
    if stopped_turn(c, at) {
        body = stopped_note(&body);
        body.push_str(" It started the change without asking; wait for the question.");
    }
    let counted = steps
        .iter()
        .skip(NOTE_STEPS)
        .map(|o| o.tool.id.clone())
        .collect();
    Some(StepNote {
        body,
        tools,
        counted,
    })
}

/// The step's command as one line: from its own line, else from its card (an update may come
/// without the input).
fn command_of(turn: &Turn, o: &Open) -> Option<String> {
    o.tool.command().or_else(|| {
        turn.items.iter().find_map(|i| match i {
            Item::Approval { approval, .. } if approval.tool.id == o.tool.id => {
                approval.tool.command()
            }
            _ => None,
        })
    })
}

/// `s` with its first letter capital (the first sentence).
fn capital_first(s: &str) -> String {
    let mut cs = s.chars();
    match cs.next() {
        Some(f) => f.to_uppercase().chain(cs).collect(),
        None => String::new(),
    }
}

// ---------------------------------------------------------------------------------------------
// The card that asks again (slice 5, plan section 3).

/// A step that Hideout asks about again before Claude may do it once more: one that was running
/// when Hideout closed and may not have finished (unknown, unreadable, gone), and every command.
/// Nothing clears it by time: only an answer to a card for the same target, a check that finds
/// the change there or not made, or the conversation's deletion ([`Conversation::cleared`]).
#[derive(Clone, Debug)]
pub struct Guard {
    /// The turn the step was running in.
    pub turn: usize,
    pub open: Open,
    keys: Vec<String>,
}

/// What was asked last time, for the "Last time" block of the card that asks again.
#[derive(Clone, Debug)]
pub struct Last {
    pub tool: ToolCall,
    pub class: Class,
    /// The words of the choice the user made on the original card ("Allow"), if it had one.
    pub chose: Option<String>,
}

/// A card that asks again.
#[derive(Clone, Debug)]
pub struct Again {
    /// The steps whose guard this card's answer clears.
    pub guards: Vec<String>,
    pub last: Last,
    /// The Mode, or an earlier "Always allow", would not have asked: which.
    pub why: Option<AgainWhy>,
    /// The step it asks again about was stopped by Hideout (slice 6), not by a close.
    pub stopped: bool,
}

/// Why a card that asks again would not have been asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgainWhy {
    /// The Mode that asks nothing, as the engine names it.
    pub mode: Option<String>,
    /// An earlier "Always allow".
    pub always: bool,
}

/// `raw` as a lower-case path with `\`, no `.` or `..` part, no trailing dots or spaces on a
/// part, and `\\?\` and `\\?\UNC\` read as plain spellings; a relative path is below `folder`.
fn key_path(folder: &Path, raw: &str) -> String {
    let wire = |s: &str| -> (bool, String) {
        let s = s.replace('/', "\\");
        if let Some(r) = s.strip_prefix("\\\\?\\UNC\\") {
            (true, r.to_string())
        } else if let Some(r) = s.strip_prefix("\\\\?\\") {
            (false, r.to_string())
        } else if let Some(r) = s.strip_prefix("\\\\") {
            (true, r.to_string())
        } else {
            (false, s)
        }
    };
    let (unc, mut text) = wire(raw);
    let rooted = unc || Path::new(&text).is_absolute();
    if !rooted {
        let (func, base) = wire(&folder.to_string_lossy());
        return key_path_of(func, &format!("{base}\\{text}"));
    }
    if text.is_empty() {
        text = String::new();
    }
    key_path_of(unc, &text)
}

fn key_path_of(unc: bool, text: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for comp in text.split('\\') {
        match comp {
            "." | "" => {}
            ".." => {
                // The root (a drive, or a share's host and name) is never left.
                if parts.len() > if unc { 2 } else { 1 } {
                    parts.pop();
                }
            }
            c => {
                let c = c.trim_end_matches(['.', ' ']);
                if !c.is_empty() {
                    parts.push(c.to_string());
                }
            }
        }
    }
    let joined = parts.join("\\").to_lowercase();
    if unc {
        format!("\\\\{joined}")
    } else {
        joined
    }
}

/// A command as it is compared: one line; runs of spaces count as one only when nothing in it
/// could make them matter (no quote, backtick, escape or caret), else exactly as written.
fn command_key(c: &str) -> String {
    let one = visible::one_line(c);
    if one.contains(['"', '\'', '`', '\\', '^']) {
        one
    } else {
        one.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

/// What a step's target is, so a card can be matched with the step it asks about again: the
/// normalised paths of a file change, move or delete (a move's either path); a command's exact
/// text and folder; any other step's title and raw input.
fn target_keys(folder: &Path, t: &ToolCall, class: Class) -> Vec<String> {
    match class {
        Class::File | Class::Move | Class::Delete => {
            let paths = t.paths();
            if paths.is_empty() {
                // No target to compare: the step itself, by its title and what it was given.
                return vec![format!(
                    "step\n{}\n{}",
                    t.shown_title(),
                    t.raw_input
                        .as_ref()
                        .map(Value::to_string)
                        .unwrap_or_default()
                )];
            }
            // The path, and the file's name alone: a card that spells the place another way
            // still asks again (a fallback that may ask once too often, never too seldom).
            let mut keys = Vec::new();
            for p in &paths {
                let full = key_path(folder, p);
                if let Some(name) = full.rsplit('\\').next().filter(|n| !n.is_empty()) {
                    keys.push(format!("name\n{name}"));
                }
                keys.push(format!("path\n{full}"));
            }
            keys
        }
        Class::Command => {
            let what = match t.command() {
                Some(c) => command_key(&c),
                None => format!(
                    "{}\n{}",
                    t.shown_title(),
                    t.raw_input
                        .as_ref()
                        .map(Value::to_string)
                        .unwrap_or_default()
                ),
            };
            vec![format!("run\n{what}\n{}", key_path(folder, ""))]
        }
        Class::ReadOnly => Vec::new(),
    }
}

/// What a step's target reads as in a copied conversation's guard fact (L3e, #2123): a file
/// change, move or delete names its normalised paths, a command its exact text; any other step
/// its title. Text only, kept so a later build can match a step to the one it asks about again.
pub(crate) fn import_target(folder: &Path, t: &ToolCall, class: Class) -> String {
    match class {
        Class::File | Class::Move | Class::Delete if !t.paths().is_empty() => t
            .paths()
            .iter()
            .map(|p| key_path(folder, p))
            .collect::<Vec<_>>()
            .join("\n"),
        Class::Command => t.command().unwrap_or_else(|| t.shown_title()),
        _ => t.shown_title(),
    }
}

/// The word a step's class has in a copied conversation's guard fact.
pub(crate) fn import_class(class: Class) -> &'static str {
    match class {
        Class::File => "file",
        Class::Move => "move",
        Class::Delete => "delete",
        Class::Command => "command",
        Class::ReadOnly => "other",
    }
}

/// Whether the result of the check settled the step: the change is there, or it was not made.
fn settled(o: &Open, c: &Conversation) -> bool {
    matches!(
        found(o, c).map(|k| k.verdict),
        Some(Verdict::Done | Verdict::NotDone)
    )
}

/// The steps Hideout asks about again now, oldest first: each step that was running when Hideout
/// closed, changes something, and has no answer to a card for it, no confirming check.
pub fn guards(c: &Conversation) -> Vec<Guard> {
    let mut out = Vec::new();
    for (n, turn) in c.thread.turns.iter().enumerate() {
        if !matches!(turn.end.as_ref(), Some(TurnEnd::Stopped(r)) if r == INTERRUPTED) {
            continue;
        }
        for mut o in open_steps(turn) {
            if !o.class.changes() || c.cleared.contains(&o.tool.id) || settled(&o, c) {
                continue;
            }
            // An update may come without the command: its card has it.
            if o.class == Class::Command && o.tool.command().is_none() {
                o.tool.raw_input = turn.items.iter().find_map(|i| match i {
                    Item::Approval { approval, .. }
                        if approval.tool.id == o.tool.id && approval.tool.command().is_some() =>
                    {
                        approval.tool.raw_input.clone()
                    }
                    _ => None,
                });
            }
            let keys = target_keys(&c.folder, &o.tool, o.class);
            if !keys.is_empty() {
                out.push(Guard {
                    turn: n,
                    open: o,
                    keys,
                });
            }
        }
    }
    out
}

/// The guards among `all` that a check can read (a file change, a move or a delete): the ones
/// the Send-time check reads again, in the order they were asked, newest last.
pub fn checkable(all: &[Guard]) -> Vec<Open> {
    all.iter()
        .filter(|g| matches!(g.open.class, Class::File | Class::Move | Class::Delete))
        .map(|g| g.open.clone())
        .collect()
}

/// Whether step `tool` is asked about again now.
pub fn guarded(c: &Conversation, tool: &str) -> bool {
    guards(c).iter().any(|g| g.open.tool.id == tool)
}

/// The card `a` asks again when it is about a step that may not have finished.
pub fn again_for(c: &Conversation, a: &Approval) -> Option<Again> {
    let class = Class::of(&a.tool);
    if !class.changes() {
        return None;
    }
    let mine = target_keys(&c.folder, &a.tool, class);
    if mine.is_empty() {
        return None;
    }
    let hits: Vec<Guard> = guards(c)
        .into_iter()
        .filter(|g| g.keys.iter().any(|k| mine.contains(k)))
        .collect();
    let first = hits.first()?;
    // The user's own choice on the card of that step, if it had one.
    let card = c.thread.turns.get(first.turn).and_then(|t| {
        t.items.iter().rev().find_map(|i| match i {
            Item::Approval {
                approval,
                answer: Some(Answer::Selected(opt)),
            } if approval.tool.id == first.open.tool.id => {
                approval.options.iter().find(|o| &o.id == opt).cloned()
            }
            _ => None,
        })
    });
    let always = card
        .as_ref()
        .is_some_and(|o| o.kind == OptionKind::AllowAlways);
    Some(Again {
        guards: hits.iter().map(|g| g.open.tool.id.clone()).collect(),
        last: Last {
            tool: first.open.tool.clone(),
            class: first.open.class,
            chose: card.map(|o| o.label()),
        },
        stopped: stopped_turn(c, first.turn),
        why: {
            let mode = c
                .back
                .clone()
                .or_else(|| c.user_mode.clone().filter(|m| c.changes_without_asking(m)))
                .map(|m| c.mode_shown(&m));
            (mode.is_some() || always).then_some(AgainWhy { mode, always })
        },
    })
}

/// The buttons a card that asks again offers, as indexes into its options: Allow, then Deny.
/// An "always" option is never offered, whatever the engine sends.
pub fn once_options(a: &Approval) -> Vec<usize> {
    let pick = |kind: OptionKind| a.options.iter().position(|o| o.kind == kind);
    [OptionKind::AllowOnce, OptionKind::RejectOnce]
        .into_iter()
        .filter_map(pick)
        .collect()
}

/// The words of the notice that says the message goes out in Manual: what the last step was and
/// what the answer is about, from the guards (their files named by [`undo::names`]).
pub fn because(guards: &[Guard]) -> (String, String) {
    let file = guards.first().filter(|_| guards.len() == 1).and_then(|g| {
        let paths = paths_of(&g.open.tool);
        (!paths.is_empty() && g.open.class != Class::Command).then(|| undo::names(&paths))
    });
    let class = guards.first().map_or(Class::Command, |g| g.open.class);
    (
        words::because_of(file.as_deref(), class, guards.len()),
        words::about_of(file.as_deref(), guards.len()),
    )
}

// ---------------------------------------------------------------------------------------------
// The backstop Stop (slice 6, plan section 3.4).

/// What a step Claude started with no card is: its class, for the words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unasked {
    pub class: Class,
}

/// The guards a step started without asking is about, which the stop is for (not yet stopped for).
pub fn unasked_guards(c: &Conversation, tool: &str) -> Vec<String> {
    let Some(t) = c.thread.tool(tool) else {
        return Vec::new();
    };
    let mine = stop_keys(&c.folder, t, Class::of(t));
    guards(c)
        .into_iter()
        .filter(|g| {
            !c.stopped_guards.contains(&g.open.tool.id)
                && !stopped_turn(c, g.turn)
                && g.keys.iter().any(|k| mine.contains(k))
        })
        .map(|g| g.open.tool.id)
        .collect()
}

/// The keys a stop matches on: the normalised path or the exact command, never the file's name
/// alone (that fallback may ask once too often, which is fine for a card but not for a stop).
fn stop_keys(folder: &Path, t: &ToolCall, class: Class) -> Vec<String> {
    target_keys(folder, t, class)
        .into_iter()
        .filter(|k| k.starts_with("path\n") || k.starts_with("run\n"))
        .collect()
}

/// Whether tool call `tool` of the reply that runs now is a step Claude is asked about again
/// that it started without a card: it changes something, its target is one a guard is about
/// (the normalised path or the exact command, the file's name alone as the fallback), and the
/// reply holds no card for that step or for that target, answered or not. Read-only steps, other
/// targets and a reply that is not running are never it. `any_status`: a step that was
/// announced pending and has since moved on (ended) still counts; otherwise only one that
/// is pending or running.
pub fn unasked(c: &Conversation, tool: &str, any_status: bool) -> Option<Unasked> {
    let turn = c.thread.turns.last().filter(|t| t.end.is_none())?;
    let t = c.thread.tool(tool)?;
    if !any_status && !t.running() {
        return None;
    }
    // An update may come without what the card has.
    let class = Class::of(t);
    if !class.changes() {
        return None;
    }
    let mine = target_keys(&c.folder, t, class);
    if mine.is_empty() {
        return None;
    }
    // A card for this step, or for this target, in this reply: the card path decides.
    let card = turn.items.iter().any(|i| match i {
        Item::Approval { approval, .. } => {
            approval.tool.id == tool || {
                let k = Class::of(&approval.tool);
                k.changes()
                    && target_keys(&c.folder, &approval.tool, k)
                        .iter()
                        .any(|x| mine.contains(x))
            }
        }
        _ => false,
    });
    if card {
        return None;
    }
    (!unasked_guards(c, tool).is_empty()).then_some(Unasked { class })
}

/// The line under a reply Hideout stopped because step `t` was started without asking.
pub fn unasked_words(t: &ToolCall, c: &Conversation) -> String {
    let class = Class::of(t);
    let paths = paths_of(t);
    let what = match class {
        Class::Command => {
            let cmd = t
                .command()
                .map(|x| visible::cut(&visible::one_line(&x), 60))
                .unwrap_or_else(|| visible::cut(&t.shown_title(), 60));
            format!("running {cmd}")
        }
        Class::Move if !paths.is_empty() => format!("moving {}", undo::names(&paths[..1])),
        Class::Delete if !paths.is_empty() => format!("deleting {}", undo::names(&paths)),
        Class::File if !paths.is_empty() => format!("changing {}", undo::names(&paths)),
        Class::Move => "a move".to_string(),
        Class::Delete => "a delete".to_string(),
        _ => "a change".to_string(),
    };
    // A file the check found gone has no Show file, only Check again.
    let gone = class != Class::Delete
        && c.outcomes
            .get(&t.id)
            .is_some_and(|k| k.verdict == Verdict::Gone);
    words::unasked(&what, class, gone)
}

/// The step of turn `n` that Hideout stopped the reply for, when it did (slice 6).
pub fn stopped_by(c: &Conversation, n: usize) -> Option<&ToolCall> {
    let turn = c.thread.turns.get(n)?;
    if !matches!(turn.end.as_ref(), Some(TurnEnd::Stopped(r)) if r == INTERRUPTED) {
        return None;
    }
    let mut found: Option<&ToolCall> = None;
    for i in &turn.items {
        match i {
            Item::Tool(t) if c.unasked.contains(&t.id) => return Some(t),
            Item::Approval { approval, .. } if c.unasked.contains(&approval.tool.id) => {
                found.get_or_insert(&approval.tool);
            }
            _ => {}
        }
    }
    found
}

/// Whether turn `n` was stopped by the backstop.
pub fn stopped_turn(c: &Conversation, n: usize) -> bool {
    stopped_by(c, n).is_some()
}

/// Whether step `tool` is in a turn Hideout stopped by the backstop.
pub fn stopped_step(c: &Conversation, tool: &str) -> bool {
    c.thread.turns.iter().enumerate().any(|(n, t)| {
        stopped_turn(c, n)
            && t.items.iter().any(|i| match i {
                Item::Tool(x) => x.id == tool,
                Item::Approval { approval, .. } => approval.tool.id == tool,
                _ => false,
            })
    })
}

/// The words of a step in a reply Hideout stopped, which say "closed" of a close: they say
/// the stop instead.
pub fn stopped_words(s: &str) -> String {
    s.replace(
        "Hideout closed during your last reply.",
        "Hideout stopped your last reply.",
    )
    .replace("Hideout closed", "Hideout stopped this reply")
}

/// The same for the note to Claude, whose words are about "your" reply.
fn stopped_note(s: &str) -> String {
    s.replace(
        "Hideout closed during your last reply.",
        "Hideout stopped your last reply.",
    )
    .replace("Hideout closed", "Hideout stopped your reply")
    .replace("; when Hideout opened again it checked", "; it checked")
    .replace(" when Hideout opened again", "")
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
