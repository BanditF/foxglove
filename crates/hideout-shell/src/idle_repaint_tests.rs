// SPDX-License-Identifier: MIT
//! An idle page asks for no frame (#2093): every page tree the Workbench vectors hold
//! (`hideout-panels/tests/vectors/workbench*.json`, as `hideout-workbench` and Thicket build
//! them), drawn as a module's page through the real frame code with a mock feed, window-free.
//! Once it has settled (no input, nothing new from the module), a frame must not ask for the
//! next one at once: a shown window would then repaint without end, at the display's rate in
//! front and at well over 1000 frames a second behind a full-screen game (the hub of #2093).
//!
//! A frame may ask for one later (a countdown, a picture that has not come), never sooner than
//! [`SOONEST`].

use super::*;
use hideout_panels::streams;
use std::time::Duration;

/// The soonest a settled page may ask for its next frame.
const SOONEST: Duration = Duration::from_millis(250);

/// Every vector file of the Workbench pages.
const VECTORS: &[(&str, &str)] = &[
    (
        "workbench",
        include_str!("../../hideout-panels/tests/vectors/workbench.json"),
    ),
    (
        "acp",
        include_str!("../../hideout-panels/tests/vectors/workbench-acp.json"),
    ),
    (
        "delete",
        include_str!("../../hideout-panels/tests/vectors/workbench-delete.json"),
    ),
    (
        "download",
        include_str!("../../hideout-panels/tests/vectors/workbench-download.json"),
    ),
    (
        "earlier",
        include_str!("../../hideout-panels/tests/vectors/workbench-earlier.json"),
    ),
    (
        "engines",
        include_str!("../../hideout-panels/tests/vectors/workbench-engines.json"),
    ),
    (
        "folders",
        include_str!("../../hideout-panels/tests/vectors/workbench-folders.json"),
    ),
    (
        "gaming",
        include_str!("../../hideout-panels/tests/vectors/workbench-gaming.json"),
    ),
    (
        "generate-page",
        include_str!("../../hideout-panels/tests/vectors/workbench-generate-page.json"),
    ),
    (
        "generate",
        include_str!("../../hideout-panels/tests/vectors/workbench-generate.json"),
    ),
    (
        "key",
        include_str!("../../hideout-panels/tests/vectors/workbench-key.json"),
    ),
    (
        "keyerrors",
        include_str!("../../hideout-panels/tests/vectors/workbench-keyerrors.json"),
    ),
    (
        "keyroute",
        include_str!("../../hideout-panels/tests/vectors/workbench-keyroute.json"),
    ),
    (
        "live",
        include_str!("../../hideout-panels/tests/vectors/workbench-live.json"),
    ),
    (
        "local",
        include_str!("../../hideout-panels/tests/vectors/workbench-local.json"),
    ),
    (
        "long",
        include_str!("../../hideout-panels/tests/vectors/workbench-long.json"),
    ),
    (
        "maker",
        include_str!("../../hideout-panels/tests/vectors/workbench-maker.json"),
    ),
    (
        "memory",
        include_str!("../../hideout-panels/tests/vectors/workbench-memory.json"),
    ),
    (
        "models",
        include_str!("../../hideout-panels/tests/vectors/workbench-models.json"),
    ),
    (
        "plugins",
        include_str!("../../hideout-panels/tests/vectors/workbench-plugins.json"),
    ),
    (
        "projects",
        include_str!("../../hideout-panels/tests/vectors/workbench-projects.json"),
    ),
    (
        "reply-pictures",
        include_str!("../../hideout-panels/tests/vectors/workbench-reply-pictures.json"),
    ),
    (
        "roles",
        include_str!("../../hideout-panels/tests/vectors/workbench-roles.json"),
    ),
    (
        "service",
        include_str!("../../hideout-panels/tests/vectors/workbench-service.json"),
    ),
    (
        "sleep",
        include_str!("../../hideout-panels/tests/vectors/workbench-sleep.json"),
    ),
    (
        "terminal",
        include_str!("../../hideout-panels/tests/vectors/workbench-terminal.json"),
    ),
    (
        "undo",
        include_str!("../../hideout-panels/tests/vectors/workbench-undo.json"),
    ),
    (
        "warm",
        include_str!("../../hideout-panels/tests/vectors/workbench-warm.json"),
    ),
];

/// A panel tree's root: a node with a type and children.
fn is_tree(v: &Value) -> bool {
    v["type"].is_string() && v["children"].is_array()
}

/// Every page tree in `v` with its path, the outermost only (a tree's own nodes are not pages).
fn trees(v: &Value, path: String, out: &mut Vec<(String, Value)>) {
    if is_tree(v) {
        out.push((path, v.clone()));
        return;
    }
    match v {
        Value::Object(m) => {
            for (k, child) in m {
                trees(child, format!("{path}/{k}"), out);
            }
        }
        Value::Array(a) => {
            for (i, child) in a.iter().enumerate() {
                trees(child, format!("{path}/{i}"), out);
            }
        }
        _ => {}
    }
}

/// How soon the last frame of `b` asked for the next one.
fn asks_in(b: &Bench) -> Duration {
    b.out.viewport_output[&egui::ViewportId::ROOT].repaint_delay
}

/// `n` passes of `b`'s hub with no input, at `scale` physical pixels a point.
fn passes(b: &mut Bench, scale: f32, n: usize) {
    for _ in 0..n {
        let mut raw = input(b.size.0 as f32, b.size.1 as f32, Vec::new());
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(scale);
        b.out = b.ctx.run(raw, |c| b.hub.frame(c));
    }
}

/// The page `tree` as the Workbench's own page, on screen in a window of `size` points at
/// `scale`, settled.
fn settled(name: &str, tree: Value, size: (u32, u32), scale: f32) -> Bench {
    let v = json!({"reply": {"panel": "none", "text": ""}, "own_page": tree});
    let mut b = Bench::with(temp_dir(&format!("idle-{name}")), v);
    b.size = size;
    b.register("own_page");
    b.hub.open(TabId::panel(M, PAGE));
    // Layout, fonts, a first focus or announcement, a scroll to the end: a few passes.
    passes(&mut b, scale, 24);
    b
}

/// The names of the pages that, settled in a window of `size` at `scale`, still ask for a
/// frame sooner than [`SOONEST`], with how soon.
fn spinning(size: (u32, u32), scale: f32) -> (usize, Vec<String>) {
    let mut seen = 0;
    let mut bad = Vec::new();
    for (file, text) in VECTORS {
        let v: Value = serde_json::from_str(text).unwrap();
        let mut found = Vec::new();
        trees(&v, String::new(), &mut found);
        for (path, tree) in found {
            seen += 1;
            let name = format!("{file}{}", path.replace('/', "-"));
            let mut b = settled(&name, tree, size, scale);
            if asks_in(&b) >= SOONEST {
                continue;
            }
            // More passes: a page that settles late is not a loop.
            passes(&mut b, scale, 24);
            let again = asks_in(&b);
            if again < SOONEST {
                bad.push(format!("{file}{path}: next frame in {again:?}"));
            }
        }
    }
    (seen, bad)
}

/// Whether `v` holds a stream node.
fn has_stream(v: &Value) -> bool {
    v["props"]["stream"].is_string()
        || v["children"]
            .as_array()
            .is_some_and(|c| c.iter().any(has_stream))
}

/// #2093 as it happened: a page with a stream (a conversation's reply) whose channel sent
/// nothing. Its marks (the 1 s "Connecting…" one) pass in real time and must then ask for no
/// frame; they asked for one at once on every frame, for as long as the page was open.
#[test]
fn a_page_whose_stream_stays_quiet_asks_for_no_frame_once_its_marks_pass() {
    let mut benches = Vec::new();
    for (file, text) in VECTORS {
        let v: Value = serde_json::from_str(text).unwrap();
        let mut found = Vec::new();
        trees(&v, String::new(), &mut found);
        for (path, tree) in found.into_iter().filter(|(_, t)| has_stream(t)) {
            let name = format!("{file}{}", path.replace('/', "-"));
            benches.push((name.clone(), settled(&name, tree, (1280, 800), 1.0)));
        }
    }
    assert!(!benches.is_empty(), "no page with a stream in the vectors");
    // Past the "Connecting…" mark and the back-on-screen grace.
    std::thread::sleep(streams::BACK_GRACE + Duration::from_millis(200));
    let mut bad = Vec::new();
    for (name, b) in &mut benches {
        passes(b, 1.0, 4);
        let first = asks_in(b);
        passes(b, 1.0, 4);
        let again = asks_in(b);
        if first < SOONEST && again < SOONEST {
            bad.push(format!("{name}: next frame in {again:?}"));
        }
    }
    assert!(
        bad.is_empty(),
        "{} pages spin:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

#[test]
fn every_settled_workbench_page_asks_for_no_frame_at_once() {
    let (seen, bad) = spinning((1280, 800), 1.0);
    assert!(seen > 100, "only {seen} page trees found in the vectors");
    assert!(
        bad.is_empty(),
        "{} of {seen} pages spin:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// The same in a short, narrow window (lists that scroll, a column laid over the page), and at
/// the scales a Windows display runs at, where a point is no whole number of pixels.
#[test]
fn every_settled_workbench_page_asks_for_no_frame_at_once_at_any_scale() {
    for (size, scale) in [
        ((520, 360), 1.0),
        ((1280, 800), 1.25),
        ((1100, 700), 1.5),
        ((900, 600), 1.75),
    ] {
        let (seen, bad) = spinning(size, scale);
        assert!(
            bad.is_empty(),
            "{size:?} at {scale}: {} of {seen} pages spin:\n{}",
            bad.len(),
            bad.join("\n")
        );
    }
}
