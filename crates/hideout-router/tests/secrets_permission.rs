//! What must hold (#1534): the hub answers an app's reads and writes of its saved secrets only
//! while it holds the `secrets` permission. A refusal changes nothing, and the user's own Save
//! and Remove work either way. The in-memory secret store and temp folders only.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use hideout_contract::capability::{Capability, Holder, SecretsAccess, Source};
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

/// What the settings form was told in `out`.
fn told(out: &[Out]) -> Vec<SecretsAccess> {
    out.iter()
        .filter_map(|o| match o {
            Out::SecretsAccess { module, access } if module == ID => Some(*access),
            _ => None,
        })
        .collect()
}

/// The settings form learns whether the app is served what it saves, and hears of a change.
#[test]
fn the_form_is_told_whether_the_app_is_served() {
    let mut router = with_app();
    assert_eq!(
        router.secrets_status(ID, 1),
        [
            Out::SecretsAccess {
                module: ID.into(),
                access: SecretsAccess::NotAllowed
            },
            Out::HubResult {
                tag: 1,
                result: Ok(json!({"saved": []}))
            }
        ]
    );
    let out = router.set_module_grants(ID, vec!["secrets".into()]);
    assert_eq!(told(&out), [SecretsAccess::Allowed]);
    let out = router.set_module_grants(ID, vec!["secrets".into()]);
    assert!(told(&out).is_empty(), "said once: {out:?}");
    let out = router.drop_module_grants(ID, None);
    assert_eq!(told(&out), [SecretsAccess::NotAllowed]);
}

/// What must hold: allowed while a running copy connected without it, the form is told that it
/// isn't served yet, until that connection ends. With no copy running, allowed is allowed.
#[test]
fn the_form_is_told_while_a_running_copy_goes_without() {
    let mut router = with_app();
    router.set_identity_lookup(Box::new(|_, _| None));
    router.secrets_status(ID, 1);
    let running = connect(&mut router);
    let out = router.set_module_grants(ID, vec!["secrets".into()]);
    assert_eq!(told(&out), [SecretsAccess::NotYet]);
    assert_eq!(told(&router.secrets_status(ID, 2)), [SecretsAccess::NotYet]);
    refused(get(&mut router, running));
    // The old connection ends and a new one begins, as when Hideout is opened again.
    let out = router.disconnect(running);
    assert_eq!(told(&out), [SecretsAccess::Allowed]);
    let next = connect(&mut router);
    assert_eq!(get(&mut router, next)["result"], json!({"value": null}));
    assert_eq!(
        told(&router.secrets_status(ID, 3)),
        [SecretsAccess::Allowed]
    );
    // Turned off and allowed again with no copy running: nothing to wait for.
    router.disconnect(next);
    router.drop_module_grants(ID, None);
    let out = router.set_module_grants(ID, vec!["secrets".into()]);
    assert_eq!(told(&out), [SecretsAccess::Allowed]);
}

/// A connection over the app's own pipe, with its launch token.
fn connect_pipe(router: &mut Router) -> ConnId {
    router.set_token(ID, "test-token");
    let conn = router.connect(Origin::Pipe);
    let hello = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "id":ID,"version":"1.0.0","instance":"i","token":"test-token","hub":"1.3",
        "api":{"foxglove":"1.13"}}});
    let out = router.receive(conn, &hello.to_string(), Instant::now());
    assert!(
        out.iter()
            .any(|o| matches!(o, Out::Send(_, v) if v.get("result").is_some())),
        "{out:?}"
    );
    for line in [
        json!({"jsonrpc":"2.0","id":2,"method":"module.register","params":
            {"methods":[],"facts":[],"channels":[],"apis":{}}}),
        json!({"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}),
    ] {
        router.receive(conn, &line.to_string(), Instant::now());
    }
    conn
}

/// With the program check installed, an Allow reaches a running pipe app at once only when it
/// runs the very program the Allow is for. A turn-off reaches it either way.
#[test]
fn an_allow_reaches_a_running_pipe_app_only_as_the_program_it_is_for() {
    const EXE: &str = r"C:\test\example.exe";
    for (allowed_for, served) in [("a", true), ("b", false)] {
        let mut router = with_app();
        router.set_launch_check(Box::new(|_, _| Ok(())));
        router.set_identity_lookup(Box::new(|_, _| Some((EXE.to_string(), "a".repeat(64)))));
        router.set_secret(ID, "pw", Some("mine".into()), 1);
        router.secrets_status(ID, 2);
        let running = connect_pipe(&mut router);
        refused(get(&mut router, running));
        router.bind_module_grants(ID, EXE, &allowed_for.repeat(64));
        let out = router.set_module_grants_for(ID, vec!["secrets".into()], "");
        if served {
            assert_eq!(told(&out), [SecretsAccess::Allowed]);
            assert_eq!(
                get(&mut router, running)["result"],
                json!({"value": "mine"})
            );
        } else {
            assert_eq!(told(&out), [SecretsAccess::NotYet]);
            refused(get(&mut router, running));
        }
        router.drop_module_grants(ID, None);
        all_refused(&mut router, running);
    }
}

/// What must hold (#1558): with the program check installed, an Allow reaches a running bridged
/// app at once only when the process the hub started for that connection runs the very program
/// the Allow is for. A turn-off reaches it either way.
#[test]
fn an_allow_reaches_a_running_bridged_app_only_as_the_program_it_is_for() {
    const EXE: &str = r"C:\test\example.exe";
    const STARTED: u32 = 41;
    for (case, bound, sha, pid, served) in [
        ("the program allowed", EXE, "a", STARTED, true),
        ("other contents", EXE, "b", STARTED, false),
        ("another path", r"C:\test\other.exe", "a", STARTED, false),
        ("a process the hub can't tell", EXE, "a", 42, false),
    ] {
        let mut router = with_app();
        router.set_identity_lookup(Box::new(|id, pid| {
            (id == ID && pid == Some(STARTED)).then(|| (EXE.to_string(), "a".repeat(64)))
        }));
        router.set_secret(ID, "pw", Some("mine".into()), 1);
        router.secrets_status(ID, 2);
        let running = connect(&mut router);
        // The hub records the process after attaching its connection.
        router.set_peer_pid(running, pid);
        refused(get(&mut router, running));
        router.bind_module_grants(ID, bound, &sha.repeat(64));
        let out = router.set_module_grants_for(ID, vec!["secrets".into()], "");
        if served {
            assert_eq!(told(&out), [SecretsAccess::Allowed], "{case}");
            assert_eq!(
                get(&mut router, running)["result"],
                json!({"value": "mine"}),
                "{case}"
            );
        } else {
            assert_eq!(told(&out), [SecretsAccess::NotYet], "{case}");
            refused(get(&mut router, running));
        }
        router.drop_module_grants(ID, None);
        all_refused(&mut router, running);
    }
}

/// What must hold: a running copy of a withdrawn version is not looked at again, so an Allow
/// gives it nothing.
#[test]
fn an_allow_never_looks_at_a_withdrawn_running_app() {
    const EXE: &str = r"C:\test\example.exe";
    for withdrawn in [false, true] {
        let mut router = with_app();
        let looked = Arc::new(AtomicUsize::new(0));
        let count = looked.clone();
        router.set_identity_lookup(Box::new(move |_, _| {
            count.fetch_add(1, Ordering::SeqCst);
            Some((EXE.to_string(), "a".repeat(64)))
        }));
        router.secrets_status(ID, 1);
        connect(&mut router);
        if withdrawn {
            router.revoke(ID, "1.0.0", "withdrawn");
        }
        router.bind_module_grants(ID, EXE, &"a".repeat(64));
        let out = router.set_module_grants_for(ID, vec!["secrets".into()], "");
        assert_eq!(looked.load(Ordering::SeqCst) == 0, withdrawn);
        assert_eq!(
            told(&out) == [SecretsAccess::Allowed],
            !withdrawn,
            "{out:?}"
        );
    }
}

/// A hub that starts from the install record holds to it.
#[test]
fn a_router_loaded_from_the_install_record_holds_to_it() {
    let tmp =
        crate::scratch::temp_dir().join(format!("hideout-router-secrets-{}", std::process::id()));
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
