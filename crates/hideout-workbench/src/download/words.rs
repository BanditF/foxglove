//! The words of the download card and its lines (G4e; plan `g4-plan.md` section 5.2, "Download
//! card and lines"), in one place. A control's words are its accessible name.
//!
//! The user knows these as the app, this PC and the file's own name. No internal word reaches
//! them: the banned-words test (`tests/download.rs`) reads every constant and every function
//! here. A size nobody knows is "not known", never a zero and never a promise that it fits.
//! The ellipsis (U+2026) and the middle dot (U+00B7) are escapes, so no editor can change them.

// ---- buttons ----
pub const DOWNLOAD: &str = "Download";
pub const NOT_NOW: &str = "Not now";
pub const PAUSE: &str = "Pause";
pub const CANCEL: &str = "Cancel";
pub const CARRY_ON: &str = "Carry on";
pub const DOWNLOAD_AGAIN: &str = "Download again";
pub const CHECK_AGAIN: &str = "Check again";
/// Closes a card that has nothing more to ask (an addition to the plan: every state that ends
/// the download has one button to leave by).
pub const CLOSE: &str = "Close";

// ---- the ask ----
pub fn title(title: &str) -> String {
    format!("Download {title}?")
}

pub fn file(file: &str) -> String {
    format!("File: {file}")
}

pub fn from(host: &str) -> String {
    format!("From: {host}")
}

/// "Size: {size}", or "Size: not known".
pub fn size(bytes: Option<u64>) -> String {
    match bytes {
        Some(b) => format!("Size: {}", bytes_words(b, true)),
        None => "Size: not known".to_string(),
    }
}

pub fn saved_to(folder: &str) -> String {
    format!("Saved to: {folder}")
}

/// "Free space after: {free} on {drive}" when the size and the free space are both known and
/// it fits; "Free space now: {free} on {drive}" otherwise; "Free space now: not known" when
/// the PC can't say.
pub fn free(free_now: Option<u64>, after: Option<u64>, drive: &str) -> String {
    match (free_now, after) {
        (Some(_), Some(after)) => {
            format!("Free space after: {} on {drive}", bytes_words(after, false))
        }
        (Some(now), None) => format!("Free space now: {} on {drive}", bytes_words(now, false)),
        (None, _) => "Free space now: not known".to_string(),
    }
}

pub const NOTE: &str = "It's checked against the version we tested before it's used. You can pause it and carry on later.";
/// Under Pause and Cancel while something is downloaded: what Cancel deletes. With several files
/// the ones already finished are kept.
pub fn cancel_note(several: bool) -> &'static str {
    if several {
        "Cancel deletes the file being downloaded now. Files already finished are kept."
    } else {
        "Cancel deletes what has been downloaded so far."
    }
}

/// "{file} \u{b7} already on this PC": a file that needs no yes.
pub fn have_file(file: &str) -> String {
    format!("{file} \u{b7} already on this PC")
}

// ---- running ----
pub fn progress(title: &str, done: u64, total: Option<u64>) -> String {
    match total {
        Some(t) if t > 0 => format!(
            "Downloading {title}: {} of {} ({}%)",
            bytes_words(done, false),
            bytes_words(t, true),
            (u128::from(done.min(t)) * 100 / u128::from(t)) as u64
        ),
        _ => format!("Downloading {title}: {} so far", bytes_words(done, false)),
    }
}

pub fn checking(title: &str) -> String {
    format!("Checking {title}\u{2026}")
}

pub fn done(title: &str) -> String {
    format!("{title} is downloaded and checked.")
}

pub fn already(title: &str) -> String {
    format!("{title} is already on this PC.")
}

pub fn paused(done: u64, total: Option<u64>) -> String {
    match total {
        Some(t) => format!(
            "Paused at {} of {}.",
            bytes_words(done, false),
            bytes_words(t, true)
        ),
        None => format!("Paused at {}.", bytes_words(done, false)),
    }
}

pub const GAMING: &str = "Paused while you're gaming. It carries on when you stop.";

pub fn restarted(host: &str) -> String {
    format!("{host} couldn't carry on from where it stopped, so the download started again from the beginning.")
}

// ---- refusals: each says what to do next ----
/// Too little room before the first byte (`rest`: for the files still to come on a card whose
/// first ones are finished). The need is the size plus room to spare.
pub fn no_space(title: &str, need: u64, free: u64, drive: &str, rest: bool) -> String {
    let what = if rest { "the rest of " } else { "" };
    format!(
        "There isn't enough room for {what}{title}: it needs {} free (its size plus room to spare) and {drive} has {} free. Free up {} on {drive}, then press Check again.",
        bytes_words(need, true),
        bytes_words(free, false),
        bytes_words(need.saturating_sub(free), true)
    )
}

/// The disk filled while downloading.
pub fn disk_full(drive: &str) -> String {
    format!("The download stopped: {drive} is full. What's downloaded is kept. Free up some room, then press Carry on.")
}

pub const MISMATCH: &str = "The downloaded file isn't the version we tested, so it was deleted. Nothing was used. Press Download again to try once more.";

pub const MISMATCH_AGAIN: &str = "It came back different again, so it can't be used right now. Nothing on this PC was changed. Press Close and leave it for now.";

pub fn offline(host: &str) -> String {
    format!("The download stopped: {host} can't be reached. What's downloaded is kept. Press Carry on when you're online.")
}

pub fn sign_in(host: &str) -> String {
    format!("{host} gives this file only to signed-in accounts, so it can't be downloaded from here. Nothing was downloaded. Press Close and leave it for now.")
}

pub fn gone(host: &str) -> String {
    format!("{host} doesn't have this file any more. Nothing was downloaded. Press Close and leave it for now.")
}

/// A redirect off the list: `from` sent it to `to` (empty when there is no usable address); `many`:
/// it kept sending the download on.
pub fn unexpected_host(from: &str, to: &str, many: bool) -> String {
    let who = if from.is_empty() {
        "The file's host"
    } else {
        from
    };
    let what = if many {
        format!("{who} kept sending the download elsewhere")
    } else if to.is_empty() {
        format!("{who} sent the download somewhere unexpected")
    } else {
        format!("{who} tried to send the download to {to}")
    };
    format!("{what}, so it was stopped. Nothing was kept. Press Close, and try again later.")
}

/// An answer that was not the file: a server error, a certificate or protocol failure, a short body.
pub fn bad_answer(host: &str) -> String {
    format!("The download stopped: {host} didn't send the file properly. What's downloaded is kept. Press Carry on to try again.")
}

/// Another download of this file is in progress.
pub fn busy(title: &str) -> String {
    format!("{title} is already being downloaded. Wait for that to finish, then open this again.")
}

/// A different file with this name is already in the folder.
pub fn exists(file: &str, folder: &str) -> String {
    format!("A different file named {file} is already in {folder}, so nothing was downloaded and that file was left alone. Move it somewhere else, then press Download again.")
}

pub const DISK_ERROR: &str = "The download stopped: the disk wouldn't take it. What's downloaded is kept. Check the drive, then press Carry on.";

pub const UNUSABLE: &str = "This download can't start: its folder inside the app's own folder can't be used. Nothing was downloaded. Press Close.";

pub fn cancelled(several: bool) -> String {
    if several {
        "Cancelled. The unfinished file is deleted.".to_string()
    } else {
        "Cancelled. What was downloaded is deleted.".to_string()
    }
}

/// A size in words: GB with one decimal from one GB up, else whole MB, else whole KB; the
/// way Task Manager counts (1024). `up` rounds a need up, and a free amount is rounded down,
/// so the two never read alike when the need is bigger. A size of 0 is never drawn as "0 KB":
/// it reads "less than 1 KB".
pub fn bytes_words(b: u64, up: bool) -> String {
    const KB: u64 = 1 << 10;
    const MB: u64 = 1 << 20;
    const GB: u64 = 1 << 30;
    let div = |n: u64, unit: u64| if up { n.div_ceil(unit) } else { n / unit };
    if b >= GB {
        let tenths = if up {
            (u128::from(b) * 10).div_ceil(u128::from(GB))
        } else {
            u128::from(b) * 10 / u128::from(GB)
        };
        if tenths % 10 == 0 {
            format!("{} GB", tenths / 10)
        } else {
            format!("{}.{} GB", tenths / 10, tenths % 10)
        }
    } else if b >= MB {
        format!("{} MB", div(b, MB))
    } else if b >= KB {
        format!("{} KB", div(b, KB))
    } else {
        "less than 1 KB".to_string()
    }
}
