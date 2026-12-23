//! Chat-only conversations saved by a NEWER Hideout, read here and never written (#2151 item 5,
//! slice 5c), driven through the app: window-free, no model server, no engine, no GPU. The newer
//! file is built from this build's own store with a higher version, a read floor, a column and a
//! table this build doesn't know, and a marker in each. Scratch folders are next to the test
//! binary (never %TEMP%).
//!
//! What must hold (the plan's section 5 tests, workbench side):
//! - The list, each page, the Engines page, a delete press, a copy press and every held control
//!   change no byte and no modified time of the file or its log, and make no new file.
//! - Every state says the plan's words with its tone, and every page's ids are unique.
//! - A deleted conversation is never shown, also when its mark is only in the log.
//! - Nothing is held back that could be read, and nothing is promised that can't be kept: the
//!   original's delete question names its copy when the link can be read, and says a copy may
//!   stay when it can't.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use foxglove_plugin::hideout::Session;
use hideout_acp::model::TurnEnd;
use hideout_converse::store::{DB_FILE, SCHEMA_VERSION};
use hideout_workbench::layer::Health;
use hideout_workbench::layer_page::words as lw;
use hideout_workbench::service::{Engine, Service, PANEL};
use hideout_workbench::store::{Entry, ModelPin, Store, TitleFrom};
use hideout_workbench::transcript as tr;
use serde_json::{json, Value};

const MODEL: &str = "qwen/qwen4-35b-a3b";
/// Text in a message of the newer file, in a table this build doesn't know, and in its log only.
const MSG: &str = "zq-5c-message-9d41e7c2";
const LATER: &str = "zq-5c-later-table-30be8a17";
const HOT: &str = "zq-5c-hot-log-6f2a91d4";

struct World {
    root: PathBuf,
    data: PathBuf,
    den: PathBuf,
    old: PathBuf,
}

fn world(name: &str, on: bool) -> World {
    let exe = std::env::current_exe().unwrap();
    let root = exe.parent().unwrap().join(format!(
        "hideout-workbench-5c-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let (data, den, old) = (root.join("data"), root.join("fox den"), root.join("old"));
    for d in [&data, &den, &old] {
        std::fs::create_dir_all(d).unwrap();
    }
    if on {
        std::fs::write(data.join("workbench.toml"), "chat_only = true\n").unwrap();
    }
    World {
        root,
        data,
        den,
        old,
    }
}

/// The scratch folder goes when the test ends, also when it fails.
impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl World {
    fn layer_dir(&self) -> PathBuf {
        self.data.join("converse")
    }
}

/// A legacy conversation's id, and the ids of the chat-only ones in the newer file.
fn id(n: u8) -> String {
    format!("{n:032x}")
}
fn cid(n: u8) -> String {
    format!("a{n:031x}")
}

fn entry(w: &World, n: u8, title: &str) -> Entry {
    Entry {
        id: id(n),
        title: title.into(),
        title_from: TitleFrom::Message,
        folder: w.den.display().to_string(),
        route: "local".into(),
        engine: "claude-agent".into(),
        engine_version: "0.115.1".into(),
        model: ModelPin {
            pin: Some("default".into()),
            name: "Qwen 27B".into(),
        },
        session: None,
        user_mode: None,
        memory: Default::default(),
        role: None,
        ws: None,
        created: 1,
        last_active: 1_000 + u64::from(n),
    }
}

fn legacy(w: &World, es: &[Entry]) {
    let (mut store, _) = Store::open(&w.data);
    for e in es {
        store.put(e.clone()).unwrap();
        let t = w.data.join("transcripts");
        std::fs::create_dir_all(&t).unwrap();
        let lines = [
            tr::prompt_line("Make hello.txt"),
            tr::opened_line("s1", "new", Some("default")),
            json!({"dir": "in", "kind": "update", "update": {"sessionUpdate": "agent_message_chunk",
                   "content": {"type": "text", "text": "Done."}}}),
            tr::end_line(&TurnEnd::Stopped("end_turn".into())),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(t.join(format!("{}.jsonl", e.id)), text).unwrap();
    }
}

/// The rows of the newer file: a (Alpha, with the marker), b (Beta), c (a copy of the legacy
/// original `orig`), d (a reply cut off), x (deleted in the newer Hideout, rows still there).
fn base_sql(w: &World, orig: &str, version: i64, floor: &str) -> String {
    let (a, b, c, d, x, e) = (cid(1), cid(2), cid(3), cid(4), cid(9), cid(5));
    let den = w.den.display().to_string().replace('\'', "''");
    format!(
        "INSERT INTO conversations VALUES ('{a}', 'standard'), ('{b}', 'history_only'),
                                         ('{c}', 'standard'), ('{d}', 'standard'), ('{x}', 'standard'),
                                         ('{e}', 'standard');
         INSERT INTO conv_meta VALUES
             ('{a}', 'Alpha', '{den}', 'Qwen 27B', 10, 300),
             ('{b}', 'Beta', '{den}', 'Qwen 27B', 20, 200),
             ('{c}', 'Copy of Hello', '{den}', 'Qwen 27B', 30, 250),
             ('{d}', 'Cut one', '{den}', 'Qwen 27B' || char(31) || char(31) || '0:off', 40, 100),
             ('{e}', 'Unanswered', '{den}', 'Qwen 27B', 50, 90);
         INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body) VALUES
             ('{a}', 'node', 0, NULL, 'user', 'hello {MSG}'),
             ('{a}', 'node', 1, 0, 'assistant', 'hi there'),
             ('{b}', 'node', 0, NULL, 'user', 'beta text'),
             ('{b}', 'node', 1, 0, 'assistant', 'beta reply'),
             ('{c}', 'node', 0, NULL, 'user', 'copied'),
             ('{c}', 'node', 1, 0, 'assistant', 'copied reply'),
             ('{d}', 'node', 0, NULL, 'user', 'ask something'),
             ('{d}', 'node', 1, 0, 'assistant', 'a part of the'),
             ('{e}', 'node', 0, NULL, 'user', 'is anyone there'),
             ('{x}', 'node', 0, NULL, 'user', 'deleted text');
         INSERT INTO tombstones (conversation_id, at) VALUES ('{x}', 5);
         INSERT INTO imports VALUES ('{orig}', '{c}', 1700000000, 0);
         ALTER TABLE conv_meta ADD COLUMN colour TEXT;
         UPDATE conv_meta SET colour = 'red';
         CREATE TABLE later_things (v TEXT);
         INSERT INTO later_things VALUES ('{LATER}');
         UPDATE schema_version SET version = {version}, read_floor = {floor};"
    )
}

/// The newer file in the layer's folder, clean (no log).
fn build(w: &World, orig: &str, extra: &str) -> PathBuf {
    build_with(
        w,
        orig,
        SCHEMA_VERSION + 1,
        &SCHEMA_VERSION.to_string(),
        extra,
    )
}

fn build_with(w: &World, orig: &str, version: i64, floor: &str, extra: &str) -> PathBuf {
    let dir = w.layer_dir();
    let sql = format!("{}{extra}", base_sql(w, orig, version, floor));
    hideout_converse::import::run_sql_for_tests(&dir, &sql).unwrap();
    dir
}

/// The newer file as a crash leaves it: what `hot` does is only in the unfinished log.
fn build_hot(w: &World, orig: &str, hot: &str) -> PathBuf {
    let src = w.root.join("src-converse");
    let sql = base_sql(w, orig, SCHEMA_VERSION + 1, &SCHEMA_VERSION.to_string());
    let dir = w.layer_dir();
    hideout_converse::import::hot_log_copy_for_tests(&src, &dir, &sql, hot).unwrap();
    let _ = hideout_converse::store::wipe_files(&src);
    dir
}

fn app(w: &World) -> Service {
    Service::new(Store::open(&w.data).0, Engine::claude_local(MODEL), "i1")
        .with_old_folder(Some(w.old.clone()))
}

fn sent(w: &[u8]) -> Vec<Value> {
    String::from_utf8(w.to_vec())
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn hub(app: &mut Service, msg: Value) -> Vec<Value> {
    let mut s = Session::new(std::io::empty(), Vec::new());
    s.handle_line(&msg.to_string(), app).unwrap();
    app.flush(&mut s).unwrap();
    sent(s.writer_mut())
}

fn call(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params})
}

fn answer_of(out: &[Value]) -> &Value {
    out.iter().find(|m| m["id"] == 7).expect("an answer")
}

fn press(app: &mut Service, id: &str, node: &str, kind: &str, value: Value) -> Vec<Value> {
    hub(
        app,
        call(
            "ui.event",
            json!({"panel": format!("{PANEL}.{id}"), "node": node, "kind": kind, "value": value}),
        ),
    )
}

/// The refusal a press got, as the page's short words.
fn refusal(out: &[Value]) -> String {
    answer_of(out)["error"]["data"]["reason"]
        .as_str()
        .unwrap_or_else(|| panic!("a refusal was expected: {out:?}"))
        .to_string()
}

fn delete_press(app: &mut Service, id: &str) -> Vec<Value> {
    hub(
        app,
        call("ui.child.action", json!({"panel": format!("{PANEL}.{id}")})),
    )
}

fn page(app: &mut Service, id: &str) -> Value {
    let out = hub(
        app,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    assert!(answer_of(&out).get("error").is_none(), "{out:?}");
    answer_of(&out)["result"]["tree"].clone()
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

fn text_of(n: &Value) -> String {
    n["props"]["text"]
        .as_str()
        .or_else(|| n["props"]["value"].as_str())
        .or_else(|| n["props"]["label"].as_str())
        .unwrap_or_default()
        .to_string()
}

fn tone_of(t: &Value, id: &str) -> String {
    find(t, id).unwrap_or_else(|| panic!("{id} missing"))["props"]["tone"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn ids_of(n: &Value, out: &mut BTreeMap<String, usize>) {
    if let Some(id) = n["id"].as_str() {
        *out.entry(id.to_string()).or_default() += 1;
    }
    for c in n["children"].as_array().into_iter().flatten() {
        ids_of(c, out);
    }
}

fn ids_with(tree: &Value, part: &str) -> Vec<String> {
    let mut ids = BTreeMap::new();
    ids_of(tree, &mut ids);
    ids.into_keys().filter(|i| i.contains(part)).collect()
}

fn assert_unique_ids(tree: &Value) {
    let mut ids = BTreeMap::new();
    ids_of(tree, &mut ids);
    let twice: Vec<_> = ids.iter().filter(|(_, n)| **n > 1).collect();
    assert!(twice.is_empty(), "node ids used twice: {twice:?}");
}

fn texts(n: &Value, out: &mut Vec<(String, String)>) {
    for key in ["text", "label", "hint", "value"] {
        if let Some(t) = n["props"][key].as_str() {
            out.push((
                n["id"].as_str().unwrap_or_default().to_string(),
                t.to_string(),
            ));
        }
    }
    for c in n["children"].as_array().into_iter().flatten() {
        texts(c, out);
    }
}

/// None of the plan's banned words, and on a layer page no "Claude" or "memory" either.
fn assert_words(tree: &Value, layer_page: bool) {
    let mut all = Vec::new();
    texts(tree, &mut all);
    for (id, t) in &all {
        let low = t.to_lowercase();
        let mut banned = vec![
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
        ];
        if layer_page {
            banned.extend(["claude", "memory"]);
        }
        for b in banned {
            let hit = low
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| w == b || (b.contains(' ') && low.contains(b)));
            assert!(!hit, "{b:?} in {id}: {t:?}");
        }
    }
}

/// Every file of a folder with its bytes and modified time.
type Snap = Vec<(String, Vec<u8>, Option<SystemTime>)>;

fn snap(dir: &Path) -> Snap {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|n| {
            let p = dir.join(&n);
            (
                n,
                std::fs::read(&p).unwrap(),
                std::fs::metadata(&p).unwrap().modified().ok(),
            )
        })
        .collect()
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// The main file and the log are byte-identical and untouched, and no file was made or removed
/// (the `-shm` index may be new on the hot-log path: it holds no message text).
fn same_but_shm(before: &Snap, after: &Snap) {
    let get = |s: &Snap, suffix: &str| {
        s.iter()
            .find(|(n, ..)| *n == format!("{DB_FILE}{suffix}"))
            .cloned()
    };
    for suffix in ["", "-wal"] {
        assert!(
            get(before, suffix) == get(after, suffix),
            "{DB_FILE}{suffix} changed"
        );
    }
    let keep = |s: &Snap| -> Vec<String> {
        s.iter()
            .map(|(n, ..)| n.clone())
            .filter(|n| !n.ends_with("-shm"))
            .collect()
    };
    assert_eq!(keep(before), keep(after), "a file was made or removed");
    if let Some((_, shm, _)) = after.iter().find(|(n, ..)| n.ends_with("-shm")) {
        for m in [MSG, LATER, HOT] {
            assert!(!contains(shm, m.as_bytes()), "-shm holds message text");
        }
    }
}

/// Every thing a person can do with the newer file's conversations, and a stale press of every
/// control that is held.
fn the_whole_session(a: &mut Service, orig: &str, other: &str) {
    let _ = a.children();
    let _ = a.page_tree();
    for n in [1u8, 2, 3, 4, 5, 9] {
        let c = cid(n);
        let _ = hub(
            a,
            call("ui.child.open", json!({"panel": format!("{PANEL}.{c}")})),
        );
    }
    let _ = page(a, orig);
    for n in [1u8, 3] {
        let c = cid(n);
        // Delete is refused.
        assert_eq!(refusal(&delete_press(a, &c)), lw::REFUSE_DELETE);
        // Send, Saving, the first-run line, Stop and Retry are refused.
        assert_eq!(
            refusal(&press(a, &c, "wb-composer", "submit", json!("hi"))),
            lw::REFUSE_SEND
        );
        for (node, kind, value) in [
            ("wb-saving", "change", json!("Private")),
            ("wb-saving-intro-got-it", "click", json!(null)),
            ("wb-saving-intro-change", "click", json!(null)),
            ("wb-stop", "click", json!(null)),
            ("t0-retry", "click", json!(null)),
        ] {
            assert_eq!(
                refusal(&press(a, &c, node, kind, value)),
                lw::REFUSE_SEND,
                "{node}"
            );
        }
    }
    // A stale Copy to chat only, on an original that has no copy.
    let out = press(a, other, "wb-copy", "click", json!(null));
    assert_eq!(refusal(&out), lw::REFUSE_COPY);
    // A press of Copy on the original that has one says it is copied.
    let _ = press(a, orig, "wb-copy", "click", json!(null));
    let _ = a.page_tree();
    let _ = a.children();
}

fn row_of(a: &Service, id: &str) -> Option<hideout_contract::messages::ChildRow> {
    a.children()
        .groups
        .into_iter()
        .flat_map(|g| g.rows)
        .find(|r| r.id == id)
}

fn engines_line(a: &Service, id: &str) -> (String, String) {
    let t = a.page_tree();
    let n = find(&t, id).unwrap_or_else(|| panic!("{id} missing on the Workbench page"));
    (
        text_of(n),
        n["props"]["tone"].as_str().unwrap_or_default().to_string(),
    )
}

// ---------------------------------------------------------------------------------------------

#[test]
fn a_newer_file_is_listed_and_opened_to_read_and_every_other_control_is_held() {
    let w = world("main", true);
    let (orig, other) = (entry(&w, 1, "Hello"), entry(&w, 2, "Second"));
    legacy(&w, &[orig.clone(), other.clone()]);
    build(&w, &orig.id, "");
    let before = snap(&w.layer_dir());
    let mut a = app(&w);
    assert_eq!(a.layer().health(), Health::ReadOnly);

    // The list: four conversations, the deleted one is not there, none has a trash can.
    let (ia, ib, ic, id_, ix) = (cid(1), cid(2), cid(3), cid(4), cid(9));
    for n in [&ia, &ib, &ic, &id_, &cid(5)] {
        assert!(a.layer().has(n), "{n}");
        let row = row_of(&a, n).unwrap();
        assert!(row.action.is_none(), "{n} has a delete action");
    }
    assert!(!a.layer().has(&ix));
    assert!(row_of(&a, &ix).is_none(), "a deleted conversation is shown");
    assert_eq!(
        row_of(&a, &ia).unwrap().said.as_deref(),
        Some(lw::ROW_NOTE_RO)
    );
    assert_eq!(
        row_of(&a, &ic).unwrap().said.as_deref(),
        Some(lw::ROW_COPY_RO)
    );
    assert_eq!(lw::ROW_NOTE_RO, "Chat only \u{b7} read only");
    assert_eq!(lw::ROW_COPY_RO, "Chat-only copy \u{b7} read only");

    // A page: the messages, the page line, and none of the held controls.
    let t = page(&mut a, &ia);
    assert_unique_ids(&t);
    assert_words(&t, true);
    assert!(text_of(find(&t, "t0-you").unwrap()).contains(MSG));
    assert_eq!(text_of(find(&t, "t0-0").unwrap()), "hi there");
    let line = find(&t, "wb-newer-line").unwrap();
    assert_eq!(text_of(line), lw::NEWER_LINE);
    assert_eq!(tone_of(&t, "wb-newer-line"), "attention");
    assert!(
        line["props"].get("live").is_none_or(|v| v == &json!(false)),
        "not live on the first draw"
    );
    for held in [
        "wb-route-note",
        "wb-saving",
        "wb-saving-help",
        "wb-saving-said",
        "wb-saving-unknown",
        "wb-saving-intro",
        "wb-saving-drive",
        "wb-context",
        "wb-copy-continue",
        "wb-chatonly-off",
        "wb-stop",
        "wb-copy",
    ] {
        assert!(find(&t, held).is_none(), "{held} is drawn");
    }
    assert!(ids_with(&t, "retry").is_empty());
    let composer = find(&t, "wb-composer").unwrap();
    assert_eq!(composer["props"]["hint"], json!(lw::NEWER_HINT));
    assert!(composer["props"].get("send").is_none());

    // The copy: its line, Open original, and the same holds.
    let t = page(&mut a, &ic);
    assert_unique_ids(&t);
    assert_words(&t, true);
    assert!(text_of(find(&t, "wb-copy-of").unwrap()).contains("still in the list"));
    assert_eq!(
        find(&t, "wb-copy-original").unwrap()["props"]["opens"],
        json!(format!("child:{}", orig.id))
    );
    assert!(find(&t, "wb-copy-continue").is_none());
    assert_eq!(text_of(find(&t, "wb-newer-line").unwrap()), lw::NEWER_LINE);

    // A reply that was cut: its first sentences, with no Retry.
    let t = page(&mut a, &id_);
    assert_unique_ids(&t);
    assert_eq!(text_of(find(&t, "t0-incomplete").unwrap()), lw::CUT_OFF_RO);
    assert_eq!(tone_of(&t, "t0-incomplete"), "attention");
    assert!(ids_with(&t, "retry").is_empty());
    assert!(!lw::CUT_OFF_RO.contains("Retry"));

    // A message with no reply and no kept cut says so, once, with no Retry and not live.
    let t = page(&mut a, &cid(5));
    assert_unique_ids(&t);
    assert_eq!(text_of(find(&t, "t0-incomplete").unwrap()), lw::NO_REPLY_RO);
    assert_eq!(tone_of(&t, "t0-incomplete"), "attention");
    assert!(find(&t, "t0-incomplete").unwrap()["props"]
        .get("live")
        .is_none());
    assert!(ids_with(&t, "retry").is_empty());
    // A page that ends on a reply says none of it.
    assert!(ids_with(&page(&mut a, &ia), "incomplete").is_empty());

    // The original: it says it has a copy, opens it, and cannot make another.
    let t = page(&mut a, &orig.id);
    assert_unique_ids(&t);
    assert!(text_of(find(&t, "wb-copied").unwrap()).starts_with("A chat-only copy of this"));
    assert_eq!(
        find(&t, "wb-copy-open").unwrap()["props"]["opens"],
        json!(format!("child:{ic}"))
    );
    assert!(find(&t, "wb-copy").is_none());
    assert_eq!(
        row_of(&a, &orig.id).unwrap().said.as_deref(),
        Some(lw::ROW_HAS_COPY)
    );
    // The original with no copy shows no button either.
    let t = page(&mut a, &other.id);
    assert!(find(&t, "wb-copy").is_none() && find(&t, "wb-copied").is_none());

    // The original's delete question names its copy now (the link can be read).
    let ask = row_of(&a, &orig.id).unwrap().action.unwrap().ask;
    assert!(ask.contains("Its chat-only copy and the files"), "{ask}");
    assert!(ask.len() <= 240, "{} bytes", ask.len());
    let ask = row_of(&a, &other.id).unwrap().action.unwrap().ask;
    assert!(ask.contains("stay as they are"), "{ask}");
    assert!(!ask.contains("chat-only copy"), "{ask}");

    the_whole_session(&mut a, &orig.id, &other.id);
    drop(a);
    same_but_shm(&before, &snap(&w.layer_dir()));
    assert_eq!(before, snap(&w.layer_dir()), "no byte, no time, no file");
    let _ = std::fs::remove_dir_all(&w.root);
    let _ = ib;
}

#[test]
fn engines_names_what_it_can_read_what_is_owed_and_what_is_left_out() {
    let w = world("engines", true);
    let orig = entry(&w, 1, "Hello");
    legacy(&w, std::slice::from_ref(&orig));
    // One deleted conversation is owed (x); a row whose title can't be read is left out.
    build(
        &w,
        &orig.id,
        "INSERT INTO conversations VALUES ('zz', 'standard');
         INSERT INTO conv_meta (conversation_id, title, folder, model, created_at, updated_at)
             VALUES ('zz', x'ff00', NULL, NULL, 1, 1);",
    );
    let before = snap(&w.layer_dir());
    let a = app(&w);
    assert_eq!(a.layer().health(), Health::ReadOnly);
    let (help, tone) = engines_line(&a, "wb-engine-chatonly-help");
    assert_eq!(help, lw::READ_ONLY_HELP);
    assert_eq!(tone, "attention");
    let (owed, tone) = engines_line(&a, "wb-engine-chatonly-owed");
    assert_eq!(owed, lw::owed_newer(1));
    assert!(owed.starts_with("A chat-only conversation deleted in a newer version of Hideout"));
    assert_eq!(tone, "off");
    let (left, tone) = engines_line(&a, "wb-engine-chatonly-left");
    assert_eq!(left, lw::LEFT_OUT);
    assert_eq!(tone, "off");
    // The toggle is still the switch, and the page has no Try again.
    let t = a.page_tree();
    assert_unique_ids(&t);
    assert_words(&t, false);
    assert!(ids_with(&t, "-again").is_empty() && ids_with(&t, "wb-owed-").is_empty());
    assert!(find(&t, "wb-engine-chatonly").is_some());
    drop(a);
    assert_eq!(before, snap(&w.layer_dir()));

    // Two owed: the number is said. None left out: no line.
    let w2 = world("engines2", true);
    legacy(&w2, std::slice::from_ref(&orig));
    build(
        &w2,
        &orig.id,
        &format!(
            "INSERT INTO tombstones (conversation_id, at) VALUES ('{}', 6);",
            cid(2)
        ),
    );
    let a = app(&w2);
    assert_eq!(
        engines_line(&a, "wb-engine-chatonly-owed").0,
        lw::owed_newer(2)
    );
    assert!(lw::owed_newer(2).starts_with("2 chat-only conversations deleted in a newer version"));
    assert!(find(&a.page_tree(), "wb-engine-chatonly-left").is_none());
    assert_eq!(a.layer().newer_facts().owed, 2);
    drop(a);
    let _ = std::fs::remove_dir_all(&w.root);
    let _ = std::fs::remove_dir_all(&w2.root);
}

#[test]
fn a_log_only_newer_file_is_read_with_its_log_and_a_log_only_delete_hides_it() {
    let w = world("hot", true);
    let (orig, other) = (entry(&w, 1, "Hello"), entry(&w, 2, "Second"));
    legacy(&w, &[orig.clone(), other.clone()]);
    // In the log only: a message in Alpha, and Beta deleted.
    build_hot(
        &w,
        &orig.id,
        &format!(
            "INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                 VALUES ('{}', 'node', 2, 1, 'user', '{HOT}');
             INSERT INTO tombstones (conversation_id, at) VALUES ('{}', 9);",
            cid(1),
            cid(2)
        ),
    );
    let before = snap(&w.layer_dir());
    assert!(
        before
            .iter()
            .any(|(n, b, _)| n.ends_with("-wal") && !b.is_empty()),
        "the fixture has a log with data"
    );
    let mut a = app(&w);
    assert_eq!(a.layer().health(), Health::ReadOnly);
    assert!(a.layer().has(&cid(1)));
    assert!(!a.layer().has(&cid(2)), "deleted in the log only: hidden");
    assert!(row_of(&a, &cid(2)).is_none());
    let t = page(&mut a, &cid(1));
    assert!(
        text_of(find(&t, "t1-you").unwrap()).contains(HOT),
        "the log's message"
    );
    the_whole_session(&mut a, &orig.id, &other.id);
    // The deleted one can't be opened by its id either.
    let out = hub(
        &mut a,
        call(
            "ui.child.open",
            json!({"panel": format!("{PANEL}.{}", cid(2))}),
        ),
    );
    assert!(answer_of(&out).get("error").is_some(), "{out:?}");
    drop(a);
    same_but_shm(&before, &snap(&w.layer_dir()));
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_newer_file_that_cant_be_read_now_says_so_and_changes_nothing() {
    let w = world("busy", true);
    let (orig, other) = (entry(&w, 1, "Hello"), entry(&w, 2, "Second"));
    legacy(&w, &[orig.clone(), other.clone()]);
    build(&w, &orig.id, "");
    // A rollback journal waits to be replayed (the newer Hideout was cut off): a read-only reader
    // can't replay it, so nothing is shown, and the file is left as it is.
    std::fs::write(
        w.layer_dir().join(format!("{DB_FILE}-journal")),
        b"an unfinished journal",
    )
    .unwrap();
    let before = snap(&w.layer_dir());
    let mut a = app(&w);
    assert_eq!(a.layer().health(), Health::NewerUnreadable);
    assert!(a.layer().rows().is_empty(), "nothing is shown");
    let (help, tone) = engines_line(&a, "wb-engine-chatonly-help");
    assert_eq!(help, lw::UNREADABLE_NOW);
    assert_eq!(tone, "attention");
    assert!(find(&a.page_tree(), "wb-engine-chatonly-owed").is_none());
    // Nothing can be copied into it, and the original's question says a copy may stay.
    let t = page(&mut a, &orig.id);
    assert!(find(&t, "wb-copy").is_none() && find(&t, "wb-copied").is_none());
    let ask = row_of(&a, &orig.id).unwrap().action.unwrap().ask;
    assert!(
        ask.ends_with("A chat-only copy, if it has one, stays."),
        "{ask}"
    );
    assert!(ask.len() <= 240, "{} bytes", ask.len());
    let out = press(&mut a, &other.id, "wb-copy", "click", json!(null));
    assert_eq!(refusal(&out), lw::REFUSE_COPY);
    let t = page(&mut a, &other.id);
    assert_eq!(
        text_of(find(&t, "wb-copy-said").unwrap()),
        lw::copy_unavailable_ro("Second", true)
    );
    assert_eq!(tone_of(&t, "wb-copy-said"), "attention");
    // New conversations stay files-and-commands.
    let d = a.draft_tree(Some(&w.den.display().to_string()));
    assert!(find(&d, "wb-saving").is_none());
    drop(a);
    assert_eq!(before, snap(&w.layer_dir()));
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_floor_above_ours_is_refused_as_before_and_the_original_says_a_copy_may_stay() {
    let w = world("floor", true);
    let orig = entry(&w, 1, "Hello");
    legacy(&w, std::slice::from_ref(&orig));
    build_with(
        &w,
        &orig.id,
        SCHEMA_VERSION + 1,
        &(SCHEMA_VERSION + 1).to_string(),
        "",
    );
    let before = snap(&w.layer_dir());
    let mut a = app(&w);
    assert_eq!(a.layer().health(), Health::Newer);
    assert!(a.layer().rows().is_empty());
    let (help, tone) = engines_line(&a, "wb-engine-chatonly-help");
    assert_eq!(help, lw::NEWER);
    assert_eq!(tone, "attention");
    assert!(find(&a.page_tree(), "wb-engine-chatonly-owed").is_none());
    let ask = row_of(&a, &orig.id).unwrap().action.unwrap().ask;
    assert!(
        ask.ends_with("A chat-only copy, if it has one, stays."),
        "{ask}"
    );
    let t = page(&mut a, &orig.id);
    assert!(find(&t, "wb-copy").is_none());
    drop(a);
    assert_eq!(before, snap(&w.layer_dir()));
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_page_with_parts_this_version_cant_show_says_so_and_the_others_open() {
    let w = world("parts", true);
    let orig = entry(&w, 1, "Hello");
    legacy(&w, std::slice::from_ref(&orig));
    build(
        &w,
        &orig.id,
        &format!(
            "INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                 VALUES ('{}', 'redaction', 2, 1, 'user', 'x');",
            cid(2)
        ),
    );
    let before = snap(&w.layer_dir());
    let mut a = app(&w);
    assert_eq!(a.layer().health(), Health::ReadOnly);
    // Beta is listed (the list reads its messages by their known kind) and its page says why not.
    assert!(a.layer().has(&cid(2)));
    let t = page(&mut a, &cid(2));
    assert_unique_ids(&t);
    assert_words(&t, true);
    assert_eq!(text_of(find(&t, "wb-newer-cant").unwrap()), lw::PAGE_CANT);
    assert_eq!(tone_of(&t, "wb-newer-cant"), "attention");
    assert!(find(&t, "wb-composer").is_none());
    // The others open.
    let t = page(&mut a, &cid(1));
    assert!(find(&t, "t0-you").is_some());
    drop(a);
    assert_eq!(before, snap(&w.layer_dir()));
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn the_switch_off_still_lists_and_opens_to_read_and_says_nothing_untrue() {
    let w = world("off", false);
    let orig = entry(&w, 1, "Hello");
    legacy(&w, std::slice::from_ref(&orig));
    build(&w, &orig.id, "");
    let before = snap(&w.layer_dir());
    let mut a = app(&w);
    assert_eq!(a.layer().health(), Health::ReadOnly);
    assert!(row_of(&a, &cid(1)).is_some());
    let t = page(&mut a, &cid(1));
    assert_unique_ids(&t);
    // The switch's own page line says you can delete: this one is not drawn.
    assert!(find(&t, "wb-chatonly-off").is_none());
    assert_eq!(text_of(find(&t, "wb-newer-line").unwrap()), lw::NEWER_LINE);
    let composer = find(&t, "wb-composer").unwrap();
    assert_eq!(composer["props"]["hint"], json!(lw::NEWER_HINT));
    assert!(composer["props"].get("send").is_none());
    let engines = a.page_tree();
    assert_eq!(
        text_of(find(&engines, "wb-engine-chatonly-help").unwrap()),
        lw::READ_ONLY_HELP
    );
    assert_eq!(
        find(&engines, "wb-engine-chatonly").unwrap()["props"]["value"],
        json!(false)
    );
    drop(a);
    assert_eq!(before, snap(&w.layer_dir()));
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn new_conversations_stay_files_and_commands_beside_a_newer_file() {
    let w = world("new", true);
    let orig = entry(&w, 1, "Hello");
    legacy(&w, std::slice::from_ref(&orig));
    build(&w, &orig.id, "");
    let before = snap(&w.layer_dir());
    let a = app(&w);
    let d = a.draft_tree(Some(&w.den.display().to_string()));
    assert_unique_ids(&d);
    for held in [
        "wb-saving",
        "wb-saving-help",
        "wb-saving-intro",
        "wb-route-note",
    ] {
        assert!(
            find(&d, held).is_none(),
            "{held} on a new conversation's page"
        );
    }
    drop(a);
    assert_eq!(before, snap(&w.layer_dir()));
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn deleting_the_original_never_touches_the_newer_file() {
    let w = world("orig-delete", true);
    let orig = entry(&w, 1, "Hello");
    legacy(&w, std::slice::from_ref(&orig));
    build(&w, &orig.id, "");
    let before = snap(&w.layer_dir());
    let mut a = app(&w);
    let out = delete_press(&mut a, &orig.id);
    assert!(answer_of(&out).get("error").is_none(), "{out:?}");
    assert!(a.store().get(&orig.id).is_none());
    drop(a);
    assert_eq!(before, snap(&w.layer_dir()));
    // The copy is still there to read, and a Hideout that starts again says its original has
    // been deleted.
    let mut b = app(&w);
    let t = page(&mut b, &cid(3));
    assert!(text_of(find(&t, "wb-copy-of").unwrap()).contains("has since been deleted"));
    assert!(find(&t, "wb-copy-original").is_none());
    drop(b);
    assert_eq!(before, snap(&w.layer_dir()));
    let _ = std::fs::remove_dir_all(&w.root);
}

// ---------------------------------------------------------------------------------------------
// What the review asked for.

#[cfg(windows)]
fn hold_log(w: &World) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(w.layer_dir().join(format!("{DB_FILE}-wal")))
        .unwrap()
}

/// A held log stops the version peek first; the file's own version row still says it is a newer
/// Hideout's, so the page says it can't be read right now (not that it is broken).
#[cfg(windows)]
#[test]
fn a_held_log_on_a_newer_file_says_it_cant_be_read_now() {
    let w = world("held-log", true);
    let orig = entry(&w, 1, "Hello");
    legacy(&w, std::slice::from_ref(&orig));
    build_hot(
        &w,
        &orig.id,
        &format!(
            "INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                 VALUES ('{}', 'node', 2, 1, 'user', '{HOT}');",
            cid(1)
        ),
    );
    let before = snap(&w.layer_dir());
    let held = hold_log(&w);
    let a = app(&w);
    assert_eq!(a.layer().health(), Health::NewerUnreadable);
    let (help, tone) = engines_line(&a, "wb-engine-chatonly-help");
    assert_eq!(help, lw::UNREADABLE_NOW);
    assert_eq!(tone, "attention");
    drop(a);
    drop(held);
    assert_eq!(before, snap(&w.layer_dir()));
}

/// A lock that comes and goes while the app runs: the page says it can't be read right now,
/// keeps the list, and opens when the lock is gone.
#[cfg(windows)]
#[test]
fn a_page_opened_while_the_log_is_held_says_so_and_opens_when_it_is_free() {
    let w = world("busy-page", true);
    let orig = entry(&w, 1, "Hello");
    legacy(&w, std::slice::from_ref(&orig));
    build_hot(
        &w,
        &orig.id,
        &format!(
            "INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                 VALUES ('{}', 'node', 2, 1, 'user', '{HOT}');",
            cid(1)
        ),
    );
    let before = snap(&w.layer_dir());
    let mut a = app(&w);
    assert_eq!(a.layer().health(), Health::ReadOnly);
    let held = hold_log(&w);
    let t = page(&mut a, &cid(1));
    assert_unique_ids(&t);
    assert_eq!(
        text_of(find(&t, "wb-newer-cant").unwrap()),
        lw::UNREADABLE_NOW
    );
    assert!(find(&t, "t0-you").is_none());
    // The list was kept through the lock.
    assert!(a.layer().is_read_only() && a.layer().has(&cid(2)));
    drop(held);
    let t = page(&mut a, &cid(1));
    assert!(find(&t, "wb-newer-cant").is_none());
    assert!(text_of(find(&t, "t1-you").unwrap()).contains(HOT));
    drop(a);
    same_but_shm(&before, &snap(&w.layer_dir()));
}

/// The newer Hideout deleted a conversation, and added another, after the list was read: the
/// page that is opened for the deleted one is gone (its tabs close, the list is read again), and
/// the new one is there without a restart.
#[test]
fn a_page_opened_after_the_newer_hideout_deleted_it_is_gone_and_the_list_is_read_again() {
    let w = world("deleted-after", true);
    let orig = entry(&w, 1, "Hello");
    legacy(&w, std::slice::from_ref(&orig));
    build(&w, &orig.id, "");
    let mut a = app(&w);
    assert!(a.layer().has(&cid(2)) && !a.layer().has(&cid(6)));
    hideout_converse::import::edit_file_for_tests(
        &w.layer_dir(),
        &format!(
            "INSERT INTO tombstones (conversation_id, at) VALUES ('{}', 9);
             INSERT INTO conversations VALUES ('{}', 'standard');
             INSERT INTO conv_meta (conversation_id, title, folder, model, created_at, updated_at)
                 VALUES ('{}', 'Brand new', '', 'Qwen 27B', 60, 400);
             INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                 VALUES ('{}', 'node', 0, NULL, 'user', 'new one');",
            cid(2),
            cid(6),
            cid(6),
            cid(6)
        ),
    )
    .unwrap();
    let before = snap(&w.layer_dir());
    let out = hub(
        &mut a,
        call(
            "ui.child.open",
            json!({"panel": format!("{PANEL}.{}", cid(2))}),
        ),
    );
    assert!(answer_of(&out).get("error").is_some(), "{out:?}");
    assert!(
        out.iter().any(|m| m["method"] == "ui.child.gone"
            && m["params"]["panel"] == format!("{PANEL}.{}", cid(2))),
        "its tabs are told: {out:?}"
    );
    assert!(!a.layer().has(&cid(2)));
    assert!(row_of(&a, &cid(2)).is_none());
    assert!(row_of(&a, &cid(6)).is_some(), "the new one is listed");
    assert_eq!(a.layer().newer_facts().owed, 2);
    drop(a);
    assert_eq!(before, snap(&w.layer_dir()));
}

/// A copy whose link can't be read is drawn as an ordinary conversation, so Engines says so and
/// no original's question promises that it has no copy.
#[test]
fn a_link_that_cant_be_read_is_said_and_makes_the_questions_say_a_copy_may_stay() {
    let w = world("links-left", true);
    let (orig, other) = (entry(&w, 1, "Hello"), entry(&w, 2, "Second"));
    legacy(&w, &[orig.clone(), other.clone()]);
    build(
        &w,
        &orig.id,
        &format!(
            "INSERT INTO imports VALUES ('{}', '{}', 5, 'x');",
            id(77),
            cid(2)
        ),
    );
    let before = snap(&w.layer_dir());
    let mut a = app(&w);
    assert_eq!(a.layer().health(), Health::ReadOnly);
    assert!(a.layer().links_unread());
    assert_eq!(a.layer().newer_facts().links_left_out, 1);
    assert_eq!(a.layer().newer_facts().left_out, 0);
    let (line, tone) = engines_line(&a, "wb-engine-chatonly-left-links");
    assert_eq!(line, lw::LEFT_OUT_LINKS);
    assert_eq!(tone, "off");
    assert!(find(&a.page_tree(), "wb-engine-chatonly-left").is_none());
    // The original whose copy is read names it; the other may have one nobody can see.
    let ask = row_of(&a, &orig.id).unwrap().action.unwrap().ask;
    assert!(ask.contains("Its chat-only copy and the files"), "{ask}");
    let ask = row_of(&a, &other.id).unwrap().action.unwrap().ask;
    assert!(
        ask.ends_with("A chat-only copy, if it has one, stays."),
        "{ask}"
    );
    let t = page(&mut a, &other.id);
    assert!(find(&t, "wb-copy").is_none());
    drop(a);
    assert_eq!(before, snap(&w.layer_dir()));
}

/// The stale Copy press on an original names the copies, not the conversation.
#[test]
fn the_copy_refusal_on_an_original_names_the_copies() {
    let w = world("copy-words", true);
    let (orig, other) = (entry(&w, 1, "Hello"), entry(&w, 2, "Second"));
    legacy(&w, &[orig.clone(), other.clone()]);
    build(&w, &orig.id, "");
    let mut a = app(&w);
    let out = press(&mut a, &other.id, "wb-copy", "click", json!(null));
    assert_eq!(
        refusal(&out),
        "A newer Hideout saved the copies. Update it to copy."
    );
    drop(a);
}

// ---------------------------------------------------------------------------------------------
// Second-round review.

fn edit(w: &World, sql: &str) {
    hideout_converse::import::edit_file_for_tests(&w.layer_dir(), sql).unwrap();
}

/// A page that was opened, then the newer Hideout deletes that conversation, then ANOTHER page is
/// opened: the deleted one is not brought back by the open pages (rows), is not counted as both
/// listed and owed, and its tabs are told.
#[test]
fn a_deleted_conversation_whose_page_was_open_is_gone_from_rows_when_another_page_opens() {
    let w = world("deleted-open", true);
    let orig = entry(&w, 1, "Hello");
    legacy(&w, std::slice::from_ref(&orig));
    build(&w, &orig.id, "");
    let mut a = app(&w);
    let _ = page(&mut a, &cid(2));
    assert!(row_of(&a, &cid(2)).is_some() && a.layer().has(&cid(2)));
    edit(
        &w,
        &format!(
            "INSERT INTO tombstones (conversation_id, at) VALUES ('{}', 9);",
            cid(2)
        ),
    );
    let before = snap(&w.layer_dir());
    // Open B (cid 1).
    let out = hub(
        &mut a,
        call(
            "ui.child.open",
            json!({"panel": format!("{PANEL}.{}", cid(1))}),
        ),
    );
    assert!(answer_of(&out).get("error").is_none(), "{out:?}");
    assert!(
        out.iter().any(|m| m["method"] == "ui.child.gone"
            && m["params"]["panel"] == format!("{PANEL}.{}", cid(2))),
        "A's tabs are told: {out:?}"
    );
    assert!(!a.layer().has(&cid(2)), "not listed, not open");
    assert!(row_of(&a, &cid(2)).is_none(), "not brought back by rows()");
    assert!(
        a.layer().rows().iter().all(|r| r.id != cid(2)),
        "{:?}",
        a.layer().rows()
    );
    assert_eq!(a.layer().newer_facts().owed, 2, "owed: x and A");
    drop(a);
    assert_eq!(before, snap(&w.layer_dir()));
}

/// The newer file's floor goes above ours after the first read: the refresh adopts that (the
/// refused words), shows nothing, and closes the open pages; a mere lock would have kept the list.
#[test]
fn a_floor_raised_after_the_first_read_is_adopted_not_kept_as_read_only() {
    let w = world("floor-later", true);
    let orig = entry(&w, 1, "Hello");
    legacy(&w, std::slice::from_ref(&orig));
    build(&w, &orig.id, "");
    let mut a = app(&w);
    assert_eq!(a.layer().health(), Health::ReadOnly);
    let _ = page(&mut a, &cid(2));
    edit(
        &w,
        &format!(
            "UPDATE schema_version SET read_floor = {};",
            SCHEMA_VERSION + 1
        ),
    );
    let before = snap(&w.layer_dir());
    let out = hub(
        &mut a,
        call(
            "ui.child.open",
            json!({"panel": format!("{PANEL}.{}", cid(1))}),
        ),
    );
    // The conversation being opened exists: it can't be shown now, which is not "It's gone".
    assert!(answer_of(&out).get("error").is_none(), "{out:?}");
    let tree = &answer_of(&out)["result"]["tree"];
    assert_eq!(text_of(find(tree, "wb-newer-cant").unwrap()), lw::PAGE_CANT);
    assert!(!out
        .iter()
        .any(|m| m["method"] == "ui.child.gone"
            && m["params"]["panel"] == format!("{PANEL}.{}", cid(1))));
    assert_eq!(a.layer().health(), Health::Newer);
    assert!(
        a.layer().rows().is_empty(),
        "nothing is shown: {:?}",
        a.layer().rows()
    );
    assert!(
        out.iter().any(|m| m["method"] == "ui.child.gone"
            && m["params"]["panel"] == format!("{PANEL}.{}", cid(2))),
        "the open page closes: {out:?}"
    );
    let (help, tone) = engines_line(&a, "wb-engine-chatonly-help");
    assert_eq!(help, lw::NEWER);
    assert_eq!(tone, "attention");
    drop(a);
    assert_eq!(before, snap(&w.layer_dir()));
}

/// A version bump that lives only in a held log: the main file reads as ours, the log can't be
/// opened. That is "can't be read right now", not "broken". A file that fails to read with no
/// log held is still broken.
#[cfg(windows)]
#[test]
fn a_held_log_with_the_bump_only_in_the_log_is_unreadable_now_not_broken() {
    let w = world("log-bump", true);
    let orig = entry(&w, 1, "Hello");
    legacy(&w, std::slice::from_ref(&orig));
    let src = w.root.join("src-converse");
    hideout_converse::import::hot_log_copy_for_tests(
        &src,
        &w.layer_dir(),
        &base_sql(&w, &orig.id, SCHEMA_VERSION, &SCHEMA_VERSION.to_string()),
        &format!(
            "UPDATE schema_version SET version = {};",
            SCHEMA_VERSION + 1
        ),
    )
    .unwrap();
    let _ = hideout_converse::store::wipe_files(&src);
    let before = snap(&w.layer_dir());
    let held = hold_log(&w);
    let a = app(&w);
    assert_eq!(a.layer().health(), Health::NewerUnreadable);
    let (help, tone) = engines_line(&a, "wb-engine-chatonly-help");
    assert_eq!(help, lw::UNREADABLE_NOW);
    assert_eq!(tone, "attention");
    drop(a);
    drop(held);
    assert_eq!(before, snap(&w.layer_dir()));
}

#[test]
fn a_file_that_cant_be_read_with_no_log_held_is_still_broken() {
    let w = world("no-log-broken", true);
    std::fs::create_dir_all(w.layer_dir()).unwrap();
    std::fs::write(
        w.layer_dir().join(DB_FILE),
        b"this is not a database, and no log is beside it",
    )
    .unwrap();
    let a = app(&w);
    assert_eq!(a.layer().health(), Health::Broken);
    let (help, _) = engines_line(&a, "wb-engine-chatonly-help");
    assert_eq!(help, lw::BROKEN);
}

/// A page whose own rows are corrupt is "parts this version can't show" (an update can answer
/// it), not "can't be read right now" (closing a program can't). The long message's tail lives in
/// overflow pages that only a page read touches (the list never reads it).
#[test]
fn a_corrupt_page_says_parts_this_version_cant_show_not_close_it_and_restart() {
    const TAIL: &str = "zq-5c-overflow-tail-52d0b7e3";
    let w = world("corrupt-page", true);
    let orig = entry(&w, 1, "Hello");
    legacy(&w, std::slice::from_ref(&orig));
    build(
        &w,
        &orig.id,
        &format!(
            "INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                 VALUES ('{}', 'node', 2, 1, 'user', '{}{TAIL}');",
            cid(1),
            "word ".repeat(3000)
        ),
    );
    let mut a = app(&w);
    assert_eq!(a.layer().health(), Health::ReadOnly);
    let path = w.layer_dir().join(DB_FILE);
    let mut bytes = std::fs::read(&path).unwrap();
    let at = bytes
        .windows(TAIL.len())
        .position(|b| b == TAIL.as_bytes())
        .expect("the marker is in the file");
    let start = at / 4096 * 4096;
    for b in &mut bytes[start..start + 4096] {
        *b = 0xA5;
    }
    std::fs::write(&path, &bytes).unwrap();
    let t = page(&mut a, &cid(1));
    assert_unique_ids(&t);
    assert_eq!(a.layer().health(), Health::ReadOnly, "the list still reads");
    assert_eq!(text_of(find(&t, "wb-newer-cant").unwrap()), lw::PAGE_CANT);
    assert_ne!(lw::PAGE_CANT, lw::UNREADABLE_NOW);
}

// ---------------------------------------------------------------------------------------------
// #2167 item 1: a reply the newer file never marks as ended.

/// Conversations for the unended-reply line: f (reply, sent, never confirmed), g (reply, sent and
/// confirmed), h (user message sent, no reply), i (like f, with a kept cut), k (reply, no sent
/// record at all), m (two turns: the first confirmed, the second not), n (a failed turn: a partial
/// reply kept, the end saved as failed), o (a cut reply whose retry then failed). The base
/// conversations a, b get a confirmed sent record, and the copy c a hub_sent-only one (what an
/// interrupted turn of the original leaves in a copy).
fn unended_sql() -> String {
    let (f, g, h, i, k, m) = (cid(6), cid(7), cid(8), cid(10), cid(11), cid(12));
    let (n, o, a, b, c) = (cid(13), cid(14), cid(1), cid(2), cid(3));
    format!(
        "INSERT INTO conversations VALUES ('{f}', 'standard'), ('{g}', 'standard'),
             ('{h}', 'standard'), ('{i}', 'standard'), ('{k}', 'standard'), ('{m}', 'standard'),
             ('{n}', 'standard'), ('{o}', 'standard');
         INSERT INTO conv_meta (conversation_id, title, folder, model, created_at, updated_at) VALUES
             ('{f}', 'Unended', NULL, 'Qwen 27B', 60, 80),
             ('{g}', 'Finished', NULL, 'Qwen 27B', 61, 79),
             ('{h}', 'Asked', NULL, 'Qwen 27B', 62, 78),
             ('{i}', 'Cut and unended', NULL, 'Qwen 27B' || char(31) || char(31) || '0:off', 63, 77),
             ('{k}', 'No record', NULL, 'Qwen 27B', 64, 76),
             ('{m}', 'Two turns', NULL, 'Qwen 27B', 65, 75),
             ('{n}', 'Failed', NULL, 'Qwen 27B' || char(31) || char(31) || '0:failed:reserved', 66, 74),
             ('{o}', 'Cut then failed', NULL, 'Qwen 27B' || char(31) || char(31) || '0:failed', 67, 73);
         INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body) VALUES
             ('{f}', 'node', 0, NULL, 'user', 'q f'), ('{f}', 'node', 1, 0, 'assistant', 'part f'),
             ('{g}', 'node', 0, NULL, 'user', 'q g'), ('{g}', 'node', 1, 0, 'assistant', 'whole g'),
             ('{h}', 'node', 0, NULL, 'user', 'q h'),
             ('{i}', 'node', 0, NULL, 'user', 'q i'), ('{i}', 'node', 1, 0, 'assistant', 'part i'),
             ('{k}', 'node', 0, NULL, 'user', 'q k'), ('{k}', 'node', 1, 0, 'assistant', 'part k'),
             ('{m}', 'node', 0, NULL, 'user', 'q m0'), ('{m}', 'node', 1, 0, 'assistant', 'a m0'),
             ('{m}', 'node', 2, 1, 'user', 'q m1'), ('{m}', 'node', 3, 2, 'assistant', 'part m1'),
             ('{n}', 'node', 0, NULL, 'user', 'q n'), ('{n}', 'node', 1, 0, 'assistant', 'part n'),
             ('{o}', 'node', 0, NULL, 'user', 'q o'), ('{o}', 'node', 1, 0, 'assistant', 'part o');
         INSERT INTO sent_turns (seq, conversation_id, turn_node, record_version) VALUES
             (101, '{f}', 0, 1), (102, '{g}', 0, 1), (103, '{h}', 0, 1), (104, '{i}', 0, 1),
             (105, '{m}', 0, 1), (106, '{m}', 2, 1), (107, '{n}', 0, 1), (108, '{o}', 0, 1),
             (109, '{a}', 0, 1), (110, '{b}', 0, 1), (111, '{c}', 0, 1);
         INSERT INTO sent_delivery (sent_seq, delivery) VALUES
             (101, 'hub_sent'), (102, 'hub_sent'), (102, 'provider_confirmed'),
             (103, 'hub_sent'), (104, 'hub_sent'),
             (105, 'hub_sent'), (105, 'provider_confirmed'), (106, 'hub_sent'),
             (107, 'hub_sent'), (108, 'hub_sent'), (109, 'hub_sent'), (109, 'provider_confirmed'),
             (110, 'hub_sent'), (110, 'provider_confirmed'), (111, 'hub_sent');"
    )
}

#[test]
fn a_reply_the_newer_file_never_ended_says_a_newer_hideout_may_still_be_writing_it() {
    let w = world("unended", true);
    let orig = entry(&w, 1, "Hello");
    legacy(&w, std::slice::from_ref(&orig));
    build(&w, &orig.id, &unended_sql());
    let before = snap(&w.layer_dir());
    let mut a = app(&w);
    assert_eq!(a.layer().health(), Health::ReadOnly);

    assert_eq!(
        lw::UNENDED_RO,
        "A newer Hideout may still be writing this reply."
    );
    // Unended tail: the line, once, under the reply, attention, not live, no Retry.
    let t = page(&mut a, &cid(6));
    assert_unique_ids(&t);
    assert_words(&t, true);
    assert_eq!(text_of(find(&t, "t0-unended").unwrap()), lw::UNENDED_RO);
    assert_eq!(tone_of(&t, "t0-unended"), "attention");
    assert!(find(&t, "t0-unended").unwrap()["props"]
        .get("live")
        .is_none_or(|v| v == &json!(false)));
    assert_eq!(ids_with(&t, "unended"), ["t0-unended", "t0-unended-box"]);
    assert!(ids_with(&t, "incomplete").is_empty());
    assert!(ids_with(&t, "retry").is_empty());
    assert!(find(&t, "wb-composer").unwrap()["props"]
        .get("send")
        .is_none());

    // Positive controls: the sent rows exist where the cases below claim them.
    let unconfirmed = |n: u8| {
        hideout_converse::reader::Reader::new(&w.layer_dir())
            .open(&cid(n))
            .unwrap()
            .unwrap()
            .unconfirmed_turns()
            .map(<[u64]>::to_vec)
    };
    assert_eq!(unconfirmed(1), Some(vec![]), "a is confirmed");
    assert_eq!(unconfirmed(2), Some(vec![]), "b is confirmed");
    assert_eq!(
        unconfirmed(3),
        Some(vec![0]),
        "the copy has a hub_sent-only row"
    );
    assert_eq!(unconfirmed(13), Some(vec![0]), "n is unconfirmed too");
    assert_eq!(unconfirmed(14), Some(vec![0]), "o is unconfirmed too");
    // A failed turn, and a cut reply whose retry failed: their end is kept, so nothing is
    // still being written. A copied (history) reply with a hub_sent-only row: no line either.
    for n in [13u8, 14, 3] {
        let t = page(&mut a, &cid(n));
        assert!(ids_with(&t, "unended").is_empty(), "{n}");
    }
    // A finished conversation, in the file and in the base fixture: no line.
    for n in [7u8, 1, 2] {
        let t = page(&mut a, &cid(n));
        assert!(ids_with(&t, "unended").is_empty(), "{n}");
        assert!(ids_with(&t, "incomplete").is_empty(), "{n}");
    }
    // A reply with no sent record at all is not known to be unended: no line.
    assert!(ids_with(&page(&mut a, &cid(11)), "unended").is_empty());
    // The user's message with no reply keeps its own line, and only that one.
    let t = page(&mut a, &cid(8));
    assert_eq!(text_of(find(&t, "t0-incomplete").unwrap()), lw::NO_REPLY_RO);
    assert!(ids_with(&t, "unended").is_empty());
    // A reply with a kept cut keeps the cut line, and never gets a second one.
    let t = page(&mut a, &cid(10));
    assert_eq!(text_of(find(&t, "t0-incomplete").unwrap()), lw::CUT_OFF_RO);
    assert!(ids_with(&t, "unended").is_empty());
    // Two turns: only the last one's line, under the last message.
    let t = page(&mut a, &cid(12));
    assert_unique_ids(&t);
    assert_eq!(ids_with(&t, "unended"), ["t1-unended", "t1-unended-box"]);

    drop(a);
    same_but_shm(&before, &snap(&w.layer_dir()));
    assert_eq!(before, snap(&w.layer_dir()), "no byte, no time, no file");
}
