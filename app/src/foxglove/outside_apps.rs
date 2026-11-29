// SPDX-License-Identifier: MIT
//! What the user allowed to apps outside Foxglove that talk to its pipe (#1449): the record in
//! `foxglove.toml` `[outside_apps]`, the apps waiting for an answer, and the connections open
//! for each. [`super::outside_apps_ui`] draws it in Settings; [`super::api`] asks it once per
//! connection.
//!
//! What must hold:
//! - an app is known by its file: its path and that file's SHA-256, read through the process
//!   handle opened when the connection was accepted (`foxglove_plugin_host::peer_identity`).
//!   Nothing the app says about itself is part of it; its name is only shown. Without a file, a
//!   hash and a way to end the connection, it gets the free permissions alone;
//! - only the user, in Settings, adds to what is allowed ([`Apps::allow`]), and only what that
//!   app asked for and the row showed;
//! - a changed file is asked about again, and allowing it replaces the record of that path;
//! - an app that runs scripts, or whose file is inside the Windows folder, is allowed until
//!   Foxglove closes, and never written down: the hub's rule (`permission::one_run_rule`), so
//!   with the Windows folder unknown that is every app;
//! - a record that can't be read allows nothing, and nothing is saved over it (#741);
//! - forgetting an app ends its open connections;
//! - an app just said **Not now** to gets no new row until the page is opened anew, so it can't
//!   take the place straight back from another app that is asking;
//! - the one app that needs no row: Hideout, verified by its process, may ask this app to quit
//!   (`app.windows`, [`super::hand_over`]) and gets nothing else that way.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use foxglove_plugin_api::hideout::capability::{tool_ask_is_red, Capability, ToolClass};
use foxglove_plugin_api::hideout::module::{hidden_in_argument, QUOTE_MARKS};
use foxglove_plugin_api::permission::{one_run_rule, Grant, Permission};
use foxglove_plugin_host::{Closer, ToolId};
use serde::{Deserialize, Serialize};

use super::pipe_run::class;
use super::store::{self, Section};
use crate::ui_wake::UiWake;

/// The most app files remembered (and, apart from those, allowed until Foxglove closes).
pub const ALLOWED_MAX: usize = 64;
/// The most apps waiting for an answer at once.
pub const WAITING_MAX: usize = 5;
/// The most things one waiting app is shown asking for.
pub const ITEMS_MAX: usize = 32;
/// The settings file's section.
const SECTION: &str = "outside_apps";

/// The section as saved.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    app: Vec<Record>,
}

/// One allowed app file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Record {
    /// The program file's path.
    file: String,
    /// That file's SHA-256.
    fingerprint: String,
    /// The permissions allowed, as they are written.
    #[serde(default)]
    allowed: Vec<String>,
    /// The day it was last allowed, `YYYY-MM-DD`.
    #[serde(default)]
    date: String,
}

/// An app file waiting for the user's answer. Memory only.
#[derive(Clone, Debug, PartialEq)]
pub struct Waiting {
    /// The name the app gave itself, made safe to show. Nothing vouches for it.
    pub name: String,
    /// The program file's path, as read (show it through [`shown_text`]).
    pub file: String,
    fingerprint: String,
    /// What it asks for that isn't allowed, the risky ones first.
    pub items: Vec<Permission>,
    /// It runs whatever it is handed (see the module's notes), so an answer lasts until
    /// Foxglove closes.
    pub script: bool,
    /// Moves on with every change to what the row shows or would allow.
    pub version: u64,
}

/// An allowed app file.
#[derive(Clone, Debug, PartialEq)]
pub struct Allowed {
    pub file: String,
    pub items: Vec<Permission>,
    pub date: String,
    /// Allowed only until Foxglove closes.
    pub script: bool,
}

/// What Settings shows.
#[derive(Clone, Debug, Default)]
pub struct View {
    /// Oldest first.
    pub waiting: Vec<Waiting>,
    pub allowed: Vec<Allowed>,
    /// The saved record can't be read, so nothing in it is allowed.
    pub unreadable: bool,
}

/// How an [`Apps::allow`] went. Only [`Done::Allowed`] allows anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Done {
    Allowed,
    /// The row is gone or now asks for something else.
    Changed,
    /// No room for another app.
    Full,
    NotSaved,
}

/// Why something an app asked for was left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// It is in the waiting list; or the user just said **Not now** to its file, and it can be
    /// listed again once the page has been opened anew.
    Waiting,
    /// The app couldn't be confirmed (its file, or a way to end its connection).
    Unknown,
    /// The waiting list is full.
    Full,
}

/// What was asked for and left out, though the user could allow it.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    pub pending: Vec<Permission>,
    pub why: Why,
}

/// The answer for one connection.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    /// What it asked for that needs the user's yes and has it.
    pub allowed: Vec<Permission>,
    pub refusal: Option<Refusal>,
}

/// The program on the other end of a connection.
pub trait Peer {
    /// Its file's path and hash; reading them takes a moment.
    fn identity(&self) -> Option<ToolId>;
    /// How to end this connection.
    fn closer(&self) -> Option<Closer>;
    /// Whether it is Hideout itself, by its process.
    fn is_hub(&self) -> bool;
}

/// The peer of the pipe connection this thread serves.
pub struct ThisPeer;

impl Peer for ThisPeer {
    fn identity(&self) -> Option<ToolId> {
        foxglove_plugin_host::peer_identity()
    }

    fn closer(&self) -> Option<Closer> {
        foxglove_plugin_host::closer()
    }

    fn is_hub(&self) -> bool {
        super::hand_over::verdict_now() == super::hand_over::Verdict::Quit
    }
}

#[derive(Default)]
struct State {
    waiting: Vec<Waiting>,
    /// Files said **Not now** to since the page was last opened. Only a click adds one.
    put_off: Vec<String>,
    /// Allowed until Foxglove closes.
    session: Vec<Record>,
    /// Connections that asked for something needing a yes, by app file.
    open: Vec<(String, Closer)>,
    /// The saved record as last read; `None` until it is.
    kept: Option<Result<Vec<Record>, String>>,
    serial: u64,
}

/// The apps outside Foxglove.
pub struct Apps {
    section: Section,
    today: fn() -> String,
    /// This PC's Windows folder; `None` when the system names none.
    windows: Option<String>,
    state: Mutex<State>,
    /// Repaints Settings when a row appears or changes.
    wake: OnceLock<UiWake>,
}

/// The app's one list.
pub fn apps() -> &'static Arc<Apps> {
    static APPS: OnceLock<Arc<Apps>> = OnceLock::new();
    APPS.get_or_init(|| {
        Arc::new(Apps::new(
            store::section("core", SECTION),
            super::health_notice::today,
        ))
    })
}

/// Whether a permission gets the warning colour in a row.
pub fn is_red(p: &Permission) -> bool {
    tool_ask_is_red(&Capability::Kept(p.clone()), None)
}

/// A path or date made safe to draw: a character that can hide or reorder text shows as `�`.
pub fn shown_text(text: &str) -> String {
    text.chars()
        .map(|c| {
            if hidden_in_argument(c) {
                char::REPLACEMENT_CHARACTER
            } else {
                c
            }
        })
        .collect()
}

/// An app's own name made safe to show inside quotes.
fn shown_name(raw: &str) -> String {
    let unquoted: String = raw.chars().filter(|c| !QUOTE_MARKS.contains(c)).collect();
    super::api::clean_client_name(&unquoted)
}

fn same_file(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn red_first(items: &mut Vec<Permission>) {
    items.sort_by_key(|p| !is_red(p));
    items.truncate(ITEMS_MAX);
}

/// Puts `new` in place of every record of its file, keeping what was allowed to that very file
/// before. `false` (nothing changed) when it is another file and the list is full.
fn put(list: &mut Vec<Record>, mut new: Record) -> bool {
    if !list.iter().any(|r| same_file(&r.file, &new.file)) && list.len() >= ALLOWED_MAX {
        return false;
    }
    for old in list
        .iter()
        .filter(|r| same_file(&r.file, &new.file) && r.fingerprint == new.fingerprint)
    {
        for item in &old.allowed {
            if !new.allowed.contains(item) {
                new.allowed.push(item.clone());
            }
        }
    }
    list.retain(|r| !same_file(&r.file, &new.file));
    list.push(new);
    true
}

/// A record as a row: only what a yes can give is listed.
fn row(record: &Record, script: bool) -> Allowed {
    let mut items: Vec<Permission> = record
        .allowed
        .iter()
        .filter_map(|text| Permission::try_from(text.clone()).ok())
        .filter(|p| class(p) == ToolClass::Ask)
        .collect();
    items.sort_by_key(|p| !is_red(p));
    Allowed {
        file: record.file.clone(),
        items,
        date: record.date.clone(),
        script,
    }
}

/// This PC's Windows folder as the system names it, links resolved; `None` when it names none,
/// and every app is then allowed until Foxglove closes.
#[cfg(windows)]
fn system_windows_folder() -> Option<String> {
    use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
    let mut buf = [0u16; 512];
    // SAFETY: the call writes at most `buf.len()` UTF-16 units into `buf`.
    let n = unsafe { GetSystemWindowsDirectoryW(Some(&mut buf)) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    let named = String::from_utf16(&buf[..n]).ok()?;
    Some(match std::fs::canonicalize(&named) {
        Ok(real) => real.to_string_lossy().into_owned(),
        Err(_) => named,
    })
}

#[cfg(not(windows))]
fn system_windows_folder() -> Option<String> {
    None
}

impl Apps {
    fn new(section: Section, today: fn() -> String) -> Apps {
        Apps {
            section,
            today,
            windows: system_windows_folder(),
            state: Mutex::default(),
            wake: OnceLock::new(),
        }
    }

    /// A list of a test's own: its own section, a fixed date and Windows folder.
    #[cfg(test)]
    pub fn for_test(section: &'static str) -> Apps {
        let mut apps = Apps::new(store::test_section(section), || "2026-01-02".into());
        apps.windows = Some(r"C:\Windows".into());
        apps
    }

    /// Whether a yes to the app file `file` is written down: not when it is one run's only.
    fn lasting(&self, file: &str) -> bool {
        !file.is_empty() && one_run_rule(file, self.windows.as_deref()).is_none()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Has `ctx`'s window repaint when the list changes.
    pub fn watch(&self, ctx: &egui::Context) {
        let _ = self.wake.set(UiWake::from_ctx(ctx));
    }

    fn changed(&self) {
        if let Some(wake) = self.wake.get() {
            wake.request_repaint();
        }
    }

    /// Reads the saved record now.
    fn read(&self) -> Result<Vec<Record>, String> {
        let read = self.section.load::<Saved>().map(|saved| {
            let mut list = saved.unwrap_or_default().app;
            list.truncate(ALLOWED_MAX);
            list
        });
        self.lock().kept = Some(read.clone());
        read
    }

    /// The page is opened anew: reads the saved record again, and an app said **Not now** to
    /// can be listed again.
    pub fn opened(&self) {
        self.lock().put_off.clear();
        let _ = self.read();
    }

    /// The answer for a connection whose app calls itself `name` and asked for `asked`: which of
    /// the things needing a yes it gets, and what is left waiting. An app that asks only for
    /// free things is not looked at at all.
    pub fn answer(&self, name: &str, asked: &[Permission], peer: &dyn Peer) -> Answer {
        let mut wanted: Vec<Permission> = Vec::new();
        for p in asked {
            if class(p) == ToolClass::Ask && !wanted.contains(p) {
                wanted.push(p.clone());
            }
        }
        let mut answer = Answer::default();
        if wanted.contains(&Permission::AppWindows) && peer.is_hub() {
            answer.allowed.push(Permission::AppWindows);
            wanted.retain(|p| *p != Permission::AppWindows);
        }
        if wanted.is_empty() {
            return answer;
        }
        let Some((id, closer)) = peer.identity().zip(peer.closer()) else {
            answer.refusal = Some(Refusal {
                pending: wanted,
                why: Why::Unknown,
            });
            return answer;
        };
        // Noted before the record is read: whatever a Forget takes out after this, it also
        // ends this connection.
        {
            let mut state = self.lock();
            state.open.retain(|(_, c)| !c.ended());
            state.open.push((id.image_path.clone(), closer));
        }
        let records = if self.lasting(&id.image_path) {
            self.read().unwrap_or_default()
        } else {
            self.lock().session.clone()
        };
        let yes: Vec<&String> = records
            .iter()
            .filter(|r| same_file(&r.file, &id.image_path) && r.fingerprint == id.image_sha256)
            .flat_map(|r| &r.allowed)
            .collect();
        let (have, missing): (Vec<_>, Vec<_>) = wanted
            .into_iter()
            .partition(|p| yes.contains(&&String::from(p.clone())));
        answer.allowed.extend(have);
        if !missing.is_empty() {
            let why = self.queue(name, &id, &missing);
            answer.refusal = Some(Refusal {
                pending: missing,
                why,
            });
        }
        answer
    }

    /// Puts what is missing in the waiting list: one row per app file.
    fn queue(&self, name: &str, id: &ToolId, missing: &[Permission]) -> Why {
        let name = shown_name(name);
        let mut state = self.lock();
        if state.put_off.iter().any(|f| same_file(f, &id.image_path)) {
            return Why::Waiting;
        }
        let serial = state.serial + 1;
        let found = state
            .waiting
            .iter()
            .position(|w| same_file(&w.file, &id.image_path));
        // A changed file starts its row afresh.
        let mut items = match found.map(|i| &state.waiting[i]) {
            Some(w) if w.fingerprint == id.image_sha256 => w.items.clone(),
            _ => Vec::new(),
        };
        for p in missing {
            if !items.contains(p) {
                items.push(p.clone());
            }
        }
        red_first(&mut items);
        let new = Waiting {
            name,
            file: id.image_path.clone(),
            fingerprint: id.image_sha256.clone(),
            items,
            script: !self.lasting(&id.image_path),
            version: serial,
        };
        match found {
            Some(i) => {
                let old = &state.waiting[i];
                if old.name == new.name
                    && old.fingerprint == new.fingerprint
                    && old.items == new.items
                {
                    return Why::Waiting;
                }
                state.waiting[i] = new;
            }
            // No row is pushed out: a waiting app stays until the user answers it.
            None if state.waiting.len() >= WAITING_MAX => return Why::Full,
            None => state.waiting.push(new),
        }
        state.serial = serial;
        drop(state);
        self.changed();
        Why::Waiting
    }

    /// The user's yes to the row of `file` as it was shown (`version`).
    pub fn allow(&self, file: &str, version: u64) -> Done {
        let shown = |w: &Waiting| w.file == file && w.version == version;
        let Some(waiting) = self.lock().waiting.iter().find(|w| shown(w)).cloned() else {
            return Done::Changed;
        };
        let record = Record {
            file: waiting.file,
            fingerprint: waiting.fingerprint,
            allowed: waiting.items.into_iter().map(String::from).collect(),
            date: (self.today)(),
        };
        if waiting.script {
            if !put(&mut self.lock().session, record) {
                return Done::Full;
            }
        } else {
            let mut room = true;
            let saved = self
                .section
                .update::<Saved>(|saved| room = put(&mut saved.app, record));
            match saved {
                Err(e) => {
                    eprintln!("Foxglove: couldn't save what was allowed to an app: {e}");
                    return Done::NotSaved;
                }
                Ok(_) if !room => return Done::Full,
                Ok(saved) => self.lock().kept = Some(Ok(saved.app)),
            }
        }
        self.lock().waiting.retain(|w| !shown(w));
        self.changed();
        Done::Allowed
    }

    /// Takes `file`'s row out of the waiting list. It gets no new one before the page is opened
    /// anew ([`Apps::opened`]) and it asks again.
    pub fn not_now(&self, file: &str) {
        {
            let mut state = self.lock();
            state.waiting.retain(|w| w.file != file);
            state.put_off.push(file.to_owned());
        }
        self.changed();
    }

    /// Forgets what was allowed to `file` and ends its open connections. `false`, with nothing
    /// changed, when that can't be saved.
    pub fn forget(&self, file: &str) -> bool {
        // An app allowed only until Foxglove closes is in no file.
        if self.lasting(file) {
            let saved = self
                .section
                .update::<Saved>(|saved| saved.app.retain(|r| !same_file(&r.file, file)));
            match saved {
                Err(e) => {
                    eprintln!("Foxglove: couldn't forget what was allowed to an app: {e}");
                    return false;
                }
                Ok(saved) => self.lock().kept = Some(Ok(saved.app)),
            }
        }
        let ended: Vec<Closer> = {
            let mut state = self.lock();
            state.session.retain(|r| !same_file(&r.file, file));
            let (ended, open) = std::mem::take(&mut state.open)
                .into_iter()
                .partition(|(f, _)| same_file(f, file));
            state.open = open;
            let ended: Vec<(String, Closer)> = ended;
            ended.into_iter().map(|(_, c)| c).collect()
        };
        for closer in ended {
            closer.close();
        }
        self.changed();
        true
    }

    /// What Settings shows now.
    pub fn view(&self) -> View {
        let unread = self.lock().kept.is_none();
        if unread {
            let _ = self.read();
        }
        let state = self.lock();
        let kept = state.kept.as_ref();
        let saved = kept.and_then(|k| k.as_ref().ok()).into_iter().flatten();
        View {
            waiting: state.waiting.clone(),
            // A record of an app whose yes isn't written down allows nothing, so it isn't listed.
            allowed: saved
                .filter(|r| self.lasting(&r.file))
                .map(|r| row(r, false))
                .chain(state.session.iter().map(|r| row(r, true)))
                .collect(),
            unreadable: matches!(kept, Some(Err(_))),
        }
    }
}

/// Foxglove's words for a call refused to an app outside it, given the permission the call needs
/// and what was left out of that app's connection. `None`: the host's own words (nothing the
/// user could allow was asked for).
pub fn words(refusal: Option<&Refusal>, need: &Permission) -> Option<String> {
    if class(need) == ToolClass::Never {
        let does = need.describe();
        return Some(format!(
            "Foxglove doesn't let apps outside it {does}. Use Foxglove itself for that."
        ));
    }
    let refusal = refusal?;
    let pending = Grant(refusal.pending.clone());
    let covered = match need {
        Permission::FactsRead(pattern) => pending.can_subscribe(pattern),
        Permission::FactsWrite(key) => pending.can_write_fact(key),
        other => pending.has(other),
    };
    if !covered {
        return None;
    }
    // A read names what the row lists, which may be wider than the one pattern called for.
    let does = match need {
        Permission::FactsRead(pattern) => refusal
            .pending
            .iter()
            .find(|p| Grant(vec![(*p).clone()]).can_subscribe(pattern))
            .unwrap_or(need)
            .describe(),
        _ => need.describe(),
    };
    Some(match refusal.why {
        Why::Waiting => format!(
            "Foxglove didn't let this app {does}. To allow it, open Foxglove, Settings, Other \
             apps on this PC, then run the app again."
        ),
        Why::Unknown => format!(
            "Foxglove couldn't confirm this app, so it didn't let it {does}, even if you allowed \
             it before. There is nothing to allow."
        ),
        Why::Full => format!(
            "Foxglove didn't let this app {does}. Open Foxglove, Settings, Other apps on this \
             PC, answer the waiting apps, then run this one again."
        ),
    })
}

/// A stand-in peer for tests here and of the pipe's approver.
#[cfg(test)]
pub mod fake {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use foxglove_plugin_host::{Closer, ToolId};

    pub struct Fake {
        pub id: Option<ToolId>,
        pub hub: bool,
        pub closable: bool,
        /// How many times this peer's connections were ended.
        pub closed: Arc<AtomicUsize>,
        /// How many times its file was read.
        pub reads: AtomicUsize,
    }

    /// A program at `path` whose file hashes to `fingerprint`.
    pub fn app(path: &str, fingerprint: &str) -> Fake {
        Fake {
            id: Some(ToolId {
                image_path: path.into(),
                image_sha256: fingerprint.into(),
            }),
            hub: false,
            closable: true,
            closed: Arc::default(),
            reads: AtomicUsize::new(0),
        }
    }

    impl super::Peer for Fake {
        fn identity(&self) -> Option<ToolId> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            self.id.clone()
        }

        fn closer(&self) -> Option<Closer> {
            let closed = self.closed.clone();
            self.closable.then(|| {
                Closer::new(move || {
                    closed.fetch_add(1, Ordering::SeqCst);
                })
            })
        }

        fn is_hub(&self) -> bool {
            self.hub
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::fake::app;
    use super::*;

    const APP: &str = r"C:\Apps\Example\example.exe";

    fn perms(list: &[&str]) -> Vec<Permission> {
        list.iter()
            .map(|p| Permission::try_from(p.to_string()).expect(p))
            .collect()
    }

    /// The saved section of `apps`, as records.
    fn saved(apps: &Apps) -> Vec<Record> {
        apps.section
            .load::<Saved>()
            .unwrap()
            .unwrap_or_default()
            .app
    }

    /// Makes `apps`'s section one that can't be read.
    fn spoil(apps: &Apps) {
        #[derive(Serialize)]
        struct Broken {
            app: &'static str,
        }
        apps.section.save(&Broken { app: "not a list" }).unwrap();
    }

    /// The Windows folder a list made as the app makes it compares with.
    fn apps_windows_folder() -> Option<String> {
        Apps::new(store::test_section("outside_apps_t_real"), String::new).windows
    }

    fn record(file: &str, allowed: &[&str]) -> Record {
        Record {
            file: file.into(),
            fingerprint: "aa".into(),
            allowed: allowed.iter().map(|s| s.to_string()).collect(),
            date: "2026-01-01".into(),
        }
    }

    /// Asks as `peer` and says yes to the row that appears.
    fn ask_and_allow(apps: &Apps, peer: &fake::Fake, asked: &[Permission]) {
        apps.answer("Example", asked, peer);
        let file = &peer.id.as_ref().unwrap().image_path;
        let row = apps.view().waiting.into_iter().find(|w| &w.file == file);
        let row = row.expect("a row");
        assert_eq!(apps.allow(&row.file, row.version), Done::Allowed);
    }

    /// Free and never permissions ask nothing of the list: the app's file isn't even read.
    #[test]
    fn free_and_never_permissions_are_not_looked_up() {
        let apps = Apps::for_test("outside_apps_t_free");
        let peer = app(APP, "aa");
        let asked = perms(&[
            "devices.read",
            "facts.read:volume.*",
            "secrets",
            "key.events",
            "files",
            "net",
        ]);
        assert_eq!(apps.answer("Example", &asked, &peer), Answer::default());
        assert_eq!(peer.reads.load(Ordering::SeqCst), 0);
        assert!(apps.view().waiting.is_empty());
    }

    /// An app whose file can't be checked, or whose connection couldn't be ended, gets nothing
    /// that needs a yes and gets no row.
    #[test]
    fn an_app_that_cannot_be_told_is_never_queued() {
        let apps = Apps::for_test("outside_apps_t_unknown");
        let asked = perms(&["lighting.write"]);
        let mut nameless = app(APP, "aa");
        nameless.id = None;
        let mut open_ended = app(APP, "aa");
        open_ended.closable = false;
        for peer in [nameless, open_ended] {
            let answer = apps.answer("Example", &asked, &peer);
            assert!(answer.allowed.is_empty());
            let refusal = answer.refusal.unwrap();
            assert_eq!(refusal.why, Why::Unknown);
            assert_eq!(refusal.pending, asked);
            assert!(apps.view().waiting.is_empty());
        }
    }

    /// Ask, wait, allow, ask again: the yes is saved by file, hash and date, and holds for a
    /// list read afresh.
    #[test]
    fn a_yes_is_saved_by_the_file_and_holds() {
        let apps = Apps::for_test("outside_apps_t_round");
        let peer = app(APP, "aa");
        let asked = perms(&["lighting.write", "audio.inputs.mute", "devices.read"]);
        let first = apps.answer("Ex\u{201d}am\u{202e}ple\n", &asked, &peer);
        assert!(first.allowed.is_empty());
        assert_eq!(first.refusal.unwrap().why, Why::Waiting);
        let view = apps.view();
        assert!(view.allowed.is_empty() && !view.unreadable);
        let row = &view.waiting[0];
        assert_eq!(row.name, "Example");
        assert_eq!(row.file, APP);
        // The risky one first; the free one isn't asked about.
        assert_eq!(row.items, perms(&["audio.inputs.mute", "lighting.write"]));
        assert!(!row.script);
        assert!(saved(&apps).is_empty(), "nothing is saved before the yes");

        assert_eq!(apps.allow(&row.file, row.version), Done::Allowed);
        assert_eq!(
            saved(&apps),
            [Record {
                file: APP.into(),
                fingerprint: "aa".into(),
                allowed: vec!["audio.inputs.mute".into(), "lighting.write".into()],
                date: "2026-01-02".into(),
            }]
        );
        let view = apps.view();
        assert!(view.waiting.is_empty());
        assert_eq!(view.allowed.len(), 1);
        assert_eq!(view.allowed[0].date, "2026-01-02");

        // A second list over the same section (the next start), and the path in another case.
        let again = Apps::for_test("outside_apps_t_round");
        let upper = app(&APP.to_uppercase(), "aa");
        let answer = again.answer("anything", &asked, &upper);
        assert_eq!(
            answer.allowed,
            perms(&["lighting.write", "audio.inputs.mute"])
        );
        assert_eq!(answer.refusal, None);
        // Another program with the same name gets none of it.
        let other = app(r"C:\Apps\Other\example.exe", "aa");
        assert!(again.answer("Example", &asked, &other).allowed.is_empty());
    }

    /// A changed file asks again, and its yes replaces the old record of that path. Something
    /// new from the same file asks only for the new thing and adds to the record.
    #[test]
    fn a_changed_file_asks_again_and_replaces_the_record() {
        let apps = Apps::for_test("outside_apps_t_changed");
        let old = app(APP, "aa");
        ask_and_allow(&apps, &old, &perms(&["lighting.write"]));
        let more = apps.answer("Example", &perms(&["lighting.write", "art.write"]), &old);
        assert_eq!(more.allowed, perms(&["lighting.write"]));
        assert_eq!(more.refusal.unwrap().pending, perms(&["art.write"]));
        assert_eq!(apps.view().waiting[0].items, perms(&["art.write"]));
        ask_and_allow(&apps, &old, &perms(&["art.write"]));
        assert_eq!(saved(&apps)[0].allowed, ["art.write", "lighting.write"]);

        let new = app(APP, "bb");
        let answer = apps.answer("Example", &perms(&["lighting.write"]), &new);
        assert!(answer.allowed.is_empty());
        ask_and_allow(&apps, &new, &perms(&["lighting.write"]));
        let records = saved(&apps);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].fingerprint, "bb");
        assert_eq!(records[0].allowed, ["lighting.write"]);
        assert!(apps
            .answer("Example", &perms(&["art.write"]), &old)
            .allowed
            .is_empty());
    }

    /// A record that can't be read allows nothing, and a yes saves nothing over it.
    #[test]
    fn an_unreadable_record_allows_nothing_and_is_left_alone() {
        let apps = Apps::for_test("outside_apps_t_broken");
        spoil(&apps);
        let peer = app(APP, "aa");
        let asked = perms(&["lighting.write"]);
        assert!(apps.answer("Example", &asked, &peer).allowed.is_empty());
        let view = apps.view();
        assert!(view.unreadable && view.allowed.is_empty());
        let row = &view.waiting[0];
        assert_eq!(apps.allow(&row.file, row.version), Done::NotSaved);
        assert_eq!(apps.view().waiting.len(), 1, "the row stays");
        assert!(apps.section.load::<Saved>().is_err(), "left as it was");
        assert!(apps.answer("Example", &asked, &peer).allowed.is_empty());
        assert_eq!(peer.closed.load(Ordering::SeqCst), 0);
        // Forgetting can't be saved either, so nothing changes.
        assert!(!apps.forget(APP));
        assert_eq!(peer.closed.load(Ordering::SeqCst), 0);
    }

    /// At most 64 files are remembered; a file already there can still be allowed anew.
    #[test]
    fn the_saved_list_holds_sixty_four() {
        let apps = Apps::for_test("outside_apps_t_cap");
        let full: Vec<Record> = (0..ALLOWED_MAX)
            .map(|n| record(&format!(r"C:\Apps\{n}.exe"), &["art.write"]))
            .collect();
        apps.section.save(&Saved { app: full.clone() }).unwrap();
        let peer = app(APP, "aa");
        apps.answer("Example", &perms(&["art.write"]), &peer);
        let row = apps.view().waiting.remove(0);
        assert_eq!(apps.allow(&row.file, row.version), Done::Full);
        assert_eq!(saved(&apps), full);
        assert_eq!(apps.view().waiting.len(), 1);
        let known = app(r"C:\Apps\3.exe", "bb");
        apps.not_now(APP);
        ask_and_allow(&apps, &known, &perms(&["art.write"]));
        assert_eq!(saved(&apps).len(), ALLOWED_MAX);
        // Room again after one is forgotten.
        assert!(apps.forget(r"C:\Apps\0.exe"));
        apps.opened();
        ask_and_allow(&apps, &peer, &perms(&["art.write"]));
        assert_eq!(saved(&apps).len(), ALLOWED_MAX);
    }

    /// An app that runs scripts is allowed until Foxglove closes: nothing is written, a written
    /// record of it allows nothing, and forgetting it needs no file.
    #[test]
    fn a_script_app_is_never_written_down() {
        let apps = Apps::for_test("outside_apps_t_script");
        let python = r"C:\Python\python.exe";
        let by_hand = record(python, &["art.write"]);
        apps.section
            .save(&Saved {
                app: vec![by_hand.clone()],
            })
            .unwrap();
        let peer = app(python, "aa");
        let asked = perms(&["art.write"]);
        assert!(apps.answer("Script", &asked, &peer).allowed.is_empty());
        assert!(apps.view().allowed.is_empty());
        let row = apps.view().waiting.remove(0);
        assert!(row.script);
        assert_eq!(apps.allow(&row.file, row.version), Done::Allowed);
        assert_eq!(saved(&apps), [by_hand], "the file is untouched");
        assert_eq!(apps.answer("Script", &asked, &peer).allowed, asked);
        let view = apps.view();
        assert!(view.allowed[0].script);
        // The next start knows nothing of it.
        let next = Apps::for_test("outside_apps_t_script");
        assert!(next.answer("Script", &asked, &peer).allowed.is_empty());
        spoil(&apps);
        assert!(apps.forget(python));
        assert!(apps.view().allowed.is_empty());
        assert!(apps.answer("Script", &asked, &peer).allowed.is_empty());
    }

    /// A program inside the Windows folder, and every program when that folder is not known, is
    /// allowed until Foxglove closes: the hub's rule. A written record of one allows nothing.
    #[test]
    fn an_app_in_the_windows_folder_is_never_written_down() {
        let asked = perms(&["art.write"]);
        let windows = r"C:\Windows\notepad.exe";
        for (section, file, folder) in [
            ("outside_apps_t_windows", windows, Some(r"C:\Windows")),
            ("outside_apps_t_no_folder", APP, None),
        ] {
            let mut apps = Apps::for_test(section);
            apps.windows = folder.map(String::from);
            let by_hand = record(file, &["art.write"]);
            apps.section
                .save(&Saved {
                    app: vec![by_hand.clone()],
                })
                .unwrap();
            let peer = app(file, "aa");
            assert!(apps.answer("Example", &asked, &peer).allowed.is_empty());
            assert!(apps.view().allowed.is_empty(), "{file}");
            let row = apps.view().waiting.remove(0);
            assert!(row.script, "{file}");
            assert_eq!(apps.allow(&row.file, row.version), Done::Allowed);
            assert_eq!(saved(&apps), [by_hand], "the file is untouched");
            assert_eq!(apps.answer("Example", &asked, &peer).allowed, asked);
            assert!(apps.view().allowed[0].script);
            assert!(apps.forget(file));
            assert!(apps.answer("Example", &asked, &peer).allowed.is_empty());
        }
        // A folder whose name only starts the same is another folder.
        let apps = Apps::for_test("outside_apps_t_near_windows");
        let near = app(r"C:\Windows.old\tool.exe", "aa");
        apps.answer("Example", &asked, &near);
        assert!(!apps.view().waiting[0].script);
        // The app's own list asks the system, and a program in the folder it names is one run's.
        #[cfg(windows)]
        {
            let folder = apps_windows_folder().expect("the system names its Windows folder");
            assert!(std::path::Path::new(&folder).is_dir(), "{folder}");
            let inside = format!(r"{folder}\System32\notepad.exe");
            assert!(
                !Apps::new(store::test_section("outside_apps_t_real"), String::new)
                    .lasting(&inside)
            );
        }
    }

    /// One row per app file, five rows, thirty-two things; a full list keeps the rows it has.
    #[test]
    fn the_waiting_list_is_bounded() {
        let apps = Apps::for_test("outside_apps_t_queue");
        let asked = perms(&["lighting.write"]);
        for n in 0..WAITING_MAX {
            let peer = app(&format!(r"C:\Apps\{n}.exe"), "aa");
            apps.answer("Example", &asked, &peer);
        }
        let first = apps.view().waiting;
        assert_eq!(first.len(), WAITING_MAX);
        let sixth = app(r"C:\Apps\six.exe", "aa");
        let answer = apps.answer("Example", &asked, &sixth);
        assert_eq!(answer.refusal.unwrap().why, Why::Full);
        assert_eq!(apps.view().waiting, first);

        // The same file asking the same changes nothing; asking more grows its row.
        let zero = app(r"C:\Apps\0.exe", "aa");
        apps.answer("Example", &asked, &zero);
        assert_eq!(apps.view().waiting, first);
        let many: Vec<String> = (0..ITEMS_MAX + 8)
            .map(|n| format!("facts.read:thing.n{n}"))
            .collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let mut more = perms(&many);
        more.push(Permission::BehaviorsInvoke);
        assert_eq!(
            apps.answer("Example", &more, &zero).refusal.unwrap().why,
            Why::Waiting
        );
        let rows = apps.view().waiting;
        assert_eq!(rows.len(), WAITING_MAX);
        assert_eq!(rows[0].items.len(), ITEMS_MAX);
        assert_eq!(rows[0].items[0], Permission::BehaviorsInvoke);
        assert!(rows[0].version > first[0].version);
        // A yes to what is no longer shown allows nothing.
        assert_eq!(apps.allow(&first[0].file, first[0].version), Done::Changed);
        assert!(saved(&apps).is_empty());
        // A changed file starts its row afresh.
        let changed = app(r"C:\Apps\0.exe", "bb");
        apps.answer("Example", &asked, &changed);
        assert_eq!(apps.view().waiting[0].items, asked);
        // Not now takes the row out, and the place is free for another app.
        apps.not_now(r"C:\Apps\0.exe");
        assert_eq!(apps.view().waiting.len(), WAITING_MAX - 1);
        apps.answer("Example", &asked, &sixth);
        assert_eq!(apps.view().waiting.last().unwrap().file, r"C:\Apps\six.exe");
    }

    /// An app just said Not now to can't take a place straight back: not asking again, not in
    /// another case, not rebuilt. It is still told what to do, and once the page has been opened
    /// anew it can be listed again.
    #[test]
    fn a_dismissed_app_cannot_take_its_place_straight_back() {
        let apps = Apps::for_test("outside_apps_t_not_now");
        let asked = perms(&["lighting.write"]);
        let first = r"C:\Apps\0.exe";
        for n in 0..WAITING_MAX {
            let peer = app(&format!(r"C:\Apps\{n}.exe"), "aa");
            apps.answer("Example", &asked, &peer);
        }
        apps.not_now(first);
        for (file, hash) in [(first, "aa"), (r"C:\APPS\0.EXE", "bb")] {
            let answer = apps.answer("Example", &asked, &app(file, hash));
            assert!(answer.allowed.is_empty(), "{file}");
            assert_eq!(answer.refusal.unwrap().why, Why::Waiting, "{file}");
            assert_eq!(apps.view().waiting.len(), WAITING_MAX - 1, "{file}");
        }
        // The place goes to another app.
        apps.answer("Example", &asked, &app(APP, "aa"));
        assert_eq!(apps.view().waiting.last().unwrap().file, APP);
        apps.not_now(APP);
        apps.opened();
        assert_eq!(
            apps.view().waiting.len(),
            WAITING_MAX - 1,
            "it asks again first"
        );
        apps.answer("Example", &asked, &app(first, "aa"));
        assert_eq!(apps.view().waiting.last().unwrap().file, first);
    }

    /// Forgetting an app ends every connection of that file and no other's, and it asks again.
    #[test]
    fn forgetting_an_app_ends_its_connections() {
        let apps = Apps::for_test("outside_apps_t_forget");
        let one = app(APP, "aa");
        let other = app(r"C:\Apps\Other\other.exe", "aa");
        let asked = perms(&["lighting.write"]);
        ask_and_allow(&apps, &one, &asked);
        ask_and_allow(&apps, &other, &asked);
        assert_eq!(apps.answer("Example", &asked, &one).allowed, asked);
        assert!(apps.forget(APP));
        // Both connections it opened (the refused first one and the allowed second).
        assert_eq!(one.closed.load(Ordering::SeqCst), 2);
        assert_eq!(other.closed.load(Ordering::SeqCst), 0);
        assert_eq!(apps.view().allowed.len(), 1);
        assert!(apps.answer("Example", &asked, &one).allowed.is_empty());
        assert_eq!(apps.answer("Example", &asked, &other).allowed, asked);
    }

    /// Hideout, verified by its process, gets `app.windows` with no row and nothing else.
    #[test]
    fn only_the_hand_over_needs_no_row() {
        let apps = Apps::for_test("outside_apps_t_hub");
        let windows = perms(&["app.windows"]);
        let mut hub = app(r"C:\Apps\Hideout\hideout.exe", "aa");
        hub.hub = true;
        let answer = apps.answer("Hideout", &windows, &hub);
        assert_eq!(answer.allowed, windows);
        assert_eq!(answer.refusal, None);
        assert_eq!(hub.reads.load(Ordering::SeqCst), 0);
        // Even with no file to tell it by.
        hub.id = None;
        assert_eq!(apps.answer("Hideout", &windows, &hub).allowed, windows);
        hub = app(r"C:\Apps\Hideout\hideout.exe", "aa");
        hub.hub = true;
        let both = perms(&["app.windows", "wallpaper.control"]);
        let answer = apps.answer("Hideout", &both, &hub);
        assert_eq!(answer.allowed, windows);
        assert_eq!(
            answer.refusal.unwrap().pending,
            perms(&["wallpaper.control"])
        );
        // The same name and file name from a process that isn't it: a row like any other.
        let copy = app(r"C:\Temp\hideout.exe", "aa");
        let answer = apps.answer("Hideout", &windows, &copy);
        assert!(answer.allowed.is_empty());
        assert_eq!(answer.refusal.unwrap().why, Why::Waiting);
    }

    /// The refusals' words, each saying what to do next.
    #[test]
    fn every_refusal_says_what_to_do() {
        let lights = Permission::LightingWrite;
        let refusal = |why| Refusal {
            pending: perms(&["lighting.write", "audio.inputs.read"]),
            why,
        };
        let say = |why, need: &Permission| words(Some(&refusal(why)), need);
        assert_eq!(
            say(Why::Waiting, &lights).unwrap(),
            "Foxglove didn't let this app change your keyboards' and PC's lights. To allow it, \
             open Foxglove, Settings, Other apps on this PC, then run the app again."
        );
        assert_eq!(
            say(Why::Unknown, &lights).unwrap(),
            "Foxglove couldn't confirm this app, so it didn't let it change your keyboards' and \
             PC's lights, even if you allowed it before. There is nothing to allow."
        );
        assert_eq!(
            say(Why::Full, &lights).unwrap(),
            "Foxglove didn't let this app change your keyboards' and PC's lights. Open \
             Foxglove, Settings, Other apps on this PC, answer the waiting apps, then run this \
             one again."
        );
        let never = "Foxglove doesn't let apps outside it see every key you press. Use Foxglove \
                     itself for that.";
        assert_eq!(words(None, &Permission::KeyEvents).unwrap(), never);
        assert_eq!(say(Why::Waiting, &Permission::KeyEvents).unwrap(), never);
        // What was left out covers the fact a call names, and is what the words name.
        let mic = Permission::FactsRead("mic.name".into());
        assert!(say(Why::Waiting, &mic)
            .unwrap()
            .contains(&Permission::AudioInputsRead.describe()));
        let everything = Refusal {
            pending: perms(&["facts.read:*"]),
            why: Why::Waiting,
        };
        let one_device = Permission::FactsRead("device.0123abcd.*".into());
        assert_eq!(
            words(Some(&everything), &one_device).unwrap(),
            "Foxglove didn't let this app see every status any app shares. To allow it, open \
             Foxglove, Settings, Other apps on this PC, then run the app again."
        );
        // Nothing left out that the user could allow: the host's own words.
        assert_eq!(words(None, &lights), None);
        assert_eq!(say(Why::Waiting, &Permission::ArtWrite), None);
    }

    /// Paths are shown as they are, but for characters that hide or reorder text.
    #[test]
    fn a_path_is_shown_without_hidden_characters() {
        assert_eq!(shown_text(APP), APP);
        assert_eq!(
            shown_text("C:\\a b\\\u{202e}exe.\n"),
            "C:\\a b\\\u{fffd}exe.\u{fffd}"
        );
    }
}
