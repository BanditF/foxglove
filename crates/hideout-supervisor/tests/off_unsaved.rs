// SPDX-License-Identifier: MIT
//! A whole app's Off that can't be saved (#1553): the fact `module.<id>.off` says why, and goes
//! once Off is saved. Windowless: a developer-mode app saved as off, which never starts.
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

use hideout_registry::Registry;
use hideout_router::server::Hub;
use hideout_router::{Router, Settings};

const ID: &str = "example.side.unsaved";

fn home() -> PathBuf {
    std::env::set_var("HIDEOUT_DEV_UNSIGNED", "1");
    let base = crate::scratch::temp_dir().join(format!("hideout-off-{}", std::process::id()));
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
            "id = \"{ID}\"\nname = \"Unsaved\"\nversion = \"0.1.0\"\nkind = \"service\"\n\
             family = \"third-party\"\nhub = \"1.0\"\nvisibility = \"private\"\n\
             run = [\"ping.exe\", \"-n\", \"60\", \"127.0.0.1\"]\n"
        ),
    )
    .unwrap();
    let home = base.join("home");
    let mut reg = Registry::open(&home, true).unwrap();
    reg.install(&folder, "2026-11-30T00:00:00Z", &|_, _| Ok(()))
        .unwrap();
    reg.set_enabled(ID, false).unwrap();
    home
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
    Registry::open(home, true)
        .unwrap()
        .set_enabled(ID, on)
        .unwrap();
}

fn fact(hub: &Hub) -> Option<String> {
    hub.read(|r| {
        r.fact(&format!("module.{ID}.off"))
            .and_then(|v| v.as_str().map(String::from))
    })
}

#[test]
fn an_unsaved_off_is_said_until_it_is_saved() {
    let home = home();
    let router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    let (events, _rx) = mpsc::channel();
    let hub = Hub::new(router, events);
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
    sup.reread_off(&Registry::open(&home, true).unwrap());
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
