//! The Workbench app's own page, list and new-conversation page (A3 S1) in each state the UX
//! plan names, kept as `hideout-panels/tests/vectors/workbench-service.json` for the hub's
//! render tests (hideout-shell `workbench_service_tests.rs`). `HIDEOUT_BLESS=1` writes the
//! file again; otherwise it must match.
//!
//! What must hold: every tree passes the contract's checks and every list is kept by the hub
//! as sent; the words are the plan's (§4.2 A, B, C, D).

use std::path::PathBuf;

use hideout_workbench::conversation::Conversation;
use hideout_workbench::page::page;
use hideout_workbench::service::{Engine, RowMark, Service, PANEL};
use hideout_workbench::store::{Entry, ModelPin, Store, TitleFrom};
use serde_json::{json, Value};

const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-service.json";
const MODEL: &str = "qwen/qwen4-35b-a3b";
const DEN: &str = "C:\\dev\\fox-den";
/// The draft pages' child id.
const DRAFT: &str = "d0000000000000000000000000000001";

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-vec-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn entry(n: u8, folder: &str, title: &str, at: u64) -> Entry {
    Entry {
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
        created: at,
        last_active: at,
        memory: Default::default(),
        role: None,
        ws: None,
    }
}

fn empty() -> Service {
    let dir = scratch("empty");
    let s = Service::new(Store::open(&dir).0, Engine::claude_local(MODEL), "i1");
    let _ = std::fs::remove_dir_all(&dir);
    s
}

/// A store from a newer Hideout: read, never written.
fn newer() -> Service {
    let dir = scratch("newer");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("conversations.json"), b"{\"version\":9}").unwrap();
    let s = Service::new(Store::open(&dir).0, Engine::claude_local(MODEL), "i1");
    let _ = std::fs::remove_dir_all(&dir);
    s
}

/// (#1989) Both data folders hold conversations: the older one is shown and the page says so.
fn folder_both() -> Service {
    let dir = scratch("folder-both");
    let s = Service::new(Store::open(&dir).0, Engine::claude_local(MODEL), "i1");
    let _ = std::fs::remove_dir_all(&dir);
    s.with_folder_note(Some(hideout_workbench::migrate::Note::Both))
}

/// (#2006) An unfinished copy sits in the data root: the old folder is open read-only.
fn folder_torn() -> Service {
    // A folder that is never made (nothing is made by this open): the note names it.
    let dir = PathBuf::from(r"C:\Users\fox\AppData\Local\Hideout\workbench");
    let (store, _) = Store::open_unfinished(&dir, hideout_workbench::store::replace_file);
    Service::new(store, Engine::claude_local(MODEL), "i1")
        .with_folder_note(Some(hideout_workbench::migrate::Note::Torn))
}

/// Three folders, six conversations, one working and one waiting.
fn some() -> Service {
    let dir = scratch("some");
    let mut store = Store::open(&dir).0;
    for e in [
        entry(1, DEN, "Create hello.txt with one line.", 600),
        entry(2, DEN, "Why does the left half stop typing after a flash?", 500),
        entry(3, DEN, "Rename the palette settings to match the docs", 100),
        entry(4, "C:\\dev\\keeb-firmware", "Add a battery dimming step for the right half", 550),
        entry(5, "C:\\dev\\keeb-firmware", "", 90),
        entry(6, "D:\\notes\\garden plan", "Sort the seed list by sowing month and add a column for where each one goes in the beds", 300),
    ] {
        store.put(e).unwrap();
    }
    let mut s = Service::new(store, Engine::claude_local(MODEL), "i1");
    s.mark("c0000000000000000000000000000001", RowMark::Working);
    s.mark("c0000000000000000000000000000004", RowMark::Waits);
    let _ = std::fs::remove_dir_all(&dir);
    s
}

/// (#2151 item 5) A chat-only file saved by a newer Hideout, as the Workbench reads it: Alpha and
/// Beta, a reply that was cut, one deleted conversation still owed a clean-up, and (with
/// `left_out`) a row this version can't read. With `journal` a rollback journal waits, so the file
/// can't be read right now. Returns the app and the id of each conversation.
fn newer_chat_only(name: &str, left_out: bool, journal: bool) -> (Service, [String; 4]) {
    let dir = scratch(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("workbench.toml"), "chat_only = true\n").unwrap();
    let ids = [
        "a0000000000000000000000000000001".to_string(),
        "a0000000000000000000000000000002".to_string(),
        "a0000000000000000000000000000004".to_string(),
        "a0000000000000000000000000000005".to_string(),
    ];
    let den = DEN.replace('\'', "''");
    let extra = if left_out {
        "INSERT INTO conversations VALUES ('zz', 'standard');
         INSERT INTO conv_meta (conversation_id, title, folder, model, created_at, updated_at)
             VALUES ('zz', x'ff00', NULL, NULL, 1, 1);"
    } else {
        ""
    };
    let sql = format!(
        "INSERT INTO conversations VALUES ('{a}', 'standard'), ('{b}', 'history_only'),
                                         ('{d}', 'standard'), ('x', 'standard'),
                                         ('{u}', 'standard');
         INSERT INTO conv_meta VALUES
             ('{a}', 'Why does the left half stop typing?', '{den}', 'Qwen 27B', 10, 300),
             ('{b}', 'Sort the seed list', 'D:\\notes\\garden plan', 'Qwen 27B', 20, 200),
             ('{d}', 'Add a battery dimming step', '{den}',
              'Qwen 27B' || char(31) || char(31) || '0:off', 40, 100),
             ('{u}', 'Is anyone there', '{den}', 'Qwen 27B', 50, 90);
         INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body) VALUES
             ('{a}', 'node', 0, NULL, 'user', 'Why does the left half stop typing after a flash?'),
             ('{a}', 'node', 1, 0, 'assistant', 'The half lost its pairing. Press reset twice.'),
             ('{b}', 'node', 0, NULL, 'user', 'Sort the seed list by sowing month.'),
             ('{b}', 'node', 1, 0, 'assistant', 'Here it is, month by month.'),
             ('{d}', 'node', 0, NULL, 'user', 'Add a battery dimming step for the right half.'),
             ('{d}', 'node', 1, 0, 'assistant', 'A dimming step needs a'),
             ('{b}', 'redaction', 2, 1, 'user', 'x'),
             ('{u}', 'node', 0, NULL, 'user', 'Is anyone there?'),
             ('x', 'node', 0, NULL, 'user', 'deleted');
         INSERT INTO tombstones (conversation_id, at) VALUES ('x', 5);
         ALTER TABLE conv_meta ADD COLUMN colour TEXT;
         {extra}
         UPDATE schema_version SET version = {v}, read_floor = {f};",
        a = ids[0],
        b = ids[1],
        d = ids[2],
        u = ids[3],
        v = hideout_converse::store::SCHEMA_VERSION + 1,
        f = hideout_converse::store::SCHEMA_VERSION,
    );
    hideout_converse::import::run_sql_for_tests(&dir.join("converse"), &sql).unwrap();
    if journal {
        std::fs::write(
            dir.join("converse").join("conversations.sqlite3-journal"),
            b"an unfinished journal",
        )
        .unwrap();
    }
    let s = Service::new(Store::open(&dir).0, Engine::claude_local(MODEL), "i1");
    (s, ids)
}

/// A child page as the hub gets it from `ui.child.open`.
fn opened(s: &mut Service, id: &str) -> Value {
    use foxglove_plugin::hideout::Session;
    let mut session = Session::new(std::io::empty(), Vec::new());
    let msg = json!({"jsonrpc": "2.0", "id": 7, "method": "ui.child.open",
                     "params": {"panel": format!("{PANEL}.{id}")}});
    session.handle_line(&msg.to_string(), s).unwrap();
    s.flush(&mut session).unwrap();
    let out = String::from_utf8(session.writer_mut().to_vec()).unwrap();
    let answer: Value = out
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .find(|m| m["id"] == 7)
        .expect("an answer");
    assert!(answer.get("error").is_none(), "{answer}");
    json!({"child": id, "title": answer["result"]["title"], "tree": answer["result"]["tree"]})
}

fn panel(tree: &Value) -> hideout_contract::panel::Panel {
    serde_json::from_value(json!({"id": PANEL, "slot": "page", "title": "Workbench",
        "icon": "chat", "tree": tree}))
    .unwrap()
}

#[test]
fn the_s1_states_pass_the_contract_and_are_kept() {
    let (none, some) = (empty(), some());
    // (#2151 item 5) The newer file read here: Engines names it, the list has no trash can, a page
    // is read-only; and one that can't be read right now.
    let (mut ro, ids) = newer_chat_only("readonly", true, false);
    let (busy, _) = newer_chat_only("busy", false, true);
    let mut own = json!({"page_empty": none.page_tree(), "page_with": some.page_tree(),
        "page_newer": newer().page_tree(), "page_folder_both": folder_both().page_tree(),
        "page_folder_torn": folder_torn().page_tree()});
    own["page_chat_read_only"] = ro.page_tree();
    own["page_chat_unreadable"] = busy.page_tree();
    let mut lists = json!({
        "list_empty": serde_json::to_value(none.children()).unwrap(),
        "list_groups_marks": serde_json::to_value(some.children()).unwrap(),
    });
    lists["list_read_only"] = serde_json::to_value(ro.children()).unwrap();
    let mut c = Conversation::new(PathBuf::from(DEN), "Claude", "default");
    c.send("Create hello.txt with one line.");
    let mut pages = json!({
        "new_draft": {"child": DRAFT, "title": "New conversation", "tree": some.draft_tree(Some(DEN))},
        "new_no_folder": {"child": DRAFT, "title": "New conversation", "tree": none.draft_tree(None)},
        "sent_starting": {"child": "c0000000000000000000000000000001",
            "title": "Create hello.txt with one line.", "tree": page(&c)},
    });
    pages["read_only_page"] = opened(&mut ro, &ids[0]);
    pages["read_only_cut"] = opened(&mut ro, &ids[2]);
    // A page with a part this version can't show.
    pages["read_only_cant"] = opened(&mut ro, &ids[1]);
    // A message with no reply and no kept cut.
    pages["read_only_no_reply"] = opened(&mut ro, &ids[3]);
    let _ = std::fs::remove_dir_all(scratch("readonly"));
    let _ = std::fs::remove_dir_all(scratch("busy"));
    for tree in own.as_object().unwrap().values() {
        hideout_contract::panel::validate(&panel(tree), &hideout_contract::panel::LIMITS).unwrap();
    }
    for p in pages.as_object().unwrap().values() {
        hideout_contract::panel::validate(&panel(&p["tree"]), &hideout_contract::panel::LIMITS)
            .unwrap();
    }
    for list in lists.as_object().unwrap().values() {
        let parsed: hideout_contract::messages::UiChildren =
            serde_json::from_value(list.clone()).unwrap();
        assert_eq!(
            hideout_contract::children::accept(parsed.clone()).unwrap(),
            parsed
        );
    }
    let marks = &lists["list_groups_marks"]["groups"];
    assert_eq!(marks[0]["title"], "fox-den");
    assert_eq!(marks[0]["rows"][0]["said"], "Working");
    assert_eq!(marks[1]["rows"][0]["said"], "Waits for you");
    assert_eq!(
        marks[1]["rows"][1]["title"], "New conversation",
        "no title yet"
    );
    let v =
        json!({"reply": {"panel": "none", "text": ""}, "own": own, "lists": lists, "pages": pages});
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
