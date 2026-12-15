//! The Long conversations section (C4a) in each of its states, as the hub draws it: checked
//! against the panel contract and kept as `hideout-panels/tests/vectors/workbench-long.json` for
//! the hub's render tests (hideout-shell `workbench_long_tests.rs`). `HIDEOUT_BLESS=1` writes the
//! file again; otherwise it must match.
//!
//! What must hold: every page passes the contract's checks; each control's words are its
//! accessible name and its note follows it; the section says "app" and "Claude", and Thicket only
//! in the one line about a missing program; every state that needs the user says what to do next.

use std::path::PathBuf;

use hideout_workbench::engines;
use hideout_workbench::long::{self, Hold, Long};
use hideout_workbench::route_local::Readiness;
use hideout_workbench::settings::Damage;
use serde_json::{json, Value};

const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-long.json";

/// The Workbench page's stand-in: its heading, Engines, and the section under test.
fn page(l: &Long, hold: Hold) -> Value {
    let gaming = hold == Hold::Gaming;
    let reserved = hold == Hold::Reserved;
    json!({"type": "column", "id": "workbench", "children": [
        {"type": "markdown", "id": "wb-heading", "props": {"text": "# Workbench"}},
        {"type": "label", "id": "wb-lead",
         "props": {"text": "Start a conversation with Claude about a folder on this PC."}},
        engines::section(&Readiness::Ready, reserved, gaming, "Claude", None),
        long::section(l, hold, &long::Folders::default()),
    ]})
}

fn states() -> Vec<(&'static str, Value)> {
    let d = Long::default;
    vec![
        ("first_run", page(&d(), Hold::None)),
        (
            "everything_off",
            page(
                &Long {
                    auto_compact: false,
                    search: false,
                    ..d()
                },
                Hold::None,
            ),
        ),
        ("gaming", page(&d(), Hold::Gaming)),
        ("reserved", page(&d(), Hold::Reserved)),
        ("no_program", page(&d(), Hold::NoProgram)),
        (
            "damaged_field",
            page(
                &Long {
                    damage: Damage::Fields,
                    ..d()
                },
                Hold::None,
            ),
        ),
        (
            "damaged_file",
            page(
                &Long {
                    damage: Damage::File,
                    ..d()
                },
                Hold::None,
            ),
        ),
        (
            "set_aside",
            page(
                &Long {
                    aside: Some(PathBuf::from(
                        r"C:\Users\you\AppData\Local\Hideout\workbench\workbench.toml.unreadable-1765370000000",
                    )),
                    ..d()
                },
                Hold::None,
            ),
        ),
        (
            "set_by_hand",
            page(
                &Long {
                    max_files: 35_000,
                    max_text_mb: 2048,
                    ..d()
                },
                Hold::None,
            ),
        ),
    ]
}

fn panel(tree: &Value) -> hideout_contract::panel::Panel {
    serde_json::from_value(
        json!({"id": "workbench", "slot": "page", "title": "Workbench",
        "icon": "chat", "tree": tree}),
    )
    .unwrap()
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

#[test]
fn the_pages_pass_the_contract_and_are_kept_for_the_hubs_render_tests() {
    let mut kept = serde_json::Map::new();
    for (name, tree) in states() {
        hideout_contract::panel::validate(&panel(&tree), &hideout_contract::panel::LIMITS)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        kept.insert(name.into(), tree);
    }
    let v = json!({
        "reply": {"panel": "none", "text": ""},
        "pages": kept,
        // What the page answers when a save fails: the hub puts the control back and says it.
        "refusals": {
            "save": long::SAVE_FAILED,
            "save_locked": long::save_locked_words(std::path::Path::new(
                r"C:\Users\you\AppData\Local\Hideout\workbench\workbench.toml",
            )),
        },
    });
    let text = serde_json::to_string_pretty(&v).unwrap() + "\n";
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(VECTORS);
    if std::env::var_os("HIDEOUT_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        on_disk.replace("\r\n", "\n") == text,
        "{} is not what the pages are now; run with HIDEOUT_BLESS=1 and review the diff",
        path.display()
    );
}

#[test]
fn each_control_is_followed_by_its_note_and_the_keyboard_order_is_the_plans() {
    for (name, tree) in states() {
        let section = find(&tree, "wb-lc").unwrap();
        let kids: Vec<(&str, &str)> = section["children"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["id"].as_str().unwrap_or_default(),
                    c["type"].as_str().unwrap_or_default(),
                )
            })
            .collect();
        let controls: Vec<&str> = kids
            .iter()
            .filter(|(_, t)| matches!(*t, "toggle" | "choice"))
            .map(|(i, _)| *i)
            .collect();
        let want: &[&str] = if name == "everything_off" {
            &["wb-lc-summarize", "wb-lc-search"]
        } else {
            &[
                "wb-lc-summarize",
                "wb-lc-search",
                "wb-lc-max-files",
                "wb-lc-max-text",
            ]
        };
        assert_eq!(controls, want, "{name}");
        let at = |id: &str| kids.iter().position(|(i, _)| *i == id).unwrap();
        assert_eq!(
            at("wb-lc-summarize-note"),
            at("wb-lc-summarize") + 1,
            "{name}"
        );
        assert_eq!(at("wb-lc-history-note"), at("wb-lc-history") + 1, "{name}");
        assert_eq!(at("wb-lc-search-note"), at("wb-lc-search") + 1, "{name}");
        assert_eq!(kids.last().unwrap().0, "wb-lc-applies", "{name}");
        // The state line sits right under the search note, before the caps.
        if find(section, "wb-lc-search-state").is_some() {
            assert_eq!(
                at("wb-lc-search-state"),
                at("wb-lc-search-note") + 1,
                "{name}"
            );
            assert_eq!(
                at("wb-lc-max-files"),
                at("wb-lc-search-state") + 1,
                "{name}"
            );
        }
        // The damaged line is the first thing under the title.
        if name.starts_with("damaged") {
            assert_eq!(at("wb-lc-damaged"), 1, "{name}");
        }
        if name == "set_aside" {
            assert_eq!(at("wb-lc-aside"), 1, "{name}");
        }
        // The Engines section above says its own state; this one never repeats Gaming mode's
        // line for a conversation or draws a number it doesn't have.
        let text = serde_json::to_string(section).unwrap().to_lowercase();
        assert!(!text.contains(" 0 mb"), "{name}");
    }
}

// ---------------------------------------------------------------------------------------------
// C4b: the folders under the search toggle.

const FOLDER_VECTORS: &str = "../hideout-panels/tests/vectors/workbench-folders.json";

/// A scratch folder next to the test binary, inside the target folder (never %TEMP%). Unique per
/// call (name, process id and a counter): tests run in parallel threads, and two sharing a folder
/// deleted and rewrote each other's status files (#1801).
fn scratch(name: &str) -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-folders-{name}-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes the search program's `status.json` for `folder`, as it writes it (C4b: with `why` and
/// `limit`; `None` for either leaves the key out, as the program before C4b did).
fn status_file(
    search: &std::path::Path,
    folder: &str,
    state: &str,
    line: &str,
    why: Option<&str>,
    limit: Option<u64>,
) {
    let dir = search.join("index").join(folders::folder_key(folder));
    std::fs::create_dir_all(&dir).unwrap();
    let mut v = json!({"state": state, "line": line, "done": 0, "total": 0, "folder": folder});
    if let Some(w) = why {
        v["why"] = json!(w);
    }
    if let Some(n) = limit {
        v["limit"] = json!(n);
    }
    std::fs::write(dir.join("status.json"), v.to_string()).unwrap();
}

/// The page with the folders of `paths` under the toggle, drawn from real status files.
fn folder_page(search: &std::path::Path, paths: &[&str], l: &Long, hold: Hold) -> Value {
    let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
    // A drive root and a share are never searched, as `search::too_broad` says.
    let broad = |p: &std::path::Path| hideout_workbench::search::too_broad(p, None);
    let f = long::folder_rows(&paths, l, search, &broad);
    let mut page = page(l, hold);
    let section = find_mut(&mut page, "wb-lc").unwrap();
    *section = long::section(l, hold, &f);
    page
}

fn find_mut<'a>(n: &'a mut Value, id: &str) -> Option<&'a mut Value> {
    if n["id"] == id {
        return Some(n);
    }
    // (`get_mut`: indexing a missing key of a mutable value would add a null.)
    n.get_mut("children")?
        .as_array_mut()
        .into_iter()
        .flatten()
        .find_map(|c| find_mut(c, id))
}

fn folder_states() -> Vec<(&'static str, Value)> {
    let dir = scratch("vectors");
    let s = dir.as_path();
    let d = Long::default;
    let (fox, big, sites) = (
        r"C:\Users\you\code\foxglove",
        r"C:\Users\you\Documents\scans",
        "D:\\",
    );
    // Three folders: one ready, one over the file limit, one a whole drive.
    status_file(s, fox, "ready", "", Some(""), Some(0));
    status_file(
        s,
        big,
        "off",
        "Search is off for this folder: more than 20,000 files.",
        Some("files"),
        Some(20_000),
    );
    let three = folder_page(s, &[fox, big, sites], &d(), Hold::None);
    // Over the text limit too, and a folder that is still being read, and one that errored.
    let (notes, music, mail) = (
        r"C:\Users\you\notes",
        r"C:\Users\you\music-projects\2026\albums\summer\stems",
        r"C:\Users\you\mail",
    );
    status_file(s, notes, "off", "x", Some("text"), Some(200));
    status_file(s, music, "building", "", Some(""), Some(0));
    status_file(
        s,
        mail,
        "error",
        "Search couldn't read this folder's files just now.",
        Some(""),
        Some(0),
    );
    let states = folder_page(s, &[fox, notes, music, mail], &d(), Hold::None);
    // Twelve folders: ten get a toggle, the rest are counted.
    let names: Vec<String> = (1..=12)
        .map(|i| format!(r"C:\Users\you\code\project-{i:02}"))
        .collect();
    status_file(s, &names[1], "off", "x", Some("files"), Some(20_000));
    status_file(s, &names[2], "partial", "", Some(""), Some(0));
    status_file(
        s,
        &names[4],
        "paused",
        "Search is paused",
        Some(""),
        Some(0),
    );
    status_file(s, &names[5], "error", "x", Some(""), Some(0));
    let twelve_paths: Vec<&str> = names.iter().map(String::as_str).collect();
    let twelve = folder_page(s, &twelve_paths, &d(), Hold::None);
    // A program from before C4b: no reason, its own line.
    let (old_a, old_b) = (r"C:\Users\you\old-a", r"C:\Users\you\old-b");
    status_file(s, old_a, "off", "Search is off for this folder: more than 20,000 files. Open a smaller folder, or ask for a higher limit when the app has a search setting.", None, None);
    status_file(s, old_b, "ready", "", None, None);
    let older = folder_page(s, &[old_a, old_b], &d(), Hold::None);
    // Names that mean harm: markup, control characters, a right-to-left override, a very long
    // path, and a status file that says the same.
    let evil =
        "C:\\Users\\you\\<b>bold</b> **x** [a](http://example.invalid)\u{202E}gnp.exe\u{0}\u{7}\n";
    let long_name = format!(
        r"C:\Users\you\{}\deep\project",
        "very-long-folder-name-".repeat(8)
    );
    status_file(s, evil, "off", "<script>alert(1)</script> **Click** \u{202E}here\u{0}\n[run](file:///c:/x) and then a very long tail ".repeat(8).as_str(), Some(""), None);
    let hostile = folder_page(
        s,
        &[evil, &long_name, r"\\server\share\team"],
        &d(),
        Hold::None,
    );
    // Some folders off by the user: their toggles are unticked and show no old status.
    let some_off = folder_page(
        s,
        &[fox, big, notes],
        &Long {
            off: vec![big.to_string(), notes.to_lowercase()],
            ..d()
        },
        Hold::None,
    );
    // Search off: the folders go with the rest of the rows below the toggle.
    let search_off = folder_page(
        s,
        &[fox, big],
        &Long {
            search: false,
            ..d()
        },
        Hold::None,
    );
    // The limits raised since the program said a folder was over: nothing is said.
    let raised = folder_page(
        s,
        &[big],
        &Long {
            max_files: 50_000,
            ..d()
        },
        Hold::None,
    );
    let _ = std::fs::remove_dir_all(dir);
    vec![
        ("three", three),
        ("states", states),
        ("twelve", twelve),
        ("older_tool", older),
        ("hostile", hostile),
        ("some_off", some_off),
        ("search_off", search_off),
        ("limit_raised", raised),
    ]
}

use hideout_workbench::folders;

#[test]
fn the_folder_pages_pass_the_contract_and_are_kept_for_the_hubs_render_tests() {
    let mut kept = serde_json::Map::new();
    for (name, tree) in folder_states() {
        hideout_contract::panel::validate(&panel(&tree), &hideout_contract::panel::LIMITS)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        kept.insert(name.into(), tree);
    }
    let text = serde_json::to_string_pretty(&json!({"pages": kept})).unwrap() + "\n";
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FOLDER_VECTORS);
    if std::env::var_os("HIDEOUT_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        on_disk.replace("\r\n", "\n") == text,
        "{} is not what the pages are now; run with HIDEOUT_BLESS=1 and review the diff",
        path.display()
    );
}

/// All the words the folder rows put on a page: labels, lines and the notes between them.
fn folder_words(section: &Value) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for c in section["children"].as_array().unwrap() {
        let id = c["id"].as_str().unwrap_or_default();
        if id.starts_with("wb-lc-f-") || id == "wb-lc-folders-title" {
            let p = &c["props"];
            let text = p["label"]
                .as_str()
                .or(p["text"].as_str())
                .unwrap_or_default();
            out.push((
                id.into(),
                c["type"].as_str().unwrap_or_default().into(),
                text.into(),
            ));
        }
    }
    out
}

#[test]
fn the_folder_rows_are_in_order_say_each_state_and_never_carry_hostile_text() {
    let pages: std::collections::BTreeMap<_, _> = folder_states().into_iter().collect();
    let words = |name: &str| folder_words(find(&pages[name], "wb-lc").unwrap());

    // Three: the title, then each folder's toggle (or line) with its state under it.
    let three = words("three");
    let kinds: Vec<(&str, &str)> = three
        .iter()
        .map(|(_, t, x)| (t.as_str(), x.as_str()))
        .collect();
    assert_eq!(kinds[0], ("label", "Search these folders:"));
    assert_eq!(kinds[1].0, "toggle");
    assert_eq!(kinds[2].0, "toggle");
    assert!(kinds[3].1.contains("More than 20,000 files, so it isn't searched. Raise Most files in a folder above to search it."));
    assert_eq!(kinds[3].0, "label");
    assert_eq!(
        kinds[4].1,
        r"D:\: not searched, because it's a whole drive, a network share or your home folder."
    );
    assert_eq!(
        kinds.len(),
        5,
        "a ready folder has no line, a drive no toggle: {kinds:?}"
    );
    // The folder toggles come after the caps and before the applies line.
    let section = find(&pages["three"], "wb-lc").unwrap();
    let ids: Vec<&str> = section["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    let at = |id: &str| ids.iter().position(|i| *i == id).unwrap();
    assert_eq!(at("wb-lc-folders-title"), at("wb-lc-limits-note") + 1);
    assert_eq!(*ids.last().unwrap(), "wb-lc-applies");

    // Twelve: ten toggles and the count of the rest.
    let twelve = words("twelve");
    assert_eq!(twelve.iter().filter(|(_, t, _)| t == "toggle").count(), 10);
    assert_eq!(
        twelve.last().unwrap().2,
        "2 more folders, used less recently, keep their own setting. Start a conversation in one to list it here."
    );
    // States: over text, still reading, error, in the plan's words.
    let all: String = words("states")
        .iter()
        .map(|(_, _, x)| x.clone())
        .collect::<Vec<_>>()
        .join("\n");
    for want in [
        "More than 200 MB of text, so it isn't searched. Raise Most text in a folder above to search it.",
        "Still reading this folder's files. They are searchable as they are done.",
        "Search couldn't read this folder's files just now. It tries again when something changes.",
    ] {
        assert!(all.contains(want), "{want}");
    }
    // An older program (no reason given): the app's own words, never the program's text.
    let older = words("older_tool");
    assert!(
        older.iter().any(|(_, _, x)| x == long::OFF_NO_REASON),
        "{older:?}"
    );
    assert!(!older
        .iter()
        .any(|(_, _, x)| x.contains("ask for a higher limit")));
    // Turned off by the user: unticked, no status line; search off: no folder rows at all.
    let off = pages["some_off"].clone();
    let toggles: Vec<bool> = find(&off, "wb-lc").unwrap()["children"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| {
            c["id"].as_str().is_some_and(|i| i.starts_with("wb-lc-f-")) && c["type"] == "toggle"
        })
        .map(|c| c["props"]["value"].as_bool().unwrap())
        .collect();
    assert_eq!(toggles, [true, false, false]);
    assert!(
        !words("some_off")
            .iter()
            .any(|(_, _, x)| x.contains("More than") || x.contains("Still reading")),
        "a folder turned off shows no old status"
    );
    assert!(words("search_off").is_empty());
    assert!(!words("limit_raised")
        .iter()
        .any(|(_, _, x)| x.contains("More than")));

    // Hostile text: no control or hiding characters, nothing past the bounds, the path cut from the left.
    for (id, _, text) in words("hostile") {
        assert!(
            !text
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{202E}' | '\u{200B}' | '\u{2066}')),
            "{id}: {text:?}"
        );
        assert!(
            text.chars().count() <= 200,
            "{id}: {} chars",
            text.chars().count()
        );
    }
    let h = words("hostile");
    // The hostile program line never reaches the page: the app's words stand in for it.
    assert!(h.iter().any(|(_, _, x)| x == long::OFF_NO_REASON), "{h:?}");
    assert!(!h
        .iter()
        .any(|(_, _, x)| x.contains("script") || x.contains("Click")));
    assert!(h
        .iter()
        .any(|(_, t, x)| t == "toggle" && x.starts_with('…') && x.chars().count() == 70));
    // Every sentence the rows say names nothing internal.
    // (The hostile page is left out: its words are the user's and the program's, by design.)
    for (id, _, text) in pages
        .keys()
        .filter(|k| **k != "hostile")
        .flat_map(|k| words(k))
    {
        let lower = text.to_lowercase();
        for banned in [
            "hideout",
            "thicket",
            "sdk",
            "acp",
            "mcp",
            "lm studio",
            "index",
            "compaction",
            "session",
            "engine",
        ] {
            assert!(!lower.contains(banned), "{id}: {text:?} says {banned}");
        }
    }
}
