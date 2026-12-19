//! What touches the disk and the shell for pictures and videos (G5a): thumbnails of a job's
//! result, Show file, Open folder and Play, and the removal of a job's files.
//!
//! **Every file the app opens or shows is checked first**, with the outputs folder as the one
//! allowed place ([`crate::pictures::check_in`]): a plain local path on a fixed drive, straight in
//! the outputs folder, of a kind the job makes; not a link, a junction, a placeholder, a hidden
//! file or a hard link; and the file Windows opened is the path checked. A path that fails is
//! refused **before** the shell hears of it: the [`Opener`] is never called for it. The shell is
//! behind [`Opener`], so tests and renders record what would have been opened and nothing opens.
//!
//! Play starts the user's own default player for the file, so it takes only video kinds (a file
//! of any other kind is never started); Show file selects a file in File Explorer and starts
//! nothing.

use std::io;
use std::path::Path;

use crate::pictures::{self, Refused, Thumb};

/// The outputs folder's default (plan decision 2): files named by date and time only.
pub const DEFAULT_OUTPUTS: &str = r"C:\AI\outputs\Workbench";
/// A tile's thumbnail: the longest side.
pub const TILE_SIDE: u32 = 256;
/// A job page's picture: the longest side (the sides after it are tried when it doesn't fit).
pub const PAGE_SIDE: u32 = 512;
/// The extensions of a picture, and of a video poster.
pub const PICTURES: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];
/// The extensions of a video Play may start.
pub const VIDEOS: [&str; 5] = ["mp4", "webm", "mkv", "mov", "m4v"];
/// Every extension a job's file may have.
pub const RESULTS: [&str; 10] = [
    "png", "jpg", "jpeg", "gif", "webp", "mp4", "webm", "mkv", "mov", "m4v",
];

/// Opens things for the user. The real one asks Windows; tests record.
pub trait Opener: Send + Sync {
    /// File Explorer with `file` selected.
    fn show_file(&self, file: &Path) -> io::Result<()>;
    /// File Explorer on the folder `folder`.
    fn open_folder(&self, folder: &Path) -> io::Result<()>;
    /// `file` in the user's default player.
    fn play(&self, file: &Path) -> io::Result<()>;
}

/// [`Opener`] on this PC.
pub struct Shell;

impl Opener for Shell {
    fn show_file(&self, file: &Path) -> io::Result<()> {
        crate::service::show_in_explorer(file)
    }

    fn open_folder(&self, folder: &Path) -> io::Result<()> {
        match crate::service::open_folder(folder) {
            crate::service::Shown::Opened => Ok(()),
            _ => Err(io::Error::other("File Explorer didn't open")),
        }
    }

    fn play(&self, file: &Path) -> io::Result<()> {
        play_with_default_app(file)
    }
}

/// Starts `file` with the app Windows has for its kind (the shell's "open" verb). Only called
/// after [`check`] passed a video of [`VIDEOS`]. Blocks: call it off the page's thread.
fn play_with_default_app(file: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::System::Com::{
            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
        };
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide = |s: &std::ffi::OsStr| -> Vec<u16> { s.encode_wide().chain([0]).collect() };
        let (verb, path) = (wide("open".as_ref()), wide(file.as_os_str()));
        // SAFETY: COM is set up for this thread and undone below when it was; both strings are
        // NUL-terminated and live across the call.
        let r = unsafe {
            let com = CoInitializeEx(
                std::ptr::null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            );
            let r = ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                path.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
            if com >= 0 {
                CoUninitialize();
            }
            r
        };
        // ShellExecute returns a value above 32 on success.
        if (r as isize) <= 32 {
            log::warn!(
                "workbench: no player opened {}: {}",
                file.display(),
                r as isize
            );
            return Err(io::Error::other("no player opened it"));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = file;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Play is on Windows only",
        ))
    }
}

/// What a press that opens something came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The shell was asked, and took it.
    Opened,
    /// The path failed the checks, or there is nothing there: the shell was never asked.
    Refused,
    /// The shell was asked and couldn't.
    Failed,
}

/// What is to be opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    ShowFile,
    Play,
    Folder,
}

/// The kinds `open` may start or show.
fn exts(open: Open) -> &'static [&'static str] {
    match open {
        Open::Play => &VIDEOS,
        _ => &RESULTS,
    }
}

/// Opens `what` for `file` (a name in `root`; none for the folder). The path is checked first;
/// the shell is asked only when it passes.
pub fn open(opener: &dyn Opener, what: Open, root: &Path, file: Option<&str>) -> Outcome {
    if what == Open::Folder {
        // Made if it is missing (after the lexical and drive checks), then asked for.
        if pictures::check_folder(root, true).is_err() {
            return Outcome::Refused;
        }
        return result(opener.open_folder(root));
    }
    let Some(path) = file
        .filter(|f| super::store::file_name_ok(f))
        .map(|f| root.join(f))
    else {
        return Outcome::Refused;
    };
    if pictures::check_in(&path, root, exts(what)).is_err() {
        return Outcome::Refused;
    }
    result(match what {
        Open::Play => opener.play(&path),
        _ => opener.show_file(&path),
    })
}

fn result(r: io::Result<()>) -> Outcome {
    match r {
        Ok(()) => Outcome::Opened,
        Err(e) => {
            log::warn!("workbench: couldn't open: {e}");
            Outcome::Failed
        }
    }
}

/// What a thumbnail came to.
#[derive(Clone, Debug)]
pub enum Got {
    Thumb(Thumb),
    /// The file is there but can't be made small.
    NotShown,
    Refused(Refused),
}

fn mime_of(ext: &str) -> Option<&'static str> {
    match ext {
        "png" => Some("image/png"),
        "jpg" => Some("image/jpeg"),
        _ => None,
    }
}

/// The cache file of a thumbnail: named by the job, the side and the source's size and time, so
/// a result that was made again is never answered with the old thumbnail.
fn cache_name(root: &Path, file: &str, id: &str, side: u32) -> Option<String> {
    let meta = std::fs::symlink_metadata(root.join(file)).ok()?;
    let secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Some(format!("{id}-{side}-{:x}-{secs:x}", meta.len()))
}

/// The thumbnail of `file` (a picture or a video's poster, a name in `root`) at `side`, from the
/// cache when there is a good one, else made from the file and cached (when `cache` is on:
/// a private surface never writes one). Blocks: the picture thread's work.
pub fn thumb(root: &Path, thumbs: &Path, id: &str, file: &str, side: u32, cache: bool) -> Got {
    let path = root.join(file);
    let cached = if cache {
        cache_name(root, file, id, side)
    } else {
        None
    };
    if let Some(name) = &cached {
        // Still the source's own checks first: a cache never answers for a file that isn't ours.
        if let Err(r) = pictures::check_in(&path, root, &PICTURES) {
            return Got::Refused(r);
        }
        for ext in ["png", "jpg"] {
            if let Some(t) = read_cache(&thumbs.join(format!("{name}.{ext}")), ext) {
                return Got::Thumb(t);
            }
        }
    }
    let bytes = match pictures::open_checked_in(&path, root, &PICTURES) {
        Ok(b) => b,
        Err(r) => return Got::Refused(r),
    };
    // The side asked for, then the smaller of the usual sides when it doesn't fit.
    let sides: Vec<u32> = pictures::SIDES.into_iter().filter(|s| *s <= side).collect();
    let Some(t) = pictures::thumbnail_to(bytes, &sides) else {
        return Got::NotShown;
    };
    if let Some(name) = &cached {
        let ext = if t.mime == "image/png" { "png" } else { "jpg" };
        if let Err(e) = write_cache(thumbs, &format!("{name}.{ext}"), &t.data) {
            // A thumbnail not cached is made again next time; nothing else is lost.
            log::warn!("workbench: couldn't cache a thumbnail: {e}");
        }
    }
    Got::Thumb(t)
}

fn read_cache(path: &Path, ext: &str) -> Option<Thumb> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > pictures::ASSET_BYTES as u64 {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    let mime = mime_of(ext)?;
    let (width, height) = image::ImageReader::new(io::Cursor::new(&data))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    Some(Thumb {
        hash: sha256(&data),
        mime,
        width,
        height,
        data,
    })
}

fn sha256(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn write_cache(dir: &Path, name: &str, data: &[u8]) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{name}.tmp"));
    hideout_acl::write_temp_then(
        &tmp,
        |f| std::io::Write::write_all(f, data),
        |tmp| crate::store::replace_file(tmp, &dir.join(name)),
    )
}

/// Why a job's files weren't removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// Another app has the file open.
    InUse,
    /// It failed the checks, or couldn't be removed for another reason.
    Other,
}

/// Removes job `id`'s result and poster from the outputs folder, after the checks. A file that
/// isn't there is already gone. Nothing else is touched: the first file that can't go stops it.
pub fn remove_results(root: &Path, files: &[&str]) -> Result<(), Kept> {
    for name in files {
        let path = root.join(name);
        match pictures::check_in(&path, root, &RESULTS) {
            Ok(()) => {}
            Err(Refused::Missing) => continue,
            // It is there but can't be opened to be checked: another app holds it.
            Err(Refused::Unreadable) => return Err(Kept::InUse),
            Err(_) => return Err(Kept::Other),
        }
        if let Err(e) = std::fs::remove_file(&path) {
            return match e.kind() {
                io::ErrorKind::NotFound => continue,
                io::ErrorKind::PermissionDenied => Err(Kept::InUse),
                _ if e.raw_os_error() == Some(32) => Err(Kept::InUse),
                _ => {
                    log::warn!("workbench: couldn't remove {}: {e}", path.display());
                    Err(Kept::Other)
                }
            };
        }
    }
    Ok(())
}

/// Removes job `id`'s thumbnails and record. Best effort: what is left is only a cache and a
/// recap of a job that is no longer in the index, and is never read again.
pub fn remove_extras(thumbs: &Path, record: &Path, id: &str) {
    if !super::store::id_ok(id) {
        return;
    }
    let _ = std::fs::remove_file(record);
    let Ok(dir) = std::fs::read_dir(thumbs) else {
        return;
    };
    let prefix = format!("{id}-");
    for entry in dir.flatten() {
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Whether the result `file` is in `root` and passes the checks, without reading it.
pub fn is_there(root: &Path, file: &str) -> bool {
    super::store::file_name_ok(file) && pictures::check_in(&root.join(file), root, &RESULTS).is_ok()
}

/// Whether `path` names the outputs folder, for a line that says where it is.
pub fn shown_path(path: &Path) -> String {
    crate::service::shown(&path.display().to_string(), 200)
}
