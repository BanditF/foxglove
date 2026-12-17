// SPDX-License-Identifier: MIT
//! A list group with no rows (§5.10, spec v1.33/v1.34/v1.40): the hub keeps it, draws its title,
//! note and New, and answers a page button's `new` with `group` for it. G5a's first check (plan
//! risk 1): the Workbench's "Pictures and videos" group is sent even when nothing was made yet,
//! so that its New works on an empty PC. Window-free, mock-only.
use hideout_contract::children::accept;
use hideout_contract::messages::UiChildren;
use hideout_contract::panel::Register;
use hideout_panels::{PanelHost, PanelKey};
use serde_json::{json, Value};

const M: &str = "an.app";

fn page() -> PanelKey {
    PanelKey::new(M, "wb")
}

fn host(list: Option<UiChildren>) -> PanelHost {
    let params: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "wb", "slot": "page", "title": "Workbench", "icon": "mic", "tree":
            {"type": "column", "id": "root", "children": [
                {"type": "button", "id": "new", "props":
                    {"label": "New picture or video", "new": true, "group": "gen"}}]}}]}))
    .unwrap();
    let mut host = PanelHost::default();
    let rejected = host.register(M, "An app", None, &params);
    assert!(rejected.is_empty(), "{rejected:?}");
    if let Some(l) = list {
        host.set_children(M, l);
    }
    host
}

/// The Workbench's shape: a folder group with a row, and the picture group with none.
fn list() -> UiChildren {
    let list: Value = json!({"panel": "wb", "new": "New conversation", "groups": [
        {"id": "gen", "title": "Pictures and videos", "note": "Saved in the outputs folder",
         "new": "New picture or video", "rows": []},
        {"id": "fox-den", "title": "fox-den", "rows": [{"id": "c1", "title": "First"}]}]});
    serde_json::from_value(list).unwrap()
}

#[test]
fn the_validator_accepts_a_group_with_no_rows_and_a_new() {
    let kept = accept(list()).expect("a group with rows: [] and a new is accepted");
    assert_eq!(kept.groups[0].id, "gen");
    assert!(kept.groups[0].rows.is_empty());
    assert_eq!(kept.groups[0].new.as_deref(), Some("New picture or video"));
    assert_eq!(
        kept.groups[0].note.as_deref(),
        Some("Saved in the outputs folder")
    );
    // A list of nothing but that group is accepted too.
    let mut alone = list();
    alone.groups.truncate(1);
    assert_eq!(accept(alone).unwrap().groups.len(), 1);
}

#[test]
fn the_host_keeps_the_empty_group_and_a_new_press_for_it_opens_a_page() {
    let mut host = host(Some(list()));
    let kept = host.children(&page()).expect("the list is kept");
    assert_eq!(kept.groups[0].id, "gen");
    assert!(kept.groups[0].rows.is_empty());
    // The page button's `new` with `group: "gen"` is not refused for an empty group.
    host.new_pressed(&page(), "go", Some("gen"));
    let call = host
        .take_child_calls()
        .pop()
        .expect("ui.child.open is asked");
    assert_eq!(call.params.panel, "wb");
    assert_eq!(call.params.new, Some(true));
    assert_eq!(call.params.group.as_deref(), Some("gen"));
    assert_eq!(host.panel(&page()).unwrap().notice, None);
    // The group's own New on its header makes the same call.
    host.child_result(M, call.seq, Err(Default::default()));
    host.new_child_in(&page(), Some("gen"));
    let again = host.take_child_calls().pop().unwrap();
    assert_eq!(again.params.from, None);
    assert_eq!(again.params.group, call.params.group);
}

#[test]
fn a_group_the_list_does_not_hold_is_still_refused() {
    // The control: without the group in the list the press is refused (fact 3), which is why the
    // empty group must be sent.
    let without: UiChildren = serde_json::from_value(json!({"panel": "wb", "new": "New",
        "groups": [{"id": "fox-den", "title": "fox-den", "rows": []}]}))
    .unwrap();
    let mut host = host(Some(without));
    host.new_pressed(&page(), "go", Some("gen"));
    assert!(host.take_child_calls().is_empty());
    assert!(host.panel(&page()).unwrap().notice.is_some());
}
