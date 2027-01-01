// SPDX-License-Identifier: MIT
//! The key route's pages (W3-4b) as `hideout-workbench` builds them
//! (`hideout-panels/tests/vectors/workbench-keyroute.json`, written by that crate's
//! `tests/key_start.rs`): the new-conversation page with and without the "Runs on" choice, the
//! conversation header, a reply with its cost, Gaming mode, and the Workbench list with both
//! kinds. Through the real frame code with a mock feed, window-free. The review pictures go to
//! `HIDEOUT_REVIEW_DIR` (files `w34-*.png`): each case at 100% and 150%, light and dark, and two
//! narrow cases at about 730 logical px.
//!
//! What must hold: every page is taken and says what it carries; "Runs on" is drawn only where
//! the key is usable; the two kinds of conversation are told apart by their title; the cost line
//! is on screen with the key; nothing of a key is on screen.

use super::*;

const TALL: (u32, u32) = (1280, 4000);
const REVIEW: (u32, u32) = (1100, 1300);
const NARROW: (u32, u32) = (730, 1700);

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-keyroute.json"
    ))
    .unwrap()
}

fn shown(name: &str, size: (u32, u32)) -> Bench {
    let mut v = vectors();
    v["own_page"] = v["pages"][name].clone();
    let mut b = Bench::with(temp_dir(&format!("wbkeyroute-{name}")), v);
    b.size = size;
    b.register("own_page");
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b
}

#[test]
fn the_pages_are_taken_and_say_what_they_carry() {
    let pages: Vec<String> = vectors()["pages"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert_eq!(pages.len(), 11, "{pages:?}");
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
        assert!(!b.says("sk-ant"), "{name}");
    }
}

#[test]
fn runs_on_is_drawn_only_with_a_key_and_the_titles_and_cost_are_on_screen() {
    let b = shown("new_no_key", TALL);
    assert!(
        !b.says("Runs on") || b.says("Runs on this PC"),
        "{:?}",
        b.said()
    );
    assert!(!b.says("Anthropic, with your API key"));
    let b = shown("new_runs_on_local", TALL);
    assert!(b.says("Runs on") && b.says("This PC (qwen/qwen4-35b-a3b)"));
    assert!(b.says("Waking Claude on this PC"), "{:?}", b.said());
    let b = shown("new_runs_on_key", TALL);
    assert!(b.says("Anthropic, with your API key"));
    let b = shown("conv_key_header", TALL);
    assert!(
        b.says("fox den \u{b7} Claude with your API key"),
        "{:?}",
        b.said()
    );
    let b = shown("conv_key_reply", TALL);
    assert!(b.says("Cost so far: $0.51"));
    // The key route lists Claude's own models, never the one on this PC.
    assert!(
        b.says("Default (recommended)") && !b.says("qwen"),
        "{:?}",
        b.said()
    );
    let b = shown("conv_key_gaming", TALL);
    assert!(b.says("Claude is working"), "{:?}", b.said());
    assert!(b.control("Stop").is_some(), "{:?}", b.said());
    assert!(!b.says("Paused while you're gaming") && !b.says("gaming"));
    let b = shown("conv_local_title", TALL);
    assert!(b.says("fox den \u{b7} Claude on this PC"), "{:?}", b.said());
    assert!(!b.says("Cost so far"));
    let b = shown("workbench_both", TALL);
    assert!(b.says("Claude on this PC") && b.says("Claude with your API key"));
    assert!(b.says("Ready, asleep"), "{:?}", b.said());
}

/// The labels of the controls the keyboard reaches, in order, one Tab at a time.
fn tab_stops(b: &mut Bench, presses: usize) -> Vec<String> {
    let (w, h) = (b.size.0 as f32, b.size.1 as f32);
    let mut stops = Vec::new();
    for _ in 0..presses {
        let events = vec![key(Key::Tab, Modifiers::NONE)];
        b.out = b.ctx.run(input(w, h, events), |c| b.hub.frame(c));
        b.out = b.ctx.run(input(w, h, Vec::new()), |c| b.hub.frame(c));
        let update = b.out.platform_output.accesskit_update.as_ref().unwrap();
        let at = update.focus;
        let label = update
            .nodes
            .iter()
            .find(|(id, _)| *id == at)
            .and_then(|(_, n)| n.label().map(str::to_string))
            .unwrap_or_default();
        if stops.last() != Some(&label) {
            stops.push(label);
        }
    }
    stops
}

#[test]
fn the_choice_is_named_by_its_label_and_value_and_sits_between_the_folder_and_the_message() {
    for (page, value) in [
        ("new_runs_on_local", "This PC (qwen/qwen4-35b-a3b)"),
        ("new_runs_on_key", "Anthropic, with your API key"),
    ] {
        let mut b = shown(page, TALL);
        // Spoken as "Runs on, {value}".
        assert!(
            b.control(&format!("Runs on, {value}")).is_some(),
            "{page}: {:?}",
            b.said()
        );
        // Tab order: Choose folder, then Runs on, then the message box (named by its label since
        // #2123 journey run 2; Send is off while it is empty, so Tab skips it).
        let stops = tab_stops(&mut b, 12);
        let at = |needle: &str| {
            stops
                .iter()
                .position(|s| s.starts_with(needle))
                .unwrap_or_else(|| panic!("{page}: no stop {needle:?} in {stops:?}"))
        };
        let (folder, runs) = (at("Choose folder"), at("Runs on"));
        assert!(folder < runs, "{stops:?}");
        assert!(
            stops[runs + 1..].iter().any(|s| s.starts_with("Message")),
            "the message box comes after the choice: {stops:?}"
        );
    }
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
fn renders_the_key_route_pages_for_review() {
    for (page, file) in [
        ("new_no_key", "w34-new-no-key"),
        ("new_runs_on_local", "w34-new-runs-on-local"),
        ("new_runs_on_key", "w34-new-runs-on-key"),
        ("new_gaming_key", "w34-new-gaming-key"),
        ("conv_key_header", "w34-conv-key-header"),
        ("conv_key_reply", "w34-conv-key-reply"),
        ("conv_key_gaming", "w34-conv-key-gaming"),
        ("conv_local_title", "w34-conv-local-title"),
        ("workbench_both", "w34-workbench-both"),
    ] {
        let mut b = shown(page, REVIEW);
        if !draw_for_review(file, &mut b) {
            return;
        }
    }
    let mut b = shown("new_runs_on_key", NARROW);
    if !draw_narrow("w34-narrow-new-runs-on", &mut b) {
        return;
    }
    let mut b = shown("conv_key_header", NARROW);
    draw_narrow("w34-narrow-conv-key-header", &mut b);
}

/// (W3-4e) The line a key conversation shows after 45 s of nothing.
const STILL_WAITING: &str = "Still waiting for Anthropic. The reply may still come. To give up, press Stop; your message stays here.";

#[test]
fn the_still_waiting_line_is_on_screen_in_full_with_stop_and_no_working_line() {
    for page in ["conv_key_still_waiting_first", "conv_key_still_waiting_mid"] {
        for size in [TALL, NARROW] {
            let b = shown(page, size);
            assert!(b.says(STILL_WAITING), "{page}: {:?}", b.said());
            assert!(!b.says("Claude is working"), "{page}: {:?}", b.said());
            assert!(b.control("Stop").is_some(), "{page}: {:?}", b.said());
            assert!(!b.says("sk-ant") && !b.says("canary"), "{page}");
        }
    }
    // Part-way through a reply the cost line is still in its place.
    assert!(shown("conv_key_still_waiting_mid", TALL).says("Cost so far: $0.51"));
}

#[test]
fn renders_the_still_waiting_line_for_review() {
    for (page, file) in [
        (
            "conv_key_still_waiting_first",
            "w34e-conv-still-waiting-first",
        ),
        ("conv_key_still_waiting_mid", "w34e-conv-still-waiting-mid"),
    ] {
        let mut b = shown(page, REVIEW);
        if !draw_for_review(file, &mut b) {
            return;
        }
    }
    let mut b = shown("conv_key_still_waiting_mid", NARROW);
    draw_narrow("w34e-narrow-conv-still-waiting", &mut b);
}
