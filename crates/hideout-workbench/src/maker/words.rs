//! The words of the Engines block "Pictures and videos on this PC" (G4d part 2 and G4f part 2;
//! plan `review\workbench\ux-plan-engines-pictures.md`), in one place, as the plan writes them,
//! and the map from what the install and the maker's start report ([`Failure`], [`GenFailure`],
//! [`JobFailure`]) to the line and the next step the user reads.
//!
//! No internal word reaches the user: the banned-words test reads every constant here and every
//! line these functions make. Python and uv are named only where the user must install or move
//! that program themselves (T1, T2, Y1 to Y4). Every line that names a next step names a button
//! that is drawn in the same state. A missing reading is "not known", never 0 or "enough".
//! `diag`, `tail`, `first` and the fixed reasons of the engine's failures are for the log only
//! and are never read here.

use crate::download::words::bytes_words;
use crate::gaming::Cause;
use crate::page::duration_words;
use crate::route_comfy::gen::GenFailure;
use crate::route_comfy::job::JobFailure;
use crate::route_comfy::setup::fetch::Fetched;
use crate::route_comfy::setup::root::Refusal;
use crate::route_comfy::setup::unpack;
use crate::route_comfy::setup::{Failure, Program, Step, What};

// ---- the block ----
/// The label of the state value.
pub const LABEL: &str = "Pictures and videos on this PC";
/// What setting up the maker takes on the disk (a placeholder until the pin states it: measured
/// from Thicket's copy).
pub const INSTALLED: &str = "4.3 GB";

// ---- the values (E1 to E18) ----
pub const NOT_SET_UP: &str = "Not set up";
pub const CANT_HERE: &str = "Can't be set up here yet";
pub const CHECKING: &str = "Checking\u{2026}";
pub const NOT_CHECKED: &str = "Not checked yet. Press Check.";
pub const MAKING_PICTURE: &str = "Making a picture\u{2026}";
pub const MAKING_VIDEO: &str = "Making a video\u{2026}";
pub const NEEDS_REPAIR: &str = "Needs repair";
pub const NOT_FINISHED: &str = "Not finished";
pub const SETTING_UP: &str = "Setting up\u{2026}";
pub const NEEDS_YES: &str = "Needs your yes";
pub const CANT_START: &str = "Can't start";
pub const NOT_READY_VERSION: &str = "Not ready in this version";
pub const NOT_KNOWN: &str = "Not known. Press Check.";

// ---- the controls ----
pub const SET_UP: &str = "Set up\u{2026}";
pub const CARRY_ON: &str = "Carry on";
pub const CHECK: &str = "Check";
pub const CHECK_AGAIN: &str = "Check again";
pub const SHOW_FOLDER: &str = "Show folder";
pub const GO_TO_MODELS: &str = "Go to Models";
pub const WHICH_FOLDERS: &str = "Which folders";
pub const DOWNLOAD: &str = "Download";
pub const NOT_NOW: &str = "Not now";

/// "Get {model}\u{2026}".
pub fn get(model: &str) -> String {
    format!("Get {model}\u{2026}")
}

// ---- the lines of the states ----

/// E1: what setting up is, how much it takes, and that nothing is sent anywhere.
pub fn not_set_up(drive: &str) -> String {
    let on = on_drive(drive);
    format!(
        "Pictures and videos are made on this PC by a free picture and video maker. Setting it up takes about {INSTALLED} on {on} and asks you before each download. Nothing is sent anywhere."
    )
}

/// "drive C" for `C:`, and "this drive" where the folder isn't on a lettered drive.
pub fn on_drive(drive: &str) -> String {
    match drive.strip_suffix(':') {
        Some(l) if !l.is_empty() => format!("drive {l}"),
        _ => "this drive".to_string(),
    }
}

/// E1's note: the free space, then (when the model used for videos isn't all here) what it asks
/// for after. `to_get` None with a model: the size isn't known.
pub fn not_set_up_note(
    free: Option<u64>,
    drive: &str,
    model: Option<(&str, Option<u64>)>,
) -> String {
    let on = on_drive(drive);
    let mut s = match free {
        Some(f) => format!("{} free on {on}.", bytes_words(f, false)),
        None => format!("Free space on {on} not known."),
    };
    if let Some((title, to_get)) = model {
        let size = to_get.map_or(String::new(), |b| {
            format!(" ({} to download)", bytes_words(b, true))
        });
        s.push_str(&format!(
            " After it, it asks about {title}{size}, the model used for videos. To use another, press Use for videos under Models first."
        ));
    }
    s
}

/// E5, E10: asleep. `idle` is `generator_idle_s`.
pub fn asleep(idle_s: u64) -> String {
    format!(
        "It starts when you make a picture or video, and stops {} after the last one to free the graphics card.",
        duration_words(idle_s)
    )
}

/// E6: no video model is all here.
pub fn no_video_model(model: &str) -> String {
    format!(
        "No video model is on this PC yet, so videos can't be made. Press Get {model} to download it, or pick another under Models."
    )
}

/// E6 where a run can't be started from here yet: no button to get it, Models only.
pub fn no_video_model_yet() -> String {
    "No video model is on this PC yet, so videos can't be made. Open Models to see which files it needs.".to_string()
}

/// E9.
pub fn awake(idle_s: u64) -> String {
    format!(
        "It stops {} after the last picture or video, to free the graphics card.",
        duration_words(idle_s)
    )
}

/// E11: a job still being finished while Gaming mode holds.
pub fn finishing(video: bool) -> String {
    format!(
        "A {} is still being finished. It isn't cut off; the picture and video maker stops when it's done.",
        if video { "video" } else { "picture" }
    )
}

/// E12: the card is set aside for a game.
pub const RESERVED: &str = "The graphics card is set aside for a game. What you make waits until you press Release GPU reservation in the tray menu.";

/// E13: the changed copy. The step is Check again once the folder is gone (the plan's "then press
/// Set up" named a button that isn't drawn here).
pub fn needs_repair(folder: &str) -> String {
    format!(
        "The picture and video maker's files on this PC changed after it was set up, so it isn't started. Hideout never writes over them. Delete the folder {folder} (Show folder opens it), then press Check again."
    )
}

/// E14.
/// Said before NO_RUN where a stopped setting up can't be carried on yet.
pub const STOPPED_EARLY: &str =
    "Setting up stopped before the end. What was already downloaded is kept.";

/// The answer to Check again when it still can't be set up here.
pub const STILL_CANT: &str = "Checked again. It still can't be set up here yet.";

pub const NOT_FINISHED_LINE: &str = "Setting up stopped before the end. What was already downloaded is kept. Press Carry on to finish it.";

/// E17.
pub const NOT_READY_LINE: &str = "This version of Hideout can't make pictures or videos yet: it is set up, but a part of Hideout that runs it is still missing. Nothing is started. Update Hideout when a newer version is out, then press Check.";

/// The answer to Check (`-said`, labelled Check).
pub const CHECKED: &str = "Checked: everything matches what was set up.";

/// The answer when Show folder couldn't open File Explorer.
pub fn no_explorer(path: &str) -> String {
    format!("Couldn't open File Explorer. The folder is {path}.")
}

/// The answer at the end of a run (`-said`, labelled Set up).
pub const SET_UP_DONE: &str = "Set up. Pictures and videos are made on this PC.";

pub fn set_up_done_with(model: &str) -> String {
    format!("Set up, and {model} is on this PC.")
}

// ---- the steps (2.1) ----

/// The step's words (`wb-engine-gen-step`). The online parts step says more after the yes.
pub fn step(step: Step, online: bool) -> &'static str {
    match step {
        Step::Root => "Checking that only you and Windows can change the folder it goes in\u{2026}",
        Step::Archive => "Downloading the picture and video maker\u{2026}",
        Step::Verify => "Checking the download is the version that was tested\u{2026}",
        Step::Unpack => "Unpacking the download\u{2026}",
        Step::Swap => "Putting it in place\u{2026}",
        Step::Python => "Finding the programs it runs with on this PC\u{2026}",
        Step::Venv => "Making its own space to run in\u{2026}",
        Step::Lock => "Reading the list of parts it needs\u{2026}",
        Step::Requirements if online => {
            "Downloading and adding its parts. The first time this can take a while\u{2026}"
        }
        Step::Requirements => "Adding its parts from this PC\u{2026}",
        Step::Beside => "Telling it where your models are\u{2026}",
        Step::Record => "Writing down what was set up\u{2026}",
        Step::Check => "Checking everything matches\u{2026}",
    }
}

/// "Step {n} of {m}": the meter's label.
pub fn meter(n: usize, of: usize) -> String {
    format!("Step {n} of {of}")
}

/// A model file's line: "Getting {model}: {n} of {of} files\u{2026}" (one file: no count).
pub fn getting(model: &str, n: usize, of: usize) -> String {
    if of <= 1 {
        format!("Getting {model}\u{2026}")
    } else {
        format!("Getting {model}: {n} of {of} files\u{2026}")
    }
}

// ---- the question about the online parts (Q1) ----
pub const PARTS_TITLE: &str = "Download the parts it still needs?";
pub const PARTS_WHY: &str =
    "Some of the parts the picture and video maker runs with aren't saved on this PC yet.";
pub const PARTS_SIZE: &str = "Size: not known until it starts.";

pub fn parts_from(hosts: &[String]) -> String {
    let joined = match hosts {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    format!("From: {joined}")
}

pub fn parts_free(free: Option<u64>, drive: &str) -> String {
    match free {
        Some(f) => format!("Free space now: {} on {drive}", bytes_words(f, false)),
        None => "Free space now: not known".to_string(),
    }
}

pub fn parts_check(parts: usize) -> String {
    format!(
        "Each of its {parts} parts is checked against a fixed list before it's added. Nothing else is downloaded."
    )
}

// ---- Which folders ----

/// Why a folder is listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// A link or junction.
    Link,
    /// Another account owns it.
    Owner(String),
    /// Another account can rename or delete it.
    Rename(String),
    /// Another account can change what's in it (the install folder).
    ChangeIn(String),
    /// Another account can change it (a program, or something inside the install folder).
    Change(String),
}

/// One line of Which folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub path: String,
    pub why: Problem,
}

/// An account as the user reads it: Windows' own prefix dropped, and the well-known groups said
/// in plain words. Any other account is shown as Windows gives it.
pub fn account(who: &str) -> String {
    let name = ["NT AUTHORITY\\", "BUILTIN\\"]
        .iter()
        .find_map(|p| who.strip_prefix(p))
        .unwrap_or(who);
    match name {
        "Authenticated Users" => {
            "Authenticated Users (every account that signs in to this PC)".into()
        }
        "Users" => "Users (every account on this PC)".into(),
        "Everyone" => "Everyone (every account, and visitors)".into(),
        other => other.to_string(),
    }
}

impl Folder {
    pub fn words(&self) -> String {
        let p = &self.path;
        let why = match &self.why {
            Problem::Owner(w) => Problem::Owner(account(w)),
            Problem::Rename(w) => Problem::Rename(account(w)),
            Problem::ChangeIn(w) => Problem::ChangeIn(account(w)),
            Problem::Change(w) => Problem::Change(account(w)),
            Problem::Link => Problem::Link,
        };
        match &why {
            Problem::Link => format!("{p}: a link to another place"),
            Problem::Owner(who) => format!("{p}: belongs to {who}"),
            Problem::Rename(who) => format!("{p}: {who} can rename or delete it"),
            Problem::ChangeIn(who) => format!("{p}: {who} can change what's in it"),
            Problem::Change(who) => format!("{p}: {who} can change it"),
        }
    }
}

/// The most lines Which folders draws before "And {n} more.".
pub const MAX_FOLDERS: usize = 8;

pub fn and_more(n: usize) -> String {
    format!("And {n} more.")
}

// ---- E2: why it can't be set up here (2.5) ----

/// Why setting up is refused before anything is downloaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cant {
    /// N1: the settings that came with Hideout were changed.
    Settings,
    /// H1: a link, or another account's folder, on the way.
    Hard,
    /// A2: another account can rename or delete a folder above (until the install folder is
    /// decided; A1 replaces it when it is).
    Above,
    /// L1: other accounts can change what is in the install folder.
    NotLocked,
    /// U1: who can change the install folder couldn't be read.
    Unreadable,
    /// T1: Python 3.12 is where other accounts can change it.
    Python,
    /// T2: uv is where other accounts can change it.
    Uv,
    /// U2: a program's folders couldn't be read.
    ProgramUnreadable,
    /// I1: something already in the install folder isn't safe to use.
    Inside,
    /// Y1: Python 3.12 isn't installed for all users.
    NoPython,
    /// Y2: uv isn't on this PC.
    NoUv,
    /// Y3: uv is older than the least version.
    UvOld { found: (u64, u64, u64) },
    /// Y4: uv didn't answer as expected.
    UvAnswer,
    /// O1: something in the install folder isn't what setting up expects.
    Odd,
}

/// What a line needs to say where.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Cx {
    /// The install folder, as shown.
    pub root: String,
    /// The install folder's drive, `C:`.
    pub drive: String,
    /// The pinned copy's folder, as shown.
    pub folder: String,
    /// The video model Set up asks for (or Get): its title.
    pub model: Option<String>,
    /// The Python the pin asks for, `3.12`.
    pub python: String,
    /// The least uv, `0.12`.
    pub uv_min: String,
}

impl Cant {
    /// Whether Show folder is drawn with this line.
    pub fn shows_folder(&self) -> bool {
        matches!(self, Cant::Inside | Cant::Odd)
    }

    /// Whether Which folders is drawn with this line.
    pub fn lists_folders(&self) -> bool {
        matches!(
            self,
            Cant::Hard | Cant::Above | Cant::NotLocked | Cant::Python | Cant::Uv | Cant::Inside
        )
    }

    /// The line. `top` is the highest folder in the problem list (A2).
    pub fn line(&self, cx: &Cx, top: &str) -> String {
        let root = &cx.root;
        match self {
            Cant::Settings => "The settings that came with Hideout for the picture and video maker were changed, so nothing was set up. Reinstall Hideout, then press Check again.".into(),
            Cant::Hard => format!("A folder on the way to {root} is a link to another place or belongs to another account, so nothing was set up or changed. Have an administrator fix the folders listed under Which folders, then press Check again."),
            Cant::Above => format!("Other accounts on this PC can rename or delete {top}, a folder the picture and video maker would go inside, so a program could be swapped into it. Windows sets up new folders this way, so nothing is wrong with this PC, and nothing was set up or changed. Wait for a Hideout update that puts it in a folder only you can change, or have an administrator remove other accounts' rights to rename or delete the folders listed under Which folders. Then press Check again."),
            Cant::NotLocked => format!("Other accounts on this PC can change what is in {root}, so nothing was set up or changed. Hideout never changes who can use a folder. Have an administrator make {root} changeable only by you, Windows and administrators, then press Check again."),
            Cant::Unreadable => format!("Hideout couldn't read who can change {root}, so nothing was set up. Close programs that may be using it, then press Check again."),
            Cant::Python => {
                let v = &cx.python;
                format!("Setting up runs Python {v}, which is on this PC, but other accounts can change it where it is installed, so it isn't used. Reinstall Python {v} with \"Install for all users\" ticked (it then goes in C:\\Program Files), then press Check again.")
            }
            Cant::Uv => "Setting up runs uv, which is on this PC, but other accounts can change it where it is, so it isn't used. Put uv in a folder only you and administrators can change, then press Check again.".into(),
            Cant::ProgramUnreadable => "Hideout couldn't read who can change a program that setting up runs, so nothing was set up. Close programs that may be using it, then press Check again.".into(),
            Cant::Inside => format!("Something already in {root} is a link or can be changed by other accounts, so nothing in it was used and nothing was touched. Empty {root} (Show folder opens it), then press Check again."),
            Cant::NoPython => format!("Setting up needs Python {} installed for all users, and it isn't on this PC. Install Python {} with \"Install for all users\" ticked, then press Check again.", cx.python, cx.python),
            Cant::NoUv => "Setting up needs uv, a small free program, and it isn't on this PC. Install uv, then press Check again.".into(),
            Cant::UvOld { found: (a, b, c) } => format!("Setting up needs uv {} or newer, and this PC has {a}.{b}.{c}. Update uv, then press Check again.", cx.uv_min),
            Cant::UvAnswer => "uv on this PC didn't answer as expected, so nothing was set up. Reinstall uv, then press Check again.".into(),
            Cant::Odd => format!("Something in {root} isn't what setting up expects, so it stopped without changing it. Empty {root} (Show folder opens it), then press Check again."),
        }
    }
}

// ---- where a stopped run lands (2.5) ----

/// The state a run's end leaves the block in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Land {
    /// E1: not set up (nothing was kept that setting up needs to carry on from).
    NotSet,
    /// E2: it can't be set up here.
    Cant(Cant),
    /// E13: a changed copy.
    Repair,
    /// E14: not finished.
    NotFinished,
    /// E15: paused for Gaming mode; it carries on by itself.
    Paused(Cause),
    /// E15: the card of the download that stopped stays drawn, with its own words and buttons.
    Card,
    /// E15: the online parts question.
    Question,
    /// E6: set up, but the video model wasn't downloaded.
    ModelDeclined,
}

/// What a failure of the run says and where it leaves the block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landing {
    pub land: Land,
    /// The state's line (None: the card's own words, or the state's default).
    pub line: Option<String>,
    /// The answer in the said line (labelled Set up), when the run's end is an answer.
    pub said: Option<String>,
    /// Show folder is drawn.
    pub show_folder: bool,
}

impl Landing {
    pub fn at(land: Land, line: impl Into<String>) -> Landing {
        Landing {
            land,
            line: Some(line.into()),
            said: None,
            show_folder: false,
        }
    }
}

/// The drive of `folder` as `C:` (the first two characters when they name a drive).
pub fn drive_of(folder: &str) -> String {
    let b = folder.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        format!("{}:", folder[..1].to_ascii_uppercase())
    } else {
        "this drive".to_string()
    }
}

/// Maps a refusal of the install folder to why it can't be set up here.
pub fn cant_of(r: &Refusal) -> Cant {
    match r {
        Refusal::NotAllowed(_) => Cant::Settings,
        Refusal::Hard(_) => Cant::Hard,
        Refusal::Above(_) => Cant::Above,
        Refusal::NotLocked => Cant::NotLocked,
        Refusal::Unreadable => Cant::Unreadable,
        Refusal::Tool(_) => Cant::ProgramUnreadable,
        Refusal::Inside(_) => Cant::Inside,
    }
}

/// What a failed run says (the plan's table 2.5). `top` is the highest folder of the problem list.
pub fn landing(f: &Failure, cx: &Cx, top: &str) -> Landing {
    let cant = |c: Cant| {
        let show = c.shows_folder();
        let mut l = Landing::at(Land::Cant(c.clone()), c.line(cx, top));
        l.show_folder = show;
        l
    };
    let drive = if cx.drive.is_empty() {
        "this drive".to_string()
    } else {
        cx.drive.clone()
    };
    match f {
        Failure::Gaming(c) => Landing::at(Land::Paused(c.clone()), c.setup()),
        Failure::Folder(r) => cant(cant_of(r)),
        Failure::Program { which, why } => match why {
            Refusal::Unreadable => cant(Cant::ProgramUnreadable),
            _ => cant(match which {
                Program::Python => Cant::Python,
                Program::Uv => Cant::Uv,
            }),
        },
        Failure::Pin(_) | Failure::LockDiffers => cant(Cant::Settings),
        Failure::NeedsRepair(_) | Failure::CheckFailed { .. } => Landing {
            land: Land::Repair,
            line: Some(needs_repair(&cx.folder)),
            said: None,
            show_folder: true,
        },
        Failure::Odd(_) | Failure::Unpack(unpack::Error::Exists) => cant(Cant::Odd),
        Failure::Unfinished(_) => {
            let mut l = Landing::at(
                Land::NotFinished,
                format!(
                    "Setting up couldn't finish writing in {}. Check that the drive has room and isn't failing, then press Carry on.",
                    cx.root
                ),
            );
            l.show_folder = true;
            l
        }
        Failure::NoRoom { need, free } => Landing::at(
            Land::NotSet,
            format!(
                "There isn't enough room on {drive}: setting up needs {} free and {drive} has {} free. Free up {} on {drive}, then press Set up.",
                bytes_words(*need, true),
                bytes_words(*free, false),
                bytes_words(need.saturating_sub(*free), true),
            ),
        ),
        Failure::Fetch { what, why } => match (what, why) {
            (What::Archive, Fetched::Declined) => Landing {
                land: Land::NotSet,
                line: None,
                said: Some(
                    "Nothing was downloaded, so it isn't set up. Press Set up when you want it."
                        .into(),
                ),
                show_folder: false,
            },
            (What::Model(_), Fetched::Declined) => {
                let m = cx.model.clone().unwrap_or_else(|| "the video model".into());
                Landing::at(
                    Land::ModelDeclined,
                    format!(
                        "Set up. {m} wasn't downloaded, so videos can't be made yet. Press Get {m} when you want it, or pick another under Models."
                    ),
                )
            }
            // A paused, failed or full download keeps its card, with the card's own words.
            (_, Fetched::Stopped(crate::download::Why::Gaming)) => Landing {
                land: Land::Paused(Cause::Unnamed),
                line: None,
                said: None,
                show_folder: false,
            },
            _ => Landing {
                land: Land::Card,
                line: None,
                said: None,
                show_folder: false,
            },
        },
        Failure::Mismatch => Landing::at(
            Land::NotSet,
            "The download isn't the version that was tested, so it was deleted and nothing was unpacked. Press Set up to download it again.",
        ),
        Failure::Unpack(e) => match e {
            unpack::Error::Corrupt => Landing::at(
                Land::NotSet,
                "The download is damaged, so it was deleted and nothing was unpacked. Press Set up to download it again.",
            ),
            unpack::Error::Rejected(_) | unpack::Error::TooBig => Landing::at(
                Land::NotSet,
                "The download has something in it that can't be put on this PC safely, so nothing was unpacked and nothing was changed. Press Set up to try once more; if it says this again, leave it for now.",
            ),
            unpack::Error::Stopped => {
                Landing::at(Land::Paused(Cause::Unnamed), Cause::Unnamed.setup())
            }
            unpack::Error::Exists => cant(Cant::Odd),
            unpack::Error::Disk(_) => disk(&drive),
        },
        Failure::Disk(_) => disk(&drive),
        Failure::NoPython => cant(Cant::NoPython),
        Failure::NoUv => cant(Cant::NoUv),
        Failure::UvOld { found } => cant(Cant::UvOld { found: *found }),
        Failure::Uv { step, .. } => match step {
            Step::Python => cant(Cant::UvAnswer),
            Step::Requirements => Landing::at(
                Land::NotFinished,
                "Adding its parts didn't work. What was downloaded is kept. Check that this PC is online, then press Carry on.",
            ),
            _ => Landing::at(
                Land::NotFinished,
                "Setting up couldn't make its own space to run in. Press Carry on to try again. If it says this again, restart Hideout first.",
            ),
        },
        Failure::UvTimeout { .. } => Landing::at(
            Land::NotFinished,
            format!(
                "A step took over {}, so it was stopped. What was already done is kept. Press Carry on to try again.",
                duration_words(crate::route_comfy::setup::uv::CALL_LIMIT.as_secs())
            ),
        ),
        Failure::NeedsWheels(_) => Landing {
            land: Land::Question,
            line: None,
            said: None,
            show_folder: false,
        },
    }
}

fn disk(drive: &str) -> Landing {
    let on = on_drive(drive);
    Landing::at(
        Land::NotFinished,
        format!(
            "The disk wouldn't take the files. Check that {on} has room and isn't failing, then press Carry on."
        ),
    )
}

/// P2: the question about the online parts was answered Not now.
pub const PARTS_DECLINED: &str = "The parts it needs weren't downloaded, so it isn't set up yet. What was already done is kept. Press Carry on when you want them.";

// ---- E16: why it can't start, and the same words on a job's page (3.2) ----

/// Where a start failure is said: the Engines block ends with "press Check", a job's page with
/// "press Retry".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Engines,
    Job,
}

fn then(form: Form) -> &'static str {
    match form {
        Form::Engines => "Check",
        Form::Job => "Retry",
    }
}

/// S1 to S4: the line for a start that failed, in the form of the place that says it. `None` for
/// the codes whose words are another's (gaming, the reservation, room, quitting, the card's lock).
pub fn cant_start(f: &GenFailure, form: Form) -> Option<String> {
    let p = then(form);
    Some(match f {
        GenFailure::NotAllowed => format!(
            "Hideout needs your OK to start the picture and video maker. Press Allow on the Workbench's card on Hideout's Apps page, then press {p}."
        ),
        GenFailure::PortTaken => format!(
            "Another program on this PC is already answering where the picture and video maker starts, so it isn't used. Close that program, then press {p}."
        ),
        GenFailure::StartFailed | GenFailure::Unreadable => match form {
            Form::Job => "The picture and video maker didn't start. Press Retry. If it fails again, restart Hideout.".into(),
            Form::Engines => "The picture and video maker didn't start. Press Check. If it fails again, restart Hideout.".into(),
        },
        GenFailure::HubRefused { .. } => format!(
            "This version of Hideout can't start the picture and video maker. Update Hideout, then press {p}."
        ),
        _ => return None,
    })
}

/// "an hour", "2 hours", else the usual words for a length of time.
pub fn long_words(s: u64) -> String {
    match s {
        3600 => "an hour".into(),
        s if s >= 7200 && s.is_multiple_of(3600) => format!("{} hours", s / 3600),
        s => duration_words(s),
    }
}

/// A job that ended without making anything, as its page says it (3.2). Gaming, the card set
/// aside and the card's lock are the start's words; "Next in line" is never a failure.
pub fn job_failure(f: &JobFailure, video: bool, job_max_s: u64) -> String {
    use crate::generate::words::Cause as C;
    let kind = if video { "video" } else { "picture" };
    match f {
        JobFailure::Start(g) => match g {
            GenFailure::Gaming => Cause::Unnamed.engine(),
            GenFailure::Reserved => RESERVED.into(),
            GenFailure::GpuBusy => "Another AI job is still using the GPU. Press Retry in a minute.".into(),
            GenFailure::Room { need_mib, free_mib } => {
                crate::page::no_fit_words(if video { "the video" } else { "the picture" }, *need_mib, *free_mib)
            }
            GenFailure::Quitting => C::Closed.words(),
            GenFailure::Busy => "Next in line.".into(),
            GenFailure::NotSetUp | GenFailure::Changed => C::NotSetUp.words(),
            other => cant_start(other, Form::Job).unwrap_or_default(),
        },
        JobFailure::Template(_) => format!(
            "This {kind} can't be made with the picture and video maker on this PC. Nothing was made. Update Hideout, then press Retry."
        ),
        JobFailure::Model { model, file } => format!(
            "{model} needs {file}, which isn't on this PC. Get it under Models on the Workbench page, then press Retry."
        ),
        JobFailure::Crashed => C::Crashed.words(),
        JobFailure::Oom => C::Memory { faster: false }.words(),
        JobFailure::TooLong => format!(
            "This ran for over {}, so it was stopped. Nothing was saved. Open Change it and make another, pick a shorter length or Draft, then press Make it.",
            long_words(job_max_s)
        ),
        JobFailure::Failed("no event stream") => "This version of Hideout can't make pictures or videos yet. Nothing was made. Update Hideout when a newer version is out, then press Retry.".into(),
        JobFailure::Failed("the job was interrupted") => "Making it was stopped from outside Hideout. Nothing was saved. Press Retry.".into(),
        JobFailure::Failed("an output was refused") => "It was made, but its file couldn't be taken in safely, so it was removed. Press Retry.".into(),
        JobFailure::Failed(_) => "Making this didn't work. Nothing was saved. Press Retry. If it fails again, pick Draft or a shorter length under Change it and make another.".into(),
    }
}

/// A press before Hideout has heard whether a game is running: it starts by itself in a moment.
pub fn game_not_known() -> String {
    "Setting up starts in a moment: Hideout is still finding out whether a game is running."
        .to_string()
}

/// A download that couldn't start at all (the folder it goes in can't be used). Trying again
/// meets the same refusal, so the line says what is true and what to do: nothing was changed, and a
/// newer Hideout is the way on.
pub fn download_unusable() -> String {
    "This download can't start here: the folder it goes in can't be used. Nothing was downloaded and nothing was changed. Update Hideout when a newer version is out.".to_string()
}
