// SPDX-License-Identifier: MIT
//! One atomic file replace for every writer (#1827, architecture review F4).
//!
//! A write goes to a temp file in the destination's own folder, its data is flushed to the disk
//! (`sync_all`), and one move replaces the destination (`MoveFileExW` with REPLACE_EXISTING and
//! WRITE_THROUGH on Windows, a rename and a folder flush elsewhere). A crash or a power cut then
//! leaves the old file or the new one, whole. On any error the temp file is removed and the old
//! file is as it was. A destination that is a link (a symlink or a junction, any reparse point)
//! is refused: the write would otherwise land somewhere its caller never named.
//!
//! - [`write_replace`]: bytes to a path. [`write_replace_with`]: the same, for a writer that
//!   streams into the temp file (the data is flushed after it returns).
//! - [`replace_file`]: for a caller that wrote the temp file itself. The file is flushed first.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// What the write needs from the system, so a test can see the flush and fail the move.
pub(crate) trait Ops {
    /// Flushes `file`'s data to the disk.
    fn sync(&self, file: &File) -> io::Result<()>;
    /// Moves `from` over `to`.
    fn replace(&self, from: &Path, to: &Path) -> io::Result<()>;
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

/// Writes `bytes` to `path`: whole, flushed and in one move. The temp file is `<name>.tmp`
/// beside `path`; the folder of `path` must exist.
pub fn write_replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_replace_with(path, |f| f.write_all(bytes))
}

/// As [`write_replace`], for text that `fill` writes into the temp file.
pub fn write_replace_with(
    path: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    write_via(path, &beside_tmp(path), fill, &System)
}

/// Replaces `to` with `from` in one move that reaches the disk before it returns. `from`'s data
/// is flushed first. `to` being a link is refused, and `from` is left where it was on any
/// error (the caller owns it).
pub fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    replace_via(from, to, &System)
}

fn replace_via(from: &Path, to: &Path, ops: &dyn Ops) -> io::Result<()> {
    refuse_link(to)?;
    {
        let file = OpenOptions::new().write(true).open(from)?;
        ops.sync(&file)?;
    }
    ops.replace(from, to)
}

pub(crate) fn write_via(
    path: &Path,
    tmp: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
    ops: &dyn Ops,
) -> io::Result<()> {
    refuse_link(path)?;
    let mut file = open_new(tmp)?;
    let done = fill(&mut file)
        .and_then(|()| ops.sync(&file))
        .and_then(|()| {
            drop(file);
            ops.replace(tmp, path)
        });
    if done.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    done
}

/// `<file name>.tmp` in `path`'s folder.
fn beside_tmp(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(Into::into).unwrap_or_default();
    std::ffi::OsString::push(&mut name, ".tmp");
    path.with_file_name(name)
}

/// A new file at `tmp`: a leftover one (a crash) is cleared first, a link there is removed and
/// never written through.
fn open_new(tmp: &Path) -> io::Result<File> {
    match std::fs::symlink_metadata(tmp) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => std::fs::remove_file(tmp)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(
        &mut options,
        windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT,
    );
    options.open(tmp)
}

/// An error when `path` is a link; a missing path is fine.
fn refuse_link(path: &Path) -> io::Result<()> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    #[cfg(windows)]
    let link = std::os::windows::fs::MetadataExt::file_attributes(&meta)
        & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
        != 0;
    #[cfg(not(windows))]
    let link = meta.file_type().is_symlink();
    if link {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is a link: not written through", path.display()),
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn move_over(from: &Path, to: &Path) -> io::Result<()> {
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
/// more gets `\\?\` in front. Shorter paths, and anything with a `/`, `.` or `..` in it (which
/// `\\?\` would read as a name), stay as they are.
#[cfg(windows)]
pub(crate) fn long_form(path: &Path) -> std::borrow::Cow<'_, Path> {
    use std::borrow::Cow;
    let Some(s) = path.to_str() else {
        return Cow::Borrowed(path);
    };
    let b = s.as_bytes();
    let drive = b.len() > 3 && b[0].is_ascii_alphabetic() && &b[1..3] == b":\\";
    let plain = s
        .split('\\')
        .skip(1)
        .all(|n| !n.is_empty() && n != "." && n != ".." && !n.contains('/'));
    if s.len() >= 240 && drive && plain {
        Cow::Owned(PathBuf::from(format!(r"\\?\{s}")))
    } else {
        Cow::Borrowed(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Counts the flushes and can fail either step.
    #[derive(Default)]
    struct Spy {
        syncs: Cell<u32>,
        fail_sync: bool,
        fail_replace: bool,
    }

    impl Ops for Spy {
        fn sync(&self, _: &File) -> io::Result<()> {
            self.syncs.set(self.syncs.get() + 1);
            if self.fail_sync {
                return Err(io::Error::other("sync refused"));
            }
            Ok(())
        }
        fn replace(&self, from: &Path, to: &Path) -> io::Result<()> {
            if self.fail_replace {
                return Err(io::Error::other("move refused"));
            }
            move_over(from, to)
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
        write_via(&path, &beside_tmp(&path), |f| f.write_all(b"x"), &spy).unwrap();
        assert_eq!(spy.syncs.get(), 1, "one flush");
        let spy = Spy::default();
        std::fs::write(dir.join("b.tmp"), b"y").unwrap();
        replace_via(&dir.join("b.tmp"), &dir.join("b"), &spy).unwrap();
        assert_eq!(
            spy.syncs.get(),
            1,
            "a temp file written elsewhere is flushed too"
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
        let e = write_via(&path, &beside_tmp(&path), |f| f.write_all(b"new"), &spy).unwrap_err();
        assert_eq!(e.to_string(), "move refused");
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        assert_eq!(names(&dir), ["a.json"]);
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
        assert!(write_via(&path, &beside_tmp(&path), |f| f.write_all(b"new"), &spy).is_err());
        let fill = |_: &mut File| Err(io::Error::other("full"));
        assert!(write_via(&path, &beside_tmp(&path), fill, &Spy::default()).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        assert_eq!(names(&dir), ["a.json"]);
    }

    #[test]
    fn a_leftover_temp_file_is_cleared() {
        let dir = crate::scratch::temp_dir();
        let path = dir.join("a.json");
        std::fs::write(dir.join("a.json.tmp"), b"half").unwrap();
        write_replace(&path, b"whole").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"whole");
        assert_eq!(names(&dir), ["a.json"]);
    }

    #[test]
    fn a_folder_in_the_way_of_the_temp_file_fails_the_write() {
        let dir = crate::scratch::temp_dir();
        let path = dir.join("a.json");
        std::fs::write(&path, b"old").unwrap();
        std::fs::create_dir(dir.join("a.json.tmp")).unwrap();
        assert!(write_replace(&path, b"new").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_at_the_destination_is_refused() {
        use std::os::windows::process::CommandExt as _;
        let dir = crate::scratch::temp_dir();
        let (target, link) = (dir.join("target"), dir.join("link"));
        std::fs::create_dir(&target).unwrap();
        let out = std::process::Command::new("cmd")
            .creation_flags(0x0800_0000)
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(&link)
            .arg(&target)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink failed: {out:?}");
        let e = write_replace(&link, b"x").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert!(e.to_string().contains("is a link"), "{e}");
        std::fs::write(dir.join("from.tmp"), b"x").unwrap();
        let e = replace_file(&dir.join("from.tmp"), &link).unwrap_err();
        assert!(e.to_string().contains("is a link"), "{e}");
        assert_eq!(names(&target), Vec::<String>::new());
        assert!(!dir.join("link.tmp").exists());
        std::fs::remove_dir(&link).unwrap();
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
        assert!(!dir.join("link.tmp").exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_long_plain_path_gets_the_long_prefix() {
        let long = format!(r"C:\{}\f.json", "d".repeat(250));
        assert!(long_form(Path::new(&long))
            .to_str()
            .unwrap()
            .starts_with(r"\\?\"));
        assert_eq!(
            long_form(Path::new(r"C:\a\b.json")),
            Path::new(r"C:\a\b.json")
        );
        assert_eq!(
            long_form(Path::new(&format!(r"C:\{}\..\f", "d".repeat(250)))),
            Path::new(&format!(r"C:\{}\..\f", "d".repeat(250)))
        );
    }
}
