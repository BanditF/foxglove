// SPDX-License-Identifier: MIT
//! Earlier conversations in the Workbench (A3 S7) as `hideout-workbench` builds them
//! (`hideout-panels/tests/vectors/workbench-earlier.json`, written by that crate's
//! `tests/earlier.rs` against a fake earlier Workbench): the list's last group with a Working
//! mark and Delete on each row, the group while asking and when the earlier Workbench isn't
//! installed or doesn't answer, an earlier conversation read-only with its pictures (sent as
//! assets), one being written in, one that couldn't be read, and the Workbench page with a
//! delete the earlier Workbench couldn't finish. Through the real frame code with a mock feed,
//! window-free; the review pictures at 100% and 150% in both themes go to `HIDEOUT_REVIEW_DIR`
//! (files `a3-s7-*.png`).
//!
//! What must hold: every page and list is taken and says what it carries; each button's
//! accessible name is its visible words; a picture is drawn from its asset and named by its
//! label; an earlier row's Delete opens the hub's confirm with the app's question.

use super::*;
use eframe::egui::accesskit::{Action as Ak, ActionRequest, NodeId, Role};
use hideout_contract::messages::{ChildFrom, UiAssetPut, UiChildSet};
use hideout_panels::ChildCall;

/// The app's id: its own ribbon row.
const APP: &str = "hideout.workbench";
/// Room for a whole page, so that nothing is left out for being scrolled away.
const TALL: (u32, u32) = (1280, 3000);
/// The review pictures' window.
const REVIEW: (u32, u32) = (1100, 820);
/// A narrow window: the page beside no room for the column.
const NARROW: (u32, u32) = (520, 820);

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-earlier.json"
    ))
    .unwrap()
}

/// A hub of `size` with the app registered on its page `own`, the list `list` sent, the
/// pictures' assets put, and its page on screen.
fn shown(name: &str, own: &str, list: &str, size: (u32, u32)) -> Bench {
    let mut b = Bench::with(temp_dir(&format!("wbold-{name}")), vectors());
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
    let assets = b.v["assets"].as_object().unwrap().clone();
    for (n, (hash, a)) in assets.into_iter().enumerate() {
        b.router.push(Inbound::AssetPut {
            call: 100 + n as u64,
            module: APP.into(),
            asset: UiAssetPut {
                hash,
                mime: words(&a, "mime").to_string(),
                data: words(&a, "data").to_string(),
            },
        });
    }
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
    // A decode a frame: the pictures come in over a few.
    for _ in 0..4 {
        b.frames();
    }
}

fn buttons(node: &Value, out: &mut Vec<String>) {
    if node["type"] == "button" {
        out.extend(node["props"]["label"].as_str().map(str::to_string));
    }
    for child in node["children"].as_array().into_iter().flatten() {
        buttons(child, out);
    }
}

fn images(node: &Value, out: &mut Vec<String>) {
    if node["type"] == "image" {
        out.extend(node["props"]["label"].as_str().map(str::to_string));
    }
    for child in node["children"].as_array().into_iter().flatten() {
        images(child, out);
    }
}

/// The page says every text of `tree`, each button is named by its words, and each picture
/// by its label.
fn says_all(b: &Bench, what: &str, tree: &Value) {
    let mut texts = Vec::new();
    must_say(tree, &mut texts);
    assert!(!texts.is_empty(), "{what}");
    for text in texts {
        assert!(b.says(&text), "{what}: {text:?} not in {:?}", b.said());
    }
    let mut named = Vec::new();
    buttons(tree, &mut named);
    images(tree, &mut named);
    for w in named {
        assert!(b.said().contains(&w), "{what}: {w:?} in {:?}", b.said());
    }
}

impl Bench {
    fn old_role_node(&self, role: Role, label: &str) -> NodeId {
        let update = self.out.platform_output.accesskit_update.as_ref().unwrap();
        update
            .nodes
            .iter()
            .find(|(_, n)| n.role() == role && n.label() == Some(label))
            .map(|(id, _)| *id)
            .unwrap_or_else(|| panic!("no {role:?} {label:?}: {:?}", self.said()))
    }

    fn old_press(&mut self, action: Ak, target: NodeId) {
        let events = vec![Event::AccessKitActionRequest(ActionRequest {
            action,
            target,
            data: None,
        })];
        let input = input(self.size.0 as f32, self.size.1 as f32, events);
        self.out = self.ctx.run(input, |c| self.hub.frame(c));
        self.frames();
    }

    /// The keyboard on the row `title`, then its Delete pressed: the hub's confirm opens.
    fn old_ask_delete(&mut self, title: &str) {
        let row = self.old_role_node(Role::ListItem, title);
        self.old_press(Ak::Focus, row);
        let trash = self.old_role_node(Role::Button, &format!("Delete {title}"));
        self.old_press(Ak::Click, trash);
    }
}

const LISTS: [&str; 5] = [
    "list_earlier_asking",
    "list_earlier",
    "list_after_earlier_delete",
    "list_earlier_missing",
    "list_earlier_silent",
];

#[test]
fn the_lists_with_earlier_conversations_are_taken() {
    for list in LISTS {
        let b = shown(&format!("list-{list}"), "page_before", list, TALL);
        assert!(!b.says("Needs a newer Hideout"), "{list}: {:?}", b.said());
        for group in b.v["lists"][list]["groups"].as_array().unwrap() {
            assert!(b.says(words(group, "title")), "{list}: {:?}", b.said());
            if let Some(note) = group["note"].as_str() {
                assert!(b.says(note), "{list}: {note:?} in {:?}", b.said());
            }
            for row in group["rows"].as_array().unwrap() {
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
fn the_earlier_pages_are_taken_with_their_pictures() {
    for name in [
        "earlier_reading",
        "earlier_pictures",
        "earlier_running",
        "earlier_unreachable",
        "earlier_picture_lines",
        "earlier_new_pressed",
        "earlier_new_here",
        "earlier_from_pick",
        "earlier_from_none",
        "earlier_after_gone",
        "earlier_long_folder",
    ] {
        let mut b = shown(&format!("page-{name}"), "page_before", "list_earlier", TALL);
        open(&mut b, name);
        assert!(!b.says("Needs a newer Hideout"), "{name}: {:?}", b.said());
        let tree = b.v["pages"][name]["tree"].clone();
        says_all(&b, name, &tree);
        assert!(!b.says("Loading picture"), "{name}: {:?}", b.said());
        assert!(!b.says("didn't arrive"), "{name}: {:?}", b.said());
        assert!(
            !b.says("Couldn't show this picture"),
            "{name}: {:?}",
            b.said()
        );
    }
}

/// The earlier page `earlier_new_here` open, its New conversation here pressed, and the app's
/// answer given: the call the hub made, and the bench after.
fn pressed_here(
    name: &str,
    size: (u32, u32),
    answer: Result<ChildOpened, ChildError>,
) -> (Bench, ChildCall) {
    let mut b = shown(name, "page_before", "list_earlier", size);
    open(&mut b, "earlier_new_here");
    let button = b.old_role_node(Role::Button, "New conversation here");
    b.old_press(Ak::Click, button);
    let call = b
        .router
        .take()
        .into_iter()
        .find_map(|o| match o {
            Outbound::ChildOpen(c) if c.params.new == Some(true) => Some(c),
            _ => None,
        })
        .expect("the press asks the app for a new page");
    let refused = answer.is_err();
    b.router.push(Inbound::ChildOpened {
        module: APP.into(),
        seq: call.seq,
        result: answer,
    });
    b.frames();
    if refused {
        // The app draws the page again, as it does after a folder that is gone: the way on,
        // no button.
        let page = b.v["pages"]["earlier_after_gone"].clone();
        b.router.push(Inbound::ChildSet {
            module: APP.into(),
            set: UiChildSet {
                panel: format!("{PAGE}.{}", words(&page, "child")),
                title: Some(words(&page, "title").to_string()),
                tree: page["tree"].clone(),
            },
        });
        b.frames();
    }
    (b, call)
}

#[test]
fn the_page_button_says_where_it_was_pressed_and_a_refusal_shows_on_the_page() {
    let child = words(&vectors()["pages"]["earlier_new_here"], "child").to_string();
    let refusal = vectors()["refusals"]["new_here_gone"].clone();
    let reason = words(&refusal, "reason").to_string();
    assert!(reason.len() <= 64, "the hub cuts a longer reason");
    let (b, call) = pressed_here(
        "press-gone",
        TALL,
        Err(ChildError {
            id: refusal["id"].as_str().map(str::to_string),
            reason: reason.clone(),
        }),
    );
    // The call is the plain New of the Workbench page, with where it came from.
    assert_eq!(call.module, APP);
    assert_eq!(call.params.panel, PAGE);
    assert_eq!(call.params.group, None);
    assert_eq!(
        call.params.from,
        Some(ChildFrom {
            panel: format!("{PAGE}.{child}"),
            node: "wb-new".into(),
        })
    );
    // The app's words show on the page the button is on, with nothing opened.
    assert!(b.says(&reason), "{reason:?} not in {:?}", b.said());
    // And the page itself no longer promises "the same folder" with a button that can't work.
    let again = b.v["pages"]["earlier_after_gone"]["tree"]["children"][0]["props"]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(b.says(&again), "{again:?} not in {:?}", b.said());
    assert!(!b.says("This conversation is from Thicket and can only be read here. To go on, start a new conversation in the same folder."));
}

#[test]
fn the_workbench_page_says_a_delete_left_files_with_try_again() {
    for own in ["page_earlier_in_use", "page_earlier_deleted"] {
        let b = shown(&format!("own-{own}"), own, "list_earlier", TALL);
        let tree = b.v["own"][own].clone();
        says_all(&b, own, &tree);
    }
}

#[test]
fn an_earlier_rows_delete_opens_the_hubs_confirm_with_the_apps_words() {
    let mut b = shown("confirm", "page_before", "list_earlier", TALL);
    let group = b.v["lists"]["list_earlier"]["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == "earlier")
        .unwrap()
        .clone();
    let row = group["rows"][0].clone();
    let title = words(&row, "title").to_string();
    b.old_ask_delete(&title);
    let ask = words(&row["action"], "ask");
    assert!(b.says(ask), "{ask:?} not in {:?}", b.said());
    assert!(
        b.said().iter().any(|l| l == "Delete forever"),
        "{:?}",
        b.said()
    );
    assert!(b.said().iter().any(|l| l == "Cancel"), "{:?}", b.said());
}

#[test]
fn renders_earlier_conversations_for_review() {
    let mut scenes: Vec<(String, Bench)> = Vec::new();
    for list in LISTS {
        scenes.push((
            list.replace('_', "-"),
            shown(&format!("png-{list}"), "page_before", list, REVIEW),
        ));
    }
    for name in [
        "earlier_reading",
        "earlier_pictures",
        "earlier_running",
        "earlier_unreachable",
        "earlier_picture_lines",
        "earlier_new_pressed",
        "earlier_new_here",
        "earlier_from_pick",
        "earlier_from_none",
    ] {
        let mut b = shown(
            &format!("png-{name}"),
            "page_before",
            "list_earlier",
            REVIEW,
        );
        open(&mut b, name);
        scenes.push((format!("page-{}", name.replace('_', "-")), b));
    }
    for own in ["page_earlier_in_use", "page_earlier_deleted"] {
        let list = if own == "page_earlier_deleted" {
            "list_after_earlier_delete"
        } else {
            "list_earlier"
        };
        scenes.push((
            own.replace('_', "-"),
            shown(&format!("png-{own}"), own, list, REVIEW),
        ));
    }
    let mut b = shown("png-confirm", "page_before", "list_earlier", REVIEW);
    b.old_ask_delete("Sort the seed list by sowing month");
    scenes.push(("delete-confirm".into(), b));
    for (name, mut b) in scenes {
        if !draw_for_review(&format!("a3-s7-{name}"), &mut b) {
            return;
        }
    }
}

/// (#1774) The pages and the refusal of New conversation here, wide and narrow: files
/// `a3-1774-*.png`.
#[test]
fn renders_new_conversation_here_for_review() {
    let refusal = vectors()["refusals"]["new_here_gone"].clone();
    let refused = || {
        Err(ChildError {
            id: refusal["id"].as_str().map(str::to_string),
            reason: words(&refusal, "reason").to_string(),
        })
    };
    let mut scenes: Vec<(String, Bench)> = Vec::new();
    for (tag, size) in [("wide", REVIEW), ("narrow", NARROW)] {
        for name in [
            "earlier_new_here",
            "earlier_from_pick",
            "earlier_from_none",
            "earlier_long_folder",
        ] {
            let mut b = shown(
                &format!("png-1774-{name}-{tag}"),
                "page_before",
                "list_earlier",
                size,
            );
            open(&mut b, name);
            scenes.push((format!("{}-{tag}", name.replace('_', "-")), b));
        }
        let (b, _) = pressed_here(&format!("png-1774-gone-{tag}"), size, refused());
        scenes.push((format!("refused-gone-{tag}"), b));
    }
    for (name, mut b) in scenes {
        if !draw_for_review(&format!("a3-1774-{name}"), &mut b) {
            return;
        }
    }
}
