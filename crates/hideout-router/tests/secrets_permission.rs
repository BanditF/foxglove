//! What must hold (#1534): an app reads and writes its own saved secrets only while it holds the
//! `secrets` permission. A refusal changes nothing, and the user's own Save and Remove work
//! either way. The in-memory secret store and temp folders only.
use std::time::Instant;

use hideout_contract::capability::{Capability, Holder, Source};
use hideout_contract::module::{Context, Module};
use hideout_registry::Registry;
use hideout_router::secrets::MemorySecrets;
use hideout_router::{ConnId, ModuleEntry, Origin, Out, Router, Settings};
use serde_json::{json, Value};

const ID: &str = "example.bridged";
const REFUSED: &str = "Not allowed in Hideout yet. The user can allow it there.";

const MANIFEST: &str = r#"
id = "example.bridged"
name = "Example bridged"
version = "1.0.0"
kind = "service"
family = "foxglove"
hub = "1.0"
transport = "stdio"
api = { foxglove = "1.2" }
run = ["example.exe"]
description = "A bridged example."
permissions = ["secrets"]

[[secrets]]
name = "pw"
label = "Password"
"#;

fn router() -> Router {
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.set_secret_store(Box::new(MemorySecrets::default()));
    router
}

/// A router with the app added and not yet allowed anything.
fn with_app() -> Router {
    let mut router = router();
    router.add_module(ModuleEntry {
        id: ID.into(),
        name: ID.into(),
        holder: Holder::ThirdParty(Source::Catalog),
        granted: vec![],
        catalog_provide: Some(vec![]),
        channel_risk: Default::default(),
        activate_on_call: false,
        panels: None,
        settings_dir: String::new(),
        data_dir: String::new(),
        registered_version: None,
    });
    router.apply_manifest(&Module::parse(MANIFEST, &Context::default()).unwrap());
    router
}

fn asked(router: &mut Router, conn: ConnId, method: &str, params: Value) -> Value {
    let line = json!({"jsonrpc":"2.0","id": 7,"method": method,"params": params});
    router
        .receive(conn, &line.to_string(), Instant::now())
        .into_iter()
        .find_map(|o| match o {
            Out::Send(_, v) if v["id"] == 7 => Some(v),
            _ => None,
        })
        .expect("an answer")
}

fn connect(router: &mut Router) -> ConnId {
    let conn = router.connect(Origin::Bridged(ID.into()));
    let hello = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "api":"1.3","version":"1.0.0","client":{"name":"example","version":"1.0.0"}}});
    router.receive(conn, &hello.to_string(), Instant::now());
    conn
}

fn get(router: &mut Router, conn: ConnId) -> Value {
    asked(router, conn, "secrets.get", json!({"name": "pw"}))
}

fn set(router: &mut Router, conn: ConnId, value: Value) -> Value {
    let params = json!({"name": "pw", "value": value});
    asked(router, conn, "secrets.set", params)
}

fn refused(answer: Value) {
    assert_eq!(answer["error"]["code"], 5, "{answer}");
    assert_eq!(answer["error"]["data"]["reason"], REFUSED, "{answer}");
}

/// Reading, replacing and removing are all refused, and so is a name the app doesn't declare:
/// the permission is looked at first.
fn all_refused(router: &mut Router, conn: ConnId) {
    refused(get(router, conn));
    refused(set(router, conn, json!("theirs")));
    refused(set(router, conn, Value::Null));
    refused(asked(router, conn, "secrets.get", json!({"name": "other"})));
}

fn saves(router: &mut Router, value: Option<&str>) {
    assert_eq!(
        router.set_secret(ID, "pw", value.map(String::from), 1),
        [Out::HubResult {
            tag: 1,
            result: Ok(json!({}))
        }]
    );
}

#[test]
fn saved_secrets_are_read_and_written_only_while_allowed() {
    let mut router = with_app();
    let conn = connect(&mut router);
    // Waiting for the user. Their own Save works.
    saves(&mut router, Some("mine"));
    all_refused(&mut router, conn);
    assert_eq!(router.secrets_saved(ID), ["pw"]);

    router.set_module_grants(ID, vec!["secrets".into()]);
    assert_eq!(
        get(&mut router, conn)["result"],
        json!({"value": "mine"}),
        "the refused writes changed nothing"
    );

    // Turned off: the running app is refused at once, and the value stays. The user's own
    // Remove and Save still work.
    router.drop_module_grants(ID, None);
    all_refused(&mut router, conn);
    assert_eq!(router.secrets_saved(ID), ["pw"]);
    saves(&mut router, None);
    assert!(router.secrets_saved(ID).is_empty());
    saves(&mut router, Some("again"));

    router.set_module_grants(ID, vec!["secrets".into()]);
    assert_eq!(get(&mut router, conn)["result"], json!({"value": "again"}));

    // The install record narrowed by anyone: refused; naming it there again widens nothing.
    router.narrow_module_grants(&[(ID.to_string(), vec![])].into());
    all_refused(&mut router, conn);
    router.narrow_module_grants(&[(ID.to_string(), vec!["secrets".to_string()])].into());
    all_refused(&mut router, conn);

    router.set_module_grants(ID, vec!["secrets".into()]);
    assert_eq!(get(&mut router, conn)["result"], json!({"value": "again"}));
}

/// The settings form learns whether the app may read what it saves, and hears of a change.
#[test]
fn the_form_is_told_whether_the_app_may_read() {
    let mut router = with_app();
    let told = |allowed: bool| Out::SecretsAccess {
        module: ID.into(),
        allowed,
    };
    assert_eq!(
        router.secrets_status(ID, 1),
        [Out::HubResult {
            tag: 1,
            result: Ok(json!({"saved": [], "allowed": false}))
        }]
    );
    let out = router.set_module_grants(ID, vec!["secrets".into()]);
    assert!(out.contains(&told(true)), "{out:?}");
    let out = router.set_module_grants(ID, vec!["secrets".into()]);
    assert!(!out.contains(&told(true)), "said once: {out:?}");
    let out = router.drop_module_grants(ID, None);
    assert!(out.contains(&told(false)), "{out:?}");
}

/// With the program check installed, an Allow reaches an app that is already connected over its
/// own pipes only when it connects again.
#[test]
fn an_allow_reaches_a_connected_app_at_its_next_connection() {
    let mut router = with_app();
    router.set_identity_lookup(Box::new(|_, _| None));
    router.set_secret(ID, "pw", Some("mine".into()), 1);
    let running = connect(&mut router);
    router.bind_module_grants(ID, r"C:\test\example.exe", &"a".repeat(64));
    router.set_module_grants_for(ID, vec!["secrets".into()], "");
    refused(get(&mut router, running));
    let next = connect(&mut router);
    assert_eq!(get(&mut router, next)["result"], json!({"value": "mine"}));
}

/// A hub that starts from the install record holds to it.
#[test]
fn a_router_loaded_from_the_install_record_holds_to_it() {
    let tmp = std::env::temp_dir().join(format!("hideout-router-secrets-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let (home, install, folder) = (tmp.join("home"), tmp.join("install"), tmp.join("manifest"));
    for d in [&home, &install, &folder] {
        std::fs::create_dir_all(d).unwrap();
    }
    let exe = install.join("example.exe");
    std::fs::write(&exe, b"not a program").unwrap();
    let run = exe.display().to_string().replace('\\', "/");
    let text = MANIFEST
        .replace("kind = \"service\"", "kind = \"adopted\"")
        .replace("run = [\"example.exe\"]", &format!("run = ['{run}']"));
    std::fs::write(folder.join("module.toml"), text).unwrap();
    let mut reg = Registry::open(&home, false).unwrap();
    reg.register_adopted(&folder, "2026-11-28T10:00:00Z", &|_, _| Ok(()))
        .unwrap();

    let answer = |reg: &Registry| {
        let mut router = router();
        router.load_registry(reg);
        router.set_secret(ID, "pw", Some("mine".into()), 1);
        let conn = connect(&mut router);
        get(&mut router, conn)
    };
    // Waiting.
    refused(answer(&reg));
    // Declined.
    let record = reg.inventory.modules.get_mut(ID).unwrap();
    record.declined_permissions = std::mem::take(&mut record.pending_permissions);
    refused(answer(&reg));
    // Allowed.
    let secrets = Capability::parse("secrets").unwrap();
    assert_eq!(reg.inventory.grant(ID, &[secrets]), Some(vec![]));
    assert_eq!(answer(&reg)["result"], json!({"value": "mine"}));
    // Turned off.
    reg.inventory.modules.get_mut(ID).unwrap().granted.clear();
    refused(answer(&reg));
    let _ = std::fs::remove_dir_all(&tmp);
}
