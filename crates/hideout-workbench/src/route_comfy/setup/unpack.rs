//! Unpacking the pinned archive (G4f), with the script's guards (`Expand-Guarded`) and stricter
//! where the script only skips.
//!
//! What must hold:
//! - The archive is read from one open file whose bytes were just read through the pinned SHA-256
//!   by the caller; nothing here trusts a name, a size or a type it reads from the archive.
//! - **Nothing leaves the destination.** The first folder of each name is dropped (the archive's
//!   own top folder). An entry whose path is absolute, has a drive, a `..` or `.` part, a NUL, a
//!   backslash that climbs, or that is a link (a symbolic link entry), is **rejected**: the whole
//!   unpack stops and the caller deletes what was written. A part Windows cannot hold (`<>:"|?*`,
//!   a control character, a trailing dot or space, a device name such as `CON` or `NUL.txt`) is
//!   **skipped** and counted, as the script does (its names exist in no part of a plain source
//!   tree; a skip is never silent: the count is returned).
//! - **No overwrite.** The destination must not exist; every file is made with "create new", so a
//!   second entry of the same name (any case: Windows folds it) is a refusal, never a replace, and a
//!   file may not be both a file and a folder.
//! - **Bounded.** At most [`Limits::entries`] entries, [`Limits::total`] bytes in all and
//!   [`Limits::file`] bytes in one, judged from the archive's index **before the first byte is
//!   written**, and again while copying (a declared size that lies is a refusal: the copy stops one
//!   byte past it, and the archive's own CRC is read to the end of each file).
//! - Every folder it makes is looked at again after it is made: a link or junction is never
//!   followed (an entry's parent folder that is a link is a refusal).
//! - A stop (gaming turned on, Cancel) is read between entries.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};

use zip::ZipArchive;

/// The sizes an unpack keeps to.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub entries: usize,
    pub total: u64,
    pub file: u64,
}

impl Default for Limits {
    /// The pinned archive is a few thousand files and well under 100 MB.
    fn default() -> Limits {
        Limits {
            entries: 100_000,
            total: 1 << 30,
            file: 256 << 20,
        }
    }
}

/// What an unpack did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Report {
    pub files: u64,
    pub bytes: u64,
    /// Entries Windows can't hold, left out.
    pub skipped: u64,
}

/// Why an unpack stopped. Nothing is kept by the caller after any of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// An entry that must never be written (the reason is a fixed phrase, never the entry's name).
    Rejected(&'static str),
    /// Past a limit.
    TooBig,
    /// The archive is not a readable zip, or an entry's data doesn't match its own checksum or size.
    Corrupt,
    /// The folder or a name is taken, or is a link.
    Exists,
    /// A stop was asked for.
    Stopped,
    /// The disk refused.
    Disk(io::ErrorKind),
}

/// What one entry's name is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// The archive's top folder itself, or a file at the top: nothing to write.
    Top,
    /// Left out: Windows can't hold the name.
    Skip,
    /// Refused.
    Reject(&'static str),
    Dir(Vec<String>),
    File(Vec<String>),
}

fn reserved(part: &str) -> bool {
    crate::download::request::reserved(part)
}

/// Judges one entry's name (`/` or `\` between parts). Pure.
pub fn entry(raw: &str, is_dir_flag: bool) -> Entry {
    if raw.contains('\0') {
        return Entry::Reject("a name with a NUL");
    }
    if raw.starts_with(['/', '\\']) {
        return Entry::Reject("an absolute name");
    }
    let b = raw.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return Entry::Reject("a name with a drive");
    }
    let is_dir = is_dir_flag || raw.ends_with(['/', '\\']);
    let parts: Vec<&str> = raw.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    if parts.iter().any(|p| *p == ".." || *p == ".") {
        return Entry::Reject("a name that climbs out");
    }
    if parts.len() <= 1 {
        return Entry::Top;
    }
    let rest = &parts[1..];
    let odd = |p: &&str| {
        p.chars()
            .any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || c.is_control())
            || reserved(p)
            || p.ends_with(['.', ' '])
    };
    if rest.iter().any(odd) {
        return Entry::Skip;
    }
    let v: Vec<String> = rest.iter().map(|p| (*p).to_string()).collect();
    if is_dir {
        Entry::Dir(v)
    } else {
        Entry::File(v)
    }
}

/// Unpacks `archive` into the new folder `dest`. `stop` is asked between entries.
pub fn extract<R: Read + Seek>(
    archive: R,
    dest: &Path,
    limits: &Limits,
    stop: &dyn Fn() -> bool,
) -> Result<Report, Error> {
    let mut zip = ZipArchive::new(archive).map_err(|_| Error::Corrupt)?;
    if zip.len() > limits.entries {
        return Err(Error::TooBig);
    }
    // The whole index first: names, kinds and sizes, before a byte is written.
    let mut plan: Vec<(usize, Entry, u64)> = Vec::with_capacity(zip.len());
    let mut total = 0u64;
    for i in 0..zip.len() {
        let f = zip.by_index_raw(i).map_err(|_| Error::Corrupt)?;
        if f.encrypted() {
            return Err(Error::Rejected("an encrypted entry"));
        }
        if f.unix_mode().is_some_and(|m| m & 0o170_000 == 0o120_000) {
            return Err(Error::Rejected("a link"));
        }
        let name = f
            .name()
            .map_err(|_| Error::Rejected("a name that is not text"))?;
        let kind = entry(&name, f.is_dir());
        if let Entry::Reject(why) = kind {
            return Err(Error::Rejected(why));
        }
        let size = f.size();
        if matches!(kind, Entry::File(_)) {
            if size > limits.file {
                return Err(Error::TooBig);
            }
            total = total.checked_add(size).ok_or(Error::TooBig)?;
            if total > limits.total {
                return Err(Error::TooBig);
            }
        }
        plan.push((i, kind, size));
    }
    fs::create_dir(dest).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => Error::Exists,
        k => Error::Disk(k),
    })?;
    let mut report = Report::default();
    for (i, kind, size) in plan {
        if stop() {
            return Err(Error::Stopped);
        }
        match kind {
            Entry::Top => {}
            Entry::Skip => report.skipped += 1,
            Entry::Reject(why) => return Err(Error::Rejected(why)),
            Entry::Dir(parts) => {
                make_dirs(dest, &parts)?;
            }
            Entry::File(parts) => {
                let (name, dirs) = parts.split_last().ok_or(Error::Corrupt)?;
                let dir = make_dirs(dest, dirs)?;
                let mut src = zip.by_index(i).map_err(|_| Error::Corrupt)?;
                let n = write_new(&dir.join(name), &mut src, size)?;
                report.files += 1;
                report.bytes += n;
            }
        }
    }
    Ok(report)
}

/// Makes `parts` under `base` one folder at a time, each looked at again: a link is never entered.
fn make_dirs(base: &Path, parts: &[String]) -> Result<PathBuf, Error> {
    let mut p = base.to_path_buf();
    for part in parts {
        p.push(part);
        match fs::symlink_metadata(&p) {
            Ok(m) if m.is_dir() && !crate::download::disk::is_reparse(&m) => {}
            Ok(_) => return Err(Error::Exists),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&p).map_err(|e| Error::Disk(e.kind()))?;
                let m = fs::symlink_metadata(&p).map_err(|e| Error::Disk(e.kind()))?;
                if !m.is_dir() || crate::download::disk::is_reparse(&m) {
                    return Err(Error::Exists);
                }
            }
            Err(e) => return Err(Error::Disk(e.kind())),
        }
    }
    Ok(p)
}

/// One new file of exactly `size` bytes; never over anything, never through a link.
fn write_new(path: &Path, src: &mut impl Read, size: u64) -> Result<u64, Error> {
    let mut o = OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: a link is opened as itself; "create new" refuses it anyway.
        o.custom_flags(0x0020_0000);
    }
    let mut f = o.open(path).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => Error::Exists,
        k => Error::Disk(k),
    })?;
    // One byte past the declared size is read, so a body longer than it said is seen.
    let mut limited = src.take(size.saturating_add(1));
    let n = io::copy(&mut limited, &mut f).map_err(|e| match e.kind() {
        // The zip reader reports a checksum or length mismatch as invalid data.
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => Error::Corrupt,
        k => Error::Disk(k),
    })?;
    if n != size {
        return Err(Error::Corrupt);
    }
    Ok(n)
}
