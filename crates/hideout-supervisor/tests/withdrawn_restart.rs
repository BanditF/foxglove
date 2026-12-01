// SPDX-License-Identifier: MIT
//! #1575 across a real launch and hub restart (§7.9, §8.4): the launch saves the version it
//! started, and a restarted hub judges the running copy by that version, whichever version is
//! installed. The module is a lab module running a copy of `ping.exe` from outside any version
//! folder, so only the saved version can name it; `lab-withdrawn.json` stands in for a catalog.
//! Windowless; every process a test starts is ended by its handle when the test ends.
#![cfg(windows)]
// It turns on lab mode from the environment, which only a build with `lab-switches` reads.
#![cfg(feature = "lab-switches")]

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex, MutexGuard};

use hideout_registry::lab::{LAB_MODULES_DIR, LAB_WITHDRAWN_FILE};
use hideout_router::server::Hub;
use hideout_router::{Router, Settings};
use hideout_supervisor::driver::Supervisor;
use hideout_supervisor::instances::Instances;
use hideout_supervisor::win::Process;

const ID: &str = "example.lab.withdrawn-restart";

/// Lab mode reads this process's environment, which names one hub folder at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Ends every process it holds when dropped, by handle (never by name), then removes the hub
/// folder.
struct Lab {
    processes: Vec<Process>,
    home: PathBuf,
    _one: MutexGuard<'static, ()>,
}

impl Lab {
    /// A lab hub folder of its own in temp, with the app installed as 0.1.0.
    fn new(tag: &str) -> Lab {
        let one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let home = crate::scratch::temp_dir()
            .join(format!("hideout-restart-{}-{tag}", std::process::id()))
            .join("home");
        let _ = std::fs::remove_dir_all(&home);
        let dir = home.join(LAB_MODULES_DIR).join(ID);
        std::fs::create_dir_all(&dir).unwrap();
        let windir = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        std::fs::copy(
            Path::new(&windir).join("System32").join("PING.EXE"),
            dir.join("ping.exe"),
        )
        .unwrap();
        std::env::set_var("HIDEOUT_LAB", "1");
        std::env::set_var("HIDEOUT_CONFIG_DIR", &home);
        let lab = Lab {
            processes: Vec::new(),
            home,
            _one: one,
        };
        lab.installs("0.1.0");
        lab
    }

    /// The installed version is now `version`; a running copy is left as it is.
    fn installs(&self, version: &str) {
        let dir = self.home.join(LAB_MODULES_DIR).join(ID);
        std::fs::write(
            dir.join("module.toml"),
            format!(
                "id = \"{ID}\"\nname = \"Lab\"\nversion = \"{version}\"\nkind = \"service\"\n\
                 family = \"third-party\"\nhub = \"1.0\"\nvisibility = \"private\"\n\
                 run = [\"ping.exe\", \"-n\", \"60\", \"127.0.0.1\"]\n"
            ),
        )
        .unwrap();
    }

    fn withdraws(&self, version: &str) {
        let doc = format!(r#"{{"{ID}":{{"version":"{version}","reason":"placeholder reason"}}}}"#);
        std::fs::write(self.home.join(LAB_WITHDRAWN_FILE), doc).unwrap();
    }

    /// The first hub: starts the app, then dies. Returns the pid it left running.
    fn launch_and_lose_the_hub(&mut self) -> u32 {
        let sup = Supervisor::start(&self.home, hub());
        let pid = sup.pid(ID).expect("the module was not started");
        self.processes
            .push(Process::open(pid).expect("open a process the test started"));
        // Its handles close, its module runs on.
        drop(sup);
        pid
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        for p in &self.processes {
            p.kill(1);
            let _ = p.wait();
        }
        if let Some(base) = self.home.parent() {
            let _ = std::fs::remove_dir_all(base);
        }
    }
}

fn hub() -> Hub {
    let router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    let (events, _rx) = mpsc::channel();
    Hub::new(router, events)
}

/// The version the router refuses, from `module.<id>.revoked`.
fn refused(hub: &Hub) -> Option<String> {
    hub.read(|r| {
        r.fact(&format!("module.{ID}.revoked"))
            .and_then(|v| v["version"].as_str())
            .map(String::from)
    })
}

#[test]
fn a_restarted_hub_judges_the_running_copy_by_the_version_the_launch_saved() {
    let mut lab = Lab::new("saved");
    let pid = lab.launch_and_lose_the_hub();
    let saved = Instances::load(&lab.home).modules[ID].version.clone();
    assert_eq!(saved.as_deref(), Some("0.1.0"));

    // While the hub is away another version is installed and the running one withdrawn.
    lab.installs("0.2.0");
    lab.withdraws("0.1.0");
    let hub2 = hub();
    let sup2 = Supervisor::start(&lab.home, hub2.clone());
    assert_eq!(sup2.pid(ID), Some(pid), "not taken back");
    assert_eq!(refused(&hub2).as_deref(), Some("0.1.0"));
    drop(sup2);
}

#[test]
fn a_later_withdrawal_of_the_running_version_is_applied_though_another_is_installed() {
    let mut lab = Lab::new("later");
    let pid = lab.launch_and_lose_the_hub();

    lab.installs("0.2.0");
    let hub2 = hub();
    let sup2 = Supervisor::start(&lab.home, hub2.clone());
    assert_eq!(sup2.pid(ID), Some(pid), "not taken back");
    assert_eq!(refused(&hub2), None);

    lab.withdraws("0.1.0");
    sup2.catalog_accepted();
    assert_eq!(refused(&hub2).as_deref(), Some("0.1.0"));
    drop(sup2);
}
