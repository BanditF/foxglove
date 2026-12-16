// SPDX-License-Identifier: MIT
//! A whole app's Off that can't be saved (#1553): the fact `module.<id>.off` says why, holds
//! the app off, and goes once Off is saved or the app is started. Windowless: a developer-mode
//! `ping.exe` app saved as off, which only a Start again runs.
#![cfg(windows)]
// It turns on developer mode from the environment, which only a build with `lab-switches`
// reads.
#![cfg(feature = "lab-switches")]

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

mod common;

use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use hideout_registry::inventory::Inventory;
use hideout_registry::Registry;
use hideout_router::server::Hub;
use hideout_router::{Out, Router, Settings};
use hideout_supervisor::driver::{Supervisor, TurnAsk, TurnDone, Turned, OFF_PENDING};
use hideout_supervisor::policy::Ev;

const ID: &str = "example.side.unsaved";
/// A second app, for a result that holds two.
const OTHER: &str = "example.side.second";

/// An empty home folder for the test `name`, with the app's folder beside it.
fn home(name: &str) -> PathBuf {
    std::env::set_var("HIDEOUT_DEV_UNSIGNED", "1");
    let base =
        crate::scratch::temp_dir().join(format!("hideout-off-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    write_app(&base.join("src"), ID, "Unsaved");
    let home = base.join("home");
    std::fs::create_dir_all(&home).unwrap();
    home
}

/// An app's folder: a copy of `ping.exe` and its manifest.
fn write_app(folder: &Path, id: &str, name: &str) {
    std::fs::create_dir_all(folder).unwrap();
    let windir = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    std::fs::copy(
        Path::new(&windir).join("System32").join("PING.EXE"),
        folder.join("ping.exe"),
    )
    .unwrap();
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{id}\"\nname = \"{name}\"\nversion = \"0.1.0\"\nkind = \"service\"\n\
             family = \"third-party\"\nhub = \"1.0\"\nvisibility = \"private\"\n\
             run = [\"ping.exe\", \"-n\", \"60\", \"127.0.0.1\"]\n"
        ),
    )
    .unwrap();
}

/// Adds the app, saved as off.
fn install(home: &Path) {
    add(home, "src", ID);
}

/// Adds the app in the folder `src` beside `home`, saved as off.
fn add(home: &Path, src: &str, id: &str) {
    let folder = home.parent().unwrap().join(src);
    let mut reg = Registry::open(home, true).unwrap();
    reg.install(&folder, "2026-11-30T00:00:00Z", &|_, _| Ok(()))
        .unwrap();
    reg.set_enabled(id, false).unwrap();
}

/// Waits, for a limited time, until the stopped app's process is gone.
fn ends(sup: &common::Reaped) {
    let by = Instant::now() + Duration::from_secs(30);
    while sup.pid(ID).is_some() {
        assert!(Instant::now() < by, "the app still runs");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A hub, and the receiving end of its events, for the test to keep.
fn new_hub() -> (Hub, mpsc::Receiver<Out>) {
    let router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    let (events, rx) = mpsc::channel();
    (Hub::new(router, events), rx)
}

/// The settings file's lock, held with no sharing, so a writer here is answered busy.
fn held(home: &Path) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(home.join("hideout.toml.lock"))
        .unwrap()
}

fn save(home: &Path, on: bool) {
    save_app(home, ID, on);
}

fn save_app(home: &Path, id: &str, on: bool) {
    Registry::open(home, true)
        .unwrap()
        .set_enabled(id, on)
        .unwrap();
}

fn said(hub: &Hub, key: &str) -> Option<String> {
    hub.read(|r| {
        r.fact(&format!("module.{ID}.{key}"))
            .and_then(|v| v.as_str().map(String::from))
    })
}

fn fact(hub: &Hub) -> Option<String> {
    said(hub, "off")
}

#[test]
fn an_unsaved_off_is_said_until_it_is_saved() {
    let home = home("save");
    install(&home);
    let (hub, _rx) = new_hub();
    let sup = common::start(&home, hub.clone());
    // On in the file only: the supervisor still holds it off, so nothing starts.
    save(&home, true);

    // Busy, by the error's kind.
    let lock = held(&home);
    assert!(sup.turn_off(ID).is_err());
    assert_eq!(fact(&hub).as_deref(), Some("busy"));
    // Already saved as on: nothing to write, so the held file refuses nothing.
    assert!(sup.save_on(ID).is_ok());
    assert!(!sup.take_on_busy(ID));
    drop(lock);

    // A file that can't be parsed.
    let file = home.join("hideout.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, "not [ toml").unwrap();
    assert!(sup.turn_off(ID).is_err());
    assert_eq!(fact(&hub).as_deref(), Some("unsaved"));
    std::fs::write(&file, text).unwrap();

    // A saved Off clears it.
    sup.turn_off(ID).unwrap();
    assert_eq!(fact(&hub), None);

    // A hand-over that failed and couldn't be saved back as off.
    sup.begin_hand_over(ID).unwrap();
    let lock = held(&home);
    sup.end_hand_over(ID, false);
    assert_eq!(fact(&hub).as_deref(), Some("busy"));
    drop(lock);

    // Someone else saved it as off: the next read of the file clears it.
    save(&home, false);
    sup.reread_off();
    assert_eq!(fact(&hub), None);

    // A save as on that needs a write is marked busy, once.
    let lock = held(&home);
    assert!(sup.save_on(ID).is_err());
    assert!(sup.take_on_busy(ID));
    assert!(!sup.take_on_busy(ID));
    drop(lock);

    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// A list read that still says on, after a failed hand-over, starts nothing, whether the app is
/// new to the router or known by then. Start again does, with nothing to write (#1553).
#[test]
fn a_list_read_does_not_start_an_app_whose_off_is_unsaved() {
    let home = home("late");
    let (hub, _rx) = new_hub();
    let sup = common::start(&home, hub.clone());
    // Added after the start, so the supervisor learns of it late.
    install(&home);
    sup.begin_hand_over(ID).unwrap();
    let lock = held(&home);
    sup.end_hand_over(ID, false);
    drop(lock);
    assert_eq!(fact(&hub).as_deref(), Some("busy"));

    // The first read adds it to the router, the second finds it there.
    for known in [false, true] {
        assert_eq!(hub.read(|r| r.knows_module(ID)), known);
        sup.learn(ID);
        assert_eq!(sup.pid(ID), None);
        assert_eq!(said(&hub, "state").as_deref(), Some("off"));
        assert_eq!(fact(&hub).as_deref(), Some("busy"));
        // The file still says on, so this settles nothing either.
        sup.reread_off();
        assert_eq!(fact(&hub).as_deref(), Some("busy"));
    }

    // Already saved as on: the held file refuses nothing, and the hold ends.
    let lock = held(&home);
    sup.turn_on(ID).unwrap();
    assert_eq!(fact(&hub), None);
    assert_ne!(said(&hub, "state").as_deref(), Some("off"));
    drop(lock);

    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// A change in the settings file that keeps the app saved as on.
fn touch(home: &Path) {
    let file = home.join("hideout.toml");
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push_str("# changed\n");
    std::fs::write(file, text).unwrap();
}

/// While the Off isn't saved, a change of the app list tries to save it once, over a file
/// someone else left saying on; no change, no try. Hideout opened again starts it (#1561).
#[test]
fn a_change_of_the_app_list_saves_the_off_once() {
    let home = home("retry");
    install(&home);
    save(&home, true);
    let (hub, _rx) = new_hub();
    let sup = common::start(&home, hub.clone());
    assert!(sup.pid(ID).is_some());
    let lock = held(&home);
    assert!(sup.turn_off(ID).is_err());
    drop(lock);
    let on = || Registry::open(&home, true).unwrap().hub.enabled(ID);

    // Nothing in the list changed (the failed save's own files wake the watch too).
    sup.reread_off();
    assert!(on());
    assert_eq!(fact(&hub).as_deref(), Some("busy"));

    // A change while the file is held: the try fails and says nothing new.
    touch(&home);
    let lock = held(&home);
    sup.reread_off();
    drop(lock);
    assert_eq!(fact(&hub).as_deref(), Some("busy"));
    // That change is used up.
    sup.reread_off();
    assert!(on());

    touch(&home);
    sup.reread_off();
    assert!(!on());
    assert_eq!(fact(&hub), None);
    assert_eq!(said(&hub, "state").as_deref(), Some("off"));
    ends(&sup);

    // Held again, then Hideout closes: the next one reads the file, which says on.
    save(&home, true);
    let lock = held(&home);
    assert!(sup.turn_off(ID).is_err());
    drop(lock);
    drop(sup);
    let (hub, _rx) = new_hub();
    let sup = common::start(&home, hub.clone());
    assert_eq!(fact(&hub), None);
    assert!(sup.pid(ID).is_some());
    sup.turn_off(ID).unwrap();

    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// The finder's result keeps its bar when its Turn off can't be saved (#1561).
#[test]
fn the_finders_result_stays_while_its_off_is_unsaved() {
    use hideout_supervisor::bisect::{Act, Entry, Exit, Kind, Phase, Search};
    use hideout_supervisor::finder::Finder;
    let home = home("finder");
    install(&home);
    save(&home, true);
    let (hub, _rx) = new_hub();
    let sup = common::start(&home, hub.clone());
    assert!(sup.pid(ID).is_some());
    let found = || {
        let mut s = Search::new(vec![Entry {
            ids: vec![ID.into()],
            names: vec!["Unsaved".into()],
        }])
        .unwrap();
        s.closed();
        assert!(matches!(s.phase, Phase::Found { .. }), "{:?}", s.phase);
        s.save(&home).unwrap();
        Finder::start(&home, sup.clone(), Exit::Clean, "test")
    };

    let finder = found();
    let lock = held(&home);
    finder.act(Act::TurnOff);
    let v = finder.view().unwrap();
    assert_eq!(v.kind, Kind::Held);
    assert_eq!(v.title, "Unsaved: Off wasn't saved.");
    assert_eq!(
        v.lines,
        ["Stopped until Hideout closes. Hideout was busy and couldn't save Off, so this app may start again the next time Hideout opens. Choose Turn off in a moment to save it."]
    );
    assert_eq!(
        v.buttons,
        [
            (Act::TurnOff, "Turn off".to_string()),
            (Act::Close, "Close".to_string())
        ]
    );
    finder.act(Act::TurnOff);
    assert!(finder.view().is_some_and(|n| n.seq > v.seq));
    finder.act(Act::Close);
    assert_eq!(finder.view(), None);
    assert_eq!(fact(&hub).as_deref(), Some("busy"));

    let finder = found();
    finder.act(Act::TurnOff);
    assert!(finder.view().is_some());
    drop(lock);
    finder.act(Act::TurnOff);
    assert_eq!(finder.view(), None);
    assert_eq!(fact(&hub), None);
    ends(&sup);

    drop(finder);
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// With two apps in the result the line says so. One saved from elsewhere leaves the result
/// for good, and the shorter result is a new one to say (#1561).
#[test]
fn the_finders_result_drops_an_app_once_its_off_is_saved() {
    use hideout_supervisor::bisect::{Act, Entry, Exit, Phase, Search};
    use hideout_supervisor::finder::Finder;
    let home = home("two");
    install(&home);
    write_app(&home.parent().unwrap().join("second"), OTHER, "Second");
    add(&home, "second", OTHER);
    let (hub, _rx) = new_hub();
    let sup = common::start(&home, hub.clone());
    save(&home, true);
    save_app(&home, OTHER, true);
    let mut s = Search::new(vec![Entry {
        ids: vec![ID.into(), OTHER.into()],
        names: vec!["Unsaved".into(), "Second".into()],
    }])
    .unwrap();
    s.closed();
    assert!(matches!(s.phase, Phase::Found { .. }), "{:?}", s.phase);
    s.save(&home).unwrap();
    let finder = Finder::start(&home, sup.clone(), Exit::Clean, "test");

    let lock = held(&home);
    finder.act(Act::TurnOff);
    let two = finder.view().unwrap();
    assert_eq!(two.title, "Unsaved with Second: Off wasn't saved.");
    assert_eq!(
        two.lines,
        ["Stopped until Hideout closes. Hideout was busy and couldn't save Off, so these apps may start again the next time Hideout opens. Choose Turn off in a moment to save it."]
    );
    drop(lock);

    // Saved from its row.
    sup.turn_off(ID).unwrap();
    let one = finder.view().unwrap();
    assert_eq!(one.title, "Second: Off wasn't saved.");
    assert_eq!(
        one.lines,
        ["Stopped until Hideout closes. Hideout was busy and couldn't save Off, so this app may start again the next time Hideout opens. Choose Turn off in a moment to save it."]
    );
    assert!(one.seq > two.seq);
    assert_eq!(one.said, format!("{} {}", one.title, one.lines[0]));
    // Read again with nothing changed: the same result.
    assert_eq!(finder.view(), Some(one.clone()));

    // Unsaved once more, from its row: no longer this result's.
    save(&home, true);
    let lock = held(&home);
    assert!(sup.turn_off(ID).is_err());
    assert_eq!(finder.view(), Some(one));
    drop(lock);

    // The last one saved: the result goes.
    sup.turn_off(OTHER).unwrap();
    assert_eq!(finder.view(), None);

    drop(finder);
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// A Remove that takes the app off the list and is then refused busy is said as busy (#1553).
#[test]
fn a_remove_refused_busy_is_said_as_busy() {
    let home = home("remove");
    install(&home);
    let (hub, _rx) = new_hub();
    let sup = common::start(&home, hub.clone());
    // On in the file only: the supervisor still holds it off.
    save(&home, true);

    let lock = held(&home);
    assert!(sup.remove(ID, None).is_err());
    // It was the settings file that refused, not the list of apps.
    assert!(!sup.take_list_busy(ID));
    assert_eq!(fact(&hub).as_deref(), Some("busy"));
    drop(lock);
    let reg = Registry::open(&home, true).unwrap();
    assert!(!reg.inventory.modules.contains_key(ID));

    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// Long enough only to end a hung test.
const HUNG: Duration = Duration::from_secs(60);

/// The settings file held as another writer holds it, until `free` is used; and a probe that
/// stops the next writer's wait, before its time starts, until `go` is dropped.
struct Contended {
    free: mpsc::Sender<()>,
    holder: std::thread::JoinHandle<()>,
    /// The name of the waiting writer's thread, once it waits.
    queued: mpsc::Receiver<Option<String>>,
    go: mpsc::Sender<()>,
}

impl Contended {
    fn take(home: &Path) -> Contended {
        let file = home.join("hideout.toml");
        let (taken_tx, taken) = mpsc::channel();
        let (free, freed) = mpsc::channel::<()>();
        let held_file = file.clone();
        let holder = std::thread::spawn(move || {
            hideout_acl::hold_hub_file(&held_file, hideout_acl::HUB_FILE_WAIT, |_| {
                taken_tx.send(()).unwrap();
                let _ = freed.recv_timeout(HUNG);
                Ok::<_, std::io::Error>((None, ()))
            })
            .unwrap();
        });
        taken.recv_timeout(HUNG).unwrap();
        let (queued_tx, queued) = mpsc::channel();
        let (go, gone) = mpsc::channel::<()>();
        let gone = std::sync::Mutex::new(gone);
        hideout_acl::hub_file_probes::on_queued(&file, move || {
            let _ = queued_tx.send(std::thread::current().name().map(String::from));
            let _ = gone.lock().unwrap().recv_timeout(HUNG);
        });
        Contended {
            free,
            holder,
            queued,
            go,
        }
    }

    /// Frees the file, then lets the waiting writer go on.
    fn release(self) {
        self.free.send(()).unwrap();
        self.holder.join().unwrap();
        drop(self.go);
    }
}

/// A [`TurnDone`] and the receiver its answer comes to.
fn answer() -> (TurnDone, mpsc::Receiver<Turned>) {
    let (tx, rx) = mpsc::channel();
    (Box::new(move |_nth, t| tx.send(t).unwrap()), rx)
}

fn on_in_file(home: &Path) -> bool {
    Registry::open(home, true).unwrap().hub.enabled(ID)
}

#[test]
fn a_held_turn_off_from_a_window_says_saving_until_it_is_saved() {
    let home = home("ask-off");
    install(&home);
    let (hub, _rx) = new_hub();
    let sup = common::start(&home, hub.clone());
    save(&home, true);

    let held = Contended::take(&home);
    let (done, answers) = answer();
    assert_eq!(sup.ask_turn_off(ID, done), TurnAsk::Saving);
    assert_eq!(sup.saving(ID), Some(false));
    assert_eq!(fact(&hub).as_deref(), Some("saving"));
    // The saver waits for the file, not the window's call.
    assert_eq!(
        held.queued.recv_timeout(HUNG).unwrap().as_deref(),
        Some("hideout-choices")
    );
    assert!(on_in_file(&home));
    assert!(answers.try_recv().is_err());
    held.release();

    assert_eq!(answers.recv_timeout(HUNG).unwrap(), Turned::Saved);
    assert_eq!(sup.saving(ID), None);
    assert_eq!(fact(&hub), None);
    assert!(!on_in_file(&home));
}

#[test]
fn a_turn_off_held_for_the_whole_wait_is_refused_and_stays_said() {
    let home = home("ask-busy");
    install(&home);
    let (hub, _rx) = new_hub();
    let sup = common::start(&home, hub.clone());
    save(&home, true);

    let held = Contended::take(&home);
    let (done, answers) = answer();
    assert_eq!(sup.ask_turn_off(ID, done), TurnAsk::Saving);
    held.queued.recv_timeout(HUNG).unwrap();
    // The writer's own wait runs out while the file stays held.
    drop(held.go);
    assert!(matches!(
        answers.recv_timeout(HUNG).unwrap(),
        Turned::Refused { busy: true, .. }
    ));
    assert_eq!(sup.saving(ID), None);
    assert_eq!(fact(&hub).as_deref(), Some("busy"));
    assert!(on_in_file(&home));
    held.free.send(()).unwrap();
    held.holder.join().unwrap();
}

#[test]
fn a_turn_off_after_a_waiting_turn_on_wins_and_nothing_starts() {
    let home = home("ask-order");
    install(&home);
    let (hub, _rx) = new_hub();
    let sup = common::start(&home, hub.clone());

    let held = Contended::take(&home);
    // What holds when the waiting Turn on is answered, before the Off behind it runs.
    let (tx, first) = mpsc::channel();
    let (seen, said) = (Supervisor::clone(&sup), hub.clone());
    let done: TurnDone = Box::new(move |_nth, t| {
        tx.send((t, seen.pid(ID).is_some(), fact(&said))).unwrap();
    });
    assert_eq!(sup.ask_turn_on(ID, done), TurnAsk::Saving);
    assert_eq!(sup.saving(ID), Some(true));
    held.queued.recv_timeout(HUNG).unwrap();
    assert!(!on_in_file(&home));
    assert!(sup.pid(ID).is_none());
    let (done, second) = answer();
    assert_eq!(sup.ask_turn_off(ID, done), TurnAsk::Saving);
    assert_eq!(fact(&hub).as_deref(), Some("saving"));
    // No other route starts it either, and none of these waits behind the saver.
    assert!(sup.off_pending(ID));
    assert_eq!(sup.start_after_hand_over(ID), None);
    assert_eq!(sup.begin_hand_over(ID), Err(OFF_PENDING.to_string()));
    assert!(!sup.end_hand_over(ID, true));
    assert!(sup.pid(ID).is_none());
    held.release();

    assert_eq!(
        first.recv_timeout(HUNG).unwrap(),
        (Turned::Superseded, false, Some("saving".into()))
    );
    assert_eq!(second.recv_timeout(HUNG).unwrap(), Turned::Saved);
    assert!(sup.pid(ID).is_none());
    assert_eq!(fact(&hub), None);
    assert!(!on_in_file(&home));
    // The app can start: a plain Turn on does.
    assert!(!sup.off_pending(ID));
    sup.turn_on(ID).unwrap();
    assert!(sup.pid(ID).is_some());
}

/// A launch that comes while a Turn off waits to be saved, before the policy was told of it:
/// nothing starts, and the app is said to be saving, not Off.
#[test]
fn a_launch_while_a_turn_off_waits_says_saving_not_off() {
    let home = home("launch-wait");
    install(&home);
    write_app(&home.parent().unwrap().join("second"), OTHER, "Second");
    add(&home, "second", OTHER);
    save(&home, true);
    save_app(&home, OTHER, true);
    let (hub, _rx) = new_hub();
    let sup = common::start(&home, hub.clone());
    assert!(sup.pid(ID).is_some());

    let held = Contended::take(&home);
    let (done, other) = answer();
    assert_eq!(sup.ask_turn_off(OTHER, done), TurnAsk::Saving);
    held.queued.recv_timeout(HUNG).unwrap();
    // This Turn off waits for the saver, so the policy hasn't heard of it.
    let off = Supervisor::clone(&sup);
    let off = std::thread::spawn(move || off.turn_off(ID));
    let end = Instant::now() + HUNG;
    while !sup.off_pending(ID) {
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    assert_eq!(fact(&hub), None);

    // A crash, then Start again at once, before the restart's own timer: a launch on this
    // thread.
    sup.feed(Ev::Fault { id: ID.into() });
    sup.start_again(ID);
    assert_eq!(fact(&hub).as_deref(), Some("saving"));
    // The crashed copy goes and no new one came.
    ends(&sup);
    assert!(on_in_file(&home));
    held.release();

    assert_eq!(other.recv_timeout(HUNG).unwrap(), Turned::Saved);
    off.join().unwrap().unwrap();
    assert_eq!(fact(&hub), None);
    assert!(!on_in_file(&home));
    assert!(sup.pid(ID).is_none());
}

/// A pending Off whose save has not begun: it waits behind another app's held Turn off. The
/// app is saved as on and needs the user's OK, so a Turn on of it is refused.
struct Behind {
    home: PathBuf,
    hub: Hub,
    sup: common::Reaped,
    held: Contended,
    other: mpsc::Receiver<Turned>,
    off: mpsc::Receiver<Turned>,
    _rx: mpsc::Receiver<Out>,
}

fn off_behind(name: &str) -> Behind {
    let home = home(name);
    install(&home);
    write_app(&home.parent().unwrap().join("second"), OTHER, "Second");
    add(&home, "second", OTHER);
    let (hub, _rx) = new_hub();
    let sup = common::start(&home, hub.clone());
    save(&home, true);
    save_app(&home, OTHER, true);
    Inventory::update(&home.join("inventory.json"), |inv| {
        let m = inv.modules.get_mut(ID).unwrap();
        m.pending_permissions.push("net".into());
    })
    .unwrap();

    let held = Contended::take(&home);
    let (done, other) = answer();
    assert_eq!(sup.ask_turn_off(OTHER, done), TurnAsk::Saving);
    held.queued.recv_timeout(HUNG).unwrap();
    let (done, off) = answer();
    assert_eq!(sup.ask_turn_off(ID, done), TurnAsk::Saving);
    assert_eq!(fact(&hub).as_deref(), Some("saving"));
    Behind {
        home,
        hub,
        sup,
        held,
        other,
        off,
        _rx,
    }
}

/// A pending Off, then a Turn on that is refused: the row stops saying "Saving…".
fn off_left_unsaved(home: &Path, hub: &Hub, sup: &Supervisor) {
    assert_eq!(sup.saving(ID), None);
    assert!(!sup.off_pending(ID));
    assert_eq!(fact(hub).as_deref(), Some("unsaved"));
    assert!(sup.pid(ID).is_none());
    assert!(on_in_file(home));
}

#[test]
fn a_refused_waiting_turn_on_ends_the_saving_an_off_left() {
    let b = off_behind("ask-refused");
    let (done, on) = answer();
    assert_eq!(b.sup.ask_turn_on(ID, done), TurnAsk::Saving);
    b.held.release();
    assert_eq!(b.other.recv_timeout(HUNG).unwrap(), Turned::Saved);
    assert_eq!(b.off.recv_timeout(HUNG).unwrap(), Turned::Superseded);
    assert!(matches!(
        on.recv_timeout(HUNG).unwrap(),
        Turned::Refused { busy: false, .. }
    ));
    off_left_unsaved(&b.home, &b.hub, &b.sup);
}

#[test]
fn a_refused_turn_on_ends_the_saving_an_off_left() {
    let b = off_behind("turn-refused");
    let on = Supervisor::clone(&b.sup);
    let on = std::thread::spawn(move || on.turn_on(ID));
    // It is the latest choice before the Off's save can begin.
    let end = Instant::now() + HUNG;
    while b.sup.latest_choice(ID) < 2 {
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    b.held.release();
    assert_eq!(b.other.recv_timeout(HUNG).unwrap(), Turned::Saved);
    assert_eq!(b.off.recv_timeout(HUNG).unwrap(), Turned::Superseded);
    assert!(on.join().unwrap().is_err());
    off_left_unsaved(&b.home, &b.hub, &b.sup);
}
