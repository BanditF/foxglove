//! A picture of an earlier conversation (A3 S7), shown as a thumbnail the app makes itself and
//! sends once with `ui.asset.put` (contract §5.3), named on the page by its SHA-256.
//!
//! Thicket sends a picture as a reference: an absolute path it built from a name with no folder
//! in it, in one of two shapes (Arete `pictures.py`): `<data>\uploads\<conversation id>\<16
//! hex>.<ext>` for attachments and pictures a model looked at, `<image folder>\<name>` for
//! generated ones. Its check is lexical, so before a file is read, or shown in File Explorer,
//! the path is checked here again ([`open_checked`], [`check`]), lexically first, so that
//! nothing is opened for a path that fails:
//! - a plain local path: a drive letter, then names only (no `.` or `..`, no `\\?\`, no network
//!   path, no alternate stream, no device name such as `COM3` or `nul.png`);
//! - in one of Thicket's shapes: an upload of **this** conversation (its folder is named by the
//!   page's own id, its name is 16 hex digits and a picture extension), or a picture file
//!   (`.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`) for a generated one;
//! - on a fixed drive of this PC (not a network, removable or virtual drive), checked before
//!   anything on the disk is touched;
//! - not a link, not a cloud placeholder, not offline, not hidden or a system file, one name
//!   only (no hard link), opened without following a link;
//! - the file Windows actually opened is the path as checked: its final path, read from the
//!   open handle, is the same path, so no folder on the way is a link or junction and nothing
//!   can be swapped between the check and the read.
//!
//! Thicket's own data and image folders aren't known to the Workbench (they are in Thicket's
//! settings, which it doesn't read), so a generated picture is held to the rules above, not to
//! its folder: a follow-up gives the folders through Thicket's answer or the hub.
//!
//! The thumbnail ([`thumbnail`]) follows Thicket's own rule (`pictures.py`): the longest side at
//! most 512 pixels (then 384, 256), PNG for pictures with transparency or drawn losslessly, else
//! JPEG, quality stepped down until it fits [`ASSET_BYTES`]. Decoding is bounded
//! ([`MAX_FILE_BYTES`], [`MAX_SIDE`], [`MAX_ALLOC`]); the picture is made small before it is
//! turned upright, so no second full-size copy is made. A picture that can't be read is a line
//! on the page, never an empty box.

use std::io::Read;
use std::path::{Component, Path, Prefix};

use sha2::{Digest, Sha256};

/// The longest side of a thumbnail, then the smaller ones tried when it doesn't fit.
pub const SIDES: [u32; 3] = [512, 384, 256];
/// A thumbnail's bytes at most: a whole message is 256 KiB, so after base64 an asset is about
/// 190 KiB at most (contract §5.3). The same as `pictures.py`.
pub const ASSET_BYTES: usize = 180 * 1024;
/// JPEG qualities tried, best first.
pub const QUALITIES: [u8; 6] = [85, 75, 65, 55, 45, 35];
/// A picture file larger than this is not read.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// The widest or tallest picture decoded.
pub const MAX_SIDE: u32 = 12_000;
/// The most memory one decode may take (8k by 8k RGBA): the app shares its memory limit with
/// the engines.
pub const MAX_ALLOC: u64 = 256 * 1024 * 1024;
/// The extensions of a picture Thicket names.
const EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];
/// Names Windows reads as a device, whatever follows the first dot.
const DEVICES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];

/// Why a picture isn't read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not a plain local path (relative, `..`, a network or `\\?\` path, a stream, a device).
    NotPlain,
    /// The file or its folder isn't there.
    Missing,
    /// Not in Thicket's shapes, not on a fixed drive, or the file or a folder on the way is a
    /// link, a junction, a placeholder or a hidden or system file.
    Outside,
    /// It can't be read, or it is too big to read.
    Unreadable,
}

/// A thumbnail: its bytes, as sent with `ui.asset.put`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumb {
    /// SHA-256 of `data`, 64 lowercase hex digits: the asset's name on the page.
    pub hash: String,
    pub mime: &'static str,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Whether `name` is a name Windows reads as a device: `CON`, `NUL`, `COM1`, `LPT9`, `COM¹`
/// and the like, with or without an extension, before trailing spaces.
fn device(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    let upper = stem.to_uppercase();
    if DEVICES.contains(&upper.as_str()) {
        return true;
    }
    let mut chars = upper.chars();
    let head: String = chars.by_ref().take(3).collect();
    let rest: Vec<char> = chars.collect();
    (head == "COM" || head == "LPT")
        && rest.len() == 1
        && (rest[0].is_ascii_digit() || matches!(rest[0], '\u{b9}' | '\u{b2}' | '\u{b3}'))
}

/// `path` as a plain local path: `C:\` and names. Its folder and file name, or why not.
fn plain(path: &Path) -> Result<(&Path, &str), Refused> {
    // `components` drops a `.` in the middle: the text is read as sent.
    let raw = path.to_str().ok_or(Refused::NotPlain)?;
    if raw
        .split(['\\', '/'])
        .skip(1)
        .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return Err(Refused::NotPlain);
    }
    let mut parts = path.components();
    match parts.next() {
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)) => {}
        _ => return Err(Refused::NotPlain),
    }
    if parts.next() != Some(Component::RootDir) {
        return Err(Refused::NotPlain);
    }
    let mut names = 0;
    for part in parts {
        match part {
            Component::Normal(n) => {
                let n = n.to_str().ok_or(Refused::NotPlain)?;
                if n.contains(':') || n.ends_with(['.', ' ']) || device(n) {
                    return Err(Refused::NotPlain);
                }
                names += 1;
            }
            _ => return Err(Refused::NotPlain),
        }
    }
    if names < 2 {
        return Err(Refused::NotPlain);
    }
    let folder = path.parent().ok_or(Refused::NotPlain)?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(Refused::NotPlain)?;
    Ok((folder, name))
}

fn name_of(p: &Path) -> Option<&str> {
    p.file_name().and_then(|n| n.to_str())
}

/// What a path must look like to be read or shown.
#[derive(Clone, Copy, Debug)]
enum Shape<'a> {
    /// One of Thicket's shapes for conversation `conv` (32 hex digits): an upload of this
    /// conversation, or a picture file.
    Conversation(&'a str),
    /// (G5a) A file of one of `exts` straight in `root`, the app's own outputs folder.
    In { root: &'a Path, exts: &'a [&'a str] },
    /// A linked picture file in `root` (a conversation's folder) or at most [`LINK_DEPTH`]
    /// folders under it. Where it is is judged by [`inside`], not here.
    Under { root: &'a Path },
}

/// How many folders under a conversation's folder a linked picture may be.
pub const LINK_DEPTH: usize = 8;

/// Whether the file at `path` is in folder `root` or at most [`LINK_DEPTH`] folders under it,
/// as the two are written. Only ASCII case is folded: a name that differs in another letter's
/// case is refused rather than guessed at.
fn inside(path: &Path, root: &Path) -> bool {
    let norm = |p: &Path| {
        hideout_contract::path::strip_verbatim(&p.display().to_string())
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    };
    let Some(folder) = path.parent() else {
        return false;
    };
    let (folder, root) = (norm(folder), norm(root));
    match folder.strip_prefix(&root) {
        Some("") => true,
        Some(rest) => rest
            .strip_prefix('\\')
            .is_some_and(|r| r.split('\\').count() <= LINK_DEPTH),
        None => false,
    }
}

/// Whether `path` is in the shape asked: for a conversation, one of Thicket's shapes (an upload
/// of **this** conversation, or a picture file; an upload of another isn't); for an outputs
/// folder, a file of the wanted kinds straight in it, no folder between.
#[cfg(test)]
fn shaped(path: &Path, conv: &str) -> Result<(), Refused> {
    shaped_as(path, Shape::Conversation(conv))
}

/// [`shaped`] for any [`Shape`].
fn shaped_as(path: &Path, shape: Shape) -> Result<(), Refused> {
    let (folder, name) = plain(path)?;
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    let conv = match shape {
        Shape::Conversation(conv) => conv,
        Shape::In { root, exts } => {
            if !ext.as_deref().is_some_and(|e| exts.contains(&e)) {
                return Err(Refused::Outside);
            }
            // The root itself is held to the same rules as any path, so a root that is a
            // network path, a device or relative never matches anything.
            plain(&root.join("x"))?;
            return if key(folder) == key(root) {
                Ok(())
            } else {
                Err(Refused::Outside)
            };
        }
        Shape::Under { root } => {
            plain(&root.join("x"))?;
            return match ext.as_deref() {
                Some(e) if EXTENSIONS.contains(&e) => Ok(()),
                _ => Err(Refused::Outside),
            };
        }
    };
    if !ext.as_deref().is_some_and(|e| EXTENSIONS.contains(&e)) {
        return Err(Refused::Outside);
    }
    let in_uploads = folder
        .parent()
        .and_then(name_of)
        .is_some_and(|g| g.eq_ignore_ascii_case("uploads"));
    if in_uploads {
        let upload = name.len() == 20
            && name[..16]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && name.as_bytes()[16] == b'.';
        if name_of(folder) != Some(conv) || !upload {
            return Err(Refused::Outside);
        }
    }
    Ok(())
}

/// A path as compared: no `\\?\`, lower case, `\` separators, no trailing `\`.
pub(crate) fn key(p: &Path) -> String {
    let s = hideout_contract::path::strip_verbatim(&p.display().to_string());
    s.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// Attributes a picture may not have: a link or junction (reparse point), a cloud placeholder
/// (recall on open or on read: opening it would download it), offline, hidden, system.
const BAD_ATTRIBUTES: u32 = 0x400 | 0x0004_0000 | 0x0040_0000 | 0x1000 | 0x2 | 0x4;

#[cfg(windows)]
fn bad(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & BAD_ATTRIBUTES != 0 || meta.file_type().is_symlink()
}

#[cfg(not(windows))]
fn bad(meta: &std::fs::Metadata) -> bool {
    let _ = BAD_ATTRIBUTES;
    meta.file_type().is_symlink()
}

/// Whether the drive of `path` (a plain path, `X:\…`) is a fixed drive of this PC: not a
/// network, removable, optical or RAM drive. Asked of the drive's root only.
#[cfg(windows)]
pub fn fixed_drive(path: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_FIXED: u32 = 3;
    let Some(Component::Prefix(p)) = path.components().next() else {
        return false;
    };
    let Prefix::Disk(letter) = p.kind() else {
        return false;
    };
    let root: Vec<u16> = format!("{}:\\", letter as char)
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: `root` is a NUL-terminated wide string that lives for the call.
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
}

#[cfg(not(windows))]
pub fn fixed_drive(_: &Path) -> bool {
    true
}

/// The final path of the file `f` is open on, as Windows names it.
#[cfg(windows)]
pub(crate) fn final_path(f: &std::fs::File) -> Option<std::path::PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
    let mut buf = vec![0u16; 1024];
    loop {
        // SAFETY: the handle is open for the call; the buffer is as long as said.
        let n = unsafe {
            GetFinalPathNameByHandleW(
                f.as_raw_handle() as _,
                buf.as_mut_ptr(),
                buf.len() as u32,
                0,
            )
        } as usize;
        if n == 0 {
            return None;
        }
        if n < buf.len() {
            return Some(std::path::PathBuf::from(OsString::from_wide(&buf[..n])));
        }
        if n > 32_768 {
            return None;
        }
        buf.resize(n + 1, 0);
    }
}

/// `path` with every 8.3 short name in it written as its long name, as `final_path` reports it.
/// A link or junction on the way is not followed (this only renames); a path it can't read is
/// returned as it is, and the caller's comparison then refuses it.
#[cfg(windows)]
pub(crate) fn long_names(path: &Path) -> std::path::PathBuf {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetLongPathNameW;
    // `\\?\` lifts the 260 limit of the call; the path is plain (`C:\...`), so it is added here.
    let wide: Vec<u16> = std::ffi::OsStr::new(r"\\?\")
        .encode_wide()
        .chain(path.as_os_str().encode_wide())
        .chain([0])
        .collect();
    let mut buf = vec![0u16; 1024];
    loop {
        // SAFETY: `wide` is NUL-terminated and lives for the call; the buffer is as long as said.
        let n =
            unsafe { GetLongPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if n == 0 || n > 32_768 {
            return path.to_path_buf();
        }
        if n < buf.len() {
            // The answer keeps the `\\?\` it was asked with.
            let long = OsString::from_wide(&buf[..n])
                .to_string_lossy()
                .into_owned();
            return std::path::PathBuf::from(hideout_contract::path::strip_verbatim(&long));
        }
        buf.resize(n + 1, 0);
    }
}

/// How many names the file `f` has (more than one: a hard link).
#[cfg(windows)]
pub(crate) fn names(f: &std::fs::File) -> Option<u32> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    // SAFETY: plain data, filled by the call.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the handle is open for the call; `info` is as big as the call writes.
    let ok = unsafe { GetFileInformationByHandle(f.as_raw_handle() as _, &mut info) };
    (ok != 0).then_some(info.nNumberOfLinks)
}

/// The path Windows opened (`at`) against the long-name form of the path asked for (`long`; the
/// path itself when the expansion failed, which keeps the strict check): the same file, and the
/// shape again on the long names, so an alias `X~1.PNG` can't stand for `x.txt` or `x.pngz`.
#[cfg(any(windows, test))]
fn confirm(at: &Path, long: &Path, shape: Shape) -> Result<(), Refused> {
    if key(at) != key(long) {
        return Err(Refused::Outside);
    }
    shaped_as(long, shape)
}

/// Opens `path` without following a link at it, after the checks above, in `shape`.
#[cfg(windows)]
fn open(path: &Path, shape: Shape) -> Result<std::fs::File, Refused> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_SHARE_READ: u32 = 1;
    // Thicket may delete the file while it is read (a delete forever): the read keeps its
    // handle, and the delete isn't held up by it.
    const FILE_SHARE_DELETE: u32 = 4;
    shaped_as(path, shape)?;
    if !fixed_drive(path) {
        return Err(Refused::Outside);
    }
    // Before the open: opening a placeholder would download it.
    let meta = std::fs::symlink_metadata(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => Refused::Missing,
        _ => Refused::Unreadable,
    })?;
    if bad(&meta) {
        return Err(Refused::Outside);
    }
    let f = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Refused::Missing,
            _ => Refused::Unreadable,
        })?;
    let meta = f.metadata().map_err(|_| Refused::Unreadable)?;
    if bad(&meta) {
        return Err(Refused::Outside);
    }
    if !meta.is_file() {
        return Err(Refused::Missing);
    }
    if names(&f) != Some(1) {
        return Err(Refused::Outside);
    }
    // The path Windows opened is the path checked: no folder on the way led elsewhere.
    let at = final_path(&f).ok_or(Refused::Unreadable)?;
    // 8.3 short names (`PROGRA~1`, which a long folder name or a user name with a space gets,
    // and which Windows gives a program started from a path over 260 characters) are the same
    // names as the long ones, not a link: read them as the long names Windows reports.
    confirm(&at, &long_names(path), shape)?;
    Ok(f)
}

/// Not Windows (the Workbench is Windows-only): kept for the build, not tested. The check and
/// the open are two steps here.
#[cfg(not(windows))]
fn open(path: &Path, shape: Shape) -> Result<std::fs::File, Refused> {
    shaped_as(path, shape)?;
    let meta = std::fs::symlink_metadata(path).map_err(|_| Refused::Missing)?;
    if bad(&meta) {
        return Err(Refused::Outside);
    }
    let f = std::fs::File::open(path).map_err(|_| Refused::Unreadable)?;
    let at = std::fs::canonicalize(path).map_err(|_| Refused::Missing)?;
    if key(&at) != key(path) {
        return Err(Refused::Outside);
    }
    Ok(f)
}

/// Refuses a path with a link or junction among the folders above the file, looked at from the
/// drive down, so that nothing behind one is ever asked about (a link may lead to another PC).
pub(crate) fn no_links_above(path: &Path) -> Result<(), Refused> {
    let mut above: Vec<&Path> = path.ancestors().skip(1).collect();
    above.pop(); // The drive itself.
    for folder in above.into_iter().rev() {
        let meta = std::fs::symlink_metadata(folder).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Refused::Missing,
            _ => Refused::Unreadable,
        })?;
        if meta.file_type().is_symlink() {
            // Said for whoever reads the log: every link under such a folder is refused.
            log::info!("workbench: a linked picture: link above");
            return Err(Refused::Outside);
        }
    }
    Ok(())
}

/// Whether `folder` is a plain path on a fixed drive with no link or junction at it or above it,
/// asked from the drive down so that nothing is looked at through one. What isn't there yet is
/// no link. Asked before a folder is made or written to: a link may lead to a network share.
pub fn no_link_on_the_way(folder: &Path) -> Result<(), Refused> {
    plain(&folder.join("x"))?;
    if !fixed_drive(folder) {
        return Err(Refused::Outside);
    }
    let mut on_the_way: Vec<&Path> = folder.ancestors().collect();
    on_the_way.pop(); // The drive itself.
    for at in on_the_way.into_iter().rev() {
        match std::fs::symlink_metadata(at) {
            Ok(meta) if meta.file_type().is_symlink() => return Err(Refused::Outside),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(Refused::Unreadable),
        }
    }
    Ok(())
}

/// Whether `path` is a picture file straight in the outputs folder `outputs`, by its text.
pub fn in_outputs(path: &Path, outputs: &Path) -> bool {
    shaped_as(
        path,
        Shape::In {
            root: outputs,
            exts: &EXTENSIONS,
        },
    )
    .is_ok()
}

/// `path` with its 8.3 short names written long, when it has a `~` and is on a fixed drive; else
/// as it is.
pub fn expanded(path: &Path) -> std::path::PathBuf {
    if has_tilde(path) && fixed_drive(path) {
        long_form(path)
    } else {
        path.to_path_buf()
    }
}

fn has_tilde(path: &Path) -> bool {
    path.to_str().is_some_and(|s| s.contains('~'))
}

/// Opens the linked picture file at `path`: a picture file straight in the outputs folder
/// `outputs`, or in the conversation's folder `folder` or at most [`LINK_DEPTH`] folders under
/// it. In order: the text alone (a plain local path, a picture's extension, the place), the drive
/// ([`fixed_drive`]), the folders above (no link or junction), the place again for a path with
/// 8.3 names, then [`open`]'s checks on the file itself and on the handle it opened. Nothing is
/// opened before the place is settled. What is read is read from that handle.
pub fn open_linked(path: &Path, folder: &Path, outputs: &Path) -> Result<std::fs::File, Refused> {
    let out = Shape::In {
        root: outputs,
        exts: &EXTENSIONS,
    };
    // Placed by its text, or (with an 8.3 name, `~`) by its long form before the open.
    let mut by_text = true;
    let shape = if in_outputs(path, outputs) {
        out
    } else {
        let under = Shape::Under { root: folder };
        shaped_as(path, under)?;
        by_text = inside(path, folder);
        if !(by_text || has_tilde(path) || has_tilde(folder)) {
            return Err(Refused::Outside);
        }
        under
    };
    if !fixed_drive(path) {
        return Err(Refused::Outside);
    }
    if by_text {
        no_links_above(path)?;
    } else {
        // Every refusal here reads the same: whether a file outside is there is not said.
        no_links_above(path).map_err(|_| Refused::Outside)?;
        if !(fixed_drive(folder) && inside(&long_form(path), &long_form(folder))) {
            return Err(Refused::Outside);
        }
    }
    let file = open(path, shape)?;
    if let Shape::Under { root } = shape {
        // Placed again by the path Windows says it opened.
        if !fixed_drive(root) {
            return Err(Refused::Outside);
        }
        let at = opened_at(&file, path).ok_or(Refused::Unreadable)?;
        if !inside(&at, &long_form(root)) {
            return Err(Refused::Outside);
        }
    }
    Ok(file)
}

#[cfg(windows)]
fn opened_at(file: &std::fs::File, _: &Path) -> Option<std::path::PathBuf> {
    final_path(file)
}

#[cfg(not(windows))]
fn opened_at(_: &std::fs::File, path: &Path) -> Option<std::path::PathBuf> {
    std::fs::canonicalize(path).ok()
}

#[cfg(windows)]
fn long_form(path: &Path) -> std::path::PathBuf {
    long_names(path)
}

#[cfg(not(windows))]
fn long_form(path: &Path) -> std::path::PathBuf {
    path.to_path_buf()
}

/// Why a file is not read by [`read_capped`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capped {
    /// Larger than the cap (its size).
    TooLarge(u64),
    Unreadable,
}

/// The bytes of the open file `f`, at most `cap`: a larger one is refused by its size before
/// anything is read.
pub fn read_capped(f: std::fs::File, cap: usize) -> Result<Vec<u8>, Capped> {
    let len = f.metadata().map_err(|_| Capped::Unreadable)?.len();
    if len > cap as u64 {
        return Err(Capped::TooLarge(len));
    }
    let mut bytes = Vec::with_capacity(len as usize);
    f.take(cap as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Capped::Unreadable)?;
    // Grown while it was read.
    if bytes.len() > cap {
        return Err(Capped::TooLarge(bytes.len() as u64));
    }
    Ok(bytes)
}

/// Whether `path` is a picture of conversation `conv` the app may show or open:
/// [`open_checked`]'s checks, without reading it (Show file).
pub fn check(path: &Path, conv: &str) -> Result<(), Refused> {
    open(path, Shape::Conversation(conv)).map(drop)
}

/// The bytes of the picture of conversation `conv` at `path`, after the checks above, at most
/// [`MAX_FILE_BYTES`].
pub fn open_checked(path: &Path, conv: &str) -> Result<Vec<u8>, Refused> {
    read(open(path, Shape::Conversation(conv))?)
}

/// (G5a) Whether `path` is a file of one of `exts` straight in the outputs folder `root` that
/// the app may show or open: the same checks as [`check`], with the outputs folder as the one
/// allowed place. Nothing is read.
pub fn check_in(path: &Path, root: &Path, exts: &[&str]) -> Result<(), Refused> {
    open(path, Shape::In { root, exts }).map(drop)
}

/// (G5a) The bytes of the file at `path` in the outputs folder `root`, after [`check_in`]'s
/// checks, at most [`MAX_FILE_BYTES`].
pub fn open_checked_in(path: &Path, root: &Path, exts: &[&str]) -> Result<Vec<u8>, Refused> {
    read(open(path, Shape::In { root, exts })?)
}

/// (G5a) Whether `path` is a folder the app may open in File Explorer: a plain local path on a
/// fixed drive (not a drive's root, not a network path), with a folder at the end that is not a
/// link, a junction or a hidden or system folder. With `create`, a folder that isn't there is
/// made first, after the lexical and drive checks (nothing is made for a path that fails them).
pub fn check_folder(path: &Path, create: bool) -> Result<(), Refused> {
    // Names only, and one more under it: the same lexical rules as a file in it.
    plain(&path.join("x"))?;
    if !fixed_drive(path) {
        return Err(Refused::Outside);
    }
    if create {
        std::fs::create_dir_all(path).map_err(|_| Refused::Unreadable)?;
    }
    let meta = std::fs::symlink_metadata(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => Refused::Missing,
        _ => Refused::Unreadable,
    })?;
    if bad(&meta) {
        return Err(Refused::Outside);
    }
    if !meta.is_dir() {
        return Err(Refused::Missing);
    }
    Ok(())
}

fn read(f: std::fs::File) -> Result<Vec<u8>, Refused> {
    let len = f.metadata().map_err(|_| Refused::Unreadable)?.len();
    if len > MAX_FILE_BYTES {
        return Err(Refused::Unreadable);
    }
    let mut bytes = Vec::with_capacity(len as usize);
    f.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Refused::Unreadable)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(Refused::Unreadable);
    }
    Ok(bytes)
}

/// The calling thread runs at background priority from now on (the picture thread: the user
/// may be gaming while thumbnails are made).
pub fn low_priority() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
        };
        // SAFETY: the pseudo handle of the calling thread.
        unsafe {
            SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN as _);
        }
    }
}

fn sha256(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The size in pixels the header of picture `bytes` says, read before any pixel is made, or None
/// when the header can't be read. The limits are the caller's to judge: a size over
/// [`MAX_SIDE`] is still said, so that a refusal can name it.
pub fn size_of(bytes: &[u8]) -> Option<(u32, u32)> {
    use image::{ImageReader, Limits};
    let mut reader = ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    // The size is the caller's to judge (a picture of 40 000 pixels is still named), but the
    // header's own memory is bounded like a decode's.
    let mut limits = Limits::no_limits();
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    reader.into_dimensions().ok()
}

/// A thumbnail of the picture `bytes` that fits [`ASSET_BYTES`], or None when it can't be read
/// or made small enough.
pub fn thumbnail(bytes: Vec<u8>) -> Option<Thumb> {
    thumbnail_to(bytes, &SIDES)
}

/// [`thumbnail`] with its own sides, the first the longest side wanted and each after it a
/// smaller one tried when the picture doesn't fit [`ASSET_BYTES`] (G5a: a tile is 256).
pub fn thumbnail_to(bytes: Vec<u8>, sides: &[u32]) -> Option<Thumb> {
    use image::codecs::jpeg::JpegEncoder;
    use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
    // The reader owns the file's bytes: they go with the decoder, before anything is encoded.
    let mut reader = ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let format = reader.format()?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
    ) {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().ok();
    let full = DynamicImage::from_decoder(decoder).ok()?;
    if full.width() == 0 || full.height() == 0 {
        return None;
    }
    let alpha = full.color().has_alpha();
    let lossless = matches!(format, ImageFormat::Png | ImageFormat::Gif);
    // Made small first, then turned upright: turning the full picture would take as much
    // memory again. The sides fit a square, so a quarter turn still fits them.
    let side = *sides.first()?;
    let mut im = if full.width() > side || full.height() > side {
        let small = full.thumbnail(side, side);
        drop(full);
        small
    } else {
        full
    };
    if let Some(o) = orientation {
        im.apply_orientation(o);
    }
    for &side in sides {
        let small = if im.width() > side || im.height() > side {
            im.thumbnail(side, side)
        } else {
            im.clone()
        };
        let (w, h) = (small.width(), small.height());
        if alpha || lossless {
            let mut data = Vec::new();
            let png = if alpha {
                DynamicImage::ImageRgba8(small.to_rgba8())
            } else {
                DynamicImage::ImageRgb8(small.to_rgb8())
            };
            if png
                .write_to(&mut std::io::Cursor::new(&mut data), ImageFormat::Png)
                .is_ok()
                && data.len() <= ASSET_BYTES
            {
                return Some(Thumb {
                    hash: sha256(&data),
                    mime: "image/png",
                    width: w,
                    height: h,
                    data,
                });
            }
        }
        // JPEG has no transparency: drawn on white.
        let rgb = if alpha {
            let rgba = small.to_rgba8();
            let mut rgb = image::RgbImage::new(w, h);
            for (o, p) in rgb.pixels_mut().zip(rgba.pixels()) {
                let a = u16::from(p[3]);
                for c in 0..3 {
                    o[c] = ((u16::from(p[c]) * a + 255 * (255 - a)) / 255) as u8;
                }
            }
            rgb
        } else {
            small.to_rgb8()
        };
        for q in QUALITIES {
            let mut data = Vec::new();
            if JpegEncoder::new_with_quality(&mut data, q)
                .encode_image(&rgb)
                .is_err()
            {
                return None;
            }
            if data.len() <= ASSET_BYTES {
                return Some(Thumb {
                    hash: sha256(&data),
                    mime: "image/jpeg",
                    width: w,
                    height: h,
                    data,
                });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// The page's conversation.
    const CONV: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f9";

    fn scratch(name: &str) -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let dir = exe.parent().unwrap().join(format!(
            "hideout-workbench-pictures-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let im = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, 128])
        });
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(im)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    /// The comparison key drops `\\?\UNC\` to the plain share, lower case.
    #[test]
    fn a_unc_key_is_the_plain_share() {
        assert_eq!(key(Path::new(r"\\?\UNC\H\S\Pics\")), r"\\h\s\pics");
        assert_eq!(key(Path::new(r"\\?\C:\Pics")), r"c:\pics");
    }

    #[test]
    fn only_plain_local_paths_pass() {
        for bad in [
            r"fox.png",
            r"C:fox.png",
            r"C:\fox.png",
            r"C:\a\..\fox.png",
            r"C:\a\.\fox.png",
            r"\\server\share\a\fox.png",
            r"\\?\C:\a\fox.png",
            r"C:\a\fox.png:hidden",
            r"C:\a\fox.png.",
            r"C:\a\fox.png ",
            r"C:\a\COM3",
            r"C:\a\com1.png",
            r"C:\a\LPT¹.jpg",
            r"C:\a\nul.png",
            r"C:\a\NUL .png",
            r"C:\a\CON",
            r"C:\a\conout$.png",
            r"C:\aux\fox.png",
        ] {
            assert_eq!(
                plain(Path::new(bad)).err(),
                Some(Refused::NotPlain),
                "{bad}"
            );
        }
        assert!(plain(Path::new(r"C:\data\uploads\0123\fox.png")).is_ok());
        assert!(plain(Path::new(r"C:\a\com10.png")).is_ok());
        assert!(plain(Path::new(r"C:\a\console.png")).is_ok());
    }

    #[test]
    fn only_thicket_shapes_pass() {
        let other = "ffffffffffffffffffffffffffffffff";
        let ok = [
            format!(r"C:\AI\data\uploads\{CONV}\0123456789abcdef.png"),
            r"C:\AI\image-outputs\fox at dusk.webp".to_string(),
            r"D:\pics\Fox.JPEG".to_string(),
        ];
        for p in &ok {
            assert_eq!(shaped(Path::new(p), CONV), Ok(()), "{p}");
        }
        let outside = [
            format!(r"C:\AI\data\uploads\{other}\0123456789abcdef.png"),
            format!(r"C:\AI\data\uploads\{CONV}\fox.png"),
            format!(r"C:\AI\data\uploads\{CONV}\0123456789abcdef.exe"),
            r"C:\Users\me\.ssh\id_ed25519".to_string(),
            r"C:\AI\image-outputs\notes.txt".to_string(),
            r"C:\AI\image-outputs\fox".to_string(),
        ];
        for p in &outside {
            assert_eq!(shaped(Path::new(p), CONV), Err(Refused::Outside), "{p}");
        }
    }

    /// A path written with 8.3 short names is the same file, not a link (a program started from
    /// a path over 260 characters, or a user name with a space, gets them).
    #[cfg(windows)]
    #[test]
    fn a_picture_under_short_names_is_read() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
        let dir = scratch("short-names").join("a folder with a long name");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("fox.png"), png(8, 8)).unwrap();
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        let mut buf = vec![0u16; 1024];
        // SAFETY: `wide` is NUL-terminated and lives for the call; the buffer is as long as said.
        let n = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), 1024) } as usize;
        let short = std::path::PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
        // A volume without 8.3 names has none to test: said, not passed in silence.
        if n > 0 && key(&short) != key(&dir) {
            assert!(short.to_str().unwrap().contains('~'), "{short:?}");
            assert_eq!(check(&short.join("fox.png"), CONV), Ok(()));
            assert!(open_checked(&short.join("fox.png"), CONV).is_ok());
        } else {
            eprintln!("SKIPPED: this volume makes no 8.3 names, so none were tested");
        }
        assert_eq!(check(&dir.join("fox.png"), CONV), Ok(()));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// An alias `LONGNA~1.PNG` stands for `longname.pngz`: its shape is read on the long name.
    #[cfg(windows)]
    #[test]
    fn a_short_name_for_a_file_that_is_not_a_picture_shape_is_refused() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
        let dir = scratch("short-ext");
        let file = dir.join("a name that is long.pngz");
        std::fs::write(&file, png(8, 8)).unwrap();
        let wide: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
        let mut buf = vec![0u16; 1024];
        // SAFETY: `wide` is NUL-terminated and lives for the call; the buffer is as long as said.
        let n = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), 1024) } as usize;
        let short = std::path::PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
        if n > 0 && key(&short) != key(&file) {
            let ext = short
                .extension()
                .unwrap()
                .to_str()
                .unwrap()
                .to_ascii_lowercase();
            assert_eq!(ext, "png", "{short:?}");
            assert_eq!(check(&short, CONV), Err(Refused::Outside));
            assert_eq!(check(&file, CONV), Err(Refused::Outside));
        } else {
            eprintln!("SKIPPED: this volume makes no 8.3 names, so none were tested");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The shape is read again on the expanded long name (window-free: the names are given).
    #[test]
    fn the_extension_is_checked_again_on_the_long_name() {
        let up = format!(r"C:\d\uploads\{CONV}");
        let short = PathBuf::from(format!(r"{up}\0123456789ABCD~1.PNG"));
        let png = PathBuf::from(format!(r"{up}\0123456789abcdef.png"));
        let txt = PathBuf::from(format!(r"{up}\0123456789abcdef.txt"));
        let conv = Shape::Conversation(CONV);
        assert_eq!(confirm(&png, &png, conv), Ok(()));
        assert_eq!(confirm(&txt, &txt, conv), Err(Refused::Outside));
        // The in-folder check too.
        let shape = Shape::In {
            root: Path::new(r"C:\out"),
            exts: &["png"],
        };
        let ok = Path::new(r"C:\out\picture one.png");
        let no = Path::new(r"C:\out\picture one.txt");
        assert_eq!(confirm(ok, ok, shape), Ok(()));
        assert_eq!(confirm(no, no, shape), Err(Refused::Outside));
        // The expansion failed (the long form is the path as asked): the strict old check.
        assert_eq!(confirm(&png, &short, conv), Err(Refused::Outside));
    }

    #[cfg(windows)]
    #[test]
    fn a_hard_link_is_refused() {
        let dir = scratch("hardlink");
        std::fs::write(dir.join("fox.png"), png(8, 8)).unwrap();
        std::fs::hard_link(dir.join("fox.png"), dir.join("twin.png")).unwrap();
        assert_eq!(check(&dir.join("twin.png"), CONV), Err(Refused::Outside));
        assert_eq!(check(&dir.join("fox.png"), CONV), Err(Refused::Outside));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_picture_in_its_folder_is_read_and_made_small() {
        let dir = scratch("read");
        let file = dir.join("fox.png");
        std::fs::write(&file, png(1600, 800)).unwrap();
        let bytes = open_checked(&file, CONV).unwrap();
        let t = thumbnail(bytes).unwrap();
        assert_eq!((t.width, t.height), (512, 256));
        assert!(t.data.len() <= ASSET_BYTES);
        assert_eq!(t.hash.len(), 64);
        assert_eq!(t.mime, "image/png");
        assert_eq!(check(&file, CONV), Ok(()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_or_broken_picture_is_refused() {
        let dir = scratch("broken");
        assert_eq!(
            open_checked(&dir.join("gone.png"), CONV).err(),
            Some(Refused::Missing)
        );
        std::fs::write(dir.join("text.png"), b"not a picture").unwrap();
        let bytes = open_checked(&dir.join("text.png"), CONV).unwrap();
        assert!(thumbnail(bytes).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn a_picture_through_a_junction_is_refused() {
        let dir = scratch("junction");
        let real = dir.join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("fox.png"), png(8, 8)).unwrap();
        let link = dir.join("uploads");
        crate::undo::tests::junction(&link, &real);
        assert_eq!(
            open_checked(&link.join("fox.png"), CONV).err(),
            Some(Refused::Outside)
        );
        assert_eq!(check(&link.join("fox.png"), CONV), Err(Refused::Outside));
        assert!(open_checked(&real.join("fox.png"), CONV).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn a_picture_that_is_a_link_is_refused() {
        let dir = scratch("symlink");
        std::fs::write(dir.join("secret.png"), png(8, 8)).unwrap();
        let other = dir.join("other");
        std::fs::create_dir_all(&other).unwrap();
        // Symbolic links need Developer Mode or the right to make them: skipped without it.
        if std::os::windows::fs::symlink_file(dir.join("secret.png"), other.join("fox.png"))
            .is_err()
        {
            eprintln!("no right to make a symbolic link: skipped");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        assert_eq!(
            open_checked(&other.join("fox.png"), CONV).err(),
            Some(Refused::Outside)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_big_photo_fits_the_asset_cap_as_jpeg() {
        // Noise compresses badly: PNG won't fit, JPEG will.
        let mut seed = 7u32;
        let im = image::RgbImage::from_fn(1200, 900, |_, _| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            image::Rgb([(seed >> 16) as u8, (seed >> 8) as u8, seed as u8])
        });
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 95)
            .encode_image(&im)
            .unwrap();
        let t = thumbnail(bytes).unwrap();
        assert_eq!(t.mime, "image/jpeg");
        assert!(t.data.len() <= ASSET_BYTES);
        assert!(t.width <= 512 && t.height <= 512);
    }
}
