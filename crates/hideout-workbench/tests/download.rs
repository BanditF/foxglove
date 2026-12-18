//! G4e: the download core and the approval card (`hideout_workbench::download`). Window-free and
//! fake-only: a scripted network (no test reaches one; every address is under `.example`), scratch
//! folders under the build target (never %TEMP%, never `C:\AI`), and a disk whose free space and
//! fullness the test sets.
//!
//! What must hold, and the mutation each test catches:
//! - **Nothing downloads without the user's yes** (`no_press_no_bytes`, `a_yes_is_for_one_file`,
//!   `a_press_that_does_not_fit_adds_no_yes`). Mutation: `run` skipping the approval check.
//! - **The checksum is pinned and read before the final name** (`a_wrong_file_is_deleted_and_never_used`,
//!   `a_file_of_the_wrong_length_is_refused`). Mutation: skipping the comparison, or moving first.
//! - **Resumable, never silently trusted** (`an_interrupted_download_carries_on_from_its_partial_file`,
//!   `a_partial_file_nobody_vouches_for_is_not_used`, `the_server_changing_the_file_starts_over_and_says_so`).
//!   Mutations: no `Range`; trusting a partial file without its sidecar; no `If-Range`.
//! - **Only under the app's own data folder** (`names_and_folders_cannot_escape`,
//!   `the_data_folder_must_be_plain`, `a_link_in_the_folder_is_refused`). Mutation: no name check.
//! - **Sizes are measured or unknown, and unknown never fits** (`an_unknown_size_is_shown_as_unknown`,
//!   `too_little_room_is_a_refusal_not_a_download`). Mutation: unknown shown as 0 or as fitting.
//! - Redirects, errors, a stall, a full disk, gaming, Pause, Cancel, no overwrite, the record, the
//!   words (banned words, a refusal says what to do next, a control's words are its accessible
//!   name), and the states as vectors (`HIDEOUT_BLESS=1` writes them).

use std::io::{self, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use hideout_workbench::download::card::{self, Fail};
use hideout_workbench::download::core::{Held, Limits, Sidecar};
use hideout_workbench::download::disk::{Disk, Part, RealDisk};
use hideout_workbench::download::net::{Ask, Head, NetError, Transport};
use hideout_workbench::download::request::{
    host_allowed, host_pattern_ok, https_host, https_parts, Invalid,
};
use hideout_workbench::download::{
    words, Action, Button, Card, Control, Destination, Downloader, Event, Item, Outcome, Request,
    State, Why,
};
use hideout_workbench::route_comfy::pin::Pin;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-download.json";
const NOW: u64 = 1_800_000_000_000;
const GIB: u64 = 1 << 30;

fn sha(b: &[u8]) -> String {
    hideout_workbench::route_comfy::install::hex(&Sha256::digest(b))
}

/// Bytes that are not all alike, `n` of them.
fn payload(n: usize, seed: u8) -> Vec<u8> {
    (0..n)
        .map(|i| {
            (i as u8)
                .wrapping_mul(31)
                .wrapping_add(seed)
                .wrapping_add((i >> 8) as u8)
        })
        .collect()
}

fn request(content: &[u8]) -> Request {
    Request {
        id: "demo-model".into(),
        title: "Demo video model".into(),
        repo: "owner/demo".into(),
        revision: "4b53a35191437de05370da548e59aeabe2a5a09a".into(),
        file: "demo_model.safetensors".into(),
        folder: "diffusion_models".into(),
        url: "https://files.example/owner/demo/resolve/rev/demo_model.safetensors".into(),
        hosts: vec!["files.example".into(), "*.files.example".into()],
        bytes: Some(content.len() as u64),
        sha256: sha(content),
        licence: "Apache-2.0: open source.".into(),
    }
}

fn world(name: &str) -> (PathBuf, Destination) {
    let data = scratch::temp_dir().join(name);
    std::fs::create_dir_all(&data).unwrap();
    let dest = Destination::under(&data).expect("a scratch folder is a plain data folder");
    (data, dest)
}

// ---------------------------------------------------------------------------------------------
// A scripted network.

type Handler = Box<dyn Fn(&str, &Ask) -> Result<(Head, Body), NetError> + Send + Sync>;

struct Body {
    data: Cursor<Vec<u8>>,
    /// After this many bytes every read fails like a stalled connection.
    stall_after: Option<usize>,
    /// Called on every read, before it.
    on_read: Option<Arc<dyn Fn() + Send + Sync>>,
    given: usize,
    endless: bool,
}

impl Body {
    fn of(data: Vec<u8>) -> Body {
        Body {
            data: Cursor::new(data),
            stall_after: None,
            on_read: None,
            given: 0,
            endless: false,
        }
    }

    /// A body that never ends.
    fn endless() -> Body {
        Body {
            endless: true,
            ..Body::of(Vec::new())
        }
    }
}

impl Read for Body {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(f) = &self.on_read {
            f();
        }
        let room = match self.stall_after {
            Some(cut) if self.given >= cut => return Err(io::Error::from(io::ErrorKind::TimedOut)),
            Some(cut) => buf.len().min(cut - self.given),
            None => buf.len(),
        };
        if self.endless {
            buf[..room].fill(7);
            self.given += room;
            return Ok(room);
        }
        let n = self.data.read(&mut buf[..room])?;
        self.given += n;
        Ok(n)
    }
}

struct Net {
    handler: Handler,
    calls: Mutex<Vec<(String, Ask)>>,
}

impl Net {
    fn new(
        handler: impl Fn(&str, &Ask) -> Result<(Head, Body), NetError> + Send + Sync + 'static,
    ) -> Net {
        Net {
            handler: Box::new(handler),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<(String, Ask)> {
        self.calls.lock().unwrap().clone()
    }
}

impl Transport for Net {
    fn open(&self, url: &str, ask: &Ask) -> Result<(Head, Box<dyn Read + Send>), NetError> {
        self.calls
            .lock()
            .unwrap()
            .push((url.to_string(), ask.clone()));
        (self.handler)(url, ask).map(|(h, b)| (h, Box::new(b) as Box<dyn Read + Send>))
    }
}

fn head(status: u16) -> Head {
    Head {
        status,
        ..Head::default()
    }
}

/// A server that holds `content`, with `Range` and `If-Range` as a real one has them. `cut`
/// stalls the first answer after that many body bytes.
fn server(content: Vec<u8>, etag: &'static str, cut: Option<usize>) -> Net {
    let first = AtomicUsize::new(0);
    Net::new(move |_url, ask| {
        let n = content.len() as u64;
        let mut stall = if first.fetch_add(1, Ordering::SeqCst) == 0 {
            cut
        } else {
            None
        };
        let ranged = match (&ask.range_from, &ask.if_range) {
            (Some(from), Some(v)) if v == etag => Some(*from),
            _ => None,
        };
        let (h, data) = match ranged {
            Some(from) if from >= n => {
                return Ok((
                    Head {
                        content_range: Some(format!("bytes */{n}")),
                        ..head(416)
                    },
                    Body::of(Vec::new()),
                ))
            }
            Some(from) => (
                Head {
                    content_length: Some(n - from),
                    content_range: Some(format!("bytes {from}-{}/{n}", n - 1)),
                    etag: Some(etag.into()),
                    ..head(206)
                },
                content[from as usize..].to_vec(),
            ),
            None => (
                Head {
                    content_length: Some(n),
                    etag: Some(etag.into()),
                    ..head(200)
                },
                content.clone(),
            ),
        };
        let mut b = Body::of(data);
        b.stall_after = stall.take();
        Ok((h, b))
    })
}

/// A server that holds `content` and can be stopped by `on_read` (a button press, gaming).
fn server_with_hook(content: Vec<u8>, hook: Arc<dyn Fn() + Send + Sync>) -> Net {
    Net::new(move |_, ask| {
        let from = ask.range_from.unwrap_or(0) as usize;
        let mut b = Body::of(content[from..].to_vec());
        b.on_read = Some(hook.clone());
        let mut h = Head {
            content_length: Some((content.len() - from) as u64),
            etag: Some("\"v1\"".into()),
            ..head(200)
        };
        if from > 0 {
            h.status = 206;
            h.content_range = Some(format!(
                "bytes {from}-{}/{}",
                content.len() - 1,
                content.len()
            ));
        }
        Ok((h, b))
    })
}

fn status_only(status: u16) -> Net {
    Net::new(move |_, _| Ok((head(status), Body::of(Vec::new()))))
}

// ---------------------------------------------------------------------------------------------
// A disk that can be full or unreadable.

struct FakeDisk {
    free: Option<u64>,
    /// Once this many bytes went through all writers, free space reads as the second number.
    free_drop: Option<(usize, u64)>,
    /// Writes fail with "disk full" once this many bytes went through all writers.
    full_after: Option<usize>,
    written: Arc<AtomicUsize>,
    /// Runs just before a finished file is moved to its name.
    before_rename: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl FakeDisk {
    fn roomy() -> FakeDisk {
        FakeDisk {
            free: Some(10_000 * GIB),
            free_drop: None,
            full_after: None,
            written: Arc::default(),
            before_rename: None,
        }
    }
}

struct FullPart {
    inner: Box<dyn Part>,
    left: Option<usize>,
    written: Arc<AtomicUsize>,
    before_rename: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Write for FullPart {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let total = self.written.load(Ordering::SeqCst);
        if let Some(limit) = self.left {
            if total >= limit {
                return Err(io::Error::from(io::ErrorKind::StorageFull));
            }
            let n = b.len().min(limit - total);
            self.written.fetch_add(n, Ordering::SeqCst);
            return self.inner.write(&b[..n]);
        }
        self.written.fetch_add(b.len(), Ordering::SeqCst);
        self.inner.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl Read for FullPart {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.inner.read(b)
    }
}

impl io::Seek for FullPart {
    fn seek(&mut self, p: io::SeekFrom) -> io::Result<u64> {
        self.inner.seek(p)
    }
}

impl Part for FullPart {
    fn size(&self) -> io::Result<u64> {
        self.inner.size()
    }
    fn set_len(&mut self, n: u64) -> io::Result<()> {
        self.inner.set_len(n)
    }
    fn finish(&mut self) -> io::Result<()> {
        self.inner.finish()
    }
    fn rename_no_replace(&mut self, to: &Path) -> io::Result<()> {
        if let Some(f) = &self.before_rename {
            f();
        }
        self.inner.rename_no_replace(to)
    }
}

impl Disk for FakeDisk {
    fn free(&self, _: &Path) -> Option<u64> {
        match self.free_drop {
            Some((after, low)) if self.written.load(Ordering::SeqCst) >= after => Some(low),
            _ => self.free,
        }
    }
    fn open_part(&self, path: &Path) -> io::Result<Box<dyn Part>> {
        Ok(Box::new(FullPart {
            inner: RealDisk.open_part(path)?,
            left: self.full_after,
            written: self.written.clone(),
            before_rename: self.before_rename.clone(),
        }))
    }
}

struct Lab {
    net: Net,
    disk: FakeDisk,
    dest: Destination,
    log: Mutex<Vec<String>>,
    limits: Limits,
}

impl Lab {
    fn new(net: Net, dest: &Destination) -> Lab {
        Lab {
            net,
            disk: FakeDisk::roomy(),
            dest: dest.clone(),
            log: Mutex::new(Vec::new()),
            limits: Limits::default(),
        }
    }

    fn lines(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn with<R>(&self, f: impl FnOnce(&Downloader) -> R) -> R {
        let log = |l: &str| self.log.lock().unwrap().push(l.to_string());
        let now = || NOW;
        let d = Downloader {
            net: &self.net,
            disk: &self.disk,
            dest: &self.dest,
            log: &log,
            now_ms: &now,
            limits: self.limits,
        };
        f(&d)
    }

    /// One press of `b` on `card`, and whatever it starts, run to its end. Every page drawn on
    /// the way is checked; the lines said are returned.
    fn press(&self, card: &mut Card, b: Button, control: &Control) -> Vec<String> {
        let action = card.press(b, NOW);
        self.act(card, action, control)
    }

    fn act(&self, card: &mut Card, action: Action, control: &Control) -> Vec<String> {
        let mut shown = Vec::new();
        match action {
            Action::Start(v) => self.with(|d| {
                card::run(card, d, v, control, &mut |c| {
                    check_tree("running", &c.tree());
                    shown.push(said_line(&c.tree()));
                })
            }),
            Action::Discard(reqs) => self.with(|d| reqs.iter().for_each(|r| d.discard(r))),
            _ => {}
        }
        shown
    }
}

/// A press, the way the page sends it: by the id of the card's control.
trait Press {
    fn press(&mut self, b: Button, now: u64) -> Action;
}

impl Press for Card {
    fn press(&mut self, b: Button, now: u64) -> Action {
        let id = self.control_id(b);
        self.on_control(&id, now)
    }
}

fn said_line(tree: &Value) -> String {
    let mut w = Vec::new();
    said(tree, &mut w);
    w.join(" | ")
}

fn card_for(reqs: &[Request], dest: &Destination, free: Option<u64>) -> Card {
    let items = reqs
        .iter()
        .map(|r| Item {
            req: r.clone(),
            on_pc: false,
            have: 0,
        })
        .collect();
    Card::new("demo", "Demo video model", items, free, dest).unwrap()
}

fn roomy_card(req: &Request, dest: &Destination) -> Card {
    card_for(std::slice::from_ref(req), dest, Some(10_000 * GIB))
}

/// A card that found `have` bytes of a partial file (an app restart).
fn restarted_card(req: &Request, dest: &Destination, have: u64) -> Card {
    let items = vec![Item {
        req: req.clone(),
        on_pc: false,
        have,
    }];
    Card::new("demo", "Demo video model", items, Some(10_000 * GIB), dest).unwrap()
}

fn folder_files(dest: &Destination, req: &Request) -> Vec<String> {
    let dir = dest.dir_for(req).unwrap();
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|r| {
            r.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn part_len(dest: &Destination, req: &Request) -> Option<u64> {
    std::fs::metadata(dest.part_for(req).unwrap())
        .ok()
        .map(|m| m.len())
}

fn put_partial(dest: &Destination, req: &Request, bytes: &[u8], sidecar: Option<Vec<u8>>) {
    std::fs::create_dir_all(dest.dir_for(req).unwrap()).unwrap();
    std::fs::write(dest.part_for(req).unwrap(), bytes).unwrap();
    if let Some(s) = sidecar {
        std::fs::write(dest.sidecar_for(req).unwrap(), s).unwrap();
    }
}

fn side_json(r: &Request, edit: impl FnOnce(&mut Sidecar)) -> Vec<u8> {
    let mut s = Sidecar {
        version: 1,
        id: r.id.clone(),
        url: r.url.clone(),
        revision: r.revision.clone(),
        sha256: r.sha256.clone(),
        bytes: r.bytes,
        etag: Some("\"v1\"".into()),
        last_modified: None,
        approved_at: 1,
    };
    edit(&mut s);
    serde_json::to_vec(&s).unwrap()
}

// ---------------------------------------------------------------------------------------------
// The words a user may read.

fn said(v: &Value, out: &mut Vec<String>) {
    const WORDS: [&str; 6] = ["label", "text", "value", "hint", "title", "note"];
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

const BANNED: [&str; 31] = [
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
    "checksum",
    "sha256",
    "sha",
    "http",
    "https",
    "url",
    "api",
    "wasm",
    "revision",
];

fn clean_words(what: &str, text: &str) {
    let lower = text.to_lowercase();
    for banned in BANNED {
        assert!(
            !lower
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| w == banned),
            "{what}: {text:?} says {banned}"
        );
    }
    assert!(!lower.contains("lm studio"), "{what}: {text:?}");
}

/// A tree the hub takes, in the app's words, every control named by its visible words.
fn check_tree(what: &str, tree: &Value) {
    let panel: hideout_contract::panel::Panel = serde_json::from_value(
        json!({"id": "workbench", "slot": "page", "title": "Workbench", "icon": "chat", "tree": tree}),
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
                assert!(
                    n["props"]["label"].as_str().is_some_and(|l| !l.is_empty()),
                    "{what}: {n}"
                );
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
    controls(what, tree);
}

fn buttons(card: &Card) -> Vec<String> {
    fn walk(n: &Value, out: &mut Vec<String>) {
        if n["type"] == "button" {
            out.push(n["props"]["label"].as_str().unwrap().to_string());
        }
        for c in n["children"].as_array().into_iter().flatten() {
            walk(c, out);
        }
    }
    let mut v = Vec::new();
    walk(&card.tree(), &mut v);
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

fn text(card: &Card) -> String {
    said_line(&card.tree())
}

// ---------------------------------------------------------------------------------------------
// The card says what, from where, how big and where, and asks first.

#[test]
fn the_card_says_what_from_where_how_big_and_where() {
    let (data, dest) = world("says");
    let content = payload(5000, 1);
    let mut req = request(&content);
    req.bytes = Some(27_400_000_000);
    let card = card_for(&[req.clone()], &dest, Some(213 * GIB + 700_000_000));
    check_tree("ask", &card.tree());
    let t = text(&card);
    assert!(t.contains("Download Demo video model?"), "{t}");
    assert!(t.contains("File: demo_model.safetensors"), "{t}");
    assert!(t.contains("From: files.example"), "{t}");
    assert!(t.contains("Size: 25.6 GB"), "{t}");
    let folder = data.join("downloads").join("diffusion_models");
    assert!(
        t.contains(&format!("Saved to: {}", folder.display())),
        "{t}"
    );
    assert!(t.contains("Free space after: 188.1 GB on "), "{t}");
    assert!(t.contains("Apache-2.0: open source."), "{t}");
    assert!(t.contains(words::NOTE), "{t}");
    assert_eq!(buttons(&card), ["Download", "Not now"]);
    assert_eq!(card.state(), &State::Asking);
}

#[test]
fn an_unknown_size_is_shown_as_unknown() {
    let (_data, dest) = world("unknown-size");
    let mut req = request(&payload(100, 2));
    req.bytes = None;
    assert_eq!(req.validate(), Ok(()));
    let card = card_for(&[req.clone()], &dest, Some(50 * GIB));
    let t = text(&card);
    assert!(t.contains("Size: not known"), "{t}");
    // Not "after", and never a promise that it fits.
    assert!(t.contains("Free space now: 50 GB on "), "{t}");
    assert!(!t.contains("Free space after"), "{t}");
    assert!(
        !t.contains("Size: 0")
            && !t.contains(" 0 KB")
            && !t.contains(" 0 MB")
            && !t.contains(" 0 GB"),
        "{t}"
    );
    assert_eq!(card.state(), &State::Asking);
    // With almost no room an unknown size is still no verdict from a made-up number.
    let tiny = card_for(&[req.clone()], &dest, Some(5));
    assert_eq!(tiny.state(), &State::Asking);
    assert!(!text(&tiny).contains("Free space after"));
    // A zero is not an unknown: it is refused.
    let mut zero = req.clone();
    zero.bytes = Some(0);
    assert_eq!(zero.validate(), Err(Invalid("size")));
    // An unreadable free reading says so, and still never says "after".
    let none = card_for(&[request(&payload(10, 3))], &dest, None);
    let t = text(&none);
    assert!(t.contains("Free space now: not known"), "{t}");
    assert!(!t.contains("Free space after"), "{t}");
}

#[test]
fn one_unknown_size_among_several_makes_the_whole_total_unknown() {
    let (_data, dest) = world("unknown-among");
    let a = request(&payload(100, 4));
    let mut b = request(&payload(200, 5));
    b.id = "other-file".into();
    b.file = "other.safetensors".into();
    b.bytes = None;
    // 1 byte free: only a known total could refuse.
    let card = card_for(&[a, b], &dest, Some(1));
    assert_eq!(card.state(), &State::Asking);
    assert!(!text(&card).contains("Free space after"));
}

#[test]
fn too_little_room_is_a_refusal_not_a_download() {
    let (_data, dest) = world("no-room");
    let mut req = request(&payload(100, 6));
    req.bytes = Some(20 * GIB);
    // Needs 20 GiB and a 1 GiB margin; 15 GiB is free.
    let mut card = card_for(&[req.clone()], &dest, Some(15 * GIB));
    check_tree("no room", &card.tree());
    assert_eq!(
        card.state(),
        &State::NoRoom {
            need: 21 * GIB,
            free: 15 * GIB
        }
    );
    let t = text(&card);
    assert!(
        t.contains("There isn't enough room for Demo video model: it needs 21 GB free (its size plus room to spare) and ")
            && t.contains(" has 15 GB free. Free up 6 GB on ")
            && t.contains(", then press Check again."),
        "{t}"
    );
    assert_eq!(buttons(&card), ["Check again", "Not now"]);
    // Pressing the missing Download changes nothing.
    assert_eq!(card.press(Button::Download, NOW), Action::Nothing);
    // Check again reads the room once, on the press.
    assert_eq!(card.press(Button::CheckAgain, NOW), Action::Recheck);
    card.recheck(Some(40 * GIB));
    assert_eq!(card.state(), &State::Asking);
    assert_eq!(buttons(&card), ["Download", "Not now"]);
    card.recheck(Some(1));
    assert_eq!(
        card.state(),
        &State::Asking,
        "a recheck only applies to a refusal"
    );
}

#[test]
fn the_margin_is_a_gib_or_two_percent() {
    use hideout_workbench::download::core::{margin, need};
    assert_eq!(margin(10 * GIB), GIB);
    assert_eq!(margin(100 * GIB), 2 * GIB);
    assert_eq!(need(Some(10 * GIB), 4 * GIB), Some(6 * GIB + GIB));
    assert_eq!(need(None, 0), None);
}

#[test]
fn sizes_are_rounded_the_safe_way() {
    assert_eq!(words::bytes_words(GIB, true), "1 GB");
    assert_eq!(words::bytes_words(GIB + 1, true), "1.1 GB");
    assert_eq!(words::bytes_words(GIB + 1, false), "1 GB");
    assert_eq!(words::bytes_words(5 * (1 << 20) + 1, true), "6 MB");
    assert_eq!(words::bytes_words(5 * (1 << 20) + 1, false), "5 MB");
    assert_eq!(words::bytes_words(1500, true), "2 KB");
    // Nothing is ever drawn as 0.
    assert_eq!(words::bytes_words(0, true), "less than 1 KB");
    assert_eq!(words::bytes_words(1, false), "less than 1 KB");
}

// ---------------------------------------------------------------------------------------------
// No yes, no byte.

#[test]
fn no_press_no_bytes() {
    let (_data, dest) = world("no-press");
    let content = payload(1000, 7);
    let req = request(&content);
    let lab = Lab::new(server(content, "\"a\"", None), &dest);
    // Everything but the press: building, drawing, wrong buttons, a gaming resume.
    let mut card = roomy_card(&req, &dest);
    let _ = card.tree();
    for b in [
        Button::Pause,
        Button::Cancel,
        Button::CarryOn,
        Button::DownloadAgain,
        Button::CheckAgain,
        Button::Close,
    ] {
        assert_eq!(card.press(b, NOW), Action::Nothing);
    }
    assert_eq!(card.resume_after_gaming(), Action::Nothing);
    assert_eq!(card.press(Button::NotNow, NOW), Action::Dismiss);
    assert!(lab.net.calls().is_empty(), "nothing was asked for");
    assert!(folder_files(&dest, &req).is_empty(), "nothing was written");
}

#[test]
fn a_yes_is_for_one_file() {
    let (_data, dest) = world("one-file");
    let content = payload(1000, 8);
    let req = request(&content);
    let lab = Lab::new(server(content.clone(), "\"a\"", None), &dest);
    // The yes of another file (same id, another checksum) and of another id.
    let mut other_sha = req.clone();
    other_sha.sha256 = sha(b"something else");
    let mut other_id = req.clone();
    other_id.id = "another".into();
    for other in [other_sha, other_id] {
        let mut c = roomy_card(&other, &dest);
        let Action::Start(v) = c.press(Button::Download, NOW) else {
            panic!()
        };
        let (_, approval) = v.into_iter().next().unwrap();
        assert!(!approval.covers(&req));
        let out = lab.with(|d| d.run(&req, approval, &Control::new(), &mut |_| {}));
        assert_eq!(out, Outcome::NoApproval);
    }
    assert!(
        lab.net.calls().is_empty(),
        "no byte was asked for with another file's yes"
    );
    assert!(folder_files(&dest, &req).is_empty());
    // The right yes works.
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Done);
    assert_eq!(
        std::fs::read(dest.file_for(&req).unwrap()).unwrap(),
        content
    );
}

#[test]
fn a_press_that_does_not_fit_adds_no_yes() {
    let (_data, dest) = world("stale-press");
    let req = request(&payload(1000, 9));
    let mut c = roomy_card(&req, &dest);
    let first = c.press(Button::Download, NOW);
    assert!(matches!(first, Action::Start(ref v) if v.len() == 1));
    // The card is running now: a second Download press (a double click) starts nothing.
    assert_eq!(c.press(Button::Download, NOW), Action::Nothing);
    assert_eq!(c.press(Button::CarryOn, NOW), Action::Nothing);
    assert_eq!(c.press(Button::DownloadAgain, NOW), Action::Nothing);
}

#[test]
fn only_the_cards_own_controls_are_its_buttons() {
    let (_data, dest) = world("ids");
    let c = roomy_card(&request(&payload(10, 1)), &dest);
    assert_eq!(c.button_for("wb-dl-demo-download"), Some(Button::Download));
    assert_eq!(c.button_for("wb-dl-demo-not-now"), Some(Button::NotNow));
    assert_eq!(c.button_for("wb-dl-other-download"), None);
    assert_eq!(c.button_for("wb-dl-demo-status"), None);
    let tree = c.tree().to_string();
    assert!(tree.contains("wb-dl-demo-download") && tree.contains("wb-dl-demo-file-0"));
}

// ---------------------------------------------------------------------------------------------
// A download, start to end.

#[test]
fn a_download_is_checked_then_moved_to_its_name_and_recorded() {
    let (_data, dest) = world("happy");
    let content = payload(300_000, 10);
    let req = request(&content);
    let lab = Lab::new(server(content.clone(), "\"v1\"", None), &dest);
    let mut c = roomy_card(&req, &dest);
    let shown = lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Done);
    assert_eq!(
        text(&c),
        "Demo video model | Demo video model is downloaded and checked. | Close"
    );
    assert_eq!(buttons(&c), ["Close"]);
    // The line moved, in words, with a size known, ending in checking.
    assert!(
        shown
            .iter()
            .any(|l| l.contains("Downloading Demo video model: ") && l.contains(" of 293 KB (")),
        "{shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|l| l.contains("Checking Demo video model\u{2026}")),
        "{shown:?}"
    );
    // Only the final file is left, whole, under the app's own downloads folder.
    assert_eq!(folder_files(&dest, &req), ["demo_model.safetensors"]);
    assert_eq!(
        std::fs::read(dest.file_for(&req).unwrap()).unwrap(),
        content
    );
    // One request, with no range, to the pinned address.
    let calls = lab.net.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, req.url);
    assert_eq!(calls[0].1, Ask::default());
    // The record: Thicket's fields plus source and at, four-space indent.
    let raw = std::fs::read_to_string(dest.records()).unwrap();
    assert!(raw.starts_with("[\n    {\n        \"repo\""), "{raw}");
    let rec: Value = serde_json::from_str(&raw).unwrap();
    let r = &rec[0];
    assert_eq!(r["repo"], "owner/demo");
    assert_eq!(r["revision"], req.revision.as_str());
    assert_eq!(r["file"], "demo_model.safetensors");
    assert_eq!(r["bytes"], 300_000);
    assert_eq!(r["sha256"], req.sha256.as_str());
    assert_eq!(
        r["destination"],
        dest.file_for(&req).unwrap().display().to_string()
    );
    assert_eq!(r["source"], "workbench");
    assert_eq!(r["at"], "2027-01-15T08:00:00Z");
    assert_eq!(r.as_object().unwrap().len(), 8);
    // Its own log lines name the id and the host, never an address.
    let log = lab.lines().join("\n");
    assert!(
        log.contains("workbench: download demo-model started at 0 bytes (files.example)"),
        "{log}"
    );
    assert!(log.contains("finished, checked"), "{log}");
    assert!(!log.contains("https") && !log.contains("/owner/"), "{log}");
    // Asking again finds it there: nothing is requested.
    assert_eq!(lab.with(|d| d.held(&req)), Held::Final);
    let mut again = roomy_card(&req, &dest);
    let Action::Start(v) = again.press(Button::Download, NOW) else {
        panic!()
    };
    let (r, a) = v.into_iter().next().unwrap();
    let out = lab.with(|d| d.run(&r, a, &Control::new(), &mut |_| {}));
    assert_eq!(out, Outcome::AlreadyThere);
    assert_eq!(lab.net.calls().len(), 1);
}

#[test]
fn a_wrong_file_is_deleted_and_never_used() {
    let (_data, dest) = world("mismatch");
    let wanted = payload(150_000, 11);
    let served = payload(150_000, 12); // the same length, other bytes
    let req = request(&wanted);
    let lab = Lab::new(server(served, "\"v1\"", None), &dest);
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::Mismatch { second: false }));
    assert!(text(&c).contains(words::MISMATCH));
    assert_eq!(buttons(&c), ["Download again", "Close"]);
    // Nothing is kept: no final file, no partial file, no sidecar, no record.
    assert!(
        folder_files(&dest, &req).is_empty(),
        "{:?}",
        folder_files(&dest, &req)
    );
    assert!(!dest.records().exists());
    let log = lab.lines().join("\n");
    assert!(log.contains("download demo-model mismatch (want "), "{log}");
    // A new press is a new yes; a second mismatch offers nothing more.
    lab.press(&mut c, Button::DownloadAgain, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::Mismatch { second: true }));
    assert!(text(&c).contains(words::MISMATCH_AGAIN), "{}", text(&c));
    assert_eq!(buttons(&c), ["Close"]);
    assert_eq!(c.press(Button::DownloadAgain, NOW), Action::Nothing);
    assert_eq!(lab.net.calls().len(), 2);
    assert!(folder_files(&dest, &req).is_empty());
}

#[test]
fn a_file_of_the_wrong_length_is_refused() {
    let (_data, dest) = world("wrong-length");
    let wanted = payload(100_000, 13);
    let req = request(&wanted);
    // Longer than the pin says: stopped as soon as it passes the size, nothing kept.
    let mut longer = wanted.clone();
    longer.extend_from_slice(&[7u8; 5000]);
    let lab = Lab::new(server(longer, "\"v1\"", None), &dest);
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert!(
        matches!(c.state(), State::Failed(Fail::Mismatch { .. })),
        "{:?}",
        c.state()
    );
    assert!(folder_files(&dest, &req).is_empty());
    // A server that announces another length is refused before a byte is written.
    let lab = Lab::new(
        Net::new(|_, _| {
            Ok((
                Head {
                    content_length: Some(7),
                    ..head(200)
                },
                Body::of(vec![1; 7]),
            ))
        }),
        &dest,
    );
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert!(matches!(c.state(), State::Failed(Fail::Mismatch { .. })));
    assert!(folder_files(&dest, &req).is_empty());
    // A body that ends early is kept to carry on, never moved to the name.
    let lab = Lab::new(
        Net::new(move |_, _| Ok((head(200), Body::of(vec![1; 10])))),
        &dest,
    );
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::BadAnswer));
    assert!(!dest.file_for(&req).unwrap().exists());
}

// ---------------------------------------------------------------------------------------------
// Resume.

#[test]
fn an_interrupted_download_carries_on_from_its_partial_file() {
    let (_data, dest) = world("resume");
    let content = payload(400_000, 14);
    let req = request(&content);
    // The connection stalls after 100 000 bytes.
    let lab = Lab::new(server(content.clone(), "\"v1\"", Some(100_000)), &dest);
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::Offline));
    let t = text(&c);
    assert!(
        t.contains("The download stopped: files.example can't be reached. What's downloaded is kept. Press Carry on when you're online."),
        "{t}"
    );
    assert_eq!(buttons(&c), ["Carry on", "Cancel"]);
    assert!(t.contains(words::cancel_note(false)));
    // The partial file and its sidecar are named so a restart finds them.
    assert_eq!(part_len(&dest, &req), Some(100_000));
    assert_eq!(
        folder_files(&dest, &req),
        [
            "demo_model.safetensors.part",
            "demo_model.safetensors.part.json"
        ]
    );
    let side: Sidecar =
        serde_json::from_slice(&std::fs::read(dest.sidecar_for(&req).unwrap()).unwrap()).unwrap();
    assert_eq!(
        (side.id.as_str(), side.sha256.as_str(), side.etag.as_deref()),
        ("demo-model", req.sha256.as_str(), Some("\"v1\""))
    );
    assert_eq!(side.url, req.url);
    assert_eq!(side.approved_at, NOW);
    assert!(!dest.file_for(&req).unwrap().exists());

    // The app restarts: a new card finds the partial file and shows Paused, asking nothing.
    assert_eq!(lab.with(|d| d.held(&req)), Held::Partial(100_000));
    let mut again = restarted_card(&req, &dest, 100_000);
    assert_eq!(
        again.state(),
        &State::Paused {
            why: Why::User,
            done: 100_000
        }
    );
    assert!(
        text(&again).contains("Paused at 97 KB of 391 KB."),
        "{}",
        text(&again)
    );
    assert_eq!(buttons(&again), ["Carry on", "Cancel"]);
    check_tree("paused", &again.tree());
    assert_eq!(lab.net.calls().len(), 1, "it never carries on by itself");
    assert_eq!(again.resume_after_gaming(), Action::Nothing);

    // Carry on: a Range from where it stopped, with If-Range, and only the rest travels.
    lab.press(&mut again, Button::CarryOn, &Control::new());
    assert_eq!(again.state(), &State::Done);
    let calls = lab.net.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[1].1,
        Ask {
            range_from: Some(100_000),
            if_range: Some("\"v1\"".into())
        }
    );
    assert_eq!(
        std::fs::read(dest.file_for(&req).unwrap()).unwrap(),
        content
    );
    assert_eq!(folder_files(&dest, &req), ["demo_model.safetensors"]);
}

#[test]
fn a_partial_file_nobody_vouches_for_is_not_used() {
    let content = payload(120_000, 15);
    let req = request(&content);
    // No sidecar; another file's sidecar; a sidecar for another checksum, size or revision; junk.
    let cases: Vec<(&str, Option<Vec<u8>>)> = vec![
        ("none", None),
        (
            "other-id",
            Some(side_json(&req, |s| s.id = "someone-else".into())),
        ),
        ("other-sha", Some(side_json(&req, |s| s.sha256 = sha(b"x")))),
        ("other-size", Some(side_json(&req, |s| s.bytes = Some(1)))),
        (
            "other-rev",
            Some(side_json(&req, |s| s.revision = "0".repeat(40))),
        ),
        ("junk", Some(b"{not json".to_vec())),
    ];
    for (name, side) in cases {
        let (_data, dest) = world(&format!("not-vouched-{name}"));
        let lab = Lab::new(server(content.clone(), "\"v1\"", None), &dest);
        put_partial(&dest, &req, &content[..50_000], side);
        assert_eq!(lab.with(|d| d.held(&req)), Held::Nothing, "{name}");
        let mut c = roomy_card(&req, &dest);
        lab.press(&mut c, Button::Download, &Control::new());
        assert_eq!(c.state(), &State::Done, "{name}");
        // From the beginning, no range.
        assert_eq!(lab.net.calls()[0].1, Ask::default(), "{name}");
        assert_eq!(
            std::fs::read(dest.file_for(&req).unwrap()).unwrap(),
            content
        );
    }
}

#[test]
fn a_damaged_partial_file_is_caught_by_the_check_and_deleted() {
    let (_data, dest) = world("damaged-part");
    let content = payload(120_000, 16);
    let req = request(&content);
    let lab = Lab::new(server(content.clone(), "\"v1\"", None), &dest);
    // The sidecar is right but the bytes on disk are not (one flipped while it sat there).
    let mut bad = content[..50_000].to_vec();
    bad[7] ^= 0xff;
    put_partial(&dest, &req, &bad, Some(side_json(&req, |_| {})));
    let mut c = restarted_card(&req, &dest, 50_000);
    lab.press(&mut c, Button::CarryOn, &Control::new());
    assert!(
        matches!(c.state(), State::Failed(Fail::Mismatch { second: false })),
        "{:?}",
        c.state()
    );
    assert!(folder_files(&dest, &req).is_empty());
}

#[test]
fn the_server_changing_the_file_starts_over_and_says_so() {
    let (_data, dest) = world("if-range");
    let content = payload(200_000, 17);
    let req = request(&content);
    // The first run is cut; the server's tag changes before the second.
    let lab = Lab::new(server(content.clone(), "\"v1\"", Some(60_000)), &dest);
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(part_len(&dest, &req), Some(60_000));
    let lab2 = Lab::new(server(content.clone(), "\"v2\"", None), &dest);
    let mut again = restarted_card(&req, &dest, 60_000);
    let shown = lab2.press(&mut again, Button::CarryOn, &Control::new());
    assert_eq!(again.state(), &State::Done);
    // It asked with the old tag, got the whole file (200) and took it from the start, said once.
    assert_eq!(lab2.net.calls()[0].1.if_range.as_deref(), Some("\"v1\""));
    assert!(
        shown.iter().any(|l| l.contains(
            "files.example couldn't carry on from where it stopped, so the download started again from the beginning."
        )),
        "{shown:?}"
    );
    assert_eq!(
        std::fs::read(dest.file_for(&req).unwrap()).unwrap(),
        content
    );
}

#[test]
fn a_range_the_server_will_not_carry_on_restarts_or_finishes() {
    let content = payload(100_000, 18);
    let req = request(&content);
    // 416 on a complete partial file: straight to the check, nothing travels.
    let (_d, dest) = world("416-complete");
    put_partial(&dest, &req, &content, Some(side_json(&req, |_| {})));
    let lab = Lab::new(server(content.clone(), "\"v1\"", None), &dest);
    let mut c = restarted_card(&req, &dest, 100_000);
    lab.press(&mut c, Button::CarryOn, &Control::new());
    assert_eq!(c.state(), &State::Done);
    assert_eq!(
        std::fs::read(dest.file_for(&req).unwrap()).unwrap(),
        content
    );
    // 416 on a partial file that is not complete: the partial file goes and it starts over.
    let (_d, dest) = world("416-restart");
    put_partial(
        &dest,
        &req,
        &content[..40_000],
        Some(side_json(&req, |_| {})),
    );
    let served = content.clone();
    let lab = Lab::new(
        Net::new(move |_, ask| {
            if ask.range_from.is_some() {
                Ok((
                    Head {
                        content_range: Some("bytes */10".into()),
                        ..head(416)
                    },
                    Body::of(vec![]),
                ))
            } else {
                Ok((
                    Head {
                        content_length: Some(served.len() as u64),
                        ..head(200)
                    },
                    Body::of(served.clone()),
                ))
            }
        }),
        &dest,
    );
    let mut c = restarted_card(&req, &dest, 40_000);
    lab.press(&mut c, Button::CarryOn, &Control::new());
    assert_eq!(c.state(), &State::Done);
    assert_eq!(lab.net.calls().len(), 2);
    assert_eq!(
        std::fs::read(dest.file_for(&req).unwrap()).unwrap(),
        content
    );
}

// ---------------------------------------------------------------------------------------------
// Pause, Cancel, gaming.

#[test]
fn pause_keeps_the_partial_file_and_cancel_deletes_it() {
    let (_data, dest) = world("pause-cancel");
    let content = payload(400_000, 19);
    let req = request(&content);
    let control = Arc::new(Control::new());
    let hit = Arc::new(AtomicUsize::new(0));
    let (c2, h2) = (control.clone(), hit.clone());
    // The user presses Pause as the third piece is asked for.
    let hook: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if h2.fetch_add(1, Ordering::SeqCst) == 2 {
            c2.stop(Why::User);
        }
    });
    let lab = Lab::new(server_with_hook(content, hook), &dest);
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &control);
    let State::Paused {
        why: Why::User,
        done,
    } = c.state().clone()
    else {
        panic!("{:?}", c.state())
    };
    assert_eq!(done, 3 * 65_536);
    assert_eq!(part_len(&dest, &req), Some(done));
    assert!(
        text(&c).contains("Paused at 192 KB of 391 KB."),
        "{}",
        text(&c)
    );
    assert_eq!(buttons(&c), ["Carry on", "Cancel"]);
    check_tree("paused", &c.tree());
    // Cancel while paused deletes what was downloaded.
    let action = c.press(Button::Cancel, NOW);
    assert!(matches!(action, Action::Discard(ref v) if v.len() == 1));
    lab.act(&mut c, action, &Control::new());
    assert_eq!(c.state(), &State::Cancelled);
    assert!(text(&c).contains("Cancelled. What was downloaded is deleted."));
    assert_eq!(buttons(&c), ["Close"]);
    assert!(folder_files(&dest, &req).is_empty());
}

#[test]
fn cancel_while_running_deletes_it() {
    let (_data, dest) = world("cancel-running");
    let content = payload(300_000, 20);
    let req = request(&content);
    let control = Arc::new(Control::new());
    let c2 = control.clone();
    let hook: Arc<dyn Fn() + Send + Sync> = Arc::new(move || c2.stop(Why::Cancel));
    let lab = Lab::new(server_with_hook(content, hook), &dest);
    let mut c = roomy_card(&req, &dest);
    assert_eq!(buttons(&c), ["Download", "Not now"]);
    lab.press(&mut c, Button::Download, &control);
    assert_eq!(c.state(), &State::Cancelled);
    assert!(folder_files(&dest, &req).is_empty());
}

#[test]
fn gaming_pauses_and_the_yes_still_holds_when_it_ends() {
    let (_data, dest) = world("gaming");
    let content = payload(300_000, 21);
    let req = request(&content);
    let control = Arc::new(Control::new());
    let hit = Arc::new(AtomicUsize::new(0));
    let (c2, h2) = (control.clone(), hit.clone());
    let hook: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if h2.fetch_add(1, Ordering::SeqCst) == 1 {
            c2.stop(Why::Gaming);
        }
    });
    let lab = Lab::new(server_with_hook(content.clone(), hook), &dest);
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &control);
    assert!(
        matches!(
            c.state(),
            State::Paused {
                why: Why::Gaming,
                ..
            }
        ),
        "{:?}",
        c.state()
    );
    let t = text(&c);
    assert!(
        t.contains("Paused while you're gaming. It carries on when you stop."),
        "{t}"
    );
    // Pausing for gaming is no refusal: only Cancel is offered, and no press is needed to carry on.
    assert_eq!(buttons(&c), ["Cancel"]);
    assert_eq!(c.press(Button::CarryOn, NOW), Action::Nothing);
    assert!(part_len(&dest, &req).is_some());
    // Gaming ends: the card carries on by itself, with the yes it already holds.
    let action = c.resume_after_gaming();
    assert!(matches!(action, Action::Start(ref v) if v.len() == 1));
    lab.act(&mut c, action, &Control::new());
    assert_eq!(c.state(), &State::Done);
    assert_eq!(
        std::fs::read(dest.file_for(&req).unwrap()).unwrap(),
        content
    );
    assert_eq!(c.resume_after_gaming(), Action::Nothing);
}

// ---------------------------------------------------------------------------------------------
// The network says no.

#[test]
fn http_refusals_say_what_to_do_next() {
    let req = request(&payload(1000, 22));
    for (status, expect, expected_buttons) in [
        (
            401,
            "files.example gives this file only to signed-in accounts, so it can't be downloaded from here. Nothing was downloaded. Press Close and leave it for now.",
            vec!["Close"],
        ),
        (403, "gives this file only to signed-in accounts", vec!["Close"]),
        (
            404,
            "files.example doesn't have this file any more. Nothing was downloaded. Press Close and leave it for now.",
            vec!["Close"],
        ),
        (410, "doesn't have this file any more", vec!["Close"]),
        (
            503,
            "files.example didn't send the file properly. What's downloaded is kept. Press Carry on to try again.",
            vec!["Carry on", "Cancel"],
        ),
    ] {
        let (_data, dest) = world(&format!("http-{status}"));
        let lab = Lab::new(status_only(status), &dest);
        let mut c = roomy_card(&req, &dest);
        lab.press(&mut c, Button::Download, &Control::new());
        let t = text(&c);
        assert!(t.contains(expect), "{status}: {t}");
        assert_eq!(buttons(&c), expected_buttons, "{status}");
        assert!(folder_files(&dest, &req).is_empty(), "{status}: nothing kept");
        assert_eq!(
            lab.net.calls().len(),
            1,
            "{status}: never retried by itself"
        );
        let log = lab.lines().join("\n");
        assert!(
            log.contains(&format!("refused by files.example ({status})")),
            "{log}"
        );
    }
    // No connection at all.
    let (_data, dest) = world("http-down");
    let lab = Lab::new(Net::new(|_, _| Err(NetError::Unreachable)), &dest);
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::Offline));
}

#[test]
fn a_sign_in_refusal_deletes_a_stale_partial_file() {
    let (_data, dest) = world("signin-stale");
    let content = payload(1000, 23);
    let req = request(&content);
    put_partial(&dest, &req, &content[..500], Some(side_json(&req, |_| {})));
    let lab = Lab::new(status_only(403), &dest);
    let mut c = restarted_card(&req, &dest, 500);
    lab.press(&mut c, Button::CarryOn, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::SignIn));
    assert!(folder_files(&dest, &req).is_empty());
}

const SIGNED: &str = "https://cdn.files.example/blob?X-Sig=SECRETSIGNATURE&e=1";

#[test]
fn an_allowed_redirect_works_and_leaves_no_signed_address_behind() {
    let content = payload(150_000, 24);
    let req = request(&content);
    let (_data, dest) = world("redirect-ok");
    let served = content.clone();
    let net = Net::new(move |url, _| {
        let to = |l: &str| {
            Ok((
                Head {
                    location: Some(l.into()),
                    ..head(302)
                },
                Body::of(vec![]),
            ))
        };
        if url.contains("/owner/") {
            to(SIGNED)
        } else if url == SIGNED {
            to("/blob2?X-Sig=SECRETSIGNATURE2")
        } else {
            Ok((
                Head {
                    content_length: Some(served.len() as u64),
                    etag: Some("\"v1\"".into()),
                    ..head(200)
                },
                Body::of(served.clone()),
            ))
        }
    });
    let lab = Lab::new(net, &dest);
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Done);
    let urls: Vec<String> = lab.net.calls().into_iter().map(|c| c.0).collect();
    assert_eq!(urls.len(), 3);
    assert!(urls[2].starts_with("https://cdn.files.example/blob2"));
    // No signed address in the log or the record.
    let everything = format!(
        "{}\n{}",
        lab.lines().join("\n"),
        std::fs::read_to_string(dest.records()).unwrap()
    );
    assert!(
        !everything.contains("SECRET")
            && !everything.contains("X-Sig")
            && !everything.contains("cdn."),
        "{everything}"
    );

    // The sidecar of an interrupted one holds the original address only.
    let (_data, dest) = world("redirect-sidecar");
    let served = content.clone();
    let net = Net::new(move |url, _| {
        if url.contains("/owner/") {
            Ok((
                Head {
                    location: Some(SIGNED.into()),
                    ..head(302)
                },
                Body::of(vec![]),
            ))
        } else {
            let mut b = Body::of(served.clone());
            b.stall_after = Some(70_000);
            Ok((
                Head {
                    content_length: Some(served.len() as u64),
                    etag: Some("\"v1\"".into()),
                    ..head(200)
                },
                b,
            ))
        }
    });
    let lab = Lab::new(net, &dest);
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::Offline));
    let side = std::fs::read_to_string(dest.sidecar_for(&req).unwrap()).unwrap();
    assert!(
        side.contains(&req.url) && !side.contains("SECRET") && !side.contains("cdn."),
        "{side}"
    );
}

#[test]
fn a_redirect_off_the_list_is_refused_and_nothing_is_kept() {
    let content = payload(50_000, 37);
    let req = request(&content);
    for (name, to) in [
        ("other-host", "https://evil.example/x"),
        ("lookalike", "https://files.example.evil.example/x"),
        ("suffix-trick", "https://evilfiles.example/x"),
        ("plain-http", "http://files.example/x"),
        ("userinfo", "https://files.example@evil.example/x"),
        ("port", "https://files.example:8443/x"),
        ("protocol-relative", "//evil.example/x"),
        ("file", "file:///C:/x"),
    ] {
        let (_data, dest) = world(&format!("redirect-bad-{name}"));
        let served = content.clone();
        let target = to.to_string();
        let net = Net::new(move |url, _| {
            if url.contains("/owner/") {
                Ok((
                    Head {
                        location: Some(target.clone()),
                        ..head(307)
                    },
                    Body::of(vec![]),
                ))
            } else {
                Ok((
                    Head {
                        content_length: Some(served.len() as u64),
                        ..head(200)
                    },
                    Body::of(served.clone()),
                ))
            }
        });
        let lab = Lab::new(net, &dest);
        let mut c = roomy_card(&req, &dest);
        lab.press(&mut c, Button::Download, &Control::new());
        let expect = match https_host(to) {
            Some(h) => format!("files.example tried to send the download to {h}, so it was stopped. Nothing was kept. Press Close, and try again later."),
            None => "files.example sent the download somewhere unexpected, so it was stopped. Nothing was kept. Press Close, and try again later.".to_string(),
        };
        assert!(
            matches!(c.state(), State::Failed(Fail::Host { .. })),
            "{name}: {:?}",
            c.state()
        );
        assert!(text(&c).contains(&expect), "{name}: {}", text(&c));
        assert_eq!(buttons(&c), ["Close"]);
        assert_eq!(
            lab.net.calls().len(),
            1,
            "{name}: the bad address was never asked"
        );
        assert!(folder_files(&dest, &req).is_empty(), "{name}");
    }
    // Too many redirects.
    let (_data, dest) = world("redirect-loop");
    let lab = Lab::new(
        Net::new(|_, _| {
            Ok((
                Head {
                    location: Some("https://files.example/again".into()),
                    ..head(302)
                },
                Body::of(vec![]),
            ))
        }),
        &dest,
    );
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert!(matches!(
        c.state(),
        State::Failed(Fail::Host { many: true, .. })
    ));
    assert!(
        text(&c).contains("files.example kept sending the download elsewhere, so it was stopped.")
    );
    assert_eq!(
        lab.net.calls().len(),
        6,
        "the first address and five redirects, no more"
    );
}

#[test]
fn a_stalled_download_keeps_what_arrived() {
    let (_data, dest) = world("stall");
    let content = payload(200_000, 25);
    let req = request(&content);
    let served = content.clone();
    let net = Net::new(move |_, _| {
        let mut b = Body::of(served.clone());
        b.stall_after = Some(0);
        Ok((
            Head {
                content_length: Some(served.len() as u64),
                etag: Some("\"v1\"".into()),
                ..head(200)
            },
            b,
        ))
    });
    let lab = Lab::new(net, &dest);
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::Offline));
    assert!(!dest.file_for(&req).unwrap().exists());
}

// ---------------------------------------------------------------------------------------------
// The disk.

#[test]
fn a_full_disk_stops_cleanly_and_keeps_the_partial_file() {
    let (_data, dest) = world("disk-full");
    let content = payload(300_000, 26);
    let req = request(&content);
    let mut lab = Lab::new(server(content.clone(), "\"v1\"", None), &dest);
    lab.disk.full_after = Some(100_000);
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::Full));
    let t = text(&c);
    assert!(
        t.contains("is full. What's downloaded is kept. Free up some room, then press Carry on."),
        "{t}"
    );
    assert_eq!(buttons(&c), ["Carry on", "Cancel"]);
    assert_eq!(part_len(&dest, &req), Some(100_000));
    assert!(!dest.file_for(&req).unwrap().exists());
    // Room again: it carries on from there.
    lab.disk.full_after = None;
    lab.press(&mut c, Button::CarryOn, &Control::new());
    assert_eq!(c.state(), &State::Done);
    assert_eq!(
        std::fs::read(dest.file_for(&req).unwrap()).unwrap(),
        content
    );
}

#[test]
fn the_room_is_asked_before_the_first_byte() {
    let (_data, dest) = world("room-before");
    let content = payload(1000, 27);
    let req = request(&content);
    let mut lab = Lab::new(server(content, "\"v1\"", None), &dest);
    lab.disk.free = Some(10); // far less than the size and the margin
    let mut c = roomy_card(&req, &dest); // the card was drawn when there was room
    lab.press(&mut c, Button::Download, &Control::new());
    assert!(matches!(c.state(), State::NoRoom { .. }), "{:?}", c.state());
    assert!(lab.net.calls().is_empty(), "no byte was asked for");
    assert_eq!(buttons(&c), ["Check again", "Not now"]);
    // An unreadable reading is no verdict: it goes ahead (and a full disk would stop it cleanly).
    lab.disk.free = None;
    c.recheck(None);
    assert_eq!(c.state(), &State::Asking);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Done);
}

// ---------------------------------------------------------------------------------------------
// Where files may land.

#[test]
fn names_and_folders_cannot_escape() {
    let content = payload(10, 28);
    let good = request(&content);
    assert_eq!(good.validate(), Ok(()));
    for file in [
        "..\\x.safetensors",
        "../x.safetensors",
        "a/b.safetensors",
        "a\\b.safetensors",
        "..",
        ".",
        ".hidden",
        "x..y",
        "C:evil.safetensors",
        "x.safetensors:stream",
        "NUL:",
        "x y.safetensors",
        "x\u{0}.safetensors",
        "x\n.safetensors",
        "\\\\?\\C:\\x",
        "",
        "caf\u{e9}.safetensors",
        "x*.safetensors",
        "x?.safetensors",
    ] {
        let mut r = good.clone();
        r.file = file.into();
        assert!(r.validate().is_err(), "file {file:?} was accepted");
    }
    for folder in [
        "",
        "..",
        "../x",
        "a/../b",
        "/abs",
        "a//b",
        "C:/x",
        "C:",
        "a\\b",
        "\\\\?\\C:\\x",
        "\\\\server\\share",
        "a/b/c/d",
        ".hidden",
        "a/.",
        "x:y",
        "~1",
    ] {
        let mut r = good.clone();
        r.folder = folder.into();
        assert!(r.validate().is_err(), "folder {folder:?} was accepted");
    }
    // The destination paths are made only from validated names, so they cannot leave the root.
    let (data, dest) = world("escape");
    let mut r = good.clone();
    r.folder = "..".into();
    assert!(dest.dir_for(&r).is_err());
    r = good.clone();
    r.file = "..\\..\\x".into();
    assert!(
        dest.file_for(&r).is_err() && dest.part_for(&r).is_err() && dest.sidecar_for(&r).is_err()
    );
    // The downloader refuses such a request itself, even if it is handed one with a yes for
    // the file it was meant to be.
    let lab = Lab::new(server(content, "\"v1\"", None), &dest);
    let mut evil = good.clone();
    evil.file = "..\\evil.safetensors".into();
    let mut c = card_for(std::slice::from_ref(&good), &dest, Some(10_000 * GIB));
    let Action::Start(v) = c.press(Button::Download, NOW) else {
        panic!()
    };
    let (_, approval) = v.into_iter().next().unwrap();
    assert_eq!(
        lab.with(|d| d.run(&evil, approval, &Control::new(), &mut |_| {})),
        Outcome::NoApproval
    );
    assert!(lab.net.calls().is_empty());
    assert!(!data.join("downloads").join("evil.safetensors").exists());
    assert!(!data.join("evil.safetensors").exists());
    // A card refuses such a request too.
    assert!(Card::new(
        "demo",
        "T",
        vec![Item {
            req: evil,
            on_pc: false,
            have: 0
        }],
        None,
        &dest
    )
    .is_err());
    // Every address must be https on the request's hosts, as written.
    for url in [
        "http://files.example/x",
        "https://evil.example/x",
        "https://files.example.evil.example/x",
        "https://files.example@evil.example/x",
        "https://files.example:8443/x",
        "ftp://files.example/x",
        "https://files.example\\@evil.example/x",
        "https://files.example/a b",
        "/relative",
    ] {
        let mut r = good.clone();
        r.url = url.into();
        assert!(r.validate().is_err(), "address {url:?} was accepted");
    }
    let mut r = good.clone();
    r.revision = "main".into();
    assert!(r.validate().is_err());
    r = good.clone();
    r.sha256 = "ABC".into();
    assert!(r.validate().is_err());
    r = good.clone();
    r.hosts = vec!["*".into()];
    assert!(r.validate().is_err());
}

#[test]
fn the_data_folder_must_be_plain() {
    let (data, _dest) = world("plain-data");
    assert!(Destination::under(&data).is_ok());
    for bad in [
        r"relative\folder",
        r"C:\Users\x\..\y",
        r"\\?\C:\Users\x",
        r"\\.\C:\Users\x",
        r"\\server\share\x",
        r"C:\PROGRA~1\x",
        "",
    ] {
        assert!(
            Destination::under(Path::new(bad)).is_err(),
            "{bad:?} was accepted"
        );
    }
    // The destination is inside the data folder, in one fixed place.
    let dest = Destination::under(&data).unwrap();
    assert_eq!(dest.root(), data.join("downloads"));
    assert_eq!(dest.records(), data.join("downloads").join("records.json"));
}

#[cfg(windows)]
#[test]
fn a_link_in_the_folder_is_refused() {
    let (data, dest) = world("link");
    let content = payload(1000, 29);
    let req = request(&content);
    let outside = data.parent().unwrap().join("link-target-outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::create_dir_all(dest.root()).unwrap();
    // A junction where the model folder should be.
    use std::os::windows::process::CommandExt;
    let made = std::process::Command::new("cmd")
        .creation_flags(0x08000000)
        .args(["/C", "mklink", "/J"])
        .arg(dest.root().join("diffusion_models"))
        .arg(&outside)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    assert!(made, "a junction could not be made here");
    let lab = Lab::new(server(content, "\"v1\"", None), &dest);
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::Unusable));
    assert!(text(&c).contains(
        "its folder inside the app's own folder can't be used. Nothing was downloaded. Press Close."
    ));
    assert_eq!(
        std::fs::read_dir(&outside).unwrap().count(),
        0,
        "nothing was written through the link"
    );
    assert!(lab.net.calls().is_empty());
}

#[test]
fn a_different_file_at_the_name_is_never_replaced() {
    let (_data, dest) = world("no-overwrite");
    let content = payload(50_000, 30);
    let req = request(&content);
    let lab = Lab::new(server(content.clone(), "\"v1\"", None), &dest);
    std::fs::create_dir_all(dest.dir_for(&req).unwrap()).unwrap();
    let theirs = b"the user's own file".to_vec();
    std::fs::write(dest.file_for(&req).unwrap(), &theirs).unwrap();
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::Exists));
    assert!(
        text(&c).contains("A different file named demo_model.safetensors is already in "),
        "{}",
        text(&c)
    );
    assert!(text(&c).contains("Move it somewhere else, then press Download again."));
    assert_eq!(buttons(&c), ["Download again", "Close"]);
    assert_eq!(std::fs::read(dest.file_for(&req).unwrap()).unwrap(), theirs);
    assert!(
        lab.net.calls().is_empty(),
        "nothing was downloaded to find out"
    );
    // The user moves it; the same card downloads.
    std::fs::remove_file(dest.file_for(&req).unwrap()).unwrap();
    lab.press(&mut c, Button::DownloadAgain, &Control::new());
    assert_eq!(c.state(), &State::Done);
    // A file that appears at the name while it downloads is not replaced either.
    let (_data, dest) = world("no-overwrite-race");
    let served = content.clone();
    let target = dest.file_for(&req).unwrap();
    let net = Net::new(move |_, _| {
        let mut b = Body::of(served.clone());
        let t = target.clone();
        b.on_read = Some(Arc::new(move || {
            if !t.exists() {
                std::fs::write(&t, b"appeared meanwhile").unwrap();
            }
        }));
        Ok((
            Head {
                content_length: Some(served.len() as u64),
                ..head(200)
            },
            b,
        ))
    });
    let lab = Lab::new(net, &dest);
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::Exists));
    assert_eq!(
        std::fs::read(dest.file_for(&req).unwrap()).unwrap(),
        b"appeared meanwhile"
    );
}

// ---------------------------------------------------------------------------------------------
// One card for several files.

#[test]
fn a_card_for_several_files_skips_those_already_here_and_takes_one_yes() {
    let (_data, dest) = world("several");
    let a = payload(60_000, 31);
    let b = payload(70_000, 32);
    let c = payload(80_000, 33);
    let (ra, mut rb, mut rc) = (request(&a), request(&b), request(&c));
    rb.id = "demo-b".into();
    rb.file = "b.safetensors".into();
    rb.folder = "text_encoders".into();
    rc.id = "demo-c".into();
    rc.file = "c.safetensors".into();
    for r in [&mut rb, &mut rc] {
        r.url = format!("https://files.example/owner/demo/resolve/rev/{}", r.file);
    }
    // `a` is on this PC already.
    std::fs::create_dir_all(dest.dir_for(&ra).unwrap()).unwrap();
    std::fs::write(dest.file_for(&ra).unwrap(), &a).unwrap();
    let lab = Lab::new(
        {
            let (bb, cc) = (b.clone(), c.clone());
            Net::new(move |url, _| {
                let data = if url.contains("/b.") {
                    bb.clone()
                } else {
                    cc.clone()
                };
                Ok((
                    Head {
                        content_length: Some(data.len() as u64),
                        ..head(200)
                    },
                    Body::of(data),
                ))
            })
        },
        &dest,
    );
    let items = lab.with(|d| {
        [&ra, &rb, &rc]
            .iter()
            .map(|r| Item {
                req: (*r).clone(),
                on_pc: d.on_pc(r),
                have: 0,
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(
        items.iter().map(|i| i.on_pc).collect::<Vec<_>>(),
        [true, false, false]
    );
    let mut card = Card::new("demo", "Demo video model", items, Some(10_000 * GIB), &dest).unwrap();
    check_tree("several", &card.tree());
    let t = text(&card);
    assert!(
        t.contains("demo_model.safetensors \u{b7} already on this PC"),
        "{t}"
    );
    assert!(t.contains("File: b.safetensors") && t.contains("File: c.safetensors"));
    assert!(!t.contains("File: demo_model.safetensors"));
    assert_eq!(buttons(&card), ["Download", "Not now"]);
    let Action::Start(v) = card.press(Button::Download, NOW) else {
        panic!()
    };
    // One yes, one approval per file still needed, each for its own id and checksum.
    assert_eq!(v.len(), 2);
    assert!(v[0].1.covers(&rb) && !v[0].1.covers(&rc) && v[1].1.covers(&rc));
    lab.act(&mut card, Action::Start(v), &Control::new());
    assert_eq!(card.state(), &State::Done);
    assert_eq!(
        lab.net.calls().len(),
        2,
        "the file already here was not asked for"
    );
    assert_eq!(std::fs::read(dest.file_for(&rb).unwrap()).unwrap(), b);
    assert_eq!(std::fs::read(dest.file_for(&rc).unwrap()).unwrap(), c);
    // Both are in the record.
    let rec: Value = serde_json::from_slice(&std::fs::read(dest.records()).unwrap()).unwrap();
    assert_eq!(rec.as_array().unwrap().len(), 2);
}

#[test]
fn a_card_whose_files_are_all_here_asks_nothing() {
    let (_data, dest) = world("all-here");
    let r = request(&payload(1000, 34));
    let items = vec![Item {
        req: r,
        on_pc: true,
        have: 0,
    }];
    let mut c = Card::new("demo", "Demo video model", items, Some(1), &dest).unwrap();
    assert_eq!(c.state(), &State::Already);
    check_tree("already", &c.tree());
    assert_eq!(
        text(&c),
        "Demo video model | Demo video model is already on this PC. | Close"
    );
    assert_eq!(c.press(Button::Download, NOW), Action::Nothing);
    assert_eq!(c.press(Button::Close, NOW), Action::Dismiss);
}

// ---------------------------------------------------------------------------------------------
// Words, and the states as vectors.

#[test]
fn every_word_is_clean_and_every_refusal_says_what_next() {
    for w in [
        words::DOWNLOAD,
        words::NOT_NOW,
        words::PAUSE,
        words::CANCEL,
        words::CARRY_ON,
        words::DOWNLOAD_AGAIN,
        words::CHECK_AGAIN,
        words::CLOSE,
        words::NOTE,
        words::GAMING,
        words::MISMATCH,
        words::DISK_ERROR,
        words::MISMATCH_AGAIN,
        words::UNUSABLE,
    ] {
        clean_words("const", w);
    }
    let lines = [
        words::title("T"),
        words::file("f.safetensors"),
        words::from("h.example"),
        words::size(None),
        words::size(Some(5)),
        words::saved_to("C:\\x"),
        words::free(Some(5 * GIB), Some(4 * GIB), "C:"),
        words::free(None, None, "C:"),
        words::have_file("f"),
        words::progress("T", 5, Some(10)),
        words::progress("T", 5, None),
        words::checking("T"),
        words::done("T"),
        words::already("T"),
        words::paused(5, Some(10)),
        words::paused(5, None),
        words::restarted("h.example"),
        words::no_space("T", 5 * GIB, GIB, "C:", false),
        words::disk_full("C:"),
        words::offline("h.example"),
        words::sign_in("h.example"),
        words::gone("h.example"),
        words::unexpected_host("h.example", "other.example", false),
        words::unexpected_host("h.example", "", false),
        words::unexpected_host("h.example", "", true),
        words::cancel_note(true).to_string(),
        words::cancel_note(false).to_string(),
        words::cancelled(true),
        words::cancelled(false),
        words::bad_answer("h.example"),
        words::busy("T"),
        words::no_space("T", 5 * GIB, GIB, "C:", true),
        words::exists("f", "C:\\x"),
    ];
    for w in &lines {
        clean_words("fn", w);
    }
    // Each refusal ends by saying what to press or do.
    let refusals = [
        words::MISMATCH.to_string(),
        words::offline("h.example"),
        words::sign_in("h.example"),
        words::gone("h.example"),
        words::unexpected_host("h.example", "other.example", false),
        words::exists("f", "x"),
        words::disk_full("C:"),
        words::DISK_ERROR.to_string(),
        words::UNUSABLE.to_string(),
        words::no_space("T", 5 * GIB, GIB, "C:", false),
    ];
    for r in &refusals {
        assert!(r.contains("Press ") || r.contains("press "), "{r}");
    }
    assert_eq!(
        words::progress("T", 3 * GIB, None),
        "Downloading T: 3 GB so far"
    );
    assert_eq!(
        words::progress("T", 3 * GIB, Some(6 * GIB)),
        "Downloading T: 3 GB of 6 GB (50%)"
    );
}

#[test]
fn progress_is_folded_to_a_draw_per_percent() {
    let (_data, dest) = world("fold");
    let content = payload(2_000_000, 35);
    let req = request(&content);
    let lab = Lab::new(server(content, "\"v1\"", None), &dest);
    let mut c = roomy_card(&req, &dest);
    let mut draws = 0;
    let Action::Start(v) = c.press(Button::Download, NOW) else {
        panic!()
    };
    lab.with(|d| card::run(&mut c, d, v, &Control::new(), &mut |_| draws += 1));
    // 31 pieces: at most one draw per percent, plus the start, the check and the end.
    assert!(draws <= 40, "{draws} draws");
    assert!(draws >= 5, "{draws} draws");
    // With no size, a draw per second of arrival: the clock stands still here, so a few draws.
    let (_data, dest) = world("fold-unknown");
    let content = payload(1_000_000, 36);
    let mut req = request(&content);
    req.bytes = None;
    let lab = Lab::new(server(content, "\"v1\"", None), &dest);
    let mut c = roomy_card(&req, &dest);
    let mut draws = 0;
    let Action::Start(v) = c.press(Button::Download, NOW) else {
        panic!()
    };
    lab.with(|d| card::run(&mut c, d, v, &Control::new(), &mut |_| draws += 1));
    assert_eq!(c.state(), &State::Done);
    assert!(draws <= 40, "{draws} draws");
}

#[test]
fn the_shipped_pins_downloads_are_valid_requests() {
    let pin = Pin::shipped().unwrap();
    assert!(!pin.downloads.is_empty());
    for d in &pin.downloads {
        let r = Request::from_pin(&pin, d);
        assert_eq!(r.validate(), Ok(()), "{}", d.id);
        assert_eq!(r.bytes, Some(d.bytes));
        assert_eq!(r.host(), "huggingface.co");
    }
}

#[test]
fn hosts_and_addresses() {
    let hosts = vec![
        "store.example".to_string(),
        "*.store.example".into(),
        "*.cdn.example".into(),
    ];
    for ok in [
        "store.example",
        "blobs.store.example",
        "us.aws.cdn.example",
        "a.b.cdn.example",
    ] {
        assert!(host_allowed(ok, &hosts), "{ok}");
    }
    for bad in [
        "cdn.example",
        "evilstore.example",
        "store.example.evil.example",
        "evil.example",
        "xcdn.example",
        "",
    ] {
        assert!(!host_allowed(bad, &hosts), "{bad}");
    }
    // Wide patterns and addresses are not allow-list entries.
    for bad in [
        "*.co",
        "*.com",
        "*",
        "*.",
        "1.2.3.4",
        "*.1.2",
        "127.0.0.1",
        "0x7f.1",
        "2130706433",
        "*.x.1",
    ] {
        assert!(!host_pattern_ok(bad), "{bad}");
    }
    for ok in ["files.example", "*.files.example", "*.a.b.example"] {
        assert!(host_pattern_ok(ok), "{ok}");
    }
}

/// M4: one parser, for the allow-list and for the network.
#[test]
fn one_parser_reads_every_address() {
    // What the allow-list checked is what the transport is given: the host and the path.
    assert_eq!(
        https_parts("https://Files.Example:443/a/b?c=d").unwrap(),
        ("files.example".to_string(), "/a/b?c=d".to_string())
    );
    assert_eq!(
        https_parts("https://files.example").unwrap(),
        ("files.example".to_string(), "/".to_string())
    );
    // The host ends at the first `?`: the rest is query, never a second host.
    assert_eq!(
        https_parts("https://files.example?@evil.example/x").unwrap(),
        ("files.example".to_string(), "/?@evil.example/x".to_string())
    );
    assert_eq!(
        https_parts("https://files.example?x").unwrap(),
        ("files.example".to_string(), "/?x".to_string())
    );
    // Addresses, built so no literal one sits in a test.
    for h in [
        "127.0.0.1",
        "1.2.3.4",
        "2130706433",
        "0x7f.1",
        "[::1]",
        "[2001:db8::1]:443",
    ] {
        let url = ["https", "://", h, "/x"].concat();
        assert_eq!(https_parts(&url), None, "{url}");
    }
    for bad in [
        "https://files.example#@evil.example/x",
        "https://files.example/x#frag",
        "https://files.example/x#",
        "https://user@files.example/",
        "https://user:pw@files.example/",
        "https://files.example@evil.example/",
        "https://files.example:80/",
        "https://files.example:8443/x",
        "https://files.example:/x",
        "https://files.example\\@evil.example/",
        "https://files.example/a\\b",
        "https://xn--bcher-kva.example/",
        "https://files.example%2f@evil.example/",
        "https://files.example/ x",
        "https://files.example/\u{1}",
        "https://",
        "https:///x",
        "http://files.example/",
        "HTTPS://files.example/",
        "//files.example/",
        "https://localhost/",
        "https://files..example/",
        "https://-files.example/",
    ] {
        assert_eq!(https_parts(bad), None, "{bad:?}");
        assert_eq!(https_host(bad), None, "{bad:?}");
    }
}

/// M4, end to end: a redirect that only looks allowed is asked for as the allowed host with
/// the rest as its query, never as another host.
#[test]
fn a_query_that_looks_like_a_host_is_not_a_host() {
    let content = payload(40_000, 41);
    let req = request(&content);
    let (_data, dest) = world("parser-end-to-end");
    let served = content.clone();
    let net = Net::new(move |url, _| {
        if url.contains("/owner/") {
            Ok((
                Head {
                    location: Some("https://cdn.files.example?@evil.example/blob".into()),
                    ..head(302)
                },
                Body::of(vec![]),
            ))
        } else {
            Ok((
                Head {
                    content_length: Some(served.len() as u64),
                    ..head(200)
                },
                Body::of(served.clone()),
            ))
        }
    });
    let lab = Lab::new(net, &dest);
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Done);
    let (host, path) = https_parts(&lab.net.calls()[1].0).unwrap();
    assert_eq!(
        (host.as_str(), path.as_str()),
        ("cdn.files.example", "/?@evil.example/blob")
    );
}

/// M5: names Windows treats as devices or rewrites.
#[test]
fn windows_reserved_names_are_refused() {
    let good = request(&payload(10, 42));
    for file in [
        "CON",
        "con",
        "con.safetensors",
        "Nul",
        "NUL.bin",
        "prn",
        "AUX.x.y",
        "COM1.bin",
        "com9",
        "lpt1",
        "LPT9.safetensors",
        "x.",
        "x.safetensors.",
        "a.part",
        "A.PART",
        "a.part.json",
        "a.safetensors.part",
        "x.safetensors:stream",
        "NUL:",
        "com\u{b9}.bin",
    ] {
        let mut r = good.clone();
        r.file = file.into();
        assert!(r.validate().is_err(), "file {file:?} was accepted");
    }
    for folder in ["con", "aux.x", "d.", "ok/nul", "ok/COM3.x", "lpt2/ok"] {
        let mut r = good.clone();
        r.folder = folder.into();
        assert!(r.validate().is_err(), "folder {folder:?} was accepted");
    }
    // Close cousins are fine.
    for file in [
        "COM0.bin",
        "COM10.bin",
        "console.bin",
        "nullable.bin",
        "lpt.bin",
        "party.bin",
        "a.parts",
    ] {
        let mut r = good.clone();
        r.file = file.into();
        assert_eq!(r.validate(), Ok(()), "file {file:?} was refused");
    }
}

/// M3: the yes is for the whole request.
#[test]
fn an_edited_request_is_not_covered_and_a_yes_is_used_once() {
    let (_data, dest) = world("consent");
    let content = payload(2000, 43);
    let req = request(&content);
    let lab = Lab::new(server(content.clone(), "\"v1\"", None), &dest);
    type Edit = Box<dyn Fn(&mut Request)>;
    let edits: Vec<(&str, Edit)> = vec![
        (
            "url",
            Box::new(|r| r.url = "https://other.files.example/x".into()),
        ),
        ("hosts", Box::new(|r| r.hosts[0] = "other.example".into())),
        ("folder", Box::new(|r| r.folder = "text_encoders".into())),
        ("file", Box::new(|r| r.file = "other.safetensors".into())),
        ("size", Box::new(|r| r.bytes = None)),
        ("title-kept", Box::new(|_| {})),
        ("repo", Box::new(|r| r.repo = "owner/else".into())),
        ("revision", Box::new(|r| r.revision = "1".repeat(40))),
    ];
    for (name, edit) in edits {
        let mut c = roomy_card(&req, &dest);
        let Action::Start(v) = c.press(Button::Download, NOW) else {
            panic!()
        };
        let (_, approval) = v.into_iter().next().unwrap();
        let mut changed = req.clone();
        edit(&mut changed);
        let out = lab.with(|d| d.run(&changed, approval, &Control::new(), &mut |_| {}));
        if name == "title-kept" {
            // The title is not what the yes is about; the rest is.
            assert!(matches!(out, Outcome::Done { .. }), "{name}: {out:?}");
            std::fs::remove_file(dest.file_for(&req).unwrap()).unwrap();
            std::fs::remove_file(dest.records()).unwrap();
        } else {
            assert_eq!(out, Outcome::NoApproval, "{name}");
        }
    }
    assert_eq!(lab.net.calls().len(), 1, "only the unchanged request asked");
    // A press from outside the card's own controls makes no yes.
    let mut c = roomy_card(&req, &dest);
    assert_eq!(c.on_control("wb-dl-other-download", NOW), Action::Nothing);
    assert_eq!(c.on_control("download", NOW), Action::Nothing);
    assert_eq!(c.on_control("wb-dl-demo-status", NOW), Action::Nothing);
    assert!(matches!(
        c.on_control("wb-dl-demo-download", NOW),
        Action::Start(_)
    ));
}

/// M1: the partial file is held by one run.
#[test]
fn a_second_run_of_the_same_file_is_refused_not_interleaved() {
    let (_data, dest) = world("busy");
    let content = payload(100_000, 44);
    let req = request(&content);
    let lab = Lab::new(server(content.clone(), "\"v1\"", None), &dest);
    std::fs::create_dir_all(dest.dir_for(&req).unwrap()).unwrap();
    // Another run (or program) has the partial file open.
    let held = RealDisk.open_part(&dest.part_for(&req).unwrap()).unwrap();
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::Busy));
    assert!(
        text(&c).contains("Demo video model is already being downloaded."),
        "{}",
        text(&c)
    );
    assert_eq!(buttons(&c), ["Close"]);
    assert!(lab.net.calls().is_empty(), "nothing was asked for");
    // Nobody else may write to it while it is held, either.
    assert!(std::fs::OpenOptions::new()
        .write(true)
        .open(dest.part_for(&req).unwrap())
        .is_err());
    drop(held);
    // Let go, and it downloads.
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Done);
    assert_eq!(
        std::fs::read(dest.file_for(&req).unwrap()).unwrap(),
        content
    );
}

#[test]
fn a_partial_file_that_is_a_folder_or_has_another_name_is_refused() {
    let content = payload(10_000, 45);
    let req = request(&content);
    // A folder where the partial file should be.
    let (_data, dest) = world("part-is-folder");
    let lab = Lab::new(server(content.clone(), "\"v1\"", None), &dest);
    std::fs::create_dir_all(dest.part_for(&req).unwrap()).unwrap();
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::Unusable));
    assert!(lab.net.calls().is_empty());
    // A second hard link: writing would change the other name too.
    let (_data, dest) = world("part-hard-link");
    let lab = Lab::new(server(content.clone(), "\"v1\"", None), &dest);
    let other = dest.dir_for(&req).unwrap().join("other-name.bin");
    std::fs::create_dir_all(dest.dir_for(&req).unwrap()).unwrap();
    std::fs::write(&other, b"someone else's file").unwrap();
    std::fs::hard_link(&other, dest.part_for(&req).unwrap()).unwrap();
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::Unusable));
    assert_eq!(std::fs::read(&other).unwrap(), b"someone else's file");
    assert!(lab.net.calls().is_empty());
}

/// M1: a file that shows up at the name just before the move is never replaced.
#[test]
fn a_file_that_appears_just_before_the_move_is_left_alone() {
    let (_data, dest) = world("rename-race");
    let content = payload(80_000, 46);
    let req = request(&content);
    let mut lab = Lab::new(server(content.clone(), "\"v1\"", None), &dest);
    let target = dest.file_for(&req).unwrap();
    let t = target.clone();
    lab.disk.before_rename = Some(Arc::new(move || {
        std::fs::write(&t, b"made at the last moment").unwrap();
    }));
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::Exists));
    assert_eq!(std::fs::read(&target).unwrap(), b"made at the last moment");
    // The verified partial file is kept: moving it is all that is left.
    assert_eq!(part_len(&dest, &req), Some(80_000));
}

#[test]
fn the_real_move_never_replaces() {
    let (data, _dest) = world("real-move");
    let dir = data.join("mv");
    std::fs::create_dir_all(&dir).unwrap();
    let (from, to) = (dir.join("a.part"), dir.join("a.bin"));
    let mut p = RealDisk.open_part(&from).unwrap();
    p.write_all(b"new").unwrap();
    std::fs::write(&to, b"old").unwrap();
    let e = p.rename_no_replace(&to).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(&to).unwrap(), b"old");
    std::fs::remove_file(&to).unwrap();
    p.rename_no_replace(&to).unwrap();
    drop(p);
    assert_eq!(std::fs::read(&to).unwrap(), b"new");
    assert!(!from.exists());
}

/// M2: no stream is endless, and the disk is never filled.
#[test]
fn a_stream_of_unknown_size_stops_at_the_cap() {
    let (_data, dest) = world("endless");
    let mut req = request(&payload(10, 47));
    req.bytes = None;
    let mut lab = Lab::new(Net::new(|_, _| Ok((head(200), Body::endless()))), &dest);
    lab.limits.max_unknown = 300_000;
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert!(
        matches!(c.state(), State::Failed(Fail::Mismatch { .. })),
        "{:?}",
        c.state()
    );
    assert!(
        folder_files(&dest, &req).is_empty(),
        "{:?}",
        folder_files(&dest, &req)
    );
    assert!(lab.disk.written.load(Ordering::SeqCst) <= 300_000 + 65_536);
    // A server that states a length over the cap is refused before a byte is written.
    let (_data, dest) = world("endless-lie");
    let mut lab = Lab::new(
        Net::new(|_, _| {
            Ok((
                Head {
                    content_length: Some(10_000_000_000),
                    ..head(200)
                },
                Body::endless(),
            ))
        }),
        &dest,
    );
    lab.limits.max_unknown = 300_000;
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert!(matches!(c.state(), State::Failed(Fail::Mismatch { .. })));
    assert_eq!(lab.disk.written.load(Ordering::SeqCst), 0);
    // A server that states a length and sends more: stopped at what it stated.
    let (_data, dest) = world("endless-longer");
    let lab = Lab::new(
        Net::new(|_, _| {
            Ok((
                Head {
                    content_length: Some(100_000),
                    ..head(200)
                },
                Body::endless(),
            ))
        }),
        &dest,
    );
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert!(matches!(c.state(), State::Failed(Fail::Mismatch { .. })));
    assert!(lab.disk.written.load(Ordering::SeqCst) <= 100_000 + 65_536);
    // A size the server states becomes known: the line shows it.
    let (_data, dest) = world("size-learned");
    let content = payload(200_000, 48);
    let mut req = request(&content);
    req.bytes = None;
    let lab = Lab::new(server(content, "\"v1\"", None), &dest);
    let mut c = roomy_card(&req, &dest);
    let shown = lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Done);
    assert!(
        shown.iter().any(|l| l.contains(" of 196 KB (")),
        "{shown:?}"
    );
}

#[test]
fn the_free_space_floor_stops_a_download_that_would_fill_the_disk() {
    let (_data, dest) = world("floor");
    let content = payload(400_000, 49);
    let mut req = request(&content);
    req.bytes = None;
    let mut lab = Lab::new(server(content.clone(), "\"v1\"", None), &dest);
    lab.limits.free_every = 100_000;
    // After 150 000 bytes the volume has half a GiB left.
    lab.disk.free_drop = Some((150_000, GIB / 2));
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::Full));
    let kept = part_len(&dest, &req).unwrap();
    assert!((150_000..=300_000).contains(&kept), "{kept}");
    assert!(!dest.file_for(&req).unwrap().exists());
    assert_eq!(buttons(&c), ["Carry on", "Cancel"]);
}

#[test]
fn a_stop_does_not_stay_on_after_it_was_used() {
    let (_data, dest) = world("control-reuse");
    let content = payload(300_000, 50);
    let req = request(&content);
    let control = Arc::new(Control::new());
    let hit = Arc::new(AtomicUsize::new(0));
    let (c2, h2) = (control.clone(), hit.clone());
    let hook: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if h2.fetch_add(1, Ordering::SeqCst) == 1 {
            c2.stop(Why::User);
        }
    });
    let lab = Lab::new(server_with_hook(content.clone(), hook), &dest);
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &control);
    assert!(matches!(c.state(), State::Paused { why: Why::User, .. }));
    // Carry on with the very same Control: it runs to the end.
    lab.press(&mut c, Button::CarryOn, &control);
    assert_eq!(c.state(), &State::Done);
}

#[test]
fn a_big_or_broken_record_file_is_moved_aside_never_wiped() {
    let content = payload(20_000, 51);
    let req = request(&content);
    for (name, bytes) in [
        ("big", vec![b' '; 2 << 20]),
        ("junk", b"{not a list".to_vec()),
        ("object", b"{\"a\":1}".to_vec()),
    ] {
        let (_data, dest) = world(&format!("records-{name}"));
        std::fs::create_dir_all(dest.root()).unwrap();
        std::fs::write(dest.records(), &bytes).unwrap();
        let lab = Lab::new(server(content.clone(), "\"v1\"", None), &dest);
        let mut c = roomy_card(&req, &dest);
        lab.press(&mut c, Button::Download, &Control::new());
        assert_eq!(c.state(), &State::Done, "{name}");
        let aside = dest.root().join("records.bad-1800000000000.json");
        assert_eq!(std::fs::read(&aside).unwrap(), bytes, "{name}");
        let rec: Value = serde_json::from_slice(&std::fs::read(dest.records()).unwrap()).unwrap();
        assert_eq!(rec.as_array().unwrap().len(), 1);
        // A second bad file the same millisecond does not overwrite the first.
        std::fs::remove_file(dest.file_for(&req).unwrap()).unwrap();
        std::fs::write(dest.records(), b"another bad one").unwrap();
        let mut c = roomy_card(&req, &dest);
        lab.press(&mut c, Button::Download, &Control::new());
        assert_eq!(c.state(), &State::Done, "{name}");
        assert_eq!(std::fs::read(&aside).unwrap(), bytes, "{name}");
        assert_eq!(
            std::fs::read(dest.root().join("records.bad-1800000000000-1.json")).unwrap(),
            b"another bad one"
        );
    }
}

#[test]
fn a_redirect_address_is_never_printed() {
    let h = Head {
        status: 302,
        location: Some("https://cdn.files.example/blob?X-Sig=SECRETSIGNATURE".into()),
        ..Head::default()
    };
    let shown = format!("{h:?}");
    assert!(
        !shown.contains("SECRET") && !shown.contains("X-Sig") && !shown.contains("blob"),
        "{shown}"
    );
    assert!(shown.contains("cdn.files.example"), "{shown}");
}

#[test]
fn certificate_and_server_failures_are_not_called_offline() {
    let (_data, dest) = world("net-failed");
    let content = payload(1000, 52);
    let req = request(&content);
    let lab = Lab::new(Net::new(|_, _| Err(NetError::Failed)), &dest);
    let mut c = roomy_card(&req, &dest);
    lab.press(&mut c, Button::Download, &Control::new());
    assert_eq!(c.state(), &State::Failed(Fail::BadAnswer));
    assert!(text(&c).contains("didn't send the file properly"));
    assert!(!text(&c).contains("can't be reached"));
}

#[test]
fn a_cancel_on_a_card_of_several_files_says_what_it_deletes() {
    let (_data, dest) = world("cancel-several");
    let a = request(&payload(1000, 53));
    let mut b = request(&payload(2000, 54));
    b.id = "demo-b".into();
    b.file = "b.safetensors".into();
    let mut c = card_for(&[a.clone(), b], &dest, Some(10_000 * GIB));
    let _ = c.press(Button::Download, NOW);
    let t = text(&c);
    assert!(
        t.contains(
            "Cancel deletes the file being downloaded now. Files already finished are kept."
        ),
        "{t}"
    );
    assert!(!t.contains("What was downloaded is deleted"));
    c.outcome(&Outcome::Cancelled, None);
    assert!(text(&c).contains("Cancelled. The unfinished file is deleted."));
}

/// The card in each state, as vectors for review; `HIDEOUT_BLESS=1` writes the file again,
/// otherwise it must match.
#[test]
fn the_states_as_vectors() {
    let (_data, dest) = world("vectors");
    let content = payload(1000, 40);
    let mut base = request(&content);
    base.title = "MiniMax H3 video model".into();
    base.file = "minimax_h3_fl2va_pruned_int8_convrot.safetensors".into();
    base.licence = "MiniMax H3 Community License: not open source. Its licence names territory limits; you confirmed you hold permission.".into();
    base.bytes = Some(27_400_000_000);
    let mut unknown = base.clone();
    unknown.bytes = None;
    let card = |reqs: &[Request], free: Option<u64>, have: u64, on_pc: &[bool]| {
        let items = reqs
            .iter()
            .enumerate()
            .map(|(i, r)| Item {
                req: r.clone(),
                on_pc: on_pc.get(i).copied().unwrap_or(false),
                have,
            })
            .collect();
        Card::new("minimax", "MiniMax H3 video model", items, free, &dest).unwrap()
    };
    let mut pages = serde_json::Map::new();
    let mut put = |name: &str, c: &Card| {
        let t = c.tree();
        check_tree(name, &t);
        // Only the question of an asking card (C1, C2) carries `focus_on_show`.
        let asks = name.starts_with("ask") || name == "no-room";
        let want: &[&str] = if asks { &["wb-dl-minimax-title"] } else { &[] };
        assert_eq!(asking(&t), want, "{name}");
        pages.insert(name.to_string(), t);
    };
    let mut ask = card(&[base.clone()], Some(213 * GIB + 700_000_000), 0, &[]);
    put("ask", &ask);
    put(
        "ask-unknown-size",
        &card(&[unknown.clone()], Some(213 * GIB), 0, &[]),
    );
    put("ask-unknown-room", &card(&[base.clone()], None, 0, &[]));
    put("no-room", &card(&[base.clone()], Some(20 * GIB), 0, &[]));
    let mut other = base.clone();
    other.id = "minimax-reader".into();
    other.file = "qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors".into();
    other.folder = "text_encoders".into();
    other.bytes = Some(15_687_142_551);
    put(
        "ask-two-files",
        &card(
            &[base.clone(), other.clone()],
            Some(213 * GIB),
            0,
            &[false, false],
        ),
    );
    put(
        "ask-one-already-here",
        &card(&[base.clone(), other], Some(213 * GIB), 0, &[true, false]),
    );
    put("already-here", &card(&[base.clone()], Some(1), 0, &[true]));
    put(
        "paused-after-restart",
        &card(&[base.clone()], Some(213 * GIB), 12_000_000_000, &[]),
    );
    // Walk one card through running, checking and the gaming pause.
    let _ = ask.press(Button::Download, NOW);
    let _ = ask.event(&Event::Started { have: 0 }, NOW);
    let _ = ask.event(
        &Event::Progress {
            done: 9_864_000_000,
            total: base.bytes,
        },
        NOW,
    );
    put("running", &ask);
    let _ = ask.event(&Event::Restarted, NOW);
    put("running-restarted", &ask);
    let _ = ask.event(&Event::Checking, NOW);
    put("checking", &ask);
    ask.outcome(
        &Outcome::Paused {
            why: Why::Gaming,
            done: 9_864_000_000,
        },
        None,
    );
    put("paused-gaming", &ask);
    let mut run = card(&[unknown], Some(213 * GIB), 0, &[]);
    let _ = run.press(Button::Download, NOW);
    let _ = run.event(
        &Event::Progress {
            done: 3_100_000_000,
            total: None,
        },
        NOW,
    );
    put("running-unknown-size", &run);
    let ends: [(&str, Outcome); 8] = [
        (
            "done",
            Outcome::Done {
                bytes: 27_400_000_000,
            },
        ),
        (
            "mismatch",
            Outcome::Mismatch {
                want: "e889202c".into(),
                got: "00000000".into(),
            },
        ),
        ("offline", Outcome::Offline { done: 5 }),
        ("sign-in", Outcome::SignIn),
        ("gone", Outcome::Gone),
        (
            "host",
            Outcome::Host {
                from: "files.example".into(),
                to: "evil.example".into(),
                many: false,
            },
        ),
        ("exists", Outcome::Exists),
        ("disk-full", Outcome::NoSpace { done: 5 }),
    ];
    for (name, o) in &ends {
        let mut c = card(&[base.clone()], Some(213 * GIB), 0, &[]);
        let _ = c.press(Button::Download, NOW);
        c.outcome(o, None);
        put(name, &c);
    }
    let mut c = card(&[base.clone()], Some(213 * GIB), 0, &[]);
    let wrong = Outcome::Mismatch {
        want: "a".into(),
        got: "b".into(),
    };
    let _ = c.press(Button::Download, NOW);
    c.outcome(&wrong, None);
    let _ = c.press(Button::DownloadAgain, NOW);
    c.outcome(&wrong, None);
    put("mismatch-again", &c);
    let mut c = card(&[base.clone()], Some(213 * GIB), 0, &[]);
    c.outcome(&Outcome::Unusable, None);
    put("unusable", &c);
    let mut c = card(&[base], Some(213 * GIB), 0, &[]);
    c.outcome(&Outcome::Cancelled, None);
    put("cancelled", &c);

    // The scratch folder as one fixed folder.
    let v = json!({"pages": pages});
    let shown = dest.root().join("diffusion_models").display().to_string();
    let escaped = serde_json::to_string(&shown).unwrap();
    let other =
        serde_json::to_string(&dest.root().join("text_encoders").display().to_string()).unwrap();
    let fixed = "C:\\\\Users\\\\you\\\\AppData\\\\Local\\\\Hideout\\\\app-data\\\\hideout.workbench\\\\downloads\\\\diffusion_models";
    let text = serde_json::to_string_pretty(&v)
        .unwrap()
        .replace(escaped.trim_matches('"'), fixed)
        .replace(
            other.trim_matches('"'),
            &fixed.replace("diffusion_models", "text_encoders"),
        )
        + "\n";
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
    assert!(
        !text.contains("targets"),
        "a scratch folder name leaked into the vectors"
    );
}
