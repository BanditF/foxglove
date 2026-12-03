// SPDX-License-Identifier: MIT
//! #1705: the Turn off that tells its caller when nothing of the app runs, for giving an app
//! back to run on its own. Windowless: a developer-mode `ping.exe` app saved as on.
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
use std::time::Duration;

use hideout_registry::Registry;
use hideout_router::server::Hub;
use hideout_router::{Out, Router, Settings};
use hideout_supervisor::driver::Supervisor;

const ID: &str = "example.side.giveback";

/// A hub folder for the test `name` with one app in it, saved as on.
fn home(name: &str) -> PathBuf {
    std::env::set_var("HIDEOUT_DEV_UNSIGNED", "1");
    let base =
        crate::scratch::temp_dir().join(format!("hideout-giveback-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let folder = base.join("src");
    std::fs::create_dir_all(&folder).unwrap();
    let windir = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    std::fs::copy(
        Path::new(&windir).join("System32").join("PING.EXE"),
        folder.join("ping.exe"),
    )
    .unwrap();
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"Giveback\"\nversion = \"0.1.0\"\nkind = \"service\"\n\
             family = \"third-party\"\nhub = \"1.0\"\nvisibility = \"private\"\n\
             run = [\"ping.exe\", \"-n\", \"60\", \"127.0.0.1\"]\n"
        ),
    )
    .unwrap();
    let home = base.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut reg = Registry::open(&home, true).unwrap();
    reg.install(&folder, "2026-12-03T00:00:00Z", &|_, _| Ok(()))
        .unwrap();
    reg.set_enabled(ID, true).unwrap();
    home
}

fn new_hub() -> (Hub, mpsc::Receiver<Out>) {
    let router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    let (events, rx) = mpsc::channel();
    (Hub::new(router, events), rx)
}

fn saved_on(home: &Path) -> bool {
    Registry::open(home, true).unwrap().hub.enabled(ID)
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

/// What `turn_off_then` runs, and the end that hears it: what ran when it did.
fn waiter(sup: &Supervisor) -> (Box<dyn FnOnce() + Send>, mpsc::Receiver<Option<u32>>) {
    let (tx, rx) = mpsc::channel();
    let sup = sup.clone();
    let then = Box::new(move || {
        let _ = tx.send(sup.pid(ID));
    });
    (then, rx)
}

#[test]
fn it_hears_once_the_running_app_has_exited() {
    let home = home("running");
    let (hub, _rx) = new_hub();
    let sup = common::start(&home, hub);
    assert!(sup.pid(ID).is_some());
    let (then, heard) = waiter(&sup);
    sup.turn_off_then(ID, then).unwrap();
    assert!(!saved_on(&home));
    let running = heard.recv_timeout(Duration::from_secs(30)).expect("heard");
    assert_eq!(running, None, "told only once nothing runs");
    assert!(heard.try_recv().is_err(), "told once");
}

#[test]
fn it_hears_at_once_when_nothing_runs() {
    let home = home("idle");
    let (hub, _rx) = new_hub();
    let sup = common::start_beside(&home, hub, &|_| true);
    assert_eq!(sup.pid(ID), None);
    let (then, heard) = waiter(&sup);
    sup.turn_off_then(ID, then).unwrap();
    assert_eq!(heard.try_recv(), Ok(None));
    assert!(!saved_on(&home));
}

#[test]
fn an_off_that_cannot_be_saved_stops_nothing() {
    let home = home("busy");
    let (hub, _rx) = new_hub();
    let sup = common::start(&home, hub);
    let pid = sup.pid(ID).expect("running");
    let lock = held(&home);
    let (then, heard) = waiter(&sup);
    assert!(sup.turn_off_then(ID, then).is_err());
    drop(lock);
    assert_eq!(sup.pid(ID), Some(pid), "left running");
    assert!(saved_on(&home));
    assert!(heard.try_recv().is_err(), "never told");
}
