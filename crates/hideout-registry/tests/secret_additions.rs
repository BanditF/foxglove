// SPDX-License-Identifier: MIT
//! An app's addition ([`hideout_registry::inventory::Installed::addition`]): made when the app
//! is added, kept while it stays added, never seen again after a Remove. The names of its saved
//! secrets are made from it. Window-free, in temp folders; no credential store is touched.

use std::path::{Path, PathBuf};

use hideout_registry::{secrets_addition, Registry};

const NOW: &str = "2026-11-19T12:00:00Z";
const ID: &str = "example.add.one";

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("hideout-addition-tests")
        .join(format!("{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A folder an app is installed (`service`) or adopted from; the "program" is not one.
fn source(name: &str, kind: &str, version: &str) -> PathBuf {
    let dir = temp(name);
    let program = dir.join("a.exe");
    std::fs::write(&program, b"not a program").unwrap();
    let run = if kind == "adopted" {
        program.display().to_string().replace('\\', "/")
    } else {
        "a.exe".into()
    };
    std::fs::write(
        dir.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"Example\"\nversion = \"{version}\"\nkind = \"{kind}\"\n\
             family = \"third-party\"\nhub = \"1.0\"\nvisibility = \"private\"\nrun = ['{run}']\n"
        ),
    )
    .unwrap();
    dir
}

fn add(reg: &mut Registry, folder: &Path, kind: &str) -> Option<String> {
    let added = if kind == "adopted" {
        reg.register_adopted(folder, NOW)
    } else {
        reg.install(folder, NOW)
    };
    added.unwrap().addition
}

/// Both routes that add an app, through a first add, an update, a repair (the same version
/// again), turning it off and on, a reopen, a Remove and an add after it.
#[test]
fn an_addition_stays_over_updates_and_is_new_after_a_remove() {
    for kind in ["service", "adopted"] {
        let home = temp(&format!("{kind}-home"));
        let v1 = source(&format!("{kind}-v1"), kind, "0.1.0");
        let v2 = source(&format!("{kind}-v2"), kind, "0.2.0");
        let mut reg = Registry::open(&home, true).unwrap();

        let first = add(&mut reg, &v1, kind);
        assert!(first.is_some(), "{kind}");
        assert_eq!(secrets_addition(&home, ID).unwrap(), first, "{kind}");

        assert_eq!(add(&mut reg, &v2, kind), first, "{kind}: update");
        assert_eq!(add(&mut reg, &v2, kind), first, "{kind}: repair");
        reg.set_enabled(ID, false).unwrap();
        reg.set_enabled(ID, true).unwrap();
        let mut reg = Registry::open(&home, true).unwrap();
        assert_eq!(secrets_addition(&home, ID).unwrap(), first, "{kind}");
        assert_eq!(add(&mut reg, &v1, kind), first, "{kind}: go back");

        reg.remove(ID).unwrap();
        assert!(secrets_addition(&home, ID).is_err(), "{kind}: removed");
        let second = add(&mut reg, &v1, kind);
        assert!(second.is_some() && second != first, "{kind}: {second:?}");
        assert_eq!(secrets_addition(&home, ID).unwrap(), second, "{kind}");
    }
}

/// An app added before additions were recorded keeps none, so its names stay the old ones.
#[test]
fn an_app_added_before_keeps_no_addition_over_an_update() {
    for kind in ["service", "adopted"] {
        let home = temp(&format!("{kind}-old-home"));
        let v1 = source(&format!("{kind}-old-v1"), kind, "0.1.0");
        let v2 = source(&format!("{kind}-old-v2"), kind, "0.2.0");
        add(&mut Registry::open(&home, true).unwrap(), &v1, kind);
        // The record as an earlier Hideout wrote it.
        let file = home.join("inventory.json");
        let mut saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let record = saved["modules"][ID].as_object_mut().unwrap();
        assert!(record.remove("addition").is_some());
        std::fs::write(&file, saved.to_string()).unwrap();

        let mut reg = Registry::open(&home, true).unwrap();
        assert_eq!(add(&mut reg, &v2, kind), None, "{kind}");
        assert_eq!(secrets_addition(&home, ID).unwrap(), None, "{kind}");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("\"addition\""), "{text}");
    }
}

#[test]
fn a_list_that_cannot_be_read_answers_for_no_app() {
    let home = temp("broken-home");
    std::fs::write(home.join("inventory.json"), b"{ not json").unwrap();
    assert!(secrets_addition(&home, ID).is_err());
}

/// A lab module is in memory only: in a lab hub its folder is what adds it.
#[cfg(feature = "lab-switches")]
#[test]
fn a_lab_module_has_no_addition_in_its_lab_hub() {
    let home = temp("lab-home");
    std::fs::create_dir_all(home.join(hideout_registry::lab::LAB_MODULES_DIR).join(ID)).unwrap();
    assert!(secrets_addition(&home, ID).is_err(), "not a lab hub");
    // This test alone reads or sets these in this program.
    std::env::set_var("HIDEOUT_LAB", "1");
    std::env::set_var("HIDEOUT_CONFIG_DIR", &home);
    assert_eq!(secrets_addition(&home, ID), Ok(None));
    assert!(secrets_addition(&home, "example.add.absent").is_err());
}
