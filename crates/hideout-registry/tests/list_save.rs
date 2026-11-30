// SPDX-License-Identifier: MIT
//! Every save of the list is a read, change and write under `inventory.lock` (#1553): a writer
//! opened earlier changes only what it meant to. Window-free; the "install" is a fake exe.

use std::path::{Path, PathBuf};

use hideout_registry::inventory::Inventory;
use hideout_registry::{Failure, Registry};

const NOW: &str = "2026-11-30T12:00:00Z";
const ID: &str = "vulpes";

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("hideout-list-save-tests")
        .join(format!("{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// (hub home, manifest folder) of an adopted app that asks for two permissions.
fn app(name: &str) -> (PathBuf, PathBuf) {
    let install = temp(&format!("{name}-install"));
    std::fs::write(install.join("hub.exe"), b"not a real exe").unwrap();
    let exe = install
        .join("hub.exe")
        .display()
        .to_string()
        .replace('\\', "/");
    let folder = temp(&format!("{name}-manifest"));
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"Example AI\"\nversion = \"0.4.0\"\nkind = \"adopted\"\n\
             family = \"arete\"\nhub = \"1.0\"\nrun = ['{exe}']\napi = {{ arete = \"1.0\" }}\n\
             permissions = [\"hub.notify\", \"ui.window\"]\n"
        ),
    )
    .unwrap();
    (temp(&format!("{name}-home")), folder)
}

fn register(reg: &mut Registry, folder: &Path) -> Result<(), Failure> {
    reg.register_adopted(folder, NOW, &|_, _| Ok(())).map(drop)
}

fn allow_both(reg: &mut Registry) {
    let list = reg.permission_list(ID).unwrap();
    let all: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
    reg.approve_listed(ID, list.code(), &all, &[], NOW, "dialog", false)
        .unwrap();
}

fn on_disk(home: &Path) -> Inventory {
    Inventory::load(&home.join("inventory.json")).unwrap()
}

fn busy<T: std::fmt::Debug>(r: Result<T, Failure>) -> bool {
    matches!(r, Err(Failure::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock)
}

#[test]
fn a_turned_off_permission_stays_off_when_an_earlier_registry_registers_again() {
    let (home, folder) = app("revoke");
    let mut a = Registry::open(&home, false).unwrap();
    register(&mut a, &folder).unwrap();
    allow_both(&mut a);
    // Opened while both permissions are allowed.
    let mut b = Registry::open(&home, false).unwrap();
    assert_eq!(b.inventory.modules[ID].granted.len(), 2);
    a.revoke_items(ID, Some(&["hub.notify".to_string()]))
        .unwrap();

    register(&mut b, &folder).unwrap();

    let m = &on_disk(&home).modules[ID];
    assert_eq!(m.granted, ["ui.window"]);
    assert_eq!(m.declined_permissions, ["hub.notify"]);
    assert_eq!(&b.inventory.modules[ID], m);
}

#[test]
fn an_answer_to_a_list_that_has_changed_since_is_refused() {
    let (home, folder) = app("stale-answer");
    let mut a = Registry::open(&home, false).unwrap();
    register(&mut a, &folder).unwrap();
    allow_both(&mut a);
    let mut b = Registry::open(&home, false).unwrap();
    let shown = b.permission_list(ID).unwrap();
    let all: Vec<String> = shown.items.iter().map(|i| i.raw.clone()).collect();
    a.revoke_items(ID, None).unwrap();
    let before = on_disk(&home);

    assert!(b
        .approve_listed(ID, shown.code(), &all, &[], NOW, "dialog", false)
        .is_err());
    assert_eq!(on_disk(&home), before);
}

#[test]
fn an_app_one_registry_removed_is_not_written_back_by_another() {
    let (home, folder) = app("gone");
    let mut a = Registry::open(&home, false).unwrap();
    register(&mut a, &folder).unwrap();
    allow_both(&mut a);
    let mut b = Registry::open(&home, false).unwrap();
    a.remove(ID).unwrap();

    assert!(b.revoke_items(ID, None).is_err());
    assert!(b.stop_keeping(ID).is_err());
    assert!(on_disk(&home).modules.is_empty());
}

#[test]
fn while_the_list_is_held_a_writer_is_told_it_is_busy_and_writes_nothing() {
    let (home, folder) = app("busy");
    let mut reg = Registry::open(&home, false).unwrap();
    register(&mut reg, &folder).unwrap();
    allow_both(&mut reg);
    let before = on_disk(&home);

    let held = Inventory::hold(&home.join("inventory.json")).unwrap();
    assert!(busy(register(&mut reg, &folder)));
    assert!(busy(reg.revoke_items(ID, None)));
    assert!(busy(reg.remove(ID)));
    assert_eq!(on_disk(&home), before);
    drop(held);

    reg.revoke_items(ID, Some(&["hub.notify".to_string()]))
        .unwrap();
    assert_eq!(on_disk(&home).modules[ID].granted, ["ui.window"]);
}

#[test]
fn a_removal_is_asked_about_the_record_on_disk() {
    let (home, folder) = app("meant");
    let mut a = Registry::open(&home, false).unwrap();
    register(&mut a, &folder).unwrap();
    let mut b = Registry::open(&home, false).unwrap();
    allow_both(&mut a);

    assert!(!b
        .remove_if(ID, |m| {
            assert_eq!(m.granted.len(), 2);
            false
        })
        .unwrap());
    assert!(on_disk(&home).modules.contains_key(ID));
    assert!(b.module_dir(ID, "0.4.0").join("module.toml").is_file());
    assert!(b.remove_if(ID, |_| true).unwrap());
    assert!(on_disk(&home).modules.is_empty());
}
