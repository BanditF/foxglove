//! What a finished job made, taken out of ComfyUI's output folder (plan G4d, `g4-plan.md` 2.8).
//! Nothing ComfyUI says about a file is trusted:
//!
//! - [`found`] reads the names out of `/history/<id>`: any `{filename, subfolder, type}` object
//!   under any `outputs.<node>.<key>` list, at most [`MAX_FILES`], strings cut at [`NAME_MAX`].
//! - [`take`] moves a file only when its `type` is `output`, its `subfolder` is exactly
//!   [`OUT_SUB`], its name is a plain name (the download core's rule, so no separator, no `..`, no
//!   device name) that starts with the job's own id, its extension is one a job may make, and what
//!   is on disk is a regular file that is not a link, in a folder that is not one, whose real path is
//!   under the real output folder.
//! - The new name is ours: the caller's stem (a plain name) and the file's kind, never ComfyUI's
//!   name; a name already taken is never replaced. The result must pass the page's own checks
//!   ([`crate::pictures::check_in`]) in the outputs folder or it is removed again.
//! - [`sweep`] removes whatever the job left in the sub-folder (any file of the job's own prefix),
//!   best effort, so nothing waits in `work\output` for anyone to ask `/view` for it.
//!
//! The move is a rename; across volumes it is a copy and then a delete.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::template::OUT_SUB;
use crate::download::disk::is_reparse;
use crate::download::request::{file_name_ok, plain_name};
use crate::generate::files::RESULTS;
use crate::pictures;

/// The most files one job may hand over.
pub const MAX_FILES: usize = 32;
/// The longest file or folder name read.
pub const NAME_MAX: usize = 200;
/// The longest stem of a new name.
pub const STEM_MAX: usize = 60;

/// One file ComfyUI reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub filename: String,
    pub subfolder: String,
    pub kind: String,
}

/// Why a file was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// A name, folder or kind ComfyUI gave that is not ours to follow.
    Name,
    /// Not on disk as a plain file in the output folder.
    Path,
    /// Of a kind a job does not make.
    Extension,
    /// The outputs folder is not usable, or the file could not be moved.
    Dest,
}

/// Every output in a history entry, in the order the server lists them.
pub fn found(entry: &Value) -> Vec<Found> {
    let mut out = Vec::new();
    let Some(outputs) = entry.get("outputs").and_then(Value::as_object) else {
        return out;
    };
    // The nodes in id order, so the order of files does not depend on the server's key order.
    let mut keys: Vec<&String> = outputs.keys().collect();
    keys.sort();
    for k in keys {
        let Some(node) = outputs[k].as_object() else {
            continue;
        };
        let mut lists: Vec<&String> = node.keys().collect();
        lists.sort();
        for l in lists {
            let Some(items) = node[l].as_array() else {
                continue;
            };
            for it in items {
                let get = |k: &str| {
                    it.get(k)
                        .and_then(Value::as_str)
                        .filter(|s| s.len() <= NAME_MAX)
                        .map(str::to_string)
                };
                if let (Some(filename), Some(kind)) = (get("filename"), get("type")) {
                    if out.len() == MAX_FILES {
                        return out;
                    }
                    out.push(Found {
                        filename,
                        subfolder: get("subfolder").unwrap_or_default(),
                        kind,
                    });
                }
            }
        }
    }
    out
}

fn extension(name: &str) -> Option<String> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    RESULTS.contains(&ext.as_str()).then_some(ext)
}

/// The path of `f` under `output`, if it is one of this job's own files by name alone.
fn source(output: &Path, job: &str, f: &Found) -> Result<(PathBuf, String), Refused> {
    if f.kind != "output" || f.subfolder != OUT_SUB {
        return Err(Refused::Name);
    }
    if !file_name_ok(&f.filename, NAME_MAX) || !f.filename.starts_with(job) {
        return Err(Refused::Name);
    }
    let ext = extension(&f.filename).ok_or(Refused::Extension)?;
    Ok((output.join(OUT_SUB).join(&f.filename), ext))
}

/// Whether `p` is a regular file, not a link, whose folder chain up to `output` has no link and
/// whose real path is under the real `output`.
fn plain_file(output: &Path, p: &Path) -> bool {
    let Ok(m) = fs::symlink_metadata(p) else {
        return false;
    };
    if !m.is_file() || is_reparse(&m) {
        return false;
    }
    let mut d = p.parent();
    while let Some(dir) = d {
        if dir == output {
            break;
        }
        if !dir.starts_with(output) {
            return false;
        }
        match fs::symlink_metadata(dir) {
            Ok(m) if m.is_dir() && !is_reparse(&m) => {}
            _ => return false,
        }
        d = dir.parent();
    }
    match (fs::canonicalize(p), fs::canonicalize(output)) {
        (Ok(real), Ok(root)) => real.starts_with(root),
        _ => false,
    }
}

/// Moves `f` from `output` into `dest` as `<stem>.<ext>` (or `<stem>-<n>.<ext>` when taken) and
/// gives the new name.
pub fn take(
    output: &Path,
    job: &str,
    f: &Found,
    dest: &Path,
    stem: &str,
) -> Result<String, Refused> {
    if !plain_name(stem, STEM_MAX) || stem.contains('.') {
        return Err(Refused::Dest);
    }
    let (from, ext) = source(output, job, f)?;
    if !plain_file(output, &from) {
        return Err(Refused::Path);
    }
    pictures::check_folder(dest, true).map_err(|_| Refused::Dest)?;
    // Reserve a name that is free: create_new never opens an existing file.
    let mut n = 0u32;
    let (name, to) = loop {
        let name = if n == 0 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}-{n}.{ext}")
        };
        let to = dest.join(&name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&to)
        {
            Ok(_) => break (name, to),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            Err(_) => return Err(Refused::Dest),
        }
    };
    let moved = fs::rename(&from, &to).or_else(|e| {
        // Only another volume (17 on Windows, 18 elsewhere) is copied; the good copy is kept even
        // when the original can't be removed (the sweep takes it later). Any other error fails.
        if matches!(e.raw_os_error(), Some(17 | 18)) {
            fs::copy(&from, &to).map(|_| {
                let _ = fs::remove_file(&from);
            })
        } else {
            Err(e)
        }
    });
    if moved.is_err() {
        let _ = fs::remove_file(&to);
        return Err(Refused::Dest);
    }
    if pictures::check_in(&to, dest, &RESULTS).is_err() {
        let _ = fs::remove_file(&to);
        return Err(Refused::Dest);
    }
    Ok(name)
}

/// Removes the job's own files left in the output sub-folder. Only plain files whose name starts
/// with the job's id; never a folder, never a link.
pub fn sweep(output: &Path, job: &str) {
    let dir = output.join(OUT_SUB);
    let Ok(rd) = fs::read_dir(&dir) else {
        return;
    };
    for e in rd.flatten().take(10_000) {
        let name = e.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with(job) || !file_name_ok(name, NAME_MAX) {
            continue;
        }
        let p = dir.join(name);
        if plain_file(output, &p) {
            let _ = fs::remove_file(&p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_any_list_under_any_node_in_a_fixed_order() {
        let h = json!({"outputs": {
            "9": {"images": [{"filename": "b.png", "subfolder": "hw", "type": "output"}]},
            "10": {"gifs": [{"filename": "a.mp4", "subfolder": "hw", "type": "output"}],
                   "text": ["not a file"], "n": 3}
        }});
        let f = found(&h);
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].filename, "a.mp4", "node 10 sorts before 9 as text");
    }

    #[test]
    fn a_long_name_or_too_many_files_are_cut() {
        let long = "x".repeat(NAME_MAX + 1);
        let one = json!({"filename": long, "type": "output"});
        assert!(found(&json!({"outputs": {"1": {"images": [one]}}})).is_empty());
        let many: Vec<Value> = (0..100)
            .map(|i| json!({"filename": format!("{i}.png"), "type": "output"}))
            .collect();
        assert_eq!(
            found(&json!({"outputs": {"1": {"images": many}}})).len(),
            MAX_FILES
        );
    }
}
