// SPDX-License-Identifier: MIT
//! What a live stream carries (contract §6.2, #1634): the class and the line of a
//! `channel.open` item, which catalog entry may vouch for them, and the list code. Window-free.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hideout_contract::module::Visibility;
use hideout_registry::permission::{ChannelClass, Group, Item, LIST_FORMAT};
use hideout_registry::trust::{Accepted, Catalog, Entry};
use hideout_registry::Registry;
use serde_json::{json, Value};

const NOW: &str = "2026-12-01T12:00:00Z";
const APP: &str = "viewer";
const FROM: &str = "lights";
const RAW: &str = "channel.open:lights/feed";
const UNKNOWN: &str = "Sensitive. Unknown data from Example Lights. Hideout can't say what this \
                       stream carries.";

/// Registers an adopted app called `name` that asks for `perms`.
fn register(reg: &mut Registry, dir: &Path, id: &str, name: &str, perms: &str) {
    let folder = dir.join(id);
    std::fs::create_dir_all(&folder).unwrap();
    let exe = folder.join("app.exe");
    std::fs::write(&exe, b"program").unwrap();
    let exe = exe.display().to_string().replace('\\', "/");
    let text = format!(
        "id = \"{id}\"\nname = \"{name}\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
         family = \"arete\"\nhub = \"1.0\"\nrun = [\"{exe}\"]\napi = {{ arete = \"1.0\" }}\n\
         permissions = [{perms}]\n"
    );
    std::fs::write(folder.join("module.toml"), text).unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
}

/// A registry with the provider and the app that asks, and the file its apps are saved in.
fn fx(test: &str) -> (Registry, PathBuf) {
    let dir = scratch::temp_dir()
        .join("hideout-channel-tests")
        .join(format!("{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut reg = Registry::open(&dir.join("home"), true).unwrap();
    register(&mut reg, &dir, FROM, "Example Lights", "");
    register(&mut reg, &dir, APP, "Example", &format!("\"{RAW}\""));
    (reg, dir.join("home").join("inventory.json"))
}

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

/// The provider as installed from the source `own`.
fn installed_from_own(reg: &mut Registry) {
    let m = reg.inventory.modules.get_mut(FROM).unwrap();
    m.source = "own".into();
    m.anchor = Some("test-user".into());
    m.files = files();
}

/// The catalog of the provider's own source says `offer` for the stream.
fn offered(reg: &mut Registry, offer: Value) {
    reg.trust.catalogs = vec![catalog("own", json!({ "feed": offer }))];
}

fn item(reg: &Registry) -> Item {
    let list = reg.permission_list(APP).unwrap();
    list.items.into_iter().find(|i| i.raw == RAW).unwrap()
}

#[test]
fn each_state_has_its_class_group_and_line() {
    let (mut reg, _) = fx("states");
    installed_from_own(&mut reg);
    let long = "a".repeat(160);
    let over = "a".repeat(161);
    let cut = format!("Sensitive. It carries: {}\u{2026}", "a".repeat(159));
    // Nothing of what would be shown draws.
    let blank_start = format!("{}a", "\u{2800}".repeat(160));
    let whole = format!("It carries: {long}");
    use ChannelClass::{Keys, Normal, Sensitive, Unknown};
    for (risk, line, class, carries) in [
        ("normal", "Colours", Normal, "It carries: Colours"),
        (
            "sensitive",
            "Names",
            Sensitive,
            "Sensitive. It carries: Names",
        ),
        (
            "keys",
            "Every key",
            Keys,
            "Sensitive. It carries: Every key",
        ),
        ("", "Colours", Unknown, UNKNOWN),
        ("Normal", "Colours", Unknown, UNKNOWN),
        ("secret", "Colours", Unknown, UNKNOWN),
        ("normal", "", Unknown, UNKNOWN),
        ("normal", " \t\u{7}\u{200b}\n", Unknown, UNKNOWN),
        (
            "normal",
            " One\u{202e}\ntwo \u{7}three ",
            Normal,
            "It carries: One two three",
        ),
        ("normal", long.as_str(), Normal, whole.as_str()),
        ("normal", over.as_str(), Sensitive, cut.as_str()),
        ("normal", "\u{3164}", Unknown, UNKNOWN),
        ("sensitive", "\u{2800} \u{2800}", Unknown, UNKNOWN),
        ("keys", "\u{115f}\u{1160}\u{ffa0}\u{fe0f}", Unknown, UNKNOWN),
        ("normal", blank_start.as_str(), Unknown, UNKNOWN),
        (
            "normal",
            "\u{2800}Colours",
            Normal,
            "It carries: \u{2800}Colours",
        ),
    ] {
        offered(&mut reg, json!({ "capability": line, "risk": risk }));
        let shown = reg.channel_shown(FROM, "feed");
        assert_eq!(
            shown,
            (class, Some(carries.to_string())),
            "{risk:?} {line:?}"
        );
        let i = item(&reg);
        assert_eq!(
            (i.channel, i.carries.as_deref()),
            (Some(class), Some(carries))
        );
        assert_eq!(i.from.as_deref(), Some("Example Lights"));
        let sensitive = class != Normal;
        let group = if sensitive {
            Group::Sensitive
        } else {
            Group::MakeChanges
        };
        assert_eq!((i.group, i.sensitive), (group, sensitive), "{risk:?}");
    }
}

#[test]
fn only_the_installed_copys_own_catalog_entry_vouches() {
    let (mut reg, _) = fx("source");
    let normal = json!({ "feed": { "capability": "Colours", "risk": "normal" } });
    // An adopted app with a catalogued app's id and version.
    reg.trust.catalogs = vec![catalog("own", normal.clone())];
    assert_eq!(reg.channel_shown(FROM, "feed").0, ChannelClass::Unknown);
    installed_from_own(&mut reg);
    assert_eq!(reg.channel_shown(FROM, "feed").0, ChannelClass::Normal);
    // A stream the entry doesn't list.
    assert_eq!(reg.channel_shown(FROM, "other").0, ChannelClass::Unknown);
    // Another source's entry, alone or listed first.
    reg.trust.catalogs = vec![catalog("else", normal.clone())];
    assert_eq!(reg.channel_shown(FROM, "feed").0, ChannelClass::Unknown);
    let keys = json!({ "feed": { "capability": "Every key", "risk": "keys" } });
    reg.trust.catalogs.push(catalog("own", keys));
    assert_eq!(reg.channel_shown(FROM, "feed").0, ChannelClass::Keys);
    // Files that are not the entry's.
    reg.trust.catalogs = vec![catalog("own", normal)];
    let m = reg.inventory.modules.get_mut(FROM).unwrap();
    m.files.insert("module.toml".into(), "bb".into());
    assert_eq!(reg.channel_shown(FROM, "feed").0, ChannelClass::Unknown);
    // Not installed.
    let (class, line) = reg.channel_shown("absent", "feed");
    assert_eq!(class, ChannelClass::Unknown);
    assert!(line.unwrap().contains("Unknown data from another app."));
}

#[test]
fn a_revoked_version_stops_vouching() {
    let (mut reg, _) = fx("revoked");
    installed_from_own(&mut reg);
    offered(
        &mut reg,
        json!({ "capability": "Colours", "risk": "normal" }),
    );
    // A yanked version keeps running, so its entry still vouches.
    for (action, class) in [
        ("yank", ChannelClass::Normal),
        ("revoke", ChannelClass::Unknown),
    ] {
        let withdrawn = json!({ "id": FROM, "versions": ["1.0.0"], "action": action });
        reg.trust.catalogs[0].catalog.revocations =
            vec![serde_json::from_value(withdrawn).unwrap()];
        assert_eq!(reg.channel_shown(FROM, "feed").0, class, "{action}");
    }
}

#[test]
fn the_list_code_changes_with_what_a_stream_was_said_to_carry() {
    let (mut reg, saved) = fx("code");
    installed_from_own(&mut reg);
    // An Allow reads the apps from disk again.
    reg.inventory.save(&saved).unwrap();
    offered(
        &mut reg,
        json!({ "capability": "Colours", "risk": "normal" }),
    );
    let shown = reg.permission_list(APP).unwrap();
    for offer in [
        json!({ "capability": "Colours", "risk": "keys" }),
        json!({ "capability": "Names", "risk": "normal" }),
    ] {
        offered(&mut reg, offer);
        let now = reg.permission_list(APP).unwrap();
        assert_ne!(now.list_hash, shown.list_hash);
        let chosen = vec![RAW.to_string()];
        let refused = reg.approve_listed(APP, shown.code(), &chosen, &[], NOW, "dialog", false);
        let id = refused.err().and_then(|f| f.id().map(String::from));
        assert_eq!(id.as_deref(), Some("permission.list_changed"));
        assert!(reg.inventory.modules[APP].granted.is_empty());
    }
}

/// A list with no live stream has the code it had before streams were said (#1634): the digest of
/// exactly these fields, so a stored OK still matches.
#[test]
fn the_code_of_a_list_without_a_stream_is_what_it_was() {
    let (mut reg, _) = fx("plain-code");
    let dir = scratch::temp_dir()
        .join("hideout-channel-tests")
        .join(format!("{}-plain-code", std::process::id()));
    register(&mut reg, &dir, "plain", "Plain", "\"hub.notify\"");
    let list = reg.permission_list("plain").unwrap();
    assert!(!list.items.is_empty());
    assert!(list.items.iter().all(|i| i.channel.is_none()));
    assert!(list.run_args.is_empty());
    let mut items: Vec<&Item> = list.items.iter().collect();
    items.sort_by(|a, b| a.raw.cmp(&b.raw));
    let items: Vec<Value> = items
        .iter()
        .map(|i| json!({"raw": i.raw, "state": i.state}))
        .collect();
    let before = json!({
        "format": LIST_FORMAT,
        "id": list.id,
        "version": list.version,
        "manifest_sha256": list.manifest_sha256,
        "exe_path": list.exe_path.to_lowercase(),
        "exe_sha256": list.exe_sha256,
        "items": items,
    });
    let before = foxglove_plugin_trust::sha256_hex(before.to_string().as_bytes());
    assert_eq!(list.list_hash, before);
}
