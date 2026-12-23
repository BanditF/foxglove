// SPDX-License-Identifier: MIT
//! Child pages in the panel host (§5.10, spec v1.33), window-free: the shared transcripts
//! `ui/children`, `ui/child-open`, `ui/child-open-gone`, `ui/child-open-group` and `ui/child-set`, and what a child page
//! does while hidden, closed, over the open cap or while its app is away.

use std::time::Instant;

use hideout_contract::children::{KEPT_CLOSED, OPEN_PAGES};
use hideout_contract::error::ErrorId;
use hideout_contract::messages::{
    ChildOpened, Mark, UiBadge, UiChildGone, UiChildSet, UiChildren, UiPatch, Visibility,
};
use hideout_contract::panel::Register;
use hideout_panels::{
    ChildError, ChildPhase, ChildTab, PanelHost, PanelKey, PanelState, CHILD_ACT_FAILED,
    CHILD_NO_ANSWER,
};
use serde_json::{json, Value};

const M: &str = "foxglove.example-art";

fn art() -> PanelKey {
    PanelKey::new(M, "art")
}

fn child(id: &str) -> PanelKey {
    PanelKey::new(M, format!("art.{id}"))
}

fn register(host: &mut PanelHost, instance: &str) {
    let params: Register = serde_json::from_value(json!({"instance": instance, "panels": [
        {"id": "art", "slot": "page", "title": "Art", "icon": "image",
         "tree": {"type": "column", "id": "root"}}]}))
    .unwrap();
    assert!(host.register(M, "Art", None, &params).is_empty());
}

fn host() -> PanelHost {
    let mut host = PanelHost::default();
    register(&mut host, "inst-1");
    host.take_visibility();
    host
}

fn tree(words: &str) -> Value {
    json!({"type": "column", "id": "root", "children": [
        {"type": "text", "id": "words", "props": {"text": words}}]})
}

fn opened(title: &str, words: &str) -> ChildOpened {
    ChildOpened {
        child: None,
        title: title.into(),
        tree: tree(words),
    }
}

fn phase<'a>(host: &'a PanelHost, key: &PanelKey) -> &'a ChildPhase {
    host.panel(key).unwrap().child.as_ref().unwrap().phase()
}

fn words(host: &PanelHost, key: &PanelKey) -> String {
    host.panel(key).unwrap().tree.children[0].props["text"]
        .as_str()
        .unwrap()
        .to_string()
}

fn set_words(panel: &str, words: &str) -> UiPatch {
    serde_json::from_value(json!({"panel": panel, "ops": [
        {"op": "set", "node": "words", "props": {"text": words}}]}))
    .unwrap()
}

/// Opens `key` and answers the call; returns when the page is ready.
fn open_ready(host: &mut PanelHost, key: &PanelKey, title: &str) {
    assert!(host.open_child(key, title));
    let call = host.take_child_calls().pop().unwrap();
    assert_eq!(call.params.panel, key.panel);
    host.child_result(M, call.seq, Ok(opened(title, "ready")));
}

fn visibility_of(host: &mut PanelHost, panel: &str) -> Vec<Visibility> {
    host.take_visibility()
        .into_iter()
        .filter(|(_, v)| v.panel == panel)
        .map(|(_, v)| v.state)
        .collect()
}

// ---- the shared transcripts ----

fn steps(name: &str) -> Vec<Value> {
    let path = format!(
        "{}/../../tests/hideout-vectors/transcripts/ui/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(path).unwrap();
    let doc: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(doc["module"], M);
    doc["steps"].as_array().unwrap().clone()
}

/// Applies a module's notification as the hub's feed does.
fn notify(host: &mut PanelHost, msg: &Value, now: Instant) {
    let params = msg["params"].clone();
    match msg["method"].as_str().unwrap() {
        "ui.children" => host.set_children(M, serde_json::from_value(params).unwrap()),
        "ui.child.set" => host.set_child(M, &serde_json::from_value(params).unwrap()),
        "ui.patch" => host
            .patch(M, &serde_json::from_value(params).unwrap(), now)
            .unwrap(),
        other => panic!("unexpected notification {other}"),
    }
}

fn rows(host: &PanelHost) -> usize {
    let list = host.children(&art()).unwrap();
    list.groups.iter().map(|g| g.rows.len()).sum()
}

#[test]
fn transcript_children() {
    let mut host = host();
    let mut checked = 0;
    for step in steps("children") {
        if step["from"] == "module" {
            notify(&mut host, &step["msg"], Instant::now());
        } else if step["event"] == "the module goes away" {
            host.module_gone(M, "restarting");
        } else if let Some(expect) = step.get("expect") {
            if let Some(n) = expect.get("rows_under_art") {
                assert_eq!(rows(&host) as u64, n.as_u64().unwrap());
                checked += 1;
            }
            if expect["marks"] == "none" {
                let list = host.children(&art()).unwrap();
                assert!(list
                    .groups
                    .iter()
                    .flat_map(|g| &g.rows)
                    .all(|r| r.mark == Mark::None && r.said.is_none()));
            }
            assert!(host.children(&PanelKey::new(M, "other")).is_none());
        }
    }
    assert_eq!(checked, 3);
}

#[test]
fn an_away_app_keeps_the_notes_of_its_rows_and_loses_their_marks() {
    let mut host = host();
    let list: UiChildren = serde_json::from_value(json!({"panel": "art", "groups": [
        {"id": "g", "title": "G", "rows": [
            {"id": "a", "title": "A", "mark": "running", "said": "rendering"},
            {"id": "b", "title": "B", "said": "Chat only"},
            {"id": "c", "title": "C"}]}]}))
    .unwrap();
    host.set_children(M, list);
    host.module_gone(M, "restarting");
    let list = host.children(&art()).unwrap();
    let got: Vec<_> = list.groups[0]
        .rows
        .iter()
        .map(|r| (r.mark, r.said.as_deref()))
        .collect();
    assert_eq!(
        got,
        [
            (Mark::None, None),
            (Mark::None, Some("Chat only")),
            (Mark::None, None)
        ]
    );
}

/// Replays a transcript's `ui.child.open` calls: each hub message must be the host's next call
/// (made by `press`), and each module answer goes back to it.
fn replay(host: &mut PanelHost, name: &str, mut press: impl FnMut(&mut PanelHost, &Value)) {
    let all = steps(name);
    let mut waiting = None;
    for (i, step) in all.iter().enumerate() {
        let msg = &step["msg"];
        match step["from"].as_str() {
            Some("hub") if msg["method"] == "ui.child.open" => {
                press(host, &msg["params"]);
                let mut calls = host.take_child_calls();
                assert_eq!(calls.len(), 1, "step {i}");
                let call = calls.remove(0);
                assert_eq!(serde_json::to_value(&call.params).unwrap(), msg["params"]);
                waiting = Some(call.seq);
            }
            Some("module") if msg.get("result").is_some() => {
                let result = serde_json::from_value(msg["result"].clone()).unwrap();
                host.child_result(M, waiting.take().unwrap(), Ok(result));
            }
            Some("module") if msg.get("error").is_some() => {
                let data = &msg["error"]["data"];
                host.child_result(
                    M,
                    waiting.take().unwrap(),
                    Err(ChildError {
                        id: data["id"].as_str().map(String::from),
                        reason: data["reason"].as_str().unwrap_or_default().into(),
                    }),
                );
            }
            Some("module") => notify(host, msg, Instant::now()),
            _ => {}
        }
    }
    assert!(waiting.is_none());
}

#[test]
fn transcript_child_open() {
    let mut host = host();
    let first = child("study-1");
    replay(&mut host, "child-open", |host, params| {
        if params["new"] == true {
            host.new_child(&art());
        } else {
            assert!(host.open_child(&child("study-1"), "Blue study"));
            // On screen before the answer: the app hears nothing of it yet.
            host.set_visible(&[child("study-1")]);
            assert_eq!(*phase(host, &child("study-1")), ChildPhase::Opening);
            assert!(visibility_of(host, "art.study-1").is_empty());
        }
    });
    assert_eq!(*phase(&host, &first), ChildPhase::Ready);
    assert_eq!(words(&host, &first), "Blue study, ready");
    assert_eq!(
        visibility_of(&mut host, "art.study-1"),
        [Visibility::Visible]
    );
    let new = child("study-4");
    assert_eq!(host.take_child_tabs(), [ChildTab::Open(new.clone())]);
    assert_eq!(host.panel(&new).unwrap().title, "New study");
    assert_eq!(words(&host, &new), "Nothing here yet");
}

#[test]
fn transcript_child_open_group() {
    let mut host = host();
    replay(&mut host, "child-open-group", |host, params| {
        let group = params["group"].as_str().unwrap();
        host.new_child_in(&art(), Some(group));
    });
    assert_eq!(host.take_child_tabs(), [ChildTab::Open(child("study-5"))]);
    let list = host.children(&art()).unwrap();
    assert_eq!(list.groups[0].new.as_deref(), Some("New blue study"));
}

#[test]
fn transcript_child_open_from() {
    let mut host = host();
    replay(&mut host, "child-open-from", |host, params| {
        // A page `new` button press: the hub's `from` is the page and the button.
        let page = params["from"]["panel"].as_str().unwrap();
        assert_eq!(params["from"], json!({"panel": page, "node": "go"}));
        assert_eq!(params["panel"], "art");
        host.new_pressed(&PanelKey::new(M, page), "go", None);
    });
    assert_eq!(host.take_child_tabs(), [ChildTab::Open(child("study-6"))]);
    // The last press was on the child page: its refusal shows there and on the parent.
    for key in [art(), child("study-6")] {
        assert_eq!(
            host.panel(&key).unwrap().notice.as_deref(),
            Some("That folder is gone. Pick another.")
        );
    }
}

#[test]
fn transcript_child_open_gone() {
    let mut host = host();
    let key = child("study-9");
    replay(&mut host, "child-open-gone", |host, _| {
        assert!(host.open_child(&child("study-9"), "Old study"));
    });
    // (v1.38) Gone closes the page and its tab at once, with no click, and forgets them.
    assert!(host.panel(&key).is_none());
    assert_eq!(host.take_child_tabs(), [ChildTab::Gone(key)]);
    let refused = host
        .patch(M, &set_words("art.study-9", "late"), Instant::now())
        .unwrap_err();
    assert_eq!(refused.id.id(), ErrorId::UiUndeclared.id());
}

#[test]
fn transcript_child_set() {
    let mut host = host();
    let key = child("study-1");
    replay(&mut host, "child-set", |host, _| {
        assert!(host.open_child(&child("study-1"), "Blue study"));
    });
    assert_eq!(host.panel(&key).unwrap().title, "Blue study (2)");
    assert_eq!(words(&host, &key), "Second pass, done");
    assert!(host.panel(&child("study-2")).is_none());
}

// ---- beyond the transcripts ----

#[test]
fn a_hidden_child_page_keeps_taking_patches_and_a_closed_one_keeps_its_place() {
    let mut host = host();
    let key = child("a");
    open_ready(&mut host, &key, "A");
    host.set_visible(&[]);
    assert_eq!(visibility_of(&mut host, "art.a"), [Visibility::Hidden]);
    host.patch(M, &set_words("art.a", "while hidden"), Instant::now())
        .unwrap();
    assert_eq!(words(&host, &key), "while hidden");

    host.view_mut(&key)
        .scroll
        .insert("root".into(), [0.0, 40.0]);
    host.close_panel(&key);
    assert!(host.panel(&key).is_none(), "the tree goes");
    assert_eq!(visibility_of(&mut host, "art.a"), [Visibility::Closed]);
    open_ready(&mut host, &key, "A");
    assert_eq!(host.view(&key).unwrap().scroll["root"], [0.0, 40.0]);

    // Only the last closed pages keep their place.
    host.close_panel(&key);
    for i in 0..KEPT_CLOSED {
        let other = child(&format!("n-{i}"));
        open_ready(&mut host, &other, "N");
        host.close_panel(&other);
    }
    assert!(host.view(&key).is_none());
}

#[test]
fn the_open_cap_closes_the_least_recently_shown_page_never_an_unsaved_one() {
    let mut host = host();
    let keys: Vec<PanelKey> = (0..OPEN_PAGES).map(|i| child(&format!("p-{i}"))).collect();
    for k in &keys {
        open_ready(&mut host, k, "P");
    }
    let dirty = |host: &mut PanelHost, k: &PanelKey| {
        let b: UiBadge =
            serde_json::from_value(json!({"panel": k.panel, "badge": "dirty"})).unwrap();
        host.set_badge(M, &b);
    };
    dirty(&mut host, &keys[0]);
    // Shown just now, so no longer the least recently used.
    host.set_visible(std::slice::from_ref(&keys[1]));
    host.set_visible(&[]);
    host.take_child_tabs();
    open_ready(&mut host, &child("more"), "More");
    assert_eq!(host.take_child_tabs(), [ChildTab::Close(keys[2].clone())]);
    assert!(host.panel(&keys[0]).is_some());

    let open: Vec<PanelKey> = keys
        .iter()
        .cloned()
        .chain([child("more")])
        .filter(|k| host.panel(k).is_some())
        .collect();
    assert_eq!(open.len(), OPEN_PAGES);
    for k in &open {
        dirty(&mut host, k);
    }
    assert!(!host.open_child(&child("one-too-many"), "No"));
    assert!(host.take_child_calls().is_empty());
    assert_eq!(
        host.panel(&art()).unwrap().notice.as_deref(),
        Some("Close a Art page with unsaved changes first.")
    );
}

#[test]
fn a_new_instance_is_asked_again_and_the_same_one_keeps_its_pages() {
    let mut host = host();
    let key = child("a");
    open_ready(&mut host, &key, "A");
    register(&mut host, "inst-1");
    assert!(host.take_child_calls().is_empty());
    assert_eq!(*phase(&host, &key), ChildPhase::Ready);

    host.module_gone(M, "restarting");
    assert!(matches!(
        host.panel(&key).unwrap().state,
        PanelState::Greyed(_)
    ));
    assert_eq!(words(&host, &key), "ready", "the tree stays while away");
    register(&mut host, "inst-2");
    let calls = host.take_child_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].params.panel, "art.a");
    assert_eq!(*phase(&host, &key), ChildPhase::Opening);
    host.child_result(M, calls[0].seq, Ok(opened("A", "again")));
    assert_eq!(words(&host, &key), "again");
    assert!(host.panel(&key).unwrap().live());
}

#[test]
fn a_page_opened_while_the_app_is_away_waits_and_new_says_so() {
    let mut host = host();
    host.module_gone(M, "off");
    let key = child("a");
    assert!(host.open_child(&key, "A"));
    assert!(host.take_child_calls().is_empty());
    assert_eq!(*phase(&host, &key), ChildPhase::Waiting);
    assert!(matches!(
        host.panel(&key).unwrap().state,
        PanelState::Cold { .. }
    ));
    host.new_child(&art());
    assert!(host.take_child_calls().is_empty());
    assert_eq!(
        host.panel(&art()).unwrap().notice.as_deref(),
        Some("Art isn't running. Start it, then try again.")
    );
    register(&mut host, "inst-2");
    assert_eq!(host.take_child_calls().len(), 1);
    assert_eq!(*phase(&host, &key), ChildPhase::Opening);
}

#[test]
fn a_refused_page_says_why_and_tries_again() {
    let mut host = host();
    let key = child("a");
    assert!(host.open_child(&key, "A"));
    let call = host.take_child_calls().pop().unwrap();
    host.child_result(M, call.seq, Err(ChildError::default()));
    assert_eq!(
        *phase(&host, &key),
        ChildPhase::Refused(CHILD_NO_ANSWER.into())
    );
    host.retry_child(&key);
    let again = host.take_child_calls().pop().unwrap();
    assert!(again.seq > call.seq);
    // The answer to the first call no longer counts.
    host.child_result(M, call.seq, Ok(opened("A", "stale")));
    assert_eq!(*phase(&host, &key), ChildPhase::Opening);
    host.child_result(M, again.seq, Ok(opened("A", "ready")));
    assert_eq!(words(&host, &key), "ready");

    // New refused: the reason shows on the parent page and no page opens.
    host.new_child(&art());
    let new = host.take_child_calls().pop().unwrap();
    host.child_result(
        M,
        new.seq,
        Err(ChildError {
            id: None,
            reason: "No room left. Delete a study.".into(),
        }),
    );
    assert_eq!(
        host.panel(&art()).unwrap().notice.as_deref(),
        Some("No room left. Delete a study.")
    );
    assert!(host.take_child_tabs().is_empty());
}

/// Two apps: nothing `B` sends reaches `art`'s list or pages.
#[test]
fn another_app_cannot_reach_an_apps_pages() {
    const B: &str = "foxglove.example-other";
    let mut host = host();
    let params: Register = serde_json::from_value(json!({"instance": "b-1", "panels": [
        {"id": "other", "slot": "page", "title": "Other", "icon": "image",
         "tree": {"type": "column", "id": "root"}}]}))
    .unwrap();
    assert!(host.register(B, "Other", None, &params).is_empty());
    let list = |title: &str| -> UiChildren {
        serde_json::from_value(json!({"panel": "art", "groups": [
            {"id": "g", "title": "G", "rows": [
                {"id": "a", "title": title, "mark": "none"}]}]}))
        .unwrap()
    };
    host.set_children(M, list("Mine"));
    let key = child("a");
    open_ready(&mut host, &key, "A");
    let waiting = child("b");
    assert!(host.open_child(&waiting, "B"));
    let call = host.take_child_calls().pop().unwrap();
    host.new_child(&art());
    let new = host.take_child_calls().pop().unwrap();
    host.take_child_tabs();

    host.set_children(B, list("Theirs"));
    let set: UiChildSet = serde_json::from_value(
        json!({"panel": "art.a", "title": "Theirs", "tree": tree("theirs")}),
    )
    .unwrap();
    host.set_child(B, &set);
    assert!(host
        .patch(B, &set_words("art.a", "theirs"), Instant::now())
        .is_err());
    host.child_result(B, call.seq, Ok(opened("Theirs", "theirs")));
    host.child_result(
        B,
        new.seq,
        Ok(ChildOpened {
            child: Some("planted".into()),
            ..opened("Theirs", "theirs")
        }),
    );

    assert_eq!(
        host.children(&art()).unwrap().groups[0].rows[0].title,
        "Mine"
    );
    assert_eq!(words(&host, &key), "ready");
    assert_eq!(host.panel(&key).unwrap().title, "A");
    assert_eq!(*phase(&host, &waiting), ChildPhase::Opening);
    assert!(host.panel(&child("planted")).is_none());
    assert!(host.panel(&PanelKey::new(B, "art.a")).is_none());
    assert!(host.take_child_tabs().is_empty());
    // The calls are still art's to answer.
    host.child_result(M, call.seq, Ok(opened("B", "mine")));
    assert_eq!(words(&host, &waiting), "mine");
}

#[test]
fn a_new_page_never_takes_over_a_registered_panel() {
    let mut host = PanelHost::default();
    let params: Register = serde_json::from_value(json!({"instance": "inst-1", "panels": [
        {"id": "art", "slot": "page", "title": "Art", "icon": "image",
         "tree": {"type": "column", "id": "root"}},
        {"id": "art.x", "slot": "page", "title": "X", "icon": "image", "tree": tree("own")}]}))
    .unwrap();
    // No manifest: the dotted id registers.
    assert!(host.register(M, "Art", None, &params).is_empty());
    host.new_child(&art());
    let call = host.take_child_calls().pop().unwrap();
    let answer = ChildOpened {
        child: Some("x".into()),
        ..opened("Taken", "taken")
    };
    host.child_result(M, call.seq, Ok(answer));
    assert_eq!(words(&host, &child("x")), "own");
    assert!(host.panel(&child("x")).unwrap().child.is_none());
    assert!(host.take_child_tabs().is_empty());
    assert_eq!(
        host.panel(&art()).unwrap().notice.as_deref(),
        Some(CHILD_NO_ANSWER)
    );
}

#[test]
fn a_list_goes_with_a_page_the_app_stops_registering() {
    let mut host = host();
    let list: UiChildren = serde_json::from_value(json!({"panel": "art", "groups": []})).unwrap();
    host.set_children(M, list);
    register(&mut host, "inst-1");
    assert!(host.children(&art()).is_some());
    let params: Register = serde_json::from_value(json!({"instance": "inst-2", "panels": [
        {"id": "else", "slot": "page", "title": "Else", "icon": "image",
         "tree": {"type": "column", "id": "root"}}]}))
    .unwrap();
    assert!(host.register(M, "Art", None, &params).is_empty());
    assert!(host.children(&art()).is_none());
}

/// A page with no tree is named by its row, and one nobody names never stays "Opening…" once
/// the app has said no (#1694).
#[test]
fn a_page_without_a_tree_takes_its_rows_title() {
    let list: UiChildren = serde_json::from_value(json!({"panel": "art", "groups": [
        {"id": "g", "title": "G", "rows": [
            {"id": "a", "title": "Blue study", "mark": "none"},
            {"id": "b", "title": "Red study", "mark": "none"}]}]}))
    .unwrap();
    let mut host = host();
    // Opened with no title before the list is there, then the list arrives.
    let a = child("a");
    assert!(host.open_child(&a, ""));
    host.set_children(M, list);
    assert_eq!(host.panel(&a).unwrap().title, "Blue study");
    // With the list there, from the start; kept when the app refuses.
    let b = child("b");
    assert!(host.open_child(&b, ""));
    assert_eq!(host.panel(&b).unwrap().title, "Red study");
    let call = host.take_child_calls().pop().unwrap();
    host.child_result(M, call.seq, Err(ChildError::default()));
    assert_eq!(host.panel(&b).unwrap().title, "Red study");
    // In no row and with no title: the app's name.
    let c = child("c");
    assert!(host.open_child(&c, ""));
    let call = host.take_child_calls().pop().unwrap();
    // (A gone one closes at once since v1.38, so this is a refusal.)
    host.child_result(M, call.seq, Err(ChildError::default()));
    assert_eq!(host.panel(&c).unwrap().title, "Art");
}

// ---- a row's action (v1.38) ----

/// A list whose first two rows offer Delete; the third offers nothing.
fn acted_list() -> UiChildren {
    let delete = json!({"label": "Delete", "ask": "Delete this for good?",
                        "confirm": "Delete forever"});
    serde_json::from_value(
        json!({"panel": "art", "groups": [{"id": "all", "title": "All",
        "rows": [{"id": "a", "title": "A", "action": delete},
                 {"id": "b", "title": "B", "action": delete},
                 {"id": "c", "title": "C"}]}]}),
    )
    .unwrap()
}

fn row_ids(host: &PanelHost) -> Vec<String> {
    let list = host.children(&art()).unwrap();
    list.groups[0].rows.iter().map(|r| r.id.clone()).collect()
}

#[test]
fn a_confirmed_row_action_is_sent_once_and_only_for_a_row_that_has_one() {
    let mut host = host();
    host.set_children(M, acted_list());
    assert_eq!(
        host.row_action(&child("a")).unwrap().confirm,
        "Delete forever"
    );
    assert!(host.row_action(&child("c")).is_none());
    // Nothing goes out until the user confirms; a row with no action sends nothing.
    assert!(host.take_child_actions().is_empty());
    host.act_on_child(&child("c"));
    assert!(host.take_child_actions().is_empty());
    host.act_on_child(&child("a"));
    host.act_on_child(&child("a"));
    let calls = host.take_child_actions();
    assert_eq!(calls.len(), 1, "one call while one is in flight");
    assert_eq!(
        (calls[0].module.as_str(), calls[0].params.panel.as_str()),
        (M, "art.a")
    );
}

#[test]
fn a_thing_the_app_says_is_gone_loses_its_page_its_tab_and_its_row() {
    let mut host = host();
    host.set_children(M, acted_list());
    open_ready(&mut host, &child("a"), "A");
    host.take_child_tabs();
    host.act_on_child(&child("a"));
    let seq = host.take_child_actions()[0].seq;
    // Another app's answer is not this one's.
    host.child_acted("foxglove.other", seq, Ok(()));
    assert!(host.panel(&child("a")).is_some());
    host.child_acted(M, seq, Ok(()));
    assert!(host.panel(&child("a")).is_none());
    assert_eq!(host.take_child_tabs(), vec![ChildTab::Gone(child("a"))]);
    assert_eq!(row_ids(&host), ["b", "c"]);
    // A tab the window holds without a page (not shown yet) is closed too.
    host.act_on_child(&child("b"));
    let seq = host.take_child_actions()[0].seq;
    host.child_acted(M, seq, Ok(()));
    assert_eq!(host.take_child_tabs(), vec![ChildTab::Gone(child("b"))]);
    assert_eq!(row_ids(&host), ["c"]);
}

#[test]
fn a_refused_row_action_says_why_on_the_parent_page_and_closes_nothing() {
    let mut host = host();
    host.set_children(M, acted_list());
    open_ready(&mut host, &child("a"), "A");
    host.take_child_tabs();
    for (reason, said) in [
        (
            "It is still running. Stop it, then try again.",
            "It is still running. Stop it, then try again.",
        ),
        ("", CHILD_ACT_FAILED),
    ] {
        host.act_on_child(&child("a"));
        let seq = host.take_child_actions()[0].seq;
        let e = ChildError {
            id: None,
            reason: reason.into(),
        };
        host.child_acted(M, seq, Err(e));
        assert_eq!(host.panel(&art()).unwrap().notice.as_deref(), Some(said));
        assert!(host.panel(&child("a")).is_some());
        assert!(host.take_child_tabs().is_empty());
        assert_eq!(row_ids(&host), ["a", "b", "c"]);
    }
    // While the app is away nothing is sent, and the parent page says what to do.
    host.module_gone(M, "stopped");
    host.act_on_child(&child("b"));
    assert!(host.take_child_actions().is_empty());
    let notice = host.panel(&art()).unwrap().notice.clone().unwrap();
    assert!(notice.ends_with("Start it, then try again."), "{notice}");
}

#[test]
fn the_apps_gone_signal_closes_and_forgets_a_child_however_it_went() {
    let mut host = host();
    host.set_children(M, acted_list());
    assert_eq!(host.take_listed(), [art()]);
    open_ready(&mut host, &child("a"), "A");
    host.take_child_tabs();
    let gone = |panel: &str| UiChildGone {
        panel: panel.into(),
    };
    host.child_reported_gone(M, &gone("art.a"));
    assert!(host.panel(&child("a")).is_none());
    assert_eq!(host.take_child_tabs(), [ChildTab::Gone(child("a"))]);
    assert_eq!(row_ids(&host), ["b", "c"]);
    // A child with no page open still has its tab (restored, not shown) closed.
    host.child_reported_gone(M, &gone("art.b"));
    assert_eq!(host.take_child_tabs(), [ChildTab::Gone(child("b"))]);
    // A name that is no child is ignored.
    host.child_reported_gone(M, &gone("art"));
    assert!(host.take_child_tabs().is_empty());
    assert!(host.panel(&art()).is_some());
}

#[test]
fn a_whole_list_says_which_restored_children_are_gone() {
    let mut host = host();
    host.set_children(M, acted_list());
    assert!(!host.unlisted(&child("a")));
    assert!(host.unlisted(&child("zz")), "a full list without it");
    assert_eq!(host.listed_title(&child("b")).as_deref(), Some("B"));
    assert_eq!(host.listed_title(&child("zz")), None);
    // A list with more to come says nothing about rows it doesn't hold.
    let mut part = acted_list();
    part.more = Some("Show more".into());
    host.set_children(M, part);
    assert!(!host.unlisted(&child("zz")));
}

#[test]
fn a_gone_page_never_keeps_its_old_title() {
    let mut host = host();
    host.set_children(M, acted_list());
    assert!(host.open_child(&child("a"), "Old secret title"));
    let call = host.take_child_calls().pop().unwrap();
    let e = ChildError {
        id: Some(ErrorId::UiGone.id().into()),
        reason: "This was deleted.".into(),
    };
    host.child_result(M, call.seq, Err(e));
    assert!(
        host.panel(&child("a")).is_none(),
        "closed, so no title is left to show"
    );
    assert_eq!(host.take_child_tabs(), [ChildTab::Gone(child("a"))]);
    assert!(host.children(&art()).unwrap().groups[0]
        .rows
        .iter()
        .all(|r| r.id != "a"));
}
