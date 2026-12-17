// SPDX-License-Identifier: MIT
//! #1859 (G4c): the Workbench's own `module.toml` now also declares the picture and video maker
//! as a local service. That is a permission change, so what must hold is: the real file still
//! installs and loads the ways the hub takes it (a sideload copy, an update from the version
//! before, a lab folder, an adopted copy without the service); an update from the version before
//! asks about `local.service:comfyui` again and nothing else; and the sentence the user reads
//! about it is plain. Window-free, no process, no pipe.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::path::{Path, PathBuf};

use hideout_contract::capability::{Holder, Source};
use hideout_contract::module::{Context, Module};
use hideout_registry::lab::LAB_MODULES_DIR;
use hideout_registry::permission::{Group, ItemState};
use hideout_registry::Registry;

const REAL: &str = include_str!("../../hideout-workbench/module.toml");
const ID: &str = "hideout.workbench";
const COPY: &str = "example.private.workbench";
const COMFY: &str = "local.service:comfyui";
const LMS: &str = "local.service:lm-studio";
const NOW: &str = "2026-12-17T12:00:00Z";

/// Words a page or dialog the user reads must never use.
const BANNED: &[&str] = &[
    "module", "plugin", "hash", "grant", "provider", "runner", "vendor", "token", "sdk", "acp",
    "hub", "vram",
];

fn temp(name: &str) -> PathBuf {
    let dir = crate::scratch::temp_dir()
        .join("hideout-workbench-comfy-tests")
        .join(format!("{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The manifest as it was before this change: no picture and video maker, hub 1.16.
fn before() -> String {
    let at = REAL
        .find("# (G4c, #1859)")
        .expect("the comfyui block's first comment");
    REAL[..at]
        .replace("\"local.service:comfyui\", ", "")
        .replace("hub = \"1.17\"", "hub = \"1.16\"")
        .replace("version = \"0.1.0\"", "version = \"0.0.9\"")
}

/// A sideload copy: the Workbench's own id is first-party, which no sideload may take, so the
/// copy has another id and family and is private; everything else is the real text.
fn folder(name: &str, manifest: &str) -> PathBuf {
    let dir = temp(name);
    let text = manifest
        .replace(
            "id = \"hideout.workbench\"",
            "id = \"example.private.workbench\"",
        )
        .replace("family = \"hideout\"", "family = \"third-party\"")
        .replace(
            "kind = \"service\"",
            "kind = \"service\"
visibility = \"private\"",
        );
    std::fs::write(dir.join("module.toml"), text).unwrap();
    std::fs::write(dir.join("hideout-workbench.exe"), b"stand-in").unwrap();
    dir
}

fn words(line: &str) -> Vec<String> {
    line.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_ascii_lowercase())
        .collect()
}

#[test]
fn the_real_file_reads_and_names_the_service_it_asks_for() {
    let m = Module::parse(REAL, &Context::default()).expect("the Workbench's manifest reads");
    let perms: Vec<String> = m.permissions.iter().map(|c| c.to_string()).collect();
    assert!(perms.iter().any(|p| p == COMFY), "{perms:?}");
    assert!(perms.iter().any(|p| p == LMS), "{perms:?}");
    let ids: Vec<&str> = m.local_services.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["lm-studio", "comfyui"]);
    // The old file is the same without it: the update is one permission and the hub version.
    let old = Module::parse(&before(), &Context::default()).expect("the earlier manifest reads");
    let old_perms: Vec<String> = old.permissions.iter().map(|c| c.to_string()).collect();
    let added: Vec<&String> = perms.iter().filter(|p| !old_perms.contains(p)).collect();
    assert_eq!(added, [COMFY]);
    assert_eq!(old.local_services.len(), 1);
}

#[test]
fn an_update_from_the_version_before_asks_about_the_new_service_only() {
    let home = temp("update-home");
    let mut reg = Registry::open(&home, true).unwrap();
    reg.install(&folder("update-src", &before()), NOW, &|_, _| Ok(()))
        .expect("the earlier file installs");
    let list = reg.permission_list(COPY).unwrap();
    let asked: Vec<String> = list
        .items
        .iter()
        .filter(|i| i.state == ItemState::Asked)
        .map(|i| i.raw.clone())
        .collect();
    assert!(asked.iter().any(|a| a == LMS), "{asked:?}");
    reg.approve_listed(COPY, list.code(), &asked, &[], NOW, "dialog", false)
        .unwrap();
    let granted_before = reg.inventory.modules[COPY].granted.clone();
    assert!(granted_before.iter().any(|g| g == LMS));

    reg.install(&folder("update-src", REAL), NOW, &|_, _| Ok(()))
        .expect("the real file installs as the update");
    let m = &reg.inventory.modules[COPY];
    // Nothing the user allowed is touched, and the new service is not allowed by the update.
    assert_eq!(m.granted, granted_before);
    assert_eq!(m.pending_permissions, [COMFY]);

    let list = reg.permission_list(COPY).unwrap();
    let item = list.items.iter().find(|i| i.raw == COMFY).expect("listed");
    assert_eq!(item.state, ItemState::Asked, "{item:?}");
    assert_ne!(item.group, Group::CantBeAllowed);
    // The consent line the review dialog reads (the manifest's own words for the service):
    // plain, names what runs and that it is ended at once.
    let m = Module::parse(REAL, &Context::default()).unwrap();
    let perm = hideout_contract::permission::Permission::LocalService("comfyui".into());
    let line = m.describe_permission(&perm);
    assert_eq!(
        line,
        concat!(
            "start Picture and video maker (python.exe) on this PC when it needs it. ",
            "It runs outside Workbench's limits and can keep running after Workbench closes. ",
            "Hideout stops it only if Hideout started it. When Workbench no longer needs it, ",
            "Hideout stops it at once, like End task in Task Manager, so it gets no chance to save first"
        )
    );
    for w in words(&line) {
        assert!(!BANNED.contains(&w.as_str()), "banned word {w} in {line}");
    }
    assert!(!line.contains("LM Studio"));
}

#[test]
fn the_lab_loads_the_real_file_and_grants_what_it_asks() {
    let home = temp("lab-home");
    let dir = home.join(LAB_MODULES_DIR).join(ID);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("module.toml"), REAL).unwrap();
    std::fs::write(dir.join("hideout-workbench.exe"), b"stand-in").unwrap();
    let mut reg = Registry::open(&home, false).unwrap();
    reg.load_lab();
    assert!(
        reg.inventory.modules.contains_key(ID),
        "{:?}",
        reg.lab_report
    );
    let granted = &reg.inventory.modules[ID].granted;
    assert!(granted.iter().any(|g| g == COMFY), "{granted:?}");
    assert!(granted.iter().any(|g| g == LMS), "{granted:?}");
}

/// An adopted copy (the way PR 2026's test registers the file) still registers with the new
/// permission left out, as the real file's services are not part of an adopted file.
#[test]
fn an_adopted_copy_of_the_real_file_still_registers() {
    let install = temp("adopted-install");
    std::fs::write(install.join("hideout-workbench.exe"), b"stand-in").unwrap();
    let exe = install
        .join("hideout-workbench.exe")
        .display()
        .to_string()
        .replace('\\', "/");
    let m = Module::parse(REAL, &Context::default()).unwrap();
    let perms: Vec<String> = m
        .permissions
        .iter()
        .map(|c| c.to_string())
        .filter(|p| !p.starts_with("local.service:"))
        .map(|p| format!("\"{p}\""))
        .collect();
    let adopted = temp("adopted-manifest");
    std::fs::write(
        adopted.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"Workbench\"\nversion = \"0.1.0\"\nkind = \"adopted\"\nfamily = \"hideout\"\nhub = \"1.17\"\nrun = ['{exe}']\npermissions = [{}]\n",
            perms.join(", ")
        ),
    )
    .unwrap();
    let mut reg = Registry::open(&temp("adopted-home"), true).unwrap();
    reg.register_adopted(&adopted, NOW, &|_, _| Ok(())).unwrap();
    assert_eq!(
        reg.inventory.modules[ID].holder(),
        Holder::ThirdParty(Source::Sideload)
    );
    let _: &Path = &adopted;
}
