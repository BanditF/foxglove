// SPDX-License-Identifier: MIT
//! A module's data root (contract §2.3, §7.5, v1.48): `<hub folder>\app-data\<module id>\`, per
//! module id and not per version, made by the hub for the current user only and handed to the
//! module in `HIDEOUT_DATA_ROOT`. The hub never writes in it. Remove keeps it unless the choice
//! to delete it was made ([`Registry::remove_app_data`]), and then deletes that one id's folder.

use std::io;
use std::path::{Component, Path, PathBuf};

use crate::{is_link, plain_id, Failure, Registry};

/// `<home>\app-data`, the parent of every module's data root.
pub const APP_DATA_DIR: &str = "app-data";
/// The same for a lab module: `<home>\lab-app-data`, so a lab run never reaches the real one.
pub const LAB_APP_DATA_DIR: &str = "lab-app-data";

/// A link that stops a delete of an app's data ([`Registry::data_link_in_way`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DataLink {
    /// The app's own folder `modules\<id>` is a link; deleting that folder by hand also deletes
    /// the app's settings.
    Own(PathBuf),
    /// A folder that holds other apps' folders as well is a link. Nothing to name.
    Shared,
}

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

    /// Every refusal for the data root of `id` that can be known before anything is deleted:
    /// the id names a folder, `app-data` is not a link and, when the folder exists and is not
    /// itself a link, it is directly inside `app-data`. Returns the folder and whether it
    /// exists (a link counts as existing).
    fn app_data_target(&self, id: &str) -> Result<(PathBuf, bool), Failure> {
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
                "{} is a link; nothing is deleted through it. Replace it with a plain folder \
                 (move what it points to into it), then try again",
                parent.display()
            ))
            .into());
        }
        match std::fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((dir, false)),
            Err(e) => return Err(e.into()),
            Ok(_) => {}
        }
        if !is_link(&dir) && dir.canonicalize()?.parent() != Some(parent.canonicalize()?.as_path())
        {
            return Err(io::Error::other(format!(
                "{} is not directly inside {}",
                dir.display(),
                parent.display()
            ))
            .into());
        }
        Ok((dir, true))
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
        let (dir, exists) = self.app_data_target(id)?;
        if !exists {
            return Ok(false);
        }
        delete_one(&dir)?;
        Ok(true)
    }

    /// The link that makes [`Registry::delete_app_data`] refuse for `id`, if there is one. Reads
    /// only; `None` when nothing is in the way, for a lab app and for an id that names no
    /// folder. For the words of a card that says why the data stays.
    ///
    /// Only this app's own folder is ever named ([`DataLink::Own`]); a link in a folder that
    /// holds every app's (`app-data`, `modules`) is [`DataLink::Shared`] and names nothing, so
    /// no card can send the user to delete a folder that belongs to other apps. `modules` and
    /// `modules\<id>` count only when `modules\<id>` exists, as the delete only checks them then.
    pub fn data_link_in_way(&self, id: &str) -> Option<DataLink> {
        if self.is_lab(id) || self.app_data_dir(id).is_none() {
            return None;
        }
        if is_link(&self.home.join(APP_DATA_DIR)) {
            return Some(DataLink::Shared);
        }
        let modules = self.home.join("modules");
        let base = modules.join(id);
        std::fs::symlink_metadata(&base).ok()?;
        if is_link(&modules) {
            Some(DataLink::Shared)
        } else if is_link(&base) {
            Some(DataLink::Own(base))
        } else {
            None
        }
    }

    /// Deletes everything Hideout keeps for `id` that the app wrote itself, on the user's
    /// request (Remove slice S1 of #1972): in each version folder of `modules\<id>` the `data`
    /// and `data.from-*` entries (any letter case; an adopted app's version folder included),
    /// and then `app-data\<id>` as [`Registry::remove_app_data`] does. A version folder this
    /// call emptied goes too, and `modules\<id>` with it if that leaves it empty; one that was
    /// already empty is left. Never `settings*`, the install payload, an inventory entry or
    /// anything else. Lab ids are refused (their folders are elsewhere).
    ///
    /// No link is followed: a link named `data` is only unlinked, a folder is deleted with
    /// `remove_dir_all` (which opens each entry as a reparse point, so a junction put inside
    /// meanwhile is unlinked, not entered), a version folder that is a link is skipped, and
    /// `modules`, `modules\<id>` or `app-data` as a link is refused.
    ///
    /// Every refusal that can be known up front (running, id, links, the parent checks of both
    /// sides) comes before the first delete, so a refusal deletes nothing. After that a failure
    /// (a file held open, no right to delete) does not stop the rest: every other item is still
    /// tried, and the first error is returned with its path, what to do and how many items were
    /// left. Calling again after fixing the cause finishes the job.
    ///
    /// "Running" is this registry's own view (what it started), not a lock: the caller deletes
    /// only after the app is stopped and its record is gone. `Failure::Running` otherwise.
    /// `Ok(false)`: there was nothing to delete.
    pub fn delete_app_data(&self, id: &str) -> Result<bool, Failure> {
        if self.running.contains_key(id) {
            return Err(Failure::Running(id.into()));
        }
        if self.is_lab(id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{id} is a lab app; its data is not deleted here"),
            )
            .into());
        }
        // All refusals first.
        let (app_dir, app_exists) = self.app_data_target(id)?;
        let modules = self.home.join("modules");
        let base = modules.join(id);
        let base_exists = match std::fs::symlink_metadata(&base) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(wrap(&base, e).into()),
            Ok(_) => {
                if is_link(&modules) || is_link(&base) {
                    return Err(io::Error::other(format!(
                        "{} is a link; nothing is deleted through it. Make it a plain folder \
                         (move what it points to into it), then try again",
                        if is_link(&modules) { &modules } else { &base }.display()
                    ))
                    .into());
                }
                // A backstop for a swap since the check above; not testable without a race.
                if base.canonicalize()?.parent() != Some(modules.canonicalize()?.as_path()) {
                    return Err(io::Error::other(format!(
                        "{} is not directly inside {}",
                        base.display(),
                        modules.display()
                    ))
                    .into());
                }
                true
            }
        };

        let mut any = false;
        let mut left = 0usize;
        let mut first: Option<io::Error> = None;
        let mut fail = |e: io::Error, left: &mut usize| {
            *left += 1;
            first.get_or_insert(e);
        };
        if base_exists {
            let mut removed_version = false;
            match std::fs::read_dir(&base) {
                Err(e) => fail(wrap(&base, e), &mut left),
                Ok(versions) => {
                    for version in versions {
                        let version = match version {
                            Ok(v) => v.path(),
                            Err(e) => {
                                fail(wrap(&base, e), &mut left);
                                continue;
                            }
                        };
                        // A link, or a file, in place of a version folder is not entered.
                        match std::fs::symlink_metadata(&version) {
                            Ok(m) if m.is_dir() && !is_link(&version) => {}
                            Ok(_) => continue,
                            Err(e) => {
                                fail(wrap(&version, e), &mut left);
                                continue;
                            }
                        }
                        let items = match std::fs::read_dir(&version) {
                            Ok(i) => i,
                            Err(e) => {
                                fail(wrap(&version, e), &mut left);
                                continue;
                            }
                        };
                        let (mut deleted, mut failed) = (false, false);
                        for item in items {
                            let item = match item {
                                Ok(i) => i,
                                Err(e) => {
                                    failed = true;
                                    fail(wrap(&version, e), &mut left);
                                    continue;
                                }
                            };
                            if !is_data_name(&item.file_name()) {
                                continue;
                            }
                            match delete_one(&item.path()) {
                                Ok(()) => deleted = true,
                                Err(e) => {
                                    failed = true;
                                    fail(wrap(&item.path(), e), &mut left);
                                }
                            }
                        }
                        any |= deleted;
                        // Only a folder this call emptied goes; `remove_dir` refuses one that
                        // still holds anything.
                        if deleted && !failed && std::fs::remove_dir(&version).is_ok() {
                            removed_version = true;
                        }
                    }
                }
            }
            if removed_version {
                let _ = std::fs::remove_dir(&base);
            }
        }
        if app_exists {
            match delete_one(&app_dir) {
                Ok(()) => any = true,
                Err(e) => fail(wrap(&app_dir, e), &mut left),
            }
        }
        match first {
            Some(e) => Err(io::Error::new(
                e.kind(),
                format!("{e}; {left} item(s) left, the rest was deleted"),
            )
            .into()),
            None => Ok(any),
        }
    }
}

/// `e` with the path it is about and what to do next.
fn wrap(path: &Path, e: io::Error) -> io::Error {
    io::Error::new(
        e.kind(),
        format!(
            "{}: {e}. Close the program that has it open, then try again",
            path.display()
        ),
    )
}

/// Deletes one entry without following a link: a link is unlinked, a folder goes with all it
/// holds by `remove_dir_all` (it does not follow a junction inside), and a file is deleted,
/// read-only or not.
fn delete_one(p: &Path) -> io::Result<()> {
    if is_link(p) {
        crate::unlink(p)
    } else if std::fs::symlink_metadata(p)?.is_dir() {
        std::fs::remove_dir_all(p)
    } else {
        crate::remove_entry(p)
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
        assert!(check_root(Path::new(r"C:\USERS\SOMEON~1\x")).is_err());
        assert!(check_root(Path::new(r"\\server\share\x")).is_err());
        assert!(check_root(Path::new(r"\\?\UNC\server\share\x")).is_err());
        assert!(check_root(Path::new(r"\\.\C:\x")).is_err());
    }
}
