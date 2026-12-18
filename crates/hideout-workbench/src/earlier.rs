//! Earlier conversations (A3 S7): the conversations of the earlier Workbench (Thicket), listed
//! under **Earlier conversations** in the Workbench's list, opened read-only, and deleted
//! forever through the earlier Workbench itself.
//!
//! The Workbench never reads Thicket's files. It asks Thicket through the hub, as one app calls
//! another (contract §8.3; Thicket starts on a call, with no window):
//! - `vulpes.conversations.list {}`: `{conversations: [{id, title, updated, folder, running}],
//!   more}`, newest first;
//! - `vulpes.conversations.read {id, from}`: `{…, messages, next}`, paged by `next`;
//! - `vulpes.conversations.forget {id}`: `{removed, leftovers, gone}`.
//!
//! What must hold:
//! - **No polling.** The list is asked for when the app starts and when the Workbench page comes
//!   into sight (at most once per [`ASK_EVERY`]), a conversation when its page opens. Every call
//!   has a deadline ([`ANSWER_WITHIN`], above the hub's own 30 s), so nothing waits forever.
//! - **Honest states.** While asking, the group says so; when Thicket isn't installed or doesn't
//!   answer, the group says so with the next step. A conversation Thicket is still writing in
//!   carries the Working mark and says on its page that it shows what was saved so far.
//! - **Untrusted text.** Titles, folders, names and labels are plain text on one line, cut;
//!   message text is markdown in the hub's safe subset with control and direction characters
//!   written out ([`hideout_acp::visible`]).
//! - **Pictures are references.** Each path is checked on the disk before it is read or shown in
//!   File Explorer ([`crate::pictures`]): inside its own folder, no links. A thumbnail is made off
//!   the page's thread, one batch at a time, and sent once as an asset.
//! - **Delete forever** answers the hub's `ui.child.action` only when Thicket has answered (or
//!   after [`DELETE_WITHIN`]): `{}` when it is gone, else Thicket's own refusal, which already
//!   says what to do. Files still in use keep a line with **Try again** on the Workbench page.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::{
    code, ChildGroup, ChildOpened, ChildRow, Mark, RowAction, RpcError, UiAssetPut,
};
use hideout_acp::visible;
use hideout_contract::children::{ASK_BYTES, REASON_BYTES};
use serde_json::{json, Value};

use crate::pictures::{self, Refused, Thumb};

/// Thicket's methods.
pub const LIST: &str = "vulpes.conversations.list";
pub const READ: &str = "vulpes.conversations.read";
pub const FORGET: &str = "vulpes.conversations.forget";

/// The group's id in the list (folder groups are `f-…`).
pub const GROUP: &str = "earlier";
/// The id of a page's New button (a hub of contract 1.40 never sends a click for it).
pub const NEW_NODE: &str = "wb-new";
/// A row's id: `e-` and Thicket's 32 hex digits (the app's own are 32 hex digits alone).
pub const ROW: &str = "e-";
/// Rows listed at most: the rest of the list's 500 stay the app's own.
pub const ROWS: usize = 200;
/// The list is asked for at most this often when the page comes into sight.
pub const ASK_EVERY: Duration = Duration::from_secs(10);
/// A call Thicket hasn't answered by then counts as not answered (the hub fails it at 30 s).
pub const ANSWER_WITHIN: Duration = Duration::from_secs(40);
/// The hub's `ui.child.action` is answered by then at the latest (the hub waits 30 s).
pub const DELETE_WITHIN: Duration = Duration::from_secs(25);
/// Pages of one conversation read at most.
pub const READS: usize = 32;
/// A page's tree at most: the app's own page caps (service.rs).
pub const TREE_NODES: usize = 1_600;
pub const TREE_BYTES: usize = 200 * 1024;
/// One message's text in the tree, in bytes (the hub's text cap is 16 KiB).
pub const TEXT_BYTES: usize = 15_000;
/// Pictures drawn per message; the rest are counted.
pub const PICTURES_SHOWN: usize = 8;
/// Thumbnails made per page; pictures past it offer Show file.
pub const THUMBS: usize = 48;
/// Thumbnails made per run of the picture thread.
pub const BATCH: usize = 6;
/// Thumbnails remembered as sent, in bytes: below the hub's 64 MiB asset store, so a picture
/// the hub has let go of (oldest out first) is sent again when its page opens again.
const SENT_BYTES: usize = 48 * 1024 * 1024;
/// A batch of thumbnails not made by then is let go: its pictures offer Show file.
pub const THUMB_WITHIN: Duration = Duration::from_secs(30);
/// Batches let go before the app stops making thumbnails for this run.
const STUCK: u32 = 2;

pub mod words {
    //! The app's words for Thicket's conversations. The user knows the app by its name,
    //! Thicket (its installer, its window and its own refusals say so); "the AI app" once, where
    //! the Apps page is the place to act.
    pub const GROUP: &str = "Earlier conversations";
    pub const ASKING: &str = "Asking Thicket for its conversations\u{2026}";
    pub const NOT_INSTALLED: &str = "Thicket, the AI app, isn't installed or is too old to list \
                                     them. Install its newest version to read them here.";
    pub const NO_ANSWER: &str =
        "Thicket didn't answer. Open the Workbench page again in a few seconds to ask again.";
    pub const DENIED: &str =
        "Hideout didn't let the Workbench ask Thicket. Allow it on the Apps page.";
    pub const WORKING: &str = "Working";
    pub const UNTITLED: &str = "Untitled conversation";
    /// Thicket's title for a conversation it never named: looks like the New button here.
    pub const THICKET_NEW: &str = "New conversation";
    pub const DELETE: &str = "Delete";
    pub const DELETE_FOREVER: &str = "Delete forever";
    pub const FROM: &str = "This conversation is from Thicket and can only be read here. To go \
                            on, start a new conversation in the same folder.";
    /// The folder is shown but can't be used as it stands (cut, a network or odd form, gone or
    /// not openable), so no button keeps it: the way on is the list's New and the draft's own
    /// folder button.
    pub const FROM_PICK: &str = "This conversation is from Thicket and can only be read here. \
        To go on, press New conversation at the top of the list, then use Choose folder… \
        to pick the folder below.";
    /// The folder is shown but isn't there now (or can't be opened): the way on says so, and
    /// that Choose folder picks another.
    pub const FROM_GONE: &str = "This conversation is from Thicket and can only be read here. \
        Its folder is gone or can't be opened. To go on, press New conversation at the top \
        of the list, then use Choose folder… to pick another.";
    /// Thicket recorded no folder, so there is no "same folder" to go on in.
    pub const FROM_NONE: &str = "This conversation is from Thicket and can only be read here. \
        To go on, press New conversation at the top of the list.";
    pub const FOLDER: &str = "Folder";
    /// The page button under the folder when the folder can be used.
    pub const NEW_HERE: &str = "New conversation here";
    /// The answer to a plain press (an older hub draws the button without the new-page
    /// behaviour): this button can't work there, and where the working one is.
    pub const PRESS_NEW: &str =
        "This button needs a newer Hideout. Press New conversation at the top of the list instead.";
    pub const RUNNING: &str = "A reply is being written in this conversation now, so this page \
                               shows what was saved so far. Open it again later to see the rest.";
    pub const READING: &str = "Reading the conversation\u{2026}";
    pub const READ_UNREACHABLE: &str = "Couldn't reach Thicket to read this. Press Try again.";
    pub const READ_BROKEN: &str = "Thicket sent something Hideout can't read. Press Try again.";
    pub const EMPTY: &str = "This conversation has no messages.";
    pub const DROPPED: &str = "Earlier messages aren't shown here to keep the page quick. They \
                               are kept in Thicket.";
    pub const PARTIAL: &str = "This conversation is too long to show whole here. Its newest \
                               messages are shown; open it in Thicket to read the rest.";
    pub const CUT: &str =
        "This message is too long to show whole here. The rest is kept in Thicket.";
    pub const TRY_AGAIN: &str = "Try again";
    pub const SHOW_FILE: &str = "Show file";
    pub const GETTING: &str = "Getting the picture ready\u{2026}";
    pub const NOT_HERE: &str = "This picture isn't shown here to keep the page quick. Press Show \
                                file to see it in File Explorer.";
    pub const PICTURE: &str = "Picture";
    /// The hub's refusal of a delete (`data.reason`, at most 64 bytes).
    pub const DELETE_UNREACHABLE: &str =
        "Couldn't reach Thicket to delete this. Press Delete again.";
    pub const DELETE_SLOW: &str =
        "Thicket is slow to answer. If the row stays, press Delete again.";
    pub const DELETE_IN_USE: &str =
        "Its files are open in other apps. Close them, press Try again.";
    pub const DELETE_RUNNING: &str = "It's being deleted now. Wait a moment.";
    pub const DELETE_BROKEN: &str = "Couldn't delete it. Press Delete again.";

    /// A picture that couldn't be made small: Show file is beside it.
    pub fn unshown(name: &str) -> String {
        format!("{name} can't be shown here. Press Show file to see it in File Explorer.")
    }

    /// A picture whose file isn't there; `folder`: where it was, when known.
    pub fn missing(name: &str, folder: Option<&str>) -> String {
        match folder {
            Some(f) => format!(
                "Couldn't find the picture {name} in {f}. It may have been moved or deleted; \
                 search for it in File Explorer."
            ),
            None => format!(
                "Couldn't find the picture {name}. It may have been moved or deleted; look for it \
                 in File Explorer."
            ),
        }
    }

    /// A picture whose path leads elsewhere, or that Thicket couldn't place.
    pub fn outside(name: &str) -> String {
        format!(
            "This picture can't be shown here, because its file is a link or isn't in Thicket's \
             picture folder. Look for {name} in File Explorer."
        )
    }

    /// "{n} more pictures in this message aren't shown here."
    pub fn more_pictures(n: u64) -> String {
        if n == 1 {
            "1 more picture in this message isn't shown here. Open the conversation in Thicket \
             to see it."
                .into()
        } else {
            format!(
                "{n} more pictures in this message aren't shown here. Open the conversation in \
                 Thicket to see them."
            )
        }
    }

    /// The newest `n` are listed.
    pub fn more_listed(n: usize) -> String {
        format!("The newest {n} are listed. Older ones stay in Thicket.")
    }

    /// Thicket kept the conversation: files open in other apps.
    pub fn in_use(title: &str, n: u64) -> String {
        if n == 1 {
            format!(
                "\"{title}\" isn't deleted yet: 1 of its files is open in other apps. Close it \
                 there, then press Try again."
            )
        } else {
            format!(
                "\"{title}\" isn't deleted yet: {n} of its files are open in other apps. Close \
                 them there, then press Try again."
            )
        }
    }

    /// Try again didn't delete it either: the Workbench page's status.
    pub fn still_there(title: &str) -> String {
        format!("\"{title}\" still isn't deleted. The line below says what to do.")
    }

    /// Thicket deleted it but kept some files.
    pub fn kept_files(title: &str) -> String {
        format!(
            "\"{title}\" is deleted, but some of its files are still on this PC. Press Try again."
        )
    }

    /// Try again was pressed.
    pub fn deleting(title: &str) -> String {
        format!("Deleting \"{title}\"\u{2026}")
    }

    /// The row action's question.
    pub fn ask(title: &str, folder: Option<&str>) -> String {
        match folder {
            Some(f) => format!(
                "Delete \"{title}\" forever? Its messages and pictures are removed from this PC. \
                 Files in {f} stay as they are."
            ),
            None => format!(
                "Delete \"{title}\" forever? Its messages and pictures are removed from this PC."
            ),
        }
    }

    /// Show file didn't open File Explorer.
    pub fn no_explorer(path: &str) -> String {
        format!("Couldn't open File Explorer. The picture is at {path}.")
    }
}

// ---------------------------------------------------------------------------------------------
// What Thicket sends, read with care: every field may be missing or of the wrong type.

/// One row of Thicket's list.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub title: String,
    pub folder: Option<String>,
    /// The folder as a path, when it can be used as one.
    pub path: Option<String>,
    pub running: bool,
}

/// A conversation id as Thicket names it: 32 lowercase hex digits.
pub fn valid_id(id: &str) -> bool {
    crate::store::id_ok(id)
}

/// The child id of Thicket's conversation `id`.
pub fn child_id(id: &str) -> String {
    format!("{ROW}{id}")
}

/// Thicket's id of child `child`, if it is an earlier conversation's.
pub fn of_child(child: &str) -> Option<&str> {
    child.strip_prefix(ROW).filter(|id| valid_id(id))
}

/// One line of untrusted text, cut at `max` characters ("…" when cut).
pub fn line(s: &str, max: usize) -> String {
    crate::service::shown(s.lines().next().unwrap_or_default(), max)
}

fn title_of(v: &Value) -> String {
    let t = line(v.as_str().unwrap_or_default(), crate::service::TITLE_CHARS);
    if t.trim().is_empty() || t == words::THICKET_NEW {
        words::UNTITLED.into()
    } else {
        t
    }
}

/// The folder as a path to start a new conversation in: only as Thicket sent it whole (no
/// control or format character, not cut).
fn path_of(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|f| !f.trim().is_empty() && f.len() <= 1000 && f.chars().all(|c| !c.is_control()))
        .filter(|f| visible::visible(f, true) == *f)
        .map(str::to_string)
}

fn folder_of(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|f| !f.trim().is_empty())
        .map(|f| line(f, 400))
}

fn row(v: &Value) -> Option<Row> {
    let id = v["id"].as_str().filter(|id| valid_id(id))?;
    Some(Row {
        id: id.into(),
        title: title_of(&v["title"]),
        folder: folder_of(&v["folder"]),
        path: path_of(&v["folder"]),
        running: v["running"] == true,
    })
}

/// A picture of a message, as Thicket names it.
#[derive(Clone, Debug, PartialEq)]
pub struct PicRef {
    pub name: String,
    pub label: String,
    pub path: Option<PathBuf>,
}

/// One message of a conversation.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub index: u64,
    pub who: String,
    pub text: String,
    pub cut: bool,
    pub more: u64,
    pub pictures: Vec<PicRef>,
}

/// The longest start of `s` of at most `max` bytes.
fn cut_bytes(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn message(v: &Value) -> Option<Message> {
    let index = v["index"].as_u64()?;
    let user = v["role"] == "user";
    let who = line(v["who"].as_str().unwrap_or_default(), 40);
    let who = if who.trim().is_empty() {
        if user { "You" } else { "Claude" }.to_string()
    } else {
        who
    };
    let raw = visible::visible(v["text"].as_str().unwrap_or_default(), true);
    let text = cut_bytes(&raw, TEXT_BYTES).to_string();
    let cut = v["cut"] == true || text.len() < raw.len();
    let all: Vec<PicRef> = v["pictures"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| PicRef {
            name: line(p["name"].as_str().unwrap_or_default(), 120),
            label: line(p["label"].as_str().unwrap_or_default(), 120),
            path: p["path"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() < 1024)
                .map(PathBuf::from),
        })
        .collect();
    let more =
        v["pictures_more"].as_u64().unwrap_or(0) + all.len().saturating_sub(PICTURES_SHOWN) as u64;
    Some(Message {
        index,
        who,
        text,
        cut,
        more,
        pictures: all.into_iter().take(PICTURES_SHOWN).collect(),
    })
}

/// A refusal's own words (`data.reason`), on one line.
fn reason(e: &RpcError) -> Option<String> {
    e.data
        .as_ref()
        .and_then(|d| d["reason"].as_str())
        .map(|r| line(r, 120))
        .filter(|r| !r.trim().is_empty())
}

/// Thicket can't be asked: not installed, not running, busy, or no answer in time.
fn unreachable(e: &RpcError) -> bool {
    matches!(e.code, code::METHOD_NOT_FOUND | 2 | 3 | 4)
}

fn refused(reason: &str) -> RpcError {
    RpcError::refused(code::BACKEND, "refused", cut_bytes(reason, REASON_BYTES))
}

// ---------------------------------------------------------------------------------------------
// What the app is doing with Thicket.

/// A call to Thicket.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    List,
    Read { id: String, from: u64, gen: u64 },
    Forget { id: String },
}

impl Ask {
    pub fn method(&self) -> &'static str {
        match self {
            Ask::List => LIST,
            Ask::Read { .. } => READ,
            Ask::Forget { .. } => FORGET,
        }
    }

    pub fn params(&self) -> Value {
        match self {
            Ask::List => json!({}),
            Ask::Read { id, from, .. } => json!({"id": id, "from": from}),
            Ask::Forget { id } => json!({"id": id}),
        }
    }
}

/// The list as last heard.
#[derive(Clone, Debug, PartialEq)]
pub enum Listed {
    /// Not asked yet: no group.
    NotAsked,
    /// Asked, no answer yet.
    Asking,
    /// Answered.
    Rows,
    /// Not answered, with the group's note.
    Failed(String),
}

/// A picture on a page.
#[derive(Clone, Debug, PartialEq)]
pub enum PicState {
    /// Its thumbnail is being made.
    Waiting,
    /// Drawn from the asset `hash`.
    Shown {
        hash: String,
        width: u32,
        height: u32,
    },
    /// A line instead; with Show file when the file may be opened.
    Line { words: String, show_file: bool },
}

#[derive(Clone, Debug, PartialEq)]
enum Status {
    Reading,
    Done,
    /// The read cap was reached with more to read.
    Partial,
    /// Words and Try again.
    Failed(String),
}

struct Page {
    gen: u64,
    title: String,
    folder: Option<String>,
    /// The folder as a path, when it can be used as one (its group id comes from it).
    path: Option<String>,
    running: bool,
    /// The messages kept, oldest first, each with its pictures' states.
    msgs: Vec<(Message, Vec<PicState>)>,
    /// Older messages were left out to fit the page.
    dropped: bool,
    reads: usize,
    status: Status,
    /// Show file couldn't open File Explorer: the line says where the picture is.
    note: Option<String>,
    /// A plain press of the page's New button reached the app: the line says where the
    /// working one is.
    hint: bool,
    /// (when drawn last) The folder could be used as drawn last (a usable path that is a folder now): the page
    /// has the New conversation here button. The press checks again.
    usable: bool,
    /// The folder is a plain path but not there now, or the disk won't open it.
    gone: bool,
}

/// What [`here_folder`] found for the folder of an earlier conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Here {
    /// A folder that exists, written the way it will be used.
    Usable(String),
    /// Not a plain folder path on a drive letter (a network, device or odd form); the disk was
    /// not asked.
    NotAPath,
    /// Not there (or not a folder) now.
    Gone,
    /// There may be one, but the disk won't say (not allowed, not ready).
    CantOpen,
}

/// Names Windows keeps for devices; with or without an extension they are not folders.
const DEVICES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];

/// Whether `name` (one path component) is a device name: `CON`, `nul.txt`, `COM1`, `LPT9`,
/// `COM\u{b9}`, in any case.
fn device_name(name: &str) -> bool {
    // Windows drops spaces before the dot too: `CON .txt` is the device.
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_uppercase();
    if DEVICES.contains(&stem.as_str()) {
        return true;
    }
    let mut it = stem.chars();
    let head: String = it.by_ref().take(3).collect();
    matches!(head.as_str(), "COM" | "LPT")
        && matches!(it.next(), Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'))
        && it.next().is_none()
}

/// Whether `path` is a plain absolute folder path on a drive letter, judged from its text alone:
/// no disk, network or system call. The shape rules (#1774): written whole (`path_of`'s
/// rules), `X:\` or `X:/` first, no `..` or `.`, no `~` short name, no `:` after the drive
/// letter (a data stream), no component that ends in a dot or a space or holds a character
/// Windows doesn't allow in names, no device name, and no empty component but a last one.
/// `\\server\share`, `\\?\C:\` and `\\.\` forms, `C:proj` and `\proj` all fail the first rule.
fn plain_path(path: &str) -> bool {
    let whole = !path.trim().is_empty()
        && path.len() <= 1000
        && path.chars().all(|c| !c.is_control())
        && visible::visible(path, true) == path;
    if !whole {
        return false;
    }
    let b = path.as_bytes();
    if !(b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/'))
    {
        return false;
    }
    // The std rules too: no `..`, no `~`, only a plain drive (also true of every other prefix).
    if foxglove_plugin::hideout::odd_path(Path::new(path)) {
        return false;
    }
    let rest = &path[3..];
    let rest = rest.strip_suffix(['\\', '/']).unwrap_or(rest);
    if rest.is_empty() {
        return true;
    }
    rest.split(['\\', '/']).all(|c| {
        !c.is_empty()
            && c != "."
            && c != ".."
            && !c.ends_with(['.', ' '])
            && !c.contains(['~', ':', '<', '>', '"', '|', '?', '*'])
            && !device_name(c)
    })
}

/// Whether the folder `path` can start a conversation, as it is now: the shape first (text
/// only, so a hostile folder can't make the app reach a network share or a device), then one
/// `metadata` call, and only on a fixed drive of this PC (a question to Windows about the drive,
/// no network traffic: a dead mapped drive can't hold the app up; such a folder is picked with
/// Choose folder). A junction or link to a folder is followed, the same as for a folder picked
/// with Choose folder.
pub fn here_folder(path: &str) -> Here {
    here_core(path, crate::pictures::fixed_drive, |p| {
        std::fs::metadata(p).map(|m| m.is_dir())
    })
}

/// [`here_folder`] on a fixed drive, with the disk call given.
#[cfg(test)]
pub(crate) fn here_with(path: &str, is_dir: impl FnOnce(&Path) -> std::io::Result<bool>) -> Here {
    here_core(path, |_| true, is_dir)
}

/// [`here_folder`] with the drive question and the disk call given, so a test can see that they
/// are not made for a shape that fails, nor the disk for a drive that isn't fixed.
pub(crate) fn here_core(
    path: &str,
    fixed: impl FnOnce(&Path) -> bool,
    is_dir: impl FnOnce(&Path) -> std::io::Result<bool>,
) -> Here {
    if !plain_path(path) {
        return Here::NotAPath;
    }
    if !fixed(Path::new(path)) {
        return Here::NotAPath;
    }
    match is_dir(Path::new(path)) {
        // Windows takes `/` for `\`: one way of writing it, so one group in the list.
        Ok(true) => Here::Usable(path.replace('/', "\\")),
        Ok(false) => Here::Gone,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Here::Gone,
        Err(_) => Here::CantOpen,
    }
}

/// A thumbnail to make.
struct Job {
    page: String,
    gen: u64,
    index: u64,
    k: usize,
    path: PathBuf,
}

/// A picture on a page: the page, its generation, the message's index and the picture's.
type PicAt = (String, u64, u64, usize);

/// What came of one thumbnail.
#[derive(Debug)]
pub enum Got {
    Thumb(Thumb),
    Refused(Refused),
    /// Read, but not a picture the app can make small.
    NotShown,
}

/// From a background thread to the app's loop.
#[derive(Debug)]
pub enum Made {
    /// A batch of thumbnails (`batch`: which one).
    Thumbs {
        batch: u64,
        results: Vec<(String, u64, u64, usize, Got)>,
    },
    /// Show file on picture `k` of message `index` of page `page` (`gen`): Ok(true) File
    /// Explorer opened, Ok(false) it didn't, or why the file isn't shown.
    Shown {
        page: String,
        gen: u64,
        index: u64,
        k: usize,
        outcome: Result<bool, Refused>,
    },
}

/// A delete waiting for Thicket.
struct Deleting {
    /// The hub's `ui.child.action` call, until it is answered.
    reply: Option<Value>,
    /// When the hub's call must be answered.
    by: Option<Instant>,
    title: String,
}

/// A delete Thicket couldn't finish: a line on the Workbench page with Try again.
#[derive(Clone, Debug, PartialEq)]
pub struct Leftover {
    pub id: String,
    pub title: String,
    pub words: String,
}

/// What the service does next for the earlier conversations.
#[derive(Debug, PartialEq)]
pub enum Effect {
    /// Send the list again.
    List,
    /// The page of child `e-<id>`: its title and tree.
    Set {
        id: String,
        title: String,
        tree: Value,
    },
    /// Child `e-<id>` is gone: close its tabs.
    Gone(String),
    /// Answer the hub's call `id`.
    Reply(Value, Result<Value, RpcError>),
    /// The Workbench page's line about the last delete, and its tone.
    Status(String, &'static str),
    /// The Workbench page changed (a leftover line came or went).
    Workbench,
    /// Show file: check `path` again for conversation `page` off the app's thread, then show it
    /// in File Explorer; the outcome comes back as [`Made::Shown`].
    Show {
        page: String,
        gen: u64,
        index: u64,
        k: usize,
        path: PathBuf,
    },
}

/// The earlier conversations: the list, the open pages, the deletes and the thumbnails.
pub struct Earlier {
    pub listed: Listed,
    rows: Vec<Row>,
    more: bool,
    asked_at: Option<Instant>,
    asks: Vec<Ask>,
    inflight: HashMap<i64, (Ask, Instant)>,
    pages: HashMap<String, Page>,
    gen: u64,
    deleting: HashMap<String, Deleting>,
    leftovers: Vec<Leftover>,
    jobs: VecDeque<Job>,
    /// The batch being made: its number, its pictures, and when it is let go.
    thumbing: Option<(u64, Vec<PicAt>, Instant)>,
    batch: u64,
    /// Batches let go; at [`STUCK`], no more thumbnails this run.
    stuck: u32,
    /// Show file checks running.
    showing: usize,
    /// The list was empty with nothing more: the page coming into sight doesn't ask again.
    nothing: bool,
    assets: Vec<UiAssetPut>,
    /// Hashes sent, oldest first, with their sizes ([`SENT_BYTES`] in all at most).
    sent: VecDeque<(String, usize)>,
    effects: Vec<Effect>,
}

impl Default for Earlier {
    fn default() -> Self {
        Self::new()
    }
}

impl Earlier {
    pub fn new() -> Earlier {
        Earlier {
            listed: Listed::NotAsked,
            rows: Vec::new(),
            more: false,
            asked_at: None,
            asks: Vec::new(),
            inflight: HashMap::new(),
            pages: HashMap::new(),
            gen: 0,
            deleting: HashMap::new(),
            leftovers: Vec::new(),
            jobs: VecDeque::new(),
            thumbing: None,
            batch: 0,
            stuck: 0,
            showing: 0,
            nothing: false,
            assets: Vec::new(),
            sent: VecDeque::new(),
            effects: Vec::new(),
        }
    }

    /// The folder Thicket recorded for the open page `id`, as sent whole: `None` when the app
    /// has no such page (not read yet, or closed), `Some(None)` when it recorded none. The
    /// press of that page's New conversation here button looks the folder up here, never in
    /// what the hub sends.
    pub fn page_path(&self, id: &str) -> Option<Option<&str>> {
        self.pages.get(id).map(|p| p.path.as_deref())
    }

    /// The rows as last heard.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The lines a failed delete left on the Workbench page.
    pub fn leftovers(&self) -> &[Leftover] {
        &self.leftovers
    }

    /// What the service does next, oldest first.
    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    /// The calls to send now.
    pub fn take_asks(&mut self) -> Vec<Ask> {
        std::mem::take(&mut self.asks)
    }

    /// The thumbnails to send now (`ui.asset.put`), each once.
    pub fn take_assets(&mut self) -> Vec<UiAssetPut> {
        std::mem::take(&mut self.assets)
    }

    /// Call `ask` went out as request `id`.
    pub fn sent(&mut self, id: i64, ask: Ask, now: Instant) {
        self.inflight.insert(id, (ask, now + ANSWER_WITHIN));
    }

    fn asking(&self, what: impl Fn(&Ask) -> bool) -> bool {
        self.asks.iter().any(&what) || self.inflight.values().any(|(a, _)| what(a))
    }

    /// Asks Thicket for its list, unless it is being asked or was asked within [`ASK_EVERY`]
    /// (`force`: whenever none is being asked).
    pub fn ask_list(&mut self, now: Instant, force: bool) {
        if self.asking(|a| *a == Ask::List) || (!force && self.nothing) {
            return;
        }
        if !force
            && self
                .asked_at
                .is_some_and(|at| now.duration_since(at) < ASK_EVERY)
        {
            return;
        }
        self.asked_at = Some(now);
        self.asks.push(Ask::List);
        // Rows already listed stay while they are asked for again.
        if (self.listed != Listed::Rows || self.rows.is_empty()) && self.listed != Listed::Asking {
            self.listed = Listed::Asking;
            self.effects.push(Effect::List);
        }
    }

    /// The group of the list, if there is something to say: rows, or why there are none.
    pub fn group(&self) -> Option<ChildGroup> {
        let note = match &self.listed {
            Listed::NotAsked => return None,
            Listed::Asking if self.rows.is_empty() => Some(words::ASKING.to_string()),
            Listed::Rows if self.rows.is_empty() => return None,
            Listed::Rows if self.more => Some(words::more_listed(self.rows.len())),
            Listed::Failed(note) => Some(note.clone()),
            _ => None,
        };
        let rows = self
            .rows
            .iter()
            .map(|r| {
                let (mark, said) = if r.running {
                    (Mark::Running, Some(words::WORKING.to_string()))
                } else {
                    (Mark::None, None)
                };
                ChildRow {
                    id: child_id(&r.id),
                    title: r.title.clone(),
                    mark,
                    said,
                    action: Some(RowAction {
                        label: words::DELETE.into(),
                        ask: ask(&r.title, r.folder.as_deref()),
                        confirm: words::DELETE_FOREVER.into(),
                    }),
                }
            })
            .collect();
        Some(ChildGroup {
            id: GROUP.into(),
            title: words::GROUP.into(),
            note,
            rows,
            new: None,
        })
    }

    /// Whether thumbnails are being made or wait to be (tests wait for them).
    pub fn pictures_pending(&self) -> bool {
        self.thumbing.is_some() || !self.jobs.is_empty() || self.showing > 0
    }

    /// Whether request `id` is one of these calls, not answered yet.
    pub fn owns(&self, id: i64) -> bool {
        self.inflight.contains_key(&id)
    }

    /// An answer to request `id`; false when it isn't one of these calls.
    pub fn answered(&mut self, id: i64, outcome: Result<Value, RpcError>, now: Instant) -> bool {
        let Some((ask, _)) = self.inflight.remove(&id) else {
            return false;
        };
        match ask {
            Ask::List => self.listed(outcome, now),
            Ask::Read { id, from, gen } => self.read(&id, gen, from, outcome),
            Ask::Forget { id } => self.forgot(&id, outcome),
        }
        true
    }

    /// The next deadline: a call not answered, a delete the hub waits on.
    pub fn deadline(&self) -> Option<Instant> {
        let calls = self.inflight.values().map(|(_, at)| *at);
        let deletes = self.deleting.values().filter_map(|d| d.by);
        let thumbs = self.thumbing.as_ref().map(|(_, _, by)| *by);
        calls.chain(deletes).chain(thumbs).min()
    }

    /// The time came: the hub's delete calls get an answer, and calls not answered count as
    /// Thicket not answering.
    pub fn expire(&mut self, now: Instant) {
        if self.thumbing.as_ref().is_some_and(|(_, _, by)| *by <= now) {
            self.let_go();
        }
        for d in self.deleting.values_mut() {
            if d.by.is_some_and(|by| by <= now) {
                d.by = None;
                if let Some(reply) = d.reply.take() {
                    self.effects
                        .push(Effect::Reply(reply, Err(refused(words::DELETE_SLOW))));
                }
            }
        }
        let due: Vec<i64> = self
            .inflight
            .iter()
            .filter(|(_, (_, at))| *at <= now)
            .map(|(id, _)| *id)
            .collect();
        for id in due {
            self.answered(id, Err(RpcError::new(4, "no answer")), now);
        }
    }

    fn listed(&mut self, outcome: Result<Value, RpcError>, _now: Instant) {
        match outcome {
            Ok(v) if !v["conversations"].is_array() => {
                self.listed = Listed::Failed(words::NO_ANSWER.into());
            }
            Ok(v) => {
                let mut seen = HashSet::new();
                let rows: Vec<Row> = v["conversations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(row)
                    .filter(|r| seen.insert(r.id.clone()))
                    .collect();
                self.more = v["more"] == true || rows.len() > ROWS;
                self.rows = rows.into_iter().take(ROWS).collect();
                self.listed = Listed::Rows;
                // Nothing in Thicket: Thicket isn't started again by the page coming into sight.
                self.nothing = self.rows.is_empty() && !self.more;
                // A page open on a conversation no longer listed stays: its read says if it's
                // gone.
            }
            Err(e) => {
                let note = if e.code == code::METHOD_NOT_FOUND {
                    words::NOT_INSTALLED.to_string()
                } else if unreachable(&e) {
                    words::NO_ANSWER.to_string()
                } else if e.code == code::DENIED {
                    reason(&e).unwrap_or_else(|| words::DENIED.into())
                } else {
                    reason(&e).unwrap_or_else(|| words::NO_ANSWER.into())
                };
                self.listed = Listed::Failed(note);
            }
        }
        self.effects.push(Effect::List);
    }

    // ----- a conversation's page ------------------------------------------------------------

    /// The page of Thicket's conversation `id` opens: its frame at once, the messages as they
    /// are read.
    pub fn open(&mut self, id: &str) -> Result<ChildOpened, RpcError> {
        let row = self.rows.iter().find(|r| r.id == id).cloned();
        self.gen += 1;
        let page = Page {
            gen: self.gen,
            title: row
                .as_ref()
                .map_or_else(|| words::UNTITLED.into(), |r| r.title.clone()),
            folder: row.as_ref().and_then(|r| r.folder.clone()),
            path: row.as_ref().and_then(|r| r.path.clone()),
            running: row.as_ref().is_some_and(|r| r.running),
            msgs: Vec::new(),
            dropped: false,
            reads: 1,
            status: Status::Reading,
            note: None,
            hint: false,
            usable: false,
            gone: false,
        };
        let mut page = page;
        (page.usable, page.gone) = here_state(page.path.as_deref());
        self.asks.push(Ask::Read {
            id: id.into(),
            from: 0,
            gen: self.gen,
        });
        let opened = ChildOpened {
            child: None,
            title: page.title.clone(),
            tree: tree(&page),
        };
        self.pages.insert(id.into(), page);
        Ok(opened)
    }

    /// The page of `id` closed: what it held goes; late answers are let go.
    pub fn close(&mut self, id: &str) {
        self.pages.remove(id);
        self.jobs.retain(|j| j.page != id);
    }

    /// The page `id` is drawn again, now (after a press found its folder gone).
    pub fn redraw(&mut self, id: &str) {
        self.set(id);
    }

    /// Whether `id`'s page is open.
    pub fn is_open(&self, id: &str) -> bool {
        self.pages.contains_key(id)
    }

    fn set(&mut self, id: &str) {
        // Looked at again at every redraw (an event), never on a timer.
        if let Some(p) = self.pages.get_mut(id) {
            (p.usable, p.gone) = here_state(p.path.as_deref());
        }
        if let Some(p) = self.pages.get(id) {
            self.effects.push(Effect::Set {
                id: id.into(),
                title: p.title.clone(),
                tree: tree(p),
            });
        }
    }

    fn read(&mut self, id: &str, gen: u64, from: u64, outcome: Result<Value, RpcError>) {
        let mut relist = false;
        {
            let Some(p) = self.pages.get_mut(id).filter(|p| p.gen == gen) else {
                return;
            };
            match outcome {
                Ok(v) if v["messages"].is_array() => {
                    if v.get("title").is_some() {
                        p.title = title_of(&v["title"]);
                    }
                    if let Some(f) = folder_of(&v["folder"]) {
                        p.folder = Some(f);
                        p.path = path_of(&v["folder"]);
                    }
                    p.running = v["running"] == true;
                    let fresh: Vec<Message> = v["messages"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(message)
                        .filter(|m| p.msgs.last().is_none_or(|(l, _)| m.index > l.index))
                        .collect();
                    for m in fresh {
                        let n = m.pictures.len();
                        p.msgs.push((m, vec![PicState::Waiting; n]));
                    }
                    fit(p);
                    match v["next"].as_u64() {
                        Some(next) if next > from && p.reads < READS => {
                            p.reads += 1;
                            self.asks.push(Ask::Read {
                                id: id.into(),
                                from: next,
                                gen,
                            });
                        }
                        Some(_) => p.status = Status::Partial,
                        None => p.status = Status::Done,
                    }
                    // The row follows what the page says.
                    if let Some(r) = self.rows.iter_mut().find(|r| r.id == id) {
                        if r.title != p.title || r.running != p.running {
                            r.title = p.title.clone();
                            r.running = p.running;
                            self.effects.push(Effect::List);
                        }
                    }
                }
                Ok(_) => p.status = Status::Failed(words::READ_BROKEN.into()),
                Err(e) => {
                    p.status = Status::Failed(if unreachable(&e) {
                        words::READ_UNREACHABLE.into()
                    } else {
                        reason(&e).unwrap_or_else(|| words::READ_UNREACHABLE.into())
                    });
                    // Perhaps it is gone: the list says.
                    relist = e.code == code::INVALID_PARAMS;
                }
            }
        }
        self.queue_pictures(id);
        if relist {
            self.ask_list(Instant::now(), true);
        }
        self.set(id);
    }

    /// The pictures of `id`'s page that wait get a thumbnail job, up to [`THUMBS`]; the others
    /// a line now.
    fn queue_pictures(&mut self, id: &str) {
        let stopped = self.stuck >= STUCK;
        let Some(p) = self.pages.get_mut(id) else {
            return;
        };
        let mut made = p
            .msgs
            .iter()
            .flat_map(|(_, s)| s)
            .filter(|s| matches!(s, PicState::Shown { .. }))
            .count()
            + self
                .jobs
                .iter()
                .filter(|j| j.page == id && j.gen == p.gen)
                .count();
        let queued: HashSet<(u64, usize)> = self
            .jobs
            .iter()
            .filter(|j| j.page == id)
            .map(|j| (j.index, j.k))
            .collect();
        for (m, states) in p.msgs.iter_mut() {
            for (k, (pic, state)) in m.pictures.iter().zip(states.iter_mut()).enumerate() {
                if *state != PicState::Waiting || queued.contains(&(m.index, k)) {
                    continue;
                }
                let name = shown_name(pic);
                match &pic.path {
                    None => {
                        *state = PicState::Line {
                            words: words::outside(&name),
                            show_file: false,
                        }
                    }
                    Some(_) if stopped => {
                        *state = PicState::Line {
                            words: words::unshown(&name),
                            show_file: true,
                        }
                    }
                    Some(_) if made >= THUMBS => {
                        *state = PicState::Line {
                            words: words::NOT_HERE.into(),
                            show_file: true,
                        }
                    }
                    Some(path) => {
                        made += 1;
                        self.jobs.push_back(Job {
                            page: id.into(),
                            gen: p.gen,
                            index: m.index,
                            k,
                            path: path.clone(),
                        });
                    }
                }
            }
        }
    }

    /// Starts the picture thread on the next batch, if none runs. `send` hands the batch back
    /// to the app's loop.
    pub fn pump(&mut self, send: impl FnOnce(Made) + Send + 'static) {
        if self.thumbing.is_some() || self.jobs.is_empty() {
            return;
        }
        let jobs: Vec<Job> = (0..BATCH).filter_map(|_| self.jobs.pop_front()).collect();
        self.batch += 1;
        let batch = self.batch;
        let which = jobs
            .iter()
            .map(|j| (j.page.clone(), j.gen, j.index, j.k))
            .collect();
        self.thumbing = Some((batch, which, Instant::now() + THUMB_WITHIN));
        let started = crate::live::background("workbench-pictures", move || {
            // Thumbnails wait for everything else on the PC (the user may be gaming).
            pictures::low_priority();
            let results = jobs
                .into_iter()
                .map(|j| {
                    // The page's id is the conversation's: its uploads are named by it.
                    let got = match pictures::open_checked(&j.path, &j.page) {
                        Ok(bytes) => match pictures::thumbnail(bytes) {
                            Some(t) => Got::Thumb(t),
                            None => Got::NotShown,
                        },
                        Err(r) => Got::Refused(r),
                    };
                    (j.page, j.gen, j.index, j.k, got)
                })
                .collect();
            send(Made::Thumbs { batch, results });
        });
        if !started {
            self.let_go();
        }
    }

    /// The batch being made is let go (not made in [`THUMB_WITHIN`], or its thread didn't
    /// start): its pictures offer Show file; after [`STUCK`] such batches, so do the rest.
    fn let_go(&mut self) {
        let Some((_, which, _)) = self.thumbing.take() else {
            return;
        };
        self.stuck += 1;
        log::warn!(
            "workbench: thumbnails not made in time ({} so far)",
            self.stuck
        );
        let mut rest: Vec<PicAt> = which;
        if self.stuck >= STUCK {
            rest.extend(self.jobs.drain(..).map(|j| (j.page, j.gen, j.index, j.k)));
        }
        let mut touched = Vec::new();
        for (page, gen, index, k) in rest {
            let Some(p) = self.pages.get_mut(&page).filter(|p| p.gen == gen) else {
                continue;
            };
            let Some((m, states)) = p.msgs.iter_mut().find(|(m, _)| m.index == index) else {
                continue;
            };
            let (Some(state), Some(pic)) = (states.get_mut(k), m.pictures.get(k)) else {
                continue;
            };
            *state = PicState::Line {
                words: words::unshown(&shown_name(pic)),
                show_file: true,
            };
            if !touched.contains(&page) {
                touched.push(page);
            }
        }
        for page in touched {
            self.set(&page);
        }
    }

    /// A batch of thumbnails came back: each is sent once, and its page drawn again.
    pub fn made(&mut self, made: Made) {
        let results = match made {
            Made::Shown {
                page,
                gen,
                index,
                k,
                outcome,
            } => return self.shown(&page, gen, index, k, outcome),
            Made::Thumbs { batch, results } => {
                // A batch let go answers late: its pictures already say so.
                if self.thumbing.as_ref().is_none_or(|(b, _, _)| *b != batch) {
                    return;
                }
                self.thumbing = None;
                results
            }
        };
        let mut touched = Vec::new();
        for (page, gen, index, k, got) in results {
            let Some(p) = self.pages.get_mut(&page).filter(|p| p.gen == gen) else {
                continue;
            };
            let Some((m, states)) = p.msgs.iter_mut().find(|(m, _)| m.index == index) else {
                continue;
            };
            let (Some(state), Some(pic)) = (states.get_mut(k), m.pictures.get(k)) else {
                continue;
            };
            let name = shown_name(pic);
            *state = match got {
                Got::Thumb(t) => {
                    let shown = PicState::Shown {
                        hash: t.hash.clone(),
                        width: t.width,
                        height: t.height,
                    };
                    if to_send(&mut self.sent, &t.hash, t.data.len()) {
                        use base64::Engine as _;
                        self.assets.push(UiAssetPut {
                            hash: t.hash,
                            mime: t.mime.into(),
                            data: base64::engine::general_purpose::STANDARD.encode(&t.data),
                        });
                    }
                    shown
                }
                Got::NotShown | Got::Refused(Refused::Unreadable) => PicState::Line {
                    words: words::unshown(&name),
                    show_file: true,
                },
                Got::Refused(Refused::Missing) => PicState::Line {
                    words: words::missing(&name, folder_of_path(pic).as_deref()),
                    show_file: false,
                },
                Got::Refused(Refused::Outside | Refused::NotPlain) => PicState::Line {
                    words: words::outside(&name),
                    show_file: false,
                },
            };
            if !touched.contains(&page) {
                touched.push(page);
            }
        }
        for page in touched {
            self.set(&page);
        }
    }

    /// A control of `id`'s page was used: Try again, a plain New press, or Show file (checked and
    /// shown off the app's thread: [`Effect::Show`]).
    pub fn event(&mut self, id: &str, node: &str, kind: &str) -> Result<Value, RpcError> {
        if kind != "click" || !self.pages.contains_key(id) {
            return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
        }
        if node == "wb-again" {
            self.gen += 1;
            let gen = self.gen;
            if let Some(p) = self.pages.get_mut(id) {
                p.gen = gen;
                p.msgs.clear();
                p.dropped = false;
                p.reads = 1;
                p.status = Status::Reading;
                p.note = None;
            }
            self.jobs.retain(|j| j.page != id);
            self.asks.push(Ask::Read {
                id: id.into(),
                from: 0,
                gen,
            });
            self.set(id);
            return Ok(json!({}));
        }
        // A hub of contract 1.39 or older draws the page's New button plainly and sends this.
        if node == NEW_NODE {
            if let Some(p) = self.pages.get_mut(id) {
                p.hint = true;
            }
            self.set(id);
            return Ok(json!({}));
        }
        let Some((index, k)) = show_button(node) else {
            return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
        };
        let p = self.pages.get(id).expect("checked above");
        let Some((m, _)) = p.msgs.iter().find(|(m, _)| m.index == index) else {
            return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
        };
        let Some(path) = m.pictures.get(k).and_then(|pic| pic.path.clone()) else {
            return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
        };
        // Checked again (the file may have changed since it was drawn), off the app's thread:
        // the disk may be slow to answer.
        self.showing += 1;
        self.effects.push(Effect::Show {
            page: id.into(),
            gen: p.gen,
            index,
            k,
            path,
        });
        Ok(json!({}))
    }

    /// Show file ended (see [`Made::Shown`]).
    fn shown(&mut self, id: &str, gen: u64, index: u64, k: usize, outcome: Result<bool, Refused>) {
        self.showing = self.showing.saturating_sub(1);
        let Some(p) = self.pages.get_mut(id).filter(|p| p.gen == gen) else {
            return;
        };
        let Some((m, states)) = p.msgs.iter_mut().find(|(m, _)| m.index == index) else {
            return;
        };
        let (Some(pic), Some(state)) = (m.pictures.get(k), states.get_mut(k)) else {
            return;
        };
        match outcome {
            Ok(true) => p.note = None,
            Ok(false) => {
                let at = pic.path.as_ref().map(|x| x.display().to_string());
                p.note = Some(words::no_explorer(&line(&at.unwrap_or_default(), 400)));
            }
            Err(r) => {
                let name = shown_name(pic);
                *state = PicState::Line {
                    words: match r {
                        Refused::Missing => words::missing(&name, folder_of_path(pic).as_deref()),
                        _ => words::outside(&name),
                    },
                    show_file: false,
                };
            }
        }
        self.set(id);
    }

    // ----- delete forever --------------------------------------------------------------------

    /// The hub's confirmed Delete on `id` (`reply`: its call, answered when Thicket answers or
    /// within `budget`), or Try again on the Workbench page (`reply` None).
    pub fn delete(&mut self, id: &str, reply: Option<Value>, budget: Duration, now: Instant) {
        if !valid_id(id) {
            if let Some(r) = reply {
                self.effects.push(Effect::Reply(r, Ok(json!({}))));
            }
            return;
        }
        if self.deleting.contains_key(id) {
            if let Some(r) = reply {
                self.effects
                    .push(Effect::Reply(r, Err(refused(words::DELETE_RUNNING))));
            }
            return;
        }
        let title = self
            .rows
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.title.clone())
            .or_else(|| {
                self.leftovers
                    .iter()
                    .find(|l| l.id == id)
                    .map(|l| l.title.clone())
            })
            .unwrap_or_else(|| words::UNTITLED.into());
        let by = reply.as_ref().map(|_| now + budget);
        self.deleting
            .insert(id.into(), Deleting { reply, by, title });
        self.asks.push(Ask::Forget { id: id.into() });
    }

    /// Try again on a leftover line of the Workbench page (`wb-old-<id>-again`).
    pub fn try_again(&mut self, node: &str, now: Instant) -> bool {
        let Some(id) = node
            .strip_prefix("wb-old-")
            .and_then(|r| r.strip_suffix("-again"))
            .filter(|id| self.leftovers.iter().any(|l| l.id == *id))
            .map(str::to_string)
        else {
            return false;
        };
        let title = self
            .leftovers
            .iter()
            .find(|l| l.id == id)
            .map(|l| l.title.clone())
            .unwrap_or_default();
        self.effects
            .push(Effect::Status(words::deleting(&title), "neutral"));
        self.delete(&id, None, DELETE_WITHIN, now);
        true
    }

    fn forgot(&mut self, id: &str, outcome: Result<Value, RpcError>) {
        let Some(mut d) = self.deleting.remove(id) else {
            return;
        };
        let reply = d.reply.take();
        let answer = |effects: &mut Vec<Effect>, r: Result<Value, RpcError>| {
            if let Some(call) = reply {
                effects.push(Effect::Reply(call, r));
            }
        };
        let line = self.leftovers.iter().position(|l| l.id == id);
        let had_line = line.is_some();
        let old_line = line.map(|i| self.leftovers.remove(i));
        match outcome {
            Ok(v) if v["removed"] == true => {
                answer(&mut self.effects, Ok(json!({})));
                self.rows.retain(|r| r.id != id);
                // Thicket answers again: a list that failed is asked for again.
                if matches!(self.listed, Listed::Failed(_)) {
                    self.ask_list(Instant::now(), true);
                }
                self.close(id);
                self.effects.push(Effect::Gone(id.into()));
                if v["leftovers"].as_u64().unwrap_or(0) > 0 && v["gone"] != true {
                    self.leftovers.push(Leftover {
                        id: id.into(),
                        title: d.title.clone(),
                        words: words::kept_files(&d.title),
                    });
                }
                self.effects.push(Effect::Status(
                    crate::service::words::deleted(&d.title),
                    "neutral",
                ));
            }
            Ok(v) => {
                let n = v["leftovers"].as_u64().unwrap_or(0);
                if n > 0 {
                    answer(&mut self.effects, Err(refused(words::DELETE_IN_USE)));
                    // Try again (no hub call to answer): the status says it, above the line.
                    if d.by.is_none() {
                        self.effects
                            .push(Effect::Status(words::still_there(&d.title), "attention"));
                    }
                    self.leftovers.push(Leftover {
                        id: id.into(),
                        title: d.title.clone(),
                        words: words::in_use(&d.title, n),
                    });
                } else {
                    answer(&mut self.effects, Err(refused(words::DELETE_BROKEN)));
                    if had_line || d.by.is_none() {
                        self.effects
                            .push(Effect::Status(words::DELETE_BROKEN.into(), "attention"));
                    }
                    self.leftovers.extend(old_line);
                }
            }
            Err(e) => {
                // The hub gave up on the call, but Thicket may still have deleted it: the list
                // says, and a row that is gone goes.
                if unreachable(&e) {
                    self.ask_list(Instant::now(), true);
                }
                let why = if unreachable(&e) {
                    words::DELETE_UNREACHABLE.to_string()
                } else {
                    reason(&e).unwrap_or_else(|| words::DELETE_BROKEN.into())
                };
                // Thicket's words are at most 64 bytes and say what to do (its button is
                // Delete); the hub shows them on the Workbench page.
                answer(&mut self.effects, Err(refused(&why)));
                // Try again, or a late answer after the hub was told it was slow: the
                // Workbench page says it.
                if d.by.is_none() {
                    self.effects.push(Effect::Status(why, "attention"));
                }
                // Try again didn't reach it: the line stays as it was.
                self.leftovers.extend(old_line);
            }
        }
        self.effects.push(Effect::List);
        self.effects.push(Effect::Workbench);
    }

    /// The Workbench page's lines for deletes Thicket couldn't finish, each with Try again.
    /// `status`: the node the keyboard goes to after a press.
    pub fn lines(&self, status: &str) -> Vec<Value> {
        self.leftovers
            .iter()
            .map(|l| {
                let id = format!("wb-old-{}", l.id);
                with_children(
                    node("column", &format!("{id}-box"), json!({})),
                    vec![
                        node("label", &id, json!({"text": l.words, "tone": "attention"})),
                        with_children(
                            node("row", &format!("{id}-buttons"), json!({})),
                            vec![node(
                                "button",
                                &format!("{id}-again"),
                                json!({"label": words::TRY_AGAIN, "focus_after": status}),
                            )],
                        ),
                    ],
                )
            })
            .collect()
    }
}

/// The confirm's question, made to fit the hub's 240 bytes: the folder gives way first, then
/// the title.
pub fn ask(title: &str, folder: Option<&str>) -> String {
    let folder = folder.map(|f| {
        let name = crate::page::folder_name(std::path::Path::new(f));
        if name.trim().is_empty() {
            f.to_string()
        } else {
            name
        }
    });
    let (mut t, mut f) = (
        title.chars().count(),
        folder.as_deref().map_or(0, |f| f.chars().count()),
    );
    loop {
        let fw = folder.as_deref().map(|x| crate::service::shown(x, f));
        let s = words::ask(&crate::service::shown(title, t), fw.as_deref());
        if s.len() <= ASK_BYTES || (t <= 8 && f <= 8) {
            return s;
        }
        if f > 8 {
            f -= 1;
        } else {
            t -= 1;
        }
    }
}

/// Asset `hash` (of `size` bytes) is to be on the hub: true when it must be sent, false when
/// it was sent lately (the hub still has it). `sent` keeps [`SENT_BYTES`] at most, oldest out.
fn to_send(sent: &mut VecDeque<(String, usize)>, hash: &str, size: usize) -> bool {
    to_send_within(sent, hash, size, SENT_BYTES)
}

/// [`to_send`] keeping `limit` bytes of names at most.
pub(crate) fn to_send_within(
    sent: &mut VecDeque<(String, usize)>,
    hash: &str,
    size: usize,
    limit: usize,
) -> bool {
    if let Some(i) = sent.iter().position(|(h, _)| h == hash) {
        if let Some(e) = sent.remove(i) {
            sent.push_back(e);
        }
        return false;
    }
    sent.push_back((hash.to_string(), size));
    let mut total: usize = sent.iter().map(|(_, n)| n).sum();
    while total > limit {
        match sent.pop_front() {
            Some((_, n)) => total -= n,
            None => break,
        }
    }
    true
}

/// The folder of a picture's path, on one line, to say where it was.
fn folder_of_path(p: &PicRef) -> Option<String> {
    let folder = p.path.as_ref()?.parent()?.display().to_string();
    (!folder.trim().is_empty()).then(|| line(&folder, 300))
}

fn shown_name(p: &PicRef) -> String {
    if p.name.trim().is_empty() {
        words::PICTURE.into()
    } else {
        p.name.clone()
    }
}

/// A Show file button's node id, `m{index}-p{k}-show`, read.
fn show_button(node: &str) -> Option<(u64, usize)> {
    let rest = node.strip_prefix('m')?.strip_suffix("-show")?;
    let (index, k) = rest.split_once("-p")?;
    Some((index.parse().ok()?, k.parse().ok()?))
}

fn node(kind: &str, id: &str, props: Value) -> Value {
    json!({"type": kind, "id": id, "props": props})
}

fn with_children(mut n: Value, children: Vec<Value>) -> Value {
    n["children"] = Value::Array(children);
    n
}

fn count_nodes(v: &[Value]) -> usize {
    v.iter()
        .map(|n| 1 + count_nodes(n["children"].as_array().map_or(&[][..], |c| &c[..])))
        .sum()
}

fn bytes(v: &[Value]) -> usize {
    serde_json::to_vec(v).map_or(0, |b| b.len())
}

/// One message's nodes.
fn message_nodes(m: &Message, states: &[PicState]) -> Vec<Value> {
    let p = format!("m{}", m.index);
    let mut out = vec![
        node("label", &format!("{p}-who"), json!({"text": m.who})),
        node("markdown", &format!("{p}-text"), json!({"text": m.text})),
    ];
    if m.cut {
        out.push(node(
            "label",
            &format!("{p}-cut"),
            json!({"text": words::CUT, "tone": "off"}),
        ));
    }
    for (k, (pic, state)) in m.pictures.iter().zip(states).enumerate() {
        let id = format!("{p}-p{k}");
        let label = if pic.label.trim().is_empty() {
            shown_name(pic)
        } else {
            pic.label.clone()
        };
        out.push(match state {
            PicState::Waiting => node("label", &id, json!({"text": words::GETTING, "tone": "off"})),
            PicState::Shown {
                hash,
                width,
                height,
            } => {
                let aspect =
                    (f64::from(*width) / f64::from((*height).max(1)) * 10_000.0).round() / 10_000.0;
                node(
                    "image",
                    &id,
                    json!({"hash": hash, "aspect": aspect, "width": width, "label": label}),
                )
            }
            PicState::Line { words, show_file } => {
                let mut kids = vec![node(
                    "label",
                    &format!("{id}-line"),
                    json!({"text": words, "tone": "attention"}),
                )];
                if *show_file {
                    kids.push(with_children(
                        node("row", &format!("{id}-buttons"), json!({})),
                        vec![node(
                            "button",
                            &format!("{id}-show"),
                            json!({"label": words::SHOW_FILE, "focus_after": format!("{id}-line")}),
                        )],
                    ));
                }
                with_children(node("column", &id, json!({})), kids)
            }
        });
    }
    if m.more > 0 {
        out.push(node(
            "label",
            &format!("{p}-more"),
            json!({"text": words::more_pictures(m.more), "tone": "off"}),
        ));
    }
    out
}

/// What the page draws for this folder: whether the New conversation here button is drawn, and
/// whether the folder is a plain path that isn't there (or can't be opened) now.
fn here_state(path: Option<&str>) -> (bool, bool) {
    match path.map(here_folder) {
        Some(Here::Usable(_)) => (true, false),
        Some(Here::Gone | Here::CantOpen) => (false, true),
        _ => (false, false),
    }
}

/// The page's lines above the messages.
fn head(p: &Page) -> Vec<Value> {
    // The button starts a conversation in the folder shown, for any folder that can be used.
    // Otherwise there is no button (never a disabled one) and the line gives the way on.
    let from = if p.usable {
        words::FROM
    } else if p.gone {
        words::FROM_GONE
    } else if p.folder.is_some() {
        words::FROM_PICK
    } else {
        words::FROM_NONE
    };
    let mut out = vec![node("label", "wb-from", json!({"text": from}))];
    if let Some(f) = &p.folder {
        out.push(node(
            "value",
            "wb-folder",
            json!({"label": words::FOLDER, "value": f}),
        ));
    }
    if p.usable {
        let button = json!({"label": words::NEW_HERE, "new": true});
        out.push(with_children(
            node("row", "wb-new-row", json!({})),
            vec![node("button", NEW_NODE, button)],
        ));
        if p.hint {
            out.push(node(
                "value",
                "wb-new-hint",
                json!({"value": words::PRESS_NEW, "live": true}),
            ));
        }
    }
    if p.running {
        out.push(node(
            "label",
            "wb-running",
            json!({"text": words::RUNNING, "tone": "active"}),
        ));
    }
    out
}

/// The page's lines below the messages: how the read went.
fn foot(p: &Page) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(n) = &p.note {
        out.push(node(
            "label",
            "wb-note",
            json!({"text": n, "tone": "attention"}),
        ));
    }
    match &p.status {
        Status::Reading => out.push(node(
            "value",
            "wb-state",
            json!({"value": words::READING, "tone": "active", "live": true}),
        )),
        Status::Done if p.msgs.is_empty() => out.push(node(
            "label",
            "wb-state",
            json!({"text": words::EMPTY, "tone": "off"}),
        )),
        Status::Done => {}
        Status::Partial => out.push(node(
            "label",
            "wb-state",
            json!({"text": words::PARTIAL, "tone": "off"}),
        )),
        Status::Failed(why) => {
            out.push(node(
                "value",
                "wb-state",
                json!({"value": why, "tone": "attention", "live": true}),
            ));
            out.push(with_children(
                node("row", "wb-again-row", json!({})),
                vec![node(
                    "button",
                    "wb-again",
                    json!({"label": words::TRY_AGAIN, "focus_after": "wb-state"}),
                )],
            ));
        }
    }
    out
}

/// Room for the dropped line and the frame.
const SLACK_NODES: usize = 4;
const SLACK_BYTES: usize = 2 * 1024;

/// Leaves out the oldest messages until the page fits its caps (a newest message too big to
/// fit alone is still kept: its text is already cut to [`TEXT_BYTES`]).
fn fit(p: &mut Page) {
    let fixed = {
        let mut f = head(p);
        f.extend(foot(p));
        f
    };
    let (mut nodes, mut size) = (
        count_nodes(&fixed) + 1 + SLACK_NODES,
        bytes(&fixed) + SLACK_BYTES,
    );
    let mut keep = 0;
    for (m, s) in p.msgs.iter().rev() {
        let n = message_nodes(m, s);
        // Room for a picture's longest form (a line and a button) whatever its state now.
        let (dn, db) = (
            count_nodes(&n) + 2 * m.pictures.len(),
            bytes(&n) + 400 * m.pictures.len(),
        );
        if keep > 0 && (nodes + dn > TREE_NODES || size + db > TREE_BYTES) {
            break;
        }
        nodes += dn;
        size += db;
        keep += 1;
    }
    let drop = p.msgs.len() - keep;
    if drop > 0 {
        p.msgs.drain(..drop);
        p.dropped = true;
    }
}

/// The page's tree.
fn tree(p: &Page) -> Value {
    let mut kids = head(p);
    if p.dropped {
        kids.push(node(
            "label",
            "wb-earlier",
            json!({"text": words::DROPPED, "tone": "off"}),
        ));
    }
    for (m, s) in &p.msgs {
        kids.extend(message_nodes(m, s));
    }
    kids.extend(foot(p));
    with_children(node("column", "earlier", json!({})), kids)
}

/// Sends a batch of thumbnails to the app's loop.
pub fn to_loop(tx: Sender<crate::live::Input>) -> impl FnOnce(Made) + Send + 'static {
    move |made| {
        let _ = tx.send(crate::live::Input::Earlier(made));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_refusal_fits_and_says_what_to_do() {
        for w in [
            words::DELETE_UNREACHABLE,
            words::DELETE_SLOW,
            words::DELETE_IN_USE,
            words::DELETE_RUNNING,
            words::DELETE_BROKEN,
        ] {
            assert!(w.len() <= REASON_BYTES, "{w:?} is {} bytes", w.len());
        }
        for w in [
            words::ASKING,
            words::NOT_INSTALLED,
            words::NO_ANSWER,
            words::DENIED,
        ] {
            assert!(w.chars().count() <= 120, "{w:?}");
        }
    }

    /// Asked of the disk: the test fails if it is.
    fn no_disk(p: &Path) -> std::io::Result<bool> {
        panic!(
            "the disk was asked about {:?}, not a plain path",
            p.display()
                .to_string()
                .chars()
                .map(|c| c as u32)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_folder_that_isnt_a_plain_path_is_refused_before_the_disk_is_asked() {
        let long = format!("C:\\{}", "a".repeat(1000));
        let odd = [
            r"\\server\share\proj",
            r"\\server\share",
            r"//server/share/proj",
            r"\\?\C:\proj",
            r"\\?\UNC\server\share",
            r"\\.\C:\proj",
            r"\\.\pipe\x",
            r"\\?\GLOBALROOT\Device\x",
            r"C:proj",
            r"C:",
            r"\proj",
            r"/proj",
            r"proj",
            r"..\proj",
            r"C:\a\..\b",
            r"C:\a\.\b",
            r"C:\a\..",
            r"C:\PROGRA~1\x",
            r"C:\a\b:stream",
            r"C:\a\b::$DATA",
            r"C:\a\CON",
            r"C:\a\con",
            r"C:\a\nul.txt",
            r"C:\a\CON .txt",
            r"C:\a\COM0",
            r"C:\a\lpt0.txt",
            r"C:\a\nul  .tar.gz",
            r"C:\a\Aux.tar.gz",
            r"C:\a\COM1",
            r"C:\a\lpt9.txt",
            "C:\\a\\COM\u{b9}",
            r"C:\a\CONIN$",
            r"C:\a\b.",
            r"C:\a\b ",
            r"C:\a\b. ",
            r"C:\a\\b",
            r"C:\a\b?",
            r"C:\a\b*",
            r"C:\a\b|c",
            "C:\\a\\b\u{202E}gpj",
            "C:\\a\\b\u{200B}",
            "C:\\a\\b\u{0007}",
            "C:\\a\\b\nc",
            "C:\\a\\b\u{0}",
            "",
            "   ",
            "\t",
            long.as_str(),
        ];
        for p in odd {
            assert_eq!(here_with(p, no_disk), Here::NotAPath, "{p:?}");
            assert_eq!(here_folder(p), Here::NotAPath, "{p:?}");
        }
        // 1000 bytes is the longest; one more is cut.
        let edge = format!("C:\\{}", "a".repeat(997));
        assert_eq!(edge.len(), 1000);
        assert_eq!(here_with(&edge, |_| Ok(true)), Here::Usable(edge.clone()));
        assert_eq!(here_with(&format!("{edge}a"), no_disk), Here::NotAPath);
    }

    #[test]
    fn a_plain_folder_is_judged_by_the_disk() {
        for p in [
            r"C:\Users\x\proj",
            r"D:\work\a b c",
            r"C:\a\b\",
            "c:/work/proj",
            r"C:\",
            r"E:\a.b\c-d_e (1)",
            r"C:\a\console",
            r"C:\a\COM10",
            r"C:\a\comx",
        ] {
            let mut asked = 0;
            let ok = here_with(p, |_| {
                asked += 1;
                Ok(true)
            });
            // One way of writing it: `/` becomes `\`.
            assert_eq!(ok, Here::Usable(p.replace('/', "\\")), "{p:?}");
            assert_eq!(asked, 1, "{p:?}: one disk call");
        }
        // A drive that isn't a fixed one (a network, removable or optical drive, as Windows
        // answers) is not a plain folder here, and the disk is not asked.
        for p in [r"Z:\share\proj", r"A:\", r"E:\a\b"] {
            let r = here_core(
                p,
                |_| false,
                |_| panic!("the disk was asked on a drive that isn't fixed"),
            );
            assert_eq!(r, Here::NotAPath, "{p:?}");
        }
        // The question to Windows is asked after the shape, never for a shape that fails.
        assert_eq!(
            here_core(
                r"\\server\share",
                |_| panic!("asked about a network path"),
                no_disk
            ),
            Here::NotAPath
        );
        let p = r"C:\Users\x\proj";
        let kind = |k: std::io::ErrorKind| here_with(p, |_| Err(k.into()));
        assert_eq!(
            here_with(p, |_| Ok(false)),
            Here::Gone,
            "a file is not a folder"
        );
        assert_eq!(kind(std::io::ErrorKind::NotFound), Here::Gone);
        assert_eq!(kind(std::io::ErrorKind::PermissionDenied), Here::CantOpen);
        assert_eq!(kind(std::io::ErrorKind::TimedOut), Here::CantOpen);
        assert_eq!(kind(std::io::ErrorKind::Other), Here::CantOpen);
    }

    #[test]
    fn here_folder_asks_the_real_disk() {
        let dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("hideout-workbench-here-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let text = dir.display().to_string();
        assert_eq!(here_folder(&text), Here::Usable(text.clone()));
        assert_eq!(
            here_folder(&format!("{text}\\")),
            Here::Usable(format!("{text}\\"))
        );
        // A file is not a folder; a folder that isn't there is gone.
        let file = dir.join("a file");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(here_folder(&file.display().to_string()), Here::Gone);
        assert_eq!(
            here_folder(&dir.join("nope").display().to_string()),
            Here::Gone
        );
        // A link to a folder is followed, as for a folder picked with Choose folder (a directory
        // link needs a right some accounts lack: then the case is skipped, and says so).
        #[cfg(windows)]
        {
            let link = dir.join("link");
            if std::os::windows::fs::symlink_dir(&dir, &link).is_ok() {
                let l = link.display().to_string();
                assert_eq!(here_folder(&l), Here::Usable(l.clone()));
                let _ = std::fs::remove_dir(&link);
            } else {
                eprintln!("no directory link could be made here; the link case was skipped");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_page_words_are_the_plans_and_name_no_parts() {
        assert_eq!(words::NEW_HERE, "New conversation here");
        assert_eq!(
            words::FROM_NONE,
            "This conversation is from Thicket and can only be read here. To go on, press New conversation at the top of the list."
        );
        assert_eq!(
            words::FROM,
            "This conversation is from Thicket and can only be read here. To go on, start a new conversation in the same folder."
        );
    }

    #[test]
    fn the_ask_fits_240_bytes() {
        let long = "x".repeat(60);
        let folder = format!("C:\\{}", "fox den ".repeat(40));
        let a = ask(&long, Some(&folder));
        assert!(a.len() <= ASK_BYTES, "{}", a.len());
        assert!(a.ends_with("stay as they are."), "{a}");
        assert!(ask("Plan", None).ends_with("removed from this PC."));
    }

    #[test]
    fn rows_and_messages_are_read_with_care() {
        assert!(row(&json!({"id": "../x"})).is_none());
        assert!(row(&json!({"id": "A".repeat(32)})).is_none());
        let r =
            row(&json!({"id": "a".repeat(32), "title": "one\u{202E}\ntwo", "running": 1})).unwrap();
        assert!(r.title.contains("\\u{202E}"));
        assert!(!r.title.contains("two"));
        assert!(!r.running, "only true is running");
        let m = message(
            &json!({"index": 2, "role": "assistant", "text": "x".repeat(20_000),
            "pictures": (0..10).map(|i| json!({"name": format!("{i}.png"), "path": null}))
                .collect::<Vec<_>>(), "pictures_more": 3}),
        )
        .unwrap();
        assert!(m.cut && m.text.len() == TEXT_BYTES);
        assert_eq!(m.who, "Claude");
        assert_eq!(m.pictures.len(), PICTURES_SHOWN);
        assert_eq!(m.more, 5);
        assert_eq!(show_button("m12-p3-show"), Some((12, 3)));
        assert_eq!(
            of_child(&format!("e-{}", "a".repeat(32))).map(str::len),
            Some(32)
        );
        assert_eq!(of_child(&"a".repeat(32)), None);
    }
}
