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
//! as "a game runs" while it lives, by the same events. The hub hears the game processes that
//! live ([`GameSink`], [`GameReport`]): each with an identity (process id and creation time), the
//! exe file name for the hub's log and a name (the last folder of the `games.toml` line it
//! matched). It also hears once that the first scan is done, even with no game, and once that
//! the watch ended. The list is data (`games.toml`).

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

/// One running game process, as the hub is told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameProc {
    /// The process id. Windows reuses ids, so it is only an identity together with `created`.
    pub pid: u32,
    /// The process's creation time (Windows FILETIME ticks; 0 when it couldn't be read).
    pub created: u64,
    /// The exe file name (never a path or a window title), for the hub's log only.
    pub exe: String,
    /// The game's name: the last folder of the `games.toml` line the exe matched. Two processes
    /// of one folder have one name, so they are one game.
    pub name: String,
}

/// What the game sink hears.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GameReport {
    /// The game processes that live now, in start order: the first scan's answer (also with
    /// none), and again on each change.
    Scanned(Vec<GameProc>),
    /// The watch ended: it can no longer say whether a game runs. Said once.
    Ended,
}

/// Where the game reports go, called on the first scan and on each change after it.
pub type GameSink = Box<dyn Fn(GameReport) + Send>;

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
    /// The game processes that live, in start order.
    game_procs: Vec<GameProc>,
    /// What the game sink was last told: nothing yet, the processes, or that the watch ended.
    game_told: Option<GameReport>,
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

    /// The name of the game `exe_path` (a full path) is, when it is one: the last folder of the
    /// `games.toml` line it matched.
    pub fn game_label(&self, exe_path: &str) -> Option<String> {
        self.games.as_ref().and_then(|g| g.game_name(exe_path))
    }

    /// A game process `pid` (created at `created`) runs. An id that is already known is a new
    /// process: the old one ended unseen.
    pub fn game_started(&mut self, pid: u32, created: u64, exe_name: &str, name: &str) {
        self.game_procs.retain(|p| p.pid != pid);
        self.game_procs.push(GameProc {
            pid,
            created,
            exe: exe_name.to_string(),
            name: name.to_string(),
        });
    }

    /// Whether any game process lives.
    pub fn game_running(&self) -> bool {
        !self.game_procs.is_empty()
    }

    /// The report for the sink when it changed since the last call: always the first call (the
    /// first scan is done, with or without a game), then only a different set of processes.
    /// Nothing after the watch ended.
    pub fn game_change(&mut self) -> Option<GameReport> {
        let now = GameReport::Scanned(self.game_procs.clone());
        if self.game_told.as_ref() == Some(&now) || self.game_told == Some(GameReport::Ended) {
            return None;
        }
        self.game_told = Some(now.clone());
        Some(now)
    }

    /// The watch ends: no game can be known to run any more. Says so once, to a sink that was
    /// told anything or not (the hub then reads "can't check", never "no game").
    pub fn game_stop(&mut self) -> Option<GameReport> {
        self.game_procs.clear();
        if self.game_told == Some(GameReport::Ended) {
            return None;
        }
        self.game_told = Some(GameReport::Ended);
        Some(GameReport::Ended)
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
        self.game_procs.retain(|p| p.pid != pid);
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
        self.running.contains_key(&pid) || self.game_procs.iter().any(|p| p.pid == pid)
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

    const STEAM: &str = r"C:\Program Files (x86)\Steam\steamapps\common";

    fn scanned(w: &mut Watch) -> Vec<(u32, u64, String)> {
        match w.game_change() {
            Some(GameReport::Scanned(v)) => {
                v.into_iter().map(|p| (p.pid, p.created, p.name)).collect()
            }
            other => panic!("expected a scan report, got {other:?}"),
        }
    }

    /// What the games class must hold, on the state alone (no window, no process): a game's
    /// process counts, a helper or a launcher never does, an exit clears it, two games hold it
    /// until both end.
    #[test]
    fn a_game_process_is_reported_until_it_ends() {
        let mut w = Watch::new(BTreeSet::new(), BTreeSet::new());
        let tarkov = format!(r"{STEAM}\Escape from Tarkov");
        assert!(!w.watches_games() && !w.is_game(&format!(r"{tarkov}\EscapeFromTarkov.exe")));
        w.set_games(GameList::shipped());
        // The first scan is done with no game: said, once.
        assert!(scanned(&mut w).is_empty());
        assert_eq!(w.game_change(), None);
        // The launcher alone, and a helper of the game, are not games.
        assert!(!w.is_game(&format!(r"{STEAM}\BsgLauncher\BsgLauncher.exe")));
        assert!(!w.is_game(&format!(r"{tarkov}\UnityCrashHandler64.exe")));
        assert!(!w.game_running());
        // The game starts: said once, with its name.
        assert!(w.is_game(&format!(r"{tarkov}\EscapeFromTarkov.exe")));
        w.game_started(40, 100, "a.exe", "Escape from Tarkov");
        assert!(w.is_running(40) && w.game_running());
        assert_eq!(
            scanned(&mut w),
            vec![(40, 100, "Escape from Tarkov".into())]
        );
        assert_eq!(w.game_change(), None);
        w.game_started(41, 101, "b.exe", "Rust");
        w.ended(40);
        assert_eq!(
            scanned(&mut w),
            vec![(41, 101, "Rust".into())],
            "one of two games ended: the other is still reported"
        );
        w.ended(41);
        assert!(scanned(&mut w).is_empty(), "the exit clears it");
        assert_eq!(w.game_change(), None);
    }

    /// The name is the last folder of the line that matched, built-in and user lines alike; two
    /// processes of one folder have one name.
    #[test]
    fn a_game_is_named_by_the_last_folder_of_its_line() {
        let mut w = Watch::new(BTreeSet::new(), BTreeSet::new());
        let user = GameList::parse("games = ['D:/Games/My Own Game/']").unwrap();
        w.set_games(GameList::shipped().with(user));
        let name = |p: &str| w.game_label(p);
        assert_eq!(
            name(&format!(
                r"{STEAM}\Escape from Tarkov\Bin\EscapeFromTarkov.exe"
            ))
            .as_deref(),
            Some("Escape from Tarkov")
        );
        assert_eq!(
            name(&format!(r"{STEAM}\Escape from Tarkov Arena\a.exe")).as_deref(),
            Some("Escape from Tarkov Arena")
        );
        assert_eq!(
            name(r"d:\games\my own game\x\y.exe").as_deref(),
            Some("My Own Game")
        );
        assert_eq!(name(&format!(r"{STEAM}\BsgLauncher\BsgLauncher.exe")), None);
        assert_eq!(
            name(&format!(r"{STEAM}\Rust\UnityCrashHandler64.exe")),
            None
        );
        // Two processes of one folder: one name.
        w.game_started(5, 1, "a.exe", "Rust");
        w.game_started(6, 2, "b.exe", "Rust");
        let v = scanned(&mut w);
        assert_eq!(v.len(), 2);
        assert!(v.iter().all(|p| p.2 == "Rust"));
    }

    /// Windows reuses process ids: the same id with a new creation time is a new process.
    #[test]
    fn a_reused_pid_with_a_new_creation_time_is_a_new_process() {
        let mut w = Watch::new(BTreeSet::new(), BTreeSet::new());
        w.set_games(GameList::shipped());
        w.game_started(40, 100, "a.exe", "Rust");
        assert_eq!(scanned(&mut w), vec![(40, 100, "Rust".into())]);
        w.ended(40);
        let _ = w.game_change();
        w.game_started(40, 200, "a.exe", "Rust");
        assert_eq!(scanned(&mut w), vec![(40, 200, "Rust".into())]);
        // The exit was missed: the id came again, so the old process is replaced.
        w.game_started(40, 300, "a.exe", "Rust");
        assert_eq!(scanned(&mut w), vec![(40, 300, "Rust".into())]);
    }

    /// S2: an app a module names that is also a game's exe counts as both, and each ends alone.
    #[test]
    fn an_app_named_like_a_game_counts_as_both() {
        let mut w = Watch::new(names(&["escapefromtarkov"]), BTreeSet::new());
        w.set_games(GameList::shipped());
        let exe = format!(r"{STEAM}\Escape from Tarkov\EscapeFromTarkov.exe");
        assert_eq!(w.watched(&exe).as_deref(), Some("escapefromtarkov"));
        assert!(w.is_game(&exe));
        let _ = w.game_change();
        w.started(9, "escapefromtarkov");
        w.game_started(9, 1, "a.exe", "Escape from Tarkov");
        assert_eq!(scanned(&mut w).len(), 1);
        assert!(w
            .changes()
            .contains(&("apps.running.escapefromtarkov".into(), json!(true))));
        w.ended(9);
        assert!(scanned(&mut w).is_empty());
    }

    /// A watch that ends says so once, whether or not it had reported: the hub reads "can't
    /// check", never "no game".
    #[test]
    fn a_watch_that_ends_says_so_once() {
        let mut w = Watch::new(BTreeSet::new(), BTreeSet::new());
        w.set_games(GameList::shipped());
        let _ = w.game_change();
        w.game_started(3, 1, "a.exe", "Rust");
        let _ = w.game_change();
        assert_eq!(w.game_stop(), Some(GameReport::Ended));
        assert_eq!(w.game_stop(), None);
        assert_eq!(w.game_change(), None, "nothing is said after the end");
        assert!(!w.game_running());
        let mut early = Watch::new(BTreeSet::new(), BTreeSet::new());
        early.set_games(GameList::shipped());
        assert_eq!(early.game_stop(), Some(GameReport::Ended));
    }

    /// Events only: the watch never arms a timer or waits with a time limit.
    #[test]
    fn the_watch_is_driven_by_events_only() {
        for (file, src) in [
            ("lib.rs", include_str!("lib.rs")),
            ("win.rs", include_str!("win.rs")),
            ("games.rs", include_str!("games.rs")),
        ] {
            let code = src.split("#[cfg(test)]").next().unwrap();
            for bad in ["SetTimer", "thread::sleep", "recv_timeout", "interval("] {
                assert!(!code.contains(bad), "{file} uses {bad}");
            }
        }
        assert!(include_str!("win.rs").contains("u32::MAX, QS_ALLINPUT"));
    }

    #[test]
    fn nothing_starts_without_names() {
        assert!(start(BTreeSet::new(), Path::new("."), Box::new(|_| {})).is_none());
        assert!(start_with(BTreeSet::new(), None, Path::new("."), Box::new(|_| {})).is_none());
    }
}
