//! Copying a legacy conversation to chat only (#2123 L3e, slice e1), driven through the app:
//! window-free and mock-only (no model server, no engine, no helper program, no GPU). Scratch
//! folders are next to the test binary (never %TEMP%).
//!
//! What must hold:
//! - The copy is one transaction, once per original; the original's files are never changed.
//! - A damaged part of the source is marked as a gap in the copy; the rest is copied.
//! - A copy answers like any chat-only conversation (e2): see `copy_l3e2.rs`; here it is only
//!   checked that its page offers Send with the switch on and holds it with the switch off.
//! - Deleting the original keeps the copy and takes the original's files out of the older data
//!   folder and out of the set-aside list copies; deleting the copy leaves all of those alone.
//! - Switch off: no database, the index and every transcript byte-identical, no copy control.
//! - A delete or a quit while the copy is being read writes nothing, and the copy can be made
//!   again afterwards.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::Session;
use hideout_acp::model::{Answer, TurnEnd};
use hideout_workbench::copy;
use hideout_workbench::layer_page::words as lw;
use hideout_workbench::service::{Engine, Service, PANEL};
use hideout_workbench::store::{Entry, ModelPin, Store, TitleFrom};
use hideout_workbench::transcript as tr;
use serde_json::{json, Value};

const WAIT: Duration = Duration::from_secs(30);
const MODEL: &str = "qwen/qwen4-35b-a3b";
const INDEX: &str = "conversations.json";

struct World {
    root: PathBuf,
    data: PathBuf,
    den: PathBuf,
    /// The older data folder (`<hub>\workbench`).
    old: PathBuf,
}

fn world(name: &str, on: bool) -> World {
    let exe = std::env::current_exe().unwrap();
    let root = exe.parent().unwrap().join(format!(
        "hideout-workbench-copy-{name}-{}",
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

fn id(n: u8) -> String {
    format!("{n:032x}")
}

fn marker() -> String {
    format!(
        "zq-{:x}{:x}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

fn entry(w: &World, n: u8, title: &str, model: &str) -> Entry {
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
            name: model.into(),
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

fn update(u: Value) -> Value {
    json!({"dir": "in", "kind": "update", "update": u})
}

fn say(text: &str) -> Value {
    update(json!({"sessionUpdate": "agent_message_chunk",
                  "content": {"type": "text", "text": text}}))
}

fn step(id: &str, kind: &str, title: &str, status: &str, path: &str) -> Value {
    update(
        json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": title, "kind": kind,
                  "status": status,
                  "content": [{"type": "diff", "path": path, "oldText": null, "newText": "x"}]}),
    )
}

fn end() -> Value {
    tr::end_line(&TurnEnd::Stopped("end_turn".into()))
}

/// A finished conversation: a message, a step that ended, a card answered, a reply, a note.
fn plain_lines(mark: &str) -> Vec<Value> {
    let path = "C:\\fox den\\hello.txt";
    vec![
        tr::prompt_line(&format!("Make hello.txt {mark}")),
        tr::opened_line("s1", "new", Some("default")),
        say("Sure, I'll write it."),
        step("t1", "edit", "Write hello.txt", "pending", path),
        json!({"dir": "in", "kind": "permission", "session": "s1", "ticket": 3,
               "params": {"sessionId": "s1", "toolCall": {"toolCallId": "t1",
                   "title": "Write hello.txt", "kind": "edit"},
                   "options": [{"optionId": "a", "name": "Allow", "kind": "allow_once"},
                               {"optionId": "d", "name": "Deny", "kind": "reject_once"}]}}),
        tr::answer_line(3, "t1", &Answer::Selected("a".into())),
        update(
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1",
                      "status": "completed"}),
        ),
        say("Done, hello.txt is written."),
        end(),
        tr::note_line("Hideout was closed while a step ran.", &[], &[]),
        tr::prompt_line("Thanks"),
        say("You're welcome."),
        end(),
    ]
}

/// A conversation that Hideout closed during, with a change running, then reopened.
fn open_step_lines() -> Vec<Value> {
    vec![
        tr::prompt_line("Edit it"),
        tr::opened_line("s1", "new", Some("default")),
        say("Writing."),
        step(
            "t9",
            "edit",
            "Write big.txt",
            "in_progress",
            "C:\\fox den\\big.txt",
        ),
        // Hideout closed: the turn that had no end is ended as interrupted.
        json!({"dir": "in", "kind": "turn_end", "end": {"Stopped": "interrupted"}}),
        tr::opened_line("s1", "load", Some("default")),
        tr::guard_line(Some("default"), None),
        tr::prompt_line("Did it work?"),
        say("Let me look."),
        end(),
    ]
}

fn jsonl(lines: &[Value]) -> String {
    lines.iter().map(|l| format!("{l}\n")).collect()
}

/// Legacy conversation `e` in `w`: its list entry and transcript, also in the older folder.
fn legacy(w: &World, es: &[(Entry, String)]) {
    let (mut store, _) = Store::open(&w.data);
    for (e, text) in es {
        store.put(e.clone()).unwrap();
        let t = w.data.join("transcripts");
        std::fs::create_dir_all(&t).unwrap();
        std::fs::write(t.join(format!("{}.jsonl", e.id)), text).unwrap();
    }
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

fn press(app: &mut Service, id: &str, node: &str) -> Vec<Value> {
    hub(
        app,
        call(
            "ui.event",
            json!({"panel": format!("{PANEL}.{id}"), "node": node, "kind": "click", "value": null}),
        ),
    )
}

fn ok(out: &[Value]) {
    assert!(answer_of(out).get("error").is_none(), "{out:?}");
}

fn page(app: &mut Service, id: &str) -> Value {
    let out = hub(
        app,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    ok(&out);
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

/// Every node id, with a count (the hub rejects a page that uses one twice).
fn ids_of(n: &Value, out: &mut BTreeMap<String, usize>) {
    if let Some(id) = n["id"].as_str() {
        *out.entry(id.to_string()).or_default() += 1;
    }
    for c in n["children"].as_array().into_iter().flatten() {
        ids_of(c, out);
    }
}

/// The ids of a page that hold `part`.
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

/// Every text a page says, with its node id.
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

/// A layer page says none of the words the plan bans, and a control's name is its visible text.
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
            "lm studio",
            "vram",
        ];
        if layer_page {
            banned.extend(["claude", "memory"]);
        }
        for b in banned {
            // Whole words only: "hub" would be one too, but no word of ours holds it.
            let hit = low
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| w == b || (b.contains(' ') && low.contains(b)));
            assert!(!hit, "{b:?} in {id}: {t:?}");
        }
    }
}

fn pump_until(app: &mut Service, what: &str, mut done: impl FnMut(&mut Service) -> bool) {
    let end = Instant::now() + WAIT;
    while !done(app) {
        let left = end.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "timed out waiting for {what}");
        app.pump(left.min(Duration::from_millis(100)));
    }
}

/// What the app pushed since (the pages it draws as things happen), without opening any.
fn flushed(app: &mut Service) -> Vec<Value> {
    let mut s = Session::new(std::io::empty(), Vec::new());
    app.flush(&mut s).unwrap();
    sent(s.writer_mut())
}

/// The last tree pushed for page `id` in `out`.
fn set_tree(out: &[Value], id: &str) -> Option<Value> {
    out.iter()
        .rev()
        .find(|m| m["method"] == "ui.child.set" && m["params"]["panel"] == format!("{PANEL}.{id}"))
        .map(|m| m["params"]["tree"].clone())
}

/// A press whose answer drew the page: that tree.
fn press_tree(app: &mut Service, id: &str, node: &str) -> Value {
    let out = press(app, id, node);
    ok(&out);
    set_tree(&out, id).expect("the page was drawn")
}

/// Waits for the end of a copy that was confirmed: the line it ended with, and the page as it
/// was pushed then (nothing is reopened: reopening clears the line).
fn await_copy(app: &mut Service, legacy_id: &str, mut last: Value) -> (String, Value) {
    pump_until(app, "the copy", |a| {
        if let Some(t) = set_tree(&flushed(a), legacy_id) {
            last = t;
        }
        find(&last, "wb-copy-said").is_some_and(|n| !text_of(n).starts_with("Copying"))
    });
    let said = text_of(find(&last, "wb-copy-said").unwrap());
    (said, last)
}

fn copy_run(app: &mut Service, legacy_id: &str) -> (String, Value) {
    let _ = page(app, legacy_id);
    ok(&press(app, legacy_id, "wb-copy"));
    let last = press_tree(app, legacy_id, "wb-copy-yes");
    await_copy(app, legacy_id, last)
}

/// Copy was asked and confirmed; waits for its end.
fn copy_it(app: &mut Service, legacy_id: &str) -> String {
    copy_run(app, legacy_id).0
}

fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(b) = std::fs::read(&p) {
                out.insert(p, b);
            }
        }
    }
    out
}

fn marker_in(dir: &Path, mark: &str) -> Vec<PathBuf> {
    files(dir)
        .into_iter()
        .filter(|(p, b)| {
            b.windows(mark.len()).any(|w| w == mark.as_bytes())
                || p.to_string_lossy().contains(mark)
        })
        .map(|(p, _)| p)
        .collect()
}

fn is_db(p: &Path) -> bool {
    p.file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with("conversations.sqlite3"))
}

fn row_notes(app: &Service) -> BTreeMap<String, Option<String>> {
    let mut out = BTreeMap::new();
    for g in app.children().groups {
        for r in g.rows {
            out.insert(r.id, r.said);
        }
    }
    out
}

fn copy_id(app: &Service, legacy_id: &str) -> String {
    app.layer()
        .copy_of(legacy_id)
        .expect("a copy")
        .conversation_id
        .clone()
}

fn read(w: &World, e: &Entry) -> Result<copy::Read, copy::Failed> {
    copy::read(
        &w.data.join("transcripts").join(format!("{}.jsonl", e.id)),
        &e.folder,
        &e.model.name,
        None,
        &std::sync::atomic::AtomicBool::new(false),
    )
}

// ---------------------------------------------------------------------------------------------
// The importer.

#[test]
fn the_importer_copies_messages_replies_notes_answers_and_steps_as_inert_lines() {
    let w = world("importer", true);
    let m = marker();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines(&m)))]);
    let r = read(&w, &e).unwrap();
    assert_eq!(r.gaps, 0);
    let by_role = |role| {
        r.nodes
            .iter()
            .filter(|n| n.role == role)
            .map(|n| n.text.clone())
            .collect::<Vec<_>>()
    };
    use hideout_converse::graph::Role;
    assert_eq!(
        by_role(Role::User),
        vec![format!("Make hello.txt {m}"), "Thanks".to_string()]
    );
    assert_eq!(
        by_role(Role::Assistant),
        vec![
            "Sure, I'll write it.".to_string(),
            "Done, hello.txt is written.".into(),
            "You're welcome.".into()
        ]
    );
    // Steps, the note and the card's answer are inert lines (tool nodes), never sent.
    let tools = by_role(Role::Tool);
    assert!(tools
        .iter()
        .any(|t| t.contains("Hideout was closed while a step ran.")));
    assert!(
        tools.iter().any(|t| t.contains("You chose Allow.")),
        "{tools:?}"
    );
    assert!(tools.iter().any(|t| t.contains("hello.txt")), "{tools:?}");
    // Every reply keeps the stored model name.
    assert!(r.replies.values().all(|l| l == "Qwen 27B"));
    // One sent record per message, none of it a tool node.
    assert_eq!(r.sent.len(), 2);
    for s in &r.sent {
        assert!(s
            .refs
            .iter()
            .all(|n| r.nodes[*n as usize].role != Role::Tool));
    }
    assert!(!r.open_step);
    // A model name that names the engine gives the plan's own words.
    let e2 = entry(&w, 2, "Hello", "Claude Sonnet");
    legacy(&w, &[(e2.clone(), jsonl(&plain_lines(&m)))]);
    assert!(read(&w, &e2)
        .unwrap()
        .replies
        .values()
        .all(|l| l == copy::EARLIER_REPLY));
}

#[test]
fn an_unfinished_step_keeps_its_guard_facts_and_is_never_run() {
    let w = world("open", true);
    let e = entry(&w, 1, "Open", "Qwen 27B");
    let mut lines = open_step_lines();
    lines.push(tr::guard_clear_line("zz", "answered"));
    legacy(&w, &[(e.clone(), jsonl(&lines))]);
    let r = read(&w, &e).unwrap();
    assert!(r.open_step);
    use hideout_converse::graph::Role;
    let tools: Vec<_> = r
        .nodes
        .iter()
        .filter(|n| n.role == Role::Tool)
        .map(|n| n.text.clone())
        .collect();
    assert!(
        tools.iter().any(|t| t.contains("May not have finished")),
        "{tools:?}"
    );
    assert!(
        tools
            .iter()
            .any(|t| t.contains("Hideout closed during this reply")),
        "{tools:?}"
    );
    use hideout_converse::guard::Record;
    assert!(r
        .guards
        .iter()
        .any(|g| matches!(g, Record::Open { key, .. } if key == "t9")));
    assert!(r
        .guards
        .iter()
        .any(|g| matches!(g, Record::Clear { key, .. } if key == "zz")));
    assert!(r
        .guards
        .iter()
        .any(|g| matches!(g, Record::ModeBack { .. })));
}

#[test]
fn a_damaged_line_is_a_gap_and_the_rest_is_copied() {
    let w = world("gap", true);
    let e = entry(&w, 1, "Gap", "Qwen 27B");
    let lines = plain_lines("m");
    let mut text = String::new();
    for (i, l) in lines.iter().enumerate() {
        if i == 7 {
            text.push_str("{\"dir\":\"in\",\"kind\":\"upd\n");
        }
        text.push_str(&format!("{l}\n"));
    }
    // The last line torn, too.
    text.push_str("{\"dir\":\"out\",\"ki");
    legacy(&w, &[(e.clone(), text)]);
    let r = read(&w, &e).unwrap();
    assert_eq!(r.gaps, 2);
    assert_eq!(r.messages(), 5);
    assert_eq!(
        r.nodes.iter().filter(|n| n.text.contains(lw::GAP)).count(),
        2
    );
}

#[test]
fn nothing_readable_and_a_source_over_the_cap_copy_nothing() {
    let w = world("none", true);
    let e = entry(&w, 1, "Empty", "m");
    // No file, an empty one, and nothing but damage: nothing to copy.
    assert_eq!(read(&w, &e).unwrap_err(), copy::Failed::Nothing);
    legacy(&w, &[(e.clone(), String::new())]);
    assert_eq!(read(&w, &e).unwrap_err(), copy::Failed::Nothing);
    legacy(&w, &[(e.clone(), "{\"dir\":\n{\"nope\n".into())]);
    assert_eq!(read(&w, &e).unwrap_err(), copy::Failed::Nothing);
    // A very large chat copies, and one over the text cap is refused whole.
    let mut big = vec![tr::prompt_line("go")];
    for _ in 0..4 {
        big.push(say(&"x".repeat(5 * 1024 * 1024)));
    }
    big.push(end());
    legacy(&w, &[(e.clone(), jsonl(&big))]);
    assert_eq!(read(&w, &e).unwrap_err(), copy::Failed::TooLong);
    let mut many = vec![];
    for i in 0..2_000 {
        many.push(tr::prompt_line(&format!("message {i}")));
        many.push(say("ok"));
        many.push(end());
    }
    legacy(&w, &[(e.clone(), jsonl(&many))]);
    let r = read(&w, &e).unwrap();
    assert_eq!(r.messages(), 4_000);
    // A stop asked for ends it.
    let flag = std::sync::atomic::AtomicBool::new(true);
    assert_eq!(
        copy::read(
            &w.data.join("transcripts").join(format!("{}.jsonl", e.id)),
            &e.folder,
            "m",
            None,
            &flag
        )
        .unwrap_err(),
        copy::Failed::Cancelled
    );
}

// ---------------------------------------------------------------------------------------------
// Through the app.

#[test]
fn a_copy_is_made_once_and_the_original_is_never_changed() {
    let w = world("flow", true);
    let m = marker();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    let e2 = entry(&w, 2, "Other", "Qwen 27B");
    legacy(
        &w,
        &[
            (e.clone(), jsonl(&plain_lines(&m))),
            (e2.clone(), jsonl(&open_step_lines())),
        ],
    );
    let before = files(&w.data);
    let mut a = app(&w);
    let legacy_id = e.id.clone();
    // The legacy page offers the button, the confirm says the plan's words.
    let t = page(&mut a, &legacy_id);
    assert_unique_ids(&t);
    assert_words(&t, false);
    assert_eq!(text_of(find(&t, "wb-copy").unwrap()), "Copy to chat only");
    ok(&press(&mut a, &legacy_id, "wb-copy"));
    let t = page(&mut a, &legacy_id);
    assert_unique_ids(&t);
    assert_eq!(
        text_of(find(&t, "wb-copy-ask").unwrap()),
        "Copy \"Hello\" to chat only? Its messages are copied as text for the model on this PC. Its steps become notes and never run again. Undo isn't copied. The original stays as it is."
    );
    assert_eq!(text_of(find(&t, "wb-copy-yes").unwrap()), "Copy");
    assert_eq!(text_of(find(&t, "wb-copy-no").unwrap()), "Cancel");
    // Cancel leaves it as it was.
    ok(&press(&mut a, &legacy_id, "wb-copy-no"));
    let t = page(&mut a, &legacy_id);
    assert!(find(&t, "wb-copy-ask").is_none() && find(&t, "wb-copy").is_some());
    // Copy.
    let line = copy_it(&mut a, &legacy_id);
    assert_eq!(
        line,
        "Copied \"Hello\". The chat-only copy is at the top of the list."
    );
    let t = page(&mut a, &legacy_id);
    assert_unique_ids(&t);
    assert_words(&t, false);
    assert!(find(&t, "wb-copy").is_none(), "no second copy is offered");
    assert!(text_of(find(&t, "wb-copied").unwrap())
        .starts_with("A chat-only copy of this conversation was made on "));
    assert!(text_of(find(&t, "wb-copied").unwrap()).ends_with(
        " Messages sent in either one after that aren't in the other. Deleting one leaves the other."
    ));
    assert_eq!(text_of(find(&t, "wb-copy-open").unwrap()), "Open copy");
    assert_eq!(
        find(&t, "wb-copy-open").unwrap()["props"]["opens"],
        format!("child:{}", copy_id(&a, &legacy_id))
    );
    // The original's files: unchanged, byte for byte (the list, the transcripts).
    let after = files(&w.data);
    for (p, b) in &before {
        if p.extension().is_some_and(|e| e == "lock") {
            continue;
        }
        assert_eq!(after.get(p), Some(b), "{} changed", p.display());
    }
    assert_eq!(
        std::fs::read(w.data.join(INDEX)).unwrap(),
        before[&w.data.join(INDEX)]
    );
    // Run again: already copied, nothing is written twice.
    let t = press_tree(&mut a, &legacy_id, "wb-copy");
    assert_eq!(
        text_of(find(&t, "wb-copy-said").unwrap()),
        "\"Hello\" is already copied. Press Open copy to see it."
    );
    assert_eq!(a.layer().rows().len(), 1);
    // The list: the copy and the original say so, and the copy keeps the title.
    let notes = row_notes(&a);
    let cid = copy_id(&a, &legacy_id);
    assert_eq!(notes[&cid].as_deref(), Some("Chat-only copy"));
    assert_eq!(notes[&legacy_id].as_deref(), Some("Has a chat-only copy"));
    // The copy's page.
    let t = page(&mut a, &cid);
    assert_unique_ids(&t);
    assert_words(&t, true);
    let of = text_of(find(&t, "wb-copy-of").unwrap());
    assert!(
        of.contains("from a conversation that's still in the list. Messages sent in either one after that aren't in the other. Deleting one leaves the other."),
        "{of}"
    );
    assert_eq!(
        text_of(find(&t, "wb-copy-original").unwrap()),
        "Open original"
    );
    // (e2) The copy can be sent in: the one-time line says what the model reads, and Send is there.
    let model = text_of(find(&t, "wb-model").unwrap());
    let model = model.strip_prefix("Model: ").unwrap().to_string();
    assert_eq!(
        text_of(find(&t, "wb-copy-continue").unwrap()),
        lw::copy_continue(&model, 0)
    );
    let composer = find(&t, "wb-composer").unwrap();
    assert_eq!(composer["props"]["send"], "Send");
    assert_eq!(composer["props"]["hint"], lw::hint(&model));
    assert!(ids_with(&t, "-retry").is_empty() && ids_with(&t, "-incomplete").is_empty());
    let mut all = Vec::new();
    texts(&t, &mut all);
    assert!(all
        .iter()
        .any(|(_, t)| t.contains(&format!("Make hello.txt {m}"))));
    assert!(all.iter().any(|(_, t)| t.contains("You chose Allow.")));
    // The app has no live side here: a message sent in the copy is taken and kept, nothing more.
    let out = hub(
        &mut a,
        call(
            "ui.event",
            json!({"panel": format!("{PANEL}.{cid}"), "node": "wb-composer",
                   "kind": "submit", "value": "hi"}),
        ),
    );
    ok(&out);
    assert!(a.layer().chat(&cid).unwrap().said_here());
    let t = page(&mut a, &cid);
    assert!(
        find(&t, "wb-copy-continue").is_none(),
        "said once, gone after the first message"
    );
    assert_eq!(
        a.layer()
            .chat(&cid)
            .unwrap()
            .copy
            .as_ref()
            .unwrap()
            .legacy_id,
        legacy_id
    );
    // An older reader sees only the legacy conversations, and the index never mentions the copy.
    let (older, _) = Store::open(&w.data);
    assert_eq!(older.entries().len(), 2);
    assert!(older.entries().iter().all(|x| x.id != cid));
    // The second conversation, with a step that was running: its confirm says so, and the copy
    // keeps the line and the note, never a button.
    let _ = page(&mut a, &e2.id);
    ok(&press(&mut a, &e2.id, "wb-copy"));
    let t = page(&mut a, &e2.id);
    assert!(text_of(find(&t, "wb-copy-ask").unwrap()).contains(
        "Its steps, including the one running when Hideout closed, become notes that never run."
    ));
    let line = copy_it_after_ask(&mut a, &e2.id);
    assert!(line.starts_with("Copied \"Other\""), "{line}");
    let cid2 = copy_id(&a, &e2.id);
    let t = page(&mut a, &cid2);
    assert_unique_ids(&t);
    assert_words(&t, true);
    let mut all = Vec::new();
    texts(&t, &mut all);
    assert!(all.iter().any(|(id, t)| id.ends_with("-o-line")
        && t == "Hideout closed while this was running in the original conversation. Here it's only a note: nothing in this copy runs or checks it. To check it, open the original."));
    assert!(all.iter().any(|(_, t)| t
        == "Hideout closed during this reply, while a change was running. The step below says what was known when it was copied."));
    let mut buttons = Vec::new();
    collect_buttons(&t, &mut buttons);
    for b in &buttons {
        assert!(
            !b.contains("-undo") && !b.contains("-check") && !b.contains("-open-"),
            "a copy's step has the button {b}"
        );
    }
    let _ = std::fs::remove_dir_all(&w.root);
}

/// The page as the hub's own validator takes it (a child page is a `page` panel): the check the
/// other tests of this file did not make, which let `child:<id>` on a button pass here and fail
/// on the PC ("This page couldn't be shown").
fn hub_takes(what: &str, tree: &Value) {
    let panel: hideout_contract::panel::Panel = serde_json::from_value(
        json!({"id": "workbench", "slot": "page", "title": "Workbench", "icon": "chat", "tree": tree}),
    )
    .unwrap();
    hideout_contract::panel::validate(&panel, &hideout_contract::panel::LIMITS)
        .unwrap_or_else(|e| panic!("{what}: the hub would refuse this page: {e}: {tree:#}"));
    // The hub also refuses a child page that uses a node id twice.
    assert_unique_ids(tree);
}

/// Every `opens` of a button on a page, as the child id it names.
fn child_links(n: &Value, out: &mut Vec<(String, String)>) {
    if n["type"] == "button" {
        if let Some(c) = n["props"]["opens"]
            .as_str()
            .and_then(hideout_contract::panel::child_opens)
        {
            out.push((n["id"].as_str().unwrap_or_default().into(), c.into()));
        }
    }
    for c in n["children"].as_array().into_iter().flatten() {
        child_links(c, out);
    }
}

/// (#2123 journey run 1) Every page of the copy journey is one the hub's validator takes, the
/// pushed one when the copy ends included (a refused page leaves the old one drawn: "Copying ..."
/// stayed for ever), and Open copy and Open original name rows of the list the app sends.
#[test]
fn every_page_of_the_copy_journey_is_taken_by_the_hub_and_its_links_name_listed_rows() {
    let w = world("hubtakes", true);
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines("m")))]);
    let mut a = app(&w);
    let legacy_id = e.id.clone();
    hub_takes("legacy page", &page(&mut a, &legacy_id));
    ok(&press(&mut a, &legacy_id, "wb-copy"));
    hub_takes("the confirm", &page(&mut a, &legacy_id));
    let copying = press_tree(&mut a, &legacy_id, "wb-copy-yes");
    hub_takes("the progress page", &copying);
    assert!(text_of(find(&copying, "wb-copy-said").unwrap()).starts_with("Copying"));
    // The page pushed when the copy ends is the one the hub keeps: it is valid and the progress
    // line is gone from it.
    let (said, ended) = await_copy(&mut a, &legacy_id, copying);
    hub_takes("the page pushed when the copy ended", &ended);
    assert!(!said.starts_with("Copying"), "{said}");
    assert!(find(&ended, "wb-copy-open").is_some(), "{ended:#}");
    let cid = copy_id(&a, &legacy_id);
    let (original, copy) = (page(&mut a, &legacy_id), page(&mut a, &cid));
    hub_takes("the original's page", &original);
    hub_takes("the copy's page", &copy);
    // The rows of the list the app sends (both are listed, in the folder's group).
    let listed: Vec<String> = a
        .children()
        .groups
        .into_iter()
        .flat_map(|g| g.rows.into_iter().map(|r| r.id))
        .collect();
    for (tree, node, target) in [
        (&ended, "wb-copy-open", &cid),
        (&original, "wb-copy-open", &cid),
        (&copy, "wb-copy-original", &legacy_id),
    ] {
        let mut links = Vec::new();
        child_links(tree, &mut links);
        assert!(
            links.contains(&(node.to_string(), target.clone())),
            "{node} -> {target}: {links:?}"
        );
        for (_, child) in links {
            assert!(hideout_contract::children::id_ok(&child), "{child}");
            assert!(listed.contains(&child), "{child} is not a listed row");
        }
    }
    let _ = std::fs::remove_dir_all(&w.root);
}

/// (#2123 journey run 1, bug 2) A chat-only conversation's composer is the same kind of node, with
/// the same props, as a legacy conversation's: a multiline `text_input` named by its visible
/// "Message", `send` words, `home` and `activity`; only the hint (the words in the empty field)
/// may differ. The hub draws every such node as one multiline text field with its Send button
/// (hideout-panels' send_button.rs), so a missing node in a lab's accessibility dump is the lab's
/// view, not a different page.
#[test]
fn a_chat_only_composer_is_the_legacy_composers_node() {
    let w = world("composer", true);
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines("m")))]);
    let mut a = app(&w);
    let old = page(&mut a, &e.id);
    copy_it(&mut a, &e.id);
    let cid = copy_id(&a, &e.id);
    let new = page(&mut a, &cid);
    for tree in [&old, &new] {
        hub_takes("composer page", tree);
    }
    let (old, new) = (
        find(&old, "wb-composer").unwrap(),
        find(&new, "wb-composer").unwrap(),
    );
    assert_eq!(old["type"], "text_input");
    assert_eq!(new["type"], old["type"]);
    let strip = |n: &Value| {
        let mut p = n["props"].clone();
        p.as_object_mut().unwrap().remove("hint");
        p
    };
    assert_eq!(strip(new), strip(old));
    assert_eq!(new["props"]["label"], "Message");
    assert_eq!(new["props"]["multiline"], true);
    assert_eq!(new["props"]["send"], "Send");
    assert!(new["props"]["hint"].as_str().is_some_and(|h| !h.is_empty()));
    let _ = std::fs::remove_dir_all(&w.root);
}

fn collect_buttons(n: &Value, out: &mut Vec<String>) {
    if n["type"] == "button" {
        out.push(n["id"].as_str().unwrap_or_default().to_string());
    }
    for c in n["children"].as_array().into_iter().flatten() {
        collect_buttons(c, out);
    }
}

/// Copy was asked already: confirms and waits.
fn copy_it_after_ask(app: &mut Service, legacy_id: &str) -> String {
    let last = press_tree(app, legacy_id, "wb-copy-yes");
    await_copy(app, legacy_id, last).0
}

#[test]
fn a_partial_copy_says_how_many_parts_and_marks_each_gap() {
    let w = world("partial", true);
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    let mut text = String::new();
    for (i, l) in plain_lines("m").iter().enumerate() {
        if i == 9 {
            text.push_str("{\"dir\":\"in\",\"kind\":\"upd\n");
        }
        text.push_str(&format!("{l}\n"));
    }
    legacy(&w, &[(e.clone(), text)]);
    let mut a = app(&w);
    let line = copy_it(&mut a, &e.id);
    assert_eq!(
        line,
        "Copied \"Hello\", but 1 part of it couldn't be read, so it's missing from the copy. The gap is marked there. The original is unchanged."
    );
    let cid = copy_id(&a, &e.id);
    let t = page(&mut a, &cid);
    assert_unique_ids(&t);
    let mut all = Vec::new();
    texts(&t, &mut all);
    assert_eq!(
        all.iter()
            .filter(|(id, t)| id.ends_with("-gap")
                && t == "A part of the original couldn't be read here, so it's missing from this copy.")
            .count(),
        1
    );
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn deleting_the_original_keeps_the_copy_and_removes_the_old_folder_and_set_aside_files() {
    let w = world("delete-original", true);
    let m = marker();
    let e = entry(&w, 1, &format!("Title {m}"), "Qwen 27B");
    let keep = entry(&w, 2, "Keep", "Qwen 27B");
    legacy(
        &w,
        &[
            (e.clone(), jsonl(&plain_lines(&m))),
            (keep.clone(), jsonl(&plain_lines("other"))),
        ],
    );
    // The older folder holds its own copy of the transcript and of Undo's files, and a set-aside
    // list copy names it.
    let old_t = w.old.join("transcripts");
    std::fs::create_dir_all(&old_t).unwrap();
    std::fs::write(old_t.join(format!("{}.jsonl", e.id)), format!("old {m}")).unwrap();
    std::fs::write(old_t.join(format!("{}.jsonl", keep.id)), "old other").unwrap();
    let old_u = w.old.join("undo").join(&e.id);
    std::fs::create_dir_all(&old_u).unwrap();
    std::fs::write(old_u.join("a.bin"), format!("undo {m}")).unwrap();
    let aside = w.data.join(format!("{INDEX}.broken-5"));
    let index: Value = serde_json::from_slice(&std::fs::read(w.data.join(INDEX)).unwrap()).unwrap();
    std::fs::write(&aside, serde_json::to_vec(&index).unwrap()).unwrap();
    // The older folder's own list names it too, and this folder was migrated from it.
    std::fs::write(w.old.join(INDEX), serde_json::to_vec(&index).unwrap()).unwrap();
    std::fs::write(w.data.join("migrated.json"), "{}").unwrap();
    assert!(!marker_in(&w.old, &m).is_empty() && !marker_in(&w.data, &m).is_empty());
    let mut a = app(&w);
    copy_it(&mut a, &e.id);
    let cid = copy_id(&a, &e.id);
    // The delete's confirm names the copy.
    let rows = a.children();
    let ask = rows
        .groups
        .iter()
        .flat_map(|g| g.rows.iter())
        .find(|r| r.id == e.id)
        .and_then(|r| r.action.as_ref())
        .unwrap()
        .ask
        .clone();
    assert!(
        ask.contains("Its chat-only copy and the files Claude changed in fox den stay."),
        "{ask}"
    );
    assert!(ask.len() <= hideout_workbench::delete::ASK_BYTES);
    // Delete the original.
    let out = hub(
        &mut a,
        call(
            "ui.child.action",
            json!({"panel": format!("{PANEL}.{}", e.id)}),
        ),
    );
    ok(&out);
    let data = w.data.clone();
    pump_until(&mut a, "the old files to go", |_| {
        marker_in(&w.old, &m).is_empty()
    });
    // Only the copy's own rows hold the marker now.
    pump_until(&mut a, "the list to settle", |_| {
        marker_in(&data, &m).iter().all(|p| is_db(p))
    });
    let left = marker_in(&w.root, &m);
    assert!(
        !left.is_empty() && left.iter().all(|p| is_db(p)),
        "{left:?}"
    );
    // The other conversation's old files and the copy stay; the aside copy lost only the entry.
    assert!(old_t.join(format!("{}.jsonl", keep.id)).exists());
    let aside_after: Value = serde_json::from_slice(&std::fs::read(&aside).unwrap()).unwrap();
    let ids: Vec<_> = aside_after["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, vec![keep.id.clone()]);
    let old_list: Value =
        serde_json::from_slice(&std::fs::read(w.old.join(INDEX)).unwrap()).unwrap();
    let old_ids: Vec<_> = old_list["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        old_ids,
        vec![keep.id.clone()],
        "the older list names only the other one"
    );
    assert!(a.layer().chat(&cid).is_some() || a.layer().has(&cid));
    let t = page(&mut a, &cid);
    assert_unique_ids(&t);
    assert_words(&t, true);
    assert_eq!(
        text_of(find(&t, "wb-copy-of").unwrap())
            .split("Copied on ")
            .nth(1)
            .unwrap()
            .split_once(" from ")
            .unwrap()
            .1,
        "a conversation that has since been deleted. This copy is the only one left."
    );
    assert!(find(&t, "wb-copy-original").is_none(), "nothing to open");
    // A restart still has the copy and not the original.
    drop(a);
    let mut b = app(&w);
    assert!(b.layer().has(&cid));
    assert!(b
        .children()
        .groups
        .iter()
        .flat_map(|g| &g.rows)
        .all(|r| r.id != e.id));
    let _ = page(&mut b, &cid);
    // Deleting the copy too: the marker is nowhere.
    let out = hub(
        &mut b,
        call(
            "ui.child.action",
            json!({"panel": format!("{PANEL}.{cid}")}),
        ),
    );
    ok(&out);
    pump_until(&mut b, "the purge", |_| marker_in(&w.root, &m).is_empty());
    assert!(
        marker_in(&w.root, &m).is_empty(),
        "{:?}",
        marker_in(&w.root, &m)
    );
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn deleting_the_copy_leaves_the_original_and_its_files() {
    let w = world("delete-copy", true);
    let m = marker();
    let e = entry(&w, 1, &format!("Title {m}"), "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines(&m)))]);
    let old_t = w.old.join("transcripts");
    std::fs::create_dir_all(&old_t).unwrap();
    std::fs::write(old_t.join(format!("{}.jsonl", e.id)), format!("old {m}")).unwrap();
    let aside = w.data.join(format!("{INDEX}.broken-5"));
    std::fs::copy(w.data.join(INDEX), &aside).unwrap();
    std::fs::copy(w.data.join(INDEX), w.old.join(INDEX)).unwrap();
    std::fs::write(w.data.join("migrated.json"), "{}").unwrap();
    let originals: BTreeMap<_, _> = files(&w.root)
        .into_iter()
        .filter(|(p, _)| !is_db(p) && !p.extension().is_some_and(|e| e == "lock"))
        .collect();
    let mut a = app(&w);
    copy_it(&mut a, &e.id);
    let cid = copy_id(&a, &e.id);
    let ask = a
        .children()
        .groups
        .iter()
        .flat_map(|g| g.rows.iter())
        .find(|r| r.id == cid)
        .and_then(|r| r.action.as_ref())
        .unwrap()
        .ask
        .clone();
    assert_eq!(
        ask,
        format!("Delete the copy \"Title {m}\" forever? Its messages are removed from this PC. The original it was copied from stays as it is. This can't be undone.")
    );
    let out = hub(
        &mut a,
        call(
            "ui.child.action",
            json!({"panel": format!("{PANEL}.{cid}")}),
        ),
    );
    ok(&out);
    // The copy's rows are purged; the original's list, transcript, older files and set-aside copy
    // hold what they held.
    pump_until(&mut a, "the purge", |_| {
        marker_in(&w.root, &m).iter().all(|p| !is_db(p))
    });
    let after: BTreeMap<_, _> = files(&w.root)
        .into_iter()
        .filter(|(p, _)| {
            !is_db(p)
                && !p.to_string_lossy().ends_with(".toml")
                && !p.extension().is_some_and(|e| e == "lock")
        })
        .collect();
    let originals: BTreeMap<_, _> = originals
        .into_iter()
        .filter(|(p, _)| !p.to_string_lossy().ends_with(".toml"))
        .collect();
    assert_eq!(after, originals);
    // The original can be copied again at once (the link left with the copy).
    assert!(a.layer().copy_of(&e.id).is_none());
    let line = copy_it(&mut a, &e.id);
    assert!(line.starts_with("Copied \""), "{line}");
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn switch_off_changes_no_byte_and_makes_no_database() {
    let w = world("off", false);
    let m = marker();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines(&m)))]);
    let before = files(&w.root);
    let mut a = app(&w);
    let t = page(&mut a, &e.id);
    assert_unique_ids(&t);
    let mut ids = BTreeMap::new();
    ids_of(&t, &mut ids);
    assert!(
        ids.keys().all(|k| !k.starts_with("wb-copy")),
        "{:?}",
        ids.keys().collect::<Vec<_>>()
    );
    // A press that arrives anyway is refused and writes nothing.
    let out = press(&mut a, &e.id, "wb-copy");
    assert!(answer_of(&out).get("error").is_some(), "{out:?}");
    let _ = a.children();
    assert_eq!(a.layer().rows().len(), 0);
    assert!(row_notes(&a)[&e.id].is_none());
    drop(a);
    let not_lock = |m: BTreeMap<PathBuf, Vec<u8>>| -> BTreeMap<PathBuf, Vec<u8>> {
        m.into_iter()
            .filter(|(p, _)| !p.extension().is_some_and(|e| e == "lock"))
            .collect()
    };
    let before = not_lock(before);
    let after = not_lock(files(&w.root));
    assert_eq!(before, after, "a byte changed or a file appeared");
    assert!(after.keys().all(|p| !is_db(p)));
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_delete_or_a_quit_while_copying_writes_nothing_and_the_copy_can_be_made_after() {
    let w = world("mid", true);
    let m = marker();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    let f = entry(&w, 2, "Second", "Qwen 27B");
    legacy(
        &w,
        &[
            (e.clone(), jsonl(&plain_lines(&m))),
            (f.clone(), jsonl(&plain_lines(&m))),
        ],
    );
    let mut a = app(&w);
    // Delete the original while its transcript is being read.
    let _ = page(&mut a, &e.id);
    ok(&press(&mut a, &e.id, "wb-copy"));
    ok(&press(&mut a, &e.id, "wb-copy-yes"));
    let out = hub(
        &mut a,
        call(
            "ui.child.action",
            json!({"panel": format!("{PANEL}.{}", e.id)}),
        ),
    );
    ok(&out);
    for _ in 0..20 {
        a.pump(Duration::from_millis(25));
    }
    assert!(a.layer().rows().is_empty(), "a half copy was listed");
    assert!(a.layer().copy_of(&e.id).is_none());
    // Quit while the second is read: nothing is written, and nothing is listed as copied.
    let _ = page(&mut a, &f.id);
    ok(&press(&mut a, &f.id, "wb-copy"));
    ok(&press(&mut a, &f.id, "wb-copy-yes"));
    a.shutdown();
    for _ in 0..20 {
        a.pump(Duration::from_millis(25));
    }
    assert!(a.layer().copy_of(&f.id).is_none());
    assert!(a.layer().rows().is_empty(), "a half copy was listed");
    drop(a);
    // A restart: the original is whole, no copy exists, and it can be copied.
    let mut b = app(&w);
    assert!(b.layer().rows().is_empty());
    let line = copy_it(&mut b, &f.id);
    assert_eq!(
        line,
        "Copied \"Second\". The chat-only copy is at the top of the list."
    );
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_busy_conversation_and_a_missing_transcript_say_why_and_write_nothing() {
    let w = world("refused", true);
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines("m")))]);
    let mut a = app(&w);
    let _ = page(&mut a, &e.id);
    // The transcript is gone: nothing is copied and the words say it.
    std::fs::remove_file(w.data.join("transcripts").join(format!("{}.jsonl", e.id))).unwrap();
    let line = copy_it(&mut a, &e.id);
    assert_eq!(
        line,
        "Couldn't copy \"Hello\": Hideout can't read any of its saved messages. Nothing was copied and the original is unchanged. Open it to see what's kept, and keep using it as before."
    );
    assert!(a.layer().rows().is_empty());
    assert!(
        files(&w.root).keys().all(|p| !is_db(p)),
        "a database for nothing"
    );
    let _ = std::fs::remove_dir_all(&w.root);
}

// ---------------------------------------------------------------------------------------------
// Review round: tones, lines that don't come back, the held composer, one press at a time.

fn tone_of(t: &Value, id: &str) -> String {
    find(t, id).unwrap()["props"]["tone"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn result_lines_have_their_tones_and_are_not_said_again() {
    let w = world("tones", true);
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    let g = entry(&w, 2, "Gappy", "Qwen 27B");
    let n = entry(&w, 3, "Nothing", "Qwen 27B");
    let mut torn = String::new();
    for (i, l) in plain_lines("m").iter().enumerate() {
        if i == 9 {
            torn.push_str("{\"dir\":\"in\",\"kind\":\"upd\n");
        }
        torn.push_str(&format!("{l}\n"));
    }
    legacy(
        &w,
        &[
            (e.clone(), jsonl(&plain_lines("m"))),
            (g.clone(), torn),
            (n.clone(), String::new()),
        ],
    );
    let mut a = app(&w);
    assert_eq!(
        tone_of(&copy_run(&mut a, &g.id).1, "wb-copy-said"),
        "attention"
    );
    assert_eq!(
        tone_of(&copy_run(&mut a, &n.id).1, "wb-copy-said"),
        "attention"
    );
    assert_eq!(tone_of(&copy_run(&mut a, &e.id).1, "wb-copy-said"), "ok");
    // Opened again later, the page doesn't say it again (a press is the only cause).
    let t = page(&mut a, &e.id);
    let t2 = page(&mut a, &e.id);
    assert!(find(&t2, "wb-copy-said").is_none(), "{t:?}");
    assert!(find(&t2, "wb-copied").is_some());
    // The copy is deleted: the original shows a Copy button and no "Copied" line.
    let cid = copy_id(&a, &e.id);
    ok(&hub(
        &mut a,
        call(
            "ui.child.action",
            json!({"panel": format!("{PANEL}.{cid}")}),
        ),
    ));
    let t = page(&mut a, &e.id);
    assert!(find(&t, "wb-copy-said").is_none());
    assert!(find(&t, "wb-copied").is_none());
    assert!(find(&t, "wb-copy").is_some());
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_copy_page_says_it_can_be_sent_in_with_the_switch_on_and_is_held_with_it_off() {
    let w = world("held", true);
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines("m")))]);
    let mut a = app(&w);
    copy_it(&mut a, &e.id);
    let cid = copy_id(&a, &e.id);
    let on = page(&mut a, &cid);
    assert!(
        find(&on, "wb-saving-intro").is_none(),
        "no first-run line in a copy"
    );
    // (e2) A copy answers in text like any chat-only conversation: the route note, the meter and
    // the one-time line are there, and the composer sends.
    assert!(find(&on, "wb-route-note").is_some());
    assert_eq!(
        text_of(find(&on, "wb-context").unwrap()),
        lw::NOT_YET,
        "copied replies are no reading"
    );
    assert!(find(&on, "wb-copy-continue").is_some());
    assert_eq!(
        find(&on, "wb-composer").unwrap()["props"]["send"],
        json!("Send")
    );
    drop(a);
    // The switch off: the off words and the held composer, never the one-time line.
    std::fs::write(w.data.join("workbench.toml"), "chat_only = false\n").unwrap();
    let mut b = app(&w);
    let off = page(&mut b, &cid);
    assert_unique_ids(&off);
    assert_eq!(
        text_of(find(&off, "wb-chatonly-off").unwrap()),
        lw::OFF_LINE
    );
    assert!(find(&off, "wb-copy-continue").is_none());
    assert!(find(&off, "wb-composer").unwrap()["props"]
        .get("send")
        .is_none());
    assert_eq!(
        find(&off, "wb-composer").unwrap()["props"]["hint"],
        json!(lw::OFF_HINT)
    );
    // The original deleted: the line ends where it should.
    let out = hub(
        &mut b,
        call(
            "ui.child.action",
            json!({"panel": format!("{PANEL}.{}", e.id)}),
        ),
    );
    ok(&out);
    let alone = page(&mut b, &cid);
    assert!(find(&alone, "wb-copy-original").is_none());
    assert_eq!(
        text_of(find(&alone, "wb-copy-of").unwrap())
            .split_once(" from ")
            .unwrap()
            .1,
        "a conversation that has since been deleted. This copy is the only one left."
    );
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_second_press_while_copying_changes_nothing() {
    let w = world("double", true);
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines("m")))]);
    let mut a = app(&w);
    let _ = page(&mut a, &e.id);
    ok(&press(&mut a, &e.id, "wb-copy"));
    ok(&press(&mut a, &e.id, "wb-copy-yes"));
    // Both again while the first is going: refused, nothing replaced.
    for node in ["wb-copy", "wb-copy-yes"] {
        let out = press(&mut a, &e.id, node);
        assert!(answer_of(&out).get("error").is_some(), "{node}: {out:?}");
    }
    pump_until(&mut a, "the copy", |a| a.layer().copy_of(&e.id).is_some());
    assert_eq!(a.layer().rows().len(), 1, "written once");
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn an_unreadable_link_table_holds_the_copies_instead_of_drawing_them_as_chats() {
    let w = world("links", true);
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines("m")))]);
    let mut a = app(&w);
    copy_it(&mut a, &e.id);
    let cid = copy_id(&a, &e.id);
    drop(a);
    let b_dir = app(&w).layer().dir().to_path_buf();
    hideout_converse::import::break_links_for_tests(&b_dir).unwrap();
    let b = app(&w);
    assert_eq!(b.layer().health(), hideout_workbench::layer::Health::Broken);
    assert!(b.layer().rows().is_empty());
    assert!(!b.layer().has(&cid));
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_read_stops_at_what_was_there_and_never_counts_a_torn_tail() {
    let w = world("upto", true);
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    let text = jsonl(&plain_lines("m"));
    legacy(&w, &[(e.clone(), format!("{text}{{\"dir\":\"out\",\"ki"))]);
    let path = w.data.join("transcripts").join(format!("{}.jsonl", e.id));
    let flag = std::sync::atomic::AtomicBool::new(false);
    // Up to the end of the whole lines: the half line after it is not a part that can't be read.
    let r = copy::read(&path, &e.folder, "m", Some(text.len() as u64), &flag).unwrap();
    assert_eq!(r.gaps, 0);
    // Without the limit it is one.
    assert_eq!(
        copy::read(&path, &e.folder, "m", None, &flag).unwrap().gaps,
        1
    );
}

#[test]
fn caps_on_lines_and_on_one_line_are_held_before_anything_is_parsed() {
    let w = world("caps", true);
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    let path = w.data.join("transcripts").join(format!("{}.jsonl", e.id));
    let flag = std::sync::atomic::AtomicBool::new(false);
    let caps = copy::Caps {
        file: 1 << 20,
        line: 4_096,
        lines: 50,
    };
    // Tiny lines, past the count.
    let tiny: String = (0..80).map(|_| "{}\n").collect();
    legacy(&w, &[(e.clone(), tiny)]);
    assert_eq!(
        copy::read_with(&path, &e.folder, "m", None, caps, &flag).unwrap_err(),
        copy::Failed::TooLong
    );
    // One huge line: a part that can't be read; the rest is copied, and nothing big is kept.
    let mut lines = plain_lines("m");
    let huge = format!(
        "{{\"dir\":\"in\",\"kind\":\"update\",\"x\":\"{}\"}}",
        "y".repeat(100_000)
    );
    let mut text = String::new();
    for (i, l) in lines.drain(..).enumerate() {
        if i == 3 {
            text.push_str(&huge);
            text.push('\n');
        }
        text.push_str(&format!("{l}\n"));
    }
    legacy(&w, &[(e.clone(), text)]);
    let caps = copy::Caps {
        file: 1 << 20,
        line: 4_096,
        lines: 1_000,
    };
    let r = copy::read_with(&path, &e.folder, "m", None, caps, &flag).unwrap();
    assert_eq!(r.gaps, 1);
    assert_eq!(r.messages(), 5);
    // A file over its cap is refused whole.
    let caps = copy::Caps {
        file: 100,
        ..copy::Caps::default()
    };
    assert_eq!(
        copy::read_with(&path, &e.folder, "m", None, caps, &flag).unwrap_err(),
        copy::Failed::TooLong
    );
}

// ---------------------------------------------------------------------------------------------
// Nothing in a copy runs: a counting route, a counting tool runner and a counting listener.

mod never_run {
    use super::*;
    use hideout_acp::Limits;
    use hideout_workbench::live::Setup;
    use hideout_workbench::route_local::{Held, LocalRoute, LocalSpec, Machine, Ran};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    pub struct Counting(pub AtomicUsize);

    impl Machine for Counting {
        fn list(&self, _: Duration) -> Option<Value> {
            self.0.fetch_add(1, Ordering::SeqCst);
            None
        }
        fn tool_present(&self) -> bool {
            self.0.fetch_add(1, Ordering::SeqCst);
            false
        }
        fn run_tool(&self, _: &[String], _: Duration) -> Ran {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ran::Exited(1)
        }
        fn free_vram_mib(&self) -> Option<u64> {
            self.0.fetch_add(1, Ordering::SeqCst);
            None
        }
        fn reserved_file(&self) -> bool {
            self.0.fetch_add(1, Ordering::SeqCst);
            false
        }
        fn lock(&self, _: &str, _: Duration, _: &mut dyn FnMut()) -> Option<Held> {
            self.0.fetch_add(1, Ordering::SeqCst);
            None
        }
    }

    pub fn live_app(w: &World, machine: Arc<Counting>, address: String) -> Service {
        let mut spec = LocalSpec::shipped();
        spec.address = address;
        let setup = Setup {
            spec: hideout_acp::claude_agent(),
            install: None,
            lookup: None,
            config_dir: w.root.join("engine-config"),
            extra_args: vec![],
            parent: Some(Arc::new(|_: &str| None)),
            limits: Limits::default(),
            route: Arc::new(Mutex::new(LocalRoute::new(spec))),
            machine,
            settings: Some(w.data.join("workbench.toml")),
            search: None,
        };
        Service::live(
            Store::open(&w.data).0,
            Engine::claude_local(MODEL),
            "i1",
            setup,
        )
        .with_old_folder(Some(w.old.clone()))
    }
}

#[test]
fn opening_and_copying_a_conversation_with_an_unfinished_step_runs_nothing() {
    use std::sync::atomic::Ordering;
    let w = world("never", true);
    let e = entry(&w, 1, "Open", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&open_step_lines()))]);
    // A listener nothing may connect to.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    listener.set_nonblocking(true).unwrap();
    let machine = std::sync::Arc::new(never_run::Counting::default());
    let mut a = never_run::live_app(&w, machine.clone(), address);
    let before = machine.0.load(Ordering::SeqCst);
    let line = copy_it(&mut a, &e.id);
    assert!(line.starts_with("Copied \"Open\""), "{line}");
    let cid = copy_id(&a, &e.id);
    let t = page(&mut a, &cid);
    assert!(
        find(&t, "t0-n2-o-line").is_some() || {
            let mut all = Vec::new();
            texts(&t, &mut all);
            all.iter().any(|(id, _)| id.ends_with("-o-line"))
        }
    );
    // The copy's page and a press that arrives anyway start nothing.
    let out = press(&mut a, &cid, "t0-open");
    let _ = out;
    for _ in 0..10 {
        a.pump(Duration::from_millis(20));
    }
    assert_eq!(
        machine.0.load(Ordering::SeqCst),
        before,
        "the route's tool, lock or listing was used"
    );
    assert!(
        listener.accept().is_err(),
        "something connected to the model's address"
    );
    assert!(a.layer().chat(&cid).is_some_and(|c| !c.running()));
    let _ = std::fs::remove_dir_all(&w.root);
}

// ---------------------------------------------------------------------------------------------
// Second review round: a write that outlives its original or its switch.

/// A copy hook that waits where the write takes its first step (`stage` is what it waits at: the
/// original's id, or `written:<id>`), says it is there, and goes on once `go` is set.
fn gate(
    stage: String,
) -> (
    hideout_workbench::layer::PurgeHook,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let (here, go) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let (h2, g2) = (here.clone(), go.clone());
    let hook = hideout_workbench::layer::PurgeHook(Arc::new(move |at: &str| {
        if at == stage {
            h2.store(true, Ordering::SeqCst);
            let end = Instant::now() + WAIT;
            while !g2.load(Ordering::SeqCst) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        Ok(())
    }));
    (hook, here, go)
}

fn delete_page(a: &mut Service, id: &str) {
    ok(&hub(
        a,
        call("ui.child.action", json!({"panel": format!("{PANEL}.{id}")})),
    ));
}

/// Pumps until the loop has taken what the threads sent and no purge runs: a few quiet rounds
/// in a row, each after a short pump, bounded by `WAIT`.
fn settle(a: &mut Service) {
    let end = Instant::now() + WAIT;
    let mut quiet = 0;
    while quiet < 6 {
        assert!(Instant::now() < end, "timed out waiting for the purges");
        a.pump(Duration::from_millis(25));
        if a.layer().purges_running() == 0 {
            quiet += 1;
        } else {
            quiet = 0;
        }
    }
}

#[test]
fn deleting_the_original_between_the_read_and_the_write_makes_no_copy() {
    use std::sync::atomic::Ordering;
    let w = world("between", true);
    let m = marker();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines(&m)))]);
    let mut a = app(&w);
    let (hook, here, go) = gate(e.id.clone());
    a.set_copy_hook(Some(hook));
    let _ = page(&mut a, &e.id);
    ok(&press(&mut a, &e.id, "wb-copy"));
    ok(&press(&mut a, &e.id, "wb-copy-yes"));
    pump_until(&mut a, "the write's thread", |_| {
        here.load(Ordering::SeqCst)
    });
    // Positive control: the words are in the original's transcript before it is deleted.
    assert!(
        !marker_in(&w.data.join("transcripts"), &m).is_empty(),
        "the marker isn't in the transcript, so the checks below prove nothing"
    );
    delete_page(&mut a, &e.id);
    go.store(true, Ordering::SeqCst);
    settle(&mut a);
    assert!(a.layer().rows().is_empty(), "a copy was listed");
    assert!(a.layer().copy_of(&e.id).is_none());
    assert!(
        files(&w.data).keys().all(|p| !is_db(p)),
        "a database for a copy nobody asked to keep"
    );
    assert!(
        marker_in(&w.data, &m).is_empty(),
        "{:?}",
        marker_in(&w.data, &m)
    );
    // Nothing is said, drawn or recreated for the deleted original.
    let _ = flushed(&mut a);
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_copy_written_just_as_its_original_is_deleted_is_removed_unseen_and_scrubbed() {
    use std::sync::atomic::Ordering;
    let w = world("justas", true);
    let m = marker();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines(&m)))]);
    let mut a = app(&w);
    let (hook, here, go) = gate(format!("written:{}", e.id));
    a.set_copy_hook(Some(hook));
    let _ = page(&mut a, &e.id);
    ok(&press(&mut a, &e.id, "wb-copy"));
    ok(&press(&mut a, &e.id, "wb-copy-yes"));
    pump_until(&mut a, "the committed write", |_| {
        here.load(Ordering::SeqCst)
    });
    // Positive controls: while the write is paused after its commit the words are in the copy's
    // database, and they are in the original's transcript before it is deleted.
    assert!(
        !marker_in(&w.data.join("converse"), &m).is_empty(),
        "the marker isn't in the copy's database, so the scrub below proves nothing"
    );
    assert!(
        !marker_in(&w.data.join("transcripts"), &m).is_empty(),
        "the marker isn't in the transcript"
    );
    delete_page(&mut a, &e.id);
    go.store(true, Ordering::SeqCst);
    settle(&mut a);
    assert!(a.layer().rows().is_empty(), "a copy was listed");
    assert!(a.layer().copy_of(&e.id).is_none());
    assert!(
        marker_in(&w.data.join("converse"), &m).is_empty(),
        "{:?}",
        marker_in(&w.data.join("converse"), &m)
    );
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn the_switch_turned_off_during_the_write_makes_no_copy_and_no_database() {
    use std::sync::atomic::Ordering;
    let w = world("switchmid", true);
    let m = marker();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines(&m)))]);
    let mut a = app(&w);
    let (hook, here, go) = gate(e.id.clone());
    a.set_copy_hook(Some(hook));
    let _ = page(&mut a, &e.id);
    ok(&press(&mut a, &e.id, "wb-copy"));
    ok(&press(&mut a, &e.id, "wb-copy-yes"));
    pump_until(&mut a, "the write's thread", |_| {
        here.load(Ordering::SeqCst)
    });
    std::fs::write(w.data.join("workbench.toml"), "chat_only = false\n").unwrap();
    go.store(true, Ordering::SeqCst);
    settle(&mut a);
    assert!(a.layer().rows().is_empty(), "a copy was listed");
    assert!(
        files(&w.data).keys().all(|p| !is_db(p)),
        "the switch was off, and a database was made"
    );
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_failure_said_while_the_page_was_closed_is_shown_once_when_it_opens() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let w = world("unseen", true);
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines("m")))]);
    let mut a = app(&w);
    // The write waits, then fails (a disk that can't be written).
    let (here, go) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let (h2, g2) = (here.clone(), go.clone());
    a.set_copy_hook(Some(hideout_workbench::layer::PurgeHook(Arc::new(
        move |_: &str| {
            h2.store(true, Ordering::SeqCst);
            while !g2.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(hideout_converse::store::StoreError::Corrupt(
                "no disk".into(),
            ))
        },
    ))));
    let _ = page(&mut a, &e.id);
    ok(&press(&mut a, &e.id, "wb-copy"));
    ok(&press(&mut a, &e.id, "wb-copy-yes"));
    pump_until(&mut a, "the write", |_| here.load(Ordering::SeqCst));
    // The page closes while it is written (a notification: no answer).
    let _ = hub(
        &mut a,
        json!({"jsonrpc": "2.0", "method": "ui.visibility",
               "params": {"panel": format!("{PANEL}.{}", e.id), "state": "closed"}}),
    );
    go.store(true, Ordering::SeqCst);
    settle(&mut a);
    let t = page(&mut a, &e.id);
    let said = find(&t, "wb-copy-said").map(text_of).unwrap_or_default();
    assert!(said.starts_with("Couldn't copy"), "{said:?}");
    assert_eq!(tone_of(&t, "wb-copy-said"), "attention");
    // Shown once.
    let t = page(&mut a, &e.id);
    assert!(find(&t, "wb-copy-said").is_none());
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_file_of_exactly_the_line_cap_is_read_and_one_more_line_is_too_long() {
    let w = world("capedge", true);
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    let path = w.data.join("transcripts").join(format!("{}.jsonl", e.id));
    let flag = std::sync::atomic::AtomicBool::new(false);
    let caps = copy::Caps {
        file: 1 << 20,
        line: 4_096,
        lines: 50,
    };
    let lines = |n: usize| -> String { (0..n).map(|_| "{}\n").collect() };
    legacy(&w, &[(e.clone(), lines(50))]);
    assert_ne!(
        copy::read_with(&path, &e.folder, "m", None, caps, &flag).err(),
        Some(copy::Failed::TooLong)
    );
    std::fs::write(&path, lines(51)).unwrap();
    assert_eq!(
        copy::read_with(&path, &e.folder, "m", None, caps, &flag).unwrap_err(),
        copy::Failed::TooLong
    );
    let _ = std::fs::remove_dir_all(&w.root);
}

// ---------------------------------------------------------------------------------------------
// Third review round.

fn copy_in(w: &World, e: &Entry, copy: &str) -> hideout_workbench::layer::CopyIn {
    hideout_workbench::layer::CopyIn {
        legacy_id: e.id.clone(),
        id: copy.to_string(),
        title: e.title.clone(),
        folder: e.folder.clone(),
        model: "Qwen 27B".into(),
        role: None,
        read: read(w, e).unwrap(),
    }
}

#[test]
fn a_cancelled_copy_never_removes_a_database_another_copy_committed_to() {
    use hideout_workbench::layer::{Copied, ImportJob, Layer};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    let w = world("twocopies", true);
    let m = marker();
    let (x, y) = (
        entry(&w, 1, "Hello", "Qwen 27B"),
        entry(&w, 2, "Other", "Qwen 27B"),
    );
    legacy(
        &w,
        &[
            (x.clone(), jsonl(&plain_lines(&m))),
            (y.clone(), jsonl(&plain_lines("other-words"))),
        ],
    );
    let mut layer = Layer::new(&w.data);
    let always: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(|| true);
    let job_x: Arc<Mutex<Option<ImportJob>>> = Arc::new(Mutex::new(Some(
        layer.import_job(copy_in(&w, &x, &id(0x81)), always),
    )));
    // Y started when there was no database. Before it opens anything, X writes and commits (and
    // makes the database); then Y's last word is no (its original was deleted).
    let calls = Arc::new(AtomicUsize::new(0));
    let (c2, x2) = (calls.clone(), job_x.clone());
    let go_y: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
        if c2.fetch_add(1, Ordering::SeqCst) == 0 {
            let job = x2.lock().unwrap().take().unwrap();
            assert!(matches!(job.run().unwrap(), Copied::New(..)));
            true
        } else {
            false
        }
    });
    assert!(!w
        .data
        .join("converse")
        .join("conversations.sqlite3")
        .exists());
    let job_y = layer.import_job(copy_in(&w, &y, &id(0x82)), go_y);
    assert!(matches!(job_y.run().unwrap(), Copied::Cancelled));
    layer.read();
    assert!(
        layer.copy_of(&x.id).is_some(),
        "X's copy was taken with Y's database"
    );
    assert!(layer.copy_of(&y.id).is_none());
    assert_eq!(layer.rows().len(), 1);
    assert!(!marker_in(&w.data.join("converse"), &m).is_empty());
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_copy_that_cant_be_marked_as_deleted_stays_owed_and_try_again_removes_it() {
    use std::sync::atomic::Ordering;
    let w = world("owedcopy", true);
    let m = marker();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines(&m)))]);
    let mut a = app(&w);
    let (hook, here, go) = gate(format!("written:{}", e.id));
    a.set_copy_hook(Some(hook));
    let _ = page(&mut a, &e.id);
    ok(&press(&mut a, &e.id, "wb-copy"));
    ok(&press(&mut a, &e.id, "wb-copy-yes"));
    pump_until(&mut a, "the committed write", |_| {
        here.load(Ordering::SeqCst)
    });
    // Nothing can be marked as deleted in the database from now on.
    hideout_converse::import::block_marks_for_tests(&w.data.join("converse"), true).unwrap();
    delete_page(&mut a, &e.id);
    go.store(true, Ordering::SeqCst);
    settle(&mut a);
    // Not listed as a copy, not dropped: owed, with its line and Try again.
    assert!(a.layer().rows().is_empty(), "a copy was listed");
    assert!(a.layer().copy_of(&e.id).is_none());
    let owed = a.layer().owed().to_vec();
    assert_eq!(owed.len(), 1, "{owed:?}");
    assert_eq!(owed[0].title, "Hello");
    let line = format!("wb-owed-{}", owed[0].id);
    let tree = a.page_tree();
    assert!(find(&tree, &line).is_some(), "the owed line is on the page");
    assert!(
        find(&tree, &format!("{line}-again")).is_some(),
        "with Try again"
    );
    assert!(!marker_in(&w.data.join("converse"), &m).is_empty());
    // Once the database can be marked again, Try again removes it.
    hideout_converse::import::block_marks_for_tests(&w.data.join("converse"), false).unwrap();
    ok(&hub(
        &mut a,
        call(
            "ui.event",
            json!({"panel": PANEL, "node": format!("{line}-again"), "kind": "click", "value": null}),
        ),
    ));
    pump_until(&mut a, "the purge", |a| a.layer().owed().is_empty());
    settle(&mut a);
    assert!(a.layer().rows().is_empty());
    assert!(
        marker_in(&w.data.join("converse"), &m).is_empty(),
        "{:?}",
        marker_in(&w.data.join("converse"), &m)
    );
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_copy_whose_list_cant_be_read_after_its_write_stays_owed_and_is_not_dropped() {
    use std::sync::atomic::Ordering;
    let w = world("unknowncopy", true);
    let m = marker();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines(&m)))]);
    let mut a = app(&w);
    let (hook, here, go) = gate(format!("written:{}", e.id));
    a.set_copy_hook(Some(hook));
    let _ = page(&mut a, &e.id);
    ok(&press(&mut a, &e.id, "wb-copy"));
    ok(&press(&mut a, &e.id, "wb-copy-yes"));
    pump_until(&mut a, "the committed write", |_| {
        here.load(Ordering::SeqCst)
    });
    // The links can't be read from now on: the list reads as empty and held.
    hideout_converse::import::break_links_for_tests(&w.data.join("converse")).unwrap();
    delete_page(&mut a, &e.id);
    go.store(true, Ordering::SeqCst);
    settle(&mut a);
    assert!(a.layer().rows().is_empty(), "a copy was listed");
    let owed = a.layer().owed().to_vec();
    assert_eq!(owed.len(), 1, "{owed:?}");
    assert_eq!(owed[0].title, "Hello");
    assert!(!marker_in(&w.data.join("converse"), &m).is_empty());
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_copy_committed_around_the_delete_is_purged_or_owed_after_a_restart() {
    use std::sync::atomic::Ordering;
    let w = world("restart", true);
    let m = marker();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines(&m)))]);
    let mut a = app(&w);
    let (hook, here, go) = gate(format!("written:{}", e.id));
    a.set_copy_hook(Some(hook));
    let _ = page(&mut a, &e.id);
    ok(&press(&mut a, &e.id, "wb-copy"));
    ok(&press(&mut a, &e.id, "wb-copy-yes"));
    pump_until(&mut a, "the committed write", |_| {
        here.load(Ordering::SeqCst)
    });
    assert!(!marker_in(&w.data.join("converse"), &m).is_empty());
    delete_page(&mut a, &e.id);
    // The app stops before it hears that the write ended: nothing purged the copy in memory.
    go.store(true, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(400));
    drop(a);
    let mut b = app(&w);
    let _ = row_notes(&b);
    settle(&mut b);
    assert!(
        b.layer().rows().is_empty(),
        "a copy was listed after a restart"
    );
    assert!(b.layer().copy_of(&e.id).is_none());
    assert!(
        marker_in(&w.data.join("converse"), &m).is_empty() || !b.layer().owed().is_empty(),
        "neither scrubbed nor owed"
    );
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_settings_file_that_cant_be_read_does_not_cancel_a_copy_started_with_the_switch_on() {
    use std::sync::atomic::Ordering;
    let w = world("unreadable", true);
    let m = marker();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines(&m)))]);
    let mut a = app(&w);
    let (hook, here, go) = gate(e.id.clone());
    a.set_copy_hook(Some(hook));
    let _ = page(&mut a, &e.id);
    ok(&press(&mut a, &e.id, "wb-copy"));
    ok(&press(&mut a, &e.id, "wb-copy-yes"));
    pump_until(&mut a, "the write's thread", |_| {
        here.load(Ordering::SeqCst)
    });
    // The settings file can't be read now (a folder stands where it is).
    let toml = w.data.join("workbench.toml");
    std::fs::remove_file(&toml).unwrap();
    std::fs::create_dir(&toml).unwrap();
    go.store(true, Ordering::SeqCst);
    settle(&mut a);
    assert_eq!(a.layer().rows().len(), 1, "the copy was taken");
    assert!(a.layer().copy_of(&e.id).is_some());
    assert!(a.layer().owed().is_empty());
    assert!(!marker_in(&w.data.join("converse"), &m).is_empty());
    // A file that says it is off still stops one; one that says on, or can't be read, doesn't.
    assert!(hideout_workbench::layer::switch_still_on(&w.data));
    std::fs::remove_dir(&toml).unwrap();
    std::fs::write(&toml, "chat_only = false\n").unwrap();
    assert!(!hideout_workbench::layer::switch_still_on(&w.data));
    std::fs::write(&toml, "chat_only = true\n").unwrap();
    assert!(hideout_workbench::layer::switch_still_on(&w.data));
    let _ = std::fs::remove_dir_all(&w.root);
}

/// A copy written and committed with its original deleted meanwhile, paused before the app hears
/// of it. `block`: nothing can be marked as deleted.
fn committed_then_deleted(
    w: &World,
    e: &Entry,
    block: bool,
    block_purges: bool,
) -> (Service, std::sync::Arc<std::sync::atomic::AtomicBool>) {
    use std::sync::atomic::Ordering;
    let mut a = app(w);
    let (hook, here, go) = gate(format!("written:{}", e.id));
    a.set_copy_hook(Some(hook));
    let _ = page(&mut a, &e.id);
    ok(&press(&mut a, &e.id, "wb-copy"));
    ok(&press(&mut a, &e.id, "wb-copy-yes"));
    pump_until(&mut a, "the committed write", |_| {
        here.load(Ordering::SeqCst)
    });
    if block {
        hideout_converse::import::block_marks_for_tests(&w.data.join("converse"), true).unwrap();
    }
    if block_purges {
        hideout_converse::import::block_purges_for_tests(&w.data.join("converse"), true).unwrap();
    }
    delete_page(&mut a, &e.id);
    (a, go)
}

#[test]
fn an_owed_copy_that_couldnt_be_marked_stays_owed_when_another_purge_ends() {
    let w = world("owedstays", true);
    let m = marker();
    let (e, f) = (
        entry(&w, 1, "Hello", "Qwen 27B"),
        entry(&w, 2, "Second", "Qwen 27B"),
    );
    legacy(
        &w,
        &[
            (e.clone(), jsonl(&plain_lines(&m))),
            (f.clone(), jsonl(&plain_lines("second-words"))),
        ],
    );
    let (mut a, go) = committed_then_deleted(&w, &e, true, false);
    go.store(true, std::sync::atomic::Ordering::SeqCst);
    settle(&mut a);
    assert_eq!(a.layer().owed().len(), 1);
    // Another conversation is copied and deleted: its purge ends.
    hideout_converse::import::block_marks_for_tests(&w.data.join("converse"), false).unwrap();
    let _ = copy_it(&mut a, &f.id);
    let second = copy_id(&a, &f.id);
    delete_page(&mut a, &second);
    settle(&mut a);
    let owed = a.layer().owed().to_vec();
    assert_eq!(owed.len(), 1, "{owed:?}");
    assert_eq!(owed[0].title, "Hello");
    let tree = a.page_tree();
    assert!(find(&tree, &format!("wb-owed-{}-again", owed[0].id)).is_some());
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn deleting_the_original_during_a_long_write_does_not_wait_for_the_database() {
    use std::sync::atomic::Ordering;
    let w = world("longwrite", true);
    let m = marker();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines(&m)))]);
    let mut a = app(&w);
    let (hook, here, go) = gate(e.id.clone());
    a.set_copy_hook(Some(hook));
    let _ = page(&mut a, &e.id);
    ok(&press(&mut a, &e.id, "wb-copy"));
    ok(&press(&mut a, &e.id, "wb-copy-yes"));
    pump_until(&mut a, "the write's thread", |_| {
        here.load(Ordering::SeqCst)
    });
    // Another writer holds the database for a long time: a wait on it would take seconds.
    let lock =
        hideout_converse::import::hold_write_lock_for_tests(&w.data.join("converse")).unwrap();
    let t = Instant::now();
    delete_page(&mut a, &e.id);
    let took = t.elapsed();
    assert!(
        took < Duration::from_millis(1000),
        "the delete waited {took:?}"
    );
    drop(lock);
    go.store(true, Ordering::SeqCst);
    settle(&mut a);
    assert!(a.layer().rows().is_empty(), "a copy was listed");
    assert!(a.layer().copy_of(&e.id).is_none());
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_quiet_purge_that_fails_says_the_copys_title_and_not_tried_again() {
    let w = world("quietfail", true);
    let m = marker();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines(&m)))]);
    let (mut a, go) = committed_then_deleted(&w, &e, false, true);
    // Its mark is written (off the loop) before the app hears of the write.
    std::thread::sleep(Duration::from_millis(500));
    go.store(true, std::sync::atomic::Ordering::SeqCst);
    settle(&mut a);
    assert!(a.layer().rows().is_empty());
    let owed = a.layer().owed().to_vec();
    assert_eq!(owed.len(), 1, "{owed:?}");
    assert_eq!(owed[0].title, "Hello");
    assert!(!owed[0].again, "said tried again, though nobody pressed it");
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_write_whose_id_was_marked_as_deleted_first_is_stopped_and_makes_no_database() {
    use hideout_workbench::layer::{mark_deleted, Copied, Layer};
    let w = world("markfirst", true);
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&plain_lines("words")))]);
    let dir = w.data.join("converse");
    mark_deleted(&dir, &id(0x91)).unwrap();
    let mut layer = Layer::new(&w.data);
    let job = layer.import_job(copy_in(&w, &e, &id(0x91)), std::sync::Arc::new(|| true));
    assert!(matches!(job.run().unwrap(), Copied::Cancelled));
    assert!(
        files(&w.data).keys().all(|p| !is_db(p)),
        "the stopped write left a database"
    );
    let _ = std::fs::remove_dir_all(&w.root);
}
