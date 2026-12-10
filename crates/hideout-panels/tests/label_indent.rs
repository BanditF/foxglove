// SPDX-License-Identifier: MIT
//! The `indent` prop of a `label` (§5.2, spec v1.43): what is accepted, what is refused the way
//! every other bad prop is (`ui.prop`), and that the prop reaches the hub's tree untouched.
//! Window-free, mock-only: no app runs, nothing is read from or written to the user's profile.
use hideout_contract::messages::UiPatch;
use hideout_contract::panel::{register_known, Register, LIMITS};
use hideout_panels::PanelHost;
use serde_json::{json, Value};

const M: &str = "an.app";

fn params(label: Value) -> Register {
    serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "page", "slot": "page", "title": "Page", "icon": "mic", "tree":
            {"type": "column", "id": "root", "children": [
                {"type": "toggle", "id": "t", "props": {"label": "Search", "value": true}},
                {"type": "label", "id": "l", "props": label}]}}]}))
    .unwrap()
}

fn refusals(label: Value) -> Vec<String> {
    let (_, rejected) = register_known(&params(label), None, None, None, &LIMITS);
    rejected.into_iter().map(|r| format!("{r:?}")).collect()
}

#[test]
fn what_must_hold_for_the_prop() {
    for ok in [json!(1), json!(2)] {
        let got = refusals(json!({"text": "Reads as the toggle's", "indent": ok}));
        assert!(got.is_empty(), "{ok}: {got:?}");
    }
    assert!(refusals(json!({"text": "No indent"})).is_empty());
    for bad in [
        json!(0),
        json!(3),
        json!(-1),
        json!(1.5),
        json!(1.0),
        serde_json::from_str::<Value>("1e0").unwrap(),
        serde_json::from_str::<Value>("18446744073709551615").unwrap(),
        json!(-0.0),
        json!("1"),
        json!(true),
        json!(null),
        json!([1]),
    ] {
        let got = refusals(json!({"text": "x", "indent": bad}));
        assert!(
            got.len() == 1 && got[0].contains("ui.prop"),
            "{bad}: {got:?}"
        );
    }
}

#[test]
fn another_node_type_ignores_the_prop_and_the_tree_keeps_it() {
    let p: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "page", "slot": "page", "title": "Page", "icon": "mic", "tree":
            {"type": "column", "id": "root", "children": [
                {"type": "value", "id": "v", "props": {"value": "1", "indent": 7}}]}}]}))
    .unwrap();
    let (_, rejected) = register_known(&p, None, None, None, &LIMITS);
    assert!(rejected.is_empty(), "{rejected:?}");
    // The hub takes a good prop in without a word.
    let mut host = PanelHost::default();
    let rejected = host.register(
        M,
        "An app",
        None,
        &params(json!({"text": "x", "indent": 2})),
    );
    assert!(rejected.is_empty(), "{rejected:?}");
}

fn nested(kind: &str, indent: Value) -> Register {
    serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "page", "slot": "page", "title": "Page", "icon": "mic", "tree":
            {"type": "column", "id": "root", "children": [
                {"type": kind, "id": "box", "children": [
                    {"type": "toggle", "id": "t", "props": {"label": "Search", "value": true}},
                    {"type": "label", "id": "l", "props": {"text": "x", "indent": indent}}]}]}}]}))
    .unwrap()
}

#[test]
fn a_label_inside_a_row_or_a_group_is_checked_the_same() {
    for kind in ["row", "group", "section"] {
        let (_, bad) = register_known(&nested(kind, json!(3)), None, None, None, &LIMITS);
        assert_eq!(bad.len(), 1, "{kind}: {bad:?}");
        assert!(format!("{:?}", bad[0]).contains("ui.prop"), "{kind}");
        let (_, ok) = register_known(&nested(kind, json!(1)), None, None, None, &LIMITS);
        assert!(ok.is_empty(), "{kind}: {ok:?}");
    }
}

#[test]
fn a_patch_cannot_set_a_bad_indent_and_a_good_one_is_taken() {
    let mut host = PanelHost::default();
    let rejected = host.register(M, "An app", None, &params(json!({"text": "x"})));
    assert!(rejected.is_empty(), "{rejected:?}");
    let now = std::time::Instant::now();
    let set = |v: Value| -> UiPatch {
        serde_json::from_value(json!({"panel": "page", "ops": [
            {"op": "set", "node": "l", "props": {"text": "x", "indent": v}}]}))
        .unwrap()
    };
    // Each patch lands in a slot of its own, so none is held back for the rate.
    let at = |n: u64| now + std::time::Duration::from_secs(10 * n);
    for (n, bad) in [json!(0), json!(3), json!("1"), json!(1.0)]
        .into_iter()
        .enumerate()
    {
        let err = host
            .patch(M, &set(bad.clone()), at(n as u64 + 1))
            .unwrap_err();
        assert!(format!("{err:?}").contains("UiProp"), "{bad}: {err:?}");
    }
    host.patch(M, &set(json!(2)), at(10)).unwrap();
}
