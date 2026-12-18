//! The Engines block "Pictures and videos on this PC" (G4d part 2, G4f part 2; plan
//! `review\workbench\ux-plan-engines-pictures.md`) driven through the app, window-free and
//! fake-only: this PC's folders, programs and registry are fakes, no process starts, no address is
//! asked of the network, and the data folders are fixed fake paths (nothing is made on the disk).
//!
//! What must hold:
//! - On a PC like this one (other accounts can rename or delete `C:\AI` and the folders below it)
//!   the first draw says Checking, the reading says "Can't be set up here yet" with the folders
//!   listed, and no card or download button is ever drawn (the pre-check).
//! - Every failure of the install maps to its line and the state it lands in, every line that names a
//!   button has it drawn in the same state, and no line says a word the user doesn't know.
//! - A missing reading is "not known", never 0; nothing says Ready unless the install check passed
//!   in this run and a picture can be made in this version.
//! - Only the state value and the answer are live; a whole fresh setup announces at most 8 times.
//! - One yes per file per setup, and one card per model, are the engine's (`comfy_setup.rs`).
//! - The states are kept as `hideout-panels/tests/vectors/workbench-maker.json` for the hub's render
//!   tests (hideout-shell `workbench_maker_tests.rs`); `HIDEOUT_BLESS=1` writes it again.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foxglove_plugin::hideout::Session;
use hideout_workbench::download::card::Item;
use hideout_workbench::download::disk::{Disk, Part};
use hideout_workbench::download::{Card, Destination, Request};
use hideout_workbench::gaming::{Cause, Check, Games};
use hideout_workbench::generate::files::Opener;
use hideout_workbench::generate::Generate;
use hideout_workbench::library::Sizes;
use hideout_workbench::maker::probe::{self, Disked, Found, Seams};
use hideout_workbench::maker::run::{Engine as RunEngine, Job};
use hideout_workbench::maker::words::{self, Cant, Cx, Folder, Land, Problem};
use hideout_workbench::maker::{Ask, Made, Maker, Phase, Ready, Said, Setting, View};
use hideout_workbench::route_comfy::gen::GenFailure;
use hideout_workbench::route_comfy::install::{Fs, Stat, Verdict};
use hideout_workbench::route_comfy::pin::Pin;
use hideout_workbench::route_comfy::setup::fetch::Fetched;
use hideout_workbench::route_comfy::setup::python::{Hive, Registry};
use hideout_workbench::route_comfy::setup::root::{chain_paths, Chain, Fact, Other, Refusal};
use hideout_workbench::route_comfy::setup::{
    unpack, Done, Event, Failure, Program, Step, What, WheelsAsk, WHEELS_YES_ID,
};
use hideout_workbench::service::{Engine, Service, PANEL};
use hideout_workbench::store::Store;
use serde_json::{json, Value};

const MODEL: &str = "qwen/qwen4-35b-a3b";
const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-maker.json";
const GB: u64 = 1 << 30;
const USERS: &str = r"NT AUTHORITY\Authenticated Users";
/// How the account reads in Which folders.
const USERS_SAID: &str = "Authenticated Users (every account that signs in to this PC)";
/// Not a real folder: nothing in these tests reads or writes under it.
const DATA: &str = r"C:\Users\you\AppData\Roaming\Hideout\workbench";

// ---------------------------------------------------------------------------------------------
// The fakes: this PC's folders and programs, the disk and the shell.

fn fact(path: &str) -> Fact {
    Fact {
        path: path.into(),
        exists: true,
        reparse: false,
        owner: r"FOX\you".into(),
        owner_trusted: true,
        others: Vec::new(),
        locked: false,
    }
}

fn users(mask: u32) -> Other {
    Other {
        name: USERS.into(),
        mask,
    }
}

/// A chain for `root` that is fine: the root alone is locked.
fn safe(root: &Path) -> Vec<Fact> {
    let paths = chain_paths(root);
    let n = paths.len();
    paths
        .iter()
        .enumerate()
        .map(|(i, p)| Fact {
            locked: i + 1 == n,
            ..fact(&p.display().to_string())
        })
        .collect()
}

#[derive(Default)]
struct World {
    /// The facts of the install folder's chain (None: unreadable).
    root: Mutex<Option<Vec<Fact>>>,
    /// What is inside the install folder.
    inside: Mutex<Vec<Fact>>,
    /// Programs whose path contains one of these are writable by another account.
    writable: Mutex<Vec<String>>,
    /// The facts of the interpreter's folder.
    py_inside: Mutex<Vec<Fact>>,
    reads: AtomicUsize,
}

struct FakeChain(Arc<World>);

impl Chain for FakeChain {
    fn facts(&self, path: &Path) -> Option<Vec<Fact>> {
        self.0.reads.fetch_add(1, Ordering::SeqCst);
        let text = path.display().to_string();
        if text.ends_with(".exe") || text.ends_with(".dll") {
            let mut f = safe(path);
            if self
                .0
                .writable
                .lock()
                .unwrap()
                .iter()
                .any(|w| text.contains(w.as_str()))
            {
                let n = f.len();
                for fact in &mut f[n - 2..] {
                    fact.others.push(users(0x2));
                }
            }
            return Some(f);
        }
        self.0.root.lock().unwrap().clone()
    }

    fn subtree(&self, path: &Path) -> Option<Vec<Fact>> {
        self.0.reads.fetch_add(1, Ordering::SeqCst);
        if path.display().to_string().to_lowercase().contains("python") {
            Some(self.0.py_inside.lock().unwrap().clone())
        } else {
            Some(self.0.inside.lock().unwrap().clone())
        }
    }
}

/// Nothing is on the disk of this PC: no record, no file.
struct NoFs;

impl Fs for NoFs {
    fn read_text(&self, _: &Path, _: u64) -> io::Result<String> {
        Err(io::Error::from(io::ErrorKind::NotFound))
    }
    fn stat(&self, _: &Path) -> Option<Stat> {
        None
    }
    fn sha256(&self, _: &Path) -> io::Result<String> {
        Err(io::Error::from(io::ErrorKind::NotFound))
    }
    fn plain_parents(&self, _: &Path, _: &Path) -> bool {
        true
    }
}

struct Reg(Option<String>);

impl Registry for Reg {
    fn string(&self, hive: Hive, _: &str, value: Option<&str>) -> Option<String> {
        (hive == Hive::Machine && value == Some("ExecutablePath"))
            .then(|| self.0.clone())
            .flatten()
    }
}

#[derive(Clone, Default)]
struct Disc {
    sizes: Arc<Mutex<HashMap<String, u64>>>,
    free: Arc<Mutex<Option<u64>>>,
}

impl Sizes for Disc {
    fn plain_size(&self, path: &Path) -> Option<u64> {
        let name = path.file_name()?.to_str()?;
        self.sizes.lock().unwrap().get(name).copied()
    }
}

impl Disk for Disc {
    fn free(&self, _: &Path) -> Option<u64> {
        *self.free.lock().unwrap()
    }
    fn open_part(&self, _: &Path) -> io::Result<Box<dyn Part>> {
        Err(io::Error::other("a fake disk holds nothing"))
    }
}

#[derive(Clone, Default)]
struct Rec {
    shown: Arc<Mutex<Vec<PathBuf>>>,
}

impl Opener for Rec {
    fn show_file(&self, f: &Path) -> io::Result<()> {
        self.shown.lock().unwrap().push(f.to_path_buf());
        Ok(())
    }
    fn open_folder(&self, f: &Path) -> io::Result<()> {
        self.shown.lock().unwrap().push(f.to_path_buf());
        Ok(())
    }
    fn play(&self, _: &Path) -> io::Result<()> {
        panic!("nothing is played here")
    }
}

struct Pc {
    world: Arc<World>,
    disc: Disc,
    rec: Rec,
    python: Option<String>,
    uv: bool,
}

impl Pc {
    /// A PC where the install folder and the programs are fine.
    fn fine() -> Pc {
        let pin = Pin::shipped().unwrap();
        let w = World::default();
        *w.root.lock().unwrap() = Some(safe(&pin.root));
        let disc = Disc::default();
        *disc.free.lock().unwrap() = Some(214 * GB);
        Pc {
            world: Arc::new(w),
            disc,
            rec: Rec::default(),
            python: Some(r"C:\Program Files\Python312\python.exe".into()),
            uv: true,
        }
    }

    /// This PC: other accounts can rename or delete `C:\AI`, `C:\AI\runtimes` and
    /// `C:\AI\runtimes\hideout`.
    fn this_pc() -> Pc {
        let pc = Pc::fine();
        let pin = Pin::shipped().unwrap();
        let mut f = safe(&pin.root);
        for x in &mut f {
            if [r"C:\AI", r"C:\AI\runtimes", r"C:\AI\runtimes\hideout"].contains(&x.path.as_str()) {
                x.others.push(users(0x10000));
            }
        }
        *pc.world.root.lock().unwrap() = Some(f);
        pc
    }

    fn seams(&self) -> Seams {
        let uv = self.uv;
        let py = self.python.clone();
        Seams {
            chain: Arc::new(FakeChain(self.world.clone())),
            fs: Arc::new(NoFs),
            registry: Arc::new(Reg(py.clone())),
            env: Arc::new(move |n| (n == "USERPROFILE").then(|| r"C:\Users\you".into())),
            is_file: Arc::new(move |p| {
                let t = p.display().to_string();
                (t.ends_with("uv.exe") && uv)
                    || py.as_deref().is_some_and(|x| x == t)
                    || t.ends_with(".dll")
            }),
            something: Arc::new(|_| false),
            disk: Arc::new(self.disc.clone()),
            sizes: Arc::new(self.disc.clone()),
            opener: Arc::new(self.rec.clone()),
        }
    }

    fn probe(&self) -> Found {
        probe::probe(
            &Pin::shipped().unwrap(),
            &self.seams(),
            Path::new(DATA),
            None,
        )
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

fn app(maker: Maker) -> Service {
    let mut a = app_unheard(maker);
    // The hub has answered: no game runs.
    a.set_gaming(false);
    a
}

/// A service the hub has not yet answered "is a game running?" for.
fn app_unheard(maker: Maker) -> Service {
    // The data folder is a fixed fake: nothing is stored, nothing is read.
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let data = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .join(format!(
            "wbmaker-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data).unwrap();
    let store = Store::open(&data).0;
    Service::new(store, Engine::claude_local(MODEL), "i1")
        .with_generate(Generate::new(
            &data.join("generate"),
            &data.join("outputs"),
            true,
        ))
        .with_maker(maker)
}

fn hub() -> Hub {
    Hub {
        s: Session::new(io::empty(), Vec::new()),
        seen: 0,
    }
}

fn note(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

fn call(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

/// The page comes into sight and everything it asked of the thread pool is answered.
fn visible(app: &mut Service, hub: &mut Hub) {
    hub.send(
        app,
        note("ui.visibility", json!({"panel": PANEL, "state": "visible"})),
    );
    hub.out(app);
    for _ in 0..20 {
        if !app.maker().pending() {
            break;
        }
        assert!(app.pump(Duration::from_secs(30)), "nothing came");
    }
    hub.out(app);
}

fn press(app: &mut Service, hub: &mut Hub, n: u64, node: &str) -> Vec<Value> {
    hub.send(
        app,
        call(
            n,
            "ui.event",
            json!({"panel": PANEL, "node": node, "kind": "click", "value": Value::Null}),
        ),
    );
    let mut got = hub.out(app);
    for _ in 0..20 {
        if !app.maker().pending() {
            break;
        }
        assert!(app.pump(Duration::from_secs(30)), "nothing came");
    }
    got.extend(hub.out(app));
    got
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

fn block(page: &Value) -> Value {
    find(page, "wb-engine-gen")
        .unwrap_or_else(|| panic!("no block in {page}"))
        .clone()
}

fn prop(n: &Value, id: &str, key: &str) -> String {
    find(n, id).unwrap_or_else(|| panic!("no node {id}"))["props"][key]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn ids(n: &Value, out: &mut Vec<String>) {
    out.push(n["id"].as_str().unwrap().to_string());
    for c in n["children"].as_array().into_iter().flatten() {
        ids(c, out);
    }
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

fn buttons(n: &Value) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(n: &Value, out: &mut Vec<String>) {
        if n["type"] == "button" {
            out.push(n["props"]["label"].as_str().unwrap().to_string());
        }
        for c in n["children"].as_array().into_iter().flatten() {
            walk(c, out);
        }
    }
    walk(n, &mut out);
    out
}

fn texts(n: &Value, out: &mut Vec<String>) {
    for k in ["text", "value", "label", "title"] {
        if let Some(s) = n["props"][k].as_str() {
            out.push(s.to_string());
        }
    }
    for c in n["children"].as_array().into_iter().flatten() {
        texts(c, out);
    }
}

// ---------------------------------------------------------------------------------------------
// The words a user may read.

const BANNED: [&str; 24] = [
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
    "venv",
    "lock",
    "requirements",
    "archive",
    "wheel",
    "pip",
    "port",
    "token",
    "sdk",
    "acp",
];

fn assert_clean(what: &str, text: &str) {
    // A folder's path is the folder's, never reworded.
    let text = text.replace(r"C:\AI\runtimes\hideout\comfyui", "<folder>");
    let lower = text.to_lowercase();
    for banned in BANNED {
        assert!(
            !lower
                .split(|c: char| !c.is_alphanumeric())
                .any(|x| x == banned),
            "{what}: {text:?} says {banned}"
        );
    }
    for extra in ["hub", "vram", "lm studio", "install root", "acl"] {
        assert!(
            !lower
                .split(|c: char| !c.is_alphanumeric() && c != ' ')
                .any(|x| x == extra),
            "{what}: {text:?} says {extra}"
        );
    }
}

/// Python and uv are named only where the user must install or move that program.
fn names_a_program(t: &str) -> bool {
    t.contains("Python") || t.split(|c: char| !c.is_alphanumeric()).any(|w| w == "uv")
}

// ---------------------------------------------------------------------------------------------
// The views.

fn pin() -> Pin {
    Pin::shipped().unwrap()
}

fn cx() -> Cx {
    let p = pin();
    probe::context(&p, None)
}

fn minimax() -> probe::ModelNote {
    let p = pin();
    probe::model_note(&p, &Disc::default(), Some("minimax-h3")).unwrap()
}

fn folders_above() -> Vec<Folder> {
    [r"C:\AI", r"C:\AI\runtimes", r"C:\AI\runtimes\hideout"]
        .iter()
        .map(|p| Folder {
            path: (*p).into(),
            why: Problem::Rename(USERS.into()),
        })
        .collect()
}

/// A card for the archive: its size isn't pinned, so it reads "not known".
fn archive_card() -> Card {
    let p = pin();
    let req = hideout_workbench::route_comfy::setup::archive_request(&p);
    let dest = Destination::under(Path::new(DATA)).unwrap();
    let title = req.title.clone();
    Card::new(
        "comfyui-archive",
        &title,
        vec![Item {
            req,
            on_pc: false,
            have: 0,
        }],
        Some(214 * GB),
        &dest,
    )
    .unwrap()
}

/// The video model's card: every file of it, `here` of them already on this PC.
fn model_card(here: usize) -> Card {
    let p = pin();
    let m = p.video_model("minimax-h3").unwrap();
    let items: Vec<Item> = m
        .download_files(&p)
        .iter()
        .enumerate()
        .map(|(i, d)| Item {
            req: Request::from_pin(&p, d),
            on_pc: i < here,
            have: 0,
        })
        .collect();
    let dest = Destination::at(&p.image_models).unwrap();
    Card::new("model-minimax-h3", &m.title, items, Some(214 * GB), &dest).unwrap()
}

fn running(mut card: Card) -> Card {
    use hideout_workbench::download::{Event, Outcome};
    let id = card.control_id(hideout_workbench::download::Button::Download);
    let _ = card.on_control(&id, 1_800_000_000_000);
    card.event(&Event::Started { have: 0 }, 1);
    card.event(
        &Event::Progress {
            done: 21 << 20,
            total: None,
        },
        2000,
    );
    let _ = Outcome::AlreadyThere;
    card
}

fn mismatched(mut card: Card) -> Card {
    use hideout_workbench::download::Outcome;
    let id = card.control_id(hideout_workbench::download::Button::Download);
    let _ = card.on_control(&id, 1_800_000_000_000);
    card.outcome(
        &Outcome::Mismatch {
            want: "a".into(),
            got: "b".into(),
        },
        None,
    );
    card
}

fn setting(step: Option<(usize, usize, Step)>, ask: Ask) -> Phase {
    Phase::Setting(Setting {
        step,
        online: false,
        model: None,
        ask,
        paused: None,
        unheard: false,
    })
}

/// A page whose Engines block is `view`, with Gaming mode and the reservation as given.
struct Case {
    view: View,
    gaming: Option<Vec<String>>,
    reserved: bool,
}

fn plain(view: View) -> Case {
    Case {
        view,
        gaming: None,
        reserved: false,
    }
}

fn v(phase: Phase) -> View {
    View::of(phase, cx())
}

/// The states of the plan, by their render names (`g4-eng-*`).
fn cases() -> Vec<(&'static str, Case)> {
    let p = pin();
    let mm = minimax();
    let landing = |f: &Failure| words::landing(f, &cx(), r"C:\AI");
    let mut out: Vec<(&'static str, Case)> = Vec::new();
    // ---- #1862 part 2 ----
    out.push((
        "g4-eng-not-set-up",
        plain(v(Phase::NotSet {
            free: Some(214 * GB),
            model: Some(mm.clone()),
            line: None,
        })),
    ));
    out.push((
        "g4-eng-not-set-up-free-unknown",
        plain(v(Phase::NotSet {
            free: None,
            model: Some(mm.clone()),
            line: None,
        })),
    ));
    let probed = |name: &'static str, pc: Pc, out: &mut Vec<(&'static str, Case)>| {
        let f = pc.probe();
        let (why, folders) = f.cant.clone().expect("a refusal");
        let mut view = v(Phase::Cant { why, folders });
        view.cx = f.cx;
        out.push((name, plain(view)));
    };
    probed("g4-eng-cant-above-thispc", Pc::this_pc(), &mut out);
    let mut pc = Pc::fine();
    *pc.world.root.lock().unwrap() = Some(safe(&p.root));
    pc.world.writable.lock().unwrap().push("Python312".into());
    pc.world.py_inside.lock().unwrap().clear();
    let mut writable_dir = fact(r"C:\Users\you\AppData\Local\Programs\Python\Python312");
    writable_dir.others.push(users(0x2));
    pc.world.py_inside.lock().unwrap().push(writable_dir);
    pc.python = Some(r"C:\Users\you\AppData\Local\Programs\Python\Python312\python.exe".into());
    probed("g4-eng-cant-tool-python", pc, &mut out);
    let pc = Pc::fine();
    let mut link = fact(r"C:\AI\runtimes\hideout\comfyui\ca3c529cfa8a\app\.venv");
    link.reparse = true;
    let mut other_owner = fact(r"C:\AI\runtimes\hideout\comfyui\work");
    other_owner.owner = r"FOX\someone".into();
    other_owner.owner_trusted = false;
    *pc.world.inside.lock().unwrap() = vec![link, other_owner];
    probed("g4-eng-cant-inside", pc, &mut out);
    let mut pc = Pc::fine();
    pc.uv = false;
    probed("g4-eng-cant-nouv", pc, &mut out);
    out.push((
        "g4-eng-setup-archive-card",
        plain(v(setting(
            Some((2, 12, Step::Archive)),
            Ask::card(&archive_card()),
        ))),
    ));
    out.push((
        "g4-eng-setup-downloading",
        plain(v(setting(
            Some((2, 12, Step::Archive)),
            Ask::card(&running(archive_card())),
        ))),
    ));
    out.push((
        "g4-eng-setup-unpacking",
        plain(v(setting(Some((4, 12, Step::Unpack)), Ask::None))),
    ));
    out.push((
        "g4-eng-setup-parts-question",
        plain(v(setting(
            Some((9, 12, Step::Requirements)),
            Ask::Parts {
                parts: 118,
                hosts: p.wheel_hosts.clone(),
                free: Some(214 * GB),
                drive: "C:".into(),
            },
        ))),
    ));
    out.push((
        "g4-eng-setup-parts",
        plain(v(Phase::Setting(Setting {
            step: Some((9, 12, Step::Requirements)),
            online: true,
            model: None,
            ask: Ask::None,
            paused: None,
            unheard: false,
        }))),
    ));
    out.push((
        "g4-eng-setup-model-card",
        plain(v(Phase::Setting(Setting {
            step: None,
            online: false,
            model: Some((mm.title.clone(), 1, 4)),
            ask: Ask::card(&model_card(1)),
            paused: None,
            unheard: false,
        }))),
    ));
    out.push((
        "g4-eng-setup-paused-gaming",
        plain(v(Phase::Setting(Setting {
            step: Some((5, 12, Step::Swap)),
            online: false,
            model: None,
            ask: Ask::None,
            paused: Some(Cause::Games(vec!["Escape from Tarkov".into()])),
            unheard: false,
        }))),
    ));
    out.push((
        "g4-eng-setup-card-failed",
        plain(v(setting(
            Some((2, 12, Step::Archive)),
            Ask::card(&mismatched(archive_card())),
        ))),
    ));
    out.push((
        "g4-eng-not-finished",
        plain(v(Phase::NotFinished {
            line: None,
            show: false,
        })),
    ));
    let l = landing(&Failure::NoRoom {
        need: 7 * GB,
        free: 5 * GB + GB / 2,
    });
    out.push((
        "g4-eng-noroom",
        plain(v(Phase::NotSet {
            free: Some(5 * GB + GB / 2),
            model: Some(mm.clone()),
            line: l.line,
        })),
    ));
    let mut c = cx();
    c.model = Some(mm.title.clone());
    let l = words::landing(
        &Failure::Fetch {
            what: What::Model("minimax-h3-video-model".into()),
            why: Fetched::Declined,
        },
        &c,
        "",
    );
    out.push((
        "g4-eng-model-declined",
        plain(v(Phase::Declined {
            model: mm.clone(),
            line: l.line.unwrap(),
        })),
    ));
    out.push((
        "g4-eng-needs-repair",
        plain(v(Phase::Repair {
            line: words::needs_repair(&cx().folder),
        })),
    ));
    out.push((
        "g4-eng-narrow-cant-above-thispc",
        plain(v(Phase::Cant {
            why: Cant::Above,
            folders: folders_above(),
        })),
    ));
    out.push((
        "g4-eng-narrow-setup-model-card",
        plain(v(Phase::Setting(Setting {
            step: None,
            online: false,
            model: Some((mm.title.clone(), 1, 4)),
            ask: Ask::card(&model_card(1)),
            paused: None,
            unheard: false,
        }))),
    ));
    out.push((
        "g4-eng-narrow-setup-parts-question",
        plain(v(setting(
            Some((9, 12, Step::Requirements)),
            Ask::Parts {
                parts: 118,
                hosts: p.wheel_hosts.clone(),
                free: Some(214 * GB),
                drive: "C:".into(),
            },
        ))),
    ));
    // ---- #1860 part 2 ----
    // What this build draws: no run can start from here yet.
    let shipped = |phase: Phase| {
        let mut view = v(phase);
        view.runs = false;
        plain(view)
    };
    out.push((
        "g4-eng-shipped-not-set-up",
        shipped(Phase::NotSet {
            free: Some(214 * GB),
            model: Some(mm.clone()),
            line: None,
        }),
    ));
    out.push((
        "g4-eng-shipped-not-finished",
        shipped(Phase::NotFinished {
            line: None,
            show: false,
        }),
    ));
    out.push((
        "g4-eng-shipped-ready-no-model",
        shipped(Phase::Asleep {
            model: Some(mm.clone()),
        }),
    ));
    out.push(("g4-eng-not-checked", plain(v(Phase::NotChecked))));
    out.push(("g4-eng-checking", plain(v(Phase::Checking))));
    out.push((
        "g4-eng-ready-asleep",
        plain(v(Phase::Asleep { model: None })),
    ));
    let mut ok = v(Phase::Asleep { model: None });
    ok.said = Some(Said {
        label: "Check".into(),
        text: words::CHECKED.into(),
        tone: "ok",
    });
    out.push(("g4-eng-ready-checked", plain(ok)));
    out.push(("g4-eng-waking", plain(v(Phase::Waking))));
    out.push((
        "g4-eng-making-video",
        plain(v(Phase::Making { video: true })),
    ));
    out.push(("g4-eng-awake", plain(v(Phase::Awake))));
    out.push((
        "g4-eng-gaming",
        Case {
            view: v(Phase::Asleep { model: None }),
            gaming: Some(vec!["Escape from Tarkov".into()]),
            reserved: false,
        },
    ));
    let mut fin = v(Phase::Making { video: true });
    fin.finishing = Some(true);
    out.push((
        "g4-eng-gaming-finishing",
        Case {
            view: fin,
            gaming: Some(vec!["Escape from Tarkov".into()]),
            reserved: false,
        },
    ));
    out.push((
        "g4-eng-reserved",
        Case {
            view: v(Phase::Asleep { model: None }),
            gaming: None,
            reserved: true,
        },
    ));
    out.push((
        "g4-eng-cant-start-allow",
        plain(v(Phase::CantStart(GenFailure::NotAllowed))),
    ));
    out.push((
        "g4-eng-cant-start-port",
        plain(v(Phase::CantStart(GenFailure::PortTaken))),
    ));
    out.push(("g4-eng-not-ready-version", plain(v(Phase::NotReadyVersion))));
    out.push((
        "g4-eng-narrow-ready-asleep",
        plain(v(Phase::Asleep { model: None })),
    ));
    // Which folders open, with this PC's real folders and long program paths: each path is shown
    // whole (wrapped, never cut), at 100% and 150% and at the narrow width.
    let open = |view: &View| {
        let mut view = view.clone();
        view.folders_open = true;
        plain(view)
    };
    let above = out
        .iter()
        .find(|(n, _)| *n == "g4-eng-cant-above-thispc")
        .map(|(_, c)| c.view.clone())
        .unwrap();
    let python = out
        .iter()
        .find(|(n, _)| *n == "g4-eng-cant-tool-python")
        .map(|(_, c)| c.view.clone())
        .unwrap();
    out.push(("g4-eng-cant-above-thispc-open", open(&above)));
    out.push(("g4-eng-cant-tool-python-open", open(&python)));
    out.push(("g4-eng-narrow-cant-above-thispc-open", open(&above)));
    out.push(("g4-eng-narrow-cant-tool-python-open", open(&python)));
    // ---- #1862 part 2, PR B: what the live run draws ----
    // Set up pressed while a game runs: nothing started, nothing to press, it starts by itself.
    let pressed_in_a_game = || {
        plain(v(Phase::Setting(Setting {
            paused: Some(Cause::Unnamed),
            unheard: false,
            ..Setting::new()
        })))
    };
    out.push(("g4-eng-run-pressed-in-a-game", pressed_in_a_game()));
    out.push(("g4-eng-narrow-run-pressed-in-a-game", pressed_in_a_game()));
    // The model's card waits for its yes, after the last step of the maker's own setup.
    let model_waits = || {
        plain(v(Phase::Setting(Setting {
            step: Some((12, 12, Step::Check)),
            online: false,
            model: Some((mm.title.clone(), 1, 4)),
            ask: Ask::card(&model_card(1)),
            paused: None,
            unheard: false,
        })))
    };
    out.push(("g4-eng-run-model-card-waiting", model_waits()));
    out.push(("g4-eng-narrow-run-model-card-waiting", model_waits()));
    // A download that was stopped half way: the card says what is kept, and its own buttons go on.
    let partial = {
        let p = pin();
        let req = hideout_workbench::route_comfy::setup::archive_request(&p);
        let dest = Destination::under(Path::new(DATA)).unwrap();
        let title = req.title.clone();
        Card::new(
            "comfyui-archive",
            &title,
            vec![Item {
                req,
                on_pc: false,
                have: 21 << 20,
            }],
            Some(214 * GB),
            &dest,
        )
        .unwrap()
    };
    out.push((
        "g4-eng-run-card-paused",
        plain(v(setting(
            Some((2, 12, Step::Archive)),
            Ask::card(&partial),
        ))),
    ));
    // The online parts weren't asked for: what was done is kept, and Carry on is the way back.
    out.push((
        "g4-eng-run-parts-declined",
        plain(v(Phase::NotFinished {
            line: Some(words::PARTS_DECLINED.into()),
            show: false,
        })),
    ));
    // The video model came with the setup.
    let mut done = v(Phase::Asleep { model: None });
    done.said = Some(Said {
        label: words::SET_UP.into(),
        text: words::set_up_done_with(&mm.title),
        tone: "ok",
    });
    out.push(("g4-eng-run-done-with-model", plain(done)));
    out.push((
        "g4-eng-narrow-gaming",
        Case {
            view: v(Phase::Asleep { model: None }),
            gaming: Some(vec!["Escape from Tarkov".into()]),
            reserved: false,
        },
    ));
    out
}

/// The page of a case, as the app draws it.
fn page_of(case: &Case) -> Value {
    let mut a = app(Maker::fixed(case.view.clone()));
    if let Some(games) = &case.gaming {
        a.set_gaming(true);
        a.set_why(Some("game".into()));
        a.set_games(Some(Games {
            check: Check::Ok,
            running: games.clone(),
            set_aside: Vec::new(),
        }));
    }
    if case.reserved {
        a.set_reserved(true);
    }
    a.page_tree()
}

// ---------------------------------------------------------------------------------------------
// Tests: this PC, first draw to the reading.

#[test]
fn on_a_pc_like_this_one_the_block_says_it_cant_be_set_up_before_anything_is_offered() {
    let pc = Pc::this_pc();
    let mut a = app(Maker::new(
        Pin::shipped().unwrap(),
        pc.seams(),
        PathBuf::from(DATA),
        Ready::all(),
    ));
    let mut h = hub();
    // Before the reading: Checking, and nothing to press.
    let first = block(&a.page_tree());
    assert_eq!(
        prop(&first, "wb-engine-gen-state", "value"),
        "Checking\u{2026}"
    );
    assert!(buttons(&first).is_empty());
    assert_eq!(
        pc.world.reads.load(Ordering::SeqCst),
        0,
        "nothing was read before the page was in sight"
    );
    visible(&mut a, &mut h);
    let b = block(&a.page_tree());
    assert_eq!(
        prop(&b, "wb-engine-gen-state", "value"),
        "Can't be set up here yet"
    );
    assert_eq!(
        prop(&b, "wb-engine-gen-state", "label"),
        "Pictures and videos on this PC"
    );
    let line = prop(&b, "wb-engine-gen-line", "text");
    assert!(
        line.starts_with("Other accounts on this PC can rename or delete C:\\AI, a folder the picture and video maker would go inside, so a program could be swapped into it. Windows sets up new folders this way, so nothing is wrong with this PC, and nothing was set up or changed."),
        "{line}"
    );
    assert!(
        line.contains("nothing was set up or changed.")
            && line.ends_with("Then press Check again."),
        "{line}"
    );
    // The three folders, with the account, behind Which folders (closed).
    let list = find(&b, "wb-engine-gen-folders").unwrap();
    assert_eq!(list["props"]["title"], "Which folders");
    assert_eq!(list["props"]["open"], false);
    let rows: Vec<String> = list["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["props"]["text"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        rows,
        [
            format!(r"C:\AI: {USERS_SAID} can rename or delete it"),
            format!(r"C:\AI\runtimes: {USERS_SAID} can rename or delete it"),
            format!(r"C:\AI\runtimes\hideout: {USERS_SAID} can rename or delete it"),
        ]
    );
    // The only button is Check again; no card, no Download, no Set up.
    assert_eq!(buttons(&b), ["Check again"]);
    let mut all = Vec::new();
    ids(&b, &mut all);
    assert!(all.iter().all(|i| !i.starts_with("wb-dl-")), "{all:?}");
    // The page asked the disk and the network of nothing else: no program was judged.
    assert_eq!(
        pc.world.reads.load(Ordering::SeqCst),
        1,
        "only the folder's own chain was read"
    );
    // Drawing again reads nothing (events, not a timer).
    for _ in 0..5 {
        let _ = a.page_tree();
    }
    assert_eq!(pc.world.reads.load(Ordering::SeqCst), 1);
}

#[test]
fn check_again_reads_again_and_a_fixed_pc_says_not_set_up_with_the_free_space_and_the_model() {
    let pc = Pc::this_pc();
    let mut a = app(Maker::new(
        Pin::shipped().unwrap(),
        pc.seams(),
        PathBuf::from(DATA),
        Ready::all(),
    )
    .with_runs(true));
    let mut h = hub();
    visible(&mut a, &mut h);
    // An administrator fixed the folders.
    *pc.world.root.lock().unwrap() = Some(safe(&Pin::shipped().unwrap().root));
    let got = press(&mut a, &mut h, 1, "wb-engine-gen-recheck");
    assert!(got.iter().any(|m| m["id"] == 1), "{got:?}");
    let b = block(&a.page_tree());
    assert_eq!(prop(&b, "wb-engine-gen-state", "value"), "Not set up");
    assert_eq!(prop(&b, "wb-engine-gen-state", "tone"), "off");
    assert_eq!(
        prop(&b, "wb-engine-gen-line", "text"),
        "Pictures and videos are made on this PC by a free picture and video maker. Setting it up takes about 4.3 GB on drive C and asks you before each download. Nothing is sent anywhere."
    );
    let note = prop(&b, "wb-engine-gen-note", "text");
    assert!(
        note.starts_with("214 GB free on drive C. After it, it asks about MiniMax H3 ("),
        "{note}"
    );
    assert!(note.contains("to download), the model used for videos. To use another, press Use for videos under Models first."), "{note}");
    assert_eq!(buttons(&b), ["Set up\u{2026}"]);
    // Free space that can't be read is said so, never 0 or "enough".
    *pc.disc.free.lock().unwrap() = None;
    press(&mut a, &mut h, 2, "wb-engine-gen-check");
    let b = block(&a.page_tree());
    let note = prop(&b, "wb-engine-gen-note", "text");
    assert!(
        note.starts_with("Free space on drive C not known."),
        "{note}"
    );
    assert!(!note.contains(" 0 "), "{note}");
    // A model that is all here is not asked about.
    let p = Pin::shipped().unwrap();
    for d in p.video_model("minimax-h3").unwrap().download_files(&p) {
        pc.disc
            .sizes
            .lock()
            .unwrap()
            .insert(d.file.clone(), d.bytes);
    }
    press(&mut a, &mut h, 3, "wb-engine-gen-check");
    let note = prop(&block(&a.page_tree()), "wb-engine-gen-note", "text");
    assert!(!note.contains("After it"), "{note}");
}

#[test]
fn a_build_that_cant_start_a_run_draws_no_setup_button_and_says_so() {
    let pc = Pc::fine();
    let mut a = app(Maker::new(
        Pin::shipped().unwrap(),
        pc.seams(),
        PathBuf::from(DATA),
        Ready::shipped(),
    ));
    let mut h = hub();
    visible(&mut a, &mut h);
    let b = block(&a.page_tree());
    assert_eq!(prop(&b, "wb-engine-gen-state", "value"), "Not set up");
    assert!(buttons(&b).is_empty(), "{:?}", buttons(&b));
    assert!(prop(&b, "wb-engine-gen-line", "text")
        .ends_with("Update Hideout when a newer version is out."));
    // A press of a control that isn't drawn is a stale page, never a run.
    let got = press(&mut a, &mut h, 1, "wb-engine-gen-setup");
    let r = got.iter().find(|m| m["id"] == 1).unwrap();
    assert!(r.get("error").is_some(), "{r}");
}

#[test]
fn each_program_that_is_missing_or_refused_says_which_and_what_to_do() {
    let one = |pc: Pc| {
        let f = pc.probe();
        let (why, folders) = f.cant.clone().expect("a refusal");
        let top = folders.first().map_or("", |x| x.path.as_str()).to_string();
        (why.clone(), why.line(&f.cx, &top), folders)
    };
    // uv is not there.
    let mut pc = Pc::fine();
    pc.uv = false;
    let (why, line, _) = one(pc);
    assert_eq!(why, Cant::NoUv);
    assert_eq!(line, "Setting up needs uv, a small free program, and it isn't on this PC. Install uv, then press Check again.");
    // Python 3.12 is not in the registry.
    let mut pc = Pc::fine();
    pc.python = None;
    let (why, line, _) = one(pc);
    assert_eq!(why, Cant::NoPython);
    assert!(line.starts_with(
        "Setting up needs Python 3.12 installed for all users, and it isn't on this PC."
    ));
    // uv where other accounts can write it.
    let pc = Pc::fine();
    pc.world.writable.lock().unwrap().push("uv.exe".into());
    let (why, line, folders) = one(pc);
    assert_eq!(why, Cant::Uv);
    assert!(line.starts_with("Setting up runs uv, which is on this PC, but other accounts can change it where it is, so it isn't used."));
    assert!(
        folders
            .iter()
            .all(|f| f.words().ends_with(&format!("{USERS_SAID} can change it"))),
        "{folders:?}"
    );
    assert!(!folders.is_empty());
    // Python where other accounts can write it (the whole folder is judged, not only the file).
    let pc = Pc::fine();
    let mut stdlib = fact(r"C:\Program Files\Python312\Lib\site.py");
    stdlib.others.push(users(0x2));
    pc.world.py_inside.lock().unwrap().push(stdlib);
    let (why, line, folders) = one(pc);
    assert_eq!(why, Cant::Python);
    assert!(line.contains("Reinstall Python 3.12 with \"Install for all users\" ticked"));
    assert_eq!(folders.len(), 1);
    // A reading that fails is a refusal: the folder, and a program.
    let pc = Pc::fine();
    *pc.world.root.lock().unwrap() = None;
    let (why, line, _) = one(pc);
    assert_eq!(why, Cant::Unreadable);
    assert!(
        line.starts_with("Hideout couldn't read who can change C:\\AI\\runtimes\\hideout\\comfyui"),
        "{line}"
    );
    // A folder on the way that is a link, or belongs to another account.
    let pc = Pc::fine();
    let mut f = safe(&Pin::shipped().unwrap().root);
    f[2].reparse = true;
    f[3].owner = r"FOX\someone".into();
    f[3].owner_trusted = false;
    *pc.world.root.lock().unwrap() = Some(f);
    let (why, _, folders) = one(pc);
    assert_eq!(why, Cant::Hard);
    let words: Vec<String> = folders.iter().map(Folder::words).collect();
    assert_eq!(
        words,
        [
            r"C:\AI\runtimes: a link to another place".to_string(),
            r"C:\AI\runtimes\hideout: belongs to FOX\someone".to_string()
        ]
    );
    // The install folder open to other accounts' writes.
    let pc = Pc::fine();
    let mut f = safe(&Pin::shipped().unwrap().root);
    f.last_mut().unwrap().locked = false;
    f.last_mut().unwrap().others.push(users(0x2));
    *pc.world.root.lock().unwrap() = Some(f);
    let (why, line, folders) = one(pc);
    assert_eq!(why, Cant::NotLocked);
    assert!(line.contains("Hideout never changes who can use a folder."));
    assert_eq!(
        folders[0].words(),
        format!(r"C:\AI\runtimes\hideout\comfyui: {USERS_SAID} can change what's in it")
    );
}

#[test]
fn a_long_list_of_folders_stops_at_eight_and_says_how_many_more() {
    let folders: Vec<Folder> = (0..11)
        .map(|i| Folder {
            path: format!(r"C:\AI\f{i}"),
            why: Problem::Link,
        })
        .collect();
    let case = plain(v(Phase::Cant {
        why: Cant::Hard,
        folders,
    }));
    let b = block(&page_of(&case));
    let list = find(&b, "wb-engine-gen-folders").unwrap();
    let rows = list["children"].as_array().unwrap();
    assert_eq!(rows.len(), 9);
    assert_eq!(rows[8]["props"]["text"], "And 3 more.");
}

// ---------------------------------------------------------------------------------------------
// Tests: the words, one by one.

fn every_failure() -> Vec<(&'static str, Failure)> {
    let wheels = {
        // A question as the engine asks it (its key is private): the shipped lock's parts.
        None::<WheelsAsk>
    };
    let _ = wheels;
    let list = |s: &str| vec![s.to_string()];
    let mut v = vec![
        ("gaming", Failure::Gaming(Cause::Games(vec!["Rust".into()]))),
        ("not allowed", Failure::Folder(Refusal::NotAllowed("x"))),
        ("hard", Failure::Folder(Refusal::Hard(list("a")))),
        ("above", Failure::Folder(Refusal::Above(list("a")))),
        ("not locked", Failure::Folder(Refusal::NotLocked)),
        ("unreadable", Failure::Folder(Refusal::Unreadable)),
        ("inside", Failure::Folder(Refusal::Inside(list("a")))),
        (
            "python writable",
            Failure::Program {
                which: Program::Python,
                why: Refusal::Tool(list("a")),
            },
        ),
        (
            "python inside",
            Failure::Program {
                which: Program::Python,
                why: Refusal::Inside(list("a")),
            },
        ),
        (
            "uv writable",
            Failure::Program {
                which: Program::Uv,
                why: Refusal::Tool(list("a")),
            },
        ),
        (
            "program unreadable",
            Failure::Program {
                which: Program::Uv,
                why: Refusal::Unreadable,
            },
        ),
        ("pin", Failure::Pin("x")),
        ("lock differs", Failure::LockDiffers),
        ("repair", Failure::NeedsRepair("x".into())),
        ("check failed", Failure::CheckFailed { first: "x".into() }),
        ("odd", Failure::Odd("x")),
        ("unfinished", Failure::Unfinished("x")),
        (
            "no room",
            Failure::NoRoom {
                need: 7 * GB,
                free: 5 * GB,
            },
        ),
        (
            "archive declined",
            Failure::Fetch {
                what: What::Archive,
                why: Fetched::Declined,
            },
        ),
        (
            "model declined",
            Failure::Fetch {
                what: What::Model("m".into()),
                why: Fetched::Declined,
            },
        ),
        (
            "paused",
            Failure::Fetch {
                what: What::Archive,
                why: Fetched::Stopped(hideout_workbench::download::Why::User),
            },
        ),
        (
            "paused by gaming",
            Failure::Fetch {
                what: What::Archive,
                why: Fetched::Stopped(hideout_workbench::download::Why::Gaming),
            },
        ),
        (
            "no room for the download",
            Failure::Fetch {
                what: What::Archive,
                why: Fetched::NoRoom { need: 2, free: 1 },
            },
        ),
        (
            "unusable",
            Failure::Fetch {
                what: What::Archive,
                why: Fetched::Unusable,
            },
        ),
        ("mismatch", Failure::Mismatch),
        ("corrupt", Failure::Unpack(unpack::Error::Corrupt)),
        ("rejected", Failure::Unpack(unpack::Error::Rejected("x"))),
        ("too big", Failure::Unpack(unpack::Error::TooBig)),
        ("exists", Failure::Unpack(unpack::Error::Exists)),
        ("stopped", Failure::Unpack(unpack::Error::Stopped)),
        (
            "unpack disk",
            Failure::Unpack(unpack::Error::Disk(io::ErrorKind::Other)),
        ),
        ("disk", Failure::Disk(io::ErrorKind::Other)),
        ("no uv", Failure::NoUv),
        ("uv old", Failure::UvOld { found: (0, 9, 1) }),
        ("no python", Failure::NoPython),
        (
            "uv answer",
            Failure::Uv {
                step: Step::Python,
                tail: "t".into(),
            },
        ),
        (
            "uv venv",
            Failure::Uv {
                step: Step::Venv,
                tail: "t".into(),
            },
        ),
        (
            "uv parts",
            Failure::Uv {
                step: Step::Requirements,
                tail: "t".into(),
            },
        ),
        (
            "uv other",
            Failure::Uv {
                step: Step::Lock,
                tail: "t".into(),
            },
        ),
        ("uv timeout", Failure::UvTimeout { step: Step::Venv }),
    ];
    v.push((
        "model failed",
        Failure::Fetch {
            what: What::Model("m".into()),
            why: Fetched::Failed(hideout_workbench::download::card::Fail::Offline),
        },
    ));
    v
}

/// The view a landing leaves the block in, as a page would draw it.
fn view_of(l: &words::Landing) -> View {
    let cx = {
        let mut c = cx();
        c.model = Some("MiniMax H3".into());
        c
    };
    let phase = match &l.land {
        Land::NotSet => Phase::NotSet {
            free: Some(100 * GB),
            model: None,
            line: l.line.clone(),
        },
        Land::Cant(c) => Phase::Cant {
            why: c.clone(),
            folders: Vec::new(),
        },
        Land::Repair => Phase::Repair {
            line: l.line.clone().unwrap(),
        },
        Land::NotFinished => Phase::NotFinished {
            line: l.line.clone(),
            show: l.show_folder,
        },
        Land::Paused(c) => Phase::Setting(Setting {
            paused: Some(c.clone()),
            unheard: false,
            ..Setting::new()
        }),
        Land::Card => setting(
            Some((2, 12, Step::Archive)),
            Ask::card(&mismatched(archive_card())),
        ),
        Land::Question => setting(None, Ask::None),
        Land::ModelDeclined => Phase::Declined {
            model: minimax(),
            line: l.line.clone().unwrap(),
        },
    };
    View::of(phase, cx)
}

#[test]
fn every_failure_lands_in_its_state_with_its_line_and_the_button_it_names() {
    for (name, f) in every_failure() {
        let c = {
            let mut c = cx();
            c.model = Some("MiniMax H3".into());
            c
        };
        let l = words::landing(&f, &c, r"C:\AI");
        let view = view_of(&l);
        let b = block(&tree_of(&view));
        let mut said = Vec::new();
        texts(&b, &mut said);
        for t in &said {
            assert_clean(name, t);
        }
        let labels = buttons(&b);
        // Every "press X" in a line is a button drawn in the same state.
        for t in said.iter().chain(l.said.iter()) {
            for want in named_buttons(t) {
                assert!(
                    labels
                        .iter()
                        .any(|x| x.trim_end_matches('\u{2026}') == want)
                        || l.said.as_deref() == Some(t.as_str()) && view_has(&view, &want),
                    "{name}: {t:?} names {want:?}, the buttons are {labels:?}"
                );
            }
        }
        // Python and uv are named only where the user installs or moves that program.
        if let Some(line) = &l.line {
            let allowed = matches!(
                &l.land,
                Land::Cant(
                    Cant::Python
                        | Cant::Uv
                        | Cant::NoPython
                        | Cant::NoUv
                        | Cant::UvOld { .. }
                        | Cant::UvAnswer
                )
            );
            assert!(allowed || !names_a_program(line), "{name}: {line}");
        }
        // Where it lands.
        let want = match name {
            "gaming" | "stopped" | "paused by gaming" => "Paused",
            "paused" | "no room for the download" | "unusable" | "model failed" => "Needs your yes",
            "not allowed" | "hard" | "above" | "not locked" | "unreadable" | "inside"
            | "python writable" | "python inside" | "uv writable" | "program unreadable"
            | "pin" | "lock differs" | "odd" | "exists" | "no uv" | "uv old" | "no python"
            | "uv answer" => "Can't be set up here yet",
            "repair" | "check failed" => "Needs repair",
            "unfinished" | "uv venv" | "uv parts" | "uv other" | "uv timeout" | "disk"
            | "unpack disk" => "Not finished",
            "no room" | "archive declined" | "mismatch" | "corrupt" | "rejected" | "too big" => {
                "Not set up"
            }
            "model declined" => "Ready, asleep",
            other => panic!("{other}"),
        };
        let got = prop(&b, "wb-engine-gen-state", "value");
        assert_eq!(got, want, "{name}");
    }
}

/// The buttons a line names: "press Check again", "press Carry on", "Press Get MiniMax H3".
fn named_buttons(t: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (i, _) in t.match_indices("ress ") {
        let rest = &t[i + 5..];
        let known = [
            "Check again",
            "Check",
            "Carry on",
            "Set up",
            "Get MiniMax H3",
            "Retry",
            "Download again",
        ];
        if let Some(k) = known.iter().find(|k| rest.starts_with(**k)) {
            out.push((*k).to_string());
        }
    }
    out
}

fn view_has(view: &View, name: &str) -> bool {
    let b = block(&tree_of(view));
    buttons(&b)
        .iter()
        .any(|x| x.trim_end_matches('\u{2026}') == name)
}

fn tree_of(view: &View) -> Value {
    page_of(&plain(view.clone()))
}

#[test]
fn the_exact_lines_of_the_plan() {
    let c = {
        let mut c = cx();
        c.model = Some("MiniMax H3".into());
        c
    };
    let line = |f: Failure| words::landing(&f, &c, r"C:\AI").line.unwrap_or_default();
    assert_eq!(
        line(Failure::NoRoom { need: 7 * GB, free: 5 * GB + GB / 2 }),
        "There isn't enough room on C:: setting up needs 7 GB free and C: has 5.5 GB free. Free up 1.5 GB on C:, then press Set up."
    );
    assert_eq!(
        line(Failure::Mismatch),
        "The download isn't the version that was tested, so it was deleted and nothing was unpacked. Press Set up to download it again."
    );
    assert_eq!(
        line(Failure::Unpack(unpack::Error::Corrupt)),
        "The download is damaged, so it was deleted and nothing was unpacked. Press Set up to download it again."
    );
    assert_eq!(
        line(Failure::UvTimeout { step: Step::Venv }),
        "A step took over 30 minutes, so it was stopped. What was already done is kept. Press Carry on to try again."
    );
    assert_eq!(
        line(Failure::UvOld { found: (0, 9, 1) }),
        "Setting up needs uv 0.12 or newer, and this PC has 0.9.1. Update uv, then press Check again."
    );
    assert_eq!(
        line(Failure::Disk(io::ErrorKind::Other)),
        "The disk wouldn't take the files. Check that drive C has room and isn't failing, then press Carry on."
    );
    assert_eq!(
        line(Failure::Fetch {
            what: What::Model("m".into()),
            why: Fetched::Declined
        }),
        "Set up. MiniMax H3 wasn't downloaded, so videos can't be made yet. Press Get MiniMax H3 when you want it, or pick another under Models."
    );
    // The archive declined is an answer, not a line.
    let l = words::landing(
        &Failure::Fetch {
            what: What::Archive,
            why: Fetched::Declined,
        },
        &c,
        "",
    );
    assert_eq!(
        l.said.as_deref(),
        Some("Nothing was downloaded, so it isn't set up. Press Set up when you want it.")
    );
    assert_eq!(l.land, Land::NotSet);
    // Gaming's words are the setup family's.
    assert_eq!(
        words::landing(&Failure::Gaming(Cause::Unnamed), &c, "").line.unwrap(),
        "Setting up is paused while you're gaming. It carries on by itself when Gaming mode is off in the tray menu."
    );
    assert_eq!(
        Cause::Toggle.setup(),
        "Setting up is paused because you turned on Gaming mode. It carries on by itself when you turn it off in the tray menu."
    );
    assert_eq!(
        Cause::Games(vec!["Escape from Tarkov".into(), "Rust".into()]).setup(),
        "Setting up is paused while Escape from Tarkov and Rust are running. It carries on by itself when the games close, or choose \"I'm not gaming\" in the tray menu."
    );
}

#[test]
fn a_step_is_one_line_and_the_meter_counts_the_steps_this_run_needs() {
    let wants = [
        (
            Step::Root,
            "Checking that only you and Windows can change the folder it goes in\u{2026}",
        ),
        (
            Step::Archive,
            "Downloading the picture and video maker\u{2026}",
        ),
        (
            Step::Verify,
            "Checking the download is the version that was tested\u{2026}",
        ),
        (Step::Unpack, "Unpacking the download\u{2026}"),
        (Step::Swap, "Putting it in place\u{2026}"),
        (
            Step::Python,
            "Finding the programs it runs with on this PC\u{2026}",
        ),
        (Step::Venv, "Making its own space to run in\u{2026}"),
        (Step::Lock, "Reading the list of parts it needs\u{2026}"),
        (Step::Requirements, "Adding its parts from this PC\u{2026}"),
        (Step::Beside, "Telling it where your models are\u{2026}"),
        (Step::Record, "Writing down what was set up\u{2026}"),
        (Step::Check, "Checking everything matches\u{2026}"),
    ];
    for (i, (step, words_)) in wants.iter().enumerate() {
        assert_eq!(&words::step(*step, false), words_);
        let b = block(&page_of(&plain(v(setting(
            Some((i + 1, 12, *step)),
            Ask::None,
        )))));
        assert_eq!(prop(&b, "wb-engine-gen-step", "text"), *words_);
        let m = find(&b, "wb-engine-gen-meter").unwrap();
        assert_eq!(m["props"]["label"], format!("Step {} of 12", i + 1));
        assert_eq!(m["props"]["value"], i + 1);
        assert_eq!(m["props"]["max"], 12);
        assert_eq!(
            prop(&b, "wb-engine-gen-state", "value"),
            "Setting up\u{2026}"
        );
        assert_eq!(prop(&b, "wb-engine-gen-state", "tone"), "active");
    }
    assert_eq!(
        words::step(Step::Requirements, true),
        "Downloading and adding its parts. The first time this can take a while\u{2026}"
    );
    // A run that only checks counts two steps.
    let b = block(&page_of(&plain(v(setting(
        Some((2, 2, Step::Check)),
        Ask::None,
    )))));
    assert_eq!(prop(&b, "wb-engine-gen-meter", "label"), "Step 2 of 2");
    // A model file's turn: the model's title, not the file's.
    assert_eq!(
        words::getting("MiniMax H3", 2, 4),
        "Getting MiniMax H3: 2 of 4 files\u{2026}"
    );
    assert_eq!(
        words::getting("MiniMax H3", 1, 1),
        "Getting MiniMax H3\u{2026}"
    );
}

#[test]
fn the_engine_events_drive_the_block_and_nothing_else() {
    use hideout_workbench::route_comfy::setup::Event;
    let mut s = Setting::new();
    s.on_event(
        &Event::Step {
            n: 1,
            of: 12,
            step: Step::Root,
        },
        "MiniMax H3",
    );
    s.on_event(&Event::Skipped(Step::Verify), "MiniMax H3");
    assert_eq!(s.step, Some((1, 12, Step::Root)));
    s.on_event(
        &Event::Model {
            n: 2,
            of: 5,
            id: "x".into(),
        },
        "MiniMax H3",
    );
    assert_eq!(s.model, Some(("MiniMax H3".into(), 2, 5)));
    s.on_event(
        &Event::Step {
            n: 2,
            of: 12,
            step: Step::Archive,
        },
        "MiniMax H3",
    );
    assert!(s.model.is_none());
}

#[test]
fn the_start_failures_say_check_in_engines_and_retry_on_a_jobs_page() {
    let all = [
        GenFailure::NotAllowed,
        GenFailure::PortTaken,
        GenFailure::StartFailed,
        GenFailure::Unreadable,
        GenFailure::HubRefused { code: 3 },
    ];
    for f in all {
        let e = words::cant_start(&f, words::Form::Engines).unwrap();
        let j = words::cant_start(&f, words::Form::Job).unwrap();
        assert_clean("start", &e);
        assert_clean("start", &j);
        assert!(
            e.contains("press Check") || e.contains("Press Check"),
            "{e}"
        );
        assert!(
            j.contains("press Retry") || j.contains("Press Retry"),
            "{j}"
        );
        assert_ne!(e, j);
    }
    assert_eq!(
        words::cant_start(&GenFailure::NotAllowed, words::Form::Engines).unwrap(),
        "Hideout needs your OK to start the picture and video maker. Press Allow on the Workbench's card on Hideout's Apps page, then press Check."
    );
    // The codes whose words are another's say nothing here.
    for f in [
        GenFailure::Gaming,
        GenFailure::Reserved,
        GenFailure::Busy,
        GenFailure::GpuBusy,
    ] {
        assert!(words::cant_start(&f, words::Form::Engines).is_none());
    }
    // The state itself.
    let b = block(&page_of(&plain(v(Phase::CantStart(GenFailure::PortTaken)))));
    assert_eq!(prop(&b, "wb-engine-gen-state", "value"), "Can't start");
    assert_eq!(buttons(&b), ["Check"]);
}

#[test]
fn a_job_that_didnt_finish_has_its_pages_words() {
    use hideout_workbench::route_comfy::job::JobFailure;
    let w = |f: JobFailure| words::job_failure(&f, true, 3600);
    assert_eq!(
        w(JobFailure::Template("x")),
        "This video can't be made with the picture and video maker on this PC. Nothing was made. Update Hideout, then press Retry."
    );
    assert_eq!(
        words::job_failure(&JobFailure::Template("x"), false, 3600),
        "This picture can't be made with the picture and video maker on this PC. Nothing was made. Update Hideout, then press Retry."
    );
    assert_eq!(
        w(JobFailure::Failed("no event stream")),
        "This version of Hideout can't make pictures or videos yet. Nothing was made. Update Hideout when a newer version is out, then press Retry."
    );
    assert_eq!(
        w(JobFailure::TooLong),
        "This ran for over an hour, so it was stopped. Nothing was saved. Open Change it and make another, pick a shorter length or Draft, then press Make it."
    );
    assert_eq!(
        w(JobFailure::Failed("the job was interrupted")),
        "Making it was stopped from outside Hideout. Nothing was saved. Press Retry."
    );
    assert_eq!(
        w(JobFailure::Failed("an output was refused")),
        "It was made, but its file couldn't be taken in safely, so it was removed. Press Retry."
    );
    assert_eq!(
        w(JobFailure::Failed("something else")),
        "Making this didn't work. Nothing was saved. Press Retry. If it fails again, pick Draft or a shorter length under Change it and make another."
    );
    assert_eq!(
        w(JobFailure::Model {
            model: "MiniMax H3".into(),
            file: "a.safetensors".into()
        }),
        "MiniMax H3 needs a.safetensors, which isn't on this PC. Get it under Models on the Workbench page, then press Retry."
    );
    for f in [
        JobFailure::Crashed,
        JobFailure::Oom,
        JobFailure::Failed("x"),
        JobFailure::Start(GenFailure::PortTaken),
        JobFailure::Start(GenFailure::Gaming),
        JobFailure::Start(GenFailure::Reserved),
        JobFailure::Start(GenFailure::Quitting),
    ] {
        assert_clean("job", &w(f));
    }
}

// ---------------------------------------------------------------------------------------------
// Tests: the state of the block as a whole.

#[test]
fn nothing_says_ready_unless_the_check_passed_and_a_picture_can_be_made() {
    let pc = Pc::fine();
    let p = Pin::shipped().unwrap();
    // The video model is all here.
    for d in p.video_model("minimax-h3").unwrap().download_files(&p) {
        pc.disc
            .sizes
            .lock()
            .unwrap()
            .insert(d.file.clone(), d.bytes);
    }
    let recorded = |disk| {
        let mut f = pc.probe();
        f.disk = disk;
        f
    };
    for (ready, verdict, want) in [
        (Ready::all(), Some(Verdict::Ok), "Ready, asleep"),
        // The version can't make a picture: never Ready.
        (
            Ready::shipped(),
            Some(Verdict::Ok),
            "Not ready in this version",
        ),
        // Not checked in this run.
        (Ready::all(), None, "Not checked yet. Press Check."),
        (
            Ready::all(),
            Some(Verdict::NeedsRepair { first: "x".into() }),
            "Needs repair",
        ),
    ] {
        let mut a = app(Maker::new(
            p.clone(),
            pc.seams(),
            PathBuf::from(DATA),
            ready,
        ));
        let mut h = hub();
        visible(&mut a, &mut h);
        // The reading found a copy that is recorded.
        let mut m = Maker::new(p.clone(), pc.seams(), PathBuf::from(DATA), ready);
        m.made(Made::Probed {
            found: Box::new(recorded(Disked::Recorded)),
            verdict,
            press: Some("Check"),
        });
        let b = block(&app(m).page_tree());
        assert_eq!(prop(&b, "wb-engine-gen-state", "value"), want);
        if want == "Ready, asleep" {
            assert_eq!(
                prop(&b, "wb-engine-gen-line", "text"),
                "It starts when you make a picture or video, and stops 1 minute after the last one to free the graphics card."
            );
            assert_eq!(
                prop(&b, "wb-engine-gen-said", "value"),
                "Checked: everything matches what was set up."
            );
            assert_eq!(prop(&b, "wb-engine-gen-said", "label"), "Check");
        }
    }
    // The reading itself says "Not checked yet" for a copy that is recorded, whatever the version.
    let mut m = Maker::new(p.clone(), pc.seams(), PathBuf::from(DATA), Ready::all());
    m.made(Made::Probed {
        found: Box::new(recorded(Disked::Recorded)),
        verdict: None,
        press: None,
    });
    let b = block(&app(m).page_tree());
    assert_eq!(
        prop(&b, "wb-engine-gen-state", "value"),
        "Not checked yet. Press Check."
    );
    assert_eq!(prop(&b, "wb-engine-gen-state", "tone"), "off");
    // A reading that couldn't start is not known, never Ready.
    let m = Maker::fixed(v(Phase::NotKnown));
    let b = block(&app(m).page_tree());
    assert_eq!(
        prop(&b, "wb-engine-gen-state", "value"),
        "Not known. Press Check."
    );
}

#[test]
fn the_video_model_missing_is_said_with_the_button_to_get_it_and_models() {
    let mm = minimax();
    let pc = Pc::fine();
    let mut m = Maker::new(pin(), pc.seams(), PathBuf::from(DATA), Ready::all()).with_runs(true);
    let mut f = pc.probe();
    f.disk = Disked::Recorded;
    assert!(f.model.as_ref().is_some_and(|x| !x.all_here()));
    m.made(Made::Probed {
        found: Box::new(f),
        verdict: Some(Verdict::Ok),
        press: Some("Check"),
    });
    let b = block(&app(m).page_tree());
    assert_eq!(prop(&b, "wb-engine-gen-state", "value"), "Ready, asleep");
    assert_eq!(
        prop(&b, "wb-engine-gen-line", "text"),
        format!("No video model is on this PC yet, so videos can't be made. Press Get {} to download it, or pick another under Models.", mm.title)
    );
    // This page has no Models section, so Go to Models (which opens it) isn't drawn.
    assert_eq!(
        buttons(&b),
        [format!("Get {}\u{2026}", mm.title), "Check".to_string()]
    );
    // Where the Models section is on the page, it is drawn and opens it.
    let ready = v(Phase::Asleep {
        model: Some(mm.clone()),
    });
    let around = hideout_workbench::maker::Around {
        models: true,
        ..Default::default()
    };
    let b = Maker::fixed(ready).rows(&around).unwrap();
    let models = find(&b, "wb-engine-gen-models").unwrap();
    assert_eq!(models["props"]["opens"], "page#wb-models");
    // Without a run to start, Get is not drawn and the line doesn't name it.
    let mut m = Maker::new(pin(), pc.seams(), PathBuf::from(DATA), Ready::all());
    let mut f = pc.probe();
    f.disk = Disked::Recorded;
    m.made(Made::Probed {
        found: Box::new(f),
        verdict: Some(Verdict::Ok),
        press: None,
    });
    let b = block(&app(m).page_tree());
    assert!(!prop(&b, "wb-engine-gen-line", "text").contains("Press Get"));
    assert_eq!(buttons(&b), ["Check"]);
}

#[test]
fn gaming_the_reservation_and_a_job_still_finishing_are_one_line_each() {
    let cases = cases();
    let get = |name: &str| {
        let (_, c) = cases.iter().find(|(n, _)| *n == name).unwrap();
        block(&page_of(c))
    };
    let g = get("g4-eng-gaming");
    assert_eq!(prop(&g, "wb-engine-gen-state", "value"), "Paused");
    assert_eq!(prop(&g, "wb-engine-gen-state", "tone"), "attention");
    // The section's own gaming line says why; the block adds none of its own.
    assert!(find(&g, "wb-engine-gen-line").is_none());
    assert!(buttons(&g).is_empty());
    let f = get("g4-eng-gaming-finishing");
    assert_eq!(
        prop(&f, "wb-engine-gen-line", "text"),
        "A video is still being finished. It isn't cut off; the picture and video maker stops when it's done."
    );
    let r = get("g4-eng-reserved");
    assert_eq!(
        prop(&r, "wb-engine-gen-state", "value"),
        "Ready after the game."
    );
    assert_eq!(
        prop(&r, "wb-engine-gen-line", "text"),
        "The graphics card is set aside for a game. What you make waits until you press Release GPU reservation in the tray menu."
    );
    // Setting up and a refusal outrank Gaming mode: the page says them while a game runs.
    let mut a = app(Maker::fixed(v(Phase::Cant {
        why: Cant::NoUv,
        folders: vec![],
    })));
    a.set_gaming(true);
    let b = block(&a.page_tree());
    assert_eq!(
        prop(&b, "wb-engine-gen-state", "value"),
        "Can't be set up here yet"
    );
}

#[test]
fn only_the_value_and_the_answer_are_live_and_a_fresh_setup_announces_at_most_eight_times() {
    let cases = cases();
    for (name, case) in &cases {
        let b = block(&page_of(case));
        fn walk(n: &Value, out: &mut Vec<String>) {
            if n["props"]["live"] == true {
                out.push(n["id"].as_str().unwrap().to_string());
            }
            for c in n["children"].as_array().into_iter().flatten() {
                walk(c, out);
            }
        }
        let mut live = Vec::new();
        walk(&b, &mut live);
        for id in &live {
            assert!(
                id == "wb-engine-gen-state"
                    || id == "wb-engine-gen-said"
                    || id.starts_with("wb-dl-"),
                "{name}: {id} is live"
            );
        }
    }
    // A whole fresh setup, as the engine's events and the user's presses drive it: the value is
    // announced when it changes, and the answer once.
    let mm = minimax();
    let mut values: Vec<String> = Vec::new();
    let mut take = |ph: Phase, said: Option<Said>| {
        let mut view = v(ph);
        view.said = said;
        let b = block(&page_of(&plain(view)));
        values.push(prop(&b, "wb-engine-gen-state", "value"));
    };
    take(
        Phase::NotSet {
            free: Some(GB),
            model: None,
            line: None,
        },
        None,
    );
    for n in 1..=12 {
        let steps = Step::ALL;
        let ask = match n {
            2 => Ask::card(&archive_card()),
            9 => Ask::Parts {
                parts: 118,
                hosts: vec![],
                free: None,
                drive: "C:".into(),
            },
            _ => Ask::None,
        };
        take(setting(Some((n, 12, steps[n - 1])), ask), None);
        if n == 2 {
            take(
                setting(
                    Some((n, 12, steps[n - 1])),
                    Ask::card(&running(archive_card())),
                ),
                None,
            );
        }
    }
    take(
        Phase::Setting(Setting {
            step: None,
            online: false,
            model: Some((mm.title.clone(), 1, 5)),
            ask: Ask::card(&model_card(0)),
            paused: None,
            unheard: false,
        }),
        None,
    );
    take(
        Phase::Asleep { model: None },
        Some(Said {
            label: "Set up\u{2026}".into(),
            text: words::set_up_done_with(&mm.title),
            tone: "ok",
        }),
    );
    let mut announced: Vec<&String> = Vec::new();
    for x in &values {
        if announced.last() != Some(&x) {
            announced.push(x);
        }
    }
    // Setting up\u{2026} -> Needs your yes -> Setting up\u{2026} -> (Needs your yes -> Setting up\u{2026}) x2 -> Ready, plus one answer.
    let n = announced.iter().skip(1).count() + 1;
    assert!(n <= 8, "{announced:?}");
}

#[test]
fn every_state_passes_the_contract_in_the_apps_words_and_is_kept() {
    let mut own = serde_json::Map::new();
    for (name, case) in cases() {
        let page = page_of(&case);
        let panel: hideout_contract::panel::Panel = serde_json::from_value(
            json!({"id": PANEL, "slot": "page", "title": "Workbench", "icon": "chat", "tree": page}),
        )
        .unwrap();
        hideout_contract::panel::validate(&panel, &hideout_contract::panel::LIMITS)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let b = block(&page);
        let mut all = Vec::new();
        ids(&page, &mut all);
        let mut sorted = all.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(all.len(), sorted.len(), "{name}: a node id is used twice");
        // Every word the user may read, except a file's own name and a path, is the app's words.
        let mut said = Vec::new();
        texts(&without_files(&b), &mut said);
        for t in &said {
            assert_clean(name, t);
        }
        // Accessible name = visible text: no override anywhere, every value has its label.
        fn controls(name: &str, n: &Value) {
            match n["type"].as_str().unwrap() {
                "button" => {
                    assert!(n["props"].get("a11y_label").is_none(), "{name}: {n}");
                    assert!(n["props"]["label"].as_str().is_some_and(|l| !l.is_empty()));
                }
                "value" => assert!(
                    n["props"]["label"].as_str().is_some_and(|l| !l.is_empty()),
                    "{name}: {n}"
                ),
                "meter" => assert!(
                    n["props"]["label"]
                        .as_str()
                        .is_some_and(|l| l.starts_with("Step ")),
                    "{name}"
                ),
                _ => {}
            }
            for c in n["children"].as_array().into_iter().flatten() {
                controls(name, c);
            }
        }
        controls(name, &b);
        // The question of a card or of the online parts asks for the focus; nothing else does,
        // and so no button.
        let mut all = Vec::new();
        ids(&b, &mut all);
        all.retain(|i| {
            i == "wb-setup-wheels-title" || (i.starts_with("wb-dl-") && i.ends_with("-title"))
        });
        assert_eq!(asking(&b), all, "{name}");
        // Two buttons of one name never sit side by side.
        let mut names = buttons(&b);
        let n = names.len();
        names.sort();
        names.dedup();
        assert_eq!(n, names.len(), "{name}: {names:?}");
        own.insert(name.replace('-', "_"), page);
    }
    let mut vv = json!({"reply": {"panel": "none", "text": ""}, "own": Value::Object(own)});
    let text = serde_json::to_string_pretty(&vv).unwrap() + "\n";
    let text = fix_names(&text);
    vv = serde_json::from_str(&text).unwrap();
    let text = serde_json::to_string_pretty(&vv).unwrap() + "\n";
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

/// The block with the lines that are a file's name or a path dropped.
fn without_files(n: &Value) -> Value {
    let mut n = n.clone();
    if let Some(kids) = n["children"].as_array_mut() {
        kids.retain(|c| {
            let id = c["id"].as_str().unwrap_or_default();
            let text = c["props"]["text"].as_str().unwrap_or_default();
            !(id.contains("-file-")
                || id.contains("-to")
                || id.contains("-free")
                || id.starts_with("wb-engine-gen-folders-")
                || text.starts_with("File: ")
                || text.starts_with("Saved to: "))
        });
        for c in kids.iter_mut() {
            *c = without_files(c);
        }
    }
    n
}

/// The run's scratch folder (the app's data folder of this process) as one fixed folder.
fn fix_names(text: &str) -> String {
    let exe = std::env::current_exe().unwrap();
    let parent = exe.parent().unwrap().display().to_string();
    let escaped = parent.replace('\\', "\\\\");
    let text = text.replace(&escaped, "C:\\\\AI\\\\scratch");
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(i) = rest.find("wbmaker-") {
        out.push_str(&rest[..i]);
        let tail = &rest[i + "wbmaker-".len()..];
        let end = tail
            .find(|c: char| !c.is_ascii_digit() && c != '-')
            .unwrap_or(tail.len());
        out.push_str("data");
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------------------------------------
// Tests: Show folder and the answers.

#[test]
fn show_folder_opens_the_pins_folder_once_and_a_failure_says_where_it_is() {
    let pc = Pc::fine();
    let p = Pin::shipped().unwrap();
    let mut m = Maker::new(p.clone(), pc.seams(), PathBuf::from(DATA), Ready::all());
    let mut f = pc.probe();
    f.disk = Disked::Changed;
    m.made(Made::Probed {
        found: Box::new(f),
        verdict: None,
        press: None,
    });
    let mut a = app(m);
    let mut h = hub();
    assert_eq!(
        prop(&block(&a.page_tree()), "wb-engine-gen-state", "value"),
        "Needs repair"
    );
    let b = block(&a.page_tree());
    assert_eq!(buttons(&b), ["Show folder", "Check again"]);
    assert!(prop(&b, "wb-engine-gen-line", "text").contains("Delete the folder"));
    assert!(prop(&b, "wb-engine-gen-line", "text").ends_with("then press Check again."));
    // Explorer is asked once, for the folder; nothing is said when it opens.
    press(&mut a, &mut h, 1, "wb-engine-gen-show");
    let b = block(&a.page_tree());
    assert!(find(&b, "wb-engine-gen-said").is_none());
    assert_eq!(pc.rec.shown.lock().unwrap().len(), 1);
}

#[test]
fn a_press_of_a_control_the_page_no_longer_has_is_stale_and_changes_nothing() {
    let pc = Pc::this_pc();
    let mut a = app(Maker::new(
        pin(),
        pc.seams(),
        PathBuf::from(DATA),
        Ready::all(),
    ));
    let mut h = hub();
    visible(&mut a, &mut h);
    let got = press(&mut a, &mut h, 1, "wb-engine-gen-carry");
    let r = got.iter().find(|m| m["id"] == 1).unwrap();
    assert!(r.get("error").is_some(), "{r}");
    assert_eq!(
        prop(&block(&a.page_tree()), "wb-engine-gen-state", "value"),
        "Can't be set up here yet"
    );
}

#[test]
fn a_page_without_the_block_is_what_it_was() {
    let a = app(Maker::none());
    assert!(find(&a.page_tree(), "wb-engine-gen").is_none());
    let mut a = app(Maker::none());
    let mut h = hub();
    visible(&mut a, &mut h);
    assert!(find(&a.page_tree(), "wb-engine-gen").is_none());
}

#[test]
fn the_step_words_and_the_lines_say_no_word_the_user_doesnt_know() {
    for step in Step::ALL {
        assert_clean("step", words::step(step, false));
        assert_clean("step", words::step(step, true));
    }
    for t in [
        words::LABEL,
        words::NOT_SET_UP,
        words::CANT_HERE,
        words::NOT_CHECKED,
        words::NEEDS_REPAIR,
        words::NOT_FINISHED,
        words::NEEDS_YES,
        words::NOT_READY_VERSION,
        words::NOT_KNOWN,
        words::NOT_FINISHED_LINE,
        words::NOT_READY_LINE,
        words::RESERVED,
        words::CHECKED,
        words::SET_UP_DONE,
        words::PARTS_TITLE,
        words::PARTS_WHY,
        words::PARTS_SIZE,
        words::PARTS_DECLINED,
        hideout_workbench::maker::NO_RUN,
    ] {
        assert_clean("words", t);
    }
    for s in [
        words::not_set_up("C:"),
        words::not_set_up_note(Some(5 * GB), "C:", Some(("MiniMax H3", Some(39 * GB)))),
        words::not_set_up_note(None, "C:", Some(("MiniMax H3", None))),
        words::asleep(60),
        words::awake(120),
        words::no_video_model("MiniMax H3"),
        words::no_video_model_yet(),
        words::finishing(false),
        words::needs_repair(r"C:\AI\x"),
        words::parts_from(&["a.org".into(), "b.org".into(), "c.org".into()]),
        words::parts_check(118),
    ] {
        assert_clean("words", &s);
    }
    assert_eq!(
        words::parts_from(&[
            "pypi.org".into(),
            "files.pythonhosted.org".into(),
            "download.pytorch.org".into()
        ]),
        "From: pypi.org, files.pythonhosted.org and download.pytorch.org"
    );
    assert_eq!(words::asleep(60), "It starts when you make a picture or video, and stops 1 minute after the last one to free the graphics card.");
    // Python and uv appear only in the lines that need them (T1, T2, Y1 to Y4).
    for why in [
        Cant::Settings,
        Cant::Hard,
        Cant::Above,
        Cant::NotLocked,
        Cant::Unreadable,
        Cant::ProgramUnreadable,
        Cant::Inside,
        Cant::Odd,
    ] {
        assert!(!names_a_program(&why.line(&cx(), r"C:\AI")), "{why:?}");
    }
}

#[test]
fn the_precheck_reads_nothing_it_was_not_given_and_never_runs_a_program() {
    // A PC whose registry names no Python and whose PATH has no uv: the reading is a refusal and
    // asked the fake chain only for what it judged.
    let mut pc = Pc::fine();
    pc.python = None;
    pc.uv = false;
    let f = pc.probe();
    assert_eq!(f.cant.unwrap().0, Cant::NoUv);
    assert_eq!(f.disk, Disked::Nothing);
    // A copy that is recorded is not judged for its programs (they were used at setup).
    let found = Pc::fine().probe();
    assert!(found.cant.is_none());
    assert_eq!(found.cx.drive, "C:");
    assert_eq!(found.cx.python, "3.12");
}

// ---------------------------------------------------------------------------------------------
// Tests: Check again is seen, and the overrides speak only over a maker that is ready.

#[test]
fn check_again_on_this_pc_says_checking_then_the_answer() {
    let pc = Pc::this_pc();
    let mut m = Maker::new(pin(), pc.seams(), PathBuf::from(DATA), Ready::all());
    // The first reading is in.
    let mut a = app(Maker::new(
        pin(),
        pc.seams(),
        PathBuf::from(DATA),
        Ready::all(),
    ));
    let mut h = hub();
    visible(&mut a, &mut h);
    assert_eq!(
        prop(&block(&a.page_tree()), "wb-engine-gen-state", "value"),
        "Can't be set up here yet"
    );
    // Press Check again: until the answer arrives the block says Checking, with no buttons.
    m.made(Made::Probed {
        found: Box::new(Pc::this_pc().probe()),
        verdict: None,
        press: None,
    });
    h.send(
        &mut a,
        call(
            7,
            "ui.event",
            json!({"panel": PANEL, "node": "wb-engine-gen-recheck", "kind": "click", "value": Value::Null}),
        ),
    );
    let during = block(&a.page_tree());
    assert_eq!(
        prop(&during, "wb-engine-gen-state", "value"),
        "Checking\u{2026}"
    );
    assert!(buttons(&during).is_empty());
    for _ in 0..20 {
        if !a.maker().pending() {
            break;
        }
        assert!(a.pump(Duration::from_secs(30)));
    }
    let after = block(&a.page_tree());
    assert_eq!(
        prop(&after, "wb-engine-gen-state", "value"),
        "Can't be set up here yet"
    );
    assert_eq!(prop(&after, "wb-engine-gen-said", "label"), "Check again");
    assert_eq!(
        prop(&after, "wb-engine-gen-said", "value"),
        "Checked again. It still can't be set up here yet."
    );
}

#[test]
fn gaming_and_the_reservation_cover_only_a_maker_that_is_ready() {
    let mm = minimax();
    let not_ready = [
        (
            "not set up",
            Phase::NotSet {
                free: None,
                model: None,
                line: None,
            },
            "Not set up",
        ),
        ("checking", Phase::Checking, "Checking\u{2026}"),
        ("not known", Phase::NotKnown, "Not known. Press Check."),
        (
            "not checked",
            Phase::NotChecked,
            "Not checked yet. Press Check.",
        ),
        (
            "not ready version",
            Phase::NotReadyVersion,
            "Not ready in this version",
        ),
        (
            "can't start",
            Phase::CantStart(GenFailure::PortTaken),
            "Can't start",
        ),
        (
            "can't be set up",
            Phase::Cant {
                why: Cant::NoUv,
                folders: vec![],
            },
            "Can't be set up here yet",
        ),
    ];
    for (name, phase, want) in not_ready {
        for (gaming, reserved) in [(true, false), (false, true)] {
            let case = Case {
                view: v(phase.clone()),
                gaming: gaming.then(|| vec!["Rust".to_string()]),
                reserved,
            };
            let b = block(&page_of(&case));
            assert_eq!(prop(&b, "wb-engine-gen-state", "value"), want, "{name}");
        }
    }
    let ready = [
        Phase::Asleep { model: None },
        Phase::Waking,
        Phase::Making { video: false },
        Phase::Awake,
        Phase::Declined {
            model: mm,
            line: "x".into(),
        },
    ];
    for phase in ready {
        let g = Case {
            view: v(phase.clone()),
            gaming: Some(vec!["Rust".into()]),
            reserved: false,
        };
        assert_eq!(
            prop(&block(&page_of(&g)), "wb-engine-gen-state", "value"),
            "Paused"
        );
        let r = Case {
            view: v(phase),
            gaming: None,
            reserved: true,
        };
        assert_eq!(
            prop(&block(&page_of(&r)), "wb-engine-gen-state", "value"),
            "Ready after the game."
        );
    }
}

#[test]
fn accounts_are_said_in_plain_words() {
    assert_eq!(
        words::account(r"NT AUTHORITY\Authenticated Users"),
        "Authenticated Users (every account that signs in to this PC)"
    );
    assert_eq!(
        words::account(r"BUILTIN\Users"),
        "Users (every account on this PC)"
    );
    assert_eq!(words::account(r"FOX\someone"), r"FOX\someone");
    // A drive that isn't known never reads "drive this drive".
    assert!(!words::not_set_up("").contains("drive this drive"));
    assert!(words::not_set_up("").contains("on this drive and"));
    assert!(
        words::not_set_up_note(None, "", None).starts_with("Free space on this drive not known.")
    );
}

// ---------------------------------------------------------------------------------------------
// The Generate page's reading of the maker (G5b, review of PR 2050).

/// Every state of the block, through the app's own mapping (not a hand-made world).
#[test]
fn every_state_of_the_maker_reads_as_the_plans_row_for_the_page() {
    use hideout_workbench::generate::draft::Base;
    use hideout_workbench::service::Service;
    for (name, case) in cases() {
        let want = match &case.view.phase {
            Phase::NotSet { .. } | Phase::NotFinished { .. } => Base::NotSet,
            Phase::Setting(_) => Base::Setting,
            Phase::Cant { .. } => Base::Cant,
            Phase::Repair { .. } => Base::Repair,
            Phase::NotReadyVersion => Base::NotReadyVersion,
            // Not known, can't start and every installed state don't block (plan 3.1).
            _ => Base::Ready,
        };
        assert_eq!(Service::base_of(Some(&case.view.phase)), want, "{name}");
    }
    assert_eq!(Service::base_of(None), Base::NotReadyVersion);
}

/// An installed maker in a build that can't run a job: every reading says V3, with no field, no
/// "damaged" and no "being set up".
#[test]
fn an_installed_maker_in_this_build_says_it_cant_make_here_in_every_reading() {
    let pc = Pc::fine();
    let v3 = hideout_workbench::generate::words::V3;
    let bad = [
        hideout_workbench::generate::words::S33,
        hideout_workbench::generate::words::V4,
        "isn't set up on this PC",
    ];
    let readings: [(&str, Option<Verdict>, Disked); 2] = [
        ("recorded and checked", Some(Verdict::Ok), Disked::Recorded),
        ("recorded, not checked", None, Disked::Recorded),
    ];
    for (name, verdict, disk) in readings {
        let mut m = Maker::new(pin(), pc.seams(), PathBuf::from(DATA), Ready::shipped());
        m.made(Made::Probed {
            found: Box::new({
                let mut f = pc.probe();
                f.disk = disk;
                f
            }),
            verdict,
            press: None,
        });
        let mut a = app(m);
        let mut h = hub();
        // The section is there (installed) and New opens the page.
        let list = serde_json::to_value(a.children()).unwrap();
        assert!(
            list["groups"]
                .as_array()
                .unwrap()
                .iter()
                .any(|g| g["id"] == "gen" && g["new"].is_string()),
            "{name}: {list}"
        );
        h.send(
            &mut a,
            call(
                1,
                "ui.child.open",
                json!({"panel": PANEL, "new": true, "group": "gen"}),
            ),
        );
        let out = h.out(&mut a);
        let r = out
            .iter()
            .find(|m| m["id"] == 1)
            .unwrap_or_else(|| panic!("{name}: no answer"));
        let tree = &r["result"]["tree"];
        let text = tree.to_string();
        assert!(text.contains(v3), "{name}: {text}");
        for b in bad {
            assert!(!text.contains(b), "{name}: {b}");
        }
        assert!(find(tree, "wb-gen-prompt").is_none(), "{name}");
    }
    // While it is still being read the page isn't "being set up" either.
    let m = Maker::new(pin(), pc.seams(), PathBuf::from(DATA), Ready::shipped());
    let mut a = app(m);
    let mut h = hub();
    h.send(
        &mut a,
        call(
            1,
            "ui.child.open",
            json!({"panel": PANEL, "new": true, "group": "gen"}),
        ),
    );
    let out = h.out(&mut a);
    let text = out.iter().find(|m| m["id"] == 1).unwrap()["result"]["tree"].to_string();
    assert!(
        !text.contains(hideout_workbench::generate::words::V4),
        "{text}"
    );
    assert!(
        !text.contains(hideout_workbench::generate::words::S33),
        "{text}"
    );
}

/// The section follows the maker's state, not an event: every installed state has it.
#[test]
fn the_pictures_and_videos_section_is_there_whenever_the_maker_is_installed() {
    let installed = |p: &Phase| {
        matches!(
            p,
            Phase::NotChecked
                | Phase::Asleep { .. }
                | Phase::Declined { .. }
                | Phase::Waking
                | Phase::Making { .. }
                | Phase::Awake
                | Phase::CantStart(_)
                | Phase::NotReadyVersion
                | Phase::Repair { .. }
        )
    };
    for (name, case) in cases() {
        let a = app(Maker::fixed(case.view.clone()));
        let list = serde_json::to_value(a.children()).unwrap();
        let there = list["groups"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["id"] == "gen");
        assert_eq!(there, installed(&case.view.phase), "{name}");
        let page = a.page_tree().to_string();
        assert_eq!(
            page.contains("wb-gen"),
            installed(&case.view.phase),
            "{name}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// The presses that start a run (G4f part 2, PR B): a fake engine stands in for the install; the
// network, uv and the disk are never touched, and the page is the app's own.

type Script = dyn Fn(usize, Job<'_>) -> Result<Done, Failure> + Send + Sync;

/// What the fake engine was asked: the model files, and whether the online yes came with it.
type Asks = Arc<Mutex<Vec<(Vec<String>, bool)>>>;

struct Fake {
    calls: Arc<AtomicUsize>,
    asks: Asks,
    script: Box<Script>,
}

impl RunEngine for Fake {
    fn run(&self, job: Job<'_>) -> Result<Done, Failure> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        self.asks
            .lock()
            .unwrap()
            .push((job.asked.models.clone(), job.asked.wheels.is_some()));
        (self.script)(n, job)
    }
}

struct Rig {
    calls: Arc<AtomicUsize>,
    asks: Asks,
}

impl Rig {
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

fn with_engine(
    pc: &Pc,
    script: impl Fn(usize, Job<'_>) -> Result<Done, Failure> + Send + Sync + 'static,
) -> (Maker, Rig) {
    let rig = Rig {
        calls: Arc::new(AtomicUsize::new(0)),
        asks: Arc::new(Mutex::new(Vec::new())),
    };
    let fake = Fake {
        calls: rig.calls.clone(),
        asks: rig.asks.clone(),
        script: Box::new(script),
    };
    let m =
        Maker::new(pin(), pc.seams(), PathBuf::from(DATA), Ready::all()).with_run(Arc::new(fake));
    (m, rig)
}

/// Pumps the app until `ok` holds of its page.
fn wait_for(app: &mut Service, hub: &mut Hub, what: &str, ok: impl Fn(&Value) -> bool) {
    for _ in 0..60 {
        if ok(&app.page_tree()) {
            return;
        }
        assert!(app.pump(Duration::from_secs(30)), "nothing came: {what}");
        hub.out(app);
    }
    panic!("never came: {what}");
}

fn refused(lines: &[Value]) -> bool {
    lines.iter().any(|l| l.get("error").is_some())
}

fn value_of(app: &Service) -> String {
    prop(&block(&app.page_tree()), "wb-engine-gen-state", "value")
}

fn step_to(job: &mut Job<'_>, n: usize, step: Step) {
    (job.emit)(Event::Step { n, of: 12, step });
}

fn done_set_up() -> Result<Done, Failure> {
    Ok(Done {
        set_up: true,
        models: Vec::new(),
    })
}

fn archive_download() -> String {
    archive_card().control_id(hideout_workbench::download::Button::Download)
}

#[test]
fn set_up_starts_one_run_shows_its_card_and_goes_on_only_with_the_users_own_press() {
    let pc = Pc::fine();
    let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
    let gate_rx = Mutex::new(gate_rx);
    let (m, rig) = with_engine(&pc, move |_, mut job| {
        step_to(&mut job, 1, Step::Root);
        step_to(&mut job, 2, Step::Archive);
        let card = archive_card();
        let Some(id) = job.press.press(&card) else {
            return Err(Failure::Fetch {
                what: What::Archive,
                why: Fetched::Declined,
            });
        };
        assert_eq!(
            id,
            card.control_id(hideout_workbench::download::Button::Download)
        );
        step_to(&mut job, 4, Step::Unpack);
        let _ = gate_rx.lock().unwrap().recv();
        step_to(&mut job, 12, Step::Check);
        done_set_up()
    });
    let mut app = app(m);
    let mut hub = hub();
    visible(&mut app, &mut hub);
    // Drawn because the pre-check passed.
    let b = block(&app.page_tree());
    assert_eq!(buttons(&b), ["Set up\u{2026}"]);
    assert!(!app.page_tree().to_string().contains("wb-dl-"));
    assert_eq!(rig.calls(), 0);

    press(&mut app, &mut hub, 10, "wb-engine-gen-setup");
    wait_for(&mut app, &mut hub, "the archive's card", |p| {
        find(p, "wb-dl-comfyui-archive-download").is_some()
    });
    let b = block(&app.page_tree());
    assert_eq!(prop(&b, "wb-engine-gen-state", "value"), "Needs your yes");
    assert_eq!(prop(&b, "wb-engine-gen-meter", "label"), "Step 2 of 12");
    assert_eq!(
        prop(&b, "wb-engine-gen-step", "text"),
        "Downloading the picture and video maker\u{2026}"
    );
    // The card is drawn alone: no Set up beside it.
    assert!(find(&b, "wb-engine-gen-setup").is_none());

    // One run at a time: a second press of Set up starts nothing, and a control that is not the
    // card's own is dropped. Nothing downloads without the card's own press.
    let again = press(&mut app, &mut hub, 11, "wb-engine-gen-setup");
    assert!(refused(&again), "{again:?}");
    let other = press(&mut app, &mut hub, 12, "wb-dl-model-minimax-h3-download");
    assert!(refused(&other), "{other:?}");
    let parts = press(&mut app, &mut hub, 13, WHEELS_YES_ID);
    assert!(refused(&parts), "{parts:?}");
    assert_eq!(rig.calls(), 1);
    assert!(app
        .page_tree()
        .to_string()
        .contains("wb-dl-comfyui-archive-download"));

    // The user's own press goes to the card, and the run goes on to its next step.
    let ok = press(&mut app, &mut hub, 14, &archive_download());
    assert!(!refused(&ok), "{ok:?}");
    wait_for(&mut app, &mut hub, "the unpack step", |p| {
        find(p, "wb-engine-gen-meter").is_some_and(|m| m["props"]["label"] == "Step 4 of 12")
    });
    let b = block(&app.page_tree());
    assert_eq!(
        prop(&b, "wb-engine-gen-state", "value"),
        "Setting up\u{2026}"
    );
    assert_eq!(
        prop(&b, "wb-engine-gen-step", "text"),
        "Unpacking the download\u{2026}"
    );
    assert!(find(&b, "wb-dl-comfyui-archive-download").is_none());
    assert!(buttons(&b).is_empty());
    gate_tx.send(()).unwrap();
    wait_for(&mut app, &mut hub, "the end", |p| {
        find(p, "wb-engine-gen-said").is_some()
    });
    let b = block(&app.page_tree());
    assert_eq!(prop(&b, "wb-engine-gen-state", "value"), "Ready, asleep");
    assert_eq!(prop(&b, "wb-engine-gen-said", "label"), "Set up\u{2026}");
    assert_eq!(
        prop(&b, "wb-engine-gen-said", "value"),
        "Set up. Pictures and videos are made on this PC."
    );
    assert!(!app.maker().running());
    // A card control after the run is a page that is no more.
    let late = press(&mut app, &mut hub, 15, &archive_download());
    assert!(refused(&late), "{late:?}");
    assert_eq!(rig.calls(), 1);
}

#[test]
fn on_a_pc_where_the_precheck_refuses_nothing_new_is_drawn_and_no_press_starts_anything() {
    let pc = Pc::this_pc();
    let (m, rig) = with_engine(&pc, |_, _| panic!("nothing runs on this PC"));
    let mut app = app(m);
    let mut hub = hub();
    visible(&mut app, &mut hub);
    let b = block(&app.page_tree());
    assert_eq!(
        prop(&b, "wb-engine-gen-state", "value"),
        "Can't be set up here yet"
    );
    assert_eq!(buttons(&b), ["Check again"]);
    let mut all = Vec::new();
    ids(&b, &mut all);
    assert!(
        all.iter().all(|i| !i.starts_with("wb-dl-")
            && !i.starts_with("wb-setup-")
            && ![
                "wb-engine-gen-setup",
                "wb-engine-gen-carry",
                "wb-engine-gen-get",
                "wb-engine-gen-meter"
            ]
            .contains(&i.as_str())),
        "{all:?}"
    );
    // Presses of what isn't drawn are a page that is no more, and start nothing.
    for (n, id) in [
        "wb-engine-gen-setup",
        "wb-engine-gen-carry",
        "wb-engine-gen-get",
        WHEELS_YES_ID,
        "wb-setup-wheels-no",
        "wb-dl-comfyui-archive-download",
    ]
    .iter()
    .enumerate()
    {
        let got = press(&mut app, &mut hub, 20 + n as u64, id);
        assert!(refused(&got), "{id}: {got:?}");
    }
    assert_eq!(rig.calls(), 0);
    assert!(!app.maker().running());
}

#[test]
fn a_build_with_no_engine_draws_no_press_and_starts_nothing() {
    let pc = Pc::fine();
    let mut m = Maker::new(pin(), pc.seams(), PathBuf::from(DATA), Ready::all());
    assert!(!m.can_run());
    let mut app = app(Maker::none());
    let _ = &mut m;
    let mut hub = hub();
    let mut a2 = self::app(m);
    visible(&mut a2, &mut hub);
    assert_eq!(buttons(&block(&a2.page_tree())), Vec::<String>::new());
    let got = press(&mut a2, &mut hub, 30, "wb-engine-gen-setup");
    assert!(refused(&got), "{got:?}");
    let _ = &mut app;
}

#[test]
fn a_run_that_stops_never_leaves_the_block_saying_ready_and_the_next_press_is_the_users() {
    let pc = Pc::fine();
    let (m, rig) = with_engine(&pc, |n, mut job| {
        step_to(&mut job, 1, Step::Root);
        match n {
            1 => Err(Failure::Mismatch),
            2 => Err(Failure::Fetch {
                what: What::Archive,
                why: Fetched::Declined,
            }),
            3 => Err(Failure::Uv {
                step: Step::Venv,
                tail: "gone".into(),
            }),
            _ => done_set_up(),
        }
    });
    let mut app = app(m);
    let mut hub = hub();
    visible(&mut app, &mut hub);
    let not_ready = |app: &Service| {
        let v = value_of(app);
        assert!(!v.starts_with("Ready"), "{v}");
    };
    // A download that isn't the one that was tested: nothing is kept as set up.
    press(&mut app, &mut hub, 40, "wb-engine-gen-setup");
    wait_for(&mut app, &mut hub, "the end of run 1", |p| {
        prop(&block(p), "wb-engine-gen-state", "value") == "Not set up"
            && find(p, "wb-engine-gen-line").is_some_and(|l| {
                l["props"]["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("isn't the version that was tested"))
            })
    });
    not_ready(&app);
    assert_eq!(buttons(&block(&app.page_tree())), ["Set up\u{2026}"]);
    // Not now to the archive's card: nothing was downloaded.
    press(&mut app, &mut hub, 41, "wb-engine-gen-setup");
    wait_for(&mut app, &mut hub, "the end of run 2", |p| {
        find(p, "wb-engine-gen-said").is_some_and(|s| {
            s["props"]["value"]
                == "Nothing was downloaded, so it isn't set up. Press Set up when you want it."
        })
    });
    not_ready(&app);
    // A step that didn't work: what was done is kept, and Carry on is the way on.
    press(&mut app, &mut hub, 42, "wb-engine-gen-setup");
    wait_for(&mut app, &mut hub, "the end of run 3", |p| {
        prop(&block(p), "wb-engine-gen-state", "value") == "Not finished"
    });
    not_ready(&app);
    assert_eq!(buttons(&block(&app.page_tree())), ["Carry on"]);
    assert_eq!(rig.calls(), 3);
    // Only the fourth, whole run is Ready, and only because the run itself said so.
    press(&mut app, &mut hub, 43, "wb-engine-gen-carry");
    wait_for(&mut app, &mut hub, "the end of run 4", |p| {
        prop(&block(p), "wb-engine-gen-state", "value") == "Ready, asleep"
    });
    assert_eq!(rig.calls(), 4);
}

#[test]
fn set_up_asks_for_the_used_models_missing_files_and_each_download_is_one_card_for_one_model() {
    let pc = Pc::fine();
    let mm = minimax();
    let want = mm.missing.clone();
    assert!(!want.is_empty());
    let paths = want.clone();
    let (m, rig) = with_engine(&pc, move |n, mut job| {
        step_to(&mut job, 12, Step::Check);
        let mut card = model_card(1);
        let declined = || Failure::Fetch {
            what: What::Model(job.asked.models.first().cloned().unwrap_or_default()),
            why: Fetched::Declined,
        };
        let Some(id) = job.press.press(&card) else {
            return Err(declined());
        };
        // The card reads the press as the download core does: Not now is a Dismiss.
        if matches!(
            card.on_control(&id, 1_800_000_000_000),
            hideout_workbench::download::Action::Dismiss
        ) {
            return Err(declined());
        }
        (job.emit)(Event::Model {
            n: 1,
            of: 4,
            id: job.asked.models[0].clone(),
        });
        let _ = n;
        Ok(Done {
            set_up: n == 1,
            models: paths
                .iter()
                .map(|i| (i.clone(), PathBuf::from(r"C:\fake\models").join(i)))
                .collect(),
        })
    });
    let mut app = app(m);
    let mut hub = hub();
    visible(&mut app, &mut hub);
    press(&mut app, &mut hub, 50, "wb-engine-gen-setup");
    wait_for(&mut app, &mut hub, "the model's card", |p| {
        find(p, "wb-dl-model-minimax-h3-download").is_some()
    });
    let b = block(&app.page_tree());
    assert_eq!(prop(&b, "wb-engine-gen-state", "value"), "Needs your yes");
    // "Getting {model}" is not said while the card still asks for the yes.
    assert!(find(&b, "wb-engine-gen-step").is_none(), "{}", texts_of(&b));
    // One card for the model, not one per file.
    let mut all = Vec::new();
    ids(&b, &mut all);
    assert!(
        all.iter()
            .filter(|i| i.starts_with("wb-dl-"))
            .all(|i| i.starts_with("wb-dl-model-minimax-h3")),
        "{all:?}"
    );
    assert_eq!(
        all.iter().filter(|i| i.ends_with("-download")).count(),
        1,
        "{all:?}"
    );
    // Not now: the maker is set up, the video model isn't, and Get is the way back.
    press(
        &mut app,
        &mut hub,
        51,
        &model_card(1).control_id(hideout_workbench::download::Button::NotNow),
    );
    wait_for(&mut app, &mut hub, "the declined model", |p| {
        find(p, "wb-engine-gen-get").is_some()
    });
    let b = block(&app.page_tree());
    assert_eq!(prop(&b, "wb-engine-gen-state", "value"), "Ready, asleep");
    assert!(prop(&b, "wb-engine-gen-line", "text").contains("wasn't downloaded"));
    assert_eq!(
        buttons(&b),
        [format!("Get {}\u{2026}", mm.title), "Check".to_string()]
    );
    // Get asks for the same files, and only them.
    press(&mut app, &mut hub, 52, "wb-engine-gen-get");
    wait_for(&mut app, &mut hub, "the second card", |p| {
        find(p, "wb-dl-model-minimax-h3-download").is_some()
    });
    press(
        &mut app,
        &mut hub,
        53,
        &model_card(1).control_id(hideout_workbench::download::Button::Download),
    );
    wait_for(&mut app, &mut hub, "the model is here", |p| {
        find(p, "wb-engine-gen-said").is_some_and(|s| {
            s["props"]["value"] == format!("Set up, and {} is on this PC.", mm.title).as_str()
                || s["props"]["value"] == words::set_up_done_with(&mm.title).as_str()
        })
    });
    let b = block(&app.page_tree());
    assert_eq!(buttons(&b), ["Check"]);
    assert!(!prop(&b, "wb-engine-gen-line", "text").contains("No video model"));
    let asks = rig.asks.lock().unwrap().clone();
    assert_eq!(asks.len(), 2);
    assert_eq!(asks[0].0, want);
    assert_eq!(asks[1].0, want);
    assert!(
        asks.iter().all(|a| !a.1),
        "no yes to the online parts came with them"
    );
}

#[test]
fn the_online_parts_are_asked_once_and_only_the_users_own_yes_starts_the_run_again_with_it() {
    let pc = Pc::fine();
    let lock =
        hideout_workbench::route_comfy::pin::Lock::parse(hideout_workbench::route_comfy::LOCK_TXT)
            .unwrap();
    let ask = WheelsAsk::for_pin(&pin(), &lock);
    let (m, rig) = with_engine(&pc, move |n, mut job| {
        step_to(&mut job, 9, Step::Requirements);
        if n == 1 || (n == 2 && job.asked.wheels.is_none()) {
            return Err(Failure::NeedsWheels(ask.clone()));
        }
        done_set_up()
    });
    let mut app = app(m);
    let mut hub = hub();
    visible(&mut app, &mut hub);
    press(&mut app, &mut hub, 60, "wb-engine-gen-setup");
    wait_for(&mut app, &mut hub, "the question", |p| {
        find(p, "wb-setup-wheels-yes").is_some()
    });
    let b = block(&app.page_tree());
    assert_eq!(prop(&b, "wb-engine-gen-state", "value"), "Needs your yes");
    assert!(!app.maker().running());
    // Not now: nothing is downloaded, what was done is kept, Carry on is the way back.
    press(&mut app, &mut hub, 61, "wb-setup-wheels-no");
    let b = block(&app.page_tree());
    assert_eq!(prop(&b, "wb-engine-gen-state", "value"), "Not finished");
    assert_eq!(
        prop(&b, "wb-engine-gen-line", "text"),
        words::PARTS_DECLINED
    );
    assert_eq!(buttons(&b), ["Carry on"]);
    assert_eq!(rig.calls(), 1);
    // The question comes again, and its yes is the page's own control.
    press(&mut app, &mut hub, 62, "wb-engine-gen-carry");
    wait_for(&mut app, &mut hub, "the question again", |p| {
        find(p, "wb-setup-wheels-yes").is_some()
    });
    let bad = press(&mut app, &mut hub, 63, "wb-setup-wheels-maybe");
    assert!(refused(&bad), "{bad:?}");
    assert_eq!(rig.calls(), 2);
    press(&mut app, &mut hub, 64, WHEELS_YES_ID);
    wait_for(&mut app, &mut hub, "the end", |p| {
        prop(&block(p), "wb-engine-gen-state", "value") == "Ready, asleep"
    });
    let asks = rig.asks.lock().unwrap().clone();
    assert_eq!(asks.len(), 3);
    assert!(!asks[0].1 && !asks[1].1 && asks[2].1, "{asks:?}");
    assert_eq!(asks[0].0, asks[2].0);
}

#[test]
fn gaming_holds_a_press_and_a_run_and_both_carry_on_by_themselves_when_it_ends() {
    let pc = Pc::fine();
    let held = Arc::new(Mutex::new(Vec::<bool>::new()));
    let held2 = held.clone();
    let (m, rig) = with_engine(&pc, move |n, mut job| {
        step_to(&mut job, 2, Step::Archive);
        if n == 2 {
            // A card paused for a game: the page holds the run until the game ends.
            let card = archive_card();
            let got = job.press.held(&card);
            held2.lock().unwrap().push(got);
        }
        done_set_up()
    });
    let mut app = app(m);
    let mut hub = hub();
    visible(&mut app, &mut hub);
    // Pressing Set up while a game runs: the press is the user's go, nothing starts now.
    app.set_gaming(true);
    press(&mut app, &mut hub, 70, "wb-engine-gen-setup");
    assert_eq!(rig.calls(), 0);
    let b = block(&app.page_tree());
    assert_eq!(prop(&b, "wb-engine-gen-state", "value"), "Paused");
    assert_eq!(
        prop(&b, "wb-engine-gen-line", "text"),
        "Setting up is paused while you're gaming. It carries on by itself when Gaming mode is off in the tray menu."
    );
    assert!(buttons(&b).is_empty());
    // The hold ends and it starts, with no press.
    app.set_gaming(false);
    wait_for(&mut app, &mut hub, "the run that was waiting", |p| {
        prop(&block(p), "wb-engine-gen-state", "value") == "Ready, asleep"
    });
    assert_eq!(rig.calls(), 1);
    // A run in its card when a game starts is held there, and carries on when it ends.
    let pc = Pc::fine();
    let held3 = held.clone();
    let (m, rig2) = with_engine(&pc, move |_, mut job| {
        step_to(&mut job, 2, Step::Archive);
        let card = archive_card();
        let got = job.press.held(&card);
        held3.lock().unwrap().push(got);
        done_set_up()
    });
    let mut app = self::app(m);
    let mut hub = self::hub();
    visible(&mut app, &mut hub);
    press(&mut app, &mut hub, 71, "wb-engine-gen-setup");
    app.set_gaming(true);
    // Still held: the game hasn't ended.
    std::thread::sleep(Duration::from_millis(50));
    assert!(app.maker().running());
    assert!(held.lock().unwrap().is_empty());
    app.set_gaming(false);
    wait_for(&mut app, &mut hub, "the held run", |p| {
        prop(&block(p), "wb-engine-gen-state", "value") == "Ready, asleep"
    });
    assert_eq!(*held.lock().unwrap(), [true]);
    assert_eq!(rig2.calls(), 1);
}

#[test]
fn a_run_stopped_by_a_game_between_steps_starts_again_by_itself_with_the_same_ask() {
    let pc = Pc::fine();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let go_rx = Mutex::new(go_rx);
    let (m, rig) = with_engine(&pc, move |n, mut job| {
        step_to(&mut job, 1, Step::Root);
        if n == 1 {
            let _ = go_rx.lock().unwrap().recv();
            return Err(Failure::Gaming(hideout_workbench::gaming::Cause::Unnamed));
        }
        done_set_up()
    });
    let mut app = app(m);
    let mut hub = hub();
    visible(&mut app, &mut hub);
    press(&mut app, &mut hub, 80, "wb-engine-gen-setup");
    wait_for(&mut app, &mut hub, "run 1", |_| rig.calls() == 1);
    app.set_gaming(true);
    go_tx.send(()).unwrap();
    wait_for(&mut app, &mut hub, "paused", |p| {
        prop(&block(p), "wb-engine-gen-state", "value") == "Paused" && !app_running(p)
    });
    assert_eq!(rig.calls(), 1);
    app.set_gaming(false);
    wait_for(&mut app, &mut hub, "run 2", |p| {
        prop(&block(p), "wb-engine-gen-state", "value") == "Ready, asleep"
    });
    let asks = rig.asks.lock().unwrap().clone();
    assert_eq!(asks.len(), 2);
    assert_eq!(asks[0], asks[1]);
}

fn app_running(p: &Value) -> bool {
    // A paused block shows no card and no meter of a run that is going.
    find(p, "wb-engine-gen-meter").is_some()
}

#[test]
fn a_run_that_panics_ends_unfinished_with_carry_on_and_never_ready() {
    let pc = Pc::fine();
    let (m, _) = with_engine(&pc, |_, _| panic!("a bug in the run"));
    let mut app = app(m);
    let mut hub = hub();
    visible(&mut app, &mut hub);
    press(&mut app, &mut hub, 90, "wb-engine-gen-setup");
    wait_for(&mut app, &mut hub, "the end", |p| {
        prop(&block(p), "wb-engine-gen-state", "value") == "Not finished"
    });
    // Show folder is there too: what the run left is in the install folder.
    assert_eq!(
        buttons(&block(&app.page_tree())),
        ["Show folder", "Carry on"]
    );
    assert!(!app.maker().running());
}

#[test]
fn a_press_during_a_game_is_no_go_a_check_waits_for_the_run_and_pause_reaches_the_download() {
    let pc = Pc::fine();
    let seen = Arc::new(Mutex::new(Vec::<bool>::new()));
    let seen2 = seen.clone();
    let (m, _) = with_engine(&pc, move |_, mut job| {
        step_to(&mut job, 2, Step::Archive);
        let card = archive_card();
        let _ = job.press.press(&card);
        // The page's answer to "may a download start now?" after the user pressed Download.
        seen2.lock().unwrap().push(job.press.gaming());
        done_set_up()
    });
    let mut app = app(m);
    let mut hub = hub();
    visible(&mut app, &mut hub);
    press(&mut app, &mut hub, 100, "wb-engine-gen-setup");
    wait_for(&mut app, &mut hub, "the card", |p| {
        find(p, "wb-dl-comfyui-archive-download").is_some()
    });
    // A game began while the card waited; a Check meanwhile is a page that is no more.
    app.set_gaming(true);
    let c = press(&mut app, &mut hub, 101, "wb-engine-gen-check");
    assert!(refused(&c), "{c:?}");
    let c = press(&mut app, &mut hub, 102, "wb-engine-gen-recheck");
    assert!(refused(&c), "{c:?}");
    press(&mut app, &mut hub, 103, &archive_download());
    wait_for(&mut app, &mut hub, "the end", |p| {
        find(p, "wb-engine-gen-said").is_some()
    });
    assert_eq!(*seen.lock().unwrap(), [true]);
}

#[test]
fn until_the_hub_says_whether_a_game_runs_a_press_waits_and_then_goes_by_itself() {
    let pc = Pc::fine();
    let (m, rig) = with_engine(&pc, |_, _| done_set_up());
    let mut app = app_unheard(m);
    let mut hub = hub();
    visible(&mut app, &mut hub);
    press(&mut app, &mut hub, 90, "wb-engine-gen-setup");
    // Not known is held like a game: nothing starts, and the page says why in true words.
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(rig.calls(), 0);
    assert!(!app.maker().running());
    let b = block(&app.page_tree());
    assert_eq!(prop(&b, "wb-engine-gen-state", "value"), "Paused");
    assert_eq!(
        prop(&b, "wb-engine-gen-line", "text"),
        words::game_not_known()
    );
    assert!(buttons(&b).is_empty());
    // The first answer is "no game": the press the user made now starts.
    app.set_gaming(false);
    wait_for(&mut app, &mut hub, "the run", |p| {
        prop(&block(p), "wb-engine-gen-state", "value") == "Ready, asleep"
    });
    assert_eq!(rig.calls(), 1);
    // And an answer of "a game runs" keeps it held the same way.
    let (m, rig) = with_engine(&pc, |_, _| done_set_up());
    let mut app = app_unheard(m);
    let mut hub = self::hub();
    visible(&mut app, &mut hub);
    press(&mut app, &mut hub, 91, "wb-engine-gen-setup");
    app.set_gaming(true);
    assert_eq!(rig.calls(), 0);
    assert_eq!(
        prop(&block(&app.page_tree()), "wb-engine-gen-state", "value"),
        "Paused"
    );
}

#[test]
fn the_parts_question_answers_only_while_the_precheck_still_passes() {
    let pc = Pc::fine();
    let lock =
        hideout_workbench::route_comfy::pin::Lock::parse(hideout_workbench::route_comfy::LOCK_TXT)
            .unwrap();
    let ask = WheelsAsk::for_pin(&pin(), &lock);
    let (m, rig) = with_engine(&pc, move |_, mut job| {
        step_to(&mut job, 9, Step::Requirements);
        if job.asked.wheels.is_none() {
            return Err(Failure::NeedsWheels(ask.clone()));
        }
        done_set_up()
    });
    let mut app = app(m);
    let mut hub = hub();
    visible(&mut app, &mut hub);
    press(&mut app, &mut hub, 100, "wb-engine-gen-setup");
    wait_for(&mut app, &mut hub, "the question", |p| {
        find(p, "wb-setup-wheels-yes").is_some()
    });
    assert_eq!(rig.calls(), 1);
    // Other accounts can now change the install folder: a check finds it.
    let this = Pc::this_pc();
    *pc.world.root.lock().unwrap() = this.world.root.lock().unwrap().clone();
    press(&mut app, &mut hub, 101, "wb-engine-gen-recheck");
    wait_for(&mut app, &mut hub, "the check", |p| {
        prop(&block(p), "wb-engine-gen-state", "value") == "Can't be set up here yet"
    });
    // The question is gone, and both of its buttons are a page that is no more.
    for (n, id) in [WHEELS_YES_ID, "wb-setup-wheels-no"].iter().enumerate() {
        let got = press(&mut app, &mut hub, 102 + n as u64, id);
        assert!(refused(&got), "{id}: {got:?}");
    }
    assert_eq!(rig.calls(), 1);
    assert!(!app.maker().running());
}

fn texts_of(n: &Value) -> String {
    let mut out = Vec::new();
    texts(n, &mut out);
    out.join(" | ")
}
