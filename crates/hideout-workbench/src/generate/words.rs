//! The words of pictures and videos in the Workbench (G5a; plan `review\workbench\g5-ux-plan.md`
//! §8: S1 to S18, the finished, stopped and failed lines of S34, S38 to S41, S43, S44), in one
//! place, as the plan writes them. A control's words are its accessible name.
//!
//! The user knows these as pictures, videos and the app. No internal word reaches them: the
//! banned-words test (`tests/generate.rs`) reads every constant and every function here.
//! Curly quotes (U+201C, U+201D), the middle dot (U+00B7), the multiplication sign (U+00D7) and
//! the ellipsis (U+2026) are written as escapes, so no editor can change them.

use crate::page::duration_words;
use crate::route_comfy::gen::GenFailure;
use crate::route_comfy::job::JobFailure;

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
    // ---- G5b: what a job can fail with (ux-plan-engines-pictures 3.2, ux-plan-g5b 3.2) ----
    /// S1: the hub wants the user's OK to start the maker.
    NotAllowed,
    /// S2: another program answers where the maker starts.
    PortTaken,
    /// S3: the maker didn't start.
    StartFailed,
    /// S4: this version can't start the maker.
    HubRefused,
    /// Another AI job still uses the graphics card.
    GpuBusy,
    /// S5: the settings of this kind can't be used.
    Template { video: bool },
    /// S6: this build has no event stream.
    NoStream,
    /// A file of the model is missing: the model's title and the file's name.
    ModelFile { model: String, file: String },
    /// S84: the model's files are gone and another model is all here.
    ModelGoneOther { model: String, other: String },
    /// S84b: the model isn't in this version of the app.
    ModelUnlisted { model: String },
    /// S7: it ran past the time limit (seconds).
    TooLong { limit_s: u64 },
    /// S8: stopped from outside Hideout.
    Interrupted,
    /// S9: its file couldn't be taken in.
    RefusedOutput,
    /// S10: anything else.
    Other,
    /// V11: Hideout closed while it waited.
    ClosedWaiting,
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
            Cause::Age => AGE.into(),
            Cause::NotAllowed => cant(GenFailure::NotAllowed),
            Cause::PortTaken => cant(GenFailure::PortTaken),
            Cause::StartFailed => cant(GenFailure::StartFailed),
            Cause::HubRefused => cant(GenFailure::HubRefused { code: 0 }),
            Cause::GpuBusy => "Another AI task is still using the graphics card. Press Retry in a minute.".into(),
            Cause::Template { video } => {
                crate::maker::words::job_failure(&JobFailure::Template(""), *video, 0)
            }
            Cause::NoStream => {
                crate::maker::words::job_failure(&JobFailure::Failed("no event stream"), false, 0)
            }
            Cause::ModelFile { model, file } => format!("{model} needs {file}, which isn't on this PC. Get it under Models on the Workbench page, then press Retry."),
            Cause::ModelGoneOther { model, other } => format!("{model} isn't on this PC any more. Open Change it and make another and pick {other} under Video model, then press Make it. Or get {model} under Models on the Workbench page, then press Retry."),
            Cause::ModelUnlisted { model } => format!("{model} isn't in this version of the app. Open Change it and make another and pick another video model, then press Make it."),
            Cause::TooLong { limit_s } => {
                crate::maker::words::job_failure(&JobFailure::TooLong, true, *limit_s)
            }
            Cause::Interrupted => "Making it was stopped from outside Hideout. Nothing was saved. Press Retry.".into(),
            Cause::RefusedOutput => "It was made, but its file couldn't be taken in safely, so it was removed. Press Retry.".into(),
            Cause::Other => "Making this didn't work. Nothing was saved. Press Retry. If it fails again, pick a faster quality or a shorter length under Change it and make another.".into(),
            Cause::ClosedWaiting => CLOSED_WAITING.into(),
        }
    }

    /// The failure of a job the client reported, as the page keeps it. `video`: the kind;
    /// `limit_s`: `job_max_s`. A start that is the page's own business (gaming, the card set
    /// aside, our own line) is not a failure and gives None.
    pub fn of_job(f: &JobFailure, video: bool, limit_s: u64) -> Option<Cause> {
        Some(match f {
            JobFailure::Start(g) => match g {
                GenFailure::NotAllowed => Cause::NotAllowed,
                GenFailure::PortTaken => Cause::PortTaken,
                GenFailure::StartFailed | GenFailure::Unreadable => Cause::StartFailed,
                GenFailure::HubRefused { .. } => Cause::HubRefused,
                GenFailure::GpuBusy => Cause::GpuBusy,
                GenFailure::Room { need_mib, free_mib } => Cause::NoRoom {
                    model: if video { "the video" } else { "the picture" }.into(),
                    need_mib: *need_mib,
                    free_mib: *free_mib,
                },
                GenFailure::Quitting => Cause::Closed,
                // Not set up, or a copy that changed: Set up opens the Engines block, which says
                // which and what to do (Show folder for a changed copy).
                GenFailure::NotSetUp | GenFailure::Changed => Cause::NotSetUp,
                GenFailure::Gaming | GenFailure::Reserved | GenFailure::Busy => return None,
            },
            JobFailure::Template(_) => Cause::Template { video },
            JobFailure::Model { model, file } => Cause::ModelFile {
                model: model.clone(),
                file: file.clone(),
            },
            JobFailure::Crashed => Cause::Crashed,
            JobFailure::Oom => Cause::Memory { faster: false },
            JobFailure::TooLong => Cause::TooLong { limit_s },
            JobFailure::Failed("no event stream") => Cause::NoStream,
            JobFailure::Failed("the job was interrupted") => Cause::Interrupted,
            JobFailure::Failed("an output was refused") => Cause::RefusedOutput,
            JobFailure::Failed(_) => Cause::Other,
        })
    }
}

fn cant(f: GenFailure) -> String {
    crate::maker::words::cant_start(&f, crate::maker::words::Form::Job).unwrap_or_default()
}

/// The age check's refusal (decision 12).
pub const AGE: &str = "This can't be made: the description reads as sexual content with someone under 18. Change the description, then press Make it.";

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

// ====================================================================================
// G5b: the Generate page, the line and a job's live words (plan
// `review\workbench\ux-plan-g5b-generate.md` section 4 and `g5-ux-plan.md` section 8).
// ====================================================================================

/// Words the user never reads in a sentence of ours (plan section 0). A title or a line that has
/// one is refused by the tests, and an option title that has one is refused by the data reader.
pub const BANNED: [&str; 32] = [
    "cuda",
    "torch",
    "pytorch",
    "venv",
    "python",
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
    "vram",
    "runtime",
    "comfyui",
    "workflow",
    "template",
    "node",
    "queue",
    "job",
    "prompt",
    "seed",
    "lora",
    "checkpoint",
    "thicket",
    "session",
    "studio",
    "lms",
];

/// Whether `text` says one of the [`BANNED`] words (whole words, any case), or "LM Studio".
pub fn has_banned_word(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.split(|c: char| !c.is_alphanumeric()).any(|w| {
        // A plural says the word too: "jobs", "tokens", "templates", "branches" of "hash".
        BANNED.contains(&w)
            || [w.strip_suffix("es"), w.strip_suffix('s')]
                .into_iter()
                .flatten()
                .any(|o| BANNED.contains(&o))
    }) || lower.contains("lm studio")
}

// ---- the page (S20 to S33, V1 to V9) ----
pub const GENERATE_H: &str = NEW;
/// S20.
pub const LOCAL: &str = "Made on this PC from your description. Nothing is sent anywhere.";
/// V6.
pub const VIDEO_ONLY: &str = "This version of Hideout makes videos only.";
pub const VIDEO_MODEL: &str = "Video model";
pub const SHAPE: &str = "Shape";
pub const LENGTH: &str = "Length";
pub const QUALITY: &str = "Quality";
pub const STYLE: &str = "Style";
pub const NO_STYLE: &str = "No style";
pub const TIME: &str = "Time";
pub const HINT: &str = "Describe the picture or video";
pub const MAKE_IT: &str = "Make it";
pub const GO_TO_MODELS: &str = "Go to Models";
pub const GO_TO_ENGINES: &str = "Go to Engines";
pub const RETRY: &str = "Retry";

/// V1.
pub const V1: &str = "Making pictures and videos can't be set up on this PC yet. Engines on the Workbench page says why and what to do.";
/// V2.
pub const V2: &str = "The picture and video maker on this PC needs repair, so nothing can be made yet. Engines on the Workbench page says how.";
/// V3.
pub const V3: &str = "This version of Hideout can't make pictures or videos yet, so nothing can be made here. Update Hideout when a newer version is out.";
/// V4.
pub const V4: &str = "Making pictures and videos is being set up. Engines on the Workbench page shows how far it has got.";
/// V5b.
pub const V5B: &str = "This version of Hideout has no video model, so nothing can be made here. Update Hideout when a newer version is out.";
/// S33.
pub const S33: &str = "This kind of picture or video can't be made: its settings are damaged. Reinstall Hideout to repair them.";
/// V7.
pub const V7: &str = "Write a description first, then press Make it.";
/// S28.
pub const S28: &str = "Too long: keep it under 2,000 characters.";
/// S29.
pub const S29: &str = "Gaming mode is on. What you make waits until Gaming mode is off.";
/// S30 (the page) and S30b (a waiting job).
pub const S30: &str = "The graphics card is set aside for a game. What you make waits until you press Release GPU reservation in the tray menu.";
pub const S30B: &str = "The graphics card is set aside for a game. It starts when you press Release GPU reservation in the tray menu.";
/// V10, V11, V12.
pub const STOPPING: &str = "Stopping\u{2026}";
pub const CLOSED_WAITING: &str =
    "Hideout closed before this one started, so it wasn't made. Press Make it again.";
pub const V12: &str = "Gaming mode came on while this was being made. It isn't cut off; the picture and video maker stops when it's done.";

/// S31: none of the model's files are here.
pub fn s31(model: &str) -> String {
    format!("{model} isn't on this PC. Get it under Models on the Workbench page, then come back.")
}

/// S77: some of its files are here.
pub fn s77(model: &str, missing: usize, of: usize) -> String {
    format!("{model} is missing {missing} of its {of} files. Get them under Models on the Workbench page, then come back.")
}

/// S76: another model is all here.
pub fn s76(model: &str, other: &str) -> String {
    format!("{model} isn't all on this PC. Pick {other} under Video model, which is. Or get {model} under Models on the Workbench page.")
}

/// V5 (with the title saved beside the pick) and S78 (without one).
pub fn v5(saved: Option<&str>, other: &str) -> String {
    match saved {
        Some(s) => format!("{s}, the video model you picked, isn't in this version of the app, so {other} is used. Pick another under Video model if you like."),
        None => format!("The video model you picked isn't in this version of the app, so {other} is used. Pick another under Video model if you like."),
    }
}

/// V8: a submit that found the model's files gone.
pub fn v8(model: &str) -> String {
    format!(
        "{model} isn't all on this PC now, so nothing was started. The line above says what to do."
    )
}

/// V9: Retry or Make it again found the model's files still gone.
pub fn v9(model: &str) -> String {
    format!("Nothing was started: {model} still isn't all on this PC.")
}

/// V9b: Retry or Make it again found the model no longer in this version of the app.
pub fn v9b(model: &str) -> String {
    format!("Nothing was started: {model} isn't in this version of the app. Open Change it and make another and pick another video model.")
}

/// Too many new pictures or videos are open.
pub const TOO_MANY: &str =
    "Too many new pictures or videos are open. Close one, then press New picture or video again.";
pub const LIST_FULL: &str =
    "The list is full. Delete some pictures or videos from it, then press Make it.";
pub const LINE_FULL: &str =
    "Too many are waiting. Wait for one to finish or cancel one, then press Make it.";
/// The list was saved by a newer version of Hideout: this one only reads it.
pub fn newer_list(button: &str) -> String {
    format!(
        "Nothing was started: this list was saved by a newer version of Hideout. Update Hideout, then press {button}."
    )
}
/// Change it on the time card couldn't take the job off the list.
pub const CHANGE_FAILED: &str = "Couldn't change it. Press Change it again.";
/// The line couldn't be saved, so nothing was started.
pub const SAVE_FAILED: &str = "Nothing was started: the list couldn't be saved. Check that the drive has space, then press Make it.";

/// S75: a Video model option.
pub fn model_option(title: &str, sound: bool, all_here: bool) -> String {
    format!(
        "{title} \u{b7} {}{}",
        if sound { "with sound" } else { "no sound" },
        if all_here {
            ""
        } else {
            " \u{b7} not on this PC"
        }
    )
}

/// `s` seconds as the Time line and the buttons say them: under 90 s to 10 s ("40 seconds"), from
/// 90 s to the minute ("2 minutes"), from an hour "1 hour 10 minutes".
pub fn rounded(s: u64) -> String {
    if s < 90 {
        let ten = ((s + 5) / 10 * 10).max(10);
        return duration_words(ten);
    }
    if s < 3600 {
        return duration_words((s + 30) / 60 * 60);
    }
    let minutes = (s + 30) / 60;
    let (h, m) = (minutes / 60, minutes % 60);
    let hours = if h == 1 {
        "1 hour".to_string()
    } else {
        format!("{h} hours")
    };
    if m == 0 {
        hours
    } else {
        format!("{hours} {}", duration_words(m * 60))
    }
}

/// S26.
pub fn time_line(estimate: Option<u64>, can_pick_faster: bool) -> String {
    match estimate {
        None => "Not known yet. The first one is timed.".into(),
        Some(s) if s > super::draft::SHOW_PROGRESS_S && can_pick_faster => format!(
            "About {}. When you press Make it, you can pick a faster version.",
            rounded(s)
        ),
        Some(s) => format!("About {}.", rounded(s)),
    }
}

/// S37: the time card.
pub fn card(d: u64, faster: Option<(&str, Option<u64>)>) -> String {
    match faster {
        Some((words, Some(d2))) => format!(
            "This takes about {}. A faster version, {words}, takes about {}.",
            rounded(d),
            rounded(d2)
        ),
        Some((words, None)) => format!(
            "This takes about {}. A faster version, {words}, is available. How long it takes isn't known yet.",
            rounded(d)
        ),
        None => format!("This takes about {}.", rounded(d)),
    }
}

// ---- a job's own page (S34 to S40) ----
pub const MAKE_IT_AGAIN: &str = "Make it again";
pub const MAKE_ANOTHER: &str = "Make another like this";
pub const MAKE_FASTER: &str = "Make the faster one";
pub const CHANGE_IT: &str = "Change it";
pub const CHANGE_SECTION: &str = "Change it and make another";
pub const STOP: &str = "Stop";
pub const CANCEL: &str = "Cancel";
pub const MAKE_NEXT: &str = "Make it next";
pub const GO_CARD: &str = "Time";
pub const STARTED_ANOTHER: &str =
    "Started another one. It's at the top of Pictures and videos in the list.";
pub const GETTING_READY: &str = "Getting ready\u{2026}";
pub const MAKING_IT: &str = "Making it\u{2026}";
pub const LONGER: &str = "Taking longer than usual.";
pub const STUCK: &str =
    "Stopped. It didn't stop when asked, so the picture and video maker was closed. Nothing was saved.";

/// "Make another like this (about {d})", or without the time when it isn't known.
pub fn make_another(estimate: Option<u64>) -> String {
    match estimate {
        Some(s) => format!("{MAKE_ANOTHER} (about {})", rounded(s)),
        None => MAKE_ANOTHER.into(),
    }
}

/// "Waiting: {n} ahead of it." and "Next in line."
pub fn ahead(n: usize) -> String {
    if n == 0 {
        "Next in line.".into()
    } else {
        format!("Waiting: {n} ahead of it.")
    }
}

pub fn finishing(video: bool) -> String {
    format!(
        "Finishing the {}\u{2026}",
        if video { "video" } else { "picture" }
    )
}

/// The meter's label.
pub fn step_of(k: u64, n: u64) -> String {
    format!("Step {k} of {n}")
}

pub fn left(s: u64) -> String {
    format!("About {} left.", rounded(s))
}
