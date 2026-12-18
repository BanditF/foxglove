//! Save a copy (#1848 row 3, PR 3): an inline picture's own bytes written, on a press only, into
//! the `Hideout` folder of the user's Pictures folder. The plan is
//! `review\workbench\ux-plan-reply-pictures.md`.
//!
//! - The bytes come from the conversation's record and pass the same checks as a shown picture
//!   before anything is written.
//! - The folder is fixed; it must pass [`pictures::check_folder`] (a plain folder on a fixed
//!   drive, not a link), with no link or junction above it either
//!   ([`pictures::no_link_on_the_way`]).
//! - The name is the app's own words and the engine's shown name cleaned to letters, digits and a
//!   few marks; the extension is the one of the format the bytes are, never one anybody said.
//! - A file that is there is never written over: the next free `name (2)` is taken.
//!
//! Nothing is opened. Logs hold a reason only: never a path or a name.

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use hideout_acp::model::PictureKind;

use crate::pictures;
use crate::reply_pictures::{self as rp, Outcome, Refusal};

/// The folder under the user's Pictures folder that copies go into.
pub const FOLDER: &str = "Hideout";
/// The folder as a page says it.
pub const FOLDER_WORDS: &str = r"Pictures\Hideout";
/// The extensions a copy may have.
pub const EXTS: [&str; 4] = ["png", "jpg", "gif", "webp"];
/// The longest engine name in a file's name.
const ENGINE_CHARS: usize = 40;
/// Copies of one name at most.
const COPIES: u32 = 999;

/// Why no copy was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failed {
    /// The picture can't be read from the record, or no longer passes the checks.
    Picture,
    /// No Pictures folder, or its `Hideout` folder is not one the app may write to.
    Folder,
    /// The file couldn't be written.
    Write,
}

/// The user's Pictures folder as Windows names it (it may have been moved).
#[cfg(windows)]
pub fn user_pictures() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath};
    let mut at: *mut u16 = std::ptr::null_mut();
    // SAFETY: the id is a constant, no token, and `at` receives a string the shell allocates.
    let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_Pictures, 0, std::ptr::null_mut(), &mut at) };
    let mut out = None;
    if hr >= 0 && !at.is_null() {
        // SAFETY: on success `at` is a NUL-terminated wide string.
        let wide = unsafe {
            let mut n = 0;
            while *at.add(n) != 0 {
                n += 1;
            }
            std::slice::from_raw_parts(at, n)
        };
        out = Some(PathBuf::from(std::ffi::OsString::from_wide(wide)));
    }
    // SAFETY: the shell's string is freed once, whether or not the call succeeded (null is fine).
    unsafe { CoTaskMemFree(at.cast()) };
    out
}

#[cfg(not(windows))]
pub fn user_pictures() -> Option<PathBuf> {
    None
}

/// The file name without its number and extension: `Picture from {engine}`. Of the engine's
/// name only letters, digits, `-`, `_`, `.` and single spaces stay, so there is no separator or
/// stream, and it ends in no dot or space. It starts with "Picture", so it is no device's name.
fn stem(engine: &str) -> String {
    let kept: String = engine
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                ' '
            }
        })
        .collect();
    let words = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = words.chars().take(ENGINE_CHARS).collect();
    let short = short.trim_end_matches([' ', '.']);
    if short.is_empty() {
        "Picture".to_string()
    } else {
        format!("Picture from {short}")
    }
}

/// The extension of the format `bytes` are.
fn extension(bytes: &[u8]) -> Option<&'static str> {
    use image::ImageFormat as F;
    Some(match image::guess_format(bytes).ok()? {
        F::Png => EXTS[0],
        F::Jpeg => EXTS[1],
        F::Gif => EXTS[2],
        F::WebP => EXTS[3],
        _ => return None,
    })
}

/// Writes `bytes` as `{stem}.{ext}` in `folder`, or the next free `{stem} (n).{ext}`. Never over
/// a file that is there; a file that couldn't be written whole is taken away again.
fn write_new(folder: &Path, stem: &str, ext: &str, bytes: &[u8]) -> Result<PathBuf, Failed> {
    for n in 1..=COPIES {
        let name = if n == 1 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem} ({n}).{ext}")
        };
        let path = folder.join(name);
        // `create_new` fails on anything that is there, a link too.
        let mut file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            // A folder with that name: the next one.
            Err(_) if path.is_dir() => continue,
            Err(_) => return Err(Failed::Write),
        };
        let written = file.write_all(bytes).and_then(|()| file.flush());
        drop(file);
        if written.is_err() {
            // Made by this call a moment ago, so it is this app's own part of a file.
            let _ = std::fs::remove_file(&path);
            return Err(Failed::Write);
        }
        return Ok(path);
    }
    Err(Failed::Write)
}

/// Saves the picture `data` (base64), which claims to be `kind`, under `pictures_root`'s
/// `Hideout` folder. Never panics.
pub fn save(
    pictures_root: Option<&Path>,
    engine: &str,
    kind: PictureKind,
    data: &str,
) -> Result<PathBuf, Failed> {
    std::panic::catch_unwind(|| {
        let bytes = checked(kind, data).ok_or(Failed::Picture)?;
        let ext = extension(&bytes).ok_or(Failed::Picture)?;
        let folder = pictures_root.ok_or(Failed::Folder)?.join(FOLDER);
        pictures::no_link_on_the_way(&folder).map_err(|_| Failed::Folder)?;
        pictures::check_folder(&folder, true).map_err(|_| Failed::Folder)?;
        write_new(&folder, &stem(engine), ext, &bytes)
    })
    .unwrap_or(Err(Failed::Picture))
}

/// Show file of a saved copy: the same checks as a picture's file, in the copies' folder.
pub fn check(path: &Path, name: &str, pictures_root: Option<&Path>) -> Result<(), Refusal> {
    let outside = || Refusal::Outside(name.to_string());
    let folder = pictures_root.ok_or_else(outside)?.join(FOLDER);
    pictures::no_link_on_the_way(&folder).map_err(|_| outside())?;
    pictures::check_in(path, &folder, &EXTS).map_err(|why| match why {
        pictures::Refused::Missing => Refusal::Missing(name.to_string(), FOLDER_WORDS.to_string()),
        _ => outside(),
    })
}

/// The bytes of `data` when they pass every check a shown picture passes.
fn checked(kind: PictureKind, data: &str) -> Option<Vec<u8>> {
    let mut kept = None;
    let out = rp::make_with(kind, data, &mut |bytes| {
        kept = Some(bytes.clone());
        pictures::thumbnail(bytes)
    });
    matches!(out, Outcome::Thumb { .. })
        .then_some(kept)
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    /// A folder under the test binary's own, gone at the end.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let exe = std::env::current_exe().unwrap();
            let dir = exe.parent().unwrap().join(format!(
                "hideout-workbench-saved-{name}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn picture(f: image::ImageFormat) -> Vec<u8> {
        let im = image::RgbImage::from_pixel(16, 10, image::Rgb([230, 80, 40]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(im)
            .write_to(&mut std::io::Cursor::new(&mut out), f)
            .unwrap();
        out
    }

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn name(p: &Path) -> String {
        p.file_name().unwrap().to_string_lossy().into_owned()
    }

    #[test]
    fn a_copy_is_the_pictures_own_bytes_and_never_writes_over_a_file() {
        let s = Scratch::new("copy");
        let png = picture(image::ImageFormat::Png);
        let save = || save(Some(&s.0), "Claude", PictureKind::Png, &b64(&png)).unwrap();
        let first = save();
        assert_eq!(first, s.0.join(FOLDER).join("Picture from Claude.png"));
        assert_eq!(std::fs::read(&first).unwrap(), png);
        std::fs::write(&first, b"mine now").unwrap();
        let second = save();
        assert_eq!(name(&second), "Picture from Claude (2).png");
        std::fs::create_dir(s.0.join(FOLDER).join("Picture from Claude (3).png")).unwrap();
        assert_eq!(name(&save()), "Picture from Claude (4).png");
        assert_eq!(std::fs::read(&first).unwrap(), b"mine now");
        // Show file's own check passes for what was written, and only in that folder.
        assert_eq!(check(&second, "a", Some(&s.0)), Ok(()));
        let elsewhere = s.0.join("x.png");
        std::fs::write(&elsewhere, &png).unwrap();
        assert!(matches!(
            check(&elsewhere, "x.png", Some(&s.0)),
            Err(Refusal::Outside(_))
        ));
        std::fs::remove_file(&second).unwrap();
        assert!(matches!(
            check(&second, "gone", Some(&s.0)),
            Err(Refusal::Missing(..))
        ));
    }

    #[test]
    fn the_extension_is_the_format_the_bytes_are_whatever_was_claimed() {
        let s = Scratch::new("ext");
        use image::ImageFormat as F;
        for (f, ext) in [
            (F::Png, "png"),
            (F::Jpeg, "jpg"),
            (F::Gif, "gif"),
            (F::WebP, "webp"),
        ] {
            let p = save(Some(&s.0), ext, PictureKind::Png, &b64(&picture(f))).unwrap();
            assert_eq!(name(&p), format!("Picture from {ext}.{ext}"));
        }
    }

    #[test]
    fn an_engine_name_makes_one_plain_file_name() {
        for (engine, want) in [
            ("Claude", "Picture from Claude"),
            ("qwen/qwen4-35b-a3b", "Picture from qwen qwen4-35b-a3b"),
            (r"..\..\evil", "Picture from .. .. evil"),
            ("a:b$DATA", "Picture from a b DATA"),
            ("CON", "Picture from CON"),
            ("dots. . .", "Picture from dots"),
            ("x\u{202e}gnp.exe\n", "Picture from x gnp.exe"),
            ("<>|?*\"", "Picture"),
            ("", "Picture"),
        ] {
            assert_eq!(stem(engine), want, "{engine:?}");
        }
        assert!(stem(&"n".repeat(300)).chars().count() <= 13 + ENGINE_CHARS);
    }

    #[test]
    fn what_fails_the_checks_is_not_written() {
        let s = Scratch::new("refused");
        let png = b64(&picture(image::ImageFormat::Png));
        for (kind, data) in [
            (PictureKind::Svg, png.clone()),
            (PictureKind::Other, png.clone()),
            (PictureKind::Png, "!!".to_string()),
            (PictureKind::Png, b64(b"<svg></svg>")),
            (PictureKind::Png, b64(b"MZ a program")),
        ] {
            assert_eq!(
                save(Some(&s.0), "Claude", kind, &data),
                Err(Failed::Picture)
            );
        }
        assert!(!s.0.join(FOLDER).exists(), "no folder for nothing");
    }

    #[test]
    fn a_folder_that_fails_the_checks_is_not_written_to() {
        let s = Scratch::new("folder");
        let png = b64(&picture(image::ImageFormat::Png));
        let go = |root: Option<&Path>| save(root, "Claude", PictureKind::Png, &png);
        assert_eq!(go(None), Err(Failed::Folder));
        for root in [r"\\server\share\Pictures", "Pictures", r"C:\a\..\b"] {
            assert_eq!(go(Some(Path::new(root))), Err(Failed::Folder), "{root}");
        }
        // A file where the folder should be.
        std::fs::write(s.0.join(FOLDER), b"x").unwrap();
        assert_eq!(go(Some(&s.0)), Err(Failed::Folder));
    }

    /// A junction where `Hideout` should be: nothing is written through it.
    #[cfg(windows)]
    #[test]
    fn a_junction_as_the_folder_is_refused() {
        let s = Scratch::new("junction");
        std::fs::create_dir_all(s.0.join("elsewhere")).unwrap();
        let link = s.0.join(FOLDER);
        crate::undo::tests::junction(&link, &s.0.join("elsewhere"));
        let png = b64(&picture(image::ImageFormat::Png));
        assert_eq!(
            save(Some(&s.0), "Claude", PictureKind::Png, &png),
            Err(Failed::Folder)
        );
        assert_eq!(std::fs::read_dir(s.0.join("elsewhere")).unwrap().count(), 0);
        // Removed first, so removing the scratch folder can't follow it.
        let _ = std::fs::remove_dir(&link);
    }

    /// A junction above `Hideout` (it could lead to a network share): nothing is made or
    /// written through it, and Show file asks nothing of what is behind it.
    #[cfg(windows)]
    #[test]
    fn a_junction_above_the_folder_is_refused() {
        let s = Scratch::new("above");
        let real = s.0.join("elsewhere");
        std::fs::create_dir_all(&real).unwrap();
        let link = s.0.join("Pictures");
        crate::undo::tests::junction(&link, &real);
        let png = b64(&picture(image::ImageFormat::Png));
        for root in [link.clone(), link.join("deeper")] {
            assert_eq!(
                save(Some(&root), "Claude", PictureKind::Png, &png),
                Err(Failed::Folder)
            );
        }
        assert_eq!(std::fs::read_dir(&real).unwrap().count(), 0);
        let there = save(Some(&real), "Claude", PictureKind::Png, &png).unwrap();
        let through = link.join(FOLDER).join(there.file_name().unwrap());
        assert!(matches!(
            check(&through, "a", Some(&link)),
            Err(Refusal::Outside(_))
        ));
        // Removed first, so removing the scratch folder can't follow it.
        let _ = std::fs::remove_dir(&link);
    }

    #[cfg(windows)]
    #[test]
    fn windows_names_a_pictures_folder() {
        // Only asked for, never written to.
        assert!(user_pictures().is_some_and(|p| p.is_absolute()));
    }
}
