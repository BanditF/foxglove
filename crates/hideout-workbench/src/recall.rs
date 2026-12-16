//! `hideout-workbench.exe recall ...` (plan W3-2, C3): how On-call's recall test writes its
//! result into the per-PC model file ([`crate::route_local::models`]). It is a command, not the
//! app: no window, no connection to the hub, no server, no network, no model loaded or unloaded.
//! It reads and writes one file in the app's data folder and exits.
//!
//! ```text
//! recall record <model> <size> pass|fail [--file-bytes <n>] [--memory-mib <n>]
//!   (a pass needs --file-bytes: the model file's size as the server lists it)
//! recall clear <model>
//! ```
//!
//! What must hold:
//! - It prints one plain line and exits 0 when it did what was asked, 2 when the words typed were
//!   odd (the line says what to type; the file is not touched), 1 when the file couldn't be
//!   read or written (the file is left as it was).
//! - `<model>` is the model's id as the server lists it, and one the app's route knows; `<size>`
//!   is a whole number above the ladder's top and at most the route's `long_max`.
//! - A pass sets the model's Long size to `<size>` and notes the pass for it; a fail notes the
//!   fail and leaves the Long size alone, so it ends any earlier pass. A pass must say
//!   `--file-bytes`, the model file's size as the server lists it, so a replaced model file
//!   clears the pass; a fail and a clear don't need it. `--memory-mib` is the measured graphics
//!   memory at that size: at least what the model needs at its everyday size, at most the route's
//!   `long_mib_max`. A memory reading is kept only for the same size and model file; for another it
//!   becomes unknown (never a stale number, never 0) and the line says to add `--memory-mib`.
//!   Everything else already in the file is kept.
//! - The success line names the file it wrote: the folder is the app's own (`store::data_dir`,
//!   which follows `FOXGLOVE_CONFIG_DIR` and `HIDEOUT_CONFIG_DIR`), so a lab folder in the
//!   shell's environment shows there and can't be mistaken for the user's.
//! - Two commands at once are last-writer-wins, never a torn file; the app only reads.
//! - The file is written atomically, the old one kept as `.bak`; a damaged one is set aside as
//!   `.bad` first (never deleted) and the change goes into a new file.

use std::path::Path;

use crate::route_local::models::{self, Models, Read, Recall, Verdict};
use crate::route_local::record::plain_id;
use crate::route_local::{LocalSpec, MAX_ID};

/// What the command did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// The process's exit code: 0 done, 1 the file couldn't be read or written, 2 odd words.
    pub code: i32,
    /// The one line to print.
    pub line: String,
}

const USAGE: &str = "type: recall record <model> <size> pass|fail  or  recall clear <model>";

fn odd(what: &str) -> Outcome {
    Outcome {
        code: 2,
        line: format!("{what} ({USAGE})"),
    }
}

fn done(line: String) -> Outcome {
    Outcome { code: 0, line }
}

fn stuck(line: String) -> Outcome {
    Outcome { code: 1, line }
}

/// A whole number written as digits only, as the command takes it.
fn digits(s: &str) -> Option<u64> {
    (!s.is_empty() && s.len() <= 15 && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
        .filter(|n| *n > 0)
}

/// Runs the command with `args` (the words after `recall`), against the model file `file`.
/// `now` is seconds since 1970; `replace` is the file replace step (tests make it fail).
pub fn run(
    args: &[String],
    file: &Path,
    spec: &LocalSpec,
    now: u64,
    replace: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
) -> Outcome {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["record", rest @ ..] => record(rest, file, spec, now, replace),
        ["clear", rest @ ..] => clear(rest, file, replace),
        [] => odd("nothing to do"),
        _ => odd("that isn't a recall command"),
    }
}

/// `<model>` as typed: one plain line of the characters a server's ids use, so a stray paste
/// is never written into the file or echoed.
fn model_id(s: &str) -> Option<&str> {
    let ok = |c: char| c.is_ascii_alphanumeric() || "._/:@+-".contains(c);
    (plain_id(s) && s.chars().count() <= MAX_ID && s.chars().all(ok)).then_some(s)
}

fn record(
    rest: &[&str],
    file: &Path,
    spec: &LocalSpec,
    now: u64,
    replace: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
) -> Outcome {
    let [model, size, result, flags @ ..] = rest else {
        return odd("record needs a model, a size and pass or fail");
    };
    let Some(model) = model_id(model) else {
        return odd("the model must be its id as the server lists it, on one line");
    };
    let Some(entry) = spec.entry_for(model) else {
        return odd("the app doesn't know that model");
    };
    let result = match *result {
        "pass" => Verdict::Pass,
        "fail" => Verdict::Fail,
        _ => return odd("the result must be pass or fail"),
    };
    let (floor, max) = (spec.long_floor(entry), spec.long_max);
    let Some(size) = digits(size).filter(|n| *n > floor && *n <= max) else {
        return odd(&format!(
            "the size must be a whole number above {floor} and at most {max}"
        ));
    };
    let (mut file_bytes, mut memory_mib) = (None, None);
    let mut flags = flags.iter();
    while let Some(flag) = flags.next() {
        let slot = match *flag {
            "--file-bytes" => &mut file_bytes,
            "--memory-mib" => &mut memory_mib,
            _ => return odd("only --file-bytes and --memory-mib may follow"),
        };
        let Some(n) = flags
            .next()
            .and_then(|v| digits(v))
            .filter(|n| i64::try_from(*n).is_ok())
        else {
            return odd("--file-bytes and --memory-mib each need a whole number above 0");
        };
        if slot.replace(n).is_some() {
            return odd("each of --file-bytes and --memory-mib may be given once");
        }
    }
    if result == Verdict::Pass && file_bytes.is_none() {
        return odd(
            "a pass needs the model file's size as the server lists it: add --file-bytes <n>",
        );
    }
    if let Some(mib) = memory_mib {
        let floor = spec.need_mib(entry, None).unwrap_or(1);
        if mib < floor || mib > spec.long_mib_max {
            return odd(&format!(
                "--memory-mib must be the graphics memory measured at {size}, at least {floor} and at most {}",
                spec.long_mib_max
            ));
        }
    }
    let (mut notes, read) = models::read(file);
    if read == Read::Unreadable {
        return stuck("the model file couldn't be read just now; nothing was changed".into());
    }
    if notes.note(model).is_none() && notes.notes.len() >= models::MAX_MODELS {
        return stuck("the model file is full; nothing was changed".into());
    }
    let note = notes.note_mut(model);
    let mut dropped = false;
    if result == Verdict::Pass {
        // A measured need belongs to the size and the model file it was measured with.
        let same = note.long_context == Some(size)
            && note
                .recall
                .as_ref()
                .is_some_and(|r| r.file_bytes == file_bytes);
        if !same {
            dropped = note.vram_mib_long.take().is_some() && memory_mib.is_none();
        }
        note.long_context = Some(size);
        if memory_mib.is_some() {
            note.vram_mib_long = memory_mib;
        }
    }
    note.recall = Some(Recall {
        long_context: size,
        file_bytes,
        result,
        at: now,
    });
    save(file, &notes, replace, &read, || {
        match result {
        Verdict::Pass if dropped => format!(
            "Recorded a pass for {model} at {size}; the earlier memory reading was for another size or model file, so memory is now unknown: add --memory-mib <n> measured at {size} to record it."
        ),
        Verdict::Pass => format!("Recorded a pass for {model} at {size}."),
        Verdict::Fail => {
            format!("Recorded a fail for {model} at {size}; Long is not offered for it.")
        }
    }
    })
}

fn clear(
    rest: &[&str],
    file: &Path,
    replace: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
) -> Outcome {
    let [model] = rest else {
        return odd("clear needs one model");
    };
    let Some(model) = model_id(model) else {
        return odd("the model must be its id as the server lists it, on one line");
    };
    let (mut notes, read) = models::read(file);
    if read == Read::Unreadable {
        return stuck("the model file couldn't be read just now; nothing was changed".into());
    }
    if notes.note(model).is_none_or(|n| n.recall.is_none()) {
        return done(format!(
            "Nothing was recorded for {model}.{}",
            aside_words(&read)
        ));
    }
    let note = notes.note_mut(model);
    note.recall = None;
    if note.long_context.is_none() && note.vram_mib_long.is_none() {
        notes.notes.retain(|n| n.id != model);
    }
    save(file, &notes, replace, &read, || {
        format!("Cleared the recall record for {model}.")
    })
}

/// Writes the file, or says it couldn't (and the file is as it was).
fn save(
    file: &Path,
    notes: &Models,
    replace: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
    read: &Read,
    said: impl FnOnce() -> String,
) -> Outcome {
    if let Err(e) = models::write(file, notes, replace) {
        return stuck(format!(
            "couldn't write the model file ({}); nothing was changed",
            e.kind()
        ));
    }
    done(format!(
        "{} The file is {}.{}",
        said(),
        file.display(),
        aside_words(read)
    ))
}

/// The sentence about a damaged file that was set aside while reading, or nothing.
fn aside_words(read: &Read) -> String {
    match read {
        Read::SetAside(to) => {
            let name = to.file_name().map(|n| n.to_string_lossy().into_owned());
            format!(
                " The old file was damaged and is kept as {}.",
                name.unwrap_or_default()
            )
        }
        _ => String::new(),
    }
}

/// The command as `main` runs it: `args` are the words after `recall`. Prints the line (a
/// refusal or a failure to the error stream) and returns the exit code.
pub fn main(args: &[String], dir: &Path) -> i32 {
    let spec = LocalSpec::shipped();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let out = run(
        args,
        &dir.join(models::FILE),
        &spec,
        now,
        &crate::store::replace_file,
    );
    if out.code == 0 {
        println!("{}", out.line);
    } else {
        eprintln!("{}", out.line);
    }
    out.code
}
