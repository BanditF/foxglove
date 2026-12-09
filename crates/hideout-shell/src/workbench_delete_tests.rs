// SPDX-License-Identifier: MIT
//! Delete forever in the Workbench (A3 S5) as `hideout-workbench` builds it
//! (`hideout-panels/tests/vectors/workbench-delete.json`, written by that crate's
//! `tests/delete.rs`): the list whose rows carry Delete, the hub's own confirm under a row, and
//! the Workbench page after a delete: a copy kept with Try again (also after a restart, with
//! no "Deleted" line above it, and while Try again runs), a copy in a folder Hideout doesn't
//! manage with Show folder, and the line once Try again finished it. Through the real
//! frame code with a mock feed, window-free; the review pictures at 100% and 150% in both
//! themes go to `HIDEOUT_REVIEW_DIR` (files `a3-s5-*.png`).
//!
//! What must hold: every page and list is taken and says what it carries; each button's
//! accessible name is its visible words, exactly; a row's Delete is named "Delete <title>" and
//! its confirm asks the app's question with the hub's Cancel and the app's Delete forever.

use super::*;
use eframe::egui::accesskit::{Action as Ak, ActionRequest, NodeId, Role};

/// Room for a whole page, so that nothing is left out for being scrolled away.
const TALL: (u32, u32) = (1280, 3000);
/// The review pictures' window.
const REVIEW: (u32, u32) = (1100, 820);
/// Each page after a delete, with the list as it is then.
const OWN: [(&str, &str); 5] = [
    ("page_with_leftover", "list_after_delete"),
    ("page_kept_after_restart", "list_after_delete"),
    ("page_trying_again", "list_after_delete"),
    ("page_kept_not_ours", "list_after_not_ours"),
    ("page_copy_removed", "list_after_delete"),
];

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-delete.json"
    ))
    .unwrap()
}

/// A hub of `size` with the Workbench page `own` registered, the list `list` sent and the page
/// on screen.
fn shown(name: &str, own: &str, list: &str, size: (u32, u32)) -> Bench {
    let mut v = vectors();
    v["own_page"] = v["own"][own].clone();
    let mut b = Bench::with(temp_dir(&format!("wbdel-{name}")), v);
    b.size = size;
    b.register("own_page");
    b.list(b.v["lists"][list].clone());
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b
}

fn buttons(node: &Value, out: &mut Vec<String>) {
    if node["type"] == "button" {
        out.extend(node["props"]["label"].as_str().map(str::to_string));
    }
    for child in node["children"].as_array().into_iter().flatten() {
        buttons(child, out);
    }
}

impl Bench {
    fn nodes(&self, role: Role) -> Vec<(NodeId, String)> {
        let update = self.out.platform_output.accesskit_update.as_ref().unwrap();
        update
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == role)
            .map(|(id, n)| (*id, n.label().unwrap_or_default().to_string()))
            .collect()
    }

    fn node(&self, role: Role, label: &str) -> NodeId {
        self.nodes(role)
            .into_iter()
            .find(|(_, l)| l == label)
            .unwrap_or_else(|| panic!("no {role:?} {label:?}: {:?}", self.said()))
            .0
    }

    fn ak_do(&mut self, action: Ak, target: NodeId) {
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
    fn ask_delete(&mut self, title: &str) {
        let row = self.node(Role::ListItem, title);
        self.ak_do(Ak::Focus, row);
        let trash = self.node(Role::Button, &format!("Delete {title}"));
        self.ak_do(Ak::Click, trash);
    }
}

#[test]
fn the_pages_after_a_delete_are_taken_and_say_what_they_carry() {
    for (own, list) in OWN {
        let b = shown(own, own, list, TALL);
        assert!(!b.says("Needs a newer Hideout"), "{own}: {:?}", b.said());
        let tree = b.v["own"][own].clone();
        let mut texts = Vec::new();
        must_say(&tree, &mut texts);
        assert!(!texts.is_empty(), "{own}");
        for text in texts {
            assert!(b.says(&text), "{own}: {text:?} not in {:?}", b.said());
        }
        let mut words = Vec::new();
        buttons(&tree, &mut words);
        for w in words {
            assert!(
                b.said().contains(&w),
                "{own}: button {w:?} in {:?}",
                b.said()
            );
        }
    }
}

#[test]
fn a_rows_delete_opens_the_hubs_confirm_with_the_apps_words() {
    let mut b = shown("confirm", "page_before_delete", "list_with_delete", TALL);
    let row = b.v["lists"]["list_with_delete"]["groups"][1]["rows"][0].clone();
    let title = row["title"].as_str().unwrap().to_string();
    b.ask_delete(&title);
    let ask = row["action"]["ask"].as_str().unwrap();
    assert!(b.says(ask), "{ask:?} not in {:?}", b.said());
    assert!(
        b.said().iter().any(|l| l == "Delete forever"),
        "{:?}",
        b.said()
    );
    assert!(b.said().iter().any(|l| l == "Cancel"), "{:?}", b.said());
}

#[test]
fn renders_delete_for_review() {
    let mut scenes: Vec<(String, Bench)> = Vec::new();
    for (own, list) in OWN {
        let b = shown(&format!("png-{own}"), own, list, REVIEW);
        scenes.push((own.replace('_', "-"), b));
    }
    let mut b = shown(
        "png-confirm",
        "page_before_delete",
        "list_with_delete",
        REVIEW,
    );
    let title = b.v["lists"]["list_with_delete"]["groups"][1]["rows"][0]["title"]
        .as_str()
        .unwrap()
        .to_string();
    b.ask_delete(&title);
    scenes.push(("delete-confirm".into(), b));
    scenes.push((
        "list-with-delete".into(),
        shown("png-list", "page_before_delete", "list_with_delete", REVIEW),
    ));
    for (name, mut b) in scenes {
        if !draw_for_review(&format!("a3-s5-{name}"), &mut b) {
            return;
        }
    }
}
