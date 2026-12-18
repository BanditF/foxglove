//! The Models section of the Workbench page (G5c, first part) driven whole through the app,
//! window-free and mock-only: sizes come from a fake disk (the real files are many GB), the shell
//! is a recording fake, the data folders are scratch folders next to the test binary (never
//! %TEMP%, never `C:\AI`). Nothing is downloaded, opened or deleted.
//!
//! What must hold:
//! - Where pictures and videos are not drawn, nothing of this is drawn.
//! - Every entry is the pin's: in rank order, with its title, licence line, sound words, size and
//!   files from the data. A size the data doesn't have reads "size not known", never 0.
//! - "On this PC" needs every file at the pin's place with the pinned size; a file of another
//!   size, a folder in its place or a link is not there.
//! - The disk line reads the models drive; an unknown free reading says so.
//! - The model the videos use is the stored pick when the data lists it, else the lowest rank
//!   among those all here, else the lowest rank; only one carries the tag.
//! - Use for videos stores one id in `workbench.toml [generate]`, keeps every other key, and
//!   says what to do next; a model the data doesn't list is refused as stale.
//! - Show files asks the shell for the models folder only; a failure says where the files are.
//! - A model says it is making a video, or that one waits for it, from the job store alone; a
//!   file another model lists says so, only when it is here.
//! - The delete plan keeps what another model on this PC needs, counts only what goes, and
//!   looks at no file.
//! - Every word is in the app's words, every control is named by its visible words.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foxglove_plugin::hideout::Session;
use hideout_workbench::download::disk::{Disk, Part};
use hideout_workbench::generate::files::Opener;
use hideout_workbench::generate::page::Setup;
use hideout_workbench::generate::store::{Busy, Detail, Job, Kind, State, Store as Jobs};
use hideout_workbench::generate::words::Cause;
use hideout_workbench::generate::Generate;
use hideout_workbench::library::{plan, words, DeletePlan, Library, Sizes};
use hideout_workbench::route_comfy::pin::Pin;
use hideout_workbench::route_local::warm::{Alarm, Warm};
use hideout_workbench::route_local::{Held, LocalRoute, LocalSpec, Machine, Ran, Roles};
use hideout_workbench::service::{Engine, Service, PANEL};
use hideout_workbench::store::Store;
use serde_json::{json, Value};

const MODEL: &str = "qwen/qwen4-35b-a3b";
const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-models.json";
const GB: u64 = 1 << 30;

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let root = exe
        .parent()
        .unwrap()
        .join(format!("wblib-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

// ---------------------------------------------------------------------------------------------
// The fake disk: sizes by file name, and the free space.

#[derive(Clone, Default)]
struct Fake {
    /// File name -> size, for the files "on this PC".
    sizes: Arc<Mutex<HashMap<String, u64>>>,
    free: Arc<Mutex<Option<u64>>>,
    /// The folders each file was asked for (the pin's own).
    asked: Arc<Mutex<Vec<PathBuf>>>,
}

impl Sizes for Fake {
    fn plain_size(&self, path: &Path) -> Option<u64> {
        self.asked.lock().unwrap().push(path.to_path_buf());
        let name = path.file_name()?.to_str()?;
        self.sizes.lock().unwrap().get(name).copied()
    }
}

impl Disk for Fake {
    fn free(&self, _: &Path) -> Option<u64> {
        *self.free.lock().unwrap()
    }
    fn open_part(&self, _: &Path) -> io::Result<Box<dyn Part>> {
        Err(io::Error::other("a fake disk holds nothing"))
    }
}

impl Fake {
    /// Every file of the models named (by id) is here, at its pinned size.
    fn have(&self, pin: &Pin, models: &[&str]) {
        for id in models {
            for d in pin.video_model(id).unwrap().download_files(pin) {
                self.sizes.lock().unwrap().insert(d.file.clone(), d.bytes);
            }
        }
    }

    fn free(&self, bytes: Option<u64>) {
        *self.free.lock().unwrap() = bytes;
    }
}

#[derive(Clone, Default)]
struct Rec {
    calls: Arc<Mutex<Vec<PathBuf>>>,
    fail: Arc<Mutex<bool>>,
}

impl Opener for Rec {
    fn show_file(&self, _: &Path) -> io::Result<()> {
        panic!("Show files opens the folder only")
    }
    fn open_folder(&self, folder: &Path) -> io::Result<()> {
        self.calls.lock().unwrap().push(folder.to_path_buf());
        if *self.fail.lock().unwrap() {
            Err(io::Error::other("no"))
        } else {
            Ok(())
        }
    }
    fn play(&self, _: &Path) -> io::Result<()> {
        panic!("nothing is played here")
    }
}

// ---------------------------------------------------------------------------------------------
// The app and a hub.

struct Hub {
    s: Session<io::Empty, Vec<u8>>,
    seen: usize,
}

impl Hub {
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

struct Rig {
    app: Service,
    hub: Hub,
    fake: Fake,
    rec: Rec,
    pin: Pin,
    data: PathBuf,
    root: PathBuf,
}

/// An app with pictures and videos on (`generate` is shown), the shipped pin with its models
/// folder in a scratch folder, and the fake disk.
fn rig_with(name: &str, generate: bool) -> Rig {
    rig_jobs(name, generate, &[])
}

/// Writes one video job per `(state, model id)` into the store of `<data>\generate`.
fn put_jobs(data: &Path, jobs: &[(State, &str)]) {
    let mut store = Jobs::open(&data.join("generate"), true);
    for (n, (state, model)) in jobs.iter().enumerate() {
        let job = Job {
            id: format!("g-{:016x}", n + 1),
            kind: Kind::Video,
            state: state.clone(),
            title: "A lighthouse at dusk".into(),
            at: 1_000 - n as u64,
            opened: false,
            width: 832,
            height: 480,
            seconds: Some(5),
            sound: false,
            file: None,
            poster: None,
            took: None,
        };
        let detail = Detail {
            description: "A lighthouse at dusk".into(),
            model_id: model.to_string(),
            ..Detail::default()
        };
        store.put(job, Some(&detail)).unwrap();
    }
}

/// [`rig_with`], with these jobs already in the store.
fn rig_jobs(name: &str, generate: bool, jobs: &[(State, &str)]) -> Rig {
    let root = scratch(name);
    let data = root.join("data");
    let models = root.join("image-models");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&models).unwrap();
    let mut pin = Pin::shipped().unwrap();
    pin.image_models = models;
    let fake = Fake::default();
    fake.free(Some(120 * GB));
    let rec = Rec::default();
    let library = Library::new(Some(pin.clone()))
        .with_sizes(Arc::new(fake.clone()))
        .with_disk(Arc::new(fake.clone()))
        .with_opener(Arc::new(rec.clone()));
    if !jobs.is_empty() {
        put_jobs(&data, jobs);
    }
    let mut g = Generate::new(&data.join("generate"), &root.join("outputs"), true);
    if generate {
        g = g.with_setup(Setup::Installed);
    }
    let store = Store::open(&data).0;
    let app = Service::new(store, Engine::claude_local(MODEL), "i1")
        .with_generate(g)
        .with_library(library);
    Rig {
        app,
        hub: Hub {
            s: Session::new(io::empty(), Vec::new()),
            seen: 0,
        },
        fake,
        rec,
        pin,
        data,
        root,
    }
}

fn rig(name: &str) -> Rig {
    rig_with(name, true)
}

fn call(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn note(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

impl Rig {
    fn settle(&mut self) -> Vec<Value> {
        let mut got = Vec::new();
        for _ in 0..50 {
            got.extend(self.hub.out(&mut self.app));
            if !self.app.library().pending() {
                break;
            }
            assert!(self.app.pump(Duration::from_secs(60)), "nothing came");
        }
        got.extend(self.hub.out(&mut self.app));
        got
    }

    fn visible(&mut self) -> Vec<Value> {
        self.hub.send(
            &mut self.app,
            note("ui.visibility", json!({"panel": PANEL, "state": "visible"})),
        );
        self.settle()
    }

    fn press(&mut self, n: u64, node: &str) -> Vec<Value> {
        self.hub.send(
            &mut self.app,
            call(
                n,
                "ui.event",
                json!({"panel": PANEL, "node": node, "kind": "click", "value": Value::Null}),
            ),
        );
        self.settle()
    }

    fn page(&self) -> Value {
        self.app.page_tree()
    }

    fn section(&self) -> Option<Value> {
        find(&self.page(), "wb-models").cloned()
    }

    fn settings(&self) -> String {
        std::fs::read_to_string(self.data.join("workbench.toml")).unwrap_or_default()
    }

    fn done(self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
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

fn prop(n: &Value, id: &str, key: &str) -> String {
    find(n, id).unwrap_or_else(|| panic!("no node {id}"))["props"][key]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn reply(out: &[Value], n: u64) -> Value {
    out.iter()
        .find(|m| m["id"] == n && m.get("method").is_none())
        .cloned()
        .expect("an answer")
}

fn ids(n: &Value, out: &mut Vec<String>) {
    out.push(n["id"].as_str().unwrap().to_string());
    for c in n["children"].as_array().into_iter().flatten() {
        ids(c, out);
    }
}

fn state(sec: &Value, model: &str) -> String {
    prop(sec, &format!("wb-model-{model}-state"), "value")
}

fn said_by(sec: &Value, model: &str) -> Option<String> {
    find(sec, &format!("wb-model-{model}-said"))
        .map(|n| n["props"]["value"].as_str().unwrap().to_string())
}

fn buttons(sec: &Value, model: &str) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(n: &Value, out: &mut Vec<String>) {
        if n["type"] == "button" {
            out.push(n["props"]["label"].as_str().unwrap().to_string());
        }
        for c in n["children"].as_array().into_iter().flatten() {
            walk(c, out);
        }
    }
    walk(find(sec, &format!("wb-model-{model}")).unwrap(), &mut out);
    out
}

// ---------------------------------------------------------------------------------------------
// The words a user may read.

const BANNED: [&str; 25] = [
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
    "hub",
    "sha",
    "pin",
];

fn said(v: &Value, out: &mut Vec<String>) {
    const WORDS: [&str; 5] = ["label", "text", "value", "title", "ask"];
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                match x {
                    Value::String(s) if WORDS.contains(&k.as_str()) => out.push(s.clone()),
                    _ => said(x, out),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| said(x, out)),
        _ => {}
    }
}

fn clean(what: &str, sec: &Value) {
    let mut w = Vec::new();
    said(&without_file_names(sec), &mut w);
    assert!(!w.is_empty(), "{what}");
    for text in &w {
        let lower = text.to_lowercase();
        for banned in BANNED {
            assert!(
                !lower
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|x| x == banned),
                "{what}: {text:?} says {banned}"
            );
        }
        assert!(
            !lower.contains("lm studio") && !lower.contains("licence_note"),
            "{what}: {text:?}"
        );
    }
    fn controls(what: &str, n: &Value) {
        match n["type"].as_str().unwrap() {
            "button" => {
                assert!(n["props"].get("a11y_label").is_none(), "{what}: {n}");
                assert!(n["props"]["label"].as_str().is_some_and(|l| !l.is_empty()));
            }
            "value" => assert!(
                n["props"]["label"].as_str().is_some_and(|l| !l.is_empty()),
                "{what}: {n}"
            ),
            _ => {}
        }
        for c in n["children"].as_array().into_iter().flatten() {
            controls(what, c);
        }
    }
    controls(what, sec);
}

/// The section with the lines that are file names dropped: a file's own name is the file's, and
/// is never reworded (it may say what its maker called it).
fn without_file_names(n: &Value) -> Value {
    let mut n = n.clone();
    if let Some(kids) = n["children"].as_array_mut() {
        kids.retain(|c| !c["id"].as_str().is_some_and(|i| i.contains("-file-")));
        for c in kids.iter_mut() {
            *c = without_file_names(c);
        }
    }
    n
}

fn check_page(what: &str, tree: &Value) {
    let panel: hideout_contract::panel::Panel = serde_json::from_value(
        json!({"id": PANEL, "slot": "page", "title": "Workbench", "icon": "chat", "tree": tree}),
    )
    .unwrap();
    hideout_contract::panel::validate(&panel, &hideout_contract::panel::LIMITS)
        .unwrap_or_else(|e| panic!("{what}: {e:?}"));
    let mut all = Vec::new();
    ids(tree, &mut all);
    let mut sorted = all.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(all.len(), sorted.len(), "{what}: a node id is used twice");
    clean(
        what,
        find(tree, "wb-models").unwrap_or_else(|| panic!("{what}: no section")),
    );
}

// ---------------------------------------------------------------------------------------------
// Tests.

#[test]
fn where_pictures_and_videos_are_not_drawn_nothing_of_this_is_drawn() {
    let mut r = rig_with("hidden", false);
    r.visible();
    assert!(r.section().is_none());
    assert!(
        r.fake.asked.lock().unwrap().is_empty(),
        "the disk wasn't read"
    );
    r.done();
}

#[test]
fn the_entries_are_the_pins_in_rank_order_with_the_datas_words() {
    let r = rig("entries");
    let sec = r.section().expect("the section");
    assert_eq!(
        prop(&sec, "wb-models-title", "text")
            .trim_start_matches('#')
            .trim(),
        "Models"
    );
    let mut all = Vec::new();
    ids(&sec, &mut all);
    let order: Vec<&String> = all.iter().filter(|i| i.ends_with("-state")).collect();
    let mut want: Vec<_> = r.pin.video_models.iter().collect();
    want.sort_by_key(|m| m.rank);
    assert_eq!(order.len(), want.len());
    for (got, m) in order.iter().zip(&want) {
        assert_eq!(**got, format!("wb-model-{}-state", m.id));
        let col = format!("wb-model-{}", m.id);
        assert_eq!(prop(&sec, &format!("{col}-licence"), "text"), m.licence);
        assert_eq!(
            prop(&sec, &format!("{col}-use"), "text"),
            format!(
                "Used for: videos {} sound",
                if m.sound { "with" } else { "without" }
            )
        );
        assert_eq!(prop(&sec, &format!("{col}-state"), "label"), m.title);
        // One line per file, the size from the data.
        for (i, d) in m.download_files(&r.pin).iter().enumerate() {
            let line = prop(&sec, &format!("{col}-file-{i}"), "text");
            assert!(line.starts_with(&format!("{} · ", d.file)), "{line}");
        }
        // The files are folded away until asked for.
        assert_eq!(
            find(&sec, &format!("{col}-files")).unwrap()["props"]["open"],
            false
        );
    }
    r.done();
}

#[test]
fn on_this_pc_needs_every_file_at_its_size_and_a_missing_size_is_never_zero() {
    let mut r = rig("sizes");
    let wan = r.pin.video_model("wan-2-1-small").unwrap().clone();
    // Nothing here: a size to download, rounded up, from the data.
    r.visible();
    let sec = r.section().unwrap();
    assert_eq!(
        state(&sec, "wan-2-1-small"),
        "Not on this PC · 9.2 GB to download"
    );
    assert_eq!(
        state(&sec, "minimax-h3"),
        "Not on this PC · 39.2 GB to download · Used for videos"
    );
    // All here: the size on disk, rounded down.
    r.fake.have(&r.pin, &["wan-2-1-small"]);
    r.visible();
    let sec = r.section().unwrap();
    assert_eq!(
        state(&sec, "wan-2-1-small"),
        "On this PC · 9.1 GB · Used for videos"
    );
    // One file of another size is not here: the model isn't, and only that file is still to get.
    let first = wan.download_files(&r.pin)[0].file.clone();
    r.fake.sizes.lock().unwrap().insert(first.clone(), 1234);
    r.visible();
    let sec = r.section().unwrap();
    assert_eq!(
        state(&sec, "wan-2-1-small"),
        "Not all on this PC · 2.7 GB to download"
    );
    // Each line says where its file goes, or that it is here.
    let line =
        |sec: &Value, i: usize| prop(sec, &format!("wb-model-wan-2-1-small-file-{i}"), "text");
    let models = r.pin.image_models.display().to_string();
    assert!(line(&sec, 0).contains(" · goes in "), "{}", line(&sec, 0));
    assert!(line(&sec, 0).contains(&models), "{}", line(&sec, 0));
    assert!(
        line(&sec, 1).ends_with(" · on this PC · also used by Wan 2.2 5B"),
        "{}",
        line(&sec, 1)
    );
    assert!(
        line(&sec, 2).ends_with(" · on this PC"),
        "{}",
        line(&sec, 2)
    );
    assert!(line(&sec, 1).len() > 10 && line(&sec, 2).len() > 10);
    // A file the data gives no size for: size not known, and no number made up.
    let mut pin = r.pin.clone();
    pin.downloads
        .iter_mut()
        .find(|d| d.file == first)
        .unwrap()
        .bytes = 0;
    let library = Library::new(Some(pin))
        .with_sizes(Arc::new(Fake::default()))
        .with_disk(Arc::new(r.fake.clone()));
    let sec = library.section(&r.data, &HashMap::new(), None).unwrap();
    assert_eq!(
        state(&sec, "wan-2-1-small"),
        "Not on this PC · size not known"
    );
    assert!(
        prop(&sec, "wb-model-wan-2-1-small-file-0", "text").contains("· size not known · goes in ")
    );
    r.done();
}

#[test]
fn the_disk_line_reads_the_models_drive_and_an_unknown_reading_says_so() {
    let mut r = rig("disk");
    r.visible();
    let sec = r.section().unwrap();
    let drive = &prop(&sec, "wb-models-disk", "value");
    assert!(
        drive.starts_with("No models on this PC yet. 120 GB free on drive "),
        "{drive}"
    );
    r.fake.have(&r.pin, &["wan-2-1-small"]);
    r.fake.free(Some(120 * GB + GB / 2));
    r.visible();
    let line = prop(&r.section().unwrap(), "wb-models-disk", "value");
    assert!(
        line.starts_with("Models use 9.1 GB. 120.5 GB free on drive "),
        "{line}"
    );
    assert!(!line.ends_with(':') && line.ends_with('.'), "{line}");
    r.fake.free(None);
    r.visible();
    let line = prop(&r.section().unwrap(), "wb-models-disk", "value");
    assert!(
        line.starts_with("Models use 9.1 GB. Free space on drive "),
        "{line}"
    );
    assert!(line.ends_with(" not known."), "{line}");
    assert!(
        !line.contains("free on"),
        "an unknown reading is never enough: {line}"
    );
    r.done();
}

#[test]
fn the_used_model_is_the_pick_else_the_lowest_rank_here_else_the_lowest_rank() {
    let mut r = rig("used");
    let models = r.pin.video_models.clone();
    let tagged = |sec: &Value| -> Vec<String> {
        models
            .iter()
            .filter(|m| state(sec, &m.id).ends_with("Used for videos"))
            .map(|m| m.id.clone())
            .collect()
    };
    // Nothing here: the lowest rank, so the page can name what to get.
    r.visible();
    assert_eq!(tagged(&r.section().unwrap()), ["minimax-h3"]);
    // Only the small one here: it is used, by rank.
    r.fake.have(&r.pin, &["wan-2-1-small"]);
    r.visible();
    assert_eq!(tagged(&r.section().unwrap()), ["wan-2-1-small"]);
    // Both here: the lowest rank.
    r.fake.have(&r.pin, &["minimax-h3"]);
    r.visible();
    assert_eq!(tagged(&r.section().unwrap()), ["minimax-h3"]);
    // A stored pick wins, even for one not here.
    std::fs::write(
        r.data.join("workbench.toml"),
        "[generate]\nvideo_model = \"wan-2-2-5b\"\n",
    )
    .unwrap();
    r.visible();
    assert_eq!(tagged(&r.section().unwrap()), ["wan-2-2-5b"]);
    // A pick the data doesn't list is as if there were none.
    std::fs::write(
        r.data.join("workbench.toml"),
        "[generate]\nvideo_model = \"gone-model\"\n",
    )
    .unwrap();
    r.visible();
    assert_eq!(tagged(&r.section().unwrap()), ["minimax-h3"]);
    r.done();
}

#[test]
fn the_buttons_follow_what_is_on_this_pc_and_what_is_used() {
    let mut r = rig("buttons");
    r.fake.have(&r.pin, &["minimax-h3"]);
    r.visible();
    let sec = r.section().unwrap();
    // The used one has Show files and no Use for videos; the others have Use for videos, and
    // Show files only where something is on this PC.
    // The models folder is there, so every entry can show it.
    assert_eq!(buttons(&sec, "minimax-h3"), ["Show files"]);
    assert_eq!(
        buttons(&sec, "wan-2-1-small"),
        ["Show files", "Use for videos"]
    );
    assert_eq!(
        buttons(&sec, "wan-2-2-5b"),
        ["Show files", "Use for videos"]
    );
    // Nothing offers Delete or Download yet.
    r.done();
}

#[test]
fn use_for_videos_stores_one_key_keeps_the_rest_and_says_what_comes_next() {
    let mut r = rig("use");
    std::fs::write(
        r.data.join("workbench.toml"),
        "engine_install = 'C:\\somewhere'\ncompact_pct = 70\n\n[generate]\nother = 1\n",
    )
    .unwrap();
    r.fake.have(&r.pin, &["wan-2-1-small", "minimax-h3"]);
    r.visible();
    // A model that is on this PC.
    let out = r.press(1, "wb-model-wan-2-1-small-use-for-videos");
    assert!(reply(&out, 1).get("error").is_none(), "{out:?}");
    let text = r.settings();
    let table: toml::Table = toml::from_str(&text).unwrap();
    assert_eq!(
        table["generate"]["video_model"].as_str(),
        Some("wan-2-1-small")
    );
    assert_eq!(table["generate"]["other"].as_integer(), Some(1));
    assert_eq!(table["engine_install"].as_str(), Some("C:\\somewhere"));
    assert_eq!(table["compact_pct"].as_integer(), Some(70));
    let sec = r.section().unwrap();
    assert_eq!(
        said_by(&sec, "wan-2-1-small").unwrap(),
        "Wan 2.1 small is now used for videos."
    );
    assert!(state(&sec, "wan-2-1-small").ends_with("Used for videos"));
    assert!(!state(&sec, "minimax-h3").contains("Used for videos"));
    assert!(!buttons(&sec, "wan-2-1-small").contains(&"Use for videos".to_string()));
    // One that is not: picked all the same, and the line says what to do.
    r.press(2, "wb-model-wan-2-2-5b-use-for-videos");
    let sec = r.section().unwrap();
    let line = said_by(&sec, "wan-2-2-5b").unwrap();
    assert!(
        line.starts_with("Wan 2.2 5B is picked for videos, but it can't be downloaded from here. Put each file where its line under Files says, then come back."),
        "{line}"
    );
    assert!(!line.contains("Download…"), "{line}");
    assert!(
        said_by(&sec, "wan-2-1-small").is_none(),
        "one answer at a time"
    );
    let table: toml::Table = toml::from_str(&r.settings()).unwrap();
    assert_eq!(
        table["generate"]["video_model"].as_str(),
        Some("wan-2-2-5b")
    );
    check_page("use", &r.page());
    r.done();
}

#[test]
fn an_entry_the_data_does_not_list_is_refused_as_stale_and_nothing_is_written() {
    let mut r = rig("stale");
    r.visible();
    for node in [
        "wb-model-gone-use-for-videos",
        "wb-model-minimax-h3x-use-for-videos",
        "wb-model--use-for-videos",
        "wb-model-minimax-h3-no-such-button",
    ] {
        let out = r.press(1, node);
        let rep = reply(&out, 1);
        assert!(rep.get("error").is_some(), "{node}: {rep}");
    }
    assert!(r.settings().is_empty(), "{}", r.settings());
    // A click on a line, which is no control, writes nothing either.
    r.press(2, "wb-model-minimax-h3-licence");
    assert!(r.settings().is_empty());
    r.done();
}

#[test]
fn show_files_opens_the_models_folder_only_and_a_failure_says_where_it_is() {
    let mut r = rig("show");
    r.fake.have(&r.pin, &["minimax-h3"]);
    r.visible();
    let out = r.press(1, "wb-model-minimax-h3-show");
    assert!(reply(&out, 1).get("error").is_none());
    assert_eq!(*r.rec.calls.lock().unwrap(), [r.pin.image_models.clone()]);
    assert!(said_by(&r.section().unwrap(), "minimax-h3").is_none());
    // The shell can't: the line names the folder.
    *r.rec.fail.lock().unwrap() = true;
    r.press(2, "wb-model-minimax-h3-show");
    let line = said_by(&r.section().unwrap(), "minimax-h3").unwrap();
    assert!(
        line.starts_with("Couldn't open File Explorer. The files are in "),
        "{line}"
    );
    assert!(line.ends_with('.'), "{line}");
    // A folder that isn't there is refused before the shell hears of it, and nothing is made.
    std::fs::remove_dir_all(&r.pin.image_models).unwrap();
    let before = r.rec.calls.lock().unwrap().len();
    r.press(3, "wb-model-minimax-h3-show");
    assert_eq!(r.rec.calls.lock().unwrap().len(), before);
    assert!(!r.pin.image_models.exists(), "a press made the folder");
    r.done();
}

#[test]
fn the_files_asked_for_are_the_pins_places_and_nowhere_else() {
    let mut r = rig("places");
    r.visible();
    let asked = r.fake.asked.lock().unwrap().clone();
    assert!(!asked.is_empty());
    for p in &asked {
        let rel = p
            .strip_prefix(&r.pin.image_models)
            .expect("inside the models folder");
        let parts: Vec<_> = rel.components().collect();
        assert_eq!(parts.len(), 2, "{p:?}: a folder and a file, nothing deeper");
        assert!(r
            .pin
            .downloads
            .iter()
            .any(|d| Path::new(&d.folder) == Path::new(parts[0].as_os_str())
                && d.file == parts[1].as_os_str().to_str().unwrap()));
    }
    r.done();
}

#[test]
fn the_real_disk_counts_a_plain_file_of_the_pinned_size_and_nothing_else() {
    use hideout_workbench::library::RealSizes;
    let root = scratch("real");
    std::fs::write(root.join("plain.bin"), b"12345").unwrap();
    std::fs::create_dir_all(root.join("folder.bin")).unwrap();
    assert_eq!(RealSizes.plain_size(&root.join("plain.bin")), Some(5));
    assert_eq!(
        RealSizes.plain_size(&root.join("folder.bin")),
        None,
        "a folder"
    );
    assert_eq!(RealSizes.plain_size(&root.join("nothing.bin")), None);
    #[cfg(windows)]
    {
        // A link needs a privilege some PCs don't give a test; where it can be made it is refused.
        if std::os::windows::fs::symlink_file(root.join("plain.bin"), root.join("link.bin")).is_ok()
        {
            assert_eq!(RealSizes.plain_size(&root.join("link.bin")), None, "a link");
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

fn tone(sec: &Value, model: &str) -> String {
    prop(sec, &format!("wb-model-{model}-state"), "tone")
}

#[test]
fn a_model_says_it_is_making_a_video_or_that_one_waits_for_it() {
    const SMALL: &str = "wan-2-1-small";
    let base = "On this PC · 9.1 GB · Used for videos";
    let cases: [(State, &str, &str); 8] = [
        (State::Making, " · Making a video now", "active"),
        (State::Waiting, " · A video is waiting for it", "ok"),
        (State::NeedsGo, " · A video is waiting for it", "ok"),
        (State::Done, "", "ok"),
        (State::Failed(Cause::Crashed), "", "ok"),
        (State::Stopped, "", "ok"),
        (State::StuckStop, "", "ok"),
        (State::Cancelled, "", "ok"),
    ];
    for (n, (job, tag, want_tone)) in cases.into_iter().enumerate() {
        let mut r = rig_jobs(&format!("busy-{n}"), true, &[(job.clone(), SMALL)]);
        r.fake.have(&r.pin, &[SMALL]);
        r.visible();
        let sec = r.section().unwrap();
        assert_eq!(state(&sec, SMALL), format!("{base}{tag}"), "{job:?}");
        assert_eq!(tone(&sec, SMALL), want_tone, "{job:?}");
        // Another model's job marks no other entry.
        for other in ["minimax-h3", "wan-2-2-5b"] {
            assert!(!state(&sec, other).contains("video is waiting"), "{job:?}");
            assert!(!state(&sec, other).contains("Making"), "{job:?}");
            assert_eq!(tone(&sec, other), "off", "{job:?}");
        }
        check_page(&format!("busy {job:?}"), &r.page());
        r.done();
    }
    // A model not on this PC: a waiting video leaves its tone as it was.
    let mut r = rig_jobs("busy-away", true, &[(State::Waiting, SMALL)]);
    r.visible();
    let sec = r.section().unwrap();
    assert_eq!(
        state(&sec, SMALL),
        "Not on this PC · 9.2 GB to download · A video is waiting for it"
    );
    assert_eq!(tone(&sec, SMALL), "off");
    r.done();
}

#[test]
fn the_job_store_says_the_stronger_of_making_and_waiting_and_skips_a_job_with_no_model() {
    let root = scratch("busy-map");
    // The waiting job is the newer one in the first pair and the older one in the second.
    put_jobs(
        &root,
        &[
            (State::Waiting, "a"),
            (State::Making, "a"),
            (State::Making, "b"),
            (State::NeedsGo, "b"),
            (State::Waiting, "c"),
            (State::Making, ""),
            (State::Done, "d"),
        ],
    );
    let busy = Jobs::open(&root.join("generate"), false).busy_models();
    let want: HashMap<String, Busy> = [
        ("a".to_string(), Busy::Making),
        ("b".to_string(), Busy::Making),
        ("c".to_string(), Busy::Waiting),
    ]
    .into();
    assert_eq!(busy, want);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_shared_file_on_this_pc_says_which_other_model_lists_it() {
    let mut r = rig("shared");
    r.visible();
    let lines = |sec: &Value| -> Vec<String> {
        let mut all = Vec::new();
        ids(sec, &mut all);
        all.iter()
            .filter(|i| i.contains("-file-"))
            .map(|i| prop(sec, i, "text"))
            .filter(|t| t.contains("also used by"))
            .collect()
    };
    // Not here: no mark.
    assert!(lines(&r.section().unwrap()).is_empty());
    r.fake.have(&r.pin, &["wan-2-1-small"]);
    r.visible();
    let sec = r.section().unwrap();
    // The one shared file, under both models that list it, each naming the other.
    let marked = lines(&sec);
    assert_eq!(marked.len(), 2, "{marked:?}");
    let small = prop(&sec, "wb-model-wan-2-1-small-file-1", "text");
    assert!(small.starts_with("umt5_xxl"), "{small}");
    assert!(
        small.ends_with(" · on this PC · also used by Wan 2.2 5B"),
        "{small}"
    );
    let big = prop(&sec, "wb-model-wan-2-2-5b-file-1", "text");
    assert!(
        big.ends_with(" · on this PC · also used by Wan 2.1 small"),
        "{big}"
    );
    assert_eq!(words::also_used_by(&[]), "");
    assert_eq!(words::also_used_by(&["A", "B"]), " · also used by A and B");
    assert_eq!(
        words::also_used_by(&["A", "B", "C"]),
        " · also used by A, B and C"
    );
    r.done();
}

/// The sizes of these downloads as the pin has them.
fn sizes_of(pin: &Pin, ids: &[&str]) -> HashMap<String, u64> {
    ids.iter()
        .map(|id| {
            let d = pin.downloads.iter().find(|d| d.id == *id).unwrap();
            (d.id.clone(), d.bytes)
        })
        .collect()
}

fn going(p: &DeletePlan) -> Vec<&str> {
    p.goes.iter().map(|g| g.file.as_str()).collect()
}

const SMALL_MODEL: &str = "wan-2-1-t2v-1-3b-model";
const READER: &str = "wan-text-reader";
const SMALL_PICTURE: &str = "wan-2-1-picture-decoder";
const BIG_MODEL: &str = "wan-2-2-ti2v-5b-model";
const BIG_PICTURE: &str = "wan-2-2-picture-decoder";

#[test]
fn the_delete_plan_keeps_what_another_model_on_this_pc_needs() {
    let pin = Pin::shipped().unwrap();
    let none = HashMap::new();
    let small = |sizes: &HashMap<String, u64>| plan(&pin, sizes, None, &none, "wan-2-1-small");
    let all = [SMALL_MODEL, READER, SMALL_PICTURE];
    // The other model has nothing else here: it holds nothing back.
    let sizes = sizes_of(&pin, &all);
    let p = small(&sizes).unwrap();
    assert_eq!(going(&p), all);
    assert!(p.stays.is_empty());
    assert_eq!(p.frees, sizes.values().sum::<u64>());
    assert!(p.used && p.refusal.is_none());
    // The other model is partly here: the shared file stays and frees nothing.
    for other in [BIG_MODEL, BIG_PICTURE] {
        let sizes = sizes_of(&pin, &[SMALL_MODEL, READER, SMALL_PICTURE, other]);
        let p = small(&sizes).unwrap();
        assert_eq!(going(&p), [SMALL_MODEL, SMALL_PICTURE]);
        assert_eq!(p.stays.len(), 1);
        assert_eq!(p.stays[0].file, READER);
        assert_eq!(p.stays[0].other, "Wan 2.2 5B");
        assert_eq!(p.frees, sizes[SMALL_MODEL] + sizes[SMALL_PICTURE]);
    }
    // A file of another size is not here: it neither goes nor holds.
    let mut sizes = sizes_of(&pin, &[SMALL_MODEL, READER, BIG_MODEL]);
    sizes.insert(BIG_MODEL.to_string(), 1);
    sizes.insert(SMALL_MODEL.to_string(), 1);
    let p = small(&sizes).unwrap();
    assert_eq!(going(&p), [READER]);
    assert!(p.stays.is_empty());
    assert_eq!(p.frees, sizes[READER]);
}

#[test]
fn the_delete_plan_keeps_the_only_file_of_a_model_that_is_all_here() {
    let mut pin = Pin::shipped().unwrap();
    pin.video_models
        .iter_mut()
        .find(|m| m.id == "wan-2-2-5b")
        .unwrap()
        .files = vec![READER.to_string()];
    let none = HashMap::new();
    let sizes = sizes_of(&pin, &[SMALL_MODEL, READER, SMALL_PICTURE]);
    let p = plan(&pin, &sizes, None, &none, "wan-2-1-small").unwrap();
    assert_eq!(going(&p), [SMALL_MODEL, SMALL_PICTURE]);
    assert_eq!(p.stays.len(), 1);
    assert_eq!(p.stays[0].file, READER);
    assert_eq!(p.stays[0].other, "Wan 2.2 5B");
}

#[test]
fn jobs_left_over_from_a_closed_app_mark_no_model() {
    const SMALL: &str = "wan-2-1-small";
    let mut r = rig("left-over");
    put_jobs(
        &r.data,
        &[
            (State::Making, SMALL),
            (State::Waiting, SMALL),
            (State::NeedsGo, "minimax-h3"),
        ],
    );
    // The store as it was left holds both.
    let left = Jobs::open(&r.data.join("generate"), false).busy_models();
    assert_eq!(left.len(), 2, "{left:?}");
    // The app's own way in: `Service::new` reads the store and marks what didn't finish.
    let library = Library::new(Some(r.pin.clone()))
        .with_sizes(Arc::new(r.fake.clone()))
        .with_disk(Arc::new(r.fake.clone()))
        .with_opener(Arc::new(r.rec.clone()));
    r.app = Service::new(Store::open(&r.data).0, Engine::claude_local(MODEL), "i1")
        .with_library(library);
    r.fake.have(&r.pin, &[SMALL]);
    r.visible();
    assert!(r.app.generate().store().busy_models().is_empty());
    let sec = r.section().unwrap();
    assert_eq!(state(&sec, SMALL), "On this PC · 9.1 GB · Used for videos");
    assert_eq!(tone(&sec, SMALL), "ok");
    assert_eq!(
        state(&sec, "minimax-h3"),
        "Not on this PC · 39.2 GB to download"
    );
    r.done();
}

#[test]
fn the_delete_plan_refuses_a_busy_model_and_offers_nothing_where_nothing_would_go() {
    let pin = Pin::shipped().unwrap();
    let sizes = sizes_of(&pin, &[SMALL_MODEL, READER, BIG_MODEL]);
    for busy in [Busy::Making, Busy::Waiting] {
        let map: HashMap<String, Busy> = [("wan-2-1-small".to_string(), busy)].into();
        let p = plan(&pin, &sizes, None, &map, "wan-2-1-small").unwrap();
        assert_eq!(p.refusal, Some(busy));
        let p = plan(&pin, &sizes, None, &map, "wan-2-2-5b").unwrap();
        assert_eq!(p.refusal, None, "another model's job");
    }
    // Only the shared file is here of the small one, and the big one needs it: nothing goes,
    // and that is no refusal even while busy.
    let held = sizes_of(&pin, &[READER, BIG_MODEL]);
    let map: HashMap<String, Busy> = [("wan-2-1-small".to_string(), Busy::Making)].into();
    let p = plan(&pin, &held, None, &map, "wan-2-1-small").unwrap();
    assert!(p.goes.is_empty() && p.frees == 0 && p.refusal.is_none());
    assert_eq!(p.stays.len(), 1);
    // Nothing here at all, and a model the data doesn't list.
    let p = plan(&pin, &HashMap::new(), None, &map, "wan-2-1-small").unwrap();
    assert!(p.goes.is_empty() && p.stays.is_empty() && p.refusal.is_none());
    assert!(plan(&pin, &sizes, None, &map, "gone-model").is_none());
    // Used: the stored pick, else the default.
    let none = HashMap::new();
    let used = |stored, id| plan(&pin, &sizes, stored, &none, id).unwrap().used;
    assert!(used(Some("wan-2-2-5b"), "wan-2-2-5b"));
    assert!(!used(Some("wan-2-2-5b"), "wan-2-1-small"));
    assert!(used(Some("gone-model"), "minimax-h3"));
}

#[test]
fn the_states_pass_the_contract_in_the_apps_words_and_are_kept() {
    let mut own = serde_json::Map::new();
    let mut case = |name: &str, jobs: &[(State, &str)], setup: &dyn Fn(&mut Rig)| {
        let mut r = rig_jobs(&format!("vec-{name}"), true, jobs);
        setup(&mut r);
        r.visible();
        let tree = r.page();
        check_page(name, &tree);
        // The kept page is the section among the page's own lines; the rest is the Workbench's.
        own.insert(format!("page_{name}"), tree);
        r.done();
    };
    // g5-models-list: the three video models, two on this PC, the lowest rank used.
    case("list", &[], &|r| {
        r.fake
            .have(&r.pin.clone(), &["minimax-h3", "wan-2-1-small"])
    });
    // g5-models-missing: none on this PC, sizes known.
    case("missing", &[], &|_| {});
    // g5-models-video-two: the stand-in is the one used.
    case("video_two", &[], &|r| {
        r.fake
            .have(&r.pin.clone(), &["minimax-h3", "wan-2-1-small"]);
        std::fs::write(
            r.data.join("workbench.toml"),
            "[generate]\nvideo_model = \"wan-2-1-small\"\n",
        )
        .unwrap();
    });
    // g5-models-use-answer: S80, a model on this PC; and one not on it.
    case("use_answer", &[], &|r| {
        r.fake.have(&r.pin.clone(), &["wan-2-1-small"]);
        r.visible();
        r.press(1, "wb-model-wan-2-1-small-use-for-videos");
    });
    case("use_answer_missing", &[], &|r| {
        r.visible();
        r.press(1, "wb-model-wan-2-2-5b-use-for-videos");
    });
    // g5-models-disk-unknown.
    case("disk_unknown", &[], &|r| {
        r.fake.have(&r.pin.clone(), &["wan-2-1-small"]);
        r.fake.free(None);
    });
    // Show files failed.
    case("show_failed", &[], &|r| {
        r.fake.have(&r.pin.clone(), &["minimax-h3"]);
        *r.rec.fail.lock().unwrap() = true;
        r.visible();
        r.press(1, "wb-model-minimax-h3-show");
    });
    // g5-models-busy-making, g5-models-busy-waiting and g5-models-files-shared.
    case("busy_making", &[(State::Making, "wan-2-1-small")], &|r| {
        r.fake.have(&r.pin.clone(), &["wan-2-1-small"])
    });
    case("busy_waiting", &[(State::Waiting, "wan-2-1-small")], &|r| {
        r.fake.have(&r.pin.clone(), &["wan-2-1-small"])
    });
    case("files_shared", &[], &|r| {
        r.fake
            .have(&r.pin.clone(), &["wan-2-1-small", "wan-2-2-5b"])
    });
    // g5-models-chat and g5-models-chat-unchecked: the section alone.
    for (name, listed) in [("chat", true), ("chat_unchecked", false)] {
        let r = rig_jobs(&format!("vec-{name}"), true, &[]);
        r.fake.have(&r.pin, &["wan-2-1-small"]);
        let tree = chat_page(&r, listed);
        check_page(name, &tree);
        own.insert(format!("page_{name}"), tree);
        r.done();
    }
    let mut v = json!({"reply": {"panel": "none", "text": ""}, "own": own});
    // The scratch folders (with this run's process id) as one fixed folder.
    let text = serde_json::to_string_pretty(&v).unwrap() + "\n";
    let text = fix_names(&text);
    v = serde_json::from_str(&text).unwrap();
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

/// The run's scratch folders (`...\wblib-<name>-<pid>`) as fixed ones, so that the kept pages
/// don't change with the machine or the process.
fn fix_names(text: &str) -> String {
    let exe = std::env::current_exe().unwrap();
    let parent = exe.parent().unwrap().display().to_string();
    let escaped = parent.replace('\\', "\\\\");
    let text = text.replace(&escaped, "C:\\\\AI\\\\scratch");
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(i) = rest.find("wblib-") {
        out.push_str(&rest[..i]);
        let tail = &rest[i + "wblib-".len()..];
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(tail.len());
        let name = &tail[..end];
        let name = match name.rsplit_once('-') {
            Some((n, pid)) if pid.chars().all(|c| c.is_ascii_digit()) => n,
            _ => name,
        };
        out.push_str(name);
        rest = &tail[end..];
    }
    out.push_str(rest);
    // The models folder as the shipped data has it.
    let mut text = String::new();
    let mut rest = out.as_str();
    let head = r"C:\\AI\\scratch\\vec-";
    while let Some(i) = rest.find(head) {
        text.push_str(&rest[..i]);
        let tail = &rest[i + head.len()..];
        let skip = r"\\image-models";
        let at = tail.find(skip).expect("the models folder");
        text.push_str(r"C:\\AI\\image-models");
        rest = &tail[at + skip.len()..];
    }
    text.push_str(rest);
    text
}

// ---------------------------------------------------------------------------------------------
// The chat models: the data's entries and the last list read. A fake server, never a real one.

#[derive(Default)]
struct Server {
    models: Vec<Value>,
    lists: std::sync::atomic::AtomicUsize,
}

impl Server {
    fn of(models: Vec<Value>) -> Server {
        Server {
            models,
            ..Server::default()
        }
    }

    fn lists(&self) -> usize {
        self.lists.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Machine for Server {
    fn list(&self, _: Duration) -> Option<Value> {
        self.lists.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Some(json!({"models": self.models}))
    }
    fn tool_present(&self) -> bool {
        true
    }
    fn run_tool(&self, _: &[String], _: Duration) -> Ran {
        panic!("drawing the list runs nothing")
    }
    fn free_vram_mib(&self) -> Option<u64> {
        None
    }
    /// The card is set aside, so the warm-up reads no list by itself.
    fn reserved_file(&self) -> bool {
        true
    }
    fn lock(&self, _: &str, _: Duration, _: &mut dyn FnMut()) -> Option<Held> {
        None
    }
}

fn listed_model(key: &str, size: Option<u64>, loaded: bool) -> Value {
    let inst = if loaded {
        json!([{"id": key, "config": {"context_length": 65536}}])
    } else {
        json!([])
    };
    let mut m = json!({"key": key, "loaded_instances": inst});
    if let Some(s) = size {
        m["size_bytes"] = json!(s);
    }
    m
}

const DEEP: &str = "qwen/qwen4-35b-a3b";
const OLDER: &str = "qwen/qwen3.8-27b";
const QUICK: &str = "inkling-2-mini";

/// The shipped route after its Test read `server`'s list once; None: after no read.
fn chat_route(server: Option<&Server>) -> LocalRoute {
    let route = LocalRoute::new(LocalSpec::shipped());
    if let Some(s) = server {
        route.test(s, None);
    }
    route
}

/// The list the states use: the first loaded, the second with no size, the third sized, the
/// last not listed.
fn some_server() -> Server {
    Server::of(vec![
        listed_model(DEEP, Some(21 * GB), true),
        listed_model(OLDER, None, false),
        listed_model(QUICK, Some(17 * GB), false),
    ])
}

fn chat_section(r: &Rig, roles: &Roles) -> Value {
    let library = Library::new(Some(r.pin.clone()))
        .with_sizes(Arc::new(r.fake.clone()))
        .with_disk(Arc::new(r.fake.clone()));
    library
        .section(&r.data, &HashMap::new(), Some(roles))
        .unwrap()
}

/// `(label, state, tone, uses)` of each chat entry, in the order drawn.
fn chat_rows(sec: &Value) -> Vec<(String, String, String, String)> {
    sec["children"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["id"].as_str().unwrap().starts_with("wb-chat-"))
        .map(|c| {
            let id = c["id"].as_str().unwrap();
            let kids = c["children"].as_array().unwrap();
            assert_eq!(kids.len(), 2, "a state and a uses line only: {c}");
            let state = format!("{id}-state");
            (
                prop(c, &state, "label"),
                prop(c, &state, "value"),
                prop(c, &state, "tone"),
                prop(c, &format!("{id}-use"), "text"),
            )
        })
        .collect()
}

#[test]
fn the_chat_models_come_first_in_role_order_with_what_the_last_list_said() {
    let r = rig("chat");
    let server = some_server();
    let route = chat_route(Some(&server));
    let lists = server.lists();
    let sec = chat_section(&r, &route.roles());
    assert_eq!(server.lists(), lists, "drawing asks the server nothing");
    let rows = chat_rows(&sec);
    let deep = "Used for: Claude on this PC, the deep thinker";
    let quick = "Used for: Claude on this PC, the quick helper";
    let want = [
        (DEEP, "On this PC · 21 GB · Loaded now", "ok", deep),
        (OLDER, "On this PC · size not known", "ok", deep),
        (QUICK, "On this PC · 17 GB", "ok", quick),
        ("gemma-4-12b-it-qat", "Not on this PC", "off", quick),
    ]
    .map(|(a, b, c, d)| (a.to_string(), b.to_string(), c.to_string(), d.to_string()));
    assert_eq!(rows, want);
    // They come before the video models.
    let mut all = Vec::new();
    ids(&sec, &mut all);
    let at = |start: &str| all.iter().position(|i| i.starts_with(start)).unwrap();
    assert!(at("wb-chat-") < at("wb-model-"));
    // No video model is on this PC, chat models are listed: the line doesn't say there are none.
    assert_eq!(
        prop(&sec, "wb-models-disk", "value"),
        format!("120 GB free on drive {}.", drive(&r))
    );
    r.fake.have(&r.pin, &["wan-2-1-small"]);
    let line = prop(&chat_section(&r, &route.roles()), "wb-models-disk", "value");
    assert!(line.starts_with("Video models use 9.1 GB. "), "{line}");
    clean("chat", &sec);
    r.done();
}

fn drive(r: &Rig) -> char {
    r.pin.image_models.to_str().unwrap().chars().next().unwrap()
}

#[test]
fn before_any_list_each_chat_model_is_not_checked_yet_and_roles_order_the_entries() {
    let r = rig("chat-unchecked");
    let route = chat_route(None);
    let rows = chat_rows(&chat_section(&r, &route.roles()));
    assert_eq!(rows.len(), 4);
    for (_, state, tone, _) in &rows {
        assert_eq!((state.as_str(), tone.as_str()), ("Not checked yet", "off"));
    }
    // What the chat models come to isn't known: the line never says there are none.
    assert_eq!(
        prop(&chat_section(&r, &route.roles()), "wb-models-disk", "value"),
        format!("120 GB free on drive {}.", drive(&r))
    );
    // A quick helper listed first in the data still comes after the deep thinker.
    let mut spec = LocalSpec::shipped();
    spec.model.reverse();
    let names: Vec<String> = chat_rows(&chat_section(&r, &LocalRoute::new(spec).roles()))
        .into_iter()
        .map(|r| r.0)
        .collect();
    assert_eq!(
        names,
        ["qwen/qwen3.8-27b", DEEP, "gemma-4-12b-it-qat", QUICK]
    );
    r.done();
}

#[test]
fn the_app_draws_the_chat_models_from_its_own_route_and_asks_nothing() {
    for listed in [false, true] {
        let mut r = rig(if listed { "chat-app" } else { "chat-app-none" });
        let server = Arc::new(some_server());
        let route = chat_route(listed.then_some(server.as_ref()));
        let lists = server.lists();
        let warm = Warm::new(
            route,
            server.clone(),
            Arc::new(|| {}),
            Arc::new(std::time::Instant::now),
        );
        r.app = r.app.with_local(warm, Alarm::default());
        r.visible();
        let rows = chat_rows(&r.section().unwrap());
        assert_eq!(rows.len(), 4);
        assert_eq!(
            rows[0].1,
            if listed {
                "On this PC · 21 GB · Loaded now"
            } else {
                "Not checked yet"
            }
        );
        assert_eq!(server.lists(), lists);
        r.done();
    }
}

#[test]
fn a_listed_size_under_one_byte_is_not_known_never_zero() {
    let r = rig("chat-zero");
    let mut under = listed_model(DEEP, None, false);
    under["size_bytes"] = json!(0.5);
    let server = Server::of(vec![under, listed_model(QUICK, Some(0), false)]);
    let rows = chat_rows(&chat_section(&r, &chat_route(Some(&server)).roles()));
    for name in [DEEP, QUICK] {
        let row = rows.iter().find(|x| x.0 == name).unwrap();
        assert_eq!(row.1, "On this PC · size not known", "{name}");
    }
    r.done();
}

/// The section alone as a page, for the hub's render tests.
fn chat_page(r: &Rig, listed: bool) -> Value {
    let server = some_server();
    let route = chat_route(listed.then_some(&server));
    json!({"type": "column", "id": "wb", "children": [chat_section(r, &route.roles())]})
}
