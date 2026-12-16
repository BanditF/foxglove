// SPDX-License-Identifier: MIT
//! Programs an app's page keeps running (§4.11, `hosted`, v1.37), through the real driver: the
//! start and its checks, what the program gets (environment, handles, input, working folder),
//! its output, its end, and what ends it. Window-free: the programs are copies of the crate's
//! own probe, started without a window, each ending by itself within 60 s and ended here by
//! its job or by its pid. Temporary hub folders only.
#![cfg(windows)]

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hideout_contract::messages::{LaunchBy, LaunchState};
use hideout_registry::Registry;
use hideout_router::server::Hub;
use hideout_router::{Router, Settings};
use hideout_supervisor::driver::Supervisor;
use hideout_supervisor::host::{FILE_CAP, RING_LINES};
use hideout_supervisor::policy::Ev;
use hideout_supervisor::win::Process;
use scratch::Scratch;
use serde_json::Value;

const PROBE: &str = env!("CARGO_BIN_EXE_hideout-ac-probe");
const NOW: &str = "2026-12-04T10:00:00Z";
const ID: &str = "example.kept";
const WAIT: Duration = Duration::from_secs(30);

struct App {
    _dir: Scratch,
    home: PathBuf,
    /// The app's folder: its manifest, and its program under `bin`.
    folder: PathBuf,
    exe: PathBuf,
    report: PathBuf,
}

/// An added app at `<folder>\bin\<program>` with its manifest in `<folder>`, allowed and on:
/// `web` reports what it got, `fails` exits 3, `tree` starts a child, `burst` writes 2 MiB,
/// `page` is a `launch` button's entry, not kept.
fn app(tag: &str, program: &str) -> App {
    let dir = Scratch::new("hideout-host", tag);
    let folder = dir.join("app");
    let exe = folder.join("bin").join(program);
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::copy(PROBE, &exe).unwrap();
    let report = dir.join("report.txt");
    let run = exe.display().to_string().replace('\\', "/");
    let rep = report.display().to_string().replace('\\', "/");
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"Kept\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
             family = \"third-party\"\nhub = \"1.14\"\n\
             run = ['{run}', '--hosted', '{rep}', 'wait']\n\
             api = {{ foxglove = \"1.0\" }}\npermissions = [\"hub.notify\"]\n\
             [activation]\non = [\"call\"]\n\
\
             [[launch]]\nid = \"web\"\nlabel = \"Web page\"\nhosted = true\n\
             address = \"http://127.0.0.1:43000/\"\n\
             run = ['{run}', '--hosted', '{rep}', 'report']\n\
             [[launch]]\nid = \"fails\"\nhosted = true\nrun = ['{run}', '--hosted', '-', 'exit', '3']\n\
             [[launch]]\nid = \"tree\"\nhosted = true\nrun = ['{run}', '--hosted', '-', 'child']\n\
             [[launch]]\nid = \"burst\"\nhosted = true\nrun = ['{run}', '--hosted', '-', 'burst']\n\
             [[launch]]\nid = \"page\"\nrun = ['{run}', '--hosted', '-', 'exit', '0']\n"
        ),
    )
    .unwrap();
    let home = dir.join("home");
    let mut reg = Registry::open(&home, false).unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    let list = reg.permission_list(ID).unwrap();
    let all: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
    reg.approve_listed(ID, list.code(), &all, &[], NOW, "dialog", false)
        .unwrap();
    reg.set_enabled(ID, true).unwrap();
    App {
        _dir: dir,
        home,
        folder,
        exe,
        report,
    }
}

fn hub(safe_mode: bool) -> Hub {
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    let _ = router.watch_facts(vec![String::new()]);
    if safe_mode {
        let _ = router.set_safe_mode(true);
    }
    let (events, rx) = mpsc::channel();
    std::mem::forget(rx);
    Hub::new(router, events)
}

/// A supervisor of `a`'s hub folder, and what its waker says.
fn supervisor(a: &App, h: &Hub) -> (Supervisor, Receiver<()>) {
    let sup = Supervisor::start(&a.home, h.clone());
    let (tx, rx) = mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    sup.set_host_waker(Arc::new(move || {
        let _ = tx.lock().unwrap().send(());
    }));
    (sup, rx)
}

/// Waits, on the waker, until `done` holds; whether it did within [`WAIT`].
fn until(woken: &Receiver<()>, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + WAIT;
    loop {
        if done() {
            return true;
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() || woken.recv_timeout(left).is_err() {
            return done();
        }
    }
}

fn fact(h: &Hub, entry: &str) -> Value {
    h.read(|r| r.fact(&format!("module.{ID}.launch.{entry}")).cloned())
        .unwrap_or(Value::Null)
}

fn running(sup: &Supervisor, entry: &str) -> bool {
    sup.host_view(ID, entry).state == LaunchState::Running
}

fn stopped(sup: &Supervisor, entry: &str) -> bool {
    sup.host_view(ID, entry).state == LaunchState::Stopped
}

#[test]
fn a_start_runs_with_nothing_of_the_hubs_and_its_output_is_kept() {
    let a = app("start", "web.exe");
    let h = hub(false);
    let (sup, woken) = supervisor(&a, &h);
    // What the hub hands its modules, and another of the hub's values, are in this process's
    // environment too.
    std::env::set_var("HIDEOUT_TOKEN", "not for it");
    std::env::set_var("HIDEOUT_HOST_TEST_OTHER", "not for it either");
    assert_eq!(sup.host_start(ID, "web", LaunchBy::You), Ok(()));
    let said = until(&woken, || {
        sup.host_log(ID, "web")
            .iter()
            .any(|l| l == "and on its error output")
    });
    assert!(
        said,
        "{:?} {:?} {:?}",
        sup.host_view(ID, "web"),
        sup.host_log(ID, "web"),
        std::fs::read_to_string(&a.report)
    );
    // The row's state is published after the program runs: wait for the published value.
    assert!(until(&woken, || fact(&h, "web")["state"] == "running"));
    let view = sup.host_view(ID, "web");
    assert_eq!(view.state, LaunchState::Running);
    assert!(view.words.starts_with("Running since "), "{}", view.words);
    assert!(!view.words.contains("started with Hideout"));
    assert!(view.has_log);
    let f = fact(&h, "web");
    assert_eq!(f["state"], "running");
    assert_eq!(f["by"], "you");
    assert_eq!(f["exit"], Value::Null);
    // The report was written before the lines.
    let report = std::fs::read_to_string(&a.report).unwrap();
    let lines: Vec<&str> = report.lines().collect();
    assert_eq!(lines.last(), Some(&"done"), "{report}");
    assert!(!lines.iter().any(|l| l.starts_with("env ")), "{report}");
    let output = lines
        .iter()
        .find_map(|l| l.strip_prefix("output "))
        .unwrap();
    let input = lines
        .iter()
        .find_map(|l| l.strip_prefix("input-handle "))
        .unwrap();
    let mut inherits: Vec<&str> = lines
        .iter()
        .filter_map(|l| l.strip_prefix("inherits "))
        .collect();
    inherits.sort();
    let mut pipes = vec![output, input];
    pipes.sort();
    assert_eq!(inherits, pipes, "only the two pipe ends: {report}");
    assert!(lines.contains(&"input true 0"), "{report}");
    let cwd = lines.iter().find_map(|l| l.strip_prefix("cwd ")).unwrap();
    assert!(
        Path::new(cwd).ends_with(a.folder.strip_prefix(a.folder.parent().unwrap()).unwrap()),
        "the app's folder, not {cwd}"
    );
    // The log file has the same lines.
    let file = std::fs::read_to_string(sup.host_log_path(ID, "web")).unwrap();
    assert!(file.contains("hello from the probe\n"), "{file}");
    // Stop.
    sup.host_stop(ID, "web");
    assert!(sup.host_wait_stopped(ID, "web", WAIT));
    let view = sup.host_view(ID, "web");
    assert!(view.words.starts_with("Stopped at "), "{}", view.words);
    assert!(!view.words.contains("exit code"));
    assert_eq!((view.exit, view.attention), (None, false));
    let f = fact(&h, "web");
    assert_eq!(
        (f["state"].as_str(), &f["exit"]),
        (Some("stopped"), &Value::Null)
    );
    assert_eq!(
        sup.take_host_said(),
        [
            "Web page running".to_string(),
            "Web page stopped".to_string()
        ]
    );
    // Nothing is left running for it.
    assert_eq!(sup.host_threads(), 0);
}

/// A stop is not done until its end is published: while the hub cannot take the fact, the
/// wait for the end does not return, and when it does the fact and the said line are there.
#[test]
fn a_wait_for_the_end_returns_after_the_state_is_published() {
    let a = app("ordering", "web.exe");
    let h = hub(false);
    let (sup, woken) = supervisor(&a, &h);
    assert_eq!(sup.host_start(ID, "web", LaunchBy::You), Ok(()));
    assert!(until(&woken, || fact(&h, "web")["state"] == "running"));
    // Hold the hub, so that the end cannot be published yet.
    let (held_tx, held_rx) = mpsc::channel();
    let (free_tx, free_rx) = mpsc::channel::<()>();
    let hold = {
        let h = h.clone();
        std::thread::spawn(move || {
            h.read(|_| {
                held_tx.send(()).unwrap();
                let _ = free_rx.recv_timeout(WAIT);
            })
        })
    };
    held_rx.recv_timeout(WAIT).unwrap();
    sup.host_stop(ID, "web");
    assert!(
        !sup.host_wait_stopped(ID, "web", Duration::from_millis(1500)),
        "the wait ended before the end was published"
    );
    free_tx.send(()).unwrap();
    hold.join().unwrap();
    assert!(sup.host_wait_stopped(ID, "web", WAIT));
    assert_eq!(fact(&h, "web")["state"], "stopped");
    assert_eq!(
        sup.take_host_said().last().map(String::as_str),
        Some("Web page stopped")
    );
}

#[test]
fn an_exit_code_is_on_the_row_and_in_the_fact() {
    let a = app("exit", "web.exe");
    let h = hub(false);
    let (sup, woken) = supervisor(&a, &h);
    assert_eq!(sup.host_start(ID, "fails", LaunchBy::You), Ok(()));
    assert!(until(&woken, || fact(&h, "fails")["state"] == "stopped"));
    let view = sup.host_view(ID, "fails");
    assert_eq!((view.exit, view.attention), (Some(3), true));
    assert!(view
        .words
        .ends_with("exit code 3. Show the log to see why, then press Start."));
    assert_eq!(fact(&h, "fails")["exit"], 3);
    assert_eq!(
        sup.take_host_said().last().map(String::as_str),
        Some("Program stopped with exit code 3")
    );
    assert_eq!(sup.host_threads(), 0);
}

#[test]
fn stop_ends_what_the_program_started_too() {
    let a = app("tree", "web.exe");
    let h = hub(false);
    let (sup, woken) = supervisor(&a, &h);
    assert_eq!(sup.host_start(ID, "tree", LaunchBy::You), Ok(()));
    let mut pid = None;
    assert!(until(&woken, || {
        pid = sup
            .host_log(ID, "tree")
            .iter()
            .find_map(|l| l.strip_prefix("child ")?.parse::<u32>().ok());
        pid.is_some()
    }));
    let child = Process::open(pid.unwrap()).expect("the child runs");
    assert!(child.running());
    // What a kept program starts counts as its app's for the caller checks.
    assert!(sup.process_in_module_job(&child));
    let me = Process::open(std::process::id()).unwrap();
    assert!(!sup.process_in_module_job(&me));
    sup.host_stop(ID, "tree");
    assert!(sup.host_wait_stopped(ID, "tree", WAIT));
    assert!(child.ended_within(10_000), "the child outlived Stop");
    assert_eq!(sup.host_threads(), 0);
}

#[test]
fn a_second_press_is_the_same_start() {
    let a = app("twice", "web.exe");
    let h = hub(false);
    let (sup, _woken) = supervisor(&a, &h);
    assert_eq!(sup.host_start(ID, "web", LaunchBy::You), Ok(()));
    assert_eq!(sup.host_start(ID, "web", LaunchBy::You), Ok(()));
    // One program: its two threads.
    assert_eq!(sup.host_threads(), 2);
    sup.host_stop(ID, "web");
    assert!(sup.host_wait_stopped(ID, "web", WAIT));
    assert_eq!(sup.host_threads(), 0);
}

#[test]
fn restart_checks_the_program_again() {
    let a = app("restart", "web.exe");
    let h = hub(false);
    let (sup, woken) = supervisor(&a, &h);
    assert_eq!(sup.host_start(ID, "web", LaunchBy::You), Ok(()));
    assert!(until(&woken, || running(&sup, "web")));
    // Restart with the same file: it runs again.
    assert_eq!(sup.host_restart(ID, "web"), Ok(()));
    assert!(running(&sup, "web"));
    // Other bytes in the allowed file (a running program's file can't change): the restart
    // starts nothing.
    sup.host_stop(ID, "web");
    assert!(sup.host_wait_stopped(ID, "web", WAIT));
    let mut bytes = std::fs::read(&a.exe).unwrap();
    bytes.extend_from_slice(b"changed since the Allow");
    std::fs::write(&a.exe, bytes).unwrap();
    let refused = sup.host_restart(ID, "web");
    assert!(refused.is_err(), "{refused:?}");
    let view = sup.host_view(ID, "web");
    assert_eq!(view.state, LaunchState::Stopped);
    assert_eq!(view.refusal.as_deref(), refused.err().as_deref());
    assert_eq!(fact(&h, "web")["state"], "stopped");
    assert_eq!(sup.host_threads(), 0);
}

#[test]
fn nothing_starts_when_a_check_says_no() {
    let a = app("refused", "web.exe");
    let h = hub(false);
    let (sup, _woken) = supervisor(&a, &h);
    // Not a kept entry, and no such entry.
    for entry in ["page", "other"] {
        assert_eq!(
            sup.host_start(ID, entry, LaunchBy::You),
            Err("Update the app, then try again.".into())
        );
        assert_eq!(fact(&h, entry), Value::Null);
    }
    // Lab control.
    sup.set_host_gate(Arc::new(|| true));
    assert_eq!(
        sup.host_start(ID, "web", LaunchBy::You),
        Err("Hideout is under lab control, so it starts nothing from here.".into())
    );
    sup.set_host_gate(Arc::new(|| false));
    // Off, as the policy has it.
    sup.feed(Ev::Known {
        id: ID.into(),
        name: "Kept".into(),
        enabled: false,
        at_enable: false,
        previous: None,
    });
    let off = "The app is off. Turn it on, then try again.";
    assert_eq!(sup.host_start(ID, "web", LaunchBy::You), Err(off.into()));
    // Off, as saved.
    sup.feed(Ev::Known {
        id: ID.into(),
        name: "Kept".into(),
        enabled: true,
        at_enable: false,
        previous: None,
    });
    Registry::open(&a.home, false)
        .unwrap()
        .set_enabled(ID, false)
        .unwrap();
    assert_eq!(sup.host_start(ID, "web", LaunchBy::You), Err(off.into()));
    // Removed.
    Registry::open(&a.home, false).unwrap().remove(ID).unwrap();
    assert_eq!(
        sup.host_start(ID, "web", LaunchBy::You),
        Err("The app was removed. Add it again to use this.".into())
    );
    assert_eq!(sup.host_threads(), 0);
    assert!(!std::fs::exists(&a.report).unwrap(), "something ran");
}

#[test]
fn safe_mode_starts_nothing_from_a_page_or_at_start() {
    let a = app("safe", "web.exe");
    Registry::open(&a.home, false)
        .unwrap()
        .set_start_with_hideout(ID, "web", true)
        .unwrap();
    let h = hub(true);
    let (sup, _woken) = supervisor(&a, &h);
    sup.host_at_start();
    assert_eq!(fact(&h, "web"), Value::Null);
    assert_eq!(
        sup.host_start(ID, "web", LaunchBy::You),
        Err("Safe mode is on. Press Start normally in the Apps page.".into())
    );
    assert!(!std::fs::exists(&a.report).unwrap(), "something ran");
}

#[test]
fn an_ok_for_one_run_starts_no_kept_program() {
    // A script runner's file name: its OK is for one run.
    let a = app("one-run", "python.exe");
    let h = hub(false);
    let (sup, _woken) = supervisor(&a, &h);
    assert_eq!(
        sup.host_start(ID, "web", LaunchBy::You),
        Err("Hideout can't start this one. Start it yourself.".into())
    );
    assert!(!std::fs::exists(&a.report).unwrap(), "something ran");
}

#[test]
fn the_switch_starts_an_entry_with_hideout_and_only_that_one() {
    let a = app("switch", "web.exe");
    Registry::open(&a.home, false)
        .unwrap()
        .set_start_with_hideout(ID, "web", true)
        .unwrap();
    let h = hub(false);
    let (sup, woken) = supervisor(&a, &h);
    sup.host_at_start();
    assert!(until(&woken, || running(&sup, "web")));
    let view = sup.host_view(ID, "web");
    assert_eq!(view.by, LaunchBy::Hideout);
    assert!(
        view.words.ends_with(" \u{b7} started with Hideout"),
        "{}",
        view.words
    );
    assert_eq!(fact(&h, "web")["by"], "hideout");
    // The switch of another entry is off: nothing of it.
    for entry in ["fails", "tree", "burst"] {
        assert_eq!(fact(&h, entry), Value::Null);
        assert_eq!(sup.host_view(ID, entry).words, "Stopped");
    }
    sup.host_stop(ID, "web");
    assert!(sup.host_wait_stopped(ID, "web", WAIT));
}

#[test]
fn a_switch_is_a_wish_the_start_checks() {
    let a = app("wish", "web.exe");
    let mut reg = Registry::open(&a.home, false).unwrap();
    reg.set_start_with_hideout(ID, "web", true).unwrap();
    // Set while the app was on; off now.
    reg.set_enabled(ID, false).unwrap();
    let h = hub(false);
    let (sup, _woken) = supervisor(&a, &h);
    sup.host_at_start();
    assert_eq!(sup.host_view(ID, "web").state, LaunchState::Stopped);
    assert!(sup.host_view(ID, "web").refusal.is_some());
    assert!(!std::fs::exists(&a.report).unwrap(), "something ran");
}

#[test]
fn turning_the_app_off_or_removing_it_ends_its_programs() {
    let a = app("off", "web.exe");
    let h = hub(false);
    let (sup, woken) = supervisor(&a, &h);
    sup.feed(Ev::Known {
        id: ID.into(),
        name: "Kept".into(),
        enabled: true,
        at_enable: false,
        previous: None,
    });
    assert_eq!(sup.host_start(ID, "web", LaunchBy::You), Ok(()));
    assert!(until(&woken, || running(&sup, "web")));
    sup.feed(Ev::Disable { id: ID.into() });
    assert!(sup.host_wait_stopped(ID, "web", WAIT));
    let view = sup.host_view(ID, "web");
    assert!(view.off);
    assert_eq!(
        view.words,
        "Stopped because Kept is off. Turn it on in Apps, then press Start."
    );
    // Started by a hub that never saw it off; then removed.
    drop(sup);
    let (sup, woken) = supervisor(&a, &h);
    assert_eq!(sup.host_start(ID, "web", LaunchBy::You), Ok(()));
    assert!(until(&woken, || running(&sup, "web")));
    sup.remove(ID, None).unwrap();
    assert!(stopped(&sup, "web"));
    assert_eq!(fact(&h, "web"), Value::Null);
    assert_eq!(sup.host_threads(), 0);
}

#[test]
fn a_burst_of_output_keeps_the_ring_and_the_file_at_their_caps() {
    let a = app("burst", "web.exe");
    let h = hub(false);
    let (sup, woken) = supervisor(&a, &h);
    assert_eq!(sup.host_start(ID, "burst", LaunchBy::You), Ok(()));
    assert!(until(&woken, || fact(&h, "burst")["state"] == "stopped"));
    assert_eq!(sup.host_view(ID, "burst").exit, Some(0));
    let lines = sup.host_log(ID, "burst");
    assert_eq!(lines.len(), RING_LINES);
    assert!(lines.iter().all(|l| l.len() == 1023 && l.starts_with('z')));
    assert_eq!(sup.host_log_serial(ID, "burst"), 2048 + 2);
    let path = sup.host_log_path(ID, "burst");
    assert!(std::fs::metadata(&path).unwrap().len() <= FILE_CAP);
    let mut earlier = path.into_os_string();
    earlier.push(".1");
    assert!(std::fs::metadata(earlier).unwrap().len() <= FILE_CAP);
    assert_eq!(sup.host_threads(), 0);
}

#[test]
fn a_hosted_entrys_launch_button_starts_it_kept() {
    let a = app("button", "web.exe");
    let h = hub(false);
    let (sup, woken) = supervisor(&a, &h);
    assert_eq!(sup.launch_declared(ID, "web"), Ok(()));
    assert!(until(&woken, || running(&sup, "web")));
    sup.host_stop(ID, "web");
    assert!(sup.host_wait_stopped(ID, "web", WAIT));
    assert_eq!(sup.host_threads(), 0);
}
