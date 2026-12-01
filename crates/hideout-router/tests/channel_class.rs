// SPDX-License-Identifier: MIT
//! The router and the permission dialog take a live stream's class from the same lookup
//! (contract §6.2, #1634). Window-free.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::collections::BTreeMap;
use std::path::PathBuf;

use hideout_contract::module::Visibility;
use hideout_registry::trust::{Accepted, Catalog, Entry};
use hideout_registry::Registry;
use hideout_router::ModuleEntry;
use serde_json::{json, Value};

const FROM: &str = "lights";

fn files() -> BTreeMap<String, String> {
    BTreeMap::from([("module.toml".to_string(), "aa".to_string())])
}

/// A catalog of `source` listing the provider's version with `channels`.
fn catalog(source: &str, channels: Value) -> Accepted {
    let entry: Entry = serde_json::from_value(json!({
        "id": FROM, "version": "1.0.0", "sha256": "00", "files": files(), "channels": channels,
    }))
    .unwrap();
    Accepted {
        anchor: "test-user".into(),
        source: source.into(),
        visibility: Visibility::Private,
        catalog: Catalog {
            family: "user".into(),
            epoch: 0,
            sequence: 1,
            expires: "2099-01-01T00:00:00Z".into(),
            modules: vec![entry],
            revocations: vec![],
        },
    }
}

/// The router's class of `feed`, which must be the one the dialog is given.
fn agreed(reg: &Registry) -> String {
    let entry = ModuleEntry::from_registry(reg, FROM).unwrap();
    // A stream the router doesn't list has no class there, which counts as unknown.
    let routed = entry.channel_risk.get("feed").cloned();
    let routed = routed.unwrap_or_else(|| "unknown".into());
    assert_eq!(routed, reg.channel_shown(FROM, "feed").0.word());
    routed
}

/// A registry with the provider as an adopted app, and its folder of test files.
fn fx(test: &str) -> (Registry, PathBuf) {
    let dir = scratch::temp_dir()
        .join("hideout-channel-class-tests")
        .join(format!("{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let folder = dir.join(FROM);
    std::fs::create_dir_all(&folder).unwrap();
    // A program file of the app's own: plain text, never run.
    let exe = folder.join("app.exe");
    std::fs::write(&exe, b"program").unwrap();
    let exe = exe.display().to_string().replace('\\', "/");
    let text = format!(
        "id = \"{FROM}\"\nname = \"Example Lights\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
         family = \"arete\"\nhub = \"1.0\"\nrun = [\"{exe}\"]\napi = {{ arete = \"1.0\" }}\n"
    );
    std::fs::write(folder.join("module.toml"), text).unwrap();
    let mut reg = Registry::open(&dir.join("home"), true).unwrap();
    reg.register_adopted(&folder, "2026-12-01T12:00:00Z", &|_, _| Ok(()))
        .unwrap();
    (reg, dir)
}

/// The provider as installed from the source `own`.
fn installed_from_own(reg: &mut Registry) {
    let m = reg.inventory.modules.get_mut(FROM).unwrap();
    m.source = "own".into();
    m.anchor = Some("test-user".into());
    m.files = files();
}

#[test]
fn the_router_has_the_class_the_dialog_is_given() {
    let (mut reg, dir) = fx("class");

    // Listed, but not by the catalog entry of this installed copy.
    let normal = json!({ "capability": "Colours", "risk": "normal" });
    reg.trust.catalogs = vec![catalog("own", json!({ "feed": normal }))];
    assert_eq!(agreed(&reg), "unknown");

    installed_from_own(&mut reg);
    let long = "a".repeat(161);
    for (offer, class) in [
        (
            json!({ "capability": "Colours", "risk": "normal" }),
            "normal",
        ),
        (
            json!({ "capability": "Names", "risk": "sensitive" }),
            "sensitive",
        ),
        (json!({ "capability": "Every key", "risk": "keys" }), "keys"),
        (json!({ "capability": "Colours", "risk": "" }), "unknown"),
        (
            json!({ "capability": "Colours", "risk": "secret" }),
            "unknown",
        ),
        (json!({ "capability": "", "risk": "normal" }), "unknown"),
        (
            json!({ "capability": "\u{3164}", "risk": "normal" }),
            "unknown",
        ),
        (json!({ "capability": long, "risk": "normal" }), "sensitive"),
    ] {
        reg.trust.catalogs = vec![catalog("own", json!({ "feed": offer }))];
        assert_eq!(agreed(&reg), class, "{offer}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_router_lists_the_streams_of_the_installed_copys_own_entry() {
    let (mut reg, dir) = fx("listed");
    let normal = json!({ "capability": "Colours", "risk": "normal" });
    // Another source's entry for the same id and version comes first.
    reg.trust.catalogs = vec![
        catalog("else", json!({ "other": normal })),
        catalog("own", json!({ "feed": normal })),
    ];
    let listed = |reg: &Registry| ModuleEntry::from_registry(reg, FROM).unwrap().channel_risk;
    let only = |channel: &str, class: &str| -> BTreeMap<String, String> {
        BTreeMap::from([(channel.into(), class.into())])
    };
    // An adopted app has no catalog entry: no stream is listed from one.
    assert_eq!(listed(&reg), BTreeMap::new());
    installed_from_own(&mut reg);
    assert_eq!(listed(&reg), only("feed", "normal"));
    let _ = std::fs::remove_dir_all(&dir);
}
