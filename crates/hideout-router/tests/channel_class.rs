// SPDX-License-Identifier: MIT
//! The router and the permission dialog take a live stream's class from the same lookup
//! (contract §6.2, #1634). Window-free.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::collections::BTreeMap;

use hideout_contract::module::Visibility;
use hideout_registry::trust::{Accepted, Catalog, Entry};
use hideout_registry::Registry;
use hideout_router::ModuleEntry;
use serde_json::{json, Value};

const FROM: &str = "lights";

fn files() -> BTreeMap<String, String> {
    BTreeMap::from([("module.toml".to_string(), "aa".to_string())])
}

/// A catalog of `source` listing the provider's version with the stream `feed` as `offer`.
fn catalog(source: &str, offer: Value) -> Accepted {
    let entry: Entry = serde_json::from_value(json!({
        "id": FROM, "version": "1.0.0", "sha256": "00", "files": files(),
        "channels": { "feed": offer },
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
    let routed = entry.channel_risk["feed"].clone();
    assert_eq!(routed, reg.channel_shown(FROM, "feed").0.word());
    routed
}

#[test]
fn the_router_has_the_class_the_dialog_is_given() {
    let dir = scratch::temp_dir()
        .join("hideout-channel-class-tests")
        .join(std::process::id().to_string());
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

    // Listed, but not by the catalog entry of this installed copy.
    let normal = json!({ "capability": "Colours", "risk": "normal" });
    reg.trust.catalogs = vec![catalog("own", normal)];
    assert_eq!(agreed(&reg), "unknown");

    let m = reg.inventory.modules.get_mut(FROM).unwrap();
    m.source = "own".into();
    m.anchor = Some("test-user".into());
    m.files = files();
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
        reg.trust.catalogs = vec![catalog("own", offer.clone())];
        assert_eq!(agreed(&reg), class, "{offer}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
