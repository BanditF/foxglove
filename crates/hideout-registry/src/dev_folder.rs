// SPDX-License-Identifier: MIT
//! Dev folders (trust model, dev mode; replaces the per-machine dev signing key). With the dev
//! folders path on, a folder the user marked as a **dev folder** vouches for the apps inside it: an adopted
//! app whose program canonically sits inside one keeps its grants over a rebuild (a new file hash,
//! even another file in the folder) with no new Allow. Guard rails:
//!
//! - the path is on by default (slice 8b, #1700): off only when hideout.toml says `[dev] on =
//!   false` ([`Registry::set_dev_on`]), unless a build with lab switches was started with it
//!   ([`crate::dev_folders_from_env`]); with it off the folder list is kept but counts for nothing;
//! - a folder is accepted only as a canonical directory on this PC's local fixed drive, never a
//!   drive root, UNC, removable or network path; the program path is canonical too (a junction,
//!   symlink or 8.3 name that leads outside the folder is another path and never matches);
//! - only an Allow made in the Hideout window enrols an app (identity `dev-folder`); an app that
//!   was never allowed, whose grant is void, or that now runs from outside the folder falls back
//!   to the ordinary check, which voids the grant (a full re-ask: the identity is dropped and
//!   sensitive items are never carried);
//! - the carry pins the folder, not the bytes: the launch check accepts any file hash inside an
//!   enrolled folder, so `attested[].to_sha256` is the file as hashed at the carry, which may not
//!   be the image that later ran (anyone who can write into the folder can swap it, which is why
//!   [`folder_problem`] refuses a folder others can write);
//! - the carry moves only the file binding. It never adds a grant: what a rebuild newly asks for
//!   stays pending, and the user's Allow is still the only thing that grants it.

use crate::drive::{not_local_kind, DriveProbe, NotLocalKind, SystemDrives};
use crate::inventory::{Bound, Identity, IdentityClass, Installed, ADOPTED};
use crate::keyboard::{canonical_path, same_path, strip_verbatim};
use crate::sync_root::{SyncAnswer, SyncProbe, SystemSync};
use crate::{Failure, HubConfig, Registry};

/// The questions about the place a dev folder sits in (which disk, whether a cloud service keeps
/// it in step) behind probes, so tests use fakes. [`DevProbes::default`] is the real system.
/// Every check that uses them fails closed on an answer it can't read.
#[derive(Clone)]
pub struct DevProbes {
    pub drives: std::sync::Arc<dyn DriveProbe>,
    pub sync: std::sync::Arc<dyn SyncProbe>,
}

impl Default for DevProbes {
    fn default() -> Self {
        DevProbes {
            drives: std::sync::Arc::new(SystemDrives),
            sync: std::sync::Arc::new(SystemSync),
        }
    }
}

/// `attested[].by` of a program change a dev folder kept.
pub const DEV_ATTESTED_BY: &str = "dev-folder";

fn norm(p: &str) -> String {
    strip_verbatim(p).replace('/', "\\").to_lowercase()
}

pub use hideout_contract::path::path_within;

/// Rights that let a trustee change what is in a folder (add a file or subfolder, delete, rewrite
/// the ACL, take ownership, and the generic write and all bits).
const FOLDER_WRITE: u32 =
    0x2 | 0x4 | 0x40 | 0x1_0000 | 0x4_0000 | 0x8_0000 | 0x4000_0000 | 0x1000_0000;
/// What matters on a folder above: swapping or renaming the folder below it.
const PARENT_WRITE: u32 = 0x2 | 0x40 | 0x1_0000 | 0x4_0000 | 0x8_0000 | 0x4000_0000 | 0x1000_0000;

/// Trustees that may write: SYSTEM, Administrators, the TrustedInstaller service, CREATOR OWNER
/// (an inherit-only placeholder) and the current user.
fn trusted_writer(sid: &str, me: &str) -> bool {
    sid == me
        || matches!(
            sid,
            "S-1-5-18" | "S-1-5-32-544" | "S-1-3-0" | TRUSTED_INSTALLER
        )
}

/// The TrustedInstaller service SID. Other `S-1-5-80-*` service SIDs are not trusted writers.
const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

/// What matters on the drive root: swapping or deleting what is in it. Add-file and add-folder
/// are left out (every default root grants them); inherit-only ACEs there apply to children only.
const ROOT_WRITE: u32 = 0x40 | 0x1_0000 | 0x4_0000 | 0x8_0000 | 0x1000_0000;

#[derive(Clone, Copy, PartialEq)]
enum Where {
    Folder,
    Root,
}

fn writable_by_others(path: &std::path::Path, mask: u32, at: Where, me: &str) -> bool {
    writable_by_others_with(path, mask, at, me, false)
}

/// With `no_follow` the entry's own security is read: a link or placeholder is not followed.
#[cfg(windows)]
fn writable_by_others_with(
    path: &std::path::Path,
    mask: u32,
    at: Where,
    me: &str,
    no_follow: bool,
) -> bool {
    // A DACL or owner that can't be read is not known to be safe.
    let Ok(d) = (if no_follow {
        hideout_acl::dacl_no_follow(path)
    } else {
        hideout_acl::dacl(path)
    }) else {
        return true;
    };
    let acl_open = d.aces.iter().any(|a| {
        if at == Where::Root && a.inherit_only {
            return false;
        }
        if a.kind > 1 {
            // A callback, object or other kind of ACE carries conditions that aren't read here:
            // one that could grant write counts as granting it.
            a.mask & mask != 0
        } else {
            a.allow && a.mask & mask != 0 && !trusted_writer(&a.sid, me)
        }
    });
    if acl_open {
        return true;
    }
    // The owner can rewrite the DACL whatever it says.
    let owner = if no_follow {
        hideout_acl::owner_no_follow(path)
    } else {
        hideout_acl::owner(path)
    };
    at == Where::Folder && !owner.is_ok_and(|o| trusted_writer(&o, me))
}

#[cfg(not(windows))]
fn writable_by_others_with(_: &std::path::Path, _: u32, _: Where, _: &str, _: bool) -> bool {
    true
}

#[cfg(windows)]
fn current_sid() -> std::io::Result<String> {
    hideout_acl::current_user_sid()
}

#[cfg(not(windows))]
fn current_sid() -> std::io::Result<String> {
    Err(std::io::Error::other("windows only"))
}

/// An environment folder in the form program paths have: canonical, no `\?\` prefix (so an 8.3
/// `%TEMP%` is compared by its long name).
fn env_path(name: &str) -> Option<String> {
    let v = std::env::var(name).ok().filter(|v| !v.is_empty())?;
    canonical_path(std::path::Path::new(&v)).ok()
}

/// Why `canon` (a canonical folder path) can't be a dev folder, in plain words, or None. Applied
/// when a folder is added and again every time the list is read, so a hand edit or a later ACL
/// change fails closed.
///
/// Refused: a drive root (or `C:`); the user's profile folder (and any folder holding it);
/// `AppData`, the temp folder and Downloads, those folders and everything inside or above them;
/// Windows, Program Files, ProgramData and Public (and everything inside them); a folder that
/// another account can write into or owns, and a folder above it, drive root included, that
/// another account can swap out. "Another account" is anyone but you, SYSTEM, Administrators and
/// TrustedInstaller. Names are compared in canonical long form.
pub fn folder_problem(canon: &str) -> Option<&'static str> {
    folder_check(canon).map(FolderProblem::text)
}

/// Why a canonical folder can't be a dev folder, as a value (the Settings page words each one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderProblem {
    /// A drive root.
    Drive,
    /// The user's whole profile folder (or one holding it).
    Profile,
    /// AppData, Temp or Downloads, or something inside or above them.
    DropZone,
    /// Windows, Program Files, ProgramData or Public.
    System,
    /// The current user could not be read, so the folder's permissions can't be judged.
    WhoUnknown,
    /// Another account can change files in the folder (or owns it).
    FolderOpen,
    /// Another account can change a folder above it.
    ParentOpen,
}

impl FolderProblem {
    /// The plain reason, for logs and errors.
    pub fn text(self) -> &'static str {
        match self {
            FolderProblem::Drive => "a drive is too much to trust as a dev folder",
            FolderProblem::Profile => "that folder holds your whole profile",
            FolderProblem::DropZone => "AppData, Temp and Downloads can't hold a dev folder",
            FolderProblem::System => "a system or shared folder can't be a dev folder",
            FolderProblem::WhoUnknown => {
                "couldn't tell who you are to check the folder's permissions"
            }
            FolderProblem::FolderOpen => {
                "other accounts on this PC can change files in that folder"
            }
            FolderProblem::ParentOpen => "other accounts on this PC can change a folder above it",
        }
    }
}

/// [`folder_problem`] as a value.
pub fn folder_check(canon: &str) -> Option<FolderProblem> {
    let trimmed = canon.trim_end_matches(['\\', '/']);
    if norm(trimmed).len() <= 2 {
        return Some(FolderProblem::Drive);
    }
    let profile = env_path("USERPROFILE");
    if profile
        .iter()
        .any(|b| same_path(trimmed, b) || path_within(trimmed, b))
    {
        return Some(FolderProblem::Profile);
    }
    let drop_zones = [
        env_path("APPDATA"),
        env_path("LOCALAPPDATA"),
        env_path("TEMP"),
        env_path("TMP"),
        profile.map(|p| format!("{}\\Downloads", p.trim_end_matches('\\'))),
    ];
    if drop_zones
        .iter()
        .flatten()
        .any(|b| same_path(trimmed, b) || path_within(trimmed, b) || path_within(b, trimmed))
    {
        return Some(FolderProblem::DropZone);
    }
    let system = [
        env_path("SystemRoot"),
        env_path("ProgramFiles"),
        env_path("ProgramFiles(x86)"),
        env_path("ProgramData"),
        env_path("PUBLIC"),
    ];
    if system
        .iter()
        .flatten()
        .any(|b| same_path(trimmed, b) || path_within(b, trimmed) || path_within(trimmed, b))
    {
        return Some(FolderProblem::System);
    }
    let Ok(me) = current_sid() else {
        return Some(FolderProblem::WhoUnknown);
    };
    let mut dir = std::path::Path::new(trimmed);
    if writable_by_others(dir, FOLDER_WRITE, Where::Folder, &me) {
        return Some(FolderProblem::FolderOpen);
    }
    while let Some(parent) = dir.parent() {
        let root = parent.parent().is_none();
        let (mask, at) = if root {
            (ROOT_WRITE, Where::Root)
        } else {
            (PARENT_WRITE, Where::Folder)
        };
        if writable_by_others(parent, mask, at, &me) {
            return Some(FolderProblem::ParentOpen);
        }
        if root {
            break;
        }
        dir = parent;
    }
    None
}

/// Whether the program `exe` inside the dev folder `folder` can be changed by another account:
/// every directory from the program's own up to `folder`, and the file itself. A project that was
/// moved in from a shared place keeps the permissions it had there, so the folder's own check
/// is not enough. Also everything else inside the folder (see [`tree_open_to_others`]). Fails
/// closed on anything that can't be read.
fn exe_open_to_others(folder: &str, exe: &str) -> bool {
    let Ok(me) = current_sid() else {
        return true;
    };
    let exe_path = std::path::Path::new(exe);
    if writable_by_others(exe_path, FOLDER_WRITE, Where::Folder, &me) {
        return true;
    }
    let mut dir = exe_path.parent();
    while let Some(d) = dir {
        if !path_within(folder, &d.display().to_string()) {
            break;
        }
        if writable_by_others(d, FOLDER_WRITE, Where::Folder, &me) {
            return true;
        }
        dir = d.parent();
    }
    tree_open_to_others(folder, &me)
}

/// Whether the program file or the folder it sits in can be changed by another account. Fails
/// closed on anything that can't be read. The identity key's check (the folder tree is not read).
pub(crate) fn program_open_to_others(exe: &str) -> bool {
    let Ok(me) = current_sid() else {
        return true;
    };
    let p = std::path::Path::new(exe);
    writable_by_others(p, FOLDER_WRITE, Where::Folder, &me)
        || p.parent()
            .is_none_or(|d| writable_by_others(d, FOLDER_WRITE, Where::Folder, &me))
}

/// Whether the folder `folder` itself can be changed by another account (a link in it could be
/// put somewhere else). Fails closed on anything that can't be read.
pub(crate) fn folder_open_to_others(folder: &str) -> bool {
    let Ok(me) = current_sid() else {
        return true;
    };
    writable_by_others(
        std::path::Path::new(folder),
        FOLDER_WRITE,
        Where::Folder,
        &me,
    )
}

/// The accounts (SIDs) other than you, SYSTEM, Administrators and TrustedInstaller that a folder's
/// own permissions let change it (inherited entries included), for the log line that says why a
/// link was not trusted. Empty when none is found or the permissions can't be read.
#[cfg(windows)]
#[doc(hidden)]
pub fn folder_other_writers(folder: &str) -> Vec<String> {
    let Ok(me) = current_sid() else {
        return Vec::new();
    };
    let Ok(d) = hideout_acl::dacl(std::path::Path::new(folder)) else {
        return Vec::new();
    };
    let mut out: Vec<String> = d
        .aces
        .iter()
        .filter(|a| a.allow && a.kind <= 1 && a.mask & FOLDER_WRITE != 0)
        .filter(|a| !trusted_writer(&a.sid, &me))
        .map(|a| a.sid.clone())
        .collect();
    out.sort();
    out.dedup();
    out
}

#[cfg(not(windows))]
#[doc(hidden)]
pub fn folder_other_writers(_: &str) -> Vec<String> {
    Vec::new()
}

/// Deepest level of folders read inside the dev folder (the folder's own children are level 1)
/// and the most entries looked at.
const TREE_DEPTH: usize = 8;
const TREE_ENTRIES: usize = 20_000;
/// How long a walk's answer is reused (the Modules page asks once per row).
const TREE_TTL: std::time::Duration = std::time::Duration::from_secs(5);

type TreeCache =
    std::collections::HashMap<String, (std::time::Instant, Option<std::time::SystemTime>, bool)>;

fn tree_cache() -> &'static std::sync::Mutex<TreeCache> {
    static C: std::sync::OnceLock<std::sync::Mutex<TreeCache>> = std::sync::OnceLock::new();
    C.get_or_init(Default::default)
}

/// Forgets every remembered walk (tests that change permissions and ask again at once).
#[doc(hidden)]
pub fn clear_tree_cache() {
    if let Ok(mut c) = tree_cache().lock() {
        c.clear();
    }
}

/// Whether anything inside the dev folder `folder` (files and subfolders, down to [`TREE_DEPTH`]
/// levels, at most [`TREE_ENTRIES`] entries) can be changed by another account, so a swapped
/// helper or DLL next to the program can't ride on the carry. Every entry's own permissions are
/// read, links included (not followed). A junction or symlink is not followed and must lead inside
/// the folder. Hitting a limit, or anything that can't be read, refuses too. The answer is kept
/// for [`TREE_TTL`] while the folder's own modified time is unchanged.
fn tree_open_to_others(folder: &str, me: &str) -> bool {
    let mtime = std::fs::metadata(folder).and_then(|m| m.modified()).ok();
    if let Ok(c) = tree_cache().lock() {
        if let Some((at, m, open)) = c.get(&norm(folder)) {
            if at.elapsed() < TREE_TTL && *m == mtime && mtime.is_some() {
                return *open;
            }
        }
    }
    let why = tree_open_with(std::path::Path::new(folder), &mut |p| {
        writable_by_others_with(p, FOLDER_WRITE, Where::Folder, me, true)
    });
    if let Some(why) = &why {
        log::warn!("dev folder {folder} not trusted: {why}");
    }
    let open = why.is_some();
    if let Ok(mut c) = tree_cache().lock() {
        c.insert(norm(folder), (std::time::Instant::now(), mtime, open));
    }
    open
}

fn tree_open_with(
    root: &std::path::Path,
    open: &mut dyn FnMut(&std::path::Path) -> bool,
) -> Option<String> {
    let root_canon = canonical_path(root).unwrap_or_else(|_| root.display().to_string());
    let mut seen = 0usize;
    // (folder, its level: the root is 0)
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, level)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return Some(format!("can't read {}", dir.display()));
        };
        for entry in rd {
            let Ok(entry) = entry else {
                return Some(format!("can't read inside {}", dir.display()));
            };
            seen += 1;
            if seen > TREE_ENTRIES {
                return Some(format!("more than {TREE_ENTRIES} files and folders inside"));
            }
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                return Some(format!("can't read {}", path.display()));
            };
            // Every entry, a link or placeholder too, is checked for who can change it.
            if open(&path) {
                return Some(format!(
                    "other accounts on this PC can change {}",
                    path.display()
                ));
            }
            // A junction or symlink (not a cloud placeholder or other reparse file) is not
            // followed; where it leads must still be inside the folder.
            if meta.file_type().is_symlink() {
                match canonical_path(&path) {
                    Ok(c) if path_within(&root_canon, &c) => continue,
                    _ => {
                        return Some(format!("{} leads outside the folder", path.display()));
                    }
                }
            }
            if meta.is_dir() {
                if level + 1 > TREE_DEPTH {
                    return Some(format!("folders nested deeper than {TREE_DEPTH} levels"));
                }
                stack.push((path, level + 1));
            }
        }
    }
    None
}

/// Why [`Registry::try_add_dev_folder`] refused.
#[derive(Debug)]
pub enum DevFolderRefusal {
    /// Developer mode is off.
    ModeOff,
    /// Not a folder that exists.
    NotAFolder,
    /// Not on this PC's own (local fixed) drive, and what kind of drive it is on.
    NotLocal(NotLocalKind),
    /// A cloud service keeps the folder in step (it is under a sync root).
    Cloud,
    /// Whether a cloud service keeps the folder in step could not be read.
    CloudUnknown,
    /// The folder's name can't be read as text (it is not valid Unicode).
    NameUnreadable,
    /// The folder is inside this listed dev folder, which already vouches for it.
    InsideListed(String),
    /// [`folder_check`] said no.
    Problem(FolderProblem),
    /// The list could not be saved (or the path could not be resolved).
    Failed(Failure),
}

/// What a successful add did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevFolderAdded {
    /// The canonical path stored.
    pub path: String,
    /// It was on the list already; nothing was written.
    pub was_listed: bool,
}

/// Why a listed folder is not trusted right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowProblem {
    /// The folder is gone.
    Missing,
    /// It is not on a local fixed drive, and what kind of drive it is on.
    NotLocal(NotLocalKind),
    /// A cloud service keeps it in step.
    Cloud,
    /// Whether a cloud service keeps it in step could not be read.
    CloudUnknown,
    /// [`folder_check`] said no.
    Folder(FolderProblem),
}

/// One listed dev folder for the Settings page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevFolderRow {
    pub path: String,
    pub problem: Option<RowProblem>,
    /// Names of the apps enrolled in it.
    pub apps: Vec<String>,
    /// The first other listed dev folder this one is inside, if any.
    pub inside: Option<String>,
}

impl Registry {
    /// The dev folders as `hideout.toml` has them on disk now (a file that can't be read gives
    /// none: fail closed).
    pub fn dev_folders(&self) -> Vec<String> {
        HubConfig::load(&self.home.join("hideout.toml"))
            .ok()
            .and_then(Result::ok)
            .map(|h| h.dev_folders())
            .unwrap_or_default()
    }

    /// The dev-folder path is on: `[dev] on` (on unless it says `false`, slice 8b), or
    /// `HIDEOUT_DEV_MODE` in a build with lab switches. Unsigned sideload
    /// (`HIDEOUT_DEV_UNSIGNED`, the legacy Foxglove variable) is a different switch and never
    /// turns this on. A switch turned off since this registry was opened counts at once (a file
    /// that can't be read is off: fail closed); one turned on counts from the next open.
    pub fn dev_folders_on(&self) -> bool {
        self.dev_folders
            && (self.dev_forced
                || HubConfig::load(&self.home.join("hideout.toml"))
                    .ok()
                    .and_then(Result::ok)
                    .is_some_and(|h| h.dev_on()))
    }

    /// The process turned the dev-folder path on itself (a lab build started with
    /// `HIDEOUT_DEV_MODE=1`): the switch can't turn it off.
    pub fn dev_folders_forced(&self) -> bool {
        self.dev_forced
    }

    /// Saves `[dev] on` (on by default, slice 8b). Only Settings > Developer calls this, for the
    /// user's own click on **Use dev folders**, which it shows only while they are off. Turning it on enrols nothing: each app still needs an Allow in
    /// its permission dialog. It is saved as on only once the list of apps on disk holds no
    /// dev-folder enrolment: one an earlier "off" could not save ends here, or the switch stays
    /// off. Turning it off ends every dev-folder enrolment at once. A process that keeps the path
    /// on itself ends none. After an error the switch is as it was.
    pub fn set_dev_on(&mut self, on: bool) -> Result<(), Failure> {
        self.before_save();
        if on && !self.dev_forced {
            // What this registry holds may have dropped an enrolment the file still has.
            self.reload_inventory()?;
            self.end_dev_enrolments(|_| true)?;
        }
        self.change_hub_file(|disk| {
            // A hand-written `dev` that is not a table takes no key: say so, don't claim it.
            if !disk.set_dev_on(on) {
                return Err(crate::permission::io_invalid(
                    "hideout.toml has a `dev` entry that is not a table",
                ));
            }
            Ok((true, ()))
        })?;
        let _ = self.hub.set_dev_on(on);
        self.dev_folders = self.dev_forced || on;
        if !self.dev_folders {
            // The switch is saved; the next open ends them again if this write fails.
            if let Err(e) = self.end_dev_enrolments(|_| true) {
                log::warn!("could not save the end of a dev-folder enrolment: {e:?}");
            }
        }
        Ok(())
    }

    /// Marks `path` as a dev folder. Needs dev folders on; the folder must exist, be a directory,
    /// canonicalize onto this PC's local fixed drive and not be a drive root. Returns the stored
    /// canonical path. Adding one that is already there is fine.
    pub fn add_dev_folder(&mut self, path: &str) -> Result<String, Failure> {
        match self.try_add_dev_folder(path) {
            Ok(a) => Ok(a.path),
            Err(DevFolderRefusal::ModeOff) => {
                Err(crate::permission::io_invalid("developer mode is off"))
            }
            Err(DevFolderRefusal::NotAFolder) => {
                Err(crate::permission::io_invalid("that is not a folder"))
            }
            Err(DevFolderRefusal::NotLocal(_)) => Err(crate::permission::io_invalid(
                "a dev folder must be on this PC's own drive",
            )),
            Err(DevFolderRefusal::Cloud) => Err(crate::permission::io_invalid(
                "a folder that syncs with the cloud can't be a dev folder",
            )),
            Err(DevFolderRefusal::CloudUnknown) => Err(crate::permission::io_invalid(
                "couldn't tell whether that folder syncs with the cloud",
            )),
            Err(DevFolderRefusal::NameUnreadable) => Err(crate::permission::io_invalid(
                "that folder's name can't be read",
            )),
            Err(DevFolderRefusal::InsideListed(_)) => Err(crate::permission::io_invalid(
                "that folder is inside a dev folder already",
            )),
            Err(DevFolderRefusal::Problem(p)) => Err(crate::permission::io_invalid(p.text())),
            Err(DevFolderRefusal::Failed(f)) => Err(f),
        }
    }

    /// [`Registry::add_dev_folder`] with the refusal as a value. The one way a folder gets on the
    /// list (the Settings page calls this and nothing else): every check runs here, in this
    /// order, before anything is written.
    pub fn try_add_dev_folder(&mut self, path: &str) -> Result<DevFolderAdded, DevFolderRefusal> {
        if !self.dev_folders_on() {
            return Err(DevFolderRefusal::ModeOff);
        }
        let p = std::path::Path::new(path);
        if !p.is_dir() {
            return Err(DevFolderRefusal::NotAFolder);
        }
        let canon = canonical_path(p).map_err(|e| DevFolderRefusal::Failed(Failure::Io(e)))?;
        // A name that is not valid Unicode came back with replacement characters: it would not
        // name the same folder again, so it is never stored.
        if canon.contains('\u{FFFD}') {
            return Err(DevFolderRefusal::NameUnreadable);
        }
        match self.place_problem(&canon) {
            Some(RowProblem::NotLocal(k)) => return Err(DevFolderRefusal::NotLocal(k)),
            Some(RowProblem::Cloud) => return Err(DevFolderRefusal::Cloud),
            Some(RowProblem::CloudUnknown) => return Err(DevFolderRefusal::CloudUnknown),
            _ => {}
        }
        if let Some(why) = folder_check(&canon) {
            return Err(DevFolderRefusal::Problem(why));
        }
        // The listed parents Hideout ignores now (gone, or no longer qualifying): they don't
        // block the folder. Asked before the file is held, which probes no folder.
        let ignored: Vec<String> = self
            .dev_folders()
            .into_iter()
            .filter(|f| path_within(f, &canon) && self.listed_problem(f).is_some())
            .collect();
        self.before_save();
        // The list is the one in the file while it is held: another writer's change stays.
        // `Err`: the listed parent; `Ok(None)`: listed already; `Ok(Some)`: the saved list.
        let added = self
            .change_hub_file(|disk| {
                let mut list = disk.dev_folders();
                if list.iter().any(|f| same_path(f, &canon)) {
                    return Ok((false, Ok(None)));
                }
                // Inside a listed folder that counts: it adds no trust, so nothing is written.
                if let Some(parent) = list
                    .iter()
                    .find(|f| path_within(f, &canon) && !ignored.contains(f))
                {
                    return Ok((false, Err(parent.clone())));
                }
                list.push(canon.clone());
                disk.set_dev_folders(&list);
                Ok((true, Ok(Some(list))))
            })
            .map_err(DevFolderRefusal::Failed)?
            .map_err(DevFolderRefusal::InsideListed)?;
        let was_listed = added.is_none();
        if let Some(list) = added {
            self.hub.set_dev_folders(&list);
        }
        Ok(DevFolderAdded {
            path: canon,
            was_listed,
        })
    }

    /// The place checks a dev folder must pass, in order: on this PC's own drive, not kept in step
    /// by a cloud service. None when it passes. Asked of the registry's probes, and run on add,
    /// on every read of the list and on every carry.
    fn place_problem(&self, canon: &str) -> Option<RowProblem> {
        let probe = format!("{}\\x", canon.trim_end_matches('\\'));
        if let Some(k) = not_local_kind(&probe, &*self.probes.drives) {
            return Some(RowProblem::NotLocal(k));
        }
        match self.probes.sync.check(canon) {
            SyncAnswer::Local => None,
            SyncAnswer::Synced => Some(RowProblem::Cloud),
            SyncAnswer::Unknown => Some(RowProblem::CloudUnknown),
        }
    }

    /// Why a listed folder is not trusted right now (the checks of adding, run again).
    fn listed_problem(&self, path: &str) -> Option<RowProblem> {
        if !std::path::Path::new(path).is_dir() {
            Some(RowProblem::Missing)
        } else if let Some(p) = self.place_problem(path) {
            Some(p)
        } else {
            folder_check(path).map(RowProblem::Folder)
        }
    }

    /// Whether a rebuild restarts the app by itself (`[dev] restart_after_rebuild`, on unless the
    /// user turned it off). Off only narrows what Hideout does; it never grants anything.
    pub fn restart_after_rebuild(&self) -> bool {
        HubConfig::load(&self.home.join("hideout.toml"))
            .ok()
            .and_then(Result::ok)
            // An unreadable file restarts nothing on its own: fail closed.
            .is_some_and(|h| h.restart_after_rebuild())
    }

    /// Sets [`Registry::restart_after_rebuild`].
    pub fn set_restart_after_rebuild(&mut self, on: bool) -> Result<(), Failure> {
        self.change_hub(|h| h.set_restart_after_rebuild(on))
    }

    /// The listed dev folders as the Settings page shows them, checked now with the same checks
    /// as adding (so a folder whose permissions changed since shows its problem), each with the
    /// names of the apps enrolled in it. Read only.
    pub fn dev_folder_rows(&self) -> Vec<DevFolderRow> {
        let enrolled: Vec<(String, String)> = self
            .inventory
            .modules
            .keys()
            .filter_map(|id| {
                let f = self.dev_folder_of(id)?;
                let name = self
                    .manifest(id)
                    .map(|m| m.name)
                    .unwrap_or_else(|| id.clone());
                Some((f, name))
            })
            .collect();
        let all = self.dev_folders();
        all.iter()
            .cloned()
            .map(|path| {
                let problem = self.listed_problem(&path);
                let inside = all.iter().find(|f| path_within(f, &path)).cloned();
                let mut apps: Vec<String> = enrolled
                    .iter()
                    .filter(|(f, _)| same_path(f, &path))
                    .map(|(_, n)| n.clone())
                    .collect();
                apps.sort();
                apps.dedup();
                DevFolderRow {
                    path,
                    problem,
                    apps,
                    inside,
                }
            })
            .collect()
    }

    /// Takes `path` off the list. Apps in it stop being carried: their next changed file voids
    /// the grant as for any app.
    ///
    /// The path may be an alias (8.3 name, junction, other spelling) of a listed folder that still
    /// exists. Returns whether a folder was taken off. After an error from the save the folder is
    /// still listed and nothing of its enrolments has ended.
    pub fn remove_dev_folder(&mut self, path: &str) -> Result<bool, Failure> {
        let canon = canonical_path(std::path::Path::new(path)).ok();
        self.before_save();
        let saved = self.change_hub_file(|disk| {
            let (gone, list): (Vec<String>, Vec<String>) =
                disk.dev_folders().into_iter().partition(|f| {
                    same_path(f, path) || canon.as_ref().is_some_and(|c| same_path(f, c))
                });
            if gone.is_empty() {
                return Ok((false, None));
            }
            disk.set_dev_folders(&list);
            Ok((true, Some((list, gone))))
        })?;
        let Some((list, gone)) = saved else {
            return Ok(false);
        };
        self.hub.set_dev_folders(&list);
        // The enrolment ends with the folder: re-adding it later must ask again (an Allow).
        self.end_dev_enrolments(|enrolled| gone.iter().any(|g| same_path(g, enrolled)))?;
        Ok(true)
    }

    /// Drops the `dev-folder` identity of every module whose enrolled folder `ends` says so (a
    /// DevFolder identity with no folder always counts as ended: fail closed), on disk and in
    /// memory. The grants stay as they are; only the carry is gone, so the next rebuild voids
    /// as for any app and a later re-add of the folder enrols nothing until a new Allow.
    pub(crate) fn end_dev_enrolments(
        &mut self,
        ends: impl Fn(&str) -> bool,
    ) -> Result<(), Failure> {
        let ended = |m: &Installed| {
            matches!(
                m.identity.as_ref().map(|i| &i.class),
                Some(IdentityClass::DevFolder { folder }) if folder.as_deref().is_none_or(&ends)
            )
        };
        if !self.inventory.modules.values().any(ended) {
            return Ok(());
        }
        // In memory first, so a failed write still leaves this process without the carry.
        for m in self.inventory.modules.values_mut().filter(|m| ended(m)) {
            m.identity = None;
        }
        let path = self.home.join("inventory.json");
        crate::inventory::Inventory::update(&path, |inv| {
            for m in inv.modules.values_mut().filter(|m| ended(m)) {
                m.identity = None;
            }
        })?;
        Ok(())
    }

    /// The dev folder a canonical program path sits in, now: dev folders on, the path on a
    /// local fixed drive, and strictly inside a listed folder that is still a directory on a
    /// local fixed drive.
    pub fn dev_folder_for(&self, path: &str) -> Option<String> {
        if !self.dev_folders_on()
            || path.is_empty()
            || !crate::permission::on_local_fixed_drive_with(path, &*self.probes.drives)
        {
            return None;
        }
        // The caller's path must already be the canonical one: a spelling through a junction or
        // 8.3 name that is textually inside a folder but leads elsewhere never matches.
        if !canonical_path(std::path::Path::new(path)).is_ok_and(|c| same_path(&c, path)) {
            return None;
        }
        let folders = self.dev_folders();
        static WARNED: std::sync::Once = std::sync::Once::new();
        if !folders.is_empty() {
            WARNED.call_once(|| {
                log::warn!(
                    "dev folders are on and {} dev folder(s) are listed: apps inside them keep their grants over a rebuild",
                    folders.len()
                );
            });
        }
        folders.into_iter().find(|f| {
            path_within(f, path)
                && std::path::Path::new(f).is_dir()
                && self.place_problem(f).is_none()
                && folder_problem(f).is_none()
                // The program itself is not under a sync root either (a placeholder file in a
                // folder that is not): checked again on every carry.
                && self.probes.sync.check(path) == SyncAnswer::Local
                && !exe_open_to_others(f, path)
        })
    }

    /// The dev folder `id` is enrolled in and runs from now, for the **Dev** chip. None when dev
    /// mode is off, the module is not enrolled, or it runs from outside the folder.
    pub fn dev_folder_of(&self, id: &str) -> Option<String> {
        let m = self.inventory.modules.get(id)?;
        let b = m.bound.as_ref()?;
        // Only the place, not the bytes: this runs for every row of the Modules page.
        let exe = crate::adopted_exe(&self.manifest_checked(id).ok()?).ok()?;
        let path = canonical_path(&exe).ok()?;
        self.dev_enrolment(id, m, b, &path)
    }

    /// The enrolment check shared by the chip and the carry: the dev folder that keeps the
    /// binding `b` of `m` for the program now at `path`, or None.
    pub(crate) fn dev_enrolment(
        &self,
        id: &str,
        m: &Installed,
        b: &Bound,
        path: &str,
    ) -> Option<String> {
        let Some(Identity {
            class: IdentityClass::DevFolder {
                folder: Some(enrolled),
            },
            established_by: Some(by),
            ..
        }) = m.identity.as_ref()
        else {
            return None;
        };
        if m.source != ADOPTED
            || by != crate::permission::FOLLOW_SET_BY
            || b.by != crate::permission::FOLLOW_SET_BY
            || b.void
            || b.exe_sha256.is_empty()
            || self.run_args(id) != b.run_args
        {
            return None;
        }
        // The folder the Allow enrolled, still listed, and both the allowed file and the file
        // now there inside it.
        let now = self.dev_folder_for(path)?;
        if !same_path(&now, enrolled) || !path_within(enrolled, &b.exe_path) {
            return None;
        }
        Some(now)
    }
}

#[cfg(test)]
mod trusted_writer_tests {
    use super::*;

    #[test]
    fn only_the_trusted_installer_service_sid_is_trusted_of_the_service_sids() {
        let me = "S-1-5-21-1-2-3-1001";
        for ok in [me, "S-1-5-18", "S-1-5-32-544", "S-1-3-0", TRUSTED_INSTALLER] {
            assert!(trusted_writer(ok, me), "{ok}");
        }
        for bad in [
            "S-1-5-80-0",
            "S-1-5-80-1-2-3-4-5",
            "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478465",
            "S-1-1-0",
        ] {
            assert!(!trusted_writer(bad, me), "{bad}");
        }
    }
}
