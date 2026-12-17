//! The start check of the pinned picture and video maker (G4a plan §2.4): is the copy the install
//! script made present and intact? Nothing is run and nothing is changed; the answer is
//! [`Verdict`], and `first` in a repair verdict is for the log only (never shown, never a path the
//! user typed).
//!
//! What must hold:
//! - The files that run first are the pinned ones: no `install.json`, one that names another pin,
//!   one that can't be read or isn't this format, or a recorded file that differs from it, is never
//!   `Ok`. (The environment's packages and `__pycache__` under `.venv` are a runtime folder and are
//!   not judged; the interpreter launcher and `.venv\pyvenv.cfg`, which names the base interpreter, are.)
//! - [`Install::check_fast`] (before each start): every recorded file is there with its recorded
//!   size and modified time, the files that run first (the pin's `start_files`) match their SHA-256
//!   (so a changed `main.py` with the same size and time is still caught), and the base interpreter
//!   the environment was made from is there with its recorded size. A file ComfyUI writes while it
//!   runs (anything under a runtime folder: `__pycache__`, `user`, `input`, `output`, `temp`, `.venv`)
//!   is never judged, even when a record lists one.
//! - [`Install::check_full`] (on demand, never on a timer): the same, and every recorded file's
//!   SHA-256.
//! - The record is read through a cap and strictly: an unknown field, a path that leaves the pin's
//!   folder or a hash that is not 64 lowercase hex makes it odd, which is a repair, not a guess.
//! - A link or junction in place of a file, or as any folder above a recorded file, is a change.
//!
//! The record is written by `tools\comfyui-install.ps1` and read here; this module never writes it.

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::pin::{rel_path, Pin};

/// The record's file name in the pin's folder.
pub const RECORD: &str = "install.json";
/// The most bytes of the record that are read.
pub const MAX_RECORD_BYTES: u64 = 16 * 1024 * 1024;
/// The most files a record may list.
pub const MAX_FILES: usize = 200_000;
/// The record's format.
const VERSION: u64 = 1;

/// What the check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The pinned copy is there and matches its record.
    Ok,
    /// There is no copy of this pin (no folder, or no record).
    NotInstalled,
    /// There is a copy and it doesn't match; `first` names the first thing found (for the log).
    NeedsRepair { first: String },
}

/// A file's size and modified time (milliseconds since 1970), as the check reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stat {
    pub size: u64,
    pub mtime_ms: u64,
}

/// What the check reads from the disk, so tests use fakes and scratch folders.
pub trait Fs {
    /// The text of `path`, at most `cap` bytes (more is an error).
    fn read_text(&self, path: &Path, cap: u64) -> io::Result<String>;
    /// Size and time of a regular file; None when it is missing, is not a regular file or is a link.
    fn stat(&self, path: &Path) -> Option<Stat>;
    /// The SHA-256 of a file, lowercase hex.
    fn sha256(&self, path: &Path) -> io::Result<String>;
    /// True when no folder between `base` (not judged) and `path` (exclusive) is a link or junction.
    fn plain_parents(&self, base: &Path, path: &Path) -> bool;
}

/// The real file system.
pub struct RealFs;

impl Fs for RealFs {
    fn read_text(&self, path: &Path, cap: u64) -> io::Result<String> {
        let f = std::fs::File::open(path)?;
        let mut s = String::new();
        f.take(cap + 1).read_to_string(&mut s)?;
        if s.len() as u64 > cap {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "too big"));
        }
        Ok(s)
    }

    fn stat(&self, path: &Path) -> Option<Stat> {
        let m = std::fs::symlink_metadata(path).ok()?;
        if !m.is_file() || is_reparse(&m) {
            return None;
        }
        let ms = m
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis();
        Some(Stat {
            size: m.len(),
            mtime_ms: u64::try_from(ms).ok()?,
        })
    }

    fn plain_parents(&self, base: &Path, path: &Path) -> bool {
        let mut p = path.parent();
        while let Some(d) = p {
            if d == base || !d.starts_with(base) {
                break;
            }
            match std::fs::symlink_metadata(d) {
                Ok(m) if m.is_dir() && !is_reparse(&m) => {}
                _ => return false,
            }
            p = d.parent();
        }
        true
    }

    fn sha256(&self, path: &Path) -> io::Result<String> {
        let mut f = std::fs::File::open(path)?;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        Ok(hex(&h.finalize()))
    }
}

#[cfg(windows)]
fn is_reparse(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_reparse(m: &std::fs::Metadata) -> bool {
    m.file_type().is_symlink()
}

/// Lowercase hex of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileRec {
    size: u64,
    mtime: u64,
    sha256: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct PythonRec {
    path: String,
    size: u64,
    version: String,
    /// SHA-256 of the base interpreter (G4f's install writes it; an older record has none).
    #[serde(default)]
    sha256: Option<String>,
    /// The interpreter's own library (`python312.dll`, beside it).
    #[serde(default)]
    dll: Option<DllRec>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct DllRec {
    name: String,
    size: u64,
    sha256: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u64,
    commit: String,
    folder: String,
    installed: String,
    uv: String,
    python: PythonRec,
    files: BTreeMap<String, FileRec>,
}

/// An install record that was read and found to be this pin's.
#[derive(Debug, Clone)]
pub struct Install {
    dir: PathBuf,
    record: Record,
    start_files: Vec<String>,
    runtime_dirs: Vec<String>,
}

/// Whether `rel` (written with `/`) is inside a folder the maker writes while it runs.
pub fn is_runtime_path(rel: &str, runtime_dirs: &[String]) -> bool {
    rel.split('/')
        .any(|part| runtime_dirs.iter().any(|d| d.eq_ignore_ascii_case(part)))
}

fn repair<T>(first: impl Into<String>) -> Result<T, Verdict> {
    Err(Verdict::NeedsRepair {
        first: first.into(),
    })
}

impl Install {
    /// Reads `<root>\<folder>\install.json` for `pin`. `Err(NotInstalled)` when there is none,
    /// `Err(NeedsRepair)` when it can't be used.
    pub fn read(fs: &dyn Fs, pin: &Pin) -> Result<Install, Verdict> {
        let dir = pin.dir();
        let path = dir.join(RECORD);
        let text = match fs.read_text(&path, MAX_RECORD_BYTES) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(Verdict::NotInstalled),
            Err(e) => return repair(format!("record not readable ({})", e.kind())),
        };
        let record: Record = match serde_json::from_str(&text) {
            Ok(r) => r,
            Err(_) => return repair("record is not this format"),
        };
        if record.version != VERSION {
            return repair("record is another version");
        }
        if record.commit != pin.commit || record.folder != pin.folder {
            return repair("record names another pin");
        }
        if record.files.len() > MAX_FILES || record.installed.is_empty() || record.uv.is_empty() {
            return repair("record is odd");
        }
        for (rel, f) in &record.files {
            let hex_ok = f.sha256.len() == 64
                && f.sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            if !rel_path(rel) || !hex_ok {
                return repair("record has an odd file entry");
            }
        }
        if record.python.path.is_empty() || record.python.version.is_empty() {
            return repair("record has no interpreter");
        }
        let hex64 = |h: &str| {
            h.len() == 64
                && h.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        if record.python.sha256.as_deref().is_some_and(|h| !hex64(h))
            || record
                .python
                .dll
                .as_ref()
                .is_some_and(|d| !hex64(&d.sha256))
        {
            return repair("record has an odd interpreter hash");
        }
        Ok(Install {
            dir,
            record,
            start_files: pin.start_files.clone(),
            runtime_dirs: pin.runtime_dirs.clone(),
        })
    }

    /// The shallow check made before each start.
    pub fn check_fast(&self, fs: &dyn Fs) -> Verdict {
        self.check(fs, false)
    }

    /// The full check: also the SHA-256 of every recorded file.
    pub fn check_full(&self, fs: &dyn Fs) -> Verdict {
        self.check(fs, true)
    }

    /// The pin's folder this record is for.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// How many files the record lists (not counting the runtime folders).
    pub fn file_count(&self) -> usize {
        self.judged().count()
    }

    fn judged(&self) -> impl Iterator<Item = (&String, &FileRec)> {
        self.record
            .files
            .iter()
            .filter(|(rel, _)| !is_runtime_path(rel, &self.runtime_dirs) || self.is_start(rel))
    }

    fn is_start(&self, rel: &str) -> bool {
        self.start_files.iter().any(|s| s == rel)
    }

    fn at(&self, rel: &str) -> PathBuf {
        rel.split('/')
            .fold(self.dir.clone(), |p, part| p.join(part))
    }

    fn check(&self, fs: &dyn Fs, full: bool) -> Verdict {
        match self.run(fs, full) {
            Ok(()) => Verdict::Ok,
            Err(v) => v,
        }
    }

    fn run(&self, fs: &dyn Fs, full: bool) -> Result<(), Verdict> {
        // The files that run first must be recorded at all, or a record that leaves them out would pass.
        for s in &self.start_files {
            if !self.record.files.contains_key(s) {
                return repair(format!("start file {s} is not recorded"));
            }
        }
        for (rel, rec) in self.judged() {
            let path = self.at(rel);
            if !fs.plain_parents(&self.dir, &path) {
                return repair(format!("{rel} sits under a link"));
            }
            let Some(now) = fs.stat(&path) else {
                return repair(format!("{rel} is missing"));
            };
            if now.size != rec.size {
                return repair(format!("{rel} has another size"));
            }
            if now.mtime_ms != rec.mtime {
                return repair(format!("{rel} was changed (time)"));
            }
            if full || self.is_start(rel) {
                match fs.sha256(&path) {
                    Ok(h) if h == rec.sha256 => {}
                    Ok(_) => return repair(format!("{rel} was changed (content)")),
                    Err(_) => return repair(format!("{rel} can't be read")),
                }
            }
        }
        let py = Path::new(&self.record.python.path);
        match fs.stat(py) {
            Some(s) if s.size == self.record.python.size => {}
            Some(_) => return repair("the base interpreter changed"),
            None => return repair("the base interpreter is gone"),
        }
        // The interpreter and its library are small and run first: their bytes are read every time.
        if let Some(want) = &self.record.python.sha256 {
            match fs.sha256(py) {
                Ok(h) if &h == want => {}
                _ => return repair("the base interpreter's bytes changed"),
            }
        }
        if let Some(dll) = &self.record.python.dll {
            let Some(dir) = py
                .parent()
                .filter(|_| rel_path(&dll.name) && !dll.name.contains('/'))
            else {
                return repair("the record names an odd library");
            };
            let at = dir.join(&dll.name);
            match fs.stat(&at) {
                Some(s) if s.size == dll.size => {}
                _ => return repair("the interpreter's library changed or is gone"),
            }
            match fs.sha256(&at) {
                Ok(h) if h == dll.sha256 => {}
                _ => return repair("the interpreter's library's bytes changed"),
            }
        }
        Ok(())
    }
}

/// The whole check in one call: read the record for `pin`, then check it.
pub fn check(fs: &dyn Fs, pin: &Pin, full: bool) -> Verdict {
    match Install::read(fs, pin) {
        Ok(i) if full => i.check_full(fs),
        Ok(i) => i.check_fast(fs),
        Err(v) => v,
    }
}
