// SPDX-License-Identifier: MIT
//! What the router takes from a catalog for an installed app comes from that copy's own entry
//! (contract §6.2, §6.3). Window-free.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::collections::BTreeMap;
use std::path::PathBuf;

use hideout_contract::module::Visibility;
use hideout_registry::inventory::{ADOPTED, LAB, SIDELOAD};
use hideout_registry::trust::{Accepted, Catalog, Entry};
use hideout_registry::Registry;
use hideout_router::ModuleEntry;
use serde_json::json;

const ID: &str = "foxglove";

fn files() -> BTreeMap<String, String> {
    BTreeMap::from([("module.toml".to_string(), "aa".to_string())])
}

/// A catalog of `source` listing the app's version with one method area and one stream.
fn catalog(source: &str, area: &str, channel: &str) -> Accepted {
    let mut channels = serde_json::Map::new();
    channels.insert(
        channel.into(),
        json!({ "capability": "Colours", "risk": "normal" }),
    );
    let entry: Entry = serde_json::from_value(json!({
        "id": ID, "version": "1.0.0", "sha256": "00", "files": files(),
        "provide": [format!("method:{area}.*")], "channels": channels,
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

/// The app as recorded from `source`, with another source's entry listed before the own one.
fn fx(test: &str, source: &str) -> (Registry, PathBuf) {
    let home = scratch::temp_dir()
        .join("hideout-router-own-entry-tests")
        .join(format!("{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let mut reg = Registry::open(&home, false).unwrap();
    let record = json!({
        "version": "1.0.0", "kind": "service", "family": "third-party",
        "visibility": "private", "source": source, "anchor": "test-user",
        "installed": "2026-12-01T12:00:00Z", "files": files(),
    });
    reg.inventory
        .modules
        .insert(ID.into(), serde_json::from_value(record).unwrap());
    reg.trust.catalogs = vec![
        catalog("else", "other", "other"),
        catalog("own", "mine", "feed"),
    ];
    (reg, home)
}

#[test]
fn methods_come_from_the_installed_copys_own_entry() {
    let (reg, home) = fx("methods", "own");
    let entry = ModuleEntry::from_registry(&reg, ID).unwrap();
    assert_eq!(
        entry.catalog_provide,
        Some(vec!["method:mine.*".to_string()])
    );
    assert_eq!(entry.channel_risk.keys().collect::<Vec<_>>(), ["feed"]);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_catalog_copy_without_its_entry_provides_nothing() {
    let (mut reg, home) = fx("missing", "own");
    reg.trust.catalogs.truncate(1);
    let entry = ModuleEntry::from_registry(&reg, ID).unwrap();
    // An empty list, not `None`: `None` would leave the grant alone to decide.
    assert_eq!(entry.catalog_provide, Some(Vec::new()));
    assert!(entry.channel_risk.is_empty());
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn an_app_with_no_catalog_is_unaffected_by_a_listing_of_its_version() {
    for source in [ADOPTED, SIDELOAD, LAB] {
        let (mut reg, home) = fx(source, source);
        // Also listed by a source of that very name.
        reg.trust.catalogs.push(catalog(source, "same", "same"));
        let entry = ModuleEntry::from_registry(&reg, ID).unwrap();
        assert_eq!(entry.catalog_provide, None, "{source}");
        assert!(entry.channel_risk.is_empty(), "{source}");
        let _ = std::fs::remove_dir_all(home);
    }
}
