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
    pub fn file_done(file: &str) -> String {
        format!(
            "Hideout closed while this change was running. It checked {file} afterwards: the \
             change is there."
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

    pub fn move_done(a: &str, b: &str) -> String {
        format!(
            "Hideout closed while this move was running. It checked afterwards: {a} is now {b}."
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

    pub fn delete_done(file: &str) -> String {
        format!(
            "Hideout closed while this was being deleted. It checked afterwards: {file} is gone."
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
    let mut checkable = open
        .iter()
        .filter(|o| matches!(o.class, Class::File | Class::Move | Class::Delete))
        .peekable();
    let settled =
        checkable.peek().is_some() && checkable.all(|o| c.outcomes.contains_key(&o.tool.id));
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
            w @ (Why::Big | Why::Folder | Why::Link | Why::Online | Why::Cant),
        ) => words::cant_check(what, &at, w),
        (Class::File, Verdict::Done, _) => words::file_done(&all),
        (Class::File, Verdict::NotDone, _) => words::file_not_done(&all),
        (Class::File, Verdict::Gone, _) => words::file_missing(&at),
        (Class::File, Verdict::Unreadable, w) => words::unreadable(&at, w),
        (Class::File, Verdict::Unknown, Why::Half) => words::file_half(&one(k.at), &one(k.also)),
        (Class::File, Verdict::Unknown, Why::Outside) => words::file_outside(&at, &project_of(c)),
        (Class::File, Verdict::Unknown, _) => words::file_unknown(&at),
        (Class::Move, Verdict::Done, _) => words::move_done(&one(0), &one(1)),
        (Class::Move, Verdict::NotDone, _) => words::move_not_done(&one(0)),
        (Class::Move, Verdict::Unknown, Why::Both) => words::move_both(&one(0), &one(1)),
        (Class::Move, Verdict::Unknown, Why::Neither) => words::move_neither(&one(0), &one(1)),
        (Class::Move, Verdict::Unknown, Why::NotMoved) => words::move_other(&one(1)),
        (Class::Delete, Verdict::Done, _) => words::delete_done(&all),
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
    let mut tone = if said.is_some() { "attention" } else { tone };
    if checking && pressed {
        line = Some(words::checking(&undo::names(&paths_of(&o.tool))));
        tone = "off";
    }
    let mut buttons = buttons;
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
const WHYS: [(Why, &str); 15] = [
    (Why::General, "general"),
    (Why::Outside, "outside"),
    (Why::NotRead, "not_read"),
    (Why::Big, "big"),
    (Why::Folder, "folder"),
    (Why::Link, "link"),
    (Why::Online, "online"),
    (Why::Cant, "cant"),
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
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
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

/// A file's place: on a drive of this PC, and when it is below the conversation's folder, no link
/// on the way and no way out of it (the Undo journal's rule). Outside the folder it must be on a
/// fixed drive with no link or junction above it. `None`: not read at all. The bool: it is
/// outside the folder.
fn place(spec: &Spec, raw: &str) -> Option<(PathBuf, bool)> {
    let folder = &spec.folder;
    let p = local_path(folder, raw)?;
    if undo::lower(&p).starts_with(&undo::lower(folder)) {
        undo::inside(folder, &p).ok()?;
        Some((p, false))
    } else {
        if !(spec.fixed)(&p) {
            return None;
        }
        match crate::pictures::no_links_above(&p) {
            Ok(()) | Err(crate::pictures::Refused::Missing) => {}
            Err(_) => return None,
        }
        Some((p, true))
    }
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
        .filter(|d| local_path(&spec.folder, &d.path).is_some_and(|x| undo::same_path(&x, p)))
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
    let Some((p, outside)) = place(spec, raw) else {
        return One::of(Verdict::Unknown, Why::NotRead);
    };
    let kept = spec.kept.iter().find(|k| undo::same_path(&k.path, &p));
    let unknown = || {
        One::of(
            Verdict::Unknown,
            if outside { Why::Outside } else { Why::General },
        )
    };
    match read_now(&p) {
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
    let Some((p, _)) = place(spec, raw) else {
        return One::of(Verdict::Unknown, Why::NotRead);
    };
    let kept = spec.kept.iter().find(|k| undo::same_path(&k.path, &p));
    match read_now(&p) {
        Now::Refused(why) => One::of(Verdict::Unreadable, why),
        Now::Absent => One {
            after: Some(undo::State::Absent),
            ..One::of(Verdict::Done, Why::General)
        },
        Now::NotRead(why) => match kept {
            Some(_) => One::of(Verdict::Unknown, why),
            None => One::of(Verdict::NotDone, Why::General),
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
    let (Some((a, _)), Some((b, _))) = (place(spec, a), place(spec, b)) else {
        return unknown(Why::NotRead);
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
            // A move into a folder: when the folder already has the name, nothing says it was
            // this move that put it there.
            if b.is_dir() && a.file_name().is_some_and(|n| b.join(n).exists()) {
                return unknown(Why::NotMoved);
            }
            // When a copy of the source was kept, the destination must be that file.
            let copy = spec.kept.iter().find(|k| undo::same_path(&k.path, &a));
            match copy.map(|k| &k.before) {
                Some(want @ undo::State::File { .. }) => match read_now(&b) {
                    Now::Bytes(x) if &undo::State::of(Some(&x)) == want => {
                        Checked::new(Verdict::Done, Why::General, 0)
                    }
                    Now::Refused(w) => Checked::new(Verdict::Unreadable, w, 1),
                    Now::NotRead(w) if w != Why::Folder => Checked::new(Verdict::Unknown, w, 1),
                    _ => unknown(Why::NotMoved),
                },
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
