// SPDX-License-Identifier: MIT
//! The hub's text fields, the API-key row and its buttons (1799), through the real frame code with
//! a mock feed, window-free: the edge of each is 3:1 on what it stands on at rest and the text
//! colour under the pointer, with focus and a press, the same width in every state (the box does
//! not move). The review pictures (100% and 150%, light and dark) go to `HIDEOUT_REVIEW_DIR`
//! (files `field-*.png`).

use super::choice::{px, states, tabs_to_the_box};
use super::*;

const REVIEW: (u32, u32) = (900, 560);

fn page() -> Value {
    json!({"type": "column", "id": "workbench", "children": [
        {"type": "markdown", "id": "wb-heading", "props": {"text": "# Workbench"}},
        {"type": "text_input", "id": "wb-note", "props": {
            "label": "Note for the next chat", "hint": "Type a note", "value": "Ask about the sleep time", "send": "Add"}},
        {"type": "text_input", "id": "wb-key", "props": {
            "label": "Anthropic API key", "hint": "Paste the key", "secret": true}},
        {"type": "row", "id": "wb-keys", "props": {}, "children": [
            {"type": "button", "id": "wb-replace", "props": {"label": "Replace key"}},
            {"type": "button", "id": "wb-remove", "props": {"label": "Remove key"}}]}]})
}

fn shown(name: &str) -> Bench {
    let mut v = vector();
    v["own_page"] = page();
    let mut b = Bench::with(temp_dir(&format!("wbfield-{name}")), v);
    b.size = REVIEW;
    b.register("own_page");
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b
}

/// The controls drawn for review: the name the accessibility tree gives, and a file tag.
const CONTROLS: [(&str, &str); 4] = [
    ("Note for the next chat", "text"),
    ("Anthropic API key", "key"),
    ("Add", "send"),
    ("Replace key", "button"),
];

/// A button by its label; a text field by the label drawn above it (a field's own name is its
/// text, so it is found from the label node that names it).
fn find(b: &Bench, name: &str) -> Option<(egui::accesskit::NodeId, egui::accesskit::Node)> {
    use egui::accesskit::Role;
    if let Some(found) = b.control(name) {
        return Some(found);
    }
    let nodes = &b.out.platform_output.accesskit_update.as_ref()?.nodes;
    let label = nodes
        .iter()
        .find(|(_, n)| {
            n.role() == Role::Label && n.value() == Some(name) || n.label() == Some(name)
        })
        .map(|(id, _)| *id)?;
    nodes
        .iter()
        .find(|(_, n)| {
            matches!(
                n.role(),
                Role::TextInput | Role::PasswordInput | Role::MultilineTextInput
            ) && n.labelled_by().contains(&label)
        })
        .cloned()
}

#[test]
fn renders_the_field_and_button_edges_for_review_and_they_reach_three_to_one() {
    for (name, tag) in CONTROLS {
        // A fresh page for each, so the Tab count starts from the top.
        let mut b = shown("render");
        let Some((node, n)) = find(&b, name) else {
            panic!("{name} is not drawn");
        };
        let r = n.bounds().unwrap();
        let at = egui::pos2(((r.x0 + r.x1) / 2.0) as f32, ((r.y0 + r.y1) / 2.0) as f32);
        let tabs = tabs_to_the_box(&mut b, node);
        for (ppp, percent) in [(1.0_f32, 100), (1.5, 150)] {
            for (theme, ttag, dark) in [
                (ThemeChoice::Dark, "dark", true),
                (ThemeChoice::Light, "light", false),
            ] {
                let mut rest_edge = None;
                for (state, frames) in states(at, tabs) {
                    // The open list is the choice's; a field or a button has no such state.
                    if state == "open" {
                        continue;
                    }
                    let (w, h) = (
                        (REVIEW.0 as f32 * ppp).round() as u32,
                        (REVIEW.1 as f32 * ppp).round() as u32,
                    );
                    let mut hub = shown(&format!("{tag}-{state}-{percent}-{ttag}"));
                    let draw = |c: &egui::Context| hub.hub.frame(c);
                    let Some(rgba) = rasterise_scaled(theme, ppp, (w, h), frames, draw) else {
                        eprintln!("no system font; render test skipped");
                        return;
                    };
                    save_png(
                        &format!("field-{tag}-{state}-{percent}-{ttag}.png"),
                        w,
                        h,
                        rgba.clone(),
                    );
                    // The left edge, mid-height, against what it stands on just outside it; the
                    // strongest of the next twelve pixels is the stroke.
                    let y = (((r.y0 + r.y1) / 2.0) as f32 * ppp) as u32;
                    let x0 = (r.x0 as f32 * ppp) as u32;
                    let bg = px(&rgba, w, x0 - 2, y);
                    let (edge, best) = (x0..x0 + 7)
                        .map(|x| px(&rgba, w, x, y))
                        .map(|c| (c, crate::theme::contrast(c, bg)))
                        .fold((bg, 0.0), |a, b| if b.1 > a.1 { b } else { a });
                    // Hover, focus and press are the same text-colour edge by design (the 1785 and
                    // 1798 rule), so their edge pixels are identical; only the caret tells a
                    // focused field from a hovered one. The shell test proves each state's stroke
                    // and the focus overlay separately.
                    let need = if state == "rest" { 3.0 } else { 7.0 };
                    assert!(
                        best >= need,
                        "{tag} {state} {percent}% dark={dark}: the edge is {best:.2}:1, wanted {need}"
                    );
                    // The first column in from the left where the pixel is not the page: the
                    // outer edge, the same in every state.
                    let left = (x0 - 2..x0 + 7)
                        .find(|x| px(&rgba, w, *x, y) != bg)
                        .unwrap();
                    match rest_edge {
                        None => rest_edge = Some((left, edge)),
                        Some((l, rest)) => {
                            assert_eq!(left, l, "{tag} {state} {percent}% dark={dark}: moved");
                            let step = crate::theme::contrast(edge, rest);
                            assert!(
                                step >= 2.0,
                                "{tag} {state} {percent}% dark={dark}: {step:.2}:1 from rest"
                            );
                        }
                    }
                    eprintln!("{tag} {state} {percent}% dark={dark}: edge {best:.2}:1");
                }
            }
        }
    }
}
