//! The files beside the app and the install record (G4f): `Write-Beside`, `Write-Record`,
//! `Assert-NoLinks` and the swap of the script, in Rust.
//!
//! What must hold:
//! - Everything is written under the install folder only (the pin's `root`), through names built
//!   here; nothing from the archive or from uv names a path.
//! - **No link is ever followed** by a walk or a delete: [`assert_no_links`] refuses a folder that
//!   is, or holds, a link or junction before anything is removed; the record's walk skips a link.
//! - The record is the one `install::check` reads (`version` 1: the files, their size, modified
//!   time and SHA-256, the interpreter the environment was made from, the tool's version); it is
//!   written beside its final name and moved over it, and at most [`MAX_FILES`] files are listed.
//! - The swap never replaces a folder that is there: the new app folder is moved to a name that must
//!   be free.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::download::disk::is_reparse;
use crate::route_comfy::install::{hex, is_runtime_path, Fs, RealFs, MAX_FILES, RECORD};
use crate::route_comfy::pin::Pin;

/// What is wrong with a folder the install would use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Odd {
    /// A link or junction at or under a folder that would be deleted or walked.
    Link,
    /// A name is taken that must be free.
    Taken,
    /// The disk refused.
    Disk(io::ErrorKind),
    /// More files than a record holds, or a file the record can't describe.
    Record,
    /// `pyvenv.cfg` names no interpreter.
    NoInterpreter,
}

impl From<io::Error> for Odd {
    fn from(e: io::Error) -> Odd {
        Odd::Disk(e.kind())
    }
}

/// Refuses (`Odd::Link`) when `top` is a link or junction, or holds one anywhere, never entering
/// one. A folder that is not there is fine. `skip` names folders not entered (the maker's own).
pub fn assert_no_links(top: &Path, skip: &[String]) -> Result<(), Odd> {
    match fs::symlink_metadata(top) {
        Ok(m) if is_reparse(&m) => return Err(Odd::Link),
        Ok(m) if !m.is_dir() => return Ok(()),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    let mut stack = vec![top.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d)? {
            let e = e?;
            let m = fs::symlink_metadata(e.path())?;
            if is_reparse(&m) {
                return Err(Odd::Link);
            }
            if m.is_dir() {
                let name = e.file_name().to_string_lossy().into_owned();
                if !skip.iter().any(|s| s.eq_ignore_ascii_case(&name)) {
                    stack.push(e.path());
                }
            }
        }
    }
    Ok(())
}

/// Deletes a tree this install made, after [`assert_no_links`].
pub fn remove_tree(p: &Path) -> Result<(), Odd> {
    if fs::symlink_metadata(p).is_err() {
        return Ok(());
    }
    assert_no_links(p, &[])?;
    fs::remove_dir_all(p)?;
    Ok(())
}

/// Moves `from` to `to`, which must not exist.
pub fn move_new(from: &Path, to: &Path) -> Result<(), Odd> {
    if fs::symlink_metadata(to).is_ok() {
        return Err(Odd::Taken);
    }
    fs::rename(from, to)?;
    Ok(())
}

/// `bytes` to `to` through the temp file `tmp`: flushed, then one move.
fn replace_from(tmp: &Path, bytes: &[u8], to: &Path) -> io::Result<()> {
    hideout_acl::write_temp_then(
        tmp,
        |f| io::Write::write_all(f, bytes),
        |tmp| crate::store::replace_file(tmp, to),
    )
}

/// The SHA-256 of a file and its length, read through one open handle.
pub fn sha256_of(path: &Path) -> io::Result<(String, u64)> {
    let mut f = fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut n = 0u64;
    loop {
        let k = f.read(&mut buf)?;
        if k == 0 {
            break;
        }
        h.update(&buf[..k]);
        n += k as u64;
    }
    Ok((hex(&h.finalize()), n))
}

/// The folders ComfyUI writes while it runs, under the root's `work` folder, and the settings file
/// that points it at the shared model folder.
pub fn write_beside(pin: &Pin) -> Result<(), Odd> {
    let dir = pin.dir();
    let work = pin.root.join("work");
    for n in ["input", "output", "temp", "user", "custom_nodes"] {
        fs::create_dir_all(work.join(n))?;
    }
    let base = pin.image_models.to_string_lossy().replace('\\', "/");
    let mut yaml = format!(
        "# Written by Hideout's setup of the picture and video maker: it reads models from the shared model folder.\nhideout:\n    base_path: {base}\n"
    );
    for f in &pin.model_folders {
        yaml.push_str(&format!("    {f}: {f}\n"));
    }
    let tmp = dir.join("extra_model_paths.yaml.tmp");
    replace_from(&tmp, yaml.as_bytes(), &dir.join("extra_model_paths.yaml"))?;
    Ok(())
}

/// Every file under `dir` that is not in a folder the maker writes while it runs, as `/` paths,
/// never entering a link.
fn walk(dir: &Path, pin: &Pin) -> Result<Vec<String>, Odd> {
    let mut out = Vec::new();
    let mut stack: Vec<(PathBuf, String)> = vec![(dir.to_path_buf(), String::new())];
    while let Some((d, rel)) = stack.pop() {
        for e in fs::read_dir(&d)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            let m = fs::symlink_metadata(e.path())?;
            if is_reparse(&m) {
                continue;
            }
            let r = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            if m.is_dir() {
                if !pin
                    .runtime_dirs
                    .iter()
                    .any(|x| x.eq_ignore_ascii_case(&name))
                {
                    stack.push((e.path(), r));
                }
            } else if m.is_file() {
                if r == RECORD
                    || r.starts_with("install.json.")
                    || is_runtime_path(&r, &pin.runtime_dirs)
                {
                    continue;
                }
                out.push(r);
                if out.len() > MAX_FILES {
                    return Err(Odd::Record);
                }
            }
        }
    }
    Ok(out)
}

/// `home = <folder>` of a `pyvenv.cfg`, and its version line.
pub fn pyvenv(text: &str) -> Option<(String, String)> {
    let mut home = None;
    let mut version = "unknown".to_string();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "home" => home = Some(v.trim().to_string()),
                "version" | "version_info" => {
                    version = v.split_whitespace().next().unwrap_or("unknown").to_string()
                }
                _ => {}
            }
        }
    }
    home.filter(|h| !h.is_empty() && !h.contains(['\0', '\n']))
        .map(|h| (h, version))
}

/// Writes `install.json` for the pin's folder: the file the start check reads. `uv_version` is
/// the tool's version text (`0.12.15`); `installed` the time as text.
pub fn write_record(
    pin: &Pin,
    uv_version: &str,
    installed: &str,
    judged: Option<&Path>,
) -> Result<(), Odd> {
    let dir = pin.dir();
    let mut rels = walk(&dir, pin)?;
    for s in &pin.start_files {
        if !rels.contains(s) {
            rels.push(s.clone());
        }
    }
    rels.sort();
    rels.dedup();
    let fs_real = RealFs;
    let mut files = Map::new();
    for rel in &rels {
        let path = rel.split('/').fold(dir.clone(), |p, part| p.join(part));
        let st = fs_real.stat(&path).ok_or(Odd::Record)?;
        let (sha, n) = sha256_of(&path)?;
        if n != st.size {
            // Changed while it was read: the record would not describe it.
            return Err(Odd::Record);
        }
        files.insert(
            rel.clone(),
            json!({"size": st.size, "mtime": st.mtime_ms, "sha256": sha}),
        );
    }
    let cfg = fs::read_to_string(dir.join("app").join(".venv").join("pyvenv.cfg"))?;
    let (home, pyver) = pyvenv(&cfg).ok_or(Odd::NoInterpreter)?;
    // The environment's `home` must be the folder of the interpreter this run judged.
    let same = judged.and_then(Path::parent).is_some_and(|j| {
        j.to_string_lossy()
            .trim_end_matches('\\')
            .eq_ignore_ascii_case(home.trim_end_matches('\\'))
    });
    if !same {
        return Err(Odd::NoInterpreter);
    }
    let base = Path::new(&home).join("python.exe");
    let base_size = fs_real.stat(&base).ok_or(Odd::NoInterpreter)?.size;
    let (base_sha, _) = sha256_of(&base)?;
    // `python312.dll` for 3.12.x, beside the interpreter: its bytes are recorded too.
    let mut ver = pyver.split('.');
    let dll_name = match (ver.next(), ver.next()) {
        (Some(a), Some(b))
            if a.bytes().all(|c| c.is_ascii_digit()) && b.bytes().all(|c| c.is_ascii_digit()) =>
        {
            format!("python{a}{b}.dll")
        }
        _ => return Err(Odd::NoInterpreter),
    };
    let dll_path = Path::new(&home).join(&dll_name);
    let dll_size = fs_real.stat(&dll_path).ok_or(Odd::NoInterpreter)?.size;
    let (dll_sha, _) = sha256_of(&dll_path)?;
    let record: Value = json!({
        "version": 1, "commit": pin.commit, "folder": pin.folder, "installed": installed, "uv": uv_version,
        "python": {"path": base.to_string_lossy(), "size": base_size, "version": pyver, "sha256": base_sha,
                   "dll": {"name": dll_name, "size": dll_size, "sha256": dll_sha}},
        "files": Value::Object(files),
    });
    let tmp = dir.join(format!("{RECORD}.tmp"));
    let bytes = serde_json::to_vec_pretty(&record).map_err(|_| Odd::Record)?;
    replace_from(&tmp, &bytes, &dir.join(RECORD))?;
    Ok(())
}
