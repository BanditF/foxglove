// SPDX-License-Identifier: MIT
//! The Generate page and a job's G5b states (`hideout-panels/tests/vectors/workbench-generate-page.json`,
//! written by `hideout-workbench`'s `tests/generate.rs`): the new page in each state of the plan's
//! table, a job being made, waiting, asked for its go, stopped or failed (every failure the page can
//! say). Through the real frame code with a mock feed, window-free; the review pictures at 100% and
//! 150% in both themes, and narrow ones at 100%, go to `HIDEOUT_REVIEW_DIR` (files `g5-*.png`,
//! `g4-job-failed-*.png`).
//!
//! What must hold: every page is taken and says what it carries (every line, label and answer);
//! each button's accessible name is its visible words; a field is named by its label; nothing says
//! "Needs a newer Hideout".

use super::*;

const APP: &str = "hideout.workbench";
const TALL: (u32, u32) = (1280, 3000);
const REVIEW: (u32, u32) = (1100, 900);
const NARROW: (u32, u32) = (730, 1500);

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-generate-page.json"
    ))
    .unwrap()
}

fn shown(name: &str, list: &str, size: (u32, u32)) -> Bench {
    let mut b = Bench::with(temp_dir(&format!("wbgenpage-{name}")), vectors());
    b.size = size;
    let params = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": PAGE, "slot": "page", "title": "Workbench", "icon": "chat",
         "tree": b.v["own"]["page"]}]}))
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
    let list: UiChildren = serde_json::from_value(b.v["lists"][list].clone()).unwrap();
    b.router.push(Inbound::Children {
        module: APP.into(),
        list,
    });
    b.frames();
    b.hub.open(TabId::panel(APP, PAGE));
    for _ in 0..4 {
        b.frames();
    }
    b
}

fn open(b: &mut Bench, name: &str) {
    let page = b.v["pages"][name].clone();
    let panel = format!("{PAGE}.{}", words(&page, "child"));
    b.hub.open(TabId::panel(APP, panel.clone()));
    b.frames();
    let seq = b
        .router
        .take()
        .into_iter()
        .find_map(|o| match o {
            Outbound::ChildOpen(c) if c.params.panel == panel => Some(c.seq),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{name}: the page is not asked for"));
    b.router.push(Inbound::ChildOpened {
        module: APP.into(),
        seq,
        result: Ok(ChildOpened {
            child: None,
            title: words(&page, "title").to_string(),
            tree: page["tree"].clone(),
        }),
    });
    for _ in 0..4 {
        b.frames();
    }
}

fn named(node: &Value, out: &mut Vec<String>) {
    if node["type"] == "button" || node["type"] == "choice" || node["type"] == "text_input" {
        out.extend(node["props"]["label"].as_str().map(str::to_string));
    }
    for child in node["children"].as_array().into_iter().flatten() {
        named(child, out);
    }
}

/// The tree without what a closed section keeps folded away: that is not drawn.
fn drawn(node: &Value) -> Value {
    let mut node = node.clone();
    if node["type"] == "section" && node["props"]["open"] == false {
        node["children"] = json!([]);
    } else if let Some(kids) = node["children"].as_array() {
        node["children"] = Value::Array(kids.iter().map(drawn).collect());
    }
    node
}

fn says_all(b: &Bench, what: &str, tree: &Value) {
    let tree = &drawn(tree);
    let mut texts = Vec::new();
    must_say(tree, &mut texts);
    assert!(!texts.is_empty(), "{what}");
    for text in texts {
        assert!(b.says(&text), "{what}: {text:?} not in {:?}", b.said());
    }
    let mut names = Vec::new();
    named(tree, &mut names);
    for w in names {
        assert!(b.said().contains(&w), "{what}: {w:?} in {:?}", b.said());
    }
}

fn names() -> Vec<String> {
    vectors()["pages"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

#[test]
fn every_generate_page_is_taken_and_says_what_it_carries() {
    let all = names();
    assert!(all.len() > 50, "{}", all.len());
    for name in all {
        let mut b = shown(&format!("say-{name}"), "list", TALL);
        open(&mut b, &name);
        assert!(!b.says("Needs a newer Hideout"), "{name}: {:?}", b.said());
        let tree = b.v["pages"][name.as_str()]["tree"].clone();
        says_all(&b, &name, &tree);
    }
}

#[test]
fn the_pictures_and_videos_list_says_what_each_row_is() {
    for list in ["list", "failed"] {
        let b = shown(&format!("list-{list}"), list, TALL);
        for group in b.v["lists"][list]["groups"].as_array().unwrap() {
            assert!(b.says(words(group, "title")), "{list}: {:?}", b.said());
            for row in group["rows"].as_array().unwrap() {
                let name = match row["said"].as_str() {
                    Some(said) => format!("{}, {said}", words(row, "title")),
                    None => words(row, "title").to_string(),
                };
                assert!(b.said().contains(&name), "{name:?}: {:?}", b.said());
            }
        }
    }
}

fn draw(name: &str, b: &mut Bench, narrow: bool) -> bool {
    if !narrow {
        return draw_for_review(name, b);
    }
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
fn renders_the_generate_pages_for_review() {
    for name in names() {
        let mut b = shown(&format!("png-{name}"), "list", REVIEW);
        open(&mut b, &name);
        if !draw(&name, &mut b, false) {
            return;
        }
    }
    // Narrow: the form, the card, a long failure and a wide list.
    for name in [
        "g5-gen-new-video",
        "g5-gen-video-long",
        "g5-gen-model-other",
        "g5-job-needs-go",
        "g5-job-making-meter",
        "g4-job-failed-model-go-other",
        "g5-job-change-open",
    ] {
        if !names().iter().any(|n| n == name) {
            continue;
        }
        let mut b = shown(&format!("png-narrow-{name}"), "list", NARROW);
        open(&mut b, name);
        if !draw(&format!("g5-narrow-{name}"), &mut b, true) {
            return;
        }
    }
}
