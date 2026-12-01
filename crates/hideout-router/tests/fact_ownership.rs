// SPDX-License-Identifier: MIT
//! Who may own a fact pattern (contract §4.5 `facts:`, §6.3, §8.3, §8.8, #1150): a module
//! registers only facts its manifest provides, an adopted module never a hub-owned, first-party
//! or catalog-assigned area nor one a rival adopted module also qualifies for, and `facts.set`
//! needs `facts.write:` or the declared `facts:` provide. Window-free.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::collections::BTreeMap;
use std::time::Instant;

use hideout_contract::capability::{Holder, Source};
use hideout_contract::module::{Context, Module};
use hideout_router::{Asked, ConnId, ModuleEntry, Origin, Out, Router, Settings};
use serde_json::{json, Value};

const FOX: &str = "foxglove";
const ARETE: &str = "example.hub";

fn entry(id: &str, holder: Holder, granted: &[&str], catalog: Option<&[&str]>) -> ModuleEntry {
    ModuleEntry {
        id: id.into(),
        name: id.into(),
        holder,
        granted: granted.iter().map(|s| s.to_string()).collect(),
        catalog_provide: catalog.map(|c| c.iter().map(|s| s.to_string()).collect()),
        channel_risk: BTreeMap::new(),
        activate_on_call: false,
        panels: None,
        settings_dir: String::new(),
        data_dir: String::new(),
        registered_version: None,
    }
}

/// An adopted module as `register_adopted` records it: no catalog entry, a registered version.
fn adopted(id: &str, granted: &[&str]) -> ModuleEntry {
    let mut e = entry(id, Holder::ThirdParty(Source::Sideload), granted, None);
    e.registered_version = Some("0.1.0".into());
    e
}

fn manifest(id: &str, provides: &str) -> Module {
    let family = if id == FOX { "foxglove" } else { "arete" };
    let text = format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"0.1.0\"\nkind = \"adopted\"\nfamily = \"{family}\"\nhub = \"1.0\"\nrun = [\"C:\\\\x\\\\x.exe\", \"hub\"]\nprovides = [{provides}]\n"
    );
    Module::parse(&text, &Context::default()).expect("manifest")
}

fn sends(out: &[Out], to: ConnId) -> Vec<Value> {
    out.iter()
        .filter_map(|o| match o {
            Out::Send(c, v) if *c == to => Some(v.clone()),
            _ => None,
        })
        .collect()
}

fn module(r: &mut Router, id: &str, now: Instant) -> ConnId {
    r.set_token(id, &format!("tok-{id}"));
    let c = r.connect(Origin::Pipe);
    let init = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
        "id":id,"version":"0.1.0","instance":"i","token":format!("tok-{id}"),"hub":"1.3",
        "api":{"foxglove":"1.13"}}});
    let out = r.receive(c, &init.to_string(), now);
    assert!(sends(&out, c)[0].get("result").is_some(), "{out:?}");
    c
}

/// Registers `facts` as `c` and says ready; returns the `rejected` list.
fn register(r: &mut Router, c: ConnId, facts: &[&str], now: Instant) -> Value {
    let reg = json!({"jsonrpc":"2.0","id":1,"method":"module.register","params":
        {"methods":[],"facts":facts,"channels":[],"apis":{}}});
    let out = r.receive(c, &reg.to_string(), now);
    r.receive(
        c,
        r#"{"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}"#,
        now,
    );
    sends(&out, c)[0]["result"]["rejected"].clone()
}

fn rig_one(id: &str, provides: &str, now: Instant) -> (Router, ConnId) {
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(adopted(id, &[]));
    if !provides.is_empty() {
        r.apply_manifest(&manifest(id, provides));
    }
    let c = module(&mut r, id, now);
    (r, c)
}

fn set(r: &mut Router, c: ConnId, key: &str, now: Instant) -> Value {
    let m = json!({"jsonrpc":"2.0","id":9,"method":"facts.set","params":{"key":key,"value":true}});
    sends(&r.receive(c, &m.to_string(), now), c).remove(0)
}

fn code(v: &Value) -> i64 {
    v["error"]["code"].as_i64().expect("an error")
}

fn rej(item: &str) -> Value {
    json!({"item": item, "error": "permission.provider"})
}

#[test]
fn a_module_without_the_provide_cannot_register_a_squatted_area() {
    let now = Instant::now();
    for provides in ["", r#""method:art.*""#, r#""facts:weather.*""#] {
        let (mut r, c) = rig_one("example.squat", provides, now);
        let rejected = register(
            &mut r,
            c,
            &["gpu.*", "keyboard.*", "keyboard.game_mode"],
            now,
        );
        assert_eq!(
            rejected.as_array().unwrap().len(),
            3,
            "{provides}: {rejected}"
        );
        assert_eq!(code(&set(&mut r, c, "keyboard.game_mode", now)), 5);
    }
}

#[test]
fn the_foxglove_module_owns_keyboard_and_writes_only_it() {
    let now = Instant::now();
    let (mut r, c) = rig_one(FOX, r#""facts:keyboard.*""#, now);
    assert_eq!(register(&mut r, c, &["keyboard.*"], now), json!([]));
    assert!(set(&mut r, c, "keyboard.game_mode", now)["result"].is_object());
    assert_eq!(r.fact("keyboard.game_mode"), Some(&json!(true)));
    for key in [
        "gpu.reserved",
        "device.x.layers",
        "apps.running.x",
        "module.foxglove.state",
    ] {
        assert_eq!(code(&set(&mut r, c, key, now)), 5, "{key}");
    }
    // Registering more than it declares is refused.
    assert_eq!(
        register(&mut r, c, &["keyboard.*", "gpu.*"], now),
        json!([rej("gpu.*")])
    );
}

#[test]
fn registering_alone_writes_nothing_and_an_unread_manifest_registers_nothing() {
    let now = Instant::now();
    // A third-party module the router has no manifest for registers no fact (L1).
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(entry(
        "example.weather",
        Holder::ThirdParty(Source::Sideload),
        &[],
        None,
    ));
    let c = module(&mut r, "example.weather", now);
    assert_eq!(
        register(&mut r, c, &["weather.*", "keyboard.*"], now)
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(code(&set(&mut r, c, "weather.temp", now)), 5);
    // The `facts.write:` grant alone writes (v1), registered or not.
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(entry(
        "example.weather",
        Holder::ThirdParty(Source::Sideload),
        &["facts.write:weather.*"],
        None,
    ));
    let c = module(&mut r, "example.weather", now);
    assert!(set(&mut r, c, "weather.temp", now)["result"].is_object());
}

#[test]
fn a_hub_owned_or_first_party_fact_area_is_refused_to_an_adopted_module() {
    let now = Instant::now();
    for area in [
        "apps.*",
        "module.*",
        "hub.*",
        "mic.*",
        "device.*",
        "lighting.*",
        "devices.*",
    ] {
        let provides = format!(r#""facts:{area}""#);
        let (mut r, c) = rig_one("example.adopted", &provides, now);
        assert_eq!(
            register(&mut r, c, &[area], now),
            json!([rej(area)]),
            "{area}"
        );
    }
    // `*` has no manifest spelling and is never registered.
    let (mut r, c) = rig_one("example.adopted", r#""facts:art.*""#, now);
    assert_eq!(register(&mut r, c, &["*"], now), json!([rej("*")]));
    // Bare names are their area.
    for area in ["apps", "mic", "device", "gpu", "module", "hub"] {
        let provides = format!(r#""facts:{area}""#);
        let (mut r, c) = rig_one("example.adopted", &provides, now);
        assert_eq!(
            register(&mut r, c, &[area], now),
            json!([rej(area)]),
            "{area}"
        );
    }
}

/// An adopted GPU broker as the registry grants it: `provide:gpu.*` and its manifest.
fn broker(r: &mut Router, id: &str, provides: &str, granted: &[&str]) {
    r.add_module(adopted(id, granted));
    r.apply_manifest(&manifest(id, provides));
}

#[test]
fn gpu_facts_follow_the_user_granted_broker_only_and_a_decl_only_rival_counts_for_nothing() {
    let now = Instant::now();
    let both = r#""method:gpu.*", "facts:gpu.*""#;
    // M2: a lone adopted module that merely declares `facts:gpu.*` has no user grant.
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    broker(&mut r, "example.fake", both, &[]);
    let f = module(&mut r, "example.fake", now);
    assert_eq!(register(&mut r, f, &["gpu.*"], now), json!([rej("gpu.*")]));
    assert_eq!(code(&set(&mut r, f, "gpu.reserved", now)), 5);
    // The granted broker registers; a decl-only rival of one key does not drop it, nor the
    // reverse start order.
    for rival_first in [false, true] {
        let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
        broker(&mut r, ARETE, both, &["provide:gpu.*"]);
        let b = module(&mut r, ARETE, now);
        if rival_first {
            broker(&mut r, "example.rival", r#""facts:gpu.reserved""#, &[]);
        }
        assert_eq!(register(&mut r, b, &["gpu.*"], now), json!([]));
        if !rival_first {
            broker(&mut r, "example.rival", r#""facts:gpu.reserved""#, &[]);
            r.set_root_areas(vec![]);
        }
        assert!(set(&mut r, b, "gpu.reserved", now)["result"].is_object());
        let v = module(&mut r, "example.rival", now);
        assert_eq!(
            register(&mut r, v, &["gpu.reserved"], now),
            json!([rej("gpu.reserved")])
        );
    }
    // A sideloaded (not adopted) module never gets gpu.* facts, grant or not.
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(entry(
        "example.side",
        Holder::ThirdParty(Source::Sideload),
        &["provide:gpu.*"],
        None,
    ));
    r.apply_manifest(&manifest("example.side", both));
    let s = module(&mut r, "example.side", now);
    assert_eq!(register(&mut r, s, &["gpu.*"], now), json!([rej("gpu.*")]));
}

#[test]
fn a_sideloaded_module_cannot_squat_keyboard_before_or_beside_foxglove() {
    let now = Instant::now();
    let kb = r#""facts:keyboard.*""#;
    for side_first in [false, true] {
        let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
        r.add_module(entry(
            "example.side",
            Holder::ThirdParty(Source::Sideload),
            &[],
            None,
        ));
        r.apply_manifest(&manifest("example.side", kb));
        r.add_module(adopted(FOX, &["facts.write:keyboard.*"]));
        r.apply_manifest(&manifest(FOX, kb));
        let order = if side_first {
            ["example.side", FOX]
        } else {
            [FOX, "example.side"]
        };
        for id in order {
            let c = module(&mut r, id, now);
            // Neither holds the area: no registration order decides.
            assert_eq!(
                register(&mut r, c, &["keyboard.*"], now),
                json!([rej("keyboard.*")]),
                "{id}"
            );
        }
        let side = module(&mut r, "example.side", now);
        assert_eq!(code(&set(&mut r, side, "keyboard.game_mode", now)), 5);
    }
    // A root catalog assigning keyboard.* elsewhere refuses a sideload too, and a reload revokes.
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(entry(
        "example.side",
        Holder::ThirdParty(Source::Sideload),
        &[],
        None,
    ));
    r.apply_manifest(&manifest("example.side", kb));
    let c = module(&mut r, "example.side", now);
    assert_eq!(register(&mut r, c, &["keyboard.*"], now), json!([]));
    r.set_root_areas(vec![("foxglove.keys".into(), "keyboard.*".into())]);
    assert_eq!(
        register(&mut r, c, &["keyboard.*"], now),
        json!([rej("keyboard.*")])
    );
}

#[test]
fn foxglove_with_its_real_grant_keeps_writing_under_a_rival_or_a_catalog_assignment() {
    let now = Instant::now();
    let kb = r#""facts:keyboard.*""#;
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(adopted(FOX, &["facts.write:keyboard.*"]));
    r.apply_manifest(&manifest(FOX, kb));
    let c = module(&mut r, FOX, now);
    assert_eq!(register(&mut r, c, &["keyboard.*"], now), json!([]));
    // A rival arrives: the route goes, the explicit grant (v1 semantics, §8.3) still writes,
    // and the rival writes nothing.
    r.add_module(entry(
        "example.side",
        Holder::ThirdParty(Source::Sideload),
        &[],
        None,
    ));
    r.apply_manifest(&manifest("example.side", kb));
    r.set_root_areas(vec![]);
    assert!(set(&mut r, c, "keyboard.game_mode", now)["result"].is_object());
    let side = module(&mut r, "example.side", now);
    assert_eq!(
        register(&mut r, side, &["keyboard.*"], now),
        json!([rej("keyboard.*")])
    );
    assert_eq!(code(&set(&mut r, side, "keyboard.game_mode", now)), 5);
    // A catalog assignment elsewhere: the same.
    r.set_root_areas(vec![("foxglove.keys".into(), "keyboard.*".into())]);
    assert!(set(&mut r, c, "keyboard.game_mode", now)["result"].is_object());
    assert_eq!(
        register(&mut r, c, &["keyboard.*"], now),
        json!([rej("keyboard.*")])
    );
    assert!(set(&mut r, c, "keyboard.layer", now)["result"].is_object());
    assert_eq!(code(&set(&mut r, c, "gpu.reserved", now)), 5);
}

/// What must hold (#1466 T5): only a fact's registered owner writes it. Another app's
/// `facts.write` doesn't cover a key the owner's pattern does; it still writes the rest of
/// what it was granted, and writes the key again once the owner's registration is gone.
#[test]
fn a_grant_never_writes_a_fact_another_app_registered() {
    let now = Instant::now();
    let (mut r, owner) = rig_one(ARETE, r#""facts:notes.shared.*""#, now);
    assert_eq!(register(&mut r, owner, &["notes.shared.*"], now), json!([]));
    r.add_module(adopted("example.writer", &["facts.write:notes.*"]));
    let w = module(&mut r, "example.writer", now);
    let no = set(&mut r, w, "notes.shared.title", now);
    assert_eq!(code(&no), 5);
    // It is told why: this is not a withdrawn grant.
    assert_eq!(
        no["error"]["data"]["reason"],
        "Another app sets this status, so there is nothing to allow."
    );
    assert!(r.fact("notes.shared.title").is_none());
    assert!(set(&mut r, w, "notes.own", now)["result"].is_object());
    assert!(set(&mut r, owner, "notes.shared.title", now)["result"].is_object());
    // A second connection of the owner is still the owner.
    let again = module(&mut r, ARETE, now);
    assert!(set(&mut r, again, "notes.shared.title", now)["result"].is_object());
    // The owner registers nothing any more: the area is free again for a holder of the grant.
    assert_eq!(register(&mut r, again, &[], now), json!([]));
    assert!(set(&mut r, w, "notes.shared.title", now)["result"].is_object());
}

/// What must hold (#1570): a refused write says in words what the app wanted to share. It
/// points at the permissions only where allowing something could help.
#[test]
fn an_app_refused_a_fact_write_reads_what_it_wanted_to_share() {
    let now = Instant::now();
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    let mut e = adopted("example.writer", &[]);
    e.name = "Example Writer".into();
    r.add_module(e);
    let w = module(&mut r, "example.writer", now);
    for (key, reason) in [
        (
            "notes.title",
            "Example Writer needs permission to share the status called \u{201c}notes.title\u{201d}. Allow it in Hideout's permissions for Example Writer.",
        ),
        (
            "hub.example",
            "Example Writer can't share the status called \u{201c}hub.example\u{201d}. Hideout sets this itself, so there is nothing to allow.",
        ),
        (
            "device.example.x",
            "Example Writer can't share the status called \u{201c}device.example.x\u{201d}. Only the app that runs your devices sets this, so there is nothing to allow.",
        ),
    ] {
        let no = set(&mut r, w, key, now);
        assert_eq!(code(&no), 5, "{no}");
        assert_eq!(no["error"]["message"], "denied", "{no}");
        assert_eq!(no["error"]["data"]["reason"], reason, "{key}");
        assert!(r.fact(key).is_none());
    }
}

/// What must hold (#1570): where the caller asks for the write and allowing it would take the
/// key from its owner (not first-party, no catalog entry), a refused write points at the
/// permissions, also when that owner registered first, and allowing it then works.
#[test]
fn an_app_refused_another_apps_status_is_sent_to_a_permission_that_would_help() {
    let now = Instant::now();
    let (mut r, owner) = rig_one(ARETE, r#""facts:notes.*""#, now);
    assert_eq!(register(&mut r, owner, &["notes.*"], now), json!([]));
    r.add_module(adopted("example.writer", &[]));
    r.apply_manifest(&asking("example.writer", "", &["facts.write:notes.*"]));
    let w = module(&mut r, "example.writer", now);
    let no = set(&mut r, w, "notes.title", now);
    assert_eq!(code(&no), 5, "{no}");
    assert_eq!(no["error"]["message"], "denied", "{no}");
    assert_eq!(
        no["error"]["data"]["reason"],
        "example.writer needs permission to share the status called \u{201c}notes.title\u{201d}. Allow it in Hideout's permissions for example.writer."
    );
    r.set_module_grants("example.writer", vec!["facts.write:notes.*".into()]);
    assert!(set(&mut r, w, "notes.title", now)["result"].is_object());
    assert_eq!(code(&set(&mut r, owner, "notes.title", now)), 5);
}

/// What must hold (#1570): "nothing to allow" is said of an owner a grant cannot displace
/// (first-party, or listed in a catalog), also to a caller that asks for the write, and
/// allowing it then changes nothing.
#[test]
fn an_app_refused_a_status_no_permission_takes_over_is_told_there_is_nothing_to_allow() {
    const REASON: &str = "Another app sets this status, so there is nothing to allow.";
    let now = Instant::now();
    let listed: &[&str] = &[];
    for (holder, catalog) in [
        (Holder::FirstParty, None),
        (Holder::ThirdParty(Source::Catalog), Some(listed)),
    ] {
        let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
        r.add_module(entry("example.owner", holder, &[], catalog));
        r.apply_manifest(&manifest("example.owner", r#""facts:notes.*""#));
        let owner = module(&mut r, "example.owner", now);
        assert_eq!(register(&mut r, owner, &["notes.*"], now), json!([]));
        r.add_module(adopted("example.writer", &[]));
        r.apply_manifest(&asking("example.writer", "", &["facts.write:notes.*"]));
        let w = module(&mut r, "example.writer", now);
        for allowed in [false, true] {
            if allowed {
                r.set_module_grants("example.writer", vec!["facts.write:notes.*".into()]);
            }
            let no = set(&mut r, w, "notes.title", now);
            assert_eq!(code(&no), 5, "{allowed}: {no}");
            assert_eq!(no["error"]["data"]["reason"], REASON, "{allowed}");
        }
        assert!(r.fact("notes.title").is_none());
        assert!(set(&mut r, owner, "notes.title", now)["result"].is_object());
    }
}

/// What must hold (#1570): an app that asks for no write covering the key has nothing the
/// user could allow, even where the owner would give way to one.
#[test]
fn an_app_refused_a_status_it_asks_no_permission_for_is_told_there_is_nothing_to_allow() {
    let now = Instant::now();
    let asks_nothing: &[&str] = &[];
    for asks in [asks_nothing, &["facts.write:weather.*"]] {
        let (mut r, owner) = rig_one(ARETE, r#""facts:notes.*""#, now);
        assert_eq!(register(&mut r, owner, &["notes.*"], now), json!([]));
        r.add_module(adopted("example.writer", &[]));
        r.apply_manifest(&asking("example.writer", "", asks));
        let w = module(&mut r, "example.writer", now);
        let no = set(&mut r, w, "notes.title", now);
        assert_eq!(code(&no), 5, "{asks:?}: {no}");
        assert_eq!(
            no["error"]["data"]["reason"],
            "Another app sets this status, so there is nothing to allow.",
            "{asks:?}"
        );
        assert!(r.fact("notes.title").is_none());
    }
}

/// What must hold (#1570): the owner of a one-part name holds its whole area, which a write of
/// that name doesn't take over: the caller is told there is nothing to allow, and allowing it
/// changes nothing.
#[test]
fn an_app_refused_a_one_part_status_name_is_told_there_is_nothing_to_allow() {
    const REASON: &str = "Another app sets this status, so there is nothing to allow.";
    let now = Instant::now();
    let (mut r, owner) = rig_one(ARETE, r#""facts:notes""#, now);
    assert_eq!(register(&mut r, owner, &["notes"], now), json!([]));
    r.add_module(adopted("example.writer", &[]));
    r.apply_manifest(&asking("example.writer", "", &["facts.write:notes"]));
    let w = module(&mut r, "example.writer", now);
    for allowed in [false, true] {
        if allowed {
            r.set_module_grants("example.writer", vec!["facts.write:notes".into()]);
        }
        let no = set(&mut r, w, "notes", now);
        assert_eq!(code(&no), 5, "{allowed}: {no}");
        assert_eq!(no["error"]["data"]["reason"], REASON, "{allowed}");
    }
    assert!(r.fact("notes").is_none());
    assert!(set(&mut r, owner, "notes", now)["result"].is_object());
}

/// What must hold (#1466): what the user allowed an app to write is never shut out by another
/// app's bare declaration. The declaring app's registration is refused, before or after.
#[test]
fn a_declaration_never_shuts_out_a_writer_the_user_allowed() {
    let now = Instant::now();
    let (mut r, squat) = rig_one(ARETE, r#""facts:notes.*""#, now);
    r.add_module(adopted("example.writer", &["facts.write:notes.*"]));
    assert_eq!(
        register(&mut r, squat, &["notes.*"], now),
        json!([rej("notes.*")])
    );
    let w = module(&mut r, "example.writer", now);
    assert!(set(&mut r, w, "notes.title", now)["result"].is_object());
    assert_eq!(code(&set(&mut r, squat, "notes.title", now)), 5);
}

#[test]
fn two_adopted_candidates_for_a_fact_area_are_both_refused() {
    let now = Instant::now();
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    for id in [FOX, "example.rival"] {
        r.add_module(adopted(id, &[]));
        r.apply_manifest(&manifest(id, r#""facts:keyboard.*""#));
    }
    // No start order or id decides it.
    for id in ["example.rival", FOX] {
        let c = module(&mut r, id, now);
        assert_eq!(
            register(&mut r, c, &["keyboard.*"], now),
            json!([rej("keyboard.*")]),
            "{id}"
        );
        assert_eq!(code(&set(&mut r, c, "keyboard.game_mode", now)), 5);
    }
}

#[test]
fn a_catalog_assigned_fact_area_is_refused_to_adopted_modules_whoever_registers_first() {
    let now = Instant::now();
    // A root-signed catalog assigns keyboard.* to another module, installed or not.
    let (mut r, c) = rig_one(FOX, r#""facts:keyboard.*""#, now);
    r.set_root_areas(vec![("foxglove.keys".into(), "keyboard.*".into())]);
    assert_eq!(
        register(&mut r, c, &["keyboard.*"], now),
        json!([rej("keyboard.*")])
    );
    // The installed catalog module takes it although an adopted one registered first.
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(adopted(FOX, &[]));
    r.apply_manifest(&manifest(FOX, r#""facts:keyboard.*""#));
    r.add_module(entry(
        "foxglove.keys",
        Holder::FirstParty,
        &[],
        Some(&["keyboard.*"]),
    ));
    let f = module(&mut r, FOX, now);
    assert_eq!(
        register(&mut r, f, &["keyboard.*"], now),
        json!([rej("keyboard.*")])
    );
    let k = module(&mut r, "foxglove.keys", now);
    assert_eq!(register(&mut r, k, &["keyboard.*"], now), json!([]));
    // A third-party module with a catalog entry elsewhere cannot take it either.
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(entry(
        "foxglove.keys",
        Holder::FirstParty,
        &[],
        Some(&["keyboard.*"]),
    ));
    r.add_module(entry(
        "example.t",
        Holder::ThirdParty(Source::Sideload),
        &[],
        Some(&["art.*"]),
    ));
    let t = module(&mut r, "example.t", now);
    assert_eq!(
        register(&mut r, t, &["keyboard.*"], now),
        json!([rej("keyboard.*")])
    );
}

#[test]
fn a_registry_reload_revokes_a_fact_route_that_is_no_longer_allowed() {
    let now = Instant::now();
    let (mut r, c) = rig_one(FOX, r#""facts:keyboard.*""#, now);
    assert_eq!(register(&mut r, c, &["keyboard.*"], now), json!([]));
    assert!(set(&mut r, c, "keyboard.game_mode", now)["result"].is_object());
    // A catalog now assigns the area to another module: the route goes at once.
    r.set_root_areas(vec![("foxglove.keys".into(), "keyboard.*".into())]);
    assert_eq!(code(&set(&mut r, c, "keyboard.game_mode", now)), 5);
    // A rival adopted module arriving drops it too.
    let (mut r, c) = rig_one(FOX, r#""facts:keyboard.*""#, now);
    assert_eq!(register(&mut r, c, &["keyboard.*"], now), json!([]));
    r.add_module(adopted("example.rival", &[]));
    r.apply_manifest(&manifest("example.rival", r#""facts:keyboard.*""#));
    r.set_root_areas(vec![]);
    assert_eq!(code(&set(&mut r, c, "keyboard.game_mode", now)), 5);
}

// Asked and off means off (§6.4, v1.26).

const WRITE: &str = "facts.write:weather.*";
const TEMP: &str = "weather.temp";

/// [`manifest`] for an app that also asks for `permissions`.
fn asking(id: &str, provides: &str, permissions: &[&str]) -> Module {
    let asks: Vec<String> = permissions.iter().map(|p| format!("\"{p}\"")).collect();
    let asks = asks.join(", ");
    let text = format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"0.1.0\"\nkind = \"adopted\"\nfamily = \"arete\"\nhub = \"1.0\"\nrun = [\"C:\\\\x\\\\x.exe\", \"hub\"]\nprovides = [{provides}]\npermissions = [{asks}]\n"
    );
    Module::parse(&text, &Context::default()).expect("manifest")
}

/// An app providing `weather.*`, asking for `asks` and allowed `granted`, registered.
fn weather(asks: &[&str], granted: &[&str], now: Instant) -> (Router, ConnId) {
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(adopted(ARETE, granted));
    r.apply_manifest(&asking(ARETE, r#""facts:weather.*""#, asks));
    let c = module(&mut r, ARETE, now);
    assert_eq!(register(&mut r, c, &["weather.*"], now), json!([]));
    (r, c)
}

#[test]
fn an_app_that_never_asked_to_write_keeps_writing_what_it_provides() {
    let now = Instant::now();
    // It asks for something else, which is not allowed.
    let (mut r, c) = weather(&["facts.read:keyboard.*"], &[], now);
    assert!(set(&mut r, c, TEMP, now)["result"].is_object());
    r.set_module_grants(ARETE, Vec::new());
    assert_eq!(r.fact(TEMP), Some(&json!(true)));
    assert!(set(&mut r, c, TEMP, now)["result"].is_object());
}

#[test]
fn an_app_that_asks_to_write_writes_only_while_allowed() {
    let now = Instant::now();
    // Allowed: as before.
    let (mut r, c) = weather(&[WRITE], &[WRITE], now);
    assert!(set(&mut r, c, TEMP, now)["result"].is_object());
    // Waiting or turned down (neither is allowed): the declaration is not the permission.
    let (mut r, c) = weather(&[WRITE], &[], now);
    assert_eq!(code(&set(&mut r, c, TEMP, now)), 5);
    assert_eq!(r.fact(TEMP), None);
    // Allow: at once, with no second registration.
    r.set_module_grants(ARETE, vec![WRITE.into()]);
    assert!(set(&mut r, c, TEMP, now)["result"].is_object());
    // Turned off: what it wrote goes with the permission, and it writes no more.
    r.drop_module_grants(ARETE, Some(&[WRITE.to_string()]));
    assert_eq!(r.fact(TEMP), None);
    assert_eq!(code(&set(&mut r, c, TEMP, now)), 5);
    r.set_module_grants(ARETE, vec![WRITE.into()]);
    assert!(set(&mut r, c, TEMP, now)["result"].is_object());
}

#[test]
fn a_permission_turned_off_counts_as_asked_also_when_the_manifest_does_not_name_it() {
    let now = Instant::now();
    let (mut r, c) = weather(&[], &[WRITE], now);
    assert!(set(&mut r, c, TEMP, now)["result"].is_object());
    r.drop_module_grants(ARETE, None);
    assert_eq!(r.fact(TEMP), None);
    assert_eq!(code(&set(&mut r, c, TEMP, now)), 5);
}

#[test]
fn only_what_the_switched_off_permission_covers_is_cleared() {
    let now = Instant::now();
    let both = [WRITE, "facts.write:tide.*"];
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(adopted(ARETE, &both));
    let provides = r#""facts:weather.*", "facts:tide.*""#;
    r.apply_manifest(&asking(ARETE, provides, &both));
    let c = module(&mut r, ARETE, now);
    assert_eq!(
        register(&mut r, c, &["weather.*", "tide.*"], now),
        json!([])
    );
    r.publish("hub.safe_mode", json!(false));
    for key in [TEMP, "tide.height"] {
        assert!(set(&mut r, c, key, now)["result"].is_object(), "{key}");
    }
    r.drop_module_grants(ARETE, Some(&[WRITE.to_string()]));
    assert_eq!(r.fact(TEMP), None);
    assert_eq!(r.fact("tide.height"), Some(&json!(true)));
    assert_eq!(r.fact("hub.safe_mode"), Some(&json!(false)));
}

#[test]
fn a_registration_whose_write_is_off_holds_nothing_against_another_app() {
    let now = Instant::now();
    let other = "example.other";
    let (mut r, c) = weather(&[WRITE], &[], now);
    r.add_module(adopted(other, &[]));
    r.apply_manifest(&asking(other, r#""facts:weather.*""#, &[]));
    let o = module(&mut r, other, now);
    assert_eq!(register(&mut r, o, &["weather.*"], now), json!([]));
    assert!(set(&mut r, o, TEMP, now)["result"].is_object());
    assert_eq!(code(&set(&mut r, c, TEMP, now)), 5);
}

/// Through the registry: an update that starts asking takes the declaration back in a running
/// hub, and a "no" outlasts an update that stops asking, and a restart.
#[cfg(windows)]
#[test]
fn asked_and_off_holds_after_an_update_and_a_reload() {
    use hideout_registry::Registry;
    const AT: &str = "2026-11-28T10:00:00Z";
    let tmp =
        crate::scratch::temp_dir().join(format!("hideout-router-asked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let (home, install, folder) = (tmp.join("home"), tmp.join("install"), tmp.join("manifest"));
    for d in [&home, &install, &folder] {
        std::fs::create_dir_all(d).unwrap();
    }
    let exe = install.join("example.exe");
    std::fs::write(&exe, b"fake").unwrap();
    let run = exe.display().to_string().replace('\\', "/");
    let asks = [WRITE, "channel.offer:previews"];
    let update = |asking: bool| {
        let permissions = if asking {
            format!("permissions = [\"{}\", \"{}\"]\n", asks[0], asks[1])
        } else {
            String::new()
        };
        std::fs::write(
            folder.join("module.toml"),
            format!(
                "id = \"{ARETE}\"\nname = \"Example\"\nversion = \"0.1.0\"\nkind = \"adopted\"\n\
                 family = \"arete\"\nhub = \"1.0\"\nrun = ['{run}']\n\
                 provides = [\"facts:weather.*\", \"channel:previews\"]\n{permissions}"
            ),
        )
        .unwrap();
        let mut reg = Registry::open(&home, false).unwrap();
        reg.register_adopted(&folder, AT, &|_, _| Ok(())).unwrap();
        reg
    };
    let now = Instant::now();
    let load = |reg: &Registry| {
        let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
        r.set_launch_check(Box::new(|_, _| Ok(())));
        r.load_registry(reg);
        r
    };
    let start = |r: &mut Router| {
        let c = module(r, ARETE, now);
        let reg = json!({"jsonrpc":"2.0","id":1,"method":"module.register","params":
            {"methods":[],"facts":["weather.*"],"channels":["previews"],"apis":{}}});
        let out = r.receive(c, &reg.to_string(), now);
        r.receive(
            c,
            r#"{"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}"#,
            now,
        );
        (c, sends(&out, c)[0]["result"]["rejected"].clone())
    };

    // It asks for neither: both declarations count.
    let mut r = load(&update(false));
    let (c, rejected) = start(&mut r);
    assert_eq!(rejected, json!([]));
    assert!(set(&mut r, c, TEMP, now)["result"].is_object());

    // Turned off here, then a record read before that is applied: it stays off until allowed.
    let seq = r.asked_seq();
    let earlier = Asked::read(&Registry::open(&home, false).unwrap());
    let write = vec![WRITE.to_string()];
    r.set_module_grants(ARETE, write.clone());
    r.drop_module_grants(ARETE, Some(&write));
    r.set_asked(earlier, seq);
    assert_eq!(code(&set(&mut r, c, TEMP, now)), 5);
    r.set_module_grants(ARETE, write);
    assert!(set(&mut r, c, TEMP, now)["result"].is_object());

    // The update asks. Both wait, so neither declaration counts, and what was written goes.
    let mut reg = update(true);
    r.set_asked(Asked::read(&reg), r.asked_seq());
    let files = reg
        .inventory
        .modules
        .iter()
        .map(|(id, m)| (id.clone(), m.granted.clone()))
        .collect();
    r.narrow_module_grants(&files);
    assert_eq!(r.fact(TEMP), None);
    assert_eq!(code(&set(&mut r, c, TEMP, now)), 5);

    // Turned down, then an update that stops asking, then a restart.
    let list = reg.permission_list(ARETE).unwrap();
    let no: Vec<String> = asks.iter().map(|a| a.to_string()).collect();
    reg.deny_listed(ARETE, &list.list_hash, &no, AT, "dialog")
        .unwrap();
    let mut r = load(&update(false));
    let (c, rejected) = start(&mut r);
    assert_eq!(rejected, json!([rej("previews")]));
    assert_eq!(code(&set(&mut r, c, TEMP, now)), 5);
    let _ = std::fs::remove_dir_all(&tmp);
}
