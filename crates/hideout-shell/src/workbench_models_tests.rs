// SPDX-License-Identifier: MIT
//! The Models section of the Workbench page (G5c) as `hideout-workbench` builds it
//! (`hideout-panels/tests/vectors/workbench-models.json`, written by that crate's
//! `tests/library.rs` with a fake disk): the section in each state, through the real frame code
//! with a mock feed, window-free. The review pictures at 100% and 150% in both themes, and one
//! narrow case at 100%, go to `HIDEOUT_REVIEW_DIR` (files `g5-models-*.png`).
//!
//! What must hold: every page is taken and says what it carries; every button's accessible name
//! is its visible words; the lines the section has are drawn.

use super::*;

const APP: &str = "hideout.workbench";
const TALL: (u32, u32) = (1280, 4000);
const REVIEW: (u32, u32) = (1100, 2400);
const NARROW: (u32, u32) = (730, 3200);

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-models.json"
    ))
    .unwrap()
}

/// Sets `open` on every section of `tree`: the Files lists drawn unfolded, for the review.
fn unfolded(tree: &mut Value) {
    if tree["type"] == "section" {
        tree["props"]["open"] = json!(true);
    }
    if let Some(kids) = tree.get_mut("children").and_then(Value::as_array_mut) {
        kids.iter_mut().for_each(unfolded);
    }
}

fn shown(name: &str, own: &str, open_files: bool, size: (u32, u32)) -> Bench {
    let mut b = Bench::with(temp_dir(&format!("wbmod-{name}")), vectors());
    b.size = size;
    let mut tree = b.v["own"][own].clone();
    if open_files {
        unfolded(&mut tree);
    }
    let params = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": PAGE, "slot": "page", "title": "Workbench", "icon": "chat", "tree": tree}]}))
    .unwrap();
    b.router.push(Inbound::Register {
        call: 1,
        module: APP.into(),
        name: "Workbench".into(),
        declared: None,
        actions: None,
        params,
    });
    b.frames();
    b.hub.open(TabId::panel(APP, PAGE));
    for _ in 0..6 {
        b.frames();
    }
    b
}

/// The section's lines that are drawn open: the Files lines are folded away unless asked for.
fn lines(node: &Value, open_files: bool, out: &mut Vec<String>) {
    if node["type"] == "section" && !open_files {
        out.extend(node["props"]["title"].as_str().map(str::to_string));
        return;
    }
    let props = &node["props"];
    let name = match node["type"].as_str().unwrap_or_default() {
        "label" | "text" => props["text"].as_str(),
        "button" => props["label"].as_str(),
        "value" => props["value"].as_str(),
        _ => None,
    };
    out.extend(name.map(str::to_string));
    for child in node["children"].as_array().into_iter().flatten() {
        lines(child, open_files, out);
    }
}

fn buttons(node: &Value, out: &mut Vec<String>) {
    if node["type"] == "button" {
        out.extend(node["props"]["label"].as_str().map(str::to_string));
    }
    for child in node["children"].as_array().into_iter().flatten() {
        buttons(child, out);
    }
}

fn section(b: &Bench, own: &str) -> Value {
    fn find(n: &Value) -> Option<Value> {
        if n["id"] == "wb-models" {
            return Some(n.clone());
        }
        n["children"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(find)
    }
    find(&b.v["own"][own]).unwrap_or_else(|| panic!("{own}: no Models section"))
}

const PAGES: [(&str, &str); 12] = [
    ("g5-models-list", "page_list"),
    ("g5-models-missing", "page_missing"),
    ("g5-models-video-two", "page_video_two"),
    ("g5-models-use-answer", "page_use_answer"),
    ("g5-models-use-answer-missing", "page_use_answer_missing"),
    ("g5-models-disk-unknown", "page_disk_unknown"),
    ("g5-models-show-failed", "page_show_failed"),
    ("g5-models-busy-making", "page_busy_making"),
    ("g5-models-busy-waiting", "page_busy_waiting"),
    ("g5-models-shared", "page_files_shared"),
    ("g5-models-chat", "page_chat"),
    ("g5-models-chat-unchecked", "page_chat_unchecked"),
];

#[test]
fn the_models_section_is_taken_and_says_what_it_carries() {
    for (file, own) in PAGES {
        let b = shown(file, own, false, TALL);
        assert!(!b.says("Needs a newer Hideout"), "{file}: {:?}", b.said());
        let mut texts = Vec::new();
        lines(&section(&b, own), false, &mut texts);
        assert!(texts.len() > 10, "{file}: {texts:?}");
        for text in texts {
            assert!(b.says(&text), "{file}: {text:?} not in {:?}", b.said());
        }
        let mut names = Vec::new();
        buttons(&section(&b, own), &mut names);
        assert!(!names.is_empty(), "{file}");
        for w in names {
            assert!(b.said().contains(&w), "{file}: {w:?} in {:?}", b.said());
        }
    }
}

#[test]
fn the_files_lists_show_when_they_are_open() {
    let b = shown("files", "page_list", true, TALL);
    let mut texts = Vec::new();
    lines(&section(&b, "page_list"), true, &mut texts);
    let files: Vec<&String> = texts
        .iter()
        .filter(|t| t.contains(" · ") && t.contains(".safetensors"))
        .collect();
    assert!(files.len() >= 9, "{files:?}");
    for t in files {
        assert!(b.says(t), "{t:?} not in {:?}", b.said());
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
fn renders_the_models_section_for_review() {
    for (file, own) in PAGES {
        let mut b = shown(&format!("png-{file}"), own, false, REVIEW);
        if !draw_for_review(file, &mut b) {
            return;
        }
    }
    let mut b = shown("png-files", "page_list", true, (REVIEW.0, 3000));
    if !draw_for_review("g5-models-files", &mut b) {
        return;
    }
    let mut b = shown("png-narrow", "page_list", false, NARROW);
    if !draw_narrow("g5-narrow-models-list", &mut b) {
        return;
    }
    let mut b = shown("png-shared", "page_files_shared", true, (REVIEW.0, 3000));
    if !draw_for_review("g5-models-files-shared", &mut b) {
        return;
    }
    let mut b = shown("png-narrow-chat", "page_chat", false, NARROW);
    if !draw_narrow("g5-narrow-models-chat", &mut b) {
        return;
    }
    // The Files lists open at 730 px, 100% and 150%: every long name wraps, none is cut off.
    let mut b = shown("png-narrow-files", "page_list", true, (NARROW.0, 4200));
    draw_for_review("g5-narrow-models-files", &mut b);
}
