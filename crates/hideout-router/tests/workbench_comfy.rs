// SPDX-License-Identifier: MIT
//! #1859 (G4c): the Workbench's own `module.toml` now also declares the picture and video maker
//! as a local service. That is a permission change, so what must hold is: the real file still
//! installs and loads the ways the hub takes it (a sideload copy, an update from the version
//! before, a lab folder, the way the hub registers the Workbench, adopted, with every service kept); an update from the version before
//! asks about `local.service:comfyui` again and nothing else; and the sentence the user reads
//! about it is plain. Window-free, no process, no pipe.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::path::PathBuf;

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

fn consent_line() -> &'static str {
    concat!(
        "start Picture and video maker (python.exe) on this PC when it needs it. ",
        "It runs outside Workbench's limits and can keep running after Workbench closes. ",
        "Hideout stops it only if Hideout started it. When Workbench no longer needs it, ",
        "Hideout stops it at once, like End task in Task Manager, so it gets no chance to save first"
    )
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
    assert_eq!(line, consent_line());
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

/// The real file as the hub registers the Workbench (`discover::adopted_text` rewrites only
/// `kind` and `run[0]`): every `[[local_service]]` and every permission stays.
fn adopted(manifest: &str, exe: &str) -> String {
    let text = manifest
        .replace("kind = \"service\"", "kind = \"adopted\"")
        .replace(
            "run = [\"hideout-workbench.exe\"]",
            &format!("run = ['{exe}']"),
        );
    assert_ne!(text, manifest);
    text
}

/// The user's real update path: `register_adopted` of the file before, Allow, then of the new
/// file. Only the picture and video maker is asked again, as an ordinary ask the user's Allow
/// grants, and what the user allowed before is carried.
#[test]
fn the_real_file_updates_through_register_adopted_asking_only_about_the_new_service() {
    let install = temp("adopted-install");
    let exe_path = install.join("hideout-workbench.exe");
    std::fs::write(&exe_path, b"stand-in").unwrap();
    let exe = exe_path.display().to_string().replace('\\', "/");
    let mut reg = Registry::open(&temp("adopted-home"), true).unwrap();

    let write = |name: &str, text: &str| {
        let dir = temp(name);
        std::fs::write(dir.join("module.toml"), text).unwrap();
        dir
    };
    let old_text = adopted(&before(), &exe);
    reg.register_adopted(&write("adopted-old", &old_text), NOW, &|_, _| Ok(()))
        .expect("the file before registers");
    assert_eq!(
        reg.inventory.modules[ID].holder(),
        Holder::ThirdParty(Source::Sideload)
    );
    let list = reg.permission_list(ID).unwrap();
    let asked: Vec<String> = list
        .items
        .iter()
        .filter(|i| i.state == ItemState::Asked)
        .map(|i| i.raw.clone())
        .collect();
    assert!(asked.iter().any(|a| a == LMS), "{asked:?}");
    reg.approve_listed(ID, list.code(), &asked, &[], NOW, "dialog", false)
        .unwrap();
    let granted_before = reg.inventory.modules[ID].granted.clone();
    assert!(granted_before.iter().any(|g| g == LMS));
    assert!(!granted_before.iter().any(|g| g == COMFY));

    let new_text = adopted(REAL, &exe);
    reg.register_adopted(&write("adopted-new", &new_text), NOW, &|_, _| Ok(()))
        .expect("the real file registers as the update");
    let m = &reg.inventory.modules[ID];
    assert_eq!(
        m.granted, granted_before,
        "nothing allowed before is touched"
    );
    assert_eq!(m.pending_permissions, [COMFY]);
    let list = reg.permission_list(ID).unwrap();
    let item = list.items.iter().find(|i| i.raw == COMFY).expect("listed");
    assert_eq!(item.state, ItemState::Asked, "{item:?}");
    assert_ne!(item.group, Group::CantBeAllowed);
    // The only item the review asks about is the new one.
    let asked: Vec<&str> = list
        .items
        .iter()
        .filter(|i| i.state == ItemState::Asked)
        .map(|i| i.raw.as_str())
        .collect();
    assert_eq!(asked, [COMFY]);
    // The sentence is the manifest's own words for the registered file.
    let reg_m = Module::parse(&new_text, &Context::default()).unwrap();
    assert_eq!(
        reg_m.describe_permission(&hideout_contract::permission::Permission::LocalService(
            "comfyui".into()
        )),
        consent_line()
    );
    // Allowing it grants it.
    reg.approve_listed(
        ID,
        list.code(),
        &[COMFY.to_string()],
        &[],
        NOW,
        "dialog",
        false,
    )
    .unwrap();
    assert!(reg.inventory.modules[ID].granted.iter().any(|g| g == COMFY));
}
