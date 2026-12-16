// SPDX-License-Identifier: MIT
//! Product slice 5: data-driven discovery. The Modules page's **Found** card and **Add an app…**.
//!
//! Where apps come from, in this order:
//! 1. **Self-registration.** An app's installer writes `HKCU\Software\Hideout\Modules\<id>`; the
//!    key's default value (or a value named `Path`) is the folder that holds the app's
//!    `module.toml`, or the file itself. The manifest names the app, its version and its program;
//!    nothing here knows any app.
//! 2. **The fallback list** (`products.json`, read at run time by `find_installed`), for apps whose
//!    installers do not register themselves yet.
//! 3. **Browse**: the user picks an app's folder.
//!
//! Adding registers the app through the existing `--adopt` code ([`crate::adopt::run`]). It
//! writes no grant and starts nothing: the app then waits for the normal first-run Allow dialog,
//! which the page opens. Reads only; the machine (registry, files) and the folder picker are the
//! [`Machine`] and [`Picker`] traits, so every test runs on fakes and never touches the real
//! registry.
#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hideout_contract::module::{Context, Head, Kind, Module};
use hideout_registry::SetAside;

use crate::find_installed::{self, Found, Machine};

/// The registry key apps register under (below `HKCU`).
pub const MODULES_KEY: &str = r"Software\Hideout\Modules";

/// Every string the user sees from this feature.
pub mod words {
    pub const FOUND_TITLE: &str = "Found on this PC";
    pub const FOUND_BODY: &str =
        "Hideout can run these. Before one starts, you choose what it may do.";
    pub const ADD: &str = "Add";
    pub const ADD_AN_APP: &str = "Add an app\u{2026}";
    pub const ADD_TITLE: &str = "Add an app";
    pub const ADD_BODY: &str =
        "Choose the folder the app was installed in. Hideout looks there for the file that describes the app.";
    pub const NOT_NOW: &str = "Not now";
    pub const LIST_NOT_READ: &str =
        "The app was added, but the list couldn't be refreshed. Close Hideout and open it again.";
    pub const BROWSE: &str = "Browse\u{2026}";
    pub const CANCEL: &str = "Cancel";
    pub const NO_FILE: &str =
        "Hideout can't find the app here. Choose the folder the app was installed in.";
    // Each refusal ends with a next step that Browse can do from where it is shown.
    pub const NOT_READ: &str =
        "That app's file couldn't be read. Reinstall the app, then try again.";
    pub const NEEDS_NEWER: &str = "That app needs a newer Hideout. Update Hideout, then try again.";
    pub const NOT_ADDABLE: &str =
        "That app can't be added to Hideout. To add a different app, choose its folder.";
    /// Also shown when the folder is on this PC but the app it names is on another drive.
    pub const NOT_THIS_PC: &str =
        "Hideout adds apps only from this PC's own drive. Choose a folder there.";
    /// The folder is one Hideout keeps for its own files (the hub's folder, or a program inside it).
    pub const INSIDE_HUB: &str =
        "Hideout keeps that folder for its own files. Choose the folder the app was installed in.";
    pub fn already(name: &str) -> String {
        format!("{name} is already in Hideout.")
    }
    /// A Remove that found the app added again.
    pub fn added_again(name: &str) -> String {
        format!(
            "{name} was added again while Hideout was removing it, so it's still in Hideout. To \
             remove it, choose Remove from Hideout in its row's menu."
        )
    }
    /// The program the app's file names is not there.
    pub fn program_missing(name: &str) -> String {
        format!("The app file for {name} is missing. Reinstall it, then try again.")
    }
    /// Anything else that went wrong while adding (the raw reason goes to the log).
    pub fn not_saved(name: &str) -> String {
        format!("Hideout couldn't save {name}. Try again.")
    }
    /// The row line of a dev-folder app whose own file can't be read.
    pub fn app_file_unreadable(folder: &str, why: &str) -> String {
        format!("Its app file in {folder} can't be read: {why}. Fix it, then press Build.")
    }
    /// The row line of a dev-folder app whose own file reads but can't be used as it is.
    pub fn app_file_unusable(folder: &str, why: &str) -> String {
        format!("Its app file in {folder} can't be used: {why}. Fix it, then press Build.")
    }
    /// The row line of a dev-folder app whose own file names a program not built yet.
    pub fn app_file_no_program(folder: &str) -> String {
        format!(
            "Its app file in {folder} names a program that isn't there. Press Build, then \
             press Update in Hideout."
        )
    }
    /// The row line of a dev-folder app whose own file is for a newer Hideout.
    pub const APP_FILE_NEEDS_NEWER: &str =
        "Its app file needs a newer Hideout. Update Hideout, then press Update in Hideout.";

    /// After a running dev-folder app was updated and started again.
    pub fn updated_restarted(name: Option<&str>) -> String {
        format!(
            "{} Hideout restarted it.",
            updated_after(name, false, false)
        )
    }

    /// The app's file changed between the look and the add.
    pub fn changed(name: &str) -> String {
        format!("{name} changed while Hideout was adding it. Try again.")
    }
    pub fn added(name: &str) -> String {
        format!("Added {name}. Choose what it may do.")
    }
    /// After **Update in Hideout** on a changed app: it was not added, it was updated.
    pub fn updated(name: &str) -> String {
        format!("Updated {name}. Choose what it may do.")
    }
    /// The note after **Update in Hideout**: what happened, and whether the app is off and why.
    /// `waits` is true when something needs the user's choice (the Allow dialog opens for it).
    pub fn updated_after(name: Option<&str>, was_running: bool, waits: bool) -> String {
        let name = name.unwrap_or("the app");
        match (was_running, waits) {
            (true, true) => {
                format!("Updated {name}. It stays off until you choose what it may do.")
            }
            (false, true) => format!("Updated {name}. Choose what it may do."),
            (false, false) => format!("Updated {name}."),
            (true, false) => format!("Updated {name}. It's off until you turn it on."),
        }
    }
    /// Added to the update note of an app with a page, when secrets saved before won't be
    /// used.
    pub const SECRETS_BEFORE_PAGE: &str = " Hideout can't be sure it's the same app (for \
        example, an update put it in a new folder), so it won't use secrets saved before. If \
        you saved any: once it's on, choose Open on its row, then enter them again under \
        Settings. If you go back to the earlier one, you'll need to enter them again.";
    /// The same for an app with no page of its own in Hideout.
    pub fn secrets_before_no_page(name: Option<&str>) -> String {
        let name = name.unwrap_or("the app");
        format!(
            " Hideout can't be sure it's the same app (for example, an update put it in a new \
             folder), so it won't use secrets saved before. If you saved any, set them up again \
             in {name}. If you go back to the earlier one, you'll need to enter them again."
        )
    }
    /// The same when the new app file declares no secrets and the one before it did.
    pub const SECRETS_BEFORE_NONE: &str = " Hideout can't be sure it's the same app (for \
        example, an update put it in a new folder), so it won't use secrets saved before. If \
        you saved any and you go back to the earlier one, you'll need to enter them again.";
    /// An add refused because secrets saved earlier under the id couldn't be set aside.
    pub fn not_set_aside_add(name: &str) -> String {
        format!(
            "Hideout couldn't set aside any secrets saved earlier for {name}, so it didn't add \
             it. Try again. If this keeps happening, restart the PC, then try again."
        )
    }
    /// The same for an update.
    pub fn not_set_aside_update(name: &str) -> String {
        format!(
            "Hideout couldn't set aside secrets saved earlier for {name}, so it didn't update \
             it. Choose Update in Hideout to try again, then enter its secrets again. If you \
             keep the earlier one, enter any it says aren't saved. If updating keeps failing, \
             restart the PC, then try again. You can also choose Remove from Hideout in its \
             row's menu. It tries to delete the saved secrets, but some may stay on this PC. \
             Then add the app again."
        )
    }
    /// An add refused because the list of apps couldn't be saved once the secrets saved
    /// earlier under the id were set aside.
    pub fn aside_not_saved_add(name: &str) -> String {
        format!(
            "Hideout couldn't save its list of apps, so it didn't add {name}. Secrets saved \
             earlier for it may have been set aside. Try again, then enter its secrets again. \
             If this keeps happening, restart the PC, then try again."
        )
    }
    /// The same for an update.
    pub fn aside_not_saved_update(name: &str) -> String {
        format!(
            "Hideout couldn't save its list of apps, so it didn't update {name}. Secrets saved \
             earlier for it may have been set aside. Choose Update in Hideout to try again, \
             then enter its secrets again. If you keep the earlier one, enter any it says \
             aren't saved. If updating keeps failing, restart the PC, then try again."
        )
    }
    /// [`changed`] once setting aside secrets saved earlier under the id was tried. It does
    /// not claim the app wasn't added: removing a new record is best-effort.
    pub fn changed_aside_add(name: &str) -> String {
        format!(
            "{name} changed while Hideout was adding it. Secrets saved earlier for it may have \
             been set aside. Try again, then enter its secrets again."
        )
    }
    /// The same for an update.
    pub fn changed_aside_update(name: &str) -> String {
        format!(
            "{name} changed while Hideout was updating it. Secrets saved earlier for it may \
             have been set aside. Choose Update in Hideout to try again, then enter its secrets \
             again."
        )
    }
    /// The line for one found app.
    pub fn found_line(name: &str, version: &str) -> String {
        if version.is_empty() {
            name.to_string()
        } else {
            format!("{name} {version}")
        }
    }
    /// The Found card's line for a changed app Hideout holds: the new version and what Hideout
    /// has. Without the held version only the new one shows, never a made-up one; the same
    /// version (only the program changed) says so in the state words.
    pub fn update_line(name: &str, version: &str, held: &str) -> String {
        if held.is_empty() {
            found_line(name, version)
        } else if held == version {
            format!(
                "{} \u{b7} {}",
                found_line(name, version),
                hideout_supervisor::words::CHANGED_SINCE_ADDED
            )
        } else {
            format!("{} \u{b7} you have {held}", found_line(name, version))
        }
    }
    pub fn update_hover(name: &str, folder: &str) -> String {
        format!("Update {name} in Hideout. Found in {folder}")
    }
    /// The card's line for an older file than the one Hideout holds (#1440).
    pub fn older_line(name: &str, version: &str, held: &str) -> String {
        format!(
            "{} \u{b7} older than your {held}",
            found_line(name, version)
        )
    }
    pub fn go_back_hover(name: &str, version: &str, folder: &str) -> String {
        format!("Go back to {name} {version}. Found in {folder}")
    }
    /// The note after a go back (an older file registered), with the same endings as
    /// [`updated_after`].
    pub fn went_back_after(
        name: Option<&str>,
        version: &str,
        was_running: bool,
        waits: bool,
    ) -> String {
        let n = name.unwrap_or("the app");
        let head = if version.is_empty() {
            format!("Went back to {n}.")
        } else {
            format!("Went back to {n} {version}.")
        };
        let tail = updated_after(Some(n), was_running, waits);
        let tail = tail
            .strip_prefix(&format!("Updated {n}."))
            .unwrap_or_default();
        format!("{head}{tail}")
    }
    /// Card line 2 while the app runs.
    pub const TURN_OFF_TO_UPDATE: &str = "Turn it off, then update.";
    pub const TURN_OFF_TO_GO_BACK: &str = "Turn it off, then go back.";
    /// Card line 2 right after a Turn off from the card, once the app is off.
    pub const READY_TO_UPDATE: &str = "Off. Ready to update.";
    /// The disabled button while the app turns off.
    pub const TURNING_OFF_BUTTON: &str = "Turning off\u{2026}";
    /// The disabled button while the update runs.
    pub const UPDATING_BUTTON: &str = "Updating\u{2026}";
    /// The longest a line with a limit may be.
    pub const LINE_LIMIT: usize = 64;

    /// `make(name)` with the name cut by an ellipsis until the line fits [`LINE_LIMIT`].
    pub fn fit(name: &str, make: impl Fn(&str) -> String) -> String {
        let mut n: Vec<char> = name.chars().collect();
        let mut cut = false;
        loop {
            let shown: String = n.iter().collect();
            let line = make(&if cut {
                format!("{shown}\u{2026}")
            } else {
                shown
            });
            if line.len() <= LINE_LIMIT || n.is_empty() {
                return line;
            }
            n.pop();
            cut = true;
        }
    }
    pub fn turning_off(name: &str) -> String {
        fit(name, |n| format!("Turning off {n}\u{2026}"))
    }
    pub fn earlier_blocks_update(name: &str) -> String {
        fit(name, |n| {
            format!("{n} may still be running. Restart the PC, then update.")
        })
    }
    pub fn still_running(name: &str) -> String {
        fit(name, |n| {
            format!("{n} is still running. Close it, then update.")
        })
    }
    pub fn restarting_wait(name: &str) -> String {
        fit(name, |n| {
            format!("{n} is restarting. Update when it's done.")
        })
    }
    pub fn add_hover(name: &str, folder: &str) -> String {
        format!("Add {name} to Hideout. Found in {folder}")
    }
}

/// What the page's facts say about whether a found app may be updated now (#1439).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Gate {
    /// Off (or never started): Update may run. `ready` after a Turn off from the card.
    Off { ready: bool },
    /// Running: the card offers Turn off.
    Running,
    /// Turning off, restarting or updating: the line, and a disabled button when there is one.
    Busy(Option<String>, Option<&'static str>),
    /// An earlier copy may run: the line, no button.
    Blocked(String),
}

/// What the Found card draws for one app under a [`Gate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardView {
    /// Line 2: one Status/Polite node whose label is this text.
    pub line2: Option<String>,
    pub button: Option<CardButton>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardButton {
    /// The visible text, and the accessible name.
    pub label: String,
    pub enabled: bool,
    /// Pressing it turns the app off (not update).
    pub turn_off: bool,
}

/// Where a found app's registration comes from.
#[derive(Clone, Debug)]
pub enum Origin {
    /// A folder with the app's own `module.toml` (self-registered or browsed to).
    Folder(PathBuf),
    /// A fallback-list product, with a manifest made from its template.
    Product(Found),
}

/// An app Hideout could add.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub id: String,
    pub name: String,
    pub version: String,
    pub origin: Origin,
    /// The program the app's file names (the card is not offered when it is gone).
    pub program: Option<PathBuf>,
    /// The manifest text that was read and validated (folder origin). It is what gets
    /// registered: the add stages exactly this text, never a second read of the folder.
    pub text: Option<String>,
    /// Set when the app is already in Hideout (added from a file) and the file now names another
    /// version or program: the version Hideout holds. The card then offers the update.
    pub update_of: Option<String>,
    /// The file is an older version than the one Hideout holds (both parse): go-back words.
    pub older: bool,
}

impl Candidate {
    /// The card's button: **Add**, or **Update in Hideout** for a changed app Hideout holds.
    pub fn button(&self) -> String {
        if self.older && !self.version.is_empty() {
            hideout_supervisor::words::go_back(&self.version)
        } else if self.update_of.is_some() {
            find_installed::Row::NeedsRefresh
                .button(&self.name)
                .unwrap_or_else(|| words::ADD.to_string())
        } else {
            words::ADD.to_string()
        }
    }

    /// The card's second line and button under `gate`. A new app (not an update) ignores it.
    pub fn card(&self, gate: &Gate) -> CardView {
        let btn = |label: String, enabled: bool, turn_off: bool| CardButton {
            label,
            enabled,
            turn_off,
        };
        if self.update_of.is_none() {
            return CardView {
                line2: None,
                button: Some(btn(self.button(), true, false)),
            };
        }
        match gate {
            Gate::Off { ready } => CardView {
                line2: ready.then(|| words::READY_TO_UPDATE.to_string()),
                button: Some(btn(self.button(), true, false)),
            },
            Gate::Running => CardView {
                line2: Some(
                    if self.older {
                        words::TURN_OFF_TO_GO_BACK
                    } else {
                        words::TURN_OFF_TO_UPDATE
                    }
                    .to_string(),
                ),
                button: Some(btn(
                    hideout_shell::modules_list::TURN_OFF.to_string(),
                    true,
                    true,
                )),
            },
            Gate::Busy(line, label) => CardView {
                line2: line.clone(),
                button: label.map(|l| btn(l.to_string(), false, false)),
            },
            Gate::Blocked(line) => CardView {
                line2: Some(line.clone()),
                button: None,
            },
        }
    }

    /// The Found card's line: the plain one for a new app, the held version too for an update.
    pub fn line(&self) -> String {
        match &self.update_of {
            Some(held) if self.older && !held.is_empty() => {
                words::older_line(&self.name, &self.version, held)
            }
            Some(held) => words::update_line(&self.name, &self.version, held),
            None => words::found_line(&self.name, &self.version),
        }
    }

    /// The Found card's hover for the button.
    pub fn hover(&self) -> String {
        if self.older && !self.version.is_empty() {
            words::go_back_hover(&self.name, &self.version, &self.folder())
        } else if self.update_of.is_some() {
            words::update_hover(&self.name, &self.folder())
        } else {
            words::add_hover(&self.name, &self.folder())
        }
    }

    /// The Apps page's row line for a changed app Hideout holds (none for a new one). The model
    /// carries it; the page's row draws the same [`find_installed::Row`] words.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn row_line(&self) -> Option<String> {
        self.update_of
            .is_some()
            .then(|| find_installed::Row::NeedsRefresh.line(&self.name))
    }

    /// The folder the app was found in, for the card's detail line.
    pub fn folder(&self) -> String {
        let p = match &self.origin {
            Origin::Folder(f) => Some(f.clone()),
            Origin::Product(f) => f
                .folder
                .clone()
                .or_else(|| f.exe.parent().map(Path::to_path_buf)),
        };
        p.map(|p| p.display().to_string()).unwrap_or_default()
    }
}

/// Text a registrant controls, as the card shows it: no control characters, at most 64
/// characters.
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(64)
        .collect()
}

/// The folder picker (a trait so tests choose without a window).
pub trait Picker {
    /// The folder the user chose, or `None` when cancelled.
    fn pick_folder(&self) -> Option<PathBuf>;
}

/// An absolute, local path: never relative, never UNC.
fn is_local(p: &Path) -> bool {
    let s = p.to_string_lossy();
    p.is_absolute() && !s.starts_with(r"\\") && !s.starts_with("//")
}

fn is_manifest_file(p: &Path) -> bool {
    p.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("module.toml"))
}

/// Whether an app file asks for a newer Hideout than this one. Not every `manifest.hub` error
/// does: a file that declares too old a version for what it uses fails with it too.
fn needs_newer(text: &str) -> bool {
    Head::parse(text).is_ok_and(|h| h.needs_newer_hub())
}

/// The app described by the manifest in `at`: the folder, the manifest file, or a folder with
/// the manifest one level down in `hideout\`. Plain-words error when it is not an addable app.
pub fn from_folder(m: &dyn Machine, home: &Path, at: &Path) -> Result<Candidate, String> {
    // Local fixed drives only. Checked on the text first (no disk access, so a dead network
    // drive can't stall the page), then on the canonical path, which is what is read and added.
    if !is_local(at) || !m.is_local_fixed(at) {
        return Err(words::NOT_THIS_PC.into());
    }
    let at = m.canonical(at).ok_or_else(|| words::NO_FILE.to_string())?;
    if !is_local(&at) || !m.is_local_fixed(&at) {
        return Err(words::NOT_THIS_PC.into());
    }
    let folder = if is_manifest_file(&at) {
        at.parent().map(Path::to_path_buf).unwrap_or_default()
    } else {
        at
    };
    let (folder, text) = [folder.clone(), folder.join("hideout")]
        .into_iter()
        .find_map(|f| m.read_text(&f.join("module.toml")).map(|t| (f, t)))
        .ok_or_else(|| words::NO_FILE.to_string())?;
    // An app file being added: a `service` one may declare `[[launch]]` (§3).
    let module = Module::parse(&text, &Context::app_file()).map_err(|_| {
        if needs_newer(&text) {
            words::NEEDS_NEWER.to_string()
        } else {
            words::NOT_READ.to_string()
        }
    })?;
    let program = match module.kind {
        Kind::Adopted => {
            let program = module
                .run
                .as_ref()
                .and_then(|r| r.first())
                .map(|r| folder.join(r));
            // The program is on a local fixed drive too (text and drive type, then resolved).
            match program {
                Some(p) => Some(
                    find_installed::local_path(m, &p)
                        .ok_or_else(|| words::NOT_THIS_PC.to_string())?,
                ),
                None => None,
            }
        }
        Kind::Service => Some(service_program(m, home, &folder, &module)?),
        _ => return Err(words::NOT_ADDABLE.into()),
    };
    Ok(Candidate {
        text: Some(text),
        id: module.id,
        name: clean(&module.name),
        version: clean(&module.version),
        origin: Origin::Folder(folder),
        program,
        update_of: None,
        older: false,
    })
}

/// Whether `p` is `base` or below it (component by component; ASCII case only, so a look-alike
/// letter in a folder name never counts as the same folder).
fn inside(p: &Path, base: &Path) -> bool {
    let parts = |x: &Path| -> Vec<String> {
        x.components()
            .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
            .collect()
    };
    let (p, base) = (parts(p), parts(base));
    p.len() >= base.len() && p[..base.len()] == base[..]
}

/// The program of a `service` app file in `folder`, as an absolute canonical path. In this
/// order: the folder is not Hideout's own (`<home>` or below); `run[0]` is a plain relative name
/// (the contract's stays-inside rule, enforced by the parse and checked again here: no `..`,
/// root or drive); it is joined to the folder, resolved, and must be on a local fixed drive;
/// the resolved program must still be below the folder (a link that leads out is refused).
fn service_program(
    m: &dyn Machine,
    home: &Path,
    folder: &Path,
    module: &Module,
) -> Result<PathBuf, String> {
    // The whole hub folder, resolved: its installed apps, records and settings are its own.
    let hub = m.canonical(home).unwrap_or_else(|| home.to_path_buf());
    if inside(folder, &hub) {
        return Err(words::INSIDE_HUB.into());
    }
    let run0 = module
        .run
        .as_ref()
        .and_then(|r| r.first())
        .ok_or_else(|| words::NOT_READ.to_string())?;
    let plain = Path::new(run0)
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)));
    if !plain {
        return Err(words::NOT_ADDABLE.into());
    }
    let exe = find_installed::local_path(m, &folder.join(run0))
        .ok_or_else(|| words::NOT_THIS_PC.to_string())?;
    if exe.as_path() == folder || !inside(&exe, folder) {
        return Err(words::NOT_ADDABLE.into());
    }
    // A folder above the hub's must not name a program the hub installed (its hash would look
    // genuine under an id and permissions the file made up).
    if inside(&exe, &hub) {
        return Err(words::INSIDE_HUB.into());
    }
    // Behind a link inside the folder (an Arete `venv` junction) the program stays named by
    // the path the app file gives, so a rebuild behind the link is the same program.
    let declared = m
        .declared_exe(&folder.join(run0), folder)
        .filter(|d| d.is_absolute() && m.is_local_fixed(d) && m.is_file(d));
    Ok(declared.unwrap_or(exe))
}

/// Replaces the program of a `run` array, keeping the spacing around it.
fn put_program(run: &mut toml_edit::Array, exe: &str) {
    let mut program = toml_edit::Value::from(exe);
    if let Some(was) = run.get(0) {
        *program.decor_mut() = was.decor().clone();
        run.replace_formatted(0, program);
    }
}

/// A `service` app file as an `adopted` one: the same text with only `kind`, `run[0]` and the
/// `run[0]` of each `[[launch]]` entry rewritten (all = `exe`). A table edit, so every other
/// byte, comment and key stays. An entry whose `run[0]` isn't the file's own, as text, is
/// refused: nothing but the app's own program is ever written.
fn adopted_text(text: &str, exe: &Path) -> Result<String, String> {
    let exe = exe
        .to_str()
        .ok_or_else(|| "the program's path is not text".to_string())?;
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("module.toml: {e}"))?;
    let kind = doc
        .get_mut("kind")
        .and_then(toml_edit::Item::as_value_mut)
        .ok_or("module.toml: no kind")?;
    let decor = kind.decor().clone();
    *kind = toml_edit::Value::from("adopted");
    *kind.decor_mut() = decor;
    let run = doc
        .get_mut("run")
        .and_then(toml_edit::Item::as_array_mut)
        .ok_or("module.toml: no run")?;
    let own = run
        .get(0)
        .and_then(toml_edit::Value::as_str)
        .ok_or("module.toml: run is empty")?
        .to_string();
    put_program(run, exe);
    let rewrite = |run: Option<&mut toml_edit::Array>| -> Result<(), String> {
        match run {
            Some(run) if run.get(0).and_then(toml_edit::Value::as_str) == Some(own.as_str()) => {
                put_program(run, exe);
                Ok(())
            }
            _ => Err("module.toml: a launch doesn't start the app's own program".into()),
        }
    };
    match doc.get_mut("launch") {
        None => {}
        // `[[launch]]` tables.
        Some(toml_edit::Item::ArrayOfTables(entries)) => {
            for entry in entries.iter_mut() {
                rewrite(entry.get_mut("run").and_then(toml_edit::Item::as_array_mut))?;
            }
        }
        // `launch = [{ ... }]`.
        Some(toml_edit::Item::Value(toml_edit::Value::Array(entries))) => {
            for entry in entries.iter_mut() {
                rewrite(
                    entry
                        .as_inline_table_mut()
                        .and_then(|t| t.get_mut("run"))
                        .and_then(toml_edit::Value::as_array_mut),
                )?;
            }
        }
        Some(_) => return Err("module.toml: launch is not a list".into()),
    }
    Ok(doc.to_string())
}

/// Whether `staged` parses to `was` with only `kind = adopted`, `run[0] = exe` and, in each
/// `[[launch]]` entry that started the file's own `run[0]`, `run[0] = exe` changed.
fn same_but_adopted(was: &Module, staged: &str, exe: Option<&Path>) -> bool {
    let (Some(exe), Some(run)) = (exe.and_then(Path::to_str), was.run.as_ref()) else {
        return false;
    };
    let mut want = was.clone();
    want.kind = Kind::Adopted;
    let mut run = run.clone();
    let Some(own) = run.first().cloned() else {
        return false;
    };
    for launch in &mut want.launches {
        match launch.run.first_mut() {
            Some(program) if *program == own => *program = exe.to_string(),
            _ => return false,
        }
    }
    run[0] = exe.to_string();
    want.run = Some(run);
    Module::parse(staged, &Context::default()).is_ok_and(|got| got == want)
}

/// The most apps read from the folder next to Hideout.
const BESIDE_CAP: usize = 32;

/// Apps shipped next to Hideout: `<folder of hideout.exe>\apps\<x>\module.toml`, one level,
/// read-only, the first [`BESIDE_CAP`] folders by name. Each goes through [`from_folder`]; then
/// the canonical folder and the canonical program must both be below the canonical `apps`
/// folder (a link that leads out is skipped), the id must be new (not in `installed`, not in
/// `found`, not twice here), and the program must exist. Anything else is skipped silently.
/// An id Hideout already holds (added from a file) is offered again as an update when the file's
/// version or program differs from the record ([`registered_adopted`]).
fn beside_hideout(
    m: &dyn Machine,
    home: &Path,
    installed: &[String],
    found: &[Candidate],
) -> Vec<Candidate> {
    let Some(exe_dir) = m.hub_exe_dir() else {
        return Vec::new();
    };
    let Some(root) = find_installed::local_path(m, &exe_dir.join("apps")) else {
        return Vec::new();
    };
    let mut subs = m.sub_folders(&root);
    subs.sort_by_key(|p| {
        p.file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    });
    let mut out: Vec<Candidate> = Vec::new();
    for sub in subs.into_iter().take(BESIDE_CAP) {
        let mut c = match from_folder(m, home, &sub.join("module.toml")) {
            Ok(c) => c,
            Err(why) => {
                log::debug!("discover: {}: {why}", sub.display());
                continue;
            }
        };
        let (Origin::Folder(folder), Some(program)) = (&c.origin.clone(), &c.program.clone())
        else {
            continue;
        };
        // The program must sit in this entry's own folder: one entry cannot name another's.
        if !inside(folder, &root) || !inside(program, folder) {
            log::debug!("discover: {}: leads out of the apps folder; skipped", c.id);
            continue;
        }
        let again = found.iter().any(|f| f.id == c.id) || out.iter().any(|f| f.id == c.id);
        if again || !m.is_file(program) {
            continue;
        }
        if installed.contains(&c.id) {
            // Held already: only a changed file added by hand (never a catalog install) is
            // offered, as an update.
            let Some(held) = registered_adopted(home, &c.id) else {
                continue;
            };
            let same_program = held
                .run0
                .as_deref()
                .and_then(|r| find_installed::local_path(m, Path::new(r)))
                .is_some_and(|r| inside(&r, program) && inside(program, &r));
            if held.version == c.version && same_program {
                continue;
            }
            c.older = is_older(&c.version, &held.version);
            c.update_of = Some(held.version);
        }
        out.push(c);
    }
    out
}

/// Whether `new` is an older version than `held`: only when both parse, never from a guess.
pub fn is_older(new: &str, held: &str) -> bool {
    use hideout_supervisor::attest::semver_triple;
    matches!((semver_triple(new), semver_triple(held)), (Some(n), Some(h)) if n < h)
}

/// What Hideout holds for an app added from a file.
struct Held {
    /// The version, as shown (the same cleaning as the file's).
    version: String,
    /// The first word of `run` in the record's own copy of the file.
    run0: Option<String>,
}

/// The record of `id` when it is an adopted one (a catalog install is not touched), else none.
fn registered_adopted(home: &Path, id: &str) -> Option<Held> {
    let reg = hideout_registry::Registry::open_from_env(home).ok()?;
    let e = reg.inventory.modules.get(id)?;
    if e.source != hideout_registry::inventory::ADOPTED {
        return None;
    }
    Some(Held {
        version: clean(&e.version),
        run0: reg
            .manifest(id)
            .and_then(|m| m.run)
            .and_then(|r| r.first().cloned()),
    })
}

/// The press-time look (#1439): whether the app's program, the new one or the one Hideout
/// holds, is running right now. Looked at once, by the program's path; nothing polls.
pub fn program_runs(m: &dyn Machine, home: &Path, c: &Candidate) -> bool {
    let held = registered_adopted(home, &c.id)
        .and_then(|h| h.run0)
        .and_then(|r| find_installed::local_path(m, Path::new(&r)));
    c.program
        .iter()
        .chain(held.iter())
        .any(|p| m.program_runs(p))
}

/// The apps found on this PC that are not in Hideout yet (`installed` = the ids it already has):
/// self-registered ones first, then apps next to Hideout (an app Hideout holds comes again when
/// its file changed), then fallback-list products they did not already cover.
pub fn discover(m: &dyn Machine, home: &Path, installed: &[String]) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    for sub in m.registry_subkeys(MODULES_KEY) {
        let key = format!(r"{MODULES_KEY}\{sub}");
        let Some(path) = m
            .registry_string(&key, "")
            .or_else(|| m.registry_string(&key, "Path"))
        else {
            continue;
        };
        match from_folder(m, home, Path::new(&path)) {
            // The key names the app; a manifest for another id is not that key's app.
            // An app whose program is gone is not offered: there is nothing to add.
            Ok(c) if c.id == sub && c.program.as_deref().is_some_and(|p| m.is_file(p)) => {
                out.push(c)
            }
            Ok(c) if c.id == sub => log::info!("discover: {}: its program is gone", c.id),
            Ok(c) => log::warn!(
                "discover: key {sub} points at an app file for {}; skipped",
                c.id
            ),
            Err(why) => log::warn!("discover: key {sub}: {why}"),
        }
    }
    for c in beside_hideout(m, home, installed, &out) {
        out.push(c);
    }
    for p in find_installed::products() {
        if out.iter().any(|c| c.id == p.id) {
            continue;
        }
        // One row for the one app: once it is found, or added, under its new name, the earlier
        // name is not offered beside it.
        if hideout_contract::module::earlier_id("thicket") == Some(p.id.as_str())
            && (out.iter().any(|c| c.id == "thicket") || installed.iter().any(|i| i == "thicket"))
        {
            continue;
        }
        if let Some(f) = find_installed::find(m, p) {
            out.push(Candidate {
                id: p.id.clone(),
                name: p.name.clone(),
                version: clean(&f.version),
                program: Some(f.exe.clone()),
                text: None,
                update_of: None,
                older: false,
                origin: Origin::Product(f),
            });
        }
    }
    out.retain(|c| c.update_of.is_some() || !installed.contains(&c.id));
    out.sort_by_key(|c| c.name.to_lowercase());
    out
}

/// Registers `c` in the hub folder `home` (the `--adopt` code; no grant, nothing started).
/// Returns the app's id. What the user saw is what is registered: the folder is read again
/// first and must still name the same app, and the id the adopt code registered must be the
/// card's. A failure is one plain sentence; the raw reason goes to the log. `set_aside` is how
/// the secrets saved earlier under the id are set aside when the app is not the one listed.
pub fn add(
    m: &dyn Machine,
    home: &Path,
    staging: &Path,
    c: &Candidate,
    now: &str,
    set_aside: SetAside,
) -> Result<String, String> {
    // The ids that were registered before this call: a record of another id that the adopt code
    // makes is removed again, one that was there is never touched.
    let before: Option<Vec<String>> = hideout_registry::Registry::open_from_env(home)
        .ok()
        .map(|r| r.inventory.modules.keys().cloned().collect());
    // Whether setting earlier secrets aside was tried: a refusal after that says they may have
    // been.
    let tried = std::cell::Cell::new(false);
    let noted = |id: &str, keep: &str| {
        tried.set(true);
        set_aside(id, keep)
    };
    // The app is not as it was shown, found out once it was handed to the adopt code.
    let changed_late = || {
        if !tried.get() {
            words::changed(&c.name)
        } else if c.update_of.is_some() {
            words::changed_aside_update(&c.name)
        } else {
            words::changed_aside_add(&c.name)
        }
    };
    let done = match (&c.origin, &c.text) {
        (Origin::Folder(f), Some(text)) => {
            // Still the same file, byte for byte (name, program and permissions too)...
            match from_folder(m, home, f) {
                Ok(again)
                    if again.text.as_deref() == Some(text.as_str())
                        && again.program == c.program => {}
                _ => return Err(words::changed(&c.name)),
            }
            // A service app file is registered as adopted: only `kind` and the program change.
            let text = match Module::parse(text, &Context::app_file()) {
                Ok(module) if module.kind == Kind::Service => {
                    match c.program.as_deref().map(|p| adopted_text(text, p)) {
                        // The rewrite must read back as the same app: only the two keys moved.
                        Some(Ok(t)) if same_but_adopted(&module, &t, c.program.as_deref()) => t,
                        other => {
                            log::warn!("discover: {} not staged: {other:?}", c.id);
                            return Err(words::not_saved(&c.name));
                        }
                    }
                }
                _ => text.clone(),
            };
            // The id the user was shown is the id that gets registered.
            if !Module::parse(&text, &Context::default()).is_ok_and(|module| module.id == c.id) {
                log::warn!("discover: {}: the staged text names another id", c.id);
                return Err(words::changed(&c.name));
            }
            // ...and what is registered is the text the user was shown, staged and adopted
            // from there, so a swap after this point cannot reach the inventory.
            let dir = staging.join(format!("add-{}", c.id));
            // An earlier record of this id (and its grants) is not ours to drop on a failed check.
            let fresh = !hideout_registry::Registry::open_from_env(home)
                .is_ok_and(|r| r.inventory.modules.contains_key(&c.id));
            let staged = std::fs::create_dir_all(&dir)
                .and_then(|()| std::fs::write(dir.join("module.toml"), &text))
                .map_err(|e| format!("{}: {e}", dir.display()))
                .and_then(|()| crate::adopt::run(home, &dir, now, &noted));
            let _ = std::fs::remove_dir_all(&dir);
            // An update re-registered a record that had grants: check them now, whatever the
            // read-back below says, so no earlier Allow stays on a program it was not given for.
            if staged.is_ok() && c.update_of.is_some() {
                void_grants_after_update(home, &c.id, now);
            }
            // What the registry now holds must be the staged text, byte for byte.
            if staged.is_ok() && !registered_matches(home, &c.id, &text, fresh) {
                // The adopt code may have registered another id than the card's: that stray
                // record made by this call does not stay either.
                if let Ok(line) = &staged {
                    drop_stray(home, line, before.as_deref());
                }
                return Err(changed_late());
            }
            staged
        }
        (Origin::Folder(_), None) => return Err(words::changed(&c.name)),
        (Origin::Product(found), _) => {
            match find_installed::adopt(m, home, staging, found, now, &noted) {
                // Registered, but not the text that was staged: the same words as a changed file.
                Err(why) if why.ends_with(find_installed::SWAPPED) => {
                    log::warn!("discover: {} not added: {why}", c.id);
                    return Err(changed_late());
                }
                other => other,
            }
        }
    };
    match done {
        Ok(line) if line.starts_with(&format!("registered {} ", c.id)) => Ok(c.id.clone()),
        Ok(line) => {
            log::warn!(
                "discover: asked to add {} but the adopt code said: {line}",
                c.id
            );
            drop_stray(home, &line, before.as_deref());
            Err(changed_late())
        }
        Err(why) if why == crate::adopt::NOT_SET_ASIDE => {
            log::warn!("discover: {} not added: saved secrets not set aside", c.id);
            Err(if c.update_of.is_some() {
                words::not_set_aside_update(&c.name)
            } else {
                words::not_set_aside_add(&c.name)
            })
        }
        Err(why) if why == crate::adopt::ASIDE_NOT_SAVED => {
            log::warn!(
                "discover: {} not added: the list not saved after setting secrets aside",
                c.id
            );
            Err(if c.update_of.is_some() {
                words::aside_not_saved_update(&c.name)
            } else {
                words::aside_not_saved_add(&c.name)
            })
        }
        Err(why) => {
            log::warn!("discover: {} not added: {why}", c.id);
            let gone = c.program.as_deref().is_some_and(|p| !m.is_file(p));
            Err(if gone {
                words::program_missing(&c.name)
            } else {
                words::not_saved(&c.name)
            })
        }
    }
}

/// The adopt code answered with another id than the card's: that record is removed again when
/// it was not there before the call (`before`; unknown = nothing is removed). A record that
/// existed is never dropped.
pub(crate) fn drop_stray(home: &Path, line: &str, before: Option<&[String]>) {
    let Some(other) = line
        .strip_prefix("registered ")
        .and_then(|r| r.split(' ').next())
    else {
        return;
    };
    if before.is_none_or(|b| b.iter().any(|i| i == other)) {
        return;
    }
    if let Ok(mut reg) = hideout_registry::Registry::open_from_env(home) {
        let _ = reg.remove(other);
    }
}

/// After an update the user's earlier Allow does not carry: the registry keeps the record's
/// grants over a re-register but binds them to the program's path and hash, so this runs the
/// same check the hub runs at every turn on and launch ([`void_if_changed`]) now. A changed
/// program sends the grants back to pending (the Allow is asked again); only a follow-folder
/// choice the user made themselves keeps one. A failure is logged and leaves the launch-time
/// check as the guard.
///
/// [`void_if_changed`]: hideout_registry::Registry::void_if_changed
fn void_grants_after_update(home: &Path, id: &str, now: &str) {
    match hideout_registry::Registry::open_from_env(home) {
        Ok(mut reg) => {
            if let Err(e) = reg.void_if_changed(id, now) {
                log::warn!("discover: {id}: grants not checked after the update: {e}");
            }
        }
        Err(e) => log::warn!("discover: {id}: grants not checked after the update: {e}"),
    }
}

/// Reads the registry's own copy of `id`'s manifest and requires it to equal `staged`. When it
/// does not (or can't be read) this is `false`, and when the record is `fresh` (this add made
/// it) it is removed: unregistered, with any grants; the app's own files are never touched. A
/// record that was there before the add is left alone.
pub(crate) fn registered_matches(home: &Path, id: &str, staged: &str, fresh: bool) -> bool {
    let Ok(mut reg) = hideout_registry::Registry::open_from_env(home) else {
        return false;
    };
    let same = reg
        .inventory
        .modules
        .get(id)
        .map(|e| reg.module_dir(id, &e.version).join("module.toml"))
        .and_then(|p| std::fs::read(p).ok())
        .is_some_and(|b| b == staged.as_bytes());
    if !same {
        log::warn!("discover: {id}: the registered file is not the staged one (fresh: {fresh})");
        if fresh {
            let _ = reg.remove(id);
        }
    }
    same
}

/// A dev-folder app's own file, held against Hideout's copy of it ([`dev_file`]).
#[derive(Clone, Debug)]
pub enum DevFile {
    /// It differs and can be added: what **Update in Hideout** registers.
    Changed(Box<Candidate>),
    /// It differs and can't be used: the line for the app's row, plain text.
    Unreadable(String),
}

/// The app file of the dev-folder app `id` as it is now, when it is not Hideout's copy; `None`
/// when it is the same, when `id` is not an app allowed from a dev folder now, or when no file
/// is found. The file is looked for from the program's folder up to the dev folder, never above
/// it. Reads only: nothing is registered or granted.
pub fn dev_file(m: &dyn Machine, home: &Path, id: &str) -> Option<DevFile> {
    let reg = hideout_registry::Registry::open_from_env(home).ok()?;
    let e = reg.inventory.modules.get(id)?;
    if e.source != hideout_registry::inventory::ADOPTED {
        return None;
    }
    let top = PathBuf::from(reg.dev_folder_of(id)?);
    let held = std::fs::read(reg.module_dir(id, &e.version).join("module.toml")).ok()?;
    let program = PathBuf::from(reg.manifest(id)?.run?.into_iter().next()?);
    if !program.is_absolute() {
        return None;
    }
    let mut broken = None;
    let folders = program.ancestors().skip(1);
    for dir in folders.take_while(|d| inside(d, &top)) {
        for at in [dir.to_path_buf(), dir.join("hideout")] {
            let Some(text) = m.read_text(&at.join("module.toml")) else {
                continue;
            };
            match Module::parse(&text, &Context::app_file()) {
                Ok(module) if module.id == id => {
                    return held_against(m, home, &top, &at, id, &e.version, &held);
                }
                Ok(_) => {}
                // Which app a file that can't be read is for is told by its `id`, when that
                // much can be read.
                Err(why) => {
                    let other = Head::parse(&text).is_ok_and(|h| h.id != id);
                    if !other && broken.is_none() {
                        broken = Some(if needs_newer(&text) {
                            DevFile::Unreadable(words::APP_FILE_NEEDS_NEWER.into())
                        } else {
                            unreadable(&at, &why.message)
                        });
                    }
                }
            }
        }
    }
    broken
}

/// [`dev_file`]'s answer for the app file in `at`: read as Add an app reads it, rewritten as
/// an add would register it, and compared with `held`.
fn held_against(
    m: &dyn Machine,
    home: &Path,
    top: &Path,
    at: &Path,
    id: &str,
    version: &str,
    held: &[u8],
) -> Option<DevFile> {
    let mut c = match from_folder(m, home, at) {
        Ok(c) => c,
        Err(why) => return Some(unusable(m, at, &why)),
    };
    let (Origin::Folder(folder), Some(text)) = (&c.origin, &c.text) else {
        return None;
    };
    // A link that leads out of the dev folder is not this app's file.
    if c.id != id || !inside(folder, top) {
        return None;
    }
    let service = Module::parse(text, &Context::app_file()).is_ok_and(|x| x.kind == Kind::Service);
    let would = match c.program.as_deref() {
        Some(p) if service => match adopted_text(text, p) {
            Ok(t) => t,
            // Add an app would refuse it too: the developer is told, not left without a line.
            Err(why) => {
                let why = why.trim_start_matches("module.toml: ");
                return Some(DevFile::Unreadable(words::app_file_unusable(
                    &shown_path(at),
                    &plain(why, 120),
                )));
            }
        },
        _ => text.clone(),
    };
    if would.as_bytes() == held {
        return None;
    }
    c.older = is_older(&c.version, version);
    c.update_of = Some(clean(version));
    Some(DevFile::Changed(Box::new(c)))
}

/// `s` as one line of plain text: no control or direction characters, at most `most` of the
/// rest.
fn plain(s: &str, most: usize) -> String {
    s.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{200b}'..='\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{2028}'
                        | '\u{2029}'
                        | '\u{061c}'
                        | '\u{feff}'
                )
        })
        .take(most)
        .collect()
}

/// A folder as a row line shows it: in the PC's own separators, however the app file wrote its
/// program's path, as plain text.
fn shown_path(folder: &Path) -> String {
    plain(
        &folder
            .components()
            .collect::<PathBuf>()
            .display()
            .to_string(),
        200,
    )
}

/// The line for an app file in `folder` that reads but that Add an app refuses (`why`, in its
/// Browse words): one next step for a row, never a Browse one.
fn unusable(m: &dyn Machine, folder: &Path, why: &str) -> DevFile {
    let at = shown_path(folder);
    // A program the file names that isn't there (not built yet, or renamed): build it.
    let missing = m
        .read_text(&folder.join("module.toml"))
        .and_then(|t| Module::parse(&t, &Context::app_file()).ok())
        .and_then(|module| module.run?.into_iter().next())
        .is_some_and(|run0| m.canonical(&folder.join(run0)).is_none());
    DevFile::Unreadable(if missing {
        words::app_file_no_program(&at)
    } else if why == words::INSIDE_HUB {
        words::app_file_unusable(&at, "its program is in Hideout's own folder")
    } else if why == words::NOT_THIS_PC {
        words::app_file_unusable(&at, "its program must be on this PC's own drive")
    } else {
        words::app_file_unusable(&at, "its program must be inside the app's folder")
    })
}

/// The line for an app file in `folder` that can't be read, with `why` cut to its first line.
fn unreadable(folder: &Path, why: &str) -> DevFile {
    let first = why.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    DevFile::Unreadable(words::app_file_unreadable(
        &shown_path(folder),
        plain(first, 120).trim().trim_end_matches('.'),
    ))
}

/// What the user is told after a click.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub text: String,
    /// A refusal (shown as a problem); otherwise information.
    pub error: bool,
    /// The id of the app the note is about, when it is true only while that app is on the Apps
    /// list: it goes when the app leaves the list (#1547).
    pub about: Option<String>,
}

impl Note {
    pub fn error(text: impl Into<String>) -> Note {
        Note {
            text: text.into(),
            error: true,
            about: None,
        }
    }
    pub fn info(text: impl Into<String>) -> Note {
        Note {
            text: text.into(),
            error: false,
            about: None,
        }
    }
    /// Information about the listed app `id`.
    pub fn about(id: impl Into<String>, text: impl Into<String>) -> Note {
        Note {
            about: Some(id.into()),
            ..Note::info(text)
        }
    }
}

/// What the Found card and Add an app… show, and the steps behind their buttons.
#[derive(Default)]
pub struct AddApp {
    pub found: Vec<Candidate>,
    /// The Add an app… box is open.
    pub adding: bool,
    /// The last thing to tell the user (a refusal, "already in Hideout", "Added ...").
    pub note: Option<Note>,
    /// Apps the user chose Not now on, until the next start.
    pub dismissed: Vec<String>,
    scanned_for: Option<Vec<String>>,
    /// Dev-folder apps whose own file differs from Hideout's copy, as of the last
    /// [`look`](AddApp::look). Never on the Found card.
    pub dev: BTreeMap<String, DevFile>,
    /// A running dev-folder app whose Update in Hideout waits for it to be off.
    pub update_after_off: Option<String>,
    /// That app's id and the app file text Update in Hideout was pressed for.
    pub pressed: Option<(String, String)>,
    /// Settled rebuilds to be used with no press once their app is not busy (slice 8b): the id
    /// and the app file text each was for.
    pub auto: Vec<(String, String)>,
    /// The app whose update, started with no press, waits for it to be off: it says nothing.
    pub auto_flow: Option<String>,
    /// The Apps page was drawn in the frame before this one, and in this one.
    pub on_screen: bool,
    pub drawn: bool,
}

impl AddApp {
    /// Looks again when what Hideout already holds changed since the last look, after an add
    /// (or `force`).
    /// A note about an app that is no longer held goes then.
    pub fn scan(&mut self, m: &dyn Machine, home: &Path, installed: &[String], force: bool) {
        if !force && self.scanned_for.as_deref() == Some(installed) {
            return;
        }
        let about = self.note.as_ref().and_then(|n| n.about.as_ref());
        if about.is_some_and(|id| !installed.contains(id)) {
            self.note = None;
        }
        self.found = discover(m, home, installed);
        self.scanned_for = Some(installed.to_vec());
    }

    /// Reads the own file of each of `ids` again ([`dev_file`]).
    pub fn look(&mut self, m: &dyn Machine, home: &Path, ids: &[String]) {
        for id in ids {
            match dev_file(m, home, id) {
                Some(f) => self.dev.insert(id.clone(), f),
                None => self.dev.remove(id),
            };
        }
    }

    /// The changed file there is to update `id` from: its own in a dev folder, else the one on
    /// the Found card.
    pub fn update_candidate(&self, id: &str) -> Option<&Candidate> {
        match self.dev.get(id) {
            Some(DevFile::Changed(c)) => Some(c),
            _ => self
                .found
                .iter()
                .find(|c| c.id == id && c.update_of.is_some()),
        }
    }

    /// **Add an app…**: opens the box (and looks again, in case an app was installed since).
    pub fn open_box(&mut self, m: &dyn Machine, home: &Path, installed: &[String]) {
        self.adding = true;
        self.note = None;
        self.scan(m, home, installed, true);
    }

    pub fn cancel(&mut self) {
        self.adding = false;
        self.note = None;
    }

    /// **Not now** on the Found card: hides these apps until the next start.
    pub fn dismiss(&mut self) {
        self.dismissed = self.found.iter().map(|c| c.id.clone()).collect();
        self.note = None;
    }

    /// The apps the card lists (the ones not dismissed).
    pub fn shown(&self) -> Vec<&Candidate> {
        self.found
            .iter()
            .filter(|c| !self.dismissed.contains(&c.id))
            .collect()
    }

    /// **Browse…**: the user picks a folder; an addable app there is registered. `Some(id)` when
    /// it was added (the page then opens its Allow dialog).
    #[allow(clippy::too_many_arguments)]
    pub fn browse(
        &mut self,
        m: &dyn Machine,
        picker: &dyn Picker,
        home: &Path,
        staging: &Path,
        installed: &[String],
        now: &str,
        set_aside: SetAside,
    ) -> Option<String> {
        let folder = picker.pick_folder()?;
        match from_folder(m, home, &folder) {
            Ok(c) if installed.contains(&c.id) => {
                self.note = Some(Note::about(&c.id, words::already(&c.name)));
                None
            }
            Ok(c) => self.register(m, home, staging, &c, now, set_aside),
            Err(why) => {
                self.note = Some(Note::error(why));
                None
            }
        }
    }

    /// **Add** on a found app (by its id).
    pub fn add_found(
        &mut self,
        m: &dyn Machine,
        id: &str,
        home: &Path,
        staging: &Path,
        now: &str,
        set_aside: SetAside,
    ) -> Option<String> {
        let c = self
            .update_candidate(id)
            .or_else(|| self.found.iter().find(|c| c.id == id))?
            .clone();
        self.register(m, home, staging, &c, now, set_aside)
    }

    fn register(
        &mut self,
        m: &dyn Machine,
        home: &Path,
        staging: &Path,
        c: &Candidate,
        now: &str,
        set_aside: SetAside,
    ) -> Option<String> {
        match add(m, home, staging, c, now, set_aside) {
            Ok(id) => {
                self.adding = false;
                self.found.retain(|f| f.id != id);
                self.dev.remove(&id);
                let said = if c.update_of.is_some() {
                    words::updated(&c.name)
                } else {
                    words::added(&c.name)
                };
                self.note = Some(Note::about(&id, said));
                // The app may leave the list again before the next look, which would then see
                // the same list as before this click: it reads again whatever it is given.
                self.scanned_for = None;
                Some(id)
            }
            Err(why) => {
                self.note = Some(Note::error(why));
                None
            }
        }
    }
}

#[cfg(windows)]
pub use ui::DiscoverUi;

#[cfg(windows)]
mod ui {
    use super::*;
    use hideout_shell::egui::{self, RichText};
    use hideout_shell::theme::Tokens;

    /// The Windows folder picker, modal to the hub window.
    pub struct ShellPicker;

    impl Picker for ShellPicker {
        fn pick_folder(&self) -> Option<PathBuf> {
            hideout_shell::pick_folder()
        }
    }

    /// The page's discovery part: the machine, the picker, the hub folder and the card state.
    pub struct DiscoverUi {
        pub machine: Box<dyn Machine>,
        pub picker: Box<dyn Picker>,
        pub home: PathBuf,
        pub state: AddApp,
        /// The Done card lists the found apps itself, so the Found card waits.
        pub quiet: bool,
        /// An Update on the Found card, waiting for the page: the page stops a running app,
        /// updates it and opens the Allow dialog (one path with the row's button).
        pub update_wanted: Option<String>,
        /// A Turn off on the Found card, waiting for the page (it asks the app to stop the way
        /// the row's Turn off does, and remembers the flow turned it off).
        pub turn_off_wanted: Option<String>,
        /// Sets the secrets saved earlier under an app's id aside, before an add or update
        /// registers another app under it (the running hub: through its router).
        pub set_aside: SetAsideBox,
    }

    /// An owned [`SetAside`], held by the page.
    pub type SetAsideBox = Box<dyn Fn(&str, &str) -> Result<(), String>>;

    enum Click {
        Add(String),
        TurnOff(String),
        OpenBox,
        Browse,
        Cancel,
        NotNow,
    }

    fn c(x: hideout_shell::theme::Rgb) -> egui::Color32 {
        egui::Color32::from_rgb(x.0, x.1, x.2)
    }

    impl DiscoverUi {
        pub fn new(home: PathBuf, set_aside: SetAsideBox) -> DiscoverUi {
            DiscoverUi {
                machine: find_installed::machine_for(&home, Box::new(find_installed::RealMachine)),
                picker: Box::new(ShellPicker),
                home,
                state: AddApp::default(),
                quiet: false,
                update_wanted: None,
                turn_off_wanted: None,
                set_aside,
            }
        }

        /// **Set up** on a found app from the Done card: the same step as the Found card's.
        pub fn set_up(&mut self, id: &str, _installed: &[String]) -> Option<String> {
            let now = hideout_registry::catalogs::now_utc();
            let staging = self.staging();
            self.state.add_found(
                self.machine.as_ref(),
                id,
                &self.home,
                &staging,
                &now,
                &*self.set_aside,
            )
        }

        fn staging(&self) -> PathBuf {
            // One folder per hub folder, so two hubs (or two tests) do not share a staging area.
            #[cfg(not(test))]
            let base = std::env::temp_dir();
            #[cfg(test)]
            let base = crate::scratch::temp_dir();
            base.join("hideout-adopt")
                .join(self.home.file_name().unwrap_or_default())
        }

        /// What the Found card's button does for `id`: an add registers it, an update asks the
        /// page (`update_wanted`) so that one path serves the card and the row.
        #[cfg(test)]
        pub(crate) fn card_add(&mut self, id: &str, installed: &[String]) -> Option<String> {
            self.act(Click::Add(id.to_string()), installed)
        }

        /// Carries out a click; `Some(id)` when an app was added.
        fn act(&mut self, click: Click, installed: &[String]) -> Option<String> {
            let now = hideout_registry::catalogs::now_utc();
            let staging = self.staging();
            match click {
                Click::Add(id)
                    if self
                        .state
                        .found
                        .iter()
                        .any(|c| c.id == id && c.update_of.is_some()) =>
                {
                    // An update is the page's: it stops the running app first.
                    self.update_wanted = Some(id);
                    None
                }
                Click::TurnOff(id) => {
                    self.turn_off_wanted = Some(id);
                    None
                }
                Click::Add(id) => self.state.add_found(
                    self.machine.as_ref(),
                    &id,
                    &self.home,
                    &staging,
                    &now,
                    &*self.set_aside,
                ),
                Click::OpenBox => {
                    self.state
                        .open_box(self.machine.as_ref(), &self.home, installed);
                    None
                }
                Click::Browse => self.state.browse(
                    self.machine.as_ref(),
                    self.picker.as_ref(),
                    &self.home,
                    &staging,
                    installed,
                    &now,
                    &*self.set_aside,
                ),
                Click::Cancel => {
                    self.state.cancel();
                    None
                }
                Click::NotNow => {
                    self.state.dismiss();
                    None
                }
            }
        }

        /// Draws the Found card and the Add an app… line above the rows. `Some(id)` when an app
        /// was added this frame: the page then opens its Allow dialog.
        pub fn ui(
            &mut self,
            ui: &mut egui::Ui,
            t: &Tokens,
            installed: &[String],
            gate: &dyn Fn(&str) -> Gate,
        ) -> Option<String> {
            self.state
                .scan(self.machine.as_ref(), &self.home, installed, false);
            let mut click = None;
            let shown: Vec<Candidate> = self.state.shown().into_iter().cloned().collect();
            // Esc, or the window's close button, is the box's Cancel.
            if self.state.adding && hideout_shell::dismiss::dismissed_taking_esc(ui.ctx()) {
                click = Some(Click::Cancel);
            }
            if !shown.is_empty() && !self.quiet {
                frame(ui, t, |ui| {
                    let head =
                        ui.label(RichText::new(words::FOUND_TITLE).strong().color(c(t.text)));
                    ui.ctx().accesskit_node_builder(head.id, |n| {
                        n.set_live(egui::accesskit::Live::Polite);
                    });
                    ui.label(RichText::new(words::FOUND_BODY).color(c(t.text_muted)));
                    ui.add_space(6.0);
                    for f in &shown {
                        let view = f.card(&gate(&f.id));
                        ui.push_id(("hub.found", &f.id), |ui| {
                            // The button column is laid out first and keeps its width; the
                            // text takes what is left and wraps. Where that leaves the text too
                            // little (a long name in a narrow window), the button goes under it.
                            let text = |ui: &mut egui::Ui| {
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(f.line()).color(c(t.text)));
                                    if let Some(l2) = &view.line2 {
                                        // One node: Status, polite, the label is the text.
                                        let n = ui.label(RichText::new(l2).color(c(t.text)));
                                        ui.ctx().accesskit_node_builder(n.id, |x| {
                                            x.set_role(egui::accesskit::Role::Status);
                                            x.set_live(egui::accesskit::Live::Polite);
                                            x.set_label(l2.as_str());
                                        });
                                    }
                                    ui.label(
                                        RichText::new(f.folder()).small().color(c(t.text_muted)),
                                    );
                                });
                            };
                            let button = |ui: &mut egui::Ui| {
                                {
                                    let Some(bv) = &view.button else { return };
                                    // The slot keeps its id whatever the label says, so
                                    // focus stays when Turn off becomes Update in Hideout.
                                    ui.push_id("primary", |ui| {
                                        // Never egui-disabled: a disabled widget drops the
                                        // keyboard focus, and the slot keeps it through
                                        // Turn off, Turning off and Update. While it
                                        // waits it is dimmed, announced as disabled, and
                                        // its click is ignored.
                                        let (fg, bg) = if bv.enabled {
                                            (t.on_accent, t.accent)
                                        } else {
                                            (t.text_muted, t.surface)
                                        };
                                        let mut b = ui.add(
                                            egui::Button::new(
                                                RichText::new(&bv.label).color(c(fg)),
                                            )
                                            .fill(c(bg)),
                                        );
                                        if bv.enabled {
                                            if !bv.turn_off {
                                                b = b.on_hover_text(f.hover());
                                            }
                                        } else {
                                            ui.ctx()
                                                .accesskit_node_builder(b.id, |n| n.set_disabled());
                                        }
                                        if bv.enabled && b.clicked() {
                                            click = Some(if bv.turn_off {
                                                Click::TurnOff(f.id.clone())
                                            } else {
                                                Click::Add(f.id.clone())
                                            });
                                        }
                                    });
                                }
                            };
                            if ui.available_width() < CARD_STACK_BELOW {
                                text(ui);
                                ui.horizontal(button);
                            } else {
                                egui::containers::Sides::new()
                                    .shrink_left()
                                    .wrap()
                                    .show(ui, text, button);
                            }
                        });
                    }
                    if !self.state.adding {
                        if let Some(note) = &self.state.note {
                            note_label(ui, t, note);
                        }
                    }
                    if ui.button(words::NOT_NOW).clicked() {
                        click = Some(Click::NotNow);
                    }
                });
                ui.add_space(8.0);
            } else if !self.state.adding {
                if let Some(note) = &self.state.note {
                    note_label(ui, t, note);
                    ui.add_space(6.0);
                }
            }
            if self.state.adding {
                frame(ui, t, |ui| {
                    ui.label(RichText::new(words::ADD_TITLE).strong().color(c(t.text)));
                    ui.label(RichText::new(words::ADD_BODY).color(c(t.text_muted)));
                    if let Some(note) = &self.state.note {
                        note_label(ui, t, note);
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(words::BROWSE).color(c(t.on_accent)),
                                )
                                .fill(c(t.accent)),
                            )
                            .clicked()
                        {
                            click = Some(Click::Browse);
                        }
                        if ui.button(words::CANCEL).clicked() {
                            click = Some(Click::Cancel);
                        }
                    });
                });
                ui.add_space(8.0);
            } else if ui.button(words::ADD_AN_APP).clicked() {
                click = Some(Click::OpenBox);
            }
            ui.add_space(8.0);
            click.and_then(|k| self.act(k, installed))
        }
    }

    /// A Found card narrower than this has its button under the text. The width alone decides,
    /// so the button keeps its id, and the focus, when its label changes.
    const CARD_STACK_BELOW: f32 = 320.0;

    /// A note: a refusal in the problem colour, information in the plain one. Announced politely.
    fn note_label(ui: &mut egui::Ui, t: &Tokens, note: &Note) {
        let colour = if note.error { c(t.danger) } else { c(t.text) };
        let n = ui.label(RichText::new(&note.text).color(colour));
        ui.ctx().accesskit_node_builder(n.id, |x| {
            x.set_live(egui::accesskit::Live::Polite);
        });
    }

    fn frame(ui: &mut egui::Ui, t: &Tokens, body: impl FnOnce(&mut egui::Ui)) {
        egui::Frame::new()
            .fill(c(t.surface))
            .stroke(egui::Stroke::new(1.0_f32, c(t.border)))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                body(ui);
            });
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Default)]
    pub(crate) struct Fake {
        reg: BTreeMap<(String, String), String>,
        subkeys: Vec<String>,
        env: BTreeMap<String, String>,
        /// path -> (file version, text)
        files: BTreeMap<PathBuf, (String, Option<String>)>,
        /// Folders (and everything below) that are not on a local fixed drive.
        remote: Vec<PathBuf>,
        /// path -> the path it resolves to
        links: BTreeMap<PathBuf, PathBuf>,
        /// The folder of the running hub's exe.
        exe_dir: Option<PathBuf>,
        /// folder -> its sub-folders, as listed (a link's own path is listed, not its target)
        subs: BTreeMap<PathBuf, Vec<PathBuf>>,
        /// Programs that run right now (the press-time look of an update).
        pub(crate) running: Vec<PathBuf>,
    }

    fn norm(p: &Path) -> String {
        p.to_string_lossy().replace('/', "\\").to_lowercase()
    }

    impl Machine for Fake {
        fn registry_string(&self, key: &str, value: &str) -> Option<String> {
            self.reg.get(&(key.into(), value.into())).cloned()
        }
        fn env(&self, n: &str) -> Option<String> {
            self.env.get(n).cloned()
        }
        fn is_file(&self, p: &Path) -> bool {
            self.files.keys().any(|k| norm(k) == norm(p))
        }
        fn exe_version(&self, p: &Path) -> Option<String> {
            self.files.get(p).map(|f| f.0.clone())
        }
        fn read_text(&self, p: &Path) -> Option<String> {
            self.files.get(p).and_then(|f| f.1.clone())
        }
        fn registry_subkeys(&self, key: &str) -> Vec<String> {
            if key == MODULES_KEY {
                self.subkeys.clone()
            } else {
                Vec::new()
            }
        }
        fn canonical(&self, p: &Path) -> Option<PathBuf> {
            Some(
                self.links
                    .get(p)
                    .cloned()
                    .unwrap_or_else(|| p.to_path_buf()),
            )
        }
        fn is_local_fixed(&self, p: &Path) -> bool {
            !self.remote.iter().any(|r| p.starts_with(r))
        }
        fn hub_exe_dir(&self) -> Option<PathBuf> {
            self.exe_dir.clone()
        }
        fn sub_folders(&self, dir: &Path) -> Vec<PathBuf> {
            self.subs.get(dir).cloned().unwrap_or_default()
        }
        fn program_runs(&self, p: &Path) -> bool {
            self.running.iter().any(|r| norm(r) == norm(p))
        }
    }

    /// A machine that reads the real files of a test's own folders: no registry, no
    /// environment, nothing outside the paths it is asked about.
    pub(crate) struct Disk;

    impl Machine for Disk {
        fn registry_string(&self, _: &str, _: &str) -> Option<String> {
            None
        }
        fn env(&self, _: &str) -> Option<String> {
            None
        }
        fn is_file(&self, p: &Path) -> bool {
            p.is_file()
        }
        fn exe_version(&self, _: &Path) -> Option<String> {
            None
        }
        fn read_text(&self, p: &Path) -> Option<String> {
            let bytes = std::fs::read(p).ok()?;
            (bytes.len() <= 256 * 1024)
                .then(|| String::from_utf8(bytes).ok())
                .flatten()
        }
        fn registry_subkeys(&self, _: &str) -> Vec<String> {
            Vec::new()
        }
        fn canonical(&self, p: &Path) -> Option<PathBuf> {
            let full = std::fs::canonicalize(p).ok()?.display().to_string();
            Some(PathBuf::from(hideout_contract::path::strip_verbatim(&full)))
        }
        fn is_local_fixed(&self, _: &Path) -> bool {
            true
        }
        fn hub_exe_dir(&self) -> Option<PathBuf> {
            None
        }
        fn sub_folders(&self, _: &Path) -> Vec<PathBuf> {
            Vec::new()
        }
        fn program_runs(&self, _: &Path) -> bool {
            false
        }
    }

    pub(crate) const DEV_APP: &str = "foxglove";

    /// An app allowed from a dev folder, in a test's own folders: `app` is the dev folder, with
    /// the app file in it and the program in `app\out`; `home` is Hideout's folder.
    pub(crate) struct DevApp {
        pub(crate) root: PathBuf,
        pub(crate) app: PathBuf,
        pub(crate) home: PathBuf,
    }

    impl DevApp {
        fn text(&self, name: &str, permissions: &str) -> String {
            let exe = self.app.join("out").join("foxglove.exe");
            let run = exe
                .display()
                .to_string()
                .replace(std::path::MAIN_SEPARATOR, "/");
            format!(
                "id = \"{DEV_APP}\"\nname = \"{name}\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
                 family = \"foxglove\"\nhub = \"1.0\"\nrun = [\"{run}\"]\n\
                 api = {{ foxglove = \"1.0\" }}\npermissions = [{permissions}]\n"
            )
        }

        /// Rewrites the app's own file, as a developer's edit does.
        pub(crate) fn write(&self, name: &str, permissions: &str) {
            std::fs::write(self.app.join("module.toml"), self.text(name, permissions)).unwrap();
        }

        pub(crate) fn registry(&self) -> hideout_registry::Registry {
            hideout_registry::Registry::open_from_env(&self.home).unwrap()
        }
    }

    impl Drop for DevApp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// A [`DevApp`] named Foxglove that asks for `hub.notify`, allowed and turned on or off.
    pub(crate) fn dev_app(test: &str, on: bool) -> DevApp {
        const NOW: &str = "2026-11-19T12:00:00Z";
        // Under the build's target folder, not %TEMP%: a dev folder must not be writable by
        // other accounts, and a PC's temp folder often is.
        let root = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join("hideout-dev-update-tests")
            .join(format!("{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let d = DevApp {
            app: root.join("app"),
            home: root.join("home"),
            root,
        };
        std::fs::create_dir_all(d.app.join("out")).unwrap();
        std::fs::create_dir_all(&d.home).unwrap();
        std::fs::write(d.app.join("out").join("foxglove.exe"), b"build 1").unwrap();
        d.write("Foxglove", "\"hub.notify\"");
        let mut reg =
            hideout_registry::Registry::open_with(&d.home, hideout_registry::DevFlags::OFF)
                .unwrap();
        reg.register_adopted(&d.app, NOW, &|_, _| Ok(())).unwrap();
        reg.set_dev_on(true).unwrap();
        reg.add_dev_folder(&d.app.display().to_string()).unwrap();
        let list = reg.permission_list(DEV_APP).unwrap();
        let chosen = vec!["hub.notify".to_string()];
        reg.approve_listed(DEV_APP, list.code(), &chosen, &[], NOW, "dialog", false)
            .unwrap();
        reg.set_enabled(DEV_APP, on).unwrap();
        drop(reg);
        assert!(d.registry().dev_folder_of(DEV_APP).is_some());
        d
    }

    /// The compare of a dev-folder app's own file with Hideout's copy: the same is nothing, a
    /// different one is offered, one that can't be read says what to do, and looking registers
    /// and grants nothing.
    #[test]
    fn a_dev_apps_own_file_is_compared_and_nothing_is_registered() {
        let d = dev_app("compare", true);
        let look = || dev_file(&Disk, &d.home, DEV_APP);
        assert!(look().is_none(), "the same file");
        let held = || {
            let reg = d.registry();
            let e = &reg.inventory.modules[DEV_APP];
            let toml = reg.module_dir(DEV_APP, &e.version).join("module.toml");
            (
                std::fs::read(toml).unwrap(),
                e.granted.clone(),
                reg.hub.enabled(DEV_APP),
            )
        };
        let before = held();
        d.write("Foxglove Two", "\"hub.notify\"");
        let Some(DevFile::Changed(c)) = look() else {
            panic!("not offered");
        };
        assert_eq!((c.id.as_str(), c.name.as_str()), (DEV_APP, "Foxglove Two"));
        assert!(c.update_of.is_some() && !c.older);
        assert_eq!(held(), before);
        std::fs::write(
            d.app.join("module.toml"),
            format!("id = \"{DEV_APP}\"\nname = 5\n"),
        )
        .unwrap();
        let Some(DevFile::Unreadable(line)) = look() else {
            panic!("no line");
        };
        let start = format!("Its app file in {} can't be read: ", d.app.display());
        assert!(line.starts_with(&start), "{line}");
        assert!(line.ends_with(". Fix it, then press Build."), "{line}");
        assert_eq!(line.lines().count(), 1);
        assert_eq!(held(), before);
        // Another app's file in the folder says nothing about this one, read or not.
        std::fs::write(
            d.app.join("module.toml"),
            "id = \"example.other\"\nname = \"Other\"\nversion = \"1.0.0\"\nhub = \"1.0\"\nkind = 5\n",
        )
        .unwrap();
        assert!(look().is_none());
        // With Use dev folders off the app is not a dev-folder app now: nothing is read for it.
        d.write("Foxglove Two", "\"hub.notify\"");
        d.registry().set_dev_on(false).unwrap();
        assert!(look().is_none());
    }

    /// An app file for a newer Hideout says to update Hideout, when it is added and when a dev
    /// folder's copy changes to one. A file that is only wrong does not.
    #[test]
    fn an_app_file_for_a_newer_hideout_says_to_update_hideout() {
        let d = dev_app("newer", false);
        let file = d.app.join("module.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        let add = || from_folder(&Disk, &d.home, &d.app).map(|_| ()).unwrap_err();
        std::fs::write(&file, text.replace("hub = \"1.0\"", "hub = \"99.0\"")).unwrap();
        assert_eq!(add(), words::NEEDS_NEWER);
        assert!(matches!(
            dev_file(&Disk, &d.home, DEV_APP),
            Some(DevFile::Unreadable(line)) if line == words::APP_FILE_NEEDS_NEWER
        ));
        std::fs::write(&file, text.replace("hub = \"1.0\"", "hub = \"one\"")).unwrap();
        assert_eq!(add(), words::NOT_READ);
    }

    /// A dev app's file that reads but names a program not built yet gets one row step: build,
    /// then update. Never a Browse step from Add an app.
    #[test]
    fn a_dev_apps_file_naming_a_missing_program_says_to_build_it() {
        let d = dev_app("missing", false);
        let file = d.app.join("module.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("/out/foxglove.exe"), "{text}");
        std::fs::write(&file, text.replace("/out/foxglove.exe", "/out/gone.exe")).unwrap();
        let Some(DevFile::Unreadable(line)) = dev_file(&Disk, &d.home, DEV_APP) else {
            panic!("no line");
        };
        assert_eq!(
            line,
            words::app_file_no_program(&d.app.display().to_string()),
            "{line}"
        );
        for browse in [words::NOT_THIS_PC, words::NOT_ADDABLE, words::INSIDE_HUB] {
            assert!(!line.contains(browse), "{line}");
        }
    }

    /// A dev app's `service` file is compared as an add would register it (rewritten as
    /// adopted): changed is offered, the same staged text is not, and one that Add would refuse
    /// says so under the row.
    #[test]
    fn a_dev_apps_service_file_is_compared_as_it_would_be_staged() {
        let d = dev_app("service", false);
        let file = d.app.join("module.toml");
        let service = format!(
            "id = \"{DEV_APP}\"\nname = \"Foxglove\"\nversion = \"1.0.0\"\nkind = \"service\"\n\
             family = \"foxglove\"\nhub = \"1.14\"\nrun = [\"out/foxglove.exe\"]\n\
             api = {{ foxglove = \"1.0\" }}\npermissions = [\"hub.notify\"]\n"
        );
        std::fs::write(&file, &service).unwrap();
        assert!(
            matches!(dev_file(&Disk, &d.home, DEV_APP), Some(DevFile::Changed(_))),
            "a changed service file is offered"
        );
        // Updated through the add path, Hideout's copy is the staged one: nothing to offer, and
        // the app is still a dev-folder app (same program, same arguments).
        let Some(DevFile::Changed(c)) = dev_file(&Disk, &d.home, DEV_APP) else {
            panic!("not offered");
        };
        add(&Disk, &d.home, &d.root.join("stage"), &c, NOW, &no_move).unwrap();
        assert!(d.registry().dev_folder_of(DEV_APP).is_some());
        assert!(dev_file(&Disk, &d.home, DEV_APP).is_none());
        // A launch that doesn't start the app's own program: Add refuses it (the contract
        // already does), and the row says so instead of showing nothing.
        let launch =
            format!("{service}\n[[launch]]\nid = \"web\"\nrun = [\"out/other.exe\", \"serve\"]\n");
        std::fs::write(&file, launch).unwrap();
        let Some(DevFile::Unreadable(line)) = dev_file(&Disk, &d.home, DEV_APP) else {
            panic!("no line");
        };
        assert!(line.contains("own run[0]"), "{line}");
        assert!(line.ends_with(". Fix it, then press Build."), "{line}");
    }

    pub(crate) struct Pick(pub(crate) Option<PathBuf>);
    impl Picker for Pick {
        fn pick_folder(&self) -> Option<PathBuf> {
            self.0.clone()
        }
    }

    fn manifest(id: &str, name: &str, version: &str, kind: &str, exe: &str) -> String {
        format!(
            "id = \"{id}\"\nname = \"{name}\"\nversion = \"{version}\"\nkind = \"{kind}\"\n\
             family = \"vulpes\"\nhub = \"1.1\"\nrun = ['{exe}', 'hub']\n\
             api = {{ vulpes = \"1.0\" }}\n[activation]\non = [\"open\", \"call\"]\n"
        )
    }

    /// A hub folder for tests that never touch it.
    fn hh() -> PathBuf {
        PathBuf::from(r"C:\HubHome")
    }

    fn dir(name: &str) -> PathBuf {
        PathBuf::from(format!(r"C:\Apps\{name}"))
    }

    /// Registers `id` under the Modules key, pointing at a folder with its manifest.
    fn register(f: &mut Fake, id: &str, name: &str, version: &str, as_file: bool) {
        let folder = dir(id);
        let toml = folder.join("module.toml");
        f.files.insert(
            toml.clone(),
            (
                String::new(),
                Some(manifest(id, name, version, "adopted", "C:/Apps/x.exe")),
            ),
        );
        f.files
            .insert(PathBuf::from("C:/Apps/x.exe"), ("1.0".into(), None));
        f.subkeys.push(id.to_string());
        let at = if as_file { toml } else { folder };
        f.reg.insert(
            (format!(r"{MODULES_KEY}\{id}"), String::new()),
            at.display().to_string(),
        );
    }

    #[test]
    fn self_registered_apps_are_found_by_id_from_a_folder_or_a_manifest_path() {
        let mut f = Fake::default();
        register(&mut f, "gizmo", "Gizmo", "2.0.1", false);
        register(&mut f, "widget", "Widget", "0.3.0", true);
        let found = discover(&f, &hh(), &[]);
        let names: Vec<_> = found
            .iter()
            .map(|c| (c.id.as_str(), c.name.as_str()))
            .collect();
        assert_eq!(names, [("gizmo", "Gizmo"), ("widget", "Widget")]);
        assert_eq!(found[1].version, "0.3.0");
        assert!(matches!(&found[0].origin, Origin::Folder(p) if *p == dir("gizmo")));
    }

    /// Records of the same app under both names, as an old and a new install leave them.
    fn both_names(f: &mut Fake, which: &[&str]) {
        for (name, key, folder) in [
            ("thicket", r"Software\Thicket\Installer", "Thicket"),
            ("vulpes", r"Software\Vulpes\Installer", "Arete"),
        ] {
            if !which.contains(&name) {
                continue;
            }
            let app = format!(r"C:\Users\t\AppData\Local\Programs\{folder}");
            let exe = format!(
                r"{app}\venv\Scripts\{}.exe",
                if name == "vulpes" { "arete" } else { name }
            );
            let man = format!(r"{app}\hideout\module.toml");
            for (k, v) in [("App", &app), ("Exe", &exe), ("Manifest", &man)] {
                f.reg.insert((key.into(), k.into()), v.clone());
            }
            f.reg.insert((key.into(), "Version".into()), "0.9.2".into());
            f.files.insert(PathBuf::from(&exe), ("0.9.2".into(), None));
            f.files.insert(PathBuf::from(&man), (String::new(), None));
        }
    }

    #[test]
    fn an_app_found_under_both_names_is_one_row_and_the_new_name_wins() {
        let mut f = Fake::default();
        both_names(&mut f, &["thicket", "vulpes"]);
        let ids: Vec<_> = discover(&f, &hh(), &[]).into_iter().map(|c| c.id).collect();
        assert_eq!(ids, ["thicket"]);
        // Found only under the old name: still offered, under the old name.
        let mut old = Fake::default();
        both_names(&mut old, &["vulpes"]);
        let ids: Vec<_> = discover(&old, &hh(), &[])
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(ids, ["vulpes"]);
        // Already added under the new name: the old record is not offered beside it.
        let found = discover(&f, &hh(), &["thicket".to_string()]);
        assert!(
            found.is_empty(),
            "{:?}",
            found.iter().map(|c| &c.id).collect::<Vec<_>>()
        );
    }

    #[test]
    fn the_value_can_be_named_path_and_a_key_for_another_id_is_not_that_app() {
        let mut f = Fake::default();
        register(&mut f, "gizmo", "Gizmo", "1.0.0", false);
        let k = format!(r"{MODULES_KEY}\gizmo");
        let v = f.reg.remove(&(k.clone(), String::new())).unwrap();
        f.reg.insert((k, "Path".into()), v);
        // A key "other" whose manifest says "gizmo".
        f.subkeys.push("other".into());
        f.reg.insert(
            (format!(r"{MODULES_KEY}\other"), String::new()),
            dir("gizmo").display().to_string(),
        );
        let found = discover(&f, &hh(), &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "gizmo");
    }

    #[test]
    fn a_bad_registration_is_skipped_and_the_rest_still_show() {
        let mut f = Fake::default();
        register(&mut f, "good", "Good", "1.0.0", false);
        // Points nowhere, points at a share, points at a non-adopted manifest, unreadable toml.
        for (id, at) in [("gone", r"C:\Nowhere"), ("share", r"\\srv\share\app")] {
            f.subkeys.push(id.into());
            f.reg
                .insert((format!(r"{MODULES_KEY}\{id}"), String::new()), at.into());
        }
        f.subkeys.push("svc".into());
        f.reg.insert(
            (format!(r"{MODULES_KEY}\svc"), String::new()),
            dir("svc").display().to_string(),
        );
        f.files.insert(
            dir("svc").join("module.toml"),
            (
                String::new(),
                Some(manifest("svc", "Svc", "1.0.0", "service", "C:/x.exe")),
            ),
        );
        f.subkeys.push("junk".into());
        f.reg.insert(
            (format!(r"{MODULES_KEY}\junk"), String::new()),
            dir("junk").display().to_string(),
        );
        f.files.insert(
            dir("junk").join("module.toml"),
            (String::new(), Some("not toml {".into())),
        );
        let found = discover(&f, &hh(), &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "good");
    }

    #[test]
    fn the_fallback_list_still_finds_the_two_known_apps_and_a_registration_wins() {
        let mut f = Fake::default();
        // Foxglove from its known folder; Vulpes self-registers (and has an installer record).
        f.env
            .insert("LOCALAPPDATA".into(), r"C:\Users\t\AppData\Local".into());
        f.files.insert(
            PathBuf::from(r"C:\Users\t\AppData\Local\Programs\Foxglove\foxglove.exe"),
            ("0.3.0".into(), None),
        );
        register(&mut f, "vulpes", "Vulpes", "0.1.0", false);
        f.reg.insert(
            (r"Software\Vulpes\Installer".into(), "App".into()),
            r"C:\Apps\vulpes".into(),
        );
        f.files.insert(
            PathBuf::from(r"C:\Apps\vulpes\venv\Scripts\arete.exe"),
            ("0.1.0".into(), None),
        );
        let found = discover(&f, &hh(), &[]);
        let ids: Vec<_> = found.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["foxglove", "vulpes"]);
        let vulpes = found.iter().find(|c| c.id == "vulpes").unwrap();
        assert!(
            matches!(vulpes.origin, Origin::Folder(_)),
            "the registration wins"
        );
        let fox = found.iter().find(|c| c.id == "foxglove").unwrap();
        assert!(matches!(fox.origin, Origin::Product(_)));
    }

    #[test]
    fn apps_hideout_already_has_are_not_offered() {
        let mut f = Fake::default();
        register(&mut f, "gizmo", "Gizmo", "1.0.0", false);
        register(&mut f, "widget", "Widget", "1.0.0", false);
        let found = discover(&f, &hh(), &["gizmo".to_string()]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "widget");
    }

    /// The window's close button cancels the open Add an app box, like Esc; a frame without it
    /// leaves the box open.
    #[cfg(windows)]
    #[test]
    fn the_windows_close_button_cancels_the_add_box() {
        use hideout_shell::egui;
        let home = temp("close-box");
        let mut d = super::ui::DiscoverUi {
            machine: Box::new(Fake::default()),
            picker: Box::new(Pick(None)),
            home,
            state: AddApp::default(),
            quiet: false,
            update_wanted: None,
            turn_off_wanted: None,
            set_aside: Box::new(|_: &str, _: &str| Ok(())),
        };
        d.state.adding = true;
        let t = hideout_shell::theme::tokens(true);
        let ctx = egui::Context::default();
        let mut open = Vec::new();
        for close in [false, false, true] {
            let mut raw = egui::RawInput::default();
            if close {
                raw.viewports
                    .entry(egui::ViewportId::ROOT)
                    .or_default()
                    .events
                    .push(egui::ViewportEvent::Close);
            }
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = d.ui(ui, &t, &[], &|_| crate::discover::Gate::Off {
                        ready: false,
                    });
                });
            });
            open.push(d.state.adding);
        }
        assert_eq!(open, [true, true, false]);
    }

    /// Sets or clears the read-only attribute of `path`: a save can't replace a read-only list.
    fn read_only(path: &std::path::Path, on: bool) {
        let mut perm = std::fs::metadata(path).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(on);
        std::fs::set_permissions(path, perm).unwrap();
    }

    pub(crate) fn temp(name: &str) -> PathBuf {
        let d = crate::scratch::temp_dir()
            .join(format!("hideout-discover-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A real folder with a real exe and manifest (the add path writes to a temp hub folder),
    /// with a fake `Machine` that reads that manifest.
    fn app_on_disk(name: &str, id: &str) -> (PathBuf, Fake) {
        let install = temp(name);
        let exe = install.join("tool.exe");
        std::fs::write(&exe, b"x").unwrap();
        let text = manifest(
            id,
            "Gizmo",
            "1.4.0",
            "adopted",
            &exe.display().to_string().replace('\\', "/"),
        );
        std::fs::write(install.join("module.toml"), &text).unwrap();
        let mut f = Fake::default();
        f.files
            .insert(install.join("module.toml"), (String::new(), Some(text)));
        f.files.insert(exe, ("1.0".into(), None));
        (install, f)
    }

    pub(crate) const NOW: &str = "2026-11-19T08:00:00Z";

    /// Setting saved secrets aside, for a test with no store behind it.
    pub(crate) fn no_move(_: &str, _: &str) -> Result<(), String> {
        Ok(())
    }

    /// Setting saved secrets aside always fails.
    fn move_fails(_: &str, _: &str) -> Result<(), String> {
        Err("store not listed".to_string())
    }

    /// An add and an update that cannot set the saved secrets aside register nothing new, and
    /// each says what to do next in its own words (#1541).
    #[test]
    fn a_failed_set_aside_is_told_apart_for_an_add_and_an_update() {
        // A new app: not added.
        let (install, f) = app_on_disk("aside-add", "gizmo");
        let home = temp("aside-add-home");
        let stg = temp("aside-add-stg");
        let c = from_folder(&f, &home, &install).unwrap();
        assert_eq!(c.update_of, None);
        assert_eq!(
            add(&f, &home, &stg, &c, NOW, &move_fails),
            Err(words::not_set_aside_add(&c.name))
        );
        let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
        assert!(reg.inventory.modules.is_empty());
        drop(reg);

        // A listed app whose new build runs another program: not updated, the record stays.
        let mut s = sib("aside-upd");
        sib_added_and_allowed(&s);
        sib_write(&mut s, "0.2.0", "svc2.exe", b"program v2");
        let c = discover(&s.f, &s.home, &[GADGET.to_string()]).remove(0);
        assert_eq!(c.update_of.as_deref(), Some("0.1.0"));
        assert_eq!(
            add(&s.f, &s.home, &temp("aside-upd-stg"), &c, NOW, &move_fails),
            Err(words::not_set_aside_update(&c.name))
        );
        let reg = hideout_registry::Registry::open_from_env(&s.home).unwrap();
        assert_eq!(reg.inventory.modules[GADGET].version, "0.1.0");
    }

    /// The list can't be saved once the secrets were set aside: the update says so in its own
    /// words, and the record stays (#1541).
    #[test]
    fn a_list_not_saved_after_setting_aside_is_told_apart_too() {
        let mut s = sib("aside-unsaved");
        sib_added_and_allowed(&s);
        sib_write(&mut s, "0.2.0", "svc2.exe", b"program v2");
        let c = discover(&s.f, &s.home, &[GADGET.to_string()]).remove(0);
        // A list that is read only, so that the save fails.
        let in_the_way = s.home.join("inventory.json");
        let moves = |_: &str, _: &str| -> Result<(), String> {
            read_only(&in_the_way, true);
            Ok(())
        };
        assert_eq!(
            add(&s.f, &s.home, &temp("aside-unsaved-stg"), &c, NOW, &moves),
            Err(words::aside_not_saved_update(&c.name))
        );
        read_only(&in_the_way, false);
        let reg = hideout_registry::Registry::open_from_env(&s.home).unwrap();
        assert_eq!(reg.inventory.modules[GADGET].version, "0.1.0");
    }

    /// A step that fails after the set-aside, before the list is saved, says the secrets may
    /// have moved: in the add's words and in the update's (#1553).
    #[test]
    fn a_late_failure_after_setting_aside_is_told_apart() {
        // A new app. A file where its folder goes, so that making the folder fails.
        let s = sib("late-add");
        let c = discover(&s.f, &s.home, &[]).remove(0);
        assert_eq!(c.update_of, None);
        let modules = s.home.join("modules").join(GADGET);
        std::fs::create_dir_all(&modules).unwrap();
        std::fs::write(modules.join("0.1.0"), b"x").unwrap();
        assert_eq!(
            add(&s.f, &s.home, &temp("late-add-stg"), &c, NOW, &no_move),
            Err(words::aside_not_saved_add(&c.name))
        );
        // An update, the same way.
        let mut s = sib("late-upd");
        sib_added_and_allowed(&s);
        sib_write(&mut s, "0.2.0", "svc2.exe", b"program v2");
        let c = discover(&s.f, &s.home, &[GADGET.to_string()]).remove(0);
        std::fs::write(s.home.join("modules").join(GADGET).join("0.2.0"), b"x").unwrap();
        assert_eq!(
            add(&s.f, &s.home, &temp("late-upd-stg"), &c, NOW, &no_move),
            Err(words::aside_not_saved_update(&c.name))
        );
        let reg = hideout_registry::Registry::open_from_env(&s.home).unwrap();
        assert_eq!(reg.inventory.modules[GADGET].version, "0.1.0");
    }

    /// A read-back refusal that follows a set-aside says the secrets may have moved.
    #[test]
    fn a_refused_read_back_after_setting_aside_says_they_may_have_moved() {
        for update in [false, true] {
            let name = if update { "back-upd" } else { "back-add" };
            let mut s = sib(name);
            let mut held = Vec::new();
            if update {
                sib_added_and_allowed(&s);
                sib_write(&mut s, "0.2.0", "svc2.exe", b"program v2");
                held.push(GADGET.to_string());
            }
            let c = discover(&s.f, &s.home, &held).remove(0);
            assert_eq!(c.update_of.is_some(), update);
            // A settings file that can't be read, written during the set-aside: the list is
            // saved, and the read-back then fails.
            let settings = s.home.join("hideout.toml");
            let breaks = |_: &str, _: &str| -> Result<(), String> {
                std::fs::write(&settings, "not = [settings").map_err(|e| e.to_string())
            };
            let said = if update {
                words::changed_aside_update(&c.name)
            } else {
                words::changed_aside_add(&c.name)
            };
            let stg = temp(&format!("{name}-stg"));
            assert_eq!(
                add(&s.f, &s.home, &stg, &c, NOW, &breaks),
                Err(said),
                "update: {update}"
            );
        }
    }

    /// The exact lines for a change found after the set-aside. Neither claims that something
    /// was saved, or that the app wasn't added.
    #[test]
    fn the_changed_lines_after_a_set_aside_claim_nothing_more() {
        assert_eq!(
            words::changed_aside_add("Gizmo"),
            "Gizmo changed while Hideout was adding it. Secrets saved earlier for it may have \
             been set aside. Try again, then enter its secrets again."
        );
        assert_eq!(
            words::changed_aside_update("Gizmo"),
            "Gizmo changed while Hideout was updating it. Secrets saved earlier for it may \
             have been set aside. Choose Update in Hideout to try again, then enter its secrets \
             again."
        );
        for line in [
            words::changed_aside_add("Gizmo"),
            words::changed_aside_update("Gizmo"),
        ] {
            let note = Note::error(line);
            for claim in ["Saved", "didn't add", "didn't update"] {
                assert!(!note.text.contains(claim), "{}", note.text);
            }
        }
    }

    /// The exact lines for a failed set-aside, as shown.
    #[test]
    fn the_set_aside_refusals_say_what_to_do_next() {
        assert_eq!(
            words::not_set_aside_add("Gizmo"),
            "Hideout couldn't set aside any secrets saved earlier for Gizmo, so it didn't add \
             it. Try again. If this keeps happening, restart the PC, then try again."
        );
        assert_eq!(
            words::not_set_aside_update("Gizmo"),
            "Hideout couldn't set aside secrets saved earlier for Gizmo, so it didn't update \
             it. Choose Update in Hideout to try again, then enter its secrets again. If you \
             keep the earlier one, enter any it says aren't saved. If updating keeps failing, \
             restart the PC, then try again. You can also choose Remove from Hideout in its \
             row's menu. It tries to delete the saved secrets, but some may stay on this PC. \
             Then add the app again."
        );
        assert_eq!(
            words::aside_not_saved_add("Gizmo"),
            "Hideout couldn't save its list of apps, so it didn't add Gizmo. Secrets saved \
             earlier for it may have been set aside. Try again, then enter its secrets again. \
             If this keeps happening, restart the PC, then try again."
        );
        assert_eq!(
            words::aside_not_saved_update("Gizmo"),
            "Hideout couldn't save its list of apps, so it didn't update Gizmo. Secrets saved \
             earlier for it may have been set aside. Choose Update in Hideout to try again, \
             then enter its secrets again. If you keep the earlier one, enter any it says \
             aren't saved. If updating keeps failing, restart the PC, then try again."
        );
    }

    #[test]
    fn browse_adds_the_app_in_the_folder_and_writes_no_grant() {
        let (install, f) = app_on_disk("browse", "gizmo");
        let home = temp("browse-home");
        let mut s = AddApp::default();
        s.open_box(&f, &hh(), &[]);
        assert!(s.adding);
        let id = s.browse(
            &f,
            &Pick(Some(install)),
            &home,
            &temp("stg"),
            &[],
            NOW,
            &no_move,
        );
        assert_eq!(id.as_deref(), Some("gizmo"));
        assert!(!s.adding);
        assert_eq!(
            s.note,
            Some(Note::about("gizmo", "Added Gizmo. Choose what it may do."))
        );
        let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
        assert!(reg.inventory.modules.contains_key("gizmo"));
        // Registered, never allowed: the first-run Allow dialog is the user's.
        assert!(!reg.hub.enabled("gizmo"));
    }

    #[test]
    fn browse_says_why_in_plain_words_and_cancel_adds_nothing() {
        let (install, f) = app_on_disk("browse2", "gizmo");
        let home = temp("browse2-home");
        let stg = temp("stg2");
        let mut s = AddApp::default();
        // Cancelled picker: nothing, no note.
        assert!(s
            .browse(&f, &Pick(None), &home, &stg, &[], NOW, &no_move)
            .is_none());
        assert!(s.note.is_none());
        // An empty folder.
        let _ = s.browse(
            &f,
            &Pick(Some(PathBuf::from(r"C:\Empty"))),
            &home,
            &stg,
            &[],
            NOW,
            &no_move,
        );
        assert_eq!(s.note, Some(Note::error(words::NO_FILE)));
        // A share.
        let _ = s.browse(
            &f,
            &Pick(Some(PathBuf::from(r"\\srv\x"))),
            &home,
            &stg,
            &[],
            NOW,
            &no_move,
        );
        assert_eq!(s.note, Some(Note::error(words::NOT_THIS_PC)));
        // Already added.
        let _ = s.browse(
            &f,
            &Pick(Some(install)),
            &home,
            &stg,
            &["gizmo".into()],
            NOW,
            &no_move,
        );
        assert_eq!(
            s.note,
            Some(Note::about("gizmo", "Gizmo is already in Hideout."))
        );
        let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
        assert!(reg.inventory.modules.is_empty());
    }

    #[test]
    fn adding_a_found_app_registers_it_and_leaves_the_card_and_a_refusal_keeps_it() {
        let (install, mut f) = app_on_disk("found", "gizmo");
        f.subkeys.push("gizmo".into());
        f.reg.insert(
            (format!(r"{MODULES_KEY}\gizmo"), String::new()),
            install.display().to_string(),
        );
        let home = temp("found-home");
        let stg = temp("stg3");
        let mut s = AddApp::default();
        s.scan(&f, &hh(), &[], false);
        assert_eq!(s.found.len(), 1);
        assert_eq!(
            s.add_found(&f, "gizmo", &home, &stg, NOW, &no_move)
                .as_deref(),
            Some("gizmo")
        );
        assert!(s.found.is_empty());
        // The program is gone: the card is not offered at all.
        let (gone, mut g) = app_on_disk("found2", "gizmo");
        g.subkeys.push("gizmo".into());
        g.reg.insert(
            (format!(r"{MODULES_KEY}\gizmo"), String::new()),
            gone.display().to_string(),
        );
        g.files.remove(&gone.join("tool.exe"));
        let mut s2 = AddApp::default();
        s2.scan(&g, &hh(), &[], false);
        assert!(s2.found.is_empty());
    }

    #[test]
    fn a_program_that_vanishes_after_the_look_is_refused_in_plain_words_and_the_card_stays() {
        let (install, mut f) = app_on_disk("vanish", "gizmo");
        f.subkeys.push("gizmo".into());
        f.reg.insert(
            (format!(r"{MODULES_KEY}\gizmo"), String::new()),
            install.display().to_string(),
        );
        let mut s = AddApp::default();
        s.scan(&f, &hh(), &[], false);
        assert_eq!(s.found.len(), 1);
        f.files.remove(&install.join("tool.exe"));
        std::fs::remove_file(install.join("tool.exe")).unwrap();
        assert!(s
            .add_found(
                &f,
                "gizmo",
                &temp("vanish-home"),
                &temp("stg5"),
                NOW,
                &no_move
            )
            .is_none());
        let n = s.note.clone().unwrap();
        assert!(n.error);
        assert_eq!(n.text, words::program_missing("Gizmo"));
        assert!(!n.text.contains("os error") && !n.text.contains('\\'));
        assert_eq!(s.found.len(), 1);
        // The card shows the note even with the Add an app box closed (the UI draws it there).
        assert!(!s.adding);
    }

    #[test]
    fn a_network_or_mapped_drive_is_not_this_pc_and_a_junction_is_followed() {
        let (install, mut f) = app_on_disk("net", "gizmo");
        f.remote.push(install.clone());
        assert_eq!(
            from_folder(&f, &hh(), &install).unwrap_err(),
            words::NOT_THIS_PC.to_string()
        );
        // A local-looking path that resolves onto a remote drive is refused too.
        let mut g = Fake::default();
        g.remote.push(PathBuf::from(r"Z:\share"));
        g.links.insert(
            PathBuf::from(r"C:\Apps\link"),
            PathBuf::from(r"Z:\share\app"),
        );
        assert_eq!(
            from_folder(&g, &hh(), Path::new(r"C:\Apps\link")).unwrap_err(),
            words::NOT_THIS_PC.to_string()
        );
        // And it never reaches discovery.
        let mut h = Fake::default();
        register(&mut h, "gizmo", "Gizmo", "1.0.0", false);
        h.remote.push(dir("gizmo"));
        assert!(discover(&h, &hh(), &[]).is_empty());
    }

    #[test]
    fn a_manifest_that_changed_after_the_look_is_refused_and_nothing_is_registered() {
        let (install, mut f) = app_on_disk("swap", "gizmo");
        f.subkeys.push("gizmo".into());
        f.reg.insert(
            (format!(r"{MODULES_KEY}\gizmo"), String::new()),
            install.display().to_string(),
        );
        let home = temp("swap-home");
        let mut s = AddApp::default();
        s.scan(&f, &hh(), &[], false);
        // Another app's manifest lands in the folder (the fake and the disk agree).
        let exe = install
            .join("tool.exe")
            .display()
            .to_string()
            .replace('\\', "/");
        let text = manifest("intruder", "Gizmo", "1.4.0", "adopted", &exe);
        std::fs::write(install.join("module.toml"), &text).unwrap();
        f.files
            .insert(install.join("module.toml"), (String::new(), Some(text)));
        assert!(s
            .add_found(&f, "gizmo", &home, &temp("stg6"), NOW, &no_move)
            .is_none());
        assert_eq!(s.note, Some(Note::error(words::changed("Gizmo"))));
        let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
        assert!(reg.inventory.modules.is_empty());
    }

    #[test]
    fn any_change_to_the_manifest_after_the_look_is_refused_not_only_the_id_and_version() {
        let (install, mut f) = app_on_disk("swap2", "gizmo");
        f.subkeys.push("gizmo".into());
        f.reg.insert(
            (format!(r"{MODULES_KEY}\gizmo"), String::new()),
            install.display().to_string(),
        );
        let home = temp("swap2-home");
        let mut s = AddApp::default();
        s.scan(&f, &hh(), &[], false);
        // Same id and version, another program.
        let other = install
            .join("other.exe")
            .display()
            .to_string()
            .replace('\\', "/");
        let text = manifest("gizmo", "Gizmo", "1.4.0", "adopted", &other);
        f.files
            .insert(install.join("module.toml"), (String::new(), Some(text)));
        assert!(s
            .add_found(&f, "gizmo", &home, &temp("stg7"), NOW, &no_move)
            .is_none());
        assert_eq!(s.note, Some(Note::error(words::changed("Gizmo"))));
        let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
        assert!(reg.inventory.modules.is_empty());
    }

    #[test]
    fn what_is_registered_is_the_text_that_was_shown() {
        let (install, mut f) = app_on_disk("same", "gizmo");
        f.subkeys.push("gizmo".into());
        f.reg.insert(
            (format!(r"{MODULES_KEY}\gizmo"), String::new()),
            install.display().to_string(),
        );
        let home = temp("same-home");
        let mut s = AddApp::default();
        s.scan(&f, &hh(), &[], false);
        let shown = s.found[0].text.clone().unwrap();
        // The disk file changes after the card; the fake still shows the old text (a swap
        // that lands after the re-read). The registered record is still the shown text.
        std::fs::write(install.join("module.toml"), "id = \"gizmo\"\n").unwrap();
        assert!(s
            .add_found(&f, "gizmo", &home, &temp("stg8"), NOW, &no_move)
            .is_some());
        let rec = hideout_registry::Registry::open_from_env(&home).unwrap();
        let dir = rec.module_dir("gizmo", "1.4.0");
        assert_eq!(
            std::fs::read_to_string(dir.join("module.toml")).unwrap(),
            shown
        );
    }

    #[test]
    fn a_program_on_a_remote_drive_is_not_this_pc() {
        let mut f = Fake::default();
        register(&mut f, "gizmo", "Gizmo", "1.0.0", false);
        f.remote.push(PathBuf::from("C:/Apps/x.exe"));
        assert_eq!(
            from_folder(&f, &hh(), &dir("gizmo")).unwrap_err(),
            words::NOT_THIS_PC.to_string()
        );
    }

    #[test]
    fn names_and_versions_are_cleaned_and_the_card_gives_the_folder() {
        let mut f = Fake::default();
        register(&mut f, "gizmo", "Gizmo", "1.0.0", false);
        f.files.insert(
            dir("gizmo").join("module.toml"),
            (
                String::new(),
                Some(manifest(
                    "gizmo",
                    "Gi\u{202e}zmo",
                    "1.0.0",
                    "adopted",
                    "C:/Apps/x.exe",
                )),
            ),
        );
        let found = discover(&f, &hh(), &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Gizmo");
        assert_eq!(found[0].folder(), dir("gizmo").display().to_string());
    }

    #[test]
    fn not_now_hides_the_card_for_the_session() {
        let mut f = Fake::default();
        register(&mut f, "gizmo", "Gizmo", "1.0.0", false);
        let mut s = AddApp::default();
        s.scan(&f, &hh(), &[], false);
        assert_eq!(s.shown().len(), 1);
        s.dismiss();
        assert!(s.shown().is_empty());
        // Still there for Add an app.
        assert_eq!(s.found.len(), 1);
    }

    #[test]
    fn scan_only_looks_again_when_the_installed_list_changes() {
        let mut f = Fake::default();
        let mut s = AddApp::default();
        s.scan(&f, &hh(), &[], false);
        assert!(s.found.is_empty());
        register(&mut f, "gizmo", "Gizmo", "1.0.0", false);
        s.scan(&f, &hh(), &[], false);
        assert!(s.found.is_empty(), "same list: no new registry read");
        s.scan(&f, &hh(), &["other".into()], false);
        assert_eq!(s.found.len(), 1);
    }

    // ---- a note about an app goes when the app leaves the list (#1547) ----

    /// Gizmo registered under the Modules key, so discovery finds it, and added with the Found
    /// card's Add before the page's list shows it.
    fn gizmo_added(name: &str) -> (AddApp, Fake, PathBuf) {
        let (install, mut f) = app_on_disk(name, "gizmo");
        f.subkeys.push("gizmo".into());
        f.reg.insert(
            (format!(r"{MODULES_KEY}\gizmo"), String::new()),
            install.display().to_string(),
        );
        let home = temp(&format!("{name}-home"));
        let mut s = AddApp::default();
        s.scan(&f, &home, &[], false);
        let stg = temp(&format!("{name}-stg"));
        assert_eq!(
            s.add_found(&f, "gizmo", &home, &stg, NOW, &no_move)
                .as_deref(),
            Some("gizmo")
        );
        (s, f, home)
    }

    /// Takes `id` off the hub folder's list, as Remove does.
    fn remove(home: &Path, id: &str) {
        let mut reg = hideout_registry::Registry::open_from_env(home).unwrap();
        reg.remove(id).unwrap();
    }

    #[test]
    fn the_added_line_goes_when_the_app_is_removed_and_a_new_add_says_it_again() {
        let (mut s, f, home) = gizmo_added("note-readd");
        let added = Some(Note::about("gizmo", "Added Gizmo. Choose what it may do."));
        assert_eq!(s.note, added);
        // The page's list has the app by its next look.
        let listed = ["gizmo".to_string()];
        s.scan(&f, &home, &listed, false);
        s.scan(&f, &home, &listed, false);
        assert_eq!(s.note, added);
        remove(&home, "gizmo");
        s.scan(&f, &home, &[], false);
        assert_eq!(s.note, None);
        let shown: Vec<_> = s.shown().iter().map(|c| (&*c.id, c.button())).collect();
        assert_eq!(shown, [("gizmo", "Add".to_string())]);
        let stg = temp("note-readd-again");
        assert_eq!(
            s.add_found(&f, "gizmo", &home, &stg, NOW, &no_move)
                .as_deref(),
            Some("gizmo")
        );
        assert_eq!(s.note, added);
    }

    #[test]
    fn a_removal_before_the_first_look_after_an_add_leaves_no_line_and_offers_add() {
        let (mut s, f, home) = gizmo_added("note-fast-remove");
        remove(&home, "gizmo");
        // The same list as before the click.
        s.scan(&f, &home, &[], false);
        assert_eq!(s.note, None);
        assert_eq!(s.shown().len(), 1);
    }

    #[test]
    fn a_removed_app_that_is_no_longer_found_leaves_no_row_and_no_note() {
        let (mut s, mut f, home) = gizmo_added("note-folder-gone");
        s.scan(&f, &home, &["gizmo".into()], false);
        remove(&home, "gizmo");
        f.subkeys.clear();
        f.reg.clear();
        s.scan(&f, &home, &[], false);
        assert_eq!(s.note, None);
        assert!(s.shown().is_empty());
    }

    #[test]
    fn a_note_stays_while_its_app_is_listed_and_a_refusal_survives_a_list_change() {
        let (install, f) = app_on_disk("note-other", "gizmo");
        let home = temp("note-other-home");
        let stg = temp("note-other-stg");
        let mut s = AddApp::default();
        let both = ["gizmo".to_string(), "vulpes.gadget".to_string()];
        let one = ["gizmo".to_string()];
        s.scan(&f, &home, &both, false);
        assert!(s
            .browse(&f, &Pick(Some(install)), &home, &stg, &both, NOW, &no_move)
            .is_none());
        let already = Some(Note::about("gizmo", words::already("Gizmo")));
        assert_eq!(s.note, already);
        // Another app leaves the list.
        s.scan(&f, &home, &one, false);
        assert_eq!(s.note, already);
        s.scan(&f, &home, &[], false);
        assert_eq!(s.note, None);
        // A refusal is about no listed app.
        let empty = Pick(Some(PathBuf::from(r"C:\Empty")));
        assert!(s
            .browse(&f, &empty, &home, &stg, &[], NOW, &no_move)
            .is_none());
        s.scan(&f, &home, &both, false);
        s.scan(&f, &home, &[], false);
        assert_eq!(s.note, Some(Note::error(words::NO_FILE)));
    }

    // ---- service app files (Add an app accepts them and registers them as adopted) ----

    /// A service app file as an app ships it: relative `run[0]`, two permissions, a comment.
    fn service_text(id: &str, run0: &str) -> String {
        format!(
            "# A service app.\nid = \"{id}\"\nname = \"Gadget\"\nversion = \"0.1.0\"\n\
             kind = \"service\" # how it runs\nfamily = \"vulpes\"\nhub = \"1.5\"\n\
             run = [\"{run0}\", \"--quiet\"]\n\
             permissions = [\"facts.write:gadget.*\", \"facts.read:keyboard.game_mode\"]\n\
             provides = [\"facts:gadget.*\"]\n\n[[ui.panels]]\nid = \"page\"\nslot = \"page\"\n\
             title = \"Gadget\"\nicon = \"chart\"\n"
        )
    }

    /// A real folder with `svc.exe` and a service app file, with a fake `Machine` that reads it.
    fn service_on_disk(name: &str, id: &str, run0: &str) -> (PathBuf, Fake, String) {
        let install = temp(name);
        std::fs::write(install.join("svc.exe"), b"x").unwrap();
        let text = service_text(id, run0);
        std::fs::write(install.join("module.toml"), &text).unwrap();
        let mut f = Fake::default();
        f.files.insert(
            install.join("module.toml"),
            (String::new(), Some(text.clone())),
        );
        f.files
            .insert(install.join("svc.exe"), ("0.1.0".into(), None));
        (install, f, text)
    }

    #[test]
    fn a_service_app_file_is_added_as_adopted_with_its_program_resolved_next_to_it() {
        let (install, f, _) = service_on_disk("svc-add", "vulpes.gadget", "svc.exe");
        let home = temp("svc-add-home");
        let mut s = AddApp::default();
        let id = s.browse(
            &f,
            &Pick(Some(install.clone())),
            &home,
            &temp("svc-stg"),
            &[],
            NOW,
            &no_move,
        );
        assert_eq!(id.as_deref(), Some("vulpes.gadget"));
        assert_eq!(
            s.note,
            Some(Note::about(
                "vulpes.gadget",
                "Added Gadget. Choose what it may do."
            ))
        );
        let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
        let rec = &reg.inventory.modules["vulpes.gadget"];
        assert_eq!(rec.source, "adopted");
        let m = hideout_contract::module::Module::parse(
            &std::fs::read_to_string(reg.module_dir("vulpes.gadget", "0.1.0").join("module.toml"))
                .unwrap(),
            &Context::default(),
        )
        .unwrap();
        assert_eq!(m.kind, Kind::Adopted);
        let run = m.run.unwrap();
        assert_eq!(Path::new(&run[0]), install.join("svc.exe"));
        assert!(Path::new(&run[0]).is_absolute());
        assert_eq!(run[1], "--quiet");
        // Nothing granted: every permission is pending, nothing is allowed or on.
        let view = reg.permission_view("vulpes.gadget").unwrap();
        assert!(view.granted.is_empty());
        assert!(view.adopted);
        let mut pending = view.pending.clone();
        pending.sort();
        assert_eq!(
            pending,
            ["facts.read:keyboard.game_mode", "facts.write:gadget.*"]
        );
        assert!(!reg.hub.enabled("vulpes.gadget"));
    }

    // ---- `[[launch]]` in a service app file (§3, spec v1.37) ----

    /// [`service_text`] at `hub = "1.14"` with two entries that start the file's own program.
    fn hosting_text(run0: &str, first: &str, second: &str) -> String {
        service_text("vulpes.gadget", run0).replace("\"1.5\"", "\"1.14\"")
            + &format!(
                "\n[[launch]]\nid = \"web\"\nlabel = \"Web page\"\n\
                 run = [\"{first}\", \"serve\"] # the page\nhosted = true\n\
                 address = \"http://127.0.0.1:43000/\"\n\n\
                 [[launch]]\nid = \"window\"\nrun = [\"{second}\"]\n"
            )
    }

    fn hosting_on_disk(name: &str, text: &str) -> (PathBuf, Fake) {
        let (install, mut f, _) = service_on_disk(name, "vulpes.gadget", "svc.exe");
        std::fs::write(install.join("module.toml"), text).unwrap();
        f.files.insert(
            install.join("module.toml"),
            (String::new(), Some(text.to_string())),
        );
        (install, f)
    }

    #[test]
    fn a_service_app_file_with_launches_is_added_with_each_program_rewritten_and_nothing_else() {
        let original = hosting_text("svc.exe", "svc.exe", "svc.exe");
        let (install, f) = hosting_on_disk("svc-launch", &original);
        let home = temp("svc-launch-home");
        let c = from_folder(&f, &home, &install).unwrap();
        add(&f, &home, &temp("svc-launch-stg"), &c, NOW, &no_move).unwrap();
        let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
        let staged =
            std::fs::read_to_string(reg.module_dir("vulpes.gadget", "0.1.0").join("module.toml"))
                .unwrap();
        let (a, b): (Vec<_>, Vec<_>) = (original.lines().collect(), staged.lines().collect());
        assert_eq!(a.len(), b.len(), "{staged}");
        let changed: Vec<_> = a.iter().zip(&b).filter(|(x, y)| x != y).collect();
        assert_eq!(changed.len(), 4, "{changed:?}");
        assert!(changed[0].0.starts_with("kind = "), "{changed:?}");
        for (was, now) in &changed[1..] {
            assert!(was.starts_with("run = [\"svc.exe\""), "{was}");
            assert!(
                now.starts_with("run = [") && !now.contains("\"svc.exe\""),
                "{now}"
            );
        }
        assert!(
            changed[2].1.ends_with(", \"serve\"] # the page"),
            "{changed:?}"
        );
        let m = reg.manifest("vulpes.gadget").unwrap();
        let own = m.run.clone().unwrap()[0].clone();
        assert_eq!(Path::new(&own), install.join("svc.exe"));
        assert_eq!(m.launches.len(), 2);
        assert!(
            m.launches.iter().all(|l| l.run[0] == own),
            "{:?}",
            m.launches
        );
        assert_eq!(m.launches[0].run[1..], ["serve".to_string()]);
        assert!(m.launches[0].hosted && !m.launches[1].hosted);
        assert_eq!(
            m.launches[0].loopback().unwrap().to_string(),
            "http://127.0.0.1:43000/"
        );
        // Added is not allowed, and nothing is set to start.
        assert!(reg
            .permission_view("vulpes.gadget")
            .unwrap()
            .granted
            .is_empty());
        assert!(reg.starts_with_hideout("vulpes.gadget").is_empty());
    }

    #[test]
    fn a_service_app_file_whose_launch_starts_anything_else_is_not_read() {
        for (i, other) in [
            "other.exe",
            "SVC.exe",
            "./svc.exe",
            "C:/Windows/System32/cmd.exe",
        ]
        .into_iter()
        .enumerate()
        {
            for text in [
                hosting_text("svc.exe", other, "svc.exe"),
                hosting_text("svc.exe", "svc.exe", other),
            ] {
                let (install, f) = hosting_on_disk(&format!("svc-launch-no-{i}"), &text);
                let home = temp(&format!("svc-launch-no-home-{i}"));
                assert_eq!(
                    from_folder(&f, &home, &install).unwrap_err(),
                    words::NOT_READ,
                    "{other}"
                );
            }
        }
    }

    /// The rewrite itself never writes the program over an entry that starts something else.
    #[test]
    fn the_rewrite_refuses_an_entry_that_is_not_the_files_own_program() {
        let exe = Path::new(r"C:\Apps\gadget\svc.exe");
        for other in ["other.exe", "SVC.exe"] {
            let text = hosting_text("svc.exe", "svc.exe", other);
            assert!(adopted_text(&text, exe).is_err(), "{other}");
        }
        for odd in [
            "launch = 5\n",
            "launch = [5]\n",
            "launch = [{ id = \"web\" }]\n",
            "launch = [{ id = \"web\", run = [] }]\n",
            "[launch]\nid = \"web\"\nrun = [\"svc.exe\"]\n",
        ] {
            let text = format!("kind = \"service\"\nrun = [\"svc.exe\"]\n{odd}");
            assert!(adopted_text(&text, exe).is_err(), "{odd}");
        }
        // The inline spelling is rewritten like the tables.
        let inline = service_text("vulpes.gadget", "svc.exe")
            .replace("\"1.5\"", "\"1.14\"")
            .replace(
                "\n[[ui.panels]]",
                "launch = [{ id = \"web\", run = [\"svc.exe\", \"serve\"], hosted = true }]\n\
                 \n[[ui.panels]]",
            );
        let was = Module::parse(&inline, &Context::app_file()).unwrap();
        let staged = adopted_text(&inline, exe).unwrap();
        assert!(!staged.contains("\"svc.exe\""), "{staged}");
        assert!(same_but_adopted(&was, &staged, Some(exe)), "{staged}");
    }

    #[test]
    fn a_rewrite_that_changed_anything_else_of_a_launch_is_not_the_same_app() {
        let exe = Path::new(r"C:\Apps\gadget\svc.exe");
        let text = hosting_text("svc.exe", "svc.exe", "svc.exe");
        let was = Module::parse(&text, &Context::app_file()).unwrap();
        let staged = adopted_text(&text, exe).unwrap();
        assert!(same_but_adopted(&was, &staged, Some(exe)), "{staged}");
        for (from, to) in [
            ("\"serve\"", "\"serve\", \"--more\""),
            ("43000", "43001"),
            ("127.0.0.1", "localhost"),
            ("hosted = true\n", "hosted = true\n# kept\nlabel_x = 1\n"),
            ("label = \"Web page\"", "label = \"Other\""),
            ("id = \"window\"", "id = \"other\""),
        ] {
            let changed = staged.replacen(from, to, 1);
            assert_ne!(changed, staged, "{from}");
            assert!(!same_but_adopted(&was, &changed, Some(exe)), "{to}");
        }
        // Another program than the resolved one, in the entries or everywhere.
        let elsewhere = adopted_text(&text, Path::new(r"C:\Apps\other\svc.exe")).unwrap();
        assert!(!same_but_adopted(&was, &elsewhere, Some(exe)));
        // An entry gone, or one added.
        let (one, _) = staged.rsplit_once("\n[[launch]]").unwrap();
        assert!(!same_but_adopted(&was, &format!("{one}\n"), Some(exe)));
        let (_, last) = staged.rsplit_once("\n[[launch]]").unwrap();
        let more = format!(
            "{staged}\n[[launch]]{}",
            last.replace("\"window\"", "\"more\"")
        );
        assert!(!same_but_adopted(&was, &more, Some(exe)));
        // A file whose entry started something else is never "the same", whatever was staged.
        let mut odd = was.clone();
        odd.launches[0].run[0] = "other.exe".into();
        assert!(!same_but_adopted(&odd, &staged, Some(exe)));
    }

    #[test]
    fn the_staged_text_is_the_original_except_kind_and_run_0() {
        let (install, f, original) = service_on_disk("svc-text", "vulpes.gadget", "svc.exe");
        let home = temp("svc-text-home");
        let mut s = AddApp::default();
        assert!(s
            .browse(
                &f,
                &Pick(Some(install.clone())),
                &home,
                &temp("svc-stg2"),
                &[],
                NOW,
                &no_move
            )
            .is_some());
        let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
        let staged =
            std::fs::read_to_string(reg.module_dir("vulpes.gadget", "0.1.0").join("module.toml"))
                .unwrap();
        let (a, b): (Vec<_>, Vec<_>) = (original.lines().collect(), staged.lines().collect());
        assert_eq!(a.len(), b.len());
        let mut changed = Vec::new();
        for (x, y) in a.iter().zip(&b) {
            if x != y {
                changed.push((*x, *y));
            }
        }
        assert_eq!(changed.len(), 2, "{changed:?}");
        // The comment on the kind line stays.
        assert_eq!(changed[0].0, "kind = \"service\" # how it runs");
        assert_eq!(changed[0].1, "kind = \"adopted\" # how it runs");
        assert!(changed[1].0.starts_with("run = [\"svc.exe\""));
        assert!(changed[1].1.starts_with("run = ["));
        assert!(changed[1].1.ends_with(", \"--quiet\"]"));
        // Same keys and values otherwise (id, permissions, panels).
        let before: toml_edit::DocumentMut = original.parse().unwrap();
        let after: toml_edit::DocumentMut = staged.parse().unwrap();
        for k in [
            "id",
            "name",
            "version",
            "family",
            "hub",
            "permissions",
            "provides",
            "ui",
        ] {
            assert_eq!(before[k].to_string(), after[k].to_string(), "{k}");
        }
    }

    #[test]
    fn a_run_that_leaves_the_folder_is_refused() {
        let home = temp("svc-esc-home");
        for run0 in [
            "../svc.exe",
            "sub/../../svc.exe",
            "C:/Windows/x.exe",
            "/x.exe",
            "\\\\srv\\s\\x.exe",
        ] {
            let (install, f, _) = service_on_disk("svc-esc", "vulpes.gadget", run0);
            let mut s = AddApp::default();
            assert!(s
                .browse(
                    &f,
                    &Pick(Some(install)),
                    &home,
                    &temp("svc-stg3"),
                    &[],
                    NOW,
                    &no_move
                )
                .is_none());
            let n = s.note.clone().unwrap();
            assert!(n.error, "{run0}");
            assert!(
                n.text == words::NOT_READ || n.text == words::NOT_ADDABLE,
                "{run0}: {}",
                n.text
            );
        }
        // A link inside the folder that leads out is refused after it is resolved.
        let (install, mut f, _) = service_on_disk("svc-link", "vulpes.gadget", "svc.exe");
        f.links.insert(
            install.join("svc.exe"),
            PathBuf::from(r"C:\Elsewhere\other.exe"),
        );
        assert_eq!(
            from_folder(&f, &home, &install).unwrap_err(),
            words::NOT_ADDABLE
        );
        // ...and onto another drive it is not this PC's.
        f.remote.push(PathBuf::from(r"C:\Elsewhere"));
        assert_eq!(
            from_folder(&f, &home, &install).unwrap_err(),
            words::NOT_THIS_PC
        );
        let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
        assert!(reg.inventory.modules.is_empty());
    }

    #[test]
    fn other_kinds_are_still_not_addable() {
        let home = temp("kinds-home");
        for kind in ["content", "runtime", "firmware"] {
            let install = temp(&format!("kind-{kind}"));
            let text = format!(
                "id = \"vulpes.thing\"\nname = \"Thing\"\nversion = \"1.0.0\"\nkind = \"{kind}\"\n\
                 family = \"vulpes\"\nhub = \"1.1\"\n"
            );
            let mut f = Fake::default();
            f.files
                .insert(install.join("module.toml"), (String::new(), Some(text)));
            let got = from_folder(&f, &home, &install).unwrap_err();
            assert!(
                got == words::NOT_ADDABLE || got == words::NOT_READ,
                "{kind}: {got}"
            );
        }
        // A content file the parser accepts is refused by word, not by accident.
        let install = temp("kind-content-ok");
        let text =
            "id = \"vulpes.pack\"\nname = \"Pack\"\nversion = \"1.0.0\"\nkind = \"content\"\n\
                    family = \"vulpes\"\nhub = \"1.1\"\nprovides = [\"content:art\"]\n";
        let mut f = Fake::default();
        f.files.insert(
            install.join("module.toml"),
            (String::new(), Some(text.into())),
        );
        match from_folder(&f, &home, &install) {
            Err(w) => assert!(w == words::NOT_ADDABLE || w == words::NOT_READ, "{w}"),
            Ok(_) => panic!("a content app must not be addable"),
        }
    }

    #[test]
    fn a_folder_inside_the_hubs_own_modules_folder_is_refused() {
        let home = temp("svc-hub-home");
        let inside_hub = home.join("modules").join("vulpes.gadget").join("0.1.0");
        std::fs::create_dir_all(&inside_hub).unwrap();
        let text = service_text("vulpes.gadget", "svc.exe");
        let mut f = Fake::default();
        f.files
            .insert(inside_hub.join("module.toml"), (String::new(), Some(text)));
        f.files
            .insert(inside_hub.join("svc.exe"), ("0.1.0".into(), None));
        assert_eq!(
            from_folder(&f, &home, &inside_hub).unwrap_err(),
            words::INSIDE_HUB
        );
        // The modules folder itself, and a different case of the path, too.
        f.files.insert(
            home.join("modules").join("module.toml"),
            (
                String::new(),
                Some(service_text("vulpes.gadget", "svc.exe")),
            ),
        );
        assert_eq!(
            from_folder(&f, &home, &home.join("modules")).unwrap_err(),
            words::INSIDE_HUB
        );
        // The hub folder itself, naming a program the hub installed, and a folder above it.
        f.files.insert(
            home.join("module.toml"),
            (
                String::new(),
                Some(service_text(
                    "vulpes.gadget",
                    "modules/vulpes.gadget/0.1.0/svc.exe",
                )),
            ),
        );
        assert_eq!(
            from_folder(&f, &home, &home).unwrap_err(),
            words::INSIDE_HUB
        );
        let above = home.parent().unwrap().to_path_buf();
        let down = format!(
            "{}/modules/vulpes.gadget/0.1.0/svc.exe",
            home.file_name().unwrap().to_string_lossy()
        );
        f.files.insert(
            above.join("module.toml"),
            (String::new(), Some(service_text("vulpes.gadget", &down))),
        );
        assert_eq!(
            from_folder(&f, &home, &above).unwrap_err(),
            words::INSIDE_HUB
        );
        // A folder beside it is fine.
        let (install, g, _) = service_on_disk("svc-hub-ok", "vulpes.gadget", "svc.exe");
        assert!(from_folder(&g, &home, &install).is_ok());
        let mut s = AddApp::default();
        assert!(s
            .browse(
                &f,
                &Pick(Some(inside_hub)),
                &home,
                &temp("svc-stg4"),
                &[],
                NOW,
                &no_move
            )
            .is_none());
        assert_eq!(s.note, Some(Note::error(words::INSIDE_HUB)));
        assert_eq!(
            words::INSIDE_HUB,
            "Hideout keeps that folder for its own files. Choose the folder the app was installed in."
        );
    }

    #[test]
    fn a_self_registered_service_folder_is_found_and_added() {
        let (install, mut f, _) = service_on_disk("svc-reg", "vulpes.gadget", "svc.exe");
        f.subkeys.push("vulpes.gadget".into());
        f.reg.insert(
            (format!(r"{MODULES_KEY}\vulpes.gadget"), String::new()),
            install.display().to_string(),
        );
        let home = temp("svc-reg-home");
        let mut s = AddApp::default();
        s.scan(&f, &home, &[], false);
        assert_eq!(s.found.len(), 1);
        assert_eq!(s.found[0].id, "vulpes.gadget");
        assert_eq!(
            s.found[0].program.as_deref(),
            Some(install.join("svc.exe").as_path())
        );
        assert_eq!(
            s.add_found(&f, "vulpes.gadget", &home, &temp("svc-stg5"), NOW, &no_move)
                .as_deref(),
            Some("vulpes.gadget")
        );
        // The program is gone: the card is not offered.
        f.files.remove(&install.join("svc.exe"));
        let mut t = AddApp::default();
        t.scan(&f, &home, &[], false);
        assert!(t.found.is_empty());
    }

    #[test]
    fn a_service_file_that_changed_after_the_look_is_refused() {
        let (install, mut f, _) = service_on_disk("svc-swap", "vulpes.gadget", "svc.exe");
        f.subkeys.push("vulpes.gadget".into());
        f.reg.insert(
            (format!(r"{MODULES_KEY}\vulpes.gadget"), String::new()),
            install.display().to_string(),
        );
        let home = temp("svc-swap-home");
        let mut s = AddApp::default();
        s.scan(&f, &home, &[], false);
        // The program now resolves somewhere else inside the folder.
        std::fs::write(install.join("other.exe"), b"y").unwrap();
        f.files
            .insert(install.join("other.exe"), ("0.1.0".into(), None));
        f.links
            .insert(install.join("svc.exe"), install.join("other.exe"));
        assert!(s
            .add_found(&f, "vulpes.gadget", &home, &temp("svc-stg6"), NOW, &no_move)
            .is_none());
        assert_eq!(s.note, Some(Note::error(words::changed("Gadget"))));
        let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
        assert!(reg.inventory.modules.is_empty());
    }

    // ---- apps next to Hideout ----

    const BESIDE: &str = r"C:\Prog\Hideout";

    /// A service app `name` under `<BESIDE>\apps`, with its program, listed as a sub-folder.
    fn beside(f: &mut Fake, name: &str, id: &str) -> PathBuf {
        let folder = Path::new(BESIDE).join("apps").join(name);
        let text = service_text(id, "svc.exe");
        f.files
            .insert(folder.join("module.toml"), (String::new(), Some(text)));
        f.files
            .insert(folder.join("svc.exe"), ("0.1.0".into(), None));
        f.exe_dir = Some(PathBuf::from(BESIDE));
        f.subs
            .entry(Path::new(BESIDE).join("apps"))
            .or_default()
            .push(folder.clone());
        folder
    }

    #[test]
    fn a_service_app_next_to_hideout_is_found_and_offered() {
        let mut f = Fake::default();
        let folder = beside(&mut f, "gadget", "vulpes.gadget");
        let found = discover(&f, &hh(), &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "vulpes.gadget");
        assert_eq!(
            found[0].program.as_deref(),
            Some(folder.join("svc.exe").as_path())
        );
        assert!(matches!(&found[0].origin, Origin::Folder(x) if *x == folder));
    }

    #[test]
    fn no_exe_folder_or_no_apps_folder_finds_nothing() {
        let mut f = Fake::default();
        beside(&mut f, "gadget", "vulpes.gadget");
        f.exe_dir = None;
        assert!(discover(&f, &hh(), &[]).is_empty());
        f.exe_dir = Some(PathBuf::from(BESIDE));
        f.subs.clear();
        assert!(discover(&f, &hh(), &[]).is_empty());
    }

    #[test]
    fn a_sibling_app_is_listed_once_per_id_and_not_again_when_known() {
        let mut f = Fake::default();
        beside(&mut f, "a", "vulpes.gadget");
        beside(&mut f, "b", "vulpes.gadget");
        assert_eq!(discover(&f, &hh(), &[]).len(), 1);
        // Already in Hideout: not offered.
        assert!(discover(&f, &hh(), &["vulpes.gadget".into()]).is_empty());
        // Already found by its self-registration: the registered one stands, not a second card.
        let (install, mut g, _) = service_on_disk("beside-reg", "vulpes.gadget", "svc.exe");
        g.subkeys.push("vulpes.gadget".into());
        g.reg.insert(
            (format!(r"{MODULES_KEY}\vulpes.gadget"), String::new()),
            install.display().to_string(),
        );
        beside(&mut g, "gadget", "vulpes.gadget");
        let found = discover(&g, &hh(), &[]);
        assert_eq!(found.len(), 1);
        assert!(
            matches!(&found[0].origin, Origin::Folder(x) if *x == install),
            "{:?} vs {install:?}",
            found[0].origin
        );
    }

    #[test]
    fn a_link_that_leads_out_of_the_apps_folder_is_skipped() {
        let mut f = Fake::default();
        let out = PathBuf::from(r"C:\Elsewhere\gadget");
        f.files.insert(
            out.join("module.toml"),
            (String::new(), Some(service_text("vulpes.evil", "svc.exe"))),
        );
        f.files.insert(out.join("svc.exe"), ("0.1.0".into(), None));
        let link = Path::new(BESIDE).join("apps").join("evil");
        f.links.insert(link.clone(), out.clone());
        f.exe_dir = Some(PathBuf::from(BESIDE));
        f.subs.insert(Path::new(BESIDE).join("apps"), vec![link]);
        assert!(discover(&f, &hh(), &[]).is_empty());
        // The program's own link leading out (the folder stays inside) is skipped too.
        let mut g = Fake::default();
        let folder = beside(&mut g, "gadget", "vulpes.gadget");
        g.files.insert(out.join("svc.exe"), ("0.1.0".into(), None));
        g.links.insert(folder.join("svc.exe"), out.join("svc.exe"));
        assert!(discover(&g, &hh(), &[]).is_empty());
    }

    #[test]
    fn only_the_first_thirty_two_folders_by_name_are_read() {
        let mut f = Fake::default();
        for i in 0..40 {
            beside(&mut f, &format!("app{i:02}"), &format!("vulpes.g{i:02}"));
        }
        // List them out of order: the result is by folder name, not by listing order.
        f.subs
            .get_mut(&Path::new(BESIDE).join("apps"))
            .unwrap()
            .reverse();
        let found = discover(&f, &hh(), &[]);
        assert_eq!(found.len(), 32);
        assert!(found.iter().any(|c| c.id == "vulpes.g31"));
        assert!(!found.iter().any(|c| c.id == "vulpes.g32"));
    }

    #[test]
    fn a_sibling_app_whose_program_is_missing_is_not_offered() {
        let mut f = Fake::default();
        let folder = beside(&mut f, "gadget", "vulpes.gadget");
        f.files.remove(&folder.join("svc.exe"));
        assert!(discover(&f, &hh(), &[]).is_empty());
    }

    // ---- a changed app next to Hideout is offered again ----

    /// A sibling app on real disk (`<exe dir>/apps/gadget`) with a fake `Machine` that reads it.
    pub(crate) struct Sib {
        pub(crate) f: Fake,
        pub(crate) folder: PathBuf,
        pub(crate) home: PathBuf,
    }

    fn sib_text(version: &str, run0: &str) -> String {
        service_text("vulpes.gadget", run0)
            .replace("version = \"0.1.0\"", &format!("version = \"{version}\""))
            .replace(
                "permissions = [\"facts.write:gadget.*\", \"facts.read:keyboard.game_mode\"]",
                "permissions = [\"hub.notify\"]",
            )
            .replace("provides = [\"facts:gadget.*\"]\n", "")
    }

    /// Writes the sibling's file and program (`body`) to disk and to the fake.
    pub(crate) fn sib_write(s: &mut Sib, version: &str, run0: &str, body: &[u8]) {
        let text = sib_text(version, run0);
        std::fs::write(s.folder.join(run0), body).unwrap();
        std::fs::write(s.folder.join("module.toml"), &text).unwrap();
        s.f.files
            .insert(s.folder.join("module.toml"), (String::new(), Some(text)));
        s.f.files
            .insert(s.folder.join(run0), ("0.1.0".into(), None));
    }

    pub(crate) fn sib(name: &str) -> Sib {
        let root = temp(name);
        let folder = root.join("apps").join("gadget");
        std::fs::create_dir_all(&folder).unwrap();
        let mut f = Fake {
            exe_dir: Some(root.clone()),
            ..Fake::default()
        };
        f.subs.insert(root.join("apps"), vec![folder.clone()]);
        let mut s = Sib {
            f,
            folder,
            home: temp(&format!("{name}-home")),
        };
        sib_write(&mut s, "0.1.0", "svc.exe", b"program v1");
        s
    }

    pub(crate) const GADGET: &str = "vulpes.gadget";

    /// Changes the text of the sibling's file, on disk and in the fake.
    pub(crate) fn sib_edit(s: &mut Sib, edit: impl FnOnce(String) -> String) {
        let at = s.folder.join("module.toml");
        let text = edit(std::fs::read_to_string(&at).unwrap());
        std::fs::write(&at, &text).unwrap();
        s.f.files.insert(at, (String::new(), Some(text)));
    }

    /// Adds the sibling (as the card's Add does) and allows `hub.notify` for it.
    pub(crate) fn sib_added_and_allowed(s: &Sib) {
        let mut a = AddApp::default();
        a.scan(&s.f, &s.home, &[], true);
        assert_eq!(a.found[0].button(), "Add");
        assert!(a.found[0].row_line().is_none());
        assert_eq!(
            a.add_found(&s.f, GADGET, &s.home, &s.home.join("stg"), NOW, &no_move)
                .as_deref(),
            Some(GADGET)
        );
        let mut reg = hideout_registry::Registry::open_from_env(&s.home).unwrap();
        let list = reg.permission_list(GADGET).unwrap();
        reg.approve_listed(
            GADGET,
            list.code(),
            &["hub.notify".to_string()],
            &[],
            NOW,
            "dialog",
            false,
        )
        .unwrap();
        // These fixtures model a program change that voids the OK; the identity key has its own
        // tests (hideout-registry allow_identity), so it is cleared here.
        reg.stop_keeping(GADGET).unwrap();
        assert_eq!(reg.inventory.modules[GADGET].granted, ["hub.notify"]);
    }

    #[test]
    fn a_changed_sibling_app_is_offered_as_an_update_and_the_same_one_is_not() {
        let mut s = sib("upd-offer");
        sib_added_and_allowed(&s);
        let held = [GADGET.to_string()];
        // The same version and the same program: nothing to offer.
        assert!(discover(&s.f, &s.home, &held).is_empty());
        // A new version of the file.
        sib_write(&mut s, "0.2.0", "svc.exe", b"program v2");
        let found = discover(&s.f, &s.home, &held);
        assert_eq!(found.len(), 1);
        let c = &found[0];
        assert_eq!(
            (c.version.as_str(), c.update_of.as_deref()),
            ("0.2.0", Some("0.1.0"))
        );
        assert_eq!(words::found_line(&c.name, &c.version), "Gadget 0.2.0");
        assert_eq!(c.button(), "Update in Hideout");
        assert_eq!(
            c.row_line().as_deref(),
            Some("Gadget \u{b7} Changed since you added it")
        );
        // The same version but another program: offered too.
        let mut t = sib("upd-offer-prog");
        sib_added_and_allowed(&t);
        sib_write(&mut t, "0.1.0", "svc2.exe", b"program v1");
        let found = discover(&t.f, &t.home, &[GADGET.to_string()]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].update_of.as_deref(), Some("0.1.0"));
        // A changed file with a missing program is not offered.
        let mut u = sib("upd-offer-gone");
        sib_added_and_allowed(&u);
        sib_write(&mut u, "0.2.0", "svc.exe", b"program v2");
        u.f.files.remove(&u.folder.join("svc.exe"));
        assert!(discover(&u.f, &u.home, &[GADGET.to_string()]).is_empty());
    }

    /// The Found card's words for an update: the held version beside the new one, a hover that
    /// says Update, and the plain Add words for a new app.
    #[test]
    fn an_update_card_says_what_you_have_and_hovers_as_update() {
        assert_eq!(
            words::update_line("PC sensors", "0.2.0", "0.1.0"),
            "PC sensors 0.2.0 \u{b7} you have 0.1.0"
        );
        assert_eq!(
            words::update_line("PC sensors", "0.1.0", "0.1.0"),
            "PC sensors 0.1.0 \u{b7} Changed since you added it"
        );
        // No held version: only the new one, never a made-up one.
        assert_eq!(
            words::update_line("PC sensors", "0.2.0", ""),
            "PC sensors 0.2.0"
        );
        // An empty new version: just the name, no double space.
        assert_eq!(
            words::update_line("PC sensors", "", "0.1.0"),
            "PC sensors \u{b7} you have 0.1.0"
        );
        assert_eq!(words::found_line("PC sensors", ""), "PC sensors");
        assert_eq!(
            words::update_hover("PC sensors", r"C:\Apps\x"),
            r"Update PC sensors in Hideout. Found in C:\Apps\x"
        );
        assert_eq!(
            words::updated("PC sensors"),
            "Updated PC sensors. Choose what it may do."
        );
        let mut s = sib("upd-words");
        sib_added_and_allowed(&s);
        let held = [GADGET.to_string()];
        sib_write(&mut s, "0.2.0", "svc.exe", b"program v2");
        let c = discover(&s.f, &s.home, &held).remove(0);
        assert_eq!(c.line(), "Gadget 0.2.0 \u{b7} you have 0.1.0");
        assert_eq!(
            c.hover(),
            format!("Update Gadget in Hideout. Found in {}", c.folder())
        );
        let mut n = c.clone();
        n.update_of = None;
        assert_eq!(n.line(), "Gadget 0.2.0");
        assert_eq!(
            n.hover(),
            format!("Add Gadget to Hideout. Found in {}", c.folder())
        );
    }

    #[test]
    fn pressing_update_registers_the_new_version_and_program_and_the_allow_is_asked_again() {
        let mut s = sib("upd-press");
        sib_added_and_allowed(&s);
        let before = hideout_registry::Registry::open_from_env(&s.home).unwrap();
        assert!(before.manifest(GADGET).unwrap().run.unwrap()[0].ends_with("svc.exe"));
        drop(before);
        // A new build under another file name: new version, new run[0], new hash.
        sib_write(&mut s, "0.2.0", "svc2.exe", b"program v2");
        let held = [GADGET.to_string()];
        let mut a = AddApp::default();
        a.scan(&s.f, &s.home, &held, true);
        assert_eq!(a.shown().len(), 1);
        assert_eq!(
            a.add_found(&s.f, GADGET, &s.home, &temp("upd-press-stg"), NOW, &no_move)
                .as_deref(),
            Some(GADGET)
        );
        assert_eq!(
            a.note,
            Some(Note::about(
                GADGET,
                "Updated Gadget. Choose what it may do."
            ))
        );
        let reg = hideout_registry::Registry::open_from_env(&s.home).unwrap();
        let rec = &reg.inventory.modules[GADGET];
        assert_eq!(
            (rec.version.as_str(), rec.source.as_str()),
            ("0.2.0", "adopted")
        );
        let run0 = reg.manifest(GADGET).unwrap().run.unwrap()[0].clone();
        assert!(run0.ends_with("svc2.exe"), "{run0}");
        // Nothing stays allowed: back to pending, the old choice kept only as the suggestion.
        assert!(rec.granted.is_empty(), "{:?}", rec.granted);
        assert_eq!(rec.pending_permissions, ["hub.notify"]);
        assert_eq!(rec.last_choice, ["hub.notify"]);
        assert!(rec.bound.as_ref().is_some_and(|b| b.void));
        assert!(!reg.hub.enabled(GADGET));
        // And what Hideout holds is now the file's: no second offer.
        assert!(discover(&s.f, &s.home, &held).is_empty());
    }

    #[test]
    fn a_record_that_is_not_an_adopted_one_is_not_offered_an_update() {
        let mut s = sib("upd-other");
        sib_added_and_allowed(&s);
        let mut reg = hideout_registry::Registry::open_from_env(&s.home).unwrap();
        reg.inventory.modules.get_mut(GADGET).unwrap().source = "sideload".into();
        reg.inventory.save(&s.home.join("inventory.json")).unwrap();
        drop(reg);
        sib_write(&mut s, "0.2.0", "svc.exe", b"program v2");
        assert!(discover(&s.f, &s.home, &[GADGET.to_string()]).is_empty());
    }

    #[test]
    fn a_registered_copy_that_is_not_the_staged_text_is_unregistered() {
        let (install, f, _) = service_on_disk("svc-rb", "vulpes.gadget", "svc.exe");
        let home = temp("svc-rb-home");
        let c = from_folder(&f, &home, &install).unwrap();
        let id = add(&f, &home, &temp("svc-rb-stg"), &c, NOW, &no_move).unwrap();
        // Registered, and the copy is the staged text: the check passes and keeps the record.
        let staged =
            adopted_text(c.text.as_deref().unwrap(), c.program.as_deref().unwrap()).unwrap();
        assert!(registered_matches(&home, &id, &staged, true));
        assert!(hideout_registry::Registry::open_from_env(&home)
            .unwrap()
            .inventory
            .modules
            .contains_key(&id));
        let other = format!("{staged}# changed");
        // A different text, on a record that was there before this add: refused, record kept.
        assert!(!registered_matches(&home, &id, &other, false));
        assert!(hideout_registry::Registry::open_from_env(&home)
            .unwrap()
            .inventory
            .modules
            .contains_key(&id));
        // The same on a record this add made: refused, and the record goes.
        assert!(!registered_matches(&home, &id, &other, true));
        let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
        assert!(!reg.inventory.modules.contains_key(&id));
    }

    /// A card whose file names another id than the card does is refused before anything is
    /// staged: nothing is registered, and a record of the id the file names is not touched.
    #[test]
    fn a_candidate_whose_text_names_another_id_is_refused_and_registers_nothing() {
        let (install, f, _) = service_on_disk("svc-otherid", "vulpes.gadget", "svc.exe");
        let home = temp("svc-otherid-home");
        let mut c = from_folder(&f, &home, &install).unwrap();
        c.id = "vulpes.other".into();
        let stg = temp("svc-otherid-stg");
        assert_eq!(
            add(&f, &home, &stg, &c, NOW, &no_move),
            Err(words::changed(&c.name))
        );
        let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
        assert!(reg.inventory.modules.is_empty());
        drop(reg);
        // A record of the id the file names was there already: refused, and it is left as it was.
        c.id = "vulpes.gadget".into();
        add(&f, &home, &stg, &c, NOW, &no_move).unwrap();
        let held = hideout_registry::Registry::open_from_env(&home)
            .unwrap()
            .inventory
            .modules["vulpes.gadget"]
            .clone();
        c.id = "vulpes.other".into();
        assert!(add(&f, &home, &stg, &c, NOW, &no_move).is_err());
        let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
        assert_eq!(reg.inventory.modules.len(), 1);
        assert_eq!(reg.inventory.modules["vulpes.gadget"], held);
    }

    /// When the adopt code still reports another id, that record goes only if the call made it.
    #[test]
    fn a_stray_record_is_dropped_only_when_the_call_made_it() {
        let (install, f, _) = service_on_disk("svc-stray", "vulpes.gadget", "svc.exe");
        let home = temp("svc-stray-home");
        let c = from_folder(&f, &home, &install).unwrap();
        add(&f, &home, &temp("svc-stray-stg"), &c, NOW, &no_move).unwrap();
        let line = "registered vulpes.gadget 0.1.0 (installed separately)";
        let has = || {
            hideout_registry::Registry::open_from_env(&home)
                .unwrap()
                .inventory
                .modules
                .contains_key("vulpes.gadget")
        };
        drop_stray(&home, line, Some(&["vulpes.gadget".to_string()]));
        assert!(has());
        drop_stray(&home, line, None);
        assert!(has());
        drop_stray(&home, line, Some(&[]));
        assert!(!has());
    }

    /// A refused pick says what to do next, in exact words.
    #[test]
    fn a_refused_pick_says_what_to_do_next() {
        assert_eq!(
            words::NOT_READ,
            "That app's file couldn't be read. Reinstall the app, then try again."
        );
        assert_eq!(
            words::NOT_ADDABLE,
            "That app can't be added to Hideout. To add a different app, choose its folder."
        );
        assert_eq!(
            words::NOT_THIS_PC,
            "Hideout adds apps only from this PC's own drive. Choose a folder there."
        );
        for w in [
            words::NO_FILE,
            words::NOT_READ,
            words::NOT_ADDABLE,
            words::NOT_THIS_PC,
            words::INSIDE_HUB,
        ] {
            let last = w.trim_end_matches('.').rsplit(". ").next().unwrap();
            assert!(w.contains(". "), "{w}");
            assert!(
                last.to_lowercase().contains("choose ") || last.ends_with("try again"),
                "{w}"
            );
        }
    }

    /// No UI string names a product: the words module is generic.
    #[test]
    fn the_words_name_no_product() {
        let all = [
            words::TURN_OFF_TO_UPDATE,
            words::TURN_OFF_TO_GO_BACK,
            words::READY_TO_UPDATE,
            words::FOUND_TITLE,
            words::FOUND_BODY,
            words::ADD,
            words::ADD_AN_APP,
            words::ADD_TITLE,
            words::ADD_BODY,
            words::BROWSE,
            words::CANCEL,
            words::NO_FILE,
            words::NOT_READ,
            words::NOT_ADDABLE,
            words::NOT_THIS_PC,
            words::INSIDE_HUB,
            words::NOT_NOW,
            words::LIST_NOT_READ,
            words::SECRETS_BEFORE_NONE,
            crate::adopt::NOT_SET_ASIDE,
            crate::adopt::ASIDE_NOT_SAVED,
            crate::adopt::SECRETS_NOT_USED,
        ];
        let sentences = [
            words::added("Gizmo"),
            words::program_missing("Gizmo"),
            words::not_saved("Gizmo"),
            words::changed("Gizmo"),
            words::not_set_aside_add("Gizmo"),
            words::not_set_aside_update("Gizmo"),
            words::aside_not_saved_add("Gizmo"),
            words::aside_not_saved_update("Gizmo"),
            words::changed_aside_add("Gizmo"),
            words::changed_aside_update("Gizmo"),
            words::older_line("Gizmo", "1.0.0", "2.0.0"),
            words::went_back_after(Some("Gizmo"), "1.0.0", true, false),
            words::turning_off("Gizmo"),
            words::earlier_blocks_update("Gizmo"),
            words::still_running("Gizmo"),
            words::restarting_wait("Gizmo"),
        ];
        for w in sentences.iter().map(String::as_str).chain(all) {
            let l = w.to_lowercase();
            for p in find_installed::products() {
                assert!(!l.contains(&p.name.to_lowercase()), "{w}");
            }
            assert!(!l.contains("arete") && !l.contains("module.toml"), "{w}");
            assert!(!l.contains("program"), "{w}");
        }
    }

    #[test]
    fn named_lines_fit_the_limit_and_the_copy_is_exact() {
        let long = "A very long app name indeed, longer than any line allows";
        let wide = "\u{1F98A}".repeat(18);
        for name in ["Gizmo", "Twenty Char App Name", long, wide.as_str()] {
            for l in [
                words::turning_off(name),
                words::earlier_blocks_update(name),
                words::still_running(name),
                words::restarting_wait(name),
            ] {
                assert!(l.len() <= words::LINE_LIMIT, "{} bytes: {l}", l.len());
            }
        }
        assert_eq!(words::turning_off("Gizmo"), "Turning off Gizmo\u{2026}");
        assert!(words::turning_off(long).contains('\u{2026}'));
        assert_eq!(words::TURN_OFF_TO_UPDATE, "Turn it off, then update.");
        assert_eq!(words::TURN_OFF_TO_GO_BACK, "Turn it off, then go back.");
        assert_eq!(words::READY_TO_UPDATE, "Off. Ready to update.");
        assert!(words::went_back_after(Some("Gizmo"), "1.0.0", false, false)
            .starts_with("Went back to Gizmo 1.0.0."));
    }
}
