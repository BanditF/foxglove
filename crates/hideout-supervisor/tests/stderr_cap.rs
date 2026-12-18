// SPDX-License-Identifier: MIT
//! A stdio module's log is held to its cap while one run writes past it (#1830), through the
//! supervisor's own start, with a copy of `cmd.exe` installed as the module.
#![cfg(windows)]
// Developer mode comes from the environment, which only a build with `lab-switches` reads.
#![cfg(feature = "lab-switches")]

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use hideout_registry::Registry;
use hideout_router::server::Hub;
use hideout_router::{Router, Settings};
use hideout_supervisor::driver::Supervisor;
use hideout_supervisor::host::MODULE_LOG_CAP;

#[test]
fn a_stdio_modules_log_is_capped_during_the_run() {
    std::env::set_var("HIDEOUT_DEV_UNSIGNED", "1");
    let base = scratch::Scratch::new("hideout-stderrcap", "stdio");
    let folder = base.join("src");
    std::fs::create_dir_all(&folder).unwrap();
    let windir = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    std::fs::copy(
        Path::new(&windir).join("System32").join("cmd.exe"),
        folder.join("cmd.exe"),
    )
    .unwrap();
    let id = format!("example.lab.chatty-{}", std::process::id());
    let pad = "y".repeat(60);
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{id}\"\nname = \"Lab\"\nversion = \"0.1.0\"\nkind = \"service\"\n\
             family = \"third-party\"\nhub = \"1.0\"\nvisibility = \"private\"\n\
             transport = \"stdio\"\n\
             run = [\"cmd.exe\", \"/d\", \"/c\", \
             \"for /L %i in (1,1,30000) do @echo %i {pad} 1>&2\"]\n"
        ),
    )
    .unwrap();
    let home = base.join("home");
    let mut reg = Registry::open(&home, true).unwrap();
    reg.install(&folder, "2026-11-09T00:00:00Z", &|_, _| Ok(()))
        .unwrap();
    reg.set_enabled(&id, true).unwrap();
    drop(reg);

    let router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    let (events, _rx) = mpsc::channel();
    let sup = Supervisor::start(&home, Hub::new(router, events));
    let log = home.join("logs").join(format!("{id}.log"));
    let old = home.join("logs").join(format!("{id}.log.1"));
    let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
    let t = Instant::now();
    // By line starts, over both: a roll can put the line first in the new file.
    let last = || {
        format!("{}{}", read(&old), read(&log))
            .lines()
            .any(|l| l.starts_with("30000 "))
    };
    while !last() {
        assert!(
            t.elapsed() < Duration::from_secs(120),
            "the last line never came"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    for p in [&log, &old] {
        let text = read(p);
        assert!(!text.is_empty() && text.len() as u64 <= MODULE_LOG_CAP);
        // Rolled by the pipe's writer, not after the fact by the log watcher.
        assert!(!text.contains("[hideout: log passed"));
    }
    drop(sup);
}
