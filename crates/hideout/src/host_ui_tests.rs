// SPDX-License-Identifier: MIT
//! The host strip's control over a scratch hub folder: the two saved choices go through the
//! registry's setters for the user's click only and are read back from disk; a press goes to
//! the engine off the window's thread; refusals say what to do next; only a parsed address is
//! opened. Window-free: nothing is started and nothing opens.

use super::*;
use crate::scratch::Scratch;
use std::collections::BTreeSet;
use std::sync::Mutex;

const NOW: &str = "2026-12-07T12:00:00Z";
const ID: &str = "vulpes.hello";
/// Only ends a test that would otherwise hang.
const STUCK: Duration = Duration::from_secs(60);

fn temp(name: &str) -> Scratch {
    Scratch::new("hideout-host-ui-tests", name)
}

struct Added {
    home: Scratch,
    _folder: Scratch,
    _install: Scratch,
}

/// An added app with one entry Hideout keeps running (`web`) and one it only starts (`window`).
fn added(name: &str) -> Added {
    let install = temp(&format!("{name}-install"));
    std::fs::write(install.join("hello.exe"), b"program").unwrap();
    let exe = install
        .join("hello.exe")
        .display()
        .to_string()
        .replace('\\', "/");
    let folder = temp(&format!("{name}-manifest"));
    let text = format!(
        "id = \"{ID}\"\nname = \"hello\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
         family = \"vulpes\"\nhub = \"1.14\"\nrun = ['{exe}']\npermissions = [\"hub.notify\"]\n\n\
         [[launch]]\nid = \"web\"\nlabel = \"Web page\"\nrun = ['{exe}', 'serve']\nhosted = true\n\
         address = \"http://127.0.0.1:43001/\"\n\n[[launch]]\nid = \"window\"\nrun = ['{exe}']\n"
    );
    std::fs::write(folder.join("module.toml"), text).unwrap();
    let home = temp(&format!("{name}-home"));
    let mut reg = Registry::open(&home, true).unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    Added {
        home,
        _folder: folder,
        _install: install,
    }
}

#[derive(Default)]
struct Seen {
    opened: Vec<String>,
    files: Vec<PathBuf>,
    apps_page: usize,
}

/// Records what it is asked to open; with `fails`, Windows took none of it.
#[derive(Clone, Default)]
struct FakeOpener(Arc<Mutex<Seen>>, bool);

impl FakeOpener {
    fn failing() -> FakeOpener {
        FakeOpener(Arc::default(), true)
    }
}

impl Opener for FakeOpener {
    fn address(&self, a: &LaunchAddress) -> bool {
        self.0.lock().unwrap().opened.push(a.to_string());
        !self.1
    }
    fn file(&self, path: &Path) -> bool {
        self.0.lock().unwrap().files.push(path.to_path_buf());
        !self.1
    }
    fn apps_page(&self) {
        self.0.lock().unwrap().apps_page += 1;
    }
}

/// An engine that records presses and answers with `refuse` when set; `refusal` is the row's
/// own line (a start no press made); it counts the reads of rows and logs.
#[derive(Default)]
struct FakeEngine {
    presses: Mutex<Vec<String>>,
    refuse: Mutex<Option<String>>,
    refusal: Mutex<Option<String>>,
    lines: Vec<String>,
    /// The log file; none: a path where nothing is.
    log_file: Option<PathBuf>,
    asked: Mutex<(usize, usize)>,
    waker: Mutex<Option<Waker>>,
}

impl FakeEngine {
    /// What the engine's waker does on a change.
    fn changed(&self) {
        let w = self.waker.lock().unwrap().clone();
        (w.expect("no waker"))();
    }
}

impl HostEngine for FakeEngine {
    fn start(&self, id: &str, entry: &str) -> Result<(), String> {
        self.presses
            .lock()
            .unwrap()
            .push(format!("start {id} {entry}"));
        self.refuse.lock().unwrap().clone().map_or(Ok(()), Err)
    }
    fn stop(&self, id: &str, entry: &str) {
        self.presses
            .lock()
            .unwrap()
            .push(format!("stop {id} {entry}"));
    }
    fn restart(&self, id: &str, entry: &str) -> Result<(), String> {
        self.presses
            .lock()
            .unwrap()
            .push(format!("restart {id} {entry}"));
        Ok(())
    }
    fn view(&self, _: &str, _: &str) -> EngineRow {
        self.asked.lock().unwrap().0 += 1;
        EngineRow {
            has_log: !self.lines.is_empty(),
            refusal: self.refusal.lock().unwrap().clone(),
        }
    }
    fn log(&self, _: &str, _: &str) -> Vec<String> {
        self.asked.lock().unwrap().1 += 1;
        self.lines.clone()
    }
    fn log_path(&self, id: &str, entry: &str) -> PathBuf {
        self.log_file
            .clone()
            .unwrap_or_else(|| PathBuf::from(format!("C:/engine/nothing/{id}@{entry}.log")))
    }
    fn set_waker(&self, w: Waker) {
        *self.waker.lock().unwrap() = Some(w);
    }
}

fn host(home: &Path) -> (RegistryHost, FakeOpener) {
    let o = FakeOpener::default();
    (
        RegistryHost::new(home.to_path_buf(), Box::new(o.clone())).with_mode(false),
        o,
    )
}

/// One message for each frame the control asks for.
fn wakes(c: &mut RegistryHost) -> Receiver<()> {
    let (woke, wakes) = mpsc::channel();
    let woke = Mutex::new(woke);
    c.on_answer(Arc::new(move || {
        let _ = woke.lock().unwrap().send(());
    }));
    wakes
}

fn on_disk(home: &Path) -> Registry {
    Registry::open_with(home, DevFlags::OFF).unwrap()
}

#[test]
fn add_to_ribbon_and_back_are_saved_from_the_click_and_read_from_disk() {
    let a = added("ribbon");
    let (mut c, _) = host(&a.home);
    let ids = vec![ID.to_string()];
    assert!(c.apps(&ids).added.is_empty());
    c.click(HostClick::AddToRibbon(ID.into()));
    assert_eq!(on_disk(&a.home).ribbon_added(), [ID]);
    assert_eq!(c.apps(&ids).added, [ID]);
    assert_eq!(
        c.notes(ID).stage.map(|n| (n.text, n.error)),
        Some(("hello is on the ribbon.".to_string(), false))
    );
    c.click(HostClick::MoveToInProgress(ID.into()));
    assert!(on_disk(&a.home).ribbon_added().is_empty());
    assert!(c.apps(&ids).added.is_empty());
    assert_eq!(
        c.notes(ID).stage.map(|n| n.text),
        Some("hello is under In progress.".into())
    );
}

/// The list is read again from disk after a save: a change made beside it (Remove's `forget`)
/// is never written back from a stale copy.
#[test]
fn the_choices_are_read_again_after_every_save() {
    let a = added("reread");
    let (mut c, _) = host(&a.home);
    let ids = vec![ID.to_string()];
    c.click(HostClick::StartWith {
        id: ID.into(),
        entry: "web".into(),
        on: true,
    });
    assert_eq!(c.apps(&ids).start_with.get(ID), Some(&vec!["web".into()]));
    // Taken off on disk beside it (as Remove's clean-up does): the next save of the ribbon
    // does not bring it back from a stale copy.
    std::fs::write(a.home.join("hideout.toml"), "").unwrap();
    c.click(HostClick::AddToRibbon(ID.into()));
    let reg = on_disk(&a.home);
    assert!(reg.starts_with_hideout(ID).is_empty());
    assert_eq!(c.apps(&ids).start_with.get(ID), None);
}

#[test]
fn start_with_hideout_is_saved_only_for_an_entry_hideout_keeps_running() {
    let a = added("switch");
    let (mut c, _) = host(&a.home);
    c.click(HostClick::StartWith {
        id: ID.into(),
        entry: "window".into(),
        on: true,
    });
    assert!(on_disk(&a.home).starts_with_hideout(ID).is_empty());
    let n = c.notes(ID);
    let line = &n.rows["window"];
    assert!(
        line.error && line.text.ends_with("check it for changes."),
        "{line:?}"
    );
    c.click(HostClick::StartWith {
        id: ID.into(),
        entry: "web".into(),
        on: true,
    });
    assert_eq!(on_disk(&a.home).starts_with_hideout(ID), ["web"]);
    assert!(!c.notes(ID).rows.contains_key("web"));
    c.click(HostClick::StartWith {
        id: ID.into(),
        entry: "web".into(),
        on: false,
    });
    assert!(on_disk(&a.home).starts_with_hideout(ID).is_empty());
}

/// #1553: a held settings file shows "Saving…" at the switch; once free, the save is made and
/// the page reads it from disk.
#[cfg(windows)]
#[test]
fn a_held_settings_file_says_saving_then_saves() {
    let a = added("held");
    let (mut c, _) = host(&a.home);
    let wakes = wakes(&mut c);
    let (held, is_held) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let file = a.home.join("hideout.toml");
    let holder = std::thread::spawn(move || {
        hideout_acl::hold_hub_file(&file, HUB_FILE_WAIT, |_| {
            held.send(()).unwrap();
            let _ = released.recv();
            Ok::<_, std::io::Error>((None, ()))
        })
        .unwrap();
    });
    is_held.recv().unwrap();
    c.click(HostClick::StartWith {
        id: ID.into(),
        entry: "web".into(),
        on: true,
    });
    let n = c.notes(ID);
    assert!(n.saving.contains("web") && n.rows.is_empty(), "{n:?}");
    // A second click on the same switch is not taken while one is on its way.
    c.click(HostClick::StartWith {
        id: ID.into(),
        entry: "web".into(),
        on: false,
    });
    release.send(()).unwrap();
    holder.join().unwrap();
    wakes.recv_timeout(STUCK).expect("no answer");
    let n = c.notes(ID);
    assert!(n.saving.is_empty() && n.rows.is_empty(), "{n:?}");
    assert_eq!(on_disk(&a.home).starts_with_hideout(ID), ["web"]);
}

#[test]
fn without_an_engine_there_are_no_rows_and_start_says_to_update() {
    let a = added("noengine");
    let (mut c, _) = host(&a.home);
    assert!(!c.can_start());
    assert!(!c.has_log(ID, "web") && c.log(ID, "web").is_empty());
    let wakes = wakes(&mut c);
    c.click(HostClick::Start {
        id: ID.into(),
        entry: "web".into(),
    });
    wakes.recv_timeout(STUCK).expect("no answer");
    assert_eq!(
        row_lines(&c.notes(ID)),
        BTreeSet::from([words::START_LATER.to_string()])
    );
}

#[test]
fn presses_go_to_the_engine_and_a_refusal_is_the_rows_line() {
    let a = added("engine");
    let engine = Arc::new(FakeEngine {
        lines: vec!["Serving http://127.0.0.1:43001/".into()],
        ..FakeEngine::default()
    });
    let (c, _) = host(&a.home);
    let mut c = c.with_engine(engine.clone());
    assert!(c.can_start() && c.has_log(ID, "web"));
    assert_eq!(c.log(ID, "web"), ["Serving http://127.0.0.1:43001/"]);
    let wakes = wakes(&mut c);
    c.click(HostClick::Start {
        id: ID.into(),
        entry: "web".into(),
    });
    wakes.recv_timeout(STUCK).expect("no answer");
    assert!(c.notes(ID).rows.is_empty());
    let off = "Hello is off. Turn it on in Apps, then try again.";
    *engine.refuse.lock().unwrap() = Some(off.into());
    c.click(HostClick::Start {
        id: ID.into(),
        entry: "web".into(),
    });
    wakes.recv_timeout(STUCK).expect("no answer");
    assert_eq!(row_lines(&c.notes(ID)), BTreeSet::from([off.to_string()]));
    // Stop goes at once and puts the line away; Restart goes through the engine's check.
    c.click(HostClick::Stop {
        id: ID.into(),
        entry: "web".into(),
    });
    assert!(c.notes(ID).rows.is_empty());
    c.click(HostClick::Restart {
        id: ID.into(),
        entry: "web".into(),
    });
    wakes.recv_timeout(STUCK).expect("no answer");
    let _ = c.notes(ID);
    assert_eq!(
        *engine.presses.lock().unwrap(),
        [
            format!("start {ID} web"),
            format!("start {ID} web"),
            format!("stop {ID} web"),
            format!("restart {ID} web"),
        ]
    );
}

#[test]
fn only_a_parsed_address_is_opened_and_the_log_file_is_the_engines() {
    let a = added("open");
    let logs = temp("open-logs");
    let file = logs.join(format!("{ID}@web.log"));
    std::fs::write(&file, b"Serving\n").unwrap();
    let engine = Arc::new(FakeEngine {
        log_file: Some(file.clone()),
        ..FakeEngine::default()
    });
    let (c, o) = host(&a.home);
    let mut c = c.with_engine(engine.clone());
    let addr = LaunchAddress::parse("http://127.0.0.1:43001/").unwrap();
    c.open_address(ID, "web", &addr);
    c.click(HostClick::OpenLogFile {
        id: ID.into(),
        entry: "web".into(),
    });
    c.click(HostClick::OpenApps);
    let seen = o.0.lock().unwrap();
    assert_eq!(seen.opened, ["http://127.0.0.1:43001/"]);
    assert_eq!(seen.files, [file]);
    assert_eq!(seen.apps_page, 1);
    drop(seen);
    assert!(c.notes(ID).rows.is_empty(), "nothing to say when it opened");
}

/// Open log file before there is a file says so and opens nothing; Open in browser or Open
/// log file that Windows didn't do says what to do instead.
#[test]
fn opening_nothing_or_failing_to_open_tells_the_user() {
    let a = added("open-fail");
    let engine = Arc::new(FakeEngine::default());
    let (c, o) = host(&a.home);
    let mut c = c.with_engine(engine.clone());
    c.click(HostClick::OpenLogFile {
        id: ID.into(),
        entry: "web".into(),
    });
    assert!(o.0.lock().unwrap().files.is_empty());
    assert_eq!(
        row_lines(&c.notes(ID)),
        BTreeSet::from([words::NO_LOG_FILE.to_string()])
    );

    let logs = temp("open-fail-logs");
    let file = logs.join(format!("{ID}@web.log"));
    std::fs::write(&file, b"x\n").unwrap();
    let engine = Arc::new(FakeEngine {
        log_file: Some(file),
        ..FakeEngine::default()
    });
    let o = FakeOpener::failing();
    let mut c = RegistryHost::new(a.home.to_path_buf(), Box::new(o.clone()))
        .with_mode(false)
        .with_engine(engine);
    c.click(HostClick::OpenLogFile {
        id: ID.into(),
        entry: "web".into(),
    });
    assert_eq!(
        row_lines(&c.notes(ID)),
        BTreeSet::from([words::OPEN_LOG_FAILED.to_string()])
    );
    c.open_address(
        ID,
        "web",
        &LaunchAddress::parse("http://127.0.0.1:43001/").unwrap(),
    );
    assert_eq!(
        row_lines(&c.notes(ID)),
        BTreeSet::from([words::OPEN_ADDRESS_FAILED.to_string()])
    );
    // A refusal stays until the row's next phase (or press).
    c.phase_changed(ID, "web");
    assert!(c.notes(ID).rows.is_empty());
}

/// The strip and the Apps page ask with different lists on every frame: one read serves both;
/// only an app the read didn't cover reads again.
#[test]
fn alternating_callers_read_the_registry_once() {
    let a = added("reads");
    let (mut c, _) = host(&a.home);
    let pages = vec!["hideout.apps".to_string(), ID.to_string()];
    let rows = vec![ID.to_string()];
    for _ in 0..5 {
        assert!(c.apps(&pages).hosted.contains_key(ID));
        assert!(c.apps(&rows).hosted.contains_key(ID));
    }
    assert_eq!(c.reads, 1);
    let _ = c.apps(&["vulpes.new".to_string()]);
    let _ = c.apps(&pages);
    let _ = c.apps(&["vulpes.new".to_string()]);
    assert_eq!(c.reads, 2);
}

/// What the engine says of a row (its log, a refusal no press made) and its log lines are asked
/// once, then again only after the engine told of a change.
#[test]
fn the_engines_row_and_log_are_asked_again_only_after_a_change() {
    let a = added("view");
    let line = "A new build of hello is waiting. Restart hello in Apps, then press Start.";
    let engine = Arc::new(FakeEngine {
        lines: vec!["x".into()],
        refusal: Mutex::new(Some(line.into())),
        ..FakeEngine::default()
    });
    let (c, _) = host(&a.home);
    let mut c = c.with_engine(engine.clone());
    let _wakes = wakes(&mut c);
    for _ in 0..10 {
        assert_eq!(c.refusal(ID, "web").as_deref(), Some(line));
        assert!(c.has_log(ID, "web"));
        assert_eq!(c.log(ID, "web"), ["x"]);
    }
    assert_eq!(*engine.asked.lock().unwrap(), (1, 1));
    *engine.refusal.lock().unwrap() = None;
    engine.changed();
    assert_eq!(c.refusal(ID, "web"), None);
    assert!(c.has_log(ID, "web"));
    let _ = c.log(ID, "web");
    assert_eq!(*engine.asked.lock().unwrap(), (2, 2));
}

/// Only an installed app's hosted entries, as the registry has them, reach the engine: an
/// entry Hideout only starts, one that isn't there, another app or an odd id goes nowhere.
#[test]
fn only_the_registrys_kept_entries_reach_the_engine() {
    let a = added("ids");
    let engine = Arc::new(FakeEngine {
        lines: vec!["x".into()],
        ..FakeEngine::default()
    });
    let (c, o) = host(&a.home);
    let mut c = c.with_engine(engine.clone());
    for (id, entry) in [
        (ID, "window"),
        (ID, "nothing"),
        ("vulpes.gone", "web"),
        (ID, "..\\..\\x"),
    ] {
        let (id, entry) = (id.to_string(), entry.to_string());
        c.click(HostClick::Start {
            id: id.clone(),
            entry: entry.clone(),
        });
        c.click(HostClick::Stop {
            id: id.clone(),
            entry: entry.clone(),
        });
        c.click(HostClick::Restart {
            id: id.clone(),
            entry: entry.clone(),
        });
        c.click(HostClick::OpenLogFile {
            id: id.clone(),
            entry: entry.clone(),
        });
        assert!(!c.has_log(&id, &entry) && c.log(&id, &entry).is_empty());
    }
    assert!(engine.presses.lock().unwrap().is_empty());
    assert!(o.0.lock().unwrap().files.is_empty());
    assert!(c.has_log(ID, "web"));
}

#[test]
fn an_apps_folder_is_the_nearest_with_an_app_file_inside_the_dev_folder() {
    let dev = temp("devfolder");
    let project = dev.join("hello");
    std::fs::create_dir_all(project.join("bin")).unwrap();
    std::fs::write(project.join("module.toml"), b"x").unwrap();
    let exe = project.join("bin").join("hello.exe");
    let shown = dev.display().to_string();
    assert_eq!(
        app_folder(&exe, &shown).as_deref(),
        Some(project.display().to_string().as_str())
    );
    // No app file inside the dev folder: the program's own folder.
    std::fs::remove_file(project.join("module.toml")).unwrap();
    assert_eq!(
        app_folder(&exe, &shown).as_deref(),
        Some(project.join("bin").display().to_string().as_str())
    );
}
