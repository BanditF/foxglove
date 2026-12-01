// SPDX-License-Identifier: MIT
//! The legacy keyboard grant in the router (#1155-B, contract section 6.3): the adopted module
//! `foxglove` provides `devices.*`, `lighting.*`, `art.*`, `screens.*`, `behaviors.*`,
//! `profiles.*` and `focus.*` only while the user's grant (path and SHA-256 of the program) matches
//! the image the supervisor verified for that connection. Window-free.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use hideout_contract::capability::{Holder, Source};
use hideout_contract::module::{Context, Module};
use hideout_registry::keyboard::{GrantState, KeyboardGrant, GRANT_AREAS, LEGACY_MODULE};
use hideout_router::checks::{never_name, LEGACY_FOXGLOVE_ID};
use hideout_router::{ConnId, ModuleEntry, Origin, Out, Router, Settings};
use serde_json::{json, Value};

const FOX: &str = "foxglove";
const CALLER: &str = "example.tool";
const PATH: &str = r"C:\Apps\Foxglove\foxglove.exe";
const HASH: &str = "ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12";
const OTHER: &str = "cd34cd34cd34cd34cd34cd34cd34cd34cd34cd34cd34cd34cd34cd34cd34cd34";

type Identity = Arc<Mutex<Option<(String, String)>>>;

fn identity(path: &str, sha: &str) -> Identity {
    Arc::new(Mutex::new(Some((path.into(), sha.into()))))
}

fn grant(state: GrantState) -> KeyboardGrant {
    KeyboardGrant {
        state,
        path: PATH.into(),
        sha256: HASH.into(),
        at: "2026-11-12T10:00:00Z".into(),
        reason: None,
    }
}

fn grants(g: Option<KeyboardGrant>) -> HashMap<String, KeyboardGrant> {
    g.into_iter().map(|g| (FOX.to_string(), g)).collect()
}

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

fn adopted(id: &str, granted: &[&str]) -> ModuleEntry {
    let mut e = entry(id, Holder::ThirdParty(Source::Sideload), granted, None);
    e.registered_version = Some("0.1.0".into());
    e
}

fn manifest(id: &str, provides: &[&str]) -> Module {
    let list: Vec<String> = provides.iter().map(|p| format!("\"{p}\"")).collect();
    let text = format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"0.1.0\"\nkind = \"adopted\"\nfamily = \"foxglove\"\nhub = \"1.0\"\nrun = [\"C:\\\\x\\\\x.exe\"]\nprovides = [{}]\n",
        list.join(", ")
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

fn register(r: &mut Router, c: ConnId, methods: &[&str], now: Instant) -> Vec<String> {
    let reg = json!({"jsonrpc":"2.0","id":1,"method":"module.register","params":
        {"methods":methods,"facts":[],"channels":[],"apis":{}}});
    let out = r.receive(c, &reg.to_string(), now);
    r.receive(
        c,
        r#"{"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}"#,
        now,
    );
    sends(&out, c)[0]["result"]["rejected"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["item"].as_str().unwrap().to_string())
        .collect()
}

fn call(r: &mut Router, c: ConnId, id: u64, method: &str, now: Instant) -> Vec<Out> {
    let m = json!({"jsonrpc":"2.0","id":id,"method":method,"params":{}});
    r.receive(c, &m.to_string(), now)
}

/// Calls `method` as `c`, returns what `to` received (and answers it), and the caller's error
/// code, if the caller was answered with one.
fn try_call(
    r: &mut Router,
    c: ConnId,
    to: ConnId,
    method: &str,
    now: Instant,
) -> (Vec<Value>, Option<i64>) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(5000);
    let out = call(r, c, NEXT.fetch_add(1, Ordering::SeqCst), method, now);
    let got = sends(&out, to);
    for g in &got {
        let ans = json!({"jsonrpc":"2.0","id":g["id"],"result":{}});
        r.receive(to, &ans.to_string(), now);
    }
    let code = sends(&out, c)
        .iter()
        .find_map(|v| v["error"]["code"].as_i64());
    (got, code)
}

fn areas() -> Vec<String> {
    GRANT_AREAS.iter().map(|a| a.to_string()).collect()
}

fn decls(list: &[String]) -> Vec<String> {
    list.iter().map(|m| format!("method:{m}")).collect()
}

fn strs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

/// A hub with the adopted module `foxglove` (no `provide:` grants, the manifest declaring the
/// seven areas), a caller allowed to call them, the supervisor's checks passing and the verified
/// identity `id`.
fn rig(id: &Identity) -> Router {
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(adopted(FOX, &[]));
    r.apply_manifest(&manifest(FOX, &strs(&decls(&areas()))));
    r.add_module(entry(
        CALLER,
        Holder::FirstParty,
        &[
            "devices.read",
            "devices.write",
            "lighting.write",
            "app.windows",
        ],
        None,
    ));
    r.set_launch_check(Box::new(|_, _| Ok(())));
    let id = id.clone();
    r.set_identity_lookup(Box::new(move |_, _| id.lock().unwrap().clone()));
    r
}

fn connect_both(r: &mut Router, now: Instant) -> (ConnId, ConnId) {
    let f = module(r, FOX, now);
    let c = module(r, CALLER, now);
    (f, c)
}

#[test]
fn the_ids_agree() {
    assert_eq!(LEGACY_MODULE, LEGACY_FOXGLOVE_ID);
}

#[test]
fn without_a_grant_none_of_the_areas_is_provided() {
    let now = Instant::now();
    let id = identity(PATH, HASH);
    let mut r = rig(&id);
    let (f, c) = connect_both(&mut r, now);
    let rejected = register(&mut r, f, &strs(&areas()), now);
    assert_eq!(rejected.len(), 7, "{rejected:?}");
    let (got, code) = try_call(&mut r, c, f, "devices.list", now);
    assert!(got.is_empty());
    assert_eq!(code, Some(-32601));
}

#[test]
fn a_valid_grant_provides_all_seven_areas_and_routes_calls() {
    let now = Instant::now();
    let id = identity(PATH, HASH);
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    let (f, c) = connect_both(&mut r, now);
    let rejected = register(&mut r, f, &strs(&areas()), now);
    assert!(rejected.is_empty(), "{rejected:?}");
    for area in areas() {
        let method = area.replace('*', "ping");
        let (got, code) = try_call(&mut r, c, f, &method, now);
        // The caller may lack the permission for some area: the point is that the router never
        // answers "method not found" and a permitted call reaches the provider.
        assert!(code != Some(-32601), "{method}");
        if method == "devices.ping" || method == "lighting.ping" {
            assert_eq!(got.len(), 1, "{method}: {code:?}");
        }
    }
}

#[test]
fn a_hash_a_path_or_a_missing_identity_voids_it() {
    let now = Instant::now();
    for (what, who) in [
        ("another hash", Some((PATH.to_string(), OTHER.to_string()))),
        (
            "another path",
            Some((
                r"C:\Apps\Elsewhere\foxglove.exe".to_string(),
                HASH.to_string(),
            )),
        ),
        ("no verified identity", None),
    ] {
        let id: Identity = Arc::new(Mutex::new(who));
        let mut r = rig(&id);
        r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
        let (f, _) = connect_both(&mut r, now);
        let rejected = register(&mut r, f, &strs(&areas()), now);
        assert_eq!(rejected.len(), 7, "{what}: {rejected:?}");
    }
}

#[test]
fn path_spelling_does_not_matter_but_the_hash_does() {
    let now = Instant::now();
    let id = identity(
        &PATH.to_lowercase().replace('\\', "/"),
        &HASH.to_uppercase(),
    );
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    let (f, _) = connect_both(&mut r, now);
    assert!(register(&mut r, f, &strs(&areas()), now).is_empty());
}

#[test]
fn off_void_and_unknown_records_provide_nothing() {
    let now = Instant::now();
    for state in [GrantState::Off, GrantState::Void, GrantState::Unknown] {
        let id = identity(PATH, HASH);
        let mut r = rig(&id);
        r.set_keyboard_grants(grants(Some(grant(state))));
        let (f, _) = connect_both(&mut r, now);
        assert_eq!(
            register(&mut r, f, &strs(&areas()), now).len(),
            7,
            "{state:?}"
        );
    }
}

#[test]
fn a_grant_for_another_id_or_a_catalog_module_with_the_id_gives_nothing() {
    let now = Instant::now();
    let id = identity(PATH, HASH);
    // The grant map holding an entry for another adopted module changes nothing for it.
    let mut r = rig(&id);
    r.add_module(adopted("foxglove.twin", &[]));
    r.apply_manifest(&manifest("foxglove.twin", &strs(&decls(&areas()))));
    let mut map = grants(Some(grant(GrantState::On)));
    map.insert("foxglove.twin".into(), grant(GrantState::On));
    r.set_keyboard_grants(map);
    let t = module(&mut r, "foxglove.twin", now);
    assert_eq!(register(&mut r, t, &strs(&areas()), now).len(), 7);
    // A catalog (not adopted) module with the id foxglove is not the legacy module.
    let mut r = rig(&id);
    r.add_module(entry(
        FOX,
        Holder::ThirdParty(Source::Catalog),
        &[],
        Some(&["devices.*"]),
    ));
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    let f = module(&mut r, FOX, now);
    assert_eq!(register(&mut r, f, &strs(&areas()), now).len(), 7);
}

#[test]
fn an_area_the_manifest_does_not_declare_is_not_provided() {
    let now = Instant::now();
    let id = identity(PATH, HASH);
    let mut r = rig(&id);
    r.apply_manifest(&manifest(FOX, &["method:devices.*"]));
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    let (f, _) = connect_both(&mut r, now);
    let rejected = register(&mut r, f, &["devices.*", "lighting.*", "gpu.*"], now);
    assert_eq!(rejected, ["lighting.*", "gpu.*"]);
}

#[test]
fn a_catalog_that_assigns_the_area_to_another_module_wins() {
    let now = Instant::now();
    let id = identity(PATH, HASH);
    let mut r = rig(&id);
    r.add_module(entry(
        "foxglove.devices",
        Holder::FirstParty,
        &[],
        Some(&["devices.*"]),
    ));
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    let (f, _) = connect_both(&mut r, now);
    let rejected = register(&mut r, f, &strs(&areas()), now);
    assert_eq!(rejected, ["devices.*"]);
    // A root-signed area of another module wins too.
    let mut r = rig(&id);
    r.set_root_areas(vec![("foxglove.lights".into(), "lighting.*".into())]);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    let f = module(&mut r, FOX, now);
    assert_eq!(register(&mut r, f, &strs(&areas()), now), ["lighting.*"]);
}

#[test]
fn names_that_reset_flash_erase_or_bond_are_never_routed() {
    let now = Instant::now();
    for bad in [
        "devices.reset",
        "devices.reset_all",
        "devices.enter-bootloader",
        "devices.bootloader",
        "devices.flash",
        "lighting.flash_firmware",
        "devices.erase",
        "devices.DFU",
        "devices.bond",
        "devices.unbond",
        "devices.resetAll",
        "devices.factoryReset",
        "devices.enterDfu",
        "devices.flashFirmware",
        "devices.clearBonds",
        "devices.re_set_all_BOOTLOADER",
    ] {
        assert!(never_name(bad), "{bad}");
    }
    // The ordinary words that only contain a never-word are not caught.
    for fine in [
        "lighting.presets.list",
        "devices.respond",
        "devices.read",
        "art.list",
    ] {
        assert!(!never_name(fine), "{fine}");
    }
    let id = identity(PATH, HASH);
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    let (f, c) = connect_both(&mut r, now);
    // An exact never-name is refused at register.
    assert_eq!(
        register(&mut r, f, &["devices.reset", "devices.read"], now),
        ["devices.reset"]
    );
    // A wildcard is accepted, and the router refuses the never-names at call time.
    assert!(register(&mut r, f, &["devices.*"], now).is_empty());
    for bad in ["devices.reset_all", "devices.bootloader", "devices.flash"] {
        let (got, code) = try_call(&mut r, c, f, bad, now);
        assert!(got.is_empty(), "{bad}");
        assert_eq!(code, Some(-32601), "{bad}");
    }
    let (got, _) = try_call(&mut r, c, f, "devices.read", now);
    assert_eq!(got.len(), 1);
}

#[test]
fn turning_it_off_acts_at_once_and_foxglove_stays_connected() {
    let now = Instant::now();
    let id = identity(PATH, HASH);
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    let (f, c) = connect_both(&mut r, now);
    assert!(register(&mut r, f, &strs(&areas()), now).is_empty());
    assert_eq!(try_call(&mut r, c, f, "devices.read", now).0.len(), 1);
    // Off: the very next call is refused like a method nobody provides; the connection lives.
    r.set_keyboard_grants(grants(Some(KeyboardGrant {
        state: GrantState::Off,
        path: String::new(),
        sha256: String::new(),
        ..grant(GrantState::Off)
    })));
    let (got, code) = try_call(&mut r, c, f, "devices.read", now);
    assert!(got.is_empty());
    assert_eq!(code, Some(-32601));
    let out = call(&mut r, f, 77, "ping", now);
    assert!(sends(&out, f)[0].get("result").is_some(), "{out:?}");
    assert!(!out.iter().any(|o| matches!(o, Out::Close(_))));
    // Removing the record has the same effect; turning it on again brings the routes back.
    r.set_keyboard_grants(grants(None));
    assert_eq!(
        try_call(&mut r, c, f, "lighting.write", now).1,
        Some(-32601)
    );
    // Allowed again: what Foxglove asked for at register comes back, it need not register again.
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    assert_eq!(try_call(&mut r, c, f, "devices.read", now).0.len(), 1);
}

#[test]
fn a_changed_identity_on_a_second_instance_closes_the_areas() {
    // A swap: a second instance of the module connects with another image. Every live
    // instance must match, so the areas close for both until the grant matches again.
    let now = Instant::now();
    let id = identity(PATH, HASH);
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    let (f, _) = connect_both(&mut r, now);
    assert!(register(&mut r, f, &strs(&areas()), now).is_empty());
    *id.lock().unwrap() = Some((PATH.into(), OTHER.into()));
    let f2 = module(&mut r, FOX, now);
    assert_eq!(register(&mut r, f2, &strs(&areas()), now).len(), 7);
    assert!(r
        .set_keyboard_grants(grants(Some(grant(GrantState::On))))
        .iter()
        .all(|o| !matches!(o, Out::Close(_))));
}

#[test]
fn the_registry_carries_an_existing_grant_over_and_never_adds_one() {
    use hideout_registry::Registry;
    let tmp = crate::scratch::temp_dir().join(format!("hideout-router-kb-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let home = tmp.join("home");
    let install = tmp.join("install");
    let folder = tmp.join("manifest");
    for d in [&home, &install, &folder] {
        std::fs::create_dir_all(d).unwrap();
    }
    let exe = install.join("foxglove.exe");
    std::fs::write(&exe, b"fake").unwrap();
    let run = exe.display().to_string().replace('\\', "/");
    let list = decls(&areas())
        .iter()
        .map(|d| format!("\"{d}\""))
        .collect::<Vec<_>>()
        .join(", ");
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"foxglove\"\nname = \"Foxglove\"\nversion = \"0.1.0\"\nkind = \"adopted\"\n\
             family = \"foxglove\"\nhub = \"1.0\"\nrun = ['{run}']\nprovides = [{list}]\n\
             api = {{ foxglove = \"1.13\" }}\n"
        ),
    )
    .unwrap();
    let mut reg = Registry::open(&home, false).unwrap();
    reg.register_adopted(&folder, "2026-11-12T10:00:00Z", &|_, _| Ok(()))
        .unwrap();
    let now = Instant::now();

    // Adopted, never allowed: loading the registry gives no area.
    let id = identity(PATH, HASH);
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.set_launch_check(Box::new(|_, _| Ok(())));
    let idc = id.clone();
    r.set_identity_lookup(Box::new(move |_, _| idc.lock().unwrap().clone()));
    r.load_registry(&reg);
    let f = module(&mut r, FOX, now);
    assert_eq!(register(&mut r, f, &strs(&areas()), now).len(), 7);

    // Allowed in the registry, loaded again (a restart, an upgrade): it carries over.
    let canon = reg.keyboard_exe(FOX).unwrap();
    reg.allow_keyboard(FOX, &canon, HASH, "2026-11-12T10:00:00Z")
        .unwrap();
    *id.lock().unwrap() = Some((canon.clone(), HASH.into()));
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.set_launch_check(Box::new(|_, _| Ok(())));
    let idc = id.clone();
    r.set_identity_lookup(Box::new(move |_, _| idc.lock().unwrap().clone()));
    r.load_registry(&Registry::open(&home, false).unwrap());
    let f = module(&mut r, FOX, now);
    assert!(register(&mut r, f, &strs(&areas()), now).is_empty());
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn a_second_connection_with_another_image_closes_the_routes_the_first_held() {
    let now = Instant::now();
    let id = identity(PATH, HASH);
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    let (f, c) = connect_both(&mut r, now);
    assert!(register(&mut r, f, &strs(&areas()), now).is_empty());
    assert_eq!(try_call(&mut r, c, f, "devices.list", now).0.len(), 1);
    // Another instance connects, and its verified image is not the granted one.
    *id.lock().unwrap() = Some((PATH.to_string(), OTHER.to_string()));
    let _f2 = module(&mut r, FOX, now);
    let (got, code) = try_call(&mut r, c, f, "devices.list", now);
    assert!(got.is_empty());
    assert_eq!(code, Some(-32601));
}

#[test]
fn a_file_change_can_only_narrow_a_grant_never_widen_it() {
    let now = Instant::now();
    let id = identity(PATH, HASH);
    // Nothing granted here: a file that says `on` (another process wrote it) gives nothing.
    let mut r = rig(&id);
    r.narrow_keyboard_grants(&grants(Some(grant(GrantState::On))));
    let (f, _) = connect_both(&mut r, now);
    assert_eq!(register(&mut r, f, &strs(&areas()), now).len(), 7);
    // Off here stays off against an `on` file.
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::Off))));
    r.narrow_keyboard_grants(&grants(Some(grant(GrantState::On))));
    let (f, _) = connect_both(&mut r, now);
    assert_eq!(register(&mut r, f, &strs(&areas()), now).len(), 7);
    // The same grant in the file keeps it; another hash in the file voids it; a missing record
    // turns it off, at once, for a routed call.
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    r.narrow_keyboard_grants(&grants(Some(grant(GrantState::On))));
    let (f, c) = connect_both(&mut r, now);
    assert!(register(&mut r, f, &strs(&areas()), now).is_empty());
    assert_eq!(try_call(&mut r, c, f, "devices.list", now).0.len(), 1);
    let mut edited = grant(GrantState::On);
    edited.sha256 = OTHER.into();
    r.narrow_keyboard_grants(&grants(Some(edited)));
    assert_eq!(try_call(&mut r, c, f, "devices.list", now).1, Some(-32601));
    // Once narrowed, an `on` file does not bring it back; only the user's Allow does.
    r.narrow_keyboard_grants(&grants(Some(grant(GrantState::On))));
    assert_eq!(try_call(&mut r, c, f, "devices.list", now).1, Some(-32601));
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    assert_eq!(try_call(&mut r, c, f, "devices.list", now).0.len(), 1);
    // A record that vanished from the file turns it off.
    r.narrow_keyboard_grants(&grants(None));
    assert_eq!(try_call(&mut r, c, f, "devices.list", now).1, Some(-32601));
}

#[test]
fn a_read_made_before_an_allow_leaves_that_grant_on() {
    let now = Instant::now();
    let id = identity(PATH, HASH);
    let mut r = rig(&id);
    // The file is read while it holds no grant; the user allows before the router is told.
    let before = r.allow_seq();
    r.allow_keyboard_grant(FOX, grants(Some(grant(GrantState::On))));
    let (f, c) = connect_both(&mut r, now);
    assert!(register(&mut r, f, &strs(&areas()), now).is_empty());
    r.narrow_keyboard_grants_read_at(&grants(None), before);
    r.narrow_keyboard_grants_read_at(&grants(Some(grant(GrantState::Off))), before);
    r.drop_keyboard_grant_read_at(FOX, before);
    assert_eq!(try_call(&mut r, c, f, "devices.list", now).0.len(), 1);
    // A read made after the Allow narrows as ever.
    r.narrow_keyboard_grants_read_at(&grants(None), r.allow_seq());
    assert_eq!(try_call(&mut r, c, f, "devices.list", now).1, Some(-32601));
    // So does a drop on the strength of one.
    r.allow_keyboard_grant(FOX, grants(Some(grant(GrantState::On))));
    assert_eq!(try_call(&mut r, c, f, "devices.list", now).0.len(), 1);
    r.drop_keyboard_grant_read_at(FOX, r.allow_seq());
    assert_eq!(try_call(&mut r, c, f, "devices.list", now).1, Some(-32601));
}

#[test]
fn dropping_the_grant_in_memory_closes_the_routes_at_once() {
    let now = Instant::now();
    let id = identity(PATH, HASH);
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    let (f, c) = connect_both(&mut r, now);
    assert!(register(&mut r, f, &strs(&areas()), now).is_empty());
    r.drop_keyboard_grant(FOX);
    assert_eq!(try_call(&mut r, c, f, "devices.list", now).1, Some(-32601));
}

#[test]
fn a_lease_answered_after_the_grant_was_taken_away_is_not_kept() {
    let now = Instant::now();
    let id = identity(PATH, HASH);
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    let (f, c) = connect_both(&mut r, now);
    assert!(register(&mut r, f, &strs(&areas()), now).is_empty());
    let out = call(&mut r, c, 9001, "lighting.lease", now);
    let asked = sends(&out, f);
    assert_eq!(asked.len(), 1, "{out:?}");
    // The grant goes while the provider is still answering.
    r.drop_keyboard_grant(FOX);
    let ans = json!({"jsonrpc":"2.0","id":asked[0]["id"],"result":{"lease":"L1"}});
    let out = r.receive(f, &ans.to_string(), now);
    assert!(
        sends(&out, f)
            .iter()
            .any(|m| m["method"] == "lease.closed" && m["params"]["reason"] == "revoked"),
        "{out:?}"
    );
}

#[test]
fn a_pattern_refused_for_another_reason_is_not_restored_with_the_grant() {
    let now = Instant::now();
    let id = identity(PATH, HASH);
    let mut r = rig(&id);
    // Another module holds `focus.*` when Foxglove registers (refused as taken), then leaves.
    r.add_module(entry(
        "example.focus",
        Holder::FirstParty,
        &["provide:focus.*"],
        None,
    ));
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    let x = module(&mut r, "example.focus", now);
    assert!(register(&mut r, x, &["focus.*"], now).is_empty());
    let (f, c) = connect_both(&mut r, now);
    let rejected = register(&mut r, f, &strs(&areas()), now);
    assert_eq!(rejected, ["focus.*"]);
    r.disconnect(x);
    // The grant goes and comes back: what was refused stays refused, what was accepted returns.
    r.drop_keyboard_grant(FOX);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    assert_eq!(try_call(&mut r, c, f, "focus.get", now).0.len(), 0);
    assert_eq!(try_call(&mut r, c, f, "devices.read", now).0.len(), 1);
}

#[test]
fn losing_one_area_ends_that_areas_leases_only() {
    let now = Instant::now();
    let id = identity(PATH, HASH);
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    let (f, c) = connect_both(&mut r, now);
    assert!(register(&mut r, f, &strs(&areas()), now).is_empty());
    let lease = |r: &mut Router, n: u64, method: &str, name: &str| {
        let out = call(r, c, n, method, now);
        let asked = sends(&out, f);
        assert_eq!(asked.len(), 1, "{out:?}");
        let ans = json!({"jsonrpc":"2.0","id":asked[0]["id"],"result":{"lease":name}});
        r.receive(f, &ans.to_string(), now);
    };
    lease(&mut r, 9101, "devices.lease", "D1");
    lease(&mut r, 9102, "lighting.lease", "L1");
    // A catalog now assigns `devices.*` to another module: only that route goes.
    r.add_module(entry(
        "foxglove.devices",
        Holder::FirstParty,
        &[],
        Some(&["devices.*"]),
    ));
    let out = r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    let closed: Vec<String> = sends(&out, f)
        .iter()
        .filter(|m| m["method"] == "lease.closed" && m["params"]["reason"] == "revoked")
        .map(|m| m["params"]["lease"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(closed, ["D1"], "{out:?}");
}

/// An app that asks for `lighting.lease` takes the lease only while allowed it (§6.4, v1.26),
/// and loses the one it holds when that goes. The tests above are the app that never asked.
#[test]
fn an_app_that_asks_for_the_lighting_lease_takes_it_only_while_allowed() {
    const LEASE: &str = "lighting.lease";
    let now = Instant::now();
    let id = identity(PATH, HASH);
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    let asks = format!(
        "id = \"{CALLER}\"\nname = \"Tool\"\nversion = \"0.1.0\"\nkind = \"adopted\"\nfamily = \"arete\"\nhub = \"1.0\"\nrun = [\"C:\\\\x\\\\x.exe\"]\npermissions = [\"{LEASE}\"]\n"
    );
    r.apply_manifest(&Module::parse(&asks, &Context::default()).expect("manifest"));
    let (f, c) = connect_both(&mut r, now);
    assert!(register(&mut r, f, &strs(&areas()), now).is_empty());
    // Waiting: the lease is refused, whatever else the app holds.
    let (got, code) = try_call(&mut r, c, f, LEASE, now);
    assert!(got.is_empty(), "{got:?}");
    assert_eq!(code, Some(5));
    let out = call(&mut r, c, 9300, LEASE, now);
    assert_eq!(
        sends(&out, c)[0]["error"]["data"]["reason"],
        "Tool needs permission to take over lighting. Allow it in Hideout's permissions for Tool."
    );
    assert_eq!(try_call(&mut r, c, f, "devices.list", now).0.len(), 1);
    // Allowed: the lease is handed out.
    let mut held = r.module_grants(CALLER);
    held.push(LEASE.into());
    r.bind_module_grants(CALLER, PATH, HASH);
    r.set_module_grants(CALLER, held);
    let out = call(&mut r, c, 9301, LEASE, now);
    let asked = sends(&out, f);
    assert_eq!(asked.len(), 1, "{out:?}");
    let ans = json!({"jsonrpc":"2.0","id":asked[0]["id"],"result":{"lease":"K2"}});
    r.receive(f, &ans.to_string(), now);
    // Turned off: that lease ends, and no new one is given.
    let out = r.drop_module_grants(CALLER, Some(&[LEASE.to_string()]));
    assert!(
        sends(&out, f).iter().any(|m| m["method"] == "lease.closed"
            && m["params"] == json!({"lease": "K2", "reason": "revoked"})),
        "{out:?}"
    );
    let (got, code) = try_call(&mut r, c, f, LEASE, now);
    assert!(got.is_empty(), "{got:?}");
    assert_eq!(code, Some(5));
}

/// A call waiting for its provider to be ready is checked again before it is passed on: turned
/// off meanwhile, the lighting lease never reaches the provider, though another permission of
/// the caller's covers the method.
#[test]
fn a_queued_lighting_lease_call_is_refused_when_turned_off_meanwhile() {
    const LEASE: &str = "lighting.lease";
    let now = Instant::now();
    let id = identity(PATH, HASH);
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    // The provider is started by a call, so one made before it is ready waits.
    let mut provider = manifest(FOX, &strs(&decls(&areas())));
    provider.activation_on = vec!["call".into()];
    r.apply_manifest(&provider);
    let asks = format!(
        "id = \"{CALLER}\"\nname = \"Tool\"\nversion = \"0.1.0\"\nkind = \"adopted\"\nfamily = \"arete\"\nhub = \"1.0\"\nrun = [\"C:\\\\x\\\\x.exe\"]\npermissions = [\"{LEASE}\"]\n"
    );
    r.apply_manifest(&Module::parse(&asks, &Context::default()).expect("manifest"));
    let mut held = r.module_grants(CALLER);
    held.push(LEASE.into());
    r.bind_module_grants(CALLER, PATH, HASH);
    r.set_module_grants(CALLER, held);
    let (f, c) = connect_both(&mut r, now);
    // Registered, not yet ready.
    let reg = json!({"jsonrpc":"2.0","id":1,"method":"module.register","params":
        {"methods":areas(),"facts":[],"channels":[],"apis":{}}});
    r.receive(f, &reg.to_string(), now);
    let out = call(&mut r, c, 9401, LEASE, now);
    assert!(sends(&out, f).is_empty(), "{out:?}");
    assert!(sends(&out, c).is_empty(), "queued, not refused: {out:?}");
    r.drop_module_grants(CALLER, Some(&[LEASE.to_string()]));
    let out = r.receive(
        f,
        r#"{"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}"#,
        now,
    );
    assert!(
        !sends(&out, f).iter().any(|m| m["method"] == LEASE),
        "{out:?}"
    );
    assert!(
        sends(&out, c)
            .iter()
            .any(|m| m["id"] == 9401 && m["error"]["code"] == 5),
        "{out:?}"
    );
}

// ---- #1267: following a registry-recorded move of the keyboard record ----

const NEWER: &str = "ef56ef56ef56ef56ef56ef56ef56ef56ef56ef56ef56ef56ef56ef56ef56ef56";

fn mv(ancestors: &[(&str, &str)], to: KeyboardGrant) -> hideout_registry::keyboard::KeyboardMove {
    hideout_registry::keyboard::KeyboardMove {
        id: FOX.into(),
        ancestors: ancestors
            .iter()
            .map(|(p, h)| (p.to_string(), h.to_string()))
            .collect(),
        to,
        dev_folder: None,
    }
}

fn moved_to(sha: &str) -> KeyboardGrant {
    let mut g = grant(GrantState::On);
    g.sha256 = sha.into();
    g
}

/// The router holds `on` for HASH, then adopts `m`; the module connects as `sha` and asks a
/// routed call. Returns whether the areas work.
fn adopt_and_try(m: hideout_registry::keyboard::KeyboardMove, sha: &str) -> bool {
    let now = Instant::now();
    let id = identity(PATH, sha);
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    r.adopt_keyboard_moves(&[m]);
    // The file's record is narrowed against afterwards, as the hub does.
    r.narrow_keyboard_grants(&grants(Some(moved_to(sha))));
    let (f, c) = connect_both(&mut r, now);
    register(&mut r, f, &strs(&areas()), now);
    try_call(&mut r, c, f, "devices.list", now).0.len() == 1
}

#[test]
fn a_recorded_move_keeps_the_areas_on_for_the_new_build() {
    assert!(adopt_and_try(mv(&[(PATH, HASH)], moved_to(NEWER)), NEWER));
    // An older ancestor of a longer chain works too.
    assert!(adopt_and_try(
        mv(&[(PATH, HASH), (PATH, OTHER)], moved_to(NEWER)),
        NEWER
    ));
    // Case of the hash or path does not matter.
    assert!(adopt_and_try(
        mv(
            &[(&PATH.to_lowercase(), &HASH.to_uppercase())],
            moved_to(NEWER)
        ),
        NEWER
    ));
}

#[test]
fn without_the_move_the_file_alone_still_voids_the_areas() {
    let now = Instant::now();
    let id = identity(PATH, NEWER);
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    r.narrow_keyboard_grants(&grants(Some(moved_to(NEWER))));
    let (f, c) = connect_both(&mut r, now);
    register(&mut r, f, &strs(&areas()), now);
    assert!(try_call(&mut r, c, f, "devices.list", now).0.is_empty());
}

#[test]
fn a_move_is_refused_unless_every_condition_holds() {
    // Memory not `on` (off, never allowed, void): a move never widens.
    for st in [GrantState::Off, GrantState::Void] {
        let now = Instant::now();
        let id = identity(PATH, NEWER);
        let mut r = rig(&id);
        r.set_keyboard_grants(grants(Some(grant(st))));
        r.adopt_keyboard_moves(&[mv(&[(PATH, HASH)], moved_to(NEWER))]);
        let (f, c) = connect_both(&mut r, now);
        register(&mut r, f, &strs(&areas()), now);
        assert!(try_call(&mut r, c, f, "devices.list", now).0.is_empty());
    }
    let mut r = rig(&identity(PATH, NEWER));
    r.adopt_keyboard_moves(&[mv(&[(PATH, HASH)], moved_to(NEWER))]);
    let (f, c) = connect_both(&mut r, Instant::now());
    register(&mut r, f, &strs(&areas()), Instant::now());
    assert!(try_call(&mut r, c, f, "devices.list", Instant::now())
        .0
        .is_empty());

    // No ancestor is the file memory was allowed for: no link, no move.
    assert!(!adopt_and_try(mv(&[(PATH, OTHER)], moved_to(NEWER)), NEWER));
    assert!(!adopt_and_try(mv(&[], moved_to(NEWER)), NEWER));
    // The ancestor's path is not the allowed path.
    assert!(!adopt_and_try(
        mv(&[(r"C:\Other\foxglove.exe", HASH)], moved_to(NEWER)),
        NEWER
    ));
    // The moved record names another path (a move of the program, not a new build).
    let mut other_path = moved_to(NEWER);
    other_path.path = r"C:\Other\foxglove.exe".into();
    assert!(!adopt_and_try(mv(&[(PATH, HASH)], other_path), NEWER));
    // The moved record is a network path.
    let mut unc = moved_to(NEWER);
    unc.path = r"\\host\share\foxglove.exe".into();
    assert!(!adopt_and_try(mv(&[(PATH, HASH)], unc), NEWER));
    // The moved record is not `on`, or has no valid hash.
    let mut off = moved_to(NEWER);
    off.state = GrantState::Void;
    assert!(!adopt_and_try(mv(&[(PATH, HASH)], off), NEWER));
    assert!(!adopt_and_try(mv(&[(PATH, HASH)], moved_to("")), NEWER));
    assert!(!adopt_and_try(mv(&[(PATH, HASH)], moved_to("zz")), NEWER));
    // A move to the very hash memory holds is no move.
    assert!(adopt_and_try(mv(&[(PATH, HASH)], moved_to(HASH)), HASH));
}

#[test]
fn a_move_does_not_let_another_image_in() {
    // The grant still binds the connecting image: a module with any other hash gets nothing.
    let now = Instant::now();
    let id = identity(PATH, OTHER);
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    r.adopt_keyboard_moves(&[mv(&[(PATH, HASH)], moved_to(NEWER))]);
    let (f, c) = connect_both(&mut r, now);
    register(&mut r, f, &strs(&areas()), now);
    assert!(try_call(&mut r, c, f, "devices.list", now).0.is_empty());
}

#[test]
fn the_router_refuses_a_moved_record_with_a_relative_or_non_fixed_path() {
    let mut rel = moved_to(NEWER);
    rel.path = r"foxglove.exe".into();
    assert!(!adopt_and_try(mv(&[(PATH, HASH)], rel), NEWER));
    let mut dev = moved_to(NEWER);
    dev.path = r"\.\C:\Apps\Foxglove\foxglove.exe".into();
    assert!(!adopt_and_try(mv(&[(PATH, HASH)], dev), NEWER));
}

#[test]
fn a_dev_folder_move_may_change_the_path_only_inside_its_folder() {
    const DIR: &str = r"C:\Apps\Foxglove";
    let inside = format!(r"{DIR}\out\foxglove.exe");
    let dev = |anc: &str, to: &str, folder: Option<&str>| {
        let mut m = mv(&[(anc, HASH)], moved_to(NEWER));
        m.to.path = to.into();
        m.dev_folder = folder.map(String::from);
        m
    };
    // Memory holds the record for `PATH`; the router follows a step inside the folder.
    let now = Instant::now();
    let id = identity(&inside, NEWER);
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    r.adopt_keyboard_moves(&[dev(PATH, &inside, Some(DIR))]);
    r.narrow_keyboard_grants(&grants(Some({
        let mut g = moved_to(NEWER);
        g.path = inside.clone();
        g
    })));
    let (f, c) = connect_both(&mut r, now);
    register(&mut r, f, &strs(&areas()), now);
    let allowed = try_call(&mut r, c, f, "devices.list", now).0.len() == 1;
    assert!(allowed, "a step inside the folder is followed");

    // Never without a dev folder, outside it, or to a network path.
    for (to, folder) in [
        (inside.as_str(), None),
        (r"C:\Other\foxglove.exe", Some(DIR)),
        (r"\\host\share\foxglove.exe", Some(r"\\host\share")),
        (
            r"\\?\UNC\host\share\foxglove.exe",
            Some(r"\\?\UNC\host\share"),
        ),
    ] {
        let id = identity(to, NEWER);
        let mut r = rig(&id);
        r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
        r.adopt_keyboard_moves(&[dev(PATH, to, folder)]);
        r.narrow_keyboard_grants(&grants(Some({
            let mut g = moved_to(NEWER);
            g.path = to.into();
            g
        })));
        let (f, c) = connect_both(&mut r, Instant::now());
        register(&mut r, f, &strs(&areas()), Instant::now());
        assert!(try_call(&mut r, c, f, "devices.list", Instant::now())
            .0
            .is_empty());
    }
}

#[test]
fn a_dev_move_from_outside_the_folder_or_a_network_file_is_refused() {
    const DIR: &str = r"C:\Apps\Foxglove";
    // Memory holds the record for a file outside the folder; the move ends inside it.
    let outside = r"C:\Other\foxglove.exe";
    let inside = r"C:\Apps\Foxglove\out\foxglove.exe";
    let unc = r"\\host\share\foxglove.exe";
    for (from, to) in [(outside, inside), (unc, unc), (PATH, unc)] {
        let id = identity(to, NEWER);
        let mut r = rig(&id);
        let mut held = grant(GrantState::On);
        held.path = from.into();
        r.set_keyboard_grants(grants(Some(held)));
        let mut m = mv(&[(from, HASH)], moved_to(NEWER));
        m.to.path = to.into();
        m.dev_folder = Some(DIR.into());
        r.adopt_keyboard_moves(&[m]);
        let mut now_rec = moved_to(NEWER);
        now_rec.path = to.into();
        r.narrow_keyboard_grants(&grants(Some(now_rec)));
        let (f, c) = connect_both(&mut r, Instant::now());
        register(&mut r, f, &strs(&areas()), Instant::now());
        assert!(try_call(&mut r, c, f, "devices.list", Instant::now())
            .0
            .is_empty());
    }
}

/// #1534: a narrowing of `inventory.json` that takes the keyboard grant away ends the leases
/// held at the keyboard's routes.
#[test]
fn a_file_narrowing_of_the_keyboard_grant_ends_its_leases() {
    let now = Instant::now();
    let id = identity(PATH, HASH);
    let mut r = rig(&id);
    r.set_keyboard_grants(grants(Some(grant(GrantState::On))));
    let (f, c) = connect_both(&mut r, now);
    assert!(register(&mut r, f, &strs(&areas()), now).is_empty());
    let out = call(&mut r, c, 9201, "lighting.lease", now);
    let asked = sends(&out, f);
    assert_eq!(asked.len(), 1, "{out:?}");
    let ans = json!({"jsonrpc":"2.0","id":asked[0]["id"],"result":{"lease":"K1"}});
    r.receive(f, &ans.to_string(), now);
    let out = r.narrow_keyboard_grants(&grants(None));
    let closed: Vec<Value> = sends(&out, f)
        .iter()
        .filter(|m| m["method"] == "lease.closed")
        .map(|m| m["params"].clone())
        .collect();
    assert_eq!(
        closed,
        [json!({"lease": "K1", "reason": "revoked"})],
        "{out:?}"
    );
}
