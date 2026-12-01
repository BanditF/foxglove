// SPDX-License-Identifier: MIT
//! What the router takes from a catalog for an installed app comes from that copy's own entry
//! (contract §6.2, §6.3). Window-free.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use hideout_contract::capability::Holder;
use hideout_contract::module::Visibility;
use hideout_registry::inventory::{ADOPTED, LAB, SIDELOAD};
use hideout_registry::trust::{Accepted, Catalog, Entry};
use hideout_registry::Registry;
use hideout_router::{ConnId, ModuleEntry, Origin, Out, Router, Settings};
use serde_json::{json, Value};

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
        "provide": [format!("{area}.*")], "channels": channels,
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
    assert_eq!(entry.catalog_provide, Some(vec!["mine.*".to_string()]));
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

fn send(r: &mut Router, c: ConnId, id: u64, method: &str, params: Value) -> Vec<Out> {
    let msg = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    r.receive(c, &msg.to_string(), Instant::now())
}

/// `id` connects, registers `lists` and is ready.
fn join(r: &mut Router, id: &str, lists: Value) -> ConnId {
    r.set_token(id, id);
    let c = r.connect(Origin::Bridged(id.to_string()));
    let init = json!({"id":id,"version":"1.0.0","instance":"i","token":id,"hub":"1.5"});
    send(r, c, 0, "initialize", init);
    send(r, c, 1, "module.register", lists);
    let ready = r#"{"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}"#;
    r.receive(c, ready, Instant::now());
    c
}

fn asked(out: &[Out], to: ConnId, method: &str) -> bool {
    out.iter()
        .any(|o| matches!(o, Out::Send(c, v) if *c == to && v["method"] == method))
}

const VIEWER: &str = "example.test.viewer";

/// A router with the app as `entry` and a viewer allowed to call it and open its stream.
fn router(entry: &ModuleEntry) -> Router {
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    let mut app = entry.clone();
    app.granted = vec!["provide:mine.*".into(), "channel.offer:feed".into()];
    r.add_module(app);
    let mut viewer = entry.clone();
    viewer.id = VIEWER.into();
    viewer.holder = Holder::FirstParty;
    viewer.granted = vec![format!("channel.open:{ID}/feed"), "call:mine.*".into()];
    viewer.catalog_provide = None;
    viewer.activate_on_call = false;
    r.add_module(viewer);
    r
}

fn nothing() -> Value {
    json!({"methods":[],"facts":[],"channels":[],"apis":{}})
}

/// A running app that registered `mine.go` and the stream `feed`, and the viewer.
struct Running {
    r: Router,
    app: ConnId,
    viewer: ConnId,
    /// The viewer's last request id: one is never sent twice.
    id: u64,
}

impl Running {
    fn new(entry: &ModuleEntry) -> Running {
        let mut r = router(entry);
        let lists = json!({"methods":["mine.go"],"facts":[],"channels":["feed"],"apis":{}});
        let app = join(&mut r, ID, lists);
        let viewer = join(&mut r, VIEWER, nothing());
        Running {
            r,
            app,
            viewer,
            id: 1,
        }
    }

    /// Whether the app is asked for a call of its method, and for its stream.
    fn reaches(&mut self) -> (bool, bool) {
        self.id += 2;
        let call = send(&mut self.r, self.viewer, self.id, "mine.go", json!({}));
        let open = json!({"module":ID,"channel":"feed"});
        let open = send(&mut self.r, self.viewer, self.id + 1, "channel.open", open);
        (
            asked(&call, self.app, "mine.go"),
            asked(&open, self.app, "channel.create"),
        )
    }
}

#[test]
fn a_new_entry_takes_away_and_gives_back_without_a_second_registration() {
    let (mut reg, home) = fx("narrow", "own");
    let listed = ModuleEntry::from_registry(&reg, ID).unwrap();
    reg.trust.catalogs.truncate(1);
    let missing = ModuleEntry::from_registry(&reg, ID).unwrap();

    let mut t = Running::new(&listed);
    assert_eq!(t.reaches(), (true, true));
    t.r.set_catalog(&missing);
    assert_eq!(t.reaches(), (false, false));
    t.r.set_catalog(&listed);
    assert_eq!(t.reaches(), (true, true));

    // Registered while the entry was missing.
    let mut t = Running::new(&missing);
    assert_eq!(t.reaches(), (false, false));
    t.r.set_catalog(&listed);
    assert_eq!(t.reaches(), (true, true));
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_waiting_call_ends_when_the_entry_stops_listing_it() {
    let (mut reg, home) = fx("queued", "own");
    let mut listed = ModuleEntry::from_registry(&reg, ID).unwrap();
    listed.activate_on_call = true;
    reg.trust.catalogs.truncate(1);
    let missing = ModuleEntry::from_registry(&reg, ID).unwrap();
    let mut r = router(&listed);
    let viewer = join(&mut r, VIEWER, nothing());
    let out = send(&mut r, viewer, 7, "mine.go", json!({}));
    assert!(out.iter().any(|o| matches!(o, Out::Activate(m) if m == ID)));
    let out = r.set_catalog(&missing);
    assert!(out.iter().any(
        |o| matches!(o, Out::Send(c, v) if *c == viewer && v["id"] == 7 && v["error"].is_object())
    ));
    let _ = std::fs::remove_dir_all(home);
}
