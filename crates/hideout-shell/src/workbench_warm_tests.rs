// SPDX-License-Identifier: MIT
//! The Workbench's local-route status line of A3 S2b (#1762) as `hideout-workbench` builds it
//! (`hideout-panels/tests/vectors/workbench-warm.json`, written by that crate's
//! `tests/warm.rs`): "Waking Claude on this PC…", awake, set aside for a game, and didn't start,
//! on the Workbench page and on a new conversation's page. Through the real frame code with a
//! mock feed, window-free; the review pictures at 100% and 150% in both themes go to
//! `HIDEOUT_REVIEW_DIR` (files `a3-s2b-*.png`).
//!
//! What must hold: every page is taken and says the status line in words; each button's
//! accessible name is its visible words.

use super::*;

const APP: &str = "hideout.workbench";
const TALL: (u32, u32) = (1280, 3000);
const REVIEW: (u32, u32) = (1100, 820);

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-warm.json"
    ))
    .unwrap()
}

/// A hub of `size` with the app registered on its page `own`, its list sent and the page on
/// screen.
fn shown(name: &str, own: &str, size: (u32, u32)) -> Bench {
    let mut b = Bench::with(temp_dir(&format!("wbwarm-{name}")), vectors());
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
    let list: UiChildren = serde_json::from_value(b.v["lists"]["list_empty"].clone()).unwrap();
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

/// The status line's words in `tree`.
fn status_line(tree: &Value) -> Option<String> {
    if tree["id"] == "wb-local" {
        return tree["props"]["value"].as_str().map(str::to_string);
    }
    tree["children"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(status_line)
}

const STATES: [&str; 6] = [
    "starting", "ready", "reserved", "gaming", "failed", "denied",
];

#[test]
fn each_status_line_is_taken_and_said() {
    for state in STATES {
        let own = format!("page_{state}");
        let b = shown(&format!("own-{state}"), &own, TALL);
        let line = status_line(&b.v["own"][&own]).expect("a status line");
        assert!(b.says(&line), "{state}: {line:?} not in {:?}", b.said());
        let mut b = shown(&format!("new-{state}"), &own, TALL);
        let page = format!("new_{state}");
        open(&mut b, &page);
        let line = status_line(&b.v["pages"][&page]["tree"]).expect("a status line");
        assert!(b.says(&line), "{page}: {line:?} not in {:?}", b.said());
        assert!(
            b.said().contains(&"Choose folder…".to_string()),
            "{:?}",
            b.said()
        );
        // After a failed start, Retry is said by its words.
        if matches!(state, "failed" | "denied") {
            assert!(b.said().contains(&"Retry".to_string()), "{:?}", b.said());
        }
    }
}

#[test]
fn renders_the_warm_states_for_review() {
    let mut scenes: Vec<(String, Bench)> = Vec::new();
    for state in STATES {
        let own = format!("page_{state}");
        scenes.push((
            format!("page-{state}"),
            shown(&format!("png-page-{state}"), &own, REVIEW),
        ));
        let mut b = shown(&format!("png-new-{state}"), &own, REVIEW);
        open(&mut b, &format!("new_{state}"));
        scenes.push((format!("new-{state}"), b));
    }
    for (name, mut b) in scenes {
        if !draw_for_review(&format!("a3-s2b-{name}"), &mut b) {
            return;
        }
    }
}
