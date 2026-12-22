//! Delete forever (A3 S5) driven whole through the app, window-free and mock-only: the fake ACP
//! agent (a pinned copy, hidden in its own job) keeping its sessions where Claude Agent keeps
//! them and holding each transcript open, a recorded machine for the local route (no server,
//! no tool, no GPU), isolated stores and engine folders in scratch folders next to the test
//! binary (never %TEMP%, never a real Claude folder).
//!
//! What must hold:
//! - The row's Delete (confirmed in the hub) answers `{}`, sends `ui.child.gone` for the page
//!   and a list without the row, and the Workbench page says `Deleted "{title}"` (one stop).
//! - A live engine is ended before anything is removed: the files it holds open go.
//! - The index entry, the transcript and Undo's copies go; so does the engine's own copy:
//!   `projects\<key>` for the last conversation on a folder.
//! - A twin folder (`fox den` and `fox-den`, one key) keeps the shared project folder, its
//!   memory and its other session; only this conversation's session goes.
//! - Files in the user's folder are never touched.
//! - A copy Windows won't let go is kept recorded: the page says why with Try again, which
//!   finishes it; a cleanup still recorded at the next start is tried again then, once.
//! - A copy in a folder Hideout doesn't manage is never removed: the page offers Show folder,
//!   which opens that folder, and nothing is retried.
//! - A delete while the engine still starts waits for the start, then ends that engine and
//!   removes the session it opened.
//! - A delete while the engine closes (idle, gaming) waits for the close: nothing it still
//!   holds is left behind (review 1767 S1).
//! - Every kept line names its conversation, and says the next step that fits the reason; Try
//!   again says at once that it runs, and then how it went.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::Session;
use hideout_acp::engine::FilePin;
use hideout_acp::forget::{project_key, real_path};
use hideout_acp::scenario::{from_transcript, Scenario, Step};
use hideout_acp::{EngineSpec, Limits};
use hideout_workbench::live::Setup;
use hideout_workbench::route_local::{Held, LocalRoute, LocalSpec, Machine, Ran};
use hideout_workbench::service::{self, Engine, Service, DELETE_STATUS, PANEL};
use hideout_workbench::store::{Entry, ModelPin, Store, TitleFrom};
use hideout_workbench::{Kept, KeptAction};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const WAIT: Duration = Duration::from_secs(30);
const MODEL: &str = "qwen/qwen4-35b-a3b";
const FAKE: &str = "hideout-fake-acp.exe";
const A0_S1: &str = include_str!("../../hideout-acp/tests/a0/acp-s1.jsonl");

// ---------------------------------------------------------------------------------------------
// The machine the local route acts on: the route's model, loads and unloads recorded, no lock.

struct Fake {
    models: Mutex<Vec<Value>>,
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
// The world: a scratch root with the store, two folders whose names make one key, the engine's
// own folder and the fake agent's install.

struct World {
    root: PathBuf,
    data: PathBuf,
    den: PathBuf,
    twin: PathBuf,
    config: PathBuf,
    spec: EngineSpec,
    install: PathBuf,
}

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-delete-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn fake_exe() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let fake = exe.parent().unwrap().parent().unwrap().join(FAKE);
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
    let (data, den, twin, install) = (
        root.join("data"),
        root.join("fox den"),
        root.join("fox-den"),
        root.join("install"),
    );
    for d in [&data, &den, &twin, &install] {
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
        config: root.join("engine-config"),
        root,
        data,
        den,
        twin,
        spec,
        install,
    }
}

impl World {
    /// The engine's project folder for `folder`.
    fn project(&self, folder: &Path) -> PathBuf {
        self.config
            .join("projects")
            .join(project_key(&real_path(folder).to_string_lossy()))
    }
}

/// A0's session, keeping its sessions as Claude Agent does; every turn says one line.
fn scenario(resume_delay_ms: u64) -> Scenario {
    Scenario {
        session: from_transcript(A0_S1)[0].session.clone(),
        resume: true,
        load: true,
        close: Some("ok".into()),
        keep_sessions: true,
        resume_delay_ms,
        turns: vec![vec![Step::Update(
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Done."}}),
        )]],
        ..Scenario::default()
    }
}

type Shown = Arc<Mutex<Vec<PathBuf>>>;

/// The app on `w`'s store, its engine the fake agent playing `sc`, with engine folder
/// `config`; Show folder is recorded in the returned list.
fn app_in(w: &World, name: &str, sc: &Scenario, config: &Path) -> (Service, Shown) {
    let path = w.root.join(format!("{name}.json"));
    std::fs::write(&path, serde_json::to_string(sc).unwrap()).unwrap();
    let parent: BTreeMap<String, OsString> = ["SYSTEMROOT", "PATH"]
        .into_iter()
        .filter_map(|n| std::env::var_os(n).map(|v| (n.to_string(), v)))
        .collect();
    let setup = Setup {
        spec: w.spec.clone(),
        install: Some(w.install.clone()),
        lookup: None,
        config_dir: config.to_path_buf(),
        extra_args: vec![path.display().to_string()],
        parent: Some(Arc::new(move |n: &str| parent.get(n).cloned())),
        limits: Limits {
            call: WAIT,
            ..Limits::default()
        },
        route: Arc::new(Mutex::new(LocalRoute::new(LocalSpec::shipped()))),
        machine: Arc::new(Fake {
            models: Mutex::new(vec![json!({"key": MODEL, "size_bytes": 21u64 << 30,
                                           "loaded_instances": []})]),
        }),
        search: None,
        settings: None,
    };
    let shown: Shown = Arc::default();
    let record = shown.clone();
    let app = Service::live(
        Store::open(&w.data).0,
        Engine::claude_local(MODEL),
        "i1",
        setup,
    )
    .with_show_folder(Arc::new(move |p: &Path| {
        record.lock().unwrap().push(p.to_path_buf());
        service::Shown::Opened
    }));
    (app, shown)
}

fn app(w: &World, name: &str, sc: &Scenario) -> Service {
    app_in(w, name, sc, &w.config).0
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

fn hub(app: &mut Service, msg: Value) -> Vec<Value> {
    let mut s = Session::new(io::empty(), Vec::new());
    s.handle_line(&msg.to_string(), app).unwrap();
    app.flush(&mut s).unwrap();
    sent(s.writer_mut())
}

fn call(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params})
}

fn answer(out: &[Value]) -> &Value {
    out.iter().find(|m| m["id"] == 7).expect("an answer")
}

fn event(panel: &str, node: &str, kind: &str, value: Value) -> Value {
    call(
        "ui.event",
        json!({"panel": panel, "node": node, "kind": kind, "value": value}),
    )
}

/// A new conversation in `folder`, `text` sent, its reply ended: its id.
fn talk(app: &mut Service, folder: &Path, text: &str) -> String {
    let out = hub(
        app,
        call("ui.child.open", json!({"panel": PANEL, "new": true})),
    );
    let id = answer(&out)["result"]["child"]
        .as_str()
        .unwrap()
        .to_string();
    let panel = format!("{PANEL}.{id}");
    let out = hub(
        app,
        event(
            &panel,
            "wb-pick",
            "picked",
            json!(folder.display().to_string()),
        ),
    );
    assert!(answer(&out).get("error").is_none(), "{out:?}");
    let out = hub(app, event(&panel, "wb-composer", "submit", json!(text)));
    assert!(answer(&out).get("error").is_none(), "{out:?}");
    until(app, "the reply", |a| {
        a.conversation(&id)
            .and_then(|c| c.thread.turns.first())
            .is_some_and(|t| t.end.is_some())
    });
    id
}

fn until(app: &mut Service, what: &str, mut done: impl FnMut(&Service) -> bool) {
    let end = Instant::now() + WAIT;
    while !done(app) {
        let left = end.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "timed out waiting for {what}");
        app.pump(left);
    }
}

/// The hub's confirmed Delete on `id`'s row: what the app sent.
fn delete(app: &mut Service, id: &str) -> Vec<Value> {
    hub(
        app,
        call("ui.child.action", json!({"panel": format!("{PANEL}.{id}")})),
    )
}

fn cleaned(app: &mut Service) {
    until(app, "the cleanup", |a| !a.cleaning());
}

/// Every text and button label on the Workbench page.
fn page_words(app: &Service) -> Vec<String> {
    fn walk(n: &Value, out: &mut Vec<String>) {
        for k in ["text", "label", "value"] {
            if let Some(s) = n["props"][k].as_str() {
                out.push(s.to_string());
            }
        }
        for c in n["children"].as_array().into_iter().flatten() {
            walk(c, out);
        }
    }
    let mut out = Vec::new();
    walk(&app.page_tree(), &mut out);
    out
}

fn listed(app: &Service, id: &str) -> bool {
    app.children()
        .groups
        .iter()
        .any(|g| g.rows.iter().any(|r| r.id == id))
}

/// A conversation saved with a session but no engine running.
fn saved(w: &World, n: u8, folder: &Path, session: &str) -> Entry {
    Entry {
        id: format!("{:032x}", n),
        title: format!("Conversation {n}"),
        title_from: TitleFrom::Message,
        folder: folder.display().to_string(),
        route: "local".into(),
        engine: "claude-agent".into(),
        engine_version: "0.115.1".into(),
        model: ModelPin {
            pin: Some("default".into()),
            name: MODEL.into(),
        },
        session: Some(session.into()),
        user_mode: None,
        memory: Default::default(),
        role: None,
        ws: None,
        created: 1,
        last_active: 1 + u64::from(n),
    }
    .tap_files(w)
}

trait TapFiles {
    fn tap_files(self, w: &World) -> Self;
}

impl TapFiles for Entry {
    /// Its transcript, and the engine's copy of its session with the project's memory.
    fn tap_files(self, w: &World) -> Self {
        let t = w.data.join("transcripts");
        std::fs::create_dir_all(&t).unwrap();
        std::fs::write(
            t.join(format!("{}.jsonl", self.id)),
            "{\"dir\":\"out\",\"kind\":\"prompt\",\"text\":\"hi\"}\n",
        )
        .unwrap();
        let p = w.project(Path::new(&self.folder));
        std::fs::create_dir_all(p.join("memory")).unwrap();
        std::fs::write(p.join("memory").join("MEMORY.md"), "m\n").unwrap();
        std::fs::write(
            p.join(format!("{}.jsonl", self.session.as_deref().unwrap())),
            "{}\n",
        )
        .unwrap();
        self
    }
}

/// `path` opened the way an editor or a scanner might: read sharing only, so it can't go.
fn hold(path: &Path) -> std::fs::File {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(1);
    }
    o.open(path).unwrap()
}

// ---------------------------------------------------------------------------------------------

#[test]
fn the_last_conversation_on_a_folder_takes_everything_but_the_users_files() {
    let w = world("last");
    let mut a = app(&w, "last", &scenario(0));
    let id = talk(&mut a, &w.den, "Create hello.txt with one line.");
    assert!(a.is_live(&id), "its engine is running and holds its files");
    let session = a.store().get(&id).unwrap().session.clone().unwrap();
    let project = w.project(&w.den);
    assert!(project.join(format!("{session}.jsonl")).is_file());
    // What Claude changed in the user's folder, and Undo's copies of it.
    std::fs::write(w.den.join("hello.txt"), "hello\n").unwrap();
    let undo = w.data.join("undo").join(&id);
    std::fs::create_dir_all(undo.join("1")).unwrap();
    std::fs::write(undo.join("1").join("0.before"), "").unwrap();
    let transcript = a.store().transcript(&id);
    assert!(transcript.is_file());

    let out = delete(&mut a, &id);
    assert_eq!(answer(&out)["result"], json!({}), "{out:?}");
    let panel = format!("{PANEL}.{id}");
    assert!(
        out.iter()
            .any(|m| m["method"] == "ui.child.gone" && m["params"]["panel"] == panel.as_str()),
        "{out:?}"
    );
    let list = out
        .iter()
        .rev()
        .find(|m| m["method"] == "ui.children")
        .expect("a fresh list");
    assert!(!list.to_string().contains(&id), "the row is gone: {list}");
    assert!(a.store().get(&id).is_none(), "the index entry went at once");
    assert!(!a.is_live(&id));
    assert!(page_words(&a).contains(&"Deleted \"Create hello.txt with one line.\"".into()));
    cleaned(&mut a);
    assert!(
        !project.exists(),
        "the engine's copy went: {}",
        project.display()
    );
    assert!(!transcript.exists(), "the transcript went");
    assert!(!undo.exists(), "Undo's copies went");
    assert!(a.store().pending().is_empty());
    assert!(a.kept().is_empty());
    assert_eq!(
        std::fs::read_to_string(w.den.join("hello.txt")).unwrap(),
        "hello\n",
        "the user's files stay as they are"
    );
    // A second press (the hub's list was older) is gone all the same.
    let out = delete(&mut a, &id);
    assert_eq!(answer(&out)["result"], json!({}));
    a.shutdown();
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_twin_folder_keeps_the_shared_project_folder() {
    let w = world("twin");
    let mut a = app(&w, "twin", &scenario(0));
    let first = talk(&mut a, &w.den, "One");
    let second = talk(&mut a, &w.twin, "Two");
    let s1 = a.store().get(&first).unwrap().session.clone().unwrap();
    let s2 = a.store().get(&second).unwrap().session.clone().unwrap();
    let project = w.project(&w.den);
    assert_eq!(project, w.project(&w.twin), "one key for both folders");
    delete(&mut a, &first);
    cleaned(&mut a);
    assert!(
        !project.join(format!("{s1}.jsonl")).exists(),
        "its session went"
    );
    assert!(
        project.join(format!("{s2}.jsonl")).is_file(),
        "the twin's session stays"
    );
    assert!(project.join("memory").is_dir(), "the shared memory stays");
    assert!(a.kept().is_empty(), "nothing was kept: {:?}", a.kept());
    // The last one on that key takes the folder.
    delete(&mut a, &second);
    cleaned(&mut a);
    assert!(!project.exists());
    assert!(a.store().entries().is_empty() && a.store().pending().is_empty());
    a.shutdown();
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_busy_copy_is_kept_then_finished_by_try_again_or_the_next_start() {
    let w = world("busy");
    let s1 = "11e81f40-b87c-4e44-a0f0-26a6c530f91c";
    let s2 = "22e81f40-b87c-4e44-a0f0-26a6c530f91c";
    let (one, two) = (saved(&w, 1, &w.den, s1), saved(&w, 2, &w.root, s2));
    {
        let mut store = Store::open(&w.data).0;
        store.put(one.clone()).unwrap();
        store.put(two.clone()).unwrap();
    }
    let mut a = app(&w, "busy", &scenario(0));
    // Try again.
    let held = hold(&w.project(&w.den).join(format!("{s1}.jsonl")));
    delete(&mut a, &one.id);
    cleaned(&mut a);
    assert!(
        a.store().get(&one.id).is_none(),
        "deleted for the user all the same"
    );
    assert_eq!(a.store().pending().len(), 1, "its cleanup stays recorded");
    let (p, kept) = a.kept()[0].clone();
    assert_eq!(p.id, one.id);
    assert!(matches!(kept, Kept::Busy { .. }), "{kept:?}");
    assert_eq!(kept.action(), KeptAction::TryAgain);
    let words = page_words(&a);
    let line = "\"Conversation 1\" is deleted, but Claude's own copy of it is still on this PC: \
                a file in it is in use. Close it in other apps, then press Try again.";
    assert!(words.contains(&line.to_string()), "{words:?}");
    assert!(words.contains(&"Try again".to_string()), "{words:?}");
    let again = format!("wb-kept-{}-again", one.id);
    let tree = a.page_tree().to_string();
    assert!(
        tree.contains(&format!("\"focus_after\":\"{DELETE_STATUS}\"")),
        "{tree}"
    );
    // Try again while it is still held: said at once, then that it stayed.
    let out = hub(&mut a, event(PANEL, &again, "click", json!(null)));
    assert!(answer(&out).get("error").is_none(), "{out:?}");
    assert!(page_words(&a).contains(&"Removing Claude's copy of \"Conversation 1\"\u{2026}".into()));
    cleaned(&mut a);
    assert!(
        page_words(&a).contains(
            &"Claude's copy of \"Conversation 1\" is still on this PC. The line below says \
              what to do."
                .into()
        ),
        "{:?}",
        page_words(&a)
    );
    assert_eq!(a.kept().len(), 1);
    drop(held);
    let out = hub(&mut a, event(PANEL, &again, "click", json!(null)));
    assert!(answer(&out).get("error").is_none(), "{out:?}");
    cleaned(&mut a);
    assert!(a.kept().is_empty());
    assert!(a.store().pending().is_empty());
    assert!(!w.project(&w.den).exists());
    assert!(page_words(&a).contains(&"Claude's copy of \"Conversation 1\" is removed.".into()));
    // The next start.
    let held = hold(&w.project(&w.root).join(format!("{s2}.jsonl")));
    delete(&mut a, &two.id);
    cleaned(&mut a);
    assert_eq!(a.kept().len(), 1);
    a.shutdown();
    drop(a);
    drop(held);
    let mut b = app(&w, "busy-2", &scenario(0));
    assert_eq!(
        b.store().pending().len(),
        1,
        "still recorded after a restart"
    );
    b.retry_pending();
    cleaned(&mut b);
    // Nothing was said: it went at once.
    assert!(!page_words(&b).iter().any(|w| w.contains("Conversation 2")));
    assert!(b.store().pending().is_empty());
    assert!(!w.project(&w.root).exists());
    assert!(b.kept().is_empty(), "nothing to say: it went");
    assert!(!w
        .data
        .join("transcripts")
        .join(format!("{}.jsonl", two.id))
        .exists());
    b.shutdown();
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_folder_hideout_doesnt_manage_offers_show_folder_and_is_never_retried() {
    let w = world("notours");
    let s1 = "33e81f40-b87c-4e44-a0f0-26a6c530f91c";
    let one = saved(&w, 1, &w.den, s1);
    Store::open(&w.data).0.put(one.clone()).unwrap();
    // An engine folder given relative: never one Hideout deletes in.
    let relative = PathBuf::from("engine-config");
    let (mut a, shown) = app_in(&w, "notours", &scenario(0), &relative);
    delete(&mut a, &one.id);
    cleaned(&mut a);
    let (_, kept) = a.kept()[0].clone();
    assert_eq!(kept.action(), KeptAction::ShowFolder);
    assert!(page_words(&a).contains(&"Show folder".to_string()));
    assert!(a.store().pending().is_empty(), "trying again can't help");
    assert!(w.project(&w.den).join(format!("{s1}.jsonl")).is_file());
    let show = format!("wb-kept-{}-show", one.id);
    // Show folder leaves the keyboard on the line it is about.
    let tree = a.page_tree().to_string();
    assert!(
        tree.contains(&format!("\"focus_after\":\"wb-kept-{}\"", one.id)),
        "{tree}"
    );
    let out = hub(&mut a, event(PANEL, &show, "click", json!(null)));
    assert!(answer(&out).get("error").is_none(), "{out:?}");
    until(&mut a, "Show folder", |_| !shown.lock().unwrap().is_empty());
    assert_eq!(*shown.lock().unwrap(), vec![relative]);
    // What Explorer is asked for: a folder that's gone is said to be gone.
    assert_eq!(
        service::open_folder(&w.root.join("nothing-here")),
        service::Shown::Gone
    );
    // The rest went: the transcript.
    assert!(!a.store().transcript(&one.id).exists());
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_delete_while_its_engine_starts_waits_for_the_start() {
    let w = world("starting");
    let id = {
        let mut a = app(&w, "starting", &scenario(0));
        let id = talk(&mut a, &w.den, "One");
        a.shutdown();
        id
    };
    // After a restart Send resumes, slowly; the delete comes while it starts.
    let mut a = app(&w, "starting-2", &scenario(1500));
    let out = hub(
        &mut a,
        event(
            &format!("{PANEL}.{id}"),
            "wb-composer",
            "submit",
            json!("Two"),
        ),
    );
    assert!(answer(&out).get("error").is_none(), "{out:?}");
    assert!(a.is_live(&id));
    let out = delete(&mut a, &id);
    assert_eq!(answer(&out)["result"], json!({}));
    assert!(a.cleaning(), "it waits for the start");
    cleaned(&mut a);
    assert!(!w.project(&w.den).exists(), "the resumed session went too");
    assert!(a.store().pending().is_empty() && a.kept().is_empty());
    assert!(!listed(&a, &id));
    a.shutdown();
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_delete_while_its_engine_closes_waits_for_the_close() {
    let w = world("closing");
    let mut sc = scenario(0);
    sc.close_delay_ms = 1500;
    let mut a = app(&w, "closing", &sc);
    let id = talk(&mut a, &w.den, "One");
    assert!(w.project(&w.den).is_dir());
    // Gaming: the idle engine closes, off the loop, slowly; the delete comes meanwhile.
    a.set_reserved(true);
    assert!(!a.is_live(&id), "closing");
    let out = delete(&mut a, &id);
    assert_eq!(answer(&out)["result"], json!({}));
    assert!(a.cleaning(), "it waits for the close");
    cleaned(&mut a);
    assert!(
        a.kept().is_empty(),
        "nothing was held any more: {:?}",
        a.kept()
    );
    assert!(!w.project(&w.den).exists(), "the engine's copy went");
    assert!(a.store().pending().is_empty());
    a.shutdown();
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_draft_and_an_unknown_row_are_simply_gone() {
    let w = world("draft");
    let mut a = app(&w, "draft", &scenario(0));
    let out = hub(
        &mut a,
        call("ui.child.open", json!({"panel": PANEL, "new": true})),
    );
    let id = answer(&out)["result"]["child"]
        .as_str()
        .unwrap()
        .to_string();
    let out = delete(&mut a, &id);
    assert_eq!(answer(&out)["result"], json!({}));
    assert!(out.iter().any(|m| m["method"] == "ui.child.gone"));
    let out = delete(&mut a, "ffffffffffffffffffffffffffffffff");
    assert_eq!(answer(&out)["result"], json!({}));
    assert!(!a.cleaning());
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn every_saved_row_offers_delete_with_the_hubs_confirm() {
    let w = world("rows");
    let s1 = "44e81f40-b87c-4e44-a0f0-26a6c530f91c";
    let mut long = saved(&w, 1, &w.den, s1);
    long.title = "x".repeat(200);
    Store::open(&w.data).0.put(long).unwrap();
    let a = app(&w, "rows", &scenario(0));
    let row = a.children().groups[0].rows[0].clone();
    let action = row.action.expect("Delete on the row");
    assert_eq!(action.label, "Delete");
    assert_eq!(action.confirm, "Delete forever");
    assert!(action.ask.len() <= 240, "{}", action.ask.len());
    assert!(action.ask.starts_with("Delete \"xxx"), "{}", action.ask);
    assert!(
        action
            .ask
            .ends_with("Files Claude changed in fox den stay as they are."),
        "{}",
        action.ask
    );
    let _ = std::fs::remove_dir_all(&w.root);
}

// ---------------------------------------------------------------------------------------------
// The S5 states for the hub's render tests (hideout-shell `workbench_delete_tests.rs`), kept as
// `hideout-panels/tests/vectors/workbench-delete.json`. `HIDEOUT_BLESS=1` writes the file again;
// otherwise it must match.

const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-delete.json";

fn panel(tree: &Value) -> hideout_contract::panel::Panel {
    serde_json::from_value(json!({"id": PANEL, "slot": "page", "title": "Workbench",
        "icon": "chat", "tree": tree}))
    .unwrap()
}

#[test]
fn the_s5_states_pass_the_contract_and_are_kept() {
    let w = world("vectors");
    let s1 = "55e81f40-b87c-4e44-a0f0-26a6c530f91c";
    let s2 = "66e81f40-b87c-4e44-a0f0-26a6c530f91c";
    let mut one = saved(&w, 1, &w.den, s1);
    one.title = "Create hello.txt with one line.".into();
    let mut two = saved(&w, 2, &w.twin, s2);
    two.title = "Why does the left half stop typing after a flash?".into();
    let mut three = saved(&w, 3, &w.root, "77e81f40-b87c-4e44-a0f0-26a6c530f91c");
    three.title = "Rename the palette settings to match the docs".into();
    {
        let mut store = Store::open(&w.data).0;
        for e in [&one, &two, &three] {
            store.put(e.clone()).unwrap();
        }
    }
    let mut a = app(&w, "vectors", &scenario(0));
    let page_before_delete = a.page_tree();
    let held = hold(&w.project(&w.den).join(format!("{s1}.jsonl")));
    delete(&mut a, &one.id);
    cleaned(&mut a);
    let page_with_leftover = a.page_tree();
    a.shutdown();
    drop(a);
    // After a restart, still held: the kept line alone, no "Deleted" line above it.
    let mut c = app(&w, "vectors-3", &scenario(0));
    c.retry_pending();
    cleaned(&mut c);
    let page_kept_after_restart = c.page_tree();
    drop(held);
    hub(
        &mut c,
        event(
            PANEL,
            &format!("wb-kept-{}-again", one.id),
            "click",
            json!(null),
        ),
    );
    let page_trying_again = c.page_tree();
    cleaned(&mut c);
    let page_copy_removed = c.page_tree();
    c.shutdown();
    drop(c);
    // A copy in a folder Hideout doesn't manage.
    let (mut b, _) = app_in(&w, "vectors-2", &scenario(0), Path::new("engine-config"));
    delete(&mut b, &two.id);
    cleaned(&mut b);
    let page_kept_not_ours = b.page_tree();
    drop(b);
    // The lists name folders as the plan's examples do, not this run's scratch folders.
    let (den, twin, garden) = (
        r"C:\dev\fox den",
        r"C:\dev\fox-den",
        r"D:\notes\garden plan",
    );
    let list_of = |entries: &[(&Entry, &str)], name: &str| {
        let mut store = Store::open(&w.root.join(name)).0;
        for (e, folder) in entries {
            let mut e = (*e).clone();
            e.folder = folder.to_string();
            store.put(e).unwrap();
        }
        let s = Service::new(store, Engine::claude_local(MODEL), "i1");
        serde_json::to_value(s.children()).unwrap()
    };
    let list_with_delete = list_of(&[(&one, den), (&two, twin), (&three, garden)], "list-with");
    let list_after_delete = list_of(&[(&two, twin), (&three, garden)], "list-after");
    let list_after_not_ours = list_of(&[(&three, garden)], "list-after-two");

    let own = json!({"page_before_delete": page_before_delete,
        "page_with_leftover": page_with_leftover,
        "page_kept_after_restart": page_kept_after_restart,
        "page_trying_again": page_trying_again,
        "page_kept_not_ours": page_kept_not_ours, "page_copy_removed": page_copy_removed});
    let lists = json!({"list_with_delete": list_with_delete,
        "list_after_delete": list_after_delete, "list_after_not_ours": list_after_not_ours});
    for tree in own.as_object().unwrap().values() {
        hideout_contract::panel::validate(&panel(tree), &hideout_contract::panel::LIMITS).unwrap();
    }
    for list in lists.as_object().unwrap().values() {
        let parsed: hideout_contract::messages::UiChildren =
            serde_json::from_value(list.clone()).unwrap();
        assert_eq!(
            hideout_contract::children::accept(parsed.clone()).unwrap(),
            parsed,
            "the hub keeps the list, its actions too"
        );
    }
    let rows = &lists["list_with_delete"]["groups"][0]["rows"];
    assert_eq!(rows[0]["action"]["label"], "Delete");
    let mut kept_json =
        json!({"reply": {"panel": "none", "text": ""}, "own": own, "lists": lists, "pages": {}});
    without_folder_rows(&mut kept_json);
    let text = serde_json::to_string_pretty(&kept_json).unwrap() + "\n";
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(VECTORS);
    if std::env::var_os("HIDEOUT_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let kept = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&w.root);
    assert!(
        kept.replace("\r\n", "\n") == text,
        "{} is not what the states are now; run with HIDEOUT_BLESS=1 and review the diff",
        path.display()
    );
}

/// The page's folder rows (C4b) name this run's scratch folders, and their ids are hashes of
/// them, so they differ in every run: they are left out of the kept pages (the folder rows have
/// their own vectors, `workbench-folders.json`).
fn without_folder_rows(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Array(a) => {
            a.retain(|n| {
                let id = n["id"].as_str().unwrap_or_default();
                !(id.starts_with("wb-lc-f-") || id == "wb-lc-folders-title")
            });
            a.iter_mut().for_each(without_folder_rows);
        }
        serde_json::Value::Object(o) => o.values_mut().for_each(without_folder_rows),
        _ => {}
    }
}

/// (L3a, #2123) A delete the app ended before its cleanup finished, then a damaged main index:
/// the next start reads the `.bak`, which already holds the removal. The conversation is not
/// listed, its cleanup is retried and finishes, and no engine is started for it (a started
/// session would write its file under the engine's folder again).
#[test]
fn a_damaged_index_after_a_delete_neither_lists_it_nor_starts_its_engine() {
    let w = world("damaged");
    let s1 = "11e81f40-b87c-4e44-a0f0-26a6c530f91c";
    let one = saved(&w, 1, &w.den, s1);
    {
        let mut store = Store::open(&w.data).0;
        store.put(one.clone()).unwrap();
    }
    let mut a = app(&w, "damaged", &scenario(0));
    // The engine's copy is in use: the delete stays recorded.
    let held = hold(&w.project(&w.den).join(format!("{s1}.jsonl")));
    delete(&mut a, &one.id);
    cleaned(&mut a);
    assert_eq!(a.store().pending().len(), 1);
    a.shutdown();
    drop(a);
    drop(held);
    std::fs::write(w.data.join("conversations.json"), b"{\"version\":1,\"conv").unwrap();
    let mut b = app(&w, "damaged-2", &scenario(0));
    assert!(!listed(&b, &one.id), "the deleted chat is listed again");
    assert!(b.store().get(&one.id).is_none());
    assert_eq!(
        b.store().pending().len(),
        1,
        "its cleanup is still recorded"
    );
    b.retry_pending();
    cleaned(&mut b);
    assert!(b.store().pending().is_empty());
    // Give a wrongly started engine time to show itself: nothing opened the session again.
    b.pump(Duration::from_millis(300));
    assert!(
        !w.project(&w.den).exists(),
        "an engine opened the deleted session"
    );
    assert!(!listed(&b, &one.id));
    b.shutdown();
    let _ = std::fs::remove_dir_all(&w.root);
}
