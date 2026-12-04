// SPDX-License-Identifier: MIT
//! **Restart** on a dev app's row, through the real driver and router with no process ever
//! started: the whole start check runs before anything is stopped, and a failed check leaves
//! the running copy with one line saying what to do. Windowless.
#![cfg(windows)]
// It turns on developer mode from the environment, which only a build with `lab-switches` reads.
#![cfg(feature = "lab-switches")]

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use hideout_registry::Registry;
use hideout_router::server::{folder_suffix, Hub};
use hideout_router::{Router, Settings};
use hideout_supervisor::driver::Supervisor;
use hideout_supervisor::policy::Ev;
use hideout_supervisor::words;
use serde_json::Value;

#[path = "../../../tests/support/scratch.rs"]
mod scratch;
use scratch::Scratch;

const NOW: &str = "2026-11-19T12:00:00Z";
const ID: &str = "foxglove";

fn temp(name: &str) -> Scratch {
    Scratch::new("hideout-restart-by-hand", name)
}

/// An app at `<out>\foxglove.exe` in a listed dev folder, allowed in the window. Returns the
/// folders, the home and the program.
fn fixture() -> ([Scratch; 3], PathBuf, PathBuf) {
    let out = temp("out");
    let exe = out.join("foxglove.exe");
    std::fs::write(&exe, b"build 1").unwrap();
    let exe_s = exe
        .display()
        .to_string()
        .replace(std::path::MAIN_SEPARATOR, "/");
    let folder = temp("manifest");
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"Foxglove\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
             family = \"foxglove\"\nhub = \"1.0\"\nrun = [\"{exe_s}\"]\n\
             api = {{ foxglove = \"1.0\" }}\npermissions = [\"hub.notify\"]\n"
        ),
    )
    .unwrap();
    let home = temp("home");
    std::env::set_var("HIDEOUT_CONFIG_DIR", home.as_os_str());
    std::env::set_var("HIDEOUT_DEV_MODE", "1");
    let mut reg = Registry::open(&home, true).unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    reg.add_dev_folder(&out.display().to_string()).unwrap();
    let list = reg.permission_list(ID).unwrap();
    let chosen = vec!["hub.notify".to_string()];
    reg.approve_listed(ID, list.code(), &chosen, &[], NOW, "dialog", false)
        .unwrap();
    reg.set_enabled(ID, true).unwrap();
    // The press doesn't depend on "Restart apps after a rebuild".
    reg.set_restart_after_rebuild(false).unwrap();
    let at = home.to_path_buf();
    ([out, folder, home], at, exe)
}

fn hub(home: &Path) -> Hub {
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.load_registry(&Registry::open_from_env(home).unwrap());
    let _ = router.watch_facts(vec![String::new()]);
    let (events, rx) = mpsc::channel();
    std::mem::forget(rx);
    let hub = Hub::new(router, events);
    hub.set_folder_suffix(&folder_suffix(home));
    hub
}

fn fact(hub: &Hub, name: &str) -> Value {
    hub.read(|r| r.fact(&format!("module.{ID}.{name}")).cloned())
        .unwrap_or(Value::Null)
}

#[test]
fn a_failed_check_leaves_the_running_copy_and_a_passing_one_restarts_it() {
    let (_folders, home, exe) = fixture();
    let h = hub(&home);
    let sup = Supervisor::start(&home, h.clone());
    sup.feed(Ev::Known {
        id: ID.into(),
        name: "Foxglove".into(),
        enabled: true,
        at_enable: true,
        previous: None,
    });
    sup.feed(Ev::Started {
        id: ID.into(),
        instance: 1,
    });
    sup.feed(Ev::Ready { id: ID.into() });
    assert_eq!(fact(&h, "state"), Value::String("running".into()));

    // The program is gone (a build in progress): nothing stops.
    std::fs::remove_file(&exe).unwrap();
    sup.restart_now(ID);
    assert_eq!(fact(&h, "state"), Value::String("running".into()));
    assert!(!sup.prepared_held(ID));
    assert_eq!(
        fact(&h, "restart_refused"),
        Value::String(words::restart_refused("Foxglove"))
    );

    // There, but held open by the build that writes it: the same line, never "needs your OK".
    {
        use std::os::windows::fs::OpenOptionsExt;
        let _writing = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .share_mode(0)
            .open(&exe)
            .unwrap();
        sup.restart_now(ID);
        assert_eq!(fact(&h, "state"), Value::String("running".into()));
        assert!(!sup.prepared_held(ID));
        assert_eq!(
            fact(&h, "restart_refused"),
            Value::String(words::restart_refused("Foxglove"))
        );
    }

    // It is back, rebuilt: the check passes, the program is pinned and the running copy is
    // asked to stop. No exit is fed, so nothing is ever launched.
    std::fs::write(&exe, b"build 2").unwrap();
    sup.restart_now(ID);
    assert_eq!(fact(&h, "restart_refused"), Value::Null);
    assert_eq!(fact(&h, "state"), Value::String("restarting".into()));
    assert!(sup.prepared_held(ID), "pinned before the stop");
}
