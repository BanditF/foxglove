// SPDX-License-Identifier: MIT
//! #1703: the startup pass beside an app's standalone copy. Windowless: a developer-mode
//! `ping.exe` app saved as on; the copy is only a closure.
#![cfg(windows)]
// It turns on developer mode from the environment, which only a build with `lab-switches`
// reads.
#![cfg(feature = "lab-switches")]

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

mod common;

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use hideout_registry::Registry;
use hideout_router::server::Hub;
use hideout_router::{Out, Router, Settings};

const ID: &str = "example.side.beside";

/// A hub folder for the test `name` with one app in it, saved as on.
fn home(name: &str) -> PathBuf {
    std::env::set_var("HIDEOUT_DEV_UNSIGNED", "1");
    let base =
        crate::scratch::temp_dir().join(format!("hideout-beside-{name}-{}", std::process::id()));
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
            "id = \"{ID}\"\nname = \"Beside\"\nversion = \"0.1.0\"\nkind = \"service\"\n\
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
    Registry::open(home, true).unwrap().inventory.modules[ID].enabled
}

#[test]
fn an_app_with_a_copy_open_is_held_and_not_started() {
    let home = home("open");
    let (hub, _rx) = new_hub();
    let sup = common::start_beside(&home, hub, &|id| id == ID);
    assert_eq!(sup.held_at_start(), [ID]);
    assert!(sup.held_at_start().is_empty(), "listed once");
    assert_eq!(sup.pid(ID), None, "nothing started beside the copy");
    assert!(saved_on(&home), "a hub that restarts still starts it");
    // The copy went: the held start follows, once.
    assert!(sup.end_hand_over(ID, true));
    assert_eq!(sup.start_after_hand_over(ID), Some(Ok(())));
    assert!(sup.pid(ID).is_some());
}

#[test]
fn with_no_copy_open_it_starts_as_before() {
    let home = home("free");
    let (hub, _rx) = new_hub();
    let sup = common::start_beside(&home, hub, &|_| false);
    assert!(sup.held_at_start().is_empty());
    assert!(sup.pid(ID).is_some());
}

#[test]
fn a_turn_off_while_held_starts_nothing() {
    let home = home("off");
    let (hub, _rx) = new_hub();
    let sup = common::start_beside(&home, hub, &|_| true);
    assert_eq!(sup.held_at_start(), [ID]);
    sup.turn_off(ID).unwrap();
    assert!(!sup.end_hand_over(ID, true), "the Off wins");
    assert_eq!(sup.pid(ID), None);
    assert!(!saved_on(&home));
}
