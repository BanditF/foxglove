// SPDX-License-Identifier: MIT
//! `hideout.appwatch` (contract §4.6, v1.7): tells modules whether an outside app runs, so a
//! module can tell "the app said no" from "the app isn't open". It watches only the apps some
//! manifest asks about ([`hideout_contract::module::Module::watched_apps`]); no app name lives
//! here. For each it publishes:
//!
//! - `apps.running.<name>`: `true` while a process `<name>.exe` runs, else `false`;
//! - `apps.seen.<name>`: `true` once the app has run on this PC, kept across restarts in
//!   [`SEEN_FILE`].
//!
//! Event-driven, never polling (Windows): one process snapshot at start, then a wait on each
//! watched process's handle for its exit, and an out-of-context `EVENT_OBJECT_CREATE` hook for
//! new top-level windows, whose process is looked up once per window. An app's start is seen
//! when it creates its first top-level window (a hidden one counts; apps in the notification
//! area make one). With no app to watch, no thread starts.
//!
//! A second class, games (v1.42): a process whose exe is in the games list ([`GameList`]) counts
//! as "a game runs" while it lives, by the same events. It is one bool for the hub
//! ([`GameSink`]) plus the exe file name for the hub's log, and the list is data (`games.toml`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use hideout_contract::module::app_label;
use serde_json::{json, Value};

mod games;
mod names;
#[cfg(windows)]
mod win;

#[cfg(test)]
#[path = "../../../tests/support/scratch.rs"]
mod scratch;

pub use games::GameList;
pub use names::{clean_program_name, pick_program_name, program_name};

/// The file in the hub's home that keeps the apps seen (`apps.seen.<name>`), one label a line.
pub const SEEN_FILE: &str = "apps-seen.txt";

/// Fact changes for the router to publish, as (key, value).
pub type Changes = Vec<(String, Value)>;

/// Where the facts go (the router's `publish`).
pub type Sink = Box<dyn Fn(Changes) + Send>;

/// Where "a game runs" goes: `true` while any game process lives, called on each change (and
/// once at the start when a game already runs).
pub type GameSink = Box<dyn Fn(bool, Option<String>) + Send>;

/// The file name of an exe given as a path or already bare: what the hub may log of a game
/// (never the folder, never a window title).
pub fn exe_file_name(exe: &str) -> String {
    exe.rsplit(['\\', '/']).next().unwrap_or(exe).to_string()
}

/// The app facts' state, without I/O: which watched apps run (by process id) and which were
/// seen.
#[derive(Debug, Default)]
pub struct Watch {
    names: BTreeSet<String>,
    running: BTreeMap<u32, String>,
    seen: BTreeSet<String>,
    /// The facts as last published, so only changes go out.
    published: BTreeMap<String, Value>,
    /// The games list, when games are watched, and the game processes that live.
    games: Option<GameList>,
    game_pids: BTreeMap<u32, String>,
    /// What the game sink was last told.
    game_told: bool,
}

impl Watch {
    /// Watches `names` (app labels); `seen` are the apps seen before (from [`SEEN_FILE`]).
    pub fn new(names: BTreeSet<String>, seen: BTreeSet<String>) -> Watch {
        Watch {
            names,
            seen,
            ..Watch::default()
        }
    }

    /// The label a process's exe (a path or a file name) has, when it is a watched app.
    pub fn watched(&self, exe: &str) -> Option<String> {
        let file = exe.rsplit(['\\', '/']).next().unwrap_or(exe);
        let lower = file.to_ascii_lowercase();
        lower.strip_suffix(".exe")?;
        app_label(&lower).filter(|l| self.names.contains(l))
    }

    /// Watches games too, by `list`.
    pub fn set_games(&mut self, list: GameList) {
        self.games = Some(list);
    }

    /// Whether games are watched at all.
    pub fn watches_games(&self) -> bool {
        self.games.is_some()
    }

    /// Whether `exe_path` (a full path) is a game by the list.
    pub fn is_game(&self, exe_path: &str) -> bool {
        self.games.as_ref().is_some_and(|g| g.is_game(exe_path))
    }

    /// A game process `pid` runs.
    pub fn game_started(&mut self, pid: u32, exe_name: &str) {
        self.game_pids.insert(pid, exe_name.to_string());
    }

    /// The exe file name (never a path or a window title) of a running game, the one with the
    /// lowest process id; none while no game runs. Only for the hub's log.
    pub fn game_name(&self) -> Option<String> {
        self.game_pids.values().next().cloned()
    }

    /// Whether any game process lives.
    pub fn game_running(&self) -> bool {
        !self.game_pids.is_empty()
    }

    /// The new answer to "does a game run" when it changed since the last call.
    pub fn game_change(&mut self) -> Option<bool> {
        let now = self.game_running();
        (now != std::mem::replace(&mut self.game_told, now)).then_some(now)
    }

    /// The watch ends: no game can be known to run any more. Returns `Some(false)` when the
    /// sink was last told one runs, so the hub never keeps a stale `true`.
    pub fn game_stop(&mut self) -> Option<bool> {
        self.game_pids.clear();
        self.game_change()
    }

    /// A watched process `pid` runs (`label` from [`Watch::watched`]). Returns whether the app
    /// was seen for the first time.
    pub fn started(&mut self, pid: u32, label: &str) -> bool {
        self.running.insert(pid, label.to_string());
        self.seen.insert(label.to_string())
    }

    /// Process `pid` ended.
    pub fn ended(&mut self, pid: u32) {
        self.running.remove(&pid);
        self.game_pids.remove(&pid);
    }

    /// Follows `names` from now on (a module joined or left while the hub runs, #1111).
    /// Returns the pids of processes whose app is no longer watched, so the caller stops
    /// waiting on them, and whether any name is new (the caller then looks at what runs).
    pub fn set_names(&mut self, names: BTreeSet<String>) -> (Vec<u32>, bool) {
        let added = names.difference(&self.names).next().is_some();
        self.names = names;
        let dropped: Vec<u32> = self
            .running
            .iter()
            .filter(|(_, l)| !self.names.contains(*l))
            .map(|(p, _)| *p)
            .collect();
        for p in &dropped {
            self.running.remove(p);
        }
        (dropped, added)
    }

    pub fn is_running(&self, pid: u32) -> bool {
        self.running.contains_key(&pid) || self.game_pids.contains_key(&pid)
    }

    pub fn seen(&self) -> &BTreeSet<String> {
        &self.seen
    }

    /// Forgets the apps seen (About's Forget seen apps, #991), except those running now: they
    /// have run, and their next window would say so again.
    pub fn forget_seen(&mut self) {
        let running: BTreeSet<&String> = self.running.values().collect();
        self.seen.retain(|s| running.contains(s));
    }

    /// The facts that changed since the last call: every watched app's `apps.running.<name>`,
    /// and `apps.seen.<name>` for each one seen. A seen app that was forgotten reads `false`.
    pub fn changes(&mut self) -> Changes {
        let mut now = BTreeMap::new();
        for n in &self.names {
            let up = self.running.values().any(|l| l == n);
            now.insert(format!("apps.running.{n}"), json!(up));
            let key = format!("apps.seen.{n}");
            if self.seen.contains(n) {
                now.insert(key, json!(true));
            } else if self.published.contains_key(&key) {
                now.insert(key, json!(false));
            }
        }
        let mut out: Changes = now
            .iter()
            .filter(|(k, v)| self.published.get(*k) != Some(*v))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        // A name no longer followed stops reading "running" (#1111).
        for (k, v) in &self.published {
            if k.starts_with("apps.running.") && !now.contains_key(k) && *v != json!(false) {
                out.push((k.clone(), json!(false)));
            }
        }
        self.published = now;
        out
    }
}

/// The labels in a [`SEEN_FILE`] text.
pub fn parse_seen(text: &str) -> BTreeSet<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && app_label(l).as_deref() == Some(*l))
        .map(String::from)
        .collect()
}

fn read_seen(path: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(path)
        .map(|t| parse_seen(&t))
        .unwrap_or_default()
}

#[cfg_attr(not(windows), allow(dead_code))]
fn write_seen(path: &Path, seen: &BTreeSet<String>) {
    let mut text = String::new();
    for s in seen {
        text.push_str(s);
        text.push('\n');
    }
    if let Err(e) = std::fs::write(path, text) {
        log::warn!("appwatch: {} not saved: {e}", path.display());
    }
}

/// Starts the app watch for `names` (app labels) on its own thread, with the seen apps kept in
/// `home`'s [`SEEN_FILE`]. Every change goes to `sink`, the first ones (each app's state now)
/// before anything else. With no names, or off Windows, nothing starts and `None` comes back:
/// the facts stay unset, which `when` reads as false (§4.6).
pub fn start(
    names: BTreeSet<String>,
    home: &Path,
    sink: Sink,
) -> Option<std::thread::JoinHandle<()>> {
    start_with(names, None, home, sink)
}

/// [`start`], and with `games` the watch also runs with no app names, telling the game sink
/// whether a game runs.
pub fn start_with(
    names: BTreeSet<String>,
    games: Option<(GameList, GameSink)>,
    home: &Path,
    sink: Sink,
) -> Option<std::thread::JoinHandle<()>> {
    if names.is_empty() && games.is_none() {
        return None;
    }
    let file: PathBuf = home.join(SEEN_FILE);
    let mut watch = Watch::new(names, read_seen(&file));
    let game_sink = games.map(|(list, s)| {
        watch.set_games(list);
        s
    });
    #[cfg(windows)]
    {
        win::spawn(watch, file, sink, game_sink)
    }
    #[cfg(not(windows))]
    {
        let _ = (watch, file, sink, game_sink);
        None
    }
}

/// The names the app watch follows, kept per module so that a module installed or removed
/// while the hub runs adds or drops its names (#1111). The watch starts when the first name
/// arrives; a name stays followed while any module still names it. Event-driven: a change is
/// a message to the watch's thread, which then looks at what runs once.
#[derive(Clone)]
pub struct Control(std::sync::Arc<std::sync::Mutex<Ctl>>);

struct Ctl {
    home: PathBuf,
    sink: Option<Sink>,
    by_module: BTreeMap<String, BTreeSet<String>>,
    started: bool,
    games: Option<(GameList, GameSink)>,
}

impl Control {
    pub fn new(home: &Path, sink: Sink) -> Control {
        Control(std::sync::Arc::new(std::sync::Mutex::new(Ctl {
            home: home.to_path_buf(),
            sink: Some(sink),
            by_module: BTreeMap::new(),
            started: false,
            games: None,
        })))
    }

    /// Also watches games by `list`; `sink` hears every change of "a game runs". Call before
    /// the first [`Control::set_modules`]: the watch starts then, with or without app names.
    pub fn with_games(self, list: GameList, sink: GameSink) -> Control {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).games = Some((list, sink));
        self
    }

    /// Module `id` names `names` (empty: it names none). Replaces what it named before.
    pub fn set_module(&self, id: &str, names: BTreeSet<String>) {
        self.set_modules([(id.to_string(), names)]);
    }

    /// Several modules at once (the start): one change for the watch.
    pub fn set_modules(&self, modules: impl IntoIterator<Item = (String, BTreeSet<String>)>) {
        let mut c = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for (id, names) in modules {
            if names.is_empty() {
                c.by_module.remove(&id);
            } else {
                c.by_module.insert(id, names);
            }
        }
        c.apply();
    }

    /// Module `id` left: its names stop being followed unless another module names them.
    pub fn remove_module(&self, id: &str) {
        let mut c = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if c.by_module.remove(id).is_some() {
            c.apply();
        }
    }
}

impl Ctl {
    fn apply(&mut self) {
        let all: BTreeSet<String> = self.by_module.values().flatten().cloned().collect();
        if !self.started {
            if all.is_empty() && self.games.is_none() {
                return;
            }
            log::info!(
                "appwatch: watching {} app(s){}",
                all.len(),
                if self.games.is_some() {
                    " and games"
                } else {
                    ""
                }
            );
            if let Some(sink) = self.sink.take() {
                self.started = start_with(all, self.games.take(), &self.home, sink).is_some();
            }
            return;
        }
        log::info!("appwatch: now watching {} app(s)", all.len());
        #[cfg(windows)]
        win::post_names(&self.home.join(SEEN_FILE), all);
    }
}

/// Forgets the apps the watch has seen (#991): `home`'s [`SEEN_FILE`] goes, and a running
/// watch clears its list and publishes `apps.seen.<name> = false` for them (a message to its
/// thread, no wait). Apps running now stay seen.
pub fn forget_seen(home: &Path) {
    #[cfg(windows)]
    if win::post_forget(&home.join(SEEN_FILE)) {
        return;
    }
    match std::fs::remove_file(home.join(SEEN_FILE)) {
        Ok(()) => log::info!("appwatch: seen apps forgotten"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => log::warn!("appwatch: {SEEN_FILE} not removed: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(n: &[&str]) -> BTreeSet<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_logged_game_name_is_the_file_name_only() {
        assert_eq!(
            exe_file_name(r"C:\Games\Tarkov\EscapeFromTarkov.exe"),
            "EscapeFromTarkov.exe"
        );
        assert_eq!(exe_file_name("a.exe"), "a.exe");
        assert_eq!(exe_file_name("/x/y/z.exe"), "z.exe");
    }

    #[test]
    fn only_watched_apps_match_by_label() {
        let w = Watch::new(names(&["example-app", "tool64"]), BTreeSet::new());
        assert_eq!(
            w.watched(r"C:\Program Files\Example\Example-App.exe")
                .as_deref(),
            Some("example-app")
        );
        assert_eq!(w.watched("TOOL64.EXE").as_deref(), Some("tool64"));
        assert_eq!(w.watched("notepad.exe"), None);
        assert_eq!(w.watched("example-app.exe.bak"), None);
    }

    #[test]
    fn running_and_seen_follow_processes_and_send_changes_only() {
        let mut w = Watch::new(names(&["example-app", "other"]), names(&["other"]));
        assert_eq!(
            w.changes(),
            vec![
                ("apps.running.example-app".into(), json!(false)),
                ("apps.running.other".into(), json!(false)),
                ("apps.seen.other".into(), json!(true)),
            ]
        );
        assert!(w.changes().is_empty());
        assert!(w.started(10, "example-app"));
        assert!(!w.started(11, "example-app"));
        assert_eq!(
            w.changes(),
            vec![
                ("apps.running.example-app".into(), json!(true)),
                ("apps.seen.example-app".into(), json!(true)),
            ]
        );
        // One of two processes ends: still running.
        w.ended(10);
        assert!(w.changes().is_empty());
        w.ended(11);
        assert_eq!(
            w.changes(),
            vec![("apps.running.example-app".into(), json!(false))]
        );
    }

    #[test]
    fn the_seen_file_keeps_labels_only() {
        assert_eq!(
            parse_seen("example-app\n\nTool64\ntool64\nbad label\n"),
            names(&["example-app", "tool64"])
        );
        let dir =
            crate::scratch::temp_dir().join(format!("hideout-appwatch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join(SEEN_FILE);
        write_seen(&f, &names(&["b", "a"]));
        assert_eq!(read_seen(&f), names(&["a", "b"]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn forgetting_keeps_running_apps_and_says_false_for_the_rest() {
        let mut w = Watch::new(names(&["a", "b", "c"]), names(&["a", "b"]));
        w.started(7, "b");
        let _ = w.changes();
        w.forget_seen();
        assert_eq!(w.seen(), &names(&["b"]));
        assert_eq!(w.changes(), vec![("apps.seen.a".into(), json!(false))]);
        assert!(w.changes().is_empty(), "said once");
    }

    #[test]
    fn forgetting_with_no_watch_removes_the_file() {
        let dir =
            crate::scratch::temp_dir().join(format!("hideout-appwatch-f{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(SEEN_FILE),
            "a
",
        )
        .unwrap();
        forget_seen(&dir);
        assert!(!dir.join(SEEN_FILE).exists());
        forget_seen(&dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_joining_and_leaving_late_are_followed_and_retracted() {
        let mut w = Watch::new(names(&["a"]), BTreeSet::new());
        w.started(5, "a");
        let _ = w.changes();
        // A new name asks the caller to look at what runs; "a" stays.
        assert_eq!(w.set_names(names(&["a", "b"])), (vec![], true));
        assert_eq!(w.changes(), vec![("apps.running.b".into(), json!(false))]);
        // "a" is dropped: its process is no longer waited on and its fact reads false.
        assert_eq!(w.set_names(names(&["b"])), (vec![5], false));
        assert_eq!(w.changes(), vec![("apps.running.a".into(), json!(false))]);
        assert!(w.changes().is_empty(), "said once");
    }

    /// What the games class must hold, on the state alone (no window, no process): a game's
    /// process counts, a helper or a launcher never does, an exit clears it, two games hold it
    /// until both end.
    #[test]
    fn a_game_process_holds_the_bool_until_it_ends() {
        let mut w = Watch::new(BTreeSet::new(), BTreeSet::new());
        let tarkov = r"C:\Program Files (x86)\Steam\steamapps\common\Escape from Tarkov";
        assert!(!w.watches_games() && !w.is_game(&format!(r"{tarkov}\EscapeFromTarkov.exe")));
        w.set_games(GameList::shipped());
        assert_eq!(
            w.game_change(),
            None,
            "nothing runs: no change from the start"
        );
        // The launcher alone, and a helper of the game, are not games.
        assert!(!w
            .is_game(r"C:\Program Files (x86)\Steam\steamapps\common\BsgLauncher\BsgLauncher.exe"));
        assert!(!w.is_game(&format!(r"{tarkov}\UnityCrashHandler64.exe")));
        assert!(!w.game_running());
        // The game starts: said once.
        assert!(w.is_game(&format!(r"{tarkov}\EscapeFromTarkov.exe")));
        w.game_started(40, "a.exe");
        assert!(w.is_running(40));
        assert_eq!(w.game_change(), Some(true));
        assert_eq!(w.game_change(), None);
        w.game_started(41, "b.exe");
        w.ended(40);
        assert_eq!(
            w.game_change(),
            None,
            "one of two games ended: still gaming"
        );
        w.ended(41);
        assert_eq!(w.game_change(), Some(false), "the exit clears it");
        assert_eq!(w.game_change(), None);
    }

    /// S2: an app a module names that is also a game's exe counts as both, and each ends alone.
    #[test]
    fn an_app_named_like_a_game_counts_as_both() {
        let mut w = Watch::new(names(&["escapefromtarkov"]), BTreeSet::new());
        w.set_games(GameList::shipped());
        let exe = r"C:\Program Files (x86)\Steam\steamapps\common\Escape from Tarkov\EscapeFromTarkov.exe";
        assert_eq!(w.watched(exe).as_deref(), Some("escapefromtarkov"));
        assert!(w.is_game(exe));
        w.started(9, "escapefromtarkov");
        w.game_started(9, "a.exe");
        assert_eq!(w.game_change(), Some(true));
        assert!(w
            .changes()
            .contains(&("apps.running.escapefromtarkov".into(), json!(true))));
        w.ended(9);
        assert_eq!(w.game_change(), Some(false));
    }

    /// S3: a watch that ends while a game runs takes its `true` back.
    #[test]
    fn a_watch_that_ends_takes_the_game_back() {
        let mut w = Watch::new(BTreeSet::new(), BTreeSet::new());
        w.set_games(GameList::shipped());
        assert_eq!(
            w.game_stop(),
            None,
            "nothing was told: nothing to take back"
        );
        w.game_started(3, "a.exe");
        assert_eq!(w.game_change(), Some(true));
        assert_eq!(w.game_stop(), Some(false));
        assert_eq!(w.game_stop(), None);
    }

    #[test]
    fn nothing_starts_without_names() {
        assert!(start(BTreeSet::new(), Path::new("."), Box::new(|_| {})).is_none());
        assert!(start_with(BTreeSet::new(), None, Path::new("."), Box::new(|_| {})).is_none());
    }
}
