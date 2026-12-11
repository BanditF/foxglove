// SPDX-License-Identifier: MIT
//! The Workbench's sleep setting and wake words (SD3) as `hideout-workbench` builds them
//! (`hideout-panels/tests/vectors/workbench-sleep.json`, written by that crate's
//! `tests/sleep_vectors.rs`): the Engines section asleep, awake, waking and still waking, a value
//! written by hand, one that couldn't be used, Gaming mode, a refused save, and the
//! conversation's wake, gaming and reload-check lines. Through the real frame code with a mock
//! feed, window-free. The review pictures go to `HIDEOUT_REVIEW_DIR` (files `sd3-*.png`): each
//! case at 100% and 150%, light and dark, and the damaged page at about 730 logical px.
//!
//! What must hold: every page is taken and says what it carries; the choice's accessible name is
//! its label and its value; a pick sends its change, and a refused save puts the box back and says
//! why and what to do.

use super::*;

/// Room for a whole page, so that nothing is left out for being scrolled away.
const TALL: (u32, u32) = (1280, 4000);
/// The review pictures' window at 100% and 150%.
const REVIEW: (u32, u32) = (1100, 1300);
/// The narrow one, about 730 logical px wide.
const NARROW: (u32, u32) = (730, 1700);

const CHOICE: &str = "Claude on this PC sleeps when unused for";

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-sleep.json"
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
    let mut b = Bench::with(temp_dir(&format!("wbsleep-{name}")), v);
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
fn the_sleep_pages_are_taken_and_the_choice_is_named_by_its_words() {
    let pages = names();
    assert_eq!(pages.len(), 12, "{pages:?}");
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
    // The sleep words, by case.
    let b = shown("asleep", TALL);
    assert!(b.says("Ready, asleep"), "{:?}", b.said());
    assert!(b.control(&format!("{CHOICE}, 10 minutes")).is_some());
    let b = shown("hand_value", TALL);
    assert!(b.control(&format!("{CHOICE}, 45 seconds")).is_some());
    let b = shown("gaming", TALL);
    assert!(b.says("Paused"), "{:?}", b.said());
    assert!(!b.says("asleep") && !b.says("awake") && !b.says("waking"));
    assert!(b.control(&format!("{CHOICE}, 10 minutes")).is_some());
    let b = shown("still_waking", TALL);
    assert!(b.says("Still waking Claude on this PC."), "{:?}", b.said());
}

/// Picks `option` in the open choice: the box opens, then the option is pressed.
fn pick(b: &mut Bench, current: &str, option: &str) {
    b.press(&format!("{CHOICE}, {current}"));
    b.press(option);
}

#[test]
fn a_pick_sends_its_change_and_a_refused_save_puts_the_box_back_with_the_reason() {
    let reason = vectors()["refusals"]["save_locked"]
        .as_str()
        .unwrap()
        .to_string();
    let mut b = shown("asleep", TALL);
    pick(&mut b, "10 minutes", "30 seconds");
    let sent: Vec<_> = b
        .router
        .take()
        .into_iter()
        .filter_map(|o| match o {
            Outbound::Event(e) => Some(e),
            _ => None,
        })
        .collect();
    let change = sent
        .iter()
        .find(|e| e.event.node == "wb-engine-sleep")
        .unwrap_or_else(|| panic!("nothing was sent: {:?}", b.said()));
    assert_eq!(change.event.kind, "change");
    assert_eq!(change.event.value, json!("30 seconds"));
    b.router.push(Inbound::EventResult {
        seq: change.seq,
        result: Err(reason.clone()),
    });
    b.frames();
    assert!(
        b.control(&format!("{CHOICE}, 10 minutes")).is_some(),
        "put back: {:?}",
        b.said()
    );
    assert!(b.says(&reason), "{:?}", b.said());
    assert!(reason.contains("Read-only") && reason.contains("try again"));
}

#[test]
fn on_a_damaged_page_picking_the_shown_time_sends_the_change_and_on_a_good_one_it_does_not() {
    let sent = |b: &mut Bench| -> Vec<Value> {
        b.frames();
        b.router
            .take()
            .into_iter()
            .filter_map(|o| match o {
                Outbound::Event(e) if e.event.node == "wb-engine-sleep" => Some(e.event.value),
                _ => None,
            })
            .collect()
    };
    let mut b = shown("damaged", TALL);
    pick(&mut b, "10 minutes", "10 minutes");
    assert_eq!(sent(&mut b), [json!("10 minutes")], "{:?}", b.said());
    let mut b = shown("asleep", TALL);
    pick(&mut b, "10 minutes", "10 minutes");
    assert!(sent(&mut b).is_empty());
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

#[test]
fn renders_the_sleep_pages_for_review() {
    for name in names() {
        // The conversations' pages are shorter and fit a shorter window.
        let size = if name.contains("conv") {
            (1100, 1000)
        } else {
            REVIEW
        };
        let mut b = shown(&name, size);
        if !draw_for_review(&format!("sd3-{}", name.replace('_', "-")), &mut b) {
            return;
        }
    }
    // A save that failed: the pick, then the hub's refusal under the page's title.
    let reason = vectors()["refusals"]["save_locked"]
        .as_str()
        .unwrap()
        .to_string();
    let mut b = shown("asleep", REVIEW);
    pick(&mut b, "10 minutes", "30 seconds");
    let seq = b
        .router
        .take()
        .into_iter()
        .find_map(|o| match o {
            Outbound::Event(e) if e.event.node == "wb-engine-sleep" => Some(e.seq),
            _ => None,
        })
        .expect("the pick is sent");
    b.router.push(Inbound::EventResult {
        seq,
        result: Err(reason),
    });
    b.frames();
    if !draw_for_review("sd3-save-locked", &mut b) {
        return;
    }
    // The narrowest the page is drawn for review: about 730 logical pixels. The damaged page, and
    // the conversation's long status line, which wraps beside its label.
    let mut b = shown("damaged", NARROW);
    if !draw_narrow("sd3-narrow-damaged", &mut b) {
        return;
    }
    let mut b = shown("conv_still_waking", NARROW);
    draw_narrow("sd3-narrow-conv-still-waking", &mut b);
}
