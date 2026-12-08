// SPDX-License-Identifier: MIT
//! (v1.39, #1765 review) A grant of `local.service:<id>` was given for the programs that
//! `[[local_service]]` ran. What must hold: an update with the same commands carries it; an
//! update that changes a start or stop command, its program or only its arguments (security
//! re-check of #1765), asks again, and nothing else the user allowed is touched. Window-free, mock-only.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::path::{Path, PathBuf};

use hideout_registry::Registry;

const NOW: &str = "2026-12-08T12:00:00Z";
const ID: &str = "example.private.bench";
const LOCAL: &str = "local.service:model-server";
const ASKED: [&str; 2] = ["hub.notify", LOCAL];

fn temp(name: &str) -> PathBuf {
    let dir = crate::scratch::temp_dir()
        .join("hideout-local-reask-tests")
        .join(format!("{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The same sideload folder each time for one `test` (an update), with `version`, the start
/// `program` and the stop command's last argument `stop`.
fn sideload(test: &str, version: &str, program: &str, stop: &str) -> PathBuf {
    let dir = crate::scratch::temp_dir()
        .join("hideout-local-reask-tests")
        .join(format!("{}-src-{test}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("bench.exe"), b"exe").unwrap();
    let manifest = format!(
        r#"id = "{ID}"
name = "Bench"
version = "{version}"
kind = "service"
family = "third-party"
hub = "1.15"
visibility = "private"
run = ["bench.exe"]
permissions = ["hub.notify", "{LOCAL}"]

[[local_service]]
id = "model-server"
name = "Model Server"
start = [['{program}', "server", "start"]]
stop = [['%USERPROFILE%\.models\bin\tool.exe', "server", "{stop}"]]
health = "http://127.0.0.1:41234/api/models"
"#
    );
    std::fs::write(dir.join("module.toml"), manifest).unwrap();
    dir
}

fn grant_all(reg: &mut Registry, home: &Path) {
    let m = reg.inventory.modules.get_mut(ID).unwrap();
    m.granted = ASKED.iter().map(|s| s.to_string()).collect();
    m.pending_permissions.clear();
    m.last_choice.clear();
    reg.inventory.save(&home.join("inventory.json")).unwrap();
}

const TOOL: &str = r"%USERPROFILE%\.models\bin\tool.exe";

#[test]
fn the_same_programs_carry_the_grant_and_a_changed_program_asks_again() {
    let home = temp("home");
    let mut reg = Registry::open(&home, true).unwrap();
    reg.install(
        &sideload("home", "0.1.0", TOOL, "stop"),
        NOW,
        &|_, _| Ok(()),
    )
    .unwrap();
    grant_all(&mut reg, &home);

    // The same commands (only the version moved): carried.
    reg.install(
        &sideload("home", "0.2.0", TOOL, "stop"),
        NOW,
        &|_, _| Ok(()),
    )
    .unwrap();
    let m = &reg.inventory.modules[ID];
    assert_eq!(m.granted, ASKED);
    assert!(m.pending_permissions.is_empty());

    // Another program: only that grant goes back to the user.
    reg.install(
        &sideload(
            "home",
            "0.3.0",
            r"%USERPROFILE%\.other\bin\other.exe",
            "stop",
        ),
        NOW,
        &|_, _| Ok(()),
    )
    .unwrap();
    let m = &reg.inventory.modules[ID];
    assert_eq!(m.granted, ["hub.notify"]);
    assert_eq!(m.pending_permissions, [LOCAL]);
}

/// Security re-check of #1765: the same programs with other arguments are other commands.
#[test]
fn changed_arguments_alone_ask_again() {
    let home = temp("args");
    let mut reg = Registry::open(&home, true).unwrap();
    reg.install(
        &sideload("args", "0.1.0", TOOL, "stop"),
        NOW,
        &|_, _| Ok(()),
    )
    .unwrap();
    grant_all(&mut reg, &home);

    reg.install(
        &sideload("args", "0.2.0", TOOL, "halt"),
        NOW,
        &|_, _| Ok(()),
    )
    .unwrap();
    let m = &reg.inventory.modules[ID];
    assert_eq!(m.granted, ["hub.notify"]);
    assert_eq!(m.pending_permissions, [LOCAL]);
}
