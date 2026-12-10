// SPDX-License-Identifier: MIT
//! The Workbench page's Long conversations section (C4a) as `hideout-workbench` builds it
//! (`hideout-panels/tests/vectors/workbench-long.json`, written by that crate's
//! `tests/long_vectors.rs`): first run, everything off, Gaming mode, the reservation, no search
//! program, a damaged setting and file, values set by hand, and a refused save. Through the real
//! frame code with a mock feed, window-free; the review pictures at 100% and 150% in both themes
//! go to `HIDEOUT_REVIEW_DIR` (files `c4a-*.png`).

use super::*;
use egui::accesskit::Toggled;

/// Room for a whole page, so that nothing is left out for being scrolled away.
const TALL: (u32, u32) = (1280, 3000);
/// The review pictures' window: the whole page at both scales.
const REVIEW: (u32, u32) = (1100, 1000);

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-long.json"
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
    let mut b = Bench::with(temp_dir(&format!("wblong-{name}")), v);
    b.size = size;
    b.register("own_page");
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b
}

/// Every toggle's and choice's `(accessible name, kind)` in a tree: a toggle by its label, a
/// choice as "label, value" (the hub's name for it).
fn controls(n: &Value, out: &mut Vec<(String, String)>) {
    let p = &n["props"];
    match n["type"].as_str().unwrap_or_default() {
        "toggle" => out.push((p["label"].as_str().unwrap().into(), "toggle".into())),
        "choice" => out.push((
            format!(
                "{}, {}",
                p["label"].as_str().unwrap(),
                p["value"].as_str().unwrap()
            ),
            "choice".into(),
        )),
        _ => {}
    }
    for c in n["children"].as_array().into_iter().flatten() {
        controls(c, out);
    }
}

#[test]
fn the_long_pages_are_taken_and_say_what_they_carry() {
    let pages = names();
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
        // Each toggle's and choice's accessible name is its visible words, exactly.
        let mut all = Vec::new();
        controls(&tree, &mut all);
        assert!(all.len() >= 2, "{name}");
        for (name_of, kind) in all {
            let found = b
                .control(&name_of)
                .unwrap_or_else(|| panic!("{name}: no {kind} {name_of:?} in {:?}", b.said()));
            let _ = found;
        }
        // The section's own title and the history fact are drawn.
        assert!(b.says("Long conversations"), "{name}: {:?}", b.said());
        assert!(b.says("Kept on this PC"), "{name}: {:?}", b.said());
    }
}

#[test]
fn a_toggle_sends_its_change_and_a_refused_save_puts_it_back_with_the_reason() {
    let reason = vectors()["refusals"]["save"].as_str().unwrap().to_string();
    let label = "Summarize automatically when the conversation gets long";
    let mut b = shown("first_run", TALL);
    let on = |b: &Bench| b.control(label).and_then(|(_, n)| n.toggled());
    assert_eq!(on(&b), Some(Toggled::True));
    b.press(label);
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
        .find(|e| e.event.node == "wb-lc-summarize")
        .unwrap_or_else(|| panic!("nothing was sent: {:?}", b.said()));
    assert_eq!(change.event.kind, "change");
    assert_eq!(change.event.value, json!(false));
    assert_eq!(on(&b), Some(Toggled::False), "changed at once");
    b.router.push(Inbound::EventResult {
        seq: change.seq,
        result: Err(reason.clone()),
    });
    b.frames();
    assert_eq!(on(&b), Some(Toggled::True), "put back");
    assert!(b.says(&reason), "{:?}", b.said());
    assert!(reason.contains("try again"));
}

#[test]
fn renders_the_long_pages_for_review() {
    for name in names() {
        let mut b = shown(&name, REVIEW);
        if !draw_for_review(&format!("c4a-{}", name.replace('_', "-")), &mut b) {
            return;
        }
    }
    // A save that failed: the press, then the hub's refusal under the page's title.
    for (key, name) in [
        ("save", "c4a-save-refused"),
        ("save_locked", "c4a-save-locked"),
    ] {
        let reason = vectors()["refusals"][key].as_str().unwrap().to_string();
        let mut b = shown("first_run", REVIEW);
        b.press("Summarize automatically when the conversation gets long");
        let seq = b
            .router
            .take()
            .into_iter()
            .find_map(|o| match o {
                Outbound::Event(e) if e.event.node == "wb-lc-summarize" => Some(e.seq),
                _ => None,
            })
            .expect("the press is sent");
        b.router.push(Inbound::EventResult {
            seq,
            result: Err(reason),
        });
        b.frames();
        draw_for_review(name, &mut b);
    }
}

/// #1784: the first unchecked toggle with the keyboard focus (the `active` style), for review:
/// Tab from the top until the first box takes it. In the dark picture the box's edge is the text
/// colour then (the sample below); the other box keeps the resting edge.
#[test]
fn renders_the_focused_unchecked_toggle_for_review() {
    let tab = |pressed| Event::Key {
        key: egui::Key::Tab,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Default::default(),
    };
    for (ppp, percent) in [(1.0, 100)] {
        for (theme, tag) in [(ThemeChoice::Dark, "dark"), (ThemeChoice::Light, "light")] {
            let mut b = shown("everything_off", REVIEW);
            let (w, h) = (scaled(b.size.0, ppp), scaled(b.size.1, ppp));
            let mut done = false;
            for presses in 1..=12 {
                let mut settled = vec![Vec::new(); 3];
                settled.extend((0..presses).map(|_| vec![tab(true), tab(false)]));
                settled.resize(settled.len() + 6, Vec::new());
                let draw = |c: &egui::Context| b.hub.frame(c);
                let Some(rgba) = rasterise_scaled(theme, ppp, (w, h), settled, draw) else {
                    return;
                };
                // The first box's left edge, at x 82 (points), the middle of its height.
                let px = |x: u32, y: u32| {
                    let i = ((y * w + x) * 4) as usize;
                    (rgba[i], rgba[i + 1], rgba[i + 2])
                };
                let (first, second) = (px(82, 273), px(82, 394));
                if first != second {
                    save_png(
                        &format!("c4a-everything-off-focus-{percent}-{tag}.png"),
                        w,
                        h,
                        rgba,
                    );
                    done = true;
                    break;
                }
            }
            assert!(done, "no Tab press focused the first toggle ({tag})");
        }
    }
}
