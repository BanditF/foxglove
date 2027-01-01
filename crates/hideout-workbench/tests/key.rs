//! The API-key row of Engines (W3-4a): window-free and mock-only. A fake hub with a fake secret
//! store answers `secrets.get` and `secrets.set`; the key is a clearly fake string built here;
//! nothing reaches a network, a real Credential Manager, the registry, `claude` or LM Studio, and
//! the scratch folders are inside the target folder (never %TEMP%).
//!
//! What must hold:
//! - Before the hub has answered, the row says it is checking: an unknown is never "no key" or
//!   "saved". Each answer has its words: a key (only "Key saved" is shown), none, not allowed yet,
//!   a hub without the call, a hub that fails.
//! - A good key is sent once, as `secrets.set`, and is read again; the field goes and the page says
//!   "Key saved". A sign-in code, an empty paste and a wrong shape are refused before anything is
//!   sent, each with the next step. A hub that refuses the write leaves the field and says so.
//! - Replace and Remove work, Remove only after its own confirm; a press that is no longer drawn
//!   (stale) changes nothing; a read that a later answer made old is let go.
//! - The app never answers the hub's Allow card: it asks again when the hub says the grants grew.
//! - **Fake-key canary:** the key and its first characters are in no page, vector, log line, error
//!   line, file in the data folder, debug text or child environment: only in the one `secrets.set`.
//! - The manifest declares `secrets`, one secret name and the call to Anthropic, and the app has
//!   no Credential Manager code of its own.

use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, Once, OnceLock};

use foxglove_plugin::hideout::Session;
use hideout_workbench::key::{self, Access};
use hideout_workbench::service::{Engine, Service, PANEL};
use hideout_workbench::store::Store;
use serde_json::{json, Value};

const MODEL: &str = "qwen/qwen4-35b-a3b";

/// A fake key of the accepted shape. Never a real one; built here, not stored in any file.
fn fake_key() -> String {
    format!("sk-ant-api03-FAKE-CANARY-{}", "zQ9_x7-Lm2".repeat(4))
}

/// What a test may find only in the one write: the whole key, and a stretch after the prefix
/// every key shares (the prefix itself is in the app's own words: "it starts with sk-ant-api").
fn needles() -> Vec<String> {
    let k = fake_key();
    vec![k.clone(), k[..8].to_string(), k[13..25].to_string()]
}

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-key-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// ---- A logger that keeps every line, for the canary.
static LOG: OnceLock<Mutex<Vec<String>>> = OnceLock::new();

struct Keep;
impl log::Log for Keep {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, r: &log::Record) {
        LOG.get_or_init(Default::default)
            .lock()
            .unwrap()
            .push(format!("{} {}", r.level(), r.args()));
    }
    fn flush(&self) {}
}

fn keep_logs() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = log::set_logger(&Keep);
        log::set_max_level(log::LevelFilter::Trace);
    });
}

// ---- The fake hub and its fake secret store.

#[derive(Default)]
struct Vault {
    value: Option<String>,
    /// How `secrets.get` and `secrets.set` answer.
    mode: Mode,
    /// Each write the hub took: `Some(text)` or `None` for a removal.
    writes: Vec<Option<String>>,
    gets: usize,
    /// What `secrets.get` answers instead of the stored value (a hub that sends odd types).
    raw_get: Option<Value>,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Mode {
    #[default]
    Allowed,
    /// Error 5 on both.
    NotAllowed,
    /// Method not found (a hub with no secrets calls).
    Older,
    /// `secrets.get` fails with a backend error.
    GetFails,
    /// `secrets.set` fails with a backend error.
    SetFails,
}

struct Hub {
    app: Service,
    s: Session<io::Empty, Vec<u8>>,
    vault: Vault,
    /// Bytes of the writer already read.
    seen: usize,
    /// Every message the app sent, as the hub got it, with the one write's value taken out.
    sent: Vec<Value>,
    /// Requests held back (id, method, params) when `hold` is on.
    held: Vec<(i64, String, Value)>,
    hold: bool,
    dir: PathBuf,
}

impl Hub {
    fn new(name: &str) -> Hub {
        keep_logs();
        let dir = scratch(name);
        let store = Store::open(&dir).0;
        let app = Service::new(store, Engine::claude_local(MODEL), "i1");
        Hub {
            app,
            s: Session::new(io::empty(), Vec::new()),
            vault: Vault::default(),
            seen: 0,
            sent: Vec::new(),
            held: Vec::new(),
            hold: false,
            dir,
        }
    }

    /// The app starts: it asks whether a key is saved.
    fn start(&mut self) {
        self.app.key_start();
        self.settle();
    }

    /// Sends what the app has queued, reads what it wrote and answers the key's calls, until
    /// nothing more is asked.
    fn settle(&mut self) {
        loop {
            self.app.flush(&mut self.s).unwrap();
            let bytes = self.s.writer_mut().clone();
            let fresh = &bytes[self.seen..];
            self.seen = bytes.len();
            let lines: Vec<Value> = String::from_utf8(fresh.to_vec())
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            if lines.is_empty() {
                return;
            }
            let mut answered = false;
            for mut m in lines {
                let method = m["method"].as_str().unwrap_or_default().to_string();
                if method == "secrets.get" || method == "secrets.set" {
                    let id = m["id"].as_i64().unwrap();
                    let params = m["params"].clone();
                    // The one place the key may be: taken out of the record.
                    if method == "secrets.set" && params["value"].is_string() {
                        m["params"]["value"] = json!("[the write]");
                    }
                    self.sent.push(m);
                    if self.hold {
                        self.held.push((id, method, params));
                    } else {
                        self.answer(id, &method, &params);
                        answered = true;
                    }
                } else {
                    self.sent.push(m);
                }
            }
            if !answered {
                return;
            }
        }
    }

    fn answer(&mut self, id: i64, method: &str, params: &Value) {
        let m = self.vault.mode;
        let outcome: Result<Value, (i64, &str)> = match (method, m) {
            (_, Mode::NotAllowed) => Err((
                5,
                "Not allowed in Hideout yet. The user can allow it there.",
            )),
            (_, Mode::Older) => Err((-32601, "no method")),
            ("secrets.get", Mode::GetFails) => Err((6, "the vault failed")),
            ("secrets.set", Mode::SetFails) => Err((6, "the vault failed")),
            ("secrets.get", _) => {
                self.vault.gets += 1;
                match &self.vault.raw_get {
                    Some(v) => Ok(v.clone()),
                    None => Ok(json!({"value": self.vault.value})),
                }
            }
            _ => {
                let v = params["value"].as_str().map(str::to_string);
                self.vault.writes.push(v.clone());
                self.vault.value = v;
                Ok(json!({}))
            }
        };
        let msg = match outcome {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err((code, text)) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": text}})
            }
        };
        self.app.hub_line(&mut self.s, &msg.to_string()).unwrap();
    }

    /// Answers every held request, in order.
    fn release(&mut self) {
        self.hold = false;
        for (id, method, params) in std::mem::take(&mut self.held) {
            self.answer(id, &method, &params);
        }
        self.settle();
    }

    fn notify(&mut self, method: &str, params: Value) {
        let m = json!({"jsonrpc": "2.0", "method": method, "params": params});
        self.app.hub_line(&mut self.s, &m.to_string()).unwrap();
        self.settle();
    }

    /// A press or a submit on the Workbench page; the answer to the event.
    fn event(&mut self, node: &str, kind: &str, value: Value) -> Value {
        let m = json!({"jsonrpc": "2.0", "id": 7, "method": "ui.event",
                       "params": {"panel": PANEL, "node": node, "kind": kind, "value": value}});
        self.app.hub_line(&mut self.s, &m.to_string()).unwrap();
        self.settle();
        // The answer to the event is the last message with id 7 that is no request: the app's
        // own request ids count up from 1 and reach 7 too (#2083).
        self.sent
            .iter()
            .rev()
            .find(|m| m["id"] == 7 && m.get("method").is_none())
            .cloned()
            .unwrap_or(Value::Null)
    }

    fn click(&mut self, node: &str) {
        self.event(node, "click", Value::Null);
    }

    fn paste(&mut self, text: &str) {
        self.event(key::FIELD, "submit", json!(text));
    }

    fn page(&self) -> Value {
        self.app.page_tree()
    }

    /// The key block's node `id`, from the page the app would draw now.
    fn node(&self, id: &str) -> Option<Value> {
        find(&self.page(), id).cloned()
    }

    fn value(&self) -> String {
        self.node(key::VALUE).unwrap()["props"]["value"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn text(&self, id: &str) -> Option<String> {
        self.node(id)
            .map(|n| n["props"]["text"].as_str().unwrap_or_default().to_string())
    }

    fn requests(&self, method: &str) -> usize {
        self.sent.iter().filter(|m| m["method"] == method).count()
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

fn ids(n: &Value, out: &mut Vec<String>) {
    out.push(n["id"].as_str().unwrap_or_default().to_string());
    for c in n["children"].as_array().into_iter().flatten() {
        ids(c, out);
    }
}

fn key_ids(page: &Value) -> Vec<String> {
    let mut all = Vec::new();
    ids(page, &mut all);
    all.into_iter()
        .filter(|i| i.starts_with(key::PREFIX))
        .collect()
}

fn has(hub: &Hub, id: &str) -> bool {
    hub.node(id).is_some()
}

/// A hub with a key already in its store and the app started.
fn started(name: &str, key: Option<&str>) -> Hub {
    let mut h = Hub::new(name);
    h.vault.value = key.map(str::to_string);
    h.start();
    h
}

// ---------------------------------------------------------------------------------------------

#[test]
fn before_the_hub_answers_the_row_says_it_is_checking_never_no_key() {
    let mut h = Hub::new("checking");
    h.hold = true;
    h.start();
    assert_eq!(h.value(), key::CHECKING);
    assert_ne!(h.value(), key::NO_KEY);
    assert!(!has(&h, key::FIELD), "no field before the answer");
    assert!(!has(&h, key::REPLACE) && !has(&h, key::REMOVE));
    assert_eq!(h.node(key::VALUE).unwrap()["props"]["tone"], "active");
    h.release();
    assert_eq!(h.value(), key::NO_KEY);
}

#[test]
fn each_answer_of_the_hub_has_its_own_state_and_words() {
    // A key: only "Key saved", the buttons, and no field.
    let h = started("answer-key", Some(&fake_key()));
    assert_eq!(h.value(), key::KEY_SAVED);
    assert_eq!(h.node(key::VALUE).unwrap()["props"]["tone"], "ok");
    assert!(has(&h, key::REPLACE) && has(&h, key::REMOVE) && !has(&h, key::FIELD));
    assert!(!has(&h, key::LINE));
    assert_eq!(h.app.key_row().access(), Access::Saved);

    // None: the field with its label, hint and description.
    let h = started("answer-none", None);
    assert_eq!(h.value(), key::NO_KEY);
    assert_eq!(h.text(key::LINE).unwrap(), key::LINE_NO_KEY);
    let f = h.node(key::FIELD).unwrap();
    assert_eq!(f["type"], "text_input");
    assert_eq!(f["props"]["secret"], true);
    assert_eq!(f["props"]["label"], "API key");
    assert_eq!(f["props"]["hint"], "Paste your key");
    assert_eq!(
        f["props"]["description"],
        "Kept by Hideout on this PC and never shown again."
    );
    assert_eq!(f["props"]["focus_after"], key::VALUE);
    assert!(
        f["props"].get("value").is_none(),
        "a secret field has no value"
    );

    // Not allowed (the hub says 5): the Allow words, no field, nothing to paste into.
    let mut h = Hub::new("answer-not-allowed");
    h.vault.mode = Mode::NotAllowed;
    h.start();
    assert_eq!(h.value(), "Needs your OK in Hideout");
    assert_eq!(h.node(key::VALUE).unwrap()["props"]["tone"], "attention");
    assert_eq!(h.text(key::LINE).unwrap(), key::LINE_NEEDS_OK);
    assert!(
        h.text(key::LINE).unwrap().contains("press Allow")
            || h.text(key::LINE).unwrap().contains("Press Allow")
    );
    assert!(!has(&h, key::FIELD) && !has(&h, key::REPLACE));

    // A hub with no secrets calls: not "no key", and what to do.
    let mut h = Hub::new("answer-older");
    h.vault.mode = Mode::Older;
    h.start();
    assert_eq!(h.value(), key::CANT_KEEP);
    assert_eq!(h.text(key::LINE).unwrap(), key::LINE_OLD_HIDEOUT);
    assert!(h.text(key::LINE).unwrap().contains("Update Hideout"));
    assert!(!has(&h, key::FIELD));

    // A hub that fails: unknown, said so, with what to do; never "No key saved".
    let mut h = Hub::new("answer-fails");
    h.vault.mode = Mode::GetFails;
    h.start();
    assert_eq!(h.value(), key::CANT_TELL);
    assert_ne!(h.value(), key::NO_KEY);
    assert_eq!(h.text(key::LINE).unwrap(), key::LINE_CANT_TELL);
    assert!(!has(&h, key::FIELD));
}

#[test]
fn the_block_sits_last_in_engines_before_long_conversations_and_says_the_note_in_every_state() {
    for (i, (mode, value)) in [
        (Mode::Allowed, None),
        (Mode::Allowed, Some(fake_key())),
        (Mode::NotAllowed, None),
        (Mode::Older, None),
        (Mode::GetFails, None),
    ]
    .into_iter()
    .enumerate()
    {
        let mut h = Hub::new(&format!("order-{i}"));
        h.vault.mode = mode;
        h.vault.value = value;
        h.start();
        let page = h.page();
        let top = page["children"].as_array().unwrap();
        let e = top.iter().position(|c| c["id"] == "wb-engines").unwrap();
        assert_eq!(top[e + 1]["id"], "wb-lc");
        let kids = top[e]["children"].as_array().unwrap();
        let last = kids.last().unwrap();
        assert_eq!(last["id"], key::NOTE, "{i}");
        assert_eq!(last["props"]["tone"], "off");
        assert_eq!(last["props"]["text"], key::NOTE_WORDS);
        let first_key = kids.iter().position(|c| c["id"] == key::VALUE).unwrap();
        assert!(kids[first_key..]
            .iter()
            .all(|c| c["id"].as_str().unwrap().starts_with(key::PREFIX)));
    }
}

#[test]
fn a_good_key_is_written_once_read_again_and_never_shown_back() {
    let mut h = started("save", None);
    let reads = h.requests("secrets.get");
    h.paste(&format!("  {}\r\n", fake_key()));
    assert_eq!(
        h.vault.writes,
        vec![Some(fake_key())],
        "trimmed, written once"
    );
    assert_eq!(h.requests("secrets.set"), 1);
    assert_eq!(
        h.requests("secrets.get"),
        reads + 1,
        "read again after a Save"
    );
    assert_eq!(h.value(), "Key saved");
    assert_eq!(h.text(key::SAID).unwrap(), key::SAID_SAVED);
    assert!(h.text(key::SAID).unwrap().contains("next message"));
    assert!(!has(&h, key::FIELD), "the field is gone");
    assert!(has(&h, key::REPLACE) && has(&h, key::REMOVE));
    let said = h.node(key::SAID).unwrap();
    assert_eq!(said["props"]["live"], true);
    // The page is the same whatever the key is: no length, no last four, no dots.
    let other = started(
        "save-other",
        Some(&format!("sk-ant-api03-{}", "N".repeat(90))),
    );
    assert_eq!(strip(h.page(), key::SAID), strip(other.page(), key::SAID));
}

/// The page without the node `id`.
fn strip(mut n: Value, id: &str) -> Value {
    if let Some(kids) = n["children"].as_array_mut() {
        kids.retain(|c| c["id"] != id);
        for c in kids.iter_mut() {
            *c = strip(c.take(), id);
        }
    }
    n
}

#[test]
fn a_paste_that_is_not_a_key_is_refused_before_anything_is_sent_and_says_the_next_step() {
    let oat = format!("sk-ant-oat01-{}", "q".repeat(60));
    let cases: [(String, &str); 7] = [
        (String::new(), key::SAID_EMPTY),
        ("   \t \r\n".into(), key::SAID_EMPTY),
        (oat, key::SAID_SIGN_IN),
        ("sk-ant-api".into(), key::SAID_SHAPE),
        ("hello there".into(), key::SAID_SHAPE),
        (
            format!("sk-ant-api03-{} {}", "a".repeat(30), "b".repeat(30)),
            key::SAID_SHAPE,
        ),
        (
            format!("sk-ant-api03-{}", "a".repeat(2100)),
            key::SAID_SHAPE,
        ),
    ];
    for (text, words) in cases {
        let mut h = started("refuse", None);
        h.paste(&text);
        assert_eq!(h.requests("secrets.set"), 0, "nothing is written: {words}");
        assert!(h.vault.writes.is_empty());
        assert_eq!(h.text(key::SAID).unwrap(), words);
        assert_eq!(h.value(), key::NO_KEY);
        assert!(has(&h, key::FIELD), "the field stays, to paste again");
        let low = words.to_lowercase();
        assert!(
            low.contains("paste") || low.contains("make one") || low.contains("copy"),
            "{words}"
        );
    }
    // A non-text submit is an empty paste.
    let mut h = started("refuse-null", None);
    h.event(key::FIELD, "submit", Value::Null);
    assert_eq!(h.text(key::SAID).unwrap(), key::SAID_EMPTY);
}

#[test]
fn a_sign_in_code_is_never_written_whatever_follows_it() {
    for text in [
        format!("sk-ant-oat01-{}", "A".repeat(80)),
        format!("  sk-ant-oat{}", "-x".repeat(40)),
        "sk-ant-oat".to_string(),
    ] {
        let mut h = started("oat", None);
        h.paste(&text);
        assert!(h.vault.writes.is_empty());
        assert_eq!(h.requests("secrets.set"), 0);
        assert_eq!(h.text(key::SAID).unwrap(), key::SAID_SIGN_IN);
        assert!(!serde_json::to_string(&h.page())
            .unwrap()
            .contains(text.trim()));
    }
}

#[test]
fn a_hub_that_refuses_the_write_leaves_the_field_and_says_to_paste_again() {
    let mut h = started("write-fails", None);
    h.vault.mode = Mode::SetFails;
    h.paste(&fake_key());
    assert!(h.vault.writes.is_empty());
    assert_eq!(h.text(key::SAID).unwrap(), key::SAID_SAVE_FAILED);
    assert!(h.text(key::SAID).unwrap().contains("Paste it again"));
    assert_eq!(h.value(), key::NO_KEY, "never says saved");
    assert!(has(&h, key::FIELD));
    // And a hub that works now takes the next paste.
    h.vault.mode = Mode::Allowed;
    h.paste(&fake_key());
    assert_eq!(h.value(), key::KEY_SAVED);
}

#[test]
fn a_hub_that_stops_allowing_during_a_save_is_said_with_the_allow_words() {
    let mut h = started("allow-lost", None);
    h.vault.mode = Mode::NotAllowed;
    h.paste(&fake_key());
    assert_eq!(h.value(), key::NEEDS_OK);
    assert_eq!(h.text(key::LINE).unwrap(), key::LINE_NEEDS_OK);
    assert!(h.node(key::SAID).is_none());
    // Submitting with no field drawn writes nothing.
    let before = h.requests("secrets.set");
    h.paste(&fake_key());
    assert_eq!(h.requests("secrets.set"), before);
}

#[test]
fn an_allow_reaching_the_running_app_makes_it_ask_again_and_it_never_answers_the_card() {
    let mut h = Hub::new("grants");
    h.vault.mode = Mode::NotAllowed;
    h.start();
    assert_eq!(h.value(), key::NEEDS_OK);
    h.vault.mode = Mode::Allowed;
    let before = h.sent.len();
    h.notify("module.grants", json!({"added": ["secrets"]}));
    assert_eq!(h.value(), key::NO_KEY);
    assert!(has(&h, key::FIELD));
    // After the grants notice the app sent a read and nothing about permissions or approval.
    let methods: Vec<&str> = h.sent[before..]
        .iter()
        .filter_map(|m| m["method"].as_str())
        .collect();
    assert!(methods.contains(&"secrets.get"), "{methods:?}");
    for m in &methods {
        assert!(
            matches!(*m, "secrets.get" | "ui.register" | "facts.subscribe"),
            "{m}"
        );
    }
}

#[test]
fn the_page_coming_into_sight_asks_again_and_a_hand_edit_in_hideout_is_seen() {
    let mut h = started("sight", None);
    let reads = h.requests("secrets.get");
    // The user saved a key on Hideout's own Apps page.
    h.vault.value = Some(fake_key());
    h.notify("ui.visibility", json!({"panel": PANEL, "state": "visible"}));
    assert_eq!(h.requests("secrets.get"), reads + 1);
    assert_eq!(h.value(), key::KEY_SAVED);
    // And a removal there.
    h.vault.value = None;
    h.notify("ui.visibility", json!({"panel": PANEL, "state": "visible"}));
    assert_eq!(h.value(), key::NO_KEY);
    // Another page's visibility asks nothing.
    let reads = h.requests("secrets.get");
    h.notify(
        "ui.visibility",
        json!({"panel": "other", "state": "visible"}),
    );
    h.notify("ui.visibility", json!({"panel": PANEL, "state": "hidden"}));
    assert_eq!(h.requests("secrets.get"), reads);
}

#[test]
fn replace_asks_for_a_new_key_and_cancel_puts_the_row_back() {
    let mut h = started("replace", Some(&fake_key()));
    h.click(key::REPLACE);
    let f = h.node(key::FIELD).unwrap();
    assert_eq!(f["props"]["label"], "New API key");
    assert!(has(&h, key::CANCEL));
    assert!(!has(&h, key::REPLACE) && !has(&h, key::REMOVE));
    assert_eq!(h.value(), key::KEY_SAVED);
    h.click(key::CANCEL);
    assert!(!has(&h, key::FIELD) && has(&h, key::REPLACE));
    h.click(key::REPLACE);
    let newer = format!("sk-ant-api03-FAKE-CANARY-{}", "second_key-1".repeat(4));
    h.paste(&newer);
    assert_eq!(h.vault.writes, vec![Some(newer.clone())]);
    assert_eq!(h.value(), key::KEY_SAVED);
    assert_eq!(h.text(key::SAID).unwrap(), key::SAID_REPLACED);
    assert!(!has(&h, key::FIELD));
    // A refusal while replacing keeps the old key and the field.
    h.click(key::REPLACE);
    h.paste("nope");
    assert_eq!(h.text(key::SAID).unwrap(), key::SAID_SHAPE);
    assert!(has(&h, key::FIELD));
    assert_eq!(h.vault.value.as_deref(), Some(newer.as_str()));
}

#[test]
fn remove_asks_first_and_only_the_second_press_removes() {
    let mut h = started("remove", Some(&fake_key()));
    h.click(key::REMOVE);
    assert!(h.vault.writes.is_empty(), "the first press removes nothing");
    assert_eq!(h.text(key::LINE).unwrap(), key::LINE_CONFIRM);
    assert_eq!(h.node(key::LINE).unwrap()["props"]["tone"], "attention");
    assert!(has(&h, key::REMOVE_YES) && has(&h, key::KEEP));
    assert_eq!(
        h.node(key::REMOVE_YES).unwrap()["props"]["label"],
        "Remove key"
    );
    assert_eq!(h.node(key::KEEP).unwrap()["props"]["label"], "Keep key");
    assert!(!has(&h, key::REPLACE));
    h.click(key::KEEP);
    assert!(h.vault.writes.is_empty());
    assert!(has(&h, key::REPLACE) && !has(&h, key::REMOVE_YES));
    assert!(!has(&h, key::LINE));
    h.click(key::REMOVE);
    h.click(key::REMOVE_YES);
    assert_eq!(h.vault.writes, vec![None], "value: null, once");
    assert_eq!(h.value(), key::NO_KEY);
    assert_eq!(h.text(key::SAID).unwrap(), key::SAID_REMOVED);
    assert!(has(&h, key::FIELD));
    assert!(h.vault.value.is_none());
}

#[test]
fn a_remove_the_hub_refuses_keeps_the_key_and_says_what_to_do() {
    let mut h = started("remove-fails", Some(&fake_key()));
    h.vault.mode = Mode::SetFails;
    h.click(key::REMOVE);
    h.click(key::REMOVE_YES);
    assert_eq!(h.value(), key::KEY_SAVED, "never says removed");
    assert_eq!(h.text(key::SAID).unwrap(), key::SAID_REMOVE_FAILED);
    assert!(h.text(key::SAID).unwrap().contains("Press Remove key"));
    assert!(has(&h, key::REMOVE));
}

#[test]
fn a_press_that_is_not_drawn_any_more_changes_nothing() {
    // Remove's yes with no confirm showing, a Keep, a Cancel, a Replace with no key.
    let mut h = started("stale", Some(&fake_key()));
    for node in [key::REMOVE_YES, key::KEEP, key::CANCEL] {
        h.click(node);
        assert!(h.vault.writes.is_empty(), "{node}");
        assert_eq!(h.text(key::SAID).unwrap(), key::SAID_STALE, "{node}");
        assert_eq!(h.value(), key::KEY_SAVED);
        assert!(has(&h, key::REPLACE));
    }
    // A submit while no field is drawn writes nothing.
    h.paste(&fake_key());
    assert_eq!(h.requests("secrets.set"), 0);
    assert_eq!(h.text(key::SAID).unwrap(), key::SAID_STALE);
    // No key: Replace and Remove aren't there to press.
    let mut h = started("stale-none", None);
    for node in [
        key::REPLACE,
        key::REMOVE,
        key::REMOVE_YES,
        key::KEEP,
        key::CANCEL,
    ] {
        h.click(node);
        assert_eq!(h.requests("secrets.set"), 0, "{node}");
        assert_eq!(h.value(), key::NO_KEY);
    }
    // An unknown control of the block.
    h.click("wb-engine-key-nothing");
    assert_eq!(h.requests("secrets.set"), 0);
    // A press while the first answer isn't in: nothing is drawn, nothing is sent.
    let mut h = Hub::new("stale-checking");
    h.hold = true;
    h.start();
    h.click(key::REMOVE_YES);
    h.paste(&fake_key());
    assert_eq!(h.requests("secrets.set"), 0);
    h.release();
    assert!(h.vault.writes.is_empty());
}

#[test]
fn a_second_paste_while_the_first_is_still_being_written_is_not_written_twice() {
    let mut h = started("busy", None);
    h.hold = true;
    h.paste(&fake_key());
    assert_eq!(h.requests("secrets.set"), 1);
    // Hideout has not answered yet: another submit and another press.
    h.paste(&fake_key());
    assert_eq!(h.requests("secrets.set"), 1);
    assert_eq!(h.text(key::SAID).unwrap(), key::SAID_BUSY);
    h.release();
    assert_eq!(h.vault.writes.len(), 1);
    assert_eq!(h.value(), key::KEY_SAVED);
}

#[test]
fn a_read_that_a_later_change_made_old_is_let_go() {
    let mut h = started("old-read", None);
    h.hold = true;
    // A read is in flight (the page came into sight) ...
    h.notify("ui.visibility", json!({"panel": PANEL, "state": "visible"}));
    // ... the user saves a key, and the hub answers the write first.
    h.paste(&fake_key());
    assert_eq!(h.held.len(), 2);
    let write = h.held.remove(1);
    let (id, method, params) = write;
    h.answer(id, &method, &params);
    h.settle();
    assert_eq!(h.value(), key::KEY_SAVED);
    // The old read answers now with what was true before the write: it must not show.
    let (id, method, params) = h.held.remove(0);
    let stored = h.vault.value.take();
    h.answer(id, &method, &params);
    h.vault.value = stored;
    assert_eq!(
        h.value(),
        key::KEY_SAVED,
        "an answer that is old changes nothing"
    );
    h.release();
    assert_eq!(h.value(), key::KEY_SAVED);
}

#[test]
fn anthropic_not_accepting_the_key_has_its_words_and_a_new_key_ends_it() {
    let mut h = started("refused", Some(&fake_key()));
    h.app.key_refused();
    h.settle();
    assert_eq!(h.value(), "Anthropic didn't accept this key");
    assert_eq!(h.node(key::VALUE).unwrap()["props"]["tone"], "attention");
    assert_eq!(h.text(key::LINE).unwrap(), key::LINE_NOT_ACCEPTED);
    assert!(h.text(key::LINE).unwrap().contains("platform.claude.com"));
    assert!(has(&h, key::REPLACE) && has(&h, key::REMOVE));
    h.click(key::REPLACE);
    h.paste(&format!(
        "sk-ant-api03-FAKE-CANARY-{}",
        "third_key-2".repeat(4)
    ));
    assert_eq!(h.value(), key::KEY_SAVED);
    // No key: nothing to refuse.
    let mut h = started("refused-none", None);
    h.app.key_refused();
    h.settle();
    assert_eq!(h.value(), key::NO_KEY);
}

#[test]
fn every_control_is_named_by_its_own_words_and_every_state_passes_the_contract() {
    let mut h = started("contract", Some(&fake_key()));
    let mut pages = vec![h.page()];
    h.click(key::REPLACE);
    pages.push(h.page());
    h.click(key::CANCEL);
    h.click(key::REMOVE);
    pages.push(h.page());
    h.click(key::KEEP);
    h.app.key_refused();
    h.settle();
    pages.push(h.page());
    let h2 = started("contract-none", None);
    pages.push(h2.page());
    for page in pages {
        let panel: hideout_contract::panel::Panel = serde_json::from_value(json!({
            "id": PANEL, "slot": "page", "title": "Workbench", "icon": "chat", "tree": page}))
        .unwrap();
        hideout_contract::panel::validate(&panel, &hideout_contract::panel::LIMITS)
            .unwrap_or_else(|e| panic!("{e:?}"));
        let mut all = Vec::new();
        ids(&page, &mut all);
        let mut sorted = all.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), all.len(), "an id is used twice");
        for id in key_ids(&page) {
            let n = find(&page, &id).unwrap();
            // A button's accessible name is its label; a value's is its label and value.
            if n["type"] == "button" {
                assert!(
                    n["props"]["label"].as_str().is_some_and(|l| !l.is_empty()),
                    "{id}"
                );
                // A press whose button goes away hands the keyboard to a live value that stays.
                if let Some(f) = n["props"]["focus_after"].as_str() {
                    assert!(
                        find(&page, f).is_some_and(|t| t["props"]["live"] == true),
                        "{id}"
                    );
                }
            }
            if n["type"] == "text_input" {
                assert!(n["props"]["label"].as_str().is_some_and(|l| !l.is_empty()));
                assert_eq!(n["props"]["secret"], true);
                assert!(n["props"].get("value").is_none() && n["props"].get("send").is_none());
                assert!(n["props"].get("multiline").is_none());
            }
        }
    }
}

#[test]
fn the_search_note_no_longer_says_nothing_leaves_this_pc() {
    assert_eq!(
        hideout_workbench::long::SEARCH_ON,
        "Claude can search a conversation's folder by what the text means. The search runs on this PC's processor, never the graphics card. What it finds is part of the conversation: it stays on this PC with Claude on this PC, and goes to Anthropic with Claude with your API key."
    );
    assert!(!hideout_workbench::long::SEARCH_ON.contains("nothing leaves"));
}

#[test]
fn the_manifest_declares_the_secret_and_the_call_to_anthropic_and_the_two_gaming_reads() {
    let text = include_str!("../module.toml");
    hideout_contract::module::Module::parse(text, &Default::default()).unwrap();
    let t: toml::Value = toml::from_str(text).unwrap();
    let perms: Vec<&str> = t["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    assert_eq!(
        perms,
        [
            "files",
            "facts.read:gpu.reserved",
            "facts.read:hub.gaming",
            "facts.read:hub.gaming.why",
            "facts.read:hub.gaming.games",
            "local.service:lm-studio",
            "local.service:comfyui",
            "secrets",
            "net.connect:api.anthropic.com:443"
        ]
    );
    let secrets = t["secrets"].as_array().unwrap();
    assert_eq!(secrets.len(), 1, "exactly one name");
    assert_eq!(secrets[0]["name"].as_str(), Some(key::NAME));
    assert_eq!(secrets[0]["label"].as_str(), Some("Claude API key"));
    assert_eq!(
        t["hub"].as_str(),
        Some("1.20"),
        "hub 1.20 since Open copy is a button that opens a child page (contract 1.56); 1.19 since the page marks its cards that ask (#2076); 1.18 before, for New conversation here (#1774)"
    );
}

#[test]
fn the_app_has_no_credential_manager_code_of_its_own() {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut seen = 0;
    for entry in walk(&src) {
        let text = std::fs::read_to_string(&entry).unwrap();
        seen += 1;
        for banned in [
            "CredRead",
            "CredWrite",
            "CredDelete",
            "arete/anthropic",
            "Win32_Security_Credentials",
        ] {
            assert!(!text.contains(banned), "{}: {banned}", entry.display());
        }
    }
    assert!(seen > 10);
    let cargo = include_str!("../Cargo.toml");
    assert!(!cargo.contains("Win32_Security_Credentials"));
}

fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// The canary.

/// Whether `text` holds a needle once the app's own words (which say "sk-ant-api") are removed.
fn leaks(text: &str) -> Option<String> {
    let mut t = text.to_string();
    for own in [key::SAID_SHAPE, key::SAID_SIGN_IN] {
        t = t.replace(own, "");
    }
    // The escaped form of the same words, as they sit inside JSON.
    t = t.replace("it starts with sk-ant-api", "");
    needles().into_iter().find(|n| t.contains(n.as_str()))
}

#[test]
fn the_fake_key_is_only_ever_in_the_one_write() {
    let mut h = Hub::new("canary");
    h.vault.value = None;
    h.start();
    let mut shots: Vec<(String, String)> = Vec::new();
    let mut snap = |h: &Hub, what: &str| {
        shots.push((
            format!("page {what}"),
            serde_json::to_string(&h.page()).unwrap(),
        ));
        shots.push((format!("page text {what}"), format!("{:#}", h.page())));
        shots.push((format!("row {what}"), format!("{:?}", h.app.key_row())));
    };
    snap(&h, "start");
    // Refused pastes (a sign-in code made from the key's own tail, a wrong shape with the key in it).
    h.paste(&fake_key().replace("sk-ant-api", "sk-ant-oat"));
    snap(&h, "signin");
    h.paste(&format!("{} extra", fake_key()));
    snap(&h, "shape");
    h.paste(&format!("{}!", fake_key()));
    snap(&h, "shape2");
    // The save: the hub's write is the one place.
    h.vault.mode = Mode::SetFails;
    h.paste(&fake_key());
    snap(&h, "set failed");
    h.vault.mode = Mode::Allowed;
    h.paste(&fake_key());
    snap(&h, "saved");
    assert_eq!(h.vault.writes, vec![Some(fake_key())]);
    h.click(key::REPLACE);
    snap(&h, "replace");
    h.click(key::CANCEL);
    h.click(key::REMOVE);
    snap(&h, "confirm");
    h.click(key::REMOVE_YES);
    snap(&h, "removed");
    // A hub that stops allowing, and one that is old.
    h.vault.mode = Mode::NotAllowed;
    h.notify("module.grants", json!({"added": []}));
    snap(&h, "not allowed");
    h.vault.mode = Mode::Older;
    h.notify("ui.visibility", json!({"panel": PANEL, "state": "visible"}));
    snap(&h, "older");
    for (what, text) in &shots {
        assert_eq!(leaks(text), None, "{what}");
    }
    // Everything the app sent (the write's value taken out, the write itself counted once).
    let all = serde_json::to_string(&h.sent).unwrap();
    assert_eq!(leaks(&all), None, "the app's messages");
    // Two write calls (the first one the fake hub refused), each the one place.
    assert_eq!(
        h.sent
            .iter()
            .filter(|m| m["params"]["value"] == "[the write]")
            .count(),
        2
    );
    // Every answer to the app's events: refusals carry no pasted text.
    // Logs captured by this test run.
    let log = LOG.get_or_init(Default::default).lock().unwrap().join("\n");
    assert_eq!(leaks(&log), None, "the log: {log}");
    // Files under the data folder.
    for f in walk_all(&h.dir) {
        // A file the store holds open for its own lock can't be read: it holds no text of ours.
        let Ok(bytes) = std::fs::read(&f) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes).to_string();
        assert_eq!(leaks(&text), None, "{}", f.display());
    }
    // Error text from the shape check, and the Debug of what the app holds.
    for text in [
        fake_key(),
        fake_key().replace("sk-ant-api", "sk-ant-oat"),
        format!("{} x", fake_key()),
    ] {
        if let Err(e) = hideout_acp::check_api_key(&text) {
            assert_eq!(leaks(&format!("{e} {e:?}")), None);
        }
    }
    let secret = hideout_acp::Secret::new(fake_key());
    assert_eq!(leaks(&format!("{secret:?}")), None);
    let call = key::Call::Set(secret, key::Op::Save);
    assert_eq!(leaks(&format!("{call:?}")), None);
    assert_eq!(
        leaks(&format!(
            "{:?}",
            hideout_acp::Auth::ApiKey(hideout_acp::Secret::new(fake_key()))
        )),
        None
    );
}

fn walk_all(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(walk_all(&p));
        } else {
            out.push(p);
        }
    }
    out
}

#[test]
fn the_engines_child_environment_has_no_key_even_with_one_in_the_parent_and_the_hub() {
    use hideout_acp::{Auth, ChildEnv};
    use std::ffi::OsString;
    let spec = hideout_acp::claude_agent();
    let dir = scratch("env").join("engine");
    let canary = fake_key();
    let c2 = canary.clone();
    let parent = move |n: &str| match n {
        "ANTHROPIC_API_KEY" | "ANTHROPIC_AUTH_TOKEN" => Some(OsString::from(&c2)),
        "PATH" => Some(OsString::from(r"C:\Windows")),
        _ => None,
    };
    for auth in [
        Auth::None,
        Auth::Route {
            base_url: "http://127.0.0.1:1234".into(),
        },
    ] {
        let e = ChildEnv::build(&spec, Some(dir.clone()), auth, parent.clone()).unwrap();
        assert_eq!(leaks(&format!("{e:?}")), None);
        assert_eq!(leaks(&format!("{:?}", e.names())), None);
        for n in e.names() {
            if let Some(v) = e.get(&n) {
                assert_eq!(leaks(&v.to_string_lossy()), None, "{n}");
            }
        }
    }
    // The app, with a key saved in the hub's store, builds no environment for it in this slice:
    // its start path is unchanged, so the local route's dummy key is all a child can get.
    let h = started("env-app", Some(&canary));
    assert_eq!(h.value(), key::KEY_SAVED);
}

// ---- Review 1805 round.

#[test]
fn a_hub_answer_of_the_wrong_type_is_unknown_never_a_panic_never_no_key() {
    let wrong = [
        json!({"value": 7}),
        json!({"value": true}),
        json!({"value": ["a"]}),
        json!({"value": {"k": 1}}),
        json!({"value": 1.5}),
        json!({}),
        json!("a string result"),
        json!(42),
        json!(true),
        json!(["x"]),
        Value::Null,
    ];
    for (i, raw) in wrong.into_iter().enumerate() {
        let mut h = Hub::new(&format!("wrong-type-{i}"));
        h.vault.raw_get = Some(raw.clone());
        h.start();
        assert_eq!(h.value(), key::CANT_TELL, "{raw}");
        assert_eq!(h.app.key_row().access(), Access::Unreadable);
        assert!(!has(&h, key::FIELD) && !has(&h, key::REPLACE));
        // The page coming into sight with a good answer repairs it.
        h.vault.raw_get = None;
        h.notify("ui.visibility", json!({"panel": PANEL, "state": "visible"}));
        assert_eq!(h.value(), key::NO_KEY);
    }
}

#[test]
fn a_huge_paste_is_refused_fast_and_nothing_of_it_is_echoed() {
    let mut h = started("huge", None);
    let huge = format!("sk-ant-api03-{}", "H".repeat(2 * 1024 * 1024));
    let t = std::time::Instant::now();
    h.paste(&huge);
    assert!(
        t.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        t.elapsed()
    );
    assert_eq!(h.requests("secrets.set"), 0);
    assert!(h.vault.writes.is_empty());
    assert_eq!(h.text(key::SAID).unwrap(), key::SAID_SHAPE);
    assert!(has(&h, key::FIELD));
    let page = serde_json::to_string(&h.page()).unwrap();
    assert!(!page.contains("HHHHHHHH"));
    assert!(page.len() < 64 * 1024, "{}", page.len());
    let sent = serde_json::to_string(&h.sent).unwrap();
    assert!(!sent.contains("HHHHHHHH"));
    // A huge sign-in code and a huge blank paste, too.
    h.paste(&format!("sk-ant-oat01-{}", "H".repeat(1 << 20)));
    assert_eq!(h.text(key::SAID).unwrap(), key::SAID_SIGN_IN);
    h.paste(&" ".repeat(1 << 20));
    assert_eq!(h.text(key::SAID).unwrap(), key::SAID_EMPTY);
    assert_eq!(h.requests("secrets.set"), 0);
}

#[test]
fn a_saved_value_that_is_not_an_api_key_says_so_and_can_be_replaced_or_removed() {
    let oat = format!("sk-ant-oat01-{}", "o".repeat(60));
    let mut h = started("not-api", Some(&oat));
    assert_eq!(h.value(), key::NOT_API_KEY);
    assert_eq!(h.node(key::VALUE).unwrap()["props"]["tone"], "attention");
    assert_eq!(h.text(key::LINE).unwrap(), key::LINE_NOT_API_KEY);
    assert!(!h.app.key_row().has_key(), "never counts as a usable key");
    assert!(has(&h, key::REPLACE) && has(&h, key::REMOVE));
    assert!(!serde_json::to_string(&h.page())
        .unwrap()
        .contains(&oat[..16]));
    h.click(key::REPLACE);
    assert_eq!(h.value(), key::NOT_API_KEY);
    assert_eq!(h.text(key::LINE).unwrap(), key::LINE_REPLACE_NEW);
    h.paste(&fake_key());
    assert_eq!(h.value(), key::KEY_SAVED);
    // Remove works on it too.
    let mut h = started("not-api-remove", Some("whatever"));
    assert_eq!(h.value(), key::NOT_API_KEY);
    h.click(key::REMOVE);
    h.click(key::REMOVE_YES);
    assert_eq!(h.value(), key::NO_KEY);
}

#[test]
fn refusals_are_drawn_in_attention_and_good_answers_stay_quiet() {
    let tone = |h: &Hub| {
        h.node(key::SAID).unwrap()["props"]["tone"]
            .as_str()
            .unwrap()
            .to_string()
    };
    for text in [
        "",
        "  ",
        "nope",
        &format!("sk-ant-oat01-{}", "q".repeat(40)),
    ] {
        let mut h = started("tone", None);
        h.paste(text);
        assert_eq!(tone(&h), "attention", "{text:?}");
    }
    let mut h = started("tone-fail", None);
    h.vault.mode = Mode::SetFails;
    h.paste(&fake_key());
    assert_eq!(tone(&h), "attention");
    h.vault.mode = Mode::Allowed;
    h.paste(&fake_key());
    assert_eq!(tone(&h), "off");
    assert_eq!(
        h.text(key::SAID).unwrap(),
        "Claude with your API key uses your key from your next message."
    );
    h.click(key::REPLACE);
    h.paste(&format!(
        "sk-ant-api03-FAKE-CANARY-{}",
        "again_key-3".repeat(4)
    ));
    assert_eq!(tone(&h), "off");
    h.click(key::REMOVE);
    h.click(key::REMOVE_YES);
    assert_eq!(tone(&h), "off");
}

#[test]
fn the_remove_question_is_live_and_the_value_beside_it_does_not_change() {
    let mut h = started("confirm-live", Some(&fake_key()));
    let before = h.node(key::VALUE).unwrap();
    assert!(h.node(key::LINE).is_none());
    h.click(key::REMOVE);
    let line = h.node(key::LINE).unwrap();
    assert_eq!(line["props"]["live"], true);
    assert_eq!(
        h.node(key::VALUE).unwrap()["props"]["value"],
        before["props"]["value"]
    );
    // Order of the two buttons is as before: Remove key first, Keep key second.
    let row = h.node(key::BUTTONS).unwrap();
    let ids: Vec<&str> = row["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [key::REMOVE_YES, key::KEEP]);
    // Other lines are not live.
    let h = started("not-live", None);
    assert!(h.node(key::LINE).unwrap()["props"].get("live").is_none());
}

#[test]
fn replace_hands_the_keyboard_to_the_value_and_the_allow_line_has_the_restart_step() {
    let h = started("focus", Some(&fake_key()));
    assert_eq!(
        h.node(key::REPLACE).unwrap()["props"]["focus_after"],
        key::VALUE
    );
    assert!(key::LINE_NEEDS_OK
        .ends_with("If this still shows after you pressed Allow, restart Hideout."));
    assert!(key::LINE_NEEDS_OK.contains("Press Allow on the Workbench's card"));
}

#[test]
fn a_refused_key_keeps_its_value_while_confirming_or_replacing() {
    let mut h = started("refused-flow", Some(&fake_key()));
    h.app.key_refused();
    h.settle();
    h.click(key::REMOVE);
    assert_eq!(h.value(), key::NOT_ACCEPTED);
    assert_eq!(h.text(key::LINE).unwrap(), key::LINE_CONFIRM);
    h.click(key::KEEP);
    assert_eq!(h.value(), key::NOT_ACCEPTED);
    h.click(key::REPLACE);
    assert_eq!(h.value(), key::NOT_ACCEPTED);
    assert_eq!(h.text(key::LINE).unwrap(), key::LINE_REPLACE_NEW);
}

#[test]
fn the_sign_in_refusal_says_where_to_make_a_key_and_that_plans_bill_apart() {
    assert!(key::SAID_SIGN_IN.contains("platform.claude.com"));
    assert!(key::SAID_SIGN_IN.contains("bills separately from a Claude plan"));
}

// ---- (#1898) The refusal is remembered across a restart, never with the key.

/// A second app on the same folder, as after a restart; the vault carries over.
fn restart(h: Hub) -> Hub {
    let Hub {
        app, dir, vault, ..
    } = h;
    // The old app lets go of the store's lock first, as a quit does.
    drop(app);
    let store = Store::open(&dir).0;
    let app = Service::new(store, Engine::claude_local(MODEL), "i1");
    let mut h2 = Hub {
        app,
        s: Session::new(io::empty(), Vec::new()),
        vault,
        seen: 0,
        sent: Vec::new(),
        held: Vec::new(),
        hold: false,
        dir,
    };
    h2.start();
    h2
}

fn flag_path(h: &Hub) -> PathBuf {
    h.dir.join(key::FLAG_FILE)
}

#[test]
fn a_refused_key_is_still_refused_after_a_restart() {
    let mut h = started("refused-restart", Some(&fake_key()));
    h.app.key_refused();
    h.settle();
    assert!(flag_path(&h).is_file());
    let h = restart(h);
    assert_eq!(h.value(), key::NOT_ACCEPTED);
    assert_eq!(h.text(key::LINE).unwrap(), key::LINE_NOT_ACCEPTED);
}

#[test]
fn replace_and_remove_clear_the_remembered_refusal() {
    let mut h = started("refused-replace", Some(&fake_key()));
    h.app.key_refused();
    h.settle();
    h.click(key::REPLACE);
    h.paste(&format!(
        "sk-ant-api03-FAKE-CANARY-{}",
        "other_key-2".repeat(4)
    ));
    assert!(!flag_path(&h).exists());
    let h = restart(h);
    assert_eq!(h.value(), key::KEY_SAVED);

    let mut h = started("refused-remove", Some(&fake_key()));
    h.app.key_refused();
    h.settle();
    h.click(key::REMOVE);
    h.click(key::REMOVE_YES);
    assert!(!flag_path(&h).exists());
    let mut h = restart(h);
    assert_eq!(h.value(), key::NO_KEY);
    // A new key after that starts clean.
    h.paste(&fake_key());
    assert_eq!(h.value(), key::KEY_SAVED);
}

#[test]
fn a_remembered_refusal_for_a_key_that_is_gone_is_dropped() {
    let mut h = started("refused-gone", Some(&fake_key()));
    h.app.key_refused();
    h.settle();
    h.vault.value = None;
    let h = restart(h);
    assert_eq!(h.value(), key::NO_KEY);
    assert!(!flag_path(&h).exists());
}

#[test]
fn the_refusal_file_never_holds_key_shaped_text() {
    let mut h = started("refused-canary", Some(&fake_key()));
    h.app.key_refused();
    h.settle();
    let text = std::fs::read_to_string(flag_path(&h)).unwrap();
    assert!(!text.contains("sk-ant"));
    for n in needles() {
        assert!(!text.contains(&n));
    }
    assert!(text.len() < 64, "a flag and nothing else: {text}");
}

#[test]
fn a_damaged_refusal_file_is_ignored() {
    for (i, junk) in [
        &b"{not json"[..],
        b"",
        b"\xff\xfe",
        b"{\"refused\":\"yes\"}",
    ]
    .into_iter()
    .enumerate()
    {
        let h = started(&format!("refused-junk{i}"), Some(&fake_key()));
        std::fs::write(flag_path(&h), junk).unwrap();
        let h = restart(h);
        assert_eq!(h.value(), key::KEY_SAVED);
    }
}
