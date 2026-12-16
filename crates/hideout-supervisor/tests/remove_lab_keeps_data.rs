// SPDX-License-Identifier: MIT
//! #1982: a lab app asked to Delete its data on Remove keeps every folder of it (lab apps are
//! never deleted from Remove: the policy read gives Keep, and the delete itself refuses lab
//! apps). The module is a copy of `cmd.exe` as in lab_verbs.rs, which also explains its
//! script. Windowless; its job is ended at the end.
#![cfg(windows)]
// It turns on lab mode, developer mode or unsigned sideload from the environment, which only a
// build with `lab-switches` reads: the installed build (no feature) has no such test.
#![cfg(feature = "lab-switches")]

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

mod common;

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use hideout_registry::lab::LAB_MODULES_DIR;
use hideout_registry::Registry;
use hideout_router::server::{folder_suffix, Hub};
use hideout_router::{Out, Router, Settings};
use hideout_supervisor::data_choice::DataChoice;
use hideout_supervisor::instances::Instances;
use hideout_supervisor::win::Job;

const ID: &str = "example.lab.swap";
const STOP: &str = "--test-stop--";
const WAIT: Duration = Duration::from_secs(20);

/// Says `initialize` and `module.ready` on `%HIDEOUT_PIPE%`, then holds it open up to 30 s.
const SCRIPT: &str = "@echo off\r\n\
(echo {\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"id\":\"example.lab.swap\",\
\"version\":\"0.1.0\",\"instance\":\"%HIDEOUT_INSTANCE%\",\"token\":\"%HIDEOUT_TOKEN%\",\"hub\":\"1.0\",\
\"api\":{}}}& echo {\"jsonrpc\":\"2.0\",\"method\":\"module.ready\",\"params\":{}}& \
ping -n 30 127.0.0.1 >nul) > \"%HIDEOUT_PIPE%\"\r\n";

fn lab_home() -> PathBuf {
    let home = crate::scratch::temp_dir()
        .join(format!("hideout-lab-verbs-{}", std::process::id()))
        .join("home");
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join(LAB_MODULES_DIR)).unwrap();
    std::env::set_var("HIDEOUT_LAB", "1");
    std::env::set_var("HIDEOUT_CONFIG_DIR", &home);
    home
}

fn lab_module(home: &Path) {
    let dir = home.join(LAB_MODULES_DIR).join(ID);
    std::fs::create_dir_all(&dir).unwrap();
    let windir = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    std::fs::copy(
        Path::new(&windir).join("System32").join("cmd.exe"),
        dir.join("cmd.exe"),
    )
    .unwrap();
    std::fs::write(dir.join("module.cmd"), SCRIPT).unwrap();
    std::fs::write(
        dir.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"Swap\"\nversion = \"0.1.0\"\nkind = \"service\"\n\
             family = \"third-party\"\nhub = \"1.0\"\nvisibility = \"private\"\n\
             run = [\"cmd.exe\", \"/d\", \"/c\", '.\\module.cmd']\n"
        ),
    )
    .unwrap();
}

#[test]
fn a_lab_app_asked_to_delete_keeps_its_data() {
    let home = lab_home();
    lab_module(&home);
    let files = [
        home.join(LAB_MODULES_DIR)
            .join(ID)
            .join("data")
            .join("note.txt"),
        home.join("lab-app-data").join(ID).join("f.txt"),
        home.join("app-data").join(ID).join("f.txt"),
    ];
    for f in &files {
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, "mine").unwrap();
    }
    let settings = Settings {
        call_timeout: Duration::from_millis(300),
        ..Settings::default()
    };
    let mut router = Router::new(settings, Box::new(|_, asked| asked.to_vec()));
    router.load_registry(&Registry::open_from_env(&home).unwrap());
    let (events, rx) = mpsc::channel();
    let stop = events.clone();
    let hub = Hub::new(router, events);
    hub.set_folder_suffix(&folder_suffix(&home));
    hub.serve_pipe(&hub.router_pipe()).unwrap();
    let sup = common::start(&home, hub.clone());
    let forward = {
        let sup = sup.clone();
        std::thread::spawn(move || {
            while let Ok(o) = rx.recv() {
                if matches!(&o, Out::Ready(m) if m == STOP) {
                    break;
                }
                sup.on_router(&o);
            }
        })
    };
    let (tx, done) = mpsc::channel();
    sup.set_remove_done(std::sync::Arc::new(move |_: &str, r| {
        let _ = tx.send(r);
    }));
    let running = sup.lab_wait_for(ID, "running", WAIT);
    let asked = sup.remove(ID, Some(DataChoice::Delete));
    if asked.is_ok() {
        let _ = done.recv_timeout(WAIT);
    }
    let kept = files.clone().map(|f| f.exists());
    let said = sup.take_data_kept(ID);
    if let Some(job) = Instances::load(&home)
        .modules
        .get(ID)
        .and_then(|r| Job::open(&r.job).ok())
    {
        job.kill(1);
    }
    let _ = stop.send(Out::Ready(STOP.into()));
    let _ = forward.join();
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
    assert_eq!(running.as_deref(), Ok("running"));
    assert_eq!(kept, [true; 3], "remove said {asked:?}");
    assert!(!said, "nothing was deleted, so nothing is said to be kept");
}
