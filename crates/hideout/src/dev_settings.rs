// SPDX-License-Identifier: MIT
//! R5 of the 0-click rebuild plan: the registry side of **Settings > Developer**. It implements
//! the shell's [`DevControl`] over the hub's folder.
//!
//! Fails closed: **Add a folder...** opens the picker here and sends what it chose to
//! [`Registry::try_add_dev_folder`], the one place the folder checks run. No other call writes
//! the list, and nothing on the page can hand this a path to add.
#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hideout_acl::HUB_FILE_WAIT;
use hideout_registry::dev_folder::{path_within, DevFolderRefusal, FolderProblem, RowProblem};
use hideout_registry::drive::NotLocalKind;
use hideout_registry::inventory::{IdentityClass, ADOPTED};
use hideout_registry::keyboard::same_path;
use hideout_registry::{DevFlags, Failure, Registry};
use hideout_shell::dev_settings::{
    self as words, AppAction, AppState, DevApp, DevClick, DevControl, DevRow, DevView, Note, Saving,
};
use hideout_shell::settings_writer::{Unfinished, Waker};
use words::Problem;

/// Picks a folder; `None` when the user cancelled.
pub type Pick = Box<dyn Fn() -> Option<PathBuf>>;

/// The page was last drawn more than this ago: it was closed and opened again, so the list is
/// read afresh (there is no on-show hook, and no timer).
const REOPENED: Duration = Duration::from_secs(1);

/// A note older than this is gone when the page is opened again.
const NOTE_LIFE: Duration = Duration::from_secs(30);

pub struct RegistryDev {
    lists: Lists,
    pick: Pick,
    /// The save waiting for a held settings file, on a writer thread.
    waiting: Option<Waiting>,
    /// Asks for the frame that reads the writer thread's answer.
    wake: Waker,
    /// The line after the last click, and when it was said.
    note: Option<(Said, Instant)>,
    shown: Option<(DevView, Instant)>,
    /// The apps kept over rebuilds in `shown`, each with whether it is turned on.
    kept: BTreeMap<String, bool>,
    /// Hub facts (the run state); none without a hub.
    facts: Option<Facts>,
    /// Review... and Set up...: asks for an app's permission dialog.
    opener: Option<Open>,
}

impl RegistryDev {
    pub fn new(home: PathBuf, pick: Pick) -> Self {
        Self {
            lists: Lists {
                home,
                mode: None,
                #[cfg(test)]
                probes: None,
            },
            pick,
            waiting: None,
            wake: Arc::new(|| {}),
            note: None,
            shown: None,
            kept: BTreeMap::new(),
            facts: None,
            opener: None,
        }
    }

    /// Where the apps' run state comes from.
    pub fn with_facts(mut self, f: Facts) -> Self {
        self.facts = Some(f);
        self
    }

    /// What Review... and Set up... do.
    pub fn with_open(mut self, o: Open) -> Self {
        self.opener = Some(o);
        self
    }

    #[cfg(test)]
    fn with_mode(mut self, on: bool) -> Self {
        self.lists.mode = Some(DevFlags::both(on));
        self
    }

    #[cfg(test)]
    fn with_probes(mut self, p: hideout_registry::dev_folder::DevProbes) -> Self {
        self.lists.probes = Some(p);
        self
    }

    /// The listed folders with their apps; `kept` is filled with the apps kept over rebuilds.
    fn rows(reg: &Registry, kept: &mut BTreeMap<String, bool>) -> Vec<DevRow> {
        reg.dev_folder_rows()
            .into_iter()
            .map(|r| {
                let apps = apps_in(reg, &r.path, r.problem.is_none(), kept);
                DevRow {
                    path: r.path,
                    apps,
                    problem: r.problem.map(row_problem),
                    also_inside: r.inside,
                }
            })
            .collect()
    }

    fn read(&self) -> (DevView, BTreeMap<String, bool>) {
        let mut kept = BTreeMap::new();
        // An unreadable registry shows the switch off: nothing claims to be on.
        let Some(reg) = self.lists.open() else {
            return (DevView::default(), kept);
        };
        if !reg.dev_folders_on() {
            // Off: the switch, and the paths of folders still listed.
            let v = DevView {
                folders: reg
                    .dev_folders()
                    .into_iter()
                    .map(|path| DevRow {
                        path,
                        apps: Vec::new(),
                        problem: None,
                        also_inside: None,
                    })
                    .collect(),
                ..DevView::default()
            };
            return (v, kept);
        }
        let v = DevView {
            on: true,
            folders: Self::rows(&reg, &mut kept),
            from_env: reg.dev_folders_forced(),
            restart: reg.restart_after_rebuild(),
            ..DevView::default()
        };
        (v, kept)
    }

    fn add(&mut self) {
        // Cancelled: nothing changes and nothing is said.
        let Some(picked) = (self.pick)() else {
            return;
        };
        // A name that isn't valid text can't be stored or checked: say so, plainly.
        match picked.to_str() {
            Some(path) => self.save(Save::Add(path.to_string())),
            None => self.show(Some(Said::list(Problem::NameUnreadable.line(), true))),
        }
    }

    /// Makes `save` here without waiting for the settings file; held, it is made again on a
    /// writer thread, and the page says "Saving..." until that answers (#1553).
    fn save(&mut self, save: Save) {
        let ran = self.lists.run(&save, Duration::ZERO);
        if !ran.held {
            return self.show(ran.note);
        }
        let (answer, answered) = mpsc::channel();
        let saving = save.saving();
        let (lists, wake) = (self.lists.clone(), self.wake.clone());
        // Quitting waits for this.
        let unfinished = Unfinished::process().begin();
        let spawned = std::thread::Builder::new()
            .name(WRITER.into())
            .spawn(move || {
                let _unfinished = unfinished;
                // Locals drop in reverse order, also in a panic: the channel is answered or
                // closed by the time the frame that reads it is asked for.
                let _wake = WakeOnDrop(wake);
                let answer = answer;
                let _ = answer.send(lists.run(&save, HUB_FILE_WAIT));
            });
        match spawned {
            Ok(_) => {
                self.note = None;
                self.waiting = Some(Waiting { saving, answered });
            }
            Err(e) => {
                log::warn!("dev folders: no writer thread: {e}");
                self.show(ran.note);
            }
        }
    }

    /// Takes the writer thread's answer, if it has come.
    fn take_answer(&mut self) {
        let Some(w) = &self.waiting else { return };
        let ran = match w.answered.try_recv() {
            Ok(ran) => ran,
            Err(TryRecvError::Empty) => return,
            // The thread died with no answer: nothing is claimed saved.
            Err(TryRecvError::Disconnected) => Ran::said(words::UNFINISHED, true),
        };
        self.waiting = None;
        self.show(ran.note);
        self.shown = None;
    }

    fn show(&mut self, note: Option<Said>) {
        self.note = note.map(|n| (n, Instant::now()));
    }

    /// Review... / Set up... on an app line: only for an app the page shows with that link.
    fn ask(&self, id: &str, what: AppAction) {
        let shown = self.shown.as_ref().is_some_and(|(v, _)| {
            v.folders
                .iter()
                .flat_map(|r| &r.apps)
                .any(|a| a.id == id && a.state.action() == Some(what))
        });
        if !shown {
            log::warn!("dev folders: {what:?} for an app the page does not show that way: ignored");
            return;
        }
        if let Some(open) = &self.opener {
            open(id, what == AppAction::SetUp);
        }
    }
}

/// The name of the thread that makes a save which found the settings file held.
const WRITER: &str = "hideout-dev-writer";

/// Asks for a frame when dropped.
struct WakeOnDrop(Waker);

impl Drop for WakeOnDrop {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// What opening the registry takes, here or on the writer thread.
#[derive(Clone)]
struct Lists {
    home: PathBuf,
    /// Tests: the drive and sync answers the registry is opened with (none: the real ones).
    #[cfg(test)]
    probes: Option<hideout_registry::dev_folder::DevProbes>,
    /// Tests: open the registry with dev mode forced to this instead of reading the environment.
    mode: Option<DevFlags>,
}

/// A line to show, and where: under the Use dev folders switch, or at the list.
#[derive(Clone)]
struct Said {
    note: Note,
    at_switch: bool,
}

impl Said {
    fn list(text: &str, error: bool) -> Said {
        let text = text.to_string();
        Said {
            note: Note { text, error },
            at_switch: false,
        }
    }
}

/// A save the page asked for.
enum Save {
    /// The Use dev folders switch, to this state: the user's own click.
    Folders(bool),
    Add(String),
    Remove(String),
    Restart(bool),
}

impl Save {
    fn saving(&self) -> Saving {
        match self {
            Save::Folders(_) => Saving::Folders,
            Save::Add(_) => Saving::Add,
            Save::Remove(path) => Saving::Remove(path.clone()),
            Save::Restart(_) => Saving::Restart,
        }
    }
}

/// How a save ended: the line to say (none: nothing), and whether a held settings file stopped
/// it before anything was written.
struct Ran {
    note: Option<Said>,
    held: bool,
}

impl Ran {
    fn quiet() -> Ran {
        Ran {
            note: None,
            held: false,
        }
    }

    fn said(text: &str, error: bool) -> Ran {
        Ran {
            note: Some(Said::list(text, error)),
            held: false,
        }
    }

    /// The same line, said at the Use dev folders switch.
    fn at_switch(mut self) -> Ran {
        if let Some(n) = &mut self.note {
            n.at_switch = true;
        }
        self
    }

    /// A save that failed: `busy_line` if a list was held, else that it couldn't be saved.
    fn failed(f: &Failure, busy_line: &str) -> Ran {
        let held = busy(f);
        Ran {
            held,
            ..Ran::said(if held { busy_line } else { words::FAILED }, true)
        }
    }
}

/// A save on the writer thread, and where its answer comes.
struct Waiting {
    saving: Saving,
    answered: Receiver<Ran>,
}

impl Lists {
    fn open(&self) -> Option<Registry> {
        let r = match self.mode {
            Some(flags) => Registry::open_with(&self.home, flags),
            None => Registry::open_from_env(&self.home),
        };
        match r {
            Ok(r) => {
                #[cfg(test)]
                let r = match &self.probes {
                    Some(p) => r.with_dev_probes(p.clone()),
                    None => r,
                };
                Some(r)
            }
            Err(e) => {
                log::warn!("dev folders: registry not read ({e:?})");
                None
            }
        }
    }

    /// Makes `save`, waiting `wait` at most for a held settings file.
    fn run(&self, save: &Save, wait: Duration) -> Ran {
        let Some(reg) = self.open() else {
            let ran = Ran::said(words::FAILED, true);
            return match save {
                Save::Folders(_) => ran.at_switch(),
                _ => ran,
            };
        };
        let reg = reg.with_hub_wait(wait);
        match save {
            Save::Folders(on) => Self::use_folders(reg, *on),
            Save::Add(path) => Self::add(reg, path),
            Save::Remove(path) => self.remove(reg, path),
            Save::Restart(on) => Self::restart(reg, *on),
        }
    }

    /// Saves the switch. The one call of [`Registry::set_dev_on`] in Hideout, and only
    /// [`DevClick::Folders`], the user's own click, leads here.
    fn use_folders(mut reg: Registry, on: bool) -> Ran {
        // Started with the path on (a lab build): the switch is greyed and saves nothing.
        if reg.dev_folders_forced() {
            return Ran::quiet();
        }
        match reg.set_dev_on(on) {
            Ok(()) => {
                log::info!("use dev folders turned {} by the user", onoff(on));
                let line = if on {
                    words::TURNED_ON
                } else {
                    words::TURNED_OFF
                };
                Ran::said(line, false).at_switch()
            }
            Err(e) => {
                log::warn!("dev folders: switch not saved: {e:?}");
                Ran::failed(&e, words::USE_BUSY).at_switch()
            }
        }
    }

    fn add(mut reg: Registry, path: &str) -> Ran {
        match reg.try_add_dev_folder(path) {
            Ok(a) if a.was_listed => Ran::said(words::ALREADY, false),
            Ok(a) => {
                log::info!("dev folder added by the user: {}", a.path);
                // Apps already in it that still need the user's Review: named, never allowed here.
                let mut kept = BTreeMap::new();
                let names: Vec<String> = RegistryDev::rows(&reg, &mut kept)
                    .into_iter()
                    .filter(|r| same_path(&r.path, &a.path))
                    .flat_map(|r| r.apps)
                    .filter(|x| matches!(x.state, AppState::NotKept | AppState::NeedsOk))
                    .map(|x| x.name)
                    .collect();
                Ran::said(&words::added_line(&names), false)
            }
            Err(e) => Self::refused(e),
        }
    }

    fn refused(e: DevFolderRefusal) -> Ran {
        let no = |line: &str| Ran::said(line, true);
        match e {
            DevFolderRefusal::ModeOff => no(words::ADD_MODE_OFF),
            DevFolderRefusal::NotAFolder => no(Problem::Missing.line()),
            DevFolderRefusal::NotLocal(k) => no(not_local(k).line()),
            DevFolderRefusal::Cloud => no(Problem::Cloud.line()),
            DevFolderRefusal::CloudUnknown => no(Problem::CloudUnknown.line()),
            DevFolderRefusal::NameUnreadable => no(Problem::NameUnreadable.line()),
            // Plain news, not an error: nothing is wrong, the folder is already covered.
            DevFolderRefusal::InsideListed(parent) => {
                Ran::said(&words::inside_line(&parent), false)
            }
            DevFolderRefusal::Problem(p) => no(folder_problem(p).line()),
            DevFolderRefusal::Failed(f) => {
                log::warn!("dev folders: not added: {f:?}");
                Ran::failed(&f, words::ADD_BUSY)
            }
        }
    }

    fn remove(&self, mut reg: Registry, path: &str) -> Ran {
        // Only a listed folder can be taken off, by the spelling the list shows.
        let mut kept = BTreeMap::new();
        let apps = RegistryDev::rows(&reg, &mut kept)
            .into_iter()
            .find(|r| r.path == path)
            .map(|r| words::kept_names(&r.apps));
        let Some(apps) = apps else {
            // Not on the list: nothing was removed, so nothing is claimed.
            return Ran::quiet();
        };
        match reg.remove_dev_folder(path) {
            Ok(_) => {
                log::info!("dev folder removed by the user: {path}");
                Ran::said(&words::removed_line(&apps), false)
            }
            Err(e) => {
                log::warn!("dev folders: not removed: {e:?}");
                // The folder list may have been written before the inventory write failed:
                // then the folder is gone, and "Nothing changed" would be untrue.
                let still_listed = self
                    .open()
                    .is_none_or(|r| r.dev_folder_rows().iter().any(|x| x.path == path));
                if still_listed {
                    Ran::failed(&e, words::REMOVE_BUSY)
                } else {
                    Ran::said(words::REMOVED_NOT_TIDY, true)
                }
            }
        }
    }

    fn restart(mut reg: Registry, on: bool) -> Ran {
        match reg.set_restart_after_rebuild(on) {
            Ok(()) => {
                log::info!("restart after a rebuild turned {} by the user", onoff(on));
                Ran::quiet()
            }
            Err(e) => {
                log::warn!("dev folders: restart switch not saved: {e:?}");
                Ran::failed(&e, words::RESTART_BUSY)
            }
        }
    }
}

/// A save refused because a list was held: nothing was written.
fn busy(f: &Failure) -> bool {
    matches!(f, Failure::Io(e) if e.kind() == ErrorKind::WouldBlock)
}

/// Reads a fact of the hub (`module.<id>.state`); none when there is no hub or no such fact.
pub type Facts = Box<dyn Fn(&str) -> Option<serde_json::Value>>;

/// Shows an app's permission dialog: (the hub's id, true for Set up... and false for Review...).
pub type Open = Box<dyn Fn(&str, bool)>;

/// How an app that is kept over rebuilds is doing, from whether it is on and its `state` fact.
/// A missing or unknown fact is never "running".
fn run_state(enabled: bool, fact: Option<&serde_json::Value>) -> AppState {
    if !enabled {
        return AppState::Off;
    }
    match fact.and_then(|v| v.as_str()) {
        Some("running") => AppState::Running,
        Some("starting" | "restarting" | "update-busy") => AppState::Restarting,
        Some("crash-stopped" | "crash-looped" | "install-failed" | "quarantined" | "revoked") => {
            AppState::Stopped
        }
        _ => AppState::Off,
    }
}

/// The apps in one listed folder, and which of them are kept (id to whether it is turned on).
///
/// A row that qualifies lists every adopted app whose program is inside the folder. A row with a
/// problem lists only what was stored for it, as ignored. Read only.
fn apps_in(
    reg: &Registry,
    folder: &str,
    qualifies: bool,
    kept: &mut BTreeMap<String, bool>,
) -> Vec<DevApp> {
    let mut out: Vec<DevApp> = Vec::new();
    for (id, m) in &reg.inventory.modules {
        if m.source != ADOPTED {
            continue;
        }
        let name = |v: Option<&hideout_registry::permission::View>| {
            v.map(|v| v.listing.name.clone())
                .filter(|n| !n.is_empty())
                .or_else(|| reg.manifest(id).map(|m| m.name))
                .unwrap_or_else(|| id.clone())
        };
        let view = reg.permission_view(id).ok();
        let state = if !qualifies {
            // Only what was stored for this folder.
            let stored = matches!(
                m.identity.as_ref().map(|i| &i.class),
                Some(IdentityClass::DevFolder { folder: Some(f) }) if same_path(f, folder)
            );
            if !stored {
                continue;
            }
            AppState::Ignored
        } else {
            let Some(v) = view.as_ref() else { continue };
            if !path_within(folder, &v.listing.exe_path) {
                continue;
            }
            if v.bound.is_none() && v.granted.is_empty() {
                AppState::NotAllowed
            } else if v.void.is_some() || (v.bound.is_some() && !v.pending.is_empty()) {
                AppState::NeedsOk
            } else if !reg.dev_folder_of(id).is_some_and(|f| same_path(&f, folder)) {
                AppState::NotKept
            } else {
                // The run state is read from the facts on every frame; this is its placeholder.
                AppState::Off
            }
        };
        if state.kept() {
            kept.insert(id.clone(), reg.hub.enabled(id));
        }
        out.push(DevApp {
            id: id.clone(),
            name: name(view.as_ref()),
            state,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    out
}

/// Gives each kept app its run state from the facts as they are now.
fn restate(v: &mut DevView, kept: &BTreeMap<String, bool>, facts: Option<&Facts>) {
    for row in &mut v.folders {
        for app in &mut row.apps {
            if matches!(app.state, AppState::Ignored) {
                continue;
            }
            if let Some(&enabled) = kept.get(&app.id) {
                let f = facts.and_then(|f| f(&format!("module.{}.state", app.id)));
                app.state = run_state(enabled, f.as_ref());
                // Never Off while its Off isn't saved (#1553), in the row's and the tab's words.
                let unsaved = facts
                    .and_then(|f| f(&format!("module.{}.off", app.id)))
                    .is_some_and(|v| v.is_string());
                if unsaved && app.state == AppState::Off {
                    app.state = AppState::OffUnsaved;
                }
            }
        }
    }
}

fn onoff(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

fn folder_problem(p: FolderProblem) -> Problem {
    match p {
        FolderProblem::Drive => Problem::Drive,
        FolderProblem::Profile => Problem::Profile,
        FolderProblem::DropZone => Problem::DropZone,
        FolderProblem::System => Problem::System,
        FolderProblem::WhoUnknown => Problem::WhoUnknown,
        FolderProblem::FolderOpen => Problem::FolderOpen,
        FolderProblem::ParentOpen => Problem::ParentOpen,
    }
}

fn not_local(k: NotLocalKind) -> Problem {
    match k {
        NotLocalKind::PlugIn => Problem::PlugIn,
        NotLocalKind::VirtualOrUnknown => Problem::VirtualDrive,
        NotLocalKind::Network => Problem::NetworkDrive,
    }
}

fn row_problem(p: RowProblem) -> Problem {
    match p {
        RowProblem::Missing => Problem::Missing,
        RowProblem::NotLocal(k) => not_local(k),
        RowProblem::Cloud => Problem::Cloud,
        RowProblem::CloudUnknown => Problem::CloudUnknown,
        RowProblem::Folder(f) => folder_problem(f),
    }
}

impl DevControl for RegistryDev {
    fn view(&mut self) -> DevView {
        self.take_answer();
        // Read afresh when there is nothing cached (start, after a click) or the page was
        // closed and opened again; the frames of one visit reuse the read.
        let mut v = match &self.shown {
            Some((v, at)) if at.elapsed() <= REOPENED => v.clone(),
            _ => {
                // Opened again: an old note belongs to an earlier visit.
                if self
                    .note
                    .as_ref()
                    .is_some_and(|(_, at)| at.elapsed() > NOTE_LIFE)
                {
                    self.note = None;
                }
                let (v, kept) = self.read();
                self.kept = kept;
                v
            }
        };
        self.shown = Some((v.clone(), Instant::now()));
        // The run state is read from the facts on every frame, so a change shows without a
        // fresh registry read and without a timer.
        restate(&mut v, &self.kept, self.facts.as_ref());
        let said = |at_switch: bool| {
            let n = self.note.as_ref().filter(|(n, _)| n.at_switch == at_switch);
            n.map(|(n, _)| n.note.clone())
        };
        v.note = said(false);
        v.switch_note = said(true);
        v.saving = self.waiting.as_ref().map(|w| w.saving.clone());
        v
    }

    fn on_answer(&mut self, wake: Waker) {
        self.wake = wake;
    }

    fn click(&mut self, c: DevClick) {
        self.take_answer();
        match c {
            // One save at a time: the page has these controls off while one is on its way.
            DevClick::Folders(_) | DevClick::Add | DevClick::Remove(_) | DevClick::Restart(_)
                if self.waiting.is_some() => {}
            DevClick::Folders(on) => self.save(Save::Folders(on)),
            DevClick::Add => self.add(),
            DevClick::Remove(p) => self.save(Save::Remove(p)),
            DevClick::Restart(on) => self.save(Save::Restart(on)),
            DevClick::Review(id) => self.ask(&id, AppAction::Review),
            DevClick::SetUp(id) => self.ask(&id, AppAction::SetUp),
        }
        // The next frame reads the list again.
        self.shown = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hideout_registry::dev_folder::DevProbes;
    use std::cell::RefCell;
    use std::path::Path;
    use std::rc::Rc;

    fn temp(name: &str) -> PathBuf {
        // Under the build's target folder, not %TEMP%: a dev folder must not be writable by
        // other accounts, and a PC's temp folder often is.
        let dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join("hideout-dev-settings-tests")
            .join(format!("{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn picking(p: Rc<RefCell<Option<PathBuf>>>) -> Pick {
        Box::new(move || p.borrow().clone())
    }

    /// A control over a fresh hub folder. `mode` off: dev folders also off in its hideout.toml
    /// (`[dev] on = false`), as they are on by default (slice 8b).
    fn ctl(name: &str, mode: bool) -> (RegistryDev, Rc<RefCell<Option<PathBuf>>>, PathBuf) {
        let home = temp(&format!("{name}-home"));
        if !mode {
            std::fs::write(home.join("hideout.toml"), "[dev]\non = false\n").unwrap();
        }
        let next = Rc::new(RefCell::new(None));
        let c = RegistryDev::new(home.clone(), picking(next.clone())).with_mode(mode);
        (c, next, home)
    }

    /// One message for each repaint the control asks for.
    fn wakes(c: &mut RegistryDev) -> Receiver<()> {
        let (woke, wakes) = mpsc::channel();
        let woke = std::sync::Mutex::new(woke);
        c.on_answer(Arc::new(move || {
            let _ = woke.lock().unwrap().send(());
        }));
        wakes
    }

    fn listed(home: &Path) -> Vec<String> {
        Registry::open(home, true).unwrap().dev_folders()
    }

    #[test]
    fn dev_mode_off_shows_only_the_off_line_and_adds_nothing() {
        let (mut c, next, home) = ctl("off", false);
        let v = c.view();
        assert!(!v.on && v.folders.is_empty());
        let dir = temp("off-dir");
        *next.borrow_mut() = Some(dir);
        c.click(DevClick::Add);
        let v = c.view();
        assert!(!v.on);
        assert_eq!(v.note.unwrap().text, words::ADD_MODE_OFF);
        assert!(listed(&home).is_empty());
    }

    // ---- F10: the Use dev folders switch --------------------------------------------------------

    fn saved_on(home: &Path) -> bool {
        Registry::open(home, false).unwrap().hub.dev_on()
    }

    /// The user's click writes `[dev] on` in hideout.toml; the page follows it both ways.
    #[test]
    fn the_switch_saves_the_users_click_and_says_so() {
        let (mut c, next, home) = ctl("use", false);
        let v = c.view();
        assert!(!v.on && !v.from_env && v.switch_note.is_none());
        c.click(DevClick::Folders(true));
        let v = c.view();
        assert!(v.on && !v.from_env);
        let note = v.switch_note.unwrap();
        assert_eq!((note.text.as_str(), note.error), (words::TURNED_ON, false));
        assert!(v.note.is_none() && v.folders.is_empty());
        assert!(saved_on(&home));
        // On: a folder can be added.
        *next.borrow_mut() = Some(temp("use-dir"));
        c.click(DevClick::Add);
        let v = c.view();
        assert_eq!(v.note.unwrap().text, words::ADDED);
        assert!(v.switch_note.is_none(), "one line at a time");
        c.click(DevClick::Folders(false));
        let v = c.view();
        assert!(!v.on);
        assert_eq!(v.switch_note.unwrap().text, words::TURNED_OFF);
        assert_eq!(v.folders.len(), 1, "the list is kept");
        assert!(v.folders[0].apps.is_empty());
        assert!(!saved_on(&home));
    }

    /// Looking at the page never turns the switch on, and neither does any other click.
    #[test]
    fn nothing_but_the_switch_turns_dev_folders_on() {
        let (mut c, next, home) = ctl("use-only", false);
        *next.borrow_mut() = Some(temp("use-only-dir"));
        for click in [
            DevClick::Add,
            DevClick::Remove("x".into()),
            DevClick::Restart(false),
            DevClick::Restart(true),
            DevClick::Review("x".into()),
            DevClick::SetUp("x".into()),
        ] {
            c.view();
            c.click(click);
        }
        assert!(!c.view().on);
        assert!(!saved_on(&home));
    }

    /// Started with the path on (a build with lab switches): shown on, can't be changed.
    #[test]
    fn a_switch_on_from_the_start_up_setting_saves_nothing() {
        let (mut c, _next, home) = ctl("use-env", true);
        let v = c.view();
        assert!(v.on && v.from_env);
        for on in [false, true] {
            c.click(DevClick::Folders(on));
            let v = c.view();
            assert!(v.on && v.from_env && v.switch_note.is_none());
        }
        let text = std::fs::read_to_string(home.join("hideout.toml")).unwrap_or_default();
        assert!(!text.contains("on ="), "{text}");
    }

    /// A save that fails says so at the switch, which stays as saved.
    #[test]
    fn a_switch_that_cannot_be_saved_says_so_and_stays_off() {
        let (mut c, _next, home) = ctl("use-fail", false);
        let file = home.join("hideout.toml");
        std::fs::write(
            &file, "dev = 5
",
        )
        .unwrap();
        c.click(DevClick::Folders(true));
        let v = c.view();
        assert!(!v.on);
        let note = v.switch_note.unwrap();
        assert_eq!((note.text.as_str(), note.error), (words::FAILED, true));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "dev = 5
"
        );
    }

    /// #1553: the switch, refused for a held settings file, reads "Saving..." meanwhile, stays
    /// as saved and says so; the same click again saves.
    #[cfg(windows)]
    #[test]
    fn a_busy_use_switch_says_so_and_stays_as_saved() {
        let (mut c, _next, home) = ctl("use-busy", false);
        let held = Holder::new(&home);
        let queued = Queued::watch(&home);
        let wakes = wakes(&mut c);
        c.click(DevClick::Folders(true));
        queued.writer_waits();
        let v = c.view();
        assert_eq!((v.saving, v.switch_note), (Some(Saving::Folders), None));
        assert!(!v.on, "the switch is where it was saved");
        // A second save is not taken while one is on its way.
        c.click(DevClick::Restart(false));
        assert_eq!(c.view().saving, Some(Saving::Folders));
        refused_after_the_wait(&queued, &wakes);
        let v = c.view();
        assert_eq!(v.saving, None);
        assert!(!v.on && v.note.is_none());
        let note = v.switch_note.unwrap();
        assert_eq!((note.text.as_str(), note.error), (words::USE_BUSY, true));
        assert!(!saved_on(&home));
        held.release();
        c.click(DevClick::Folders(true));
        assert!(c.view().on);
        assert!(saved_on(&home));
    }

    #[test]
    fn add_and_remove_go_through_the_registry() {
        let (mut c, next, home) = ctl("addrm", true);
        assert!(c.view().folders.is_empty());
        let dir = temp("addrm-dir");
        *next.borrow_mut() = Some(dir.clone());
        c.click(DevClick::Add);
        let v = c.view();
        assert_eq!(v.note.as_ref().unwrap().text, words::ADDED);
        assert!(!v.note.as_ref().unwrap().error);
        assert_eq!(v.folders.len(), 1);
        assert_eq!(v.folders[0].problem, None);
        assert_eq!(listed(&home), vec![v.folders[0].path.clone()]);
        // Again: already there, still one.
        c.click(DevClick::Add);
        assert_eq!(c.view().note.unwrap().text, words::ALREADY);
        assert_eq!(listed(&home).len(), 1);
        // Remove.
        let path = c.view().folders[0].path.clone();
        c.click(DevClick::Remove(path));
        let v = c.view();
        assert_eq!(v.note.unwrap().text, words::REMOVED);
        assert!(v.folders.is_empty() && listed(&home).is_empty());
    }

    #[test]
    fn a_cancelled_picker_changes_and_says_nothing() {
        let (mut c, _next, home) = ctl("cancel", true);
        c.click(DevClick::Add);
        let v = c.view();
        assert!(v.note.is_none() && v.folders.is_empty());
        assert!(listed(&home).is_empty());
    }

    /// The picker is a path in, never a way round the checks: a drive root, a missing folder
    /// and the profile folder are each refused with their own line and nothing is written.
    #[test]
    fn the_picker_cannot_bypass_the_folder_checks() {
        let (mut c, next, home) = ctl("refuse", true);
        let mut cases: Vec<(PathBuf, Problem)> = vec![
            (temp("refuse-gone").join("nope"), Problem::Missing),
            (PathBuf::from(r"C:\"), Problem::Drive),
        ];
        if let Some(p) = std::env::var_os("USERPROFILE") {
            cases.push((PathBuf::from(p), Problem::Profile));
        }
        if let Some(p) = std::env::var_os("SystemRoot") {
            cases.push((PathBuf::from(p), Problem::System));
        }
        for (path, want) in cases {
            *next.borrow_mut() = Some(path.clone());
            c.click(DevClick::Add);
            let v = c.view();
            let note = v.note.expect("a refusal says why");
            assert!(note.error, "{path:?}");
            assert_eq!(note.text, want.line(), "{path:?}");
            assert!(listed(&home).is_empty(), "{path:?} was written");
        }
    }

    #[test]
    fn a_listed_folder_that_stops_qualifying_shows_its_problem() {
        let (mut c, next, home) = ctl("gone", true);
        let dir = temp("gone-dir");
        *next.borrow_mut() = Some(dir.clone());
        c.click(DevClick::Add);
        std::fs::remove_dir_all(&dir).unwrap();
        let v = c.view();
        assert_eq!(v.folders.len(), 1);
        assert_eq!(v.folders[0].problem, Some(Problem::Missing));
        let _ = home;
    }

    #[test]
    fn the_restart_switch_is_on_by_default_and_saved() {
        let (mut c, _next, home) = ctl("switch", true);
        assert!(c.view().restart);
        c.click(DevClick::Restart(false));
        assert!(!c.view().restart);
        assert!(!Registry::open(&home, true).unwrap().restart_after_rebuild());
        c.click(DevClick::Restart(true));
        assert!(c.view().restart);
    }

    /// The settings file held by another writer, on its own thread, until [`Holder::release`].
    #[cfg(windows)]
    struct Holder(mpsc::Sender<()>, std::thread::JoinHandle<()>);

    #[cfg(windows)]
    impl Holder {
        fn new(home: &Path) -> Holder {
            let (held, is_held) = mpsc::channel();
            let (release, released) = mpsc::channel::<()>();
            let file = home.join("hideout.toml");
            let t = std::thread::spawn(move || {
                hideout_acl::hold_hub_file(&file, HUB_FILE_WAIT, |_| {
                    held.send(()).unwrap();
                    let _ = released.recv();
                    Ok::<_, std::io::Error>((None, ()))
                })
                .unwrap();
            });
            is_held.recv().unwrap();
            Holder(release, t)
        }

        fn release(self) {
            self.0.send(()).unwrap();
            self.1.join().unwrap();
        }
    }

    /// Only ends a test that would otherwise hang; no passing test comes near it.
    #[cfg(windows)]
    const STUCK: Duration = Duration::from_secs(60);

    /// The waits for `home`'s settings file: who the system queued behind the holder. The
    /// writer thread is held at that point, its wait not yet timed, until [`Queued::go`].
    #[cfg(windows)]
    struct Queued {
        who: Receiver<Option<String>>,
        go: mpsc::Sender<()>,
    }

    #[cfg(windows)]
    impl Queued {
        fn watch(home: &Path) -> Queued {
            let (queued, who) = mpsc::channel();
            let (go, gone) = mpsc::channel::<()>();
            let (queued, gone) = (std::sync::Mutex::new(queued), std::sync::Mutex::new(gone));
            let file = home.join("hideout.toml");
            hideout_acl::hub_file_probes::on_queued(&file, move || {
                let name = std::thread::current().name().map(String::from);
                let writer = name.as_deref() == Some(WRITER);
                let _ = queued.lock().map(|q| q.send(name));
                // A wait on any other thread is recorded and let through, to fail the test.
                if writer {
                    let _ = gone.lock().map(|g| g.recv_timeout(STUCK));
                }
            });
            Queued { who, go }
        }

        /// Blocks until a save waits for the held file: on the writer thread, never the page's.
        fn writer_waits(&self) {
            let who = self.who.recv_timeout(STUCK).expect("no save waited");
            assert_eq!(who.as_deref(), Some(WRITER), "the click waited");
        }

        fn go(&self) {
            self.go.send(()).unwrap();
        }
    }

    /// Lets the waiting save run out its wait with the file still held, and returns once it has
    /// answered: it took the whole wait.
    #[cfg(windows)]
    fn refused_after_the_wait(queued: &Queued, wakes: &Receiver<()>) {
        let from = Instant::now();
        queued.go();
        wakes.recv_timeout(STUCK).expect("no answer");
        // Less one tick of the system clock, which a timed wait may end early by.
        let least = HUB_FILE_WAIT - Duration::from_millis(100);
        assert!(from.elapsed() >= least, "{:?}", from.elapsed());
    }

    /// #1553: Add and the restart switch, refused for a held settings file, say so and change
    /// nothing; the same click again saves.
    #[cfg(windows)]
    #[test]
    fn a_busy_add_or_switch_says_so_and_changes_nothing() {
        let (mut c, next, home) = ctl("addbusy", true);
        *next.borrow_mut() = Some(temp("addbusy-dir"));
        let held = Holder::new(&home);
        let queued = Queued::watch(&home);
        let wakes = wakes(&mut c);
        c.click(DevClick::Add);
        queued.writer_waits();
        let v = c.view();
        assert_eq!((v.saving, v.note), (Some(Saving::Add), None));
        assert!(v.folders.is_empty());
        // A second save is not taken while one is on its way.
        c.click(DevClick::Restart(false));
        assert_eq!(c.view().saving, Some(Saving::Add));
        refused_after_the_wait(&queued, &wakes);
        let v = c.view();
        assert_eq!(v.saving, None);
        let note = v.note.unwrap();
        assert_eq!((note.text.as_str(), note.error), (words::ADD_BUSY, true));
        c.click(DevClick::Restart(false));
        queued.writer_waits();
        let v = c.view();
        assert_eq!((v.saving, v.note), (Some(Saving::Restart), None));
        assert!(v.restart, "the switch is where it was saved");
        refused_after_the_wait(&queued, &wakes);
        let v = c.view();
        assert_eq!(v.saving, None);
        assert!(wakes.try_recv().is_err(), "one repaint for each answer");
        let note = v.note.unwrap();
        assert_eq!(
            (note.text.as_str(), note.error),
            (words::RESTART_BUSY, true)
        );
        assert!(v.restart, "the switch is where it was saved");
        assert!(v.folders.is_empty());
        assert!(listed(&home).is_empty());
        held.release();
        c.click(DevClick::Add);
        c.click(DevClick::Restart(false));
        assert!(!c.view().restart);
        assert_eq!(listed(&home).len(), 1);
    }

    /// #1553: a Remove while the settings file is held says Hideout was busy, and the folder
    /// stays on the list, to be removed again.
    #[cfg(windows)]
    #[test]
    fn a_busy_remove_says_so_and_keeps_the_folder() {
        let (mut c, next, home) = ctl("rmbusy", true);
        *next.borrow_mut() = Some(temp("rmbusy-dir"));
        c.click(DevClick::Add);
        let path = c.view().folders[0].path.clone();
        let held = Holder::new(&home);
        let queued = Queued::watch(&home);
        let wakes = wakes(&mut c);
        c.click(DevClick::Remove(path.clone()));
        queued.writer_waits();
        assert_eq!(c.view().saving, Some(Saving::Remove(path.clone())));
        refused_after_the_wait(&queued, &wakes);
        held.release();
        let v = c.view();
        assert_eq!(v.saving, None);
        let note = v.note.unwrap();
        assert_eq!(note.text, words::REMOVE_BUSY);
        assert!(note.error);
        assert_eq!(v.folders.len(), 1);
        assert_eq!(listed(&home), vec![path.clone()]);
        c.click(DevClick::Remove(path));
        assert_eq!(c.view().note.unwrap().text, words::REMOVED);
        assert!(listed(&home).is_empty());
    }

    /// #1553: a file let go while the writer thread waits is saved, and says so only then.
    #[cfg(windows)]
    #[test]
    fn a_save_that_waited_is_said_saved_only_once_it_is() {
        let (mut c, next, home) = ctl("waited", true);
        *next.borrow_mut() = Some(temp("waited-dir"));
        let held = Holder::new(&home);
        let queued = Queued::watch(&home);
        let wakes = wakes(&mut c);
        c.click(DevClick::Add);
        queued.writer_waits();
        let v = c.view();
        assert_eq!((v.saving, v.note), (Some(Saving::Add), None));
        assert!(listed(&home).is_empty());
        assert!(wakes.try_recv().is_err());
        held.release();
        queued.go();
        wakes.recv_timeout(STUCK).expect("no answer");
        let v = c.view();
        assert_eq!(v.saving, None);
        assert!(!v.note.unwrap().error);
        assert_eq!(v.folders.len(), 1);
        assert_eq!(listed(&home).len(), 1);
    }

    /// Panics when the writer thread asks about a folder; elsewhere every folder is local.
    #[cfg(windows)]
    struct PanicsOnWriter;

    #[cfg(windows)]
    impl hideout_registry::sync_root::SyncProbe for PanicsOnWriter {
        fn check(&self, _: &str) -> hideout_registry::sync_root::SyncAnswer {
            assert_ne!(std::thread::current().name(), Some(WRITER), "made to fail");
            hideout_registry::sync_root::SyncAnswer::Local
        }
    }

    /// #1553: a writer thread that dies still asks for the frame that ends "Saving...", which
    /// says the save did not finish.
    #[cfg(windows)]
    #[test]
    fn a_writer_that_dies_ends_saving_as_not_finished() {
        let (c, next, home) = ctl("died", true);
        let mut c = c.with_probes(DevProbes {
            sync: Arc::new(PanicsOnWriter),
            ..DevProbes::default()
        });
        *next.borrow_mut() = Some(temp("died-dir"));
        let held = Holder::new(&home);
        let wakes = wakes(&mut c);
        c.click(DevClick::Add);
        wakes.recv_timeout(STUCK).expect("no repaint");
        let v = c.view();
        assert_eq!(v.saving, None);
        let note = v.note.unwrap();
        assert_eq!((note.text.as_str(), note.error), (words::UNFINISHED, true));
        held.release();
        assert!(listed(&home).is_empty());
    }

    #[test]
    fn remove_only_takes_a_listed_folder() {
        let (mut c, next, home) = ctl("rmstray", true);
        // An earlier note must not be left standing as if this had worked either.
        *next.borrow_mut() = Some(temp("rmstray-dir"));
        c.click(DevClick::Add);
        let kept = listed(&home);
        c.click(DevClick::Remove(r"C:\not\listed".into()));
        assert_eq!(listed(&home), kept);
        assert!(c.view().note.is_none(), "a no-op must not say Removed.");
    }

    #[test]
    fn a_note_does_not_outlive_the_visit() {
        let (mut c, next, _home) = ctl("oldnote", true);
        *next.borrow_mut() = Some(temp("oldnote-dir"));
        c.click(DevClick::Add);
        assert!(c.view().note.is_some());
        // Same visit, frames close together: still there even when the note is old.
        c.note.as_mut().unwrap().1 = Instant::now() - NOTE_LIFE * 2;
        assert!(c.view().note.is_some());
        // The page is opened again (last frame long ago): the old note is gone.
        c.shown.as_mut().unwrap().1 = Instant::now() - REOPENED * 5;
        assert!(c.view().note.is_none());
        // A fresh click sets a fresh note.
        c.click(DevClick::Add);
        assert!(c.view().note.is_some());
    }

    #[test]
    fn a_missing_or_unknown_state_is_never_running() {
        use serde_json::json;
        assert_eq!(run_state(true, Some(&json!("running"))), AppState::Running);
        assert_eq!(run_state(true, None), AppState::Off);
        assert_eq!(run_state(true, Some(&json!("whatever"))), AppState::Off);
        assert_eq!(run_state(true, Some(&json!(7))), AppState::Off);
        assert_eq!(run_state(false, Some(&json!("running"))), AppState::Off);
        for s in ["starting", "restarting", "update-busy"] {
            assert_eq!(run_state(true, Some(&json!(s))), AppState::Restarting);
        }
        for s in [
            "crash-stopped",
            "crash-looped",
            "install-failed",
            "quarantined",
            "revoked",
        ] {
            assert_eq!(run_state(true, Some(&json!(s))), AppState::Stopped);
        }
        for s in ["waiting", "update-waiting", "off"] {
            assert_eq!(run_state(true, Some(&json!(s))), AppState::Off);
        }
    }

    fn app(id: &str, state: AppState) -> DevApp {
        DevApp {
            id: id.into(),
            name: id.to_uppercase(),
            state,
        }
    }

    #[test]
    fn the_run_state_follows_the_facts_every_frame() {
        use serde_json::json;
        let fact = Rc::new(RefCell::new(None::<serde_json::Value>));
        let f2 = fact.clone();
        let unsaved = Rc::new(RefCell::new(None::<serde_json::Value>));
        let u2 = unsaved.clone();
        let (mut c, _n, _h) = ctl("restate", true);
        c = c.with_facts(Box::new(move |k| match k {
            "module.vulpes.state" => f2.borrow().clone(),
            "module.vulpes.off" => u2.borrow().clone(),
            _ => None,
        }));
        c.kept.insert("vulpes".into(), true);
        c.kept.insert("idle".into(), false);
        let v = DevView {
            on: true,
            folders: vec![DevRow {
                path: "C:\\d".into(),
                apps: vec![app("vulpes", AppState::Off), app("idle", AppState::Off)],
                problem: None,
                also_inside: None,
            }],
            ..DevView::default()
        };
        c.shown = Some((v, Instant::now()));
        let state = |c: &mut RegistryDev| c.view().folders[0].apps[0].state;
        assert_eq!(state(&mut c), AppState::Off);
        *fact.borrow_mut() = Some(json!("running"));
        assert_eq!(state(&mut c), AppState::Running);
        *fact.borrow_mut() = Some(json!("restarting"));
        assert_eq!(state(&mut c), AppState::Restarting);
        *fact.borrow_mut() = None;
        assert_eq!(state(&mut c), AppState::Off, "no fact is never running");
        // #1553: an Off that isn't saved is never drawn as Off.
        *unsaved.borrow_mut() = Some(json!("busy"));
        assert_eq!(state(&mut c), AppState::OffUnsaved);
        *unsaved.borrow_mut() = None;
        assert_eq!(state(&mut c), AppState::Off);
        // The app that is turned off stays off whatever the fact says.
        *fact.borrow_mut() = Some(json!("running"));
        assert_eq!(c.view().folders[0].apps[1].state, AppState::Off);
    }

    #[test]
    fn review_and_set_up_open_only_what_the_page_shows_that_way() {
        let asked = Rc::new(RefCell::new(Vec::<(String, bool)>::new()));
        let a2 = asked.clone();
        let (mut c, _n, _h) = ctl("ask", true);
        c = c.with_open(Box::new(move |id, up| {
            a2.borrow_mut().push((id.into(), up))
        }));
        let view = || DevView {
            on: true,
            folders: vec![DevRow {
                path: "C:\\d".into(),
                apps: vec![
                    app("ok", AppState::NeedsOk),
                    app("new", AppState::NotAllowed),
                    app("run", AppState::Running),
                ],
                problem: None,
                also_inside: None,
            }],
            ..DevView::default()
        };
        // Cached and shown as such: acts.
        c.shown = Some((view(), Instant::now()));
        c.click(DevClick::Review("ok".into()));
        c.shown = Some((view(), Instant::now()));
        c.click(DevClick::SetUp("new".into()));
        assert_eq!(
            *asked.borrow(),
            vec![("ok".to_string(), false), ("new".to_string(), true)]
        );
        // Wrong link for the app, an app that is running, an unknown id: nothing opens.
        for click in [
            DevClick::SetUp("ok".into()),
            DevClick::Review("new".into()),
            DevClick::Review("run".into()),
            DevClick::Review("nope".into()),
        ] {
            c.shown = Some((view(), Instant::now()));
            c.click(click);
        }
        // Nothing was shown yet: nothing opens.
        c.click(DevClick::Review("ok".into()));
        assert_eq!(asked.borrow().len(), 2);
    }

    /// `HIDEOUT_DEV_UNSIGNED` alone (sideload on, dev folders off) never turns the switch on:
    /// not on an empty list, and not with folders still listed either (§12.6).
    #[test]
    fn unsigned_sideload_alone_leaves_dev_folders_off() {
        let (mut c, next, home) = ctl("unsigned-only", true);
        let dir = temp("unsigned-only-dir");
        *next.borrow_mut() = Some(dir);
        c.click(DevClick::Add);
        assert_eq!(listed(&home).len(), 1);
        // Off in the file too: on is the default (slice 8b).
        let mut reg = Registry::open(&home, true).unwrap();
        reg.set_dev_on(false).unwrap();
        c.lists.mode = Some(DevFlags {
            unsigned: true,
            folders: false,
        });
        let v = c.view();
        assert!(!v.on, "unsigned sideload does not turn dev folders on");
        // The listed folder reads as the inert view: paths only, nothing to act on.
        assert_eq!(v.folders.len(), 1);
        assert!(v.folders[0].apps.is_empty() && v.folders[0].problem.is_none());
        // With nothing listed it is the empty default: the switch, off.
        let (mut c2, _n, _h) = ctl("unsigned-only-empty", false);
        c2.lists.mode = Some(DevFlags {
            unsigned: true,
            folders: false,
        });
        assert_eq!(c2.view(), DevView::default());
    }

    // ---- DF3 / DF4: the words follow the registry's refusals ------------------------------------

    use hideout_registry::drive::{BusType, DriveProbe};
    use hideout_registry::sync_root::{SyncAnswer, SyncProbe};
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::Arc;

    struct Drive {
        bus: Option<BusType>,
        remote: bool,
    }
    impl DriveProbe for Drive {
        fn is_fixed(&self, _: &str) -> bool {
            !self.remote
        }
        fn bus_type(&self, _: &str) -> Option<BusType> {
            self.bus
        }
        fn is_remote(&self, _: &str) -> bool {
            self.remote
        }
    }

    /// 0 local, 1 synced, 2 unknown: changeable while the control is open.
    struct Cloud(Arc<AtomicU8>);
    impl SyncProbe for Cloud {
        fn check(&self, _: &str) -> SyncAnswer {
            match self.0.load(Ordering::SeqCst) {
                0 => SyncAnswer::Local,
                1 => SyncAnswer::Synced,
                _ => SyncAnswer::Unknown,
            }
        }
    }

    fn probes(bus: Option<BusType>, remote: bool, cloud: &Arc<AtomicU8>) -> DevProbes {
        DevProbes {
            drives: Arc::new(Drive { bus, remote }),
            sync: Arc::new(Cloud(cloud.clone())),
        }
    }

    #[test]
    fn each_drive_kind_and_the_cloud_say_their_own_line_and_write_nothing() {
        let cases = [
            (Some(BusType::Usb), false, 0, Problem::PlugIn),
            (Some(BusType::Virtual), false, 0, Problem::VirtualDrive),
            (None, false, 0, Problem::VirtualDrive),
            (None, true, 0, Problem::NetworkDrive),
            (Some(BusType::Nvme), false, 1, Problem::Cloud),
            (Some(BusType::Nvme), false, 2, Problem::CloudUnknown),
        ];
        for (i, (bus, remote, cloud, want)) in cases.into_iter().enumerate() {
            let (c, next, home) = ctl(&format!("df-{i}"), true);
            let cl = Arc::new(AtomicU8::new(cloud));
            let mut c = c.with_probes(probes(bus, remote, &cl));
            *next.borrow_mut() = Some(temp(&format!("df-{i}-dir")));
            c.click(DevClick::Add);
            let note = c.view().note.expect("a refusal says why");
            assert!(note.error, "case {i}");
            assert_eq!(note.text, want.line(), "case {i}");
            assert!(listed(&home).is_empty(), "case {i}");
        }
    }

    #[test]
    fn a_listed_folder_that_starts_syncing_or_moves_shows_its_row_line() {
        let (c, next, _home) = ctl("df-rows", true);
        let cl = Arc::new(AtomicU8::new(0));
        let mut c = c.with_probes(probes(Some(BusType::Nvme), false, &cl));
        *next.borrow_mut() = Some(temp("df-rows-dir"));
        c.click(DevClick::Add);
        assert_eq!(c.view().folders[0].problem, None);
        for (n, want) in [(1, Problem::Cloud), (2, Problem::CloudUnknown)] {
            cl.store(n, Ordering::SeqCst);
            c.shown = None;
            assert_eq!(c.view().folders[0].problem, Some(want));
        }
        cl.store(0, Ordering::SeqCst);
        c.lists.probes = Some(probes(Some(BusType::Usb), false, &cl));
        c.shown = None;
        assert_eq!(c.view().folders[0].problem, Some(Problem::PlugIn));
    }

    #[test]
    fn a_folder_inside_a_listed_one_is_plain_news_and_a_parent_gets_an_also_inside_line() {
        let (c, next, home) = ctl("df-nest", true);
        let cl = Arc::new(AtomicU8::new(0));
        let mut c = c.with_probes(probes(Some(BusType::Nvme), false, &cl));
        let parent = temp("df-nest-parent");
        let child = parent.join("child");
        std::fs::create_dir_all(&child).unwrap();
        *next.borrow_mut() = Some(parent.clone());
        c.click(DevClick::Add);
        let listed_parent = listed(&home)[0].clone();
        *next.borrow_mut() = Some(child.clone());
        c.click(DevClick::Add);
        let note = c.view().note.unwrap();
        assert!(!note.error, "nothing is wrong: it is already covered");
        assert_eq!(note.text, words::inside_line(&listed_parent));
        assert_eq!(listed(&home), vec![listed_parent.clone()]);
        // Other order, in a second home: the child row says where it is also held.
        let (c2, next2, home2) = ctl("df-nest2", true);
        let mut c2 = c2.with_probes(probes(Some(BusType::Nvme), false, &cl));
        *next2.borrow_mut() = Some(child);
        c2.click(DevClick::Add);
        *next2.borrow_mut() = Some(parent);
        c2.click(DevClick::Add);
        let v = c2.view();
        assert_eq!(v.folders.len(), 2);
        let parent_path = listed(&home2)
            .into_iter()
            .find(|p| {
                v.folders
                    .iter()
                    .any(|r| r.path == *p && r.also_inside.is_none())
            })
            .unwrap();
        let kid = v.folders.iter().find(|r| r.also_inside.is_some()).unwrap();
        assert_eq!(kid.also_inside.as_deref(), Some(parent_path.as_str()));
    }

    /// A pick whose name is not valid text can't be checked: its own line, nothing written.
    #[cfg(windows)]
    #[test]
    fn a_pick_that_is_not_valid_text_says_so_and_writes_nothing() {
        use std::os::windows::ffi::OsStringExt;
        let (mut c, next, home) = ctl("df-utf", true);
        *next.borrow_mut() = Some(PathBuf::from(std::ffi::OsString::from_wide(&[
            0x43, 0x3A, 0x5C, 0xD800,
        ])));
        c.click(DevClick::Add);
        let note = c.view().note.unwrap();
        assert!(note.error);
        assert_eq!(note.text, Problem::NameUnreadable.line());
        assert!(listed(&home).is_empty());
    }

    #[test]
    fn dev_mode_off_with_folders_listed_shows_only_their_paths() {
        let (mut c, _next, home) = ctl("offlisted", true);
        let dir = temp("offlisted-dir");
        let mut reg = Registry::open(&home, true).unwrap();
        reg.add_dev_folder(&dir.display().to_string()).unwrap();
        // Off in the file too: on is the default (slice 8b).
        reg.set_dev_on(false).unwrap();
        c.lists.mode = Some(DevFlags::both(false));
        let v = c.view();
        assert!(!v.on);
        assert_eq!(v.folders.len(), 1);
        assert!(v.folders[0].problem.is_none());
    }
}
