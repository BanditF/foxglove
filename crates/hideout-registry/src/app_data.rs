// SPDX-License-Identifier: MIT
//! A module's data root (contract §2.3, §7.5, v1.48): `<hub folder>\app-data\<module id>\`, per
//! module id and not per version, made by the hub for the current user only and handed to the
//! module in `HIDEOUT_DATA_ROOT`. The hub never writes in it. Remove keeps it unless the choice
//! to delete it was made ([`Registry::remove_app_data`]), and then deletes that one id's folder.

use std::io;
use std::path::{Component, Path, PathBuf};

use crate::{is_link, plain_id, remove_tree, Failure, Registry};

/// `<home>\app-data`, the parent of every module's data root.
pub const APP_DATA_DIR: &str = "app-data";
/// The same for a lab module: `<home>\lab-app-data`, so a lab run never reaches the real one.
pub const LAB_APP_DATA_DIR: &str = "lab-app-data";

impl Registry {
    /// The data root of `id`, or `None` when `id` can't name exactly one folder (not an id of
    /// §4.3, or one that Windows would read as a path piece, a device name or a changed name).
    /// Nothing is made or read.
    pub fn app_data_dir(&self, id: &str) -> Option<PathBuf> {
        if !hideout_contract::module::id_grammar_ok(id) || !plain_id(id) {
            return None;
        }
        let parent = if self.is_lab(id) {
            self.home.join(LAB_APP_DATA_DIR)
        } else {
            self.home.join(APP_DATA_DIR)
        };
        Some(parent.join(id))
    }

    /// [`Registry::app_data_dir`], made if it is missing with a current-user-only ACL (the one
    /// the hub's other folders get), and checked as a path to hand a module: absolute, a plain
    /// path on a drive (no `..`, no short 8.3 name, no network prefix), and not a link. AppData
    /// is allowed: the hub's own folder is under it on purpose.
    pub fn ensure_app_data_dir(&self, id: &str) -> io::Result<PathBuf> {
        let bad = |m: String| io::Error::new(io::ErrorKind::InvalidInput, m);
        let dir = self
            .app_data_dir(id)
            .ok_or_else(|| bad(format!("{id:?} can't name a data folder")))?;
        check_root(&dir).map_err(bad)?;
        let parent = dir.parent().expect("a data root has a parent");
        for p in [parent, dir.as_path()] {
            // Any reparse point is refused, a dangling one too (`is_link` looks at the entry
            // itself, not its target).
            if is_link(p) {
                return Err(bad(format!("{} is a link", p.display())));
            }
            hideout_acl::create_private_dir_all(p)?;
            // A folder that was there before keeps whatever ACL it had: fix it. Checked as a
            // plain folder again right before, so the ACL is not set through a link put there
            // since the check above.
            if is_link(p) || !p.is_dir() {
                return Err(bad(format!("{} is not a plain folder", p.display())));
            }
            hideout_acl::ensure_private_dir(p)?;
        }
        Ok(dir)
    }

    /// Deletes the data root of `id` and nothing else: that one folder, never `app-data` itself
    /// or another id's, and no link inside it is followed. Only for a caller that holds the
    /// user's choice to delete (`[lifecycle] data`, contract §7.4); [`Registry::remove`] never
    /// calls it, so a Remove that was not told to delete leaves the folder. Refused while `id`
    /// runs, and when `app-data` itself is a link. An id that can't name a folder is an error.
    /// `Ok(false)`: there was no folder.
    pub fn remove_app_data(&self, id: &str) -> Result<bool, Failure> {
        if self.running.contains_key(id) {
            return Err(Failure::Running(id.into()));
        }
        let Some(dir) = self.app_data_dir(id) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{id:?} can't name a data folder"),
            )
            .into());
        };
        let parent = dir.parent().expect("a data root has a parent");
        if is_link(parent) {
            return Err(io::Error::other(format!(
                "{} is a link; nothing is deleted through it",
                parent.display()
            ))
            .into());
        }
        match std::fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
            Ok(_) => {}
        }
        if is_link(&dir) {
            // The link goes; where it points stays.
            crate::unlink(&dir)?;
            return Ok(true);
        }
        if dir.canonicalize()?.parent() != Some(parent.canonicalize()?.as_path()) {
            return Err(io::Error::other(format!(
                "{} is not directly inside {}",
                dir.display(),
                parent.display()
            ))
            .into());
        }
        remove_tree(&dir)?;
        Ok(true)
    }

    /// Deletes everything Hideout keeps for `id` that the app wrote itself, on the user's
    /// request (Remove slice S1 of #1972): in each version folder of `modules\<id>` the `data`
    /// and `data.from-*` folders (any letter case; an adopted app's version folder included,
    /// and a version folder left empty goes too), and then `app-data\<id>` through
    /// [`Registry::remove_app_data`]. Never `settings*`, the install payload, an inventory
    /// entry or anything outside those folders. No link is followed: a link named `data`, or
    /// one inside it, is only unlinked; a version folder or `modules\<id>` that is a link is
    /// not entered. Refused while `id` runs (the error says to stop the app first); nothing is
    /// deleted then. [`Registry::remove`] never calls it. `Ok(false)`: there was nothing.
    pub fn delete_app_data(&self, id: &str) -> Result<bool, Failure> {
        if self.running.contains_key(id) {
            return Err(io::Error::new(
                io::ErrorKind::ResourceBusy,
                format!("{id} is running; stop the app first, then delete its data"),
            )
            .into());
        }
        if !plain_id(id) || self.app_data_dir(id).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{id:?} can't name a data folder"),
            )
            .into());
        }
        let modules = self.home.join("modules");
        let base = modules.join(id);
        let mut any = false;
        if std::fs::symlink_metadata(&base).is_ok() {
            if is_link(&modules) || is_link(&base) {
                return Err(io::Error::other(format!(
                    "{} is a link; nothing is deleted through it",
                    base.display()
                ))
                .into());
            }
            // The guard: the id folder is a real folder directly inside `modules`.
            if base.canonicalize()?.parent() != Some(modules.canonicalize()?.as_path()) {
                return Err(io::Error::other(format!(
                    "{} is not directly inside {}",
                    base.display(),
                    modules.display()
                ))
                .into());
            }
            for entry in std::fs::read_dir(&base)? {
                let version = entry?.path();
                // A link, or a file, in place of a version folder is not entered.
                if is_link(&version) || !std::fs::symlink_metadata(&version)?.is_dir() {
                    continue;
                }
                for item in std::fs::read_dir(&version)? {
                    let item = item?;
                    if !is_data_name(&item.file_name()) {
                        continue;
                    }
                    let path = item.path();
                    if is_link(&path) {
                        crate::unlink(&path)?;
                    } else if std::fs::symlink_metadata(&path)?.is_dir() {
                        remove_tree(&path)?;
                    } else {
                        // A file of that name: the app's too.
                        std::fs::remove_file(&path)?;
                    }
                    any = true;
                }
                // Left empty: gone. A folder that still holds anything stays (`remove_dir`
                // refuses it).
                let _ = std::fs::remove_dir(&version);
            }
            let _ = std::fs::remove_dir(&base);
        }
        Ok(self.remove_app_data(id)? || any)
    }
}

/// `data` or `data.from-<folder>`, in any letter case: the app's data inside a version folder.
fn is_data_name(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy().to_lowercase();
    name == crate::DATA_DIR || name.starts_with("data.from-")
}

/// The checks of a path handed to a module, as `Arbiter::gpu_dir` makes them (AppData allowed).
fn check_root(p: &Path) -> Result<(), String> {
    if !p.is_absolute() {
        return Err(format!("{} must be an absolute path", p.display()));
    }
    let odd = p.components().any(|c| match c {
        Component::ParentDir | Component::CurDir => true,
        Component::Normal(n) => short_name(&n.to_string_lossy()),
        Component::Prefix(x) => !matches!(
            x.kind(),
            std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
        ),
        Component::RootDir => false,
    });
    if odd {
        return Err(format!(
            "{} must be a plain path on a drive: no .., no short (8.3) names, no network",
            p.display()
        ));
    }
    Ok(())
}

/// A short 8.3 name such as `APPDAT~1` or `PROGRA~1.EXE`: `~` and digits end the stem.
fn short_name(n: &str) -> bool {
    let stem = n.split('.').next().unwrap_or(n);
    stem.rsplit_once('~')
        .is_some_and(|(_, d)| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_names_and_odd_paths() {
        assert!(short_name("APPDAT~1"));
        assert!(short_name("PROGRA~2.EXE"));
        assert!(!short_name("my~dir"));
        assert!(!short_name("Hideout"));
        assert!(check_root(Path::new(r"C:\Users\a\AppData\Local\Hideout\app-data\x")).is_ok());
        assert!(check_root(Path::new(r"relative\x")).is_err());
        assert!(check_root(Path::new(r"C:\a\..\b")).is_err());
        assert!(check_root(Path::new(r"C:\USERS\FUCHS~1\x")).is_err());
        assert!(check_root(Path::new(r"\\server\share\x")).is_err());
        assert!(check_root(Path::new(r"\\?\UNC\server\share\x")).is_err());
        assert!(check_root(Path::new(r"\\.\C:\x")).is_err());
    }
}
