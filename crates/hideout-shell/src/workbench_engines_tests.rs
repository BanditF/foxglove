// SPDX-License-Identifier: MIT
//! The Workbench's engines (#1697) as Thicket sends them
//! (`hideout-panels/tests/vectors/workbench-engines.json`, see its `SOURCE.md`): the Engines
//! content and a conversation on each engine, through the real frame code with a mock feed,
//! window-free. Every page is taken and drawn, and the review pictures are drawn at 100% and
//! 150% in both themes (all of them with `HIDEOUT_REVIEW_DIR` set, files `f7-*.png`).

use super::projects::must_draw;
use super::*;
use egui::accesskit::{Action, ActionRequest, Node, NodeId, Role};
use hideout_contract::messages::UiPatch;
use hideout_panels::PanelKey;

const WIDE: (u32, u32) = (1280, 800);
const MID: (u32, u32) = (1040, 700);
/// A window whose page is under 720 points: one pane at a time.
const NARROW: (u32, u32) = (760, 600);
/// Room for the whole Engines content in one picture.
const LONG: (u32, u32) = (1280, 1400);
/// Room for a whole page, so that nothing is left out for being scrolled away.
const TALL: (u32, u32) = (1280, 6000);

const ADDRESS: &str = "Server address";

/// The address field: a text box, named by the label above it.
fn address_field(b: &Bench) -> (NodeId, Node) {
    let nodes = &b
        .out
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes;
    let named = |id: &NodeId| {
        nodes
            .iter()
            .any(|(i, n)| i == id && [n.label(), n.value()].contains(&Some(ADDRESS)))
    };
    nodes
        .iter()
        .find(|(_, n)| n.role() != Role::Label && n.labelled_by().iter().any(named))
        .cloned()
        .unwrap_or_else(|| panic!("no address field: {:?}", b.said()))
}

/// The slice 2 vector with the engines' pages, lists and reply in place of its own.
fn vectors() -> Value {
    let engines: Value = serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-engines.json"
    ))
    .unwrap();
    let mut v = vector();
    for part in ["engine_pages", "pages", "lists", "reply", "refusals"] {
        v[part] = engines[part].clone();
    }
    v
}

fn names(part: &str) -> Vec<String> {
    vectors()[part]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

/// A hub of `size` with the Workbench page on screen, its own content the captured `own`.
fn engines_page(tag: &str, own: &str, size: (u32, u32)) -> Bench {
    let mut v = vectors();
    v["own_page"] = v["engine_pages"][own].clone();
    let mut b = Bench::with(temp_dir(&format!("wbe-{tag}")), v);
    b.size = size;
    b.register("own_page");
    let list = match own {
        "first_run" => "first_run",
        _ => "full",
    };
    b.list(b.v["lists"][list].clone());
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b
}

/// A hub of `size` with the captured conversation `page` open and on screen.
fn conversation(tag: &str, page: &str, size: (u32, u32)) -> Bench {
    let mut v = vectors();
    v["own_page"] = v["engine_pages"]["all_found"].clone();
    let mut b = Bench::with(temp_dir(&format!("wbe-{tag}")), v);
    b.size = size;
    b.register("own_page");
    b.list(b.v["lists"]["chats"].clone());
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b.open(page);
    b.frames();
    b
}

/// The tree the hub holds for `key` is the one sent: a refused tree leaves a stand-in.
fn taken(b: &Bench, key: &PanelKey, sent: &Value, name: &str) {
    let held = &b.hub.panels.panel(key).unwrap().tree;
    let sent_node: hideout_contract::panel::Node = serde_json::from_value(sent.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(held).unwrap(),
        serde_json::to_value(sent_node).unwrap(),
        "{name}: refused"
    );
    assert!(!b.says("Needs a newer Hideout"), "{name}");
    let mut texts = Vec::new();
    must_draw(sent, &mut texts);
    assert!(!texts.is_empty(), "{name}");
    let said = b.said();
    let missing: Vec<&String> = texts
        .iter()
        .filter(|t| !said.iter().any(|l| l.contains(t.as_str())))
        .collect();
    assert!(missing.is_empty(), "{name}: {missing:?} not in {said:?}");
}

#[test]
fn thickets_engine_states_are_taken_and_drawn_as_sent() {
    let states = names("engine_pages");
    assert_eq!(states.len(), 11, "{states:?}");
    for name in states {
        let b = engines_page(&name, &name, TALL);
        let sent = b.v["engine_pages"][&name].clone();
        taken(&b, &PanelKey::new(M, PAGE), &sent, &name);
    }
}

#[test]
fn thickets_conversations_on_each_engine_are_taken_and_drawn_as_sent() {
    let pages = names("pages");
    assert_eq!(pages.len(), 19, "{pages:?}");
    for name in pages {
        let b = conversation(&name, &name, TALL);
        let page = &b.v["pages"][&name];
        let key = PanelKey::new(M, format!("{PAGE}.{}", words(page, "child")));
        let sent = page["tree"].clone();
        taken(&b, &key, &sent, &name);
    }
}

#[test]
fn a_reply_from_claude_code_reaches_its_page() {
    let mut b = conversation("cc-reply", "cc_writing", WIDE);
    b.frames();
    assert!(b.says("Foxes curl up"), "{:?}", b.said());
}

/// Types the long address into the Engines content and presses Find models; Thicket refuses it
/// with the captured words and patches the status line.
fn refuse_the_address(b: &mut Bench) {
    let typed = words(&b.v["refusals"]["address"], "typed").to_string();
    let reason = words(&b.v["refusals"]["address"]["data"], "reason").to_string();
    let (target, _) = address_field(b);
    let focus = ActionRequest {
        action: Action::Focus,
        target,
        data: None,
    };
    let (w, h) = (b.size.0 as f32, b.size.1 as f32);
    for events in [
        vec![Event::AccessKitActionRequest(focus)],
        vec![Event::Text(typed.clone())],
    ] {
        b.out = b.ctx.run(input(w, h, events), |c| b.hub.frame(c));
        b.frames();
    }
    let _ = b.router.take();
    b.press("Find models");
    let sent: Vec<_> = b
        .router
        .take()
        .into_iter()
        .filter_map(|o| match o {
            Outbound::Event(e) => Some(e),
            _ => None,
        })
        .collect();
    let submit = sent
        .iter()
        .find(|e| e.event.kind == "submit")
        .unwrap_or_else(|| panic!("nothing was submitted: {:?}", b.said()));
    assert_eq!(submit.event.value, json!(typed));
    // The status line as it is after the refusal.
    let node = submit.event.node.clone();
    let refused = b.v["engine_pages"]["address_refused"].clone();
    let status = find(&refused, "e-local-status").unwrap()["props"].clone();
    let patch: UiPatch = serde_json::from_value(json!({"panel": PAGE, "ops": [
        {"op": "set", "node": "e-local-status",
         "props": {"value": status["value"], "tone": status["tone"]}}]}))
    .unwrap();
    for e in sent.iter().filter(|e| e.event.node != node) {
        b.router.push(Inbound::EventResult {
            seq: e.seq,
            result: Ok(()),
        });
    }
    b.router.push(Inbound::EventResult {
        seq: submit.seq,
        result: Err(reason),
    });
    b.router.push(Inbound::Patch {
        module: M.into(),
        patch,
    });
    b.frames();
}

fn find<'a>(node: &'a Value, id: &str) -> Option<&'a Value> {
    if node["id"] == id {
        return Some(node);
    }
    node["children"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|c| find(c, id))
}

#[test]
fn a_refused_address_stays_in_its_field_with_the_reason() {
    let mut b = engines_page("typed", "key_saved", TALL);
    refuse_the_address(&mut b);
    let typed = words(&b.v["refusals"]["address"], "typed").to_string();
    let reason = words(&b.v["refusals"]["address"]["data"], "reason").to_string();
    assert!(b.says(&reason), "{:?}", b.said());
    assert!(b.says("Only a server on this PC"), "{:?}", b.said());
    let (_, field) = address_field(&b);
    assert_eq!(field.value(), Some(typed.as_str()));
}

/// The header's choices are on screen at every width: a row that does not fit wraps.
#[test]
fn the_header_choices_stay_on_screen() {
    for page in ["cc_project", "local_project", "local_no_files"] {
        for (size, tag) in [(WIDE, "wide"), (MID, "mid"), (NARROW, "narrow")] {
            let b = conversation(&format!("header-{page}-{tag}"), page, size);
            for label in [
                "Edits, Ask first".to_string(),
                format!(
                    "Engine, {}",
                    words(&find_in(&b, page, "wb-engine")["props"], "value")
                ),
            ] {
                let bounds = b
                    .control(&label)
                    .and_then(|(_, n)| n.bounds())
                    .unwrap_or_else(|| panic!("{page} {tag}: no {label:?}: {:?}", b.said()));
                assert!(
                    bounds.x0 >= 0.0 && bounds.x1 <= f64::from(size.0),
                    "{page} {tag} {label:?}: {bounds:?}"
                );
            }
        }
    }
}

fn find_in(b: &Bench, page: &str, id: &str) -> Value {
    find(&b.v["pages"][page]["tree"], id).unwrap().clone()
}

#[test]
fn the_gaming_refusals_buttons_are_on_screen() {
    for (size, tag) in [(WIDE, "wide"), (NARROW, "narrow")] {
        let b = conversation(&format!("gaming-{tag}"), "local_reserved", size);
        for label in ["Open AI page", "Try again"] {
            assert!(b.button_on_screen(label), "{tag} {label}: {:?}", b.said());
        }
    }
}

/// Name, captured state and window. An Engines scene shows the Workbench page's own content.
type Scene = (&'static str, &'static str, (u32, u32));

const ENGINE_SCENES: &[Scene] = &[
    ("engines-first-run", "first_run", WIDE),
    ("engines-key-testing", "key_testing", WIDE),
    ("engines-key-saved", "key_saved", WIDE),
    ("engines-key-refused", "key_refused", WIDE),
    ("engines-found", "all_found", WIDE),
    ("engines-found-whole", "all_found", LONG),
    ("engines-switch-off-whole", "found_switch_off", LONG),
    ("engines-only-local-whole", "only_local", LONG),
    ("engines-not-found", "all_missing", WIDE),
    ("engines-not-found-whole", "all_missing", LONG),
    ("engines-claude-code-old-whole", "cc_old", LONG),
    ("engines-gaming-whole", "reserved", LONG),
    ("engines-narrow-found", "all_found", NARROW),
    ("engines-narrow-not-found", "all_missing", NARROW),
];

/// The Engines content with the long address typed and refused.
const REFUSED_SCENES: &[(&str, (u32, u32))] = &[
    ("engines-address-refused", WIDE),
    ("engines-address-refused-whole", LONG),
    ("engines-narrow-address-refused", NARROW),
];

const PAGE_SCENES: &[Scene] = &[
    ("chip-claude-api", "chip_api", WIDE),
    ("chip-local", "chip_local", WIDE),
    ("chip-claude-code", "chip_cc", WIDE),
    ("local-new", "local_new", WIDE),
    ("claude-code-new", "cc_new", WIDE),
    ("claude-code-starting", "cc_starting", WIDE),
    ("claude-code-writing-first", "cc_writing", WIDE),
    ("claude-code-writing", "cc_writing_again", WIDE),
    ("claude-code-stopped", "cc_stopped", WIDE),
    ("claude-code-signed-out", "cc_signed_out", WIDE),
    ("claude-code-switched-off", "cc_switched_off", WIDE),
    ("claude-code-project", "cc_project", WIDE),
    ("local-gaming", "local_reserved", WIDE),
    ("local-silent", "local_silent", WIDE),
    ("local-too-long", "local_long", WIDE),
    ("local-server-problem", "local_failed", WIDE),
    ("local-model-gone", "local_unlisted", WIDE),
    ("local-project", "local_project", WIDE),
    ("local-no-files", "local_no_files", WIDE),
    ("mid-local-project", "local_project", MID),
    ("narrow-chip-claude-api", "chip_api", NARROW),
    ("narrow-chip-claude-code", "chip_cc", NARROW),
    ("narrow-claude-code-signed-out", "cc_signed_out", NARROW),
    ("narrow-claude-code-project", "cc_project", NARROW),
    ("narrow-local-gaming", "local_reserved", NARROW),
    ("narrow-local-project", "local_project", NARROW),
    ("narrow-local-no-files", "local_no_files", NARROW),
];

/// The scenes drawn when nobody asked for the pictures: all of them take minutes in a debug
/// build.
const SMOKE: &[&str] = &["engines-narrow-address-refused", "narrow-local-gaming"];

/// Every scene is built; all are drawn only with `HIDEOUT_REVIEW_DIR` set.
#[test]
fn renders_the_engines_for_review() {
    let all = std::env::var_os("HIDEOUT_REVIEW_DIR").is_some();
    let draw = |name: &str, b: &mut Bench| {
        !(all || SMOKE.contains(&name)) || draw_for_review(&format!("f7-{name}"), b)
    };
    for (name, own, size) in ENGINE_SCENES {
        if !draw(name, &mut engines_page(&format!("png-{name}"), own, *size)) {
            return;
        }
    }
    for (name, size) in REFUSED_SCENES {
        let mut b = engines_page(&format!("png-{name}"), "key_saved", *size);
        refuse_the_address(&mut b);
        if !draw(name, &mut b) {
            return;
        }
    }
    for (name, page, size) in PAGE_SCENES {
        if !draw(name, &mut conversation(&format!("png-{name}"), page, *size)) {
            return;
        }
    }
}
