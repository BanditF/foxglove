//! Earlier conversations (A3 S7) driven whole through the app, window-free and mock-only: a
//! fake Thicket answers `vulpes.conversations.list`, `.read` and `.forget` on the app's own
//! wire (its answers shaped as Arete's `earlier.py` sends them, sanitised), pictures are real
//! files in scratch folders next to the test binary (never %TEMP%), and Show file is recorded,
//! never opened. Nothing launches Thicket, Hideout or the GPU.
//!
//! What must hold:
//! - The list gets a last group, **Earlier conversations**, with Thicket's rows (newest first),
//!   a Working mark on one Thicket is writing in, and a Delete with the hub's confirm on each;
//!   the hub keeps the list as sent.
//! - The list is asked for at the start and when the Workbench page comes into sight, never by
//!   itself: no answer means one deadline, then a note, and no second call.
//! - Thicket not installed, not running or not answering: the group says so with a next step.
//! - A conversation opens at once ("Reading the conversation…"), then fills page by page; its
//!   text is markdown with control and direction characters written out, its names one line.
//! - Each picture is a thumbnail sent once as an asset before the page that names it, within
//!   the asset cap; a picture that can't be read offers Show file, one that is missing or leads
//!   out of its folder says so with no Show file.
//! - Delete answers the hub only once Thicket has answered: `{}` and the tab closes when it is
//!   gone; Thicket's own refusal word for word; files in use keep a line with Try again; no
//!   answer in time says so; a late answer still closes the tab.

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::Session;
use hideout_workbench::earlier::{self, words as ew};
use hideout_workbench::service::{words, Engine, Service, DELETE_STATUS, PANEL};
use hideout_workbench::store::{Entry, ModelPin, Store, TitleFrom};
use serde_json::{json, Value};

const MODEL: &str = "qwen/qwen4-35b-a3b";
const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-earlier.json";
const GARDEN: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f9";
const FLASH: &str = "1f2e3d4c5b6a79880796a5b4c3d2e1f0";
const PLAIN: &str = "2b3c4d5e6f708192a3b4c5d6e7f80912";

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-earlier-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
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

// ---------------------------------------------------------------------------------------------
// The fake Thicket: three conversations, answered as `earlier.py` answers.

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Up,
    /// Not installed: no app provides the method.
    Missing,
    /// Installed, but it won't start (the hub's error 2).
    Down,
    /// Never answers.
    Silent,
}

struct Thicket {
    mode: Mode,
    convs: Vec<(String, Value, Vec<Value>)>,
    /// Messages per read page.
    per_page: usize,
    /// Scripted answers to forget, oldest first; none left: removed.
    forget: VecDeque<Result<Value, (i64, &'static str)>>,
    /// The calls it was asked, method and params.
    asked: Vec<(String, Value)>,
}

/// The data folder of the fake Thicket, with its pictures.
struct World {
    root: PathBuf,
    uploads: PathBuf,
    images: PathBuf,
}

fn world(name: &str) -> World {
    let root = scratch(name);
    let uploads = root.join("data").join("uploads").join(GARDEN);
    let images = root.join("images");
    std::fs::create_dir_all(&uploads).unwrap();
    std::fs::create_dir_all(&images).unwrap();
    std::fs::write(uploads.join("0123456789abcdef.png"), png(320, 200, 40)).unwrap();
    std::fs::write(images.join("beds.png"), png(240, 240, 200)).unwrap();
    std::fs::write(images.join("notes.png"), b"this is not a picture").unwrap();
    World {
        root,
        uploads,
        images,
    }
}

fn pic(name: &str, label: &str, path: Option<&Path>) -> Value {
    json!({"name": name, "label": label, "path": path.map(|p| p.display().to_string())})
}

impl Thicket {
    fn new(w: &World) -> Thicket {
        let garden = vec![
            json!({"index": 0, "role": "user", "who": "You",
                   "text": "Sort the seed list by sowing month and add a column for where each one goes in the beds.",
                   "pictures": [pic("seeds.png", "Picture you attached",
                                    Some(&w.uploads.join("0123456789abcdef.png")))]}),
            json!({"index": 1, "role": "assistant", "who": "Model",
                   "text": "Here is the list by month:\n\n| Month | Seed | Bed |\n|---|---|---|\n| March | Peas | North |\n| April | Carrots | South |\n\n- Peas go **first**.\n- Carrots after the frost.\n\nIgnore \u{202E}this\u{202C} and [a link](https://example.invalid).",
                   "pictures": [pic("beds.png", "the beds from above", Some(&w.images.join("beds.png"))),
                                pic("notes.png", "a page of notes", Some(&w.images.join("notes.png"))),
                                pic("gone.png", "the old plan", Some(&w.images.join("gone.png"))),
                                pic("../secret.png", "", None),
                                pic("up.png", "a picture one folder up",
                                    Some(&w.images.join("..").join("up.png")))]}),
            json!({"index": 3, "role": "user", "who": "You", "text": "Thanks. Keep the beds as they are.",
                   "pictures": []}),
            json!({"index": 4, "role": "assistant", "who": "Model", "text": "Done. The list is saved in seeds.md.",
                   "pictures": [], "pictures_more": 0}),
        ];
        let flash = vec![
            json!({"index": 0, "role": "user", "who": "You",
                   "text": "Why does the left half stop typing after a flash?", "pictures": []}),
            json!({"index": 1, "role": "assistant", "who": "Claude",
                   "text": "Flash the left half first, then", "pictures": []}),
        ];
        Thicket {
            mode: Mode::Up,
            convs: vec![
                (
                    GARDEN.into(),
                    json!({"id": GARDEN, "title": "Sort the seed list by sowing month",
                           "updated": "2026-12-06T18:20:00", "folder": "D:\\notes\\garden plan",
                           "running": false}),
                    garden,
                ),
                (
                    FLASH.into(),
                    json!({"id": FLASH, "title": "Why does the left half stop typing after a flash?",
                           "updated": "2026-12-07T09:02:11", "folder": "C:\\dev\\keeb-firmware",
                           "running": true}),
                    flash,
                ),
                (
                    PLAIN.into(),
                    json!({"id": PLAIN, "title": "New conversation", "updated": null,
                           "folder": null, "running": false}),
                    vec![],
                ),
            ],
            per_page: 2,
            forget: VecDeque::new(),
            asked: Vec::new(),
        }
    }

    fn error(id: &Value, code: i64, reason: &str) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": "refused",
               "data": {"reason": reason}}})
    }

    /// The answer to a request the app sent, or None when it doesn't answer.
    fn answer(&mut self, req: &Value) -> Option<Value> {
        let (id, method, params) = (&req["id"], req["method"].as_str()?, &req["params"]);
        if !method.starts_with("vulpes.conversations.") {
            return None;
        }
        self.asked.push((method.into(), params.clone()));
        match self.mode {
            Mode::Silent => return None,
            Mode::Missing => {
                return Some(json!({"jsonrpc": "2.0", "id": id,
                    "error": {"code": -32601, "message": "method not found"}}))
            }
            Mode::Down => {
                return Some(json!({"jsonrpc": "2.0", "id": id,
                    "error": {"code": 2, "message": "disconnected"}}))
            }
            Mode::Up => {}
        }
        let cid = params["id"].as_str().unwrap_or_default();
        let conv = self.convs.iter().find(|c| c.0 == cid);
        let result = match method {
            earlier::LIST => json!({"conversations": self.convs.iter().map(|c| c.1.clone())
                .collect::<Vec<_>>(), "more": false}),
            earlier::READ => {
                let Some((_, row, msgs)) = conv else {
                    return Some(Self::error(
                        id,
                        -32602,
                        "That conversation is gone. Pick another.",
                    ));
                };
                let from = params["from"].as_u64().unwrap_or(0);
                let rest: Vec<&Value> = msgs
                    .iter()
                    .filter(|m| m["index"].as_u64().unwrap() >= from)
                    .collect();
                let page: Vec<Value> = rest
                    .iter()
                    .take(self.per_page)
                    .map(|m| (*m).clone())
                    .collect();
                let next = rest.get(self.per_page).map(|m| m["index"].clone());
                let mut out = row.clone();
                out["messages"] = json!(page);
                out["next"] = next.unwrap_or(Value::Null);
                out
            }
            earlier::FORGET => match self.forget.pop_front() {
                Some(Err((code, reason))) => return Some(Self::error(id, code, reason)),
                Some(Ok(v)) => v,
                None => {
                    let gone = conv.is_none();
                    self.convs.retain(|c| c.0 != cid);
                    json!({"removed": true, "leftovers": 0, "gone": gone})
                }
            },
            _ => return None,
        };
        Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }
}

// ---------------------------------------------------------------------------------------------
// The hub's side of the wire.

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

    /// What the app sent since the last look.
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

    /// One line from the hub (or from Thicket, through the hub).
    fn send(&mut self, app: &mut Service, msg: Value) {
        app.hub_line(&mut self.s, &msg.to_string()).unwrap();
    }
}

/// Other pictures, enough that the hub is no longer taken to have the ones put before.
fn flood(app: &Service) {
    let ledger = app.sent_pictures();
    let other = vec![0u8; 200 * 1024];
    for n in 0..260 {
        ledger.put(&format!("{n:064x}"), "image/png", &other);
    }
    ledger.take();
}

/// Everything the app sends until Thicket has answered all it will and the thumbnails are made.
fn settle(app: &mut Service, hub: &mut Hub, t: &mut Thicket) -> Vec<Value> {
    let mut all = Vec::new();
    for _ in 0..200 {
        let out = hub.out(app);
        let mut more = false;
        for m in &out {
            if let Some(answer) = t.answer(m) {
                hub.send(app, answer);
                more = true;
            }
        }
        all.extend(out);
        if app.earlier().pictures_pending() {
            assert!(app.pump(Duration::from_secs(30)), "no thumbnails came");
            more = true;
        }
        if !more {
            return all;
        }
    }
    panic!("the app never settled");
}

fn app(name: &str) -> (Service, PathBuf) {
    let dir = scratch(&format!("{name}-store"));
    (
        Service::new(Store::open(&dir).0, Engine::claude_local(MODEL), "i1"),
        dir,
    )
}

fn call(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn of<'a>(out: &'a [Value], method: &str) -> Vec<&'a Value> {
    out.iter().filter(|m| m["method"] == method).collect()
}

fn last_list(out: &[Value]) -> Value {
    of(out, "ui.children")
        .last()
        .map(|m| m["params"].clone())
        .expect("a list")
}

fn earlier_group(list: &Value) -> Option<Value> {
    list["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == earlier::GROUP)
        .cloned()
}

fn panel(id: &str) -> String {
    format!("{PANEL}.{}", earlier::child_id(id))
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

fn strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
        Value::Object(o) => o.values().for_each(|x| strings(x, out)),
        _ => {}
    }
}

/// A tree the hub takes, in the app's words (no component-speak), every button's words its
/// accessible name (a button has no other name prop).
fn check_tree(tree: &Value) {
    let panel: hideout_contract::panel::Panel = serde_json::from_value(
        json!({"id": PANEL, "slot": "page", "title": "Workbench", "icon": "chat", "tree": tree}),
    )
    .unwrap();
    hideout_contract::panel::validate(&panel, &hideout_contract::panel::LIMITS)
        .unwrap_or_else(|e| panic!("{e:?}: {tree:#}"));
    let size = serde_json::to_vec(tree).unwrap().len();
    assert!(size <= earlier::TREE_BYTES, "{size}");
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
    fn buttons(n: &Value) {
        if n["type"] == "button" {
            assert!(n["props"].get("a11y_label").is_none(), "{n}");
            assert!(n["props"]["label"].as_str().is_some_and(|l| !l.is_empty()));
        }
        n["children"]
            .as_array()
            .into_iter()
            .flatten()
            .for_each(buttons);
    }
    buttons(tree);
}

fn check_list(list: &Value) {
    let parsed: hideout_contract::messages::UiChildren =
        serde_json::from_value(list.clone()).unwrap();
    let kept = hideout_contract::children::accept(parsed.clone()).unwrap();
    assert_eq!(kept, parsed, "the hub would change the list");
}

/// The last tree sent for child page `panel`.
fn last_tree(out: &[Value], panel: &str) -> Value {
    of(out, "ui.child.set")
        .into_iter()
        .rev()
        .find(|m| m["params"]["panel"] == panel)
        .map(|m| m["params"]["tree"].clone())
        .unwrap_or_else(|| panic!("no tree for {panel}"))
}

// ---------------------------------------------------------------------------------------------

#[test]
fn the_list_shows_earlier_conversations_last_with_marks_and_delete() {
    let w = world("list");
    let (mut a, store) = app("list");
    let mut hub = Hub::new();
    let mut t = Thicket::new(&w);
    a.ask_earlier();
    let out = settle(&mut a, &mut hub, &mut t);
    assert_eq!(t.asked, [(earlier::LIST.to_string(), json!({}))]);
    // While asking, the group said so.
    let first = &of(&out, "ui.children")[0]["params"];
    let g = earlier_group(first).unwrap();
    assert_eq!(g["note"], ew::ASKING);
    assert_eq!(g["rows"].as_array().unwrap().len(), 0);

    let list = last_list(&out);
    check_list(&list);
    let g = earlier_group(&list).unwrap();
    assert_eq!(
        list["groups"].as_array().unwrap().last().unwrap()["id"],
        earlier::GROUP
    );
    assert_eq!(g["title"], "Earlier conversations");
    assert!(g.get("note").is_none() && g.get("new").is_none(), "{g}");
    let rows = g["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["id"], earlier::child_id(GARDEN));
    assert_eq!(rows[1]["mark"], "running");
    assert_eq!(rows[1]["said"], "Working");
    // Thicket's "New conversation" isn't new here, and isn't the New button.
    assert_eq!(rows[2]["title"], "Untitled conversation");
    for r in rows {
        let ask = r["action"]["ask"].as_str().unwrap();
        assert_eq!(r["action"]["label"], "Delete");
        assert_eq!(r["action"]["confirm"], "Delete forever");
        assert!(ask.len() <= 240 && ask.starts_with("Delete \""), "{ask}");
    }
    assert!(rows[0]["action"]["ask"]
        .as_str()
        .unwrap()
        .ends_with("Files in garden plan stay as they are."));

    // Nothing more is asked by itself, and the page in sight again within 10 s asks nothing.
    assert!(of(&hub.out(&mut a), earlier::LIST).is_empty());
    hub.send(
        &mut a,
        json!({"jsonrpc": "2.0", "method": "ui.visibility",
               "params": {"panel": PANEL, "state": "visible"}}),
    );
    assert!(of(&hub.out(&mut a), earlier::LIST).is_empty());
    let _ = std::fs::remove_dir_all(&w.root);
    let _ = std::fs::remove_dir_all(&store);
}

#[test]
fn thicket_missing_down_or_silent_says_so_with_a_next_step() {
    let w = world("down");
    for (mode, note) in [
        (Mode::Missing, ew::NOT_INSTALLED),
        (Mode::Down, ew::NO_ANSWER),
        (Mode::Silent, ew::NO_ANSWER),
    ] {
        let (mut a, store) = app("down");
        let mut hub = Hub::new();
        let mut t = Thicket::new(&w);
        t.mode = mode;
        a.ask_earlier();
        let out = settle(&mut a, &mut hub, &mut t);
        if mode == Mode::Silent {
            // One deadline, no poll: then the note, and no second call.
            let at = a.next_wake().expect("the call's deadline");
            assert!(at > Instant::now() + Duration::from_secs(30));
            a.wake(at);
            let out = hub.out(&mut a);
            assert_eq!(earlier_group(&last_list(&out)).unwrap()["note"], note);
            assert!(of(&out, earlier::LIST).is_empty());
            assert!(a.next_wake().is_none(), "nothing more to wait for");
        } else {
            let g = earlier_group(&last_list(&out)).unwrap();
            assert_eq!(g["note"], note);
            assert!(g["rows"].as_array().unwrap().is_empty());
            check_list(&last_list(&out));
        }
        assert_eq!(t.asked.len(), 1);
        let _ = std::fs::remove_dir_all(&store);
    }
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn an_earlier_conversation_opens_read_only_with_its_pictures() {
    let w = world("open");
    let (mut a, store) = app("open");
    let shown: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    let rec = shown.clone();
    a.set_reveal(Arc::new(move |p: &Path| {
        rec.lock().unwrap().push(p.to_path_buf());
        Ok(())
    }));
    let mut hub = Hub::new();
    let mut t = Thicket::new(&w);
    a.ask_earlier();
    settle(&mut a, &mut hub, &mut t);

    hub.send(
        &mut a,
        call(50, "ui.child.open", json!({"panel": panel(GARDEN)})),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    // The frame answers at once.
    let opened = out.iter().find(|m| m["id"] == 50).unwrap();
    assert_eq!(
        opened["result"]["title"],
        "Sort the seed list by sowing month"
    );
    let frame = &opened["result"]["tree"];
    check_tree(frame);
    assert_eq!(
        find(frame, "wb-state").unwrap()["props"]["value"],
        ew::READING
    );
    // D: may be missing, empty or not a fixed drive here: either way no button, and a line.
    let said = find(frame, "wb-from").unwrap()["props"]["text"]
        .as_str()
        .unwrap();
    assert!(said == ew::FROM_PICK || said == ew::FROM_GONE, "{said}");
    assert_eq!(
        find(frame, "wb-folder").unwrap()["props"]["value"],
        "D:\\notes\\garden plan"
    );
    // Paged by `next`: 0 and 1, then 3 and 4.
    let reads: Vec<&Value> = t
        .asked
        .iter()
        .filter(|(m, _)| m == earlier::READ)
        .map(|(_, p)| p)
        .collect();
    assert_eq!(
        reads,
        [
            &json!({"id": GARDEN, "from": 0}),
            &json!({"id": GARDEN, "from": 3})
        ]
    );

    let tree = last_tree(&out, &panel(GARDEN));
    check_tree(&tree);
    assert!(find(&tree, "wb-state").is_none(), "read whole: {tree:#}");
    assert!(find(&tree, "wb-composer").is_none(), "read-only");
    assert_eq!(find(&tree, "m0-who").unwrap()["props"]["text"], "You");
    assert_eq!(find(&tree, "m1-who").unwrap()["props"]["text"], "Model");
    let text = find(&tree, "m1-text").unwrap();
    assert_eq!(text["type"], "markdown");
    let text = text["props"]["text"].as_str().unwrap();
    assert!(text.contains("| March | Peas | North |"));
    assert!(
        text.contains("\\u{202E}this") && !text.contains('\u{202E}'),
        "{text}"
    );
    assert!(find(&tree, "m4-text").is_some());

    // Pictures: an asset for each one shown, sent before the tree that names it.
    let puts = of(&out, "ui.asset.put");
    assert_eq!(puts.len(), 2, "the attachment and the beds");
    for put in &puts {
        let line = serde_json::to_vec(put).unwrap().len();
        assert!(line <= 256 * 1024);
        assert_eq!(put["params"]["hash"].as_str().unwrap().len(), 64);
    }
    let image = find(&tree, "m0-p0").unwrap();
    assert_eq!(image["type"], "image");
    assert_eq!(image["props"]["label"], "Picture you attached");
    assert_eq!(image["props"]["aspect"], 1.6);
    let pos = |pred: &dyn Fn(&Value) -> bool| out.iter().position(pred).unwrap();
    let put_at =
        pos(&|m| m["method"] == "ui.asset.put" && m["params"]["hash"] == image["props"]["hash"]);
    let named_at = pos(&|m| {
        m["method"] == "ui.child.set"
            && find(&m["params"]["tree"], "m0-p0").is_some_and(|n| n["type"] == "image")
    });
    assert!(put_at < named_at);
    assert_eq!(find(&tree, "m1-p0").unwrap()["type"], "image");
    // Can't be read: Show file. Missing, or leading out of its folder: no Show file.
    assert_eq!(
        find(&tree, "m1-p1-line").unwrap()["props"]["text"],
        ew::unshown("notes.png")
    );
    assert_eq!(
        find(&tree, "m1-p1-show").unwrap()["props"]["label"],
        "Show file"
    );
    assert!(find(&tree, "m1-p2-line").unwrap()["props"]["text"]
        .as_str()
        .unwrap()
        .starts_with(&format!(
            "Couldn't find the picture gone.png in {}.",
            w.images.display()
        )));
    assert!(find(&tree, "m1-p2-show").is_none());
    for k in [3, 4] {
        let words = find(&tree, &format!("m1-p{k}-line")).unwrap()["props"]["text"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            words.starts_with("This picture can't be shown here, because"),
            "{words}"
        );
        assert!(find(&tree, &format!("m1-p{k}-show")).is_none());
    }
    // Show file opens File Explorer on the file, checked again first, off the app's thread.
    hub.send(
        &mut a,
        call(
            51,
            "ui.event",
            json!({"panel": panel(GARDEN), "node": "m1-p1-show",
            "kind": "click", "value": null}),
        ),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    assert_eq!(
        out.iter().find(|m| m["id"] == 51).unwrap()["result"],
        json!({})
    );
    assert_eq!(*shown.lock().unwrap(), [w.images.join("notes.png")]);
    // The folder isn't on this PC: no button, and the line says how to go on.
    assert!(find(&tree, "wb-new").is_none() && find(&tree, "wb-new-hint").is_none());
    let said = find(&tree, "wb-from").unwrap()["props"]["text"]
        .as_str()
        .unwrap();
    assert!(said == ew::FROM_PICK || said == ew::FROM_GONE, "{said}");
    assert_eq!(
        ew::FROM_PICK,
        "This conversation is from Thicket and can only be read here. To go on, press New conversation at the top of the list, then use Choose folder… to pick the folder below."
    );
    // The app still answers the hub's own New (the call the page button makes).
    hub.send(
        &mut a,
        call(56, "ui.child.open", json!({"panel": PANEL, "new": true})),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    assert!(reply(&out, 56).unwrap()["result"]["tree"].is_object());
    // Opened again: the same pictures aren't sent twice.
    hub.send(
        &mut a,
        json!({"jsonrpc": "2.0", "method": "ui.visibility",
               "params": {"panel": panel(GARDEN), "state": "closed"}}),
    );
    hub.send(
        &mut a,
        call(52, "ui.child.open", json!({"panel": panel(GARDEN)})),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    assert!(of(&out, "ui.asset.put").is_empty());
    assert_eq!(
        find(&last_tree(&out, &panel(GARDEN)), "m0-p0").unwrap()["type"],
        "image"
    );

    // Out of sight while other pictures take the hub's room: made and put again.
    hub.send(
        &mut a,
        json!({"jsonrpc": "2.0", "method": "ui.visibility",
               "params": {"panel": panel(GARDEN), "state": "hidden"}}),
    );
    flood(&a);
    hub.send(
        &mut a,
        json!({"jsonrpc": "2.0", "method": "ui.visibility",
               "params": {"panel": panel(GARDEN), "state": "visible"}}),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    assert_eq!(of(&out, "ui.asset.put").len(), 2, "{out:?}");
    let tree = last_tree(&out, &panel(GARDEN));
    check_tree(&tree);
    assert_eq!(find(&tree, "m0-p0").unwrap()["type"], "image");
    assert_eq!(find(&tree, "m1-p0").unwrap()["type"], "image");

    // A conversation Thicket is writing in says so.
    hub.send(
        &mut a,
        call(53, "ui.child.open", json!({"panel": panel(FLASH)})),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    let tree = last_tree(&out, &panel(FLASH));
    assert_eq!(
        find(&tree, "wb-running").unwrap()["props"]["text"],
        ew::RUNNING
    );
    // One with no messages and no folder.
    hub.send(
        &mut a,
        call(54, "ui.child.open", json!({"panel": panel(PLAIN)})),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    let tree = last_tree(&out, &panel(PLAIN));
    assert_eq!(find(&tree, "wb-state").unwrap()["props"]["text"], ew::EMPTY);
    assert!(find(&tree, "wb-folder").is_none());
    let _ = std::fs::remove_dir_all(&w.root);
    let _ = std::fs::remove_dir_all(&store);
}

#[test]
fn a_read_that_fails_says_what_to_do_and_try_again_reads_again() {
    let w = world("readfail");
    let (mut a, store) = app("readfail");
    let mut hub = Hub::new();
    let mut t = Thicket::new(&w);
    a.ask_earlier();
    settle(&mut a, &mut hub, &mut t);
    t.mode = Mode::Down;
    hub.send(
        &mut a,
        call(60, "ui.child.open", json!({"panel": panel(GARDEN)})),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    let tree = last_tree(&out, &panel(GARDEN));
    check_tree(&tree);
    assert_eq!(
        find(&tree, "wb-state").unwrap()["props"]["value"],
        ew::READ_UNREACHABLE
    );
    assert_eq!(
        find(&tree, "wb-again").unwrap()["props"]["label"],
        "Try again"
    );
    // Gone in Thicket: its own words, and the list is asked again.
    t.mode = Mode::Up;
    t.convs.retain(|c| c.0 != GARDEN);
    hub.send(
        &mut a,
        call(
            61,
            "ui.event",
            json!({"panel": panel(GARDEN), "node": "wb-again", "kind": "click",
            "value": null}),
        ),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    let tree = last_tree(&out, &panel(GARDEN));
    assert_eq!(
        find(&tree, "wb-state").unwrap()["props"]["value"],
        "That conversation is gone. Pick another."
    );
    let rows = earlier_group(&last_list(&out)).unwrap()["rows"].clone();
    assert_eq!(rows.as_array().unwrap().len(), 2);
    // A broken answer never breaks the page.
    t.mode = Mode::Silent;
    hub.send(
        &mut a,
        call(62, "ui.child.open", json!({"panel": panel(PLAIN)})),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    let read = of(&out, earlier::READ)[0]["id"].clone();
    hub.send(
        &mut a,
        json!({"jsonrpc": "2.0", "id": read, "result": {"messages": "not a list"}}),
    );
    let tree = last_tree(&hub.out(&mut a), &panel(PLAIN));
    check_tree(&tree);
    assert_eq!(
        find(&tree, "wb-state").unwrap()["props"]["value"],
        ew::READ_BROKEN
    );
    assert!(find(&tree, "wb-again").is_some());
    let _ = std::fs::remove_dir_all(&w.root);
    let _ = std::fs::remove_dir_all(&store);
}

#[test]
fn a_long_conversation_keeps_its_newest_messages_within_the_caps() {
    let w = world("long");
    let (mut a, store) = app("long");
    let mut hub = Hub::new();
    let mut t = Thicket::new(&w);
    let big: Vec<Value> = (0..60)
        .map(|i| {
            json!({"index": i, "role": if i % 2 == 0 {"user"} else {"assistant"},
            "who": if i % 2 == 0 {"You"} else {"Claude"},
            "text": format!("{i} \"{}\"", "\\ x ".repeat(2_500)), "pictures": []})
        })
        .collect();
    t.convs[2].2 = big;
    t.per_page = 7;
    a.ask_earlier();
    settle(&mut a, &mut hub, &mut t);
    hub.send(
        &mut a,
        call(70, "ui.child.open", json!({"panel": panel(PLAIN)})),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    let tree = last_tree(&out, &panel(PLAIN));
    check_tree(&tree);
    assert_eq!(
        find(&tree, "wb-earlier").unwrap()["props"]["text"],
        ew::DROPPED
    );
    assert!(find(&tree, "m59-text").is_some(), "the newest is kept");
    assert!(find(&tree, "m0-text").is_none());
    let line = serde_json::to_vec(&json!({"jsonrpc": "2.0", "method": "ui.child.set",
        "params": {"panel": panel(PLAIN), "tree": tree}}))
    .unwrap();
    assert!(line.len() < 256 * 1024);
    let _ = std::fs::remove_dir_all(&w.root);
    let _ = std::fs::remove_dir_all(&store);
}

/// The hub's confirmed Delete on `id`, as call `n`.
fn delete(hub: &mut Hub, a: &mut Service, n: u64, id: &str) {
    hub.send(a, call(n, "ui.child.action", json!({"panel": panel(id)})));
}

fn reply(out: &[Value], n: u64) -> Option<Value> {
    out.iter()
        .find(|m| m["id"] == n && m.get("method").is_none())
        .cloned()
}

#[test]
fn delete_forever_goes_through_thicket_and_answers_when_it_has() {
    let w = world("delete");
    let (mut a, store) = app("delete");
    let mut hub = Hub::new();
    let mut t = Thicket::new(&w);
    a.ask_earlier();
    settle(&mut a, &mut hub, &mut t);
    hub.send(
        &mut a,
        call(80, "ui.child.open", json!({"panel": panel(GARDEN)})),
    );
    settle(&mut a, &mut hub, &mut t);

    // Removed: `{}`, the tab closes, the row goes, the Workbench page says so.
    delete(&mut hub, &mut a, 81, GARDEN);
    let mut out = hub.out(&mut a);
    assert!(reply(&out, 81).is_none(), "not before Thicket answered");
    for m in out.clone() {
        if let Some(r) = t.answer(&m) {
            hub.send(&mut a, r);
        }
    }
    out.extend(settle(&mut a, &mut hub, &mut t));
    assert_eq!(
        t.asked.last().unwrap(),
        &(earlier::FORGET.to_string(), json!({"id": GARDEN}))
    );
    assert_eq!(reply(&out, 81).unwrap()["result"], json!({}));
    let gone = of(&out, "ui.child.gone");
    assert_eq!(gone[0]["params"]["panel"], panel(GARDEN));
    let rows = earlier_group(&last_list(&out)).unwrap()["rows"].clone();
    assert!(rows
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["id"] != earlier::child_id(GARDEN)));
    let page = a.page_tree();
    assert_eq!(
        find(&page, DELETE_STATUS).unwrap()["props"]["value"],
        "Deleted \"Sort the seed list by sowing month\"."
    );
    assert!(!a.earlier().is_open(GARDEN));

    // Thicket's refusal, word for word.
    t.forget.push_back(Err((
        6,
        "Thicket is writing a reply. Wait or stop it, then try again.",
    )));
    delete(&mut hub, &mut a, 82, FLASH);
    let out = settle(&mut a, &mut hub, &mut t);
    let r = reply(&out, 82).unwrap();
    assert_eq!(
        r["error"]["data"]["reason"],
        "Thicket is writing a reply. Wait or stop it, then try again."
    );
    assert!(of(&out, "ui.child.gone").is_empty());

    // Files in use: refused, and a line with Try again on the Workbench page.
    t.forget
        .push_back(Ok(json!({"removed": false, "leftovers": 2, "gone": false})));
    delete(&mut hub, &mut a, 83, FLASH);
    let out = settle(&mut a, &mut hub, &mut t);
    assert_eq!(
        reply(&out, 83).unwrap()["error"]["data"]["reason"],
        ew::DELETE_IN_USE
    );
    let page = a.page_tree();
    let line = format!("wb-old-{FLASH}");
    assert_eq!(
        find(&page, &line).unwrap()["props"]["text"],
        "\"Why does the left half stop typing after a flash?\" isn't deleted yet: 2 of its files \
         are open in other apps. Close them there, then press Try again."
    );
    let again = find(&page, &format!("{line}-again")).unwrap();
    assert_eq!(again["props"]["label"], "Try again");
    assert_eq!(again["props"]["focus_after"], DELETE_STATUS);
    check_tree(&page);
    // Try again while they are still open: the status says so, above the line.
    t.forget
        .push_back(Ok(json!({"removed": false, "leftovers": 1, "gone": false})));
    hub.send(
        &mut a,
        call(
            87,
            "ui.event",
            json!({"panel": PANEL, "node": format!("{line}-again"),
            "kind": "click", "value": null}),
        ),
    );
    settle(&mut a, &mut hub, &mut t);
    let page = a.page_tree();
    assert_eq!(
        find(&page, DELETE_STATUS).unwrap()["props"]["value"],
        "\"Why does the left half stop typing after a flash?\" still isn't deleted. The line below \
         says what to do."
    );
    assert_eq!(
        find(&page, &line).unwrap()["props"]["text"],
        "\"Why does the left half stop typing after a flash?\" isn't deleted yet: 1 of its files \
         is open in other apps. Close it there, then press Try again."
    );
    hub.send(
        &mut a,
        call(
            84,
            "ui.event",
            json!({"panel": PANEL, "node": format!("{line}-again"),
            "kind": "click", "value": null}),
        ),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    assert_eq!(reply(&out, 84).unwrap()["result"], json!({}));
    assert_eq!(
        of(&out, "ui.child.gone")[0]["params"]["panel"],
        panel(FLASH)
    );
    assert!(find(&a.page_tree(), &line).is_none());

    // Not reachable: the app's own words.
    t.mode = Mode::Down;
    delete(&mut hub, &mut a, 85, PLAIN);
    let out = settle(&mut a, &mut hub, &mut t);
    assert_eq!(
        reply(&out, 85).unwrap()["error"]["data"]["reason"],
        ew::DELETE_UNREACHABLE
    );
    // The hub gave up, but Thicket may have deleted it: the list is asked for again.
    assert!(!of(&out, earlier::LIST).is_empty());

    // No answer in time: the hub is told before its own 30 s; a late answer still closes it.
    t.mode = Mode::Silent;
    delete(&mut hub, &mut a, 86, PLAIN);
    let out = settle(&mut a, &mut hub, &mut t);
    let forget = of(&out, earlier::FORGET)[0].clone();
    let by = a.next_wake().unwrap();
    assert!(by <= Instant::now() + earlier::DELETE_WITHIN);
    a.wake(by);
    let out = hub.out(&mut a);
    assert_eq!(
        reply(&out, 86).unwrap()["error"]["data"]["reason"],
        ew::DELETE_SLOW
    );
    t.mode = Mode::Up;
    let late = t.answer(&forget).unwrap();
    hub.send(&mut a, late);
    let out = settle(&mut a, &mut hub, &mut t);
    assert_eq!(
        of(&out, "ui.child.gone")[0]["params"]["panel"],
        panel(PLAIN)
    );
    assert!(
        earlier_group(&last_list(&out)).is_none(),
        "nothing earlier is left"
    );
    let _ = std::fs::remove_dir_all(&w.root);
    let _ = std::fs::remove_dir_all(&store);
}

/// An app conversation in the folder an earlier one is in, so that folder has a group.
fn garden_entry(folder: &str) -> Entry {
    Entry {
        id: format!("c{:031x}", 9),
        title: "Plan the beds".into(),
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
        created: 100,
        last_active: 100,
    }
}

/// A real folder under the world's scratch root, for an earlier conversation to be in.
fn real_folder(w: &World, name: &str) -> String {
    let mut dir = w.root.clone();
    for part in name.split('/') {
        dir.push(part);
    }
    std::fs::create_dir_all(&dir).unwrap();
    let text = dir.display().to_string();
    assert!(
        earlier::here_folder(&text) == earlier::Here::Usable(text.clone()),
        "the scratch folder {text:?} is not a plain folder path"
    );
    text
}

impl Thicket {
    /// Thicket recorded `folder` for the garden conversation.
    fn garden_in(&mut self, folder: &str) {
        self.convs[0].1["folder"] = json!(folder);
    }
}

/// The hub's call for a page `new` button press (contract 1.51): `from` is the page and node.
fn press(n: u64, from_panel: &str, node: &str) -> Value {
    call(
        n,
        "ui.child.open",
        json!({"panel": PANEL, "new": true, "from": {"panel": from_panel, "node": node}}),
    )
}

fn error_reason(out: &[Value], n: u64) -> String {
    reply(out, n).unwrap()["error"]["data"]["reason"]
        .as_str()
        .unwrap_or_else(|| panic!("no reason in {out:?}"))
        .to_string()
}

/// Opens the garden page and answers what the app asks.
fn open_garden(a: &mut Service, hub: &mut Hub, t: &mut Thicket, n: u64) -> Value {
    hub.send(a, call(n, "ui.child.open", json!({"panel": panel(GARDEN)})));
    let out = settle(a, hub, t);
    let tree = last_tree(&out, &panel(GARDEN));
    check_tree(&tree);
    tree
}

#[test]
fn the_button_is_drawn_for_a_usable_folder_with_or_without_a_group() {
    for with_group in [false, true] {
        let name = format!("here-{with_group}");
        let w = world(&name);
        let folder = real_folder(&w, "garden plan");
        let store = scratch(&format!("{name}-store"));
        let mut st = Store::open(&store).0;
        if with_group {
            st.put(garden_entry(&folder)).unwrap();
        }
        let mut a = Service::new(st, Engine::claude_local(MODEL), "i1");
        let mut hub = Hub::new();
        let mut t = Thicket::new(&w);
        t.garden_in(&folder);
        a.ask_earlier();
        let out = settle(&mut a, &mut hub, &mut t);
        let groups = last_list(&out)["groups"].as_array().unwrap().len();
        assert_eq!(groups, if with_group { 2 } else { 1 }, "the folder's group");
        let tree = open_garden(&mut a, &mut hub, &mut t, 30);
        assert_eq!(find(&tree, "wb-from").unwrap()["props"]["text"], ew::FROM);
        assert_eq!(
            find(&tree, "wb-folder").unwrap()["props"]["value"],
            folder.as_str()
        );
        // The same button either way: its label, the new-page behaviour, no group.
        assert_eq!(
            find(&tree, "wb-new").unwrap()["props"],
            json!({"label": "New conversation here", "new": true})
        );
        let _ = std::fs::remove_dir_all(&w.root);
        let _ = std::fs::remove_dir_all(&store);
    }
}

/// Folders that are not plain folders on a drive: shown, never used.
const ODD: [&str; 12] = [
    r"\\server\share\proj",
    r"\\?\C:\proj",
    r"\\?\UNC\server\share",
    r"\\.\C:\proj",
    r"C:proj",
    r"proj",
    r"C:\a\..\b",
    r"C:\PROGRA~1\x",
    r"C:\a\b:stream",
    r"C:\a\CON",
    r"C:\a\b.",
    "C:\\a\\b\u{202E}gpj",
];

#[test]
fn an_unusable_folder_gets_no_button_and_the_way_on() {
    let w = world("odd");
    for folder in ODD {
        let (mut a, store) = app("odd");
        let mut hub = Hub::new();
        let mut t = Thicket::new(&w);
        t.garden_in(folder);
        a.ask_earlier();
        settle(&mut a, &mut hub, &mut t);
        let tree = open_garden(&mut a, &mut hub, &mut t, 31);
        assert!(find(&tree, "wb-new").is_none(), "{folder:?}");
        assert_eq!(
            find(&tree, "wb-from").unwrap()["props"]["text"],
            ew::FROM_PICK,
            "{folder:?}"
        );
        // The press, were it sent anyway, is refused with the way on, and nothing opens.
        hub.send(&mut a, press(32, &panel(GARDEN), "wb-new"));
        let out = settle(&mut a, &mut hub, &mut t);
        assert_eq!(error_reason(&out, 32), words::PICK_HERE, "{folder:?}");
        assert!(of(&out, "ui.children").is_empty(), "{folder:?}");
        let _ = std::fs::remove_dir_all(&store);
    }
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_folder_that_is_gone_or_missing_says_so_and_has_no_button() {
    let w = world("none");
    let (mut a, store) = app("none");
    let mut hub = Hub::new();
    let mut t = Thicket::new(&w);
    t.garden_in(&w.root.join("not there").display().to_string());
    a.ask_earlier();
    settle(&mut a, &mut hub, &mut t);
    // The folder isn't on this PC: shown, no button, the way on.
    let tree = open_garden(&mut a, &mut hub, &mut t, 33);
    assert!(find(&tree, "wb-new").is_none());
    assert_eq!(
        find(&tree, "wb-from").unwrap()["props"]["text"],
        ew::FROM_GONE
    );
    assert!(!ew::FROM_GONE.contains("folder below"), "no such control");
    hub.send(&mut a, press(34, &panel(GARDEN), "wb-new"));
    let out = settle(&mut a, &mut hub, &mut t);
    assert_eq!(error_reason(&out, 34), words::GONE_HERE);
    // Thicket recorded no folder: no Folder row, no button, and no promise of "the same folder".
    hub.send(
        &mut a,
        call(35, "ui.child.open", json!({"panel": panel(PLAIN)})),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    let tree = last_tree(&out, &panel(PLAIN));
    assert!(find(&tree, "wb-new").is_none() && find(&tree, "wb-folder").is_none());
    assert_eq!(
        find(&tree, "wb-from").unwrap()["props"]["text"],
        ew::FROM_NONE
    );
    assert!(!ew::FROM_NONE.contains("same folder") && !ew::FROM_NONE.contains("Choose folder"));
    hub.send(&mut a, press(36, &panel(PLAIN), "wb-new"));
    let out = settle(&mut a, &mut hub, &mut t);
    assert_eq!(error_reason(&out, 36), words::PICK_HERE);
    let _ = std::fs::remove_dir_all(&store);
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn the_press_opens_a_draft_in_that_folder_and_leaves_the_usual_folder_alone() {
    let w = world("press");
    let folder = real_folder(&w, "garden plan");
    let usual = real_folder(&w, "usual");
    let (mut a, store) = app("press");
    let mut hub = Hub::new();
    let mut t = Thicket::new(&w);
    t.garden_in(&folder);
    a.ask_earlier();
    settle(&mut a, &mut hub, &mut t);
    open_garden(&mut a, &mut hub, &mut t, 40);

    // The user's usual folder: a plain New with a folder picked on it.
    hub.send(
        &mut a,
        call(41, "ui.child.open", json!({"panel": PANEL, "new": true})),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    let first = reply(&out, 41).unwrap()["result"]["child"]
        .as_str()
        .unwrap()
        .to_string();
    hub.send(
        &mut a,
        call(
            42,
            "ui.event",
            json!({"panel": format!("{PANEL}.{first}"), "node": "wb-pick", "kind": "picked",
                   "value": usual}),
        ),
    );
    settle(&mut a, &mut hub, &mut t);

    // New conversation here: a draft in the folder the page shows, not the usual one.
    hub.send(&mut a, press(43, &panel(GARDEN), "wb-new"));
    let out = settle(&mut a, &mut hub, &mut t);
    let opened = reply(&out, 43).unwrap();
    let here = opened["result"]["child"].as_str().unwrap();
    assert_ne!(here, first);
    check_tree(&opened["result"]["tree"]);
    assert_eq!(
        find(&opened["result"]["tree"], "wb-folder").unwrap()["props"]["value"],
        folder.as_str()
    );
    assert_eq!(of(&out, "ui.children").len(), 1, "the new draft is listed");

    // The next plain New is still in the usual folder.
    hub.send(
        &mut a,
        call(44, "ui.child.open", json!({"panel": PANEL, "new": true})),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    assert_eq!(
        find(&reply(&out, 44).unwrap()["result"]["tree"], "wb-folder").unwrap()["props"]["value"],
        usual.as_str()
    );

    // Another button, another page, or no `from` at all: the plain New it always was.
    let others = [
        press(45, &panel(GARDEN), "wb-other"),
        press(46, PANEL, "wb-new"),
        press(47, &format!("{PANEL}.g-0123"), "wb-new"),
        press(48, "elsewhere", "wb-new"),
    ];
    for call in others {
        let n = call["id"].as_u64().unwrap();
        hub.send(&mut a, call);
        let out = settle(&mut a, &mut hub, &mut t);
        assert_eq!(
            find(&reply(&out, n).unwrap()["result"]["tree"], "wb-folder").unwrap()["props"]
                ["value"],
            usual.as_str(),
            "call {n}"
        );
    }

    // A page the app hasn't read (or doesn't have): never another folder.
    hub.send(&mut a, press(49, &panel(FLASH), "wb-new"));
    let out = settle(&mut a, &mut hub, &mut t);
    assert_eq!(error_reason(&out, 49), words::NOT_READ_YET);
    hub.send(
        &mut a,
        press(50, &format!("{PANEL}.e-{}", "9".repeat(32)), "wb-new"),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    assert_eq!(error_reason(&out, 50), words::NOT_READ_YET);

    // The folder goes between the page and the press: nothing opens, and the words say so.
    std::fs::remove_dir_all(&folder).unwrap();
    hub.send(&mut a, press(51, &panel(GARDEN), "wb-new"));
    let out = settle(&mut a, &mut hub, &mut t);
    assert_eq!(error_reason(&out, 51), words::GONE_HERE);
    // The page is drawn again: no button, and no promise of "the same folder".
    let redrawn = last_tree(&out, &panel(GARDEN));
    assert!(find(&redrawn, "wb-new").is_none());
    assert_eq!(
        find(&redrawn, "wb-from").unwrap()["props"]["text"],
        ew::FROM_GONE
    );
    assert!(of(&out, "ui.children").is_empty(), "the list is as it was");
    assert!(reply(&out, 51).unwrap()["result"].is_null());
    let _ = std::fs::remove_dir_all(&store);
    let _ = std::fs::remove_dir_all(&w.root);
}

/// What really happens (documented, not a promise to change it): a draft made here is a draft
/// like any other. Until it is sent it leaves the usual folder alone; the first Send makes its
/// folder the one the next plain New starts in, as for every conversation.
#[test]
fn after_the_first_send_the_next_plain_new_starts_in_that_folder_like_for_any_draft() {
    let w = world("send");
    let folder = real_folder(&w, "garden plan");
    let usual = real_folder(&w, "usual");
    let (mut a, store) = app("send");
    let mut hub = Hub::new();
    let mut t = Thicket::new(&w);
    t.garden_in(&folder);
    a.ask_earlier();
    settle(&mut a, &mut hub, &mut t);
    open_garden(&mut a, &mut hub, &mut t, 70);
    hub.send(
        &mut a,
        call(71, "ui.child.open", json!({"panel": PANEL, "new": true})),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    let first = reply(&out, 71).unwrap()["result"]["child"]
        .as_str()
        .unwrap()
        .to_string();
    hub.send(
        &mut a,
        call(
            72,
            "ui.event",
            json!({"panel": format!("{PANEL}.{first}"), "node": "wb-pick", "kind": "picked",
                   "value": usual}),
        ),
    );
    settle(&mut a, &mut hub, &mut t);
    hub.send(&mut a, press(73, &panel(GARDEN), "wb-new"));
    let out = settle(&mut a, &mut hub, &mut t);
    let here = reply(&out, 73).unwrap()["result"]["child"]
        .as_str()
        .unwrap()
        .to_string();
    let next = |hub: &mut Hub, a: &mut Service, t: &mut Thicket, n: u64| {
        hub.send(
            a,
            call(n, "ui.child.open", json!({"panel": PANEL, "new": true})),
        );
        let out = settle(a, hub, t);
        find(&reply(&out, n).unwrap()["result"]["tree"], "wb-folder").unwrap()["props"]["value"]
            .clone()
    };
    assert_eq!(next(&mut hub, &mut a, &mut t, 74), usual.as_str(), "before");
    hub.send(
        &mut a,
        call(
            75,
            "ui.event",
            json!({"panel": format!("{PANEL}.{here}"), "node": "wb-composer", "kind": "submit",
                   "value": "Hello"}),
        ),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    assert_eq!(reply(&out, 75).unwrap()["result"], json!({}));
    assert_eq!(next(&mut hub, &mut a, &mut t, 76), folder.as_str(), "after");
    let _ = std::fs::remove_dir_all(&store);
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn every_new_refusal_fits_the_hubs_64_bytes_and_says_what_to_do() {
    for (w, next) in [
        (words::GONE_HERE, "Choose folder"),
        (words::CANT_OPEN_HERE, "retry"),
        (words::PICK_HERE, "Choose folder"),
        (words::NOT_READ_YET, "Press the button again"),
    ] {
        assert!(w.len() <= 64, "{w:?} is {} bytes", w.len());
        assert!(w.contains(next), "{w:?}");
        let lower = w.to_lowercase();
        for banned in [
            "module",
            "plugin",
            "hash",
            "grant",
            "provider",
            "runner",
            "vendor",
            "token",
            "sdk",
            "acp",
            "hub",
            "lm studio",
            "vram",
        ] {
            assert!(!lower.contains(banned), "{w:?} says {banned}");
        }
    }
    assert_eq!(
        words::GONE_HERE,
        "That folder is gone. Use New conversation, then Choose folder…"
    );
    assert_eq!(
        words::CANT_OPEN_HERE,
        "Can't open that folder. Check it in File Explorer, then retry."
    );
    assert_eq!(
        words::PICK_HERE,
        "Use New conversation, then Choose folder… to pick this folder."
    );
    assert_eq!(
        words::NOT_READ_YET,
        "Workbench is still reading this page. Press the button again."
    );
}

#[test]
fn the_s7_states_pass_the_contract_and_are_kept() {
    let w = world("vec");
    let mut own = serde_json::Map::new();
    let mut lists = serde_json::Map::new();
    let mut pages = serde_json::Map::new();
    let mut assets = serde_json::Map::new();
    let mut refusals = serde_json::Map::new();

    // The list while asking, then answered, then Thicket missing and silent; the app's own
    // conversations above the earlier ones.
    let store = scratch("vec-store");
    let mut st = Store::open(&store).0;
    for (n, folder, title, at) in [
        (
            1u8,
            r"C:\dev\fox-den",
            "Create hello.txt with one line.",
            600,
        ),
        (
            2,
            r"C:\dev\fox-den",
            "Rename the palette settings to match the docs",
            500,
        ),
        (
            3,
            r"C:\dev\keeb-firmware",
            "Add a battery dimming step for the right half",
            400,
        ),
    ] {
        st.put(Entry {
            id: format!("c{:031x}", n),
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
            memory: Default::default(),
            role: None,
            ws: None,
            created: at,
            last_active: at,
        })
        .unwrap();
    }
    let mut a = Service::new(st, Engine::claude_local(MODEL), "i1");
    let mut hub = Hub::new();
    let mut t = Thicket::new(&w);
    // A folder that is not there, under the scratch root: the same on every machine.
    t.garden_in(&w.root.join("garden plan gone").display().to_string());
    a.ask_earlier();
    let asking = hub.out(&mut a);
    lists.insert("list_earlier_asking".into(), last_list(&asking));
    for m in &asking {
        if let Some(r) = t.answer(m) {
            hub.send(&mut a, r);
        }
    }
    let out = settle(&mut a, &mut hub, &mut t);
    lists.insert("list_earlier".into(), last_list(&out));
    own.insert("page_before".into(), a.page_tree());

    // Pages: reading, read with pictures, Thicket writing in it, a read that failed, long.
    hub.send(
        &mut a,
        call(10, "ui.child.open", json!({"panel": panel(GARDEN)})),
    );
    let out = hub.out(&mut a);
    let opened = reply(&out, 10).unwrap()["result"].clone();
    pages.insert(
        "earlier_reading".into(),
        json!({"child": earlier::child_id(GARDEN), "title": opened["title"], "tree": opened["tree"]}),
    );
    for m in &out {
        if let Some(r) = t.answer(m) {
            hub.send(&mut a, r);
        }
    }
    let out = settle(&mut a, &mut hub, &mut t);
    for put in of(&out, "ui.asset.put") {
        assets.insert(
            put["params"]["hash"].as_str().unwrap().into(),
            json!({"mime": put["params"]["mime"], "data": put["params"]["data"]}),
        );
    }
    let pictures = last_tree(&out, &panel(GARDEN));
    pages.insert(
        "earlier_pictures".into(),
        json!({"child": earlier::child_id(GARDEN), "title": "Sort the seed list by sowing month",
               "tree": pictures}),
    );
    // The picture lines alone, for the review pictures (they are below the fold above).
    let mut lines = pictures.clone();
    let keep = ["wb-from", "m1-who", "m1-p1", "m1-p2", "m1-p3", "m1-p4"];
    lines["children"] = json!(pictures["children"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| keep.contains(&n["id"].as_str().unwrap_or_default()))
        .cloned()
        .collect::<Vec<_>>());
    pages.insert(
        "earlier_picture_lines".into(),
        json!({"child": earlier::child_id(GARDEN), "title": "Sort the seed list by sowing month",
               "tree": lines}),
    );

    hub.send(
        &mut a,
        call(11, "ui.child.open", json!({"panel": panel(FLASH)})),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    pages.insert(
        "earlier_running".into(),
        json!({"child": earlier::child_id(FLASH),
               "title": "Why does the left half stop typing after a flash?",
               "tree": last_tree(&out, &panel(FLASH))}),
    );
    t.mode = Mode::Down;
    hub.send(
        &mut a,
        call(12, "ui.child.open", json!({"panel": panel(PLAIN)})),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    pages.insert(
        "earlier_unreachable".into(),
        json!({"child": earlier::child_id(PLAIN), "title": "Untitled conversation",
               "tree": last_tree(&out, &panel(PLAIN))}),
    );
    t.mode = Mode::Up;

    // The Workbench page with a delete Thicket couldn't finish, then after Try again.
    t.forget
        .push_back(Ok(json!({"removed": false, "leftovers": 2, "gone": false})));
    delete(&mut hub, &mut a, 13, FLASH);
    settle(&mut a, &mut hub, &mut t);
    own.insert("page_earlier_in_use".into(), a.page_tree());
    hub.send(
        &mut a,
        call(
            14,
            "ui.event",
            json!({"panel": PANEL, "node": format!("wb-old-{FLASH}-again"),
            "kind": "click", "value": null}),
        ),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    own.insert("page_earlier_deleted".into(), a.page_tree());
    lists.insert("list_after_earlier_delete".into(), last_list(&out));
    let _ = std::fs::remove_dir_all(&store);

    // The folder is on this PC: the button is drawn, with no group. The folder is one under the
    // scratch root, written as one fixed folder in the kept file below.
    let store = scratch("vec-here");
    let folder = real_folder(&w, "garden plan");
    let (mut a, store) = (
        Service::new(Store::open(&store).0, Engine::claude_local(MODEL), "i1"),
        store,
    );
    let mut hub = Hub::new();
    let mut t = Thicket::new(&w);
    t.garden_in(&folder);
    a.ask_earlier();
    settle(&mut a, &mut hub, &mut t);
    hub.send(
        &mut a,
        call(16, "ui.child.open", json!({"panel": panel(GARDEN)})),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    pages.insert(
        "earlier_new_here".into(),
        json!({"child": earlier::child_id(GARDEN), "title": "Sort the seed list by sowing month",
               "tree": last_tree(&out, &panel(GARDEN))}),
    );
    // A plain press (a hub of contract 1.39): this button can't work there, and the line says
    // where the working one is.
    hub.send(
        &mut a,
        call(
            15,
            "ui.event",
            json!({"panel": panel(GARDEN), "node": "wb-new", "kind": "click",
                   "value": null}),
        ),
    );
    let out = settle(&mut a, &mut hub, &mut t);
    assert_eq!(reply(&out, 15).unwrap()["result"], json!({}));
    let pressed = last_tree(&out, &panel(GARDEN));
    assert_eq!(
        find(&pressed, "wb-new-hint").unwrap()["props"]["value"],
        "This button needs a newer Hideout. Press New conversation at the top of the list instead."
    );
    pages.insert(
        "earlier_new_pressed".into(),
        json!({"child": earlier::child_id(GARDEN), "title": "Sort the seed list by sowing month",
               "tree": pressed}),
    );
    // The folder goes between the page and the press: the app refuses with its words (the
    // hub shows them on this page and on the Workbench page).
    std::fs::remove_dir_all(&folder).unwrap();
    hub.send(&mut a, press(17, &panel(GARDEN), "wb-new"));
    let out = settle(&mut a, &mut hub, &mut t);
    let gone = reply(&out, 17).unwrap()["error"]["data"].clone();
    assert_eq!(gone["reason"], words::GONE_HERE);
    refusals.insert("new_here_gone".into(), gone);
    // The page, drawn again by the app after that refusal: no button, the way on.
    pages.insert(
        "earlier_after_gone".into(),
        json!({"child": earlier::child_id(GARDEN), "title": "Sort the seed list by sowing month",
               "tree": last_tree(&out, &panel(GARDEN))}),
    );
    // A folder in the form of a network share: shown, never used.
    let mut again = Thicket::new(&w);
    again.garden_in(r"\\server\share\garden plan");
    a.ask_earlier();
    hub.send(
        &mut a,
        json!({"jsonrpc": "2.0", "method": "ui.visibility",
               "params": {"panel": panel(GARDEN), "state": "closed"}}),
    );
    hub.send(
        &mut a,
        call(18, "ui.child.open", json!({"panel": panel(GARDEN)})),
    );
    let out = settle(&mut a, &mut hub, &mut again);
    pages.insert(
        "earlier_from_pick".into(),
        json!({"child": earlier::child_id(GARDEN), "title": "Sort the seed list by sowing month",
               "tree": last_tree(&out, &panel(GARDEN))}),
    );
    // A long folder path that is usable: it wraps, and the folder's own name stays readable.
    let long = real_folder(
        &w,
        "Client work 2026/split keyboard firmware/north wing rework with the new battery board/final candidate for the winter release",
    );
    let mut longer = Thicket::new(&w);
    longer.garden_in(&long);
    a.ask_earlier();
    hub.send(
        &mut a,
        json!({"jsonrpc": "2.0", "method": "ui.visibility",
               "params": {"panel": panel(GARDEN), "state": "closed"}}),
    );
    hub.send(
        &mut a,
        call(20, "ui.child.open", json!({"panel": panel(GARDEN)})),
    );
    let out = settle(&mut a, &mut hub, &mut longer);
    pages.insert(
        "earlier_long_folder".into(),
        json!({"child": earlier::child_id(GARDEN), "title": "Sort the seed list by sowing month",
               "tree": last_tree(&out, &panel(GARDEN))}),
    );
    // Thicket recorded no folder.
    hub.send(
        &mut a,
        call(19, "ui.child.open", json!({"panel": panel(PLAIN)})),
    );
    let out = settle(&mut a, &mut hub, &mut again);
    pages.insert(
        "earlier_from_none".into(),
        json!({"child": earlier::child_id(PLAIN), "title": "New conversation",
               "tree": last_tree(&out, &panel(PLAIN))}),
    );
    let _ = std::fs::remove_dir_all(&store);

    for (mode, name) in [
        (Mode::Missing, "list_earlier_missing"),
        (Mode::Silent, "list_earlier_silent"),
    ] {
        let (mut a, store) = app("vec-down");
        let mut hub = Hub::new();
        let mut t = Thicket::new(&w);
        t.mode = mode;
        a.ask_earlier();
        let out = settle(&mut a, &mut hub, &mut t);
        let list = if mode == Mode::Silent {
            let at = a.next_wake().unwrap();
            a.wake(at);
            last_list(&hub.out(&mut a))
        } else {
            last_list(&out)
        };
        lists.insert(name.into(), list);
        let _ = std::fs::remove_dir_all(&store);
    }

    for tree in own.values() {
        check_tree(tree);
    }
    for p in pages.values() {
        check_tree(&p["tree"]);
    }
    for list in lists.values() {
        check_list(list);
    }
    let mut v = json!({"reply": {"panel": "none", "text": ""}, "own": own, "lists": lists,
                   "pages": pages, "assets": assets,
                   "refusals": refusals});
    without_folder_rows(&mut v);
    let text = serde_json::to_string_pretty(&v).unwrap() + "\n";
    // The scratch folder (with this run's process id) as one fixed folder.
    let root = serde_json::to_string(&w.root.display().to_string()).unwrap();
    let text = text.replace(root.trim_matches('"'), "C:\\\\AI");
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
    let _ = std::fs::remove_dir_all(&w.root);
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
