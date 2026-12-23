//! Pictures and videos in the Workbench (G5a) driven whole through the app, window-free and
//! mock-only: results, waiting jobs and failed ones are fixtures written to scratch folders next
//! to the test binary (never %TEMP%, never `C:\AI`); the job client and the shell are fakes (a
//! recording [`Opener`]); no program, model, GPU or window is started.
//!
//! What must hold:
//! - With the shipped data (`fake_jobs = false`) and no jobs, nothing of this is drawn: the
//!   Workbench page has no section and the list no group.
//! - The list's group "Pictures and videos" is sent even with no rows (its New works on an empty
//!   PC), has at most 100 rows newest first, a mark always with its words, the hub's Delete with
//!   a question per state, and stands among the folders by its newest row; Earlier stays last.
//! - The gallery holds 24 tiles and Show more adds 24; Show and Order are choices; a video's tile
//!   is its poster, and without one only its caption; captions are the plan's words.
//! - A job's page says its state and recap in the plan's words; Delete asks first (Keep it
//!   leaves everything), Delete forever removes the file, the poster, the thumbnails and the
//!   record, then the tab closes (`ui.child.gone`); a file in use stays, with what to do.
//! - Show file, Open folder and Play refuse a path outside the outputs folder, a link, a network
//!   path and any other kind of file, and never ask the shell for them.
//! - A thumbnail goes to the hub only while the page that names it is in sight, and a tree names
//!   only what the hub has.
//! - Everything the user reads is in the app's words; every control's words are its name.
//! - A private surface (one value) has none of the controls, paths, text titles, records or
//!   caches that plan §7 forbids.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foxglove_plugin::hideout::Session;
use hideout_workbench::generate::files::{self, Opener};
use hideout_workbench::generate::page::{self, Setup};
use hideout_workbench::generate::store::{self, Detail, Job, Kind, State, Store as Jobs};
use hideout_workbench::generate::words::{self, Cause};
use hideout_workbench::generate::{FakeClient, Generate, Surface};
use hideout_workbench::service::{Engine, Service, PANEL};
use hideout_workbench::store::{Entry, ModelPin, Store, TitleFrom};
use serde_json::{json, Value};

const MODEL: &str = "qwen/qwen4-35b-a3b";
const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-generate.json";

// ---------------------------------------------------------------------------------------------
// Fixtures: a data folder, an outputs folder, pictures that are really pictures.

struct World {
    root: PathBuf,
    data: PathBuf,
    outputs: PathBuf,
}

/// Every rig's folder name, to see that no two tests share one: a shared folder is emptied by
/// whichever test starts last (a flaky failure that depends on timing).
fn only_once(name: &str) {
    static USED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut used = USED.lock().unwrap_or_else(|e| e.into_inner());
    assert!(
        !used.iter().any(|n| n == name),
        "the test folder name {name:?} is used twice"
    );
    used.push(name.to_string());
}

/// Every world's folder. A page says where the results are kept, and in these tests that is under
/// the build's target folder, whose name is the machine's and not the page's words.
static SCRATCH: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

fn keep_scratch(root: &std::path::Path) {
    let mut all = SCRATCH.lock().unwrap_or_else(|e| e.into_inner());
    all.push(root.to_path_buf());
}

/// `text` without the worlds' own folders, whole or as the list's note cuts them.
fn without_scratch(text: &str) -> String {
    let all = SCRATCH.lock().unwrap_or_else(|e| e.into_inner());
    all.iter().fold(text.to_string(), |text, root| {
        let note = words::saved_in(&files::shown_path(&root.join("outputs")));
        text.replace(&note, "Saved in <folder>")
            .replace(&files::shown_path(root), "<folder>")
    })
}

fn world(name: &str) -> World {
    only_once(name);
    let exe = std::env::current_exe().unwrap();
    let root = exe
        .parent()
        .unwrap()
        .join(format!("wbgen-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (data, outputs) = (root.join("data"), root.join("outputs"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&outputs).unwrap();
    keep_scratch(&root);
    World {
        root,
        data,
        outputs,
    }
}

impl World {
    fn gen_dir(&self) -> PathBuf {
        self.data.join("generate")
    }

    fn jobs(&self) -> Jobs {
        Jobs::open(&self.gen_dir(), true)
    }

    fn png(&self, name: &str, w: u32, h: u32, tint: u8) {
        std::fs::write(self.outputs.join(name), png(w, h, tint)).unwrap();
    }
}

fn png(w: u32, h: u32, tint: u8) -> Vec<u8> {
    let im = image::RgbImage::from_fn(w, h, |x, y| {
        image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, tint])
    });
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(im)
        .write_to(&mut io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

fn jid(n: u64) -> String {
    format!("g-{n:016x}")
}

fn job(n: u64, kind: Kind, state: State, title: &str) -> Job {
    Job {
        id: jid(n),
        kind,
        state,
        title: title.into(),
        at: 1_000_000 + n * 1_000,
        opened: false,
        width: 0,
        height: 0,
        seconds: None,
        sound: false,
        file: None,
        poster: None,
        took: None,
    }
}

fn picture(n: u64, title: &str, w: u32, h: u32) -> Job {
    Job {
        width: w,
        height: h,
        file: Some(format!("2026-12-14 10-00-{n:02} picture.png")),
        took: Some(12),
        ..job(n, Kind::Picture, State::Done, title)
    }
}

fn video(n: u64, title: &str, seconds: u32, sound: bool, poster: bool) -> Job {
    Job {
        width: 832,
        height: 480,
        seconds: Some(seconds),
        sound,
        file: Some(format!("2026-12-14 11-00-{n:02} video.mp4")),
        poster: poster.then(|| format!("2026-12-14 11-00-{n:02} poster.png")),
        took: Some(240),
        ..job(n, Kind::Video, State::Done, title)
    }
}

fn detail(job: &Job, description: &str) -> Detail {
    Detail {
        description: description.into(),
        kind: match job.kind {
            Kind::Picture => "Picture".into(),
            Kind::Video => "Video".into(),
        },
        shape: match job.width.cmp(&job.height) {
            std::cmp::Ordering::Greater => "Wide",
            std::cmp::Ordering::Less => "Tall",
            std::cmp::Ordering::Equal => "Square",
        }
        .into(),
        length: (job.kind == Kind::Video).then(|| "Medium, about 5 seconds".into()),
        quality: "Best, slower".into(),
        style: Some("Cinematic".into()),
        model: "MiniMax H3".into(),
        seed: 482_910,
        made: "2026-12-14 14:02".into(),
        ..Default::default()
    }
}

/// Writes a job's files (a picture of its size, a video's bytes and poster) and its store entry.
fn put(w: &World, jobs: &mut Jobs, j: Job) -> Job {
    let tint = (j.at / 1000 % 200) as u8;
    match (&j.kind, &j.file) {
        (Kind::Picture, Some(f)) => {
            let m = j.width.max(j.height).max(1);
            let k = |v: u32| (v * 640 / m.max(640)).max(1);
            w.png(f, k(j.width), k(j.height), tint)
        }
        (Kind::Video, Some(f)) => {
            std::fs::write(w.outputs.join(f), b"not really a video").unwrap();
            if let Some(p) = &j.poster {
                w.png(p, 640, 360, tint);
            }
        }
        _ => {}
    }
    let d = detail(&j, &format!("{}\nwith a second line", j.title));
    jobs.put(j.clone(), Some(&d)).unwrap();
    j
}

// ---------------------------------------------------------------------------------------------
// The recording shell: nothing opens.

#[derive(Clone, Default)]
struct Rec {
    calls: Arc<Mutex<Vec<(String, PathBuf)>>>,
    fail: Arc<Mutex<bool>>,
}

impl Rec {
    fn log(&self, what: &str, p: &Path) -> io::Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push((what.into(), p.to_path_buf()));
        if *self.fail.lock().unwrap() {
            Err(io::Error::other("no"))
        } else {
            Ok(())
        }
    }

    fn calls(&self) -> Vec<(String, PathBuf)> {
        self.calls.lock().unwrap().clone()
    }
}

impl Opener for Rec {
    fn show_file(&self, file: &Path) -> io::Result<()> {
        self.log("show", file)
    }
    fn open_folder(&self, folder: &Path) -> io::Result<()> {
        self.log("folder", folder)
    }
    fn play(&self, file: &Path) -> io::Result<()> {
        self.log("play", file)
    }
}

// ---------------------------------------------------------------------------------------------
// The hub, as the earlier tests have it.

struct Hub {
    s: Session<io::Empty, Vec<u8>>,
    seen: usize,
}

impl Hub {
    fn new() -> Hub {
        Hub {
            s: Session::new(io::empty(), Vec::new()),
            seen: 0,
        }
    }

    fn out(&mut self, app: &mut Service) -> Vec<Value> {
        app.flush(&mut self.s).unwrap();
        let text = String::from_utf8(self.s.writer_mut().clone()).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .skip(self.seen)
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        self.seen += lines.len();
        lines
    }

    fn send(&mut self, app: &mut Service, msg: Value) {
        app.hub_line(&mut self.s, &msg.to_string()).unwrap();
    }
}

fn call(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn note(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

fn of<'a>(out: &'a [Value], method: &str) -> Vec<&'a Value> {
    out.iter().filter(|m| m["method"] == method).collect()
}

fn reply(out: &[Value], n: u64) -> Option<Value> {
    out.iter()
        .find(|m| m["id"] == n && m.get("method").is_none())
        .cloned()
}

fn panel_of(id: &str) -> String {
    format!("{PANEL}.{id}")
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

fn ids(n: &Value, out: &mut Vec<String>) {
    out.push(n["id"].as_str().unwrap().to_string());
    for c in n["children"].as_array().into_iter().flatten() {
        ids(c, out);
    }
}

fn text_of(n: &Value, key: &str) -> String {
    n["props"][key].as_str().unwrap_or_default().to_string()
}

struct Rig {
    app: Service,
    hub: Hub,
    w: World,
    rec: Rec,
    stopped: Arc<Mutex<Vec<String>>>,
    /// Everything the app sent, in order.
    all: Vec<Value>,
}

/// An app with the world's jobs: `setup` is what the section knows of the runtime (None: the
/// shipped state).
fn rig_with(w: World, setup: Option<Setup>, surface: Surface) -> Rig {
    let rec = Rec::default();
    let fake = FakeClient::default();
    let stopped = fake.stopped.clone();
    let mut g = Generate::new(&w.gen_dir(), &w.outputs, true)
        .with_opener(Arc::new(rec.clone()))
        .with_client(Box::new(fake))
        .with_surface(surface);
    if let Some(s) = setup {
        g = g.with_setup(s);
    }
    let store = Store::open(&w.data).0;
    let app = Service::new(store, Engine::claude_local(MODEL), "i1").with_generate(g);
    Rig {
        app,
        hub: Hub::new(),
        w,
        rec,
        stopped,
        all: Vec::new(),
    }
}

fn rig(name: &str, setup: Option<Setup>, make: impl FnOnce(&World, &mut Jobs)) -> Rig {
    let w = world(name);
    let mut jobs = w.jobs();
    make(&w, &mut jobs);
    rig_with(w, setup, Surface::NORMAL)
}

impl Rig {
    /// What the app sends until nothing is being made or opened any more.
    fn settle(&mut self) -> Vec<Value> {
        let mut got = Vec::new();
        for _ in 0..200 {
            let out = self.hub.out(&mut self.app);
            let more = self.app.generate().pending();
            got.extend(out);
            if !more {
                break;
            }
            assert!(self.app.pump(Duration::from_secs(60)), "nothing came");
        }
        self.all.extend(got.clone());
        got
    }

    fn visible(&mut self) -> Vec<Value> {
        self.hub.send(
            &mut self.app,
            note("ui.visibility", json!({"panel": PANEL, "state": "visible"})),
        );
        self.settle()
    }

    fn state(&mut self, id: &str, state: &str) -> Vec<Value> {
        self.hub.send(
            &mut self.app,
            note(
                "ui.visibility",
                json!({"panel": panel_of(id), "state": state}),
            ),
        );
        self.settle()
    }

    fn event(&mut self, n: u64, panel: &str, node: &str, kind: &str, value: Value) -> Vec<Value> {
        self.hub.send(
            &mut self.app,
            call(
                n,
                "ui.event",
                json!({"panel": panel, "node": node, "kind": kind, "value": value}),
            ),
        );
        self.settle()
    }

    fn page_event(&mut self, n: u64, node: &str, kind: &str, value: Value) -> Vec<Value> {
        self.event(n, PANEL, node, kind, value)
    }

    fn job_event(&mut self, n: u64, id: &str, node: &str) -> Vec<Value> {
        self.event(n, &panel_of(id), node, "click", Value::Null)
    }

    fn open(&mut self, n: u64, id: &str) -> Value {
        self.hub.send(
            &mut self.app,
            call(n, "ui.child.open", json!({"panel": panel_of(id)})),
        );
        let out = self.settle();
        reply(&out, n).expect("an answer")
    }

    /// The last `ui.child.set` tree of job `id`, or the opened tree.
    fn last_tree(&self, id: &str) -> Value {
        let panel = panel_of(id);
        self.all
            .iter()
            .rev()
            .find(|m| m["method"] == "ui.child.set" && m["params"]["panel"] == panel)
            .map(|m| m["params"]["tree"].clone())
            .unwrap_or_else(|| panic!("no tree for {id}"))
    }

    fn list(&mut self) -> Value {
        self.app.children().tap_value()
    }

    fn group(&mut self) -> Option<Value> {
        self.list()["groups"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["id"] == "gen")
            .cloned()
    }

    fn page(&self) -> Value {
        self.app.page_tree()
    }

    fn assets(&self) -> Vec<&Value> {
        self.all
            .iter()
            .filter(|m| m["method"] == "ui.asset.put")
            .collect()
    }
}

trait TapValue {
    fn tap_value(&self) -> Value;
}

impl TapValue for hideout_contract::messages::UiChildren {
    fn tap_value(&self) -> Value {
        serde_json::to_value(self).unwrap()
    }
}

// ---------------------------------------------------------------------------------------------
// The words a user may read: no component-speak.

/// What a tree or list says to the user: the props that are words (never an id, a hash, a tone).
fn said(v: &Value, out: &mut Vec<String>) {
    const WORDS: [&str; 12] = [
        "label", "text", "value", "hint", "title", "note", "ask", "confirm", "new", "said", "send",
        "more",
    ];
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                match x {
                    Value::String(s) if WORDS.contains(&k.as_str()) => out.push(s.clone()),
                    Value::Array(a) if k == "options" => {
                        out.extend(a.iter().filter_map(|o| o.as_str().map(str::to_string)))
                    }
                    _ => said(x, out),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| said(x, out)),
        _ => {}
    }
}

const BANNED: [&str; 22] = [
    "module",
    "plugin",
    "hash",
    "grant",
    "provider",
    "runner",
    "vendor",
    "runtime",
    "comfyui",
    "workflow",
    "template",
    "node",
    "queue",
    "job",
    "lora",
    "checkpoint",
    "vram",
    "sdk",
    "acp",
    "token",
    "thicket",
    "session",
];

fn clean_words(what: &str, text: &str) {
    // The earlier conversations' own line (not new in G5a) names its source.
    let lower = without_scratch(text)
        .to_lowercase()
        .replace("asking thicket for its conversations", "");
    for banned in BANNED {
        assert!(
            !lower
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| w == banned),
            "{what}: banned word {banned:?} in {text:?} (checked as {lower:?})"
        );
    }
    assert!(
        !lower.contains("lm studio"),
        "{what}: banned words \"lm studio\" in {text:?} (checked as {lower:?})"
    );
}

#[test]
fn the_word_check_skips_the_scratch_folder_and_nothing_else() {
    // A target folder may be named anything; a long one is cut in the middle in the note.
    for root in [
        r"C:\t\job\wbgen-a-1".to_string(),
        format!(r"C:\sdk\{}\node\wbgen-b-1", "long\\".repeat(30)),
    ] {
        let root = PathBuf::from(root);
        keep_scratch(&root);
        let outputs = files::shown_path(&root.join("outputs"));
        clean_words("note", &words::saved_in(&outputs));
        clean_words("path", &words::no_explorer_folder(&outputs));
        for said in [
            format!("{} job", words::saved_in(&outputs)),
            format!("Queue: {outputs}"),
            r"Saved in C:\t\job\elsewhere".to_string(),
        ] {
            assert!(
                std::panic::catch_unwind(|| clean_words("still", &said)).is_err(),
                "{said:?}"
            );
        }
    }
}

/// A tree the hub takes, in the app's words, every control named by its visible words.
fn check_tree(what: &str, tree: &Value) {
    let panel: hideout_contract::panel::Panel = serde_json::from_value(
        json!({"id": PANEL, "slot": "page", "title": "Workbench", "icon": "chat", "tree": tree}),
    )
    .unwrap();
    hideout_contract::panel::validate(&panel, &hideout_contract::panel::LIMITS)
        .unwrap_or_else(|e| panic!("{what}: {e:?}: {tree:#}"));
    let mut w = Vec::new();
    said(tree, &mut w);
    for text in &w {
        clean_words(what, text);
    }
    fn controls(what: &str, n: &Value) {
        match n["type"].as_str().unwrap() {
            "button" => {
                assert!(n["props"].get("a11y_label").is_none(), "{what}: {n}");
                assert!(n["props"]["label"].as_str().is_some_and(|l| !l.is_empty()));
            }
            // (#1875) The count line is a status line with no label: its words are its name.
            "value" if n["id"] == page::COUNT => {
                assert!(n["props"]["live"] == true, "{what}: {n}");
                assert!(n["props"].get("label").is_none(), "{what}: {n}");
                let words: Vec<&str> = n["props"]["value"].as_str().unwrap().split(' ').collect();
                let number = |w: &str| w.parse::<usize>().is_ok();
                assert!(
                    matches!(words[..], ["Showing", a, "of", b]
                        if number(a) && b.strip_suffix('.').is_some_and(number)),
                    "{what}: {n}"
                );
            }
            "image" | "choice" | "value" => assert!(
                n["props"]["label"].as_str().is_some_and(|l| !l.is_empty()),
                "{what}: {n}"
            ),
            _ => {}
        }
        for c in n["children"].as_array().into_iter().flatten() {
            controls(what, c);
        }
    }
    controls(what, tree);
}

fn check_list(what: &str, list: &Value) {
    let parsed: hideout_contract::messages::UiChildren =
        serde_json::from_value(list.clone()).unwrap();
    let kept = hideout_contract::children::accept(parsed.clone())
        .unwrap_or_else(|e| panic!("{what}: {e:?}"));
    assert_eq!(kept, parsed, "{what}: the hub would change the list");
    let mut w = Vec::new();
    said(list, &mut w);
    for text in &w {
        clean_words(what, text);
    }
}

// ---------------------------------------------------------------------------------------------
// Off in shipped data.

#[test]
fn shipped_data_has_the_switch_off_and_nothing_is_drawn() {
    let shipped: toml::Table = toml::from_str(hideout_workbench::generate::SHIPPED).unwrap();
    assert_eq!(shipped["fake_jobs"].as_bool(), Some(false));
    // The app as it starts on a PC: no section, no group, no change to the list.
    let w = world("shipped");
    let mut app = Service::new(Store::open(&w.data).0, Engine::claude_local(MODEL), "i1");
    assert!(!app.generate().available() && !app.generate().shown());
    assert!(find(&app.page_tree(), "wb-gen").is_none());
    let list = serde_json::to_value(app.children()).unwrap();
    assert!(list["groups"].as_array().unwrap().is_empty(), "{list}");
    // And nothing was written for it: no folder, no file.
    assert!(!w.gen_dir().exists());
    let mut hub = Hub::new();
    hub.send(
        &mut app,
        note("ui.visibility", json!({"panel": PANEL, "state": "visible"})),
    );
    let out = hub.out(&mut app);
    assert!(of(&out, "ui.asset.put").is_empty());
    assert!(!w.gen_dir().exists());
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn no_runtime_and_no_jobs_draws_nothing_and_a_job_alone_draws_the_section() {
    // The runtime isn't known (the stub says no) and nothing was made.
    let mut r = rig("none", None, |_, _| {});
    assert!(find(&r.page(), "wb-gen").is_none());
    assert!(r.group().is_none());
    let _ = std::fs::remove_dir_all(&r.w.root);
    // One job is enough: the section and the group appear.
    let mut r = rig("one", None, |w, j| {
        put(w, j, picture(1, "A fox", 640, 640));
    });
    assert!(find(&r.page(), "wb-gen").is_some());
    assert!(r.group().is_some());
    let _ = std::fs::remove_dir_all(&r.w.root);
}

// ---------------------------------------------------------------------------------------------
// The list.

fn conv(n: u8, folder: &str, at: u64) -> Entry {
    Entry {
        id: format!("c{:031x}", n),
        title: format!("Conversation {n}"),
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
        memory: Default::default(),
        role: None,
        ws: None,
        created: at,
        last_active: at,
    }
}

#[test]
fn the_group_is_sent_with_no_rows_and_its_new_and_note() {
    let mut r = rig("empty", Some(Setup::Installed), |_, _| {});
    let g = r.group().expect("the group is sent");
    assert_eq!(g["title"], "Pictures and videos");
    assert_eq!(g["new"], "New picture or video");
    assert!(g["rows"].as_array().unwrap().is_empty());
    let note = g["note"].as_str().unwrap();
    assert!(note.starts_with("Saved in "), "{note}");
    assert!(note.chars().count() <= 120);
    check_list("empty", &r.list());
    // The section: its lead, New (for the group) and Open folder.
    let page = r.page();
    let sec = find(&page, "wb-gen").unwrap();
    assert_eq!(
        text_of(find(sec, "wb-gen-lead").unwrap(), "text"),
        "Make pictures and videos on this PC from a description. Nothing leaves this PC."
    );
    let new = find(sec, "wb-gen-new").unwrap();
    assert_eq!(new["props"]["label"], "New picture or video");
    assert_eq!(new["props"]["new"], true);
    assert_eq!(new["props"]["group"], "gen");
    assert_eq!(
        find(sec, "wb-gen-folder").unwrap()["props"]["label"],
        "Open folder"
    );
    assert!(find(sec, "wb-gen-grid").is_none() && find(sec, "wb-gen-view").is_none());
    check_tree("empty", &page);
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn not_set_up_says_so_with_set_up_and_has_no_group() {
    let mut r = rig("notset", Some(Setup::NotInstalled), |_, _| {});
    assert!(r.group().is_none(), "no list group");
    let page = r.page();
    let sec = find(&page, "wb-gen").unwrap();
    assert_eq!(
        text_of(find(sec, "wb-gen-setup").unwrap(), "text"),
        "Making pictures and videos isn't set up on this PC yet. Press Set up to see what it needs to download."
    );
    assert_eq!(
        find(sec, "wb-gen-setup-go").unwrap()["props"]["label"],
        "Set up\u{2026}"
    );
    assert!(find(sec, "wb-gen-new").is_none() && find(sec, "wb-gen-folder").is_none());
    check_tree("not set up", &page);
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn rows_carry_marks_with_their_words_and_a_question_per_state() {
    let mut r = rig("marks", Some(Setup::Installed), |w, j| {
        put(w, j, job(1, Kind::Picture, State::Waiting, "Waiting one"));
        put(w, j, job(2, Kind::Video, State::Making, "Making one"));
        put(w, j, job(3, Kind::Picture, State::NeedsGo, "Needs one"));
        put(
            w,
            j,
            job(
                4,
                Kind::Picture,
                State::Failed(Cause::Crashed),
                "Failed one",
            ),
        );
        put(w, j, picture(5, "Done one", 640, 640));
        let mut opened = picture(6, "Opened one", 640, 640);
        opened.opened = true;
        put(w, j, opened);
        put(w, j, job(7, Kind::Picture, State::Stopped, "Stopped one"));
        put(
            w,
            j,
            job(8, Kind::Picture, State::Cancelled, "Cancelled one"),
        );
        put(w, j, video(9, "A video", 5, true, true));
    });
    let g = r.group().unwrap();
    let rows = g["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 9);
    let row = |title: &str| rows.iter().find(|r| r["title"] == title).unwrap().clone();
    for (title, mark, said) in [
        ("Waiting one", "running", "Waiting"),
        ("Making one", "running", "Making"),
        ("Needs one", "attention", "Needs your go"),
        ("Failed one", "attention", "Didn't finish"),
        ("Done one", "ok", "Done"),
    ] {
        let r = row(title);
        assert_eq!(r["mark"], mark, "{title}");
        assert_eq!(r["said"], said, "{title}");
    }
    for title in ["Opened one", "Stopped one", "Cancelled one"] {
        let r = row(title);
        assert!(r.get("mark").is_none_or(|m| m == "none"), "{title}: {r}");
        assert!(r.get("said").is_none(), "{title}: {r}");
    }
    // Newest first.
    let order: Vec<&str> = rows.iter().map(|r| r["title"].as_str().unwrap()).collect();
    assert_eq!(order[0], "A video");
    assert_eq!(order[8], "Waiting one");
    // The hub's Delete with a question per state (S17), and its confirm's words.
    for r in rows {
        assert_eq!(r["action"]["label"], "Delete");
        assert_eq!(r["action"]["confirm"], "Delete forever");
    }
    assert_eq!(
        row("Done one")["action"]["ask"],
        "Delete \u{201c}Done one\u{201d} forever? Its picture file is removed from this PC."
    );
    assert_eq!(
        row("A video")["action"]["ask"],
        "Delete \u{201c}A video\u{201d} forever? Its video file is removed from this PC."
    );
    for t in ["Waiting one", "Making one", "Needs one"] {
        assert_eq!(
            row(t)["action"]["ask"],
            format!(
                "Delete \u{201c}{t}\u{201d} forever? Making it stops now, and nothing is saved."
            )
        );
    }
    for t in ["Failed one", "Stopped one", "Cancelled one"] {
        assert_eq!(
            row(t)["action"]["ask"],
            format!("Delete \u{201c}{t}\u{201d} forever? Nothing was saved for it.")
        );
    }
    check_list("marks", &r.list());
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn the_group_shows_at_most_100_rows_and_every_ask_fits() {
    let mut r = rig("many", Some(Setup::Installed), |w, jobs| {
        for n in 1..=120 {
            let mut j = job(n, Kind::Picture, State::Stopped, &"é".repeat(60));
            j.at = 1_000_000 + n * 10;
            put(w, jobs, j);
        }
    });
    let g = r.group().unwrap();
    assert_eq!(g["rows"].as_array().unwrap().len(), 100);
    // Newest first: the oldest 20 are left for the gallery.
    assert_eq!(g["rows"][0]["id"], jid(120));
    check_list("many", &r.list());
    for row in g["rows"].as_array().unwrap() {
        assert!(row["action"]["ask"].as_str().unwrap().len() <= 240);
    }
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn the_group_stands_among_the_folders_by_its_newest_row_and_earlier_stays_last() {
    let w = world("order");
    let mut jobs = w.jobs();
    // Newest picture at 2_000_000.
    let mut j = picture(1, "Fox", 640, 640);
    j.at = 2_000_000;
    put(&w, &mut jobs, j);
    let mut st = Store::open(&w.data).0;
    for (n, folder, at) in [
        (1u8, r"C:\dev\older", 1_000_000u64),
        (2, r"C:\dev\newer", 3_000_000),
    ] {
        st.put(conv(n, folder, at)).unwrap();
    }
    let g = Generate::new(&w.gen_dir(), &w.outputs, true).with_setup(Setup::Installed);
    let app = Service::new(st, Engine::claude_local(MODEL), "i1").with_generate(g);
    let list = serde_json::to_value(app.children()).unwrap();
    let titles: Vec<&str> = list["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["newer", "Pictures and videos", "older"]);
    check_list("order", &list);
    // With no row at all the group is after every folder with activity.
    let w2 = world("order2");
    let mut st = Store::open(&w2.data).0;
    st.put(conv(1, r"C:\dev\older", 1_000)).unwrap();
    let g = Generate::new(&w2.gen_dir(), &w2.outputs, true).with_setup(Setup::Installed);
    let app = Service::new(st, Engine::claude_local(MODEL), "i1").with_generate(g);
    let list = serde_json::to_value(app.children()).unwrap();
    let titles: Vec<&str> = list["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["older", "Pictures and videos"]);
    let _ = std::fs::remove_dir_all(&w.root);
    let _ = std::fs::remove_dir_all(&w2.root);
}

// ---------------------------------------------------------------------------------------------
// The gallery.

fn gallery(n: u64) -> impl FnOnce(&World, &mut Jobs) {
    move |w, jobs| {
        for k in 1..=n {
            let (wd, ht) = match k % 3 {
                0 => (640, 640),
                1 => (800, 450),
                _ => (450, 800),
            };
            let mut j = picture(k, &format!("Picture {k}"), wd, ht);
            j.at = 1_000_000 + k * 1_000;
            put(w, jobs, j);
        }
    }
}

fn tiles(page: &Value) -> Vec<String> {
    let grid = find(page, "wb-gen-grid").expect("a grid");
    grid["children"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row["children"].as_array().unwrap().iter())
        .map(|t| t["id"].as_str().unwrap().to_string())
        .collect()
}

/// (contract 1.49) Each tile's picture opens its own job's page, as the list row with the same
/// title does: `opens` is `child:<job id>`, of a job the list holds, in a tree the hub accepts.
#[test]
fn every_tile_picture_opens_its_own_job_page() {
    let mut r = rig("tile-opens", Some(Setup::Installed), gallery(5));
    let out = r.visible();
    let page = r.page();
    check_tree("tile-opens", &page);
    let list = of(&out, "ui.children").last().unwrap()["params"].clone();
    let rows: Vec<String> = list["groups"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["rows"].as_array().unwrap().iter())
        .map(|row| row["id"].as_str().unwrap().to_string())
        .collect();
    let shown = tiles(&page);
    assert_eq!(shown.len(), 5);
    for tile in shown {
        let img = find(&page, &format!("{tile}-img")).expect("a thumbnail");
        let job = tile.strip_prefix("wb-gen-t-").unwrap();
        assert_eq!(img["props"]["opens"], format!("child:{job}"), "{tile}");
        assert!(rows.iter().any(|r| r == job), "{job} is a row of the list");
        // The name and the words stay what they were: the title, and a caption under it.
        assert!(img["props"]["label"]
            .as_str()
            .is_some_and(|l| !l.is_empty()));
        assert!(find(&page, &format!("{tile}-cap")).is_some());
    }
    let _ = std::fs::remove_dir_all(&r.w.root);
}

/// The list holds the newest 100 jobs. A tile past them, such as an early one when the gallery
/// is oldest first, has no row to open, so it carries no `opens` (the hub would say the page is
/// gone, which is false); every tile that has `opens` names a row of the list actually sent.
#[test]
fn only_tiles_for_listed_jobs_open_a_page_in_either_order_and_after_show_more() {
    let mut r = rig("tile-opens-130", Some(Setup::Installed), gallery(130));
    let out = r.visible();
    let list = of(&out, "ui.children").last().unwrap()["params"].clone();
    let rows: Vec<String> = list["groups"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["rows"].as_array().unwrap().iter())
        .map(|row| row["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(rows.len(), 100);
    let mut n = 0;
    for (order, listed_first) in [("Newest first", true), ("Oldest first", false)] {
        n += 1;
        r.page_event(n, "wb-gen-order", "change", json!(order));
        let mut first: Option<(i32, i32)> = None;
        let last = loop {
            let (mut with, mut without) = (0_i32, 0_i32);
            r.visible();
            let page = r.page();
            check_tree("tile-opens-130", &page);
            for tile in tiles(&page) {
                let Some(img) = find(&page, &format!("{tile}-img")) else {
                    continue;
                };
                let job = tile.strip_prefix("wb-gen-t-").unwrap();
                match img["props"].get("opens") {
                    Some(o) => {
                        with += 1;
                        assert_eq!(o, &json!(format!("child:{job}")));
                        assert!(rows.iter().any(|r| r == job), "{order}: {job} not listed");
                    }
                    None => {
                        without += 1;
                        assert!(!rows.iter().any(|r| r == job), "{order}: {job} is listed");
                    }
                }
            }
            first.get_or_insert((with, without));
            if find(&page, "wb-gen-more").is_none() {
                break (with, without);
            }
            n += 1;
            r.page_event(n, "wb-gen-more", "click", Value::Null);
        };
        // The oldest 30 jobs are past the list: they lead when oldest first, and are last to
        // come with Show more when newest first. With every tile shown, 100 open a page.
        assert_eq!(last, (100, 30), "{order}");
        let (a, b) = first.unwrap();
        assert_eq!(
            (a > 0, b > 0),
            (listed_first, !listed_first),
            "{order}: first {a}, {b}"
        );
    }
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn the_gallery_holds_24_tiles_then_show_more_adds_24() {
    let mut r = rig("g30", Some(Setup::Installed), gallery(30));
    // Nothing is made or sent before the page is in sight.
    assert!(r.assets().is_empty());
    let page = r.page();
    assert_eq!(tiles(&page).len(), 24);
    r.visible();
    let page = r.page();
    let sec = find(&page, "wb-gen").unwrap();
    assert_eq!(tiles(&page).len(), 24);
    assert_eq!(
        text_of(find(sec, "wb-gen-count").unwrap(), "value"),
        "Showing 24 of 30."
    );
    let more = find(sec, "wb-gen-more").unwrap();
    assert_eq!(more["props"]["label"], "Show 6 more");
    // Every tile of the 24 has its thumbnail (256 px, an asset sent before the tree names it).
    assert_eq!(r.assets().len(), 24);
    for t in tiles(&page) {
        assert!(find(&page, &format!("{t}-img")).is_some(), "{t}");
        assert!(find(&page, &format!("{t}-cap")).is_some());
    }
    for a in r.assets() {
        let data = a["params"]["data"].as_str().unwrap();
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap();
        let im = image::load_from_memory(&bytes).unwrap();
        assert!(im.width().max(im.height()) <= 256, "a tile is 256 px");
        assert!(bytes.len() <= 180 * 1024);
    }
    check_tree("gallery", &page);
    // Show more.
    r.page_event(1, "wb-gen-more", "click", Value::Null);
    let page = r.page();
    assert_eq!(tiles(&page).len(), 30);
    assert!(find(&page, "wb-gen-more").is_none());
    assert_eq!(
        text_of(find(&page, "wb-gen-count").unwrap(), "value"),
        "Showing 30 of 30."
    );
    assert_eq!(r.assets().len(), 30);
    // Other pictures take the hub's room while the page is away: the tiles are put again.
    r.hub.send(
        &mut r.app,
        note("ui.visibility", json!({"panel": PANEL, "state": "hidden"})),
    );
    let ledger = r.app.sent_pictures();
    let other = vec![0u8; 200 * 1024];
    for n in 0..260 {
        ledger.put(&format!("{n:064x}"), "image/png", &other);
    }
    ledger.take();
    r.visible();
    assert_eq!(r.assets().len(), 60);
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn show_and_order_are_choices_and_a_kind_with_none_says_so() {
    let mut r = rig("filter", Some(Setup::Installed), |w, jobs| {
        put(w, jobs, picture(1, "Old picture", 640, 640));
        put(w, jobs, video(2, "Middle video", 5, true, true));
        put(w, jobs, picture(3, "New picture", 800, 450));
        put(w, jobs, video(4, "Silent video", 3, false, false));
    });
    r.visible();
    let page = r.page();
    let show = find(&page, "wb-gen-show").unwrap();
    assert_eq!(show["props"]["label"], "Show");
    assert_eq!(
        show["props"]["options"],
        json!(["Pictures and videos", "Pictures", "Videos"])
    );
    let order = find(&page, "wb-gen-order").unwrap();
    assert_eq!(
        order["props"]["options"],
        json!(["Newest first", "Oldest first"])
    );
    // Newest first by default.
    let t = tiles(&page);
    assert_eq!(t[0], format!("wb-gen-t-{}", jid(4)));
    assert_eq!(t[3], format!("wb-gen-t-{}", jid(1)));
    r.page_event(1, "wb-gen-order", "change", json!("Oldest first"));
    assert_eq!(tiles(&r.page())[0], format!("wb-gen-t-{}", jid(1)));
    r.page_event(2, "wb-gen-show", "change", json!("Videos"));
    let page = r.page();
    assert_eq!(
        tiles(&page),
        [jid(2), jid(4)].map(|i| format!("wb-gen-t-{i}"))
    );
    // A video's tile is its poster; without one, only its caption.
    assert!(find(&page, &format!("wb-gen-t-{}-img", jid(2))).is_some());
    assert!(find(&page, &format!("wb-gen-t-{}-img", jid(4))).is_none());
    // (contract 1.53) A tile keeps its lines close, with a picture or without.
    let tile = |n| find(&page, &format!("wb-gen-t-{}", jid(n))).unwrap()["props"]["gap"].clone();
    assert_eq!((tile(2), tile(4)), (json!("tight"), json!("tight")));
    assert_eq!(
        text_of(
            find(&page, &format!("wb-gen-t-{}-cap", jid(2))).unwrap(),
            "text"
        ),
        "Video \u{b7} 0:05 \u{b7} with sound"
    );
    assert_eq!(
        text_of(
            find(&page, &format!("wb-gen-t-{}-cap", jid(4))).unwrap(),
            "text"
        ),
        "Video \u{b7} 0:03 \u{b7} no sound"
    );
    // Captions of a picture.
    r.page_event(3, "wb-gen-show", "change", json!("Pictures"));
    let page = r.page();
    assert_eq!(
        text_of(
            find(&page, &format!("wb-gen-t-{}-cap", jid(3))).unwrap(),
            "text"
        ),
        "Picture \u{b7} 800 \u{d7} 450"
    );
    // A pick the page doesn't offer is a stale one: it is drawn again as it was.
    r.page_event(4, "wb-gen-show", "change", json!("Everything"));
    assert_eq!(tiles(&r.page()).len(), 2);
    check_tree("filter", &r.page());
    let _ = std::fs::remove_dir_all(&r.w.root);

    // Only pictures made: Show = Videos has none.
    let mut r = rig("filter2", Some(Setup::Installed), gallery(3));
    r.visible();
    r.page_event(1, "wb-gen-show", "change", json!("Videos"));
    let page = r.page();
    assert_eq!(
        text_of(find(&page, "wb-gen-empty-kind").unwrap(), "text"),
        "No videos yet."
    );
    assert!(find(&page, "wb-gen-grid").is_none() && find(&page, "wb-gen-count").is_none());
    assert!(find(&page, "wb-gen-show").is_some());
    r.page_event(2, "wb-gen-show", "change", json!("Pictures"));
    assert!(find(&r.page(), "wb-gen-grid").is_some());
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn making_now_says_phase_level_words_only() {
    let mut r = rig("now", Some(Setup::Installed), |w, jobs| {
        put(w, jobs, picture(1, "Finished", 640, 640));
        put(w, jobs, job(2, Kind::Video, State::Making, "A fox in snow"));
        put(w, jobs, job(3, Kind::Picture, State::Waiting, "Second"));
        put(w, jobs, job(4, Kind::Picture, State::Waiting, "Third"));
    });
    let now = |r: &Rig| find(&r.page(), "wb-gen-now").cloned();
    let n = now(&r).unwrap();
    assert_eq!(n["props"]["label"], "Making now");
    assert_eq!(
        n["props"]["value"],
        "\u{201c}A fox in snow\u{201d}. 2 more waiting."
    );
    assert_eq!(n["props"]["live"], true);
    // Above the buttons.
    let page = r.page();
    let mut order = Vec::new();
    ids(find(&page, "wb-gen").unwrap(), &mut order);
    let at = |id: &str| order.iter().position(|x| x == id).unwrap();
    assert!(at("wb-gen-now") < at("wb-gen-new-row"));
    // Gaming mode: the paused words, with the count of those that wait.
    r.app.set_gaming(true);
    let n = now(&r).unwrap();
    assert_eq!(
        n["props"]["value"],
        "Paused while you're gaming: 3 waiting. Making carries on by itself when Gaming mode is off in the tray menu."
    );
    assert!(words::paused(3).contains("Gaming mode is off in the tray menu"));
    assert_eq!(n["props"]["tone"], "attention");
    r.app.set_gaming(false);
    // One alone.
    let _ = std::fs::remove_dir_all(&r.w.root);
    let r = rig("now1", Some(Setup::Installed), |w, jobs| {
        put(w, jobs, job(2, Kind::Video, State::Making, "Only one"));
    });
    assert_eq!(
        now(&r).unwrap()["props"]["value"],
        "\u{201c}Only one\u{201d}."
    );
    let r2 = rig("now0", Some(Setup::Installed), gallery(2));
    assert!(now(&r2).is_none());
    let _ = std::fs::remove_dir_all(&r.w.root);
    let _ = std::fs::remove_dir_all(&r2.w.root);
}

// ---------------------------------------------------------------------------------------------
// A job's page.

fn done_rig(name: &str) -> Rig {
    rig(name, Some(Setup::Installed), |w, jobs| {
        put(w, jobs, picture(1, "A red fox", 800, 450));
        put(w, jobs, video(2, "Fox in snow", 5, true, true));
    })
}

#[test]
fn a_finished_pictures_page_has_its_state_buttons_picture_caption_and_recap() {
    let mut r = done_rig("pic");
    let id = jid(1);
    let opened = r.open(10, &id);
    let tree = opened["result"]["tree"].clone();
    assert_eq!(opened["result"]["title"], "A red fox");
    let state = find(&tree, "wb-job-state").unwrap();
    assert_eq!(state["props"]["label"], "Picture");
    assert_eq!(state["props"]["value"], "Done. Took 12 seconds.");
    assert_eq!(state["props"]["tone"], "ok");
    assert_eq!(state["props"]["live"], true);
    let buttons: Vec<String> = find(&tree, "wb-job-buttons").unwrap()["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| text_of(b, "label"))
        .collect();
    assert_eq!(buttons, ["Show file", "Delete"]);
    assert_eq!(
        text_of(find(&tree, "wb-job-cap").unwrap(), "text"),
        "Picture \u{b7} 800 \u{d7} 450"
    );
    assert!(find(&tree, "wb-job-plays").is_none());
    let recap = find(&tree, "wb-job-recap").unwrap();
    assert_eq!(
        text_of(find(recap, "wb-job-recap-title").unwrap(), "text"),
        "## What you asked for"
    );
    assert_eq!(
        text_of(find(recap, "wb-job-recap-label").unwrap(), "text"),
        "Description"
    );
    assert_eq!(
        text_of(find(recap, "wb-job-recap-text").unwrap(), "text"),
        "A red fox\nwith a second line"
    );
    assert_eq!(
        text_of(find(recap, "wb-job-recap-settings").unwrap(), "text"),
        "Picture \u{b7} Wide \u{b7} Best, slower \u{b7} Cinematic"
    );
    assert_eq!(
        text_of(find(recap, "wb-job-recap-made").unwrap(), "text"),
        "Made with MiniMax H3 \u{b7} Seed 482910 \u{b7} 2026-12-14 14:02"
    );
    let file = text_of(find(recap, "wb-job-recap-file").unwrap(), "text");
    assert!(
        file.starts_with("File: ") && file.contains("picture.png"),
        "{file}"
    );
    // The picture arrives as the thumbnail is made (512 px, an asset first): the tree set later.
    let img = find(&r.last_tree(&id), "wb-job-result")
        .cloned()
        .expect("the picture");
    assert_eq!(
        img["props"]["label"], "A red fox",
        "named by the job's title"
    );
    assert_eq!(img["props"]["aspect"], 1.7778);
    check_tree("done picture", &r.last_tree(&id));
    // Opening it marks it opened: its row loses the "Done" mark.
    let g = r.group().unwrap();
    let row = g["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == id)
        .unwrap()
        .clone();
    assert!(row.get("said").is_none(), "{row}");
    // And it is kept: a fresh app reads it opened.
    assert!(Jobs::open(&r.w.gen_dir(), true).get(&id).unwrap().opened);
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn a_finished_videos_page_has_play_first_the_poster_and_its_caption() {
    let mut r = done_rig("vid");
    let id = jid(2);
    let opened = r.open(10, &id);
    let tree = opened["result"]["tree"].clone();
    let buttons: Vec<String> = find(&tree, "wb-job-buttons").unwrap()["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| text_of(b, "label"))
        .collect();
    assert_eq!(buttons, ["Play", "Show file", "Delete"]);
    assert_eq!(
        find(&tree, "wb-job-state").unwrap()["props"]["label"],
        "Video"
    );
    assert_eq!(
        find(&tree, "wb-job-state").unwrap()["props"]["value"],
        "Done. Took 4 minutes."
    );
    assert_eq!(
        text_of(find(&tree, "wb-job-cap").unwrap(), "text"),
        "Video \u{b7} 0:05 \u{b7} with sound"
    );
    assert_eq!(
        text_of(find(&tree, "wb-job-plays").unwrap(), "text"),
        "Plays in your usual video player."
    );
    assert_eq!(
        text_of(find(&tree, "wb-job-recap-settings").unwrap(), "text"),
        "Video \u{b7} Wide \u{b7} Medium, about 5 seconds \u{b7} Best, slower \u{b7} Cinematic"
    );
    // The poster is the page's picture.
    assert!(find(&r.last_tree(&id), "wb-job-result").is_some());
    check_tree("done video", &r.last_tree(&id));
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn every_state_has_its_words_and_a_delete() {
    let causes = [
        (
            Cause::Memory { faster: true },
            "There wasn't enough graphics memory to finish it. Press Make the faster one, or press Retry to try the same again.",
        ),
        (
            Cause::Memory { faster: false },
            "There wasn't enough graphics memory to finish it. Close what else uses the graphics card, then press Retry.",
        ),
        (
            Cause::NoRoom {
                model: "MiniMax H3".into(),
                need_mib: 28_200,
                free_mib: 9_000,
            },
            "MiniMax H3 needs about 27.6 GB of graphics memory and 8.7 GB is free. Close what uses the GPU, then press Retry.",
        ),
        (
            Cause::Crashed,
            "Making it stopped unexpectedly. Press Retry. If it happens again, restart Hideout.",
        ),
        (
            Cause::Closed,
            "Hideout closed while this was being made, so it wasn't finished. Press Retry.",
        ),
        (
            Cause::DriveFull { drive: "C:".into() },
            "There isn't enough free space on C: to save it. Free some space, then press Retry.",
        ),
        (
            Cause::NotSaved {
                folder: "C:\\AI".into(),
            },
            "It was made, but it couldn't be saved in C:\\AI. Check that the drive has space and the folder can be written to, then press Retry.",
        ),
        (
            Cause::ModelGone {
                model: "MiniMax H3".into(),
            },
            "MiniMax H3 isn't on this PC any more. Get it under Models on the Workbench page, then press Retry.",
        ),
        (
            Cause::NotSetUp,
            "Making pictures and videos isn't set up on this PC yet. Press Set up to see what it needs to download.",
        ),
        (
            Cause::Age,
            "This can't be made: the description reads as sexual content with someone under 18. Change the description, then press Make it.",
        ),
    ];
    let mut r = rig("states", Some(Setup::Installed), |w, jobs| {
        for (n, (cause, _)) in causes.iter().enumerate() {
            put(
                w,
                jobs,
                job(
                    10 + n as u64,
                    Kind::Picture,
                    State::Failed(cause.clone()),
                    "Failed",
                ),
            );
        }
        put(w, jobs, job(30, Kind::Picture, State::Stopped, "Stopped"));
        put(w, jobs, job(31, Kind::Video, State::Cancelled, "Cancelled"));
        put(w, jobs, job(32, Kind::Picture, State::Waiting, "Waiting"));
        put(w, jobs, job(33, Kind::Video, State::Making, "Making"));
        put(w, jobs, job(34, Kind::Picture, State::NeedsGo, "Needs"));
    });
    let state = |r: &mut Rig, n: u64| {
        let t = r.open(100 + n, &jid(n))["result"]["tree"].clone();
        let s = find(&t, "wb-job-state").unwrap().clone();
        let buttons: Vec<String> = find(&t, "wb-job-buttons").unwrap()["children"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| text_of(b, "label"))
            .collect();
        check_tree(&format!("job {n}"), &t);
        (
            s["props"]["value"].as_str().unwrap().to_string(),
            s["props"]["tone"].as_str().unwrap().to_string(),
            buttons,
        )
    };
    for (n, (_, words)) in causes.iter().enumerate() {
        let (v, tone, buttons) = state(&mut r, 10 + n as u64);
        assert_eq!(&v, words);
        assert_eq!(tone, "attention");
        assert_eq!(buttons, ["Delete"]);
    }
    assert_eq!(
        state(&mut r, 30),
        (
            "Stopped. Nothing was saved.".into(),
            "off".into(),
            vec!["Delete".into()]
        )
    );
    assert_eq!(
        state(&mut r, 31),
        (
            "Cancelled before it started.".into(),
            "off".into(),
            vec!["Delete".into()]
        )
    );
    assert_eq!(state(&mut r, 32).0, "Waiting");
    assert_eq!(state(&mut r, 33).0, "Making");
    assert_eq!(
        state(&mut r, 34),
        (
            "Needs your go".into(),
            "attention".into(),
            vec!["Delete".into()]
        )
    );
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn a_file_that_is_gone_says_so_and_a_picture_that_cannot_be_shown_says_so() {
    let mut r = done_rig("gone");
    std::fs::remove_file(r.w.outputs.join(picture(1, "", 1, 1).file.unwrap())).unwrap();
    let t = r.open(10, &jid(1))["result"]["tree"].clone();
    let s = find(&t, "wb-job-state").unwrap();
    let folder = r.w.outputs.display().to_string();
    assert_eq!(
        s["props"]["value"],
        format!("Its file isn't in {folder} any more. It may have been moved or deleted outside Hideout. Press Delete to take it off the list.")
    );
    let buttons: Vec<String> = find(&t, "wb-job-buttons").unwrap()["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| text_of(b, "label"))
        .collect();
    assert_eq!(buttons, ["Delete"]);
    assert!(find(&r.last_tree(&jid(1)), "wb-job-result").is_none());
    let _ = std::fs::remove_dir_all(&r.w.root);

    // A picture file that is not a picture: the existing "can't be shown here" line.
    let mut r = done_rig("unshown");
    std::fs::write(
        r.w.outputs.join(picture(1, "", 1, 1).file.unwrap()),
        b"this is not a picture",
    )
    .unwrap();
    r.open(10, &jid(1));
    let t = r.last_tree(&jid(1));
    assert_eq!(
        text_of(find(&t, "wb-job-unshown").unwrap(), "text"),
        "A red fox can't be shown here. Press Show file to see it in File Explorer."
    );
    assert!(find(&t, "wb-job-result").is_none());
    let buttons: Vec<String> = find(&t, "wb-job-buttons").unwrap()["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| text_of(b, "label"))
        .collect();
    assert_eq!(buttons, ["Show file", "Delete"]);
    let _ = std::fs::remove_dir_all(&r.w.root);
}

// ---------------------------------------------------------------------------------------------
// Delete.

#[test]
fn delete_on_the_page_asks_first_and_keep_it_leaves_everything() {
    let mut r = done_rig("keep");
    let id = jid(1);
    r.open(10, &id);
    let file = r.w.outputs.join(picture(1, "", 1, 1).file.unwrap());
    r.job_event(11, &id, "wb-job-delete");
    let t = r.last_tree(&id);
    let confirm = find(&t, "wb-job-confirm").expect("the question");
    assert_eq!(
        find(confirm, "wb-job-confirm-line").unwrap()["props"]["value"],
        "Delete \u{201c}A red fox\u{201d} forever? Its picture file is removed from this PC."
    );
    assert_eq!(
        find(confirm, "wb-job-confirm-line").unwrap()["props"]["live"],
        true
    );
    let buttons: Vec<String> = find(confirm, "wb-job-confirm-buttons").unwrap()["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| text_of(b, "label"))
        .collect();
    assert_eq!(buttons, ["Delete forever", "Keep it"]);
    check_tree("confirm", &t);
    // Nothing was removed.
    assert!(file.exists());
    r.job_event(12, &id, "wb-job-keep");
    assert!(find(&r.last_tree(&id), "wb-job-confirm").is_none());
    assert!(file.exists() && r.w.jobs().get(&id).is_some());
    assert!(of(&r.all, "ui.child.gone").is_empty());
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn delete_forever_removes_the_file_the_poster_the_thumbnails_and_the_record() {
    let mut r = done_rig("forever");
    r.visible();
    let id = jid(2);
    r.open(10, &id);
    let j = r.w.jobs().get(&id).unwrap().clone();
    let (file, poster) = (
        r.w.outputs.join(j.file.as_ref().unwrap()),
        r.w.outputs.join(j.poster.as_ref().unwrap()),
    );
    let record = r.w.gen_dir().join("jobs").join(format!("{id}.json"));
    let thumbs = r.w.gen_dir().join("thumbs");
    let cached = |id: &str| {
        std::fs::read_dir(&thumbs)
            .map(|d| {
                d.flatten()
                    .filter(|e| e.file_name().to_string_lossy().starts_with(id))
                    .count()
            })
            .unwrap_or(0)
    };
    assert!(file.exists() && poster.exists() && record.exists());
    assert_eq!(
        cached(&id),
        2,
        "a tile's and the page's thumbnail are cached"
    );
    assert_eq!(cached(&jid(1)), 1);
    r.job_event(11, &id, "wb-job-delete");
    let out = r.job_event(12, &id, "wb-job-confirm-yes");
    assert_eq!(reply(&out, 12).unwrap()["result"], json!({}));
    assert!(!file.exists() && !poster.exists() && !record.exists());
    assert_eq!(cached(&id), 0, "the thumbnails go too");
    assert_eq!(cached(&jid(1)), 1, "another job's stay");
    assert!(Jobs::open(&r.w.gen_dir(), true).get(&id).is_none());
    // The tab closes, the list is sent again without it, and the other job is untouched.
    let gone: Vec<_> = of(&out, "ui.child.gone");
    assert_eq!(gone.len(), 1);
    assert_eq!(gone[0]["params"]["panel"], panel_of(&id));
    let list = of(&out, "ui.children").last().unwrap()["params"].clone();
    let g = list["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == "gen")
        .unwrap()
        .clone();
    assert_eq!(g["rows"].as_array().unwrap().len(), 1);
    assert!(r
        .w
        .outputs
        .join(picture(1, "", 1, 1).file.unwrap())
        .exists());
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn deleting_a_job_being_made_stops_it_first() {
    let mut r = rig("stop", Some(Setup::Installed), |w, jobs| {
        put(w, jobs, job(1, Kind::Video, State::Making, "Making"));
    });
    let id = jid(1);
    r.open(10, &id);
    r.job_event(11, &id, "wb-job-delete");
    let t = r.last_tree(&id);
    assert_eq!(
        find(&t, "wb-job-confirm-line").unwrap()["props"]["value"],
        "Delete \u{201c}Making\u{201d} forever? Making it stops now, and nothing is saved."
    );
    assert!(r.stopped.lock().unwrap().is_empty());
    let out = r.job_event(12, &id, "wb-job-confirm-yes");
    assert_eq!(reply(&out, 12).unwrap()["result"], json!({}));
    assert_eq!(*r.stopped.lock().unwrap(), [id]);
    let _ = std::fs::remove_dir_all(&r.w.root);
}

/// Holds `path` open with no sharing, as another program playing it would.
#[cfg(windows)]
fn hold(path: &Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .unwrap()
}

#[cfg(windows)]
#[test]
fn a_file_in_use_stays_and_says_what_to_do_on_the_page_and_the_row() {
    let mut r = done_rig("inuse");
    let id = jid(1);
    r.open(10, &id);
    let file = r.w.outputs.join(picture(1, "", 1, 1).file.unwrap());
    let held = hold(&file);
    // The page.
    r.job_event(11, &id, "wb-job-delete");
    let out = r.job_event(12, &id, "wb-job-confirm-yes");
    assert!(reply(&out, 12).unwrap().get("error").is_none());
    let t = r.last_tree(&id);
    assert_eq!(
        find(&t, "wb-job-said").unwrap()["props"]["value"],
        "Its file is open in another app. Close it, then press Delete again."
    );
    assert!(find(&t, "wb-job-confirm").is_none());
    assert!(of(&r.all, "ui.child.gone").is_empty());
    assert!(
        file.exists() && r.w.jobs().get(&id).is_some(),
        "nothing was removed"
    );
    // The row: a refusal of at most 64 bytes that says what to do.
    r.hub.send(
        &mut r.app,
        call(13, "ui.child.action", json!({"panel": panel_of(&id)})),
    );
    let out = r.settle();
    let err = reply(&out, 13).unwrap()["error"].clone();
    let reason = err["data"]["reason"].as_str().unwrap();
    assert_eq!(
        reason,
        "Its file is open in another app. Close it, then press Delete."
    );
    assert!(reason.len() <= 64, "{}", reason.len());
    assert!(file.exists());
    // Closed elsewhere: the same press now deletes it.
    drop(held);
    r.hub.send(
        &mut r.app,
        call(14, "ui.child.action", json!({"panel": panel_of(&id)})),
    );
    let out = r.settle();
    assert_eq!(reply(&out, 14).unwrap()["result"], json!({}));
    assert!(!file.exists());
    assert_eq!(of(&out, "ui.child.gone").len(), 1);
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn the_rows_delete_answers_empty_and_a_job_already_gone_closes_its_tabs() {
    let mut r = done_rig("row");
    let id = jid(1);
    r.hub.send(
        &mut r.app,
        call(10, "ui.child.action", json!({"panel": panel_of(&id)})),
    );
    let out = r.settle();
    assert_eq!(reply(&out, 10).unwrap()["result"], json!({}));
    assert_eq!(of(&out, "ui.child.gone").len(), 1);
    // A second press (another way it went): the same answer and the tabs close all the same.
    r.hub.send(
        &mut r.app,
        call(11, "ui.child.action", json!({"panel": panel_of(&id)})),
    );
    let out = r.settle();
    assert_eq!(reply(&out, 11).unwrap()["result"], json!({}));
    // A page opened for a job that is not there is gone for good.
    r.hub.send(
        &mut r.app,
        call(12, "ui.child.open", json!({"panel": panel_of(&id)})),
    );
    let out = r.settle();
    assert_eq!(reply(&out, 12).unwrap()["error"]["data"]["id"], "ui.gone");
    assert!(!of(&out, "ui.child.gone").is_empty());
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn a_read_only_store_refuses_a_delete_with_what_to_do() {
    let w = world("ro");
    let mut jobs = w.jobs();
    put(&w, &mut jobs, picture(1, "A fox", 640, 640));
    // The conversation store says it may not write (another Workbench holds it).
    let g = Generate::new(&w.gen_dir(), &w.outputs, false).with_setup(Setup::Installed);
    let app =
        Service::new(Store::open(&w.data).0, Engine::claude_local(MODEL), "i1").with_generate(g);
    let mut r = Rig {
        app,
        hub: Hub::new(),
        w,
        rec: Rec::default(),
        stopped: Arc::default(),
        all: Vec::new(),
    };
    r.hub.send(
        &mut r.app,
        call(10, "ui.child.action", json!({"panel": panel_of(&jid(1))})),
    );
    let out = r.settle();
    let err = reply(&out, 10).unwrap()["error"].clone();
    assert_eq!(
        err["data"]["reason"],
        "Couldn't delete it. Press Delete again."
    );
    assert!(err["data"]["reason"].as_str().unwrap().len() <= 64);
    assert!(r
        .w
        .outputs
        .join(picture(1, "", 1, 1).file.unwrap())
        .exists());
    let _ = std::fs::remove_dir_all(&r.w.root);
}

// ---------------------------------------------------------------------------------------------
// Opening files: checked first, and the shell is never asked for a path that fails.

#[test]
fn show_file_open_folder_and_play_go_to_the_shell_after_the_checks() {
    let mut r = done_rig("opens");
    let id = jid(2);
    r.open(10, &id);
    r.job_event(11, &id, "wb-job-play");
    r.job_event(12, &id, "wb-job-show");
    let j = r.w.jobs().get(&id).unwrap().clone();
    let file = r.w.outputs.join(j.file.as_ref().unwrap());
    assert_eq!(
        r.rec.calls(),
        [
            ("play".to_string(), file.clone()),
            ("show".to_string(), file)
        ]
    );
    // Open folder: made if it is missing, then asked for.
    std::fs::remove_dir_all(&r.w.outputs).ok();
    r.visible();
    r.page_event(13, "wb-gen-folder", "click", Value::Null);
    assert!(r.w.outputs.is_dir());
    assert_eq!(
        r.rec.calls().last().unwrap(),
        &("folder".to_string(), r.w.outputs.clone())
    );
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn a_shell_that_cannot_open_says_where_the_file_is() {
    let mut r = done_rig("openfail");
    r.visible();
    *r.rec.fail.lock().unwrap() = true;
    let folder = r.w.outputs.display().to_string();
    r.page_event(10, "wb-gen-folder", "click", Value::Null);
    assert_eq!(
        find(&r.page(), "wb-gen-said").unwrap()["props"]["value"],
        format!("Couldn't open File Explorer. Your pictures and videos are in {folder}.")
    );
    // The next press that works clears it.
    *r.rec.fail.lock().unwrap() = false;
    r.page_event(11, "wb-gen-folder", "click", Value::Null);
    assert!(find(&r.page(), "wb-gen-said").is_none());
    let id = jid(2);
    r.open(12, &id);
    *r.rec.fail.lock().unwrap() = true;
    r.job_event(13, &id, "wb-job-show");
    let file =
        r.w.outputs
            .join(r.w.jobs().get(&id).unwrap().file.as_ref().unwrap());
    assert_eq!(
        find(&r.last_tree(&id), "wb-job-said").unwrap()["props"]["value"],
        format!(
            "Couldn't open File Explorer. The file is at {}.",
            files::shown_path(&file)
        )
    );
    r.job_event(14, &id, "wb-job-play");
    assert_eq!(
        find(&r.last_tree(&id), "wb-job-said").unwrap()["props"]["value"],
        format!(
            "Couldn't open a video player. The video is at {}. Press Show file to find it.",
            files::shown_path(&file)
        )
    );
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn a_path_outside_the_outputs_folder_a_link_or_the_wrong_kind_never_reaches_the_shell() {
    let w = world("refuse");
    let rec = Rec::default();
    let root = &w.outputs;
    // A real video, and a file in a folder under the outputs, and one beside it.
    std::fs::write(root.join("ok.mp4"), b"v").unwrap();
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("sub").join("deep.mp4"), b"v").unwrap();
    std::fs::write(root.join("program.exe"), b"MZ").unwrap();
    std::fs::write(root.join("notes.txt"), b"hi").unwrap();
    std::fs::write(root.join("pic.png"), png(10, 10, 1)).unwrap();
    let outside = w.root.join("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("out.mp4"), b"v").unwrap();
    // Allowed.
    assert_eq!(
        files::open(&rec, files::Open::Play, root, Some("ok.mp4")),
        files::Outcome::Opened
    );
    assert_eq!(
        files::open(&rec, files::Open::ShowFile, root, Some("pic.png")),
        files::Outcome::Opened
    );
    assert_eq!(rec.calls().len(), 2);
    let before = rec.calls().len();
    for (what, name) in [
        // Not a name: a folder, a way out, a drive, a network path, a stream, a device.
        (files::Open::Play, "sub\\deep.mp4"),
        (files::Open::Play, "..\\elsewhere\\out.mp4"),
        (files::Open::Play, "C:\\Windows\\notepad.exe"),
        (files::Open::Play, "\\\\server\\share\\v.mp4"),
        (files::Open::Play, "ok.mp4:stream"),
        (files::Open::Play, "NUL.mp4"),
        (files::Open::ShowFile, "..\\elsewhere\\out.mp4"),
        // The wrong kind: Play never starts anything but a video, Show file never a program's
        // folder entry that isn't one of ours.
        (files::Open::Play, "program.exe"),
        (files::Open::Play, "notes.txt"),
        (files::Open::Play, "pic.png"),
        (files::Open::ShowFile, "program.exe"),
        (files::Open::ShowFile, "notes.txt"),
        // Not there.
        (files::Open::Play, "missing.mp4"),
    ] {
        assert_eq!(
            files::open(&rec, what, root, Some(name)),
            files::Outcome::Refused,
            "{name}"
        );
    }
    // No name at all.
    assert_eq!(
        files::open(&rec, files::Open::Play, root, None),
        files::Outcome::Refused
    );
    assert_eq!(rec.calls().len(), before, "the shell was never asked");
    // An outputs folder that is not a plain local folder on a fixed drive: no folder is made or
    // opened for it.
    for bad in [
        PathBuf::from("relative\\outputs"),
        PathBuf::from("C:\\"),
        PathBuf::from("\\\\server\\share\\outputs"),
        PathBuf::from("C:\\a\\..\\b"),
    ] {
        assert_eq!(
            files::open(&rec, files::Open::Folder, &bad, None),
            files::Outcome::Refused,
            "{bad:?}"
        );
        assert_eq!(
            files::open(&rec, files::Open::Play, &bad, Some("x.mp4")),
            files::Outcome::Refused
        );
    }
    assert_eq!(rec.calls().len(), before);
    let _ = std::fs::remove_dir_all(&w.root);
}

#[cfg(windows)]
#[test]
fn a_link_in_the_outputs_folder_is_never_opened() {
    let w = world("link");
    let rec = Rec::default();
    let target = w.root.join("secret.mp4");
    std::fs::write(&target, b"v").unwrap();
    // A directory junction named like a video would need privileges; a hard link doesn't.
    let link = w.outputs.join("linked.mp4");
    std::fs::hard_link(&target, &link).unwrap();
    assert_eq!(
        files::open(&rec, files::Open::Play, &w.outputs, Some("linked.mp4")),
        files::Outcome::Refused,
        "a file with two names"
    );
    // An outputs folder that is a junction to somewhere else.
    let real = w.root.join("real");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join("a.mp4"), b"v").unwrap();
    let junction = w.root.join("junction");
    let made = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(&junction)
        .arg(&real)
        .creation_flags_hidden()
        .output();
    if made.is_ok_and(|o| o.status.success()) {
        assert_eq!(
            files::open(&rec, files::Open::Play, &junction, Some("a.mp4")),
            files::Outcome::Refused,
            "a junction on the way"
        );
        assert_eq!(
            files::open(&rec, files::Open::Folder, &junction, None),
            files::Outcome::Refused
        );
    }
    assert!(rec.calls().is_empty(), "{:?}", rec.calls());
    let _ = std::fs::remove_dir_all(&w.root);
}

#[cfg(windows)]
trait Hidden {
    fn creation_flags_hidden(&mut self) -> &mut Self;
}

#[cfg(windows)]
impl Hidden for std::process::Command {
    fn creation_flags_hidden(&mut self) -> &mut Self {
        use std::os::windows::process::CommandExt;
        self.creation_flags(0x0800_0000)
    }
}

#[test]
fn the_job_store_names_files_never_paths() {
    for good in ["2026-12-14 14-02-11 video.mp4", "a.png"] {
        assert!(store::file_name_ok(good), "{good}");
    }
    for bad in [
        "",
        "..",
        "a\\b.png",
        "a/b.png",
        "C:x.png",
        "x.png:s",
        ".hidden.png",
        "x.png.",
        "a|b.png",
        "a\u{7}.png",
    ] {
        assert!(!store::file_name_ok(bad), "{bad:?}");
    }
    assert!(store::id_ok(&jid(7)) && !store::id_ok("g-xyz") && !store::id_ok(&"a".repeat(32)));
    // A job whose file name is a path is read without it.
    let w = world("names");
    std::fs::create_dir_all(w.gen_dir()).unwrap();
    let bad = json!({"version": 1, "jobs": [
        {"id": jid(1), "kind": "picture", "state": "done", "title": "A", "file": "..\\..\\x.png"},
        {"id": jid(2), "kind": "picture", "state": "done", "title": "B", "file": "ok.png"}]});
    std::fs::write(w.gen_dir().join("jobs.json"), bad.to_string()).unwrap();
    let s = w.jobs();
    assert_eq!(s.get(&jid(1)).unwrap().file, None);
    assert_eq!(s.get(&jid(2)).unwrap().file.as_deref(), Some("ok.png"));
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn the_job_store_is_read_with_care() {
    let w = world("store");
    let dir = w.gen_dir();
    std::fs::create_dir_all(&dir).unwrap();
    // No file: no jobs, nothing created.
    let s = Jobs::open(&dir, true);
    assert!(s.jobs().is_empty() && !dir.join("jobs.json").exists());
    // One bad entry drops only itself, and a repeated id.
    let doc = json!({"version": 1, "jobs": [
        {"id": jid(1), "kind": "picture", "state": "done", "title": "A\nB", "at": 5},
        {"id": jid(1), "kind": "picture", "state": "done", "title": "again"},
        {"id": "nope", "kind": "picture", "state": "done", "title": "x"},
        {"id": jid(2), "kind": "weird", "state": "done", "title": "x"},
        {"id": jid(3), "kind": "video", "state": "failed", "title": "x"},
        {"id": jid(4), "kind": "video", "state": "failed", "title": "x", "cause": {"why": "other"}}]});
    std::fs::write(dir.join("jobs.json"), doc.to_string()).unwrap();
    let s = Jobs::open(&dir, true);
    assert_eq!(s.jobs().len(), 1);
    assert_eq!(s.jobs()[0].title, "A\\u{000A}B");
    assert_eq!(s.opened().dropped, 5);
    // A title is cut to 60 characters.
    let long = json!({"version": 1, "jobs": [
        {"id": jid(1), "kind": "picture", "state": "stopped", "title": "x".repeat(200)}]});
    std::fs::write(dir.join("jobs.json"), long.to_string()).unwrap();
    assert_eq!(Jobs::open(&dir, true).jobs()[0].title.chars().count(), 60);
    // Not an index at all: set aside as .bad (ours), and the store is empty and writable.
    std::fs::write(dir.join("jobs.json"), b"this is not json").unwrap();
    let s = Jobs::open(&dir, true);
    assert!(s.jobs().is_empty());
    assert!(dir.join("jobs.json.bad").is_file() && !dir.join("jobs.json").exists());
    // Too big is not read.
    std::fs::write(
        dir.join("jobs.json"),
        vec![b' '; (store::MAX_BYTES + 1) as usize],
    )
    .unwrap();
    assert!(Jobs::open(&dir, true).jobs().is_empty());
    assert!(dir.join("jobs.json.bad").is_file());
    // A read-only reader never sets anything aside.
    std::fs::write(dir.join("jobs.json"), b"nope").unwrap();
    let _ = Jobs::open(&dir, false);
    assert!(dir.join("jobs.json").is_file());
    // A newer index is left alone and never written.
    std::fs::write(
        dir.join("jobs.json"),
        json!({"version": 9, "jobs": []}).to_string(),
    )
    .unwrap();
    let s = Jobs::open(&dir, true);
    assert!(s.opened().newer && !s.writable());
    assert!(s.save().is_err());
    assert_eq!(
        std::fs::read_to_string(dir.join("jobs.json")).unwrap(),
        json!({"version": 9, "jobs": []}).to_string()
    );
    let _ = std::fs::remove_dir_all(&w.root);
}

// ---------------------------------------------------------------------------------------------
// Assets: only while in sight, and a tree names only what the hub has.

#[test]
fn a_thumbnail_goes_to_the_hub_only_while_the_page_is_in_sight() {
    let mut r = rig("sight", Some(Setup::Installed), gallery(3));
    // Never in sight yet: nothing is made, nothing is sent, the tiles are captions.
    let out = r.settle();
    assert!(of(&out, "ui.asset.put").is_empty());
    assert!(find(&r.page(), &format!("wb-gen-t-{}-img", jid(3))).is_none());
    // In sight: made, put on the hub, and only then named by the tree.
    r.visible();
    assert_eq!(r.assets().len(), 3);
    let first_asset = r
        .all
        .iter()
        .position(|m| m["method"] == "ui.asset.put")
        .unwrap();
    let register = r
        .all
        .iter()
        .rposition(|m| m["method"] == "ui.register")
        .unwrap();
    assert!(
        first_asset < register,
        "assets come before the page that names them"
    );
    for t in tiles(&r.page()) {
        assert!(find(&r.page(), &format!("{t}-img")).is_some());
    }
    // Hidden, and a new view needs thumbnails: they are made and kept, and not sent.
    r.hub.send(
        &mut r.app,
        note("ui.visibility", json!({"panel": PANEL, "state": "hidden"})),
    );
    r.settle();
    let sent = r.assets().len();
    let w = &r.w;
    let mut jobs = w.jobs();
    let extra = put(w, &mut jobs, picture(4, "Fourth", 640, 640));
    // A new job arrives while hidden (the app reads the store when asked; here, a fresh app).
    let g = Generate::new(&w.gen_dir(), &w.outputs, true).with_setup(Setup::Installed);
    let mut app =
        Service::new(Store::open(&w.data).0, Engine::claude_local(MODEL), "i1").with_generate(g);
    let mut hub = Hub::new();
    let out = hub.out(&mut app);
    assert!(
        of(&out, "ui.asset.put").is_empty(),
        "hidden: nothing is sent"
    );
    assert_eq!(app.generate().store().jobs().len(), 4);
    assert!(extra.file.is_some());
    assert_eq!(sent, 3);
    // Back in sight: the missing ones go.
    hub.send(
        &mut app,
        note("ui.visibility", json!({"panel": PANEL, "state": "visible"})),
    );
    let mut puts = 0;
    for _ in 0..50 {
        puts += of(&hub.out(&mut app), "ui.asset.put").len();
        if !app.generate().pending() {
            break;
        }
        assert!(app.pump(Duration::from_secs(60)));
    }
    puts += of(&hub.out(&mut app), "ui.asset.put").len();
    assert_eq!(puts, 4);
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn a_thumbnail_made_after_the_page_went_out_of_sight_waits_to_be_sent() {
    let mut r = rig("late", Some(Setup::Installed), gallery(3));
    // In sight, then out of sight again before the pictures are made.
    r.hub.send(
        &mut r.app,
        note("ui.visibility", json!({"panel": PANEL, "state": "visible"})),
    );
    r.hub.send(
        &mut r.app,
        note("ui.visibility", json!({"panel": PANEL, "state": "hidden"})),
    );
    let out = r.settle();
    assert!(
        of(&out, "ui.asset.put").is_empty(),
        "nothing is sent while hidden"
    );
    assert!(r.assets().is_empty());
    // Back in sight: they go (made already, or made now).
    r.visible();
    assert_eq!(r.assets().len(), 3);
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn an_unknown_length_or_time_is_left_out_never_shown_as_a_number() {
    assert_eq!(words::video_caption(None, true), "Video \u{b7} with sound");
    assert_eq!(words::video_caption(None, false), "Video \u{b7} no sound");
    assert_eq!(
        words::video_caption(Some(0), false),
        "Video \u{b7} 0:00 \u{b7} no sound"
    );
    assert_eq!(words::done(None), "Done.");
    assert_eq!(words::done(Some(1)), "Done. Took 1 second.");
    let mut r = rig("unknown", Some(Setup::Installed), |w, jobs| {
        let mut v = video(1, "No length", 5, true, true);
        v.seconds = None;
        v.took = None;
        put(w, jobs, v);
    });
    let t = r.open(10, &jid(1))["result"]["tree"].clone();
    assert_eq!(
        text_of(find(&t, "wb-job-cap").unwrap(), "text"),
        "Video \u{b7} with sound"
    );
    assert_eq!(find(&t, "wb-job-state").unwrap()["props"]["value"], "Done.");
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn the_question_and_the_answer_are_labelled_by_what_they_belong_to() {
    let mut r = done_rig("labels");
    let id = jid(2);
    r.open(10, &id);
    r.job_event(11, &id, "wb-job-delete");
    let q = find(&r.last_tree(&id), "wb-job-confirm-line")
        .unwrap()
        .clone();
    assert_eq!(q["props"]["label"], "Video", "not Delete twice");
    r.job_event(12, &id, "wb-job-keep");
    *r.rec.fail.lock().unwrap() = true;
    for (node, label) in [("wb-job-play", "Play"), ("wb-job-show", "Show file")] {
        r.job_event(13, &id, node);
        let said = find(&r.last_tree(&id), "wb-job-said").unwrap().clone();
        assert_eq!(said["props"]["label"], label);
    }
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn a_surface_that_shows_no_path_names_no_folder_or_drive_in_a_failure() {
    let private = Surface {
        files: false,
        paths: false,
        text_titles: false,
        records: false,
        thumb_cache: false,
    };
    let w = world("nopath");
    let mut jobs = w.jobs();
    put(
        &w,
        &mut jobs,
        job(
            1,
            Kind::Picture,
            State::Failed(Cause::DriveFull { drive: "D:".into() }),
            "A",
        ),
    );
    put(
        &w,
        &mut jobs,
        job(
            2,
            Kind::Picture,
            State::Failed(Cause::NotSaved {
                folder: "D:\\Pics".into(),
            }),
            "B",
        ),
    );
    put(&w, &mut jobs, picture(3, "C", 640, 640));
    std::fs::remove_file(w.outputs.join(picture(3, "", 1, 1).file.unwrap())).unwrap();
    let folder = w.outputs.display().to_string();
    let mut r = rig_with(w, Some(Setup::Installed), private);
    for n in 1..=3 {
        let t = r.open(10 + n, &jid(n))["result"]["tree"].clone();
        let v = find(&t, "wb-job-state").unwrap()["props"]["value"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            !v.contains("D:") && !v.contains("Pics") && !v.contains(&folder),
            "{v}"
        );
    }
    assert_eq!(
        Cause::DriveFull { drive: "D:".into() }.words_in(false),
        "There isn't enough free space on the drive to save it. Free some space, then press Retry."
    );
    assert!(Cause::NotSaved { folder: "X".into() }
        .words_in(false)
        .contains("the outputs folder"));
    // The app's own surface still names them.
    assert!(Cause::DriveFull { drive: "D:".into() }
        .words()
        .contains("D:"));
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn nothing_is_resent_when_a_page_with_nothing_of_this_comes_into_sight() {
    let w = world("quiet");
    let mut app = Service::new(Store::open(&w.data).0, Engine::claude_local(MODEL), "i1");
    let mut hub = Hub::new();
    hub.send(
        &mut app,
        note("ui.visibility", json!({"panel": PANEL, "state": "hidden"})),
    );
    hub.out(&mut app);
    hub.send(
        &mut app,
        note("ui.visibility", json!({"panel": PANEL, "state": "visible"})),
    );
    let out = hub.out(&mut app);
    assert!(
        of(&out, "ui.set").is_empty() && of(&out, "ui.register").is_empty(),
        "{out:?}"
    );
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_job_pages_picture_is_made_when_it_opens_and_let_go_when_it_closes() {
    let mut r = done_rig("page-assets");
    let id = jid(1);
    r.open(10, &id);
    // 512 px, one asset, named by the title.
    assert_eq!(r.assets().len(), 1);
    let a = r.assets()[0]["params"].clone();
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(a["data"].as_str().unwrap())
        .unwrap();
    let im = image::load_from_memory(&bytes).unwrap();
    assert!(im.width().max(im.height()) <= 512);
    // Hidden: no new asset is sent for it; closed: it is let go of.
    r.state(&id, "hidden");
    r.state(&id, "closed");
    // Opened again: the same picture, already on the hub, is not sent twice.
    let sent = r.assets().len();
    r.open(11, &id);
    assert_eq!(r.assets().len(), sent);
    assert!(find(&r.last_tree(&id), "wb-job-result").is_some());
    let _ = std::fs::remove_dir_all(&r.w.root);
}

// ---------------------------------------------------------------------------------------------
// Nothing the user reads is component-speak, and the order is the plan's.

#[test]
fn every_new_string_is_in_the_apps_words() {
    // Every word of words.rs, with representative arguments.
    let mut all: Vec<String> = [
        words::HEADING,
        words::LEAD,
        words::NEW,
        words::OPEN_FOLDER,
        words::SHOW_LABEL,
        words::SHOW_ALL,
        words::SHOW_PICTURES,
        words::SHOW_VIDEOS,
        words::ORDER_LABEL,
        words::NEWEST,
        words::OLDEST,
        words::PLAYS,
        words::MAKING_NOW,
        words::NO_PICTURES,
        words::NO_VIDEOS,
        words::NOT_SET_UP,
        words::SET_UP,
        words::WAITING,
        words::MAKING,
        words::NEEDS_GO,
        words::DIDNT_FINISH,
        words::DONE,
        words::DELETE,
        words::DELETE_FOREVER,
        words::KEEP,
        words::IN_USE_ROW,
        words::IN_USE_PAGE,
        words::DELETE_FAILED,
        words::PLAY,
        words::SHOW_FILE,
        words::PICTURE,
        words::VIDEO,
        words::STOPPED,
        words::CANCELLED,
        words::RECAP,
        words::DESCRIPTION,
    ]
    .map(String::from)
    .into();
    all.extend([
        words::count(24, 30),
        words::more(6),
        words::picture_caption(1024, 1024),
        words::video_caption(Some(125), true),
        words::video_caption(Some(5), false),
        words::making("A fox", 0),
        words::making("A fox", 2),
        words::paused(3),
        words::no_explorer_folder("C:\\AI"),
        words::saved_in("C:\\AI\\outputs"),
        words::ask("A fox", words::Removes::Picture),
        words::ask("A fox", words::Removes::Video),
        words::ask("A fox", words::Removes::Making),
        words::ask("A fox", words::Removes::Nothing),
        words::no_explorer_file("C:\\AI\\a.png"),
        words::no_player("C:\\AI\\a.mp4"),
        words::done(Some(12)),
        words::file_missing(Some("C:\\AI")),
        words::made_with("MiniMax H3", 1, "2026-12-14 14:02"),
        words::file_line("C:\\AI\\a.png"),
    ]);
    for c in [
        Cause::Memory { faster: true },
        Cause::Memory { faster: false },
        Cause::Crashed,
        Cause::Closed,
        Cause::DriveFull { drive: "C:".into() },
        Cause::NotSaved {
            folder: "C:\\AI".into(),
        },
        Cause::ModelGone {
            model: "MiniMax H3".into(),
        },
        Cause::NotSetUp,
        Cause::Age,
    ] {
        all.push(c.words());
    }
    for s in &all {
        clean_words("words", s);
        assert!(!s.trim().is_empty());
    }
    // The refusals the hub shows fit its 64 bytes; a question fits its 240.
    for s in [words::IN_USE_ROW, words::DELETE_FAILED] {
        assert!(s.len() <= 64, "{s}");
    }
    assert!(words::ask(&"é".repeat(200), words::Removes::Making).len() <= 240);
    // Never "fits" or "quick" for something unknown, and the user's word is "app".
    for s in &all {
        let l = s.to_lowercase();
        assert!(!l.contains("fits") && !l.contains("quick"), "{s}");
    }
}

#[test]
fn the_section_and_pages_follow_the_focus_order_of_the_plan() {
    let mut r = rig("order3", Some(Setup::Installed), |w, jobs| {
        gallery(30)(w, jobs);
        put(w, jobs, job(40, Kind::Video, State::Making, "Making one"));
    });
    r.visible();
    r.page_event(1, "wb-gen-folder", "click", Value::Null);
    *r.rec.fail.lock().unwrap() = true;
    r.page_event(2, "wb-gen-folder", "click", Value::Null);
    let page = r.page();
    let mut order = Vec::new();
    ids(find(&page, "wb-gen").unwrap(), &mut order);
    let at = |id: &str| {
        order
            .iter()
            .position(|x| x == id)
            .unwrap_or_else(|| panic!("{id}"))
    };
    let seq = [
        "wb-gen-title",
        "wb-gen-now",
        "wb-gen-new-row",
        "wb-gen-new",
        "wb-gen-folder",
        "wb-gen-said",
        "wb-gen-view",
        "wb-gen-show",
        "wb-gen-order",
        "wb-gen-count",
        "wb-gen-grid",
        "wb-gen-more",
    ];
    for pair in seq.windows(2) {
        assert!(at(pair[0]) < at(pair[1]), "{pair:?}: {order:?}");
    }
    // After the conversation lines and before the Engines section.
    let mut all = Vec::new();
    ids(&page, &mut all);
    let pos = |id: &str| all.iter().position(|x| x == id).unwrap();
    assert!(pos("wb-lead") < pos("wb-gen") && pos("wb-gen") < pos("wb-engines"));
    check_tree("order", &page);
    // A job's page, in the plan's order.
    r.open(10, &jid(5));
    r.job_event(11, &jid(5), "wb-job-delete");
    let t = r.last_tree(&jid(5));
    let mut order = Vec::new();
    ids(&t, &mut order);
    let at = |id: &str| {
        order
            .iter()
            .position(|x| x == id)
            .unwrap_or_else(|| panic!("{id}"))
    };
    for pair in [
        "wb-job-h",
        "wb-job-state",
        "wb-job-buttons",
        "wb-job-confirm",
        "wb-job-result",
        "wb-job-cap",
        "wb-job-recap",
    ]
    .windows(2)
    {
        assert!(at(pair[0]) < at(pair[1]), "{pair:?}");
    }
    let _ = std::fs::remove_dir_all(&r.w.root);
}

/// (#1875) A tile's first caption line is its job's whole title, and the picture is named by
/// the same words.
#[test]
fn every_tile_shows_its_title_above_the_size_and_is_named_by_it() {
    let long = "Mountains in morning light over a very still lake";
    let mut r = rig("tile-title", Some(Setup::Installed), |w, jobs| {
        put(w, jobs, picture(1, "A red fox at dawn", 640, 640));
        put(w, jobs, picture(2, long, 800, 450));
        // No poster: the tile is its two lines.
        put(w, jobs, video(3, "Fox in snow", 5, true, false));
    });
    r.visible();
    let page = r.page();
    for (n, title) in [(1, "A red fox at dawn"), (2, long), (3, "Fox in snow")] {
        let id = format!("wb-gen-t-{}", jid(n));
        let tile = find(&page, &id).unwrap();
        let kids: Vec<&str> = tile["children"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap())
            .collect();
        let line = find(tile, &format!("{id}-title")).expect("a title line");
        let shown = text_of(line, "text");
        assert_eq!(line["props"]["tone"], "off");
        assert_eq!(
            kids[kids.len() - 2..],
            [format!("{id}-title"), format!("{id}-cap")]
        );
        match find(tile, &format!("{id}-img")) {
            Some(img) => assert_eq!(img["props"]["label"], shown.as_str(), "{title}"),
            None => assert_eq!(n, 3),
        }
        assert_eq!(shown, title);
    }
    check_tree("tile-title", &page);
    let _ = std::fs::remove_dir_all(&r.w.root);
}

/// A tile past the list's rows opens its picture larger, which is then the only place but the
/// tile that has its title: both say all of it.
#[test]
fn a_tile_past_the_lists_rows_says_its_whole_title() {
    let long = "Mountains in morning light over a very still lake";
    let mut r = rig("tile-past", Some(Setup::Installed), |w, jobs| {
        put(w, jobs, picture(1, long, 800, 450));
        for k in 2..=101 {
            put(w, jobs, picture(k, &format!("Picture number {k}"), 64, 64));
        }
    });
    r.visible();
    r.page_event(1, "wb-gen-order", "change", json!("Oldest first"));
    let page = r.page();
    let id = format!("wb-gen-t-{}", jid(1));
    let img = find(&page, &format!("{id}-img")).expect("a thumbnail");
    assert!(img["props"].get("opens").is_none(), "{img}");
    assert_eq!(img["props"]["label"], long);
    let line = find(&page, &format!("{id}-title")).unwrap();
    assert_eq!(text_of(line, "text"), long);
    let _ = std::fs::remove_dir_all(&r.w.root);
}

/// Show more takes the keyboard to the count line only on the press that removes it.
#[test]
fn only_the_last_show_more_moves_the_focus() {
    let mut r = rig("more-focus", Some(Setup::Installed), gallery(60));
    let page = r.page();
    let more = find(&page, "wb-gen-more").unwrap();
    assert!(more["props"].get("focus_after").is_none(), "{more}");
    r.page_event(1, "wb-gen-more", "click", Value::Null);
    let page = r.page();
    let more = find(&page, "wb-gen-more").unwrap();
    assert_eq!(more["props"]["focus_after"], "wb-gen-count");
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn only_the_listed_values_are_live_and_nothing_changes_per_step() {
    let mut r = rig("live", Some(Setup::Installed), |w, jobs| {
        put(w, jobs, job(1, Kind::Video, State::Making, "Making"));
        put(w, jobs, picture(2, "Done", 640, 640));
        put(w, jobs, picture(3, "Done too", 640, 640));
    });
    r.visible();
    let mut live = Vec::new();
    fn walk(n: &Value, out: &mut Vec<String>) {
        if n["props"]["live"] == true {
            out.push(n["id"].as_str().unwrap().to_string());
        }
        for c in n["children"].as_array().into_iter().flatten() {
            walk(c, out);
        }
    }
    walk(find(&r.page(), "wb-gen").unwrap(), &mut live);
    assert_eq!(live, ["wb-gen-now", "wb-gen-count"]);
    r.open(10, &jid(2));
    r.job_event(11, &jid(2), "wb-job-delete");
    let mut live = Vec::new();
    walk(&r.last_tree(&jid(2)), &mut live);
    assert_eq!(live, ["wb-job-state", "wb-job-confirm-line"]);
    let _ = std::fs::remove_dir_all(&r.w.root);
}

// ---------------------------------------------------------------------------------------------
// Private mode is one value.

#[test]
fn a_private_surface_has_none_of_the_controls_paths_titles_records_or_caches_of_the_plan() {
    let private = Surface {
        files: false,
        paths: false,
        text_titles: false,
        records: false,
        thumb_cache: false,
    };
    let w = world("private");
    let mut jobs = w.jobs();
    put(&w, &mut jobs, picture(1, "SECRET words one", 640, 640));
    put(&w, &mut jobs, video(2, "SECRET words two", 5, true, true));
    put(&w, &mut jobs, picture(3, "SECRET words three", 640, 640));
    let before = std::fs::read(w.gen_dir().join("jobs.json")).unwrap();
    let mut r = rig_with(w, Some(Setup::Installed), private);
    r.visible();
    let page = r.page();
    // 7.1: no Open folder; 7.7: no outputs folder anywhere.
    assert!(find(&page, "wb-gen-folder").is_none());
    let mut texts = Vec::new();
    said(&page, &mut texts);
    let g = r.group().unwrap();
    said(&g, &mut texts);
    // 7.3: no word of a description in a row title, a tile's name or a heading.
    for t in &texts {
        assert!(!t.contains("SECRET"), "{t}");
        assert!(!t.contains("wbgen-private"), "a path: {t}");
    }
    assert!(g["note"].is_null() || g.get("note").is_none());
    let titles: Vec<&str> = g["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["Picture 2", "Video 1", "Picture 1"]);
    // A job's page: no Show file, no Play, no "plays in", no path, a generic heading and name,
    // and the description is on the page itself (it is the user's own words, under What you asked for).
    let opened = r.open(10, &jid(2));
    assert_eq!(opened["result"]["title"], "Video 1");
    let t = r.last_tree(&jid(2));
    for gone in [
        "wb-job-play",
        "wb-job-show",
        "wb-job-plays",
        "wb-job-recap-file",
    ] {
        assert!(find(&t, gone).is_none(), "{gone}");
    }
    assert_eq!(text_of(find(&t, "wb-job-h").unwrap(), "text"), "# Video 1");
    assert_eq!(
        find(&t, "wb-job-result").unwrap()["props"]["label"],
        "Video 1"
    );
    let mut texts = Vec::new();
    said(&find(&t, "wb-job-state").unwrap().clone(), &mut texts);
    assert!(texts.iter().all(|s| !s.contains("wbgen")));
    // The controls are not only hidden: a press for them is refused and the shell isn't asked.
    for node in ["wb-job-show", "wb-job-play"] {
        r.hub.send(
            &mut r.app,
            call(
                20,
                "ui.event",
                json!({"panel": panel_of(&jid(2)), "node": node, "kind": "click", "value": null}),
            ),
        );
        let out = r.settle();
        assert!(reply(&out, 20).unwrap().get("error").is_some(), "{node}");
    }
    r.page_event(21, "wb-gen-folder", "click", Value::Null);
    assert!(r.rec.calls().is_empty());
    // 7.4: no thumbnails on disk. 7.5: no record written (opening didn't mark it opened on disk).
    assert!(!r.w.gen_dir().join("thumbs").exists());
    assert_eq!(
        std::fs::read(r.w.gen_dir().join("jobs.json")).unwrap(),
        before
    );
    let _ = std::fs::remove_dir_all(&r.w.root);
}

#[test]
fn the_normal_surface_does_cache_and_record() {
    let mut r = done_rig("normal");
    r.visible();
    r.open(10, &jid(1));
    assert!(r.w.gen_dir().join("thumbs").is_dir());
    assert!(r.w.jobs().get(&jid(1)).unwrap().opened);
    assert_eq!(
        Surface::NORMAL,
        Surface {
            files: true,
            paths: true,
            text_titles: true,
            records: true,
            thumb_cache: true,
        }
    );
    let _ = std::fs::remove_dir_all(&r.w.root);
}

// ---------------------------------------------------------------------------------------------
// The picture checks, on their own.

#[test]
fn a_cached_thumbnail_never_answers_for_a_file_that_was_made_again() {
    let w = world("stale");
    let mut jobs = w.jobs();
    let j = put(&w, &mut jobs, picture(1, "A fox", 640, 640));
    let file = j.file.clone().unwrap();
    let thumbs = w.gen_dir().join("thumbs");
    let first = match files::thumb(&w.outputs, &thumbs, &j.id, &file, 256, true) {
        files::Got::Thumb(t) => t,
        other => panic!("{other:?}"),
    };
    let again = match files::thumb(&w.outputs, &thumbs, &j.id, &file, 256, true) {
        files::Got::Thumb(t) => t,
        other => panic!("{other:?}"),
    };
    assert_eq!(first.hash, again.hash, "the cache answers the same");
    // The result is made again (another size of file): a new thumbnail.
    std::fs::write(w.outputs.join(&file), png(300, 200, 9)).unwrap();
    match files::thumb(&w.outputs, &thumbs, &j.id, &file, 256, true) {
        files::Got::Thumb(t) => {
            assert_ne!(t.hash, first.hash);
            assert_eq!((t.width, t.height), (256, 171));
        }
        other => panic!("{other:?}"),
    }
    // No cache on a surface that keeps none.
    let none = w.root.join("none");
    assert!(matches!(
        files::thumb(&w.outputs, &none, &j.id, &file, 256, false),
        files::Got::Thumb(_)
    ));
    assert!(!none.exists());
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_thumbnail_is_refused_for_a_path_the_checks_refuse() {
    let w = world("thumbrefuse");
    std::fs::write(w.outputs.join("a.mp4"), b"v").unwrap();
    let thumbs = w.root.join("t");
    let id = jid(1);
    assert!(matches!(
        files::thumb(&w.outputs, &thumbs, &id, "a.mp4", 256, true),
        files::Got::Refused(_)
    ));
    assert!(matches!(
        files::thumb(&w.outputs, &thumbs, &id, "..\\x.png", 256, true),
        files::Got::Refused(_)
    ));
    assert!(matches!(
        files::thumb(&w.outputs, &thumbs, &id, "missing.png", 256, true),
        files::Got::Refused(hideout_workbench::pictures::Refused::Missing)
    ));
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn the_page_builders_refuse_nothing_the_plan_asks_for_in_size() {
    // 24 tiles of a gallery and 100 rows stay far under the hub's caps (2,000 nodes, 256 KiB).
    let mut r = rig("caps", Some(Setup::Installed), gallery(120));
    r.visible();
    r.page_event(1, "wb-gen-more", "click", Value::Null);
    let page = r.page();
    let size = serde_json::to_vec(&page).unwrap().len();
    assert!(size < 200 * 1024, "{size}");
    check_tree("caps", &page);
    check_list("caps", &r.list());
    assert_eq!(page::TILES, 24);
    let _ = std::fs::remove_dir_all(&r.w.root);
}

// ---------------------------------------------------------------------------------------------
// The states as vectors (the shell draws them for review).

/// Keeps the pages as `workbench-generate.json`: the Workbench page in each G5a state, the list,
/// a job's page in each state, and the assets they name.
#[test]
fn the_g5a_states_pass_the_contract_and_are_kept() {
    let mut own = serde_json::Map::new();
    let mut lists = serde_json::Map::new();
    let mut pages = serde_json::Map::new();
    let mut assets = serde_json::Map::new();

    fn keep_assets(out: &[Value], assets: &mut serde_json::Map<String, Value>) {
        for m in out.iter().filter(|m| m["method"] == "ui.asset.put") {
            let p = &m["params"];
            assets.insert(
                p["hash"].as_str().unwrap().to_string(),
                json!({"mime": p["mime"], "data": p["data"]}),
            );
        }
    }

    // One world for every state, a fixed set of fixtures.
    let case = |name: &str, setup: Option<Setup>, make: &dyn Fn(&World, &mut Jobs)| -> Rig {
        rig(&format!("vec-{name}"), setup, |w, j| make(w, j))
    };

    // Not set up.
    let mut r = case("notset", Some(Setup::NotInstalled), &|_, _| {});
    let out = r.visible();
    keep_assets(&out, &mut assets);
    own.insert("page_not_set_up".into(), r.page());
    lists.insert("list_not_set_up".into(), r.list());
    let root_to_fix = r.w.root.display().to_string();
    let _ = std::fs::remove_dir_all(&r.w.root);

    // Empty.
    let mut r = case("empty", Some(Setup::Installed), &|_, _| {});
    let out = r.visible();
    keep_assets(&out, &mut assets);
    own.insert("page_empty".into(), r.page());
    lists.insert("list_empty".into(), r.list());
    let _ = std::fs::remove_dir_all(&r.w.root);

    // Eight results: five pictures (square, wide, tall) and three video posters.
    let eight = |w: &World, j: &mut Jobs| {
        put(w, j, picture(1, "A red fox at dawn", 640, 640));
        put(w, j, picture(2, "Mountains in morning light", 800, 450));
        put(w, j, picture(3, "A tall lighthouse", 450, 800));
        put(w, j, video(4, "Fox in snow", 5, true, true));
        put(w, j, picture(5, "Harbour at night", 800, 450));
        put(w, j, video(6, "Waves on rocks", 3, false, false));
        put(w, j, picture(7, "Teacups on a shelf", 640, 640));
        put(w, j, video(8, "A kite over the dunes", 10, true, true));
    };
    let mut r = case("gallery", Some(Setup::Installed), &eight);
    let out = r.visible();
    keep_assets(&out, &mut assets);
    own.insert("page_gallery".into(), r.page());
    lists.insert("list_gallery".into(), r.list());
    let out = r.page_event(1, "wb-gen-show", "change", json!("Videos"));
    keep_assets(&out, &mut assets);
    own.insert("page_gallery_videos".into(), r.page());
    let _ = std::fs::remove_dir_all(&r.w.root);

    // Thirty results: 24 and Show 6 more.
    let mut r = case("more", Some(Setup::Installed), &|w, j| {
        for k in 1..=30u64 {
            let (wd, ht) = match k % 3 {
                0 => (640, 640),
                1 => (800, 450),
                _ => (450, 800),
            };
            put(w, j, picture(k, &format!("Picture number {k}"), wd, ht));
        }
    });
    let out = r.visible();
    keep_assets(&out, &mut assets);
    own.insert("page_gallery_more".into(), r.page());
    // Show 6 more pressed: all 30, and no button left.
    let out = r.page_event(1, "wb-gen-more", "click", Value::Null);
    keep_assets(&out, &mut assets);
    keep_assets(&r.visible(), &mut assets);
    own.insert("page_gallery_all".into(), r.page());
    let _ = std::fs::remove_dir_all(&r.w.root);

    // Sixty results, before and after a Show more that leaves more to come.
    let mut r = case("long", Some(Setup::Installed), &|w, j| {
        for k in 1..=60u64 {
            put(w, j, picture(k, &format!("Picture number {k}"), 640, 640));
        }
    });
    let out = r.visible();
    keep_assets(&out, &mut assets);
    own.insert("page_gallery_long".into(), r.page());
    let out = r.page_event(1, "wb-gen-more", "click", Value::Null);
    keep_assets(&out, &mut assets);
    keep_assets(&r.visible(), &mut assets);
    own.insert("page_gallery_long_more".into(), r.page());
    let _ = std::fs::remove_dir_all(&r.w.root);

    // Titles as long as they come, with a picture and without one.
    let mut r = case("titles", Some(Setup::Installed), &|w, j| {
        let long = "A lighthouse on a cliff at dusk, with gulls over the water";
        put(w, j, picture(1, long, 450, 800));
        put(w, j, picture(2, &"W".repeat(60), 800, 450));
        put(w, j, video(3, long, 5, true, false));
        put(w, j, picture(4, "Teacups on a shelf", 640, 640));
    });
    let out = r.visible();
    keep_assets(&out, &mut assets);
    own.insert("page_gallery_titles".into(), r.page());
    let _ = std::fs::remove_dir_all(&r.w.root);

    // Pictures only, Show = Videos.
    let mut r = case("none", Some(Setup::Installed), &|w, j| {
        put(w, j, picture(1, "A red fox at dawn", 640, 640));
        put(w, j, picture(2, "Mountains in morning light", 800, 450));
    });
    let out = r.visible();
    keep_assets(&out, &mut assets);
    r.page_event(1, "wb-gen-show", "change", json!("Videos"));
    own.insert("page_gallery_none_of_kind".into(), r.page());
    let _ = std::fs::remove_dir_all(&r.w.root);

    // Making now, two waiting, above the gallery.
    let mut r = case("making", Some(Setup::Installed), &|w, j| {
        put(w, j, picture(1, "A red fox at dawn", 640, 640));
        put(w, j, video(2, "Fox in snow", 5, true, true));
        put(
            w,
            j,
            job(3, Kind::Video, State::Making, "A kite over the dunes"),
        );
        put(
            w,
            j,
            job(4, Kind::Picture, State::Waiting, "Teacups on a shelf"),
        );
        put(
            w,
            j,
            job(5, Kind::Picture, State::Waiting, "A tall lighthouse"),
        );
    });
    let out = r.visible();
    keep_assets(&out, &mut assets);
    own.insert("page_making".into(), r.page());
    lists.insert("list_making".into(), r.list());
    let _ = std::fs::remove_dir_all(&r.w.root);

    // Two waiting and none being made.
    let mut r = case("waiting", Some(Setup::Installed), &|w, j| {
        put(w, j, picture(1, "A red fox at dawn", 640, 640));
        put(
            w,
            j,
            job(4, Kind::Picture, State::Waiting, "Teacups on a shelf"),
        );
        put(
            w,
            j,
            job(5, Kind::Picture, State::Waiting, "A tall lighthouse"),
        );
    });
    let out = r.visible();
    keep_assets(&out, &mut assets);
    own.insert("page_waiting".into(), r.page());
    lists.insert("list_waiting".into(), r.list());
    let _ = std::fs::remove_dir_all(&r.w.root);

    // The list's marks.
    let mut r = case("marks", Some(Setup::Installed), &|w, j| {
        put(
            w,
            j,
            job(
                1,
                Kind::Picture,
                State::Failed(Cause::Crashed),
                "Harbour at night",
            ),
        );
        put(w, j, picture(2, "A red fox at dawn", 640, 640));
        put(
            w,
            j,
            job(3, Kind::Video, State::NeedsGo, "A kite over the dunes"),
        );
        put(w, j, job(4, Kind::Video, State::Making, "Waves on rocks"));
        put(
            w,
            j,
            job(5, Kind::Picture, State::Waiting, "Teacups on a shelf"),
        );
    });
    let out = r.visible();
    keep_assets(&out, &mut assets);
    own.insert("page_marks".into(), r.page());
    lists.insert("list_marks".into(), r.list());
    let _ = std::fs::remove_dir_all(&r.w.root);

    // Job pages, from one world.
    let mut r = case("pages", Some(Setup::Installed), &|w, j| {
        put(w, j, picture(1, "A red fox at dawn", 800, 450));
        put(w, j, video(2, "Fox in snow", 5, true, true));
        put(w, j, picture(3, "A tall lighthouse", 450, 800));
        put(w, j, picture(4, "Harbour at night", 800, 450));
    });
    std::fs::write(
        r.w.outputs.join(picture(3, "", 1, 1).file.unwrap()),
        b"this is not a picture",
    )
    .unwrap();
    std::fs::remove_file(r.w.outputs.join(picture(4, "", 1, 1).file.unwrap())).unwrap();
    let out = r.visible();
    keep_assets(&out, &mut assets);
    for (name, n) in [
        ("job_done_picture", 1u64),
        ("job_done_video", 2),
        ("job_unshown", 3),
        ("job_file_missing", 4),
    ] {
        let opened = r.open(100 + n, &jid(n));
        keep_assets(&r.all.clone(), &mut assets);
        let tree = r.last_tree_or(&jid(n), &opened);
        pages.insert(
            name.into(),
            json!({"child": jid(n), "title": opened["result"]["title"], "tree": tree}),
        );
    }
    // The question under Delete.
    r.job_event(120, &jid(1), "wb-job-delete");
    pages.insert(
        "job_delete_confirm".into(),
        json!({"child": jid(1), "title": "A red fox at dawn", "tree": r.last_tree(&jid(1))}),
    );
    own.insert("page_pages".into(), r.page());
    lists.insert("list_pages".into(), r.list());
    let _ = std::fs::remove_dir_all(&r.w.root);

    // A row of a job being made (S17b), beside a finished one (S17a).
    let mut r = case("rows", Some(Setup::Installed), &|w, j| {
        put(w, j, picture(1, "A red fox at dawn", 640, 640));
        put(
            w,
            j,
            job(2, Kind::Video, State::Making, "A kite over the dunes"),
        );
    });
    let out = r.visible();
    keep_assets(&out, &mut assets);
    own.insert("page_rows".into(), r.page());
    lists.insert("list_rows".into(), r.list());
    let _ = std::fs::remove_dir_all(&r.w.root);

    for (k, tree) in &own {
        check_tree(k, tree);
    }
    for (k, p) in &pages {
        check_tree(k, &p["tree"]);
    }
    for (k, list) in &lists {
        check_list(k, list);
    }
    let mut v = json!({"reply": {"panel": "none", "text": ""}, "own": own, "lists": lists,
                       "pages": pages, "assets": assets});
    // The scratch folders (with this run's process id) as one fixed folder.
    let sample = root_to_fix;
    let parent = Path::new(&sample).parent().unwrap().display().to_string();
    let mut text = serde_json::to_string_pretty(&v).unwrap() + "\n";
    // A deep checkout makes the list's note cut its path, so whole notes are swapped first.
    for root in SCRATCH.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        let folder = root.file_name().unwrap().to_string_lossy();
        let note = words::saved_in(&files::shown_path(&root.join("outputs")));
        let fixed = words::saved_in(&format!("C:\\AI\\{folder}\\outputs"));
        let json = |s: &str| serde_json::to_string(s).unwrap();
        text = text.replace(&json(&note), &json(&fixed));
    }
    let escaped = serde_json::to_string(&parent).unwrap();
    let text = text.replace(escaped.trim_matches('"'), "C:\\\\AI");
    // The run's folder names (`wbgen-vec-<name>-<pid>`) as fixed ones.
    let re_text = fix_names(&text);
    v = serde_json::from_str(&re_text).unwrap();
    let text = serde_json::to_string_pretty(&v).unwrap() + "\n";
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(VECTORS);
    if std::env::var_os("HIDEOUT_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let kept = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        kept.replace("\r\n", "\n") == text,
        "{} is not what the states are now; run with HIDEOUT_BLESS=1 and review the diff",
        path.display()
    );
}

/// `wbgen-vec-<name>-<pid>` as `<name>`, so that the kept pages don't change with the process.
fn fix_names(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("wbgen-vec-") {
        out.push_str(&rest[..i]);
        let tail = &rest[i + "wbgen-vec-".len()..];
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .unwrap_or(tail.len());
        let name = &tail[..end];
        // `<name>-<pid>`: the last dash and the digits after it go.
        let name = match name.rsplit_once('-') {
            Some((n, pid)) if pid.chars().all(|c| c.is_ascii_digit()) => n,
            _ => name,
        };
        out.push_str(name);
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

impl Rig {
    /// The last tree set for job `id` (after its picture arrived), else the one it opened with.
    fn last_tree_or(&self, id: &str, opened: &Value) -> Value {
        let panel = panel_of(id);
        self.all
            .iter()
            .rev()
            .find(|m| m["method"] == "ui.child.set" && m["params"]["panel"] == panel)
            .map(|m| m["params"]["tree"].clone())
            .unwrap_or_else(|| opened["result"]["tree"].clone())
    }
}

#[test]
fn the_sections_now_line_is_labelled_by_the_job_state() {
    let states = [
        (State::Making, Some("Making now")),
        (State::Waiting, Some("Waiting")),
        (State::NeedsGo, None),
        (State::Failed(Cause::Crashed), None),
        (State::Done, None),
        (State::Stopped, None),
        (State::StuckStop, None),
        (State::Cancelled, None),
    ];
    for (i, (state, label)) in states.into_iter().enumerate() {
        let what = format!("{state:?}");
        let mut r = rig(
            &format!("now-state{i}"),
            Some(Setup::Installed),
            |w, jobs| {
                put(w, jobs, job(1, Kind::Picture, state.clone(), "Only one"));
            },
        );
        let now = |r: &Rig| find(&r.page(), "wb-gen-now").cloned();
        let shown = |n: &Value| n["props"]["label"].as_str().map(str::to_string);
        assert_eq!(
            now(&r).as_ref().and_then(shown),
            label.map(str::to_string),
            "{what}"
        );
        // Gaming mode keeps the label: a job that only waits is still not being made.
        r.app.set_gaming(true);
        assert_eq!(
            now(&r).as_ref().and_then(shown),
            label.map(str::to_string),
            "gaming, {what}"
        );
        let _ = std::fs::remove_dir_all(&r.w.root);
    }
}

#[test]
fn making_now_names_the_game_or_the_toggle_and_a_check_that_cant_say_pauses_nothing() {
    use hideout_workbench::gaming::Games;
    let mut r = rig("now-say", Some(Setup::Installed), |w, jobs| {
        put(w, jobs, job(2, Kind::Video, State::Making, "A fox in snow"));
        put(w, jobs, job(3, Kind::Picture, State::Waiting, "Second"));
        put(w, jobs, job(4, Kind::Picture, State::Waiting, "Third"));
    });
    let now = |r: &Rig| find(&r.page(), "wb-gen-now").cloned().unwrap();
    let value = |r: &Rig| now(r)["props"]["value"].as_str().unwrap().to_string();
    let games = |check: &str, running: &[&str]| {
        Games::from_value(&json!({"check": check, "running": running, "set_aside": []}))
    };
    // No reading: today's words.
    r.app.set_gaming(true);
    assert_eq!(
        value(&r),
        "Paused while you're gaming: 3 waiting. Making carries on by itself when Gaming mode is off in the tray menu."
    );
    r.app.set_why(Some("game".into()));
    r.app.set_games(games("ok", &["Escape from Tarkov"]));
    assert_eq!(
        value(&r),
        "Paused while Escape from Tarkov is running: 3 waiting. Making carries on by itself when the game closes, or choose \"I'm not gaming\" in the tray menu."
    );
    assert_eq!(now(&r)["props"]["tone"], "attention");
    r.app
        .set_games(games("ok", &["Escape from Tarkov", "Rust"]));
    assert_eq!(
        value(&r),
        "Paused while Escape from Tarkov and Rust are running: 3 waiting. Making carries on by itself when the games close, or choose \"I'm not gaming\" in the tray menu."
    );
    r.app
        .set_games(games("ok", &["Escape from Tarkov", "Rust", "Arc Raiders"]));
    assert_eq!(
        value(&r),
        "Paused while Escape from Tarkov and 2 other games are running: 3 waiting. Making carries on by itself when the games close, or choose \"I'm not gaming\" in the tray menu."
    );
    r.app.set_why(Some("toggle".into()));
    assert_eq!(
        value(&r),
        "Paused because you turned on Gaming mode: 3 waiting. Making carries on by itself when you turn it off in the tray menu."
    );
    // Not held: Making goes on, whatever the check says.
    r.app.set_gaming(false);
    for check in ["checking", "unavailable", "ok"] {
        r.app.set_games(games(check, &[]));
        assert_eq!(now(&r)["props"]["tone"], "active", "{check}");
        assert!(
            value(&r).starts_with("\u{201c}A fox in snow\u{201d}"),
            "{check}"
        );
    }
    let _ = std::fs::remove_dir_all(&r.w.root);
}

// =============================================================================================
// G5b: the Generate page, the line and a job's states (plan `ux-plan-g5b-generate.md` 8.1).
// Nothing real makes a video: the maker is the recording fake, its words are played by the test.

use hideout_workbench::generate::draft::{self, Base, Code, Draft, ModelView, Stamp};
use hideout_workbench::generate::{Made, Progress, Run};
use hideout_workbench::route_comfy::job::{Done, JobFailure, Outcome, Took, Update};
use hideout_workbench::route_comfy::options::{Options, Picks};
use hideout_workbench::route_comfy::pin::{Estimate, VideoModel};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

const T0: u64 = 1_797_000_000;

const OPTS: &str = r#"
[[shape]]
id = "wide"
title = "Wide"
width = 832
height = 480
[[shape]]
id = "square"
title = "Square"
width = 640
height = 640
[[length]]
id = "short"
title = "Short, about 3 seconds"
frames = 49
fps = 16
[[length]]
id = "long"
title = "Long, about 10 seconds"
frames = 161
fps = 16
[[quality]]
id = "draft"
title = "Draft, faster"
steps = 12
[[quality]]
id = "best"
title = "Best, slower"
steps = 30
[[style]]
id = "cinematic"
title = "Cinematic"
text = "cinematic lighting"
[cheaper]
quality = "draft"
length = "short"
words = "shorter and less detailed"
"#;

fn entry(id: &str, title: &str, rank: u32, sound: bool) -> VideoModel {
    let row = |size: &str, seconds: u64| Estimate {
        size: size.into(),
        seconds,
        cold_seconds: seconds,
    };
    VideoModel {
        id: id.into(),
        title: title.into(),
        rank,
        sound,
        template: format!("tpl-{id}"),
        comfy_template: "none".into(),
        files: vec![],
        download: true,
        licence: "Test licence.".into(),
        licence_note: String::new(),
        mib: 0,
        mib_measured: false,
        estimate: vec![
            row("832x480x49x12", 20),
            row("832x480x49x30", 60),
            row("832x480x161x12", 150),
            row("832x480x161x30", 400),
        ],
    }
}

fn mv(id: &str, title: &str, rank: u32, sound: bool, files: usize, here: usize) -> ModelView {
    ModelView {
        entry: entry(id, title, rank, sound),
        files,
        here,
        missing: (here..files)
            .map(|i| format!("{id}-part-{i}.safetensors"))
            .collect(),
        options: Some(Options::parse(OPTS).unwrap()),
    }
}

fn gworld() -> draft::World {
    draft::World {
        base: Base::Ready,
        ready: true,
        models: vec![
            mv("h3", "MiniMax H3", 10, true, 3, 3),
            mv("wan", "Wan Video", 20, false, 2, 2),
        ],
        cold: false,
        ..draft::World::default()
    }
}

struct G {
    app: Service,
    hub: Hub,
    w: World,
    fake: FakeClient,
    world: draft::World,
    all: Vec<Value>,
    n: u64,
    clock: Arc<AtomicU64>,
    trees: HashMap<String, Value>,
    titles: HashMap<String, String>,
}

fn gen_rig(name: &str, world: draft::World) -> G {
    gen_rig_with(name, world, true, Surface::NORMAL, |_, _| {})
}

fn gen_rig_with(
    name: &str,
    world: draft::World,
    options: bool,
    surface: Surface,
    make: impl FnOnce(&World, &mut Jobs),
) -> G {
    gen_rig_full(name, world, options, surface, true, make)
}

/// A rig whose list the app may not write (the list was saved by a newer version).
fn gen_rig_read_only(name: &str, world: draft::World) -> G {
    gen_rig_full(name, world, true, Surface::NORMAL, false, |_, _| {})
}

fn gen_rig_full(
    name: &str,
    world: draft::World,
    options: bool,
    surface: Surface,
    writable: bool,
    make: impl FnOnce(&World, &mut Jobs),
) -> G {
    let w = self::world(name);
    let mut jobs = w.jobs();
    make(&w, &mut jobs);
    let fake = FakeClient::default();
    let clock = Arc::new(AtomicU64::new(T0));
    let c2 = clock.clone();
    let opts: HashMap<String, Options> = if options {
        world
            .models
            .iter()
            .map(|m| (m.id().to_string(), Options::parse(OPTS).unwrap()))
            .collect()
    } else {
        HashMap::new()
    };
    let g = Generate::new(&w.gen_dir(), &w.outputs, writable)
        .with_data(&w.data)
        .with_setup(Setup::Installed)
        .with_client(Box::new(fake.clone()))
        .with_options(opts)
        .with_surface(surface)
        .with_clock(Arc::new(move || Stamp::of_epoch(c2.load(Ordering::SeqCst))));
    let app = Service::new(Store::open(&w.data).0, Engine::claude_local(MODEL), "i1")
        .with_generate(g)
        .with_gen_world(world.clone());
    G {
        app,
        hub: Hub::new(),
        w,
        fake,
        world,
        all: Vec::new(),
        n: 100,
        clock,
        trees: HashMap::new(),
        titles: HashMap::new(),
    }
}

impl G {
    fn out(&mut self) -> Vec<Value> {
        let o = self.hub.out(&mut self.app);
        self.all.extend(o.clone());
        o
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        self.n += 1;
        let n = self.n;
        self.hub.send(&mut self.app, call(n, method, params));
        let o = self.out();
        reply(&o, n).expect("an answer")
    }

    fn new_page(&mut self) -> (String, Value) {
        let r = self.call(
            "ui.child.open",
            json!({"panel": PANEL, "new": true, "group": "gen"}),
        );
        let id = r["result"]["child"]
            .as_str()
            .unwrap_or_else(|| panic!("{r}"))
            .to_string();
        let tree = r["result"]["tree"].clone();
        self.trees.insert(id.clone(), tree.clone());
        self.titles.insert(
            id.clone(),
            r["result"]["title"].as_str().unwrap_or_default().into(),
        );
        (id, tree)
    }

    fn open(&mut self, id: &str) -> Value {
        let r = self.call("ui.child.open", json!({"panel": panel_of(id)}));
        let tree = r["result"]["tree"].clone();
        self.trees.insert(id.to_string(), tree.clone());
        self.titles.insert(
            id.to_string(),
            r["result"]["title"].as_str().unwrap_or_default().into(),
        );
        tree
    }

    fn press(&mut self, id: &str, node: &str, kind: &str, value: Value) -> Value {
        self.call(
            "ui.event",
            json!({"panel": panel_of(id), "node": node, "kind": kind, "value": value}),
        )
    }

    fn click(&mut self, id: &str, node: &str) -> Value {
        self.press(id, node, "click", Value::Null)
    }

    fn tree(&self, id: &str) -> Value {
        let panel = panel_of(id);
        self.all
            .iter()
            .rev()
            .find(|m| m["method"] == "ui.child.set" && m["params"]["panel"] == panel)
            .map(|m| m["params"]["tree"].clone())
            .or_else(|| self.trees.get(id).cloned())
            .unwrap_or_else(|| panic!("no tree for {id}"))
    }

    fn field(&self, id: &str) -> String {
        let mut found = Vec::new();
        fn walk(n: &Value, out: &mut Vec<String>) {
            if n["type"] == "text_input" {
                out.push(n["id"].as_str().unwrap().to_string());
            }
            for c in n["children"].as_array().into_iter().flatten() {
                walk(c, out);
            }
        }
        walk(&self.tree(id), &mut found);
        found.into_iter().next().expect("a description field")
    }

    fn send(&mut self, id: &str, text: &str) -> Value {
        let f = self.field(id);
        self.press(id, &f, "submit", json!(text))
    }

    fn pick(&mut self, id: &str, node: &str, to: &str) -> Value {
        self.press(id, node, "change", json!(to))
    }

    fn gaming(&mut self, on: bool) {
        self.app.set_gaming(on);
        self.out();
    }

    fn reserved(&mut self, on: bool) {
        self.app.set_reserved(on);
        self.out();
    }

    fn set_world(&mut self, f: impl FnOnce(&mut draft::World)) {
        f(&mut self.world);
        self.app.set_gen_world(self.world.clone());
        self.out();
    }

    fn progress(&mut self, id: &str, p: Progress) {
        self.app.feed_generate(Made::Progress {
            id: id.into(),
            progress: p,
        });
        self.out();
    }

    fn started(&self) -> Vec<Run> {
        self.fake.started.lock().unwrap().clone()
    }

    fn job(&self, id: &str) -> Job {
        self.w
            .jobs()
            .get(id)
            .cloned()
            .unwrap_or_else(|| panic!("no job {id}"))
    }

    fn record(&self, id: &str) -> Detail {
        self.w.jobs().detail(id)
    }

    fn state(&self, id: &str) -> String {
        text_of(find(&self.tree(id), "wb-job-state").unwrap(), "value")
    }

    fn tick(&self, s: u64) {
        self.clock.fetch_add(s, Ordering::SeqCst);
    }

    /// Makes a video with the description and the picks (node, option title); returns its id.
    fn make(&mut self, picks: &[(&str, &str)], text: &str) -> String {
        let (id, _) = self.new_page();
        for (node, to) in picks {
            let r = self.pick(&id, node, to);
            assert!(r.get("error").is_none(), "{r}");
        }
        let r = self.send(&id, text);
        assert!(r.get("error").is_none(), "{r}");
        id
    }
}

fn labels(tree: &Value) -> Vec<String> {
    fn walk(n: &Value, out: &mut Vec<String>) {
        if n["type"] == "button" {
            out.push(text_of(n, "label"));
        }
        for c in n["children"].as_array().into_iter().flatten() {
            walk(c, out);
        }
    }
    let mut v = Vec::new();
    walk(tree, &mut v);
    v
}

/// The words a description field's own send control carries.
fn sends(tree: &Value) -> Vec<String> {
    fn walk(n: &Value, out: &mut Vec<String>) {
        if n["type"] == "text_input" {
            if let Some(s) = n["props"]["send"].as_str() {
                out.push(s.to_string());
            }
        }
        for c in n["children"].as_array().into_iter().flatten() {
            walk(c, out);
        }
    }
    let mut v = Vec::new();
    walk(tree, &mut v);
    v
}

/// The ids of the nodes that carry `focus_on_show`, in tree order.
fn asking(n: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if !n["props"]["focus_on_show"].is_null() {
        out.push(n["id"].as_str().unwrap_or_default().to_string());
    }
    for c in n["children"].as_array().into_iter().flatten() {
        out.extend(asking(c));
    }
    out
}

fn value_of(tree: &Value, id: &str) -> String {
    let n = find(tree, id).unwrap_or_else(|| panic!("no {id} in {tree:#}"));
    let v = text_of(n, "value");
    if v.is_empty() {
        text_of(n, "text")
    } else {
        v
    }
}

fn reason(r: &Value) -> String {
    r["error"]["data"]["reason"]
        .as_str()
        .unwrap_or_else(|| panic!("no refusal in {r}"))
        .to_string()
}

const BIG: &str = "Best, slower";
const LONG: &str = "Long, about 10 seconds";

// ---- 1: the table, highest first ----

#[test]
fn the_page_state_follows_the_table_highest_first() {
    let d = Draft::default();
    let code = |w: &draft::World| draft::page(w, &d).code;
    let w = gworld();
    assert_eq!(code(&w), Code::Ok);
    let with = |f: &dyn Fn(&mut draft::World)| {
        let mut x = gworld();
        f(&mut x);
        x
    };
    for (base, c) in [
        (Base::NotSet, Code::B1),
        (Base::Setting, Code::B2),
        (Base::Cant, Code::B3),
        (Base::Repair, Code::B4),
        (Base::NotReadyVersion, Code::B5),
    ] {
        // A blocking base beats everything below it, gaming and a missing model included.
        let x = with(&|x| {
            x.base = base;
            x.gaming = true;
            x.models.clear();
        });
        assert_eq!(code(&x), c, "{base:?}");
    }
    assert_eq!(code(&with(&|x| x.ready = false)), Code::B5);
    assert_eq!(code(&with(&|x| x.models.clear())), Code::B6);
    assert_eq!(
        code(&with(&|x| x
            .models
            .iter_mut()
            .for_each(|m| m.options = None))),
        Code::B7
    );
    // A model's files beat Gaming mode: the model is the page's own business.
    let m1 = with(&|x| {
        x.models.iter_mut().for_each(|m| m.here = 0);
        x.gaming = true;
    });
    assert_eq!(code(&m1), Code::M1);
    let m3 = with(&|x| x.models[0].here = 0);
    // The default is the lowest rank that is all here; the picked one is the page's model.
    assert_eq!(code(&m3), Code::Ok);
    let d = Draft {
        model: Some("h3".into()),
        ..Draft::default()
    };
    let code = |w: &draft::World| draft::page(w, &d).code;
    assert_eq!(code(&m3), Code::M3);
    let m2 = with(&|x| {
        x.models[0].here = 1;
        x.models[1].here = 0;
    });
    assert_eq!(code(&m2), Code::M2);
    assert_eq!(code(&with(&|x| x.gaming = true)), Code::G1);
    assert_eq!(code(&with(&|x| x.reserved = true)), Code::G2);
    assert_eq!(
        code(&with(&|x| {
            x.gaming = true;
            x.reserved = true
        })),
        Code::G1
    );
    // A blocked page hides the form; a model state hides only the field.
    assert!(!draft::page(&with(&|x| x.base = Base::NotSet), &d).form);
    let p = draft::page(&m3, &d);
    assert!(p.form && !p.field);
    let d = Draft::default();
    let p = draft::page(&with(&|x| x.gaming = true), &d);
    assert!(p.form && p.field);
}

// ---- 2: the form, drawn from the data ----

#[test]
fn a_new_page_is_the_form_the_data_offers_and_every_word_is_clean() {
    let mut g = gen_rig("form", gworld());
    let (_, tree) = g.new_page();
    check_tree("new page", &tree);
    let mut all = Vec::new();
    ids(&tree, &mut all);
    assert_eq!(
        all,
        [
            "wb-gen-new",
            "wb-gen-h",
            "wb-gen-local",
            "wb-gen-only",
            "wb-gen-model",
            "wb-gen-shape",
            "wb-gen-length",
            "wb-gen-quality",
            "wb-gen-style",
            "wb-gen-time",
            "wb-gen-prompt"
        ]
    );
    assert_eq!(value_of(&tree, "wb-gen-time"), "About 20 seconds.");
    assert_eq!(
        text_of(find(&tree, "wb-gen-only").unwrap(), "text"),
        words::VIDEO_ONLY
    );
    // The video model choice carries the sound and what is on this PC.
    let model = find(&tree, "wb-gen-model").unwrap();
    assert_eq!(model["props"]["options"][0], "MiniMax H3 \u{b7} with sound");
    assert_eq!(model["props"]["options"][1], "Wan Video \u{b7} no sound");
    assert_eq!(
        find(&tree, "wb-gen-style").unwrap()["props"]["options"][0],
        "No style"
    );
    let f = find(&tree, "wb-gen-prompt").unwrap();
    assert_eq!(f["props"]["send"], "Make it");
    assert_eq!(f["props"]["multiline"], true);
    // One model: no model choice.
    let mut one = gworld();
    one.models.truncate(1);
    let mut g1 = gen_rig("form1", one);
    let (_, t1) = g1.new_page();
    assert!(find(&t1, "wb-gen-model").is_none());
    // The data reader refuses a banned word in a title, and a length title that lies.
    let bad = OPTS.replace("Cinematic", "Prompt style");
    assert!(Options::parse(&bad).is_err());
    let bad = OPTS.replace("about 3 seconds", "about 9 seconds");
    assert!(Options::parse(&bad).is_err());
}

#[test]
fn a_pick_the_page_does_not_draw_is_never_taken() {
    let mut g = gen_rig("stale-pick", gworld());
    let (id, _) = g.new_page();
    // A value the data doesn't list changes nothing; the page is drawn again; nothing is refused.
    let before = g.all.len();
    let r = g.pick(&id, "wb-gen-shape", "Tall");
    assert!(r.get("error").is_none(), "{r}");
    assert!(g.all[before..]
        .iter()
        .any(|m| m["method"] == "ui.child.set"));
    assert_eq!(value_of(&g.tree(&id), "wb-gen-time"), "About 20 seconds.");
    assert_eq!(
        text_of(find(&g.tree(&id), "wb-gen-shape").unwrap(), "value"),
        "Wide"
    );
    for (node, kind) in [
        ("wb-gen-nothing", "change"),
        ("wb-gen-shape", "click"),
        ("wb-gen-prompt-9", "submit"),
    ] {
        let r = g.press(&id, node, kind, json!("x"));
        assert!(r.get("error").is_some(), "{node} {kind}: {r}");
    }
    // A page id that isn't a job id never reaches the app's pages.
    let r = g.call(
        "ui.event",
        json!({"panel": "workbench.g-zzzz", "node": "wb-gen-shape", "kind": "change", "value": "Wide"}),
    );
    assert!(r.get("error").is_some());
    // A pick that is listed is taken and remembered (ids only).
    g.pick(&id, "wb-gen-quality", BIG);
    assert_eq!(value_of(&g.tree(&id), "wb-gen-time"), "About 1 minute.");
    let toml = std::fs::read_to_string(g.w.data.join("workbench.toml")).unwrap();
    assert!(
        toml.contains("quality = \"best\"") && toml.contains("video_model = \"h3\""),
        "{toml}"
    );
    assert!(
        toml.contains("video_model_title = \"MiniMax H3\""),
        "{toml}"
    );
}

// ---- 3: what blocks, and what only hides the field ----

type Mutate = Box<dyn Fn(&mut draft::World)>;

#[test]
fn a_blocked_page_says_why_with_the_button_that_helps_and_no_form() {
    let cases: Vec<(&str, Mutate, &str, Option<&str>)> = vec![
        (
            "b1",
            Box::new(|w| w.base = Base::NotSet),
            words::NOT_SET_UP,
            Some("Set up\u{2026}"),
        ),
        (
            "b2",
            Box::new(|w| w.base = Base::Setting),
            words::V4,
            Some("Go to Engines"),
        ),
        (
            "b3",
            Box::new(|w| w.base = Base::Cant),
            words::V1,
            Some("Go to Engines"),
        ),
        (
            "b4",
            Box::new(|w| w.base = Base::Repair),
            words::V2,
            Some("Go to Engines"),
        ),
        ("b5", Box::new(|w| w.ready = false), words::V3, None),
        ("b6", Box::new(|w| w.models.clear()), words::V5B, None),
    ];
    for (name, f, line, button) in cases {
        let mut w = gworld();
        f(&mut w);
        let mut g = gen_rig(name, w);
        let (_, t) = g.new_page();
        check_tree(name, &t);
        assert_eq!(value_of(&t, "wb-gen-line"), line, "{name}");
        assert!(
            find(&t, "wb-gen-prompt").is_none() && find(&t, "wb-gen-shape").is_none(),
            "{name}"
        );
        assert!(find(&t, "wb-gen-only").is_none(), "{name}");
        assert_eq!(
            labels(&t),
            button.map(String::from).into_iter().collect::<Vec<_>>(),
            "{name}"
        );
    }
    assert!(words::V3.contains("Update Hideout"));
    // B7: the model has no usable data.
    let mut g = gen_rig_with("b7", gworld(), false, Surface::NORMAL, |_, _| {});
    let (_, t) = g.new_page();
    assert_eq!(value_of(&t, "wb-gen-line"), words::S33);
    assert!(find(&t, "wb-gen-prompt").is_none());
}

#[test]
fn a_model_that_is_not_here_hides_only_the_field_and_says_what_to_do() {
    let mut w = gworld();
    w.models[0].here = 0;
    w.models[1].here = 0;
    let mut g = gen_rig("m1", w);
    let (_, t) = g.new_page();
    assert_eq!(value_of(&t, "wb-gen-line"), words::s31("MiniMax H3"));
    assert!(find(&t, "wb-gen-prompt").is_none() && find(&t, "wb-gen-time").is_some());
    assert_eq!(labels(&t), ["Go to Models"]);
    // Some of its files are here, no other model is.
    g.set_world(|w| {
        w.models[0].here = 1;
        w.models[0].missing = vec!["a".into(), "b".into()];
    });
    let (_, t) = g.new_page();
    assert_eq!(value_of(&t, "wb-gen-line"), words::s77("MiniMax H3", 2, 3));
    // Another model is all here: the page uses it; picking the one that isn't names it.
    g.set_world(|w| w.models[1].here = 2);
    let (id, t) = g.new_page();
    assert!(find(&t, "wb-gen-prompt").is_some());
    g.pick(
        &id,
        "wb-gen-model",
        "MiniMax H3 \u{b7} with sound \u{b7} not on this PC",
    );
    let t = g.tree(&id);
    assert_eq!(
        value_of(&t, "wb-gen-line"),
        words::s76("MiniMax H3", "Wan Video")
    );
    let opts = find(&t, "wb-gen-model").unwrap()["props"]["options"].clone();
    assert_eq!(
        opts[0],
        "MiniMax H3 \u{b7} with sound \u{b7} not on this PC"
    );
    // Go to Models only where the page has Models.
    g.set_world(|w| w.models_page = false);
    let (_, t) = g.new_page();
    assert!(labels(&t).is_empty(), "{:?}", labels(&t));
    g.set_world(|w| w.models[1].here = 0);
    // A submit that finds the files gone says so, starts nothing and writes nothing.
    g.set_world(|w| {
        w.models_page = true;
        w.models[1].here = 2;
    });
    let (id, _) = g.new_page();
    g.set_world(|w| w.models[1].here = 0);
    let r = g.press(&id, "wb-gen-prompt", "submit", json!("A fox runs"));
    assert!(reason(&r).contains("nothing was started"), "{r}");
    assert!(g.started().is_empty() && !g.w.gen_dir().join("jobs.json").exists());
}

// ---- 4: refusals write nothing ----

#[test]
fn a_refused_submit_says_what_to_do_and_writes_nothing() {
    let mut g = gen_rig("refusing", gworld());
    let (id, _) = g.new_page();
    let long = "a".repeat(2001);
    for (text, words) in [
        ("", words::V7),
        ("  \n\t ", words::V7),
        (long.as_str(), words::S28),
        ("a sexual scene with a 12 year old", words::AGE),
    ] {
        let r = g.send(&id, text);
        assert_eq!(reason(&r), words);
    }
    // 2000 is the most.
    assert_eq!(
        draft::check_text(&"a".repeat(2000)).map(|t| t.len()),
        Ok(2000)
    );
    assert!(g.started().is_empty());
    assert!(!g.w.gen_dir().join("jobs.json").exists());
    assert!(!g.w.gen_dir().join("jobs").exists());
    assert!(!g.w.data.join("workbench.toml").exists());
    assert!(g.app.generate().store().jobs().is_empty());
}

// ---- 5: a job from a draft ----

#[test]
fn make_it_makes_the_job_with_the_pages_own_id_and_hands_it_over_once() {
    let mut g = gen_rig("make", gworld());
    let id = g.make(
        &[("wb-gen-style", "Cinematic")],
        "A fox runs through snow\nwith a second line",
    );
    let run = g.started().remove(0);
    assert_eq!(run.id, id);
    assert!(id.starts_with("g-") && id.len() == 18);
    assert!(run.video && run.model_id == "h3" && run.model_title == "MiniMax H3");
    assert_eq!(run.stem, "2026-12-11_14-40-00_video");
    assert_eq!(run.size_key, "832x480x49x12");
    let prompt = run.values.iter().find(|(k, _)| k == "prompt").unwrap();
    assert_eq!(
        prompt.1,
        json!("A fox runs through snow\nwith a second line\n\ncinematic lighting")
    );
    // The page is now the job's: same tab, being made, with Stop.
    assert_eq!(g.state(&id), "Making it\u{2026}");
    assert_eq!(
        labels(&g.tree(&id)).first().map(String::as_str),
        Some("Stop")
    );
    let job = g.job(&id);
    assert_eq!(job.title, "A fox runs through snow");
    assert_eq!(job.state, State::Making);
    let d = g.record(&id);
    assert_eq!(d.description, "A fox runs through snow\nwith a second line");
    assert_eq!(
        (
            d.model_id.as_str(),
            d.shape_id.as_str(),
            d.size_key.as_str()
        ),
        ("h3", "wide", "832x480x49x12")
    );
    let toml = std::fs::read_to_string(g.w.data.join("workbench.toml")).unwrap();
    assert!(
        toml.contains("style = \"cinematic\"") && toml.contains("video_model_title"),
        "{toml}"
    );
    // A second send on the same page starts nothing more.
    let r = g.press(&id, "wb-gen-prompt", "submit", json!("again"));
    assert!(r.get("error").is_some());
    assert_eq!(g.started().len(), 1);
}

#[test]
fn the_description_is_one_value_and_the_graph_keeps_its_own_shape() {
    use hideout_workbench::route_comfy::template::{
        prepare, At, Kind as SK, Loader, Slot, Template,
    };
    use std::collections::HashSet;
    let at = |n: &str, i: &str| At {
        node: n.into(),
        input: i.into(),
    };
    let int = |name: &str, i: &str| Slot {
        name: name.into(),
        at: at("2", i),
        kind: SK::Int {
            min: 0,
            max: 1 << 54,
        },
    };
    let t = Template {
        id: "tpl-h3".into(),
        graph: json!({
            "1": {"class_type": "LoadThing", "inputs": {"name": "h3.safetensors"}},
            "2": {"class_type": "SampleThing", "inputs": {"prompt": "x", "width": 1, "height": 1, "frames": 1, "steps": 1, "seed": 1}},
            "3": {"class_type": "SaveThing", "inputs": {"filename_prefix": "ComfyUI"}},
        }),
        slots: vec![
            Slot {
                name: "prompt".into(),
                at: at("2", "prompt"),
                kind: SK::Text { max: 2400 },
            },
            int("width", "width"),
            int("height", "height"),
            int("frames", "frames"),
            int("steps", "steps"),
            int("seed", "seed"),
        ],
        loaders: vec![Loader {
            at: at("1", "name"),
            file: "h3.safetensors".into(),
        }],
        prefixes: vec![at("3", "filename_prefix")],
        progress_node: Some("2".into()),
        audio: true,
    };
    let mut model = entry("h3", "MiniMax H3", 10, true);
    model.files = vec!["h3-a".into()];
    let files: HashSet<&str> = ["h3.safetensors"].into();
    let classes: HashSet<&str> = ["LoadThing", "SampleThing", "SaveThing"].into();
    let o = Options::parse(OPTS).unwrap();
    let picks = o.defaults(&Picks::default());
    let shape = |g: &Value| -> Vec<(String, String, Vec<String>)> {
        let mut v: Vec<_> = g
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, n)| {
                let mut keys: Vec<String> =
                    n["inputs"].as_object().unwrap().keys().cloned().collect();
                keys.sort();
                (
                    k.clone(),
                    n["class_type"].as_str().unwrap().to_string(),
                    keys,
                )
            })
            .collect();
        v.sort();
        v
    };
    let tricks = [
        r#"","3":{"class_type":"Evil","inputs":{}},"x":""#,
        "\"}, \"1\": {\"class_type\": \"LoadThing\", \"inputs\": {\"name\": \"C:/Windows/x\"}}, \"y\": {\"",
        "{\"inputs\":{\"filename_prefix\":\"../../escape\"}}",
        "a\\\"b \\u0000 \\n ${job} {{prompt}} %s",
        "line one\r\nline two\ttabbed",
    ];
    for text in tricks {
        let cleaned = draft::clean(text);
        let values = o.values(&picks, &cleaned, 7);
        // The page hands the description over as exactly one string value.
        assert_eq!(values.iter().filter(|(k, _)| k == "prompt").count(), 1);
        assert_eq!(
            values[0],
            ("prompt".to_string(), Value::String(cleaned.clone()))
        );
        let p = prepare(&t, &model, &files, &classes, "g-0000000000000001", &values).unwrap();
        assert_eq!(shape(&p.graph), shape(&t.graph), "{text}");
        assert_eq!(p.graph["2"]["inputs"]["prompt"], json!(cleaned));
        assert_eq!(p.graph["1"]["inputs"]["name"], "h3.safetensors");
        assert_eq!(
            p.graph["3"]["inputs"]["filename_prefix"],
            "hw/g-0000000000000001"
        );
    }
    // A control character becomes a space; CR LF becomes LF; nothing else is changed.
    assert_eq!(draft::clean("a\u{0}b\r\nc\u{7}"), "a b\nc");
    assert_eq!(draft::clean("  x  "), "x");
}

// ---- 6: the description goes nowhere else ----

struct Capture(Mutex<Vec<String>>);
impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, r: &log::Record) {
        self.0.lock().unwrap().push(format!("{}", r.args()));
    }
    fn flush(&self) {}
}
static CAPTURE: Capture = Capture(Mutex::new(Vec::new()));

fn all_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        out.push(p.clone());
        if p.is_dir() {
            all_files(&p, out);
        }
    }
}

#[test]
fn the_description_is_in_its_record_and_nowhere_else_and_delete_removes_it() {
    let _ = log::set_logger(&CAPTURE);
    log::set_max_level(log::LevelFilter::Trace);
    let secret = "zebrafish stampede at dawn";
    let mut g = gen_rig("privacy", gworld());
    let id = g.make(&[], secret);
    g.progress(&id, Progress::Update(Update::Working));
    let name = format!("{}.mp4", g.started()[0].stem);
    std::fs::write(g.w.outputs.join(&name), b"video").unwrap();
    g.progress(
        &id,
        Progress::Ended(Ok(Outcome::Done(Done {
            files: vec![name.clone()],
            took: Took {
                queue_s: 1,
                load_s: Some(5),
                run_s: 30,
            },
            cold: false,
        }))),
    );
    assert_eq!(g.job(&id).state, State::Done);
    let mut files = Vec::new();
    all_files(&g.w.root, &mut files);
    let mut holders: Vec<String> = Vec::new();
    for f in &files {
        let rel = f
            .strip_prefix(&g.w.root)
            .unwrap()
            .to_string_lossy()
            .to_string();
        assert!(!rel.contains("zebrafish"), "a file name carries it: {rel}");
        if f.is_file() && std::fs::read_to_string(f).is_ok_and(|t| t.contains(secret)) {
            holders.push(rel);
        }
    }
    // The index's title is cut from the first line, so a short one is its own title.
    holders.retain(|h| !h.ends_with("jobs.json"));
    assert_eq!(holders.len(), 1, "{holders:?}");
    assert!(holders[0].contains(&id), "{holders:?}");
    for f in ["workbench.toml", "generation-times.json"] {
        let t = std::fs::read_to_string(g.w.data.join(f)).unwrap_or_default();
        assert!(!t.contains("zebrafish"), "{f}");
    }
    let times = std::fs::read_to_string(g.w.data.join("generation-times.json")).unwrap();
    assert!(
        times.contains("h3") && times.contains("832x480x49x12"),
        "{times}"
    );
    assert!(CAPTURE
        .0
        .lock()
        .unwrap()
        .iter()
        .all(|l| !l.contains("zebrafish")));
    // Delete forever removes the record.
    g.open(&id);
    g.click(&id, "wb-job-delete");
    g.click(&id, "wb-job-confirm-yes");
    let mut files = Vec::new();
    all_files(&g.w.root, &mut files);
    for f in files.iter().filter(|f| f.is_file()) {
        assert!(
            !std::fs::read_to_string(f).is_ok_and(|t| t.contains("zebrafish")),
            "{f:?} still holds it"
        );
    }
}

// ---- 7: the time rules ----

#[test]
fn a_short_job_shows_one_line_a_middle_one_a_meter_and_a_long_one_asks_first() {
    let mut g = gen_rig("rules", gworld());
    // 20 seconds: "Making it..." and nothing else.
    let a = g.make(&[], "short one");
    g.progress(&a, Progress::Update(Update::Step { value: 3, max: 12 }));
    let t = g.tree(&a);
    assert_eq!(value_of(&t, "wb-job-state"), "Making it\u{2026}");
    assert!(find(&t, "wb-job-meter").is_none() && find(&t, "wb-job-left").is_none());
    g.progress(&a, Progress::Ended(Ok(Outcome::Stopped)));

    // 60 seconds: phases, a meter and the time left; past its time nothing counts down.
    let b = g.make(&[("wb-gen-quality", BIG)], "middle one");
    assert_eq!(g.state(&b), words::GETTING_READY);
    g.progress(&b, Progress::Update(Update::Working));
    g.tick(20);
    g.progress(&b, Progress::Update(Update::Step { value: 9, max: 30 }));
    let t = g.tree(&b);
    assert_eq!(value_of(&t, "wb-job-state"), "Making it\u{2026}");
    assert_eq!(
        find(&t, "wb-job-meter").unwrap()["props"]["label"],
        "Step 9 of 30"
    );
    assert_eq!(
        text_of(find(&t, "wb-job-left").unwrap(), "text"),
        "About 40 seconds left."
    );
    g.tick(100);
    g.progress(&b, Progress::Update(Update::Step { value: 20, max: 30 }));
    assert!(find(&g.tree(&b), "wb-job-left").is_none());
    g.progress(&b, Progress::Update(Update::Collecting));
    assert_eq!(g.state(&b), "Finishing the video\u{2026}");
    g.progress(&b, Progress::Ended(Ok(Outcome::Stopped)));

    // 400 seconds: nothing is handed over until the user says go; the card names the faster one.
    let before = g.started().len();
    let c = g.make(
        &[("wb-gen-length", LONG), ("wb-gen-quality", BIG)],
        "long one",
    );
    assert_eq!(g.started().len(), before);
    assert_eq!(g.state(&c), "Needs your go");
    let t = g.tree(&c);
    assert_eq!(
        value_of(&t, "wb-job-go-line"),
        "This takes about 7 minutes. A faster version, shorter and less detailed, takes about 20 seconds."
    );
    assert_eq!(
        labels(&t)[..3],
        ["Make it", "Make the faster one", "Change it"]
    );
    g.click(&c, "wb-job-go-yes");
    assert_eq!(g.started().len(), before + 1);
    assert_eq!(g.job(&c).state, State::Making);
    g.progress(&c, Progress::Ended(Ok(Outcome::Stopped)));

    // The faster one changes the job's own picks and starts it.
    let d = g.make(
        &[("wb-gen-length", LONG), ("wb-gen-quality", BIG)],
        "long two",
    );
    g.click(&d, "wb-job-go-faster");
    let r = g.record(&d);
    assert_eq!(
        (
            r.length_id.as_str(),
            r.quality_id.as_str(),
            r.size_key.as_str()
        ),
        ("short", "draft", "832x480x49x12")
    );
    assert_eq!(g.job(&d).state, State::Making);
    g.progress(&d, Progress::Ended(Ok(Outcome::Stopped)));

    // Not known: it runs with no question, and the page never calls it quick.
    let e = g.make(&[("wb-gen-shape", "Square")], "unknown one");
    assert_eq!(g.job(&e).state, State::Making);
    let (id, _) = g.new_page();
    g.pick(&id, "wb-gen-shape", "Square");
    assert_eq!(
        value_of(&g.tree(&id), "wb-gen-time"),
        "Not known yet. The first one is timed."
    );
}

#[test]
fn nothing_polls_a_page_is_drawn_by_events_only() {
    let mut g = gen_rig("nopoll", gworld());
    let (id, _) = g.new_page();
    assert_eq!(g.app.generate().time_reads(), 1);
    for to in [BIG, "Draft, faster", BIG] {
        g.pick(&id, "wb-gen-quality", to);
    }
    g.pick(&id, "wb-gen-length", LONG);
    // The history of times and the disk are read when a page opens, never by choosing.
    assert_eq!(g.app.generate().time_reads(), 1);
    assert!(
        !g.app.pump(Duration::from_millis(200)),
        "something came by itself"
    );
    assert!(g.out().is_empty());
    assert!(g.started().is_empty());
}

// ---- 8: the line, Stop, Gaming mode ----

#[test]
fn jobs_wait_in_order_and_carry_on_one_at_a_time() {
    let mut g = gen_rig("line", gworld());
    let a = g.make(&[], "one");
    let b = g.make(&[], "two");
    let c = g.make(&[], "three");
    assert_eq!(g.started().len(), 1);
    assert_eq!(g.state(&b), "Waiting: 1 ahead of it.");
    assert_eq!(g.state(&c), "Waiting: 2 ahead of it.");
    assert_eq!(labels(&g.tree(&b))[..1], ["Cancel"]);
    assert!(!labels(&g.tree(&b)).contains(&"Make it next".to_string()));
    assert!(labels(&g.tree(&c)).contains(&"Make it next".to_string()));
    // Make it next moves it ahead of the one before it.
    g.click(&c, "wb-job-next");
    assert_eq!(g.state(&c), "Waiting: 1 ahead of it.");
    assert_eq!(g.state(&b), "Waiting: 2 ahead of it.");
    // Cancel: gone from the line.
    g.click(&b, "wb-job-cancel");
    assert_eq!(g.state(&b), "Cancelled before it started.");
    assert_eq!(g.job(&b).state, State::Cancelled);
    // The maker finishing the first hands over the next, with no press.
    g.progress(&a, Progress::Ended(Ok(Outcome::Stopped)));
    assert_eq!(
        g.started().iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
        [a.clone(), c.clone()]
    );
    assert_eq!(g.job(&c).state, State::Making);
    // An update for a job that isn't the one being made is ignored.
    g.progress(&a, Progress::Update(Update::Working));
    assert_eq!(g.job(&a).state, State::Stopped);
}

#[test]
fn stop_says_stopping_and_a_stuck_stop_says_so() {
    let mut g = gen_rig("stop-g5b", gworld());
    let a = g.make(&[], "one");
    g.click(&a, "wb-job-stop");
    assert_eq!(
        g.fake.stopped.lock().unwrap().clone(),
        std::slice::from_ref(&a)
    );
    assert_eq!(g.state(&a), "Stopping\u{2026}");
    assert!(!labels(&g.tree(&a)).contains(&"Stop".to_string()));
    g.progress(&a, Progress::StuckStop);
    assert_eq!(g.state(&a), words::STUCK);
    assert_eq!(g.job(&a).state, State::StuckStop);
    assert!(labels(&g.tree(&a)).contains(&"Make it again".to_string()));
    let b = g.make(&[], "two");
    g.click(&b, "wb-job-stop");
    g.progress(&b, Progress::Ended(Ok(Outcome::Stopped)));
    assert_eq!(g.state(&b), "Stopped. Nothing was saved.");
}

#[test]
fn gaming_mode_holds_the_line_and_releasing_it_carries_on_by_itself() {
    let mut g = gen_rig("gaming", gworld());
    g.gaming(true);
    let (id, t) = g.new_page();
    // The page says so and still takes a description.
    assert_eq!(value_of(&t, "wb-gen-line"), words::S29);
    assert!(find(&t, "wb-gen-prompt").is_some());
    g.send(&id, "wait for it");
    assert!(g.started().is_empty());
    assert_eq!(g.job(&id).state, State::Waiting);
    assert_eq!(g.state(&id), GAMING_JOB);
    // The card set aside has its own words.
    g.reserved(true);
    g.gaming(false);
    assert_eq!(g.state(&id), words::S30B);
    assert!(g.started().is_empty());
    // Released: it starts with no press from anyone.
    g.reserved(false);
    assert_eq!(g.started().len(), 1);
    assert_eq!(g.job(&id).state, State::Making);
    // Gaming mode that comes on while it is made cuts nothing and says so.
    g.gaming(true);
    assert_eq!(value_of(&g.tree(&id), "wb-job-note"), words::V12);
    assert!(g.fake.stopped.lock().unwrap().is_empty());
}

#[test]
fn a_job_deleted_while_it_is_made_keeps_its_place_until_the_maker_says_so() {
    let mut g = gen_rig("ghost", gworld());
    let a = g.make(&[], "one");
    let b = g.make(&[], "two");
    g.open(&a);
    g.click(&a, "wb-job-delete");
    g.click(&a, "wb-job-confirm-yes");
    assert!(g.fake.stopped.lock().unwrap().contains(&a));
    assert!(g.w.jobs().get(&a).is_none());
    // The maker is still on it: the next one is not handed over yet.
    assert_eq!(g.started().len(), 1);
    g.progress(&a, Progress::Ended(Ok(Outcome::Stopped)));
    assert_eq!(g.started().len(), 2);
    assert_eq!(g.job(&b).state, State::Making);
}

// ---- 9: failures say what to do, and name only buttons that are there ----

fn gdetail(j: &Job) -> Detail {
    Detail {
        description: "A fox in the snow".into(),
        kind: "Video".into(),
        shape: "Wide".into(),
        length: Some("Long, about 10 seconds".into()),
        quality: "Best, slower".into(),
        model: "MiniMax H3".into(),
        seed: 1,
        made: "2026-12-14 14:02".into(),
        model_id: "h3".into(),
        shape_id: "wide".into(),
        length_id: "long".into(),
        quality_id: "best".into(),
        size_key: "832x480x161x30".into(),
        stem: format!("2026-12-14_14-02-0{}_video", j.at % 10),
        ..Default::default()
    }
}

fn causes() -> Vec<Cause> {
    vec![
        Cause::Memory { faster: true },
        Cause::Memory { faster: false },
        Cause::NoRoom {
            model: "MiniMax H3".into(),
            need_mib: 28_200,
            free_mib: 9_000,
        },
        Cause::Crashed,
        Cause::Closed,
        Cause::DriveFull { drive: "C:".into() },
        Cause::NotSaved {
            folder: "C:\\AI".into(),
        },
        Cause::ModelGone {
            model: "MiniMax H3".into(),
        },
        Cause::NotSetUp,
        Cause::Age,
        Cause::NotAllowed,
        Cause::PortTaken,
        Cause::StartFailed,
        Cause::HubRefused,
        Cause::GpuBusy,
        Cause::Template { video: true },
        Cause::NoStream,
        Cause::ModelFile {
            model: "MiniMax H3".into(),
            file: "h3-part-1.safetensors".into(),
        },
        Cause::ModelGoneOther {
            model: "MiniMax H3".into(),
            other: "Wan Video".into(),
        },
        Cause::ModelUnlisted {
            model: "Old Model".into(),
        },
        Cause::TooLong { limit_s: 3600 },
        Cause::Interrupted,
        Cause::RefusedOutput,
        Cause::Other,
        Cause::ClosedWaiting,
    ]
}

#[test]
fn every_failure_says_what_to_do_and_every_button_it_names_is_on_the_page() {
    let all = causes();
    let mut g = gen_rig_with("s4", gworld(), true, Surface::NORMAL, |_, jobs| {
        for (n, c) in causes().into_iter().enumerate() {
            let j = job(200 + n as u64, Kind::Video, State::Failed(c), "A fox");
            jobs.put(j.clone(), Some(&gdetail(&j))).unwrap();
        }
    });
    let known = [
        "Retry",
        "Make the faster one",
        "Make it again",
        "Set up",
        "Make it",
        "Delete",
        "Go to Models",
        "Stop",
    ];
    for (n, c) in all.iter().enumerate() {
        let id = jid(200 + n as u64);
        let t = g.open(&id);
        check_tree(&format!("{c:?}"), &t);
        let line = value_of(&t, "wb-job-state");
        assert!(!line.is_empty());
        let on: Vec<String> = labels(&t)
            .into_iter()
            .map(|l| l.trim_end_matches('\u{2026}').to_string())
            .chain(sends(&t))
            .collect();
        for k in known {
            if line.contains(&format!("press {k}")) || line.contains(&format!("Press {k}")) {
                assert!(
                    on.contains(&k.to_string()),
                    "{c:?}: {line:?} names {k}, page has {on:?}"
                );
            }
        }
        // Every refusal ends with what to do: a press, a place to go, or something to change.
        assert!(
            [
                "press",
                "Press",
                "Open ",
                "Update",
                "Reinstall",
                "Get it",
                "restart",
                "Close what",
                "Free some",
                "Check that"
            ]
            .iter()
            .any(|k| line.contains(k)),
            "{c:?}: {line:?} says nothing to do"
        );
        assert!(on.contains(&"Delete".to_string()));
        if matches!(
            c,
            Cause::ModelGone { .. } | Cause::ModelFile { .. } | Cause::ModelGoneOther { .. }
        ) {
            assert!(on.contains(&"Go to Models".to_string()), "{c:?}");
        }
        // A failure that names "Change it and make another" has that section on the page.
        if line.contains("Change it and make another") {
            assert!(find(&t, "wb-job-change").is_some(), "{c:?}");
        }
    }
}

#[test]
fn retry_looks_at_the_files_again_and_starts_nothing_while_they_are_gone() {
    let mut g = gen_rig("retry", gworld());
    let a = g.make(&[("wb-gen-quality", BIG)], "A fox");
    g.progress(&a, Progress::Ended(Err(JobFailure::Crashed)));
    assert_eq!(g.job(&a).state, State::Failed(Cause::Crashed));
    assert!(labels(&g.tree(&a)).contains(&"Retry".to_string()));
    let starts = g.started().len();
    // Its model's files went: nothing starts, the failure stays, and the page says why.
    g.set_world(|w| {
        w.models[0].here = 0;
        w.models[1].here = 0;
    });
    g.click(&a, "wb-job-retry");
    assert_eq!(g.started().len(), starts);
    assert_eq!(g.job(&a).state, State::Failed(Cause::Crashed));
    assert_eq!(
        value_of(&g.tree(&a), "wb-job-said"),
        words::v9("MiniMax H3")
    );
    // The model isn't in this version of the app any more.
    g.set_world(|w| w.models.retain(|m| m.id() != "h3"));
    g.click(&a, "wb-job-retry");
    assert_eq!(g.started().len(), starts);
    assert_eq!(
        value_of(&g.tree(&a), "wb-job-said"),
        words::v9b("MiniMax H3")
    );
    // The files are back: it starts again, with the same id.
    g.set_world(|w| {
        w.models.insert(0, mv("h3", "MiniMax H3", 10, true, 3, 3));
        w.models[1].here = 2;
    });
    g.click(&a, "wb-job-retry");
    assert_eq!(g.started().len(), starts + 1);
    assert_eq!(g.started().last().unwrap().id, a);
    assert_eq!(g.job(&a).state, State::Making);
    // A build that can make nothing offers no Retry and starts nothing.
    g.progress(&a, Progress::Ended(Err(JobFailure::Oom)));
    assert!(labels(&g.tree(&a)).contains(&"Make the faster one".to_string()));
    g.set_world(|w| w.ready = false);
    assert!(!labels(&g.tree(&a)).contains(&"Retry".to_string()));
    let r = g.click(&a, "wb-job-retry");
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(g.started().len(), starts + 1);
    assert_eq!(value_of(&g.tree(&a), "wb-job-said"), words::V3);
}

#[test]
fn the_faster_one_after_a_memory_failure_changes_the_picks_and_runs_it_again() {
    let mut g = gen_rig("faster", gworld());
    let a = g.make(&[("wb-gen-length", LONG), ("wb-gen-quality", BIG)], "A fox");
    g.click(&a, "wb-job-go-yes");
    g.progress(&a, Progress::Ended(Err(JobFailure::Oom)));
    assert_eq!(
        g.job(&a).state,
        State::Failed(Cause::Memory { faster: true })
    );
    assert_eq!(labels(&g.tree(&a))[..2], ["Make the faster one", "Retry"]);
    g.click(&a, "wb-job-faster");
    let r = g.record(&a);
    assert_eq!(
        (r.length_id.as_str(), r.quality_id.as_str()),
        ("short", "draft")
    );
    assert_eq!(g.started().last().unwrap().size_key, "832x480x49x12");
    assert_eq!(g.job(&a).state, State::Making);
}

#[test]
fn a_finished_video_offers_another_like_it_with_a_new_seed_and_name() {
    let mut g = gen_rig("another", gworld());
    let a = g.make(&[], "A fox");
    let name = format!("{}.mp4", g.started()[0].stem);
    std::fs::write(g.w.outputs.join(&name), b"video").unwrap();
    g.progress(
        &a,
        Progress::Ended(Ok(Outcome::Done(Done {
            files: vec![name],
            took: Took {
                queue_s: 0,
                load_s: None,
                run_s: 20,
            },
            cold: false,
        }))),
    );
    let t = g.open(&a);
    assert!(
        labels(&t).contains(&"Make another like this (about 20 seconds)".to_string()),
        "{:?}",
        labels(&t)
    );
    g.tick(5);
    g.click(&a, "wb-job-another");
    assert_eq!(g.app.generate().store().jobs().len(), 2);
    let runs = g.started();
    assert_eq!(runs.len(), 2);
    assert_ne!(runs[0].id, runs[1].id);
    assert_ne!(runs[0].stem, runs[1].stem);
    let seed = |r: &Run| {
        r.values
            .iter()
            .find(|(k, _)| k == "seed")
            .unwrap()
            .1
            .clone()
    };
    assert_ne!(seed(&runs[0]), seed(&runs[1]));
    assert_eq!(value_of(&g.tree(&a), "wb-job-said"), words::STARTED_ANOTHER);
}

#[test]
fn change_it_and_make_another_is_a_form_and_make_it_starts_a_new_job() {
    let mut g = gen_rig("change", gworld());
    let a = g.make(&[], "A fox");
    g.progress(&a, Progress::Ended(Err(JobFailure::Failed("odd"))));
    let t = g.open(&a);
    assert!(find(&t, "wb-job-change").is_some());
    let r = g.press(&a, "wb-gen-quality", "change", json!(BIG));
    assert!(r.get("error").is_none(), "{r}");
    let t = g.tree(&a);
    assert_eq!(text_of(find(&t, "wb-gen-quality").unwrap(), "value"), BIG);
    let f = g.field(&a);
    assert_eq!(text_of(find(&t, &f).unwrap(), "value"), "A fox");
    g.tick(3);
    let r = g.press(&a, &f, "submit", json!("A fox, again"));
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(g.app.generate().store().jobs().len(), 2);
    assert_eq!(g.job(&a).state, State::Failed(Cause::Other));
}

#[test]
fn change_it_on_the_card_turns_the_job_into_a_new_page_with_its_words() {
    let mut g = gen_rig("card-change", gworld());
    let a = g.make(
        &[("wb-gen-length", LONG), ("wb-gen-quality", BIG)],
        "A long fox",
    );
    g.click(&a, "wb-job-go-change");
    assert!(g.w.jobs().get(&a).is_none());
    let t = g.tree(&a);
    assert!(find(&t, "wb-gen-new").is_some());
    let f = g.field(&a);
    assert_eq!(text_of(find(&t, &f).unwrap(), "value"), "A long fox");
    assert_eq!(text_of(find(&t, "wb-gen-length").unwrap(), "value"), LONG);
    assert!(g.started().is_empty());
}

// ---- 10: what a restart leaves ----

#[test]
fn a_restart_ends_what_was_waiting_or_being_made_with_its_own_words() {
    let w = world("restart");
    let mut jobs = w.jobs();
    for (n, s) in [
        (1, State::Making),
        (2, State::Waiting),
        (3, State::NeedsGo),
        (4, State::Done),
    ] {
        let j = job(n, Kind::Video, s, "X");
        jobs.put(j.clone(), Some(&gdetail(&j))).unwrap();
    }
    // Opening the store alone changes nothing (the G5a fixtures have waiting jobs).
    let mut g = Generate::new(&w.gen_dir(), &w.outputs, true);
    assert_eq!(g.store().get(&jid(2)).unwrap().state, State::Waiting);
    g.after_restart();
    let st = |n| g.store().get(&jid(n)).unwrap().state.clone();
    assert_eq!(st(1), State::Failed(Cause::Closed));
    assert_eq!(st(2), State::Failed(Cause::ClosedWaiting));
    assert_eq!(st(3), State::Failed(Cause::ClosedWaiting));
    assert_eq!(st(4), State::Done);
    assert_eq!(
        w.jobs().get(&jid(2)).unwrap().state,
        State::Failed(Cause::ClosedWaiting)
    );
    assert_eq!(
        words::CLOSED_WAITING,
        "Hideout closed before this one started, so it wasn't made. Press Make it again."
    );
    let _ = std::fs::remove_dir_all(&w.root);
}

// ---- 11: the saved model ----

#[test]
fn a_saved_model_the_app_no_longer_lists_is_named_and_its_key_is_not_rewritten() {
    let mut g = gen_rig_with("unlisted", gworld(), true, Surface::NORMAL, |w, _| {
        std::fs::write(
            w.data.join("workbench.toml"),
            "[generate]\nvideo_model = \"old-one\"\nvideo_model_title = \"Old One\"\nshape = \"square\"\n",
        )
        .unwrap();
    });
    let before = std::fs::read(g.w.data.join("workbench.toml")).unwrap();
    let (_, t) = g.new_page();
    assert_eq!(
        value_of(&t, "wb-gen-note"),
        words::v5(Some("Old One"), "MiniMax H3")
    );
    assert!(value_of(&t, "wb-gen-note").contains("Old One, the video model you picked"));
    assert_eq!(
        text_of(find(&t, "wb-gen-shape").unwrap(), "value"),
        "Square"
    );
    assert_eq!(
        std::fs::read(g.w.data.join("workbench.toml")).unwrap(),
        before
    );
    // Without a title saved, it still says so.
    std::fs::write(
        g.w.data.join("workbench.toml"),
        "[generate]\nvideo_model = \"old-one\"\n",
    )
    .unwrap();
    let (_, t) = g.new_page();
    assert_eq!(value_of(&t, "wb-gen-note"), words::v5(None, "MiniMax H3"));
    assert!(
        value_of(&t, "wb-gen-note").starts_with("The video model you picked isn't in this version")
    );
}

// ---- 12: names and collisions ----

#[test]
fn file_names_come_from_time_and_kind_and_never_replace_a_file() {
    let mut g = gen_rig("names-g5b", gworld());
    let stem = "2026-12-11_14-40-00_video";
    std::fs::write(g.w.outputs.join(format!("{stem}.mp4")), b"mine").unwrap();
    std::fs::write(g.w.outputs.join(format!("{stem}_2-1.webm")), b"mine too").unwrap();
    let a = g.make(&[], "one");
    assert_eq!(g.started()[0].stem, format!("{stem}_3"));
    g.progress(&a, Progress::Ended(Ok(Outcome::Stopped)));
    // Two in the same second: the second takes the next name while the first is in the line.
    let b = g.make(&[], "two");
    let c = g.make(&[], "three");
    let stems: Vec<_> = [&b, &c].iter().map(|i| g.record(i).stem).collect();
    assert_ne!(stems[0], stems[1]);
    assert!(stems
        .iter()
        .all(|s| s.starts_with(stem) && !s.contains("one") && !s.contains("two")));
    // All 99 taken: nothing is made and nothing is replaced.
    for n in 2..=99 {
        std::fs::write(g.w.outputs.join(format!("{stem}_{n}.mp4")), format!("n{n}")).unwrap();
    }
    let (id, _) = g.new_page();
    let before = g.app.generate().store().jobs().len();
    let r = g.send(&id, "no room");
    assert!(reason(&r).contains("couldn't be saved"), "{r}");
    assert_eq!(g.app.generate().store().jobs().len(), before);
    assert_eq!(
        std::fs::read(g.w.outputs.join(format!("{stem}.mp4"))).unwrap(),
        b"mine"
    );
    assert_eq!(
        std::fs::read(g.w.outputs.join(format!("{stem}_50.mp4"))).unwrap(),
        b"n50"
    );
}

// ---- 13: a private surface keeps no record ----

#[test]
fn a_private_surface_makes_the_job_in_memory_only() {
    let private = Surface {
        records: false,
        files: false,
        paths: false,
        text_titles: false,
        thumb_cache: false,
    };
    let mut g = gen_rig_with("private-make", gworld(), true, private, |_, _| {});
    let a = g.make(&[], "A fox");
    assert_eq!(g.started().len(), 1);
    assert_eq!(g.app.generate().store().jobs().len(), 1);
    assert!(!g.w.gen_dir().join("jobs.json").exists());
    assert!(!g.w.gen_dir().join("jobs").exists());
    g.progress(&a, Progress::Ended(Err(JobFailure::Crashed)));
    assert!(!g.w.gen_dir().join("jobs.json").exists());
    g.open(&a);
    g.click(&a, "wb-job-delete");
    g.click(&a, "wb-job-confirm-yes");
    assert!(g.app.generate().store().jobs().is_empty());
}

// ---- 14: only buttons the page draws are answered ----

#[test]
fn a_press_of_a_control_the_page_never_draws_is_refused() {
    let mut g = gen_rig("refused-press", gworld());
    let a = g.make(&[], "A fox");
    for node in ["wb-job-nothing", "wb-job-show", "wb-job-play"] {
        let r = g.click(&a, node);
        assert!(r.get("error").is_some(), "{node}");
    }
    // A press of a button the state just left only draws the page again.
    let r = g.click(&a, "wb-job-retry");
    assert!(r.get("error").is_none());
    assert_eq!(g.started().len(), 1);
}

// =============================================================================================
// G5b: the kept pages (`workbench-generate-page.json`), which the shell's window-free tests draw
// and the review pictures come from. Written with HIDEOUT_BLESS=1; the existing golden of G5a
// (`workbench-generate.json`) is not touched.

const PAGE_VECTORS: &str = "../hideout-panels/tests/vectors/workbench-generate-page.json";

/// Job ids a test gives: 1, 2, 3 ... so that the kept pages never change with the run.
fn counter() -> hideout_workbench::generate::IdSource {
    let n = Arc::new(AtomicU64::new(0x9000));
    Arc::new(move || n.fetch_add(1, Ordering::SeqCst))
}

fn counted_rig(name: &str, world: draft::World, make: impl FnOnce(&World, &mut Jobs)) -> G {
    let w = self::world(name);
    let mut jobs = w.jobs();
    make(&w, &mut jobs);
    let fake = FakeClient::default();
    let clock = Arc::new(AtomicU64::new(T0));
    let c2 = clock.clone();
    let opts: HashMap<String, Options> = world
        .models
        .iter()
        .map(|m| (m.id().to_string(), Options::parse(OPTS).unwrap()))
        .collect();
    let g = Generate::new(&w.gen_dir(), &w.outputs, true)
        .with_data(&w.data)
        .with_setup(Setup::Installed)
        .with_client(Box::new(fake.clone()))
        .with_options(opts)
        .with_ids(counter())
        .with_clock(Arc::new(move || Stamp::of_epoch(c2.load(Ordering::SeqCst))));
    let app = Service::new(Store::open(&w.data).0, Engine::claude_local(MODEL), "i1")
        .with_generate(g)
        .with_gen_world(world.clone());
    G {
        app,
        hub: Hub::new(),
        w,
        fake,
        world,
        all: Vec::new(),
        n: 100,
        clock,
        trees: HashMap::new(),
        titles: HashMap::new(),
    }
}

fn kept(g: &G, id: &str) -> Value {
    let panel = panel_of(id);
    let set = g
        .all
        .iter()
        .rev()
        .find(|m| m["method"] == "ui.child.set" && m["params"]["panel"] == panel);
    let (title, tree) = match set {
        Some(m) => (
            m["params"]["title"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            m["params"]["tree"].clone(),
        ),
        None => (
            g.titles.get(id).cloned().unwrap_or_default(),
            g.trees.get(id).cloned().expect("a tree"),
        ),
    };
    json!({"child": id, "title": title, "tree": tree})
}

/// The hub shows a refusal's words itself; the review picture stands them in as a line.
fn with_refusal(mut page: Value, words: &str) -> Value {
    page["tree"]["children"].as_array_mut().unwrap().push(
        json!({"type": "value", "id": "wb-gen-refused",
                     "props": {"value": words, "tone": "attention",
                               "live": true, "focus_on_show": true}}),
    );
    page
}

#[test]
fn the_generate_pages_are_kept_for_the_shell_and_the_review() {
    let mut pages = serde_json::Map::new();
    let mut put = |name: &str, page: Value| {
        assert!(pages.insert(name.into(), page).is_none(), "{name} twice");
    };

    // The new page, in every state of the table.
    let mut g = counted_rig("vec-new", gworld(), |_, _| {});
    let (id, _) = g.new_page();
    put("g5-gen-new-video", kept(&g, &id));
    g.pick(&id, "wb-gen-length", LONG);
    g.pick(&id, "wb-gen-quality", BIG);
    put("g5-gen-video-long", kept(&g, &id));
    g.pick(&id, "wb-gen-length", "Short, about 3 seconds");
    g.pick(&id, "wb-gen-shape", "Square");
    put("g5-gen-time-unknown", kept(&g, &id));
    let (id, _) = g.new_page();
    for (name, text, words) in [
        ("g5-gen-empty-refused", "", words::V7),
        ("g5-gen-too-long", &"a".repeat(2001), words::S28),
        (
            "g5-gen-age-refused",
            "a sexual scene with a 12 year old",
            words::AGE,
        ),
    ] {
        let r = g.send(&id, text);
        assert_eq!(reason(&r), words);
        put(name, with_refusal(kept(&g, &id), words));
    }
    // A files check that fails at submit.
    g.set_world(|w| {
        w.models[0].here = 0;
        w.models[1].here = 0;
    });
    let r = g.press(&id, "wb-gen-prompt", "submit", json!("A fox runs"));
    assert!(reason(&r).contains("isn't all on this PC"), "{r}");
    put("g5-gen-stale-at-submit", kept(&g, &id));
    let (id, _) = g.new_page();
    put("g5-gen-model-missing", kept(&g, &id));
    g.set_world(|w| {
        w.models[0].here = 1;
        w.models[0].missing = vec![
            "h3-part-1.safetensors".into(),
            "h3-part-2.safetensors".into(),
        ];
    });
    let (id, _) = g.new_page();
    put("g5-gen-model-partial", kept(&g, &id));
    g.set_world(|w| w.models[1].here = 2);
    let (id, _) = g.new_page();
    g.pick(
        &id,
        "wb-gen-model",
        "MiniMax H3 \u{b7} with sound \u{b7} not on this PC",
    );
    put("g5-gen-model-other", kept(&g, &id));

    for (name, f) in [
        (
            "g5-gen-cant-make-here",
            Box::new(|w: &mut draft::World| w.ready = false) as Mutate,
        ),
        ("g5-gen-cant-set-up", Box::new(|w| w.base = Base::NotSet)),
        ("g5-gen-setting-up", Box::new(|w| w.base = Base::Setting)),
        ("g5-gen-cant-on-this-pc", Box::new(|w| w.base = Base::Cant)),
        ("g5-gen-needs-repair", Box::new(|w| w.base = Base::Repair)),
        ("g5-gen-no-model-in-app", Box::new(|w| w.models.clear())),
    ] {
        let mut w = gworld();
        f(&mut w);
        let mut g = counted_rig(&format!("vec-{name}"), w, |_, _| {});
        let (id, _) = g.new_page();
        put(name, kept(&g, &id));
    }
    for (name, toml) in [
        (
            "g5-gen-model-gone-named",
            "[generate]\nvideo_model = \"old-one\"\nvideo_model_title = \"Old One\"\n",
        ),
        (
            "g5-gen-model-gone-unnamed",
            "[generate]\nvideo_model = \"old-one\"\n",
        ),
    ] {
        let mut g = counted_rig(&format!("vec-{name}"), gworld(), |w, _| {
            std::fs::write(w.data.join("workbench.toml"), toml).unwrap();
        });
        let (id, _) = g.new_page();
        put(name, kept(&g, &id));
    }
    let mut g = counted_rig("vec-gaming", gworld(), |_, _| {});
    g.gaming(true);
    let (id, _) = g.new_page();
    put("g5-gen-gaming", kept(&g, &id));
    g.gaming(false);
    g.reserved(true);
    let (id, _) = g.new_page();
    put("g5-gen-reserved", kept(&g, &id));

    // A job held by a game, and by the card set aside.
    let mut g = counted_rig("vec-held", gworld(), |_, _| {});
    g.gaming(true);
    g.app.set_gaming(true);
    g.app.set_why(Some("game".into()));
    g.app.set_games(Some(hideout_workbench::gaming::Games {
        check: hideout_workbench::gaming::Check::Ok,
        running: vec!["Escape from Tarkov".into()],
        set_aside: Vec::new(),
    }));
    let h = g.make(&[], "A fox waits for the game");
    put("g5-job-waiting-gaming", kept(&g, &h));
    g.reserved(true);
    g.gaming(false);
    put("g5-job-waiting-reserved", kept(&g, &h));

    // A job in each live and ended state.
    let mut g = counted_rig("vec-jobs", gworld(), |_, _| {});
    let a = g.make(&[], "A red fox runs through fresh snow at dawn");
    put("g5-job-getting-ready-folded", kept(&g, &a));
    let b = g.make(&[("wb-gen-quality", BIG)], "A paper boat on a rainy street");
    let c = g.make(&[], "A kite over the dunes");
    put("g5-job-waiting", kept(&g, &c));
    put("g5-job-waiting-with-next", kept(&g, &c));
    g.progress(&a, Progress::Ended(Ok(Outcome::Stopped)));
    put("g5-job-stopped", kept(&g, &a));
    g.progress(&b, Progress::Update(Update::Waiting));
    put("g5-job-getting-ready", kept(&g, &b));
    g.progress(&b, Progress::Update(Update::Working));
    g.tick(20);
    g.progress(&b, Progress::Update(Update::Step { value: 9, max: 30 }));
    put("g5-job-making-meter", kept(&g, &b));
    g.progress(&b, Progress::Slow);
    g.gaming(true);
    put("g5-job-gaming-during", kept(&g, &b));
    g.gaming(false);
    g.click(&b, "wb-job-stop");
    put("g5-job-stopping", kept(&g, &b));
    g.progress(&b, Progress::StuckStop);
    put("g5-job-stuck-stop", kept(&g, &b));
    // Cancelled: a job that was still waiting while another one ran.
    let x = g.make(&[], "A small cloud");
    g.click(&x, "wb-job-cancel");
    put("g5-job-cancelled", kept(&g, &x));
    let d = g.make(
        &[("wb-gen-length", LONG), ("wb-gen-quality", BIG)],
        "A long walk in a forest",
    );
    put("g5-job-needs-go", kept(&g, &d));
    let list = serde_json::to_value(g.app.children()).unwrap();

    // One job at a time, so each ends the way the picture is named.
    let mut g = counted_rig("vec-jobs2", gworld(), |_, _| {});
    let d = g.make(
        &[("wb-gen-length", LONG), ("wb-gen-quality", BIG)],
        "A long walk in a forest",
    );
    g.click(&d, "wb-job-go-faster");
    g.progress(&d, Progress::Ended(Err(JobFailure::Oom)));
    put("g5-job-failed-memory-faster", kept(&g, &d));
    let e = g.make(
        &[
            ("wb-gen-length", "Short, about 3 seconds"),
            ("wb-gen-quality", "Draft, faster"),
        ],
        "A lighthouse in a storm",
    );
    let name = format!("{}.mp4", g.started().last().unwrap().stem);
    std::fs::write(g.w.outputs.join(&name), b"video").unwrap();
    g.progress(
        &e,
        Progress::Ended(Ok(Outcome::Done(Done {
            files: vec![name],
            took: Took {
                queue_s: 0,
                load_s: Some(8),
                run_s: 22,
            },
            cold: false,
        }))),
    );
    g.open(&e);
    put("g5-job-done-video-g5b", kept(&g, &e));
    g.click(&e, "wb-job-another");
    put("g5-job-done-another-said", kept(&g, &e));

    let mut g = counted_rig("vec-jobs3", gworld(), |_, _| {});
    let d = g.make(&[], "A fox in the snow");
    g.progress(&d, Progress::Ended(Err(JobFailure::Crashed)));
    g.click(&d, "wb-job-change-btn");
    put("g5-job-change-open", kept(&g, &d));
    g.set_world(|w| w.models.iter_mut().for_each(|m| m.here = 0));
    g.click(&d, "wb-job-retry");
    put("g5-job-retry-still-gone", kept(&g, &d));

    // Every failure the page can say, from fixtures (the same words as the S4 test).
    let mut f = counted_rig("vec-failed", gworld(), |_, jobs| {
        for (n, c) in causes().into_iter().enumerate() {
            let j = job(
                300 + n as u64,
                Kind::Video,
                State::Failed(c),
                &format!("Failed {n}"),
            );
            jobs.put(j.clone(), Some(&gdetail(&j))).unwrap();
        }
    });
    for (n, c) in causes().iter().enumerate() {
        let id = jid(300 + n as u64);
        f.open(&id);
        let page = json!({"child": id, "title": format!("Failed {n}"), "tree": f.trees[&id]});
        put(&format!("g4-job-failed-{}", slug(c)), page);
    }
    let failed_list = serde_json::to_value(f.app.children()).unwrap();

    let own = g.app.page_tree();
    // Only the refusal line asks for the focus (`focus_on_show`), never a button.
    for (name, page) in &pages {
        let ids = asking(&page["tree"]);
        assert!(ids.iter().all(|i| i == "wb-gen-refused"), "{name}: {ids:?}");
    }
    assert!(asking(&own).is_empty());
    let mut v = json!({"reply": {"panel": "none", "text": ""}, "own": {"page": own},
                       "lists": {"list": list, "failed": failed_list},
                       "pages": Value::Object(pages)});
    let text = fix(&serde_json::to_string_pretty(&v).unwrap());
    v = serde_json::from_str(&text).unwrap();
    let text = serde_json::to_string_pretty(&v).unwrap() + "\n";
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(PAGE_VECTORS);
    if std::env::var_os("HIDEOUT_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let kept = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        kept.replace("\r\n", "\n") == text,
        "{} is not what the states are now; run with HIDEOUT_BLESS=1 and review the diff",
        path.display()
    );
}

fn slug(c: &Cause) -> String {
    let d = format!("{c:?}");
    let name: String = d
        .chars()
        .take_while(|ch| ch.is_alphanumeric())
        .collect::<String>();
    let mut out = String::new();
    for (i, ch) in name.chars().enumerate() {
        if ch.is_uppercase() && i > 0 {
            out.push('-');
        }
        out.push(ch.to_ascii_lowercase());
    }
    match c {
        Cause::Memory { faster: true } => "memory-faster".into(),
        _ => out,
    }
}

/// `wbgen-<name>-<pid>` folder names become `wbgen-<name>`, so that the pages don't change.
fn fix(text: &str) -> String {
    // The list's note cuts a long outputs path in the middle (`words::saved_in`), and how long the
    // path is depends on where cargo builds: put each world's whole path back first, so that the
    // fixed folder below stands in for it however the note cut it.
    let escaped = |s: &str| {
        let q = serde_json::to_string(s).unwrap();
        q[1..q.len() - 1].to_string()
    };
    let text = SCRATCH
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .fold(text.to_string(), |text, root| {
            let outputs = root.join("outputs");
            let cut = words::saved_in(&files::shown_path(&outputs));
            let whole = format!("Saved in {}", outputs.display());
            let text = text.replace(&escaped(&cut), &escaped(&whole));
            // A result's own line cuts the end off a long path (`files::shown_path`).
            std::fs::read_dir(&outputs)
                .into_iter()
                .flatten()
                .flatten()
                .fold(text, |text, f| {
                    let cut = words::file_line(&files::shown_path(&f.path()));
                    let whole = words::file_line(&f.path().display().to_string());
                    text.replace(&escaped(&cut), &escaped(&whole))
                })
        });
    let text = text.as_str();
    // The folder the test binary sits in depends on where cargo builds: a fixed one stands in.
    let dir = std::env::current_exe().unwrap();
    let dir = dir
        .parent()
        .unwrap()
        .to_string_lossy()
        .replace('\\', "\\\\");
    let text = text.replace(&dir, "C:\\\\work\\\\deps");
    let text = text.as_str();
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("wbgen-") {
        out.push_str(&rest[..i]);
        let tail = &rest[i + "wbgen-".len()..];
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .unwrap_or(tail.len());
        let name = &tail[..end];
        let name = match name.rsplit_once('-') {
            Some((n, pid)) if pid.chars().all(|c| c.is_ascii_digit()) => n,
            _ => name,
        };
        out.push_str("wbgen-");
        out.push_str(name);
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

// ---- review fixes: the data reader, a result the job did not name, a full list ----

#[test]
fn the_data_reader_refuses_a_repeated_title_a_page_word_a_huge_file_and_a_huge_number() {
    assert!(Options::parse(&OPTS.replace("Square", "Wide")).is_err());
    assert!(Options::parse(&OPTS.replace("Cinematic", "No style")).is_err());
    assert!(
        Options::parse(&OPTS.replace("about 3 seconds", "about 99999999999999999999 seconds"))
            .is_err()
    );
    assert!(Options::parse(&format!("{OPTS}\n{}", "#".repeat(70_000))).is_err());
}

#[test]
fn a_result_the_job_did_not_name_is_never_listed_as_its_own() {
    let mut g = gen_rig("foreign", gworld());
    let id = g.make(&[], "A fox in the snow");
    let stem = g.started().last().unwrap().stem.clone();
    for (n, name) in ["other.mp4".to_string(), format!("../{stem}.mp4")]
        .into_iter()
        .enumerate()
    {
        let mut g = gen_rig(&format!("foreign-{n}"), gworld());
        let id = g.make(&[], "A fox in the snow");
        g.progress(
            &id,
            Progress::Ended(Ok(Outcome::Done(Done {
                files: vec![name],
                took: Took {
                    queue_s: 0,
                    load_s: None,
                    run_s: 5,
                },
                cold: false,
            }))),
        );
        assert!(matches!(
            g.job(&id).state,
            State::Failed(Cause::RefusedOutput)
        ));
        assert!(g.job(&id).file.is_none());
    }
    drop((g, id));
}

#[test]
fn a_hidden_character_does_not_get_a_description_past_the_age_check() {
    let mut g = gen_rig("hidden", gworld());
    let (id, _) = g.new_page();
    let r = g.send(&id, "n\u{200b}aked c\u{ad}hild, 12yo");
    assert_eq!(reason(&r), words::AGE);
    assert!(g.started().is_empty());
}

/// The line of a job held by Gaming mode: the app's own words that name the cause.
const GAMING_JOB: &str =
    "Paused while you're gaming. Turn off Gaming mode in the tray menu to continue.";

// ---- review of PR 2050: the shipped state, the section gate, the read-only list ----

#[test]
fn a_read_only_list_refuses_make_it_in_its_own_words_and_writes_nothing() {
    let mut g = gen_rig_read_only("ro-make", gworld());
    let (id, _) = g.new_page();
    let r = g.send(&id, "A fox in the snow");
    assert_eq!(reason(&r), words::newer_list("Make it"));
    assert!(!reason(&r).contains("drive"), "{}", reason(&r));
    assert!(g.started().is_empty());
    // Nothing on disk: no index, no record.
    let records = g.w.gen_dir().join("jobs");
    assert!(
        !records.exists() || std::fs::read_dir(&records).unwrap().next().is_none(),
        "a record was written"
    );
    assert!(!g.w.gen_dir().join("jobs.json").exists());
    // The page is still the form, with its field.
    assert!(find(&g.tree(&id), "wb-gen-prompt").is_some());
}

#[test]
fn a_failed_save_removes_only_the_record_this_start_wrote() {
    let w = world("rollback");
    let mut jobs = w.jobs();
    let keep = job(1, Kind::Video, State::Done, "keep");
    jobs.put(keep.clone(), Some(&gdetail(&keep))).unwrap();
    let mine = w.outputs.join("mine.mp4");
    std::fs::write(&mine, b"v").unwrap();
    let note = w.gen_dir().join("jobs").join("note.txt");
    std::fs::write(&note, b"n").unwrap();
    // The index can't be written: a folder sits where the file goes.
    let index = w.gen_dir().join(store::INDEX);
    std::fs::remove_file(&index).unwrap();
    std::fs::create_dir(&index).unwrap();
    let new = job(2, Kind::Video, State::Waiting, "new");
    assert!(jobs.put(new.clone(), Some(&gdetail(&new))).is_err());
    // Not on the list, no record of it; everything else is where it was.
    assert!(jobs.get(&new.id).is_none());
    assert_eq!(jobs.jobs().len(), 1);
    assert!(!jobs.record_path(&new.id).exists());
    assert!(jobs.record_path(&keep.id).exists());
    assert!(note.exists());
    assert!(mine.exists());
    assert!(index.is_dir());
}

#[test]
fn a_full_line_and_a_full_list_are_said_and_write_nothing() {
    let mut g = gen_rig("full-line", gworld());
    for n in 0..33 {
        g.make(&[], &format!("number {n}"));
    }
    let (id, _) = g.new_page();
    let r = g.send(&id, "one too many");
    assert_eq!(reason(&r), words::LINE_FULL);
    assert!(find(&g.tree(&id), "wb-gen-prompt").is_some());

    let mut g = gen_rig_with("full-list", gworld(), true, Surface::NORMAL, |_, jobs| {
        for n in 0..store::MAX_JOBS as u64 {
            jobs.put(job(n + 1, Kind::Video, State::Done, "x"), None)
                .unwrap();
        }
    });
    let (id, _) = g.new_page();
    let r = g.send(&id, "one too many");
    assert_eq!(reason(&r), words::LIST_FULL);
    assert!(g.started().is_empty());
}

#[test]
fn files_that_went_before_submit_keep_the_field_and_the_words_and_show_where_you_look() {
    let mut g = gen_rig("v8", gworld());
    let (id, before) = g.new_page();
    let field_before = g.field(&id);
    assert_eq!(field_before, "wb-gen-prompt");
    let _ = before;
    g.set_world(|w| w.models.iter_mut().for_each(|m| m.here = 0));
    // The hub still shows the page as it was drawn, with its field.
    let r = g.press(
        &id,
        "wb-gen-prompt",
        "submit",
        json!("A fox runs through snow"),
    );
    let said = reason(&r);
    assert!(said.contains("isn't all on this PC"), "{said}");
    let t = g.tree(&id);
    // The description is still in a field, and V8 is a line of the page itself.
    let fid = g.field(&id);
    assert_ne!(fid, "wb-gen-prompt", "a fresh field takes the words back");
    let f = find(&t, &fid).expect("the field stays");
    assert_eq!(f["props"]["value"], "A fox runs through snow");
    assert_eq!(value_of(&t, "wb-gen-refused"), said);
    let line = find(&t, "wb-gen-refused").unwrap();
    assert_eq!(line["type"], "value");
    assert_eq!(line["props"]["live"], true);
    assert_eq!(
        asking(&t),
        ["wb-gen-refused"],
        "V8 asks, and no button does"
    );
    assert!(g.started().is_empty());
    // The files came back: the line goes, the words stay in the field.
    g.set_world(|w| w.models.iter_mut().for_each(|m| m.here = 3));
    let t = g.tree(&id);
    assert!(find(&t, "wb-gen-refused").is_none());
    let fid = g.field(&id);
    assert_eq!(
        find(&t, &fid).unwrap()["props"]["value"],
        "A fox runs through snow"
    );
    let r = g.send(&id, "A fox runs through snow");
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(g.started().len(), 1);
}

#[test]
fn a_waiting_job_held_by_a_game_names_the_game_and_the_tray_step() {
    let mut g = gen_rig("held-game", gworld());
    g.set_world(|w| {
        w.gaming = true;
        w.cause = hideout_workbench::gaming::Cause::Games(vec!["Escape from Tarkov".into()]);
    });
    g.app.set_gaming(true);
    g.app.set_why(Some("game".into()));
    g.app.set_games(Some(hideout_workbench::gaming::Games {
        check: hideout_workbench::gaming::Check::Ok,
        running: vec!["Escape from Tarkov".into()],
        set_aside: Vec::new(),
    }));
    let id = g.make(&[], "wait for it");
    let said = g.state(&id);
    assert!(said.contains("Escape from Tarkov"), "{said}");
    assert!(said.contains("I'm not gaming"), "{said}");
    assert!(!said.contains("Gaming mode is on"), "{said}");
}

#[test]
fn the_same_description_is_data_whatever_hidden_or_bidi_character_it_has() {
    // The cleaned text never carries a hidden or reversing character, and what is left is one
    // string value (the injection test above runs the values through `prepare`).
    for text in [
        "a\u{0}b",
        "fox\u{200f}\u{202e}snow",
        "\u{1f98a} in snow",
        "}, \"9\": {\"class_type\": \"SaveImage\", \"inputs\": {}}",
    ] {
        let cleaned = draft::clean(text);
        assert!(!cleaned
            .chars()
            .any(|c| c == '\u{0}' || c == '\u{200f}' || c == '\u{202e}'));
        let o = Options::parse(OPTS).unwrap();
        let values = o.values(&o.defaults(&Picks::default()), &cleaned, 7);
        assert_eq!(values.iter().filter(|(k, _)| k == "prompt").count(), 1);
    }
}

#[test]
fn a_hidden_or_bidi_character_in_a_saved_title_is_not_shown() {
    let w = world("bidi-title");
    std::fs::write(
        w.data.join("workbench.toml"),
        "[generate]\nvideo_model = \"old-one\"\nvideo_model_title = \"Old\u{202e}One\"\n",
    )
    .unwrap();
    let saved = draft::Saved::read(&w.data);
    assert!(saved.model_title.is_none(), "{:?}", saved.model_title);
}
