//! (F6 S4) The move of the Workbench's old folder (`<hub>\workbench`) into the data root the
//! hub hands (`HIDEOUT_DATA_ROOT`), done before the store opens.
//!
//! The rules, in the order they are checked (plan `f6-data-root-plan.md` section 3):
//! - A `migrated.json` in the root is final: the root is used, the old folder is ignored.
//! - No data in the old folder: nothing to move, the root is used.
//! - Data in the root without a marker and without a `migrating.partial` sentinel: both
//!   folders hold data. Nothing is guessed or copied; the old folder keeps being used.
//! - A held `conversations.lock` (the old folder's or the root's): another Workbench is alive.
//!   The old folder is used this run; the move is tried again at the next start.
//! - A link (symlink, junction) anywhere in the old tree: it is not followed; the move is
//!   skipped and the old folder is used.
//! - Else the sentinel is written, the whole old tree is copied (one `name.tmp`, then a
//!   rename, per file; streamed, so memory is bounded), every copy is read back and compared
//!   by length and SHA-256, and only then `migrated.json` is written, last and atomically,
//!   and the sentinel removed. A torn copy (sentinel, no marker) is cleaned and redone; a
//!   mismatch or an I/O error removes the partial copy and keeps the old folder in use.
//! - The old folder is never deleted, moved or written to (a lock file that is missing is
//!   not made there either).

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The marker of a finished move. Written last.
pub const MARKER: &str = "migrated.json";
/// Present in the root from the first copied byte until the marker exists.
pub const PARTIAL: &str = "migrating.partial";
const LOCK: &str = "conversations.lock";
const INDEX: &str = "conversations.json";

/// Why the old folder keeps being used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Keep {
    /// Both folders hold data and there is no marker.
    BothHaveData,
    /// A Workbench holds the old folder's lock.
    OldLocked,
    /// A Workbench holds the root's lock.
    RootLocked,
    /// A link in the old tree (not followed).
    Link(PathBuf),
    /// A copy did not read back the same (the partial copy is removed).
    Mismatch(PathBuf),
    /// Any other I/O failure (the partial copy is removed).
    Failed(String),
}

/// What [`run`] decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing to move (no old data), or the marker was already there.
    Root,
    /// The old tree is now in the root, verified, marker written.
    Migrated { files: usize, bytes: u64 },
    /// Use the old folder this run.
    Old(Keep),
    /// Test seam only: the copy was stopped as if the process died.
    Killed,
}

impl Outcome {
    /// Whether the store opens on the root.
    pub fn uses_root(&self) -> bool {
        matches!(self, Outcome::Root | Outcome::Migrated { .. })
    }

    /// One log line, `None` when there is nothing to say.
    pub fn line(&self) -> Option<String> {
        Some(match self {
            Outcome::Root | Outcome::Killed => return None,
            Outcome::Migrated { files, bytes } => format!(
                "moved the old data folder into the data root ({files} files, {bytes} bytes; the old folder is kept)"
            ),
            Outcome::Old(k) => format!(
                "keeping the old data folder: {}",
                match k {
                    Keep::BothHaveData => "both folders hold data".to_string(),
                    Keep::OldLocked => "another Workbench holds the old folder".to_string(),
                    Keep::RootLocked => "another Workbench holds the data root".to_string(),
                    Keep::Link(p) => format!("a link in it ({}) is not followed", p.display()),
                    Keep::Mismatch(p) => format!("{} did not read back the same", p.display()),
                    Keep::Failed(e) => format!("the copy failed ({e})"),
                }
            ),
        })
    }
}

/// Test seams: called after each file is copied (index in copy order, the copy's path); `false`
/// stops the run as if the process died (nothing is cleaned up).
pub struct Seams<'a> {
    pub after_copy: &'a dyn Fn(usize, &Path) -> bool,
}

/// Moves `old` into `root` when the rules allow it, and says which folder to open.
pub fn run(root: &Path, old: &Path) -> Outcome {
    run_with(
        root,
        old,
        &Seams {
            after_copy: &|_, _| true,
        },
    )
}

/// [`run`] with test seams.
pub fn run_with(root: &Path, old: &Path, seams: &Seams) -> Outcome {
    let (lroot, lold) = (long(root), long(old));
    if lroot.join(MARKER).is_file() {
        return Outcome::Root;
    }
    if !has_data(&lold, &[LOCK]) {
        return Outcome::Root;
    }
    let torn = lroot.join(PARTIAL).exists();
    if !torn && has_data(&lroot, &[LOCK, MARKER, PARTIAL]) {
        return Outcome::Old(Keep::BothHaveData);
    }
    if fs::create_dir_all(&lroot).is_err() {
        return Outcome::Old(Keep::Failed("the data root can't be made".into()));
    }
    // The root's own lock: two Workbenches on the root never copy at once.
    let Some(_root_lock) = crate::store::lock(root) else {
        return Outcome::Old(Keep::RootLocked);
    };
    // The old folder's lock is taken only when its file exists (no Workbench ever ran without
    // making it), so that the old folder is not written to.
    let _old_lock = if lold.join(LOCK).exists() {
        match crate::store::lock(old) {
            Some(f) => Some(f),
            None => return Outcome::Old(Keep::OldLocked),
        }
    } else {
        None
    };
    let tree = match walk(&lold) {
        Ok(t) => t,
        Err(Walk::Link(p)) => return Outcome::Old(Keep::Link(p)),
        Err(Walk::Io(e)) => return Outcome::Old(Keep::Failed(e.to_string())),
    };
    if torn {
        if let Err(e) = clean(&lroot) {
            return Outcome::Old(Keep::Failed(e.to_string()));
        }
    }
    match copy_all(&lroot, &lold, old, &tree, seams) {
        Ok(Done::Finished { files, bytes }) => Outcome::Migrated { files, bytes },
        Ok(Done::Killed) => Outcome::Killed,
        Err(why) => {
            let _ = clean(&lroot);
            Outcome::Old(why)
        }
    }
}

enum Done {
    Finished { files: usize, bytes: u64 },
    Killed,
}

struct Tree {
    dirs: Vec<PathBuf>,
    /// Relative paths, the index last.
    files: Vec<PathBuf>,
}

enum Walk {
    Link(PathBuf),
    Io(io::Error),
}

fn walk(base: &Path) -> Result<Tree, Walk> {
    if is_link(base) {
        return Err(Walk::Link(base.to_path_buf()));
    }
    let mut tree = Tree {
        dirs: Vec::new(),
        files: Vec::new(),
    };
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        for e in fs::read_dir(base.join(&rel)).map_err(Walk::Io)? {
            let e = e.map_err(Walk::Io)?;
            let r = rel.join(e.file_name());
            let m = fs::symlink_metadata(e.path()).map_err(Walk::Io)?;
            if is_link_meta(&m) {
                return Err(Walk::Link(r));
            }
            if m.is_dir() {
                tree.dirs.push(r.clone());
                stack.push(r);
            } else if r == Path::new(LOCK) {
                // The lock is a held handle, not data.
            } else {
                tree.files.push(r);
            }
        }
    }
    tree.dirs.sort();
    tree.files.sort();
    if let Some(i) = tree.files.iter().position(|f| f == Path::new(INDEX)) {
        let idx = tree.files.remove(i);
        tree.files.push(idx);
    }
    Ok(tree)
}

fn copy_all(
    root: &Path,
    old: &Path,
    old_shown: &Path,
    tree: &Tree,
    seams: &Seams,
) -> Result<Done, Keep> {
    let fail = |e: io::Error| Keep::Failed(e.to_string());
    // The sentinel first: from here on a folder with data and no marker is a torn copy of ours.
    fs::write(root.join(PARTIAL), b"copy in progress\n").map_err(fail)?;
    for d in &tree.dirs {
        fs::create_dir_all(root.join(d)).map_err(fail)?;
    }
    let mut sums = Vec::with_capacity(tree.files.len());
    let mut bytes = 0u64;
    for (i, rel) in tree.files.iter().enumerate() {
        let to = root.join(rel);
        let (len, hash) = copy_file(&old.join(rel), &to).map_err(fail)?;
        bytes += len;
        sums.push((rel.clone(), len, hash));
        if !(seams.after_copy)(i, &to) {
            return Ok(Done::Killed);
        }
    }
    // Read every copy back (a fresh read, not the bytes still in memory).
    let mut tree_hash = Sha256::new();
    for (rel, len, hash) in &sums {
        let to = root.join(rel);
        let (l2, h2) = hash_file(&to).map_err(fail)?;
        if (l2, h2) != (*len, *hash) {
            return Err(Keep::Mismatch(rel.clone()));
        }
        tree_hash.update(
            format!(
                "{}\0{}\0{}\n",
                rel.to_string_lossy().replace('\\', "/"),
                len,
                hex(*hash)
            )
            .as_bytes(),
        );
    }
    let marker = serde_json::json!({
        "from": old_shown.to_string_lossy(),
        "at": crate::store::now_ms(),
        "files": sums.len(),
        "bytes": bytes,
        "tree_sha256": hex(tree_hash.finalize().into()),
    });
    let text = serde_json::to_vec_pretty(&marker).map_err(|e| Keep::Failed(e.to_string()))?;
    // Last: with the marker the root is final.
    hideout_acl::write_replace(&root.join(MARKER), &text).map_err(fail)?;
    // A stale sentinel after a crash here is harmless: the marker is checked first.
    let _ = fs::remove_file(root.join(PARTIAL));
    Ok(Done::Finished {
        files: sums.len(),
        bytes,
    })
}

/// Copies `from` to `to` through `to.tmp` and a rename, streaming; returns length and SHA-256.
fn copy_file(from: &Path, to: &Path) -> io::Result<(u64, [u8; 32])> {
    let mut tmp = to.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut src = File::open(from)?;
    let mut dst = File::create(&tmp)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut len = 0u64;
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        dst.write_all(&buf[..n])?;
        len += n as u64;
    }
    dst.sync_all()?;
    drop(dst);
    fs::rename(&tmp, to)?;
    Ok((len, h.finalize().into()))
}

fn hash_file(p: &Path) -> io::Result<(u64, [u8; 32])> {
    let mut f = File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut len = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok((len, h.finalize().into()));
        }
        h.update(&buf[..n]);
        len += n as u64;
    }
}

fn hex(b: [u8; 32]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Removes everything in `root` but the lock file.
fn clean(root: &Path) -> io::Result<()> {
    for e in fs::read_dir(root)? {
        let e = e?;
        if e.file_name() == LOCK {
            continue;
        }
        if e.file_type()?.is_dir() {
            fs::remove_dir_all(e.path())?;
        } else {
            fs::remove_file(e.path())?;
        }
    }
    Ok(())
}

/// Whether `dir` holds any file (or link) but the top-level `ignore`d names.
fn has_data(dir: &Path, ignore: &[&str]) -> bool {
    let mut stack = vec![(dir.to_path_buf(), true)];
    while let Some((d, top)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let name = e.file_name();
            if top && ignore.iter().any(|i| name == *i) {
                continue;
            }
            match fs::symlink_metadata(e.path()) {
                Ok(m) if m.is_dir() && !is_link_meta(&m) => stack.push((e.path(), false)),
                _ => return true,
            }
        }
    }
    false
}

fn is_link(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| is_link_meta(&m))
}

fn is_link_meta(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.file_type().is_symlink()
    }
}

/// `p` as a verbatim (`\\?\`) path on Windows, so a tree deeper than 260 characters is copied.
fn long(p: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if p.is_absolute() && !s.starts_with(r"\\") && !s.contains('/') {
            return PathBuf::from(format!(r"\\?\{s}"));
        }
    }
    p.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{lock, tests::scratch};

    fn put(dir: &Path, rel: &str, body: &[u8]) {
        let p = dir.join(rel);
        fs::create_dir_all(long(p.parent().unwrap())).unwrap();
        fs::write(long(&p), body).unwrap();
    }

    fn setup(name: &str) -> (PathBuf, PathBuf) {
        let base = scratch(name);
        let old = base.join("workbench");
        let root = base.join("app-data").join("hideout.workbench");
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&root).unwrap();
        put(&old, INDEX, br#"{"version":1,"conversations":[]}"#);
        put(&old, "transcripts/a.jsonl", b"{\"x\":1}\n");
        put(&old, "engine/e/cfg.json", b"{}");
        (root, old)
    }

    /// Every file under `d` with its bytes, lock excluded, for byte-identical checks.
    fn snapshot(d: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        if let Ok(t) = walk(&long(d)) {
            for f in t.files {
                out.push((f.clone(), fs::read(long(d).join(&f)).unwrap()));
            }
        }
        out
    }

    #[test]
    fn clean_migrate_copies_verifies_and_writes_the_marker_last() {
        let (root, old) = setup("mig-clean");
        let before = snapshot(&old);
        let seen = std::cell::RefCell::new(Vec::new());
        let o = run_with(
            &root,
            &old,
            &Seams {
                after_copy: &|i, p| {
                    // Until the last file is copied there is no marker, and the index is last.
                    assert!(!root.join(MARKER).exists());
                    assert!(root.join(PARTIAL).exists());
                    seen.borrow_mut()
                        .push((i, p.file_name().unwrap().to_owned()));
                    true
                },
            },
        );
        assert_eq!(
            o,
            Outcome::Migrated {
                files: 3,
                bytes: before.iter().map(|b| b.1.len() as u64).sum()
            }
        );
        assert_eq!(seen.borrow().last().unwrap().1, INDEX);
        let m: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join(MARKER)).unwrap()).unwrap();
        assert_eq!(m["files"], 3);
        assert_eq!(m["tree_sha256"].as_str().unwrap().len(), 64);
        assert!(m["from"].as_str().unwrap().ends_with("workbench"));
        assert!(!root.join(PARTIAL).exists());
        assert_eq!(snapshot(&root).len(), 4); // three files and the marker
        assert_eq!(
            fs::read(root.join(INDEX)).unwrap(),
            before.last().unwrap().1
        );
        // The old folder is byte-identical and still there.
        assert_eq!(snapshot(&old), before);
        assert!(!old.join(LOCK).exists());
        assert!(!root.join("transcripts").join("a.jsonl.tmp").exists());
        // The store opens on the root and sees the index.
        assert!(o.uses_root());
        let _ = fs::remove_dir_all(root.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_marker_in_the_root_means_no_second_copy() {
        let (root, old) = setup("mig-marker");
        assert!(run(&root, &old).uses_root());
        put(&old, "transcripts/new.jsonl", b"later");
        fs::write(old.join(INDEX), b"changed").unwrap();
        assert_eq!(run(&root, &old), Outcome::Root);
        assert!(!root.join("transcripts/new.jsonl").exists());
        assert_ne!(fs::read(root.join(INDEX)).unwrap(), b"changed");
        let _ = fs::remove_dir_all(root.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_torn_copy_is_cleaned_and_redone() {
        let (root, old) = setup("mig-torn");
        let o = run_with(
            &root,
            &old,
            &Seams {
                after_copy: &|i, _| i < 1,
            },
        );
        assert_eq!(o, Outcome::Killed);
        assert!(!root.join(MARKER).exists());
        assert!(root.join(PARTIAL).exists());
        // A stray file from the dead run is gone after the redo.
        put(&root, "stray.bin", b"x");
        let o = run(&root, &old);
        assert!(matches!(o, Outcome::Migrated { files: 3, .. }), "{o:?}");
        assert!(!root.join("stray.bin").exists());
        assert!(root.join(MARKER).exists());
        assert!(!root.join(PARTIAL).exists());
        let _ = fs::remove_dir_all(root.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_held_old_lock_means_no_copy() {
        let (root, old) = setup("mig-lock");
        let held = lock(&old).unwrap();
        assert_eq!(run(&root, &old), Outcome::Old(Keep::OldLocked));
        assert!(!has_data(&root, &[LOCK]));
        drop(held);
        assert!(run(&root, &old).uses_root());
        let _ = fs::remove_dir_all(root.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_held_root_lock_means_no_copy() {
        let (root, old) = setup("mig-rootlock");
        let held = lock(&root).unwrap();
        assert_eq!(run(&root, &old), Outcome::Old(Keep::RootLocked));
        drop(held);
        let _ = fs::remove_dir_all(root.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn both_folders_with_data_keep_the_old_one() {
        let (root, old) = setup("mig-both");
        put(&root, INDEX, b"{\"version\":1,\"conversations\":[]}");
        let before = snapshot(&root);
        assert_eq!(run(&root, &old), Outcome::Old(Keep::BothHaveData));
        assert_eq!(snapshot(&root), before);
        assert!(!root.join(MARKER).exists());
        let _ = fs::remove_dir_all(root.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_hash_mismatch_rolls_back_and_keeps_the_old_folder() {
        let (root, old) = setup("mig-hash");
        let before = snapshot(&old);
        let o = run_with(
            &root,
            &old,
            &Seams {
                after_copy: &|i, p| {
                    if i == 1 {
                        fs::write(p, b"flipped").unwrap();
                    }
                    true
                },
            },
        );
        assert!(matches!(o, Outcome::Old(Keep::Mismatch(_))), "{o:?}");
        assert!(!o.uses_root());
        assert!(!root.join(MARKER).exists());
        assert!(!has_data(&root, &[LOCK]));
        assert_eq!(snapshot(&old), before);
        // The next start tries again and succeeds.
        assert!(matches!(run(&root, &old), Outcome::Migrated { .. }));
        let _ = fs::remove_dir_all(root.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_link_in_the_old_tree_is_not_followed() {
        let (root, old) = setup("mig-link");
        let target = scratch("mig-link-target");
        put(&target, "secret.txt", b"outside");
        let link = old.join("transcripts").join("l");
        if !make_dir_link(&target, &link) {
            eprintln!("no link could be made here; skipped");
            return;
        }
        let o = run(&root, &old);
        assert!(matches!(o, Outcome::Old(Keep::Link(_))), "{o:?}");
        assert!(!has_data(&root, &[LOCK]));
        assert!(target.join("secret.txt").exists());
        let _ = fs::remove_dir(&link);
        let _ = fs::remove_dir_all(root.parent().unwrap().parent().unwrap());
        let _ = fs::remove_dir_all(&target);
    }

    #[cfg(windows)]
    fn make_dir_link(target: &Path, link: &Path) -> bool {
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .is_ok_and(|o| o.status.success())
    }
    #[cfg(not(windows))]
    fn make_dir_link(target: &Path, link: &Path) -> bool {
        std::os::unix::fs::symlink(target, link).is_ok()
    }

    #[test]
    fn no_old_data_means_the_root_is_used_as_is() {
        let base = scratch("mig-none");
        let root = base.join("root");
        let old = base.join("workbench");
        assert_eq!(run(&root, &old), Outcome::Root);
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join(LOCK), b"").unwrap();
        assert_eq!(run(&root, &old), Outcome::Root);
        assert!(!root.join(MARKER).exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn a_tree_deeper_than_260_characters_is_copied() {
        let (root, old) = setup("mig-long");
        let deep = format!("{}/f.txt", vec!["d".repeat(40); 8].join("/"));
        put(&old, &deep, b"deep");
        let o = run(&root, &old);
        assert!(matches!(o, Outcome::Migrated { files: 4, .. }), "{o:?}");
        assert_eq!(fs::read(long(&root.join(&deep))).unwrap(), b"deep");
        let _ = fs::remove_dir_all(long(root.parent().unwrap().parent().unwrap()));
    }

    #[test]
    fn log_lines_exist_for_every_skip() {
        assert!(Outcome::Root.line().is_none());
        for k in [
            Keep::BothHaveData,
            Keep::OldLocked,
            Keep::RootLocked,
            Keep::Link("l".into()),
            Keep::Mismatch("m".into()),
            Keep::Failed("e".into()),
        ] {
            assert!(Outcome::Old(k)
                .line()
                .unwrap()
                .starts_with("keeping the old data folder"));
        }
    }
}
