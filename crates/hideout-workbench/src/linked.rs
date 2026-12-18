//! Linked picture files (#1848 row 3, PR 2): a `file:` link an engine gave to a picture, read
//! and drawn like an inline picture ([`crate::reply_pictures`]), captioned with its file's name.
//! The plan is `review/workbench/ux-plan-reply-pictures.md`.
//!
//! The link is text from an engine, so nothing of it is trusted. It is read only when:
//! - its uri is `file:///` and a drive (no host, so no network path), percent-decoded once;
//! - the path is a plain local one ([`crate::pictures`]: no `..`, `.`, `\\server`, `\\?\`,
//!   stream, device name, trailing dot or space);
//! - it is a `.png`, `.jpg`, `.jpeg`, `.gif` or `.webp` file in the conversation's folder or at
//!   most [`pictures::LINK_DEPTH`] folders under it, or straight in Generate's outputs folder; a
//!   conversation folder too broad for search ([`crate::search::too_broad`]: a drive, the user's
//!   profile folder or its `AppData`) is read from nowhere;
//! - on a fixed drive (asked before the disk is touched), with no link or junction on the way, a
//!   single ordinary file, and the path Windows says it opened is that path;
//! - no larger than [`MAX_PICTURE_BYTES`] (asked of the open file before it is read), and it
//!   passes the same decode limits as an inline picture.
//!
//! It is opened once and read from that handle. Nothing is fetched. Logs hold the reason, the
//! kind and a size: never the path or the name.

use std::path::{Path, PathBuf};

use hideout_acp::model::PictureKind;
use hideout_acp::visible;

use crate::pictures::{self, Capped, Refused};
use crate::reply_pictures::{self as rp, Outcome, Refusal, MAX_PICTURE_BYTES};

/// The longest file name a page says.
pub(crate) const NAME_CHARS: usize = 60;
/// The longest folder a page says.
const FOLDER_CHARS: usize = 300;

/// The two places a linked picture may be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roots {
    /// The conversation's folder (and its subfolders).
    pub folder: PathBuf,
    /// Generate's outputs folder (straight in it).
    pub outputs: PathBuf,
    /// The user's profile folder ([`crate::search::user_home`]).
    pub home: Option<PathBuf>,
}

/// Opens the file at `path` from one of the two places, or says why not.
fn open(path: &Path, name: &str, roots: &Roots) -> Result<std::fs::File, Refusal> {
    // A folder too broad for search is too broad to read pictures from, on an engine's word.
    if !pictures::in_outputs(path, &roots.outputs)
        && crate::search::too_broad(&pictures::expanded(&roots.folder), roots.home.as_deref())
    {
        return Err(Refusal::Broad(name.to_string()));
    }
    pictures::open_linked(path, &roots.folder, &roots.outputs).map_err(|r| refusal(r, name, path))
}

/// The text after `file:` percent-decoded once, or None when an escape is broken or the result
/// is not UTF-8.
fn percent_decoded(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = b.get(i + 1..i + 3)?;
            if !hex.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            out.push(u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The path a `file:///` uri names, or None when the uri is not that: a host part (`file://pc/`),
/// another form, a broken escape, a control character or a character no file name has. Only the
/// text is looked at; [`pictures::open_linked`] judges the path.
pub fn path_of(uri: &str) -> Option<PathBuf> {
    let head = uri.get(..8)?;
    if !head.eq_ignore_ascii_case("file:///") {
        return None;
    }
    let path = percent_decoded(&uri[8..])?;
    if path
        .chars()
        .any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return None;
    }
    Some(PathBuf::from(path.replace('/', "\\")))
}

/// Engine text on one line, keys masked, at most `max` characters.
pub(crate) fn shown(text: &str, max: usize) -> String {
    let text = visible::one_line(&hideout_acp::mask_text(text));
    if text.chars().count() <= max {
        return text;
    }
    let head: String = text.chars().take(max - 1).collect();
    format!("{head}\u{2026}")
}

/// The file name a link's uri ends in, ready to show.
pub fn name_of(uri: &str) -> String {
    let whole = percent_decoded(uri).unwrap_or_else(|| uri.to_string());
    let name = whole.rsplit(['/', '\\']).next().unwrap_or_default().trim();
    if name.is_empty() {
        "the picture file".to_string()
    } else {
        shown(name, NAME_CHARS)
    }
}

/// The line for a file the path checks didn't pass.
pub fn refusal(why: Refused, name: &str, path: &Path) -> Refusal {
    match why {
        Refused::Missing => {
            let folder = path.parent().map(|p| p.display().to_string());
            Refusal::Missing(
                name.to_string(),
                shown(&folder.unwrap_or_default(), FOLDER_CHARS),
            )
        }
        Refused::Unreadable => Refusal::Unreadable,
        Refused::NotPlain | Refused::Outside => Refusal::Outside(name.to_string()),
    }
}

/// The line when File Explorer didn't open for the file at `path`.
pub fn no_explorer(path: &Path) -> String {
    crate::earlier::words::no_explorer(&shown(&path.display().to_string(), FOLDER_CHARS))
}

/// The checks of [`make`] without reading (Show file).
pub fn check(path: &Path, name: &str, roots: &Roots) -> Result<(), Refusal> {
    open(path, name, roots).map(drop)
}

/// Reads and makes the picture `uri` links to, which claims to be `kind`, or says why not.
/// Never panics.
pub fn make(kind: PictureKind, uri: &str, roots: &Roots) -> Outcome {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| judge(kind, uri, roots)))
        .unwrap_or_else(|_| left(kind, Refusal::Unreadable, None, None))
}

/// A refusal, logged by its reason, the kind and a size only.
fn left(kind: PictureKind, why: Refusal, bytes: Option<u64>, show: Option<&Path>) -> Outcome {
    let size = bytes.map(|n| format!(", {n} bytes")).unwrap_or_default();
    log::info!(
        "workbench: a linked picture is left out: {}: {}{size}",
        why.reason(),
        kind.word()
    );
    match show {
        Some(p) => Outcome::Unshown {
            why,
            show: p.to_path_buf(),
        },
        None => Outcome::Refused(why),
    }
}

fn judge(kind: PictureKind, uri: &str, roots: &Roots) -> Outcome {
    // A claim that is never shown is refused with nothing opened.
    match kind {
        PictureKind::Svg => return left(kind, Refusal::Svg, None, None),
        k if !k.shown() => return left(kind, Refusal::Kind, None, None),
        _ => {}
    }
    let name = name_of(uri);
    let Some(path) = path_of(uri) else {
        return left(kind, Refusal::Outside(name), None, None);
    };
    // A link that says "picture" of another file: nothing is opened.
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    if ["svg", "bmp", "tif", "tiff", "ico", "avif", "heic"]
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e))
    {
        let why = if ext.eq_ignore_ascii_case("svg") {
            Refusal::Svg
        } else {
            Refusal::Kind
        };
        return left(kind, why, None, None);
    }
    let file = match open(&path, &name, roots) {
        Ok(f) => f,
        Err(why) => return left(kind, why, None, None),
    };
    let bytes = match pictures::read_capped(file, MAX_PICTURE_BYTES) {
        Ok(b) => b,
        Err(Capped::TooLarge(n)) => {
            let why = Refusal::TooLarge(usize::try_from(n).unwrap_or(usize::MAX));
            return left(kind, why, Some(n), Some(&path));
        }
        Err(Capped::Unreadable) => return left(kind, Refusal::Unreadable, None, Some(&path)),
    };
    let size = bytes.len() as u64;
    // A decoder that panics is an unreadable picture too; Show file stays.
    let made = std::panic::catch_unwind(move || rp::of_bytes(bytes, &mut pictures::thumbnail));
    match made {
        Ok(Outcome::Refused(why)) => left(kind, why, Some(size), Some(&path)),
        Ok(out) => out,
        Err(_) => left(kind, Refusal::Unreadable, Some(size), Some(&path)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Folders under the test binary's own, gone at the end.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let exe = std::env::current_exe().unwrap();
            let dir = exe.parent().unwrap().join(format!(
                "hideout-workbench-linked-{name}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("project")).unwrap();
            std::fs::create_dir_all(dir.join("outputs")).unwrap();
            std::fs::create_dir_all(dir.join("elsewhere")).unwrap();
            Scratch(dir)
        }

        fn roots(&self) -> Roots {
            Roots {
                folder: self.0.join("project"),
                outputs: self.0.join("outputs"),
                home: None,
            }
        }

        fn put(&self, at: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(at);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn png() -> Vec<u8> {
        let im = image::RgbImage::from_pixel(16, 10, image::Rgb([230, 80, 40]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(im)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    fn uri(p: &Path) -> String {
        format!(
            "file:///{}",
            p.display()
                .to_string()
                .replace('%', "%25")
                .replace('#', "%23")
                .replace(' ', "%20")
                .replace('\\', "/")
        )
    }

    fn outcome(s: &Scratch, link: &str) -> Outcome {
        make(PictureKind::Png, link, &s.roots())
    }

    fn not_allowed(o: &Outcome) -> bool {
        matches!(o, Outcome::Refused(Refusal::Outside(_)))
    }

    fn made(o: &Outcome) -> bool {
        matches!(o, Outcome::Thumb { .. })
    }

    #[test]
    fn a_link_is_decoded_once_and_only_from_a_file_uri_with_no_host() {
        let p = |u: &str| path_of(u).map(|p| p.display().to_string());
        assert_eq!(
            p("file:///C:/a%20b/fox.png").as_deref(),
            Some(r"C:\a b\fox.png")
        );
        assert_eq!(
            p("FILE:///C%3A%5Ca%5Cfox.png").as_deref(),
            Some(r"C:\a\fox.png")
        );
        // Once: the second layer stays a name.
        assert_eq!(
            p("file:///C:/a/%252e%252e/fox.png").as_deref(),
            Some(r"C:\a\%2e%2e\fox.png")
        );
        for bad in [
            "file://server/share/fox.png",
            "file://localhost/C:/a/fox.png",
            "file:/C:/a/fox.png",
            "file:C:\\a\\fox.png",
            "file:///C:/a/fox.png?x",
            "file:///C|/a/fox.png",
            "file:///C:/a/%zz.png",
            "file:///C:/a/%2",
            "file:///C:/a/%ff%fe.png",
            "file:///C:/a/fox.png%00.txt",
            "file:///C:/a/fox%0a.png",
            "https://example.invalid/fox.png",
        ] {
            assert_eq!(path_of(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_name_is_one_short_plain_line() {
        assert_eq!(name_of("file:///C:/a/my%20fox.png"), "my fox.png");
        assert_eq!(name_of("file:///C:/a/a%5Cfox.png"), "fox.png");
        assert_eq!(name_of("file:///C:/a/"), "the picture file");
        let long = name_of(&format!("file:///C:/{}.png", "n".repeat(200)));
        assert_eq!(long.chars().count(), NAME_CHARS);
        assert!(!name_of("file:///C:/a/x%E2%80%AEgnp.png").contains('\u{202e}'));
    }

    #[test]
    fn a_picture_in_the_folder_below_it_or_in_the_outputs_folder_is_read() {
        let s = Scratch::new("read");
        for at in [
            "project/fox.png",
            "project/shots/a b#1.png",
            "project/1/2/3/4/5/6/7/8/deep.png",
            "outputs/made.png",
        ] {
            let p = s.put(at, &png());
            let out = outcome(&s, &uri(&p));
            let Outcome::Thumb { original, .. } = out else {
                panic!("{at}: {out:?}")
            };
            assert_eq!(original, Some((16, 10)), "{at}");
            assert_eq!(check(&p, "a", &s.roots()), Ok(()), "{at}");
        }
        // Too deep, a subfolder of the outputs folder, and beside the folder.
        for at in [
            "project/1/2/3/4/5/6/7/8/9/too-deep.png",
            "outputs/sub/made.png",
            "elsewhere/fox.png",
            "project-twin/fox.png",
        ] {
            let p = s.put(at, &png());
            assert!(not_allowed(&outcome(&s, &uri(&p))), "{at}");
        }
    }

    /// A path written with 8.3 short names is the same file.
    #[cfg(windows)]
    #[test]
    fn a_link_with_short_names_is_read() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
        let s = Scratch::new("short");
        let p = s.put("project/a folder with a long name/fox.png", &png());
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
        let mut buf = vec![0u16; 1024];
        // SAFETY: `wide` is NUL-terminated and lives for the call; the buffer is as long as said.
        let n = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), 1024) } as usize;
        let short = PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
        if n == 0 || !short.display().to_string().contains('~') {
            eprintln!("SKIPPED: this volume makes no 8.3 names, so none were tested");
            return;
        }
        assert!(made(&outcome(&s, &uri(&short))), "{short:?}");
    }

    /// Every one comes to a line with nothing read.
    #[test]
    fn hostile_paths_are_refused() {
        let s = Scratch::new("hostile");
        let good = s.put("project/fox.png", &png());
        s.put("elsewhere/secret.png", &png());
        s.put("project/notes.txt", b"secret");
        let base = uri(&s.0.join("project"));
        let drive = good.display().to_string()[..1].to_string();
        let tail = good.display().to_string()[2..].replace('\\', "/");
        let rows = [
            "file://server/share/fox.png".to_string(),
            "file:////server/share/fox.png".to_string(),
            "file:///%5C%5Cserver%5Cshare%5Cfox.png".to_string(),
            format!("file:///%5C%5C%3F%5C{drive}:{tail}"),
            "file:///%5C%5C.%5CPhysicalDrive0%5Cfox.png".to_string(),
            "file:///%3F%3F/C:/a/fox.png".to_string(),
            "file:///GLOBALROOT/Device/a/fox.png".to_string(),
            format!("{base}/../elsewhere/secret.png"),
            format!("{base}/%2e%2e/elsewhere/secret.png"),
            format!("{base}/%2E%2E%5Celsewhere%5Csecret.png"),
            format!("{base}/./fox.png"),
            format!("{base}//fox.png"),
            format!("{base}/fox.png:hidden.png"),
            format!("{base}/fox.png::$DATA"),
            format!("{base}/fox.png."),
            format!("{base}/fox.png%20"),
            format!("{base}/nul.png"),
            format!("{base}/COM1.png"),
            format!("{base}/LPT%C2%B9.png"),
            format!("{base}/con/fox.png"),
            format!("{base}/notes.txt"),
            format!("{base}/fox"),
            "file:///fox.png".to_string(),
            format!("file:///{drive}:fox.png"),
        ];
        for link in &rows {
            let out = outcome(&s, link);
            assert!(not_allowed(&out), "{link}: {out:?}");
        }
        assert!(made(&outcome(&s, &format!("{base}/fox.png"))));
        // A kind that is never shown opens nothing, whatever the link says.
        for (kind, link, want) in [
            (PictureKind::Svg, format!("{base}/fox.png"), Refusal::Svg),
            (PictureKind::Other, format!("{base}/fox.png"), Refusal::Kind),
            (PictureKind::Png, format!("{base}/a.svg"), Refusal::Svg),
            (PictureKind::Png, format!("{base}/a.bmp"), Refusal::Kind),
        ] {
            assert_eq!(make(kind, &link, &s.roots()), Outcome::Refused(want));
        }
    }

    #[test]
    fn a_missing_file_is_named_with_its_folder() {
        let s = Scratch::new("missing");
        let gone = s.0.join("project").join("gone.png");
        let Outcome::Refused(Refusal::Missing(name, folder)) = outcome(&s, &uri(&gone)) else {
            panic!("not missing")
        };
        assert_eq!(name, "gone.png");
        assert!(folder.ends_with("project"), "{folder}");
        let under = s.0.join("project").join("no-folder").join("gone.png");
        assert!(matches!(
            outcome(&s, &uri(&under)),
            Outcome::Refused(Refusal::Missing(..))
        ));
    }

    #[test]
    fn a_folder_that_is_no_folder_to_read_from_reads_nothing() {
        let s = Scratch::new("roots");
        let p = s.put("project/fox.png", &png());
        let drive = PathBuf::from(format!("{}\\", &p.display().to_string()[..2]));
        for folder in [
            drive,
            PathBuf::from(r"\\server\share\project"),
            PathBuf::from("project"),
            PathBuf::new(),
        ] {
            let roots = Roots {
                folder: folder.clone(),
                ..s.roots()
            };
            let out = make(PictureKind::Png, &uri(&p), &roots);
            assert!(
                matches!(
                    out,
                    Outcome::Refused(Refusal::Outside(_) | Refusal::Broad(_))
                ),
                "{folder:?}: {out:?}"
            );
        }
    }

    /// The home folder or its `AppData` as the conversation's folder reads nothing, as search
    /// gets none there; the outputs folder still does.
    #[test]
    fn a_folder_too_broad_for_search_reads_nothing() {
        let s = Scratch::new("broad");
        let home = s.0.join("project");
        let p = s.put("project/Pictures/fox.png", &png());
        let cache = s.put("project/AppData/x.png", &png());
        let made_here = s.put("outputs/made.png", &png());
        for (folder, link) in [
            (home.clone(), &p),
            (home.clone(), &cache),
            (home.join("AppData"), &cache),
        ] {
            let roots = Roots {
                folder,
                home: Some(home.clone()),
                ..s.roots()
            };
            let broad = Refusal::Broad(name_of(&uri(link)));
            assert_eq!(
                make(PictureKind::Png, &uri(link), &roots),
                Outcome::Refused(broad.clone())
            );
            assert_eq!(check(link, &name_of(&uri(link)), &roots), Err(broad));
            assert!(made(&make(PictureKind::Png, &uri(&made_here), &roots)));
        }
        // A project under the home folder is read.
        let roots = Roots {
            folder: home.join("Pictures"),
            home: Some(home),
            ..s.roots()
        };
        assert!(made(&make(PictureKind::Png, &uri(&p), &roots)));
    }

    #[test]
    fn size_and_bytes_are_judged_like_an_inline_picture() {
        let s = Scratch::new("limits");
        // Over the cap by its size: a sparse file, never read.
        let big = s.0.join("project").join("big.png");
        std::fs::File::create(&big)
            .unwrap()
            .set_len(MAX_PICTURE_BYTES as u64 + 1)
            .unwrap();
        assert_eq!(
            outcome(&s, &uri(&big)),
            Outcome::Unshown {
                why: Refusal::TooLarge(MAX_PICTURE_BYTES + 1),
                show: big.clone()
            }
        );
        let svg = s.put("project/drawing.png", b"<svg onload='x'></svg>");
        assert!(matches!(
            outcome(&s, &uri(&svg)),
            Outcome::Unshown {
                why: Refusal::Svg,
                ..
            }
        ));
        for (name, bytes) in [("empty.png", &b""[..]), ("text.png", b"not a picture")] {
            let p = s.put(&format!("project/{name}"), bytes);
            assert!(
                matches!(
                    outcome(&s, &uri(&p)),
                    Outcome::Unshown {
                        why: Refusal::Unreadable,
                        ..
                    }
                ),
                "{name}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_or_a_hard_link_leading_out_is_refused() {
        let s = Scratch::new("junction");
        let secret = s.put("elsewhere/secret.png", &png());
        let link = s.0.join("project").join("shortcut");
        crate::undo::tests::junction(&link, &s.0.join("elsewhere"));
        assert!(not_allowed(&outcome(&s, &uri(&link.join("secret.png")))));
        // And a junction to a folder inside is refused too: no link on the way at all.
        s.put("project/real/fox.png", &png());
        let inner = s.0.join("project").join("inner");
        crate::undo::tests::junction(&inner, &s.0.join("project").join("real"));
        assert!(not_allowed(&outcome(&s, &uri(&inner.join("fox.png")))));
        let twin = s.0.join("project").join("twin.png");
        std::fs::hard_link(&secret, &twin).unwrap();
        assert!(not_allowed(&outcome(&s, &uri(&twin))));
        // The junctions go first, so removing the scratch folder can't follow one.
        let _ = std::fs::remove_dir(&link);
        let _ = std::fs::remove_dir(&inner);
    }

    /// A `~` in a link or in the folder is no way out: a file outside is never opened, and the
    /// line doesn't say whether it is there.
    #[cfg(windows)]
    #[test]
    fn a_link_with_a_tilde_pointing_outside_is_refused_without_opening_it() {
        use std::os::windows::fs::OpenOptionsExt;
        let s = Scratch::new("tilde-out");
        let secret = s.put("elsewhere/x~/secret.png", &png());
        // Held so that nothing else can open it: an attempt would say "couldn't read it".
        let _held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&secret)
            .unwrap();
        assert!(not_allowed(&outcome(&s, &uri(&secret))));
        let gone = s.0.join("elsewhere").join("x~").join("gone.png");
        assert!(not_allowed(&outcome(&s, &uri(&gone))), "no probe");
        let gone = s.0.join("no~folder").join("gone.png");
        assert!(not_allowed(&outcome(&s, &uri(&gone))), "no probe");
        // A folder with `~` in its name: the same.
        std::fs::create_dir_all(s.0.join("pro~ject")).unwrap();
        let roots = Roots {
            folder: s.0.join("pro~ject"),
            ..s.roots()
        };
        let plain = s.put("elsewhere/held.png", &png());
        let _held_too = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&plain)
            .unwrap();
        assert!(not_allowed(&make(PictureKind::Png, &uri(&plain), &roots)));
        let own = s.put("pro~ject/fox.png", &png());
        assert!(made(&make(PictureKind::Png, &uri(&own), &roots)));
    }

    /// A junction where the picture should be: the check on the file itself, with no right to
    /// make symbolic links needed.
    #[cfg(windows)]
    #[test]
    fn a_junction_named_like_a_picture_is_refused() {
        let s = Scratch::new("leaf");
        let leaf = s.0.join("project").join("fox.png");
        crate::undo::tests::junction(&leaf, &s.0.join("elsewhere"));
        assert!(not_allowed(&outcome(&s, &uri(&leaf))));
        // Removed first, so removing the scratch folder can't follow it.
        let _ = std::fs::remove_dir(&leaf);
    }

    #[cfg(windows)]
    #[test]
    fn a_symbolic_link_is_refused() {
        let s = Scratch::new("symlink");
        let secret = s.put("elsewhere/secret.png", &png());
        let link = s.0.join("project").join("fox.png");
        // Symbolic links need Developer Mode or the right to make them: skipped without it.
        if std::os::windows::fs::symlink_file(&secret, &link).is_err() {
            eprintln!("SKIPPED: no right to make a symbolic link");
            return;
        }
        assert!(not_allowed(&outcome(&s, &uri(&link))));
    }

    #[cfg(windows)]
    #[test]
    fn a_hidden_file_is_refused() {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::SetFileAttributesW;
        let s = Scratch::new("hidden");
        let p = s.put("project/fox.png", &png());
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: `wide` is NUL-terminated and lives for the call.
        assert_ne!(unsafe { SetFileAttributesW(wide.as_ptr(), 0x2) }, 0);
        assert!(not_allowed(&outcome(&s, &uri(&p))));
        // SAFETY: as above.
        unsafe { SetFileAttributesW(wide.as_ptr(), 0x80) };
    }
}
