// SPDX-License-Identifier: MIT
//! The `repick` prop of a `choice` (§5.2, spec v1.45): what is accepted, what is refused the way
//! every other bad prop is (`ui.prop`), in a nested node and in a `ui.patch` (also one held back
//! for the rate), and that another node type ignores it. Window-free, mock-only.
use hideout_contract::messages::UiPatch;
use hideout_contract::panel::{register_known, Register, LIMITS};
use hideout_panels::{PanelHost, PanelKey};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const M: &str = "an.app";

fn choice(props: Value) -> Value {
    let mut p = json!({"label": "Sleep time", "options": ["5 minutes", "10 minutes"],
        "value": "10 minutes"});
    for (k, v) in props.as_object().unwrap() {
        p[k] = v.clone();
    }
    json!({"type": "choice", "id": "c", "props": p})
}

fn page(child: Value, wrap: Option<&str>) -> Register {
    let inner = match wrap {
        Some(kind) => json!({"type": kind, "id": "box", "children": [child]}),
        None => child,
    };
    serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "page", "slot": "page", "title": "Page", "icon": "mic", "tree":
            {"type": "column", "id": "root", "children": [inner]}}]}))
    .unwrap()
}

fn refusals(p: &Register) -> Vec<String> {
    let (_, rejected) = register_known(p, None, None, None, &LIMITS);
    rejected.into_iter().map(|r| format!("{r:?}")).collect()
}

#[test]
fn what_must_hold_for_the_prop_at_the_root_and_nested() {
    for wrap in [None, Some("row"), Some("group"), Some("section")] {
        for ok in [json!(true), json!(false)] {
            let got = refusals(&page(choice(json!({"repick": ok})), wrap));
            assert!(got.is_empty(), "{wrap:?} {ok}: {got:?}");
        }
        assert!(refusals(&page(choice(json!({})), wrap)).is_empty());
        for bad in [
            json!("true"),
            json!("false"),
            json!(1),
            json!(0),
            json!(null),
            json!([true]),
            json!({}),
        ] {
            let got = refusals(&page(choice(json!({"repick": bad})), wrap));
            assert!(
                got.len() == 1 && got[0].contains("ui.prop"),
                "{wrap:?} {bad}: {got:?}"
            );
        }
    }
}

#[test]
fn another_node_type_ignores_the_prop() {
    for node in [
        json!({"type": "label", "id": "n", "props": {"text": "x", "repick": 1}}),
        json!({"type": "toggle", "id": "n", "props": {"label": "x", "value": true, "repick": "yes"}}),
    ] {
        assert!(refusals(&page(node.clone(), None)).is_empty(), "{node}");
        let mut host = PanelHost::default();
        let rejected = host.register(M, "An app", None, &page(node, None));
        assert!(rejected.is_empty(), "{rejected:?}");
    }
}

fn set(v: Value) -> UiPatch {
    serde_json::from_value(json!({"panel": "page", "ops": [
        {"op": "set", "node": "c", "props": {
            "label": "Sleep time", "options": ["5 minutes", "10 minutes"],
            "value": "10 minutes", "repick": v}}]}))
    .unwrap()
}

fn repick_now(host: &PanelHost) -> Value {
    let p = host.panel(&PanelKey::new(M, "page")).unwrap();
    let json = serde_json::to_value(&p.tree).unwrap();
    json["children"][0]["props"]["repick"].clone()
}

#[test]
fn a_patch_cannot_set_a_bad_repick_and_a_good_one_is_taken() {
    let mut host = PanelHost::default();
    let rejected = host.register(M, "An app", None, &page(choice(json!({})), None));
    assert!(rejected.is_empty(), "{rejected:?}");
    let now = Instant::now();
    // Each patch lands in a slot of its own, so none is held back for the rate.
    let at = |n: u64| now + Duration::from_secs(10 * n);
    for (n, bad) in [json!("yes"), json!(1), json!([true]), json!({})]
        .into_iter()
        .enumerate()
    {
        let err = host
            .patch(M, &set(bad.clone()), at(n as u64 + 1))
            .unwrap_err();
        assert!(format!("{err:?}").contains("UiProp"), "{bad}: {err:?}");
        assert_eq!(
            repick_now(&host),
            Value::Null,
            "{bad}: the tree kept its value"
        );
    }
    host.patch(M, &set(json!(true)), at(10)).unwrap();
    assert_eq!(repick_now(&host), json!(true));
    // A `null` in a patch removes a prop, as for every prop: the choice is back to the default.
    host.patch(M, &set(json!(null)), at(11)).unwrap();
    assert_eq!(repick_now(&host), Value::Null);
}

#[test]
fn a_patch_held_back_for_the_rate_is_checked_when_it_is_applied() {
    let mut host = PanelHost::default();
    host.register(M, "An app", None, &page(choice(json!({})), None));
    let now = Instant::now() + Duration::from_secs(100);
    // The first patch takes the slot; the next two are held back and say nothing yet.
    host.patch(M, &set(json!(false)), now).unwrap();
    host.patch(M, &set(json!("yes")), now).unwrap();
    host.patch(M, &set(json!(true)), now).unwrap();
    assert_eq!(repick_now(&host), json!(false));
    // At the flush the bad one is dropped (a log line only) and the good one is taken.
    host.flush(now + Duration::from_secs(30));
    assert_eq!(repick_now(&host), json!(true));
    // A held-back bad patch alone changes nothing.
    host.patch(M, &set(json!(1)), now + Duration::from_secs(30))
        .unwrap();
    host.flush(now + Duration::from_secs(90));
    assert_eq!(repick_now(&host), json!(true));
}
