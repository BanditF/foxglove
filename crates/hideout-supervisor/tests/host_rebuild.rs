// SPDX-License-Identifier: MIT
//! A rebuild that restarts an app (a dev folder's `rebuilt`) restarts the programs its page kept
//! running, after the app and through the same check, and leaves a stopped one stopped. While
//! the new build waits to start, a press starts nothing. Window-free: the app and its program
//! are copies of the crate's probe in a listed dev folder, started without a window, each
//! ending by itself within 60 s and ended here by its job or its pid.
#![cfg(windows)]
// It turns on developer mode from the environment, which only a build with `lab-switches`
// reads.
#![cfg(feature = "lab-switches")]

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hideout_contract::messages::{LaunchBy, LaunchState};
use hideout_registry::Registry;
use hideout_router::server::{folder_suffix, Hub};
use hideout_router::{Router, Settings};
use hideout_supervisor::driver::Supervisor;
use hideout_supervisor::policy::Ev;
use hideout_supervisor::sha256_file;
use hideout_supervisor::win::Process;
use scratch::Scratch;

const PROBE: &str = env!("CARGO_BIN_EXE_hideout-ac-probe");
const NOW: &str = "2026-12-04T10:00:00Z";
const ID: &str = "example.kept-dev";
const WAIT: Duration = Duration::from_secs(30);

#[test]
fn a_rebuild_restarts_a_running_entry_after_the_app_and_not_a_stopped_one() {
    let out = Scratch::new("hideout-host-rebuild", "out");
    let exe = out.join("kept.exe");
    std::fs::copy(PROBE, &exe).unwrap();
    let run = exe.display().to_string().replace('\\', "/");
    let manifest = Scratch::new("hideout-host-rebuild", "manifest");
    std::fs::write(
        manifest.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"Kept\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
             family = \"third-party\"\nhub = \"1.14\"\nrun = ['{run}', '--hosted', '-', 'wait']\n\
             api = {{ foxglove = \"1.0\" }}\npermissions = [\"hub.notify\"]\n\
             [activation]\non = [\"call\"]\n\
\
             [[launch]]\nid = \"web\"\nhosted = true\nrun = ['{run}', '--hosted', '-', 'wait']\n\
             [[launch]]\nid = \"other\"\nhosted = true\nrun = ['{run}', '--hosted', '-', 'wait']\n"
        ),
    )
    .unwrap();
    let home = Scratch::new("hideout-host-rebuild", "home");
    std::env::set_var("HIDEOUT_CONFIG_DIR", home.as_os_str());
    std::env::set_var("HIDEOUT_DEV_MODE", "1");
    let mut reg = Registry::open(&home, true).unwrap();
    reg.register_adopted(&manifest, NOW, &|_, _| Ok(()))
        .unwrap();
    reg.add_dev_folder(&out.display().to_string()).unwrap();
    let list = reg.permission_list(ID).unwrap();
    let all: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
    reg.approve_listed(ID, list.code(), &all, &[], NOW, "dialog", false)
        .unwrap();
    reg.set_enabled(ID, true).unwrap();
    drop(reg);

    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.load_registry(&Registry::open_from_env(&home).unwrap());
    let _ = router.watch_facts(vec![String::new()]);
    let (events, rx) = mpsc::channel();
    std::mem::forget(rx);
    let h = Hub::new(router, events);
    h.set_folder_suffix(&folder_suffix(&home));
    let sup = Supervisor::start(&home, h.clone());
    let (tx, woken) = mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    sup.set_host_waker(Arc::new(move || {
        let _ = tx.lock().unwrap().send(());
    }));
    let until = |done: &dyn Fn() -> bool| {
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
    };
    let state = |entry: &str| sup.host_view(ID, entry).state;
    // The app runs (as the policy has it), and one of its programs.
    sup.feed(Ev::Known {
        id: ID.into(),
        name: "Kept".into(),
        enabled: true,
        at_enable: true,
        previous: None,
    });
    sup.feed(Ev::Started {
        id: ID.into(),
        instance: 1,
    });
    sup.feed(Ev::Ready { id: ID.into() });
    assert_eq!(sup.host_start(ID, "web", LaunchBy::You), Ok(()));
    assert!(until(&|| state("web") == LaunchState::Running));

    // A new build: the running copy's file is moved aside, as a dev build does, and the new
    // bytes take its name.
    let aside = out.join("kept.old");
    std::fs::rename(&exe, &aside).unwrap();
    let mut bytes = std::fs::read(&aside).unwrap();
    bytes.extend_from_slice(b"build 2");
    std::fs::write(&exe, bytes).unwrap();
    let sha = sha256_file(&exe).unwrap();
    sup.rebuilt(ID, &sha);
    // Stopped for the new build's files; the app is asked to exit.
    assert_eq!(state("web"), LaunchState::Stopped);
    // While the new build waits to start, a press starts nothing.
    assert_eq!(
        sup.host_start(ID, "other", LaunchBy::You),
        Err("A new build is waiting. Restart it in Apps, then try again.".into())
    );
    // The app ends; the new build starts, then the program that ran.
    sup.feed(Ev::Exited {
        id: ID.into(),
        instance: 1,
        code: 0,
    });
    assert!(until(&|| state("web") == LaunchState::Running));
    assert_eq!(sup.host_view(ID, "web").by, LaunchBy::Hideout);
    assert_eq!(state("other"), LaunchState::Stopped);

    // Everything started here ends here.
    sup.host_stop(ID, "web");
    assert!(sup.host_wait_stopped(ID, "web", WAIT));
    if let Some(pid) = sup.pid(ID) {
        if let Ok(p) = Process::open(pid) {
            p.kill(1);
        }
    }
    drop(sup);
}
