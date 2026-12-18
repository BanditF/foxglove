// SPDX-License-Identifier: MIT
//! One atomic file replace for every writer (#1827, architecture review F4).
//!
//! A write goes to a temp file of its own in the destination's folder, its data is flushed to
//! the disk (`sync_all`), and one move replaces the destination (`MoveFileExW` with
//! REPLACE_EXISTING and WRITE_THROUGH on Windows, a rename and a folder flush elsewhere). A
//! crash or a power cut then leaves the old file or the new one, whole. On any error the temp
//! file is removed and the old file is as it was.
//!
//! - The temp name is `<name>.<pid>-<n>.tmp`: two writers never share one. A temp left by a
//!   crash is harmless; nothing here sweeps it.
//! - A symlink or a junction at the destination is refused, and one at the temp name is removed,
//!   never written through. This is policy, not a security boundary (a move replaces the link
//!   itself and never writes through it). Other reparse points (OneDrive and Cloud Files
//!   placeholders, dedup) are ordinary files and are replaced.
//! - A read-only destination is refused ("access denied"), as `std::fs::rename` and the old
//!   `MoveFileExW` call both do: read-only is how a user protects a file, so it is not cleared.
//!   A hidden destination is replaced.
//!
//! - [`write_replace`]: bytes to a path. [`write_replace_with`]: the same, for a writer that
//!   streams into the temp file (the data is flushed after it returns).
//! - [`write_temp`] / [`create_temp`]: a temp file written or opened the same safe way, for a
//!   caller that does its own move. [`replace_file`] flushes `from` and moves it.
//!   [`write_temp_then`]: the same two steps in one, for a caller with its own temp name or
//!   move; the temp file goes when either fails.
//! - [`write_flushed`] and [`copy_flushed`]: a file of a folder that is staged and then renamed
//!   into place.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// What the write needs from the system, so a test can see the flush and fail the move.
pub(crate) trait Ops {
    /// Flushes `file`'s data to the disk.
    fn sync(&self, file: &File) -> io::Result<()>;
    /// Moves `from` over `to`.
    fn replace(&self, from: &Path, to: &Path) -> io::Result<()>;
    /// Whether `path` is a symlink or a junction (a missing path is not).
    fn is_link(&self, path: &Path) -> io::Result<bool> {
        is_link(path)
    }
}

pub(crate) struct System;

impl Ops for System {
    fn sync(&self, file: &File) -> io::Result<()> {
        file.sync_all()
    }
    fn replace(&self, from: &Path, to: &Path) -> io::Result<()> {
        move_over(from, to)
    }
}

/// Writes `bytes` to `path`: whole, flushed and in one move. The folder of `path` must exist.
pub fn write_replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_replace_with(path, |f| f.write_all(bytes))
}

/// As [`write_replace`], for data that `fill` writes into the temp file.
pub fn write_replace_with(
    path: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    write_via(path, &unique_tmp(path), fill, &System)
}

/// Replaces `to` with `from` in one move that reaches the disk before it returns. `from`'s data
/// is flushed first. `to` being a link is refused, and `from` is left where it was on any
/// error (the caller owns it).
pub fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    replace_via(from, to, &System)
}

/// A new file at `tmp` for a caller that moves it itself: a leftover file there is cleared, a
/// link there is removed and never written through.
pub fn create_temp(tmp: &Path) -> io::Result<File> {
    open_new(tmp, &System)
}

/// [`create_temp`], then `bytes` written and flushed.
pub fn write_temp(tmp: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = create_temp(tmp)?;
    f.write_all(bytes)
        .and_then(|()| f.sync_all())
        .map_err(|e| explain(e, "can't write", tmp, TEMP_HINT))
}

/// A temp file at `tmp` ([`create_temp`]) filled by `fill`, flushed, then handed to `then`,
/// which moves it into place. When any step fails, `tmp` is removed. Every step's error comes
/// back as it is, its OS code with it (a caller tells "held by another program" by that code).
pub fn write_temp_then(
    tmp: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
    then: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let created = clear_and_create(tmp, &System).map_err(|(_, e)| e);
    let done = created.and_then(|mut f| {
        fill(&mut f)?;
        f.sync_all()?;
        drop(f);
        then(tmp)
    });
    if done.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    done
}

/// [`std::fs::write`], flushed to the disk before it returns. Not atomic: for a file of a
/// folder that is staged and then renamed into place.
pub fn write_flushed(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = File::create(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// [`std::fs::copy`], with the copy flushed to the disk before it returns.
pub fn copy_flushed(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::copy(from, to)?;
    flush_copy(to)
}

/// A flush needs write access here, and a copy takes its source's read-only mark: the mark is
/// lifted for the flush and put back.
#[cfg(windows)]
// Windows only here: clearing the mark does not make a file world writable.
#[allow(clippy::permissions_set_readonly_false)]
fn flush_copy(to: &Path) -> io::Result<()> {
    let marked = std::fs::metadata(to)?.permissions();
    if marked.readonly() {
        let mut open = marked.clone();
        open.set_readonly(false);
        std::fs::set_permissions(to, open)?;
    }
    let done = OpenOptions::new()
        .write(true)
        .open(to)
        .and_then(|f| f.sync_all());
    let restored = match marked.readonly() {
        true => std::fs::set_permissions(to, marked),
        false => Ok(()),
    };
    done.and(restored)
}

#[cfg(not(windows))]
fn flush_copy(to: &Path) -> io::Result<()> {
    File::open(to)?.sync_all()
}

const TEMP_HINT: &str =
    "close any program that has it open, delete it if it is left over, then try again";
const FILE_HINT: &str =
    "close the program that has it open, check that it is not read-only, then try again";

/// `e` with what was being done, the path and what to do next; its kind stays.
fn explain(e: io::Error, what: &str, path: &Path, hint: &str) -> io::Error {
    io::Error::new(e.kind(), format!("{what} {}: {e}; {hint}", path.display()))
}

fn replace_via(from: &Path, to: &Path, ops: &dyn Ops) -> io::Result<()> {
    refuse_link(to, ops)?;
    let file = OpenOptions::new()
        .write(true)
        .open(from)
        .map_err(|e| explain(e, "can't open", from, TEMP_HINT))?;
    ops.sync(&file)
        .map_err(|e| explain(e, "can't flush", from, FILE_HINT))?;
    drop(file);
    ops.replace(from, to)
        .map_err(|e| explain(e, "can't replace", to, FILE_HINT))
}

pub(crate) fn write_via(
    path: &Path,
    tmp: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
    ops: &dyn Ops,
) -> io::Result<()> {
    refuse_link(path, ops)?;
    let mut file = open_new(tmp, ops)?;
    let done = fill(&mut file)
        .and_then(|()| ops.sync(&file))
        .map_err(|e| explain(e, "can't write", tmp, TEMP_HINT))
        .and_then(|()| {
            drop(file);
            ops.replace(tmp, path)
                .map_err(|e| explain(e, "can't replace", path, FILE_HINT))
        });
    if done.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    done
}

/// `<name>.<pid>-<n>.tmp` in `path`'s folder: this call's own.
fn unique_tmp(path: &Path) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let mut name: OsString = path.file_name().map(Into::into).unwrap_or_default();
    name.push(format!(
        ".{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    path.with_file_name(name)
}

fn open_new(tmp: &Path, ops: &dyn Ops) -> io::Result<File> {
    clear_and_create(tmp, ops).map_err(|(what, e)| explain(e, what, tmp, TEMP_HINT))
}

/// [`open_new`] with the system's own error, and what was being done.
fn clear_and_create(tmp: &Path, ops: &dyn Ops) -> Result<File, (&'static str, io::Error)> {
    let cleared = match std::fs::symlink_metadata(tmp) {
        Ok(m) if m.is_dir() => Ok(()),
        // A link (symlink or junction) goes, not what it points at.
        Ok(_) => match ops.is_link(tmp) {
            Ok(true) => std::fs::remove_file(tmp).or_else(|_| std::fs::remove_dir(tmp)),
            Ok(false) => std::fs::remove_file(tmp),
            // As before: the question's own error, with no "clear the old" wording.
            Err(e) => return Err(("can't check", e)),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    };
    cleared.map_err(|e| ("can't clear the old", e))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(
        &mut options,
        windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT,
    );
    options.open(tmp).map_err(|e| ("can't create", e))
}

/// Whether `path` is a symlink or a junction: the name-surrogate reparse points, which is what
/// `is_symlink` reports on Windows. Other reparse points are not links.
fn is_link(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(m) => Ok(m.file_type().is_symlink()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// An error when `path` is a symlink or a junction; a missing path is fine.
fn refuse_link(path: &Path, ops: &dyn Ops) -> io::Result<()> {
    if ops.is_link(path)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} is a link, so it is not written through; remove the link or write to the \
                 real file",
                path.display()
            ),
        ));
    }
    Ok(())
}

/// How often a move that a reader's open handle refuses is tried, and the wait between tries
/// (4 waits: 400 ms at most, only after a failure).
#[cfg(windows)]
const TRIES: u32 = 5;
#[cfg(windows)]
const BACKOFF: std::time::Duration = std::time::Duration::from_millis(100);

/// Moves `from` over `to`. A reader that has `to` open without delete sharing makes the move
/// answer "access denied" or "sharing violation" for as long as it holds it, so those answers
/// are tried again a few times (`std::fs::rename`'s POSIX-style move did not mind). A
/// read-only destination answers the same but won't change: it is not retried.
#[cfg(windows)]
fn move_over(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = 1;
    loop {
        match move_once(from, to) {
            Err(e) if tries < TRIES && held_open(&e) && !is_read_only(to) => {
                tries += 1;
                std::thread::sleep(BACKOFF);
            }
            done => return done,
        }
    }
}

/// `ERROR_ACCESS_DENIED`, `ERROR_SHARING_VIOLATION` or `ERROR_LOCK_VIOLATION`.
#[cfg(windows)]
fn held_open(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

#[cfg(windows)]
fn is_read_only(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.permissions().readonly())
}

#[cfg(windows)]
fn move_once(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };
    let wide = |p: &Path| -> Vec<u16> {
        long_form(p)
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };
    let (f, t) = (wide(from), wide(to));
    // SAFETY: both are NUL-terminated UTF-16 strings that live across the call.
    let ok = unsafe {
        MoveFileExW(
            f.as_ptr(),
            t.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn move_over(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::rename(from, to)?;
    // The new name reaches the disk too (best effort: not every system opens a folder).
    if let Some(dir) = to.parent().filter(|d| !d.as_os_str().is_empty()) {
        if let Ok(d) = File::open(dir) {
            let _ = d.sync_all();
        }
    }
    Ok(())
}

/// `path` for a Win32 call that stops at 260 characters (`MoveFileExW`: no help from Rust's own
/// file functions, which lift the limit themselves): a plain `C:\...` path of 240 characters or
/// more gets `\\?\` in front, and a `\\server\share\...` one gets `\\?\UNC\server\share\...`.
/// Shorter paths, ones already in `\\?\` or `\\.\` form, and anything with a `/`, `.` or `..`
/// in it (which `\\?\` would read as a name), stay as they are. The length counts UTF-16 units.
#[cfg(windows)]
pub(crate) fn long_form(path: &Path) -> std::borrow::Cow<'_, Path> {
    use std::borrow::Cow;
    let Some(s) = path.to_str() else {
        return Cow::Borrowed(path);
    };
    if s.encode_utf16().count() < 240 || s.starts_with(r"\\?\") || s.starts_with(r"\\.\") {
        return Cow::Borrowed(path);
    }
    let b = s.as_bytes();
    let names_ok = |rest: &str| {
        rest.split('\\')
            .all(|n| !n.is_empty() && n != "." && n != ".." && !n.contains('/'))
    };
    if b.len() > 3 && b[0].is_ascii_alphabetic() && &b[1..3] == b":\\" && names_ok(&s[3..]) {
        return Cow::Owned(PathBuf::from(format!(r"\\?\{s}")));
    }
    match s.strip_prefix(r"\\") {
        Some(unc) if names_ok(unc) && unc.contains('\\') => {
            Cow::Owned(PathBuf::from(format!(r"\\?\UNC\{unc}")))
        }
        _ => Cow::Borrowed(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// Records the steps in order and can fail either one, or call a path a link.
    #[derive(Default)]
    struct Spy {
        steps: RefCell<Vec<&'static str>>,
        fail_sync: bool,
        fail_replace: bool,
        link: Cell<Option<bool>>,
    }

    impl Spy {
        fn steps(&self) -> Vec<&'static str> {
            self.steps.borrow().clone()
        }
    }

    impl Ops for Spy {
        fn sync(&self, _: &File) -> io::Result<()> {
            self.steps.borrow_mut().push("sync");
            if self.fail_sync {
                return Err(io::Error::other("sync refused"));
            }
            Ok(())
        }
        fn replace(&self, from: &Path, to: &Path) -> io::Result<()> {
            self.steps.borrow_mut().push("move");
            if self.fail_replace {
                return Err(io::Error::other("move refused"));
            }
            move_over(from, to)
        }
        fn is_link(&self, path: &Path) -> io::Result<bool> {
            match self.link.get() {
                Some(answer) if path.exists() => Ok(answer),
                _ => is_link(path),
            }
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn tmp_of(path: &Path) -> PathBuf {
        unique_tmp(path)
    }

    #[test]
    fn a_failed_fill_or_move_keeps_the_old_file_and_leaves_no_temp() {
        let dir = crate::scratch::temp_dir();
        let (path, tmp) = (dir.join("a.json"), dir.join("a.json.tmp"));
        std::fs::write(&path, b"old").unwrap();
        for fail_fill in [true, false] {
            let e = write_temp_then(
                &tmp,
                |f| {
                    f.write_all(b"half")?;
                    match fail_fill {
                        true => Err(io::Error::from_raw_os_error(32)),
                        false => Ok(()),
                    }
                },
                |_| Err(io::Error::from_raw_os_error(32)),
            )
            .unwrap_err();
            assert_eq!(e.raw_os_error(), Some(32), "the error comes back as it was");
            assert_eq!(std::fs::read(&path).unwrap(), b"old");
            assert_eq!(names(&dir), ["a.json"]);
        }
        write_temp_then(&tmp, |f| f.write_all(b"new"), |t| replace_file(t, &path)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(names(&dir), ["a.json"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_held_temp_file_keeps_the_os_error_code() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = crate::scratch::temp_dir();
        let tmp = dir.join("a.json.tmp");
        std::fs::write(&tmp, b"held").unwrap();
        let held = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&tmp)
            .unwrap();
        let e = write_temp_then(&tmp, |_| Ok(()), |_| Ok(())).unwrap_err();
        assert_eq!(e.raw_os_error(), Some(32), "{e}");
        drop(held);
    }

    #[test]
    fn flushed_writes_and_copies_keep_bytes_and_the_read_only_mark() {
        let dir = crate::scratch::temp_dir();
        let (from, to) = (dir.join("from"), dir.join("to"));
        write_flushed(&from, b"bytes").unwrap();
        let mut marked = std::fs::metadata(&from).unwrap().permissions();
        marked.set_readonly(true);
        std::fs::set_permissions(&from, marked).unwrap();
        copy_flushed(&from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"bytes");
        assert!(std::fs::metadata(&to).unwrap().permissions().readonly());
    }

    #[test]
    fn a_write_replaces_the_file_and_leaves_no_temp() {
        let dir = crate::scratch::temp_dir();
        let path = dir.join("a.json");
        write_replace(&path, b"one").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"one");
        write_replace(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        write_replace_with(&path, |f| f.write_all(b"three")).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"three");
        assert_eq!(names(&dir), ["a.json"]);
    }

    #[test]
    fn the_data_is_flushed_before_the_move() {
        let dir = crate::scratch::temp_dir();
        let path = dir.join("a.json");
        let spy = Spy::default();
        write_via(&path, &tmp_of(&path), |f| f.write_all(b"x"), &spy).unwrap();
        assert_eq!(spy.steps(), ["sync", "move"]);
        let spy = Spy::default();
        std::fs::write(dir.join("b.tmp"), b"y").unwrap();
        replace_via(&dir.join("b.tmp"), &dir.join("b"), &spy).unwrap();
        assert_eq!(
            spy.steps(),
            ["sync", "move"],
            "a temp file written elsewhere is flushed first too"
        );
    }

    #[test]
    fn a_failed_move_leaves_the_old_file_and_no_temp() {
        let dir = crate::scratch::temp_dir();
        let path = dir.join("a.json");
        std::fs::write(&path, b"old").unwrap();
        let spy = Spy {
            fail_replace: true,
            ..Spy::default()
        };
        let e = write_via(&path, &tmp_of(&path), |f| f.write_all(b"new"), &spy).unwrap_err();
        let text = e.to_string();
        assert!(text.contains("move refused"), "{text}");
        assert!(
            text.contains("a.json") && text.contains("try again"),
            "{text}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        assert_eq!(names(&dir), ["a.json"]);
    }

    #[test]
    fn replace_file_leaves_from_where_it_was_on_failure() {
        let dir = crate::scratch::temp_dir();
        let (from, to) = (dir.join("from.tmp"), dir.join("to"));
        std::fs::write(&from, b"new").unwrap();
        std::fs::write(&to, b"old").unwrap();
        let spy = Spy {
            fail_replace: true,
            ..Spy::default()
        };
        assert!(replace_via(&from, &to, &spy).is_err());
        assert_eq!(std::fs::read(&from).unwrap(), b"new");
        assert_eq!(std::fs::read(&to).unwrap(), b"old");
        let spy = Spy {
            fail_sync: true,
            ..Spy::default()
        };
        assert!(replace_via(&from, &to, &spy).is_err());
        assert_eq!(spy.steps(), ["sync"], "no move after a failed flush");
        assert_eq!(names(&dir), ["from.tmp", "to"]);
    }

    #[test]
    fn a_failed_flush_or_fill_leaves_the_old_file_and_no_temp() {
        let dir = crate::scratch::temp_dir();
        let path = dir.join("a.json");
        std::fs::write(&path, b"old").unwrap();
        let spy = Spy {
            fail_sync: true,
            ..Spy::default()
        };
        assert!(write_via(&path, &tmp_of(&path), |f| f.write_all(b"new"), &spy).is_err());
        assert_eq!(spy.steps(), ["sync"], "no move after a failed flush");
        let fill = |_: &mut File| Err(io::Error::other("full"));
        let spy = Spy::default();
        assert!(write_via(&path, &tmp_of(&path), fill, &spy).is_err());
        assert!(
            spy.steps().is_empty(),
            "no flush or move after a failed fill"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        assert_eq!(names(&dir), ["a.json"]);
    }

    #[test]
    fn the_temp_names_are_each_calls_own() {
        let path = Path::new("a.json");
        assert_ne!(unique_tmp(path), unique_tmp(path));
        assert!(unique_tmp(path).to_str().unwrap().ends_with(".tmp"));
    }

    #[test]
    fn two_writers_never_share_a_temp() {
        let dir = crate::scratch::temp_dir();
        let path = dir.join("a.json");
        let threads: Vec<_> = (0..4u8)
            .map(|t| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let body = vec![b'a' + t; 200_000];
                    for _ in 0..25 {
                        // The move may be refused while another thread's move is in flight;
                        // what lands is always one writer's whole body.
                        let _ = write_replace(&path, &body);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let got = std::fs::read(&path).unwrap();
        assert_eq!(got.len(), 200_000);
        assert!(got.iter().all(|&b| b == got[0]), "one writer's whole body");
        assert_eq!(names(&dir), ["a.json"], "no temp is left");
    }

    #[test]
    fn a_leftover_temp_file_is_cleared() {
        let dir = crate::scratch::temp_dir();
        let tmp = dir.join("a.json.tmp");
        std::fs::write(&tmp, b"half").unwrap();
        drop(create_temp(&tmp).unwrap());
        assert_eq!(std::fs::read(&tmp).unwrap(), b"");
    }

    #[test]
    fn a_read_only_temp_file_is_cleared() {
        let dir = crate::scratch::temp_dir();
        let tmp = dir.join("a.json.tmp");
        std::fs::write(&tmp, b"half").unwrap();
        let mut perm = std::fs::metadata(&tmp).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(true);
        std::fs::set_permissions(&tmp, perm).unwrap();
        write_temp(&tmp, b"whole").unwrap();
        assert_eq!(std::fs::read(&tmp).unwrap(), b"whole");
    }

    #[test]
    fn a_folder_in_the_way_of_the_temp_file_fails_the_write() {
        let dir = crate::scratch::temp_dir();
        let path = dir.join("a.json");
        let tmp = dir.join("a.json.in-the-way.tmp");
        std::fs::write(&path, b"old").unwrap();
        std::fs::create_dir(&tmp).unwrap();
        let e = write_via(&path, &tmp, |f| f.write_all(b"new"), &System).unwrap_err();
        assert!(e.to_string().contains("in-the-way"), "names the temp: {e}");
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
    }

    #[test]
    fn a_link_answer_refuses_and_a_plain_answer_writes() {
        let dir = crate::scratch::temp_dir();
        let path = dir.join("a.json");
        std::fs::write(&path, b"old").unwrap();
        // What counts as a link is the seam's answer: a reparse point that is not a link
        // (a OneDrive placeholder) answers no and is replaced.
        let spy = Spy::default();
        spy.link.set(Some(true));
        let e = write_via(&path, &tmp_of(&path), |f| f.write_all(b"x"), &spy).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert!(e.to_string().contains("remove the link"), "{e}");
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        assert!(spy.steps().is_empty());
        spy.link.set(Some(false));
        write_via(&path, &tmp_of(&path), |f| f.write_all(b"x"), &spy).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"x");
    }

    /// Points `link` at the folder `target` as a junction (no window).
    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) {
        use std::os::windows::process::CommandExt as _;
        let out = std::process::Command::new("cmd")
            .creation_flags(0x0800_0000)
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink failed: {out:?}");
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_at_the_destination_is_refused() {
        let dir = crate::scratch::temp_dir();
        let (target, link) = (dir.join("target"), dir.join("link"));
        std::fs::create_dir(&target).unwrap();
        junction(&link, &target);
        let e = write_replace(&link, b"x").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert!(e.to_string().contains("is a link"), "{e}");
        std::fs::write(dir.join("from.tmp"), b"x").unwrap();
        let e = replace_file(&dir.join("from.tmp"), &link).unwrap_err();
        assert!(e.to_string().contains("is a link"), "{e}");
        assert_eq!(names(&target), Vec::<String>::new());
        assert_eq!(names(&dir), ["from.tmp", "link", "target"]);
        std::fs::remove_dir(&link).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_at_the_temp_name_is_removed_not_written_through() {
        let dir = crate::scratch::temp_dir();
        let (target, tmp) = (dir.join("target"), dir.join("a.json.tmp"));
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep"), b"keep").unwrap();
        junction(&tmp, &target);
        write_temp(&tmp, b"new").unwrap();
        assert_eq!(std::fs::read(&tmp).unwrap(), b"new");
        assert_eq!(names(&target), ["keep"], "the target folder is untouched");
    }

    #[cfg(windows)]
    fn set_attr(path: &Path, readonly: bool, hidden: bool) {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL,
            FILE_ATTRIBUTE_READONLY,
        };
        let mut bits = 0;
        if readonly {
            bits |= FILE_ATTRIBUTE_READONLY;
        }
        if hidden {
            bits |= FILE_ATTRIBUTE_HIDDEN;
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: a NUL-terminated UTF-16 path that lives across the call.
        let ok = unsafe {
            SetFileAttributesW(
                wide.as_ptr(),
                if bits == 0 {
                    FILE_ATTRIBUTE_NORMAL
                } else {
                    bits
                },
            )
        };
        assert_ne!(ok, 0);
    }

    /// The helper does with a read-only or a hidden destination what `std::fs::rename` did:
    /// a read-only one is refused (and is as it was), a hidden one is replaced.
    #[cfg(windows)]
    #[test]
    fn a_read_only_destination_is_refused_and_a_hidden_one_replaced_as_rename_did() {
        for (readonly, hidden) in [(true, false), (false, true), (true, true)] {
            let dir = crate::scratch::temp_dir().join(format!("r{readonly}h{hidden}"));
            std::fs::create_dir(&dir).unwrap();
            let (old_way, new_way) = (dir.join("old-way"), dir.join("new-way"));
            for path in [&old_way, &new_way] {
                std::fs::write(path, b"old").unwrap();
                set_attr(path, readonly, hidden);
            }
            std::fs::write(dir.join("src"), b"new").unwrap();
            let std_result = std::fs::rename(dir.join("src"), &old_way);
            let helper_result = write_replace(&new_way, b"new");
            let at = format!("readonly={readonly} hidden={hidden}");
            assert_eq!(
                std_result.is_ok(),
                helper_result.is_ok(),
                "{at}: rename {std_result:?}, helper {helper_result:?}"
            );
            assert_eq!(helper_result.is_ok(), !readonly, "{at}");
            let kept = if readonly { &b"old"[..] } else { &b"new"[..] };
            assert_eq!(std::fs::read(&new_way).unwrap(), kept, "{at}");
            if readonly {
                let e = helper_result.unwrap_err();
                assert!(e.to_string().contains("read-only"), "{e}");
            }
            // The two leftovers are the sources and the destinations, never a temp.
            let left = names(&dir);
            assert!(left.iter().all(|n| !n.ends_with(".tmp")), "{left:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_destination_held_open_fails_and_leaves_no_temp() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let dir = crate::scratch::temp_dir();
        let path = dir.join("a.json");
        std::fs::write(&path, b"old").unwrap();
        // Open for reading and writing but not deleting: nothing can replace it.
        let _held = OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(&path)
            .unwrap();
        let e = write_replace(&path, b"new").unwrap_err();
        assert!(e.to_string().contains("close the program"), "{e}");
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        assert_eq!(names(&dir), ["a.json"]);
    }

    /// A reader that has the file open without delete sharing, released a moment later: the
    /// replace waits for it. Held past the bound: a clear error, the old file and no temp.
    #[cfg(windows)]
    #[test]
    fn a_reader_holding_the_file_is_waited_for_a_moment() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let dir = crate::scratch::temp_dir();
        let path = dir.join("a.json");
        std::fs::write(&path, b"old").unwrap();
        let hold = || {
            OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&path)
                .unwrap()
        };
        let reader = hold();
        let release = std::thread::spawn(move || {
            std::thread::sleep(BACKOFF * 2);
            drop(reader);
        });
        write_replace(&path, b"new").unwrap();
        release.join().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(names(&dir), ["a.json"]);

        let _reader = hold();
        let e = write_replace(&path, b"newer").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert!(e.to_string().contains("close the program"), "{e}");
        assert!(e.to_string().contains("a.json"), "{e}");
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(names(&dir), ["a.json"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_at_the_destination_is_refused() {
        let dir = crate::scratch::temp_dir();
        let (real, link) = (dir.join("real"), dir.join("link"));
        std::fs::write(&real, b"keep").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(write_replace(&link, b"x").is_err());
        assert_eq!(std::fs::read(&real).unwrap(), b"keep");
        assert_eq!(names(&dir), ["link", "real"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_long_plain_or_network_path_gets_the_long_prefix() {
        let text = |p: &str| long_form(Path::new(p)).to_str().unwrap().to_string();
        let d = "d".repeat(250);
        assert_eq!(
            text(&format!(r"C:\{d}\f.json")),
            format!(r"\\?\C:\{d}\f.json")
        );
        assert_eq!(
            text(&format!(r"\\server\share\{d}\f.json")),
            format!(r"\\?\UNC\server\share\{d}\f.json")
        );
        assert_eq!(text(r"C:\a\b.json"), r"C:\a\b.json");
        assert_eq!(text(r"\\server\share\f.json"), r"\\server\share\f.json");
        for same in [
            format!(r"C:\{d}\..\f"),
            format!(r"\\?\C:\{d}\f"),
            format!(r"\\?\UNC\s\h\{d}\f"),
            format!(r"\\server\share\{d}\.\f"),
        ] {
            assert_eq!(text(&same), same);
        }
    }
}
