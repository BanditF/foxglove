//! The Workbench app (A3 S1) driven whole through an in-process `Session`, window-free and
//! mock-only: the handshake, the list by folder, New, the folder pick, Send recording the
//! conversation, a restart (drafts gone, conversations kept), the list caps, the contract's
//! checks on every tree and list, and the manifest.
//!
//! What must hold:
//! - every tree and list passes the contract's checks, and the hub would cut nothing of a list
//!   (the app cuts titles at 60, notes at 120);
//! - Hideout's words never say module, plugin, provider, runner, vendor or session;
//! - a draft lives in memory only: after a restart the hub is told it is gone;
//! - Send without a folder, or on a folder that is gone, is refused with the next step, and the
//!   hub keeps the typed text (a refusal, not an answer);
//! - Send records the conversation (index entry and transcript) and shows "Starting Claude…";
//!   nothing is started.

use std::io;
use std::path::{Path, PathBuf};

use foxglove_plugin::hideout::Session;
use hideout_workbench::service::{self, words, Engine, RowMark, Service, PANEL};
use hideout_workbench::store::{Entry, ModelPin, Store, TitleFrom};
use serde_json::{json, Value};

const MODEL: &str = "qwen/qwen4-35b-a3b";

/// A scratch folder next to the test binary, inside the target folder (never %TEMP%).
fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-svc-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn app(store: &Path) -> Service {
    Service::new(Store::open(store).0, Engine::claude_local(MODEL), "i1")
}

/// What the app wrote, one message a line.
fn sent(w: &[u8]) -> Vec<Value> {
    String::from_utf8(w.to_vec())
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// The handshake through `serve`: the hub answers initialize, module.register and ui.register
/// and closes the pipe. Returns what the app sent.
fn handshake(app: &mut Service) -> Vec<Value> {
    let hub = [
        json!({"jsonrpc": "2.0", "id": 1, "result": {"hub": "1.16", "granted": []}}),
        json!({"jsonrpc": "2.0", "id": 2, "result": {"rejected": []}}),
        json!({"jsonrpc": "2.0", "id": 3, "result": {"rejected": []}}),
    ]
    .iter()
    .map(|v| v.to_string() + "\n")
    .collect::<String>();
    let mut s = Session::new(hub.as_bytes(), Vec::new());
    service::serve(&mut s, app, "token").unwrap();
    sent(s.writer_mut())
}

/// One hub call or notification, then what the app sent after it.
fn hub(app: &mut Service, msg: Value) -> Vec<Value> {
    let mut s = Session::new(io::empty(), Vec::new());
    s.handle_line(&msg.to_string(), app).unwrap();
    app.flush(&mut s).unwrap();
    sent(s.writer_mut())
}

fn call(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn of<'a>(out: &'a [Value], method: &str) -> Vec<&'a Value> {
    out.iter().filter(|m| m["method"] == method).collect()
}

fn find<'a>(n: &'a Value, id: &str) -> Option<&'a Value> {
    if n["id"] == id {
        return Some(n);
    }
    n["children"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|c| find(c, id))
}

/// Every string a tree shows.
fn strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
        Value::Object(o) => o.values().for_each(|x| strings(x, out)),
        _ => {}
    }
}

fn check_tree(tree: &Value) {
    let panel: hideout_contract::panel::Panel = serde_json::from_value(
        json!({"id": PANEL, "slot": "page", "title": "Workbench", "icon": "chat", "tree": tree}),
    )
    .unwrap();
    hideout_contract::panel::validate(&panel, &hideout_contract::panel::LIMITS)
        .unwrap_or_else(|e| panic!("{e:?}: {tree:#}"));
    let mut w = Vec::new();
    strings(tree, &mut w);
    for text in w {
        let lower = text.to_lowercase();
        for banned in [
            "module", "plugin", "provider", "runner", "vendor", "session", "acp",
        ] {
            assert!(
                !lower
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|x| x == banned),
                "{text:?}"
            );
        }
    }
}

/// The list as the hub keeps it equals the list sent: nothing to cut or clean.
fn check_list(list: &Value) {
    let parsed: hideout_contract::messages::UiChildren =
        serde_json::from_value(list.clone()).unwrap();
    let kept = hideout_contract::children::accept(parsed.clone()).unwrap();
    assert_eq!(kept, parsed, "the hub would change the list");
}

#[test]
fn the_app_lists_opens_new_picks_a_folder_and_records_a_send() {
    let root = scratch("flow");
    let data = root.join("data");
    let den = root.join("fox den");
    std::fs::create_dir_all(&den).unwrap();
    let mut a = app(&data);

    // Handshake: initialize, register, the page, ready, the (empty) list, then the gaming
    // reservation's fact (S3), then (S7) the earlier Workbench's list, asked once, and the list
    // again with the group saying so.
    let out = handshake(&mut a);
    let methods: Vec<&str> = out.iter().filter_map(|m| m["method"].as_str()).collect();
    assert_eq!(
        methods,
        [
            "initialize",
            "module.register",
            "ui.register",
            "module.ready",
            "facts.subscribe",
            "facts.subscribe",
            "facts.get",
            // (Gaming v2) Why, and which games: subscribed, then read once, words only.
            "facts.subscribe",
            "facts.subscribe",
            "facts.get",
            "facts.get",
            // (W3-4a) Whether an API key is saved, asked once.
            "secrets.get",
            "ui.children",
            "vulpes.conversations.list",
            "ui.children"
        ]
    );
    // The Gaming mode fact is read once, then subscribed to (never polled).
    // Subscribed first, then read once, as the app's own loop does.
    assert_eq!(out[4]["params"]["pattern"], "gpu.reserved");
    assert_eq!(out[5]["params"]["pattern"], "hub.gaming");
    assert_eq!(out[6]["params"]["key"], "hub.gaming");
    assert_eq!(out[7]["params"]["pattern"], "hub.gaming.why");
    assert_eq!(out[8]["params"]["pattern"], "hub.gaming.games");
    assert_eq!(out[9]["params"]["key"], "hub.gaming.why");
    assert_eq!(out[10]["params"]["key"], "hub.gaming.games");
    assert_eq!(out[11]["params"]["name"], "anthropic-api-key");
    assert_eq!(out[0]["params"]["id"], "hideout.workbench");
    assert_eq!(out[0]["params"]["hub"], "1.20");
    let page = &out[2]["params"]["panels"][0];
    assert_eq!(
        (page["id"].as_str(), page["title"].as_str()),
        (Some(PANEL), Some("Workbench"))
    );
    check_tree(&page["tree"]);
    assert_eq!(
        find(&page["tree"], "wb-lead").unwrap()["props"]["text"],
        words::EMPTY
    );
    // The page's own button starts a new conversation (contract 1.40), no click goes to the app.
    assert_eq!(
        find(&page["tree"], "wb-new").unwrap()["props"],
        json!({"label": "New conversation", "new": true})
    );
    assert!(find(&page["tree"], "wb-new-hint").is_none());
    // The page's own heading, and its Engines section's (review 1761 S9; A3 S3).
    assert_eq!(
        find(&page["tree"], "wb-heading").unwrap()["props"]["text"],
        "# Workbench"
    );
    assert_eq!(
        find(&page["tree"], "wb-engines-title").unwrap()["props"]["text"],
        "## Engines"
    );
    let list = &out[12]["params"];
    check_list(list);
    assert_eq!(list["new"], words::NEW);
    assert_eq!(list["groups"], json!([]));

    // New: a draft with no folder yet (nothing used before).
    let out = hub(
        &mut a,
        call(10, "ui.child.open", json!({"panel": PANEL, "new": true})),
    );
    let opened = &out[0]["result"];
    let child = opened["child"].as_str().unwrap().to_string();
    assert!(hideout_workbench::store::id_ok(&child));
    assert_eq!(opened["title"], words::NEW);
    check_tree(&opened["tree"]);
    let tree = &opened["tree"];
    assert_eq!(
        find(tree, "wb-folder").unwrap()["props"]["value"],
        words::NONE_CHOSEN
    );
    let pick = find(tree, "wb-pick").unwrap();
    assert_eq!(
        pick["props"],
        json!({"label": "Choose folder…", "pick": "folder"})
    );
    assert_eq!(
        find(tree, "wb-route").unwrap()["props"]["text"],
        "Runs on this PC with qwen/qwen4-35b-a3b."
    );
    let composer = find(tree, "wb-composer").unwrap();
    assert_eq!(composer["props"]["label"], "Message");
    assert_eq!(composer["props"]["hint"], "Message Claude");
    assert_eq!(composer["props"]["send"], "Send");
    // A draft with no folder isn't in a folder's group (the one group is S7's earlier
    // conversations, still asked for: no earlier Workbench answers here).
    assert!(of(&out, "ui.children").iter().all(|l| l["params"]["groups"]
        .as_array()
        .unwrap()
        .iter()
        .all(|g| g["id"] == "earlier")));
    let panel = format!("{PANEL}.{child}");

    // Send with no folder: refused with the next step; nothing written.
    let out = hub(
        &mut a,
        call(
            11,
            "ui.event",
            json!({"panel": panel, "node": "wb-composer", "kind": "submit", "value": "Hi"}),
        ),
    );
    assert_eq!(out[0]["error"]["data"]["reason"], words::NO_FOLDER);
    assert!(!data.join("conversations.json").exists());

    // A folder that isn't there is refused; the one picked shows, and the draft is listed.
    let out = hub(
        &mut a,
        call(
            12,
            "ui.event",
            json!({"panel": panel, "node": "wb-pick", "kind": "picked",
            "value": root.join("nope").display().to_string()}),
        ),
    );
    let why = out[0]["error"]["data"]["reason"].as_str().unwrap();
    assert!(why.starts_with("This folder is gone: ") && why.ends_with(". Choose another folder."));
    let out = hub(
        &mut a,
        call(
            13,
            "ui.event",
            json!({"panel": panel, "node": "wb-pick", "kind": "picked",
            "value": den.display().to_string()}),
        ),
    );
    assert_eq!(out[0]["result"], json!({}));
    let set = of(&out, "ui.child.set");
    assert_eq!(set[0]["params"]["panel"], panel.as_str());
    assert_eq!(
        find(&set[0]["params"]["tree"], "wb-folder").unwrap()["props"]["value"],
        den.display().to_string()
    );
    let list = &of(&out, "ui.children")[0]["params"];
    check_list(list);
    assert_eq!(list["groups"][0]["title"], "fox den");
    // The note cuts a long path (the scratch folder is as deep as the build's target folder).
    assert_eq!(
        list["groups"][0]["note"],
        service::shown(&den.display().to_string(), service::NOTE_CHARS)
    );
    assert_eq!(list["groups"][0]["new"], words::NEW_HERE);
    assert_eq!(list["groups"][0]["rows"][0]["title"], words::NEW);

    // Send: recorded, Starting Claude…, the page counts it; no engine is started.
    let message = "  \nCreate hello.txt with one line.\nThen stop.";
    let out = hub(
        &mut a,
        call(
            14,
            "ui.event",
            json!({"panel": panel, "node": "wb-composer", "kind": "submit", "value": message}),
        ),
    );
    assert_eq!(out[0]["result"], json!({}));
    let set = &of(&out, "ui.child.set")[0]["params"];
    assert_eq!(set["title"], "Create hello.txt with one line.");
    check_tree(&set["tree"]);
    assert_eq!(
        find(&set["tree"], "wb-state").unwrap()["props"]["value"],
        "Starting Claude…"
    );
    assert_eq!(
        find(&set["tree"], "wb-state").unwrap()["props"]["tone"],
        "active"
    );
    assert_eq!(
        find(&set["tree"], "wb-composer").unwrap()["props"]["hint"],
        "Message Claude",
        "the same hint as the draft's"
    );
    let list = &of(&out, "ui.children")[0]["params"];
    assert_eq!(
        list["groups"][0]["rows"][0]["title"],
        "Create hello.txt with one line."
    );
    let reg = &of(&out, "ui.register")[0]["params"]["panels"][0]["tree"];
    assert_eq!(
        find(reg, "wb-count").unwrap()["props"]["text"],
        "1 conversation."
    );
    assert_eq!(
        find(reg, "wb-lead").unwrap()["props"]["text"],
        words::OPEN_ONE
    );

    let store = Store::open(&data).0;
    let e = store.get(&child).unwrap();
    assert_eq!(e.title_from, TitleFrom::Message);
    assert_eq!(
        (e.route.as_str(), e.engine.as_str()),
        ("local", "claude-agent")
    );
    assert_eq!(e.engine_version, "0.115.1");
    assert_eq!(
        e.model,
        ModelPin {
            pin: Some("default".into()),
            name: MODEL.into()
        }
    );
    assert_eq!(e.session, None);
    let t = store.read_transcript(&child).unwrap();
    assert_eq!(t.len(), 1);
    assert_eq!(
        (t[0]["dir"].as_str(), t[0]["kind"].as_str()),
        (Some("out"), Some("prompt"))
    );
    assert_eq!(t[0]["text"], message);
    // Nothing the engine keeps, and no key anywhere.
    assert!(!data.join("engine").exists());
    let all = std::fs::read_to_string(data.join("conversations.json")).unwrap();
    assert!(!all.contains("ANTHROPIC") && !all.contains("key\""));

    // A second New in that group starts in its folder.
    let gid = list["groups"][0]["id"].as_str().unwrap();
    let out = hub(
        &mut a,
        call(
            15,
            "ui.child.open",
            json!({"panel": PANEL, "new": true, "group": gid}),
        ),
    );
    let draft2 = out[0]["result"]["child"].as_str().unwrap().to_string();
    assert_eq!(
        find(&out[0]["result"]["tree"], "wb-folder").unwrap()["props"]["value"],
        den.display().to_string()
    );

    // Restart: the list is the same, the drafts are gone (the hub is told), the conversation
    // reads the same and runs nothing.
    drop(a);
    let mut b = app(&data);
    let out = handshake(&mut b);
    let list = &of(&out, "ui.children")[0]["params"];
    assert_eq!(
        list["groups"][0]["rows"].as_array().unwrap().len(),
        1,
        "{list:#}"
    );
    let out = hub(
        &mut b,
        call(
            20,
            "ui.child.open",
            json!({"panel": format!("{PANEL}.{draft2}")}),
        ),
    );
    assert_eq!(out[0]["error"]["data"]["id"], "ui.gone");
    assert_eq!(
        of(&out, "ui.child.gone")[0]["params"]["panel"],
        format!("{PANEL}.{draft2}")
    );
    let out = hub(&mut b, call(21, "ui.child.open", json!({"panel": panel})));
    let page = &out[0]["result"];
    assert_eq!(page["title"], "Create hello.txt with one line.");
    check_tree(&page["tree"]);
    let mut w = Vec::new();
    strings(&page["tree"], &mut w);
    assert!(w.iter().any(|s| s == message), "{w:?}");
    // Its message never reached an engine before the restart (S3): the turn ends once as
    // interrupted, with the next step; nothing runs (review 1764 M2).
    assert_eq!(
        find(&page["tree"], "t0-closed").unwrap()["props"]["text"],
        hideout_workbench::page::INTERRUPTED_WORDS
    );
    assert_eq!(
        find(&page["tree"], "wb-state").unwrap()["props"]["value"],
        "Not running"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_store_from_a_newer_hideout_says_so_and_refuses_send() {
    let root = scratch("newer");
    let data = root.join("data");
    let den = root.join("den");
    std::fs::create_dir_all(&den).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("conversations.json"), b"{\"version\":9}").unwrap();
    let mut a = app(&data);
    let out = handshake(&mut a);
    let tree = &of(&out, "ui.register")[0]["params"]["panels"][0]["tree"];
    let line = find(tree, "wb-store").unwrap();
    assert_eq!(line["props"]["text"], words::NEWER);
    assert_eq!(line["props"]["tone"], "attention");
    let out = hub(
        &mut a,
        call(1, "ui.child.open", json!({"panel": PANEL, "new": true})),
    );
    let child = out[0]["result"]["child"].as_str().unwrap().to_string();
    let panel = format!("{PANEL}.{child}");
    hub(
        &mut a,
        call(
            2,
            "ui.event",
            json!({"panel": panel, "node": "wb-pick", "kind": "picked",
            "value": den.display().to_string()}),
        ),
    );
    let out = hub(
        &mut a,
        call(
            3,
            "ui.event",
            json!({"panel": panel, "node": "wb-composer", "kind": "submit", "value": "Hi"}),
        ),
    );
    assert_eq!(out[0]["error"]["data"]["reason"], words::NEWER);
    assert!(!data.join("transcripts").exists(), "nothing written");
    assert_eq!(
        std::fs::read(data.join("conversations.json")).unwrap(),
        b"{\"version\":9}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_list_read_from_its_copy_says_where_the_unread_one_is() {
    let root = scratch("recovered");
    let data = root.join("data");
    let mut store = Store::open(&data).0;
    store.put(entry(1, "C:\\a", "One", 1)).unwrap();
    store.put(entry(2, "C:\\b", "Two", 2)).unwrap();
    drop(store);
    std::fs::write(data.join("conversations.json"), b"{").unwrap();
    let mut a = app(&data);
    let out = handshake(&mut a);
    let tree = &of(&out, "ui.register")[0]["params"]["panels"][0]["tree"];
    let text = find(tree, "wb-store").unwrap()["props"]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        text.starts_with("Hideout couldn't read the newest list of conversations"),
        "{text}"
    );
    assert!(text.contains(&data.display().to_string()), "{text}");
    assert_eq!(
        find(tree, "wb-count").unwrap()["props"]["text"],
        "1 conversation."
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_plain_press_of_the_new_button_says_where_the_working_one_is() {
    // A hub of contract 1.39 or older draws the button without the new-page behaviour and sends
    // a click: the page answers with a line that has a next step.
    let root = scratch("plain-press");
    let mut a = app(&root.join("data"));
    handshake(&mut a);
    let out = hub(
        &mut a,
        call(
            1,
            "ui.event",
            json!({"panel": PANEL, "node": "wb-new", "kind": "click", "value": null}),
        ),
    );
    assert_eq!(out[0]["result"], json!({}));
    let page = of(&out, "ui.register")
        .into_iter()
        .next_back()
        .expect("the page again");
    let tree = &page["params"]["panels"][0]["tree"];
    check_tree(tree);
    assert_eq!(
        find(tree, "wb-new-hint").unwrap()["props"]["value"],
        "This button needs a newer Hideout. Press New conversation at the top of the list instead."
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_closed_draft_is_dropped_and_a_bad_child_is_gone() {
    let root = scratch("closed");
    let mut a = app(&root.join("data"));
    handshake(&mut a);
    let out = hub(
        &mut a,
        call(1, "ui.child.open", json!({"panel": PANEL, "new": true})),
    );
    let child = out[0]["result"]["child"].as_str().unwrap().to_string();
    let panel = format!("{PANEL}.{child}");
    hub(
        &mut a,
        json!({"jsonrpc": "2.0", "method": "ui.visibility", "params": {"panel": panel, "state": "closed"}}),
    );
    let out = hub(&mut a, call(2, "ui.child.open", json!({"panel": panel})));
    assert_eq!(out[0]["error"]["data"]["id"], "ui.gone");
    let reason = out[0]["error"]["data"]["reason"].as_str().unwrap();
    assert!(reason.len() <= 64 && reason.contains("Press"), "{reason}");
    for bad in [
        "workbench.UPPER",
        "workbench.x",
        "other.0123456789abcdef0123456789abcdef",
    ] {
        let out = hub(&mut a, call(3, "ui.child.open", json!({"panel": bad})));
        assert_eq!(out[0]["error"]["data"]["id"], "ui.gone", "{bad}");
    }
    for reason in [words::NEW_FAILED, words::CANT_READ, words::GONE] {
        assert!(reason.len() <= 64, "{reason}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

fn entry(n: usize, folder: &str, title: &str, at: u64) -> Entry {
    Entry {
        id: format!("{n:032x}"),
        title: title.into(),
        title_from: TitleFrom::Message,
        folder: folder.into(),
        route: "local".into(),
        engine: "claude-agent".into(),
        engine_version: "0.115.1".into(),
        model: ModelPin {
            pin: Some("default".into()),
            name: MODEL.into(),
        },
        session: None,
        user_mode: None,
        created: at,
        last_active: at,
        memory: Default::default(),
        role: None,
        ws: None,
    }
}

#[test]
fn the_list_keeps_its_caps_and_cuts_names() {
    let root = scratch("caps");
    let data = root.join("data");
    let mut store = Store::open(&data).0;
    let long = format!("C:\\{}\\{}", "p".repeat(150), "f".repeat(90));
    // 40 folders, 15 conversations each: 600 rows.
    for n in 0..600usize {
        let folder = if n == 597 {
            long.clone()
        } else {
            format!("C:\\dev\\folder {}", n % 40)
        };
        let title = if n == 598 {
            format!("{}\u{202E}gnp.exe", "t".repeat(70))
        } else {
            format!("Conversation {n}")
        };
        store
            .put(entry(n + 1, &folder, &title, 1_000 + n as u64))
            .unwrap();
    }
    let mut a = Service::new(store, Engine::claude_local(MODEL), "i1");
    a.mark(&format!("{:032x}", 600), RowMark::Working);
    a.mark(&format!("{:032x}", 599), RowMark::Waits);
    let list = serde_json::to_value(a.children()).unwrap();
    check_list(&list);
    let groups = list["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 32, "the 32 newest folders");
    let rows: usize = groups
        .iter()
        .map(|g| g["rows"].as_array().unwrap().len())
        .sum();
    assert!(rows <= 500);
    assert!(groups
        .iter()
        .any(|g| g["title"].as_str().unwrap().ends_with('…')));
    assert!(groups
        .iter()
        .any(|g| g["note"].as_str().unwrap().ends_with('…')));
    assert!(groups[1]["rows"][0]["title"]
        .as_str()
        .unwrap()
        .ends_with('…'));
    let first = &groups[0]["rows"][0];
    assert_eq!(
        (first["mark"].as_str(), first["said"].as_str()),
        (Some("running"), Some("Working"))
    );
    let second = &groups[1]["rows"][0];
    assert_eq!(
        (second["mark"].as_str(), second["said"].as_str()),
        (Some("attention"), Some("Waits for you"))
    );
    for g in groups {
        assert!(g["title"].as_str().unwrap().chars().count() <= 60);
        assert!(g["note"].as_str().unwrap().chars().count() <= 120);
        for r in g["rows"].as_array().unwrap() {
            let t = r["title"].as_str().unwrap();
            assert!(t.chars().count() <= 60 && !t.contains('\u{202E}'), "{t}");
        }
    }
    // Under 500 rows in one folder: the newest 500 are listed.
    let mut store = Store::open(&root.join("one")).0;
    for n in 0..520usize {
        store
            .put(entry(n + 1, "C:\\dev\\den", &format!("C {n}"), n as u64))
            .unwrap();
    }
    let a = Service::new(store, Engine::claude_local(MODEL), "i1");
    let list = serde_json::to_value(a.children()).unwrap();
    check_list(&list);
    assert_eq!(list["groups"][0]["rows"].as_array().unwrap().len(), 500);
    assert_eq!(list["groups"][0]["rows"][0]["title"], "C 519");
    // The cut names, shown.
    assert_eq!(service::shown(&"x".repeat(70), 60).chars().count(), 60);
    assert!(service::shown("a\u{202E}b", 60).contains("\\u{202E}"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn one_folder_in_two_spellings_is_one_group() {
    let root = scratch("spell");
    let mut store = Store::open(&root).0;
    store.put(entry(1, "C:\\Dev\\Den", "One", 1)).unwrap();
    store.put(entry(2, "c:\\dev\\den", "Two", 2)).unwrap();
    let a = Service::new(store, Engine::claude_local(MODEL), "i1");
    let list = a.children();
    assert_eq!(list.groups.len(), 1);
    assert_eq!(list.groups[0].rows.len(), 2);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_manifest_is_a_valid_hideout_app() {
    let text = include_str!("../module.toml");
    let m = hideout_contract::module::Module::parse(text, &Default::default()).unwrap();
    assert_eq!(m.id, "hideout.workbench");
    assert_eq!(m.name, "Workbench");
    assert_eq!(
        m.hub, "1.20",
        "a button that opens a child page needs hub 1.20 (asks needed 1.19, New conversation here needed 1.18, stop = \"end\" 1.17)"
    );
    assert_eq!(
        m.run.as_deref(),
        Some(&["hideout-workbench.exe".to_string()][..])
    );
    assert_eq!(
        m.activation_on,
        ["open"],
        "it provides no method to be called"
    );
    assert_eq!(
        m.limits.as_ref().and_then(|l| l.memory_mb),
        Some(hideout_workbench::JOB_MEMORY_MB),
        "the measured cap (A3 S0)"
    );
    assert_eq!(m.panels.len(), 1);
    assert_eq!(m.panels[0].id, PANEL);
    assert_eq!(m.panels[0].title, "Workbench");
    assert_eq!(m.panels[0].icon, "chat");
    assert_eq!(m.version, env!("CARGO_PKG_VERSION"));
}

/// The page's children ids, in order.
fn page_ids(tree: &Value) -> Vec<String> {
    tree["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn the_folder_note_says_its_exact_words_on_every_page_state_and_never_refuses_send() {
    use hideout_workbench::migrate::Note;
    let cases = [
        (Note::Both, words::FOLDER_BOTH, true),
        (Note::OldNewer, words::FOLDER_OLD_NEWER, true),
        (Note::Kept, words::FOLDER_KEPT, false),
    ];
    // The exact words (the plan's table), as users read them.
    assert_eq!(
        words::FOLDER_BOTH,
        "Hideout found your conversations in two folders and is showing only the ones in the older folder. The others aren't listed, but they are kept on this PC and nothing was deleted. Keep working as usual, and don't remove either folder."
    );
    assert_eq!(
        words::FOLDER_OLD_NEWER,
        "An older version of Hideout saved conversations or messages in the older folder after the move, and they aren't shown here. They are kept on this PC and nothing was deleted. Keep working as usual, and don't remove the older folder."
    );
    assert_eq!(
        words::FOLDER_KEPT,
        "Hideout couldn't move your conversations to their new folder this time, so it's still using the old one. Nothing was deleted. Restart Hideout to try again; if this note stays, keep working as usual."
    );
    for (note, text, attention) in cases {
        for with_list in [false, true] {
            let root = scratch(&format!("folder-{note:?}-{with_list}"));
            let data = root.join("data");
            let den = root.join("den");
            std::fs::create_dir_all(&den).unwrap();
            if with_list {
                let mut s = Store::open(&data).0;
                s.put(entry(1, r"C:\Dev", "One", 1)).unwrap();
                drop(s);
            }
            let mut a = app(&data).with_folder_note(Some(note));
            let out = handshake(&mut a);
            let tree = &of(&out, "ui.register")[0]["params"]["panels"][0]["tree"];
            check_tree(tree);
            let label = find(tree, "wb-folder").unwrap();
            assert_eq!(label["type"], "label");
            // Accessible name = visible text: the label's text alone, no other name prop.
            assert_eq!(label["props"]["text"], text, "{note:?}");
            let props = label["props"].as_object().unwrap();
            if attention {
                assert_eq!(props.len(), 2, "{props:?}");
                assert_eq!(props["tone"], "attention");
            } else {
                assert_eq!(props.len(), 1, "{props:?}");
            }
            let ids = page_ids(tree);
            assert_eq!(ids[0], "wb-heading", "{ids:?}");
            assert_eq!(ids[1], "wb-folder", "{ids:?}");
            // Send still works: the store is writable and the note never refuses.
            let out = hub(
                &mut a,
                call(1, "ui.child.open", json!({"panel": PANEL, "new": true})),
            );
            let child = out[0]["result"]["child"].as_str().unwrap().to_string();
            let panel = format!("{PANEL}.{child}");
            hub(
                &mut a,
                call(
                    2,
                    "ui.event",
                    json!({"panel": panel, "node": "wb-pick", "kind": "picked",
                    "value": den.display().to_string()}),
                ),
            );
            let out = hub(
                &mut a,
                call(
                    3,
                    "ui.event",
                    json!({"panel": panel, "node": "wb-composer", "kind": "submit", "value": "Hi"}),
                ),
            );
            assert!(out[0].get("error").is_none(), "{note:?}: {out:?}");
            let _ = std::fs::remove_dir_all(&root);
        }
    }
}

#[test]
fn the_folder_note_comes_after_the_store_line_and_is_absent_without_a_note() {
    use hideout_workbench::migrate::Note;
    let root = scratch("folder-order");
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("conversations.json"), b"{\"version\":9}").unwrap();
    let mut a = app(&data).with_folder_note(Some(Note::OldNewer));
    let out = handshake(&mut a);
    let tree = &of(&out, "ui.register")[0]["params"]["panels"][0]["tree"];
    let ids = page_ids(tree);
    assert_eq!(
        &ids[..3],
        ["wb-heading", "wb-store", "wb-folder"],
        "{ids:?}"
    );
    // No note: no label, in either page state.
    let mut b = app(&data);
    let out = handshake(&mut b);
    let tree = &of(&out, "ui.register")[0]["params"]["panels"][0]["tree"];
    assert!(find(tree, "wb-folder").is_none());
    let _ = std::fs::remove_dir_all(&root);
    let root = scratch("folder-none");
    let data = root.join("data");
    let mut s = Store::open(&data).0;
    s.put(entry(1, r"C:\Dev", "One", 1)).unwrap();
    drop(s);
    for note in [None, Some(Note::Kept)] {
        let mut c = app(&data).with_folder_note(note);
        let out = handshake(&mut c);
        let tree = &of(&out, "ui.register")[0]["params"]["panels"][0]["tree"];
        assert_eq!(find(tree, "wb-folder").is_some(), note.is_some());
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_unfinished_copy_blocks_send_with_the_next_step_and_writes_nothing() {
    use hideout_workbench::migrate::Note;
    use hideout_workbench::store::replace_file;
    let root = scratch("unfinished");
    let data = root.join("old");
    let den = root.join("den");
    std::fs::create_dir_all(&den).unwrap();
    let (store, _) = Store::open_unfinished(&data, replace_file);
    assert!(!data.exists(), "nothing is made in the old folder");
    let mut a =
        Service::new(store, Engine::claude_local(MODEL), "i1").with_folder_note(Some(Note::Torn));
    let out = handshake(&mut a);
    let tree = &of(&out, "ui.register")[0]["params"]["panels"][0]["tree"];
    check_tree(tree);
    // The page says why once: the folder note, with the way out. No store line, no invitation,
    // no New button.
    assert_eq!(
        words::torn(r"C:\Hub\workbench"),
        r"Hideout found an unfinished copy of your conversations and didn't open it, so they aren't listed. Nothing was deleted. New conversations and setting changes can't be saved until this is fixed. If you moved or deleted the folder C:\Hub\workbench, put it back (look in the Recycle Bin), then restart Hideout. Otherwise don't remove any Hideout folders, and ask for help."
    );
    assert_eq!(
        words::UNFINISHED,
        "This can't be saved yet, because Hideout found an unfinished copy of your conversations. The note at the top of the Workbench page says what to do."
    );
    assert_eq!(
        words::SETTINGS_UNFINISHED,
        "Settings can't be changed yet, because Hideout found an unfinished copy of your conversations. The note at the top of the Workbench page says what to do."
    );
    assert!(find(tree, "wb-store").is_none());
    for gone in ["wb-lead", "wb-new-row", "wb-new"] {
        assert!(find(tree, gone).is_none(), "{gone}");
    }
    let note = &find(tree, "wb-folder").unwrap()["props"];
    assert_eq!(note["text"], words::torn(&data.display().to_string()));
    assert_eq!(note["tone"], "attention");
    assert_eq!(note.as_object().unwrap().len(), 2);
    let ids = page_ids(tree);
    assert_eq!(&ids[..2], ["wb-heading", "wb-folder"], "{ids:?}");
    for banned in [
        "module",
        "plugin",
        "hash",
        "grant",
        "provider",
        "runner",
        "vendor",
        "token",
        "SDK",
        "ACP",
        "hub",
        "LM Studio",
        "VRAM",
    ] {
        for text in [
            words::UNFINISHED,
            words::SETTINGS_UNFINISHED,
            &words::torn(&data.display().to_string()),
        ] {
            assert!(!text.contains(banned), "{banned}");
        }
    }
    // New conversation is refused (the backstop for an older page that still draws the button).
    let out = hub(
        &mut a,
        call(1, "ui.child.open", json!({"panel": PANEL, "new": true})),
    );
    assert_eq!(
        out[0]["error"]["data"]["reason"],
        words::UNFINISHED,
        "{out:?}"
    );
    // Send too, whatever the id.
    let out = hub(
        &mut a,
        call(
            3,
            "ui.event",
            json!({"panel": format!("{PANEL}.c0000000000000000000000000000001"),
                   "node": "wb-composer", "kind": "submit", "value": "Hi"}),
        ),
    );
    assert_eq!(
        out[0]["error"]["data"]["reason"],
        words::UNFINISHED,
        "{out:?}"
    );
    assert!(!data.exists(), "a refused Send writes nothing");
}
