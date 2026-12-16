//! The words of pictures and videos in the Workbench (G5a; plan `review\workbench\g5-ux-plan.md`
//! §8: S1 to S18, the finished, stopped and failed lines of S34, S38 to S41, S43, S44), in one
//! place, as the plan writes them. A control's words are its accessible name.
//!
//! The user knows these as pictures, videos and the app. No internal word reaches them: the
//! banned-words test (`tests/generate.rs`) reads every constant and every function here.
//! Curly quotes (U+201C, U+201D), the middle dot (U+00B7), the multiplication sign (U+00D7) and
//! the ellipsis (U+2026) are written as escapes, so no editor can change them.

use crate::page::duration_words;

/// A title in curly quotes: `\u{201c}title\u{201d}`.
fn quoted(title: &str) -> String {
    format!("\u{201c}{title}\u{201d}")
}

// ---- S1 to S8: the section ----
pub const HEADING: &str = "Pictures and videos";
pub const LEAD: &str =
    "Make pictures and videos on this PC from a description. Nothing leaves this PC.";
pub const NEW: &str = "New picture or video";
pub const OPEN_FOLDER: &str = "Open folder";
pub const SHOW_LABEL: &str = "Show";
pub const SHOW_ALL: &str = "Pictures and videos";
pub const SHOW_PICTURES: &str = "Pictures";
pub const SHOW_VIDEOS: &str = "Videos";
pub const ORDER_LABEL: &str = "Order";
pub const NEWEST: &str = "Newest first";
pub const OLDEST: &str = "Oldest first";

/// S7: "Showing {n} of {total}."
pub fn count(n: usize, total: usize) -> String {
    format!("Showing {n} of {total}.")
}

/// S8: "Show {n} more"
pub fn more(n: usize) -> String {
    format!("Show {n} more")
}

// ---- S9: captions ----
/// "Picture · {w} × {h}"
pub fn picture_caption(w: u32, h: u32) -> String {
    format!("Picture \u{b7} {w} \u{d7} {h}")
}

/// "Video · {m:ss} · with sound" or "Video · {m:ss} · no sound". A length nobody knows is left
/// out, never shown as 0:00.
pub fn video_caption(seconds: Option<u32>, sound: bool) -> String {
    let sound = if sound { "with sound" } else { "no sound" };
    match seconds {
        Some(s) => format!("Video \u{b7} {}:{:02} \u{b7} {sound}", s / 60, s % 60),
        None => format!("Video \u{b7} {sound}"),
    }
}

/// Under a video on its page.
pub const PLAYS: &str = "Plays in your usual video player.";

// ---- S10: Making now ----
pub const MAKING_NOW: &str = "Making now";

/// "“{title}”." and, with others waiting, "“{title}”. {n} more waiting."
pub fn making(title: &str, waiting: usize) -> String {
    if waiting == 0 {
        format!("{}.", quoted(title))
    } else {
        format!("{}. {waiting} more waiting.", quoted(title))
    }
}

/// "Paused while you're gaming: {n} waiting. Making carries on by itself when Gaming mode is off in the tray menu."
pub fn paused(waiting: usize) -> String {
    format!(
        "Paused while you're gaming: {waiting} waiting. Making carries on by itself when Gaming mode is off in the tray menu."
    )
}

// ---- S11 to S13 ----
pub const NO_PICTURES: &str = "No pictures yet.";
pub const NO_VIDEOS: &str = "No videos yet.";
pub const NOT_SET_UP: &str = "Making pictures and videos isn't set up on this PC yet. Press Set up to see what it needs to download.";
pub const SET_UP: &str = "Set up\u{2026}";

/// S13: Open folder didn't open File Explorer.
pub fn no_explorer_folder(path: &str) -> String {
    format!("Couldn't open File Explorer. Your pictures and videos are in {path}.")
}

// ---- S15: the list's group ----
/// "Saved in {path}", at most 120 characters, the path cut in the middle.
pub fn saved_in(path: &str) -> String {
    const LEAD: &str = "Saved in ";
    format!(
        "{LEAD}{}",
        middle(path, super::NOTE_CHARS - LEAD.chars().count())
    )
}

/// `s` cut to `max` characters with "…" in the middle, so that both ends of a path stay.
pub fn middle(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max || max < 3 {
        return s.to_string();
    }
    let keep = max - 1;
    let (head, tail) = (keep.div_ceil(2), keep / 2);
    let head: String = s.chars().take(head).collect();
    let tail: String = s.chars().skip(n - tail).collect();
    format!("{head}\u{2026}{tail}")
}

// ---- S16: the marks' words ----
pub const WAITING: &str = "Waiting";
pub const MAKING: &str = "Making";
pub const NEEDS_GO: &str = "Needs your go";
pub const DIDNT_FINISH: &str = "Didn't finish";
pub const DONE: &str = "Done";

// ---- S17 and S39: what Delete asks ----
pub const DELETE: &str = "Delete";
pub const DELETE_FOREVER: &str = "Delete forever";
pub const KEEP: &str = "Keep it";

/// What Delete removes, for the question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removes {
    /// A finished picture: its file goes.
    Picture,
    /// A finished video: its file goes.
    Video,
    /// Waiting or being made: it stops, nothing is saved.
    Making,
    /// No file was saved for it.
    Nothing,
}

/// The longest question the hub keeps (contract §5.10: 240 bytes).
const ASK_BYTES: usize = 240;

/// S17: the question of the row's confirm and of the page's. The title is cut so that the whole
/// question fits the hub's 240 bytes.
pub fn ask(title: &str, what: Removes) -> String {
    let tail = match what {
        Removes::Picture => "Its picture file is removed from this PC.",
        Removes::Video => "Its video file is removed from this PC.",
        Removes::Making => "Making it stops now, and nothing is saved.",
        Removes::Nothing => "Nothing was saved for it.",
    };
    let fixed = format!("Delete {} forever? {tail}", quoted(""));
    let room = ASK_BYTES.saturating_sub(fixed.len());
    let mut title: String = title.to_string();
    while title.len() > room {
        title.pop();
    }
    format!("Delete {} forever? {tail}", quoted(&title))
}

// ---- S18, S40: what a press answers ----
/// The row's refusal when the file is in use (at most 64 bytes).
pub const IN_USE_ROW: &str = "Its file is open in another app. Close it, then press Delete.";
/// The page's, after Delete forever.
pub const IN_USE_PAGE: &str = "Its file is open in another app. Close it, then press Delete again.";
/// The existing refusal of a delete (`service::words::DELETE_FAILED`), at most 64 bytes.
pub const DELETE_FAILED: &str = "Couldn't delete it. Press Delete again.";

/// S40c: Show file didn't open File Explorer.
pub fn no_explorer_file(path: &str) -> String {
    format!("Couldn't open File Explorer. The file is at {path}.")
}

/// S40d: Play didn't start a player.
pub fn no_player(path: &str) -> String {
    format!("Couldn't open a video player. The video is at {path}. Press Show file to find it.")
}

// ---- buttons of a job's page (S38) ----
pub const PLAY: &str = "Play";
/// Existing (`earlier::words::SHOW_FILE`).
pub const SHOW_FILE: &str = crate::earlier::words::SHOW_FILE;

// ---- the page's state line (S34) ----
pub const PICTURE: &str = "Picture";
pub const VIDEO: &str = "Video";

/// "Done. Took {d}.", or "Done." when the time taken isn't known.
pub fn done(took_s: Option<u64>) -> String {
    match took_s {
        Some(s) => format!("Done. Took {}.", duration_words(s.max(1))),
        None => "Done.".to_string(),
    }
}

pub const STOPPED: &str = "Stopped. Nothing was saved.";
pub const CANCELLED: &str = "Cancelled before it started.";

// ---- S41 and S43: failures, each with its next step ----
/// Why a job didn't finish, with what its line needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cause {
    /// Not enough graphics memory mid-run; `faster`: the kind has a faster version.
    Memory { faster: bool },
    /// Another program left too little room for the model (existing words).
    NoRoom {
        model: String,
        need_mib: u64,
        free_mib: u64,
    },
    /// The maker stopped or crashed.
    Crashed,
    /// Hideout closed while it was being made.
    Closed,
    /// The drive was full.
    DriveFull { drive: String },
    /// It was made but couldn't be saved.
    NotSaved { folder: String },
    /// The model is gone since it was queued.
    ModelGone { model: String },
    /// Making isn't set up any more.
    NotSetUp,
    /// The age check.
    Age,
}

impl Cause {
    /// The failed job's line.
    pub fn words(&self) -> String {
        self.words_in(true)
    }

    /// The failed job's line; `paths` false names no drive or folder (a surface that shows none).
    pub fn words_in(&self, paths: bool) -> String {
        match self {
            Cause::Memory { faster: true } => "There wasn't enough graphics memory to finish it. Press Make the faster one, or press Retry to try the same again.".into(),
            Cause::Memory { faster: false } => "There wasn't enough graphics memory to finish it. Close what else uses the graphics card, then press Retry.".into(),
            Cause::NoRoom { model, need_mib, free_mib } => {
                crate::page::no_fit_words(model, *need_mib, *free_mib)
            }
            Cause::Crashed => "Making it stopped unexpectedly. Press Retry. If it happens again, restart Hideout.".into(),
            Cause::Closed => "Hideout closed while this was being made, so it wasn't finished. Press Retry.".into(),
            Cause::DriveFull { drive } => {
                let drive = if paths { drive.as_str() } else { "the drive" };
                format!("There isn't enough free space on {drive} to save it. Free some space, then press Retry.")
            }
            Cause::NotSaved { folder } => {
                let folder = if paths { folder.as_str() } else { "the outputs folder" };
                format!("It was made, but it couldn't be saved in {folder}. Check that the drive has space and the folder can be written to, then press Retry.")
            }
            Cause::ModelGone { model } => format!("{model} isn't on this PC any more. Get it under Models on the Workbench page, then press Retry."),
            Cause::NotSetUp => NOT_SET_UP.into(),
            Cause::Age => "This can't be made: the description reads as sexual content with someone under 18. Change the description, then press Make it.".into(),
        }
    }
}

/// S43: a finished job whose file isn't there. `folder` None: a surface that shows no path.
pub fn file_missing(folder: Option<&str>) -> String {
    let folder = folder.unwrap_or("the outputs folder");
    format!("Its file isn't in {folder} any more. It may have been moved or deleted outside Hideout. Press Delete to take it off the list.")
}

// ---- S44: what this job used ----
pub const RECAP: &str = "What you asked for";
pub const DESCRIPTION: &str = "Description";

/// "Made with {model} · Seed {seed} · {date and time}"
pub fn made_with(model: &str, seed: u64, made: &str) -> String {
    format!("Made with {model} \u{b7} Seed {seed} \u{b7} {made}")
}

/// "File: {path}"
pub fn file_line(path: &str) -> String {
    format!("File: {path}")
}
