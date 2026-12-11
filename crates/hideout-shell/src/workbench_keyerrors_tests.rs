// SPDX-License-Identifier: MIT
//! The key route's failed turns (W3-4c) as `hideout-workbench` builds them
//! (`hideout-panels/tests/vectors/workbench-keyerrors.json`, written by that crate's
//! `tests/key_start.rs`): each line a key conversation can end with, in `attention` with Retry,
//! and an unknown error with a key-shaped word hidden. Through the real frame code with a mock
//! feed, window-free. The review pictures go to `HIDEOUT_REVIEW_DIR` (files `w34-conv-*.png`):
//! each case at 100% and 150%, light and dark, and two narrow cases at about 730 logical px.
//!
//! What must hold: every page is taken and says what it carries; each line is on screen in
//! full with a Retry button beside it; nothing of a key is on screen, only "[hidden]".

use super::*;

const TALL: (u32, u32) = (1280, 4000);
const REVIEW: (u32, u32) = (1100, 1100);
const NARROW: (u32, u32) = (730, 1400);

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-keyerrors.json"
    ))
    .unwrap()
}

fn shown(name: &str, size: (u32, u32)) -> Bench {
    let mut v = vectors();
    v["own_page"] = v["pages"][name].clone();
    let mut b = Bench::with(temp_dir(&format!("wbkeyerrors-{name}")), v);
    b.size = size;
    b.register("own_page");
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b
}

/// The page's name and the line it must say (a part of it, for the one with masked text).
const LINES: [(&str, &str); 10] = [
    (
        "needs_key",
        "needs a key first. Open Engines on the Workbench page",
    ),
    (
        "not_allowed",
        "Press Allow on the Workbench's card on Hideout's Apps page",
    ),
    ("key_unreadable", "couldn't read your API key on this PC"),
    ("key_refused", "Anthropic didn't accept your API key."),
    (
        "account_refused",
        "Anthropic says your account can't do this with your API key right now.",
    ),
    ("out_of_credit", "Your Anthropic account is out of credit."),
    (
        "offline",
        "Can't reach Anthropic. Check this PC's internet connection, then press Retry.",
    ),
    (
        "rate_limited",
        "Anthropic is limiting how fast this account can send. Wait a minute, then press Retry.",
    ),
    (
        "overloaded",
        "Anthropic's service is busy right now. Wait a few minutes, then press Retry.",
    ),
    (
        "other_masked",
        "Claude stopped with an error: Bad request: x-api-key was [hidden]",
    ),
];

#[test]
fn the_pages_are_taken_and_each_line_is_on_screen_with_retry() {
    let pages: Vec<String> = vectors()["pages"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert_eq!(pages.len(), LINES.len(), "{pages:?}");
    for (name, line) in LINES {
        let b = shown(name, TALL);
        assert!(!b.says("Needs a newer Hideout"), "{name}: {:?}", b.said());
        assert!(b.says(line), "{name}: {line:?} not in {:?}", b.said());
        assert!(b.control("Retry").is_some(), "{name}: {:?}", b.said());
        let tree = b.v["pages"][name].clone();
        let mut texts = Vec::new();
        must_say(&tree, &mut texts);
        for text in texts {
            assert!(b.says(&text), "{name}: {text:?} not in {:?}", b.said());
        }
        let said = b.said().join(" ").to_lowercase();
        assert!(!said.contains("sk-ant"), "{name}");
        assert!(!said.contains("canary"), "{name}");
        let words: Vec<&str> = said.split(|c: char| !c.is_alphanumeric()).collect();
        for banned in [
            "module", "plugin", "grant", "provider", "runner", "vendor", "thicket", "token",
        ] {
            assert!(!words.contains(&banned), "{name}: {banned}: {said}");
        }
    }
}

#[test]
fn renders_the_failed_turns_for_review() {
    for (name, _) in LINES {
        let file = format!("w34-conv-{}", name.replace('_', "-"));
        let mut b = shown(name, REVIEW);
        if !draw_for_review(&file, &mut b) {
            return;
        }
    }
    for (name, file) in [
        ("key_refused", "w34-narrow-conv-key-refused"),
        ("out_of_credit", "w34-narrow-conv-out-of-credit"),
        ("account_refused", "w34-narrow-conv-account-refused"),
    ] {
        let mut b = shown(name, NARROW);
        for (theme, tag) in [(ThemeChoice::Dark, "dark"), (ThemeChoice::Light, "light")] {
            let settled = vec![Vec::new(); 60];
            let size = b.size;
            let draw = |c: &egui::Context| b.hub.frame(c);
            let (w, h) = (scaled(size.0, 1.0), scaled(size.1, 1.0));
            let Some(rgba) = rasterise_scaled(theme, 1.0, (w, h), settled, draw) else {
                eprintln!("no system font; render test skipped");
                return;
            };
            save_png(&format!("{file}-100-{tag}.png"), w, h, rgba);
        }
    }
}
