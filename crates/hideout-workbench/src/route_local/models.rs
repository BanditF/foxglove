//! The per-PC model file (plan W3-2): `<data>\local-models.toml`, the Workbench's own note of
//! what On-call's recall test found for a model on this PC. It holds, per model id, the **Long
//! size** (the larger window a user may pick for that model) and the **recall record** (a pass
//! or fail with the size tested, the model file's size and a time).
//!
//! What must hold:
//! - The file is the Workbench's own, in its own data folder. Every value in it is untrusted
//!   plain text: a model id is one plain line, a number is a whole number above 0, a result is
//!   `pass` or `fail`, and nothing else is accepted (an unknown key makes the file damaged).
//! - A Long size is offered only when the data's bounds hold (above the ladder's top, at most
//!   `long_max`) **and** a pass is recorded for exactly that model id, that Long size and, when
//!   the pass noted the model file's size, the size the server lists now. A changed id, size or
//!   Long size therefore clears the pass with no hashing: the stored fields are compared.
//! - A missing or unreadable file means no Long, never an error and never 0: the everyday size.
//! - It is written atomically (a temporary file of this process's own, then one replace that
//!   reaches the disk; the old good file is kept as `.bak`). A damaged, too big or odd file (not
//!   a plain file, not text, not this format) is set aside as `local-models.toml.bad` (never
//!   deleted), with one log line, and reads as no Long. A file that merely can't be read just
//!   now is left alone.
//! - (G1) Each note belongs to a runtime. Version 1 has no `runtime` key and every note in it is
//!   the `lm-studio` runtime's; version 2 names the runtime on every note. A file is written as
//!   version 1 while every note is `lm-studio`'s and was read or made without a `runtime`, so an
//!   existing file keeps its shape and an older build still reads it; the first note that names a
//!   runtime makes it version 2. An older build reads a version 2 file as odd (an unknown key, an
//!   unknown version) and sets it aside, never guessing at it. A Long size is offered only to the
//!   runtime its note names.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::record::{bad_name, plain_id, put_with};
use super::RUNTIME_LM_STUDIO;

/// The file's name in the data folder.
pub const FILE: &str = "local-models.toml";
/// The longest runtime name in a note.
const MAX_RUNTIME: usize = 64;
/// The most models kept.
pub const MAX_MODELS: usize = 32;
/// The file's format before runtimes (G1): no `runtime` key, every note `lm-studio`'s.
const VERSION_1: u64 = 1;
/// The file's format with a `runtime` on every note (G1).
const VERSION_2: u64 = 2;

/// What On-call's test found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Pass,
    Fail,
}

/// One recall test's note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recall {
    /// The Long size that was tested.
    pub long_context: u64,
    /// The model file's size in bytes as the server listed it then, when the test noted it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_bytes: Option<u64>,
    pub result: Verdict,
    /// Seconds since 1970 when it was noted.
    pub at: u64,
}

/// What this PC knows of one model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    /// The server's id of the model.
    pub id: String,
    /// (G1) The runtime the model is on. None in a version 1 file and in a note made here with no
    /// runtime named: both mean `lm-studio` ([`Note::runtime`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    /// The larger window a user may pick for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_context: Option<u64>,
    /// The measured graphics memory (MiB) at the Long size, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_mib_long: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recall: Option<Recall>,
}

impl Note {
    /// The runtime this note is for: `lm-studio` unless the note names another (G1).
    pub fn runtime(&self) -> &str {
        self.runtime.as_deref().unwrap_or(RUNTIME_LM_STUDIO)
    }
}

/// The file's content.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Doc {
    version: u64,
    #[serde(default)]
    model: Vec<Note>,
}

/// The notes of this PC.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Models {
    pub notes: Vec<Note>,
}

/// What reading the file found.
#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    /// No file.
    Missing,
    /// The file was read.
    Found,
    /// The file is damaged or odd: it was set aside as this, and nothing is used from it.
    SetAside(PathBuf),
    /// The file couldn't be read now (a lock, a permission): left alone, nothing is used.
    Unreadable,
}

/// A Long size that may be used, with what is known of its graphics-memory need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Long {
    pub context: u64,
    pub vram_mib: Option<u64>,
}

fn number(n: u64) -> bool {
    n > 0 && i64::try_from(n).is_ok()
}

fn note_ok(n: &Note) -> bool {
    plain_id(&n.id)
        && n.runtime
            .as_deref()
            .is_none_or(|r| plain_id(r) && r.len() <= MAX_RUNTIME)
        && n.long_context.is_none_or(number)
        && n.vram_mib_long.is_none_or(number)
        && n.recall.as_ref().is_none_or(|r| {
            number(r.long_context) && r.file_bytes.is_none_or(number) && i64::try_from(r.at).is_ok()
        })
}

/// Reads and checks the file; a damaged one is set aside. The notes are empty unless the file
/// was read.
pub fn read(path: &Path) -> (Models, Read) {
    let bytes = match crate::context::read_capped(path) {
        Ok(None) => return (Models::default(), Read::Missing),
        Ok(Some(b)) => b,
        Err(e) if e.io.is_some() => {
            log::warn!("workbench: the model file couldn't be read now; no Long is offered");
            return (Models::default(), Read::Unreadable);
        }
        Err(e) => return (Models::default(), set_aside(path, &e.to_string())),
    };
    match parse(&bytes) {
        Ok(models) => (models, Read::Found),
        Err(why) => (Models::default(), set_aside(path, why)),
    }
}

/// The file's text checked: why it can't be used, or the notes.
fn parse(bytes: &[u8]) -> Result<Models, &'static str> {
    std::str::from_utf8(bytes)
        .map_err(|_| "it isn't text")
        .and_then(|t| toml::from_str::<Doc>(t).map_err(|_| "it isn't this format"))
        .and_then(|d| {
            let mut seen = std::collections::HashSet::new();
            // Version 1 has no runtime on a note; version 2 has one on every note.
            let runtimes_ok = match d.version {
                VERSION_1 => d.model.iter().all(|n| n.runtime.is_none()),
                VERSION_2 => d.model.iter().all(|n| n.runtime.is_some()),
                _ => false,
            };
            let ok = runtimes_ok
                && d.model.len() <= MAX_MODELS
                && d.model
                    .iter()
                    .all(|n| note_ok(n) && seen.insert(n.id.clone()));
            if ok {
                Ok(Models { notes: d.model })
            } else {
                Err("it isn't this version's format")
            }
        })
}

/// (W3-3) The notes as the file says them, read only: a missing, unreadable, damaged or odd file
/// is no notes, and nothing is renamed or written (setting a damaged file aside stays with the
/// start's own [`read`]). What the Engines page and a conversation's header draw from, so a draw
/// never changes a file.
pub fn peek(path: &Path) -> Models {
    match crate::context::read_capped(path) {
        Ok(Some(bytes)) => parse(&bytes).unwrap_or_default(),
        _ => Models::default(),
    }
}

/// Renames a damaged file to `<name>.bad` (a numbered name when that is taken): never deleted.
fn set_aside(path: &Path, why: &str) -> Read {
    let to = bad_name(path);
    match std::fs::rename(path, &to) {
        Ok(()) => {
            log::warn!(
                "workbench: the model file is damaged ({why}); it is set aside as {} and no Long is offered",
                to.display()
            );
            Read::SetAside(to)
        }
        Err(e) => {
            log::warn!(
                "workbench: the model file is damaged ({why}) and couldn't be set aside ({}); no Long is offered",
                e.kind()
            );
            Read::Unreadable
        }
    }
}

impl Models {
    /// The note for a model id.
    pub fn note(&self, id: &str) -> Option<&Note> {
        self.notes.iter().find(|n| n.id == id)
    }

    /// The note for `id`, made when there is none.
    pub fn note_mut(&mut self, id: &str) -> &mut Note {
        if let Some(i) = self.notes.iter().position(|n| n.id == id) {
            return &mut self.notes[i];
        }
        self.notes.push(Note {
            id: id.to_string(),
            runtime: None,
            long_context: None,
            vram_mib_long: None,
            recall: None,
        });
        self.notes.last_mut().expect("the note just pushed")
    }

    /// The Long size for the server's model `id`, whose file the server lists as `file_bytes`
    /// now: only when the size is above `floor` (the ladder's top) and at most `max`, and a pass
    /// is recorded for exactly this id and this size, and for the same file size when the pass
    /// noted one (the command always notes it; a hand-written pass without one is for any file).
    /// Anything else is None: the everyday size.
    pub fn long(&self, id: &str, file_bytes: Option<u64>, floor: u64, max: u64) -> Option<Long> {
        self.long_for(RUNTIME_LM_STUDIO, id, file_bytes, floor, max)
    }

    /// [`Models::long`] for a note of the named runtime (G1): a note of another runtime is none.
    pub fn long_for(
        &self,
        runtime: &str,
        id: &str,
        file_bytes: Option<u64>,
        floor: u64,
        max: u64,
    ) -> Option<Long> {
        let note = self.note(id).filter(|n| n.runtime() == runtime)?;
        let size = note.long_context.filter(|s| *s > floor && *s <= max)?;
        let recall = note.recall.as_ref()?;
        let passed = recall.result == Verdict::Pass
            && recall.long_context == size
            && recall.file_bytes.is_none_or(|b| Some(b) == file_bytes);
        passed.then_some(Long {
            context: size,
            vram_mib: note.vram_mib_long,
        })
    }

    /// The file's text.
    fn text(&self) -> String {
        // Version 1 while no note names a runtime; otherwise version 2, naming it on every note.
        let v2 = self.notes.iter().any(|n| n.runtime.is_some());
        let version = if v2 { VERSION_2 } else { VERSION_1 };
        let mut model = self.notes.clone();
        if v2 {
            for n in &mut model {
                n.runtime
                    .get_or_insert_with(|| RUNTIME_LM_STUDIO.to_string());
            }
        }
        let doc = Doc { version, model };
        let body = toml::to_string(&doc).unwrap_or_else(|_| format!("version = {version}\n"));
        format!("# Written by hideout-workbench recall (what On-call's test found for a model on this PC).\n{body}")
    }
}

/// Writes the file atomically, the old good one kept as `.bak`. A failure leaves the file as it was.
pub fn write(
    path: &Path,
    models: &Models,
    replace: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if let Ok(Some(old)) = crate::context::read_capped(path) {
        let bak = PathBuf::from(format!("{}.bak", path.display()));
        let _ = put_with(&bak, &old, &crate::store::replace_file);
    }
    put_with(path, models.text().as_bytes(), replace)
}
