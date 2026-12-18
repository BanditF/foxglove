//! G4d (#1860): the job client against a fake ComfyUI. Window-free and offline: the fake is a
//! `TcpListener` on `127.0.0.1:0` for HTTP and a scripted event stream (the websocket's trait,
//! see `route_comfy::socket`); the service's start and stop go to a fake hub. No process is
//! started, no card is used and nothing leaves this PC.
//!
//! What must hold:
//! - One job runs from the template to files in the outputs folder: submit with our own id and
//!   no `extra_data`, events filtered by it, one history read, files moved under names that are
//!   ours, the job's leftovers swept, `/free` before the service is released.
//! - The model is the job's own entry: the template is picked by `entry.template`, nothing in
//!   the source names a model, and two made-up entries both run.
//! - A refusal (missing file, odd template, a 400, a card out of memory, a crash, too long, a
//!   stop) is a code, and every way out ends the same way.
//! - Nothing ComfyUI says about a file is trusted.

use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::RpcError;
use hideout_workbench::route_comfy::gen::{answer, Admit, Gen, GenFailure, GpuGate, Hub, Need};
use hideout_workbench::route_comfy::install::{Fs, Stat, Verdict};
use hideout_workbench::route_comfy::job::{
    self, Cancel, Done, JobFailure, Outcome, Runner, Settings, Spec, Update,
};
use hideout_workbench::route_comfy::pin::{Download, Estimate, Pin, VideoModel};
use hideout_workbench::route_comfy::socket::{
    ConnectFail, Connector, Next, NoSocket, Socket, Waker,
};
use hideout_workbench::route_comfy::template::{At, Kind, Loader, Slot, Template, Templates};
use hideout_workbench::route_comfy::times::{self, Run, Times};
use hideout_workbench::route_local::http::{self, NetFail};
use hideout_workbench::route_local::warm::{Clock, START, STOP};
use serde_json::{json, Value};

fn scratch(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("g4d-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

// ---- the fake ComfyUI ----

struct Req {
    method: String,
    path: String,
    body: Option<Value>,
    origin: bool,
}

enum Item {
    Text(String),
    Lost,
}

type Script = Arc<dyn Fn(&Fake, &str) + Send + Sync>;

struct World {
    requests: Vec<Req>,
    events: VecDeque<Item>,
    woken: bool,
    /// Every request is dropped without an answer (the service is gone).
    down: bool,
    prompt_status: u16,
    prompt_body: Option<Value>,
    /// Connections to `/prompt` closed without an answer, and whether the job counts as queued.
    lose: u32,
    register_lost: bool,
    running: Vec<String>,
    pending: Vec<String>,
    history: BTreeMap<String, Value>,
    on_prompt: Option<Script>,
    on_interrupt: Option<Script>,
    connects: usize,
    /// Connects past this many are refused.
    connect_limit: Option<usize>,
    /// A request that is never answered (until the test ends).
    hang: Option<String>,
    order: Arc<Mutex<Vec<String>>>,
}

#[derive(Clone)]
struct Fake {
    w: Arc<(Mutex<World>, Condvar)>,
    port: u16,
    /// ComfyUI's output folder (`work/output`).
    out: PathBuf,
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        500 => "Internal Server Error",
        _ => "Other",
    }
}

impl Fake {
    fn start(out: &Path, order: Arc<Mutex<Vec<String>>>) -> Fake {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let fake = Fake {
            w: Arc::new((
                Mutex::new(World {
                    requests: Vec::new(),
                    events: VecDeque::new(),
                    woken: false,
                    down: false,
                    prompt_status: 200,
                    prompt_body: None,
                    lose: 0,
                    register_lost: false,
                    running: Vec::new(),
                    pending: Vec::new(),
                    history: BTreeMap::new(),
                    on_prompt: None,
                    on_interrupt: None,
                    connects: 0,
                    connect_limit: None,
                    hang: None,
                    order,
                }),
                Condvar::new(),
            )),
            port,
            out: out.to_path_buf(),
        };
        let f = fake.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(s) = s else { break };
                let f = f.clone();
                std::thread::spawn(move || f.serve(s));
            }
        });
        fake
    }

    fn world(&self) -> std::sync::MutexGuard<'_, World> {
        self.w.0.lock().unwrap()
    }

    fn address(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn serve(&self, mut s: TcpStream) {
        let mut raw = Vec::new();
        let mut buf = [0u8; 8192];
        let (head_end, len) = loop {
            let n = s.read(&mut buf).unwrap_or(0);
            if n == 0 {
                return;
            }
            raw.extend_from_slice(&buf[..n]);
            if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&raw[..at]).to_string();
                let len = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                break (at + 4, len);
            }
        };
        while raw.len() < head_end + len {
            let n = s.read(&mut buf).unwrap_or(0);
            if n == 0 {
                return;
            }
            raw.extend_from_slice(&buf[..n]);
        }
        let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
        let mut first = head.lines().next().unwrap().split_whitespace();
        let (method, path) = (
            first.next().unwrap().to_string(),
            first.next().unwrap().to_string(),
        );
        let body: Option<Value> = serde_json::from_slice(&raw[head_end..head_end + len]).ok();
        let origin = head.to_ascii_lowercase().contains("\r\norigin:");
        let (script, reply) = self.route(&method, &path, body, origin);
        if let Some(f) = script {
            f();
        }
        let Some((status, body)) = reply else {
            return; // closed without an answer
        };
        let text = body.map(|b| b.to_string()).unwrap_or_default();
        let _ = s.write_all(
            format!(
                "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                reason(status),
                text.len()
            )
            .as_bytes(),
        );
    }

    #[allow(clippy::type_complexity)]
    fn route(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        origin: bool,
    ) -> (
        Option<Box<dyn FnOnce() + Send>>,
        Option<(u16, Option<Value>)>,
    ) {
        let mut w = self.world();
        w.order
            .lock()
            .unwrap()
            .push(format!("http {method} {path}"));
        w.requests.push(Req {
            method: method.into(),
            path: path.into(),
            body: body.clone(),
            origin,
        });
        if w.hang.as_deref() == Some(path) {
            return (None, None);
        }
        if w.down {
            return (None, None);
        }
        let fake = self.clone();
        match (method, path) {
            ("GET", "/system_stats") => (None, Some((200, Some(json!({"system": {}}))))),
            ("POST", "/prompt") => {
                let id = body
                    .as_ref()
                    .and_then(|b| b.get("prompt_id"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if w.lose > 0 {
                    w.lose -= 1;
                    if w.register_lost {
                        w.pending.push(id.clone());
                        let s = w.on_prompt.clone();
                        drop(w);
                        return (
                            s.map(|s| Box::new(move || s(&fake, &id)) as Box<dyn FnOnce() + Send>),
                            None,
                        );
                    }
                    return (None, None);
                }
                if w.prompt_status != 200 {
                    return (None, Some((w.prompt_status, w.prompt_body.clone())));
                }
                w.pending.push(id.clone());
                let s = w.on_prompt.clone();
                drop(w);
                let said = json!({"prompt_id": id, "number": 1, "node_errors": {}});
                (
                    s.map(|s| Box::new(move || s(&fake, &id)) as Box<dyn FnOnce() + Send>),
                    Some((200, Some(said))),
                )
            }
            ("GET", "/queue") => {
                let one = |ids: &Vec<String>| -> Vec<Value> {
                    ids.iter().map(|i| json!([0, i, {}])).collect()
                };
                (
                    None,
                    Some((
                        200,
                        Some(
                            json!({"queue_running": one(&w.running), "queue_pending": one(&w.pending)}),
                        ),
                    )),
                )
            }
            ("POST", "/queue") => {
                if let Some(ids) = body
                    .as_ref()
                    .and_then(|b| b.get("delete"))
                    .and_then(Value::as_array)
                {
                    for i in ids.iter().filter_map(Value::as_str) {
                        w.pending.retain(|p| p != i);
                    }
                }
                (None, Some((200, None)))
            }
            ("POST", "/interrupt") => {
                let id = body
                    .as_ref()
                    .and_then(|b| b.get("prompt_id"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let s = w.on_interrupt.clone();
                drop(w);
                (
                    s.map(|s| Box::new(move || s(&fake, &id)) as Box<dyn FnOnce() + Send>),
                    Some((200, None)),
                )
            }
            ("POST", "/free") => (None, Some((200, None))),
            ("GET", p) if p.starts_with("/history/") => {
                let id = p.trim_start_matches("/history/");
                let v = match w.history.get(id) {
                    Some(e) => json!({ id: e }),
                    None => json!({}),
                };
                (None, Some((200, Some(v))))
            }
            _ => (None, Some((404, None))),
        }
    }

    // ---- what a script does ----

    fn push(&self, i: Item) {
        self.world().events.push_back(i);
        self.w.1.notify_all();
    }

    fn event(&self, kind: &str, id: &str, data: Value) {
        let mut d = data;
        d["prompt_id"] = json!(id);
        self.push(Item::Text(json!({"type": kind, "data": d}).to_string()));
    }

    fn to_running(&self, id: &str) {
        let mut w = self.world();
        w.pending.retain(|p| p != id);
        w.running.push(id.to_string());
    }

    fn write(&self, sub: &str, name: &str, bytes: &[u8]) {
        let d = self.out.join(sub);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(name), bytes).unwrap();
    }

    /// The job is over in the history, with `files` as its outputs.
    fn history_ok(&self, id: &str, files: &[Value]) {
        let mut w = self.world();
        w.running.retain(|p| p != id);
        w.pending.retain(|p| p != id);
        w.history.insert(
            id.to_string(),
            json!({"outputs": {"7": {"images": files}},
                   "status": {"status_str": "success", "completed": true}}),
        );
    }

    fn file(name: &str) -> Value {
        json!({"filename": name, "subfolder": "hw", "type": "output"})
    }

    fn requests(&self, method: &str, path: &str) -> Vec<Value> {
        self.world()
            .requests
            .iter()
            .filter(|r| r.method == method && r.path == path)
            .map(|r| r.body.clone().unwrap_or(Value::Null))
            .collect()
    }

    fn count(&self, method: &str, path: &str) -> usize {
        self.requests(method, path).len()
    }
}

struct FakeSocket(Fake);
struct FakeWaker(Fake);

impl Socket for FakeSocket {
    fn next(&mut self, wait: Duration) -> Next {
        let (m, cv) = &*self.0.w;
        let mut g = m.lock().unwrap();
        let end = Instant::now() + wait;
        loop {
            if g.woken {
                g.woken = false;
                return Next::Woken;
            }
            match g.events.pop_front() {
                Some(Item::Text(t)) => return Next::Text(t),
                Some(Item::Lost) => return Next::Lost,
                None => {}
            }
            let now = Instant::now();
            if now >= end {
                return Next::Quiet;
            }
            g = cv.wait_timeout(g, end - now).unwrap().0;
        }
    }
}

impl Waker for FakeWaker {
    fn wake(&self) {
        self.0.world().woken = true;
        self.0.w.1.notify_all();
    }
}

impl Connector for Fake {
    fn connect(
        &self,
        address: &str,
        client_id: &str,
    ) -> Result<(Box<dyn Socket>, Arc<dyn Waker>), ConnectFail> {
        assert!(address.starts_with("http://127.0.0.1:"));
        assert!(job::uuid_ok(client_id));
        let mut w = self.world();
        if w.connect_limit.is_some_and(|l| w.connects >= l) {
            return Err(ConnectFail::Refused);
        }
        w.connects += 1;
        w.order.lock().unwrap().push("ws connect".into());
        drop(w);
        Ok((
            Box::new(FakeSocket(self.clone())),
            Arc::new(FakeWaker(self.clone())),
        ))
    }
}

// ---- the hub, the card, the disk ----

struct FakeHub {
    order: Arc<Mutex<Vec<String>>>,
    start: Mutex<Value>,
}

impl Hub for FakeHub {
    fn call(&self, method: &str, _service: &str) -> Result<Value, RpcError> {
        self.order.lock().unwrap().push(method.to_string());
        if method == START {
            Ok(self.start.lock().unwrap().clone())
        } else {
            Ok(answer("stopped", true))
        }
    }
    fn settle(&self, _service: &str, _limit: Duration) -> Option<Value> {
        None
    }
}

struct Gate {
    done: AtomicUsize,
    admit: Mutex<Admit>,
    order: Arc<Mutex<Vec<String>>>,
}

impl GpuGate for Gate {
    fn admit(&self, _need: Need) -> Admit {
        *self.admit.lock().unwrap()
    }
    fn done(&self) {
        self.done.fetch_add(1, Ordering::SeqCst);
        self.order.lock().unwrap().push("gate done".into());
    }
}

/// Model files by path: a size each.
struct MapFs(Mutex<BTreeMap<PathBuf, u64>>);

impl Fs for MapFs {
    fn read_text(&self, _p: &Path, _cap: u64) -> std::io::Result<String> {
        Err(std::io::ErrorKind::NotFound.into())
    }
    fn stat(&self, path: &Path) -> Option<Stat> {
        self.0.lock().unwrap().get(path).map(|s| Stat {
            size: *s,
            mtime_ms: 0,
        })
    }
    fn sha256(&self, _p: &Path) -> std::io::Result<String> {
        Err(std::io::ErrorKind::NotFound.into())
    }
    fn plain_parents(&self, _b: &Path, _p: &Path) -> bool {
        true
    }
}

// ---- the made-up models: two entries sharing one file ----

fn download(id: &str, file: &str, folder: &str, bytes: u64) -> Download {
    Download {
        id: id.into(),
        title: format!("{id} title"),
        repo: "owner/repo".into(),
        revision: "a".repeat(40),
        path: format!("{folder}/{file}"),
        file: file.into(),
        folder: folder.into(),
        bytes,
        sha256: "b".repeat(64),
        licence: "Test licence.".into(),
        ask: String::new(),
        note: String::new(),
        gated: false,
    }
}

fn entry(id: &str, rank: u32, sound: bool, template: &str, files: &[&str]) -> VideoModel {
    VideoModel {
        id: id.into(),
        title: format!("{id} Model"),
        rank,
        sound,
        template: template.into(),
        comfy_template: "none".into(),
        files: files.iter().map(|f| f.to_string()).collect(),
        download: true,
        licence: "Test licence.".into(),
        licence_note: String::new(),
        mib: 0,
        mib_measured: false,
        estimate: vec![Estimate {
            size: "832x480x33x20".into(),
            seconds: 300,
            cold_seconds: 400,
        }],
    }
}

fn fixture_pin(address: &str, root: &Path) -> Pin {
    let mut pin = Pin::shipped().unwrap().with_root(root.to_path_buf());
    pin.address = address.to_string();
    pin.image_models = root.join("models");
    pin.downloads = vec![
        download("alpha-model", "alpha.safetensors", "diffusion_models", 111),
        download("beta-model", "beta.safetensors", "diffusion_models", 222),
        download("shared-reader", "reader.safetensors", "text_encoders", 333),
    ];
    pin.video_models = vec![
        entry(
            "alpha-one",
            10,
            true,
            "tpl-alpha",
            &["alpha-model", "shared-reader"],
        ),
        entry(
            "beta-two",
            20,
            false,
            "tpl-beta",
            &["beta-model", "shared-reader"],
        ),
    ];
    pin
}

fn template(id: &str, model_file: &str, audio: bool) -> Template {
    let at = |n: &str, i: &str| At {
        node: n.into(),
        input: i.into(),
    };
    Template {
        id: id.into(),
        graph: json!({
            "1": {"class_type": "LoadThing", "inputs": {"name": model_file}},
            "2": {"class_type": "SampleThing", "inputs": {"seed": 1, "text": "x", "steps": 8, "mode": "a"}},
            "3": {"class_type": "SaveThing", "inputs": {"filename_prefix": "ComfyUI"}},
        }),
        slots: vec![
            Slot {
                name: "seed".into(),
                at: at("2", "seed"),
                kind: Kind::Int {
                    min: 0,
                    max: 1_000_000,
                },
            },
            Slot {
                name: "text".into(),
                at: at("2", "text"),
                kind: Kind::Text { max: 100 },
            },
            Slot {
                name: "mode".into(),
                at: at("2", "mode"),
                kind: Kind::Choice(vec!["a".into(), "b".into()]),
            },
        ],
        loaders: vec![Loader {
            at: at("1", "name"),
            file: model_file.into(),
        }],
        prefixes: vec![at("3", "filename_prefix")],
        progress_node: Some("2".into()),
        audio,
    }
}

struct Shelf(Mutex<BTreeMap<String, Template>>);

impl Templates for Shelf {
    fn get(&self, id: &str) -> Option<Template> {
        self.0.lock().unwrap().get(id).cloned()
    }
}

// ---- the rig ----

struct Rig {
    fake: Fake,
    runner: Runner,
    gen: Arc<Gen>,
    gate: Arc<Gate>,
    hub: Arc<FakeHub>,
    shelf: Arc<Shelf>,
    fs: Arc<MapFs>,
    order: Arc<Mutex<Vec<String>>>,
    lines: Arc<Mutex<Vec<String>>>,
    out: PathBuf,
    dest: PathBuf,
    data: PathBuf,
    pin: Pin,
}

fn rig(name: &str, tweak: impl FnOnce(&mut Settings)) -> Rig {
    rig_with(name, tweak, None)
}

fn rig_with(
    name: &str,
    tweak: impl FnOnce(&mut Settings),
    connector: Option<Arc<dyn Connector>>,
) -> Rig {
    let root = scratch(name);
    let order = Arc::new(Mutex::new(Vec::new()));
    let out = root.join("work").join("output");
    std::fs::create_dir_all(&out).unwrap();
    let fake = Fake::start(&out, order.clone());
    let pin = fixture_pin(&fake.address(), &root);
    let mut settings = Settings::from_pin(&pin);
    settings.job_max = Duration::from_secs(30);
    settings.quiet = Duration::from_secs(30);
    settings.stop_wait = Duration::from_secs(5);
    settings.call = Duration::from_secs(5);
    settings.lag = Duration::from_millis(300);
    tweak(&mut settings);
    assert_eq!(settings.output, out);
    let hub = Arc::new(FakeHub {
        order: order.clone(),
        start: Mutex::new(answer("running", true)),
    });
    let gate = Arc::new(Gate {
        done: AtomicUsize::new(0),
        admit: Mutex::new(Admit::Go),
        order: order.clone(),
    });
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let l2 = lines.clone();
    let sink: hideout_workbench::diag::Sink =
        Arc::new(move |s: &str| l2.lock().unwrap().push(s.into()));
    let clock: Clock = Arc::new(Instant::now);
    let gen = Arc::new(Gen::new(
        &pin,
        hub.clone(),
        gate.clone(),
        clock,
        sink.clone(),
        Arc::new(|| Verdict::Ok),
    ));
    let shelf = Arc::new(Shelf(Mutex::new(
        [
            (
                "tpl-alpha".to_string(),
                template("tpl-alpha", "alpha.safetensors", true),
            ),
            (
                "tpl-beta".to_string(),
                template("tpl-beta", "beta.safetensors", false),
            ),
        ]
        .into_iter()
        .collect(),
    )));
    let mut files = BTreeMap::new();
    for d in &pin.downloads {
        files.insert(pin.image_models.join(&d.folder).join(&d.file), d.bytes);
    }
    let fs = Arc::new(MapFs(Mutex::new(files)));
    let classes = job::classes("# test\nLoadThing\nSampleThing\nSaveThing\n");
    let data = root.join("data");
    let runner = Runner::new(
        pin.clone(),
        settings,
        gen.clone(),
        shelf.clone(),
        connector.unwrap_or_else(|| Arc::new(fake.clone())),
        fs.clone(),
        classes,
        Some(data.clone()),
        sink,
    );
    Rig {
        dest: root.join("outputs"),
        out,
        data,
        fake,
        runner,
        gen,
        gate,
        hub,
        shelf,
        fs,
        order,
        lines,
        pin,
    }
}

impl Rig {
    fn spec(&self, model: &str) -> Spec {
        Spec {
            job: job::new_uuid(),
            client_id: job::new_uuid(),
            video_model: model.into(),
            values: vec![("seed".into(), json!(42)), ("text".into(), json!("a fox"))],
            dest: self.dest.clone(),
            stem: "2026-12-17 10-00-00".replace(' ', "_"),
            size_key: Some("832x480x33x20".into()),
        }
    }

    fn run(&self, spec: &Spec) -> Result<Outcome, JobFailure> {
        self.run_seen(spec).0
    }

    fn run_seen(&self, spec: &Spec) -> (Result<Outcome, JobFailure>, Vec<Update>) {
        let mut seen = Vec::new();
        let r = self.runner.run(spec, &Cancel::new(), &mut |u| seen.push(u));
        (r, seen)
    }

    fn log(&self) -> String {
        self.lines.lock().unwrap().join("\n")
    }

    fn order(&self) -> Vec<String> {
        self.order.lock().unwrap().clone()
    }

    fn on_prompt(&self, f: impl Fn(&Fake, &str) + Send + Sync + 'static) {
        self.fake.world().on_prompt = Some(Arc::new(f));
    }

    fn on_interrupt(&self, f: impl Fn(&Fake, &str) + Send + Sync + 'static) {
        self.fake.world().on_interrupt = Some(Arc::new(f));
    }

    /// Nothing of the job is left in ComfyUI's output folder.
    fn swept(&self) {
        let hw = self.out.join("hw");
        let left: Vec<_> = std::fs::read_dir(&hw)
            .map(|d| d.flatten().map(|e| e.file_name()).collect())
            .unwrap_or_default();
        assert!(left.is_empty(), "left behind: {left:?}");
    }

    /// The job ended the one way: no job holds the card, the service idles.
    fn released(&self) {
        assert!(!self.gen.running());
        assert_eq!(self.gate.done.load(Ordering::SeqCst), 1);
    }
}

fn started(f: &Fake, id: &str) {
    f.to_running(id);
    f.event("execution_start", id, json!({}));
}

fn step(f: &Fake, id: &str, v: u64) {
    f.event("progress", id, json!({"node": "2", "value": v, "max": 8}));
}

/// A whole good job: starts, two steps, one file in the history, success.
fn happy(ext: &'static str) -> impl Fn(&Fake, &str) + Send + Sync + 'static {
    move |f: &Fake, id: &str| {
        started(f, id);
        step(f, id, 1);
        step(f, id, 8);
        let name = format!("{id}_00001_.{ext}");
        f.write("hw", &name, b"bytes");
        f.history_ok(id, &[Fake::file(&name)]);
        f.event("execution_success", id, json!({}));
    }
}

fn done(r: Result<Outcome, JobFailure>) -> Done {
    match r {
        Ok(Outcome::Done(d)) => d,
        other => panic!("not done: {other:?}"),
    }
}

// ---- a job ----

#[test]
fn a_job_runs_from_the_template_to_files_in_the_outputs_folder() {
    let r = rig("happy", |_| {});
    // A job that really takes a moment (a run that took no time is not a timing).
    r.on_prompt(|f, id| {
        // After the answer: the script itself runs before it is sent.
        let (f, id) = (f.clone(), id.to_string());
        std::thread::spawn(move || {
            started(&f, &id);
            step(&f, &id, 1);
            std::thread::sleep(Duration::from_millis(1100));
            step(&f, &id, 8);
            let name = format!("{id}_00001_.mp4");
            f.write("hw", &name, b"bytes");
            f.history_ok(&id, &[Fake::file(&name)]);
            f.event("execution_success", &id, json!({}));
        });
    });
    let spec = r.spec("alpha-one");
    let (res, seen) = r.run_seen(&spec);
    let d = done(res);
    assert_eq!(d.files, vec!["2026-12-17_10-00-00.mp4".to_string()]);
    assert_eq!(std::fs::read(r.dest.join(&d.files[0])).unwrap(), b"bytes");
    assert!(d.cold, "the service was started for it");
    assert_eq!(
        seen,
        vec![
            Update::Waiting,
            Update::Working,
            Update::Step { value: 1, max: 8 },
            Update::Step { value: 8, max: 8 },
            Update::Collecting
        ]
    );
    r.swept();
    r.released();

    // The submit: our ids, the graph, nothing else, no Origin on any request.
    let posts = r.fake.requests("POST", "/prompt");
    assert_eq!(posts.len(), 1);
    let body = posts[0].as_object().unwrap();
    let mut keys: Vec<&String> = body.keys().collect();
    keys.sort();
    assert_eq!(keys, ["client_id", "prompt", "prompt_id"]);
    assert_eq!(body["prompt_id"], json!(spec.job));
    assert_eq!(body["client_id"], json!(spec.client_id));
    let g = &body["prompt"];
    assert_eq!(
        g["3"]["inputs"]["filename_prefix"],
        json!(format!("hw/{}", spec.job))
    );
    assert_eq!(g["2"]["inputs"]["seed"], json!(42));
    assert_eq!(g["2"]["inputs"]["text"], json!("a fox"));
    assert_eq!(
        g["2"]["inputs"]["mode"],
        json!("a"),
        "an unset slot keeps the template's value"
    );
    assert_eq!(g["1"]["inputs"]["name"], json!("alpha.safetensors"));
    assert!(r.fake.world().requests.iter().all(|q| !q.origin));
    // One history read, one free.
    assert_eq!(r.fake.count("GET", &format!("/history/{}", spec.job)), 1);
    assert_eq!(
        r.fake.requests("POST", "/free"),
        vec![json!({"unload_models": true, "free_memory": true})]
    );

    // The order: start, connect before submit, free before the card is given back, and the
    // service is armed to idle out (no stop yet).
    let o = r.order();
    let at = |s: &str| {
        o.iter()
            .position(|x| x == s)
            .unwrap_or_else(|| panic!("{s} in {o:?}"))
    };
    assert!(at(START) < at("ws connect"));
    assert!(at("ws connect") < at("http POST /prompt"));
    assert!(at("http POST /free") < at("gate done"));
    assert!(!o.iter().any(|x| x == STOP));
    assert!(r.gen.deadline().is_some());

    // The time is kept per entry, and an estimate reads it.
    let t = Times::read(&r.data);
    assert_eq!(t.runs("alpha-one", "832x480x33x20").len(), 1);
    assert!(t.runs("beta-two", "832x480x33x20").is_empty());
    // The log names ids and codes only.
    let log = r.log();
    assert!(!log.contains("a fox"), "{log}");
    assert!(!log.contains(&spec.job), "only a short id: {log}");
}

#[test]
fn the_template_follows_the_entry_and_two_made_up_entries_both_run() {
    let r = rig("two", |_| {});
    r.on_prompt(happy("mp4"));
    let mut first = true;
    for (model, file) in [
        ("alpha-one", "alpha.safetensors"),
        ("beta-two", "beta.safetensors"),
    ] {
        let spec = r.spec(model);
        // The first job starts the service (cold); the next finds it up (warm).
        assert_eq!(done(r.run(&spec)).cold, first);
        first = false;
        let posts = r.fake.requests("POST", "/prompt");
        let last = posts.last().unwrap();
        assert_eq!(last["prompt"]["1"]["inputs"]["name"], json!(file));
    }
    // A model the pin doesn't have, whatever else is right.
    let mut spec = r.spec("alpha-one");
    spec.video_model = "gamma-three".into();
    assert!(matches!(r.run(&spec), Err(JobFailure::Template(_))));
}

#[test]
fn nothing_in_the_source_names_a_model() {
    // The words that name the shipped models, and every file and entry id the shipped pin has.
    let pin = Pin::shipped().unwrap();
    let mut banned: Vec<String> = ["h3", "minimax", "wan"].map(String::from).to_vec();
    banned.extend(pin.video_models.iter().map(|m| m.id.clone()));
    banned.extend(pin.video_models.iter().map(|m| m.template.clone()));
    banned.extend(pin.downloads.iter().map(|d| d.file.to_ascii_lowercase()));
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut stack = vec![dir];
    let mut hits = Vec::new();
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&p).unwrap();
                for (n, line) in text.lines().enumerate() {
                    let l = line.to_ascii_lowercase();
                    if l.trim_start().starts_with("//") {
                        continue;
                    }
                    let tokens: Vec<&str> = l
                        .split(|c: char| {
                            !c.is_ascii_alphanumeric() && c != '-' && c != '.' && c != '_'
                        })
                        .collect();
                    for b in &banned {
                        if tokens.iter().any(|t| t == b) || (b.len() > 8 && l.contains(b.as_str()))
                        {
                            hits.push(format!("{}:{}: {b}", p.display(), n + 1));
                        }
                    }
                }
            }
        }
    }
    assert!(hits.is_empty(), "{hits:#?}");
}

#[test]
fn a_job_is_refused_before_anything_starts_when_it_does_not_check_out() {
    let r = rig("refused", |_| {});
    r.on_prompt(happy("mp4"));
    let nothing_touched = |r: &Rig| {
        assert!(r.order().is_empty(), "{:?}", r.order());
        assert!(r.fake.world().requests.is_empty());
    };
    // A file of the model gone, or not its pinned size: the model and the file are named.
    let reader = r
        .pin
        .image_models
        .join("text_encoders")
        .join("reader.safetensors");
    r.fs.0.lock().unwrap().remove(&reader);
    assert_eq!(
        r.run(&r.spec("alpha-one")),
        Err(JobFailure::Model {
            model: "alpha-one Model".into(),
            file: "reader.safetensors".into()
        })
    );
    r.fs.0.lock().unwrap().insert(reader.clone(), 5);
    assert!(
        matches!(r.run(&r.spec("beta-two")), Err(JobFailure::Model { .. })),
        "wrong size"
    );
    r.fs.0.lock().unwrap().insert(reader, 333);
    nothing_touched(&r);

    // Ids that are not ours, and a name with a folder or a dot in it.
    for bad in [
        |s: &mut Spec| s.job = "not-a-uuid".into(),
        |s: &mut Spec| s.job = s.job.to_uppercase(),
        |s: &mut Spec| s.client_id = "x".into(),
        |s: &mut Spec| s.stem = "a/b".into(),
        |s: &mut Spec| s.stem = "..\\x".into(),
        |s: &mut Spec| s.stem = "name.mp4".into(),
        |s: &mut Spec| s.stem = "CON".into(),
        |s: &mut Spec| s.stem = "with space".into(),
    ] {
        let mut s = r.spec("alpha-one");
        bad(&mut s);
        assert!(matches!(r.run(&s), Err(JobFailure::Template(_))));
    }
    // Values: an undeclared slot, the wrong kind, out of bounds, twice, a control character, a
    // word that isn't offered.
    for v in [
        vec![("path".to_string(), json!("C:\\x"))],
        vec![("seed".into(), json!("42"))],
        vec![("seed".into(), json!(-1))],
        vec![("seed".into(), json!(2_000_000))],
        vec![("seed".into(), json!(1)), ("seed".into(), json!(2))],
        vec![("text".into(), json!("a\u{0}b"))],
        vec![("text".into(), json!("x".repeat(101)))],
        vec![("mode".into(), json!("c"))],
    ] {
        let mut s = r.spec("alpha-one");
        s.values = v;
        assert!(matches!(r.run(&s), Err(JobFailure::Template(_))));
    }
    nothing_touched(&r);
}

#[test]
fn a_template_that_does_not_agree_with_its_entry_is_refused() {
    let r = rig("agree", |_| {});
    r.on_prompt(happy("mp4"));
    let edit = |f: &dyn Fn(&mut Template)| {
        let mut t = template("tpl-alpha", "alpha.safetensors", true);
        f(&mut t);
        r.shelf.0.lock().unwrap().insert("tpl-alpha".into(), t);
        let res = r.run(&r.spec("alpha-one"));
        assert!(matches!(res, Err(JobFailure::Template(_))), "{res:?}");
    };
    edit(&|t| t.audio = false); // the entry makes sound
    edit(&|t| t.loaders[0].file = "other.safetensors".into()); // a file the model doesn't have
    edit(&|t| t.graph["1"]["inputs"]["name"] = json!("reader.safetensors")); // the loader holds another name
    edit(&|t| t.graph["2"]["class_type"] = json!("Unlisted"));
    edit(&|t| {
        t.slots[0].at = At {
            node: "1".into(),
            input: "name".into(),
        }
    }); // a slot on a loader
    edit(&|t| {
        t.slots[0].at = At {
            node: "3".into(),
            input: "filename_prefix".into(),
        }
    });
    edit(&|t| t.slots[0].at.input = "no_such_input".into());
    edit(&|t| t.progress_node = Some("99".into()));
    edit(&|t| t.graph = json!({}));
    // A save node whose prefix the template did not list is not trusted, in any case.
    edit(&|t| {
        t.graph["4"] = json!({"class_type": "SaveThing", "inputs": {"filename_prefix": "mine"}})
    });
    edit(&|t| {
        t.graph["4"] = json!({"class_type": "SaveThing", "inputs": {"Filename_Prefix": "mine"}})
    });
    assert!(r.order().is_empty());
    // And a pinned list with nothing in it trusts no template.
    let r2 = rig("agree-empty", |_| {});
    let runner = Runner::new(
        r2.pin.clone(),
        Settings::from_pin(&r2.pin),
        r2.gen.clone(),
        r2.shelf.clone(),
        Arc::new(NoSocket),
        r2.fs.clone(),
        job::classes("# nothing recorded yet\n"),
        None,
        Arc::new(|_: &str| {}),
    );
    let res = runner.run(&r2.spec("alpha-one"), &Cancel::new(), &mut |_| {});
    assert!(matches!(res, Err(JobFailure::Template(_))));
}

// ---- what the service says to the submit ----

#[test]
fn a_400_names_the_model_when_a_loader_file_is_not_listed_and_the_template_otherwise() {
    let r = rig("four", |_| {});
    r.fake.world().prompt_status = 400;
    r.fake.world().prompt_body = Some(
        json!({"error": {"type": "prompt_outputs_failed_validation"},
        "node_errors": {"1": {"errors": [{"type": "value_not_in_list", "extra_info": {"input_name": "name"}}]}}}),
    );
    assert_eq!(
        r.run(&r.spec("alpha-one")),
        Err(JobFailure::Model {
            model: "alpha-one Model".into(),
            file: "alpha.safetensors".into()
        })
    );
    r.released();
    // Another input, or no node error at all, is the template's.
    r.fake.world().prompt_body = Some(
        json!({"node_errors": {"2": {"errors": [{"type": "value_not_in_list", "extra_info": {"input_name": "mode"}}]}}}),
    );
    assert!(matches!(
        r.run(&r.spec("alpha-one")),
        Err(JobFailure::Template(_))
    ));
    r.fake.world().prompt_body = None;
    assert!(matches!(
        r.run(&r.spec("alpha-one")),
        Err(JobFailure::Template(_))
    ));
    // Every way out freed the card's memory and gave the card back.
    assert_eq!(r.fake.count("POST", "/free"), 3);
    assert_eq!(r.gate.done.load(Ordering::SeqCst), 3);
    r.fake.world().prompt_status = 500;
    assert!(matches!(
        r.run(&r.spec("alpha-one")),
        Err(JobFailure::Failed(_))
    ));
}

#[test]
fn a_lost_answer_is_settled_by_the_queue_and_the_history() {
    // The service took the job; only the answer was lost: no second submit.
    let r = rig("lost-answer", |_| {});
    r.on_prompt(happy("mp4"));
    {
        let mut w = r.fake.world();
        w.lose = 1;
        w.register_lost = true;
    }
    done(r.run(&r.spec("alpha-one")));
    assert_eq!(r.fake.count("POST", "/prompt"), 1);
    assert_eq!(r.fake.count("GET", "/queue"), 1);

    // The service never saw it: one more submit with the same id.
    let r = rig("lost-never", |_| {});
    r.on_prompt(happy("mp4"));
    r.fake.world().lose = 1;
    let spec = r.spec("alpha-one");
    done(r.run(&spec));
    let posts = r.fake.requests("POST", "/prompt");
    assert_eq!(posts.len(), 2);
    assert_eq!(posts[0]["prompt_id"], posts[1]["prompt_id"]);

    // Lost twice: the service is gone.
    let r = rig("lost-twice", |_| {});
    r.fake.world().lose = 2;
    assert_eq!(r.run(&r.spec("alpha-one")), Err(JobFailure::Crashed));
    r.released();
}

// ---- following ----

#[test]
fn events_of_other_jobs_and_odd_text_are_ignored() {
    let r = rig("others", |_| {});
    r.on_prompt(|f, id| {
        started(f, id);
        f.event(
            "execution_error",
            "someone-else",
            json!({"exception_type": "X"}),
        );
        f.event("execution_success", "someone-else", json!({}));
        f.push(Item::Text("not json".into()));
        f.push(Item::Text(
            json!({"type": "status", "data": {"status": {}}}).to_string(),
        ));
        step(f, id, 3);
        let name = format!("{id}_00001_.png");
        f.write("hw", &name, b"png");
        f.history_ok(id, &[Fake::file(&name)]);
        f.event("execution_success", id, json!({}));
    });
    let d = done(r.run(&r.spec("alpha-one")));
    assert_eq!(d.files, vec!["2026-12-17_10-00-00.png".to_string()]);
}

#[test]
fn an_error_in_the_job_is_a_code() {
    for (name, ev, want) in [
        (
            "oom",
            json!({"exception_type": "torch.OutOfMemoryError", "node_type": "SampleThing"}),
            JobFailure::Oom,
        ),
        (
            "oom-text",
            json!({"exception_type": "RuntimeError", "exception_message": "CUDA out of memory."}),
            JobFailure::Oom,
        ),
        (
            "other",
            json!({"exception_type": "ValueError", "exception_message": "secret words"}),
            JobFailure::Failed("the job reported an error"),
        ),
    ] {
        let r = rig(&format!("err-{name}"), |_| {});
        r.on_prompt(move |f, id| {
            started(f, id);
            f.event("execution_error", id, ev.clone());
        });
        assert_eq!(r.run(&r.spec("alpha-one")), Err(want));
        r.released();
        assert_eq!(r.fake.count("POST", "/free"), 1);
        assert!(!r.log().contains("secret words"));
    }
    // Interrupted by someone else.
    let r = rig("err-interrupted", |_| {});
    r.on_prompt(|f, id| {
        started(f, id);
        f.event("execution_interrupted", id, json!({}));
    });
    assert!(matches!(
        r.run(&r.spec("alpha-one")),
        Err(JobFailure::Failed(_))
    ));
}

#[test]
fn the_history_may_come_just_after_the_success_event() {
    let r = rig("lag", |_| {});
    r.on_prompt(|f, id| {
        started(f, id);
        step(f, id, 8);
        let name = format!("{id}_00001_.mp4");
        f.write("hw", &name, b"v");
        f.event("execution_success", id, json!({}));
        // The queue says so (a `status` event) a moment later, with the history written.
        let (f2, id2) = (f.clone(), id.to_string());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            f2.history_ok(&id2, &[Fake::file(&name)]);
            f2.push(Item::Text(
                json!({"type": "status", "data": {"status": {}}}).to_string(),
            ));
        });
    });
    done(r.run(&r.spec("alpha-one")));
    assert_eq!(
        r.fake.count(
            "GET",
            &format!("/history/{}", r.fake.world().history.keys().next().unwrap())
        ),
        2
    );
}

#[test]
fn a_success_with_no_history_or_no_file_fails() {
    let r = rig("nohist", |_| {});
    r.on_prompt(|f, id| {
        started(f, id);
        f.event("execution_success", id, json!({}));
    });
    assert!(matches!(
        r.run(&r.spec("alpha-one")),
        Err(JobFailure::Failed(_))
    ));
    r.released();
    let r = rig("nofile", |_| {});
    r.on_prompt(|f, id| {
        started(f, id);
        f.history_ok(id, &[]);
        f.event("execution_success", id, json!({}));
    });
    assert!(matches!(
        r.run(&r.spec("alpha-one")),
        Err(JobFailure::Failed(_))
    ));
}

#[test]
fn a_quiet_job_that_is_still_in_the_queue_is_waited_for_and_one_that_left_it_fails() {
    let r = rig("quiet", |s| s.quiet = Duration::from_millis(150));
    r.on_prompt(|f, id| {
        started(f, id);
        let (f2, id2) = (f.clone(), id.to_string());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            let name = format!("{id2}_00001_.mp4");
            f2.write("hw", &name, b"v");
            f2.history_ok(&id2, &[Fake::file(&name)]);
            f2.event("execution_success", &id2, json!({}));
        });
    });
    done(r.run(&r.spec("alpha-one")));
    assert!(
        r.fake.count("GET", "/queue") >= 2,
        "one read per quiet stretch, not a tick"
    );

    // It left the queue and the history has nothing: a failure, not a wait.
    let r = rig("quiet-gone", |s| s.quiet = Duration::from_millis(100));
    r.on_prompt(|f, id| {
        started(f, id);
        f.world().running.clear();
    });
    assert!(matches!(
        r.run(&r.spec("alpha-one")),
        Err(JobFailure::Failed(_))
    ));

    // It left the queue and the history says it worked (the success event was missed).
    let r = rig("quiet-done", |s| s.quiet = Duration::from_millis(100));
    r.on_prompt(|f, id| {
        started(f, id);
        let name = format!("{id}_00001_.mp4");
        f.write("hw", &name, b"v");
        f.history_ok(id, &[Fake::file(&name)]);
    });
    done(r.run(&r.spec("alpha-one")));
}

#[test]
fn a_job_that_runs_too_long_is_interrupted_with_its_own_code() {
    let r = rig("toolong", |s| s.job_max = Duration::from_millis(150));
    r.on_prompt(|f, id| {
        started(f, id);
        step(f, id, 1);
    });
    r.on_interrupt(|f, id| f.event("execution_interrupted", id, json!({})));
    let spec = r.spec("alpha-one");
    assert_eq!(r.run(&spec), Err(JobFailure::TooLong));
    assert_eq!(
        r.fake.requests("POST", "/interrupt"),
        vec![json!({"prompt_id": spec.job})]
    );
    r.released();
    assert_eq!(r.fake.count("POST", "/free"), 1);
    r.swept();
}

#[test]
fn a_lost_event_stream_is_a_crash_unless_the_service_answers() {
    // No answer: crashed.
    let r = rig("lost-ws", |_| {});
    r.on_prompt(|f, id| {
        started(f, id);
        f.push(Item::Lost);
        f.world().down = true;
    });
    assert_eq!(r.run(&r.spec("alpha-one")), Err(JobFailure::Crashed));
    r.released();

    // It answers: one reconnect with the same id, and the history says it worked.
    let r = rig("lost-ws-back", |_| {});
    r.on_prompt(|f, id| {
        started(f, id);
        let name = format!("{id}_00001_.mp4");
        f.write("hw", &name, b"v");
        f.history_ok(id, &[Fake::file(&name)]);
        f.push(Item::Lost);
    });
    done(r.run(&r.spec("alpha-one")));
    assert_eq!(r.fake.world().connects, 2);

    // It answers and the job is still going: it carries on over the new stream, once.
    let r = rig("lost-ws-on", |_| {});
    r.on_prompt(|f, id| {
        started(f, id);
        f.push(Item::Lost);
        step(f, id, 2);
        let name = format!("{id}_00001_.mp4");
        f.write("hw", &name, b"v");
        f.history_ok(id, &[Fake::file(&name)]);
        f.event("execution_success", id, json!({}));
    });
    // The history is written at the end, so the first read after the loss finds the job still going.
    done(r.run(&r.spec("alpha-one")));

    // A second loss is a crash.
    let r = rig("lost-ws-twice", |_| {});
    r.on_prompt(|f, id| {
        started(f, id);
        f.push(Item::Lost);
        f.push(Item::Lost);
    });
    assert_eq!(r.run(&r.spec("alpha-one")), Err(JobFailure::Crashed));

    // The stream can't be opened again.
    let r = rig("lost-ws-refused", |_| {});
    r.fake.world().connect_limit = Some(1);
    r.on_prompt(|f, id| {
        started(f, id);
        f.push(Item::Lost);
    });
    assert_eq!(r.run(&r.spec("alpha-one")), Err(JobFailure::Crashed));
}

#[test]
fn an_app_with_no_event_stream_refuses_before_it_touches_the_service() {
    let r = rig_with("nosocket", |_| {}, Some(Arc::new(NoSocket)));
    assert!(matches!(
        r.run(&r.spec("alpha-one")),
        Err(JobFailure::Failed(_))
    ));
    assert!(r.order().is_empty(), "no start, no card: {:?}", r.order());
    assert!(r.fake.world().requests.is_empty());
}

// ---- stopping ----

#[test]
fn a_running_job_is_interrupted_when_the_user_stops_it_and_nothing_is_kept() {
    let r = Arc::new(rig("stop-run", |_| {}));
    r.on_prompt(|f, id| {
        started(f, id);
        step(f, id, 1);
        // A file is written before the stop lands: it must not stay.
        f.write("hw", &format!("{id}_00001_.png"), b"half");
    });
    r.on_interrupt(|f, id| f.event("execution_interrupted", id, json!({})));
    let spec = r.spec("alpha-one");
    let cancel = Cancel::new();
    let (tx, rx) = mpsc::channel();
    let c2 = cancel.clone();
    let t = std::thread::spawn(move || {
        rx.recv().unwrap();
        c2.request();
    });
    let mut tx = Some(tx);
    let res = r.runner.run(&spec, &cancel, &mut |u| {
        if matches!(u, Update::Step { .. }) {
            if let Some(tx) = tx.take() {
                tx.send(()).unwrap();
            }
        }
    });
    t.join().unwrap();
    assert_eq!(res, Ok(Outcome::Stopped));
    assert_eq!(
        r.fake.requests("POST", "/interrupt"),
        vec![json!({"prompt_id": spec.job})]
    );
    assert_eq!(
        r.fake.count("POST", "/queue"),
        0,
        "it had begun: nothing to take out of the line"
    );
    r.swept();
    assert!(!r.dest.exists() || std::fs::read_dir(&r.dest).unwrap().next().is_none());
    r.released();
    assert_eq!(r.fake.count("POST", "/free"), 1);
    assert!(
        Times::read(&r.data)
            .runs("alpha-one", "832x480x33x20")
            .is_empty(),
        "a stopped job is not a timing"
    );
}

#[test]
fn a_job_in_the_line_is_taken_out_of_it() {
    let r = rig("stop-queued", |_| {});
    let spec = r.spec("alpha-one");
    let cancel = Cancel::new();
    let c2 = cancel.clone();
    // Never begins: stopped once it is submitted and waiting.
    let res = r.runner.run(&spec, &cancel, &mut |u| {
        if u == Update::Waiting {
            c2.request();
        }
    });
    assert_eq!(res, Ok(Outcome::Stopped));
    assert_eq!(
        r.fake.requests("POST", "/queue"),
        vec![json!({"delete": [spec.job]})]
    );
    r.released();
}

#[test]
fn a_stop_pressed_while_the_service_starts_submits_nothing() {
    let r = rig("stop-early", |_| {});
    let cancel = Cancel::new();
    cancel.request();
    let res = r.runner.run(&r.spec("alpha-one"), &cancel, &mut |_| {});
    assert_eq!(res, Ok(Outcome::Stopped));
    assert_eq!(r.fake.count("POST", "/prompt"), 0);
    assert_eq!(r.fake.count("POST", "/queue"), 0);
    r.released();
}

#[test]
fn a_panic_in_the_callback_still_frees_the_card_and_the_job() {
    let r = rig("panic", |_| {});
    r.on_prompt(happy("mp4"));
    let spec = r.spec("alpha-one");
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = r.runner.run(&spec, &Cancel::new(), &mut |u| {
            if u == Update::Waiting {
                panic!("the page's callback broke");
            }
        });
    }));
    assert!(caught.is_err());
    r.released();
    assert_eq!(r.fake.count("POST", "/free"), 1);
    r.swept();
    let o = r.order();
    assert!(
        o.iter().position(|x| x == "http POST /free") < o.iter().position(|x| x == "gate done")
    );
}

/// A job that keeps sending frames of its own, so the stream never goes quiet.
fn flood(f: &Fake, id: &str) {
    let (f2, id2) = (f.clone(), id.to_string());
    std::thread::spawn(move || {
        for v in 0..150u64 {
            std::thread::sleep(Duration::from_millis(20));
            step(&f2, &id2, v % 8);
        }
    });
}

#[test]
fn a_job_that_keeps_sending_frames_still_meets_its_limits() {
    // The stop is not answered, and frames keep coming: stuck within the stop wait.
    let r = rig("flood-stop", |s| s.stop_wait = Duration::from_millis(300));
    r.on_prompt(|f, id| {
        started(f, id);
        flood(f, id);
    });
    let cancel = Cancel::new();
    let c2 = cancel.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        c2.request();
    });
    let at = Instant::now();
    let res = r.runner.run(&r.spec("alpha-one"), &cancel, &mut |_| {});
    t.join().unwrap();
    assert_eq!(res, Ok(Outcome::Stopped));
    assert!(
        at.elapsed() < Duration::from_millis(1500),
        "{:?}",
        at.elapsed()
    );
    assert!(
        r.order().iter().any(|x| x == STOP),
        "stuck: the service is stopped"
    );

    // Too long, with frames all the while.
    let r = rig("flood-max", |s| s.job_max = Duration::from_millis(300));
    r.on_prompt(|f, id| {
        started(f, id);
        flood(f, id);
    });
    r.on_interrupt(|f, id| f.event("execution_interrupted", id, json!({})));
    let at = Instant::now();
    assert_eq!(r.run(&r.spec("alpha-one")), Err(JobFailure::TooLong));
    assert!(
        at.elapsed() < Duration::from_millis(1500),
        "{:?}",
        at.elapsed()
    );

    // Frames of nobody's (a broadcast) don't keep a silent job alive past quiet_s.
    let r = rig("flood-other", |s| s.quiet = Duration::from_millis(200));
    r.on_prompt(|f, id| {
        started(f, id);
        f.world().running.clear();
        let f2 = f.clone();
        std::thread::spawn(move || {
            for _ in 0..100 {
                std::thread::sleep(Duration::from_millis(20));
                f2.push(Item::Text(
                    json!({"type": "status", "data": {}}).to_string(),
                ));
            }
        });
    });
    let at = Instant::now();
    assert!(matches!(
        r.run(&r.spec("alpha-one")),
        Err(JobFailure::Failed(_))
    ));
    assert!(at.elapsed() < Duration::from_millis(1500));
}

#[test]
fn a_stop_whose_stream_drops_is_still_a_stop_and_does_not_kill_the_service() {
    // The stream drops with the stop; the history says "error" (that is the stop).
    let r = rig("stop-lost", |_| {});
    r.on_prompt(|f, id| {
        started(f, id);
        step(f, id, 1);
    });
    r.on_interrupt(|f, id| {
        let mut w = f.world();
        w.running.retain(|p| p != id);
        w.history.insert(
            id.to_string(),
            json!({"outputs": {}, "status": {"status_str": "error", "completed": false}}),
        );
        drop(w);
        f.push(Item::Lost);
    });
    let cancel = Cancel::new();
    let c2 = cancel.clone();
    let res = r.runner.run(&r.spec("alpha-one"), &cancel, &mut |u| {
        if matches!(u, Update::Step { .. }) {
            c2.request();
        }
    });
    assert_eq!(res, Ok(Outcome::Stopped));
    assert!(!r.order().iter().any(|x| x == STOP));
    r.released();

    // The interrupt event never comes but the job is gone from the queue: stopped, not stuck.
    let r = rig("stop-missed", |s| s.stop_wait = Duration::from_millis(200));
    r.on_prompt(|f, id| {
        started(f, id);
        step(f, id, 1);
    });
    r.on_interrupt(|f, id| {
        f.world().running.retain(|p| p != id);
    });
    let cancel = Cancel::new();
    let c2 = cancel.clone();
    let res = r.runner.run(&r.spec("alpha-one"), &cancel, &mut |u| {
        if matches!(u, Update::Step { .. }) {
            c2.request();
        }
    });
    assert_eq!(res, Ok(Outcome::Stopped));
    assert!(!r.order().iter().any(|x| x == STOP), "{:?}", r.order());
    assert!(r.gen.deadline().is_some(), "idling, not stopped");
}

#[test]
fn a_stop_that_is_not_answered_stops_the_service() {
    let r = rig("stop-stuck", |s| s.stop_wait = Duration::from_millis(200));
    r.on_prompt(|f, id| {
        started(f, id);
        step(f, id, 1);
    });
    // No interrupt event ever comes.
    let spec = r.spec("alpha-one");
    let cancel = Cancel::new();
    let c2 = cancel.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        c2.request();
    });
    let res = r.runner.run(&spec, &cancel, &mut |_| {});
    t.join().unwrap();
    assert_eq!(res, Ok(Outcome::Stopped));
    let o = r.order();
    assert!(o.iter().any(|x| x == STOP), "{o:?}");
    assert!(o.iter().position(|x| x == "http POST /free") < o.iter().position(|x| x == STOP));
    assert!(r.gen.deadline().is_none(), "stopped, not idling");
    r.released();
}

// ---- starting ----

#[test]
fn gaming_and_other_refusals_touch_nothing() {
    let r = rig("gaming", |_| {});
    r.gen.on_gaming(true);
    assert_eq!(
        r.run(&r.spec("alpha-one")),
        Err(JobFailure::Start(GenFailure::Gaming))
    );
    assert!(r.fake.world().requests.is_empty());
    assert_eq!(r.fake.world().connects, 0);

    // Another program on the port: not used, nothing is sent to it.
    let r = rig("port", |_| {});
    *r.hub.start.lock().unwrap() = answer("running", false);
    assert_eq!(
        r.run(&r.spec("alpha-one")),
        Err(JobFailure::Start(GenFailure::PortTaken))
    );
    assert!(r.fake.world().requests.is_empty());

    // The card is busy.
    let r = rig("busy", |_| {});
    *r.gate.admit.lock().unwrap() = Admit::Busy;
    assert_eq!(
        r.run(&r.spec("alpha-one")),
        Err(JobFailure::Start(GenFailure::GpuBusy))
    );
    assert!(r.fake.world().requests.is_empty());
}

#[test]
fn a_known_need_goes_to_the_card_and_an_unknown_one_does_not() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    struct Spy(Arc<Mutex<Vec<Need>>>);
    impl GpuGate for Spy {
        fn admit(&self, n: Need) -> Admit {
            self.0.lock().unwrap().push(n);
            Admit::Room {
                need_mib: 9,
                free_mib: 1,
            }
        }
        fn done(&self) {}
    }
    let mut r = rig("need", |_| {});
    let clock: Clock = Arc::new(Instant::now);
    let sink: hideout_workbench::diag::Sink = Arc::new(|_: &str| {});
    r.pin.video_models[0].mib = 20_000;
    r.pin.video_models[0].mib_measured = true;
    r.pin.video_models[1].mib = 20_000; // an estimate: never counts
    let gen = Arc::new(Gen::new(
        &r.pin,
        r.hub.clone(),
        Arc::new(Spy(seen.clone())),
        clock,
        sink.clone(),
        Arc::new(|| Verdict::Ok),
    ));
    let runner = Runner::new(
        r.pin.clone(),
        Settings::from_pin(&r.pin),
        gen,
        r.shelf.clone(),
        Arc::new(r.fake.clone()),
        r.fs.clone(),
        job::classes("LoadThing\nSampleThing\nSaveThing"),
        None,
        sink,
    );
    let res = runner.run(&r.spec("alpha-one"), &Cancel::new(), &mut |_| {});
    assert_eq!(
        res,
        Err(JobFailure::Start(GenFailure::Room {
            need_mib: 9,
            free_mib: 1
        }))
    );
    let _ = runner.run(&r.spec("beta-two"), &Cancel::new(), &mut |_| {});
    assert_eq!(
        *seen.lock().unwrap(),
        vec![Need { mib: Some(20_000) }, Need { mib: None }]
    );
    r.pin.video_models.clear();
}

// ---- the files ----

fn run_with_files(
    name: &str,
    files: Vec<Value>,
    make: &'static [&'static str],
) -> (Rig, Result<Outcome, JobFailure>) {
    let r = rig(name, |_| {});
    r.on_prompt(move |f, id| {
        started(f, id);
        for m in make {
            f.write("hw", &m.replace("JOB", id), b"x");
        }
        let fs: Vec<Value> = files
            .iter()
            .map(|v| {
                let mut v = v.clone();
                if let Some(n) = v["filename"].as_str() {
                    v["filename"] = json!(n.replace("JOB", id));
                }
                v
            })
            .collect();
        f.history_ok(id, &fs);
        f.event("execution_success", id, json!({}));
    });
    let res = r.run(&r.spec("alpha-one"));
    (r, res)
}

#[test]
fn a_file_comfyui_names_is_taken_only_when_it_is_ours() {
    // One good file and one bad: nothing is kept, the good one is not left in the outputs folder.
    let bad: Vec<Value> = vec![
        json!({"filename": "..\\evil.png", "subfolder": "hw", "type": "output"}),
        json!({"filename": "../evil.png", "subfolder": "hw", "type": "output"}),
        json!({"filename": "JOB_00001_.png", "subfolder": "", "type": "output"}),
        json!({"filename": "JOB_00001_.png", "subfolder": "other", "type": "output"}),
        json!({"filename": "JOB_00001_.png", "subfolder": "hw/..", "type": "output"}),
        json!({"filename": "JOB_00001_.png", "subfolder": "hw", "type": "input"}),
        json!({"filename": "someone-elses.png", "subfolder": "hw", "type": "output"}),
        json!({"filename": "JOB_00001_.exe", "subfolder": "hw", "type": "output"}),
        json!({"filename": "JOB_00001_", "subfolder": "hw", "type": "output"}),
        json!({"filename": "JOB_missing.png", "subfolder": "hw", "type": "output"}),
        json!({"filename": "C:\\Windows\\win.ini", "subfolder": "hw", "type": "output"}),
        json!({"filename": "JOB_00001_.png:evil.png", "subfolder": "hw", "type": "output"}),
        json!({"filename": "CON.png", "subfolder": "hw", "type": "output"}),
    ];
    for (n, b) in bad.into_iter().enumerate() {
        let good = json!({"filename": "JOB_00001_.png", "subfolder": "hw", "type": "output"});
        let (r, res) = run_with_files(
            &format!("badfile-{n}"),
            vec![good, b.clone()],
            &["JOB_00001_.png", "someone-elses.png", "JOB_00001_.exe"],
        );
        assert!(matches!(res, Err(JobFailure::Failed(_))), "{b}: {res:?}");
        let kept = std::fs::read_dir(&r.dest).map(|d| d.count()).unwrap_or(0);
        assert_eq!(kept, 0, "{b}: a half-done job keeps nothing");
        // The job's own files are swept; a file that is not its own is left alone.
        let left: Vec<_> = std::fs::read_dir(r.out.join("hw"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(
            left,
            vec![std::ffi::OsString::from("someone-elses.png")],
            "{b}"
        );
        r.released();
    }
}

#[test]
fn a_preview_is_skipped_and_a_report_that_points_elsewhere_is_refused_on_its_own() {
    let good = json!({"filename": "JOB_00001_.png", "subfolder": "hw", "type": "output"});
    let temp = json!({"filename": "JOB_00002_.png", "subfolder": "hw", "type": "temp"});
    let (r, res) = run_with_files(
        "temp",
        vec![good.clone(), temp],
        &["JOB_00001_.png", "JOB_00002_.png"],
    );
    assert_eq!(done(res).files.len(), 1, "the preview is not a result");
    r.swept();
    // A real file of ours is there, but the report says another folder or kind: not taken.
    for other in [
        json!({"filename": "JOB_00001_.png", "subfolder": "other", "type": "output"}),
        json!({"filename": "JOB_00001_.png", "subfolder": "", "type": "output"}),
        json!({"filename": "JOB_00001_.png", "subfolder": "hw", "type": "input"}),
    ] {
        let (r, res) = run_with_files("elsewhere", vec![other.clone()], &["JOB_00001_.png"]);
        assert!(
            matches!(res, Err(JobFailure::Failed(_))),
            "{other}: {res:?}"
        );
        assert!(!r.dest.exists() || std::fs::read_dir(&r.dest).unwrap().next().is_none());
    }
}

#[test]
fn a_name_in_use_is_never_replaced_and_several_files_are_numbered() {
    let r = rig("names", |_| {});
    std::fs::create_dir_all(&r.dest).unwrap();
    std::fs::write(r.dest.join("2026-12-17_10-00-00.mp4"), b"mine").unwrap();
    r.on_prompt(|f, id| {
        started(f, id);
        f.write("hw", &format!("{id}_00001_.mp4"), b"one");
        f.write("hw", &format!("{id}_00002_.png"), b"two");
        f.history_ok(
            id,
            &[
                Fake::file(&format!("{id}_00001_.mp4")),
                Fake::file(&format!("{id}_00002_.png")),
            ],
        );
        f.event("execution_success", id, json!({}));
    });
    let d = done(r.run(&r.spec("alpha-one")));
    assert_eq!(
        d.files,
        vec!["2026-12-17_10-00-00-1.mp4", "2026-12-17_10-00-00.png"]
    );
    assert_eq!(
        std::fs::read(r.dest.join("2026-12-17_10-00-00.mp4")).unwrap(),
        b"mine"
    );
    assert_eq!(
        std::fs::read(r.dest.join("2026-12-17_10-00-00-1.mp4")).unwrap(),
        b"one"
    );
}

#[test]
fn a_job_that_made_too_many_files_hands_over_only_the_cap() {
    let r = rig("many", |_| {});
    r.on_prompt(|f, id| {
        started(f, id);
        let names: Vec<String> = (0..40).map(|i| format!("{id}_{i:05}_.png")).collect();
        for n in &names {
            f.write("hw", n, b"x");
        }
        let v: Vec<Value> = names.iter().map(|n| Fake::file(n)).collect();
        f.history_ok(id, &v);
        f.event("execution_success", id, json!({}));
    });
    let d = done(r.run(&r.spec("alpha-one")));
    assert_eq!(
        d.files.len(),
        hideout_workbench::route_comfy::outputs::MAX_FILES
    );
    r.swept(); // the ones past the cap are swept too
}

// ---- the history of times ----

fn model(id: &str, table: bool) -> VideoModel {
    let mut m = entry(id, 1, false, "t", &[]);
    if !table {
        m.estimate.clear();
    }
    m
}

#[test]
fn an_estimate_is_this_pcs_own_median_then_the_entrys_row_and_never_a_guess() {
    let mut t = Times::default();
    let k = "832x480x33x20";
    let run = |s: u64, cold| Run {
        queue_s: 0,
        load_s: Some(10),
        run_s: s,
        cold,
    };
    let m = model("model-a", true);
    // Nothing run yet: the entry's own row (cold or warm), then nothing for a size it lacks.
    assert_eq!(times::estimate(&t, &m, k, true), Some(400));
    assert_eq!(times::estimate(&t, &m, k, false), Some(300));
    assert_eq!(times::estimate(&t, &m, "1x1x1x1", false), None);
    assert_eq!(
        times::estimate(&t, &model("model-b", false), k, false),
        None,
        "unknown stays unknown"
    );
    for s in [100, 300, 200] {
        assert!(t.add("model-a", k, run(s, false)));
    }
    assert!(t.add("model-a", k, run(999, true)));
    assert_eq!(
        times::estimate(&t, &m, k, false),
        Some(210),
        "median of 110, 210, 310"
    );
    assert_eq!(
        times::estimate(&t, &m, k, true),
        Some(1009),
        "cold runs apart from warm"
    );
    // Two models with the same size key never share a history.
    assert_eq!(
        times::estimate(&t, &model("model-b", true), k, false),
        Some(300)
    );
    // The last 20 only.
    for s in 0..30 {
        t.add("model-a", k, run(s, false));
    }
    assert_eq!(t.runs("model-a", k).len(), times::KEEP);
    // An unread load time counts as nothing added, and never as a made-up one.
    let mut u = Times::default();
    u.add(
        "model-a",
        k,
        Run {
            queue_s: 0,
            load_s: None,
            run_s: 77,
            cold: false,
        },
    );
    assert_eq!(times::estimate(&u, &m, k, false), Some(77));
    // A run in which nothing ran says nothing.
    assert!(!t.add(
        "model-a",
        k,
        Run {
            queue_s: 0,
            load_s: None,
            run_s: 0,
            cold: false
        }
    ));
    // Odd keys are not recorded.
    assert!(!t.add("Model A", k, run(1, false)));
    assert!(!t.add("model-a", "big", run(1, false)));
}

#[test]
fn the_times_file_reads_strictly_and_writes_whole() {
    let dir = scratch("times");
    let mut t = Times::default();
    t.add(
        "model-a",
        "832x480x33x20",
        Run {
            queue_s: 1,
            load_s: None,
            run_s: 5,
            cold: true,
        },
    );
    t.write(&dir).unwrap();
    assert_eq!(Times::read(&dir), t);
    assert!(!dir.join("generation-times.json.new").exists());
    for bad in [
        "{\"version\": 2, \"subjects\": {}}".to_string(),
        "{\"version\": 1, \"extra\": 1}".to_string(),
        "{\"version\": 1, \"subjects\": {\"Bad Id\": {}}}".to_string(),
        "{\"version\": 1, \"subjects\": {\"a\": {\"nope\": []}}}".to_string(),
        "{\"version\": 1, \"subjects\": {\"a\": {\"1x1x1x1\": [{\"queue_s\":1,\"load_s\":null,\"run_s\":1,\"cold\":true,\"more\":1}]}}}".to_string(),
        // A number that would overflow a sum is a damaged file.
        "{\"version\": 1, \"subjects\": {\"a\": {\"1x1x1x1\": [{\"queue_s\":1,\"load_s\":18446744073709551615,\"run_s\":18446744073709551615,\"cold\":true}]}}}".to_string(),
        "x".repeat(600 * 1024),
        "not json".to_string(),
    ] {
        std::fs::write(dir.join("generation-times.json"), bad).unwrap();
        assert_eq!(Times::read(&dir), Times::default());
    }
}

// ---- the HTTP calls ----

#[test]
fn the_calls_go_only_to_this_pc_and_are_bounded() {
    let limit = Duration::from_secs(2);
    for bad in [
        "http://127.0.0.2:80",
        "http://example.invalid:80",
        "https://127.0.0.1:80",
        "http://127.0.0.1",
    ] {
        assert_eq!(
            http::post_json(bad, "/x", &json!({}), limit),
            Err(NetFail::Refused),
            "{bad}"
        );
    }
    let r = rig("http", |_| {});
    let a = r.fake.address();
    for bad in ["x", "//x", "/a b", "/a\r\nb"] {
        assert_eq!(
            http::post_json(&a, bad, &json!({}), limit),
            Err(NetFail::Refused)
        );
    }
    // Too big a body is refused before it is sent.
    let big = json!({"x": "y".repeat(http::MAX_REQUEST)});
    assert_eq!(
        http::post_json(&a, "/free", &big, limit),
        Err(NetFail::Refused)
    );
    assert!(r.fake.requests("POST", "/free").is_empty());
    // A status is given whatever it is, and an empty body is None.
    let ok = http::post_json(&a, "/free", &json!({}), limit).unwrap();
    assert_eq!((ok.status, ok.body), (200, None));
    let nf = http::get_reply(&a, "/nothing", limit).unwrap();
    assert_eq!(nf.status, 404);
    // Nobody listening, and nobody answering.
    let dead = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://127.0.0.1:{}", l.local_addr().unwrap().port())
    };
    // Windows retries a refused connect for a while, so the limit may end it first.
    assert!(matches!(
        http::get_reply(&dead, "/x", limit),
        Err(NetFail::NoAnswer | NetFail::Timeout)
    ));
    r.fake.world().hang = Some("/hang".into());
    let t = Instant::now();
    assert_eq!(
        http::get_reply(&a, "/hang", Duration::from_millis(300)),
        Err(NetFail::NoAnswer),
        "closed without an answer"
    );
    assert!(t.elapsed() < Duration::from_secs(2));
    // A server that never answers at all is ended by the limit.
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let t = std::thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        std::thread::sleep(Duration::from_secs(2));
        drop(s);
    });
    let start = Instant::now();
    assert_eq!(
        http::get_reply(&addr, "/x", Duration::from_millis(300)),
        Err(NetFail::Timeout)
    );
    assert!(start.elapsed() < Duration::from_secs(2));
    t.join().unwrap();
}

#[test]
fn an_answer_that_is_too_big_or_not_http_is_garbled() {
    fn once(reply: Vec<u8>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut b = [0u8; 4096];
            let _ = s.read(&mut b);
            let _ = s.write_all(&reply);
        });
        addr
    }
    let limit = Duration::from_secs(3);
    let a = once(b"hello\r\n\r\n".to_vec());
    assert_eq!(http::get_reply(&a, "/x", limit), Err(NetFail::Garbled));
    let a = once(
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
            http::MAX_BODY + 1
        )
        .into_bytes(),
    );
    assert_eq!(http::get_reply(&a, "/x", limit), Err(NetFail::Garbled));
    let a =
        once(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n".to_vec());
    assert_eq!(
        http::get_reply(&a, "/x", limit).unwrap().body,
        Some(json!({}))
    );
    let a = once(b"HTTP/1.1 200 OK\r\n\r\n{\"a\":1}".to_vec());
    assert_eq!(
        http::get_reply(&a, "/x", limit).unwrap().body,
        Some(json!({"a": 1})),
        "read to the close"
    );
    let a = once(b"HTTP/1.1 204 No Content\r\n\r\n".to_vec());
    assert_eq!(http::get_reply(&a, "/x", limit).unwrap().status, 204);
    let mut huge = b"HTTP/1.1 200 OK\r\n\r\n".to_vec();
    huge.extend(std::iter::repeat_n(b'x', http::MAX_BODY + 200_000));
    let a = once(huge);
    assert_eq!(http::get_reply(&a, "/x", limit), Err(NetFail::Garbled));
}

#[test]
fn ids_are_lowercase_v4_and_new_ones_differ() {
    let a = job::new_uuid();
    let b = job::new_uuid();
    assert!(job::uuid_ok(&a) && job::uuid_ok(&b));
    assert_ne!(a, b);
    for bad in [
        "",
        "11111111-2222-4333-8444-55555555555",
        "11111111-2222-3333-8444-555555555555",
        "11111111-2222-4333-c444-555555555555",
        "11111111-2222-4333-8444-55555555555G",
        "11111111-2222-4333-8444-55555555555A",
        "11111111_2222_4333_8444_555555555555",
    ] {
        assert!(!job::uuid_ok(bad), "{bad}");
    }
}
