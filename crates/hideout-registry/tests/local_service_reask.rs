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

/// The same sideload folder with `stop_with_app` written as `key` (empty: not written), for
/// hub 1.16 (the key needs it).
fn sideload_key(test: &str, version: &str, key: &str) -> PathBuf {
    let dir = sideload(test, version, TOOL, "stop");
    let text = std::fs::read_to_string(dir.join("module.toml")).unwrap();
    let text = text.replace("hub = \"1.15\"", "hub = \"1.16\"");
    let text = if key.is_empty() {
        text
    } else {
        format!(
            "{text}stop_with_app = {key}
"
        )
    };
    std::fs::write(dir.join("module.toml"), text).unwrap();
    dir
}

/// (v1.44) `stop_with_app` changes what the hub runs and when, so a changed value, in either
/// direction, asks again; the same value carries the grant.
#[test]
fn a_changed_stop_with_app_asks_again_and_the_same_one_does_not() {
    let home = temp("swa");
    let mut reg = Registry::open(&home, true).unwrap();
    let put = |reg: &mut Registry, version: &str, key: &str| {
        reg.install(&sideload_key("swa", version, key), NOW, &|_, _| Ok(()))
            .unwrap();
    };
    put(&mut reg, "0.1.0", "");
    grant_all(&mut reg, &home);
    // Same (absent) value: carried.
    put(&mut reg, "0.2.0", "");
    assert_eq!(reg.inventory.modules[ID].granted, ASKED);
    // Off to on: asked again.
    put(&mut reg, "0.3.0", "true");
    let m = &reg.inventory.modules[ID];
    assert_eq!(m.granted, ["hub.notify"]);
    assert_eq!(m.pending_permissions, [LOCAL]);
    // On, granted, then the same on: carried.
    grant_all(&mut reg, &home);
    put(&mut reg, "0.4.0", "true");
    assert_eq!(reg.inventory.modules[ID].granted, ASKED);
    // On to off: asked again.
    put(&mut reg, "0.5.0", "false");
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

/// (v1.47, #1864) A stop list turned into `"end"` (and back) is another way of stopping: the
/// hub would end a process where it ran a command, so it asks again.
#[test]
fn a_stop_list_changed_to_end_asks_again() {
    let home = temp("end");
    let mut reg = Registry::open(&home, true).unwrap();
    let put = |reg: &mut Registry, version: &str, end: bool| {
        let dir = sideload("end", version, TOOL, "stop");
        let path = dir.join("module.toml");
        let mut text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("hub = \"1.15\"", "hub = \"1.17\"");
        if end {
            let list = r#"stop = [['%USERPROFILE%\.models\bin\tool.exe', "server", "stop"]]"#;
            assert!(text.contains(list));
            text = text.replace(list, "stop = \"end\"");
        }
        std::fs::write(path, text).unwrap();
        reg.install(&dir, NOW, &|_, _| Ok(())).unwrap();
    };
    put(&mut reg, "0.1.0", false);
    grant_all(&mut reg, &home);
    put(&mut reg, "0.2.0", true);
    let m = &reg.inventory.modules[ID];
    assert_eq!(m.granted, ["hub.notify"]);
    assert_eq!(m.pending_permissions, [LOCAL]);
    // The same "end" again carries the grant; back to a list asks.
    grant_all(&mut reg, &home);
    put(&mut reg, "0.3.0", true);
    assert_eq!(reg.inventory.modules[ID].granted, ASKED);
    put(&mut reg, "0.4.0", false);
    assert_eq!(reg.inventory.modules[ID].pending_permissions, [LOCAL]);
}
