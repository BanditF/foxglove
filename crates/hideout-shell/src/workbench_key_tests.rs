// SPDX-License-Identifier: MIT
//! The Workbench's API-key row (W3-4a) as `hideout-workbench` builds it
//! (`hideout-panels/tests/vectors/workbench-key.json`, written by that crate's
//! `tests/key_vectors.rs`): the Engines section in each state of the row, and the reworded search
//! note. Through the real frame code with a mock feed, window-free. The review pictures go to
//! `HIDEOUT_REVIEW_DIR` (files `w34-*.png`): each case at 100% and 150%, light and dark, and two
//! narrow cases at about 730 logical px.
//!
//! What must hold: every page is taken and says what it carries; the key field is drawn masked
//! with the hub's own Save beside it where a key can be pasted, and nowhere else; each button is
//! found by its own words; a press sends its click; nothing of a key is on screen.

use super::*;

/// Room for a whole page, so that nothing is left out for being scrolled away.
const TALL: (u32, u32) = (1280, 4000);
/// The review pictures' window at 100% and 150%.
const REVIEW: (u32, u32) = (1100, 1300);
/// The narrow one, about 730 logical px wide.
const NARROW: (u32, u32) = (730, 1700);

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-key.json"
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

/// A hub with the page `name` as the Workbench's page, on screen.
fn shown(name: &str, size: (u32, u32)) -> Bench {
    let mut v = vectors();
    v["own_page"] = v["pages"][name].clone();
    let mut b = Bench::with(temp_dir(&format!("wbkey-{name}")), v);
    b.size = size;
    b.register("own_page");
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b
}

#[test]
fn the_key_pages_are_taken_and_say_what_they_carry() {
    let pages = names();
    assert_eq!(pages.len(), 19, "{pages:?}");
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
        assert!(b.says("Claude with your API key"), "{name}: {:?}", b.said());
        assert!(b.says("Conversations with Claude with your API key send"));
        // Never a dotted mask or any part of a key.
        assert!(!b.says("sk-ant-api03"), "{name}");
        assert!(!b.said().iter().any(|s| s.contains('\u{2022}')), "{name}");
    }
}

/// How many masked fields are on screen (a screen reader's password fields), and whether their
/// label is drawn above them.
fn masked(b: &Bench) -> usize {
    b.out
        .platform_output
        .accesskit_update
        .as_ref()
        .map(|u| {
            u.nodes
                .iter()
                .filter(|(_, n)| n.role() == egui::accesskit::Role::PasswordInput)
                .count()
        })
        .unwrap_or(0)
}

#[test]
fn each_state_draws_its_controls_by_their_own_words() {
    let b = shown("key_none", TALL);
    assert_eq!(masked(&b), 1, "{:?}", b.said());
    assert!(b.says("API key") && !b.says("New API key"));
    assert!(b.says("Save"), "the hub's own Save: {:?}", b.said());
    assert!(b.control("Replace key").is_none());
    assert!(b.says("Paste an API key from your Claude Console account"));
    let b = shown("key_saved", TALL);
    assert!(b.says("Key saved"));
    assert!(b.control("Replace key").is_some() && b.control("Remove key").is_some());
    assert_eq!(masked(&b), 0);
    let b = shown("key_replace", TALL);
    assert_eq!(masked(&b), 1);
    assert!(b.says("New API key"), "{:?}", b.said());
    assert!(b.control("Cancel").is_some());
    let b = shown("key_confirm_remove", TALL);
    assert!(b.says("Remove your API key from this PC?"));
    assert!(b.control("Remove key").is_some() && b.control("Keep key").is_some());
    assert!(b.control("Replace key").is_none());
    let b = shown("key_not_allowed", TALL);
    assert!(b.says("Needs your OK in Hideout"));
    assert_eq!(masked(&b), 0);
    assert!(b.control("Replace key").is_none());
    let b = shown("key_refused", TALL);
    assert!(b.says("Anthropic didn't accept this key"));
    assert!(b.control("Replace key").is_some());
    let b = shown("key_gaming", TALL);
    assert!(b.says("Paused") && b.says("Key saved"), "{:?}", b.said());
}

/// The events a press of `label` sent to the app, for `node`.
fn clicked(b: &mut Bench, label: &str, node: &str) -> bool {
    b.press(label);
    b.frames();
    b.router.take().into_iter().any(|o| match o {
        Outbound::Event(e) => e.event.node == node && e.event.kind == "click",
        _ => false,
    })
}

#[test]
fn a_press_on_a_key_button_sends_its_click() {
    for (page, label, node) in [
        ("key_saved", "Replace key", "wb-engine-key-replace"),
        ("key_saved", "Remove key", "wb-engine-key-remove"),
        ("key_replace", "Cancel", "wb-engine-key-cancel"),
        (
            "key_confirm_remove",
            "Remove key",
            "wb-engine-key-remove-yes",
        ),
        ("key_confirm_remove", "Keep key", "wb-engine-key-keep"),
    ] {
        let mut b = shown(page, TALL);
        assert!(clicked(&mut b, label, node), "{page}: {label}");
    }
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
fn renders_the_key_pages_for_review() {
    for (page, file) in [
        ("key_not_allowed", "w34-key-not-allowed"),
        ("key_none", "w34-key-none"),
        ("key_saved", "w34-key-saved"),
        ("key_saved_answer", "w34-key-saved-answer"),
        ("key_replace", "w34-key-replace"),
        ("key_refused", "w34-key-refused"),
        ("key_confirm_remove", "w34-key-confirm-remove"),
        ("key_refused_replace", "w34-key-refused-replace"),
        ("key_not_api_key", "w34-key-not-api-key"),
        ("key_save_shape", "w34-key-save-shape"),
        ("key_save_signin", "w34-key-save-signin"),
        ("key_save_failed", "w34-key-save-failed"),
        ("key_gaming", "w34-key-gaming"),
        ("lc_search_note", "w34-lc-search-note"),
    ] {
        let mut b = shown(page, REVIEW);
        // The search note is at the page's end: the wheel turns to it.
        if page == "lc_search_note" {
            b.wheel = -100_000.0;
        }
        if !draw_for_review(file, &mut b) {
            return;
        }
    }
    // The narrowest the page is drawn for review: about 730 logical pixels.
    let mut b = shown("key_none", NARROW);
    if !draw_narrow("w34-narrow-key-none", &mut b) {
        return;
    }
    let mut b = shown("key_confirm_remove", NARROW);
    draw_narrow("w34-narrow-key-confirm-remove", &mut b);
}
