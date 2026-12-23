// SPDX-License-Identifier: MIT
//! The Workbench app of A3 (slice S1) as `hideout-workbench` builds it
//! (`hideout-panels/tests/vectors/workbench-service.json`, written by that crate's
//! `tests/service_vectors.rs`): its own page empty and with conversations, the list by folder
//! with Working and Waits for you, and a new conversation's page with and without a folder.
//! Through the real frame code with a mock feed, window-free; the review pictures at 100% and
//! 150% in both themes go to `HIDEOUT_REVIEW_DIR` (files `a3-s1-*.png`).
//!
//! What must hold: every page and list is taken and says what it carries; each button's
//! accessible name is its visible words; a mark is said in words.

use super::*;

/// The app's id: its own ribbon row, not Thicket's.
const APP: &str = "hideout.workbench";
/// Room for a whole page, so that nothing is left out for being scrolled away.
const TALL: (u32, u32) = (1280, 3000);
/// The review pictures' window.
const REVIEW: (u32, u32) = (1100, 820);

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-service.json"
    ))
    .unwrap()
}

/// A hub of `size` with the app registered on its page `own`, the list `list` sent and its
/// page on screen.
fn shown(name: &str, own: &str, list: &str, size: (u32, u32)) -> Bench {
    let mut b = Bench::with(temp_dir(&format!("wbsvc-{name}")), vectors());
    b.size = size;
    let params = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": PAGE, "slot": "page", "title": "Workbench", "icon": "chat",
         "tree": b.v["own"][own]}]}))
    .unwrap();
    b.router.push(Inbound::Register {
        call: 1,
        module: APP.into(),
        name: "Workbench".into(),
        declared: None,
        actions: None,
        params,
    });
    b.frames();
    let list: UiChildren = serde_json::from_value(b.v["lists"][list].clone()).unwrap();
    b.router.push(Inbound::Children {
        module: APP.into(),
        list,
    });
    b.frames();
    b.hub.open(TabId::panel(APP, PAGE));
    b.frames();
    b
}

/// Opens the child page `name` of the vectors and answers the hub's call with it.
fn open(b: &mut Bench, name: &str) {
    let page = b.v["pages"][name].clone();
    let panel = format!("{PAGE}.{}", words(&page, "child"));
    b.hub.open(TabId::panel(APP, panel.clone()));
    b.frames();
    let seq = b
        .router
        .take()
        .into_iter()
        .find_map(|o| match o {
            Outbound::ChildOpen(c) if c.params.panel == panel => Some(c.seq),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{name}: the page is not asked for"));
    b.router.push(Inbound::ChildOpened {
        module: APP.into(),
        seq,
        result: Ok(ChildOpened {
            child: None,
            title: words(&page, "title").to_string(),
            tree: page["tree"].clone(),
        }),
    });
    b.frames();
}

fn buttons(node: &Value, out: &mut Vec<String>) {
    if node["type"] == "button" {
        out.extend(node["props"]["label"].as_str().map(str::to_string));
    }
    for child in node["children"].as_array().into_iter().flatten() {
        buttons(child, out);
    }
}

/// The page says every text of `tree`, and each button is named by its words.
fn says_all(b: &Bench, what: &str, tree: &Value) {
    let mut texts = Vec::new();
    must_say(tree, &mut texts);
    assert!(!texts.is_empty(), "{what}");
    for text in texts {
        assert!(b.says(&text), "{what}: {text:?} not in {:?}", b.said());
    }
    let mut words = Vec::new();
    buttons(tree, &mut words);
    for w in words {
        assert!(
            b.said().contains(&w),
            "{what}: button {w:?} in {:?}",
            b.said()
        );
    }
}

#[test]
fn the_app_page_and_its_list_are_taken() {
    for (own, list) in [
        ("page_empty", "list_empty"),
        ("page_with", "list_groups_marks"),
        ("page_newer", "list_empty"),
        ("page_folder_both", "list_empty"),
        ("page_folder_torn", "list_empty"),
        // (#2151 item 5) A chat-only file saved by a newer Hideout: read here, and one that can't
        // be read right now.
        ("page_chat_read_only", "list_read_only"),
        ("page_chat_unreadable", "list_empty"),
    ] {
        let b = shown(&format!("own-{own}"), own, list, TALL);
        assert!(!b.says("Needs a newer Hideout"), "{own}: {:?}", b.said());
        says_all(&b, own, &b.v["own"][own].clone());
        assert!(b.says("+ New conversation"), "{own}: {:?}", b.said());
        for group in b.v["lists"][list]["groups"].as_array().unwrap() {
            assert!(b.says(words(group, "title")), "{list}: {:?}", b.said());
            assert!(b.says(words(group, "note")), "{list}: {:?}", b.said());
            for row in group["rows"].as_array().unwrap() {
                // TODO(follow-up hub PR): the hub draws a row's note only for marked rows
                // (shell_column.rs `row_name` and `row_ui`), so an unmarked row's note is not on
                // screen yet. Until that PR draws it ("title, note"), the note is checked in the
                // data the app sends, and the row by its title.
                if row["mark"] == "none" {
                    assert!(b.says(words(row, "title")), "{row}: {:?}", b.said());
                    if list == "list_read_only" {
                        assert!(
                            matches!(row["said"].as_str(), Some(n) if n.ends_with("read only")),
                            "a read-only row carries its note: {row}"
                        );
                    }
                    continue;
                }
                let name = match row["said"].as_str() {
                    Some(said) => format!("{}, {said}", words(row, "title")),
                    None => words(row, "title").to_string(),
                };
                assert!(b.said().contains(&name), "{name:?}: {:?}", b.said());
            }
        }
    }
}

#[test]
fn the_new_conversation_pages_are_taken() {
    for (name, own, list) in [
        ("new_draft", "page_with", "list_groups_marks"),
        ("new_no_folder", "page_with", "list_groups_marks"),
        ("sent_starting", "page_with", "list_groups_marks"),
        // (#2151 item 5) Pages of a newer Hideout's conversations: read-only, a cut reply, and
        // one with parts this version can't show.
        ("read_only_page", "page_chat_read_only", "list_read_only"),
        ("read_only_cut", "page_chat_read_only", "list_read_only"),
        ("read_only_cant", "page_chat_read_only", "list_read_only"),
        (
            "read_only_no_reply",
            "page_chat_read_only",
            "list_read_only",
        ),
    ] {
        let mut b = shown(&format!("child-{name}"), own, list, TALL);
        open(&mut b, name);
        assert!(!b.says("Needs a newer Hideout"), "{name}: {:?}", b.said());
        let tree = b.v["pages"][name]["tree"].clone();
        says_all(&b, name, &tree);
    }
}

/// The review pictures of every S1 state.
#[test]
fn renders_the_app_for_review() {
    let mut scenes: Vec<(&str, Bench)> = vec![
        (
            "list-empty",
            shown("png-list-empty", "page_empty", "list_empty", REVIEW),
        ),
        (
            "page-empty",
            shown("png-page-empty", "page_empty", "list_empty", REVIEW),
        ),
        (
            "page-newer",
            shown("png-page-newer", "page_newer", "list_empty", REVIEW),
        ),
        (
            "list-groups-marks",
            shown("png-marks", "page_with", "list_groups_marks", REVIEW),
        ),
    ];
    for (scene, own, list, page) in [
        ("new-draft", "page_with", "list_groups_marks", "new_draft"),
        ("new-no-folder", "page_empty", "list_empty", "new_no_folder"),
        (
            "sent-starting",
            "page_with",
            "list_groups_marks",
            "sent_starting",
        ),
    ] {
        let mut b = shown(&format!("png-{scene}"), own, list, REVIEW);
        open(&mut b, page);
        scenes.push((scene, b));
    }
    for (name, mut b) in scenes {
        if !draw_for_review(&format!("a3-s1-{name}"), &mut b) {
            return;
        }
    }
}
