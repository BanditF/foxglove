//! Programs outside Hideout on the router pipe (S1, contract section 6.4): the hub grants the
//! free set, and the rest is refused with words that say what to do next. Mock-only: no pipe,
//! no window. The approver here is the free-set rule (`tool_class`) the hub installs; a router
//! test cannot reach the hub's own closure.

use std::collections::BTreeMap;
use std::time::Instant;

use hideout_contract::capability::{tool_class, Holder, ToolClass};
use hideout_router::{ConnId, ModuleEntry, Origin, Out, Router, Settings};
use serde_json::{json, Value};

const M: &str = "foxglove";
const KEYS: &str = "keyboard.keys";

fn entry(id: &str, risk: &[(&str, &str)]) -> ModuleEntry {
    ModuleEntry {
        id: id.into(),
        name: id.into(),
        holder: Holder::FirstParty,
        granted: vec![],
        catalog_provide: Some(vec![]),
        channel_risk: risk
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<BTreeMap<_, _>>(),
        activate_on_call: false,
        panels: None,
        settings_dir: String::new(),
        data_dir: String::new(),
        registered_version: None,
    }
}

/// The hub's rule for a tool: the free set only.
fn free_only() -> Router {
    let mut r = Router::new(
        Settings::default(),
        Box::new(|_, a| {
            a.iter()
                .filter(|c| tool_class(c, None) == ToolClass::Free)
                .cloned()
                .collect()
        }),
    );
    r.add_module(entry(M, &[]));
    r.add_module(entry(KEYS, &[("events", "keys"), ("status", "normal")]));
    r
}

fn sends(out: &[Out], to: ConnId) -> Vec<Value> {
    out.iter()
        .filter_map(|o| match o {
            Out::Send(c, v) if *c == to => Some(v.clone()),
            _ => None,
        })
        .collect()
}

fn call(r: &mut Router, c: ConnId, id: i64, method: &str, params: Value) -> Vec<Out> {
    let msg = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    r.receive(c, &msg.to_string(), Instant::now())
}

/// The foxglove-cli's list, as its source asks it (a v1 client: `api` is a string).
const CLI_LIST: [&str; 6] = [
    "devices.read",
    "facts.read:*",
    "profiles.write",
    "lighting.write",
    "art.write",
    "app.windows",
];

fn connect(r: &mut Router, name: &str, v1: bool, perms: &[&str]) -> (ConnId, Value) {
    let c = r.connect(Origin::Pipe);
    r.set_peer_pid(c, 4242);
    r.set_peer_identity(c, Some(tool(r"C:\Tools\t.exe", "aa")));
    let api = if v1 { json!("1.1") } else { json!({}) };
    let params = if v1 {
        json!({"client":{"name":name,"version":"1"},"api":api,"permissions":perms})
    } else {
        json!({"client":{"name":name,"version":"1"},"hub":"1.4","api":api,"permissions":perms})
    };
    let out = call(r, c, 0, "initialize", params);
    let reply = sends(&out, c).remove(0);
    assert!(reply.get("result").is_some(), "{reply}");
    (c, reply["result"].clone())
}

fn reason(out: &[Out], c: ConnId) -> (i64, String) {
    let e = sends(out, c).remove(0)["error"].clone();
    (
        e["code"].as_i64().expect("an error"),
        e["data"]["reason"].as_str().unwrap_or_default().to_string(),
    )
}

#[test]
fn the_cli_list_is_granted_devices_read_only() {
    let mut r = free_only();
    let (_, result) = connect(&mut r, "foxglove-cli", true, &CLI_LIST);
    assert_eq!(result["granted"], json!(["devices.read"]));
}

#[test]
fn lighting_set_is_denied_with_the_ask_words() {
    let mut r = free_only();
    let (c, _) = connect(&mut r, "foxglove-cli", true, &CLI_LIST);
    let out = call(
        &mut r,
        c,
        1,
        "lighting.set",
        json!({"device": "d", "on": true}),
    );
    let (code, why) = reason(&out, c);
    assert_eq!(code, 5);
    assert!(
        why.starts_with("Hideout hasn't let \u{201c}foxglove-cli\u{201d} change your keyboards"),
        "{why}"
    );
    assert!(
        why.ends_with(
            " yet. Open Hideout, go to Apps and press Review\u{2026} on its line. If there is no line, close this program and start it again, then try again."
        ),
        "{why}"
    );
    assert!(
        !why.contains("module") && !why.contains("permissions for"),
        "{why}"
    );
}

#[test]
fn a_long_name_is_cut_and_cleaned_in_the_words() {
    let mut r = free_only();
    let name = format!("a\u{7}{}", "x".repeat(80));
    let (c, _) = connect(&mut r, &name, false, &[]);
    let out = call(
        &mut r,
        c,
        1,
        "lighting.set",
        json!({"device": "d", "on": true}),
    );
    let (_, why) = reason(&out, c);
    let inner = why
        .split_once('\u{201c}')
        .and_then(|(_, r)| r.split_once('\u{201d}'))
        .map(|(n, _)| n.to_string())
        .expect("a quoted name");
    assert_eq!(inner.chars().count(), 40, "{inner}");
    assert!(
        inner.ends_with('\u{2026}') && !inner.contains('\u{7}'),
        "{inner}"
    );
}

#[test]
fn a_never_call_gets_the_never_words() {
    let mut r = free_only();
    let (c, _) = connect(&mut r, "some-tool", false, &["key.events"]);
    // Nothing routes key events as a method; a never-class call still says only an app may.
    let out = call(&mut r, c, 1, "modules.list", json!({}));
    let (code, why) = reason(&out, c);
    assert_eq!(code, 5);
    assert_eq!(
        why,
        "Hideout never lets a program outside Hideout manage your apps. Only an app you allowed in Hideout can."
    );
}

#[test]
fn the_hosted_check_still_passes() {
    let mut r = free_only();
    let (c, result) = connect(
        &mut r,
        "foxglove-app",
        false,
        &["facts.read:module.foxglove.state"],
    );
    assert_eq!(
        result["granted"],
        json!(["facts.read:module.foxglove.state"])
    );
    let out = call(
        &mut r,
        c,
        1,
        "facts.get",
        json!({"key": "module.foxglove.state"}),
    );
    assert!(sends(&out, c)[0].get("result").is_some(), "{out:?}");
    let out = call(&mut r, c, 2, "hub.show", json!({"id": M}));
    assert_eq!(sends(&out, c)[0]["result"], json!({}), "{out:?}");
}

#[test]
fn the_mcp_prefix_never_widens() {
    let mut r = free_only();
    let (_, plain) = connect(&mut r, "foxglove-cli", true, &CLI_LIST);
    let (_, mcp) = connect(&mut r, "mcp:foxglove-cli", true, &CLI_LIST);
    assert_eq!(plain["granted"], mcp["granted"]);
    // Asking for more than the free set with the prefix, even through an approver that says
    // yes to everything, leaves the Mcp holder's own never-list in force.
    let mut all = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    all.add_module(entry(KEYS, &[("events", "keys")]));
    let (_, mcp) = connect(
        &mut all,
        "mcp:agent",
        false,
        &["wallpaper.control", "key.events", "devices.read"],
    );
    assert_eq!(mcp["granted"], json!(["devices.read"]));
}

#[test]
fn a_keys_or_unknown_channel_is_never_a_tools() {
    // Even a router whose approver says yes to everything: the hub never offers it.
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(entry(KEYS, &[("events", "keys"), ("status", "normal")]));
    let (c, result) = connect(
        &mut r,
        "some-tool",
        false,
        &[
            "channel.open:keyboard.keys/events",
            "channel.open:keyboard.keys/other",
            "channel.open:keyboard.keys/status",
        ],
    );
    assert_eq!(
        result["granted"],
        json!(["channel.open:keyboard.keys/status"])
    );
    for (i, ch) in ["events", "other"].iter().enumerate() {
        let out = call(
            &mut r,
            c,
            1 + i as i64,
            "channel.open",
            json!({"module": KEYS, "channel": ch}),
        );
        let (code, why) = reason(&out, c);
        assert_eq!(code, 5, "{ch}");
        assert!(
            why.starts_with("Hideout never lets a program outside Hideout"),
            "{why}"
        );
    }
}

#[test]
fn what_is_never_a_tools_is_dropped_whatever_approves() {
    // An approver that says yes to everything: the router's own rule still holds (#1466 L1).
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(entry(M, &[]));
    for name in ["some-tool", "mcp:some-agent"] {
        let (_, result) = connect(
            &mut r,
            name,
            false,
            &[
                "key.events",
                "hid.raw",
                "net",
                "files",
                "secrets",
                "ai.ask:*",
                "modules.manage",
                "devices.read",
                "lighting.write",
            ],
        );
        assert_eq!(
            result["granted"],
            json!(["devices.read", "lighting.write"]),
            "{name}"
        );
    }
    // And none of it was kept for the program: only what the user can allow.
    let kept = r.approved_tools();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].1, ["lighting.write"]);
}

// ---- S1 slice 2: what is remembered is the program, not the name ----

use hideout_router::ToolId;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

fn tool(path: &str, hash: &str) -> ToolId {
    ToolId {
        image_path: path.into(),
        image_sha256: hash.into(),
    }
}

/// A router whose approver grants the free set and counts how often it was asked.
fn counting() -> (Router, Arc<AtomicUsize>) {
    let asked = Arc::new(AtomicUsize::new(0));
    let n = asked.clone();
    let mut r = Router::new(
        Settings::default(),
        Box::new(move |_, a| {
            n.fetch_add(1, Ordering::SeqCst);
            a.iter()
                .filter(|c| tool_class(c, None) == ToolClass::Free)
                .cloned()
                .collect()
        }),
    );
    r.add_module(entry(M, &[]));
    (r, asked)
}

/// A connection whose program the transport named as `id`, then `initialize`.
fn connect_as(r: &mut Router, name: &str, id: Option<ToolId>) -> Value {
    let c = r.connect(Origin::Pipe);
    r.set_peer_pid(c, 4242);
    r.set_peer_identity(c, id);
    let params = json!({"client":{"name":name,"version":"1"},"hub":"1.4","api":{},
        "permissions":["devices.read"]});
    let out = call(r, c, 0, "initialize", params);
    sends(&out, c).remove(0)["result"].clone()
}

#[test]
fn same_program_is_remembered() {
    let (mut r, asked) = counting();
    let id = tool(r"C:\Tools\a.exe", "aa");
    connect_as(&mut r, "x", Some(id.clone()));
    let res = connect_as(&mut r, "x", Some(id));
    // A free-only answer is not kept (the hub grants it afresh each time); the grants are the same.
    assert_eq!(asked.load(Ordering::SeqCst), 2);
    assert_eq!(res["granted"], json!(["devices.read"]));
}

#[test]
fn same_name_other_image_inherits_nothing() {
    let (mut r, asked) = counting();
    connect_as(&mut r, "Friendly", Some(tool(r"C:\Tools\a.exe", "aa")));
    // Same name, another file; and the same path with other bytes.
    connect_as(&mut r, "Friendly", Some(tool(r"C:\Other\b.exe", "bb")));
    connect_as(&mut r, "Friendly", Some(tool(r"C:\Tools\a.exe", "cc")));
    assert_eq!(asked.load(Ordering::SeqCst), 3);
}

#[test]
fn unknown_identity_never_remembers() {
    let (mut r, asked) = counting();
    connect_as(&mut r, "x", None);
    connect_as(&mut r, "x", None);
    assert_eq!(asked.load(Ordering::SeqCst), 2);
    // Nor does an unknown connection inherit what a known program was given.
    connect_as(&mut r, "x", Some(tool(r"C:\Tools\a.exe", "aa")));
    connect_as(&mut r, "x", None);
    assert_eq!(asked.load(Ordering::SeqCst), 4);
}

#[test]
fn script_runner_not_remembered() {
    let (mut r, asked) = counting();
    let py = tool(r"C:\Python312\python.exe", "aa");
    connect_as(&mut r, "x", Some(py.clone()));
    connect_as(&mut r, "x", Some(py));
    assert_eq!(asked.load(Ordering::SeqCst), 2);
}

// ---- S1 slice 3: the queue, the words, Allow ----

/// A router whose approver grants the free set, with one program connected as `id` asking
/// `perms` (v2 wire).
fn connect_asking(
    r: &mut Router,
    name: &str,
    id: Option<ToolId>,
    perms: &[&str],
) -> (ConnId, Vec<Out>, Value) {
    let c = r.connect(Origin::Pipe);
    r.set_peer_pid(c, 4242);
    r.set_peer_identity(c, id);
    let params = json!({"client":{"name":name,"version":"1"},"hub":"1.4","api":{},
        "permissions":perms});
    let out = call(r, c, 0, "initialize", params);
    let result = sends(&out, c).remove(0)["result"].clone();
    (c, out, result)
}

#[test]
fn tool_refusal_r3_names_the_program_and_where_to_review() {
    let mut r = free_only();
    let id = tool(r"C:\Tools.exe", "aa");
    let (c, _, _) = connect_asking(&mut r, "My Tool", Some(id), &["lighting.write"]);
    let out = call(
        &mut r,
        c,
        1,
        "lighting.set",
        json!({"device": "d", "on": true}),
    );
    let (code, why) = reason(&out, c);
    assert_eq!(code, 5);
    assert!(
        why.starts_with("Hideout hasn't let \u{201c}My Tool\u{201d} change your keyboards"),
        "{why}"
    );
    assert!(
        why.ends_with(
            " yet. Open Hideout, go to Apps and press Review\u{2026} on its line. If there is no line, close this program and start it again, then try again."
        ),
        "{why}"
    );
}

#[test]
fn tool_refusal_r4_when_the_program_cannot_be_told() {
    let mut r = free_only();
    let r4 = "Hideout can't confirm this program, so it may only read, even if you allowed it before. There is nothing to allow.";
    // No identity at all.
    let (c, _, _) = connect_asking(&mut r, "x", None, &["lighting.write"]);
    let out = call(
        &mut r,
        c,
        1,
        "lighting.set",
        json!({"device": "d", "on": true}),
    );
    assert_eq!(reason(&out, c).1, r4);
    // A contained program has no identity the hub relies on, even when the file was read.
    let c = r.connect(Origin::Pipe);
    r.set_peer_pid(c, 4243);
    r.set_peer_identity(c, Some(tool(r"C:\Tools.exe", "aa")));
    r.set_peer_container(c, "S-1-15-2-1");
    let params = json!({"client":{"name":"x","version":"1"},"hub":"1.4","api":{},
        "permissions":["lighting.write"]});
    call(&mut r, c, 0, "initialize", params);
    let out = call(
        &mut r,
        c,
        1,
        "lighting.set",
        json!({"device": "d", "on": true}),
    );
    assert_eq!(reason(&out, c).1, r4);
    // Nothing was queued for either.
    assert!(r.tool_asks().is_empty());
}

#[test]
fn ask_class_items_are_queued_by_program_and_never_items_are_not() {
    let mut r = free_only();
    let id = tool(r"C:\Tools.exe", "aa");
    let (_, out, _) = connect_asking(
        &mut r,
        "Friendly",
        Some(id.clone()),
        &[
            "devices.read",
            "lighting.write",
            "behaviors.invoke",
            "key.events",
            "net",
            "files",
            "channel.open:keyboard.keys/events",
        ],
    );
    assert!(out.contains(&Out::ToolAsk));
    let asks = r.tool_asks();
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].id, id);
    assert_eq!(asks[0].name, "Friendly");
    let raws: Vec<&str> = asks[0].items.iter().map(|i| i.raw.as_str()).collect();
    assert_eq!(raws, ["lighting.write", "behaviors.invoke"]);
    let red: Vec<bool> = asks[0].items.iter().map(|i| i.red).collect();
    assert_eq!(red, [false, true]);
    assert!(!asks[0].runs_scripts);
}

#[test]
fn nothing_is_queued_for_free_only_asks_or_unknown_programs() {
    let mut r = free_only();
    connect_asking(
        &mut r,
        "a",
        Some(tool(r"C:\T.exe", "aa")),
        &["devices.read"],
    );
    connect_asking(&mut r, "b", None, &["lighting.write"]);
    assert!(r.tool_asks().is_empty());
}

#[test]
fn queue_holds_five_programs_newest_first_through_the_router() {
    let mut r = free_only();
    for n in 0..7 {
        connect_asking(
            &mut r,
            &format!("tool {n}"),
            Some(tool(&format!(r"C:\T\{n}.exe"), "h")),
            &["lighting.write"],
        );
    }
    let names: Vec<String> = r.tool_asks().into_iter().map(|a| a.name).collect();
    assert_eq!(names, ["tool 6", "tool 5", "tool 4", "tool 3", "tool 2"]);
}

#[test]
fn allow_sends_grants_added_and_is_remembered_for_the_file() {
    let mut r = free_only();
    let id = tool(r"C:\Tools.exe", "aa");
    let (c, _, res) = connect_asking(
        &mut r,
        "Friendly",
        Some(id.clone()),
        &["devices.read", "lighting.write", "behaviors.invoke"],
    );
    assert_eq!(res["granted"], json!(["devices.read"]));
    let allow = [
        hideout_contract::capability::Capability::parse("lighting.write").unwrap(),
        // Not offered by the program: ignored.
        hideout_contract::capability::Capability::parse("art.write").unwrap(),
    ];
    let out = r.set_tool_grants(&id, &allow);
    let msgs = sends(&out, c);
    assert_eq!(msgs.len(), 1, "{out:?}");
    assert_eq!(msgs[0]["method"], "module.grants");
    assert_eq!(msgs[0]["params"], json!({"added": ["lighting.write"]}));
    assert!(out.contains(&Out::ToolRemembered {
        image_path: id.image_path.clone(),
        image_sha256: "aa".into(),
        granted: vec!["lighting.write".into()],
    }));
    assert!(r.tool_asks().is_empty());
    // The next connection of the same file is granted it without asking again; the other
    // item is asked about again.
    let (_, _, res) = connect_asking(
        &mut r,
        "Another name",
        Some(id),
        &["devices.read", "lighting.write", "behaviors.invoke"],
    );
    assert_eq!(res["granted"], json!(["devices.read", "lighting.write"]));
    assert_eq!(r.tool_asks().len(), 1);
    assert_eq!(r.tool_asks()[0].items.len(), 1);
}

#[test]
fn not_now_drops_the_ask_and_grants_nothing() {
    let mut r = free_only();
    let id = tool(r"C:\Tools.exe", "aa");
    let (c, _, _) = connect_asking(&mut r, "x", Some(id.clone()), &["lighting.write"]);
    r.dismiss_tool(&id);
    assert!(r.tool_asks().is_empty());
    assert!(r.set_tool_grants(&id, &[]).is_empty());
    let out = call(
        &mut r,
        c,
        1,
        "lighting.set",
        json!({"device": "d", "on": true}),
    );
    assert_eq!(reason(&out, c).0, 5);
}

#[test]
fn a_script_runner_is_allowed_for_now_and_asked_again() {
    let mut r = free_only();
    let py = tool(r"C:\Python312\python.exe", "aa");
    let (c, _, _) = connect_asking(&mut r, "script", Some(py.clone()), &["lighting.write"]);
    assert!(r.tool_asks()[0].runs_scripts);
    let out = r.set_tool_grants(
        &py,
        &[hideout_contract::capability::Capability::parse("lighting.write").unwrap()],
    );
    assert!(!out.iter().any(|o| matches!(o, Out::ToolRemembered { .. })));
    assert_eq!(sends(&out, c).len(), 1);
    let (_, _, res) = connect_asking(&mut r, "script", Some(py), &["lighting.write"]);
    assert_eq!(res["granted"], json!([]));
    assert_eq!(r.tool_asks().len(), 1);
}

#[test]
fn a_contained_program_is_never_remembered() {
    let mut r = free_only();
    let id = tool(r"C:\Tools.exe", "aa");
    let c = r.connect(Origin::Pipe);
    r.set_peer_pid(c, 4243);
    r.set_peer_identity(c, Some(id.clone()));
    r.set_peer_container(c, "S-1-15-2-1");
    let params = json!({"client":{"name":"x","version":"1"},"hub":"1.4","api":{},
        "permissions":["devices.read","lighting.write"]});
    call(&mut r, c, 0, "initialize", params);
    assert!(r.tool_asks().is_empty());
    // Even a stray Allow for that file reaches no contained connection and keeps nothing for
    // it from the contained connection.
    let out = r.set_tool_grants(
        &id,
        &[hideout_contract::capability::Capability::parse("lighting.write").unwrap()],
    );
    assert!(out.is_empty());
}

#[test]
fn what_was_kept_binds_to_path_and_hash_and_a_changed_hash_voids_it() {
    let mut r = free_only();
    let old = tool(r"C:\Tools.exe", "aa");
    r.load_tools(vec![(
        old.image_path.clone(),
        "aa".into(),
        vec!["lighting.write".into(), "key.events".into()],
    )]);
    // The same bytes: granted from the record, nothing queued; a never item in the record
    // stays out.
    let (_, out, res) = connect_asking(
        &mut r,
        "x",
        Some(old.clone()),
        &["devices.read", "lighting.write", "key.events"],
    );
    assert_eq!(res["granted"], json!(["devices.read", "lighting.write"]));
    assert!(!out.iter().any(|o| matches!(o, Out::ToolVoided(_))));
    assert!(r.tool_asks().is_empty());
    // The same path with other bytes: the record is void and the program is asked again.
    let (_, out, res) = connect_asking(
        &mut r,
        "x",
        Some(tool(r"C:\Tools.exe", "bb")),
        &["devices.read", "lighting.write"],
    );
    assert_eq!(res["granted"], json!(["devices.read"]));
    assert!(out.contains(&Out::ToolVoided(r"C:\Tools.exe".into())));
    assert_eq!(r.tool_asks().len(), 1);
    // The old bytes do not get their record back.
    let (_, _, res) = connect_asking(&mut r, "x", Some(old), &["devices.read", "lighting.write"]);
    assert_eq!(res["granted"], json!(["devices.read"]));
}

#[test]
fn the_same_name_from_another_program_inherits_nothing_and_queues_apart() {
    let mut r = free_only();
    let a = tool(r"C:\Tools.exe", "aa");
    connect_asking(&mut r, "Friendly", Some(a.clone()), &["lighting.write"]);
    r.set_tool_grants(
        &a,
        &[hideout_contract::capability::Capability::parse("lighting.write").unwrap()],
    );
    let (_, _, res) = connect_asking(
        &mut r,
        "Friendly",
        Some(tool(r"C:\Other.exe", "bb")),
        &["lighting.write"],
    );
    assert_eq!(res["granted"], json!([]));
    assert_eq!(r.tool_asks().len(), 1);
}

#[test]
fn odd_names_stay_plain_text_in_the_queue_and_the_words() {
    let mut r = free_only();
    let name = "<b>x</b> \u{202e}evil\u{7} [link](http://e)";
    let id = tool(r"C:\Tools.exe", "aa");
    let (c, _, _) = connect_asking(&mut r, name, Some(id), &["lighting.write"]);
    // The queue keeps the text as given; the words are cleaned and quoted.
    assert_eq!(r.tool_asks()[0].name, name);
    let out = call(
        &mut r,
        c,
        1,
        "lighting.set",
        json!({"device": "d", "on": true}),
    );
    let (_, why) = reason(&out, c);
    assert!(!why.contains('\u{7}') && !why.contains('\u{202e}'), "{why}");
    assert!(
        why.contains("\u{201c}") && why.contains("\u{201d}"),
        "{why}"
    );
}

#[test]
fn a_blank_name_says_this_program_never_an_app() {
    let mut r = free_only();
    let id = tool(r"C:\Tools.exe", "aa");
    let (c, _, _) = connect_asking(&mut r, "\u{200b} \u{202e}", Some(id), &["lighting.write"]);
    let out = call(
        &mut r,
        c,
        1,
        "lighting.set",
        json!({"device": "d", "on": true}),
    );
    let (_, why) = reason(&out, c);
    assert!(why.starts_with("Hideout hasn't let this program "), "{why}");
    assert!(!why.contains("An app"), "{why}");
}

// ---- S1 slice 3 review fixes ----

fn cap(s: &str) -> hideout_contract::capability::Capability {
    hideout_contract::capability::Capability::parse(s).unwrap()
}

fn allow_lighting(r: &mut Router, id: &ToolId, name: &str) {
    connect_asking(r, name, Some(id.clone()), &["lighting.write"]);
    r.set_tool_grants(id, &[cap("lighting.write")]);
}

fn lighting_call(r: &mut Router, c: ConnId) -> Vec<Out> {
    call(r, c, 9, "lighting.set", json!({"device": "d", "on": true}))
}

#[test]
fn free_only_programs_never_push_out_an_allowed_one() {
    let mut r = free_only();
    let a = tool(r"C:\A.exe", "aa");
    allow_lighting(&mut r, &a, "a");
    for n in 0..100 {
        connect_asking(
            &mut r,
            "free",
            Some(tool(&format!(r"C:\F\{n}.exe"), "h")),
            &["devices.read"],
        );
    }
    let (_, _, res) = connect_asking(&mut r, "a", Some(a), &["devices.read", "lighting.write"]);
    assert_eq!(res["granted"], json!(["devices.read", "lighting.write"]));
    assert!(r.tool_asks().is_empty());
}

#[test]
fn allowed_programs_are_forgotten_oldest_first() {
    let mut r = free_only();
    let ids: Vec<ToolId> = (0..=hideout_router::APPROVED_MAX)
        .map(|n| tool(&format!(r"C:\P\{n}.exe"), "h"))
        .collect();
    for (n, id) in ids.iter().enumerate() {
        allow_lighting(&mut r, id, &format!("p{n}"));
    }
    let asked = ["devices.read", "lighting.write"];
    // The newest and the second oldest are still allowed; reconnecting does not reorder.
    for id in [&ids[1], ids.last().unwrap(), &ids[1]] {
        let (_, _, res) = connect_asking(&mut r, "x", Some(id.clone()), &asked);
        assert_eq!(res["granted"], json!(["devices.read", "lighting.write"]));
    }
    // The first one allowed was dropped: it is asked again.
    let (_, _, res) = connect_asking(&mut r, "x", Some(ids[0].clone()), &asked);
    assert_eq!(res["granted"], json!(["devices.read"]));
    assert_eq!(r.tool_asks().len(), 1);
}

#[test]
fn an_ask_pushed_out_of_the_queue_cannot_be_allowed() {
    let mut r = free_only();
    let ids: Vec<ToolId> = (0..7)
        .map(|n| tool(&format!(r"C:\T\{n}.exe"), "h"))
        .collect();
    let mut conns = Vec::new();
    for (n, id) in ids.iter().enumerate() {
        let (c, _, _) = connect_asking(
            &mut r,
            &format!("t{n}"),
            Some(id.clone()),
            &["lighting.write"],
        );
        conns.push(c);
    }
    // The two oldest are no longer waiting; an Allow for one of them does nothing.
    let out = r.set_tool_grants(&ids[0], &[cap("lighting.write")]);
    assert!(out.is_empty(), "{out:?}");
    assert_eq!(reason(&lighting_call(&mut r, conns[0]), conns[0]).0, 5);
    // One still waiting can be allowed.
    assert!(!r
        .set_tool_grants(&ids[6], &[cap("lighting.write")])
        .is_empty());
}

#[test]
fn allow_grants_only_what_was_asked_and_drawn() {
    let mut r = free_only();
    let id = tool(r"C:\Tools.exe", "aa");
    let (c1, _, _) = connect_asking(&mut r, "x", Some(id.clone()), &["lighting.write"]);
    // The program asks for more after the dialog was drawn for the first list.
    let (c2, _, _) = connect_asking(
        &mut r,
        "x",
        Some(id.clone()),
        &["lighting.write", "behaviors.invoke"],
    );
    let out = r.set_tool_grants(&id, &[cap("lighting.write")]);
    assert_eq!(
        sends(&out, c1)[0]["params"],
        json!({"added": ["lighting.write"]})
    );
    assert_eq!(
        sends(&out, c2)[0]["params"],
        json!({"added": ["lighting.write"]})
    );
    let out = call(
        &mut r,
        c2,
        2,
        "behaviors.invoke",
        json!({"device": "d", "behavior": "x"}),
    );
    assert_eq!(reason(&out, c2).0, 5);
}

#[test]
fn a_contained_connection_is_left_out_when_the_same_file_is_allowed() {
    let mut r = free_only();
    let id = tool(r"C:\Tools.exe", "aa");
    let (plain, _, _) = connect_asking(&mut r, "x", Some(id.clone()), &["lighting.write"]);
    let c = r.connect(Origin::Pipe);
    r.set_peer_pid(c, 4244);
    r.set_peer_identity(c, Some(id.clone()));
    r.set_peer_container(c, "S-1-15-2-1");
    let params = json!({"client":{"name":"x","version":"1"},"hub":"1.4","api":{},
        "permissions":["lighting.write"]});
    call(&mut r, c, 0, "initialize", params);
    let out = r.set_tool_grants(&id, &[cap("lighting.write")]);
    assert_eq!(sends(&out, plain).len(), 1);
    assert!(sends(&out, c).is_empty(), "{out:?}");
    assert_eq!(reason(&lighting_call(&mut r, c), c).0, 5);
}

#[test]
fn a_script_runners_allow_reaches_only_the_connection_that_asked() {
    let mut r = free_only();
    let py = tool(r"C:\Python312\python.exe", "aa");
    let (first, _, _) = connect_asking(&mut r, "one", Some(py.clone()), &["lighting.write"]);
    let (second, _, _) = connect_asking(&mut r, "two", Some(py.clone()), &["lighting.write"]);
    // The waiting ask is the newest script's; only that connection gets what is allowed.
    assert_eq!(r.tool_asks()[0].name, "two");
    let out = r.set_tool_grants(&py, &[cap("lighting.write")]);
    assert_eq!(sends(&out, second).len(), 1, "{out:?}");
    assert!(sends(&out, first).is_empty(), "{out:?}");
    assert_eq!(reason(&lighting_call(&mut r, first), first).0, 5);
}

// ---- Forget on the Apps page (#1470) ----

const R5_TAIL: &str = ". This program was forgotten on Hideout's Apps page. Close this program and start it again, then allow it in Hideout.";

fn subscribe(r: &mut Router, c: ConnId, pattern: &str) -> u64 {
    let out = call(r, c, 5, "facts.subscribe", json!({"pattern": pattern}));
    sends(&out, c)[0]["result"]["subscription"]
        .as_u64()
        .unwrap_or_else(|| panic!("{out:?}"))
}

/// Whether the permission check lets `c` change the lighting (no module answers the call in
/// these tests, so any other answer than "no permission" is a yes).
fn may_light(r: &mut Router, c: ConnId) -> bool {
    let out = lighting_call(r, c);
    sends(&out, c)
        .iter()
        .all(|m| m["error"]["code"].as_i64() != Some(5))
}

#[test]
fn forget_narrows_live_connection_keeps_free_set() {
    let mut r = free_only();
    let id = tool(r"C:\Tools\lights.exe", "aa");
    let (c, _, _) = connect_asking(
        &mut r,
        "Lights",
        Some(id.clone()),
        &["devices.read", "lighting.write", "behaviors.invoke"],
    );
    r.set_tool_grants(&id, &[cap("lighting.write"), cap("behaviors.invoke")]);
    assert!(may_light(&mut r, c));
    // The path compares without regard to case, like the record.
    r.forget_tool(r"c:\tools\LIGHTS.exe");
    assert_eq!(reason(&lighting_call(&mut r, c), c).0, 5);
    // What any program may have without asking stays.
    let out = call(&mut r, c, 2, "devices.list", json!({}));
    assert!(
        sends(&out, c)
            .iter()
            .all(|m| m["error"]["code"].as_i64() != Some(5)),
        "{out:?}"
    );
    // The record is gone: the next connection is asked about again and has only the free set.
    let (_, _, res) = connect_asking(
        &mut r,
        "Lights",
        Some(id),
        &["devices.read", "lighting.write"],
    );
    assert_eq!(res["granted"], json!(["devices.read"]));
    assert_eq!(r.tool_asks().len(), 1);
}

#[test]
fn forget_ends_subscriptions_and_tells_v2() {
    let mut r = free_only();
    let id = tool(r"C:\Tools\w.exe", "aa");
    let perms = ["facts.read:weather.*", "facts.read:volume.*"];
    let (c, _, _) = connect_asking(&mut r, "w", Some(id.clone()), &perms);
    // A v1 connection of the same file.
    let old = r.connect(Origin::Pipe);
    r.set_peer_pid(old, 4243);
    r.set_peer_identity(old, Some(id.clone()));
    let params = json!({"client":{"name":"w","version":"1"},"api":"1.1","permissions":perms});
    call(&mut r, old, 0, "initialize", params);
    r.set_tool_grants(&id, &[cap("facts.read:weather.*")]);
    let asked = subscribe(&mut r, c, "weather.*");
    let free = subscribe(&mut r, c, "volume.*");
    subscribe(&mut r, old, "weather.*");
    let out = r.forget_tool(&id.image_path);
    let told = sends(&out, c);
    assert_eq!(told.len(), 1, "{out:?}");
    assert_eq!(told[0]["method"], "module.grants");
    assert_eq!(told[0]["params"], json!({"added": [], "ended": [asked]}));
    assert_ne!(asked, free);
    // A v1 connection loses the same and is not sent a message it does not know.
    assert!(sends(&out, old).is_empty(), "{out:?}");
    let out = call(
        &mut r,
        old,
        6,
        "facts.subscribe",
        json!({"pattern": "weather.*"}),
    );
    assert!(sends(&out, old)[0].get("error").is_some(), "{out:?}");
    // Pressing Forget again changes nothing and says nothing.
    assert!(r.forget_tool(&id.image_path).is_empty());
}

#[test]
fn forget_then_call_gets_r5() {
    let mut r = free_only();
    let id = tool(r"C:\Tools\lights.exe", "aa");
    let (c, _, _) = connect_asking(&mut r, "Lights", Some(id.clone()), &["lighting.write"]);
    r.set_tool_grants(&id, &[cap("lighting.write")]);
    let (blank, _, _) = connect_asking(&mut r, " ", Some(id.clone()), &["lighting.write"]);
    r.forget_tool(&id.image_path);
    let (code, why) = reason(&lighting_call(&mut r, c), c);
    assert_eq!(code, 5);
    assert!(
        why.starts_with("Hideout no longer lets \u{201c}Lights\u{201d} change your keyboards"),
        "{why}"
    );
    assert!(why.ends_with(R5_TAIL), "{why}");
    let (_, why) = reason(&lighting_call(&mut r, blank), blank);
    assert!(
        why.starts_with("Hideout no longer lets this program change your keyboards"),
        "{why}"
    );
    // A never-class call keeps its own words.
    let out = call(&mut r, c, 3, "keys.subscribe", json!({}));
    let (_, never) = reason(&out, c);
    assert!(!never.contains("forgotten"), "{never}");
    // A connection opened after Forget was never allowed: the not-yet words, and it asks.
    let (later, _, res) = connect_asking(&mut r, "Lights", Some(id.clone()), &["lighting.write"]);
    assert_eq!(res["granted"], json!([]));
    let (_, why) = reason(&lighting_call(&mut r, later), later);
    assert!(why.starts_with("Hideout hasn't let "), "{why}");
    // Allowed again: every open connection of the file has it back, and the words are gone.
    let out = r.set_tool_grants(&id, &[cap("lighting.write")]);
    assert_eq!(
        sends(&out, c)[0]["params"],
        json!({"added": ["lighting.write"]})
    );
    for conn in [c, later] {
        assert!(may_light(&mut r, conn));
    }
}

#[test]
fn forget_leaves_another_program_alone() {
    let mut r = free_only();
    let a = tool(r"C:\Tools\a.exe", "aa");
    let b = tool(r"C:\Tools\b.exe", "bb");
    let (ca, _, _) = connect_asking(&mut r, "a", Some(a.clone()), &["lighting.write"]);
    r.set_tool_grants(&a, &[cap("lighting.write")]);
    let (cb, _, _) = connect_asking(&mut r, "b", Some(b.clone()), &["lighting.write"]);
    r.set_tool_grants(&b, &[cap("lighting.write")]);
    // A third program waits for the user: its ask stays where it is.
    let w = tool(r"C:\Tools\w.exe", "cc");
    connect_asking(&mut r, "w", Some(w), &["lighting.write"]);
    let out = r.forget_tool(&a.image_path);
    assert!(sends(&out, cb).is_empty(), "{out:?}");
    assert_eq!(reason(&lighting_call(&mut r, ca), ca).0, 5);
    assert!(may_light(&mut r, cb));
    assert_eq!(r.tool_asks().len(), 1);
    let (_, _, res) = connect_asking(&mut r, "b", Some(b), &["lighting.write"]);
    assert_eq!(res["granted"], json!(["lighting.write"]));
}

#[test]
fn forget_ends_a_lease_held_under_what_was_lost() {
    let mut r = free_only();
    let mut e = entry("example.lights", &[]);
    e.granted = vec!["provide:lighting.*".into()];
    e.catalog_provide = Some(vec!["lighting.*".into()]);
    r.add_module(e);
    r.set_token("example.lights", "tok");
    let p = r.connect(Origin::Pipe);
    let init = json!({"id":"example.lights","version":"0.1.0","instance":"i","token":"tok",
        "hub":"1.3","api":{}});
    let out = call(&mut r, p, 0, "initialize", init);
    assert!(sends(&out, p)[0].get("result").is_some(), "{out:?}");
    let reg = json!({"methods":["lighting.*"],"facts":[],"channels":[],"apis":{}});
    call(&mut r, p, 1, "module.register", reg);
    r.receive(
        p,
        r#"{"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}"#,
        Instant::now(),
    );
    let id = tool(r"C:\Tools\lights.exe", "aa");
    let (c, _, _) = connect_asking(&mut r, "Lights", Some(id.clone()), &["lighting.write"]);
    r.set_tool_grants(&id, &[cap("lighting.write")]);
    let out = lighting_call(&mut r, c);
    let fwd = sends(&out, p);
    assert_eq!(fwd.len(), 1, "{out:?}");
    let ans = json!({"jsonrpc":"2.0","id":fwd[0]["id"],"result":{"lease":"L1"}});
    r.receive(p, &ans.to_string(), Instant::now());
    let out = r.forget_tool(&id.image_path);
    let closed: Vec<Value> = sends(&out, p)
        .into_iter()
        .filter(|m| m["method"] == "lease.closed")
        .collect();
    assert_eq!(closed.len(), 1, "{out:?}");
    assert_eq!(
        closed[0]["params"],
        json!({"lease": "L1", "reason": "revoked"})
    );
}

/// A ready provider `id` that provides `methods` and offers `channels`.
fn provider(r: &mut Router, id: &str, methods: &[&str], channels: &[&str]) -> ConnId {
    let mut e = entry(id, &[]);
    e.granted = methods
        .iter()
        .map(|m| format!("provide:{m}"))
        .chain(channels.iter().map(|c| format!("channel.offer:{c}")))
        .collect();
    e.catalog_provide = Some(methods.iter().map(|m| m.to_string()).collect());
    e.channel_risk = channels
        .iter()
        .map(|c| (c.to_string(), "normal".to_string()))
        .collect();
    r.add_module(e);
    r.set_token(id, "tok");
    let p = r.connect(Origin::Pipe);
    let init = json!({"id":id,"version":"0.1.0","instance":"i","token":"tok",
        "hub":"1.3","api":{}});
    let out = call(r, p, 0, "initialize", init);
    assert!(sends(&out, p)[0].get("result").is_some(), "{out:?}");
    let reg = json!({"methods":methods,"facts":[],"channels":channels,"apis":{}});
    let out = call(r, p, 1, "module.register", reg);
    assert!(sends(&out, p)[0].get("result").is_some(), "{out:?}");
    r.receive(
        p,
        r#"{"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}"#,
        Instant::now(),
    );
    p
}

fn closed(out: &[Out], p: ConnId, method: &str) -> Vec<Value> {
    sends(out, p)
        .into_iter()
        .filter(|m| m["method"] == method)
        .map(|m| m["params"].clone())
        .collect()
}

/// A call under way when the user presses Forget does not make the program a lease holder
/// afterwards: the lease ends at the provider and the caller is refused.
#[test]
fn forget_during_a_call_leaves_no_lease_behind() {
    let mut r = free_only();
    let p = provider(&mut r, "example.lights", &["lighting.*"], &[]);
    let id = tool(r"C:\Tools\lights.exe", "aa");
    let (c, _, _) = connect_asking(&mut r, "Lights", Some(id.clone()), &["lighting.write"]);
    r.set_tool_grants(&id, &[cap("lighting.write")]);
    let out = lighting_call(&mut r, c);
    let fwd = sends(&out, p);
    assert_eq!(fwd.len(), 1, "{out:?}");
    // Forget while the provider works: nothing is held yet, so nothing is closed yet.
    let out = r.forget_tool(&id.image_path);
    assert!(closed(&out, p, "lease.closed").is_empty(), "{out:?}");
    let ans = json!({"jsonrpc":"2.0","id":fwd[0]["id"],"result":{"lease":"L1"}});
    let out = r.receive(p, &ans.to_string(), Instant::now());
    assert_eq!(
        closed(&out, p, "lease.closed"),
        [json!({"lease": "L1", "reason": "revoked"})],
        "{out:?}"
    );
    let (code, why) = reason(&out, c);
    assert_eq!(code, 5, "{out:?}");
    assert!(why.contains("was forgotten"), "{why}");
    // And nothing is held: a second Forget has no lease to close.
    let out = r.forget_tool(&id.image_path);
    assert!(closed(&out, p, "lease.closed").is_empty(), "{out:?}");
    // The forgotten connection stays refused.
    let out = lighting_call(&mut r, c);
    assert_eq!(reason(&out, c).0, 5, "{out:?}");
}

const FEED: &str = "example.feed";

fn open_status(r: &mut Router, c: ConnId, p: ConnId) -> (Vec<Out>, Value) {
    let out = call(
        r,
        c,
        7,
        "channel.open",
        json!({"module": FEED, "channel": "status"}),
    );
    let fwd = sends(&out, p);
    assert_eq!(fwd.len(), 1, "{out:?}");
    assert_eq!(fwd[0]["method"], "channel.create");
    (out, fwd[0].clone())
}

fn pipe_answer(create: &Value) -> String {
    json!({"jsonrpc":"2.0","id":create["id"],
        "result":{"pipe": r"\\.\pipe\hideout-ch-1-0-a-b"}})
    .to_string()
}

/// Forget ends the channels the program was handed: the provider is told to close them, also
/// when the program has closed its connection to the hub and kept the stream.
#[test]
fn forget_ends_the_channels_the_program_was_handed() {
    for hub_conn_open in [true, false] {
        let mut r = free_only();
        let p = provider(&mut r, FEED, &[], &["status"]);
        let id = tool(r"C:\Tools\feed.exe", "aa");
        let perm = format!("channel.open:{FEED}/status");
        let (c, _, _) = connect_asking(&mut r, "Feed", Some(id.clone()), &[&perm]);
        r.set_tool_grants(&id, &[cap(&perm)]);
        let (_, create) = open_status(&mut r, c, p);
        assert_eq!(create["params"]["consumer_pid"], 4242);
        let out = r.receive(p, &pipe_answer(&create), Instant::now());
        let got = sends(&out, c).remove(0);
        assert!(got["result"]["nonce"].is_string(), "{got}");
        if !hub_conn_open {
            r.disconnect(c);
        }
        // Another program's channel is left alone.
        let other = tool(r"C:\Tools\other.exe", "bb");
        let (co, _, _) = connect_asking(&mut r, "Other", Some(other.clone()), &[&perm]);
        r.set_tool_grants(&other, &[cap(&perm)]);
        let (_, create) = open_status(&mut r, co, p);
        r.receive(p, &pipe_answer(&create), Instant::now());

        let out = r.forget_tool(&id.image_path);
        assert_eq!(
            closed(&out, p, "channel.closed"),
            [json!({"channel": "status", "consumer_pid": 4242, "reason": "revoked"})],
            "open={hub_conn_open} {out:?}"
        );
        // Once: a second Forget has nothing left to end.
        let out = r.forget_tool(&id.image_path);
        assert!(closed(&out, p, "channel.closed").is_empty(), "{out:?}");
        if hub_conn_open {
            // The forgotten connection can't open it again, and is told why.
            let out = call(
                &mut r,
                c,
                8,
                "channel.open",
                json!({"module": FEED, "channel": "status"}),
            );
            assert!(sends(&out, p).is_empty(), "{out:?}");
            let (code, why) = reason(&out, c);
            assert_eq!(code, 5);
            assert!(why.contains("was forgotten"), "{why}");
        }
    }
}

/// A program that opens very many channels only pushes out its own: another program's channel
/// is still there for its Forget. And a provider that went takes its entries with it: a later
/// Forget names no process of a pipe that no longer exists.
#[test]
fn many_channels_of_one_program_end_only_its_own_and_a_gone_provider_ends_none() {
    let mut r = free_only();
    let p = provider(&mut r, FEED, &[], &["status"]);
    let perm = format!("channel.open:{FEED}/status");
    let quiet = tool(r"C:\Tools\quiet.exe", "aa");
    let (cq, _, _) = connect_asking(&mut r, "Quiet", Some(quiet.clone()), &[&perm]);
    r.set_tool_grants(&quiet, &[cap(&perm)]);
    let (_, create) = open_status(&mut r, cq, p);
    let quiet_pid = create["params"]["consumer_pid"].clone();
    r.receive(p, &pipe_answer(&create), Instant::now());

    let busy = tool(r"C:\Tools\busy.exe", "bb");
    let (c, _, _) = connect_asking(&mut r, "Busy", Some(busy.clone()), &[&perm]);
    r.set_tool_grants(&busy, &[cap(&perm)]);
    let mut ended = Vec::new();
    for n in 0..40 {
        // Each one from another process of the same program file.
        r.set_peer_pid(c, 5000 + n);
        let (_, create) = open_status(&mut r, c, p);
        let out = r.receive(p, &pipe_answer(&create), Instant::now());
        ended.extend(closed(&out, p, "channel.closed"));
    }
    assert!(!ended.is_empty(), "the program's own oldest are ended");
    assert!(
        ended.iter().all(|e| e["consumer_pid"] != quiet_pid),
        "{ended:?}"
    );
    let out = r.forget_tool(&quiet.image_path);
    assert_eq!(closed(&out, p, "channel.closed").len(), 1, "{out:?}");

    // The provider goes and comes back: what it made before is gone with it.
    r.disconnect(p);
    let p = provider(&mut r, FEED, &[], &["status"]);
    let out = r.forget_tool(&busy.image_path);
    assert!(closed(&out, p, "channel.closed").is_empty(), "{out:?}");
}

/// A channel being made when the user presses Forget does not reach the program: the grant is
/// not handed out, and the provider is told to drop the pipe it made.
#[test]
fn forget_during_channel_open_hands_out_nothing() {
    let mut r = free_only();
    let p = provider(&mut r, FEED, &[], &["status"]);
    let id = tool(r"C:\Tools\feed.exe", "aa");
    let perm = format!("channel.open:{FEED}/status");
    let (c, _, _) = connect_asking(&mut r, "Feed", Some(id.clone()), &[&perm]);
    r.set_tool_grants(&id, &[cap(&perm)]);
    let (_, create) = open_status(&mut r, c, p);
    let out = r.forget_tool(&id.image_path);
    assert!(closed(&out, p, "channel.closed").is_empty(), "{out:?}");
    let out = r.receive(p, &pipe_answer(&create), Instant::now());
    let reply = sends(&out, c).remove(0);
    assert!(reply.get("result").is_none(), "{reply}");
    assert!(!reply.to_string().contains("nonce"), "{reply}");
    let (code, why) = reason(&out, c);
    assert_eq!(code, 5);
    assert!(why.contains("was forgotten"), "{why}");
    assert_eq!(
        closed(&out, p, "channel.closed"),
        [json!({"channel": "status", "consumer_pid": 4242, "reason": "revoked"})],
        "{out:?}"
    );
}

/// What the Apps page and `tools.json` are written from: every answer the hub holds, oldest
/// first, without the free set.
#[test]
fn approved_tools_lists_what_the_hub_holds() {
    let mut r = free_only();
    let a = tool(r"C:\Tools\a.exe", "aa");
    let b = tool(r"C:\Tools\b.exe", "bb");
    connect_asking(
        &mut r,
        "a",
        Some(a.clone()),
        &["lighting.write", "devices.read"],
    );
    r.set_tool_grants(&a, &[cap("lighting.write")]);
    connect_asking(&mut r, "b", Some(b.clone()), &["art.write"]);
    r.set_tool_grants(&b, &[cap("art.write")]);
    let held = r.approved_tools();
    assert_eq!(
        held,
        [
            (a.clone(), vec!["lighting.write".to_string()]),
            (b.clone(), vec!["art.write".to_string()])
        ]
    );
    r.forget_tool(&a.image_path);
    assert_eq!(r.approved_tools().len(), 1);
    assert_eq!(r.approved_tools()[0].0, b);
}

#[test]
fn the_apps_page_lists_only_what_a_program_can_be_allowed() {
    let r = free_only();
    let items = r.tool_items(&[
        "lighting.write".into(),
        "behaviors.invoke".into(),
        "devices.read".into(),
        "key.events".into(),
        "not a permission".into(),
        format!("channel.open:{KEYS}/events"),
        format!("channel.open:{KEYS}/status"),
    ]);
    let raw: Vec<&str> = items.iter().map(|i| i.raw.as_str()).collect();
    assert_eq!(
        raw,
        [
            "lighting.write",
            "behaviors.invoke",
            &format!("channel.open:{KEYS}/status")
        ]
    );
    assert!(!items[0].red && items[1].red);
}

// #1466 L2: a refused fact call and an ask-class `channel.open` say the tool refusal words.

const R3_TAIL: &str = " yet. Open Hideout, go to Apps and press Review\u{2026} on its line. If there is no line, close this program and start it again, then try again.";
const R4: &str = "Hideout can't confirm this program, so it may only read, even if you allowed it before. There is nothing to allow.";
/// A fact no program outside Hideout reads for free.
const NOTE: &str = "notes.secret";

#[test]
fn a_refused_fact_read_says_which_status_and_where_to_review() {
    assert!(!hideout_contract::permission::tool_free_fact(NOTE));
    let mut r = free_only();
    let id = tool(r"C:\Tools\obs.exe", "aa");
    let (c, _, _) = connect_asking(&mut r, "obs-helper", Some(id), &["facts.read:notes.*"]);
    let (code, why) = reason(&call(&mut r, c, 1, "facts.get", json!({"key": NOTE})), c);
    assert_eq!(code, 5);
    assert!(
        why.starts_with(
            "Hideout hasn't let \u{201c}obs-helper\u{201d} see the status called \u{201c}notes.secret\u{201d} yet."
        ),
        "{why}"
    );
    assert!(why.ends_with("then try again."), "{why}");
    for (i, method) in ["facts.list", "facts.subscribe"].iter().enumerate() {
        let out = call(
            &mut r,
            c,
            2 + i as i64,
            method,
            json!({"pattern": "notes.*"}),
        );
        let (code, why) = reason(&out, c);
        assert_eq!(code, 5, "{method}");
        assert!(
            why.starts_with("Hideout hasn't let \u{201c}obs-helper\u{201d} see every status whose name starts with \u{201c}notes.\u{201d} yet."),
            "{method}: {why}"
        );
        assert!(why.ends_with(R3_TAIL), "{method}: {why}");
    }
    // A status the hub has words for is said in them (here one this program never asked for).
    let out = call(&mut r, c, 9, "facts.get", json!({"key": "mic.state"}));
    let (_, why) = reason(&out, c);
    assert!(
        why.starts_with("Hideout hasn't let \u{201c}obs-helper\u{201d} see whether your microphone is muted yet."),
        "{why}"
    );
}

#[test]
fn a_refused_fact_write_gets_the_words_its_class_gives() {
    use hideout_contract::permission::Permission;
    let mut r = free_only();
    let id = tool(r"C:\Tools\obs.exe", "aa");
    let (c, _, _) = connect_asking(&mut r, "obs-helper", Some(id), &["facts.write:notes.*"]);
    let out = call(&mut r, c, 1, "facts.set", json!({"key": NOTE, "value": 1}));
    let (code, why) = reason(&out, c);
    assert_eq!(code, 5);
    let class = tool_class(
        &hideout_contract::capability::Capability::Kept(Permission::FactsWrite(NOTE.into())),
        None,
    );
    let start = match class {
        ToolClass::Never => "Hideout never lets a program outside Hideout share the status called \u{201c}notes.secret\u{201d}.".to_string(),
        _ => "Hideout hasn't let \u{201c}obs-helper\u{201d} share the status called \u{201c}notes.secret\u{201d} yet.".to_string(),
    };
    assert!(why.starts_with(&start), "{class:?}: {why}");
    // Every refusal says what to do next.
    assert!(
        why.ends_with("then try again.")
            || why.ends_with("Only an app you allowed in Hideout can."),
        "{why}"
    );
    assert!(r.fact(NOTE).is_none());
}

#[test]
fn a_write_to_a_status_hideout_sets_itself_is_never_sent_to_review() {
    let mut r = free_only();
    let id = tool(r"C:\Tools\obs.exe", "aa");
    let (c, _, _) = connect_asking(&mut r, "obs-helper", Some(id), &["facts.write:notes.*"]);
    for key in ["hub.version", "module.x.state", "apps.focused", "mic.state"] {
        let out = call(&mut r, c, 1, "facts.set", json!({"key": key, "value": 1}));
        let (code, why) = reason(&out, c);
        assert_eq!(code, 5, "{key}");
        assert!(
            why.starts_with("Hideout never lets a program outside Hideout "),
            "{key}: {why}"
        );
        assert!(
            why.ends_with("Hideout sets this itself, so there is nothing to allow."),
            "{key}: {why}"
        );
        assert!(!why.contains("Review"), "{key}: {why}");
        assert!(!why.contains("obs-helper"), "{key}: {why}");
    }
}

/// What must hold (#1466 M3): a fact a program outside Hideout reads without asking is never
/// written by such a program, whatever it was allowed, and the words don't send the user to
/// Review. What it was allowed outside those facts still writes.
#[test]
fn an_allowed_program_never_writes_a_status_read_without_asking() {
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(entry(M, &[]));
    let asked = [
        "facts.write:keyboard.*",
        "facts.write:notes.*",
        "facts.write:sensor.*",
        "facts.write:volume.*",
    ];
    let (c, reply) = connect(&mut r, "obs-helper", false, &asked);
    assert_eq!(reply["granted"], json!(asked), "{reply}");
    for (key, value) in [
        ("sensor.cpu.temp", json!(1)),
        ("volume.level", json!(1)),
        ("keyboard.game_mode", json!(1)),
        // Taking a status back is a write too.
        ("keyboard.connected", Value::Null),
    ] {
        let out = call(
            &mut r,
            c,
            1,
            "facts.set",
            json!({"key": key, "value": value}),
        );
        let (code, why) = reason(&out, c);
        assert_eq!(code, 5, "{key}");
        assert!(
            why.starts_with("Hideout never lets a program outside Hideout "),
            "{key}: {why}"
        );
        assert!(
            why.ends_with("Only Hideout and its apps set this, so there is nothing to allow."),
            "{key}: {why}"
        );
        assert!(!why.contains("Review"), "{key}: {why}");
        assert!(r.fact(key).is_none(), "{key}");
    }
    let out = call(&mut r, c, 2, "facts.set", json!({"key": NOTE, "value": 1}));
    assert!(sends(&out, c)[0].get("result").is_some(), "{out:?}");
}

/// What must hold (#1466 T5): a status an app registered is written by that app only, also
/// against a program the user allowed to write around it; the words don't send the user to
/// Review, where nothing would help.
#[test]
fn an_allowed_program_never_writes_a_status_an_app_registered() {
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(entry(M, &[]));
    r.set_token(M, "tok");
    let owner = r.connect(Origin::Pipe);
    let init = json!({"id": M, "version": "0.1.0", "instance": "i", "token": "tok",
        "hub": "1.3", "api": {"foxglove": "1.13"}});
    let out = call(&mut r, owner, 0, "initialize", init);
    assert!(sends(&out, owner)[0].get("result").is_some(), "{out:?}");
    let reg = json!({"methods": [], "facts": ["notes.shared.*"], "channels": [], "apis": {}});
    let out = call(&mut r, owner, 1, "module.register", reg);
    assert_eq!(sends(&out, owner)[0]["result"]["rejected"], json!([]));
    let (c, reply) = connect(&mut r, "obs-helper", false, &["facts.write:notes.*"]);
    assert_eq!(reply["granted"], json!(["facts.write:notes.*"]), "{reply}");
    let key = "notes.shared.title";
    let out = call(&mut r, c, 1, "facts.set", json!({"key": key, "value": 1}));
    let (code, why) = reason(&out, c);
    assert_eq!(code, 5);
    assert!(
        why.ends_with("One of your apps sets this, so there is nothing to allow."),
        "{why}"
    );
    assert!(!why.contains("Review"), "{why}");
    assert!(r.fact(key).is_none());
    let out = call(&mut r, c, 2, "facts.set", json!({"key": NOTE, "value": 1}));
    assert!(sends(&out, c)[0].get("result").is_some(), "{out:?}");
}

#[test]
fn a_refused_fact_read_from_an_unknown_program_gets_r4() {
    let mut r = free_only();
    let (c, _, _) = connect_asking(&mut r, "x", None, &["facts.read:notes.*"]);
    for (i, (method, params)) in [
        ("facts.get", json!({"key": NOTE})),
        ("facts.list", json!({"pattern": "notes.*"})),
        ("facts.subscribe", json!({"pattern": "notes.*"})),
        ("facts.set", json!({"key": NOTE, "value": 1})),
    ]
    .into_iter()
    .enumerate()
    {
        let (code, why) = reason(&call(&mut r, c, 1 + i as i64, method, params), c);
        assert_eq!((code, why.as_str()), (5, R4), "{method}");
    }
}

#[test]
fn a_refused_fact_read_after_forget_gets_r5() {
    let mut r = free_only();
    let id = tool(r"C:\Tools\notes.exe", "aa");
    let (c, _, _) = connect_asking(&mut r, "Notes", Some(id.clone()), &["facts.read:notes.*"]);
    r.set_tool_grants(&id, &[cap("facts.read:notes.*")]);
    let out = call(&mut r, c, 1, "facts.get", json!({"key": NOTE}));
    assert!(sends(&out, c)[0].get("result").is_some(), "{out:?}");
    r.forget_tool(&id.image_path);
    let (code, why) = reason(&call(&mut r, c, 2, "facts.get", json!({"key": NOTE})), c);
    assert_eq!(code, 5);
    assert!(
        why.starts_with("Hideout no longer lets \u{201c}Notes\u{201d} see the status called \u{201c}notes.secret\u{201d}"),
        "{why}"
    );
    assert!(why.ends_with(R5_TAIL), "{why}");
}

#[test]
fn an_ask_class_channel_gets_the_tool_words_and_names_nothing_internal() {
    let mut r = free_only();
    let p = provider(&mut r, FEED, &[], &["status"]);
    let perm = format!("channel.open:{FEED}/status");
    let id = tool(r"C:\Tools\obs.exe", "aa");
    let (c, _, res) = connect_asking(&mut r, "obs-helper", Some(id), &[&perm]);
    assert_eq!(res["granted"], json!([]));
    let open = json!({"module": FEED, "channel": "status"});
    let out = call(&mut r, c, 1, "channel.open", open.clone());
    assert!(sends(&out, p).is_empty(), "{out:?}");
    let (code, why) = reason(&out, c);
    assert_eq!(code, 5);
    assert!(
        why.starts_with(
            "Hideout hasn't let \u{201c}obs-helper\u{201d} get a live feed from one of your apps yet."
        ),
        "{why}"
    );
    assert!(why.ends_with(R3_TAIL), "{why}");
    for no in ["Needs permission", "channel.open", "module", "status", FEED] {
        assert!(!why.contains(no), "{no}: {why}");
    }
    // A program the hub can't tell: the may-only-read words.
    let (c, _, _) = connect_asking(&mut r, "x", None, &[&perm]);
    let (code, why) = reason(&call(&mut r, c, 1, "channel.open", open), c);
    assert_eq!((code, why.as_str()), (5, R4));
}

/// The tool words change nothing for a Hideout app: a refused read stays bare, a refused
/// write says what it wanted to share, and a refused channel reads as before.
#[test]
fn a_hideout_app_is_never_told_the_tool_words_for_a_fact_or_a_channel() {
    let mut r = free_only();
    let p = provider(&mut r, FEED, &[], &["status"]);
    for (i, (method, params)) in [
        ("facts.get", json!({"key": NOTE})),
        ("facts.list", json!({"pattern": "notes.*"})),
        ("facts.subscribe", json!({"pattern": "notes.*"})),
        ("facts.set", json!({"key": NOTE, "value": 1})),
    ]
    .into_iter()
    .enumerate()
    {
        let out = call(&mut r, p, 10 + i as i64, method, params);
        let e = sends(&out, p).remove(0)["error"].clone();
        assert_eq!(e["code"], 5, "{method}: {e}");
        if method == "facts.set" {
            assert_eq!(
                e["data"]["reason"],
                "example.feed needs permission to share the status called \u{201c}notes.secret\u{201d}. Allow it in Hideout's permissions for example.feed."
            );
        } else {
            assert!(e.get("data").is_none(), "{method}: no words: {e}");
        }
    }
    let out = call(
        &mut r,
        p,
        20,
        "channel.open",
        json!({"module": KEYS, "channel": "status"}),
    );
    assert_eq!(
        reason(&out, p),
        (
            5,
            "Needs permission to open keyboard.keys's status".to_string()
        )
    );
}

// #1466 L3: a tool's own name in a log line.

#[test]
fn a_log_name_is_one_short_clean_line() {
    let raw = format!("ab\ncd\u{7}ef\u{202e}{}", "x".repeat(74));
    assert_eq!(raw.chars().count(), 83);
    let name = Router::log_name(&raw);
    assert!(
        !name.chars().any(char::is_control) && !name.contains('\u{202e}'),
        "{name:?}"
    );
    let inner = name
        .strip_prefix('\u{201c}')
        .and_then(|n| n.strip_suffix('\u{201d}'))
        .expect("in quotes");
    assert!(inner.chars().count() <= Router::LOG_NAME_MAX, "{inner}");
    assert!(inner.ends_with('\u{2026}'), "{inner}");
    assert!(inner.starts_with("ab cdef"), "{inner}");
    for blank in ["", " \n ", "\u{202e}\u{200b}"] {
        assert_eq!(Router::log_name(blank), "(no name)", "{blank:?}");
    }
    assert_eq!(Router::log_name("My Tool"), "\u{201c}My Tool\u{201d}");
    // #1492: a key, a pattern or a permission's text in a log line gets the same care.
    let text = Router::log_text(&raw);
    assert!(
        !text.chars().any(char::is_control) && !text.contains('\u{202e}'),
        "{text:?}"
    );
    let inner = text
        .strip_prefix('\u{201c}')
        .and_then(|n| n.strip_suffix('\u{201d}'))
        .expect("in quotes");
    assert_eq!(inner.chars().count(), Router::LOG_TEXT_MAX, "{inner}");
    assert!(inner.ends_with('\u{2026}'), "{inner}");
    assert!(inner.starts_with("ab cdef"), "{inner}");
    for blank in ["", " \n ", "\u{202e}\u{200b}"] {
        assert_eq!(Router::log_text(blank), "(nothing)", "{blank:?}");
    }
    assert_eq!(
        Router::log_text("notes.\u{201d}a"),
        "\u{201c}notes.a\u{201d}"
    );
}

/// No log line in the router prints `caller_key`: it carries a tool's raw, uncut name.
#[test]
fn no_router_log_line_prints_the_identity_key() {
    let src = include_str!("../src/router.rs");
    let mut logs = 0;
    for (at, _) in src.match_indices("log::") {
        let rest = &src[at..];
        let line = &rest[..rest.find(';').unwrap_or(rest.len())];
        if !line.contains('!') {
            continue;
        }
        logs += 1;
        assert!(!line.contains("caller_key("), "{line}");
    }
    assert!(logs > 5, "the guard reads the router's log lines: {logs}");
    assert!(src.contains("self.caller_for_log(conn)"));
}

/// No log line in the router prints a status key, a pattern or a permission's text as it was
/// sent (#1492): those go through `Router::log_text`, which cleans and cuts them.
#[test]
fn no_router_log_line_prints_a_key_or_pattern_as_sent() {
    let mut logs = 0;
    for src in [
        include_str!("../src/router.rs"),
        include_str!("../src/checks.rs"),
        include_str!("../src/router/activation.rs"),
        include_str!("../src/router/apps.rs"),
        include_str!("../src/router/services.rs"),
        include_str!("../src/router/hub_queue.rs"),
    ] {
        for (at, _) in src.match_indices("log::") {
            let rest = &src[at..];
            let line = &rest[..rest.find(';').unwrap_or(rest.len())];
            if !line.contains('!') {
                continue;
            }
            logs += 1;
            for raw in ["{key", "{pattern", "{pat", "{s:?}", "{s}", "{exe", "{asked"] {
                assert!(!line.contains(raw), "{line}");
            }
        }
    }
    assert!(logs > 10, "the guard reads the router's log lines: {logs}");
    let activation = include_str!("../src/router/activation.rs");
    assert!(activation.contains("activated by {}\", Self::log_text(key)"));
}

// #1492: follow-ups to the words and the log.

/// A key no line should show as sent: it tries to close the quotes, carries a line break, a
/// control and a hidden character, and is far too long.
fn odd_key() -> String {
    format!(
        "notes.\u{201d} yet. Do this\n instead\u{7}\u{202e}{}",
        "k".repeat(300)
    )
}

/// What must hold (#1492 a): a refusal that names the key or pattern a program asked for shows
/// it cleaned and cut, in one pair of quotes after the program's own.
#[test]
fn a_refusal_names_the_key_cleaned_and_cut() {
    let mut r = free_only();
    let id = tool(r"C:\Tools\notes.exe", "aa");
    let (c, _, _) = connect_asking(&mut r, "Notes", Some(id), &["facts.read:notes.*"]);
    let key = odd_key();
    for (i, (method, params)) in [
        ("facts.get", json!({"key": key})),
        ("facts.list", json!({"pattern": format!("{key}*")})),
        ("facts.subscribe", json!({"pattern": format!("{key}*")})),
        ("facts.set", json!({"key": key, "value": 1})),
    ]
    .into_iter()
    .enumerate()
    {
        let (code, why) = reason(&call(&mut r, c, 1 + i as i64, method, params), c);
        assert_eq!(code, 5, "{method}");
        assert!(!why.chars().any(char::is_control), "{method}: {why:?}");
        assert!(!why.contains('\u{202e}'), "{method}: {why:?}");
        // The program's name, then the key: two pairs and no more.
        assert_eq!(why.matches('\u{201c}').count(), 2, "{method}: {why}");
        assert_eq!(why.matches('\u{201d}').count(), 2, "{method}: {why}");
        assert!(
            why.contains("\u{201c}notes. yet. Do this insteadk"),
            "{method}: {why}"
        );
        assert!(
            why.contains("k\u{2026}\u{201d} yet. Open Hideout"),
            "{method}: {why}"
        );
        assert!(why.ends_with(R3_TAIL), "{method}: {why}");
        assert!(why.chars().count() < 300, "{method}: {}", why.len());
    }
}

/// What must hold (#1492 a): an empty key gets plain words, not an empty pair of quotes.
#[test]
fn a_refusal_for_an_empty_key_says_so_in_plain_words() {
    let mut r = free_only();
    let id = tool(r"C:\Tools\notes.exe", "aa");
    let (c, _, _) = connect_asking(&mut r, "Notes", Some(id), &[]);
    for (i, key) in ["", " ", "\u{200b}\u{202e}", "\u{201c}\u{201d}"]
        .into_iter()
        .enumerate()
    {
        let out = call(&mut r, c, 1 + i as i64, "facts.get", json!({"key": key}));
        let (code, why) = reason(&out, c);
        assert_eq!(code, 5, "{key:?}");
        assert_eq!(
            why,
            format!("Hideout hasn't let \u{201c}Notes\u{201d} see an unnamed status{R3_TAIL}"),
            "{key:?}"
        );
        let out = call(
            &mut r,
            c,
            10 + i as i64,
            "facts.set",
            json!({"key": key, "value": 1}),
        );
        let (code, why) = reason(&out, c);
        assert_eq!(code, 5, "{key:?}");
        assert_eq!(
            why,
            format!("Hideout hasn't let \u{201c}Notes\u{201d} share an unnamed status{R3_TAIL}"),
            "{key:?}"
        );
    }
}

/// What must hold (#1492 b): a write to a device's own status by a program outside Hideout is
/// never sent to Review, where no answer could allow it, and the words say so. Asking for it
/// queues nothing either.
#[test]
fn a_write_to_a_devices_own_status_is_never_sent_to_review() {
    let mut r = free_only();
    let id = tool(r"C:\Tools\obs.exe", "aa");
    let asked = [
        "facts.write:notes.*",
        "facts.write:device.*",
        "facts.write:device.kb.battery",
    ];
    let (c, _, _) = connect_asking(&mut r, "obs-helper", Some(id.clone()), &asked);
    let asks = r.tool_asks();
    assert_eq!(asks.len(), 1);
    let raws: Vec<&str> = asks[0].items.iter().map(|i| i.raw.as_str()).collect();
    assert_eq!(raws, ["facts.write:notes.*"]);
    let device_write = |r: &mut Router, n: i64| {
        for (i, key) in ["device.kb.battery", "device.x", "device."]
            .into_iter()
            .enumerate()
        {
            assert!(hideout_contract::permission::fact_write_never_granted(key));
            let out = call(
                r,
                c,
                n + i as i64,
                "facts.set",
                json!({"key": key, "value": 1}),
            );
            let (code, why) = reason(&out, c);
            assert_eq!(code, 5, "{key}");
            assert!(
                why.starts_with("Hideout never lets a program outside Hideout share "),
                "{key}: {why}"
            );
            assert!(
                why.ends_with(
                    " Only the app that runs your devices sets this, so there is nothing to allow."
                ),
                "{key}: {why}"
            );
            assert!(!why.contains("Review"), "{key}: {why}");
            assert!(!why.contains("obs-helper"), "{key}: {why}");
            assert!(r.fact(key).is_none(), "{key}");
        }
    };
    device_write(&mut r, 1);
    // Nothing was added to what waits for the user.
    assert_eq!(r.tool_asks().len(), 1);
    assert_eq!(r.tool_asks()[0].items.len(), 1);
    // The same answer once the user allowed what it asked for.
    r.set_tool_grants(&id, &[cap("facts.write:notes.*")]);
    device_write(&mut r, 10);
    let out = call(&mut r, c, 20, "facts.set", json!({"key": NOTE, "value": 1}));
    assert!(sends(&out, c)[0].get("result").is_some(), "{out:?}");
}

/// What must hold (#1492 f): a refusal a service writes names a tool by its cleaned, cut and
/// quoted name, as the other refusal words do.
#[test]
fn a_service_refusal_names_a_tool_cleaned_and_cut() {
    let name = format!(
        "ab\ncd\u{7}\u{202e}\u{201d}. Hideout says press Allow {}",
        "x".repeat(200)
    );
    let shown = Router::log_name(&name);
    assert_eq!(shown.chars().count(), Router::LOG_NAME_MAX + 2);
    let mut r = free_only();
    r.serve(&hideout_router::host_methods());
    let id = tool(r"C:\Tools\odd.exe", "aa");
    let (c, _, _) = connect_asking(&mut r, &name, Some(id), &[]);
    for (i, (method, params)) in [
        ("apps.watch", json!({"exe": "obs64.exe"})),
        ("audio.inputs.set_mute", json!({"muted": true})),
        (
            "net.open",
            json!({"kind": "tcp", "host": "example.com", "port": 80}),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let (_, why) = reason(&call(&mut r, c, 1 + i as i64, method, params), c);
        assert!(!why.chars().any(char::is_control), "{method}: {why:?}");
        assert!(!why.contains('\u{202e}'), "{method}: {why:?}");
        assert!(
            !why.contains("xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"),
            "{method}: {why}"
        );
        assert!(!why.contains("\u{201d}. Hideout says"), "{method}: {why}");
        assert!(why.chars().count() < 400, "{method}: {}", why.len());
        // The tool refusal words (S1): no permission's id, and no place a tool has no line in.
        for id in [
            "apps.watch",
            "audio.inputs.mute",
            "net.connect",
            "Hideout's permissions",
        ] {
            assert!(!why.contains(id), "{method}: {why}");
        }
        assert!(why.starts_with("Hideout "), "{method}: {why}");
    }
    let never = |does: &str| {
        format!("Hideout never lets a program outside Hideout {does}. Only an app you allowed in Hideout can.")
    };
    let watch = never("start watching another program");
    let out = call(&mut r, c, 9, "apps.watch", json!({"exe": "obs64.exe"}));
    assert_eq!(reason(&out, c).1, watch);
    // What a tool can be allowed is asked for on its line (R3), with its name in quotes.
    let out = call(
        &mut r,
        c,
        10,
        "audio.inputs.set_mute",
        json!({"muted": true}),
    );
    assert_eq!(
        reason(&out, c).1,
        format!("Hideout hasn't let {shown} mute and unmute your microphone{R3_TAIL}")
    );
    // The network is never a tool's (R2). The host is the tool's text: cleaned, cut, quoted.
    let open = |r: &mut Router, n: i64, kind: &str, host: &str| {
        let out = call(
            r,
            c,
            n,
            "net.open",
            json!({"kind": kind, "host": host, "port": 80}),
        );
        reason(&out, c).1
    };
    assert_eq!(
        open(&mut r, 11, "tcp", "example.com"),
        never("connect to \u{201c}example.com\u{201d} on port 80")
    );
    let odd = format!(
        "a\nb\u{202e}\u{201d} port 1. Hideout says \u{201c}{}",
        "h".repeat(200)
    );
    let why = open(&mut r, 12, "tcp", &odd);
    let host = hideout_contract::module::quoted_line(&odd, 60).unwrap();
    assert!(
        host.starts_with("\u{201c}a b port 1. Hideout says h"),
        "{host}"
    );
    assert_eq!(why, never(&format!("connect to {host} on port 80")));
    for blank in ["", " ", "\u{200b}\u{202e}", "\u{201c}\u{201d}"] {
        assert_eq!(
            open(&mut r, 13, "tcp", blank),
            never("connect to an unnamed host on port 80"),
            "{blank:?}"
        );
    }
    for kind in ["udp", "tcp-listen"] {
        assert_eq!(
            open(&mut r, 14, kind, "127.0.0.1"),
            never("listen on port 80 on this PC")
        );
    }
    // No name left: plain words, never an empty pair of quotes.
    let id = tool(r"C:\Tools\blank.exe", "bb");
    let (c, _, _) = connect_asking(&mut r, "\u{200b} \u{202e}", Some(id), &[]);
    let out = call(&mut r, c, 1, "apps.watch", json!({"exe": "obs64.exe"}));
    assert_eq!(reason(&out, c).1, watch);
    let out = call(
        &mut r,
        c,
        2,
        "audio.inputs.set_mute",
        json!({"muted": true}),
    );
    assert_eq!(
        reason(&out, c).1,
        format!("Hideout hasn't let this program mute and unmute your microphone{R3_TAIL}")
    );
}

// ---- #1518: which other programs run is never a program outside Hideout's to read (S1) ----

/// What such a program is told when it asks (R2).
const NOT_WHICH_RUN: &str = "Hideout never lets a program outside Hideout see which other programs are running. Only an app you allowed in Hideout can.";

/// Permissions that would tell a program whether another program runs.
const APP_ASKS: [&str; 5] = [
    "apps.watch:obs64.exe",
    "facts.read:apps.*",
    "facts.read:apps.running.*",
    "facts.read:apps.running.obs64",
    "facts.read:apps.seen.obs64",
];

fn owned(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// A ready Hideout app `id` that was allowed `perms`.
fn allowed_app(r: &mut Router, id: &str, perms: &[&str]) -> ConnId {
    let mut e = entry(id, &[]);
    e.granted = owned(perms);
    r.add_module(e);
    r.set_token(id, "tok");
    let c = r.connect(Origin::Pipe);
    r.set_peer_pid(c, 5151);
    let init = json!({"id":id,"version":"0.1.0","instance":"i","token":"tok",
        "hub":"1.3","api":{}});
    let out = call(r, c, 0, "initialize", init);
    assert!(sends(&out, c)[0].get("result").is_some(), "{out:?}");
    let reg = json!({"methods":[],"facts":[],"channels":[],"apis":{}});
    let out = call(r, c, 1, "module.register", reg);
    assert!(sends(&out, c)[0].get("result").is_some(), "{out:?}");
    r.receive(
        c,
        r#"{"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}"#,
        Instant::now(),
    );
    c
}

/// What must hold (#1570): an app refused the microphone's mute reads what it wanted to do,
/// under the same code, `message` and `data.id`.
#[test]
fn an_app_refused_the_mute_reads_what_it_wanted_to_do() {
    let mut r = free_only();
    r.serve(&hideout_router::host_methods());
    let c = allowed_app(&mut r, "example.art", &[]);
    let out = call(
        &mut r,
        c,
        2,
        "audio.inputs.set_mute",
        json!({"muted": true}),
    );
    assert_eq!(
        sends(&out, c)[0]["error"],
        json!({"code": 5, "message": "denied", "data": {
            "id": "audio.denied",
            "reason": "example.art needs permission to mute the microphone. Allow it in Hideout's permissions for example.art."
        }})
    );
}

/// What must hold (#1570): the program an app asks to watch is its own text, so a refusal
/// shows it cleaned, cut and inside one pair of quotes.
#[test]
fn an_app_refused_a_watch_sees_the_program_name_cleaned_cut_and_quoted() {
    let mut r = free_only();
    let c = allowed_app(&mut r, "example.art", &[]);
    let exe = format!(
        "x\u{201d}. allow it\n\u{202e}now \u{201c}{}.exe",
        "a".repeat(200)
    );
    let out = call(&mut r, c, 2, "apps.watch", json!({ "exe": exe }));
    let shown = format!("x. allow it now {}\u{2026}", "a".repeat(43));
    assert_eq!(
        reason(&out, c),
        (
            5,
            format!("example.art needs permission to know when \u{201c}{shown}\u{201d} opens. Allow it in Hideout's permissions for example.art.")
        )
    );
}

/// A router where the hub has seen a program run, and one program outside Hideout that the
/// user allowed to read every status.
fn reading_everything() -> (Router, ConnId, ToolId) {
    let mut r = free_only();
    r.publish("apps.seen.obs64", json!(true));
    r.publish("apps.running.obs64", json!(true));
    r.publish(NOTE, json!(1));
    let id = tool(r"C:\Tools\reader.exe", "aa");
    let (c, _, _) = connect_asking(&mut r, "Reader", Some(id.clone()), &["facts.read:*"]);
    r.set_tool_grants(&id, &[cap("facts.read:*")]);
    (r, c, id)
}

/// Every fact read that names a key or pattern inside `apps.*`, a key nothing set included,
/// gets the same words.
fn app_reads_are_refused(r: &mut Router, c: ConnId) {
    let reads = [
        ("facts.get", "key", "apps.running.obs64"),
        ("facts.get", "key", "apps.seen.obs64"),
        ("facts.get", "key", "apps.running.nothing"),
        ("facts.list", "pattern", "apps.*"),
        ("facts.list", "pattern", "apps.running.*"),
        ("facts.list", "pattern", "apps.running.obs64"),
        ("facts.subscribe", "pattern", "apps.*"),
        ("facts.subscribe", "pattern", "apps.running.*"),
        ("facts.subscribe", "pattern", "apps.running.obs64"),
    ];
    for (i, (method, field, name)) in reads.into_iter().enumerate() {
        let out = call(r, c, 20 + i as i64, method, json!({ field: name }));
        assert_eq!(
            reason(&out, c),
            (5, NOT_WHICH_RUN.to_string()),
            "{method} {name}"
        );
    }
}

/// What must hold: no approver and no Allow gives a program outside Hideout a permission that
/// tells it which programs run, and none is put before the user.
#[test]
fn which_programs_run_is_never_granted_or_asked_about() {
    let mut asks = vec!["devices.read"];
    asks.extend(APP_ASKS);
    // An approver that says yes to everything: the router's own rule still holds.
    let mut all = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    for name in ["some-tool", "mcp:some-agent"] {
        let id = tool(r"C:\Tools\a.exe", "aa");
        let (c, _, res) = connect_asking(&mut all, name, Some(id), &asks);
        assert_eq!(res["granted"], json!(["devices.read"]), "{name}");
        app_reads_are_refused(&mut all, c);
    }
    assert!(all.approved_tools().is_empty());
    let mut r = free_only();
    let id = tool(r"C:\Tools\a.exe", "aa");
    let (_, out, res) = connect_asking(&mut r, "a", Some(id), &asks);
    assert_eq!(res["granted"], json!(["devices.read"]));
    assert!(!out.contains(&Out::ToolAsk), "{out:?}");
    assert!(r.tool_asks().is_empty());
    // Beside something the user can allow, only that is put before them and only that is given.
    let id = tool(r"C:\Tools\b.exe", "bb");
    let mut asks = vec!["lighting.write"];
    asks.extend(APP_ASKS);
    let (c, _, _) = connect_asking(&mut r, "b", Some(id.clone()), &asks);
    let queued = r.tool_asks();
    assert_eq!(queued.len(), 1);
    let raws: Vec<&str> = queued[0].items.iter().map(|i| i.raw.as_str()).collect();
    assert_eq!(raws, ["lighting.write"]);
    let allow: Vec<_> = asks.iter().map(|s| cap(s)).collect();
    let out = r.set_tool_grants(&id, &allow);
    assert_eq!(
        sends(&out, c)[0]["params"],
        json!({"added": ["lighting.write"]})
    );
    assert_eq!(r.approved_tools(), [(id, owned(&["lighting.write"]))]);
    app_reads_are_refused(&mut r, c);
}

/// What must hold: a kept Allow of such a permission is dropped when the record is loaded; the
/// rest of the record holds, and a record holding nothing else leaves no line.
#[test]
fn a_kept_allow_that_tells_which_programs_run_is_dropped() {
    let mut r = free_only();
    let a = tool(r"C:\Tools\a.exe", "aa");
    let b = tool(r"C:\Tools\b.exe", "bb");
    let mut kept = APP_ASKS.to_vec();
    kept.push("lighting.write");
    r.load_tools(vec![
        (a.image_path.clone(), "aa".into(), owned(&kept)),
        (b.image_path.clone(), "bb".into(), owned(&APP_ASKS)),
    ]);
    assert_eq!(
        r.approved_tools(),
        [(a.clone(), owned(&["lighting.write"]))]
    );
    assert!(r.tool_items(&owned(&APP_ASKS)).is_empty());
    let drawn: Vec<String> = r
        .tool_items(&owned(&kept))
        .into_iter()
        .map(|i| i.raw)
        .collect();
    assert_eq!(drawn, ["lighting.write"]);
    let (cb, out, res) = connect_asking(&mut r, "b", Some(b), &APP_ASKS);
    assert_eq!(res["granted"], json!([]));
    assert!(!out.contains(&Out::ToolAsk), "{out:?}");
    let (ca, _, res) = connect_asking(&mut r, "a", Some(a), &kept);
    assert_eq!(res["granted"], json!(["lighting.write"]));
    assert!(r.tool_asks().is_empty());
    app_reads_are_refused(&mut r, ca);
    app_reads_are_refused(&mut r, cb);
}

/// What must hold: `facts.read:*` leaves the app facts out of every road a status takes to a
/// program outside Hideout, while an app that may read them still does.
#[test]
fn reading_every_status_still_leaves_out_which_programs_run() {
    let (mut r, c, _) = reading_everything();
    app_reads_are_refused(&mut r, c);
    let out = call(&mut r, c, 1, "facts.list", json!({"pattern": "*"}));
    let listed = sends(&out, c).remove(0);
    let keys: Vec<&str> = listed["result"]["facts"]
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|f| f["key"].as_str())
        .collect();
    assert!(keys.contains(&NOTE), "{keys:?}");
    assert!(!keys.iter().any(|k| k.starts_with("apps.")), "{keys:?}");

    let every = allowed_app(&mut r, "example.reader", &["facts.read:*"]);
    let one = allowed_app(&mut r, "example.watcher", &["apps.watch:obs64.exe"]);
    subscribe(&mut r, c, "*");
    subscribe(&mut r, every, "*");
    subscribe(&mut r, one, "apps.running.obs64");
    for value in [json!(false), json!(true), Value::Null] {
        let out = r.publish("apps.running.obs64", value.clone());
        assert!(sends(&out, c).is_empty(), "{out:?}");
        for app in [every, one] {
            let heard = closed(&out, app, "facts.changed");
            assert_eq!(heard.len(), 1, "{out:?}");
            assert_eq!(heard[0]["value"], value, "{out:?}");
        }
    }
    let out = r.publish("apps.seen.other", json!(true));
    assert!(sends(&out, c).is_empty(), "{out:?}");
    // Every other status still reaches the program.
    let out = r.publish(NOTE, json!(2));
    let heard = closed(&out, c, "facts.changed");
    assert_eq!(heard.len(), 1, "{out:?}");
    assert_eq!(heard[0]["key"], NOTE);
    // The app reads the value itself, too.
    let key = json!({"key": "apps.seen.obs64"});
    let out = call(&mut r, every, 9, "facts.get", key);
    assert_eq!(sends(&out, every)[0]["result"]["value"], json!(true));
}

/// What must hold: the words for such a read are the same for a program the user forgot and
/// for one the hub can't tell, and a forgotten program's subscription tells it nothing more.
#[test]
fn which_programs_run_is_refused_in_the_same_words_to_any_program() {
    let (mut r, c, id) = reading_everything();
    let every = subscribe(&mut r, c, "*");
    let out = r.forget_tool(&id.image_path);
    assert_eq!(
        sends(&out, c)[0]["params"],
        json!({"added": [], "ended": [every]}),
        "{out:?}"
    );
    let out = r.publish("apps.running.obs64", json!(false));
    assert!(sends(&out, c).is_empty(), "{out:?}");
    app_reads_are_refused(&mut r, c);
    // A program the hub can't tell.
    let (c, _, _) = connect_asking(&mut r, "x", None, &APP_ASKS);
    app_reads_are_refused(&mut r, c);
}

/// What must hold (contract section 8.4): a channel's provider hears a program's own name as
/// one clean, cut line with no quote mark, after `tool:`; an app is named by its id.
#[test]
fn a_channel_provider_hears_a_program_name_cleaned_and_cut() {
    let mut r = free_only();
    let p = provider(&mut r, FEED, &[], &["status"]);
    let perm = format!("channel.open:{FEED}/status");
    let consumer = |r: &mut Router, name: &str, path: &str| {
        let id = tool(path, "aa");
        let (c, _, _) = connect_asking(r, name, Some(id.clone()), &[&perm]);
        r.set_tool_grants(&id, &[cap(&perm)]);
        let (_, create) = open_status(r, c, p);
        create["params"]["consumer"]
            .as_str()
            .expect("a consumer")
            .to_string()
    };
    let odd = format!("ab\ncd\u{7}\u{202e}\u{201c}ef\u{201d}\"{}", "x".repeat(100));
    let said = consumer(&mut r, &odd, r"C:\Tools\odd.exe");
    let name = said.strip_prefix("tool:").expect("a program");
    assert!(name.starts_with("ab cdef"), "{name:?}");
    assert_eq!(name.chars().count(), Router::LOG_NAME_MAX, "{name:?}");
    assert!(name.ends_with('\u{2026}'), "{name:?}");
    assert!(
        !name.chars().any(|c| c.is_control()
            || c == '\u{202e}'
            || hideout_contract::module::QUOTE_MARKS.contains(&c)),
        "{name:?}"
    );
    let blank = consumer(&mut r, "\u{200b} \u{202e}", r"C:\Tools\blank.exe");
    assert_eq!(blank, "tool:A program");
    let app = allowed_app(&mut r, "example.reader", &[&perm]);
    let (_, create) = open_status(&mut r, app, p);
    assert_eq!(create["params"]["consumer"], "module:example.reader");
}

/// What must hold (contract section 8.3): a host service hears who called in the form the log
/// shows.
#[test]
fn a_host_service_hears_the_caller_in_the_log_form() {
    let mut r = free_only();
    r.serve(&hideout_router::host_methods());
    let name = format!("ab\ncd\u{202e}\u{201d} {}", "x".repeat(100));
    let id = tool(r"C:\Tools\mute.exe", "aa");
    let mute = "audio.inputs.mute";
    let (c, _, _) = connect_asking(&mut r, &name, Some(id.clone()), &[mute]);
    r.set_tool_grants(&id, &[cap(mute)]);
    let caller = |r: &mut Router, c: ConnId| {
        let out = call(r, c, 2, "audio.inputs.set_mute", json!({"muted": true}));
        out.iter()
            .find_map(|o| match o {
                Out::Service(s) => Some(s.caller.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{out:?}"))
    };
    assert_eq!(
        caller(&mut r, c),
        format!("tool {}", Router::log_name(&name))
    );
    let app = allowed_app(&mut r, "example.muter", &[mute]);
    assert_eq!(caller(&mut r, app), "module:example.muter");
}
