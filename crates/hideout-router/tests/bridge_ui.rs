//! H → M over the legacy stdio bridge (§8.2 v1.4, #991): the manifest's panels and actions are
//! checked live, and `ui.event`, `action.invoke` and `ui.visibility` reach a bridged plugin
//! unchanged, with the answers back to the hub as [`Out::HubResult`]. Facts the hub's panel host
//! watches come out as [`Out::Fact`].

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use hideout_contract::capability::{Holder, SecretsAccess, Source};
use hideout_contract::module::{Context, Module};
use hideout_router::server::Hub;
use hideout_router::{ConnId, ModuleEntry, Origin, Out, Router, Settings};
use serde_json::{json, Value};

const ID: &str = "example.bridged";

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

[[ui.panels]]
id = "tile"
slot = "tile"
title = "Example"
icon = "mic"

[[actions]]
id = "toggle"
name = "Toggle"
"#;

fn entry() -> ModuleEntry {
    ModuleEntry {
        id: ID.into(),
        name: ID.into(),
        holder: Holder::ThirdParty(Source::Catalog),
        granted: vec![],
        catalog_provide: Some(vec![]),
        channel_risk: BTreeMap::new(),
        activate_on_call: false,
        panels: None,
        settings_dir: String::new(),
        data_dir: String::new(),
        registered_version: None,
    }
}

fn tile(action: &str) -> Value {
    json!({"instance": "pid-7", "panels": [{"id": "tile", "slot": "tile", "title": "Example",
        "icon": "mic", "tree": {"type": "column", "id": "tile", "children": [
            {"type": "value", "id": "glance", "props": {"value": "On"}},
            {"type": "button", "id": "go", "props": {"label": "Toggle", "action": action}}]}}]})
}

fn initialize() -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "api":"1.3","client":{"name":"example","version":"1.0.0"}}})
}

fn recv(rx: &mpsc::Receiver<Out>, want: impl Fn(&Out) -> bool) -> Out {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let o = rx.recv_timeout(left).expect("no router event in 5 s");
        if want(&o) {
            return o;
        }
    }
}

#[test]
fn ui_event_action_invoke_and_visibility_reach_a_bridged_plugin() {
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.add_module(entry());
    let manifest = Module::parse(MANIFEST, &Context::default()).expect("manifest parses");
    router.apply_manifest(&manifest);
    assert!(router.watch_facts(vec!["module.".into()]).is_empty());
    let (events, rx) = mpsc::channel();
    let hub = Hub::new(router, events);
    let (from_hub, to_party) = std::io::pipe().unwrap();
    let (from_party, mut to_hub) = std::io::pipe().unwrap();
    hub.attach(Origin::Bridged(ID.into()), from_party, to_party);
    let mut from_hub = BufReader::new(from_hub);
    let mut read = || {
        let mut line = String::new();
        from_hub.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    };
    let mut send = |v: Value| writeln!(to_hub, "{v}").unwrap();

    send(initialize());
    assert!(read().get("result").is_some());
    // The plugin speaks the v1 wire and never sends module.ready: the bridge says it for it,
    // so the supervisor's 30 s ready timer doesn't end it (§7.5, §8.2, #1001).
    assert_eq!(
        recv(&rx, |o| matches!(o, Out::Ready(_))),
        Out::Ready(ID.into())
    );
    // The manifest's declared actions apply live: an undeclared action is refused.
    send(json!({"jsonrpc":"2.0","id":2,"method":"ui.register","params": tile("nope")}));
    assert_eq!(
        read()["result"]["rejected"],
        json!([{"panel": "tile", "error": "ui.action"}])
    );
    send(json!({"jsonrpc":"2.0","id":3,"method":"ui.register","params": tile("toggle")}));
    assert_eq!(read()["result"]["rejected"], json!([]));
    let registered = recv(
        &rx,
        |o| matches!(o, Out::Panels { panels, .. } if panels.as_array().is_some_and(|a| !a.is_empty())),
    );
    let Out::Panels {
        module, instance, ..
    } = registered
    else {
        unreachable!()
    };
    assert_eq!((module.as_str(), instance.as_str()), (ID, "pid-7"));

    // ui.visibility: a notification, passed unchanged; no module.ready needed (§8.2).
    hub.act(|r| {
        r.notify_module(
            ID,
            "ui.visibility",
            json!({"panel": "tile", "state": "visible"}),
        )
    });
    let v = read();
    assert_eq!(v["method"], "ui.visibility");
    assert_eq!(v["params"], json!({"panel": "tile", "state": "visible"}));
    assert!(v.get("id").is_none(), "a notification has no id: {v}");

    // action.invoke from the tile's button: a call; the plugin's answer comes back by tag.
    let now = Instant::now();
    hub.act(|r| {
        r.call_module(
            ID,
            "action.invoke",
            json!({"action": "toggle", "source": "panel"}),
            41,
            now,
        )
    });
    let call = read();
    assert_eq!(call["method"], "action.invoke");
    assert_eq!(
        call["params"],
        json!({"action": "toggle", "source": "panel"})
    );
    send(json!({"jsonrpc":"2.0","id": call["id"],"result":{}}));
    let r = recv(&rx, |o| matches!(o, Out::HubResult { tag: 41, .. }));
    assert_eq!(
        r,
        Out::HubResult {
            tag: 41,
            result: Ok(json!({}))
        }
    );

    // ui.event refused: the error, with data.reason, comes back to the hub.
    hub.act(|r| {
        r.call_module(
            ID,
            "ui.event",
            json!({"panel": "tile", "node": "retry", "kind": "click", "value": null}),
            42,
            now,
        )
    });
    let call = read();
    assert_eq!(call["method"], "ui.event");
    assert_eq!(call["params"]["node"], "retry");
    send(json!({"jsonrpc":"2.0","id": call["id"],
        "error":{"code": 5, "message": "refused", "data": {"reason": "Windows said no"}}}));
    let Out::HubResult { result: Err(e), .. } =
        recv(&rx, |o| matches!(o, Out::HubResult { tag: 42, .. }))
    else {
        panic!("ui.event should be refused")
    };
    assert_eq!(e["data"]["reason"], "Windows said no");

    // A watched fact: the module state the supervisor publishes reaches the panel host.
    hub.act(|r| r.publish(&format!("module.{ID}.state"), json!("restarting")));
    let f = recv(
        &rx,
        |o| matches!(o, Out::Fact { value, .. } if *value == json!("restarting")),
    );
    assert_eq!(
        f,
        Out::Fact {
            key: format!("module.{ID}.state"),
            value: json!("restarting")
        }
    );

    // ui.badge: a module notification for the panel host (v1.3), passed unchanged (#991).
    send(json!({"jsonrpc":"2.0","method":"ui.badge",
        "params":{"panel": "tile", "badge": "count", "count": 3}}));
    let b = recv(&rx, |o| matches!(o, Out::Badge { .. }));
    assert_eq!(
        b,
        Out::Badge {
            module: ID.into(),
            params: json!({"panel": "tile", "badge": "count", "count": 3})
        }
    );

    // ui.child.open (v1.33): a call; the page's tree comes back by tag.
    let now = Instant::now();
    hub.act(|r| r.call_module(ID, "ui.child.open", json!({"panel": "tile.a"}), 43, now));
    let call = read();
    assert_eq!(call["method"], "ui.child.open");
    assert_eq!(call["params"], json!({"panel": "tile.a"}));
    let page = json!({"title": "A", "tree": {"type": "column", "id": "root"}});
    send(json!({"jsonrpc":"2.0","id": call["id"],"result": page}));
    let r = recv(&rx, |o| matches!(o, Out::HubResult { tag: 43, .. }));
    assert_eq!(
        r,
        Out::HubResult {
            tag: 43,
            result: Ok(page)
        }
    );

    // A page that never comes: the hub's call ends with a timeout the page can show.
    hub.act(|r| r.call_module(ID, "ui.child.open", json!({"panel": "tile.b"}), 44, now));
    assert_eq!(read()["method"], "ui.child.open");
    hub.act(|r| r.tick(now + Duration::from_secs(3600)));
    let r = recv(&rx, |o| matches!(o, Out::HubResult { tag: 44, .. }));
    assert!(matches!(&r, Out::HubResult { result: Err(_), .. }), "{r:?}");

    // ui.children and ui.child.set (v1.33): for the panel host, passed unchanged.
    let list = json!({"panel": "tile", "groups": []});
    send(json!({"jsonrpc":"2.0","method":"ui.children","params": list}));
    let c = recv(&rx, |o| matches!(o, Out::Children { .. }));
    assert_eq!(
        c,
        Out::Children {
            module: ID.into(),
            params: list
        }
    );
    let set = json!({"panel": "tile.a", "tree": {"type": "column", "id": "root"}});
    send(json!({"jsonrpc":"2.0","method":"ui.child.set","params": set}));
    let c = recv(&rx, |o| matches!(o, Out::ChildSet { .. }));
    assert_eq!(
        c,
        Out::ChildSet {
            module: ID.into(),
            params: set
        }
    );
}

#[test]
fn a_manifest_without_panels_declares_none() {
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.add_module(entry());
    let mut m = Module::parse(MANIFEST, &Context::default()).unwrap();
    m.panels.clear();
    router.apply_manifest(&m);
    let conn = router.connect(Origin::Bridged(ID.into()));
    let now = Instant::now();
    router.receive(conn, &initialize().to_string(), now);
    let line = json!({"jsonrpc":"2.0","id":2,"method":"ui.register","params": tile("toggle")});
    let out = router.receive(conn, &line.to_string(), now);
    let reply = out.iter().find_map(|o| match o {
        Out::Send(_, v) if v["id"] == 2 => Some(v.clone()),
        _ => None,
    });
    assert_eq!(
        reply.unwrap()["result"]["rejected"],
        json!([{"panel": "tile", "error": "ui.undeclared"}])
    );
}

/// A v1 plugin's settings live in the hub (§4.10): its `settings.get` is answered from the
/// manifest defaults and the saved file, and a change from the hub's form is checked, saved and
/// sent as `settings.changed`.
#[test]
fn the_hub_keeps_a_v1_plugins_settings() {
    let dir =
        crate::scratch::temp_dir().join(format!("hideout-bridge-settings-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.add_module(ModuleEntry {
        settings_dir: dir.display().to_string(),
        ..entry()
    });
    let text = format!(
        "{MANIFEST}\n[[settings]]\nname = \"device\"\nlabel = \"Device\"\nkind = \"text\"\ndefault = \"\"\n"
    );
    router.apply_manifest(&Module::parse(&text, &Context::default()).unwrap());
    let conn = router.connect(Origin::Bridged(ID.into()));
    let now = Instant::now();
    router.receive(conn, &initialize().to_string(), now);
    let ask = |r: &mut Router, n: i64| {
        let line = json!({"jsonrpc":"2.0","id": n,"method":"settings.get","params":{}});
        let out = r.receive(conn, &line.to_string(), now);
        out.iter()
            .find_map(|o| match o {
                Out::Send(_, v) if v["id"] == n => Some(v["result"].clone()),
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(ask(&mut router, 2), json!({"values": {"device": ""}}));
    let out = router.set_setting(ID, "device", json!("K70"), 9, now);
    let changed = out.iter().find_map(|o| match o {
        Out::Send(_, v) if v["method"] == "settings.changed" => Some(v["params"].clone()),
        _ => None,
    });
    assert_eq!(changed, Some(json!({"values": {"device": "K70"}})));
    assert!(out.contains(&Out::HubResult {
        tag: 9,
        result: Ok(json!({}))
    }));
    assert_eq!(ask(&mut router, 3), json!({"values": {"device": "K70"}}));
    // A value of the wrong kind is refused with a reason, and nothing changes.
    let out = router.set_setting(ID, "device", json!(5), 10, now);
    assert!(
        matches!(&out[..], [Out::HubResult { tag: 10, result: Err(e) }] if e["data"]["reason"].is_string())
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// [`entry`], allowed to keep its own secrets (`secrets_permission.rs` has the refusals).
fn keeper() -> ModuleEntry {
    ModuleEntry {
        granted: vec!["secrets".into()],
        ..entry()
    }
}

/// `[[secrets]]` live in the hub (Credential Manager; memory here): the form saves one and
/// learns only that it is saved; the module reads its own declared secret, nothing else.
#[test]
fn secrets_are_kept_by_the_hub_and_read_by_their_module_only() {
    use hideout_router::secrets::MemorySecrets;
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.set_secret_store(Box::new(MemorySecrets::default()));
    router.add_module(keeper());
    let text = format!(
        "{}\n[[secrets]]\nname = \"pw\"\nlabel = \"Password\"\n",
        MANIFEST.replace(
            "description =",
            "permissions = [\"secrets\"]\ndescription ="
        )
    );
    router.apply_manifest(&Module::parse(&text, &Context::default()).unwrap());
    let conn = router.connect(Origin::Bridged(ID.into()));
    let now = Instant::now();
    router.receive(conn, &initialize().to_string(), now);
    let get = |r: &mut Router, n: i64, name: &str| {
        let line = json!({"jsonrpc":"2.0","id": n,"method":"secrets.get","params":{"name": name}});
        r.receive(conn, &line.to_string(), now)
            .into_iter()
            .find_map(|o| match o {
                Out::Send(_, v) if v["id"] == n => Some(v),
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(get(&mut router, 2, "pw")["result"], json!({"value": null}));
    assert_eq!(
        router.secrets_status(ID, 1),
        [
            Out::SecretsAccess {
                module: ID.into(),
                access: SecretsAccess::Allowed
            },
            Out::HubResult {
                tag: 1,
                result: Ok(json!({"saved": []}))
            }
        ]
    );
    let out = router.set_secret(ID, "pw", Some("hunter2".into()), 2);
    assert_eq!(
        out,
        [Out::HubResult {
            tag: 2,
            result: Ok(json!({}))
        }]
    );
    assert_eq!(router.secrets_saved(ID), ["pw"]);
    assert_eq!(
        get(&mut router, 3, "pw")["result"],
        json!({"value": "hunter2"})
    );
    // Not declared: refused both ways.
    assert!(get(&mut router, 4, "other").get("error").is_some());
    assert!(matches!(
        &router.set_secret(ID, "other", Some("x".into()), 5)[..],
        [Out::HubResult { result: Err(_), .. }]
    ));
}

/// What must hold: a module reads only what is filed under the addition it has now, and when
/// the hub can't tell which that is, nothing is read or changed and the answer says what to do.
#[test]
fn a_modules_secrets_are_those_of_the_addition_it_has_now() {
    use hideout_registry::NoAddition;
    use hideout_router::secrets::MemorySecrets;
    let addition = std::sync::Arc::new(std::sync::Mutex::new(Ok(Some("a1".to_string()))));
    let now_added = addition.clone();
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.keep_secrets(
        Box::new(MemorySecrets::default()),
        std::path::Path::new(r"C:\test\hub folder"),
        "",
        Box::new(move |_| now_added.lock().unwrap().clone()),
    );
    router.add_module(keeper());
    let text = format!(
        "{}\n[[secrets]]\nname = \"pw\"\nlabel = \"Password\"\n",
        MANIFEST.replace(
            "description =",
            "permissions = [\"secrets\"]\ndescription ="
        )
    );
    router.apply_manifest(&Module::parse(&text, &Context::default()).unwrap());
    let conn = router.connect(Origin::Bridged(ID.into()));
    let now = Instant::now();
    router.receive(conn, &initialize().to_string(), now);
    let ask = |r: &mut Router, n: i64, method: &str, params: serde_json::Value| {
        let line = json!({"jsonrpc":"2.0","id": n,"method": method,"params": params});
        r.receive(conn, &line.to_string(), now)
            .into_iter()
            .find_map(|o| match o {
                Out::Send(_, v) if v["id"] == n => Some(v),
                _ => None,
            })
            .unwrap()
    };
    let pw = json!({"name": "pw"});
    router.set_secret(ID, "pw", Some("first".into()), 1);
    assert_eq!(
        ask(&mut router, 2, "secrets.get", pw.clone())["result"],
        json!({"value": "first"})
    );
    // Removed and added again, the old value still in the store: the app that was connected
    // is refused, and one that connects now reads none of it.
    *addition.lock().unwrap() = Ok(Some("a2".into()));
    let refused = ask(&mut router, 3, "secrets.get", pw.clone());
    assert!(refused.get("error").is_some(), "{refused}");
    let next = router.connect(Origin::Bridged(ID.into()));
    router.receive(next, &initialize().to_string(), now);
    assert_eq!(
        asked(&mut router, next, 3, "secrets.get", pw.clone())["result"],
        json!({"value": null})
    );
    assert!(router.secrets_saved(ID).is_empty());
    // Not in the list: refused, saying to add it again.
    *addition.lock().unwrap() = Err(NoAddition::NotListed);
    let refused = ask(&mut router, 8, "secrets.get", pw.clone());
    let reason = refused["error"]["data"]["reason"].as_str().unwrap();
    assert!(reason.contains("Add the app again"), "{refused}");
    // Which one is unknown: refused both ways, with a next step, its cost and the folder.
    *addition.lock().unwrap() = Err(NoAddition::ListNotRead("unreadable".into()));
    let refused = ask(&mut router, 4, "secrets.get", pw.clone());
    let reason = refused["error"]["data"]["reason"].as_str().unwrap();
    for said in [
        "no saved secret was read or changed",
        "install the latest Hideout",
        "you'll have to add every app again",
        "enter its secrets again",
        "forget which versions it has already seen",
        "choose Quit Hideout in the tray menu",
        r"Then move inventory.json out of C:\test\hub folder. Then open Hideout",
    ] {
        assert!(reason.contains(said), "{refused}");
    }
    // The form is told why up front, in the same words; nothing reads as "none saved".
    assert!(matches!(
        &router.secrets_status(ID, 9)[..],
        [Out::HubResult { tag: 9, result: Err(e) }] if e["data"]["reason"] == reason
    ));
    assert!(router.secrets_before(ID, &[]).is_none());
    *addition.lock().unwrap() = Err(NoAddition::NotListed);
    assert!(matches!(
        &router.secrets_status(ID, 10)[..],
        [Out::HubResult { result: Err(e), .. }]
            if e["data"]["reason"].as_str().unwrap().contains("Add the app again")
    ));
    // A value saved under an earlier addition is named for the form; one saved under the
    // current addition is not.
    *addition.lock().unwrap() = Ok(Some("a2".into()));
    assert_eq!(router.secrets_before(ID, &[]).unwrap()(), ["pw"]);
    assert!(router.secrets_before(ID, &["pw".to_string()]).is_none());
    assert_eq!(router.secret_listing(ID)().unwrap().len(), 1);
    *addition.lock().unwrap() = Ok(Some("a1".into()));
    assert!(router.secrets_before(ID, &[]).unwrap()().is_empty());
    *addition.lock().unwrap() = Err(NoAddition::ListNotRead("unreadable".into()));
    let set = json!({"name": "pw", "value": "x"});
    assert!(ask(&mut router, 5, "secrets.set", set)
        .get("error")
        .is_some());
    assert!(router.secrets_saved(ID).is_empty());
    assert!(matches!(
        &router.set_secret(ID, "pw", Some("x".into()), 6)[..],
        [Out::HubResult { result: Err(_), .. }]
    ));
    // Nothing was changed by the refused writes.
    *addition.lock().unwrap() = Ok(Some("a1".into()));
    assert_eq!(
        ask(&mut router, 7, "secrets.get", pw)["result"],
        json!({"value": "first"})
    );
}

/// The answer to one call of the connection `conn`.
fn asked(router: &mut Router, conn: ConnId, n: i64, method: &str, params: Value) -> Value {
    let line = json!({"jsonrpc":"2.0","id": n,"method": method,"params": params});
    router
        .receive(conn, &line.to_string(), Instant::now())
        .into_iter()
        .find_map(|o| match o {
            Out::Send(_, v) if v["id"] == n => Some(v),
            _ => None,
        })
        .unwrap()
}

/// What must hold: an app connected before another was added under its id neither reads nor
/// writes the other's secrets; and a connection made while the hub couldn't tell which
/// addition was listed is refused until the app connects again.
#[test]
fn an_app_connected_before_another_took_its_id_is_refused_its_secrets() {
    use hideout_registry::NoAddition;
    use hideout_router::secrets::MemorySecrets;
    let addition = std::sync::Arc::new(std::sync::Mutex::new(Ok(Some("a1".to_string()))));
    let now_added = addition.clone();
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.keep_secrets(
        Box::new(MemorySecrets::default()),
        std::path::Path::new(r"C:\test\hub folder"),
        "",
        Box::new(move |_| now_added.lock().unwrap().clone()),
    );
    router.add_module(keeper());
    let text = format!(
        "{}\n[[secrets]]\nname = \"pw\"\nlabel = \"Password\"\n",
        MANIFEST.replace(
            "description =",
            "permissions = [\"secrets\"]\ndescription ="
        )
    );
    router.apply_manifest(&Module::parse(&text, &Context::default()).unwrap());
    let connect = |r: &mut Router| {
        let conn = r.connect(Origin::Bridged(ID.into()));
        r.receive(conn, &initialize().to_string(), Instant::now());
        conn
    };
    let get =
        |r: &mut Router, conn: ConnId| asked(r, conn, 2, "secrets.get", json!({"name": "pw"}));
    let set = |r: &mut Router, conn: ConnId, value: Value| {
        let params = json!({"name": "pw", "value": value});
        asked(r, conn, 3, "secrets.set", params)
    };
    let refused = |answer: Value| {
        let reason = answer["error"]["data"]["reason"].as_str().unwrap_or("");
        assert!(
            reason.contains("no saved secret was read or changed")
                && reason.contains("Choose Quit Hideout in the tray menu"),
            "{answer}"
        );
        // It names no Turn off: there may be none for this app (#1561).
        let lower = reason.to_lowercase();
        assert!(
            !lower.contains("turn off") && !lower.contains("off and on"),
            "{answer}"
        );
    };

    let earlier = connect(&mut router);
    assert_eq!(set(&mut router, earlier, json!("old"))["result"], json!({}));
    // Another app under the id; the user types its value into the form.
    *addition.lock().unwrap() = Ok(Some("a2".into()));
    router.set_secret(ID, "pw", Some("new".into()), 1);
    refused(get(&mut router, earlier));
    refused(set(&mut router, earlier, json!("theirs")));
    refused(set(&mut router, earlier, Value::Null));
    // None of that changed the new app's value, which it reads once it connects.
    let present = connect(&mut router);
    assert_eq!(get(&mut router, present)["result"], json!({"value": "new"}));
    refused(get(&mut router, earlier));

    // Connected while the list couldn't say: refused also once it can, until it reconnects.
    for why in [
        NoAddition::NotListed,
        NoAddition::ListNotRead("unreadable".into()),
    ] {
        *addition.lock().unwrap() = Err(why);
        let unknown = connect(&mut router);
        *addition.lock().unwrap() = Ok(Some("a2".into()));
        refused(get(&mut router, unknown));
        refused(set(&mut router, unknown, json!("x")));
    }
    assert_eq!(get(&mut router, present)["result"], json!({"value": "new"}));
}

/// #1013: a real SDK plugin over the bridge, whose loop is busy ticking a timer (as the focus
/// timer's is), answers the hub's `action.invoke` at once, and the action reaches its loop.
/// Before, the SDK knew only Foxglove's `action.invoked` notification, so the call was never
/// answered and the hub's panel said "action pause: timeout".
#[test]
fn a_bridged_sdk_plugin_answers_action_invoke_while_its_loop_runs() {
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.add_module(entry());
    let manifest = Module::parse(MANIFEST, &Context::default()).expect("manifest parses");
    router.apply_manifest(&manifest);
    let (events, rx) = mpsc::channel();
    let hub = Hub::new(router, events);
    let (from_hub, to_party) = std::io::pipe().unwrap();
    let (from_party, to_hub) = std::io::pipe().unwrap();
    hub.attach(Origin::Bridged(ID.into()), from_party, to_party);
    let plugin = foxglove_plugin::Plugin::connect_over(from_hub, to_hub, "example", "1.0.0")
        .expect("the bridge answers initialize");
    assert_eq!(
        recv(&rx, |o| matches!(o, Out::Ready(_))),
        Out::Ready(ID.into())
    );
    // The plugin's loop: a tick every 200 ms, or an action; it reports what it got.
    let actions = plugin.actions().expect("actions taken once");
    let (got_tx, got) = mpsc::channel();
    let looping = plugin.clone();
    std::thread::spawn(move || loop {
        if looping.is_closed() {
            return;
        }
        match actions.recv_timeout(Duration::from_millis(200)) {
            Ok(a) => {
                if got_tx.send(a).is_err() {
                    return;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    });
    let asked = Instant::now();
    hub.act(|r| {
        r.call_module(
            ID,
            "action.invoke",
            json!({"action": "toggle", "source": "panel"}),
            51,
            asked,
        )
    });
    let r = recv(&rx, |o| matches!(o, Out::HubResult { tag: 51, .. }));
    assert_eq!(
        r,
        Out::HubResult {
            tag: 51,
            result: Ok(json!({}))
        }
    );
    assert!(
        asked.elapsed() < Duration::from_secs(2),
        "answered within the panel's timeout, not after it: {:?}",
        asked.elapsed()
    );
    assert_eq!(
        got.recv_timeout(Duration::from_secs(2)).as_deref(),
        Ok("toggle")
    );
}
