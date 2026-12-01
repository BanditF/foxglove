// SPDX-License-Identifier: MIT
//! An installed app uses its own source's catalog entry (contract §6.2, §7.8, §12.5): to
//! launch, to go back to a kept version, and for the release it needs. Another source that
//! lists the same id and version changes none of that. Window-free; nothing is run.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use foxglove_plugin_trust::sha256_hex;
use hideout_contract::module::Visibility;
use hideout_contract::release::{update_url, RELEASES_URL};
use hideout_registry::inventory::{ADOPTED, LAB, SIDELOAD};
use hideout_registry::permission::ChannelClass;
use hideout_registry::trust::{Accepted, Catalog, Entry};
use hideout_registry::{Failure, Kept, Own, Registry};
use serde_json::{json, Value};

const ID: &str = "example.test.app";
const NOW: &str = "2026-12-01T12:00:00Z";
const EXE: &str = "app.exe";

type Files = BTreeMap<String, String>;

/// A version folder whose program names `copy`; returns its files and their hashes.
fn folder(home: &Path, version: &str, copy: &str) -> Files {
    let dir = home.join("modules").join(ID).join(version);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = format!(
        "id = \"{ID}\"\nname = \"Example\"\nversion = \"{version}\"\nkind = \"service\"\n\
         family = \"third-party\"\nhub = \"1.0\"\nrun = [\"{EXE}\"]\n"
    );
    [("module.toml", manifest), (EXE, copy.to_string())]
        .into_iter()
        .map(|(name, body)| {
            std::fs::write(dir.join(name), &body).unwrap();
            (name.to_string(), sha256_hex(body.as_bytes()))
        })
        .collect()
}

/// A catalog of `source` under `anchor` with one entry for the app; `extra` adds its fields.
fn catalog(source: &str, anchor: &str, version: &str, files: &Files, extra: Value) -> Accepted {
    let mut entry = json!({ "id": ID, "version": version, "sha256": "00", "files": files });
    if let Some(extra) = extra.as_object() {
        for (k, v) in extra {
            entry[k] = v.clone();
        }
    }
    let entry: Entry = serde_json::from_value(entry).unwrap();
    Accepted {
        anchor: anchor.into(),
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

/// An empty registry in its own folder.
fn open(test: &str) -> (Registry, PathBuf) {
    let home = scratch::temp_dir()
        .join("hideout-own-entry-tests")
        .join(format!("{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    (Registry::open(&home, false).unwrap(), home)
}

/// Records the app as installed from the source `own`, and switches it on.
fn installed(
    reg: &mut Registry,
    home: &Path,
    version: &str,
    previous: Option<&str>,
    files: &Files,
) {
    let record = json!({
        "version": version, "kind": "service", "family": "third-party",
        "visibility": "private", "source": "own", "anchor": "anchor-a", "installed": NOW,
        "files": files, "previous": previous,
    });
    reg.inventory
        .modules
        .insert(ID.into(), serde_json::from_value(record).unwrap());
    reg.inventory.save(&home.join("inventory.json")).unwrap();
    reg.set_enabled(ID, true).unwrap();
}

/// Version 1.0.0 installed from `own`; `else` is listed first with other files and methods.
struct Two {
    reg: Registry,
    home: PathBuf,
    own: Files,
    other: Files,
}

fn two_sources(test: &str) -> Two {
    let (mut reg, home) = open(test);
    // The other source's files: hashes of a copy that was never installed.
    let other = folder(&home, "9.9.9", "another copy");
    let own = folder(&home, "1.0.0", "the installed copy");
    installed(&mut reg, &home, "1.0.0", None, &own);
    reg.trust.catalogs = vec![
        catalog("else", "anchor-b", "1.0.0", &other, json!({})),
        catalog("own", "anchor-a", "1.0.0", &own, json!({})),
    ];
    Two {
        reg,
        home,
        own,
        other,
    }
}

fn id<T: std::fmt::Debug>(r: Result<T, Failure>) -> &'static str {
    r.unwrap_err().id().expect("a contract check")
}

#[test]
fn a_copy_launches_against_its_own_entry_when_another_source_lists_it_first() {
    let t = two_sources("launch");
    assert!(matches!(t.reg.own_entry(ID), Own::Vouched(e) if e.files == t.own));
    assert_eq!(t.reg.pre_launch(ID).unwrap().version, "1.0.0");
    let _ = std::fs::remove_dir_all(&t.home);
}

#[test]
fn a_copy_its_own_source_no_longer_lists_is_refused() {
    let mut t = two_sources("unlisted");
    // Another source with the same anchor lists exactly these files.
    t.reg.trust.catalogs = vec![catalog("else", "anchor-a", "1.0.0", &t.own, json!({}))];
    assert!(matches!(t.reg.own_entry(ID), Own::Missing { .. }));
    assert_eq!(id(t.reg.pre_launch(ID)), "trust.unknown-archive");
    // Its own source lists other files for this version.
    t.reg.trust.catalogs = vec![catalog("own", "anchor-a", "1.0.0", &t.other, json!({}))];
    assert_eq!(id(t.reg.pre_launch(ID)), "trust.unknown-archive");
    // Its own source under another anchor.
    t.reg.trust.catalogs = vec![catalog("own", "anchor-b", "1.0.0", &t.own, json!({}))];
    assert_eq!(id(t.reg.pre_launch(ID)), "trust.unknown-archive");
    // Listed again, it launches.
    t.reg.trust.catalogs = vec![catalog("own", "anchor-a", "1.0.0", &t.own, json!({}))];
    assert!(t.reg.pre_launch(ID).is_ok());
    let _ = std::fs::remove_dir_all(&t.home);
}

#[test]
fn the_pinned_file_is_checked_against_the_own_entry() {
    let mut t = two_sources("pinned");
    let dir = t.reg.module_dir(ID, "1.0.0");
    let exe = hideout_registry::keyboard::canonical_path(&dir.join(EXE)).unwrap();
    assert_eq!(t.reg.pinned_files_void(ID, &exe, &t.own[EXE]), None);
    assert!(t.reg.pinned_files_void(ID, &exe, &t.other[EXE]).is_some());
    t.reg.trust.catalogs.truncate(1);
    assert!(t.reg.pinned_files_void(ID, &exe, &t.own[EXE]).is_some());
    let _ = std::fs::remove_dir_all(&t.home);
}

/// Version 2.0.0 installed from `own` with 1.0.0 kept. `else` is listed first with the kept
/// version's files; `own` lists the kept version only when `kept_listed`.
fn updated(test: &str, kept_listed: bool) -> (Registry, PathBuf, Files) {
    let (mut reg, home) = open(test);
    let kept = folder(&home, "1.0.0", "the kept copy");
    let current = folder(&home, "2.0.0", "the current copy");
    installed(&mut reg, &home, "2.0.0", Some("1.0.0"), &current);
    let stream = json!({ "channels": { "feed": { "capability": "Colours", "risk": "normal" } } });
    reg.trust.catalogs = vec![
        catalog("else", "anchor-b", "1.0.0", &kept, json!({})),
        catalog("own", "anchor-a", "2.0.0", &current, stream.clone()),
    ];
    if kept_listed {
        reg.trust
            .catalogs
            .push(catalog("own", "anchor-a", "1.0.0", &kept, stream));
    }
    (reg, home, kept)
}

#[test]
fn going_back_records_the_previous_copys_files() {
    let (mut reg, home, kept) = updated("back", true);
    assert_eq!(reg.kept_previous(ID), Some(Kept::Usable("1.0.0".into())));
    assert_eq!(reg.roll_back(ID).unwrap(), "1.0.0");
    assert_eq!(reg.inventory.modules[ID].files, kept);
    assert!(matches!(reg.own_entry(ID), Own::Vouched(e) if e.version == "1.0.0"));
    assert_eq!(reg.pre_launch(ID).unwrap().version, "1.0.0");
    assert_eq!(reg.channel_shown(ID, "feed").0, ChannelClass::Normal);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn going_back_to_a_copy_its_source_no_longer_lists_is_refused() {
    let (mut reg, home, _) = updated("not-back", false);
    assert_eq!(reg.kept_previous(ID), Some(Kept::Unlisted("1.0.0".into())));
    assert_eq!(reg.go_back_version(ID), None);
    assert_eq!(id(reg.roll_back(ID)), "trust.unknown-archive");
    let m = &reg.inventory.modules[ID];
    assert_eq!(
        (m.version.as_str(), m.previous.as_deref()),
        ("2.0.0", Some("1.0.0"))
    );
    assert!(reg.pre_launch(ID).is_ok());
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn adopted_sideload_and_lab_never_have_a_catalog_entry() {
    let mut t = two_sources("no-catalog");
    for source in [ADOPTED, SIDELOAD, LAB] {
        // A source of the same name lists exactly this copy.
        t.reg.trust.catalogs = vec![catalog(source, "anchor-a", "1.0.0", &t.own, json!({}))];
        t.reg.inventory.modules.get_mut(ID).unwrap().source = source.into();
        assert!(matches!(t.reg.own_entry(ID), Own::NoCatalog), "{source}");
    }
    let _ = std::fs::remove_dir_all(&t.home);
}

#[test]
fn hub_release_comes_from_the_own_entry() {
    const OWN: &str = "https://github.com/BanditF/foxglove/releases/tag/hideout-v0.4.0";
    const ELSE: &str = "https://github.com/BanditF/foxglove/releases/tag/hideout-v9.0.0";
    let release =
        |version: &str, url: &str| json!({ "min_hub_release": { "version": version, "url": url } });
    let mut t = two_sources("release");
    // The same source name under another anchor comes first.
    t.reg.trust.catalogs = vec![
        catalog("own", "anchor-b", "1.0.0", &t.own, release("9.0.0", ELSE)),
        catalog("own", "anchor-a", "1.0.0", &t.own, release("0.4.0", OWN)),
    ];
    assert_eq!(update_url(t.reg.hub_release(ID)), OWN);
    t.reg.trust.catalogs.truncate(1);
    assert_eq!(update_url(t.reg.hub_release(ID)), RELEASES_URL);
    let _ = std::fs::remove_dir_all(&t.home);
}

#[test]
fn a_source_whose_list_isnt_loaded_is_unchecked_and_still_refused() {
    let (mut reg, home, _) = updated("unchecked", true);
    let own = json!({
        "id": "own", "kind": "catalog", "visibility": "private",
        "url": "https://catalog.example.invalid/c.json", "anchor": "anchor-a",
    });
    reg.hub
        .config
        .sources
        .push(serde_json::from_value(own).unwrap());
    let kept = |reg: &Registry| reg.kept_previous(ID);
    assert_eq!(kept(&reg), Some(Kept::Usable("1.0.0".into())));
    assert!(!reg.list_not_loaded(ID));
    // Configured, with no list of it loaded: another source's entry doesn't count.
    reg.trust.catalogs.retain(|c| c.source != "own");
    assert!(reg.list_not_loaded(ID));
    assert_eq!(kept(&reg), Some(Kept::Unchecked("1.0.0".into())));
    assert_eq!(id(reg.pre_launch(ID)), "trust.unknown-archive");
    assert_eq!(id(reg.roll_back(ID)), "trust.unknown-archive");
    // Removed from hideout.toml: it no longer lists the version.
    reg.hub.config.sources.clear();
    assert!(!reg.list_not_loaded(ID));
    assert_eq!(kept(&reg), Some(Kept::Unlisted("1.0.0".into())));
    let _ = std::fs::remove_dir_all(&home);
}
