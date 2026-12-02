// SPDX-License-Identifier: MIT
//! An app installed behind a junction (Arete's `venv` points at `versions\<build>`) is named by
//! the path its manifest declares, not by where the junction leads today, so a rebuild behind
//! the same junction keeps the Allow. The file the junction leads to must stay inside the install
//! folder the junction sits in; a link that leaves it is another path and asks again.
//! Window-free, scratch homes and temp folders only; the junctions are made and removed here.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use hideout_registry::dev_folder::DevProbes;
use hideout_registry::drive::SystemDrives;
use hideout_registry::keyboard::{same_path, VoidReason};
use hideout_registry::sync_root::{SyncAnswer, SyncProbe};
use hideout_registry::{Failure, Registry};

const NOW: &str = "2026-12-02T12:00:00Z";
const LATER: &str = "2026-12-02T20:40:00Z";
const ID: &str = "foxglove";

fn temp(name: &str) -> PathBuf {
    let dir = crate::scratch::temp_dir()
        .join("hideout-junction-tests")
        .join(format!("{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn manifest(run: &[&str]) -> String {
    let run: Vec<String> = run
        .iter()
        .map(|a| format!("\"{}\"", a.replace('\\', "/")))
        .collect();
    format!(
        "id = \"{ID}\"\nname = \"Foxglove\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
         family = \"foxglove\"\nhub = \"1.0\"\nrun = [{}]\napi = {{ foxglove = \"1.0\" }}\n\
         permissions = [\"hub.notify\", \"ui.window\"]\n",
        run.join(", ")
    )
}

/// Points `link` at `target` as a junction (no window).
fn junction(link: &Path, target: &Path) {
    use std::os::windows::process::CommandExt as _;
    let out = std::process::Command::new("cmd")
        .creation_flags(0x0800_0000)
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(out.status.success(), "mklink failed: {out:?}");
}

/// Takes the junction away (the folder it led to stays).
fn unlink(link: &Path) {
    std::fs::remove_dir(link).unwrap();
}

struct Fx {
    home: PathBuf,
    /// The install folder: `versions\<build>` below it and the junction `venv` in it.
    root: PathBuf,
    venv: PathBuf,
    folder: PathBuf,
    reg: Registry,
}

impl Drop for Fx {
    fn drop(&mut self) {
        // The junction first, so nothing below it is reached through it.
        let _ = std::fs::remove_dir(&self.venv);
        for d in [&self.root, &self.folder, &self.home] {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

fn build(root: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let dir = root.join("versions").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("arete.exe"), bytes).unwrap();
    dir
}

impl Fx {
    fn readopt(&mut self, run: &[&str]) {
        std::fs::write(self.folder.join("module.toml"), manifest(run)).unwrap();
        let mut other = Registry::open(&self.home, true).unwrap();
        other
            .register_adopted(&self.folder, NOW, &|_, _| Ok(()))
            .unwrap();
        self.reg = Registry::open(&self.home, true).unwrap();
    }

    /// A new build, with the junction moved to it (as an install does).
    fn install(&mut self, name: &str, bytes: &[u8]) -> PathBuf {
        let dir = build(&self.root, name, bytes);
        unlink(&self.venv);
        junction(&self.venv, &dir);
        dir
    }

    fn declared(&self) -> String {
        self.venv.join("arete.exe").display().to_string()
    }

    fn bound(&self) -> hideout_registry::inventory::Bound {
        self.reg.inventory.modules[ID].bound.clone().unwrap()
    }

    fn granted(&self) -> Vec<String> {
        self.reg.inventory.modules[ID].granted.clone()
    }
}

fn fx(name: &str) -> Fx {
    let root = temp(&format!("{name}-arete"));
    let first = build(&root, "b1", b"build 1");
    let venv = root.join("venv");
    junction(&venv, &first);
    let folder = temp(&format!("{name}-manifest"));
    let declared = venv.join("arete.exe").display().to_string();
    std::fs::write(folder.join("module.toml"), manifest(&[&declared])).unwrap();
    let home = temp(&format!("{name}-home"));
    let mut reg = Registry::open(&home, true).unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    Fx {
        home,
        root,
        venv,
        folder,
        reg,
    }
}

fn allow(f: &mut Fx, by: &str) -> Result<(), Failure> {
    let list = f.reg.permission_list(ID)?;
    let all: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
    f.reg
        .approve_listed(ID, list.code(), &all, &[], NOW, by, false)?;
    f.reg.set_enabled(ID, true)?;
    Ok(())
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

// ---- rebuild through the junction keeps ----

#[test]
fn the_allow_names_the_declared_path_not_where_the_junction_leads() {
    let mut f = fx("names");
    allow(&mut f, "dialog").unwrap();
    let b = f.bound();
    let canon_root = hideout_registry::keyboard::canonical_path(&f.root).unwrap();
    let want = format!("{canon_root}\\venv\\arete.exe");
    assert!(same_path(&b.exe_path, &want), "{} vs {want}", b.exe_path);
    let k = b.keyed.expect("keyed");
    assert!(same_path(&k.folder, &format!("{canon_root}\\venv")));
}

#[test]
fn a_rebuild_through_the_junction_keeps_the_allow() {
    let mut f = fx("rebuild");
    allow(&mut f, "dialog").unwrap();
    let before = f.bound().exe_path;
    for (n, name) in ["b2", "b3"].into_iter().enumerate() {
        let dir = f.install(name, format!("build {name}").as_bytes());
        assert_eq!(f.reg.binding_void(ID), None);
        // The check at the start is made on the file the hub holds open: the real file the
        // junction leads to, which is no longer the file of the first build.
        let target = hideout_registry::keyboard::canonical_path(&dir.join("arete.exe")).unwrap();
        let hash = foxglove_plugin_trust::sha256_hex(&std::fs::read(&target).unwrap());
        assert_eq!(f.reg.void_if_changed(ID, LATER).unwrap(), None);
        assert_eq!(f.reg.binding_void_pinned(ID, &target, &hash), None);
        assert_eq!(f.granted(), ["hub.notify", "ui.window"]);
        let b = f.bound();
        assert!(!b.void);
        assert_eq!(b.exe_path, before, "the path Hideout registered stays");
        assert_eq!(b.attested.len(), n + 1);
        assert_eq!(b.attested.last().unwrap().by, "identity");
        assert_eq!(b.exe_sha256, hash);
    }
    // Kept on disk; a second check finds nothing new.
    let mut again = Registry::open(&f.home, true).unwrap();
    assert_eq!(again.inventory.modules[ID], f.reg.inventory.modules[ID]);
    assert!(!again.keep_followed(ID, LATER).unwrap());
}

#[test]
fn a_pinned_file_that_is_not_where_the_junction_leads_is_another_path() {
    let mut f = fx("pinned-other");
    allow(&mut f, "dialog").unwrap();
    let other = temp("pinned-other-elsewhere");
    let exe = other.join("arete.exe");
    std::fs::write(&exe, b"build 1").unwrap();
    let canon = hideout_registry::keyboard::canonical_path(&exe).unwrap();
    let hash = foxglove_plugin_trust::sha256_hex(b"build 1");
    // Same bytes, but not the file the declared path leads to: not the allowed place.
    assert_eq!(
        f.reg.binding_void_pinned(ID, &canon, &hash),
        Some(VoidReason::Moved)
    );
}

#[test]
fn the_installer_attests_a_new_build_behind_the_junction() {
    // An Allow with no key (the CLI), carried by the signed-update path alone.
    let mut f = fx("attest");
    allow(&mut f, "cli").unwrap();
    assert!(f.bound().keyed.is_none());
    f.install("b2", b"build b2");
    f.reg.attest_update(ID, "1.1.0", "updater", LATER).unwrap();
    assert_eq!(f.reg.binding_void(ID), None);
    assert_eq!(f.bound().attested.last().unwrap().by, "updater");
}

// ---- a link that leaves the install folder is another path ----

#[test]
fn a_junction_moved_outside_the_install_folder_asks_again() {
    let mut f = fx("escape");
    allow(&mut f, "dialog").unwrap();
    let outside = temp("escape-outside");
    let dir = outside.join("b9");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("arete.exe"), b"build 9").unwrap();
    unlink(&f.venv);
    junction(&f.venv, &dir);
    assert!(!f.reg.keep_followed(ID, LATER).unwrap());
    assert_voids(&mut f, VoidReason::Moved);
}

#[test]
fn an_update_behind_a_junction_that_leaves_the_install_folder_is_not_attested() {
    let mut f = fx("escape-attest");
    allow(&mut f, "cli").unwrap();
    let outside = temp("escape-attest-outside");
    let dir = outside.join("b9");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("arete.exe"), b"build 9").unwrap();
    unlink(&f.venv);
    junction(&f.venv, &dir);
    assert!(f.reg.attest_update(ID, "1.1.0", "updater", LATER).is_err());
    assert!(f.bound().attested.is_empty());
}

// ---- the declared path, its name and arguments still count ----

#[test]
fn a_changed_declared_path_asks_again_even_for_the_same_file() {
    let mut f = fx("declared");
    allow(&mut f, "dialog").unwrap();
    // The same bytes, named by where the junction leads instead of by the junction.
    let direct = f.root.join("versions").join("b1").join("arete.exe");
    f.readopt(&[&direct.display().to_string()]);
    assert_voids(&mut f, VoidReason::Moved);
}

#[test]
fn another_file_name_behind_the_junction_asks_again() {
    let mut f = fx("name");
    allow(&mut f, "dialog").unwrap();
    std::fs::write(f.venv.join("other.exe"), b"build 2").unwrap();
    let other = f.venv.join("other.exe").display().to_string();
    f.readopt(&[&other]);
    assert_voids(&mut f, VoidReason::Moved);
}

#[test]
fn changed_arguments_ask_again_behind_the_junction() {
    let mut f = fx("args");
    allow(&mut f, "dialog").unwrap();
    f.install("b2", b"build b2");
    let declared = f.declared();
    f.readopt(&[&declared, "--other"]);
    assert_voids(&mut f, VoidReason::Changed);
}

#[test]
fn a_cli_allow_keys_nothing_and_a_rebuild_behind_the_junction_voids() {
    let mut f = fx("cli");
    allow(&mut f, "cli").unwrap();
    assert!(f.bound().keyed.is_none());
    f.install("b2", b"build b2");
    assert_voids(&mut f, VoidReason::Changed);
}

#[test]
fn turning_the_keeping_off_ends_it_behind_the_junction_too() {
    let mut f = fx("revoke");
    allow(&mut f, "dialog").unwrap();
    assert!(f.reg.stop_keeping(ID).unwrap());
    f.install("b2", b"build b2");
    assert_voids(&mut f, VoidReason::Changed);
}

#[test]
fn a_wider_list_after_a_rebuild_behind_the_junction_waits_for_the_users_ok() {
    let mut f = fx("widen");
    allow(&mut f, "dialog").unwrap();
    f.install("b2", b"build b2");
    let declared = f.declared();
    std::fs::write(
        f.folder.join("module.toml"),
        manifest(&[&declared]).replace("\"ui.window\"", "\"ui.window\", \"key.events\""),
    )
    .unwrap();
    let mut other = Registry::open(&f.home, true).unwrap();
    other
        .register_adopted(&f.folder, NOW, &|_, _| Ok(()))
        .unwrap();
    f.reg = Registry::open(&f.home, true).unwrap();
    assert_eq!(f.reg.void_if_changed(ID, LATER).unwrap(), None);
    assert_eq!(f.granted(), ["hub.notify", "ui.window"]);
    assert!(f.reg.inventory.modules[ID]
        .pending_permissions
        .iter()
        .any(|p| p == "key.events"));
}

// ---- the same checks as any key, on the file the junction leads to ----

fn grant_everyone(dir: &Path, rights: &str) {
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
fn an_install_folder_other_accounts_can_write_gets_no_key() {
    let mut f = fx("open-root");
    // The folder itself only (no inheritance): the junction could be put somewhere else.
    grant_everyone(&f.root, "M");
    allow(&mut f, "dialog").unwrap();
    // No link leniency: the Allow names the file the link leads to, so a rebuild is another path.
    assert!(f.bound().exe_path.to_lowercase().contains("versions"));
    f.install("b2", b"build b2");
    assert_voids(&mut f, VoidReason::Moved);
}

/// The follow-folder Allow (the older box) gets no link leniency either when the install folder
/// can be changed by other accounts: a link moved to a new build there asks again.
#[test]
fn a_follow_allow_in_an_install_folder_others_can_write_asks_again_after_a_retarget() {
    let mut f = fx("open-root-follow");
    grant_everyone(&f.root, "M");
    let list = f.reg.permission_list(ID).unwrap();
    let all: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
    f.reg
        .approve_listed(ID, list.code(), &all, &[], NOW, "dialog", true)
        .unwrap();
    f.reg.set_enabled(ID, true).unwrap();
    f.install("b2", b"build b2");
    assert_voids(&mut f, VoidReason::Moved);
}

/// Answers "synced" for a path that does not go through the junction.
struct SyncBehind(String);

impl SyncProbe for SyncBehind {
    fn check(&self, p: &str) -> SyncAnswer {
        if p.to_lowercase().contains(&self.0) {
            SyncAnswer::Synced
        } else {
            SyncAnswer::Local
        }
    }
}

#[test]
fn a_file_the_junction_leads_to_in_a_synced_folder_gets_no_key() {
    let mut f = fx("synced-target");
    f.reg.set_dev_probes(DevProbes {
        drives: Arc::new(SystemDrives),
        sync: Arc::new(SyncBehind("versions".into())),
    });
    allow(&mut f, "dialog").unwrap();
    assert!(f.bound().keyed.is_none());
    f.install("b2", b"build b2");
    assert_voids(&mut f, VoidReason::Changed);
}

// ---- the real Arete folder shape ----
//
// `Programs\Arete` as the installer lays it out: `hideout\module.toml` inside the install folder,
// `venv` a junction to `versions\<build>`, the program at `venv\Scripts\arete.exe`. On the real
// install the folder inherits Modify for other accounts (Codex sandbox users) from
// `AppData\Local`, so the rule "install folder closed to other accounts" refuses the link there.

/// Builds `<temp>\Programs\Arete` in the real shape. With `inherited_modify` an account other
/// than you, SYSTEM and Administrators (here Users) holds an inherited Modify entry, as the real
/// folder does; the grant is on `Programs` and flows down.
fn fx_real(name: &str, inherited_modify: bool) -> (Fx, PathBuf) {
    let programs = temp(&format!("{name}-programs"));
    let root = programs.join("Arete");
    let first = root.join("versions").join("20261201-224047-ffe8be4");
    std::fs::create_dir_all(first.join("Scripts")).unwrap();
    std::fs::write(first.join("Scripts").join("arete.exe"), b"build 1").unwrap();
    std::fs::create_dir_all(root.join("hideout")).unwrap();
    std::fs::write(root.join("install.json"), b"{}").unwrap();
    let venv = root.join("venv");
    junction(&venv, &first);
    let folder = root.join("hideout");
    let declared = venv.join("Scripts").join("arete.exe").display().to_string();
    std::fs::write(folder.join("module.toml"), manifest(&[&declared])).unwrap();
    if inherited_modify {
        use std::os::windows::process::CommandExt as _;
        let st = std::process::Command::new("icacls")
            .creation_flags(0x0800_0000)
            .arg(&programs)
            .arg("/grant")
            .arg("*S-1-5-32-545:(OI)(CI)M")
            .output()
            .unwrap();
        assert!(st.status.success(), "icacls failed");
    }
    let home = temp(&format!("{name}-home"));
    let mut reg = Registry::open(&home, true).unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    (
        Fx {
            home,
            root,
            venv,
            folder,
            reg,
        },
        programs,
    )
}

#[test]
fn the_real_arete_shape_with_a_closed_install_folder_keeps_the_junction_path() {
    let (mut f, programs) = fx_real("real-closed", false);
    allow(&mut f, "dialog").unwrap();
    let bound = f.bound().exe_path;
    assert!(
        same_path(
            &bound,
            &f.venv
                .join("Scripts")
                .join("arete.exe")
                .display()
                .to_string()
        ),
        "{bound}"
    );
    drop(f);
    let _ = std::fs::remove_dir_all(programs);
}

#[test]
fn the_real_arete_shape_with_an_inherited_other_account_entry_says_who() {
    let (mut f, programs) = fx_real("real-inherited", true);
    let who = hideout_registry::dev_folder::folder_other_writers(&f.root.display().to_string());
    assert!(who.iter().any(|s| s == "S-1-5-32-545"), "{who:?}");
    allow(&mut f, "dialog").unwrap();
    // Refused as designed: another account can change the folder, so the resolved file is named.
    assert!(f.bound().exe_path.to_lowercase().contains("versions"));
    drop(f);
    let _ = std::fs::remove_dir_all(programs);
}
