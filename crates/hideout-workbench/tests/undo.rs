//! Undo and Redo of Claude's file edits (A3 S4) driven whole through the app, window-free and
//! mock-only: the fake ACP agent (a pinned copy in a scratch install folder, hidden in its own
//! job), a recorded machine for the local route, isolated stores and folders in scratch folders
//! next to the test binary (never %TEMP%), and a recorder for Show file (no window opens).
//!
//! What must hold:
//! - A card's file is copied before the card can be answered (the fake writes only after the
//!   answer); Undo puts the file back byte for byte, Redo brings Claude's edit back, and both
//!   are written to the transcript.
//! - A file Claude created (announced, no card) is removed by Undo and comes back with Redo.
//! - A write never announced is undone from its diff.
//! - Undo is refused, with the next step on the step's line: while a reply runs, when the file
//!   changed since (with Show file), and when it is gone. Nothing is written then.
//! - The journal survives a restart: Undo's state reads back, and Redo still works.
//! - The next message to Claude starts with one plain note about the Undo, once.
//! - An edit outside the conversation's folder gets no copy and no Undo, and the file there is
//!   never written by Hideout.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::Session;
use hideout_acp::engine::FilePin;
use hideout_acp::model::Item;
use hideout_acp::scenario::{from_transcript, Scenario, Step};
use hideout_acp::{EngineSpec, Lifecycle, Limits};
use hideout_workbench::live::Setup;
use hideout_workbench::route_local::{Held, LocalRoute, LocalSpec, Machine, Ran};
use hideout_workbench::service::{self, Engine, Service, PANEL};
use hideout_workbench::store::Store;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const WAIT: Duration = Duration::from_secs(30);
const MODEL: &str = "qwen/qwen4-35b-a3b";
const FAKE: &str = "hideout-fake-acp.exe";
const CANARY: &str = "sk-ant-canary-0451";
const A0_S1: &str = include_str!("../../hideout-acp/tests/a0/acp-s1.jsonl");

// ---------------------------------------------------------------------------------------------
// The machine the local route acts on: one server with the route's model, a tool that loads and
// unloads, and no GPU lock held. Thread-safe: the app calls it from its own threads.

struct Fake {
    models: Mutex<Vec<Value>>,
    runs: Mutex<Vec<Vec<String>>>,
    ran: Condvar,
}

impl Fake {
    fn new() -> Fake {
        Fake {
            models: Mutex::new(vec![json!({"key": MODEL, "size_bytes": 21u64 << 30,
                                          "loaded_instances": []})]),
            runs: Mutex::new(vec![]),
            ran: Condvar::new(),
        }
    }

    fn runs(&self) -> Vec<Vec<String>> {
        self.runs.lock().unwrap().clone()
    }

    /// Waits (bounded) until a run starting with `verb` was made.
    fn wait_for(&self, verb: &str) -> bool {
        let runs = self.runs.lock().unwrap();
        let (runs, _) = self
            .ran
            .wait_timeout_while(runs, WAIT, |r| {
                !r.iter()
                    .any(|x| x.first().map(String::as_str) == Some(verb))
            })
            .unwrap();
        runs.iter()
            .any(|x| x.first().map(String::as_str) == Some(verb))
    }
}

impl Machine for Fake {
    fn list(&self, _: Duration) -> Option<Value> {
        Some(json!({"models": self.models.lock().unwrap().clone()}))
    }
    fn tool_present(&self) -> bool {
        true
    }
    fn run_tool(&self, args: &[String], _: Duration) -> Ran {
        let mut models = self.models.lock().unwrap();
        match args.first().map(String::as_str) {
            Some("load") => {
                let at = args.iter().position(|a| a == "--identifier").unwrap();
                for m in models.iter_mut() {
                    if m["key"] == args[1].as_str() {
                        m["loaded_instances"] = json!([{"id": args[at + 1],
                            "config": {"context_length": 262_144}}]);
                    }
                }
            }
            Some("unload") => {
                for m in models.iter_mut() {
                    if let Some(a) = m["loaded_instances"].as_array_mut() {
                        a.retain(|i| i["id"] != args[1].as_str());
                    }
                }
            }
            _ => {}
        }
        drop(models);
        self.runs.lock().unwrap().push(args.to_vec());
        self.ran.notify_all();
        Ran::Exited(0)
    }
    fn free_vram_mib(&self) -> Option<u64> {
        Some(30_000)
    }
    fn reserved_file(&self) -> bool {
        false
    }
    fn lock(&self, _: &str, _: Duration, _: &mut dyn FnMut()) -> Option<Held> {
        Some(Held::new(()))
    }
}

// ---------------------------------------------------------------------------------------------
// The world: a scratch root with the store, a folder to work in, the fake agent's install.

struct World {
    root: PathBuf,
    data: PathBuf,
    den: PathBuf,
    spec: EngineSpec,
    install: PathBuf,
    machine: Arc<Fake>,
}

/// A scratch folder next to the test binary, inside the target folder (never %TEMP%).
fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-undo-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The fake agent hideout-acp builds (`cargo test --workspace` builds it before the tests).
fn fake_exe() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let debug = exe.parent().unwrap().parent().unwrap();
    let fake = debug.join(FAKE);
    assert!(
        fake.is_file(),
        "{} isn't built: run the workspace's tests (cargo test --workspace) or build hideout-acp \
         first",
        fake.display()
    );
    fake
}

fn world(name: &str) -> World {
    let root = scratch(name);
    let (data, den, install) = (
        root.join("data"),
        root.join("fox den"),
        root.join("install"),
    );
    for d in [&data, &den, &install] {
        std::fs::create_dir_all(d).unwrap();
    }
    let bytes = std::fs::read(fake_exe()).unwrap();
    std::fs::write(install.join(FAKE), &bytes).unwrap();
    let sha256: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let claude = hideout_acp::claude_agent();
    let mut env = BTreeMap::new();
    env.insert("CLAUDE_AGENT_ACP_PROTOCOL".to_string(), "v1".to_string());
    let spec = EngineSpec {
        id: claude.id.clone(),
        name: claude.name.clone(),
        version: claude.version.clone(),
        program: FAKE.into(),
        args: vec![],
        env,
        key_var: claude.key_var.clone(),
        route_var: claude.route_var.clone(),
        config_dir_var: claude.config_dir_var.clone(),
        safe_mode: claude.safe_mode.clone(),
        memory_mib: 512,
        archive: None,
        files: vec![FilePin {
            path: FAKE.into(),
            sha256,
        }],
        session_meta: claude.session_meta.clone(),
        notes_files: claude.notes_files.clone(),
        routes: claude.routes.clone(),
        short_name: claude.short_name.clone(),
    };
    World {
        root,
        data,
        den,
        spec,
        install,
        machine: Arc::new(Fake::new()),
    }
}

/// The A0 session (modes and config options as the real engine sent them), with `sc`'s turns.
fn a0_session() -> Value {
    from_transcript(A0_S1)[0].session.clone()
}

fn scenario(turns: Vec<Vec<Step>>) -> Scenario {
    Scenario {
        session: a0_session(),
        resume: true,
        load: true,
        close: Some("ok".into()),
        turns,
        ..Scenario::default()
    }
}

fn chunk(t: &str) -> Step {
    Step::Update(
        json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": t}}),
    )
}

/// The app on `w`'s store, its engine the fake agent playing `sc`.
fn app(w: &World, name: &str, sc: &Scenario, lifecycle: Option<Lifecycle>) -> Service {
    app_with(w, name, sc, lifecycle, |_| {})
}

/// [`app`], with `tweak` applied to its setup.
fn app_with(
    w: &World,
    name: &str,
    sc: &Scenario,
    lifecycle: Option<Lifecycle>,
    tweak: impl FnOnce(&mut Setup),
) -> Service {
    let path = w.root.join(format!("{name}.json"));
    std::fs::write(&path, serde_json::to_string(sc).unwrap()).unwrap();
    // The parent's own variables: what Windows needs to run a program, and a key the engine
    // must never get.
    let parent: BTreeMap<String, OsString> = [("ANTHROPIC_API_KEY", OsString::from(CANARY))]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .chain(
            ["SYSTEMROOT", "PATH"]
                .into_iter()
                .filter_map(|n| std::env::var_os(n).map(|v| (n.to_string(), v))),
        )
        .collect();
    let route = LocalSpec::shipped();
    let mut setup = Setup {
        spec: w.spec.clone(),
        install: Some(w.install.clone()),
        lookup: None,
        config_dir: w.root.join("engine-config"),
        extra_args: vec![path.display().to_string()],
        parent: Some(Arc::new(move |n: &str| parent.get(n).cloned())),
        limits: Limits {
            call: WAIT,
            ..Limits::default()
        },
        route: Arc::new(Mutex::new(LocalRoute::new(route))),
        machine: w.machine.clone(),
        search: None,
        settings: None,
    };
    tweak(&mut setup);
    let mut a = Service::live(
        Store::open(&w.data).0,
        Engine::claude_local(MODEL),
        "i1",
        setup,
    );
    if let Some(l) = lifecycle {
        a.set_lifecycle(l);
    }
    a
}

// ---------------------------------------------------------------------------------------------
// The hub's side, in process.

fn sent(w: &[u8]) -> Vec<Value> {
    String::from_utf8(w.to_vec())
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// One hub call or notification, then what the app sent after it.
fn hub(app: &mut Service, msg: Value) -> Vec<Value> {
    let mut s = Session::new(io::empty(), Vec::new());
    s.handle_line(&msg.to_string(), app).unwrap();
    app.flush(&mut s).unwrap();
    sent(s.writer_mut())
}

fn call(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params})
}

fn event(id: &str, node: &str, kind: &str, value: Value) -> Value {
    call(
        "ui.event",
        json!({"panel": format!("{PANEL}.{id}"), "node": node, "kind": kind, "value": value}),
    )
}

/// The answer to the one call in `out`.
fn answer(out: &[Value]) -> &Value {
    out.iter().find(|m| m["id"] == 7).expect("an answer")
}

/// A new conversation in `w.den`, `text` sent: its id.
fn send_new(app: &mut Service, w: &World, text: &str) -> String {
    let out = hub(
        app,
        call("ui.child.open", json!({"panel": PANEL, "new": true})),
    );
    let id = answer(&out)["result"]["child"]
        .as_str()
        .unwrap()
        .to_string();
    let out = hub(
        app,
        event(&id, "wb-pick", "picked", json!(w.den.display().to_string())),
    );
    assert!(answer(&out).get("error").is_none(), "{out:?}");
    send(app, &id, text);
    id
}

fn send(app: &mut Service, id: &str, text: &str) {
    let out = hub(app, event(id, "wb-composer", "submit", json!(text)));
    assert!(answer(&out).get("error").is_none(), "{out:?}");
}

/// Runs the app's loop (the starts' and engines' inputs) until `done`, bounded.
fn until(app: &mut Service, what: &str, mut done: impl FnMut(&Service) -> bool) {
    let end = Instant::now() + WAIT;
    while !done(app) {
        let left = end.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "timed out waiting for {what}");
        app.pump(left);
    }
}

fn turn_ended(app: &Service, id: &str, n: usize) -> bool {
    app.conversation(id)
        .and_then(|c| c.thread.turns.get(n))
        .is_some_and(|t| t.end.is_some())
}

fn waiting(app: &Service, id: &str) -> bool {
    app.conversation(id).is_some_and(|c| c.thread.waiting() > 0)
}

fn reply(app: &Service, id: &str, n: usize) -> String {
    app.conversation(id)
        .and_then(|c| c.thread.turns.get(n))
        .map(|t| {
            t.items
                .iter()
                .filter_map(|i| match i {
                    Item::Text(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn lines(app: &Service, id: &str) -> Vec<Value> {
    app.store().read_transcript(id).unwrap()
}

fn kinds(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .map(|l| l["kind"].as_str().unwrap_or_default().to_string())
        .collect()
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

fn tree(app: &Service, id: &str) -> Value {
    service::conversation_tree(app.conversation(id).unwrap())
}

fn edit_update(
    kind: &str,
    id: &str,
    path: &Path,
    old: Option<&str>,
    new: &str,
    status: &str,
) -> Value {
    json!({"sessionUpdate": kind, "toolCallId": id,
           "title": format!("Edit {}", path.file_name().unwrap().to_string_lossy()),
           "kind": "edit", "status": status,
           "content": [{"type": "diff", "path": path.display().to_string(), "oldText": old,
                        "newText": new}],
           "locations": [{"path": path.display().to_string()}]})
}

/// Claude announces an edit (Accept edits and Auto: no card).
fn announce(id: &str, path: &Path, old: Option<&str>, new: &str) -> Step {
    Step::Update(edit_update("tool_call", id, path, old, new, "pending"))
}

/// A card for an edit (Manual).
fn ask(id: &str, path: &Path, old: Option<&str>, new: &str) -> Step {
    Step::Permission(json!({
    "toolCall": {"toolCallId": id, "title": format!("Edit {}",
        path.file_name().unwrap().to_string_lossy()), "kind": "edit",
        "content": [{"type": "diff", "path": path.display().to_string(), "oldText": old,
                     "newText": new}]},
    "options": [
        {"optionId": "a1", "name": "Allow", "kind": "allow_once"},
        {"optionId": "r1", "name": "Reject", "kind": "reject_once"}
    ]}))
}

/// The step's end as the adapter sends it, with its final diff.
fn ended(id: &str, path: &Path, old: Option<&str>, new: &str) -> Step {
    Step::Update(edit_update(
        "tool_call_update",
        id,
        path,
        old,
        new,
        "completed",
    ))
}

fn done(id: &str) -> Step {
    Step::Update(
        json!({"sessionUpdate": "tool_call_update", "toolCallId": id,
                        "status": "completed"}),
    )
}

fn write(rel: &str, text: &str) -> Step {
    Step::WriteFile {
        path: rel.into(),
        text: text.into(),
    }
}

/// The id of the first node whose id ends in `suffix`.
fn id_ending(n: &Value, suffix: &str) -> Option<String> {
    if n["id"].as_str().is_some_and(|i| i.ends_with(suffix)) {
        return n["id"].as_str().map(str::to_string);
    }
    n["children"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|c| id_ending(c, suffix))
}

/// Presses the step's button ending in `suffix` (`-u-undo`, `-u-redo`, `-u-show`).
fn press(a: &mut Service, id: &str, suffix: &str) {
    let node = id_ending(&tree(a, id), suffix)
        .unwrap_or_else(|| panic!("no {suffix} in {:#}", tree(a, id)));
    let out = hub(a, event(id, &node, "click", Value::Null));
    assert!(answer(&out).get("error").is_none(), "{out:?}");
}

/// The step's line, as the page says it.
fn undo_line(a: &Service, id: &str) -> String {
    let t = tree(a, id);
    let n = id_ending(&t, "-u-line").unwrap_or_else(|| panic!("no line in {t:#}"));
    let node = find(&t, &n).unwrap();
    node["props"]["value"]
        .as_str()
        .or(node["props"]["text"].as_str())
        .unwrap()
        .to_string()
}

/// Every button of a step's row says what it does, and hands the keyboard to the line.
fn row_buttons(a: &Service, id: &str) -> Vec<String> {
    fn walk(n: &Value, out: &mut Vec<String>) {
        let id = n["id"].as_str().unwrap_or_default();
        if n["type"] == "button"
            && (id.ends_with("-u-undo") || id.ends_with("-u-redo") || id.ends_with("-u-show"))
        {
            let prefix = id.rsplit_once("-u-").unwrap().0;
            assert_eq!(n["props"]["focus_after"], format!("{prefix}-u-line"));
            out.push(n["props"]["label"].as_str().unwrap().to_string());
        }
        for c in n["children"].as_array().into_iter().flatten() {
            walk(c, out);
        }
    }
    let mut out = Vec::new();
    walk(&tree(a, id), &mut out);
    out
}

fn undo_dir(w: &World, id: &str) -> PathBuf {
    w.data.join("undo").join(id)
}

fn journal(w: &World, id: &str) -> Vec<Value> {
    std::fs::read_to_string(undo_dir(w, id).join("journal.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn recorder(a: &mut Service) -> Arc<Mutex<Vec<PathBuf>>> {
    let shown = Arc::new(Mutex::new(Vec::new()));
    let s = shown.clone();
    a.set_reveal(Arc::new(move |p: &Path| {
        s.lock().unwrap().push(p.to_path_buf());
        Ok(())
    }));
    shown
}

// ---------------------------------------------------------------------------------------------

#[test]
fn the_cards_copy_comes_before_the_answer_and_undo_is_byte_for_byte() {
    let w = world("card");
    let f = w.den.join("hello.txt");
    let before: &[u8] = b"hello\r\nworld\n\xff";
    std::fs::write(&f, before).unwrap();
    let sc = scenario(vec![vec![
        ask("t-edit", &f, Some("world"), "there"),
        write("hello.txt", "hello\r\nthere\n"),
        done("t-edit"),
    ]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Change world to there");
    until(&mut a, "the card", |a| waiting(a, &id));
    // The copy is on the disk while the card waits: before any answer can go.
    let j = journal(&w, &id);
    assert_eq!(j[0]["kind"], "copy");
    assert_eq!(j[0]["source"], "card");
    assert_eq!(
        std::fs::read(undo_dir(&w, &id).join("0.before")).unwrap(),
        before
    );
    assert_eq!(
        std::fs::read(&f).unwrap(),
        before,
        "the fake wrote before the answer"
    );

    hub(&mut a, event(&id, "t0-0-o0", "click", Value::Null));
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "hello\r\nthere\n");
    assert_eq!(row_buttons(&a, &id), ["Undo"]);

    press(&mut a, &id, "-u-undo");
    assert_eq!(std::fs::read(&f).unwrap(), before, "byte for byte");
    assert_eq!(
        undo_line(&a, &id),
        "Undone. hello.txt is back to how it was before Claude's edit."
    );
    assert_eq!(row_buttons(&a, &id), ["Redo"]);
    press(&mut a, &id, "-u-redo");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "hello\r\nthere\n");
    assert_eq!(undo_line(&a, &id), "Claude's edit to hello.txt is back.");
    assert_eq!(row_buttons(&a, &id), ["Undo"]);
    let k = kinds(&lines(&a, &id));
    assert!(
        k.contains(&"undo".to_string()) && k.contains(&"redo".to_string()),
        "{k:?}"
    );
    let undone = lines(&a, &id)
        .into_iter()
        .find(|l| l["kind"] == "undo")
        .unwrap();
    assert_eq!(undone["path"], f.display().to_string());
    assert!(w.machine.runs().iter().any(|r| r[0] == "load"));
    a.shutdown();
    assert!(w.machine.wait_for("unload"), "quit unloads what was loaded");
}

#[test]
fn a_created_file_is_removed_and_a_changed_or_gone_one_is_refused() {
    let w = world("created");
    let f = w.den.join("new.txt");
    let sc = scenario(vec![vec![
        announce("t-new", &f, None, "fresh\n"),
        write("new.txt", "fresh\n"),
        ended("t-new", &f, None, "fresh\n"),
    ]]);
    let mut a = app(&w, "sc", &sc, None);
    let shown = recorder(&mut a);
    let id = send_new(&mut a, &w, "Make new.txt");
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    press(&mut a, &id, "-u-undo");
    assert!(!f.exists());
    assert_eq!(
        undo_line(&a, &id),
        "Undone. new.txt is removed; Claude had created it."
    );
    press(&mut a, &id, "-u-redo");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "fresh\n");

    // Changed by hand: refused, with Show file; the file is left alone.
    std::fs::write(&f, "mine now\n").unwrap();
    press(&mut a, &id, "-u-undo");
    assert_eq!(
        undo_line(&a, &id),
        "new.txt changed after Claude's edit, so Undo can't restore it safely. Press Show file \
         to check it, then change it by hand."
    );
    assert_eq!(row_buttons(&a, &id), ["Show file", "Undo"]);
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "mine now\n");
    press(&mut a, &id, "-u-show");
    assert_eq!(*shown.lock().unwrap(), vec![f.clone()]);

    // Explorer wouldn't open: the line says where the file is.
    a.set_reveal(Arc::new(|_: &Path| {
        Err(std::io::Error::other("no explorer"))
    }));
    press(&mut a, &id, "-u-show");
    assert_eq!(
        undo_line(&a, &id),
        format!(
            "Hideout couldn't open Explorer. The file is at {}.",
            f.display()
        )
    );
    assert_eq!(row_buttons(&a, &id), ["Show file", "Undo"]);

    // Gone: refused, and says what to do.
    std::fs::write(&f, "fresh\n").unwrap();
    std::fs::remove_file(&f).unwrap();
    // Back to Undo first: the refusal stays until the next press.
    let node = id_ending(&tree(&a, &id), "-u-show")
        .unwrap()
        .replace("-u-show", "-u-undo");
    hub(&mut a, event(&id, &node, "click", Value::Null));
    assert_eq!(
        undo_line(&a, &id),
        "new.txt is gone, so there's nothing to undo. Ask Claude to make it again if you need it."
    );
    assert!(!f.exists());
    a.shutdown();
}

#[test]
fn a_write_never_announced_is_undone_from_its_diff() {
    let w = world("diff");
    let f = w.den.join("a.txt");
    std::fs::write(&f, "x\nold line\ny\n").unwrap();
    let sc = scenario(vec![vec![
        write("a.txt", "x\nnew line\ny\n"),
        Step::Update(edit_update(
            "tool_call",
            "t-a",
            &f,
            Some("old line"),
            "new line",
            "completed",
        )),
    ]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Edit a");
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    assert_eq!(journal(&w, &id)[0]["source"], "diff");
    press(&mut a, &id, "-u-undo");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "x\nold line\ny\n");
    a.shutdown();
}

#[test]
fn undo_waits_while_a_reply_runs() {
    let w = world("running");
    let f = w.den.join("new.txt");
    let sc = scenario(vec![
        vec![
            announce("t-new", &f, None, "fresh\n"),
            write("new.txt", "fresh\n"),
            ended("t-new", &f, None, "fresh\n"),
        ],
        vec![chunk("Thinking…"), Step::Stall],
    ]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Make new.txt");
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    send(&mut a, &id, "Think");
    until(&mut a, "the stall", |a| !reply(a, &id, 1).is_empty());
    press(&mut a, &id, "-u-undo");
    assert_eq!(
        undo_line(&a, &id),
        "Claude is still working. Press Stop or wait for the reply to end, then press Undo."
    );
    assert_eq!(row_buttons(&a, &id), ["Undo"]);
    assert!(f.exists(), "nothing written while it runs");
    hub(&mut a, event(&id, "wb-stop", "click", Value::Null));
    until(&mut a, "the stop", |a| turn_ended(a, &id, 1));
    press(&mut a, &id, "-u-undo");
    assert!(!f.exists());
    a.shutdown();
}

#[test]
fn the_journal_survives_a_restart_and_the_note_goes_once() {
    let w = world("restart");
    let f = w.den.join("hello.txt");
    std::fs::write(&f, "one\n").unwrap();
    let sc = scenario(vec![vec![
        announce("t-edit", &f, Some("one\n"), "two\n"),
        ask("t-edit", &f, Some("one\n"), "two\n"),
        write("hello.txt", "two\n"),
        done("t-edit"),
    ]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Make it two");
    until(&mut a, "the card", |a| waiting(a, &id));
    let node = id_ending(&tree(&a, &id), "-o0").unwrap();
    hub(&mut a, event(&id, &node, "click", Value::Null));
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    press(&mut a, &id, "-u-undo");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "one\n");
    a.shutdown();
    drop(a);

    // After a restart: Undo's state reads back, and the next messages echo what Claude got.
    let sc = scenario(vec![vec![Step::EchoPrompt]]);
    let mut a = app(&w, "echo", &sc, None);
    let out = hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    assert!(answer(&out).get("error").is_none(), "{out:?}");
    assert_eq!(row_buttons(&a, &id), ["Redo"]);
    send(&mut a, &id, "Next");
    until(&mut a, "the next reply", |a| turn_ended(a, &id, 1));
    assert_eq!(
        reply(&a, &id, 1),
        format!(
            "prompt: Note from Hideout: the user undid your edit to `{}`.\n\nNext",
            f.file_name().unwrap().to_string_lossy()
        )
    );
    send(&mut a, &id, "Again");
    until(&mut a, "the third reply", |a| turn_ended(a, &id, 2));
    assert_eq!(reply(&a, &id, 2), "prompt: Again", "the note goes once");
    let notes = lines(&a, &id)
        .into_iter()
        .filter(|l| l["kind"] == "note")
        .count();
    assert_eq!(notes, 1);
    // The page shows the user's own words only.
    assert_eq!(a.conversation(&id).unwrap().thread.turns[1].user, "Next");
    // Redo still works after the restart.
    press(&mut a, &id, "-u-redo");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "two\n");
    a.shutdown();
}

#[test]
fn an_edit_outside_the_folder_gets_no_copy_and_is_never_written() {
    let w = world("outside");
    let out_dir = w.root.join("elsewhere");
    std::fs::create_dir_all(&out_dir).unwrap();
    let f = out_dir.join("x.txt");
    std::fs::write(&f, "theirs\n").unwrap();
    let sc = scenario(vec![vec![
        ask("t-out", &f, Some("theirs\n"), "changed\n"),
        write("../elsewhere/x.txt", "changed\n"),
        done("t-out"),
    ]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Edit the other folder");
    until(&mut a, "the card", |a| waiting(a, &id));
    hub(&mut a, event(&id, "t0-0-o0", "click", Value::Null));
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    assert!(journal(&w, &id).is_empty());
    assert!(row_buttons(&a, &id).is_empty());
    assert_eq!(
        undo_line(&a, &id),
        "x.txt is outside fox den, so Hideout didn't keep a copy and can't undo this edit. Ask \
         Claude to change it back."
    );
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "changed\n");
    a.shutdown();
}

/// Every `value` and `text` the page's tree says, by node id.
fn says(n: &Value, out: &mut Vec<(String, String)>) {
    for k in ["value", "text"] {
        if let Some(s) = n["props"][k].as_str() {
            out.push((
                n["id"].as_str().unwrap_or_default().to_string(),
                s.to_string(),
            ));
        }
    }
    for c in n["children"].as_array().into_iter().flatten() {
        says(c, out);
    }
}

/// The step's line in the last tree the hub was sent for the page (not the app's own copy).
fn sent_line(out: &[Value]) -> Option<String> {
    let set = out.iter().rev().find(|m| m["method"] == "ui.child.set")?;
    let mut all = Vec::new();
    says(&set["params"]["tree"], &mut all);
    all.into_iter()
        .find(|(id, _)| id.ends_with("-u-line"))
        .map(|(_, t)| t)
}

/// (#1854) What the hub is sent after Undo and Redo, not only what the app holds: the step's
/// line and its buttons change at once, or, when the page was sent a moment ago, at the wake
/// the app asked for (`next_wake`), and the status line never says anything but the engine's
/// own state meanwhile.
#[test]
fn the_page_the_hub_is_sent_follows_undo_even_when_held_by_the_patch_rate() {
    let w = world("sentpage");
    let f = w.den.join("hello.txt");
    std::fs::write(&f, "hello\nworld\n").unwrap();
    let sc = scenario(vec![vec![
        ask("t-edit", &f, Some("world"), "there"),
        write("hello.txt", "hello\nthere\n"),
        done("t-edit"),
    ]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Change world to there");
    until(&mut a, "the card", |a| waiting(a, &id));
    hub(&mut a, event(&id, "t0-0-o0", "click", Value::Null));
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    a.flush_pages();

    for (suffix, line) in [
        (
            "-u-undo",
            "Undone. hello.txt is back to how it was before Claude's edit.",
        ),
        ("-u-redo", "Claude's edit to hello.txt is back."),
    ] {
        let node = id_ending(&tree(&a, &id), suffix).unwrap();
        let mut out = hub(&mut a, event(&id, &node, "click", Value::Null));
        if sent_line(&out).is_none() {
            // The page went a moment ago: it is held for the app's next wake, never left.
            let at = a.next_wake().expect("a held page asks for a wake");
            std::thread::sleep(at.saturating_duration_since(std::time::Instant::now()));
            a.wake(std::time::Instant::now());
            let mut s = Session::new(io::empty(), Vec::new());
            a.flush(&mut s).unwrap();
            out = sent(s.writer_mut());
        }
        assert_eq!(sent_line(&out).as_deref(), Some(line), "{suffix}");
        let set = out
            .iter()
            .rev()
            .find(|m| m["method"] == "ui.child.set")
            .unwrap();
        let mut all = Vec::new();
        says(&set["params"]["tree"], &mut all);
        assert!(
            all.iter().any(|(i, t)| i == "wb-state" && t == "Ready"),
            "{all:?}"
        );
    }
    a.shutdown();
}
