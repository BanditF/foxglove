// SPDX-License-Identifier: MIT
//! The **Use dev folders** switch and the gate in front of a rebuild restart: an app allowed with
//! the switch on carries a rebuild; off refuses at once; back on, it asks for an Allow again
//! before anything carries. Window-free.

use std::path::{Path, PathBuf};

use hideout_registry::keyboard::VoidReason;
use hideout_registry::{DevFlags, Registry};
use hideout_supervisor::driver::{rebuild_gate, rebuild_preflight};
use hideout_supervisor::sha256_file;

#[path = "../../../tests/support/scratch.rs"]
mod scratch;
use scratch::Scratch;

const NOW: &str = "2026-11-19T12:00:00Z";
const ID: &str = "foxglove";

fn temp(name: &str) -> Scratch {
    Scratch::new("hideout-switch-carry", name)
}

fn open(home: &Path) -> Registry {
    Registry::open_with(home, DevFlags::OFF).unwrap()
}

fn allow(reg: &mut Registry) {
    let list = reg.permission_list(ID).unwrap();
    let chosen = vec!["hub.notify".to_string()];
    reg.approve_listed(ID, list.code(), &chosen, &[], NOW, "dialog", false)
        .unwrap();
    reg.set_enabled(ID, true).unwrap();
}

/// Writes a new build and returns its digest.
fn rebuild(exe: &PathBuf, bytes: &[u8]) -> String {
    std::fs::write(exe, bytes).unwrap();
    sha256_file(exe).unwrap()
}

#[test]
fn a_rebuild_carries_only_while_the_switch_stays_on() {
    let out = temp("out");
    let exe = out.join("foxglove.exe");
    std::fs::write(&exe, b"build 1").unwrap();
    let folder = temp("manifest");
    let run = exe
        .display()
        .to_string()
        .replace(std::path::MAIN_SEPARATOR, "/");
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"Foxglove\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
             family = \"foxglove\"\nhub = \"1.0\"\nrun = [\"{run}\"]\n\
             api = {{ foxglove = \"1.0\" }}\npermissions = [\"hub.notify\"]\n"
        ),
    )
    .unwrap();
    let home = temp("home");
    let mut reg = open(&home);
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    reg.set_dev_on(true).unwrap();
    reg.add_dev_folder(&out.display().to_string()).unwrap();
    allow(&mut reg);
    // These tests are about the dev-folder carry: the identity key (own tests) is cleared.
    reg.stop_keeping(ID).unwrap();
    assert!(
        reg.dev_folder_of(ID).is_some(),
        "allowed with the switch on"
    );

    let second = rebuild(&exe, b"build 2");
    rebuild_preflight(&open(&home), ID, Some("old"), &second).expect("carries");

    // Off: refused at once, even by a registry opened while it was on.
    let stale = open(&home);
    reg.set_dev_on(false).unwrap();
    assert_eq!(
        rebuild_gate(&stale, ID, None, &second),
        Err("developer mode is off")
    );
    let third = rebuild(&exe, b"build 3");
    let off = open(&home);
    assert!(rebuild_preflight(&off, ID, Some("old"), &third).is_err());
    assert!(off.dev_folder_of(ID).is_none());
    assert_eq!(off.binding_void(ID), Some(VoidReason::Changed));

    // On again enrols nothing by itself.
    let mut again = open(&home);
    again.set_dev_on(true).unwrap();
    assert!(again.dev_folder_of(ID).is_none());
    assert!(rebuild_preflight(&open(&home), ID, Some("old"), &third).is_err());

    // The user's next Allow does, and the build after it carries.
    again.void_if_changed(ID, NOW).unwrap();
    allow(&mut again);
    again.stop_keeping(ID).unwrap();
    assert!(again.dev_folder_of(ID).is_some());
    let fourth = rebuild(&exe, b"build 4");
    rebuild_preflight(&open(&home), ID, Some("old"), &fourth).expect("carries again");
}
