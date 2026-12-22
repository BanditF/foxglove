// SPDX-License-Identifier: MIT
//! The Workbench's Memory picker (W3-3) as `hideout-workbench` builds it
//! (`hideout-panels/tests/vectors/workbench-memory.json`, written by that crate's
//! `tests/memory_vectors.rs`): the Engines box with no Long offered, Everyday, Long, a value that
//! couldn't be used, a Long default that isn't offered now and Gaming mode; the conversation's
//! header, its next-message line, the shorter-memory lines and the refusals. Through the real
//! frame code with a mock feed, window-free. The review pictures go to `HIDEOUT_REVIEW_DIR`
//! (files `w33-*.png`): each case at 100% and 150%, light and dark, and the two narrow cases at
//! about 730 logical px.
//!
//! What must hold: every page is taken and says what it carries; each choice's accessible name is
//! its label and its value; a pick sends its change, and a refused save or change puts the box
//! back and says why and what to do.

use super::*;

/// Room for a whole page, so that nothing is left out for being scrolled away.
const TALL: (u32, u32) = (1280, 4000);
/// The review pictures' window at 100% and 150%.
const REVIEW: (u32, u32) = (1100, 1300);
/// The narrow one, about 730 logical px wide.
const NARROW: (u32, u32) = (730, 1700);

const ENGINES_BOX: &str = "Memory for new conversations";
const HEADER_BOX: &str = "Context size";

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-memory.json"
    ))
    .unwrap()
}

fn names() -> Vec<String> {
    vectors()["pages"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

/// A hub of `size` with the page `name` as the Workbench's page, on screen.
fn shown(name: &str, size: (u32, u32)) -> Bench {
    let mut v = vectors();
    v["own_page"] = v["pages"][name].clone();
    let mut b = Bench::with(temp_dir(&format!("wbmemory-{name}")), v);
    b.size = size;
    b.register("own_page");
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b
}

fn choices(n: &Value, out: &mut Vec<String>) {
    if n["type"] == "choice" {
        out.push(format!(
            "{}, {}",
            n["props"]["label"].as_str().unwrap(),
            n["props"]["value"].as_str().unwrap()
        ));
    }
    for c in n["children"].as_array().into_iter().flatten() {
        choices(c, out);
    }
}

#[test]
fn the_memory_pages_are_taken_and_each_choice_is_named_by_its_words() {
    let pages = names();
    assert_eq!(pages.len(), 17, "{pages:?}");
    for name in pages {
        let b = shown(&name, TALL);
        assert!(!b.says("Needs a newer Hideout"), "{name}: {:?}", b.said());
        let tree = b.v["pages"][&name].clone();
        let mut texts = Vec::new();
        must_say(&tree, &mut texts);
        assert!(!texts.is_empty(), "{name}");
        for text in texts {
            assert!(b.says(&text), "{name}: {text:?} not in {:?}", b.said());
        }
        let mut all = Vec::new();
        choices(&tree, &mut all);
        for accessible in all {
            assert!(
                b.control(&accessible).is_some(),
                "{name}: no choice {accessible:?} in {:?}",
                b.said()
            );
        }
    }
    // Nothing of Memory without an offer.
    let b = shown("engines_no_long", TALL);
    assert!(
        !b.says(ENGINES_BOX) && !b.says("Long lets Claude"),
        "{:?}",
        b.said()
    );
    let b = shown("conv_no_long", TALL);
    assert!(b
        .control(&format!("{HEADER_BOX}, Everyday (262K)"))
        .is_none());
    // The words, by case.
    let b = shown("engines_long", TALL);
    assert!(b.control(&format!("{ENGINES_BOX}, Long (1M)")).is_some());
    let b = shown("engines_gaming", TALL);
    assert!(b.says("Paused"), "{:?}", b.said());
    assert!(b.control(&format!("{ENGINES_BOX}, Long (1M)")).is_some());
    let b = shown("conv_long_loaded", TALL);
    assert!(b.control(&format!("{HEADER_BOX}, Long (1M)")).is_some());
}

/// Picks `option` in the open choice: the box opens, then the option is pressed.
fn pick(b: &mut Bench, label: &str, current: &str, option: &str) {
    b.press(&format!("{label}, {current}"));
    b.press(option);
}

/// The change the pick sent for `node`, if any.
fn sent(b: &mut Bench, node: &str) -> Option<(u64, Value)> {
    b.frames();
    b.router.take().into_iter().find_map(|o| match o {
        Outbound::Event(e) if e.event.node == node => Some((e.seq, e.event.value)),
        _ => None,
    })
}

#[test]
fn a_pick_sends_its_change_and_a_refusal_puts_the_box_back_with_the_reason() {
    let refusals = vectors()["refusals"].clone();
    let cases = [
        (
            "engines_long",
            ENGINES_BOX,
            "Long (1M)",
            "Everyday (262K)",
            "wb-engine-memory",
            "save_locked",
        ),
        (
            "conv_running",
            HEADER_BOX,
            "Everyday (262K)",
            "Long (1M)",
            "wb-memory",
            "running",
        ),
        (
            "conv_too_long",
            HEADER_BOX,
            "Long (1M)",
            "Everyday (262K)",
            "wb-memory",
            "too_long",
        ),
    ];
    for (page, label, current, option, node, why) in cases {
        let reason = refusals[why].as_str().unwrap().to_string();
        let mut b = shown(page, TALL);
        pick(&mut b, label, current, option);
        let (seq, value) = sent(&mut b, node).unwrap_or_else(|| panic!("{page}: {:?}", b.said()));
        assert_eq!(value, json!(option), "{page}");
        b.router.push(Inbound::EventResult {
            seq,
            result: Err(reason.clone()),
        });
        b.frames();
        assert!(
            b.control(&format!("{label}, {current}")).is_some(),
            "{page}: put back: {:?}",
            b.said()
        );
        assert!(b.says(&reason), "{page}: {:?}", b.said());
    }
    assert!(refusals["too_long"]
        .as_str()
        .unwrap()
        .contains("Summarize automatically"));
}

#[test]
fn on_a_damaged_page_picking_the_shown_value_sends_the_change_and_on_a_good_one_it_does_not() {
    let mut b = shown("engines_damaged", TALL);
    pick(&mut b, ENGINES_BOX, "Everyday (262K)", "Everyday (262K)");
    assert_eq!(
        sent(&mut b, "wb-engine-memory").map(|s| s.1),
        Some(json!("Everyday (262K)")),
        "{:?}",
        b.said()
    );
    let mut b = shown("engines_everyday", TALL);
    pick(&mut b, ENGINES_BOX, "Everyday (262K)", "Everyday (262K)");
    assert!(sent(&mut b, "wb-engine-memory").is_none());
}

/// The narrow pictures: the page at 100% in both themes.
fn draw_narrow(name: &str, b: &mut Bench) -> bool {
    for (theme, tag) in [(ThemeChoice::Dark, "dark"), (ThemeChoice::Light, "light")] {
        let settled = vec![Vec::new(); 60];
        let size = b.size;
        let draw = |c: &egui::Context| b.hub.frame(c);
        let (w, h) = (scaled(size.0, 1.0), scaled(size.1, 1.0));
        let Some(rgba) = rasterise_scaled(theme, 1.0, (w, h), settled, draw) else {
            eprintln!("no system font; render test skipped");
            return false;
        };
        save_png(&format!("{name}-100-{tag}.png"), w, h, rgba);
    }
    true
}

/// A refusal drawn: the pick, then the hub's answer under the page's title.
fn refused(page: &str, label: &str, current: &str, option: &str, node: &str, why: &str) -> Bench {
    let reason = vectors()["refusals"][why].as_str().unwrap().to_string();
    let mut b = shown(page, REVIEW);
    pick(&mut b, label, current, option);
    let (seq, _) = sent(&mut b, node).expect("the pick is sent");
    b.router.push(Inbound::EventResult {
        seq,
        result: Err(reason),
    });
    b.frames();
    b
}

#[test]
fn renders_the_memory_pages_for_review() {
    for name in names() {
        // The two pages the refusals are drawn on are drawn with them, below.
        if matches!(name.as_str(), "conv_running" | "conv_too_long") {
            continue;
        }
        // The conversations' pages are shorter and fit a shorter window.
        let size = if name.contains("conv") {
            (1100, 1000)
        } else {
            REVIEW
        };
        let mut b = shown(&name, size);
        let file = format!("w33-{}", name.replace('_', "-"));
        if !draw_for_review(&file, &mut b) {
            return;
        }
    }
    let mut b = refused(
        "engines_long",
        ENGINES_BOX,
        "Long (1M)",
        "Everyday (262K)",
        "wb-engine-memory",
        "save_locked",
    );
    if !draw_for_review("w33-engines-save-locked", &mut b) {
        return;
    }
    let mut b = refused(
        "conv_running",
        HEADER_BOX,
        "Everyday (262K)",
        "Long (1M)",
        "wb-memory",
        "running",
    );
    if !draw_for_review("w33-conv-refused-running", &mut b) {
        return;
    }
    let mut b = refused(
        "conv_too_long",
        HEADER_BOX,
        "Long (1M)",
        "Everyday (262K)",
        "wb-memory",
        "too_long",
    );
    if !draw_for_review("w33-conv-refused-too-long", &mut b) {
        return;
    }
    // The narrowest the page is drawn for review: about 730 logical pixels.
    let mut b = shown("engines_long", NARROW);
    if !draw_narrow("w33-narrow-engines-long", &mut b) {
        return;
    }
    let mut b = shown("conv_header", NARROW);
    if !draw_narrow("w33-narrow-conv-header", &mut b) {
        return;
    }
    // The amber lines run to two or three lines here.
    let mut b = shown("conv_busy", NARROW);
    if !draw_narrow("w33-narrow-conv-busy", &mut b) {
        return;
    }
    let mut b = shown("conv_long_short", NARROW);
    draw_narrow("w33-narrow-conv-long-short", &mut b);
}
