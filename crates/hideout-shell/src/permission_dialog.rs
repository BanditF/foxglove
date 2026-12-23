// SPDX-License-Identifier: MIT
//! The module permission dialog's words and rules (#1178, `docs/hideout-permission-dialog-ux.md`):
//! what the dialog, the header lines and the Permissions section say and do. Pure and
//! window-free, so the wording, the counts and the defaults are tested without a window; the
//! drawing is `permission_dialog_ui.rs`. The shell has no registry: the hub fills these from
//! `Registry::permission_view`.
//!
//! Sentence case. The window never says "permission string", "provide", "method", "router",
//! "hash" or an id, except the selectable path and the list code.

use hideout_contract::capability::{has_switch, Capability};
use hideout_contract::permission::{OneRun, Permission};
use hideout_supervisor::contain::{Held, Open};
use std::borrow::Cow;

pub const ALLOW_NONE: &str = "Allow none";
/// The button of an app that asks for nothing (there is nothing to count).
pub const ALLOW: &str = "Allow";
pub const ALLOW_AND_START: &str = "Allow and start";
pub const SOURCE_UNSIGNED: &str = "Not signed";
pub const SHOW: &str = "Show";
pub const HIDE: &str = "Hide";
pub const NOT_NOW: &str = "Not now";
pub const ALL_PREFIX: &str = "All";
pub const UNDERSTAND: &str = "I understand";
pub const REVIEW: &str = "Review\u{2026}";
pub const OK: &str = "OK";
pub const TURN_OFF: &str = "Turn off";
pub const TURN_ALL_OFF: &str = "Turn all off";
pub const CHANGE: &str = "Change\u{2026}";
pub const WAITS: &str = "Waits for your OK";
pub const LIST_CHANGED: [&str; 2] = [
    "The list changed while it was open. Nothing was allowed.",
    "Check the new list below, then choose again.",
];
pub const BUSY: &str = "Hideout is busy. Try again in a moment.";
pub const NOT_SAVED: &str = "Hideout couldn't save your choice. Nothing changed. Try again.";
pub const SECTION_LABEL: &str = "Permissions";
/// The word of an item Hideout serves nothing for, and the heading of the dialog's group of
/// them (#1534): there is no box and no Turn off where nothing is switched.
pub const NO_SWITCH: &str = "No switch";
/// Under the heading of the dialog's group.
pub const NO_SWITCH_LINE: &str = "Hideout has nothing to turn on or off here.";
/// Under a row with no switch that has no not limited or not checked line.
pub const NO_SWITCH_ROW: &str = "Hideout doesn't do anything with this.";

/// "Keep my OK for new builds" (gap 3: an Allow stays with the app in its place). Plain words:
/// "app", never "program", "hash", "grant", "follow" or an id. Every line is at most 64 bytes.
pub const KEEP_LABEL: &str = "Keep my OK for new builds";

/// Why an Allow does not carry to new builds of an app (the dialog's lines 2 and 3 and the
/// Permissions row's helper).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeepCause {
    /// Not this PC's own drive.
    Drive,
    /// A cloud service keeps the folder in step.
    Synced,
    /// Hideout could not read whether the folder syncs.
    SyncUnknown,
    /// Other accounts can change the app's file or folder.
    OpenToOthers,
}

impl KeepCause {
    /// The reason, in the words of the dialog's line 2.
    pub fn why(self) -> &'static str {
        match self {
            KeepCause::Drive => "New builds ask again: this folder isn't on this PC's own drive.",
            KeepCause::Synced => "New builds ask again: this folder syncs with the cloud.",
            KeepCause::SyncUnknown => "New builds ask again: Hideout couldn't check this folder.",
            KeepCause::OpenToOthers => {
                "New builds ask again: other accounts can change this folder."
            }
        }
    }

    /// What to do next, the dialog's line 3.
    pub fn next(self) -> &'static str {
        match self {
            KeepCause::Drive => "To skip that, move the app to a folder on this PC.",
            KeepCause::Synced => "To skip that, move the app to a folder that stays on this PC.",
            KeepCause::SyncUnknown => "To skip that, press Allow again later.",
            KeepCause::OpenToOthers => {
                "To skip that, move the app to a folder only you can change."
            }
        }
    }
}

/// Why an app's Allow that was kept went void: the first line of the re-ask names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoidCause {
    /// The file is elsewhere, renamed or gone.
    Moved,
    /// The app starts with other arguments.
    Arguments,
    /// Same place and arguments, but the folder no longer qualifies (or the file changed
    /// where nothing keeps it).
    Folder,
}

/// The reason line of the Allow dialog, and the header body, for an app whose file changed under
/// "Keep my OK" (#1465): the app keeps running with what carried over.
pub const KEPT_CHANGED_BODY: &str = "Its app file changed. Sensitive items and the keyboard need \
     your OK again. It runs without them until then.";
/// Binding line 2 of an Allow that carries to new builds, for an app with a list.
pub const KEEP_BINDING_2: &str = "New builds here keep all of it, Sensitive and keyboard too.";
/// [`KEEP_BINDING_2`] for an app that asks for nothing.
pub const KEEP_BINDING_2_NOTHING: &str = "New builds here keep your OK.";
/// Binding line 3 of an Allow that carries to new builds.
pub const KEEP_BINDING_3: &str = "If it moves or asks for more, Hideout asks again.";
/// [`KEEP_BINDING_3`] for an app that asks for nothing.
pub const KEEP_BINDING_3_NOTHING: &str = "If it moves or asks for something, Hideout asks again.";
pub const KEEP_CONFIRM_TITLE: &str = "Keep your OK for new builds?";
pub const KEEP_CONFIRM_OK: &str = "Keep my OK";
pub const CANCEL: &str = "Cancel";
pub const TURN_ON_KEEP: &str = "Turn on\u{2026}";
/// The spoken names of the row's buttons (no ellipsis when spoken).
pub const KEEP_TURN_ON_SAID: &str = "Turn on keep my OK for new builds, opens a confirm";
pub const KEEP_TURN_OFF_SAID: &str = "Turn off keep my OK for new builds";
/// Shown when the choice could not be saved.
pub const KEEP_NOT_SAVED: &str = "Hideout couldn't save your choice. Nothing changed. Try again.";
/// How many arguments show before "Show all N" (#1452).
pub const ARGS_SHOWN: usize = 4;
/// How many lines the opened argument list shows before it scrolls.
pub const ARGS_OPEN_LINES: usize = 8;
/// An argument longer than this is cut in the middle while the list is closed: its start, how
/// many characters are left out, its end. The open list shows it whole.
pub const ARG_MAX: usize = 80;
const ARG_HEAD: usize = 30;
/// What stands for an argument that is nothing but characters that are not drawn.
pub const ARG_UNSEEN: &str = "characters that can't be shown";
/// The link that opens the list when all arguments are listed and one is cut.
pub const SHOW_ALL: &str = "Show whole arguments";
/// Shown when an argument holds characters that are not drawn (or quote marks, drawn as `'`).
pub const ARGS_NOTE: &str = "Some characters can't be shown.";
pub const SHOW_FEWER: &str = "Show fewer";
/// How many of the newest history lines show before "and N earlier".
pub const HISTORY_SHOWN: usize = 3;

/// The last part of a path (`C:\Apps\Foxglove\foxglove.exe` gives `foxglove.exe`).
pub fn file_of(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or("").to_string()
}

/// "Show all 6 arguments": the link that opens the whole argument list.
pub fn show_all(n: usize) -> String {
    format!("Show all {n} arguments")
}

/// One argument as it is shown, whole: cleaned ([`hideout_contract::module::shown_argument`]:
/// nothing in it can end its quotes, break its line or turn its direction), and whether
/// cleaning changed it. Never cut: this is what is spoken, what the control pipe lists and what
/// the opened list draws.
pub fn shown_arg(raw: &str) -> (String, bool) {
    hideout_contract::module::shown_argument(raw)
}

/// A cleaned argument cut for the closed list, `None` when it fits ([`ARG_MAX`]): its start,
/// "…(123 more characters)…" with the number that is left out, and its end, so the end
/// stays visible and the reader sees how much is not.
fn cut_arg(clean: &str) -> Option<String> {
    let n = clean.chars().count();
    if n <= ARG_MAX {
        return None;
    }
    let mark = |left_out: usize| format!("\u{2026}({left_out} more characters)\u{2026}");
    // Room for the mark with its longest number, so the line never passes `ARG_MAX`.
    let tail = ARG_MAX.saturating_sub(ARG_HEAD + mark(n - ARG_HEAD).chars().count());
    let start: String = clean.chars().take(ARG_HEAD).collect();
    let end: String = clean.chars().skip(n - tail).collect();
    Some(format!("{start}{}{end}", mark(n - ARG_HEAD - tail)))
}

/// Whether the closed list cuts this argument (the list can then be opened to see it whole).
pub fn arg_is_cut(raw: &str) -> bool {
    shown_arg(raw).0.chars().count() > ARG_MAX
}

/// "Runs with 2 arguments:", the heading over the arguments; `None` for none.
pub fn args_heading(n: usize) -> Option<String> {
    match n {
        0 => None,
        1 => Some("Runs with 1 argument:".into()),
        n => Some(format!("Runs with {n} arguments:")),
    }
}

/// One argument as its line, whole: in quotes, an empty one marked so that it is seen, and one
/// that is nothing but characters that are not drawn marked as that (it is not empty).
pub fn arg_line(raw: &str) -> String {
    match shown_arg(raw).0 {
        s if s.is_empty() && raw.is_empty() => "\u{201c}\u{201d} (empty)".to_string(),
        s if s.is_empty() => format!("\u{201c}\u{201d} ({ARG_UNSEEN})"),
        s => format!("\u{201c}{s}\u{201d}"),
    }
}

/// [`arg_line`] for the closed list: a long argument cut in the middle ([`ARG_MAX`]).
pub fn arg_line_cut(raw: &str) -> String {
    match cut_arg(&shown_arg(raw).0) {
        Some(cut) => format!("\u{201c}{cut}\u{201d}"),
        None => arg_line(raw),
    }
}

/// A program's file name inside a sentence: cleaned like an argument and cut to 40 characters.
pub fn shown_file(path: &str) -> String {
    let (clean, _) = hideout_contract::module::shown_argument(&file_of(path));
    hideout_contract::module::cut_middle(&clean, 40, 20)
}

/// What the control pipe answers when an Allow was stored for one run only (#1452): the same
/// facts as the dialog's lines.
pub fn one_run_reply(path: &str) -> String {
    format!(
        "allowed for this run only; {} runs whatever it is given, so Hideout asks again at the \
         next start",
        shown_file(path)
    )
}

/// The row's helper while the Allow carries to new builds.
pub fn keep_helper(file: &str) -> String {
    format!("New builds of {file} here keep all of it, keyboard too.")
}

/// The row's helper for an older folder choice (it keeps all but Sensitive and keyboard).
pub fn keep_helper_folder(file: &str) -> String {
    format!("New builds of {file} keep all but Sensitive and keyboard.")
}

/// The row's helper while keeping is off.
pub fn keep_helper_off(name: &str) -> String {
    format!("New builds of {name} ask for your OK again.")
}

/// First line of the confirm of Turn on….
pub fn keep_confirm_line(file: &str) -> String {
    format!("New builds saved here as {file} get all you allowed.")
}

/// Second line of the confirm of Turn on….
pub const KEEP_CONFIRM_CARE: &str = "Only do this for a folder where only you put apps.";

/// Under an item of the dialog that the app can do on its own, whatever is chosen (#1529).
pub const NOT_LIMITED_ITEM: &str = "Not limited: the app can do this even if you don't allow it.";
/// [`NOT_LIMITED_ITEM`] at the end of the item's accessible name.
pub const NOT_LIMITED_ITEM_SAID: &str =
    ", not limited: the app can do this even if you don't allow it";
/// The line under a network item that has no box (#2062): the app runs as an ordinary program,
/// Hideout doesn't limit what such a program does on its own, and Allow also lets it connect
/// through Hideout. The one place the words live.
pub const NETWORK_INFO: &str = "Uses the network. Hideout doesn't limit a program's own network use. Allow also lets it connect here through Hideout; you can turn that off later in Apps.";

/// The last line under a list that holds such an item (#2062): Allow records it as allowed, and
/// it has a switch in Apps afterwards. The one place the words live.
pub fn turn_these_off(name: &str) -> String {
    format!("You can turn these off any time in Apps, {name}.")
}

/// Under a device item of a contained app that has, or asks for, any device.
pub const DEVICES_ITEM: &str =
    "Not limited while any device permission is allowed: Windows treats them as one.";
pub const DEVICES_ITEM_SAID: &str =
    ", not limited while any device permission is allowed: Windows treats them as one";

/// Under an item the app can do on its own, when whether that is limited couldn't be checked
/// (#1534).
pub const UNCHECKED_ITEM: &str =
    "Couldn't check if the app can do this even if you don't allow it.";
/// [`UNCHECKED_ITEM`] at the end of the item's accessible name.
pub const UNCHECKED_ITEM_SAID: &str =
    ", couldn't check if the app can do this even if you don't allow it";

/// The line under an item of the dialog whose switch isn't said to limit it.
pub fn item_mark(why: Open) -> &'static str {
    match why {
        Open::Own => NOT_LIMITED_ITEM,
        Open::Devices => DEVICES_ITEM,
        Open::Unchecked | Open::Earlier => UNCHECKED_ITEM,
    }
}

/// [`item_mark`] at the end of the item's accessible name.
pub fn item_mark_said(why: Open) -> &'static str {
    match why {
        Open::Own => NOT_LIMITED_ITEM_SAID,
        Open::Devices => DEVICES_ITEM_SAID,
        Open::Unchecked | Open::Earlier => UNCHECKED_ITEM_SAID,
    }
}

/// Under a row of the Access page or a Permissions section that the app can do on its own.
pub fn row_not_limited(name: &str) -> String {
    format!("Not limited: {name} can do this on its own.")
}

/// Under a row of an app that couldn't be checked (#1534).
pub const ROW_UNCHECKED: &str =
    "Couldn't check if this is limited. Restart your PC so Hideout can check again.";

/// Under a row of an app with an earlier copy that may still run (#1534).
pub fn row_unchecked_earlier(name: &str) -> String {
    format!("Couldn't check if this is limited. Restart your PC to end an earlier copy of {name}.")
}

/// The line under such a row, for each reason.
pub fn row_mark(why: Open, name: &str) -> String {
    match why {
        Open::Own => row_not_limited(name),
        Open::Devices => item_mark(why).to_string(),
        Open::Unchecked => ROW_UNCHECKED.to_string(),
        Open::Earlier => row_unchecked_earlier(name),
    }
}

/// A network permission, any of them.
fn is_network(raw: &str) -> bool {
    raw == "net" || raw.starts_with("net.")
}

/// The polite note after Turn off.
pub fn keep_off_note(name: Option<&str>) -> String {
    let name = name.unwrap_or("this app");
    format!("Off. A new build of {name} will need your OK again.")
}

/// The muted text instead of a button when Turn on is not offered yet.
pub fn keep_allow_first(name: &str) -> String {
    format!("Allow {name} first.")
}

/// The muted text instead of Turn on for an app that was allowed outside the window.
pub fn keep_press_change() -> &'static str {
    "Press Change… and Allow to keep your OK for new builds."
}

/// Shown on the app's entry when its list changed while the confirm was open (the confirm has
/// closed by then).
pub fn keep_changed_open(name: &str) -> String {
    format!("{name} changed while you were choosing. Look at its list again, then choose.")
}

/// "New build on 17 Nov 2026, 20:40. Your OK stayed, except Sensitive and keyboard." and, when the
/// new build asks for more, "...; 2 things wait for it." `when` is the local time as
/// words ("17 Nov 2026, 20:40").
pub fn keep_history(when: &str, grew: usize) -> String {
    let mut line = format!("New build on {when}. Your OK stayed, except Sensitive and keyboard");
    if grew > 0 {
        line.push_str(&format!(
            "; {grew} thing{} wait{} for it",
            if grew == 1 { "" } else { "s" },
            if grew == 1 { "s" } else { "" }
        ));
    }
    line.push('.');
    line
}

/// The line after a kept binding went void: the app moved (or is gone), starts with other
/// arguments, or its folder changed.
pub fn keep_void_line(cause: VoidCause, when: &str) -> String {
    match cause {
        VoidCause::Moved => format!("Moved or removed on {when}. Keeping is now off."),
        VoidCause::Arguments => format!("Arguments changed on {when}. Keeping is now off."),
        VoidCause::Folder => format!("Folder changed on {when}. Keeping is now off."),
    }
}

/// "and 4 earlier", over the history when more than [`HISTORY_SHOWN`] lines exist.
pub fn earlier_label(n: usize) -> String {
    format!("and {n} earlier")
}

/// Whether the Allow will carry to new builds, or why not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeepOffer {
    Offered,
    Refused(KeepCause),
}

/// What the dialog says about new builds (None on `PermDialog` for an app with no app path):
/// whether the Allow carries to them, and why an earlier kept Allow ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keep {
    pub offer: KeepOffer,
    pub void: Option<VoidCause>,
}

impl Keep {
    /// The Allow will carry to new builds.
    pub fn offered() -> Keep {
        Keep {
            offer: KeepOffer::Offered,
            void: None,
        }
    }

    /// The Allow will not carry, for `why`.
    pub fn refused(why: KeepCause) -> Keep {
        Keep {
            offer: KeepOffer::Refused(why),
            void: None,
        }
    }

    pub fn is_refused(&self) -> bool {
        matches!(self.offer, KeepOffer::Refused(_))
    }
}

/// The small confirm of the Modules page's Turn on…: what it names and the list code it takes
/// when it opens (the code covers the app's file, so a build that lands meanwhile fails it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeepConfirm {
    pub id: String,
    pub name: String,
    pub file: String,
    pub folder: String,
    pub code: String,
    /// An inline failure under the buttons.
    pub error: Option<String>,
}

impl KeepConfirm {
    /// Line 1 of the body.
    pub fn line(&self) -> String {
        keep_confirm_line(&self.file)
    }

    /// The dialog's description: line 1, the care line, then the folder.
    pub fn said(&self) -> String {
        format!("{} {KEEP_CONFIRM_CARE} {}", self.line(), self.folder)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeepAnswer {
    Keep,
    Cancel,
}

/// How the Modules page's row stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeepState {
    /// On: the Allow carries to new builds.
    On,
    /// On from an older folder choice (keeps all but Sensitive and keyboard).
    OnFolder,
    /// On, but the folder syncs, can't be read or other accounts can change it: nothing
    /// carries. The reason replaces the helper; Turn off stays so it can be ended here.
    OnHeld(KeepCause),
    /// Off, with Turn on… offered.
    Off,
    /// Off, no button: "Allow {name} first." or the cause and what to do.
    Unavailable(String),
    /// Off, no button: why, and what to do.
    Blocked(KeepCause),
}

/// The Permissions section's row for the choice: label, state word, one button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeepRow {
    pub state: KeepState,
    pub name: String,
    pub file: String,
    pub folder: String,
}

impl KeepRow {
    pub fn word(&self) -> &'static str {
        match self.state {
            KeepState::On | KeepState::OnFolder | KeepState::OnHeld(_) => "On",
            _ => "Off",
        }
    }

    /// The button's text, where one is offered.
    pub fn button(&self) -> Option<&'static str> {
        match self.state {
            KeepState::On | KeepState::OnFolder | KeepState::OnHeld(_) => Some(TURN_OFF),
            KeepState::Off => Some(TURN_ON_KEEP),
            KeepState::Unavailable(_) | KeepState::Blocked(_) => None,
        }
    }

    pub fn button_said(&self) -> Option<&'static str> {
        match self.state {
            KeepState::On | KeepState::OnFolder | KeepState::OnHeld(_) => Some(KEEP_TURN_OFF_SAID),
            KeepState::Off => Some(KEEP_TURN_ON_SAID),
            KeepState::Unavailable(_) | KeepState::Blocked(_) => None,
        }
    }

    /// The muted lines under the label (one, or the cause and what to do).
    pub fn helper_lines(&self) -> Vec<String> {
        match &self.state {
            KeepState::On => vec![keep_helper(&self.file)],
            KeepState::OnFolder => vec![keep_helper_folder(&self.file)],
            KeepState::OnHeld(c) => vec![c.why().into()],
            KeepState::Off => vec![keep_helper_off(&self.name)],
            KeepState::Unavailable(r) => vec![r.clone()],
            KeepState::Blocked(c) => vec![c.why().into(), c.next().into()],
        }
    }

    /// The row's accessible name.
    pub fn said(&self) -> String {
        let line = match &self.state {
            KeepState::OnHeld(c) => format!(", {}", c.why()),
            _ => String::new(),
        };
        format!(
            "{KEEP_LABEL}, {}, {}{line}",
            self.word().to_lowercase(),
            self.folder
        )
    }
}

/// Under the Apps page line for a command's request.
pub const QUEUED_BODY: &str =
    "Nothing is allowed yet. Review shows its whole list, checked as usual. You choose what to allow.";
/// [`QUEUED_BODY`] for a list with nothing to choose (#1534).
pub const QUEUED_NO_SWITCH_BODY: &str =
    "Nothing is allowed yet. Review shows its whole list. There is nothing to turn on or off.";

/// The body of the update header when every new item has no switch (#1534): `n` new items,
/// `first` the line of the first.
pub fn update_no_switch_body(n: usize, first: &str) -> String {
    if n == 1 {
        format!(
            "Its update asks for one new thing: “{first}”. Hideout has nothing to turn on or \
             off for it."
        )
    } else {
        format!(
            "Its update asks for {n} new things, like “{first}”. Hideout has nothing to turn on \
             or off for them."
        )
    }
}
/// The mark on an item checked from the user's earlier answer.
pub const BEFORE_MARK: &str = "Allowed before";
/// The small label on a row the installed version no longer lists (#2031). Words, not colour.
pub const EARLIER_MARK: &str = "From an earlier version";
/// The mark on an unchecked item a command asked to allow.
pub const ASKED_MARK: &str = "Asked by a command";
/// Under the reason lines when a command asked for something that is not checked.
pub const ASKED_LINES: [&str; 2] = [
    "A command asked for the items marked \"Asked by a command\". Hideout did not check them.",
    "Check one only if you want it. Nothing is allowed until you press Allow.",
];
/// Under the reason lines when something is checked from before.
pub const BEFORE_LINES: [&str; 2] = [
    "Items marked \"Allowed before\" are checked from your last answer.",
    "You can uncheck any. Nothing is allowed until you press Allow.",
];

/// The groups, in the dialog's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Sensitive,
    MakeChanges,
    AnswerQuestions,
    ShareStatus,
    CantBeAllowed,
}

impl Group {
    pub fn heading(self) -> &'static str {
        match self {
            Group::Sensitive => "Sensitive",
            Group::MakeChanges => "Make changes when an app asks",
            Group::AnswerQuestions => "Answer questions from apps",
            Group::ShareStatus => "Share its status",
            Group::CantBeAllowed => "Can't be allowed",
        }
    }

    pub const ALL: [Group; 5] = [
        Group::Sensitive,
        Group::MakeChanges,
        Group::AnswerQuestions,
        Group::ShareStatus,
        Group::CantBeAllowed,
    ];
}

/// What a live stream carries (contract §6.2): the registry's class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelClass {
    Normal,
    Sensitive,
    Keys,
    Unknown,
}

/// What a `channel.open` item says about its stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stream {
    pub class: ChannelClass,
    /// The registry's finished line, shown under the item.
    pub carries: String,
    /// The app the stream comes from, as the lines name it.
    pub from: String,
}

/// `first` (a stream's line) over `mark` (the row's own), whichever there are.
pub(crate) fn lines_under(stream: Option<&Stream>, mark: Option<String>) -> Option<String> {
    match (stream, mark) {
        (Some(s), Some(m)) => Some(format!("{}\n{m}", s.carries)),
        (Some(s), None) => Some(s.carries.clone()),
        (None, mark) => mark,
    }
}

/// The reason the registry gives an item another app already answers
/// (`hideout_registry::permission::REASON_OVERLAP`): its first words.
const OVERLAP_START: &str = "Another app already answers";

/// A refused item that another app already answers; any other refusal is a "never".
fn is_overlap(i: &ListItem) -> bool {
    i.reason
        .as_deref()
        .is_some_and(|r| r.starts_with(OVERLAP_START))
}

/// One line of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListItem {
    /// The canonical permission string (what is sent back on Allow; never drawn).
    pub raw: String,
    pub line: String,
    pub group: Group,
    /// Can be allowed (a checkbox); false: plain text with its reason.
    pub allowable: bool,
    pub sensitive: bool,
    pub reason: Option<String>,
    pub checked: bool,
    /// The "I understand" under a sensitive item.
    pub confirmed: bool,
    /// Not in the list the user saw before it changed (marked "New").
    pub new: bool,
    /// Checked from the user's earlier answer for this same app file (display only; nothing is
    /// allowed until Allow). Never set for a sensitive item.
    pub before: bool,
    /// A command asked to allow this item and the dialog opened with it unchecked (display
    /// only: the command never checks anything). Set when the dialog opens and kept while the
    /// user checks or unchecks it; never set for an item that can't be allowed.
    pub asked: bool,
    /// Off from an earlier version: the installed one no longer asks for it (#1570).
    pub kept: bool,
    /// For a live stream: what it carries.
    pub stream: Option<Stream>,
    /// A network item shown as information, with no box (#2062): the app runs as an ordinary
    /// program and nothing was ever answered for the item ([`Held::network_info`], decided when
    /// the dialog is built). Allow records it as allowed. Never set for an item with a saved
    /// decline, allow or earlier choice: that keeps its box.
    pub info: bool,
}

impl ListItem {
    /// Has a box: it can be allowed and there is something to turn on or off.
    pub fn switchable(&self) -> bool {
        self.allowable && has_switch(&self.raw) && !self.info
    }

    /// Listed with no box (#1534): it could be allowed, and Hideout serves nothing for it. A
    /// network item that is information (#2062) is listed here too.
    pub fn no_switch(&self) -> bool {
        self.allowable && (!has_switch(&self.raw) || self.info)
    }

    /// Counts toward Allow: it has a box, is checked, and for a sensitive item also confirmed.
    pub fn counts(&self) -> bool {
        self.switchable() && self.checked && (!self.sensitive || self.confirmed)
    }

    /// The sub-line under an item, where one helps.
    pub fn sub_line(&self) -> Option<&'static str> {
        (self.raw == "facts.write:keyboard.*").then_some("which keyboard, battery, layer, lights")
    }

    /// The sub-line the dialog draws: [`item_mark`] for an item its switch doesn't limit,
    /// else [`Self::sub_line`]. A live stream's carries line comes first. `held`:
    /// [`PermDialog::held`].
    pub fn sub_line_with(&self, held: Held) -> Option<Cow<'_, str>> {
        let mark = if self.info {
            Some(NETWORK_INFO)
        } else {
            held.open(&self.raw)
                .map(item_mark)
                .or_else(|| self.sub_line())
        };
        match (&self.stream, mark) {
            (Some(s), None) => Some(Cow::Borrowed(s.carries.as_str())),
            (None, mark) => mark.map(Cow::Borrowed),
            (stream, mark) => {
                lines_under(stream.as_ref(), mark.map(str::to_string)).map(Cow::Owned)
            }
        }
    }

    /// [`Self::said`], ending with the not limited line where the item is drawn with it.
    pub fn said_with(&self, held: Held) -> String {
        let mut s = self.said();
        if let Some(why) = held.open(&self.raw) {
            s.push_str(item_mark_said(why));
        }
        s
    }

    /// "<plain line>. This lets <name> <risk sentence>." under a sensitive item.
    pub fn confirm_line(&self, name: &str) -> String {
        format!(
            "{}. {}",
            self.line.trim_end_matches('.'),
            self.risk_line(name)
        )
    }

    /// "This lets <name> <risk>.": what the item lets the app do, in plain words.
    pub fn risk_line(&self, name: &str) -> String {
        match self.stream.as_ref().map(|s| (s.class, &s.from)) {
            Some((ChannelClass::Sensitive, _)) => {
                return format!("This lets {name} receive everything this stream carries.");
            }
            Some((ChannelClass::Keys, _)) => {
                return format!("This lets {name} see every key you press.");
            }
            Some((ChannelClass::Unknown, from)) => {
                return format!("This lets {name} receive whatever {from} sends on it.");
            }
            Some((ChannelClass::Normal, _)) | None => {}
        }
        let risk = match self.raw.as_str() {
            r if r.starts_with("provide:gpu.") => {
                "see every AI request from every app, \
             including what you type, and answer them"
            }
            "key.events" => "see every key you press",
            "hid.raw" => "talk to your devices directly",
            r if r.starts_with("device.hid:") => "talk to your devices directly",
            r if r == "net" || r.starts_with("net.") => "use the network",
            r if r.starts_with("ai.ask:") => "send questions to an AI service",
            r if r.starts_with("secrets.ref:") => "use a secret you stored",
            _ => "do something Hideout can't describe in a line",
        };
        format!("This lets {name} {risk}.")
    }

    /// In the group form the risk sentence stays on screen under every item the group note
    /// does not already say: devices and the network are in the note, anything else (every key
    /// press, AI requests, a stored secret, the GPU manager) is not. `None` for the former.
    pub fn group_risk_line(&self, name: &str) -> Option<String> {
        let in_note = self.raw.starts_with("device.hid:")
            || self.raw == "hid.raw"
            || self.raw == "net"
            || self.raw.starts_with("net.");
        (self.sensitive && !in_note).then(|| self.risk_line(name))
    }

    /// The accessible name: group verb, line, risk word and state ("..., checked").
    pub fn said(&self) -> String {
        let mut s = format!("{}: {}", self.group.heading(), self.line);
        if let Some(stream) = &self.stream {
            s.push_str(&format!(". {}", stream.carries.trim_end_matches('.')));
        }
        if self.sensitive {
            s.push_str(", sensitive");
        }
        if self.new {
            s.push_str(", new");
        }
        if self.before {
            s.push_str(", allowed before");
        }
        if self.kept {
            s.push_str(", ");
            s.push_str(&EARLIER_MARK.to_lowercase());
        }
        if self.asked {
            s.push_str(", ");
            s.push_str(&ASKED_MARK.to_lowercase());
        }
        s.push_str(if self.checked {
            ", checked"
        } else {
            ", not checked"
        });
        s
    }
}

/// Why the dialog opened with a line on top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// "The list changed while it was open."
    ListChanged,
    /// The program is new or was moved since the allow.
    Void,
    /// A kept grant whose signed update asks for more (#1238): only the new items are marked.
    More,
    /// The app file changed under "Keep my OK" (#1465): Sensitive items and the keyboard wait
    /// for the OK again, shown as allowed before.
    Kept,
}

/// The keyboard section (Foxglove only): off by default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyboardChoice {
    pub on: bool,
    pub expanded: bool,
}

/// How far the dialog's choices reach (#1529): decides what the dialog may promise. It changes
/// nothing Allow records. The default claims nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reach {
    /// How the app runs, from the setting and what it is allowed now.
    pub held: Held,
    /// A network permission, asking an AI service or making pictures is already allowed.
    pub online: bool,
}

/// The dialog's state while it is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermDialog {
    pub id: String,
    pub name: String,
    /// The list code the dialog shows and sends back (16 hex digits).
    pub code: String,
    /// The program's canonical path (adopted modules); empty otherwise.
    pub path: String,
    /// The arguments the program is run with, as the manifest gives them (untrusted text: drawn
    /// only through [`shown_arg`]). Shown under the path; the list code covers them.
    pub args: Vec<String>,
    /// The program runs whatever it is given (a script runner, a part of Windows): Allow is
    /// for this run only and "Keep my OK" is not offered (#1452).
    pub one_run: Option<OneRun>,
    pub items: Vec<ListItem>,
    pub reason: Option<Reason>,
    pub keyboard: Option<KeyboardChoice>,
    /// "Keep my OK after updates in this folder"; `None` for a module with no app path.
    pub keep: Option<Keep>,
    /// After a changed list: the lines of items the old list asked for and this one doesn't.
    pub removed: Vec<String>,
    /// The app is at the very path the grant was bound to (so its file changed, not moved).
    pub same_place: bool,
    /// How the dialog is presented (first-run slice FR2); no effect on what Allow records.
    pub view: View,
    /// What the choices limit (#1529).
    pub reach: Reach,
    /// An inline failure under the buttons (busy, not saved).
    pub error: Option<String>,
}

/// Presentation only: nothing here changes what is allowed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// Allow also starts the app (the label says so).
    pub starts: bool,
    /// The everyday items are listed (they start collapsed, still ticked).
    pub everyday_open: bool,
    /// Every argument is listed (a list of more than [`ARGS_SHOWN`] starts with the first few).
    pub args_open: bool,
    /// One "I understand" for the whole sensitive group (first run): `None` when it is not
    /// offered (each sensitive item then has its own), else whether it is ticked. Ticking it
    /// ticks and confirms every sensitive item; each item can still be unticked by itself.
    pub group_ack: Option<bool>,
    /// The app is open on its own right now and Allow closes that copy first (FR5): the dialog
    /// says so in one line. Presentation only; the hand-over is the page's, after the Allow.
    pub handover: bool,
    /// Safe mode holds the app and its own copy is open (#1517): the dialog says that copy is
    /// left alone. Set only without [`View::starts`] and [`View::handover`].
    pub held_copy_open: bool,
    /// Read with [`View::handover`]: this Hideout runs as administrator and the open copy is
    /// known not to, so the line says Hideout can't close it. Words only: Allow does the same.
    pub cannot_close: bool,
}

/// What Allow sends back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allowed {
    pub code: String,
    pub chosen: Vec<String>,
    pub declined: Vec<String>,
    pub keyboard: bool,
    /// Keep the OK for a new build in this folder: offered, checked and understood.
    pub keep: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PermAnswer {
    Allow(Allowed),
    NotNow,
}

/// The tri-state of the All box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum All {
    All,
    Some,
    None,
}

impl PermDialog {
    pub fn title(&self) -> String {
        if self.reason == Some(Reason::More) {
            return format!("Let {} do more?", self.name);
        }
        if self.reason == Some(Reason::Kept) {
            return format!("{} changed since you allowed it", self.name);
        }
        format!("Let {} run in Hideout?", self.name)
    }

    /// "<name> asks for these <N> things. Each app that uses them still needs its own
    /// permission." One item reads "asks for 1 thing"; none, "<name> doesn't ask for
    /// anything." `N` is what the installed version lists; items off from an earlier one that
    /// can still be allowed are counted apart (#1570). "Nothing leaves this PC." follows only
    /// while [`Self::stays_local`].
    pub fn intro(&self) -> String {
        let n = self.items.iter().filter(|i| !i.kept).count();
        let earlier = self.allowable().filter(|i| i.kept).count();
        // Items from an earlier version that can't be allowed any more (#2031), counted apart:
        // the ones Hideout never allows, and the ones another app already answers.
        let kept_with = |overlap: bool| {
            self.items
                .iter()
                .filter(|i| i.kept && !i.allowable && is_overlap(i) == overlap)
                .count()
        };
        let earlier_never = kept_with(false);
        let earlier_overlap = kept_with(true);
        let mut s = match n {
            0 if earlier_never + earlier_overlap > 0 => {
                format!("This version of {} doesn't ask for anything.", self.name)
            }
            0 => format!("{} doesn't ask for anything.", self.name),
            1 => format!("{} asks for 1 thing.", self.name),
            _ => format!("{} asks for these {n} things.", self.name),
        };
        if n + earlier > 0 {
            let never = n - self.allowable().filter(|i| !i.kept).count();
            if never > 0 {
                s.push_str(&format!(" {never} can't be allowed."));
            }
            match (n, earlier) {
                (_, 0) => {}
                (0, 1) => {
                    s.push_str(" 1 thing from an earlier version is off; you can still allow it.")
                }
                (0, k) => s.push_str(&format!(
                    " {k} things from an earlier version are off; you can still allow them."
                )),
                (_, 1) => {
                    s.push_str(" 1 more is off from an earlier version; you can still allow it.")
                }
                (_, k) => s.push_str(&format!(
                    " {k} more are off from an earlier version; you can still allow them."
                )),
            }
        }
        if n + earlier > 0 {
            let used = n + earlier;
            s.push_str(if used == 1 {
                " Each app that uses it still needs its own permission."
            } else {
                " Each app that uses them still needs its own permission."
            });
        }
        let counted = |k: usize| match (n + earlier > 0, k) {
            (true, 1) => "1 other".to_string(),
            (true, k) => format!("{k} others"),
            (false, 1) => "1 thing".to_string(),
            (false, k) => format!("{k} things"),
        };
        if earlier_never > 0 {
            let it = if earlier_never == 1 { "it" } else { "them" };
            s.push_str(&format!(
                " {} from an earlier version can't be allowed. Hideout never allows {it} for {}, so there is nothing to choose.",
                counted(earlier_never),
                self.name
            ));
        }
        if earlier_overlap > 0 {
            let (is, it) = if earlier_overlap == 1 {
                ("is", "it")
            } else {
                ("are", "them")
            };
            s.push_str(&format!(
                " {} from an earlier version {is} already answered by another app. To have {} answer {it}, first turn {it} off for the other app on the Apps page.",
                counted(earlier_overlap),
                self.name
            ));
        }
        if self.stays_local() {
            s.push_str(" Nothing leaves this PC.");
        }
        s
    }

    /// How far these choices reach: [`Reach::held`], with the devices marked when a contained
    /// app asks for one.
    pub fn held(&self) -> Held {
        self.reach
            .held
            .asking(self.allowable().map(|i| i.raw.as_str()))
    }

    /// Whether the dialog may say that nothing leaves this PC (#1529): only while the app is
    /// contained after Allow, with no network, AI service or picture-making permission held,
    /// and none of those or the files asked. Whether the service that answers a question or
    /// makes a picture is on this PC is not known here.
    pub fn stays_local(&self) -> bool {
        self.held().contained()
            && !self.reach.online
            && !self.items.iter().any(|i| {
                is_network(&i.raw)
                    || i.raw == "files"
                    || i.raw.starts_with("ai.ask:")
                    || i.raw == "image.generate"
            })
    }

    /// What the choices of this dialog do not limit (#1529): one line over the binding lines.
    /// `None` when it is not known how the app runs.
    pub fn limits_line(&self) -> Option<String> {
        let name = &self.name;
        let held = self.held();
        let own = "what it does on its own (such as network, files, devices and sound) is not \
                   limited.";
        let asks_out = || self.allowable().any(|i| i.raw == "net" || i.raw == "files");
        // With no box in the list there are no choices to speak of (#1534).
        let no_box = self.holds_no_switch() && self.switches().next().is_none();
        Some(match held {
            Held::Unsaid => return None,
            Held::Off | Held::Outside if no_box => {
                format!("{name} runs as an ordinary program on your PC: {own}")
            }
            Held::Contained | Held::ContainedDevices if no_box => format!(
                "Windows keeps {name} off the network and away from your files, apart from its \
                 own folder."
            ),
            Held::Unchecked if no_box => format!(
                "Hideout couldn't check whether what {name} does on its own (such as network, \
                 files, devices and sound) is limited. Restart your PC so Hideout can check again."
            ),
            Held::UncheckedEarlier if no_box => format!(
                "Hideout couldn't check an earlier copy of {name}, so that copy may not be \
                 limited. Restart your PC to end it."
            ),
            Held::Off | Held::Outside if self.items.is_empty() => {
                format!("{name} runs as an ordinary program on your PC: {own}")
            }
            Held::Off | Held::Outside => format!(
                "Your choices limit what {name} does through Hideout. It runs as an ordinary \
                 program on your PC: {own}"
            ),
            Held::Contained | Held::ContainedDevices if asks_out() => format!(
                "Windows keeps {name} off the network and away from your files. If you allow \
                 “Use any network” or “Read and write your files”, it runs as an ordinary program \
                 instead: then nothing it does on its own (such as network, files, devices, \
                 keys and sound) is limited."
            ),
            Held::Contained | Held::ContainedDevices => format!(
                "Windows also keeps {name} off the network and away from your files, apart \
                 from its own folder."
            ),
            Held::Unchecked => format!(
                "Your choices limit what {name} does through Hideout. Hideout couldn't check \
                 whether what it does on its own (such as network, files, devices and sound) is \
                 limited. Restart your PC so Hideout can check again."
            ),
            Held::UncheckedEarlier => format!(
                "Your choices limit what {name} does through Hideout. Hideout couldn't check an \
                 earlier copy of it, so that copy may not be limited. Restart your PC to end it."
            ),
        })
    }

    /// The lines that explain the marks: what is pre-checked from before, and what a command
    /// asked for that is not checked. None when no item has either mark.
    pub fn before_lines(&self) -> Vec<String> {
        let before = self.switches().any(|i| i.before);
        let asked = self.switches().any(|i| i.asked);
        let lines: &[&str] = match (before, asked) {
            (true, true) => &[BEFORE_LINES[0], ASKED_LINES[0], ASKED_LINES[1]],
            (true, false) => &BEFORE_LINES,
            (false, true) => &ASKED_LINES,
            (false, false) => &[],
        };
        lines.iter().map(|l| (*l).into()).collect()
    }

    pub fn void_line(&self) -> String {
        if let Some(cause) = self.keep.as_ref().and_then(|k| k.void) {
            let name = &self.name;
            return match cause {
                VoidCause::Moved => format!("{name} runs from a new place, so Hideout asks again."),
                VoidCause::Arguments => {
                    format!("{name} runs with other arguments, so Hideout asks again.")
                }
                VoidCause::Folder => format!("{name}'s folder changed, so Hideout asks again."),
            };
        }
        if self.same_place {
            return format!("{}'s app file changed since you allowed it.", self.name);
        }
        format!(
            "{}'s app file is new or was moved since you allowed it.",
            self.name
        )
    }

    /// The reason lines on top.
    pub fn reason_lines(&self) -> Vec<String> {
        let mut v = self.reason_lines_base();
        v.extend(self.before_lines());
        v
    }

    fn reason_lines_base(&self) -> Vec<String> {
        match self.reason {
            Some(Reason::ListChanged) => {
                let mut v: Vec<String> = LIST_CHANGED.iter().map(|s| (*s).into()).collect();
                if !self.removed.is_empty() {
                    v.push(format!("No longer asked: {}", self.removed.join(", ")));
                }
                v
            }
            Some(Reason::Void) => vec![self.void_line()],
            Some(Reason::Kept) => vec![KEPT_CHANGED_BODY.into()],
            Some(Reason::More) => vec![
                format!("Since its update, {} also asks for these.", self.name),
                "What you allowed before stays allowed.".into(),
            ],
            None => Vec::new(),
        }
    }

    /// The app's file name (last part of `path`).
    pub fn file(&self) -> String {
        file_of(&self.path)
    }

    /// The three lines under the list. An app that asks for nothing has no list and nothing
    /// to turn off one by one, so its lines speak of the OK and of the app.
    pub fn binding_lines(&self) -> Vec<String> {
        let offer = self.keep.as_ref().map(|k| k.offer.clone());
        let above = if self.path.is_empty() {
            ""
        } else if self.args.is_empty() {
            " (the file above)"
        } else {
            " (the file and arguments above)"
        };
        if let Some(why) = self.one_run {
            let (file, name) = (shown_file(&self.path), &self.name);
            return vec![
                format!("Your OK is for this run of {name} only:"),
                match why {
                    OneRun::Scripts => format!(
                        "{file} runs whatever it is given, so Hideout asks again each time \
                         {name} starts."
                    ),
                    OneRun::Windows => format!(
                        "{file} is part of Windows and runs whatever it is given, so Hideout \
                         asks again each time {name} starts."
                    ),
                },
                self.turn_off_line()
                    .unwrap_or_else(|| match self.items.len() {
                        0 => format!("You can turn {name} off any time in Apps."),
                        1 => format!("You can turn it off any time in Apps, {name}."),
                        _ => format!("You can turn each one off any time in Apps, {name}."),
                    }),
            ];
        }
        let off_line = |n: usize| {
            self.turn_off_line().unwrap_or_else(|| match n {
                0 => format!("You can turn {} off any time in Apps.", self.name),
                1 => format!("You can turn it off any time in Apps, {}.", self.name),
                _ => format!("You can turn each one off any time in Apps, {}.", self.name),
            })
        };
        let n = self.items.len();
        match offer {
            // The Allow carries to new builds: it says so, and that Sensitive items and the
            // keyboard carry too.
            Some(KeepOffer::Offered) => vec![
                format!("Only for {} in this place{above}:", self.name),
                if n == 0 {
                    KEEP_BINDING_2_NOTHING.into()
                } else {
                    KEEP_BINDING_2.into()
                },
                if n == 0 {
                    KEEP_BINDING_3_NOTHING.into()
                } else {
                    KEEP_BINDING_3.into()
                },
                off_line(n),
            ],
            // It will not carry: the reason and what to do about it.
            Some(KeepOffer::Refused(why)) => vec![
                format!("Only for this copy of {}{above}:", self.name),
                why.why().into(),
                why.next().into(),
                off_line(n),
            ],
            None => vec![
                format!("Only for this copy of {}{above}:", self.name),
                if n == 0 {
                    "If this file changes or asks for something, Hideout asks again.".into()
                } else {
                    "If this file or this list changes, Hideout asks again.".into()
                },
                off_line(n),
            ],
        }
    }

    /// The third line under a list that holds an item with no switch (#1534): "each one" would
    /// promise a Turn off it doesn't have. `None` for every other list.
    fn turn_off_line(&self) -> Option<String> {
        if !self.holds_no_switch() {
            return None;
        }
        let name = &self.name;
        if self.no_switches().all(|i| i.info) {
            return Some(turn_these_off(name));
        }
        Some(match self.switches().count() {
            0 => format!("You can turn {name} off any time in Apps."),
            1 => format!("You can turn the other item off any time in Apps, {name}."),
            _ => format!("You can turn the other items off any time in Apps, {name}."),
        })
    }

    /// Every line under the list, in order: [`PermDialog::binding_lines`], and for an app whose
    /// OK is for one run the next step, after the reason.
    pub fn binding_text(&self) -> Vec<String> {
        let mut v = self.binding_lines();
        if self.one_run.is_some() {
            let last = v.pop().unwrap_or_default();
            v.push(self.one_run_next());
            v.push(last);
        }
        v
    }

    /// What the user can do to be asked only once (one-run apps).
    pub fn one_run_next(&self) -> String {
        format!(
            "To be asked only once, use a version of {} that has its own program file.",
            self.name
        )
    }

    /// "Runs with 2 arguments:", the heading over the arguments; `None` when there are none
    /// (nothing is then added to the dialog).
    pub fn args_heading(&self) -> Option<String> {
        args_heading(self.args.len())
    }

    /// Every argument, whole, as one line in quotes, in order. An empty one is marked, so it
    /// is seen.
    pub fn arg_lines(&self) -> Vec<String> {
        self.args.iter().map(|a| arg_line(a)).collect()
    }

    /// Whether an argument holds something that is not drawn as written ([`ARGS_NOTE`]).
    pub fn args_note(&self) -> bool {
        self.args.iter().any(|a| shown_arg(a).1)
    }

    /// The argument list can be opened and closed: it has more than [`ARGS_SHOWN`] arguments,
    /// or one of them is cut while it is closed. So nothing of an argument is out of reach.
    pub fn args_fold(&self) -> bool {
        self.args.len() > ARGS_SHOWN || self.args.iter().any(|a| arg_is_cut(a))
    }

    /// The link under the arguments, `None` when everything is drawn anyway: "Show all 6
    /// arguments" for a long list, "Show whole arguments" when only a cut argument is opened,
    /// "Show fewer" to close. It is read out as it is drawn.
    pub fn args_link(&self) -> Option<String> {
        if !self.args_fold() {
            return None;
        }
        Some(if self.view.args_open {
            SHOW_FEWER.to_string()
        } else if self.args.len() > ARGS_SHOWN {
            show_all(self.args.len())
        } else {
            SHOW_ALL.to_string()
        })
    }

    /// The argument lines drawn now. Opened: every argument, whole. Closed: the first
    /// [`ARGS_SHOWN`], a long one cut in the middle with the number of characters left out.
    pub fn args_drawn(&self) -> Vec<String> {
        if !self.args_fold() || self.view.args_open {
            return self.arg_lines();
        }
        self.args
            .iter()
            .take(ARGS_SHOWN)
            .map(|a| arg_line_cut(a))
            .collect()
    }

    /// The arguments as they are spoken: the heading and every argument in order, whole (never
    /// only the first few, never cut), an empty one as "empty", then the note.
    pub fn args_said(&self) -> Option<String> {
        let mut s = self.args_heading()?;
        for a in &self.args {
            match shown_arg(a).0 {
                x if x.is_empty() && a.is_empty() => s.push_str(" empty"),
                x if x.is_empty() => s.push_str(&format!(" {ARG_UNSEEN}")),
                x => s.push_str(&format!(" \u{201c}{x}\u{201d}")),
            }
        }
        if self.args_note() {
            s.push_str(&format!(" {ARGS_NOTE}"));
        }
        Some(s)
    }

    /// Marks what a changed list added (`new`) and records what it dropped (`removed`),
    /// comparing with the list `old` that was on screen.
    pub fn mark_changes(&mut self, old: &PermDialog) {
        for i in self.items.iter_mut() {
            i.new = !old.items.iter().any(|o| o.raw == i.raw);
        }
        self.removed = old
            .items
            .iter()
            .filter(|o| !self.items.iter().any(|i| i.raw == o.raw))
            .map(|o| o.line.clone())
            .collect();
    }

    /// The items that can be allowed, with a box or with no switch.
    pub fn allowable(&self) -> impl Iterator<Item = &ListItem> {
        self.items.iter().filter(|i| i.allowable)
    }

    /// The items that have a checkbox.
    pub fn switches(&self) -> impl Iterator<Item = &ListItem> {
        self.items.iter().filter(|i| i.switchable())
    }

    /// The items of the "No switch" group, in order.
    pub fn no_switches(&self) -> impl Iterator<Item = &ListItem> {
        self.items.iter().filter(|i| i.no_switch())
    }

    fn holds_no_switch(&self) -> bool {
        self.no_switches().next().is_some()
    }

    /// There are boxes and nothing counts, with no information row (which Allow records as
    /// allowed): the button says "Allow none", and nothing at all is then recorded as allowed.
    pub fn allow_none(&self) -> bool {
        self.switches().next().is_some() && self.count() == 0
    }

    /// How many Allow would record as allowed: the counted boxes, and the network items shown
    /// as information, which Allow records as allowed (#2062).
    pub fn count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.counts() || (i.allowable && i.info))
            .count()
    }

    /// "Allow 9", "Allow and start" when Allow also starts the app, or "Allow none" with
    /// nothing counted. An app that asks for nothing, or whose list has no box and an item with
    /// no switch, has nothing to count: "Allow" (or "Allow and start").
    pub fn allow_label(&self) -> String {
        let no_box = self.holds_no_switch() && self.switches().next().is_none();
        if self.items.is_empty() || no_box {
            return if self.view.starts {
                ALLOW_AND_START
            } else {
                ALLOW
            }
            .into();
        }
        match self.count() {
            0 => ALLOW_NONE.into(),
            _ if self.view.starts && self.sensitive_decided() => ALLOW_AND_START.into(),
            n => format!("Allow {n}"),
        }
    }

    /// Ticks or clears the group "I understand": every sensitive item the user can allow is
    /// ticked and confirmed, or cleared. A no-op when the group box is not offered.
    pub fn set_group_ack(&mut self, on: bool) {
        if self.view.group_ack.is_none() {
            return;
        }
        self.view.group_ack = Some(on);
        for i in self
            .items
            .iter_mut()
            .filter(|i| i.switchable() && i.sensitive)
        {
            i.checked = on;
            i.confirmed = on;
        }
    }

    /// The group box follows the items: with none of them still ticked it clears itself.
    pub fn sync_group_ack(&mut self) {
        if self.view.group_ack == Some(true) && !self.switches().any(|i| i.sensitive && i.checked) {
            self.view.group_ack = Some(false);
        }
    }

    /// Whether the group "I understand" is offered and ticked.
    pub fn group_understood(&self) -> bool {
        self.view.group_ack == Some(true)
    }

    /// Whether every sensitive item with a box counts (ticked and understood). Until then
    /// Allow says how many it grants: a button that says "and start" would imply the app starts
    /// limited.
    pub fn sensitive_decided(&self) -> bool {
        self.switches().filter(|i| i.sensitive).all(|i| i.counts())
    }

    /// How many everyday items there are: with a box and not sensitive (what the All box
    /// covered).
    pub fn everyday(&self) -> usize {
        self.others().count()
    }

    /// Whether the everyday items are listed: the user opened them, or something in them needs
    /// to be seen (a new item, one checked from an earlier answer, or one a command asked for).
    pub fn everyday_shown(&self) -> bool {
        self.view.everyday_open || self.everyday_forced()
    }

    /// Something with a box needs to be seen, so the everyday items can't be hidden.
    pub fn everyday_forced(&self) -> bool {
        self.switches().any(|i| i.new || i.before || i.asked)
    }

    /// "17 everyday items".
    pub fn everyday_label(&self) -> String {
        everyday_label(self.everyday())
    }

    /// The sensitive items with a box.
    pub fn sensitive_count(&self) -> usize {
        self.switches().filter(|i| i.sensitive).count()
    }

    /// "Foxglove can: use your keyboard and PC lights, use any network, and read and write
    /// your files." Built from the asks, sensitive ones first, never written per app. `None` when
    /// nothing in the list says what the app can do, and for a re-ask of new items only.
    pub fn capability_line(&self) -> Option<String> {
        if self.reason == Some(Reason::More) {
            return None;
        }
        let mut phrases: Vec<String> = Vec::new();
        // What Allow lets the app do: the items with a box and the network items it records as
        // allowed without one (#2062).
        let listed = || self.items.iter().filter(|i| i.switchable() || i.info);
        let asks = |raw: &str| listed().any(|i| i.raw == raw);
        match (asks("device.hid:keyboard"), asks("device.hid:lighting")) {
            (true, true) => phrases.push("use your keyboard and PC lights".into()),
            (true, false) => phrases.push("use your keyboard".into()),
            (false, true) => phrases.push("use your PC lights".into()),
            _ => {}
        }
        let any_net = listed().any(|i| i.sensitive && i.raw == "net");
        for i in listed().filter(|i| i.sensitive) {
            if i.raw == "device.hid:keyboard" || i.raw == "device.hid:lighting" {
                continue;
            }
            // "use any network" already says it (#1570).
            if any_net && net_reach(&i.raw) == Some(NetReach::Remote) {
                continue;
            }
            let p = can_phrase(&i.raw, i.stream.as_ref().map(|s| s.class));
            if !phrases.iter().any(|x| x == p) {
                phrases.push(p.into());
            }
        }
        if asks("files") {
            phrases.push(can_phrase("files", None).into());
        }
        let list = match phrases.len() {
            0 => return None,
            1 => phrases[0].clone(),
            2 => format!("{} and {}", phrases[0], phrases[1]),
            n => format!("{}, and {}", phrases[..n - 1].join(", "), phrases[n - 1]),
        };
        Some(format!("{} can: {list}.", self.name))
    }

    /// "Not signed · C:\path\app.exe": where the app comes from. Hideout does not check an
    /// app it adopted from a folder, so it says so. `None` for an app with no path.
    // TODO: branch on the app's identity class once signed or catalog apps exist; every adopted
    // app is unsigned today.
    pub fn source_line(&self) -> Option<String> {
        (!self.path.is_empty()).then(|| format!("{SOURCE_UNSIGNED} \u{b7} {}", self.path))
    }

    /// The hand-over line (FR5), only while a standalone copy of the app is open. In safe mode
    /// (#1517) the line says that copy is left alone.
    pub fn handover_line(&self) -> Option<String> {
        if self.view.held_copy_open {
            return Some(hideout_supervisor::words::held_copy_open(&self.name));
        }
        self.view.handover.then(|| {
            if self.view.cannot_close {
                crate::handover::admin_dialog_line(&self.name)
            } else {
                crate::handover::dialog_line(&self.name)
            }
        })
    }

    /// The line under the sensitive group: what the switches let the app reach, and whether
    /// anything holds it to that.
    pub fn sensitive_note(&self) -> String {
        let asks = |p: &dyn Fn(&str) -> bool| self.switches().any(|i| p(&i.raw));
        let hw = asks(&|r| r.starts_with("device.hid:") || r == "hid.raw");
        let net = |n: NetReach| asks(&|r| net_reach(r) == Some(n));
        let any = net(NetReach::Any);
        let reached: Vec<&str> = [
            (hw, "your devices directly"),
            (any, "any network directly"),
            (net(NetReach::Remote), "the servers listed here"),
            (net(NetReach::Local), "other programs on this PC"),
        ]
        .into_iter()
        .filter_map(|(asked, words)| asked.then_some(words))
        .collect();
        let what = match reached.split_last() {
            None => return format!("Hideout can't limit what {} does with these.", self.name),
            Some((last, [])) => last.to_string(),
            Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        };
        // Only a contained app is held to its list (#1529), and allowing `files` ends that.
        let listed_only = !hw && !any && self.held().contained() && !asks(&|r| r == "files");
        let limit = if listed_only {
            "Hideout lets it reach only the addresses and ports you allow."
        } else {
            "Hideout can't limit what it does with them."
        };
        format!("These let {} reach {what}. {limit}", self.name)
    }

    /// The items the All box covers: with a box and not sensitive. A sensitive item is only
    /// ever set by hand, and it keeps its own "I understand".
    fn others(&self) -> impl Iterator<Item = &ListItem> {
        self.switches().filter(|i| !i.sensitive)
    }

    /// Whether the All box has anything to cover (it is hidden when not).
    pub fn has_all(&self) -> bool {
        self.others().next().is_some()
    }

    /// "All 9", or "All 8 other items" when sensitive items sit outside it.
    pub fn all_label(&self) -> String {
        let n = self.others().count();
        if self.switches().any(|i| i.sensitive) {
            let w = if n == 1 { "item" } else { "items" };
            format!("{ALL_PREFIX} {n} other {w}")
        } else {
            format!("{ALL_PREFIX} {n}")
        }
    }

    pub fn all_state(&self) -> All {
        let n = self.others().count();
        let on = self.others().filter(|i| i.checked).count();
        match on {
            0 => All::None,
            x if x == n => All::All,
            _ => All::Some,
        }
    }

    /// The All box: checks every non-sensitive item, or clears them when they are all checked.
    /// Sensitive items are left exactly as the user set them.
    pub fn toggle_all(&mut self) {
        let to = self.all_state() != All::All;
        for i in self
            .items
            .iter_mut()
            .filter(|i| i.switchable() && !i.sensitive)
        {
            i.checked = to;
        }
    }

    /// Unchecking a sensitive item also clears its "I understand".
    pub fn set_checked(&mut self, raw: &str, on: bool) {
        if let Some(i) = self
            .items
            .iter_mut()
            .find(|i| i.raw == raw && i.switchable())
        {
            i.checked = on;
            if !on {
                i.confirmed = false;
            }
        }
    }

    /// The items of a group, in order; those with no switch are in their own group
    /// ([`Self::no_switches`]).
    pub fn group(&self, g: Group) -> impl Iterator<Item = &ListItem> {
        self.items
            .iter()
            .filter(move |i| i.group == g && !i.no_switch())
    }

    /// What Allow sends: the counted items, and every other item of the list that can be
    /// allowed as declined (so the module can run with nothing, §4). Never-listed items are the
    /// registry's to record. An item with no switch is recorded as its untouched answer: allowed
    /// when it is not sensitive and the dialog opened with it so (never a saved secret's
    /// reference), and not allowed with "Allow none" (#1534).
    pub fn allowed(&self) -> Allowed {
        self.allowed_when(self.allow_none())
    }

    /// [`Self::allowed`]; `none`: the button said "Allow none".
    fn allowed_when(&self, none: bool) -> Allowed {
        let yes = |i: &ListItem| {
            // A network item that is information records as allowed (#2062).
            !none
                && (i.counts()
                    || (i.no_switch() && i.info)
                    || (i.no_switch() && !i.sensitive && i.checked))
        };
        let chosen: Vec<String> = self
            .items
            .iter()
            .filter(|i| yes(i))
            .map(|i| i.raw.clone())
            .collect();
        let declined = self
            .items
            .iter()
            .filter(|i| i.allowable && !yes(i))
            .map(|i| i.raw.clone())
            .collect();
        Allowed {
            code: self.code.clone(),
            chosen,
            declined,
            keyboard: self.keyboard.as_ref().is_some_and(|k| k.on),
            // The dialog has no box: an Allow keeps what the registry decides (gap 3).
            keep: false,
        }
    }

    /// The accessible description: intro, the limits line and the binding lines, and the state
    /// of the keep box.
    pub fn said(&self) -> String {
        let lines = self.binding_text();
        let mut s = self.intro();
        if let Some(limits) = self.limits_line() {
            s.push_str(&format!(" {limits}"));
        }
        s.push_str(&format!(" {} {}", lines[0], self.path));
        if let Some(args) = self.args_said() {
            s.push_str(&format!(" {args}"));
        }
        for line in &lines[1..] {
            s.push_str(&format!(" {line}"));
        }
        s
    }
}

/// What a network ask reaches (#1570).
#[derive(Clone, Copy, PartialEq, Eq)]
enum NetReach {
    /// `net`: anything.
    Any,
    /// A connection to another computer.
    Remote,
    /// A connection to this PC, or listening on it.
    Local,
}

/// What `raw` reaches over the network; `None` for any other ask, and for one that doesn't parse.
fn net_reach(raw: &str) -> Option<NetReach> {
    let Ok(Capability::Kept(p)) = Capability::parse(raw) else {
        return None;
    };
    match p {
        Permission::Net => Some(NetReach::Any),
        Permission::NetConnect { host, .. } => Some(
            if matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1") {
                NetReach::Local
            } else {
                NetReach::Remote
            },
        ),
        Permission::NetListenUdp(_) | Permission::NetListenTcp(_) => Some(NetReach::Local),
        _ => None,
    }
}

/// What a permission lets the app do, in the words of "<name> can: ...". Every sensitive ask
/// has its own phrase; one this table does not know says so rather than hiding it.
pub fn can_phrase(raw: &str, stream: Option<ChannelClass>) -> &'static str {
    match stream {
        Some(ChannelClass::Sensitive) => return "receive sensitive data from another app",
        Some(ChannelClass::Keys) => return "see every key you press",
        Some(ChannelClass::Unknown) => return "receive unknown data from another app",
        Some(ChannelClass::Normal) | None => {}
    }
    match raw {
        "device.hid:keyboard" => "use your keyboard",
        "device.hid:lighting" => "use your PC lights",
        "device.hid:vendor" => "talk to other devices from the same maker",
        "hid.raw" => "talk to your devices directly",
        "key.events" => "see every key you press",
        "files" => "read and write your files",
        "net" => "use any network",
        r if net_reach(r) == Some(NetReach::Remote) => "connect to other computers",
        r if net_reach(r) == Some(NetReach::Local) => "talk to other programs on this PC",
        r if r.starts_with("provide:gpu.") => "answer every app's AI requests",
        r if r.starts_with("ai.ask:") => "send questions to an AI service",
        r if r.starts_with("secrets.ref:") => "use a secret you stored",
        _ => "do something Hideout can't describe in a line",
    }
}

/// "17 everyday items" (the heading of the collapsed list).
pub fn everyday_label(n: usize) -> String {
    format!("{n} everyday item{}", if n == 1 { "" } else { "s" })
}

/// "These need your OK (4)": the heading of the sensitive group in the dialog.
pub fn needs_ok_heading(n: usize) -> String {
    format!("These need your OK ({n})")
}

/// The keyboard section's words.
pub fn keyboard_line(name: &str, on: bool) -> String {
    format!(
        "Also let {name} handle your keyboard for other apps ({})",
        if on { "on" } else { "off" }
    )
}

/// How an item stands in the Permissions section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemWord {
    Allowed,
    Off,
    CantBeAllowed,
    /// Asked (by an update, say) and never answered: not the same as turned off (#1238).
    Waits,
    /// Answered, either way, and nothing to turn on or off (#1534).
    NoSwitch,
}

impl ItemWord {
    pub fn word(self) -> &'static str {
        match self {
            ItemWord::Allowed => "Allowed",
            ItemWord::Off => "Off",
            ItemWord::CantBeAllowed => "Can't be allowed",
            ItemWord::Waits => WAITS,
            ItemWord::NoSwitch => NO_SWITCH,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionItem {
    pub raw: String,
    pub line: String,
    pub group: Group,
    pub word: ItemWord,
    /// For a live stream: what it carries.
    pub stream: Option<Stream>,
    /// The app has a saved answer for this item besides the one the word shows: an earlier
    /// choice of an item that waits again. With `word`, this keeps a network item's switch
    /// ([`Section::info`], #2062).
    pub answered: bool,
}

/// The Permissions section of one module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub id: String,
    pub name: String,
    pub items: Vec<SectionItem>,
    /// "Allowed in Hideout on 12 Nov 2026" / "Allowed from the command line on ...".
    pub allowed_on: Option<String>,
    /// "Updated to 0.3.1 on 12 Nov 2026. Your OK stayed." per attested update, oldest first.
    pub history: Vec<String>,
    /// "Moved or removed on ..." while a kept binding is void; only then.
    pub kept_void: Option<String>,
    /// The "Keep my OK after updates in this folder" row; `None` for a module with no app path.
    pub keep: Option<KeepRow>,
    /// The dialog can still change or answer something: an item Off or waiting.
    pub can_change: bool,
    /// A line under the section (a turn-off's consequence, or a failure).
    pub note: Option<String>,
    /// How the app runs (#1529, #1534): which rows are marked not limited or not checked.
    pub held: Held,
    /// How the app runs by the setting and what it is allowed alone, before how it runs now
    /// ([`Held::of`]). A network item shows its information line only where this says an
    /// ordinary program (#2062); how it happens to run now never decides it.
    pub info_held: Held,
}

impl Section {
    /// Whether the row is a network item that never was answered, for an app that is an
    /// ordinary program by its setting and grants (#2062). It keeps its word (it waits for an
    /// Allow, which records it as allowed) and shows [`NETWORK_INFO`] under it.
    pub fn info(&self, i: &SectionItem) -> bool {
        i.word == ItemWord::Waits && self.info_held.network_info(&i.raw, i.answered)
    }

    /// The group a row is listed under: an information row is not Sensitive (#2062).
    pub fn group_of(&self, i: &SectionItem) -> Group {
        if self.info(i) {
            Group::MakeChanges
        } else {
            i.group
        }
    }

    /// How the app runs now counts over how it would start next (#1529): `held` as it runs.
    pub fn run_as(&mut self, now: hideout_supervisor::instances::RunMode) {
        self.held = self.held.as_run(now);
    }

    pub fn allowed(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.word == ItemWord::Allowed)
            .count()
    }

    pub fn heading(&self) -> String {
        format!("{} \u{b7} {SECTION_LABEL}", self.name)
    }

    /// How many rows say "No switch".
    pub fn no_switch(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.word == ItemWord::NoSwitch)
            .count()
    }

    /// The counts over the list (#1534): "2 allowed" (drawn in the colour of Allowed) and
    /// "1 with no switch". The first is left out when no row has a switch and some have none.
    pub fn counts(&self) -> (Option<String>, Option<String>) {
        let k = self.no_switch();
        let switches = self
            .items
            .iter()
            .any(|i| i.word != ItemWord::CantBeAllowed && has_switch(&i.raw));
        let allowed = (k == 0 || switches).then(|| format!("{} allowed", self.allowed()));
        let none = (k > 0).then(|| format!("{k} with no switch"));
        (allowed, none)
    }

    /// [`Self::counts`] as one text.
    pub fn counts_text(&self) -> String {
        let (allowed, none) = self.counts();
        allowed
            .into_iter()
            .chain(none)
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The line under a row: what a live stream carries, then why its switch isn't said to
    /// limit it (#1529, #1534), and for a row with no switch and no such reason, that Hideout
    /// does nothing with it.
    pub fn row_line(&self, i: &SectionItem) -> Option<String> {
        let mark = if self.info(i) {
            Some(NETWORK_INFO.to_string())
        } else {
            self.held
                .open(&i.raw)
                .map(|why| row_mark(why, &self.name))
                .or_else(|| (i.word == ItemWord::NoSwitch).then(|| NO_SWITCH_ROW.to_string()))
        };
        lines_under(i.stream.as_ref(), mark)
    }

    /// A row's accessible name: its group, line and state, then the line under it.
    pub fn row_said(&self, i: &SectionItem) -> String {
        let mut s = format!(
            "{}: {}, {}",
            self.group_of(i).heading(),
            i.line,
            i.word.word()
        );
        if let Some(line) = self.row_line(i) {
            s.push_str(&format!(". {line}"));
        }
        s
    }

    /// The group's accessible name ("Make changes when an app asks, 4 items").
    pub fn group_said(&self, g: Group) -> String {
        let n = self.items.iter().filter(|i| self.group_of(i) == g).count();
        format!("{}, {n} item{}", g.heading(), if n == 1 { "" } else { "s" })
    }
}

/// First run (UX cut 3): several adopted apps wait for their first OK. One header on the
/// Modules page, one dialog with a section per app. Plain words ("app"); nothing here
/// pre-confirms or allows anything.
pub const FIRST_RUN_BODY: &str =
    "Each app stays off until you allow it, and starts when you do. You review each app's permissions one by one.";
/// The body while safe mode holds one of them (#1517): allowing it would not start it.
pub const FIRST_RUN_BODY_HELD: &str =
    "Each app stays off until you allow it. You review each app's permissions one by one.";
pub const FIRST_RUN_INTRO: &str = "Each app has its own list. Nothing is allowed until you press Allow, and each sensitive item needs its own “I understand”.";

/// "2 apps wait for your OK".
pub fn first_run_title(n: usize) -> String {
    format!("{n} apps wait for your OK")
}

/// The one header line for apps that wait for their first OK. `held`: safe mode holds one of
/// them.
pub fn first_run_header(n: usize, held: bool) -> PermHeader {
    let mut h = header(HeaderKind::FirstRun, "", "", Some((n, "")));
    if held {
        h.body = FIRST_RUN_BODY_HELD.into();
    }
    h
}

/// The first-run dialog: one section per app, each the app's own permission dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirstRun {
    pub sections: Vec<PermDialog>,
    /// An inline failure under the buttons.
    pub error: Option<String>,
}

impl FirstRun {
    pub fn title(&self) -> String {
        let n = self.sections.len();
        format!("Let {n} apps run in Hideout?")
    }

    /// How many items Allow would grant across the sections.
    pub fn count(&self) -> usize {
        self.sections.iter().map(PermDialog::count).sum()
    }

    /// Some app has a box and nothing counts in any: "Allow none".
    fn allow_none(&self) -> bool {
        self.count() == 0 && self.sections.iter().any(|s| s.switches().next().is_some())
    }

    /// "Allow 9 items", or "Allow none" with nothing counted (the same rule as one dialog);
    /// "Allow" when no app asks for anything, or none has a box and some has an item with no
    /// switch.
    pub fn allow_label(&self) -> String {
        let no_box = !self.allow_none()
            && (self.sections.iter().all(|s| s.items.is_empty())
                || self.sections.iter().any(PermDialog::holds_no_switch));
        match self.count() {
            0 if no_box => ALLOW.into(),
            0 => ALLOW_NONE.into(),
            1 => "Allow 1 item".into(),
            n => format!("Allow {n} items"),
        }
    }

    /// What Allow sends, per section: each section's own list code and its own counted items.
    /// Each app's items with no switch follow its own boxes; with "Allow none" nothing at all
    /// is allowed.
    pub fn allowed(&self) -> Vec<(String, Allowed)> {
        let none = self.allow_none();
        self.sections
            .iter()
            .map(|d| (d.id.clone(), d.allowed_when(none || d.allow_none())))
            .collect()
    }

    /// The accessible description: the intro and the names of the apps.
    pub fn said(&self) -> String {
        let names: Vec<&str> = self.sections.iter().map(|d| d.name.as_str()).collect();
        format!("{FIRST_RUN_INTRO} {}.", names.join(", "))
    }
}

/// Which header line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeaderKind {
    /// Adopted and started without the user's act, never asked.
    Ask,
    /// The program changed or moved since the allow.
    Changed,
    /// The app file changed under "Keep my OK" (#1465): same heading as [`HeaderKind::Changed`],
    /// but the app runs with what carried over.
    ChangedKept,
    /// Allowed from the command line, not yet seen.
    Cli,
    /// A command-line grant waits for the user's confirmation (#1183); nothing is allowed yet.
    Queued,
    /// Allowed, and a signed update asks for more (#1238); `cli` carries (count, first line).
    More,
    /// A rebuilt dev app asks for more (rebuild R6): `cli` carries (count, first line). The app
    /// keeps running with what was allowed; the title counts the new things.
    MoreBuild,
    /// Two or more adopted apps wait for their first OK: one header, one dialog (UX cut 3).
    FirstRun,
    /// A program outside Hideout asks for more than it may have (S1): the hub's own line, from
    /// the router's queue; `name` is the program's own word for itself, quoted when drawn.
    Tool,
}

/// A hub-drawn header line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermHeader {
    pub id: String,
    pub kind: HeaderKind,
    pub title: String,
    pub body: String,
    pub review: &'static str,
    pub dismiss: &'static str,
}

pub fn header(kind: HeaderKind, id: &str, name: &str, cli: Option<(usize, &str)>) -> PermHeader {
    let (title, body, dismiss) = match kind {
        HeaderKind::Ask => (
            format!("{name} needs your OK to run in Hideout"),
            format!("Until you allow it, {name} stays off. Allow turns it on."),
            NOT_NOW,
        ),
        HeaderKind::Changed => (
            format!("{name} changed since you allowed it"),
            "Its app file is new or was moved, so Hideout stopped it until you allow it again."
                .into(),
            NOT_NOW,
        ),
        HeaderKind::ChangedKept => (
            format!("{name} changed since you allowed it"),
            KEPT_CHANGED_BODY.into(),
            NOT_NOW,
        ),
        // No count: Review opens the whole list checked as usual, so what Allow covers is
        // the dialog's own count, not how many items the command named.
        HeaderKind::Queued => (
            format!("A command asked for permissions for {name}"),
            QUEUED_BODY.into(),
            NOT_NOW,
        ),
        HeaderKind::More => {
            let (n, first) = cli.unwrap_or((0, ""));
            let body = if n == 1 {
                format!("Its update asks for one new thing: “{first}”. It stays off until you allow it, so apps that ask for it are told no.")
            } else {
                format!("Its update asks for {n} new things, like “{first}”. They stay off until you allow them, so apps that ask for them are told no.")
            };
            (format!("{name}'s update asks for more"), body, NOT_NOW)
        }
        HeaderKind::MoreBuild => {
            let (n, _) = cli.unwrap_or((0, ""));
            (
                // TODO(S2): once the registry diff counts only the build's new items, switch
                // back to `build_asks_for_more(name, new_only)`, and keep this wording when
                // `new_only == 0` and leftovers remain. Until then the origin is unknown.
                hideout_supervisor::words::waiting_for_ok(name, n),
                hideout_supervisor::words::RUNS_WITH_WHAT_YOU_ALLOWED.into(),
                NOT_NOW,
            )
        }
        HeaderKind::Tool => (
            crate::tool_dialog::header_title(cli.map_or(0, |c| c.0)),
            crate::tool_dialog::header_body(name),
            NOT_NOW,
        ),
        HeaderKind::FirstRun => (
            first_run_title(cli.map_or(0, |c| c.0)),
            FIRST_RUN_BODY.into(),
            NOT_NOW,
        ),
        HeaderKind::Cli => {
            let (n, when) = cli.unwrap_or((0, ""));
            (
                format!("{name} was allowed from the command line"),
                // None where only items with no switch were answered (#1586).
                if n == 0 {
                    format!("No permissions, {when}.")
                } else {
                    format!("{n} permissions, {when}.")
                },
                OK,
            )
        }
    };
    PermHeader {
        id: id.into(),
        kind,
        title,
        body,
        review: REVIEW,
        dismiss,
    }
}

/// The note after turning one item off, where the consequence is worth a line.
pub fn turned_off_note(name: &str, raw: &str) -> Option<String> {
    (raw == "facts.write:keyboard.*")
        .then(|| format!("{name} can't share its status. Its tiles stay empty."))
}

/// The line under the section: only while the status item is Off, never while it is Allowed.
pub fn status_note(name: &str, items: &[SectionItem]) -> Option<String> {
    items
        .iter()
        .find(|i| i.raw == "facts.write:keyboard.*" && i.word == ItemWord::Off)
        .and_then(|i| turned_off_note(name, &i.raw))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hideout_registry::permission::{REASON_NEVER, REASON_OVERLAP};

    fn item(raw: &str, g: Group, sensitive: bool, checked: bool) -> ListItem {
        ListItem {
            stream: None,
            raw: raw.into(),
            line: format!("line of {raw}"),
            group: g,
            allowable: true,
            sensitive,
            reason: None,
            checked,
            confirmed: false,
            new: false,
            before: false,
            asked: false,
            kept: false,
            info: false,
        }
    }

    fn dialog() -> PermDialog {
        PermDialog {
            id: "foxglove".into(),
            name: "Foxglove".into(),
            code: "7f3a91c20b4e55d1".into(),
            path: r"C:\Program Files\Foxglove\foxglove.exe".into(),
            args: Vec::new(),
            one_run: None,
            items: vec![
                item("key.events", Group::Sensitive, true, false),
                item("provide:a.set", Group::MakeChanges, false, true),
                item("provide:b.read", Group::AnswerQuestions, false, true),
                ListItem {
                    stream: None,
                    allowable: false,
                    checked: false,
                    reason: Some(
                        "Hideout never allows this for this app, so there is nothing to choose."
                            .into(),
                    ),
                    ..item("modules.manage", Group::CantBeAllowed, false, false)
                },
            ],
            reason: None,
            keyboard: Some(KeyboardChoice {
                on: false,
                expanded: false,
            }),
            keep: None,
            removed: Vec::new(),
            same_place: false,
            view: Default::default(),
            reach: Reach {
                held: Held::Contained,
                online: false,
            },
            error: None,
        }
    }

    /// [`dialog`] for an app held as `held`, asking for `items` as well.
    fn held_dialog(held: Held, items: &[&str]) -> PermDialog {
        let mut d = dialog();
        d.reach.held = held;
        d.items
            .extend(items.iter().map(|r| item(r, Group::Sensitive, true, false)));
        d
    }

    /// #1529: "Nothing leaves this PC." only while the app is still contained after Allow, holds
    /// no network or AI service permission and asks for none of those or the files.
    #[test]
    fn nothing_leaves_this_pc_is_said_only_while_it_holds() {
        const LOCAL: &str = "Nothing leaves this PC.";
        let d = held_dialog(Held::Contained, &[]);
        assert!(d.stays_local() && d.intro().ends_with(LOCAL));
        let lists: [&[&str]; 2] = [&[], &["net"]];
        for held in [Held::Unsaid, Held::Off, Held::Outside] {
            for items in lists {
                let d = held_dialog(held, items);
                assert!(!d.stays_local() && !d.said().contains(LOCAL), "{held:?}");
            }
        }
        // A device asked or allowed leaves it contained.
        assert!(held_dialog(Held::ContainedDevices, &[]).stays_local());
        for raw in [
            "net",
            "net.connect:host:1",
            "files",
            "ai.ask:chat",
            "image.generate",
        ] {
            let d = held_dialog(Held::Contained, &[raw]);
            assert!(!d.stays_local() && !d.said().contains(LOCAL), "{raw}");
        }
        // Allowed before and not asked again: it is still online.
        let mut d = held_dialog(Held::Contained, &[]);
        d.reach.online = true;
        assert!(!d.stays_local() && !d.said().contains(LOCAL));
        // A dialog that was told nothing claims nothing.
        assert_eq!(Reach::default().held, Held::Unsaid);
    }

    /// #1529: the line over the binding lines says what the choices do not limit, in the words
    /// for how the app runs, and is spoken between the intro and those lines.
    #[test]
    fn the_limits_line_follows_how_the_app_runs() {
        const OWN: &str = "Your choices limit what Foxglove does through Hideout. It runs as an \
             ordinary program on your PC: what it does on its own (such as network, files, \
             devices and sound) is not limited.";
        for held in [Held::Off, Held::Outside] {
            let mut d = held_dialog(held, &["net"]);
            assert_eq!(d.limits_line().as_deref(), Some(OWN), "{held:?}");
            assert!(d.said().starts_with(&format!("{} {OWN} ", d.intro())));
            d.items.clear();
            assert_eq!(
                d.limits_line().as_deref(),
                Some(
                    "Foxglove runs as an ordinary program on your PC: what it does on its own \
                     (such as network, files, devices and sound) is not limited."
                )
            );
        }
        for raw in ["net", "files"] {
            assert_eq!(
                held_dialog(Held::Contained, &[raw])
                    .limits_line()
                    .as_deref(),
                Some(
                    "Windows keeps Foxglove off the network and away from your files. If you \
                     allow \u{201c}Use any network\u{201d} or \u{201c}Read and write your files\u{201d}, \
                     it runs as an ordinary program instead: then nothing it does on its own \
                     (such as network, files, devices, keys and sound) is limited."
                ),
                "{raw}"
            );
        }
        assert_eq!(
            held_dialog(Held::Contained, &["net.connect:host:1"])
                .limits_line()
                .as_deref(),
            Some(
                "Windows also keeps Foxglove off the network and away from your files, apart \
                 from its own folder."
            )
        );
        // The line speaks of what goes through Hideout: marked saved secrets don't change it.
        assert_eq!(
            held_dialog(Held::Off, &["secrets"])
                .limits_line()
                .as_deref(),
            Some(OWN)
        );
        let d = held_dialog(Held::Unsaid, &["net"]);
        assert_eq!(d.limits_line(), None);
        assert!(!d.said().contains("ordinary program") && !d.said().contains("Windows"));
    }

    /// #1529: an item whose switch doesn't limit it says why under its line and at the end of
    /// its name; the others read as they did.
    #[test]
    fn an_item_the_app_can_do_on_its_own_says_so() {
        for raw in [
            "net",
            "files",
            "device.hid:keyboard",
            "key.events",
            "net.connect:host:1",
        ] {
            let i = item(raw, Group::Sensitive, true, false);
            for held in [Held::Off, Held::Outside] {
                assert_eq!(
                    i.sub_line_with(held).as_deref(),
                    Some(NOT_LIMITED_ITEM),
                    "{raw}"
                );
                assert_eq!(
                    i.said_with(held),
                    format!(
                        "{}, not limited: the app can do this even if you don't allow it",
                        i.said()
                    )
                );
            }
            for held in [Held::Contained, Held::Unsaid] {
                assert_eq!(i.sub_line_with(held).as_deref(), i.sub_line(), "{raw}");
                assert_eq!(i.said_with(held), i.said());
            }
        }
        let i = item("facts.write:keyboard.*", Group::ShareStatus, false, false);
        assert_eq!(i.sub_line_with(Held::Off).as_deref(), i.sub_line());
        assert_eq!(i.said_with(Held::Off), i.said());
        // #1534: saved secrets read as limited only for an app known to run contained.
        let i = item("secrets", Group::Sensitive, true, false);
        for held in [Held::Off, Held::Outside, Held::Unsaid] {
            assert_eq!(
                i.sub_line_with(held).as_deref(),
                Some(NOT_LIMITED_ITEM),
                "{held:?}"
            );
            assert!(i.said_with(held).ends_with(NOT_LIMITED_ITEM_SAID));
        }
        assert_eq!(i.sub_line_with(Held::Contained).as_deref(), i.sub_line());
        assert_eq!(i.said_with(Held::Contained), i.said());
        // Whatever the setting says.
        for held in [Held::Unsaid, Held::Off, Held::Contained] {
            let i = item("ui.window", Group::MakeChanges, false, false);
            assert_eq!(i.sub_line_with(held).as_deref(), Some(NOT_LIMITED_ITEM));
        }
    }

    /// #1529: while a contained app has or asks for a device, every device item says Windows
    /// treats them as one.
    #[test]
    fn a_device_asked_marks_every_device_item() {
        let d = held_dialog(Held::Contained, &["device.hid:keyboard", "hid.raw"]);
        assert_eq!(d.held(), Held::ContainedDevices);
        for i in &d.items {
            let marked = i.raw.starts_with("device.hid:") || i.raw == "hid.raw";
            assert_eq!(
                i.sub_line_with(d.held()).as_deref() == Some(DEVICES_ITEM),
                marked,
                "{}",
                i.raw
            );
        }
        // Nothing asked or allowed: no device mark.
        let d = held_dialog(Held::Contained, &["net"]);
        assert_eq!(d.held(), Held::Contained);
    }

    /// #1534: an app that couldn't be checked says so, in the exact words, and nothing in the
    /// dialog or its rows reads as limited.
    #[test]
    fn an_unchecked_app_is_never_said_to_be_limited() {
        const ITEM: &str = "Couldn't check if the app can do this even if you don't allow it.";
        const THROUGH: &str = "Your choices limit what Foxglove does through Hideout.";
        for (held, line, row) in [
            (
                Held::Unchecked,
                "Hideout couldn't check whether what it does on its own (such as network, \
                 files, devices and sound) is limited. Restart your PC so Hideout can check again.",
                "Couldn't check if this is limited. Restart your PC so Hideout can check again.",
            ),
            (
                Held::UncheckedEarlier,
                "Hideout couldn't check an earlier copy of it, so that copy may not be limited. \
                 Restart your PC to end it.",
                "Couldn't check if this is limited. Restart your PC to end an earlier copy of \
                 Foxglove.",
            ),
        ] {
            let lists: [&[&str]; 3] = [&[], &["net"], &["device.hid:keyboard"]];
            for items in lists {
                let mut d = held_dialog(held, items);
                assert_eq!(d.held(), held);
                assert_eq!(d.limits_line(), Some(format!("{THROUGH} {line}")));
                assert!(!d.stays_local());
                assert!(!d.said().contains("Windows") && !d.said().contains("leaves this PC"));
                d.items.clear();
                assert_eq!(d.limits_line(), Some(format!("{THROUGH} {line}")));
            }
            for raw in [
                "net",
                "files",
                "secrets",
                "device.hid:keyboard",
                "key.events",
            ] {
                let i = item(raw, Group::Sensitive, true, false);
                assert_eq!(i.sub_line_with(held).as_deref(), Some(ITEM), "{raw}");
                assert_eq!(
                    i.said_with(held),
                    format!(
                        "{}, couldn't check if the app can do this even if you don't allow it",
                        i.said()
                    )
                );
            }
            // Only Hideout does this one: no mark.
            let i = item("provide:a.set", Group::MakeChanges, false, false);
            assert_eq!(i.sub_line_with(held).as_deref(), i.sub_line());
            let entry = |raw: &str| SectionItem {
                stream: None,
                raw: raw.into(),
                line: "Use any network".into(),
                group: Group::Sensitive,
                word: ItemWord::Allowed,
                answered: false,
            };
            let s = Section {
                id: "x".into(),
                name: "Foxglove".into(),
                items: vec![entry("net"), entry("provide:a.set")],
                allowed_on: None,
                history: Vec::new(),
                kept_void: None,
                keep: None,
                can_change: false,
                note: None,
                held,
                info_held: hideout_supervisor::contain::Held::Unsaid,
            };
            assert_eq!(s.row_line(&s.items[0]).as_deref(), Some(row));
            assert!(s
                .row_said(&s.items[0])
                .ends_with(&format!(", Allowed. {row}")));
            assert_eq!(s.row_line(&s.items[1]), None);
        }
    }

    /// #1529: the new words keep to the window's vocabulary.
    #[test]
    fn the_not_limited_words_use_app_and_name_no_mechanism() {
        let mut all = vec![
            NOT_LIMITED_ITEM.to_string(),
            NOT_LIMITED_ITEM_SAID.to_string(),
            row_not_limited("Gizmo"),
            DEVICES_ITEM.to_string(),
            DEVICES_ITEM_SAID.to_string(),
            UNCHECKED_ITEM.to_string(),
            UNCHECKED_ITEM_SAID.to_string(),
            ROW_UNCHECKED.to_string(),
            row_unchecked_earlier("Gizmo"),
        ];
        let lists: [&[&str]; 2] = [&[], &["net"]];
        for held in [
            Held::Off,
            Held::Outside,
            Held::Contained,
            Held::ContainedDevices,
            Held::Unchecked,
            Held::UncheckedEarlier,
        ] {
            for items in lists {
                let mut d = held_dialog(held, items);
                d.name = "Gizmo".into();
                all.push(d.limits_line().unwrap());
            }
        }
        for line in &all {
            let low = line.to_lowercase();
            for word in ["module", "hash", "grant", "sandbox", "contain", "microsoft"] {
                assert!(!low.contains(word), "{line:?} says {word:?}");
            }
        }
    }

    /// An app that asks for nothing: no "these 0 things", no "Allow none", no "each one".
    #[test]
    fn an_app_that_asks_for_nothing_reads_plainly() {
        let mut d = dialog();
        d.items.clear();
        assert_eq!(
            d.intro(),
            "Foxglove doesn't ask for anything. Nothing leaves this PC."
        );
        assert_eq!(d.allow_label(), "Allow");
        assert_eq!(
            d.binding_lines(),
            vec![
                "Only for this copy of Foxglove (the file above):".to_string(),
                "If this file changes or asks for something, Hideout asks again.".into(),
                "You can turn Foxglove off any time in Apps.".into(),
            ]
        );
        assert!(!d.has_all() && !d.everyday_shown());
        d.keep = Some(Keep::offered());
        assert_eq!(d.binding_lines()[1], "New builds here keep your OK.");
        assert_eq!(
            d.binding_lines()[2],
            "If it moves or asks for something, Hideout asks again."
        );
        d.path.clear();
        assert_eq!(d.binding_lines()[0], "Only for Foxglove in this place:");
        d.view.starts = true;
        assert_eq!(d.allow_label(), "Allow and start");
    }

    /// Safe mode (#1517): a copy that is open is left alone, and the dialog says so instead of
    /// the hand-over line. The button then never says "start".
    #[test]
    fn a_held_app_with_its_own_copy_open_has_the_held_line() {
        let mut d = dialog();
        assert_eq!(d.handover_line(), None);
        d.view.held_copy_open = true;
        assert_eq!(
            d.handover_line().as_deref(),
            Some(
                "Foxglove is open on its own right now. Safe mode is on, so Hideout won't close \
                 it or start it here. Close it yourself before you press Start normally."
            )
        );
        assert!(!d.allow_label().contains("start"), "{}", d.allow_label());
    }

    /// The administrator flag changes the hand-over line's words and nothing else; safe mode's
    /// line still wins, and without an open copy there is no line.
    #[test]
    fn a_copy_that_cannot_be_closed_has_the_administrator_line() {
        let mut d = dialog();
        d.view.cannot_close = true;
        assert_eq!(d.handover_line(), None);
        d.view.cannot_close = false;
        d.view.handover = true;
        let label = d.allow_label();
        assert_eq!(
            d.handover_line(),
            Some(crate::handover::dialog_line("Foxglove"))
        );
        d.view.cannot_close = true;
        assert_eq!(
            d.handover_line(),
            Some(crate::handover::admin_dialog_line("Foxglove"))
        );
        assert_eq!(d.allow_label(), label);
        d.view.held_copy_open = true;
        assert_eq!(
            d.handover_line(),
            Some(hideout_supervisor::words::held_copy_open("Foxglove"))
        );
    }

    /// One item is "1 thing" and "it"; a list with nothing ticked still says "Allow none".
    #[test]
    fn an_app_that_asks_for_one_thing_says_it_in_the_singular() {
        let mut d = dialog();
        d.items.truncate(2);
        d.items.remove(0);
        assert_eq!(
            d.intro(),
            "Foxglove asks for 1 thing. Each app that uses it still needs its own permission. \
             Nothing leaves this PC."
        );
        assert_eq!(d.allow_label(), "Allow 1");
        assert_eq!(
            d.binding_lines()[2],
            "You can turn it off any time in Apps, Foxglove."
        );
        d.items[0].checked = false;
        assert_eq!(d.allow_label(), "Allow none");
    }

    #[test]
    fn the_words_follow_the_plan() {
        let d = dialog();
        assert_eq!(d.title(), "Let Foxglove run in Hideout?");
        assert_eq!(
            d.intro(),
            "Foxglove asks for these 4 things. 1 can't be allowed. Each app that uses them \
             still needs its own permission. Nothing leaves this PC."
        );
        assert_eq!(d.allow_label(), "Allow 2");
        assert_eq!(d.all_label(), "All 2 other items");
        assert_eq!(
            d.binding_lines()[2],
            "You can turn each one off any time in Apps, Foxglove."
        );
        assert_eq!(
            keyboard_line("Foxglove", false),
            "Also let Foxglove handle your keyboard for other apps (off)"
        );
        // The counts agree: total, can't be allowed, the All box and the button.
        assert_eq!(d.items.len() - d.allowable().count(), 1);
        let mut n = dialog();
        n.items.push(item("net", Group::Sensitive, true, false));
        assert!(!n.intro().contains("Nothing leaves this PC."));
    }

    #[test]
    fn a_sensitive_item_counts_only_when_checked_and_understood() {
        let mut d = dialog();
        d.set_checked("key.events", true);
        assert_eq!(d.count(), 2, "checked but not understood");
        d.items[0].confirmed = true;
        assert_eq!(d.count(), 3);
        d.set_checked("key.events", false);
        assert!(!d.items[0].confirmed, "unchecking clears the understanding");
        let a = d.allowed();
        assert_eq!(a.chosen, ["provide:a.set", "provide:b.read"]);
        assert_eq!(a.declined, ["key.events"]);
        assert!(!a.keyboard);
    }

    #[test]
    fn nothing_checked_reads_allow_none_and_declines_everything_asked() {
        let mut d = dialog();
        d.toggle_all();
        assert_eq!(d.all_state(), All::None);
        assert_eq!(d.allow_label(), "Allow none");
        let a = d.allowed();
        assert!(a.chosen.is_empty());
        assert_eq!(a.declined.len(), 3);
        assert!(!a.declined.contains(&"modules.manage".to_string()));
    }

    #[test]
    fn the_all_box_skips_sensitive_items() {
        let mut d = dialog();
        d.toggle_all(); // both others were on: clears them
        assert!(!d.items[1].checked && !d.items[2].checked);
        d.toggle_all();
        assert!(!d.items[0].checked, "key.events stays off");
        assert!(d.items[1].checked && d.items[2].checked);
        d.toggle_all();
        assert!(!d.items[0].checked);
        // The user's own choice on a sensitive item is left alone, both ways.
        d.set_checked("key.events", true);
        d.items[0].confirmed = true;
        d.toggle_all();
        assert!(d.items[0].checked && d.items[0].confirmed);
        d.toggle_all();
        assert!(d.items[0].checked && d.items[0].confirmed);
        d.set_checked("key.events", false);
        d.toggle_all();
        assert!(!d.items[0].checked);
        // Unknown kinds arrive sensitive (describe) and stay off.
        d.items
            .push(item("what.is.this", Group::Sensitive, true, false));
        d.toggle_all();
        assert!(!d.items.last().unwrap().checked);
        d.toggle_all();
        assert!(!d.items.last().unwrap().checked);
        assert_eq!(d.all_label(), "All 2 other items");
        assert_eq!(d.all_state(), All::All);
    }

    #[test]
    fn allow_with_all_checked_grants_no_sensitive_without_understanding() {
        let mut d = dialog();
        d.toggle_all();
        d.toggle_all();
        d.items[0].checked = true; // checked by hand, not understood
        d.toggle_all();
        d.toggle_all();
        let a = d.allowed();
        assert_eq!(a.chosen, ["provide:a.set", "provide:b.read"]);
        assert_eq!(a.declined, ["key.events"]);
    }

    #[test]
    fn the_all_box_hides_with_no_other_items_and_reads_plain_without_sensitive() {
        let mut d = dialog();
        assert!(d.has_all());
        d.items.retain(|i| i.sensitive || !i.allowable);
        assert!(!d.has_all());
        d.toggle_all();
        assert!(!d.items[0].checked);
        let mut e = dialog();
        e.items.retain(|i| !i.sensitive);
        assert_eq!(e.all_label(), "All 2");
    }

    #[test]
    fn re_ask_before_items_stay_checked_and_the_all_box_counts_them() {
        let mut d = dialog();
        d.items[1].before = true;
        d.items[2].checked = false;
        assert!(d.items[1].checked && d.items[1].before);
        assert_eq!(d.all_state(), All::Some);
        d.toggle_all();
        assert!(d.items[1].checked && d.items[2].checked && !d.items[0].checked);
    }

    #[test]
    fn the_all_box_is_tri_state() {
        let mut d = dialog();
        assert_eq!(d.all_state(), All::All);
        d.set_checked("provide:b.read", false);
        assert_eq!(d.all_state(), All::Some);
        d.toggle_all();
        assert_eq!(d.all_state(), All::All);
        d.toggle_all();
        assert_eq!(d.all_state(), All::None);
    }

    /// An item a command asked for says so, after any other mark, in the words drawn on it.
    #[test]
    fn an_asked_item_says_asked_by_the_command() {
        let mut i = item("key.events", Group::Sensitive, true, false);
        assert!(!i.said().contains("asked by a command"));
        i.asked = true;
        assert_eq!(
            i.said(),
            "Sensitive: line of key.events, sensitive, asked by a command, not checked"
        );
        assert!(i.said().contains(&ASKED_MARK.to_lowercase()));
        i.new = true;
        assert!(i.said().contains(", new, asked by a command"));
    }

    /// An everyday item a command asked for is never left behind "Show", and the lines under
    /// the reason say what the mark means.
    #[test]
    fn an_asked_everyday_item_is_listed_and_explained() {
        let mut d = dialog();
        d.items = vec![
            item("hub.notify", Group::ShareStatus, false, true),
            item("screens.write", Group::ShareStatus, false, false),
        ];
        assert!(!d.everyday_shown() && d.before_lines().is_empty());
        d.items[1].asked = true;
        assert!(d.everyday_shown());
        assert_eq!(d.before_lines(), ASKED_LINES.map(String::from).to_vec());
        assert!(ASKED_LINES[0].contains(ASKED_MARK));
        d.items[0].before = true;
        assert_eq!(
            d.before_lines(),
            vec![BEFORE_LINES[0], ASKED_LINES[0], ASKED_LINES[1]]
        );
    }

    /// The Apps page line for a command's request gives no count: the dialog's own count is
    /// the true one.
    #[test]
    fn a_commands_request_line_gives_no_count() {
        let h = header(HeaderKind::Queued, "m", "Sample", Some((3, "")));
        assert_eq!(h.title, "A command asked for permissions for Sample");
        assert_eq!(h.body, QUEUED_BODY);
        assert!(!h.title.contains('3') && !h.body.contains('3'));
    }

    #[test]
    fn items_say_group_line_risk_and_state() {
        let mut d = dialog();
        assert_eq!(
            d.items[1].said(),
            "Make changes when an app asks: line of provide:a.set, checked"
        );
        d.items[0].checked = true;
        assert_eq!(
            d.items[0].said(),
            "Sensitive: line of key.events, sensitive, checked"
        );
        assert!(d.items[0]
            .confirm_line("Foxglove")
            .contains("see every key you press"));
        let gpu = item("provide:gpu.*", Group::Sensitive, true, false);
        assert_eq!(
            gpu.confirm_line("Gpu Helper"),
            "line of provide:gpu.*. This lets Gpu Helper see every AI request from every app, including what you type, and answer them."
        );
    }

    #[test]
    fn reasons_and_header_lines_use_the_exact_words() {
        let mut d = dialog();
        d.reason = Some(Reason::ListChanged);
        assert_eq!(d.reason_lines(), LIST_CHANGED);
        d.reason = Some(Reason::Void);
        assert_eq!(
            d.reason_lines(),
            ["Foxglove's app file is new or was moved since you allowed it."]
        );
        let h = header(HeaderKind::Changed, "foxglove", "Foxglove", None);
        assert_eq!(h.title, "Foxglove changed since you allowed it");
        assert_eq!(
            h.body,
            "Its app file is new or was moved, so Hideout stopped it until you allow it again."
        );
        let h = header(HeaderKind::Ask, "foxglove", "Foxglove", None);
        assert_eq!(
            h.body,
            "Until you allow it, Foxglove stays off. Allow turns it on."
        );
        let h = header(
            HeaderKind::Cli,
            "foxglove",
            "Foxglove",
            Some((13, "12 Nov 2026")),
        );
        assert_eq!(h.title, "Foxglove was allowed from the command line");
        assert_eq!(h.body, "13 permissions, 12 Nov 2026.");
        assert_eq!((h.review, h.dismiss), ("Review\u{2026}", "OK"));
        let none = header(
            HeaderKind::Cli,
            "example.app",
            "Example",
            Some((0, "12 Nov 2026")),
        );
        assert_eq!(none.body, "No permissions, 12 Nov 2026.");
    }

    #[test]
    fn a_changed_list_marks_new_items_and_names_the_dropped_ones() {
        let old = dialog();
        let mut now = dialog();
        now.items.retain(|i| i.raw != "provide:a.set");
        now.items
            .push(item("provide:c.set", Group::MakeChanges, false, true));
        now.reason = Some(Reason::ListChanged);
        now.mark_changes(&old);
        let new: Vec<_> = now
            .items
            .iter()
            .filter(|i| i.new)
            .map(|i| &i.raw[..])
            .collect();
        assert_eq!(new, ["provide:c.set"]);
        assert_eq!(now.removed, ["line of provide:a.set"]);
        let lines = now.reason_lines();
        assert_eq!(
            lines.last().unwrap(),
            "No longer asked: line of provide:a.set"
        );
        assert_eq!(lines.len(), 3);
    }

    #[test]
    fn the_status_line_shows_only_while_the_item_is_off() {
        let mk = |word| {
            vec![SectionItem {
                stream: None,
                raw: "facts.write:keyboard.*".into(),
                line: "Share status".into(),
                group: Group::ShareStatus,
                word,
                answered: false,
            }]
        };
        assert!(status_note("Foxglove", &mk(ItemWord::Allowed)).is_none());
        assert_eq!(
            status_note("Foxglove", &mk(ItemWord::Off)).as_deref(),
            Some("Foxglove can't share its status. Its tiles stay empty.")
        );
    }

    fn kept() -> PermDialog {
        PermDialog {
            keep: Some(Keep::offered()),
            ..dialog()
        }
    }

    fn refused(why: KeepCause) -> PermDialog {
        PermDialog {
            keep: Some(Keep::refused(why)),
            ..dialog()
        }
    }

    const CAUSES: [KeepCause; 4] = [
        KeepCause::Drive,
        KeepCause::Synced,
        KeepCause::SyncUnknown,
        KeepCause::OpenToOthers,
    ];

    #[test]
    fn the_dialog_has_no_keep_box_and_never_sends_one() {
        for d in [kept(), refused(KeepCause::Synced), dialog()] {
            assert!(!d.allowed().keep);
            assert!(!d.said().contains(KEEP_LABEL));
        }
    }

    #[test]
    fn an_allow_that_carries_says_so_in_its_binding_lines() {
        let d = kept();
        assert_eq!(
            d.binding_lines(),
            vec![
                "Only for Foxglove in this place (the file above):".to_string(),
                "New builds here keep all of it, Sensitive and keyboard too.".into(),
                "If it moves or asks for more, Hideout asks again.".into(),
                "You can turn each one off any time in Apps, Foxglove.".into(),
            ]
        );
        let mut nothing = kept();
        nothing.items.clear();
        assert_eq!(
            nothing.binding_lines(),
            vec![
                "Only for Foxglove in this place (the file above):".to_string(),
                "New builds here keep your OK.".into(),
                "If it moves or asks for something, Hideout asks again.".into(),
                "You can turn Foxglove off any time in Apps.".into(),
            ]
        );
        let with_args = PermDialog {
            args: vec!["-v".into()],
            ..kept()
        };
        assert_eq!(
            with_args.binding_lines()[0],
            "Only for Foxglove in this place (the file and arguments above):"
        );
    }

    #[test]
    fn an_allow_that_cannot_carry_says_why_and_what_to_do() {
        let want = [
            (
                "New builds ask again: this folder isn't on this PC's own drive.",
                "To skip that, move the app to a folder on this PC.",
            ),
            (
                "New builds ask again: this folder syncs with the cloud.",
                "To skip that, move the app to a folder that stays on this PC.",
            ),
            (
                "New builds ask again: Hideout couldn't check this folder.",
                "To skip that, press Allow again later.",
            ),
            (
                "New builds ask again: other accounts can change this folder.",
                "To skip that, move the app to a folder only you can change.",
            ),
        ];
        for (c, (why, next)) in CAUSES.into_iter().zip(want) {
            let l = refused(c).binding_lines();
            assert_eq!(l[0], "Only for this copy of Foxglove (the file above):");
            assert_eq!((l[1].as_str(), l[2].as_str()), (why, next));
            assert_eq!(l.len(), 4);
        }
    }

    #[test]
    fn a_void_after_a_kept_allow_says_what_changed() {
        let say = |c| {
            let mut d = kept();
            d.keep.as_mut().unwrap().void = Some(c);
            d.void_line()
        };
        assert_eq!(
            say(VoidCause::Moved),
            "Foxglove runs from a new place, so Hideout asks again."
        );
        assert_eq!(
            say(VoidCause::Arguments),
            "Foxglove runs with other arguments, so Hideout asks again."
        );
        assert_eq!(
            say(VoidCause::Folder),
            "Foxglove's folder changed, so Hideout asks again."
        );
        // No key before: today's words.
        assert_eq!(
            kept().void_line(),
            "Foxglove's app file is new or was moved since you allowed it."
        );
    }

    #[test]
    fn the_keep_words_use_the_exact_copy() {
        assert_eq!(file_of(r"C:\Apps\Fox\foxglove.exe"), "foxglove.exe");
        assert_eq!(KEEP_LABEL, "Keep my OK for new builds");
        assert_eq!(
            keep_helper("foxglove.exe"),
            "New builds of foxglove.exe here keep all of it, keyboard too."
        );
        assert_eq!(
            keep_helper_folder("foxglove.exe"),
            "New builds of foxglove.exe keep all but Sensitive and keyboard."
        );
        assert_eq!(
            keep_helper_off("Foxglove"),
            "New builds of Foxglove ask for your OK again."
        );
        assert_eq!(
            keep_off_note(Some("Foxglove")),
            "Off. A new build of Foxglove will need your OK again."
        );
        assert_eq!(
            keep_off_note(None),
            "Off. A new build of this app will need your OK again."
        );
        assert_eq!(keep_allow_first("Foxglove"), "Allow Foxglove first.");
        assert_eq!(
            keep_changed_open("Foxglove"),
            "Foxglove changed while you were choosing. Look at its list again, then choose."
        );
        assert_eq!(KEEP_CONFIRM_TITLE, "Keep your OK for new builds?");
        assert_eq!((KEEP_CONFIRM_OK, CANCEL), ("Keep my OK", "Cancel"));
        assert_eq!(earlier_label(4), "and 4 earlier");
    }

    #[test]
    fn the_history_says_the_time_and_what_waits() {
        assert_eq!(
            keep_history("17 Nov 2026, 20:40", 0),
            "New build on 17 Nov 2026, 20:40. Your OK stayed, except Sensitive and keyboard."
        );
        assert_eq!(
            keep_history("17 Nov 2026, 20:40", 2),
            "New build on 17 Nov 2026, 20:40. Your OK stayed, except Sensitive and keyboard; 2 \
             things wait for it."
        );
        assert_eq!(
            keep_history("17 Nov 2026, 20:40", 1),
            "New build on 17 Nov 2026, 20:40. Your OK stayed, except Sensitive and keyboard; 1 \
             thing waits for it."
        );
        let when = "17 Nov 2026, 20:40";
        assert_eq!(
            keep_void_line(VoidCause::Moved, when),
            "Moved or removed on 17 Nov 2026, 20:40. Keeping is now off."
        );
        assert_eq!(
            keep_void_line(VoidCause::Arguments, when),
            "Arguments changed on 17 Nov 2026, 20:40. Keeping is now off."
        );
        assert_eq!(
            keep_void_line(VoidCause::Folder, when),
            "Folder changed on 17 Nov 2026, 20:40. Keeping is now off."
        );
    }

    fn keep_row(state: KeepState) -> KeepRow {
        KeepRow {
            state,
            name: "Foxglove".into(),
            file: "foxglove.exe".into(),
            folder: r"C:\Apps\Fox".into(),
        }
    }

    #[test]
    fn the_keep_row_says_state_button_and_folder() {
        let on = keep_row(KeepState::On);
        assert_eq!((on.word(), on.button()), ("On", Some("Turn off")));
        assert_eq!(on.said(), r"Keep my OK for new builds, on, C:\Apps\Fox");
        assert_eq!(on.button_said(), Some("Turn off keep my OK for new builds"));
        assert_eq!(
            on.helper_lines(),
            ["New builds of foxglove.exe here keep all of it, keyboard too."]
        );
        let folder = keep_row(KeepState::OnFolder);
        assert_eq!((folder.word(), folder.button()), ("On", Some("Turn off")));
        assert_eq!(
            folder.helper_lines(),
            ["New builds of foxglove.exe keep all but Sensitive and keyboard."]
        );
        let off = keep_row(KeepState::Off);
        assert_eq!((off.word(), off.button()), ("Off", Some("Turn on\u{2026}")));
        assert_eq!(
            off.button_said(),
            Some("Turn on keep my OK for new builds, opens a confirm")
        );
        assert!(!off.button_said().unwrap().contains('\u{2026}'));
        assert_eq!(
            off.helper_lines(),
            ["New builds of Foxglove ask for your OK again."]
        );
        let no = keep_row(KeepState::Unavailable(keep_allow_first("Foxglove")));
        assert_eq!((no.word(), no.button()), ("Off", None));
        assert_eq!(no.helper_lines(), ["Allow Foxglove first."]);
        for c in CAUSES {
            // Held: still On, with Turn off, and the reason in place of the helper.
            let held = keep_row(KeepState::OnHeld(c));
            assert_eq!((held.word(), held.button()), ("On", Some("Turn off")));
            assert_eq!(held.helper_lines(), [c.why()]);
            assert!(held.said().ends_with(c.why()));
            // Blocked: Off, no button, the reason and what to do.
            let blocked = keep_row(KeepState::Blocked(c));
            assert_eq!((blocked.word(), blocked.button()), ("Off", None));
            assert_eq!(blocked.helper_lines(), [c.why(), c.next()]);
        }
    }

    #[test]
    fn the_keep_confirm_names_the_folder_and_what_it_means() {
        let c = KeepConfirm {
            id: "foxglove".into(),
            name: "Foxglove".into(),
            file: "foxglove.exe".into(),
            folder: r"C:\Apps\Fox".into(),
            code: "7f3a91c20b4e55d1".into(),
            error: None,
        };
        assert_eq!(
            c.line(),
            "New builds saved here as foxglove.exe get all you allowed."
        );
        assert_eq!(
            KEEP_CONFIRM_CARE,
            "Only do this for a folder where only you put apps."
        );
        assert_eq!(
            c.said(),
            format!("{} {KEEP_CONFIRM_CARE} C:\\Apps\\Fox", c.line())
        );
    }

    /// Every string of the feature uses the plain words (never "program", "hash", "grant",
    /// "follow", "bound", "module" or an id) and the lines the dialog and row show fit in 64
    /// bytes.
    #[test]
    fn the_keep_strings_keep_to_plain_words() {
        let when = "17 Nov 2026, 20:40";
        let mut all = vec![
            KEEP_LABEL.to_string(),
            KEEP_BINDING_2.into(),
            KEEP_BINDING_2_NOTHING.into(),
            KEEP_BINDING_3.into(),
            KEEP_BINDING_3_NOTHING.into(),
            KEEP_CONFIRM_TITLE.into(),
            KEEP_CONFIRM_OK.into(),
            KEEP_CONFIRM_CARE.into(),
            CANCEL.into(),
            KEEP_TURN_ON_SAID.into(),
            KEEP_TURN_OFF_SAID.into(),
            keep_helper("foxglove.exe"),
            keep_helper_folder("foxglove.exe"),
            keep_helper_off("Foxglove"),
            keep_confirm_line("foxglove.exe"),
            keep_off_note(Some("Foxglove")),
            keep_allow_first("Foxglove"),
            keep_press_change().into(),
            earlier_label(3),
        ];
        for c in CAUSES {
            all.push(c.why().into());
            all.push(c.next().into());
        }
        for v in [VoidCause::Moved, VoidCause::Arguments, VoidCause::Folder] {
            all.push(keep_void_line(v, when));
            let mut d = kept();
            d.keep.as_mut().unwrap().void = Some(v);
            all.push(d.void_line());
        }
        for t in &all {
            let l = t.to_lowercase();
            for bad in [
                "program", "hash", "grant", "follow", "bound", "sha", "module",
            ] {
                assert!(!l.contains(bad), "{bad:?} in {t:?}");
            }
        }
        // The spoken button names and the title, and lines that carry a date, are not bound.
        let spoken = [KEEP_CONFIRM_TITLE, KEEP_TURN_ON_SAID, KEEP_TURN_OFF_SAID];
        for t in all
            .iter()
            .filter(|t| !spoken.contains(&t.as_str()) && !t.contains(when))
        {
            assert!(t.len() <= 64, "{} bytes: {t:?}", t.len());
        }
    }

    /// The dialog's lines under the list, for the longest app name and file the plan allows
    /// (Foxglove and foxglove.exe, with and without arguments), fit in 64 bytes in every state.
    #[test]
    fn the_dialog_lines_fit_for_long_names_and_files() {
        let name = "Foxglove";
        for args in [Vec::<String>::new(), vec!["--serve".to_string()]] {
            let mut states = vec![kept(), dialog()];
            states.extend(CAUSES.iter().map(|c| refused(*c)));
            for mut d in states {
                d.name = name.into();
                d.path = r"C:\Apps\Foxoxglove.exe".into();
                d.args = args.clone();
                for n in [0usize, 3] {
                    d.items = (0..n)
                        .map(|i| item(&format!("net.out:h{i}"), Group::MakeChanges, false, true))
                        .collect();
                    for l in d.binding_lines() {
                        assert!(l.len() <= 64, "{} bytes: {l:?}", l.len());
                    }
                }
            }
        }
    }

    fn fr2_dialog(raws: &[(&str, bool)]) -> PermDialog {
        let mut d = dialog();
        d.items = raws
            .iter()
            .map(|(r, sens)| {
                let g = if *sens {
                    Group::Sensitive
                } else {
                    Group::MakeChanges
                };
                item(r, g, *sens, !*sens)
            })
            .collect();
        d
    }

    /// A dialog asking for one live stream of each class, as the registry describes them.
    fn stream_dialog() -> PermDialog {
        use ChannelClass::{Keys, Normal, Sensitive, Unknown};
        let stream = |raw: &str, class: ChannelClass, carries: &str| {
            let sensitive = class != Normal;
            let g = if sensitive {
                Group::Sensitive
            } else {
                Group::MakeChanges
            };
            ListItem {
                stream: Some(Stream {
                    class,
                    carries: carries.into(),
                    from: "Example Lights".into(),
                }),
                ..item(raw, g, sensitive, !sensitive)
            }
        };
        let mut d = dialog();
        d.items = vec![
            stream("channel.open:lights/a", Normal, "It carries: Colours"),
            stream(
                "channel.open:lights/b",
                Sensitive,
                "Sensitive. It carries: Names",
            ),
            stream(
                "channel.open:lights/c",
                Keys,
                "Sensitive. It carries: Every key",
            ),
            stream(
                "channel.open:lights/d",
                Unknown,
                "Sensitive. Unknown data from Example Lights. Hideout can't say what this \
                 stream carries.",
            ),
        ];
        d
    }

    #[test]
    fn a_live_stream_is_said_with_what_it_carries() {
        let d = stream_dialog();
        let said: Vec<String> = d.items.iter().map(|i| i.said()).collect();
        assert_eq!(
            said,
            [
                "Make changes when an app asks: line of channel.open:lights/a. It carries: \
                 Colours, checked",
                "Sensitive: line of channel.open:lights/b. Sensitive. It carries: Names, \
                 sensitive, not checked",
                "Sensitive: line of channel.open:lights/c. Sensitive. It carries: Every key, \
                 sensitive, not checked",
                "Sensitive: line of channel.open:lights/d. Sensitive. Unknown data from Example \
                 Lights. Hideout can't say what this stream carries, sensitive, not checked",
            ]
        );
        for i in &d.items {
            let carries = i.stream.as_ref().map(|s| s.carries.as_str());
            assert_eq!(i.sub_line_with(d.held()).as_deref(), carries, "{}", i.raw);
        }
    }

    #[test]
    fn a_live_stream_has_the_risk_words_of_its_class() {
        let mut d = stream_dialog();
        assert_eq!(d.items[0].group_risk_line("Foxglove"), None);
        for (i, risk) in [
            "This lets Foxglove receive everything this stream carries.",
            "This lets Foxglove see every key you press.",
            "This lets Foxglove receive whatever Example Lights sends on it.",
        ]
        .into_iter()
        .enumerate()
        {
            let item = &d.items[i + 1];
            assert_eq!(item.risk_line("Foxglove"), risk);
            assert_eq!(item.group_risk_line("Foxglove").as_deref(), Some(risk));
            assert_eq!(
                item.confirm_line("Foxglove"),
                format!("{}. {risk}", item.line)
            );
        }
        assert_eq!(
            d.capability_line().unwrap(),
            "Foxglove can: receive sensitive data from another app, see every key you press, \
             and receive unknown data from another app."
        );
        assert_eq!(
            d.sensitive_note(),
            "Hideout can't limit what Foxglove does with these."
        );
        // A keys stream and every key press are said once.
        let keys = d.items.remove(2);
        d.items = vec![item("key.events", Group::Sensitive, true, false), keys];
        assert_eq!(
            d.capability_line().unwrap(),
            "Foxglove can: see every key you press."
        );
    }

    #[test]
    fn a_sensitive_live_stream_is_only_set_by_hand_and_confirmed() {
        let mut d = stream_dialog();
        // The All box covers the normal stream alone.
        d.toggle_all();
        d.toggle_all();
        let checked: Vec<bool> = d.items.iter().map(|i| i.checked).collect();
        assert_eq!(checked[1..], [false, false, false]);
        for raw in ["b", "c", "d"] {
            d.set_checked(&format!("channel.open:lights/{raw}"), true);
        }
        for i in &d.items[1..] {
            assert!(
                i.checked && !i.counts(),
                "not before I understand: {}",
                i.raw
            );
        }
        for i in &mut d.items {
            i.confirmed = i.sensitive;
        }
        assert!(d.items[1..].iter().all(|i| i.counts()));
    }

    #[test]
    fn the_capability_line_is_built_from_the_asks_sensitive_first() {
        let d = fr2_dialog(&[
            ("files", false),
            ("net", true),
            ("device.hid:lighting", true),
            ("device.hid:keyboard", true),
        ]);
        assert_eq!(
            d.capability_line().unwrap(),
            "Foxglove can: use your keyboard and PC lights, use any network, and read and write your files."
        );
        let one = fr2_dialog(&[("net", true)]);
        assert_eq!(
            one.capability_line().unwrap(),
            "Foxglove can: use any network."
        );
        let two = fr2_dialog(&[("net", true), ("device.hid:keyboard", true)]);
        assert_eq!(
            two.capability_line().unwrap(),
            "Foxglove can: use your keyboard and use any network."
        );
        // Nothing to say, and a re-ask of new items only: no line.
        assert_eq!(fr2_dialog(&[("ui.window", false)]).capability_line(), None);
        let mut more = d.clone();
        more.reason = Some(Reason::More);
        assert_eq!(more.capability_line(), None);
    }

    /// #2031: a kept item that can't be allowed is counted, and every kept row says so.
    #[test]
    fn a_kept_item_that_cannot_be_allowed_is_counted_and_marked() {
        let never = |raw: &str| ListItem {
            stream: None,
            kept: true,
            allowable: false,
            reason: Some(REASON_NEVER.to_string()),
            group: Group::CantBeAllowed,
            ..item(raw, Group::CantBeAllowed, false, false)
        };
        let mut d = dialog();
        d.reach.held = Held::Off;
        d.items = vec![never("apps.list")];
        assert_eq!(
            d.intro(),
            "This version of Foxglove doesn't ask for anything. 1 thing from an earlier version can't be allowed. Hideout never allows it for Foxglove, so there is nothing to choose."
        );
        d.items.push(never("apps.watch"));
        assert!(d.intro().contains(" 2 things from an earlier version can't be allowed. Hideout never allows them for Foxglove,"));
        // The prefix match follows the registry's own words.
        assert!(
            REASON_OVERLAP.starts_with(OVERLAP_START) && !REASON_NEVER.starts_with(OVERLAP_START)
        );
        // A kept item another app already answers is not "never": it has its own next step.
        let overlap = ListItem {
            reason: Some(REASON_OVERLAP.to_string()),
            ..never("provide:overlay.shown")
        };
        let mut o = dialog();
        o.reach.held = Held::Off;
        o.items = vec![never("apps.list"), overlap.clone()];
        let said = o.intro();
        assert!(said.contains(" 1 thing from an earlier version can't be allowed. Hideout never allows it for Foxglove,"), "{said}");
        assert!(said.ends_with(" 1 thing from an earlier version is already answered by another app. To have Foxglove answer it, first turn it off for the other app on the Apps page."), "{said}");
        o.items = vec![
            overlap.clone(),
            ListItem {
                raw: "provide:b".into(),
                ..overlap
            },
        ];
        assert_eq!(
            o.intro(),
            "This version of Foxglove doesn't ask for anything. 2 things from an earlier version are already answered by another app. To have Foxglove answer them, first turn them off for the other app on the Apps page."
        );
        // The row's accessible text carries the same words as the visible label.
        let said = d.items[0].said();
        assert!(said.contains(&format!(", {}", EARLIER_MARK.to_lowercase())));
        assert!(!item("x", Group::ShareStatus, false, false)
            .said()
            .contains("earlier"));
        // No word the user doesn't use.
        for w in [
            "module", "plugin", "hash", "grant", "provider", "runner", "vendor", "token",
        ] {
            assert!(!d.intro().to_lowercase().contains(w), "{w}");
        }
    }

    /// #1570: items off from an earlier version are counted apart from what this one lists.
    #[test]
    fn the_intro_counts_items_from_an_earlier_version_apart() {
        let kept = |raw: &str| ListItem {
            stream: None,
            kept: true,
            ..item(raw, Group::ShareStatus, false, false)
        };
        let mut d = dialog();
        d.reach.held = Held::Off;
        let listed = "Foxglove asks for these 4 things. 1 can't be allowed.";
        let each = " Each app that uses them still needs its own permission.";
        assert_eq!(d.intro(), format!("{listed}{each}"));
        d.items.push(kept("facts.read:a.*"));
        assert_eq!(
            d.intro(),
            format!(
                "{listed} 1 more is off from an earlier version; you can still allow it.{each}"
            )
        );
        d.items.push(kept("facts.read:b.*"));
        let two = " 2 more are off from an earlier version; you can still allow them.";
        assert_eq!(d.intro(), format!("{listed}{two}{each}"));
        // One that can't be allowed any more is counted apart, with its next step (#2031).
        d.items.push(ListItem {
            stream: None,
            allowable: false,
            reason: Some(REASON_NEVER.to_string()),
            group: Group::CantBeAllowed,
            ..kept("facts.write:c.*")
        });
        let stuck = " 1 other from an earlier version can't be allowed. Hideout never allows it for Foxglove, so there is nothing to choose.";
        assert_eq!(d.intro(), format!("{listed}{two}{each}{stuck}"));
        // A version that lists nothing.
        d.items.retain(|i| i.kept && i.allowable);
        let none = "Foxglove doesn't ask for anything.";
        assert_eq!(
            d.intro(),
            format!(
                "{none} 2 things from an earlier version are off; you can still allow them.{each}"
            )
        );
        d.items.truncate(1);
        assert_eq!(
            d.intro(),
            format!(
                "{none} 1 thing from an earlier version is off; you can still allow it. Each app \
                 that uses it still needs its own permission."
            )
        );
        // One listed and one earlier are two things.
        d.items
            .push(item("facts.read:d.*", Group::ShareStatus, false, false));
        assert_eq!(
            d.intro(),
            format!(
                "Foxglove asks for 1 thing. 1 more is off from an earlier version; you can still \
                 allow it.{each}"
            )
        );
    }

    /// #1570: the note names each class of ask, and says "only" the listed ones just while a
    /// container holds the app to them.
    #[test]
    fn the_sensitive_note_names_what_each_class_of_ask_reaches() {
        let note = |held: Held, raws: &[&str]| {
            let asks: Vec<(&str, bool)> = raws.iter().map(|r| (*r, true)).collect();
            let mut d = fr2_dialog(&asks);
            d.reach.held = held;
            d.sensitive_note()
        };
        let only = "Hideout lets it reach only the addresses and ports you allow.";
        let open = "Hideout can't limit what it does with them.";
        let local: &[&str] = &[
            "net.connect:localhost:80",
            "net.connect:127.0.0.1:4455",
            "net.listen:udp:127.0.0.1:5568",
            "net.listen:tcp:127.0.0.1:47911",
        ];
        for &raw in local {
            assert_eq!(
                note(Held::Contained, &[raw]),
                format!("These let Foxglove reach other programs on this PC. {only}"),
                "{raw}"
            );
        }
        let remote = "net.connect:api.example.com:443";
        assert_eq!(
            note(Held::Contained, &[remote]),
            format!("These let Foxglove reach the servers listed here. {only}")
        );
        let both = [remote, local[0]];
        let what =
            "These let Foxglove reach the servers listed here and other programs on this PC.";
        assert_eq!(note(Held::Contained, &both), format!("{what} {only}"));
        assert_eq!(
            note(Held::Contained, &["net"]),
            format!("These let Foxglove reach any network directly. {open}")
        );
        for hw in ["device.hid:keyboard", "hid.raw"] {
            assert_eq!(
                note(Held::Contained, &[hw, local[0]]),
                format!(
                    "These let Foxglove reach your devices directly and other programs on this \
                     PC. {open}"
                )
            );
        }
        assert_eq!(
            note(Held::Contained, &["hid.raw", "net", remote, local[0]]),
            format!(
                "These let Foxglove reach your devices directly, any network directly, the \
                 servers listed here and other programs on this PC. {open}"
            )
        );
        // An app that runs as an ordinary program, or may after Allow, isn't held to the list.
        for held in [Held::Unsaid, Held::Off, Held::Outside, Held::Unchecked] {
            assert_eq!(note(held, &both), format!("{what} {open}"), "{held:?}");
        }
        assert_eq!(
            note(Held::Contained, &[remote, local[0], "files"]),
            format!("{what} {open}")
        );
    }

    /// #1570: what each network ask lets the app do, and "any network" covers other computers.
    #[test]
    fn the_network_asks_say_what_they_reach() {
        for (raw, words) in [
            ("net", "use any network"),
            (
                "net.connect:api.example.com:443",
                "connect to other computers",
            ),
            ("net.connect:*.example.com:*", "connect to other computers"),
            (
                "net.connect:localhost:80",
                "talk to other programs on this PC",
            ),
            (
                "net.connect:127.0.0.1:4455",
                "talk to other programs on this PC",
            ),
            (
                "net.listen:udp:127.0.0.1:5568",
                "talk to other programs on this PC",
            ),
            (
                "net.listen:tcp:127.0.0.1:47911",
                "talk to other programs on this PC",
            ),
            (
                "net.example",
                "do something Hideout can't describe in a line",
            ),
        ] {
            assert_eq!(can_phrase(raw, None), words, "{raw}");
        }
        let d = fr2_dialog(&[
            ("net", true),
            ("net.connect:api.example.com:443", true),
            ("net.connect:127.0.0.1:4455", true),
        ]);
        assert_eq!(
            d.capability_line().unwrap(),
            "Foxglove can: use any network and talk to other programs on this PC."
        );
        let scoped = fr2_dialog(&[("net.connect:api.example.com:443", true)]);
        assert_eq!(
            scoped.capability_line().unwrap(),
            "Foxglove can: connect to other computers."
        );
    }

    /// #1529: with no device or network among the asks, the note under the sensitive group says
    /// its one thing once.
    #[test]
    fn the_sensitive_note_without_devices_or_network_says_it_once() {
        let lists: [&[(&str, bool)]; 4] = [
            &[("key.events", true)],
            &[("ai.ask:chat", true)],
            &[("secrets.ref:token", true)],
            &[("provide:gpu.*", true), ("ui.window", false)],
        ];
        for list in lists {
            assert_eq!(
                fr2_dialog(list).sensitive_note(),
                format!(
                    "Hideout can't limit what {} does with these.",
                    fr2_dialog(list).name
                ),
                "{list:?}"
            );
        }
    }

    /// Every sensitive ask is in the line, whatever it is (no product list behind it).
    #[test]
    fn the_capability_line_covers_every_sensitive_ask() {
        for raw in [
            "device.hid:keyboard",
            "device.hid:lighting",
            "device.hid:vendor",
            "hid.raw",
            "key.events",
            "net",
            "net.example",
            "ai.ask:chat",
            "provide:gpu.*",
            "device.hid:something-new",
        ] {
            let d = fr2_dialog(&[(raw, true)]);
            let line = d.capability_line().unwrap_or_default();
            let want = match raw {
                "device.hid:keyboard" | "device.hid:lighting" => can_phrase(raw, None),
                _ => can_phrase(raw, None),
            };
            assert!(line.contains(want), "{raw}: {line}");
        }
        let d = fr2_dialog(&[
            ("device.hid:keyboard", true),
            ("device.hid:lighting", true),
            ("device.hid:vendor", true),
        ]);
        let line = d.capability_line().unwrap();
        assert!(
            line.contains("keyboard") && line.contains("PC lights") && line.contains("same maker")
        );
        // #1534: an item with no switch is nothing the app can do through Hideout.
        assert_eq!(
            fr2_dialog(&[("secrets.ref:token", true)]).capability_line(),
            None
        );
    }

    #[test]
    fn the_fr2_words_are_plain_and_name_no_product() {
        let mut d = fr2_dialog(&[
            ("device.hid:keyboard", true),
            ("device.hid:lighting", true),
            ("device.hid:vendor", true),
            ("net", true),
            ("files", false),
            ("facts.write:keyboard.*", false),
        ]);
        d.name = "Gizmo Keys".into();
        d.path = r"C:\Apps\Gizmo\gizmo.exe".into();
        let mut all = vec![
            d.capability_line().unwrap(),
            d.sensitive_note(),
            d.source_line().unwrap(),
            d.everyday_label(),
            d.title(),
            d.intro(),
            d.limits_line().unwrap(),
            "Hideout never allows this for this app, so there is nothing to choose.".to_string(),
            needs_ok_heading(4),
            ALLOW_AND_START.to_string(),
            SHOW.to_string(),
            HIDE.to_string(),
        ];
        for r in [
            "device.hid:keyboard",
            "device.hid:lighting",
            "device.hid:vendor",
            "net",
            "files",
        ] {
            all.push(can_phrase(r, None).to_string());
        }
        all.extend(d.binding_lines().iter().map(|l| l.to_string()));
        for text in &all {
            let l = text.to_lowercase();
            for bad in [
                "module",
                "manifest",
                "grant",
                "hash",
                "installed separately",
                "capability",
                "foxglove",
                "logitech",
                "vulpes",
            ] {
                assert!(!l.contains(bad), "{bad:?} in {text:?}");
            }
        }
        assert_eq!(
            d.source_line().unwrap(),
            "Not signed \u{b7} C:\\Apps\\Gizmo\\gizmo.exe"
        );
        assert_eq!(
            d.sensitive_note(),
            "These let Gizmo Keys reach your devices directly and any network directly. \
             Hideout can't limit what it does with them."
        );
        assert_eq!(needs_ok_heading(4), "These need your OK (4)");
        assert_eq!(everyday_label(17), "17 everyday items");
        assert_eq!(everyday_label(1), "1 everyday item");
    }

    #[test]
    fn allow_and_start_replaces_the_count_only_when_allow_starts_the_app() {
        let mut d = dialog();
        assert!(d.allow_label().starts_with("Allow "));
        d.view.starts = true;
        for i in d.items.iter_mut().filter(|i| i.sensitive) {
            i.checked = false;
        }
        assert!(d.allow_label().starts_with("Allow "));
        assert_ne!(
            d.allow_label(),
            "Allow and start",
            "a sensitive item is unticked"
        );
        for i in d.items.iter_mut().filter(|i| i.sensitive) {
            i.checked = true;
            i.confirmed = true;
        }
        assert_eq!(d.allow_label(), "Allow and start");
        for i in d.items.iter_mut() {
            i.checked = false;
        }
        assert_eq!(d.allow_label(), "Allow none");
    }

    #[test]
    fn the_everyday_items_start_collapsed_unless_something_in_them_must_be_seen() {
        let mut d = fr2_dialog(&[("screens.write", false), ("hub.notify", false)]);
        assert_eq!((d.everyday(), d.everyday_shown()), (2, false));
        d.view.everyday_open = true;
        assert!(d.everyday_shown());
        d.view.everyday_open = false;
        d.items[0].new = true;
        assert!(d.everyday_shown(), "a new item is never hidden");
    }
    // The whole command in the Allow dialog (#1452). Numbers are the UX plan's checklist.

    fn with_args(args: &[&str]) -> PermDialog {
        PermDialog {
            args: args.iter().map(|a| a.to_string()).collect(),
            ..dialog()
        }
    }

    /// How the spoken text begins: the intro, then the limits line.
    fn said_head(d: &PermDialog) -> String {
        format!("{} {}", d.intro(), d.limits_line().unwrap())
    }

    /// The dialog's spoken text as it was before the arguments were part of it.
    fn said_before(d: &PermDialog) -> String {
        let l = d.binding_lines();
        let (a, b, c) = (&l[0], &l[1], &l[2]);
        format!("{} {a} {} {b} {c}", said_head(d), d.path)
    }

    /// 1: an app without arguments has the dialog and the spoken text it had.
    #[test]
    fn an_app_without_arguments_adds_nothing_to_the_dialog() {
        let d = dialog();
        assert_eq!(d.args_heading(), None);
        assert!(d.args_drawn().is_empty() && !d.args_fold() && !d.args_note());
        assert_eq!(d.args_said(), None);
        assert_eq!(d.binding_text(), d.binding_lines());
        assert_eq!(
            d.binding_lines()[0],
            "Only for this copy of Foxglove (the file above):"
        );
        assert_eq!(d.said(), said_before(&d));
        let nothing = PermDialog {
            items: Vec::new(),
            ..dialog()
        };
        assert_eq!(nothing.said(), said_before(&nothing));
    }

    #[test]
    fn the_arguments_are_listed_under_the_path_one_per_line_in_quotes() {
        let d = with_args(&["--profile", "work files"]);
        assert_eq!(d.args_heading().as_deref(), Some("Runs with 2 arguments:"));
        assert_eq!(
            d.args_drawn(),
            ["\u{201c}--profile\u{201d}", "\u{201c}work files\u{201d}"]
        );
        assert!(!d.args_fold() && !d.args_note());
        assert_eq!(
            d.binding_lines()[0],
            "Only for this copy of Foxglove (the file and arguments above):"
        );
        let nothing = PermDialog {
            items: Vec::new(),
            ..with_args(&["-v"])
        };
        assert_eq!(
            nothing.args_heading().as_deref(),
            Some("Runs with 1 argument:")
        );
        assert_eq!(
            nothing.binding_lines()[0],
            "Only for this copy of Foxglove (the file and arguments above):"
        );
        // Spoken after the path, before the rest of the lines.
        let l = d.binding_lines();
        let (a, b, c) = (&l[0], &l[1], &l[2]);
        assert_eq!(
            d.said(),
            format!(
                "{} {a} {} Runs with 2 arguments: \u{201c}--profile\u{201d} \
                 \u{201c}work files\u{201d} {b} {c}",
                said_head(&d),
                d.path
            )
        );
    }

    /// 2: every argument can be reached, and all of them are always spoken.
    #[test]
    fn a_long_argument_list_shows_its_first_four_and_opens_to_all() {
        let mut d = with_args(&["a1", "a2", "a3", "a4", "a5", "a6"]);
        assert_eq!(d.args_heading().as_deref(), Some("Runs with 6 arguments:"));
        assert!(d.args_fold());
        assert_eq!(d.args_drawn().len(), ARGS_SHOWN);
        assert_eq!(d.args_drawn()[3], "\u{201c}a4\u{201d}");
        assert_eq!(show_all(d.args.len()), "Show all 6 arguments");
        let said = d.said();
        for a in &d.args {
            assert!(said.contains(&format!("\u{201c}{a}\u{201d}")), "{said}");
        }
        d.view.args_open = true;
        assert_eq!(d.args_drawn(), d.arg_lines());
        assert_eq!(d.args_drawn().len(), 6);
        assert_eq!(d.said(), said, "spoken the same, open or not");
        assert_eq!(SHOW_FEWER, "Show fewer");
        assert_eq!(d.args_link().as_deref(), Some("Show fewer"));
        d.view.args_open = false;
        assert_eq!(d.args_link().as_deref(), Some("Show all 6 arguments"));
        // Four fit without a link.
        let four = with_args(&["1", "2", "3", "4"]);
        assert!(!four.args_fold());
        assert_eq!(four.args_link(), None);
    }

    /// 3: nothing in an argument ends its quotes, breaks its line or turns its direction.
    #[test]
    fn an_argument_stays_inside_its_quotes_on_one_line() {
        for bad in [
            "a\u{201d} \u{201c}b",
            "a\" \"b",
            "line one\nline two\r\n\tthree",
            "abc\u{202e}exe.txt",
            "a\u{200b}b\u{2066}c\u{2069}",
            "x\u{0}y\u{1b}[31mz",
        ] {
            let d = with_args(&["ok", bad]);
            let line = d.arg_lines()[1].clone();
            let inner: String = {
                let mut c = line.chars();
                assert_eq!(c.next(), Some('\u{201c}'), "{line:?}");
                assert_eq!(c.next_back(), Some('\u{201d}'), "{line:?}");
                c.collect()
            };
            assert!(
                !inner.chars().any(|c| c.is_control()
                    || matches!(c, '"' | '\u{201c}' | '\u{201d}')
                    || hideout_contract::module::hidden_in_name(c)),
                "{bad:?} gives {line:?}"
            );
            assert!(d.args_note(), "{bad:?}");
            assert!(d.said().ends_with(&said_tail(&d)), "{bad:?}");
            assert!(d.args_said().unwrap().ends_with(ARGS_NOTE));
        }
        assert_eq!(arg_line("a\u{201d} \u{201c}b"), "\u{201c}a' 'b\u{201d}");
        assert_eq!(ARGS_NOTE, "Some characters can't be shown.");
        // Plain text, spaces included, is shown as written, with no note.
        let d = with_args(&["C:\\My Files\\a b.txt", "--x=1"]);
        assert_eq!(d.arg_lines()[0], "\u{201c}C:\\My Files\\a b.txt\u{201d}");
        assert!(!d.args_note());
        assert!(!d.said().contains(ARGS_NOTE));
    }

    fn said_tail(d: &PermDialog) -> String {
        d.binding_text()[1..].join(" ")
    }

    /// 4: a long argument is cut in the middle while the list is closed, so its end is seen;
    /// the cut says how many characters it leaves out, and the list opens to all of it.
    #[test]
    fn a_long_argument_is_cut_in_the_middle_and_can_be_seen_whole() {
        let long = format!(
            "{}{}",
            "a".repeat(40),
            "tail-of-41-characters-that-must-be-seen!!"
        );
        assert_eq!(long.chars().count(), 81);
        assert_eq!(shown_arg(&long), (long.clone(), false), "never cut here");
        assert!(arg_is_cut(&long));
        let head: String = long.chars().take(30).collect();
        let tail: String = long.chars().skip(81 - 28).collect();
        assert_eq!(
            arg_line_cut(&long),
            format!("\u{201c}{head}\u{2026}(23 more characters)\u{2026}{tail}\u{201d}")
        );
        assert_eq!(arg_line_cut(&long).chars().count(), ARG_MAX + 2);
        assert!(arg_line_cut(&long).ends_with("must-be-seen!!\u{201d}"));
        // What is shown and what is left out add up to the whole argument, at any length.
        for n in [81, 82, 100, 999, 1_000, 12_345, 400_000] {
            let arg: String = ('a'..='z').cycle().take(n).collect();
            let line = arg_line_cut(&arg);
            assert!(line.chars().count() <= ARG_MAX + 2, "{n}");
            let (start, rest) = line.split_once("\u{2026}(").expect("the cut");
            let (count, end) = rest
                .split_once(" more characters)\u{2026}")
                .expect("the count");
            let left_out: usize = count.parse().unwrap();
            let shown = start.chars().count() - 1 + end.chars().count() - 1;
            assert_eq!(shown + left_out, n, "{line}");
            assert!(arg.starts_with(&start[3..]) && arg.ends_with(&end[..end.len() - 3]));
        }
        let exact = "b".repeat(80);
        assert!(!arg_is_cut(&exact));
        assert_eq!(arg_line_cut(&exact), arg_line(&exact));

        // One cut argument is enough for the link, with fewer than five arguments.
        let mut d = with_args(&["--config", &long]);
        assert!(d.args_fold());
        assert_eq!(d.args_link().as_deref(), Some("Show whole arguments"));
        assert_eq!(
            d.args_drawn(),
            ["\u{201c}--config\u{201d}".to_string(), arg_line_cut(&long)]
        );
        // Spoken whole, open or not.
        let said = d.said();
        assert!(said.contains(&format!("\u{201c}{long}\u{201d}")), "{said}");
        assert!(!said.contains("more characters"), "{said}");
        d.view.args_open = true;
        assert_eq!(d.args_link().as_deref(), Some("Show fewer"));
        assert_eq!(
            d.args_drawn(),
            [
                "\u{201c}--config\u{201d}".to_string(),
                format!("\u{201c}{long}\u{201d}")
            ]
        );
        assert_eq!(d.said(), said);
        assert!(!d.args_note());

        // In a long list the opened view shows every argument whole.
        let mut many = with_args(&["1", "2", &long, "4", "5", &long]);
        assert_eq!(many.args_link().as_deref(), Some("Show all 6 arguments"));
        assert_eq!(many.args_drawn().len(), ARGS_SHOWN);
        assert_eq!(many.args_drawn()[2], arg_line_cut(&long));
        many.view.args_open = true;
        assert_eq!(many.args_drawn(), many.arg_lines());
        assert_eq!(many.args_drawn()[5], format!("\u{201c}{long}\u{201d}"));
    }

    /// An argument that is nothing but characters that are not drawn is not "empty".
    #[test]
    fn an_argument_of_unseen_characters_is_not_called_empty() {
        for unseen in [
            "\u{3164}",
            "\u{2800}\u{2800}",
            "\u{200b}\u{fe0f}",
            "\u{115f}\u{1160}\u{ffa0}",
        ] {
            let d = with_args(&["--name", unseen]);
            assert_eq!(
                d.arg_lines()[1],
                "\u{201c}\u{201d} (characters that can't be shown)",
                "{unseen:?}"
            );
            assert_eq!(d.args_drawn()[1], d.arg_lines()[1]);
            assert!(d.args_note(), "{unseen:?}");
            assert_eq!(
                d.args_said().as_deref(),
                Some(
                    "Runs with 2 arguments: \u{201c}--name\u{201d} characters that can't be \
                     shown Some characters can't be shown."
                ),
                "{unseen:?}"
            );
            assert!(!d.args_said().unwrap().contains("empty"));
        }
        // Inside other text they are dropped and the note says so.
        let d = with_args(&["a\u{3164}b"]);
        assert_eq!(d.arg_lines()[0], "\u{201c}ab\u{201d}");
        assert!(d.args_note());
    }

    /// 5: an empty argument is seen and spoken.
    #[test]
    fn an_empty_argument_is_shown_and_spoken() {
        let d = with_args(&["--name", "", "x"]);
        assert_eq!(d.arg_lines()[1], "\u{201c}\u{201d} (empty)");
        assert_eq!(
            d.args_said().as_deref(),
            Some("Runs with 3 arguments: \u{201c}--name\u{201d} empty \u{201c}x\u{201d}")
        );
        assert!(!d.args_note());
    }

    fn one_run(why: OneRun, path: &str, args: &[&str]) -> PermDialog {
        PermDialog {
            path: path.into(),
            one_run: Some(why),
            keep: None,
            ..with_args(args)
        }
    }

    /// 6 and 7: an app whose program runs whatever it is given is allowed for this run only;
    /// the lines name the file, say why and give the next step.
    #[test]
    fn a_one_run_app_says_its_ok_is_for_this_run_and_why() {
        let d = one_run(OneRun::Scripts, r"C:\Python312\python.exe", &["-m", "fox"]);
        assert_eq!(
            d.binding_text(),
            [
                "Your OK is for this run of Foxglove only:",
                "python.exe runs whatever it is given, so Hideout asks again each time \
                 Foxglove starts.",
                "To be asked only once, use a version of Foxglove that has its own program file.",
                "You can turn each one off any time in Apps, Foxglove.",
            ]
        );
        assert_eq!(
            d.said(),
            format!(
                "{} Your OK is for this run of Foxglove only: C:\\Python312\\python.exe Runs \
                 with 2 arguments: \u{201c}-m\u{201d} \u{201c}fox\u{201d} python.exe runs \
                 whatever it is given, so Hideout asks again each time Foxglove starts. To be \
                 asked only once, use a version of Foxglove that has its own program file. You \
                 can turn each one off any time in Apps, Foxglove.",
                said_head(&d)
            )
        );
        let w = one_run(
            OneRun::Windows,
            r"C:\Windows\System32\rundll32.exe",
            &["x.dll,Go"],
        );
        assert_eq!(
            w.binding_text()[1],
            "rundll32.exe is part of Windows and runs whatever it is given, so Hideout asks \
             again each time Foxglove starts."
        );
        for d in [&d, &w] {
            let said = d.said();
            assert!(
                !said.contains("this copy") && !said.contains(KEEP_LABEL),
                "{said}"
            );
            assert_eq!(
                d.binding_text()[0],
                "Your OK is for this run of Foxglove only:"
            );
            assert!(!d.allowed().keep);
        }
        // The same without arguments and for an app that asks for nothing.
        let bare = PermDialog {
            items: Vec::new(),
            ..one_run(OneRun::Scripts, r"C:\Tools\node.exe", &[])
        };
        assert_eq!(bare.binding_text().len(), 4);
        assert_eq!(
            bare.binding_text()[3],
            "You can turn Foxglove off any time in Apps."
        );
        // The file's name is untrusted text too: cleaned, and cut to 40 characters.
        let long = format!(r"C:\T\{}\u{{202e}}python.exe", "p".repeat(60))
            .replace("\\u{202e}", "\u{202e}");
        let file = shown_file(&long);
        assert_eq!(file.chars().count(), 40);
        assert!(file.ends_with("python.exe") && !file.contains('\u{202e}'));
    }

    /// 9: the control pipe's answer carries the dialog's facts.
    #[test]
    fn the_pipe_reply_for_a_one_run_app_says_what_the_dialog_says() {
        assert_eq!(
            one_run_reply(r"C:\Python312\python.exe"),
            "allowed for this run only; python.exe runs whatever it is given, so Hideout asks \
             again at the next start"
        );
    }

    /// 10: the new words keep to the window's vocabulary.
    #[test]
    fn the_new_lines_use_app_and_program_only() {
        let d = one_run(OneRun::Scripts, r"C:\Python312\python.exe", &["a\u{0}", ""]);
        let w = one_run(
            OneRun::Windows,
            r"C:\Windows\System32\cmd.exe",
            &["/c", "x"],
        );
        let plain = with_args(&["1", "2", "3", "4", "5"]);
        let mut all = vec![
            ARGS_NOTE.to_string(),
            SHOW_FEWER.to_string(),
            show_all(5),
            one_run_reply(&d.path),
            d.args_said().unwrap(),
            plain.args_said().unwrap(),
        ];
        all.extend(d.binding_text());
        all.extend(w.binding_text());
        all.extend(plain.binding_text());
        for line in &all {
            let low = line.to_lowercase();
            for word in ["module", "hash", "grant", "microsoft", "python ", "sha"] {
                assert!(!low.contains(word), "{line:?} says {word:?}");
            }
        }
    }

    fn raws<'a>(items: impl Iterator<Item = &'a ListItem>) -> Vec<&'a str> {
        items.map(|i| i.raw.as_str()).collect()
    }

    /// #1534: the items with no switch are a group of their own, still counted by the intro and
    /// left out of everything that speaks of a box.
    #[test]
    fn an_item_with_no_switch_is_in_no_box_count_or_confirm() {
        let mut d = dialog();
        d.items = vec![
            item("net", Group::Sensitive, true, false),
            item("provide:a.set", Group::MakeChanges, false, true),
            item("secrets.ref:vault", Group::Sensitive, true, false),
            item("ui.window", Group::MakeChanges, false, true),
            ListItem {
                stream: None,
                allowable: false,
                reason: Some(
                    "Hideout never allows this for this app, so there is nothing to choose.".into(),
                ),
                ..item("modules.manage", Group::CantBeAllowed, false, false)
            },
        ];
        assert_eq!(raws(d.no_switches()), ["secrets.ref:vault", "ui.window"]);
        assert_eq!(raws(d.switches()), ["net", "provide:a.set"]);
        assert_eq!(raws(d.group(Group::Sensitive)), ["net"]);
        assert_eq!(raws(d.group(Group::MakeChanges)), ["provide:a.set"]);
        assert_eq!(raws(d.group(Group::CantBeAllowed)), ["modules.manage"]);
        assert!(
            d.intro()
                .starts_with("Foxglove asks for these 5 things. 1 can't be allowed."),
            "{}",
            d.intro()
        );
        assert_eq!(d.sensitive_count(), 1);
        assert_eq!(d.everyday_label(), "1 everyday item");
        assert_eq!(d.all_label(), "All 1 other item");
        assert_eq!(
            d.capability_line().as_deref(),
            Some("Foxglove can: use any network.")
        );

        let ticked = |d: &PermDialog, raw: &str| {
            let i = d.items.iter().find(|i| i.raw == raw).unwrap();
            (i.checked, i.confirmed)
        };
        let untouched = |d: &PermDialog| {
            assert_eq!(ticked(d, "ui.window"), (true, false));
            assert_eq!(ticked(d, "secrets.ref:vault"), (false, false));
        };
        // All.
        assert_eq!(d.all_state(), All::All);
        d.toggle_all();
        assert_eq!(d.all_state(), All::None);
        untouched(&d);
        d.toggle_all();
        untouched(&d);
        // One item by name.
        d.set_checked("ui.window", false);
        d.set_checked("secrets.ref:vault", true);
        untouched(&d);
        // The group "I understand": the one sensitive box decides it.
        d.view.group_ack = Some(false);
        d.set_group_ack(true);
        untouched(&d);
        assert!(d.sensitive_decided());
        assert_eq!(d.count(), 2);
        d.set_checked("net", false);
        d.sync_group_ack();
        assert!(!d.group_understood());

        // No mark of theirs opens the everyday fold or explains itself over the list.
        for i in &mut d.items {
            if i.no_switch() {
                (i.new, i.before, i.asked) = (true, true, true);
            }
        }
        assert!(!d.everyday_forced() && !d.everyday_shown());
        assert!(d.before_lines().is_empty());

        // Alone, the saved-secret item makes no sensitive heading and no "can:" line.
        d.items.retain(|i| i.no_switch());
        assert_eq!(d.sensitive_count(), 0);
        assert!(!d.has_all());
        assert_eq!(d.capability_line(), None);

        // A changed list still marks one as new.
        let mut old = d.clone();
        old.items.retain(|i| i.raw != "ui.window");
        for i in &mut d.items {
            i.new = false;
        }
        d.mark_changes(&old);
        assert_eq!(raws(d.items.iter().filter(|i| i.new)), ["ui.window"]);
    }

    /// #1534: under a list with an item that has no switch, the lines promise a Turn off only
    /// for the items that have a box, and with no box they speak of no choices.
    #[test]
    fn the_lines_under_the_list_follow_how_many_items_have_a_box() {
        let with = |boxes: usize| {
            let mut d = dialog();
            d.items = ["provide:a.set", "provide:b.read"][..boxes]
                .iter()
                .map(|r| item(r, Group::MakeChanges, false, true))
                .collect();
            d.items
                .push(item("ui.window", Group::MakeChanges, false, true));
            d.items
                .push(item("secrets.ref:vault", Group::Sensitive, true, false));
            d
        };
        for (boxes, line) in [
            (
                2,
                "You can turn the other items off any time in Apps, Foxglove.",
            ),
            (
                1,
                "You can turn the other item off any time in Apps, Foxglove.",
            ),
            (0, "You can turn Foxglove off any time in Apps."),
        ] {
            let d = with(boxes);
            assert_eq!(d.binding_lines()[2], line);
            assert!(d.said().contains(line) && !d.said().contains("each one"));
            let run = PermDialog {
                one_run: Some(OneRun::Scripts),
                keep: None,
                ..with(boxes)
            };
            assert_eq!(run.binding_text().last().map(String::as_str), Some(line));
            assert!(run.said().contains(line) && !run.said().contains("each one"));
        }
        // A list of one such item, too.
        let mut one = with(0);
        one.items.truncate(1);
        assert_eq!(
            one.binding_lines()[2],
            "You can turn Foxglove off any time in Apps."
        );

        const ORDINARY: &str = "Foxglove runs as an ordinary program on your PC: what it does on \
             its own (such as network, files, devices and sound) is not limited.";
        const CONTAINED: &str = "Windows keeps Foxglove off the network and away from your \
             files, apart from its own folder.";
        for (held, line) in [
            (Held::Off, Some(ORDINARY)),
            (Held::Outside, Some(ORDINARY)),
            (Held::Contained, Some(CONTAINED)),
            (Held::ContainedDevices, Some(CONTAINED)),
            (
                Held::Unchecked,
                Some(
                    "Hideout couldn't check whether what Foxglove does on its own (such as \
                     network, files, devices and sound) is limited. Restart your PC so Hideout \
                     can check again.",
                ),
            ),
            (
                Held::UncheckedEarlier,
                Some(
                    "Hideout couldn't check an earlier copy of Foxglove, so that copy may not be \
                     limited. Restart your PC to end it.",
                ),
            ),
            (Held::Unsaid, None),
        ] {
            let mut d = with(0);
            d.reach.held = held;
            assert_eq!(d.limits_line().as_deref(), line, "{held:?}");
            assert!(!d.said().contains("Your choices"), "{held:?}");
            // With a box there are choices to speak of, as before.
            for boxes in [1, 2] {
                let mut d = with(boxes);
                d.reach.held = held;
                let mut plain = d.clone();
                plain.items.retain(|i| i.switchable());
                assert_eq!(d.limits_line(), plain.limits_line(), "{held:?} {boxes}");
            }
        }
    }

    /// A dialog the way the builder makes it: a network item nobody answered is information
    /// where the app runs as an ordinary program (#2062). `answered`: raws with a saved answer.
    fn info_dialog(held: Held, items: &[&str], answered: &[&str]) -> PermDialog {
        let mut d = held_dialog(held, items);
        d.items.drain(..d.items.len() - items.len());
        d.keyboard = None;
        for i in d.items.iter_mut() {
            i.info = i.allowable && held.network_info(&i.raw, answered.contains(&i.raw.as_str()));
        }
        d
    }

    const NET: &str = "net.connect:api.example.com:443";

    /// #2062: never answered, running as an ordinary program: a plain row, no box, no "I
    /// understand", not in the Sensitive count; Allow records it as allowed and counts it.
    #[test]
    fn a_network_item_never_answered_has_no_box_and_counts_in_allow() {
        for held in [Held::Off, Held::Outside] {
            let d = info_dialog(held, &[NET, "key.events"], &[]);
            let raws = |it: Vec<&ListItem>| it.iter().map(|i| i.raw.clone()).collect::<Vec<_>>();
            assert_eq!(raws(d.no_switches().collect()), [NET], "{held:?}");
            assert_eq!(raws(d.switches().collect()), ["key.events"], "{held:?}");
            // The Sensitive count and the group see only the item with a box.
            assert_eq!(d.sensitive_count(), 1);
            assert_eq!(d.group(Group::Sensitive).count(), 1);
            let i = d.items.iter().find(|i| i.raw == NET).unwrap();
            assert!(!i.switchable() && i.no_switch() && !i.counts());
            assert_eq!(i.sub_line_with(held).as_deref(), Some(NETWORK_INFO));
            assert_ne!(i.sub_line_with(held).as_deref(), Some(NOT_LIMITED_ITEM));
            // Ticking the boxes can't tick it; it has no box and is counted by Allow anyway.
            let mut d = d;
            d.set_checked("key.events", true);
            d.set_checked(NET, true);
            assert!(!d.items.iter().find(|i| i.raw == NET).unwrap().checked);
            // Allow records the row as allowed, and counts it.
            assert_eq!(d.count(), 1);
        }
    }

    /// #2062: Allow records the item as allowed (Hub: Q1). While such a row is
    /// shown the button never reads "Allow none".
    #[test]
    fn allow_records_a_network_info_item_as_allowed() {
        let d = info_dialog(Held::Off, &[NET], &[]);
        assert_eq!(d.allow_label(), ALLOW);
        let a = d.allowed();
        assert_eq!(a.chosen, [NET]);
        assert!(a.declined.is_empty());
        // With a box left empty the row is still recorded, so the button promises it: never
        // "Allow none" while an information row is shown.
        let mut d = info_dialog(Held::Off, &[NET, "key.events"], &[]);
        assert!(!d.allow_none());
        assert_eq!(d.allow_label(), "Allow 1");
        let a = d.allowed();
        assert_eq!(a.chosen, [NET]);
        assert_eq!(a.declined, ["key.events"]);
        // The mixed list: an information row and an unchecked AI-question box.
        let d2 = info_dialog(Held::Off, &[NET, "ai.ask:x"], &[]);
        assert_eq!(d2.allow_label(), "Allow 1");
        let a = d2.allowed();
        assert_eq!(
            (a.chosen, a.declined),
            (vec![NET.to_string()], vec!["ai.ask:x".to_string()])
        );
        // Without an information row the box left empty still reads "Allow none".
        let d2 = info_dialog(Held::Off, &["key.events", "ai.ask:x"], &[]);
        assert_eq!(d2.allow_label(), "Allow none");
        let d2 = info_dialog(Held::Contained, &[NET], &[]);
        assert_eq!(d2.allow_label(), "Allow none");
        // A counted item next to it: both go through.
        d.set_checked("key.events", true);
        d.items.iter_mut().for_each(|i| i.confirmed = true);
        let a = d.allowed();
        assert_eq!(a.chosen, [NET, "key.events"]);
        assert!(a.declined.is_empty());
    }

    /// #2062: a saved decline or grant keeps the box; the decline stays declined on Allow.
    #[test]
    fn an_answered_network_item_keeps_its_switch() {
        let d = info_dialog(Held::Off, &[NET], &[NET]);
        let i = &d.items[d.items.len() - 1];
        assert!(!i.info && i.switchable() && !i.no_switch());
        assert_eq!(d.sensitive_count(), 1);
        assert_eq!(
            i.sub_line_with(Held::Off).as_deref(),
            Some(NOT_LIMITED_ITEM)
        );
        // Unchecked (a saved decline): it goes back as declined.
        let a = d.allowed();
        assert!(!a.chosen.contains(&NET.to_string()));
        assert!(a.declined.contains(&NET.to_string()));
    }

    /// #2062: only an app that runs as an ordinary program; "Use any network", other items and
    /// rows that couldn't be checked keep their box.
    #[test]
    fn only_a_network_item_of_an_ordinary_program_is_information() {
        for held in [
            Held::Contained,
            Held::ContainedDevices,
            Held::Unchecked,
            Held::UncheckedEarlier,
            Held::Unsaid,
        ] {
            let d = info_dialog(held, &[NET], &[]);
            assert_eq!(d.no_switches().count(), 0, "{held:?}");
            assert!(d.items.iter().all(|i| !i.info), "{held:?}");
        }
        // A wildcard host or any port is a wide ask: it keeps its box.
        let wide = [
            "net.connect:*.com:*",
            "net.connect:*.example.com:*",
            "net.connect:example.com:*",
        ];
        let d = info_dialog(Held::Off, &wide, &[]);
        assert_eq!(d.no_switches().count(), 0);
        assert_eq!(d.switches().count(), 3);
        let d = info_dialog(
            Held::Off,
            &["net", "files", "net.listen:tcp:127.0.0.1:4455"],
            &[],
        );
        let infos: Vec<_> = d
            .items
            .iter()
            .filter(|i| i.info)
            .map(|i| i.raw.as_str())
            .collect();
        assert_eq!(infos, ["net.listen:tcp:127.0.0.1:4455"]);
        assert!(d.switches().any(|i| i.raw == "net") && d.switches().any(|i| i.raw == "files"));
    }

    /// #2062: the words of the information row and of the last line under the list, plain and in
    /// one place each; the capability line still names the network.
    #[test]
    fn the_network_information_words_are_plain_and_the_last_line_follows() {
        assert_eq!(
            NETWORK_INFO,
            "Uses the network. Hideout doesn't limit a program's own network use. Allow also lets it connect here through Hideout; you can turn that off later in Apps."
        );
        let line = turn_these_off("Gizmo");
        assert_eq!(line, "You can turn these off any time in Apps, Gizmo.");
        for text in [NETWORK_INFO.to_string(), line] {
            let low = text.to_lowercase();
            for word in [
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
                "sandbox",
                "contain",
                "microsoft",
            ] {
                assert!(!low.contains(word), "{text:?} says {word:?}");
            }
        }
        // The list with an information row ends with the line that is true for it.
        let mut d = info_dialog(Held::Off, &[NET], &[]);
        d.name = "Gizmo".into();
        assert_eq!(
            d.turn_off_line().as_deref(),
            Some("You can turn these off any time in Apps, Gizmo.")
        );
        // Allow records the connection, so the capability line still says it.
        assert!(d
            .capability_line()
            .unwrap()
            .contains("connect to other computers"));
        // With another item that has no switch, the old line stands.
        let mut d = held_dialog(Held::Off, &[NET, "ui.window"]);
        d.items.drain(..d.items.len() - 2);
        d.items[0].info = true;
        d.items[1].sensitive = false;
        let line = d.turn_off_line().unwrap();
        assert!(!line.contains("these"), "{line}");
        // A list with only an item that has no switch keeps its own line.
        let mut d = held_dialog(Held::Off, &["ui.window"]);
        d.items.drain(..d.items.len() - 1);
        d.items[0].sensitive = false;
        let line = d.turn_off_line().unwrap();
        assert!(
            line.contains("any time in Apps") && !line.contains("these"),
            "{line}"
        );
    }
}
