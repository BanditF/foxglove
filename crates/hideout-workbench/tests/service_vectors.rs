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

fn panel(tree: &Value) -> hideout_contract::panel::Panel {
    serde_json::from_value(json!({"id": PANEL, "slot": "page", "title": "Workbench",
        "icon": "chat", "tree": tree}))
    .unwrap()
}

#[test]
fn the_s1_states_pass_the_contract_and_are_kept() {
    let (none, some) = (empty(), some());
    let own = json!({"page_empty": none.page_tree(), "page_with": some.page_tree(),
        "page_newer": newer().page_tree(), "page_folder_both": folder_both().page_tree(),
        "page_folder_torn": folder_torn().page_tree()});
    let lists = json!({
        "list_empty": serde_json::to_value(none.children()).unwrap(),
        "list_groups_marks": serde_json::to_value(some.children()).unwrap(),
    });
    let mut c = Conversation::new(PathBuf::from(DEN), "Claude", "default");
    c.send("Create hello.txt with one line.");
    let pages = json!({
        "new_draft": {"child": DRAFT, "title": "New conversation", "tree": some.draft_tree(Some(DEN))},
        "new_no_folder": {"child": DRAFT, "title": "New conversation", "tree": none.draft_tree(None)},
        "sent_starting": {"child": "c0000000000000000000000000000001",
            "title": "Create hello.txt with one line.", "tree": page(&c)},
    });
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
