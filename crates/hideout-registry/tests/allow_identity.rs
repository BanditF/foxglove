// SPDX-License-Identifier: MIT
//! An Allow is keyed to the app's identity (gap 3): the app id, the program's canonical path and
//! file name, and its arguments. A rebuild of that same file keeps the Allow; another path, file
//! name or arguments, or a wider list of requested permissions, asks again. Only the hub's own
//! dialog keys an Allow. Window-free, isolated scratch homes, no real registry.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::path::PathBuf;

use hideout_registry::keyboard::VoidReason;
use hideout_registry::{Failure, Registry};

const NOW: &str = "2026-11-17T12:00:00Z";
const LATER: &str = "2026-11-17T20:40:00Z";
const ID: &str = "foxglove";

fn temp(name: &str) -> PathBuf {
    let dir = crate::scratch::temp_dir()
        .join("hideout-identity-tests")
        .join(format!("{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn manifest(run: &[&str]) -> String {
    manifest_with(run, "\"hub.notify\", \"ui.window\"")
}

fn manifest_with(run: &[&str], perms: &str) -> String {
    let run: Vec<String> = run
        .iter()
        .map(|a| format!("\"{}\"", a.replace('\\', "/")))
        .collect();
    format!(
        "id = \"{ID}\"\nname = \"Foxglove\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
         family = \"foxglove\"\nhub = \"1.0\"\nrun = [{}]\napi = {{ foxglove = \"1.0\" }}\n\
         permissions = [{perms}]\n",
        run.join(", ")
    )
}

struct Fx {
    home: PathBuf,
    install: PathBuf,
    exe: PathBuf,
    folder: PathBuf,
    reg: Registry,
}

impl Fx {
    /// Points the manifest at `run` and re-adopts it, as `--adopt` does; returns a fresh
    /// registry read from disk.
    fn readopt(&mut self, run: &[&str]) {
        self.readopt_with(run, "\"hub.notify\", \"ui.window\"");
    }

    fn readopt_with(&mut self, run: &[&str], perms: &str) {
        std::fs::write(self.folder.join("module.toml"), manifest_with(run, perms)).unwrap();
        let mut other = Registry::open(&self.home, true).unwrap();
        other
            .register_adopted(&self.folder, NOW, &|_, _| Ok(()))
            .unwrap();
        self.reg = Registry::open(&self.home, true).unwrap();
    }

    fn bound(&self) -> hideout_registry::inventory::Bound {
        self.reg.inventory.modules[ID].bound.clone().unwrap()
    }

    fn granted(&self) -> Vec<String> {
        self.reg.inventory.modules[ID].granted.clone()
    }
}

fn fx(name: &str) -> Fx {
    let install = temp(&format!("{name}-install"));
    let exe = install.join("foxglove.exe");
    std::fs::write(&exe, b"build 1").unwrap();
    let folder = temp(&format!("{name}-manifest"));
    std::fs::write(
        folder.join("module.toml"),
        manifest(&[&exe.display().to_string()]),
    )
    .unwrap();
    let home = temp(&format!("{name}-home"));
    let mut reg = Registry::open(&home, true).unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    Fx {
        home,
        install,
        exe,
        folder,
        reg,
    }
}

fn allow(f: &mut Fx, by: &str, follow: bool) -> Result<(), Failure> {
    let list = f.reg.permission_list(ID)?;
    let all: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
    f.reg
        .approve_listed(ID, list.code(), &all, &[], NOW, by, follow)?;
    f.reg.set_enabled(ID, true)?;
    Ok(())
}

fn forge_key(f: &Fx, by: &str) {
    let path = f.home.join("inventory.json");
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let b = &mut v["modules"][ID]["bound"];
    let p = PathBuf::from(b["exe_path"].as_str().unwrap());
    b["keyed"] = serde_json::json!({
        "folder": p.parent().unwrap().display().to_string(),
        "file_name": p.file_name().unwrap().to_string_lossy(),
        "at": NOW,
        "by": by,
    });
    std::fs::write(&path, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
}

/// The change voids as it always did: refused at launch, every grant back to pending.
fn assert_voids(f: &mut Fx, why: VoidReason) {
    assert_eq!(f.reg.binding_void(ID), Some(why));
    assert_eq!(
        f.reg.pre_launch(ID).unwrap_err().id(),
        Some("trust.mismatch")
    );
    assert!(!f.reg.keep_followed(ID, LATER).unwrap());
    assert_eq!(f.reg.void_if_changed(ID, LATER).unwrap(), Some(why));
    assert!(f.granted().is_empty());
    assert!(f.bound().void);
    assert!(f.bound().attested.is_empty(), "{:?}", f.bound().attested);
}

// ---- rebuild keeps ----

#[test]
fn the_dialog_keys_the_allow_to_the_programs_path_without_any_box() {
    let mut f = fx("set");
    allow(&mut f, "dialog", false).unwrap();
    let b = f.bound();
    assert!(b.follow.is_none());
    let k = b.keyed.expect("keyed");
    assert_eq!((k.by.as_str(), k.at.as_str()), ("dialog", NOW));
    assert!(k.file_name.eq_ignore_ascii_case("foxglove.exe"));
    let canon = hideout_registry::keyboard::canonical_path(&f.install).unwrap();
    assert!(hideout_registry::keyboard::same_path(&k.folder, &canon));
    let again = Registry::open(&f.home, true).unwrap();
    assert_eq!(again.inventory.modules[ID], f.reg.inventory.modules[ID]);
}

#[test]
fn a_rebuild_from_the_same_path_keeps_the_allow_and_carries_everything() {
    let mut f = fx("rebuild");
    allow(&mut f, "dialog", false).unwrap();
    let (path, old) = f.reg.current_program(ID).unwrap();
    f.reg.allow_keyboard(ID, &path, &old, NOW).unwrap();
    for (n, bytes) in [b"build 2".as_slice(), b"build 3"].into_iter().enumerate() {
        std::fs::write(&f.exe, bytes).unwrap();
        assert_eq!(f.reg.binding_void(ID), None);
        assert!(f.reg.pre_launch(ID).is_ok());
        assert_eq!(f.reg.void_if_changed(ID, LATER).unwrap(), None);
        assert_eq!(f.granted(), ["hub.notify", "ui.window"]);
        let b = f.bound();
        assert!(!b.void);
        assert_eq!(b.attested.len(), n + 1);
        let a = b.attested.last().unwrap();
        assert_eq!((a.by.as_str(), a.at.as_str()), ("identity", LATER));
        assert_eq!(a.to_sha256, b.exe_sha256);
        // The Allow was for the app, not for one build: the keyboard record moved too.
        let (_, now_hash) = f.reg.current_program(ID).unwrap();
        let k = f.reg.inventory.modules[ID].keyboard.clone().unwrap();
        assert!(k.allows(&path, &now_hash));
    }
    // Kept on disk; a second check finds nothing new.
    let mut again = Registry::open(&f.home, true).unwrap();
    assert_eq!(again.inventory.modules[ID], f.reg.inventory.modules[ID]);
    assert!(!again.keep_followed(ID, LATER).unwrap());
}

#[test]
fn a_cli_allow_keys_nothing_and_a_rebuild_voids_as_before() {
    let mut f = fx("cli");
    allow(&mut f, "cli", false).unwrap();
    assert!(f.bound().keyed.is_none());
    std::fs::write(&f.exe, b"build 2").unwrap();
    assert_voids(&mut f, VoidReason::Changed);
}

#[test]
fn a_key_that_names_another_writer_is_no_key() {
    let mut f = fx("forged");
    allow(&mut f, "cli", false).unwrap();
    forge_key(&f, "cli");
    f.reg = Registry::open(&f.home, true).unwrap();
    std::fs::write(&f.exe, b"build 2").unwrap();
    assert_voids(&mut f, VoidReason::Changed);
}

#[test]
fn turning_the_keeping_off_in_settings_ends_the_key_too() {
    let mut f = fx("revoke");
    allow(&mut f, "dialog", false).unwrap();
    assert!(f.reg.stop_keeping(ID).unwrap());
    assert!(f.bound().keyed.is_none());
    assert!(!f.reg.stop_keeping(ID).unwrap());
    std::fs::write(&f.exe, b"build 2").unwrap();
    assert_voids(&mut f, VoidReason::Changed);
}

#[test]
fn a_deny_only_answer_keys_nothing() {
    let mut f = fx("deny");
    let list = f.reg.permission_list(ID).unwrap();
    let all: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
    f.reg
        .approve_listed(ID, list.code(), &[], &all, NOW, "dialog", false)
        .unwrap();
    assert!(f.bound().keyed.is_none());
}

// ---- widening asks ----

#[test]
fn a_wider_list_of_permissions_after_a_rebuild_waits_for_the_users_ok() {
    let mut f = fx("widen");
    allow(&mut f, "dialog", false).unwrap();
    std::fs::write(&f.exe, b"build 2").unwrap();
    let exe = f.exe.display().to_string();
    f.readopt_with(&[&exe], "\"hub.notify\", \"ui.window\", \"key.events\"");
    assert_eq!(f.reg.void_if_changed(ID, LATER).unwrap(), None);
    // What was allowed stays; the new item is not granted and waits.
    assert_eq!(f.granted(), ["hub.notify", "ui.window"]);
    assert!(!f.granted().iter().any(|g| g == "key.events"));
    let m = &f.reg.inventory.modules[ID];
    assert!(m.pending_permissions.iter().any(|p| p == "key.events"));
    let list = f.reg.permission_list(ID).unwrap();
    assert!(list.items.iter().any(|i| i.raw == "key.events"));
}

// ---- path change asks ----

#[test]
fn another_folder_voids_even_with_a_key() {
    let mut f = fx("folder");
    allow(&mut f, "dialog", false).unwrap();
    let other = temp("folder-other");
    let exe2 = other.join("foxglove.exe");
    std::fs::write(&exe2, b"build 2").unwrap();
    f.readopt(&[&exe2.display().to_string()]);
    assert_voids(&mut f, VoidReason::Moved);
}

#[test]
fn another_file_name_in_the_same_folder_voids_even_with_a_key() {
    let mut f = fx("name");
    allow(&mut f, "dialog", false).unwrap();
    let exe2 = f.install.join("other.exe");
    std::fs::write(&exe2, b"build 2").unwrap();
    f.readopt(&[&exe2.display().to_string()]);
    assert_voids(&mut f, VoidReason::Moved);
}

#[test]
fn changed_arguments_void_even_with_a_key() {
    let mut f = fx("args");
    allow(&mut f, "dialog", false).unwrap();
    let exe = f.exe.display().to_string();
    std::fs::write(&f.exe, b"build 2").unwrap();
    f.readopt(&[&exe, "--other"]);
    assert_voids(&mut f, VoidReason::Changed);
}

#[test]
fn a_swapped_file_from_a_different_path_never_rides_the_key() {
    let mut f = fx("swap");
    allow(&mut f, "dialog", false).unwrap();
    let other = temp("swap-other");
    let exe2 = other.join("foxglove.exe");
    std::fs::write(&exe2, b"evil").unwrap();
    f.readopt(&[&exe2.display().to_string()]);
    assert!(!f.reg.keep_followed(ID, LATER).unwrap());
    assert!(f.bound().attested.is_empty());
}

#[test]
fn a_void_binding_is_not_revived_by_its_key() {
    let mut f = fx("void");
    allow(&mut f, "dialog", false).unwrap();
    let other = temp("void-other");
    let exe2 = other.join("foxglove.exe");
    std::fs::write(&exe2, b"build 2").unwrap();
    f.readopt(&[&exe2.display().to_string()]);
    assert_eq!(
        f.reg.void_if_changed(ID, LATER).unwrap(),
        Some(VoidReason::Moved)
    );
    // Back to the first path with new bytes: the old key does not bring the Allow back.
    let exe = f.exe.display().to_string();
    std::fs::write(&f.exe, b"build 3").unwrap();
    f.readopt(&[&exe]);
    assert!(!f.reg.keep_followed(ID, LATER).unwrap());
    assert!(f.granted().is_empty());
}

#[test]
fn the_folder_box_is_the_narrower_choice_and_wins() {
    let mut f = fx("box");
    allow(&mut f, "dialog", true).unwrap();
    assert!(f.bound().follow.is_some());
    assert!(f.bound().keyed.is_none());
    std::fs::write(&f.exe, b"build 2").unwrap();
    assert!(f.reg.keep_followed(ID, LATER).unwrap());
    assert_eq!(f.bound().attested[0].by, "folder");
}

/// Gives Everyone (S-1-1-0) `rights` on `dir` through icacls, on this test's own scratch folder.
fn grant_everyone(dir: &std::path::Path, rights: &str) {
    use std::os::windows::process::CommandExt as _;
    let st = std::process::Command::new("icacls")
        .creation_flags(0x0800_0000)
        .arg(dir)
        .arg("/grant")
        .arg(format!("*S-1-1-0:{rights}"))
        .output()
        .unwrap();
    assert!(st.status.success(), "icacls failed");
}

#[test]
fn a_program_folder_other_accounts_can_write_is_not_carried() {
    let mut f = fx("open");
    allow(&mut f, "dialog", false).unwrap();
    grant_everyone(&f.install, "(OI)(CI)M");
    std::fs::write(&f.exe, b"build 2").unwrap();
    assert_voids(&mut f, VoidReason::Changed);
}
