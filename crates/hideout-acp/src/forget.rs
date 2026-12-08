//! Forgetting a conversation on the engine's side (A0, 2026-12-07). Claude Agent keeps each
//! session's transcript, and the project's auto-memory, in its own config folder under
//! `projects\<key>`, where `<key>` is the session's folder encoded the way the Claude Agent SDK
//! does it. Deleting a conversation removes that too, and nothing outside the engine's config
//! folder.
//!
//! The key, as `claude-agent-acp` 0.115.1 computes it (`src/session-index/project-dirs.ts`,
//! `encodeProjectPath`, "exactly as the SDK computes it"), checked against A0's own config
//! folders (`C:\...\s1-work\proj` is `C--...-s1-work-proj`):
//! - the folder's real path (`fs.realpath`; no `\\?\` prefix), NFC only on macOS;
//! - every UTF-16 code unit that is not an ASCII letter or digit becomes `-`;
//! - past 200 characters the name is cut at 200 and gets `-` and a hash in base 36. The CLI
//!   (Bun) and the SDK (Node) compute different hashes, so a long name is matched by its cut
//!   prefix, as the adapter does;
//! - names are compared ignoring case on Windows.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The SDK cuts an encoded folder at this many characters and appends a hash.
pub const MAX_KEY: usize = 200;

/// Every UTF-16 code unit that is not an ASCII letter or digit as `-` (JavaScript's
/// `replace(/[^a-zA-Z0-9]/g, "-")`, which works on code units: a character outside the BMP is
/// two dashes).
fn sanitize(path: &str) -> String {
    path.encode_utf16()
        .map(|u| match u8::try_from(u) {
            Ok(b) if b.is_ascii_alphanumeric() => b as char,
            _ => '-',
        })
        .collect()
}

/// The SDK's 32-bit string hash (Java's `hashCode` over UTF-16 code units).
fn hash_code(path: &str) -> i32 {
    path.encode_utf16().fold(0i32, |h, u| {
        h.wrapping_shl(5).wrapping_sub(h).wrapping_add(i32::from(u))
    })
}

fn base36(mut n: u64) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if n == 0 {
        return "0".into();
    }
    let mut out = Vec::new();
    while n > 0 {
        out.push(DIGITS[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).expect("ascii digits")
}

/// The project folder name of `path` (already the real path), as the SDK (Node) computes it.
pub fn project_key(path: &str) -> String {
    let s = sanitize(path);
    if s.len() <= MAX_KEY {
        return s;
    }
    let hash = u64::from(hash_code(path).unsigned_abs());
    format!("{}-{}", &s[..MAX_KEY], base36(hash))
}

/// `path` as Node's `fs.realpath` gives it on Windows: links resolved, no `\\?\` prefix. A
/// folder that is gone stays as given.
pub fn real_path(path: &Path) -> PathBuf {
    let Ok(real) = std::fs::canonicalize(path) else {
        return path.to_path_buf();
    };
    let s = real.to_string_lossy();
    if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{unc}"))
    } else if let Some(local) = s.strip_prefix(r"\\?\") {
        PathBuf::from(local)
    } else {
        real
    }
}

/// Whether folder `name` under `projects` holds the sessions of `path`: its exact key, or for
/// a long path any name with the same cut prefix. Ignoring case, as on Windows.
fn holds(name: &str, path: &str) -> Match {
    let name = name.to_ascii_lowercase();
    if name == project_key(path).to_ascii_lowercase() {
        return Match::Exact;
    }
    let s = sanitize(path);
    if s.len() > MAX_KEY && name.starts_with(&format!("{}-", s[..MAX_KEY].to_ascii_lowercase())) {
        return Match::Prefix;
    }
    Match::No
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Match {
    Exact,
    /// A long path's cut prefix: it may hold another long folder's sessions too.
    Prefix,
    No,
}

/// Whether `id` is a Claude session id (a UUID): only those name a transcript file.
pub fn is_session_id(id: &str) -> bool {
    let groups: Vec<&str> = id.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(g, n)| g.len() == n && g.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// What to forget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope<'a> {
    /// The whole project folder: transcripts of every session in the folder and its
    /// auto-memory. For the last conversation on a folder.
    Folder { session: &'a str },
    /// Only this session's transcript (`<id>.jsonl` and `<id>\`): another conversation still
    /// works in the same folder.
    Session(&'a str),
}

/// Why nothing (more) was removed.
#[derive(Debug)]
pub enum ForgetError {
    /// The config folder is relative or the user's own Claude folder.
    NotEngineFolder,
    /// A path that would be removed is a link, or resolves outside `<config>\projects`.
    Outside(PathBuf),
    Io(PathBuf, std::io::Error),
}

impl std::fmt::Display for ForgetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ForgetError::NotEngineFolder => f.write_str("not the engine's own config folder"),
            ForgetError::Outside(p) => write!(f, "{} is outside the engine's folder", p.display()),
            ForgetError::Io(p, e) => write!(f, "{}: {e}", p.display()),
        }
    }
}

impl std::error::Error for ForgetError {}

/// A link or junction (any reparse point on Windows).
fn is_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

/// Removes `target` (a file or a folder with all it holds) if it exists, after checking it is
/// a plain entry right inside `inside` (the canonical folder it must be in) and not a link.
fn remove_in(inside: &Path, target: &Path, removed: &mut Vec<PathBuf>) -> Result<(), ForgetError> {
    let meta = match std::fs::symlink_metadata(target) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(ForgetError::Io(target.to_path_buf(), e)),
    };
    let parent = target.parent().map(real_path);
    if is_link(&meta) || parent.as_deref() != Some(inside) {
        return Err(ForgetError::Outside(target.to_path_buf()));
    }
    let r = if meta.is_dir() {
        std::fs::remove_dir_all(target)
    } else {
        std::fs::remove_file(target)
    };
    r.map_err(|e| ForgetError::Io(target.to_path_buf(), e))?;
    removed.push(target.to_path_buf());
    Ok(())
}

/// Forgets what the engine keeps of a conversation in folder `cwd`, in its config folder
/// `config_dir` (the `CLAUDE_CONFIG_DIR` the engine ran with). `parent` reads this process's
/// variables, to refuse the user's own Claude folders as `config_dir`.
///
/// What must hold: nothing outside `config_dir\projects` is removed. The config folder must be
/// absolute and not the user's own Claude folder; `projects` and every folder or file removed
/// must be a plain entry (no link or junction) whose real parent is `projects`' real path.
/// A long folder's key matched only by its prefix loses its session files, never the whole
/// folder (another long folder may share it). Returns what was removed; nothing there is no
/// error.
pub fn forget(
    config_dir: &Path,
    cwd: &Path,
    scope: Scope<'_>,
    parent: impl Fn(&str) -> Option<OsString>,
) -> Result<Vec<PathBuf>, ForgetError> {
    crate::env::check_config_dir(config_dir, &parent).map_err(|_| ForgetError::NotEngineFolder)?;
    let projects = config_dir.join("projects");
    let meta = match std::fs::symlink_metadata(&projects) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(ForgetError::Io(projects, e)),
    };
    if is_link(&meta) || !meta.is_dir() {
        return Err(ForgetError::Outside(projects));
    }
    let root = real_path(&projects);
    let given = cwd.to_string_lossy().into_owned();
    let real = real_path(cwd).to_string_lossy().into_owned();
    let mut found: Vec<(PathBuf, Match)> = Vec::new();
    let entries = std::fs::read_dir(&root).map_err(|e| ForgetError::Io(root.clone(), e))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let m = [holds(&name, &real), holds(&name, &given)]
            .into_iter()
            .min_by_key(|m| *m as u8)
            .unwrap_or(Match::No);
        if m != Match::No {
            found.push((root.join(&name), m));
        }
    }
    let mut removed = Vec::new();
    for (dir, m) in found {
        let session = match scope {
            Scope::Folder { .. } if m == Match::Exact => {
                remove_in(&root, &dir, &mut removed)?;
                continue;
            }
            Scope::Folder { session } | Scope::Session(session) => session,
        };
        // Only a session id names files: anything else (a path, "..") removes nothing.
        if !is_session_id(session) {
            continue;
        }
        let inside = real_path(&dir);
        if is_link(&std::fs::symlink_metadata(&dir).map_err(|e| ForgetError::Io(dir.clone(), e))?)
            || inside.parent() != Some(root.as_path())
        {
            return Err(ForgetError::Outside(dir));
        }
        remove_in(&inside, &dir.join(format!("{session}.jsonl")), &mut removed)?;
        remove_in(&inside, &dir.join(session), &mut removed)?;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_match_what_the_engine_wrote_in_a0() {
        // A0's own config folders (review\workbench\a0-run-20261207-1715\s1-config\projects).
        assert_eq!(
            project_key(
                r"C:\Users\fuchs\splitkeeb\review\workbench\a0-run-20261207-1715\s1-work\proj"
            ),
            "C--Users-fuchs-splitkeeb-review-workbench-a0-run-20261207-1715-s1-work-proj"
        );
        assert_eq!(project_key(r"C:\dev\fox den"), "C--dev-fox-den");
        // UTF-16 code units: é is one dash, an emoji two.
        assert_eq!(project_key("C:\\caf\u{e9}"), "C--caf-");
        assert_eq!(project_key("C:\\a\u{1F98A}"), "C--a--");
    }

    #[test]
    fn long_keys_are_cut_with_the_sdks_hash() {
        // Java's hashCode: "a" = 97; "ab" = 97*31 + 98 = 3105.
        assert_eq!(hash_code("a"), 97);
        assert_eq!(hash_code("ab"), 3105);
        assert_eq!(base36(3105), "2e9");
        let long = format!("C:\\{}", "x".repeat(250));
        let key = project_key(&long);
        assert_eq!(
            key.len(),
            MAX_KEY + 1 + base36(u64::from(hash_code(&long).unsigned_abs())).len()
        );
        assert!(key.starts_with("C--xxx"));
        assert_eq!(holds(&key, &long), Match::Exact);
        assert_eq!(
            holds(&format!("{}-zzz", &key[..MAX_KEY]), &long),
            Match::Prefix
        );
        assert_eq!(holds("C--other", &long), Match::No);
        assert_eq!(
            holds("c--dev-fox-den", r"C:\dev\fox den"),
            Match::Exact,
            "case"
        );
    }

    #[test]
    fn session_ids_are_uuids() {
        assert!(is_session_id("11e81f40-b87c-4e44-a0f0-26a6c530f91c"));
        for bad in [
            "",
            "..",
            "fake-1",
            "11e81f40-b87c-4e44-a0f0-26a6c530f91c\\..",
            "a/b",
        ] {
            assert!(!is_session_id(bad), "{bad}");
        }
    }

    fn scratch(name: &str) -> PathBuf {
        // Next to the test binary, inside the target folder.
        let exe = std::env::current_exe().unwrap();
        let d = exe
            .parent()
            .unwrap()
            .join("hideout-acp-forget")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        real_path(&d)
    }

    fn none(_: &str) -> Option<OsString> {
        None
    }

    const ID: &str = "11e81f40-b87c-4e44-a0f0-26a6c530f91c";
    const OTHER: &str = "22e81f40-b87c-4e44-a0f0-26a6c530f91c";

    #[test]
    fn a_folder_or_one_session_is_forgotten_and_nothing_else() {
        let d = scratch("scope");
        let (config, work) = (d.join("config"), d.join("work"));
        std::fs::create_dir_all(&work).unwrap();
        let key = project_key(&real_path(&work).to_string_lossy());
        let mine = config.join("projects").join(&key);
        let elsewhere = config.join("projects").join("C--elsewhere");
        for dir in [&mine, &elsewhere] {
            std::fs::create_dir_all(dir.join(ID)).unwrap();
            std::fs::create_dir_all(dir.join("memory")).unwrap();
            std::fs::write(dir.join(format!("{ID}.jsonl")), "{}").unwrap();
            std::fs::write(dir.join(format!("{OTHER}.jsonl")), "{}").unwrap();
        }
        let gone = forget(&config, &work, Scope::Session(ID), none).unwrap();
        assert_eq!(gone.len(), 2, "{gone:?}");
        assert!(!mine.join(format!("{ID}.jsonl")).exists() && !mine.join(ID).exists());
        assert!(mine.join(format!("{OTHER}.jsonl")).exists() && mine.join("memory").exists());
        let gone = forget(&config, &work, Scope::Folder { session: ID }, none).unwrap();
        assert_eq!(gone, vec![mine.clone()]);
        assert!(!mine.exists());
        assert!(
            elsewhere.join(format!("{ID}.jsonl")).exists(),
            "another folder's stays"
        );
        assert!(forget(&config, &work, Scope::Folder { session: ID }, none)
            .unwrap()
            .is_empty());
        // A gone folder is matched by its path as given.
        let gone_dir = d.join("gone");
        let key = project_key(&gone_dir.to_string_lossy());
        std::fs::create_dir_all(config.join("projects").join(&key)).unwrap();
        let gone = forget(
            &config,
            &gone_dir,
            Scope::Folder { session: "fake-1" },
            none,
        )
        .unwrap();
        assert_eq!(gone.len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_users_own_claude_folder_and_relative_folders_are_refused() {
        let d = scratch("refuse");
        let home = d.join("home");
        let theirs = home.join(".claude");
        std::fs::create_dir_all(theirs.join("projects").join("C--w")).unwrap();
        let parent = |n: &str| (n == "USERPROFILE").then(|| home.clone().into_os_string());
        assert!(matches!(
            forget(
                &theirs,
                Path::new(r"C:\w"),
                Scope::Folder { session: ID },
                parent
            ),
            Err(ForgetError::NotEngineFolder)
        ));
        assert!(theirs.join("projects").join("C--w").exists());
        assert!(matches!(
            forget(
                Path::new("config"),
                Path::new(r"C:\w"),
                Scope::Session(ID),
                none
            ),
            Err(ForgetError::NotEngineFolder)
        ));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(windows)]
    #[test]
    fn a_link_out_of_the_engines_folder_is_refused_and_its_target_kept() {
        let d = scratch("link");
        let (config, outside) = (d.join("config"), d.join("outside"));
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), "keep").unwrap();
        std::fs::create_dir_all(&config).unwrap();
        // `projects` itself a link to a folder elsewhere (needs the right to make links).
        if std::os::windows::fs::symlink_dir(&outside, config.join("projects")).is_err() {
            eprintln!("no link could be made here; skipped");
            let _ = std::fs::remove_dir_all(&d);
            return;
        }
        let key = project_key(r"C:\w");
        std::fs::create_dir_all(outside.join(&key)).unwrap();
        assert!(matches!(
            forget(
                &config,
                Path::new(r"C:\w"),
                Scope::Folder { session: ID },
                none
            ),
            Err(ForgetError::Outside(_))
        ));
        assert!(outside.join(&key).exists() && outside.join("keep.txt").exists());
        let _ = std::fs::remove_dir(config.join("projects"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
