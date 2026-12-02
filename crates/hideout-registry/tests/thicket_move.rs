// SPDX-License-Identifier: MIT
//! `thicket` is the app `vulpes` under its new name (both ids read while the move lasts): when
//! it is added and the hub holds `vulpes` as an adopted app, the record (the Allow, what was
//! declined, turned on) moves to it and the settings are copied. Synthetic apps in temp folders.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::path::{Path, PathBuf};

use hideout_registry::{Failure, Registry};

const NOW: &str = "2026-12-02T12:00:00Z";

fn temp(name: &str) -> PathBuf {
    let dir = crate::scratch::temp_dir()
        .join("hideout-thicket-move-tests")
        .join(format!("{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn manifest(id: &str, exe: &Path) -> String {
    let exe = exe.display().to_string().replace('\\', "/");
    format!(
        "id = \"{id}\"\nname = \"Example\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
         family = \"vulpes\"\nhub = \"1.0\"\nrun = [\"{exe}\"]\napi = {{ vulpes = \"1.0\" }}\n\
         permissions = [\"hub.notify\", \"ui.window\"]\n"
    )
}

fn folder(name: &str, id: &str, exe: &Path) -> PathBuf {
    let f = temp(name);
    std::fs::write(f.join("module.toml"), manifest(id, exe)).unwrap();
    f
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// A hub home with `vulpes` adopted, allowed `hub.notify` (declined `ui.window`), turned on,
/// with a saved settings file. Returns (home, the app's program).
fn old_hub(name: &str) -> (PathBuf, PathBuf) {
    let install = temp(&format!("{name}-install"));
    let exe = install.join("app.exe");
    std::fs::write(&exe, b"program").unwrap();
    let home = temp(&format!("{name}-home"));
    let mut reg = Registry::open(&home, true).unwrap();
    let f = folder(&format!("{name}-old"), "vulpes", &exe);
    reg.register_adopted(&f, NOW, &|_, _| Ok(())).unwrap();
    let list = reg.permission_list("vulpes").unwrap();
    reg.approve_listed(
        "vulpes",
        list.code(),
        &strs(&["hub.notify"]),
        &strs(&["ui.window"]),
        NOW,
        "dialog",
        false,
    )
    .unwrap();
    reg.set_enabled("vulpes", true).unwrap();
    let settings = reg.module_dir("vulpes", "1.0.0").join("settings");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(settings.join("values.toml"), "level = 3\n").unwrap();
    (home, exe)
}

#[test]
fn the_allow_turned_on_and_settings_move_to_thicket_without_asking_again() {
    let (home, exe) = old_hub("move");
    let mut reg = Registry::open(&home, true).unwrap();
    let before = reg.inventory.modules["vulpes"].clone();
    let f = folder("move-new", "thicket", &exe);
    let t = reg.register_adopted(&f, NOW, &|_, _| Ok(())).unwrap();
    // The Allow and the "no" came across as they were; nothing new was granted.
    assert_eq!(t.granted, ["hub.notify"]);
    assert_eq!(t.declined_permissions, ["ui.window"]);
    assert!(t.pending_permissions.is_empty());
    assert_eq!(t.bound, before.bound);
    assert_eq!(reg.binding_void("thicket"), None, "the Allow is not void");
    // The old record is gone from the list, so there is one app, and it survives a reopen.
    assert!(!reg.inventory.modules.contains_key("vulpes"));
    let again = Registry::open(&home, true).unwrap();
    assert!(again.inventory.modules.contains_key("thicket"));
    assert!(!again.inventory.modules.contains_key("vulpes"));
    // The earlier id is no longer turned on, so adding it later starts off.
    assert!(!again.hub.enabled("vulpes"));
    assert!(again.hub.enabled("thicket"));
    // Turned on, and the saved settings are copied (the earlier copy stays).
    assert!(reg.pre_launch("thicket").is_ok());
    let copied = reg
        .module_dir("thicket", "1.0.0")
        .join("settings")
        .join("values.toml");
    assert_eq!(std::fs::read_to_string(copied).unwrap(), "level = 3\n");
    assert!(reg
        .module_dir("vulpes", "1.0.0")
        .join("settings")
        .join("values.toml")
        .is_file());
}

#[test]
fn the_move_is_one_shot_and_adding_again_keeps_the_allow() {
    let (home, exe) = old_hub("again");
    let mut reg = Registry::open(&home, true).unwrap();
    let f = folder("again-new", "thicket", &exe);
    reg.register_adopted(&f, NOW, &|_, _| Ok(())).unwrap();
    let t = reg.register_adopted(&f, NOW, &|_, _| Ok(())).unwrap();
    assert_eq!(t.granted, ["hub.notify"]);
    assert!(!reg.inventory.modules.contains_key("vulpes"));
}

#[test]
fn a_moved_program_is_still_held_to_the_allow_check() {
    // The Allow is for a program at a place. A thicket that runs from somewhere else keeps the
    // record (and what was chosen) but the file check treats it as moved, as for any app.
    let (home, _) = old_hub("moved");
    let elsewhere = temp("moved-else").join("app.exe");
    std::fs::write(&elsewhere, b"program").unwrap();
    let mut reg = Registry::open(&home, true).unwrap();
    let f = folder("moved-new", "thicket", &elsewhere);
    reg.register_adopted(&f, NOW, &|_, _| Ok(())).unwrap();
    assert!(reg.binding_void("thicket").is_some());
}

#[test]
fn nothing_moves_when_vulpes_is_not_there_and_vulpes_keeps_working() {
    // No earlier app: a plain add, nothing granted.
    let install = temp("fresh-install");
    let exe = install.join("app.exe");
    std::fs::write(&exe, b"program").unwrap();
    let home = temp("fresh-home");
    let mut reg = Registry::open(&home, true).unwrap();
    let f = folder("fresh-new", "thicket", &exe);
    let t = reg.register_adopted(&f, NOW, &|_, _| Ok(())).unwrap();
    assert!(t.granted.is_empty() && t.bound.is_none());
    assert_eq!(t.pending_permissions, ["hub.notify", "ui.window"]);

    // The old id still adds and works on its own.
    let home = temp("old-home");
    let mut reg = Registry::open(&home, true).unwrap();
    let fv = folder("old-new", "vulpes", &exe);
    assert!(reg.register_adopted(&fv, NOW, &|_, _| Ok(())).is_ok());
    assert!(reg.inventory.modules.contains_key("vulpes"));
}

#[test]
fn an_earlier_app_that_is_running_is_not_moved() {
    let (home, exe) = old_hub("running");
    let mut reg = Registry::open(&home, true).unwrap();
    let launch = reg.pre_launch("vulpes").unwrap();
    reg.mark_running(&launch);
    let f = folder("running-new", "thicket", &exe);
    let e = reg.register_adopted(&f, NOW, &|_, _| Ok(())).unwrap_err();
    assert!(
        matches!(e, Failure::Running(ref id) if id == "vulpes"),
        "{e}"
    );
    assert!(reg.inventory.modules.contains_key("vulpes"));
    assert!(!reg.inventory.modules.contains_key("thicket"));
}

#[test]
fn settings_already_under_thicket_are_kept_and_the_earlier_copy_lands_beside_them() {
    let (home, exe) = old_hub("keep");
    let mut reg = Registry::open(&home, true).unwrap();
    let live = reg.module_dir("thicket", "1.0.0").join("settings");
    std::fs::create_dir_all(&live).unwrap();
    std::fs::write(live.join("values.toml"), "level = 9\n").unwrap();
    let f = folder("keep-new", "thicket", &exe);
    reg.register_adopted(&f, NOW, &|_, _| Ok(())).unwrap();
    assert_eq!(
        std::fs::read_to_string(live.join("values.toml")).unwrap(),
        "level = 9\n"
    );
    let beside = reg
        .module_dir("thicket", "1.0.0")
        .join("settings.from-1.0.0")
        .join("values.toml");
    assert_eq!(std::fs::read_to_string(beside).unwrap(), "level = 3\n");
}

#[test]
fn an_error_before_the_move_leaves_vulpes_whole_and_adding_again_carries_everything() {
    let (home, exe) = old_hub("retry");
    let mut reg = Registry::open(&home, true).unwrap();
    // A different copy already sits where the earlier settings would go beside it.
    let base = reg.module_dir("thicket", "1.0.0");
    for d in ["settings", "settings.from-1.0.0"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
        std::fs::write(base.join(d).join("values.toml"), "level = 9\n").unwrap();
    }
    let f = folder("retry-new", "thicket", &exe);
    assert!(reg.register_adopted(&f, NOW, &|_, _| Ok(())).is_err());
    assert!(reg.inventory.modules.contains_key("vulpes"));
    assert!(!reg.inventory.modules.contains_key("thicket"));
    // Cleared up: adding again moves the record, the Allow, turned-on and the settings.
    std::fs::remove_dir_all(base.join("settings.from-1.0.0")).unwrap();
    let t = reg.register_adopted(&f, NOW, &|_, _| Ok(())).unwrap();
    assert_eq!(t.granted, ["hub.notify"]);
    assert!(!reg.inventory.modules.contains_key("vulpes"));
    assert!(reg.pre_launch("thicket").is_ok(), "turned on");
    assert!(base
        .join("settings.from-1.0.0")
        .join("values.toml")
        .is_file());
    // The earlier id's flag went with its record.
    let reopened = Registry::open(&home, true).unwrap();
    assert!(reopened.pre_launch("thicket").is_ok());
}

#[test]
fn both_ids_already_added_stay_two_apps_untouched() {
    let (_home, exe) = old_hub("both");
    let home2 = temp("both-home2");
    let mut reg = Registry::open(&home2, true).unwrap();
    reg.register_adopted(&folder("both-t", "thicket", &exe), NOW, &|_, _| Ok(()))
        .unwrap();
    reg.register_adopted(&folder("both-v", "vulpes", &exe), NOW, &|_, _| Ok(()))
        .unwrap();
    let (t, v) = (
        reg.inventory.modules["thicket"].clone(),
        reg.inventory.modules["vulpes"].clone(),
    );
    reg.register_adopted(&folder("both-t2", "thicket", &exe), NOW, &|_, _| Ok(()))
        .unwrap();
    assert_eq!(reg.inventory.modules["vulpes"], v);
    assert_eq!(reg.inventory.modules["thicket"].granted, t.granted);
}
