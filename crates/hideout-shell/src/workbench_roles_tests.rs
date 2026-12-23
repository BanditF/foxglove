// SPDX-License-Identifier: MIT
//! The choice between the two local models (G2a) as `hideout-workbench` builds its pages
//! (`hideout-panels/tests/vectors/workbench-roles.json`, written by that crate's `tests/roles.rs`):
//! the new-conversation page with the two local options, the note under it, the waking line, the
//! words while the other model is answering, and a conversation on the quick helper. Through the
//! real frame code with a mock feed, window-free. The review pictures go to `HIDEOUT_REVIEW_DIR`
//! (files `g2-*.png`): each case at 100% and 150%, light and dark, and two narrow cases at about
//! 730 logical px.
//!
//! What must hold: every page is taken and says what it carries; the choice is named by its label
//! and value; the note is on screen with two local options and not on Anthropic; the failed turn
//! has Retry; the page with one local model shown is today's.

use super::*;

const TALL: (u32, u32) = (1280, 4000);
const REVIEW: (u32, u32) = (1100, 1300);
const NARROW: (u32, u32) = (730, 1700);

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-roles.json"
    ))
    .unwrap()
}

fn shown(name: &str, size: (u32, u32)) -> Bench {
    let mut v = vectors();
    v["own_page"] = v["pages"][name].clone();
    let mut b = Bench::with(temp_dir(&format!("wbroles-{name}")), v);
    b.size = size;
    b.register("own_page");
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b
}

const NOTE: &str =
    "Claude on this PC runs one of these at a time. Switching usually takes 20 to 30\u{a0}seconds, up to about 2\u{a0}minutes.";

#[test]
fn the_pages_are_taken_and_say_what_they_carry() {
    let pages: Vec<String> = vectors()["pages"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert_eq!(pages.len(), 9, "{pages:?}");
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
    }
}

#[test]
fn the_choice_and_its_note_are_on_screen_and_the_busy_words_are_whole() {
    let b = shown("new_two_local", TALL);
    assert!(
        b.says("This PC, deep thinker (qwen/qwen4-35b-a3b)"),
        "{:?}",
        b.said()
    );
    assert!(b.says(NOTE));
    assert!(b
        .control("Runs on, This PC, deep thinker (qwen/qwen4-35b-a3b)")
        .is_some());
    let b = shown("new_two_local_key", TALL);
    assert!(b
        .control("Runs on, This PC, quick helper (acme/quick-mini)")
        .is_some());
    let b = shown("new_anthropic", TALL);
    assert!(
        !b.says(NOTE) && !b.says("Claude on this PC"),
        "{:?}",
        b.said()
    );
    let b = shown("new_quick_waking", TALL);
    assert!(b.says("Waking Claude on this PC"), "{:?}", b.said());
    let b = shown("new_busy", TALL);
    assert!(b.says(
        "Claude is answering in another conversation with the deep thinker. Send your message here when that reply is done, and the quick helper wakes."
    ));
    let b = shown("conv_busy", TALL);
    assert!(
        b.says("Press Retry when that reply is done."),
        "{:?}",
        b.said()
    );
    assert!(b.control("Retry").is_some(), "{:?}", b.said());
    // One local model shown: today's page, no note.
    let b = shown("new_quick_missing", TALL);
    assert!(b.says("Runs on this PC with qwen/qwen4-35b-a3b."));
    assert!(!b.says("one of these at a time"));
    let b = shown("conv_quick_header", TALL);
    assert!(b.says("Model: acme/quick-mini"), "{:?}", b.said());
    assert!(
        !b.says("Context size"),
        "no Context size choice: {:?}",
        b.said()
    );
}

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
fn renders_the_two_model_pages_for_review() {
    for (page, file) in [
        ("new_two_local", "g2-new-two-local"),
        ("new_two_local_key", "g2-new-two-local-key"),
        ("new_quick_waking", "g2-new-quick-waking"),
        ("new_anthropic", "g2-new-anthropic"),
        ("new_busy", "g2-new-busy"),
        ("conv_busy", "g2-conv-busy"),
        ("conv_quick_header", "g2-conv-quick-header"),
        ("conv_quick_reply", "g2-conv-quick-reply"),
        ("new_quick_missing", "g2-new-quick-missing"),
    ] {
        let mut b = shown(page, REVIEW);
        if !draw_for_review(file, &mut b) {
            return;
        }
    }
    let mut b = shown("new_two_local_key", NARROW);
    if !draw_narrow("g2-narrow-new-two-local-key", &mut b) {
        return;
    }
    let mut b = shown("conv_busy", NARROW);
    draw_narrow("g2-narrow-conv-busy", &mut b);
}
