// SPDX-License-Identifier: MIT
//! The Workbench conversations (#1694) as Thicket sends them
//! (`hideout-panels/tests/vectors/workbench.json`, see its `SOURCE.md`), through the real frame
//! code with a mock feed, window-free: every list and page is taken, and the review pictures are
//! drawn at 100% and 150% in both themes (`HIDEOUT_REVIEW_DIR`, files `f3-*.png`).

use super::*;
use hideout_contract::frame::{encode, Frame};
use hideout_contract::messages::{ChildOpened, UiChildren};
use hideout_panels::feed::{ChannelFeed, Waker};
use hideout_panels::streams::{StreamCommand, Streams};
use hideout_panels::ChildError;
use serde_json::{json, Value};
use std::time::Instant;

const M: &str = "thicket";
const PAGE: &str = "workbench";
const SIZE: (u32, u32) = (1280, 800);

fn vector() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench.json"
    ))
    .unwrap()
}

fn words<'a>(v: &'a Value, what: &str) -> &'a str {
    v[what].as_str().unwrap()
}

/// The channel feed, with the one captured reply on its stream.
struct Replying {
    feed: ChannelFeed,
    panel: String,
    text: String,
}

impl PanelFeed for Replying {
    fn drain(&mut self) -> Vec<Inbound> {
        self.feed.drain()
    }

    fn send(&mut self, out: Outbound) {
        self.feed.send(out);
    }

    fn set_waker(&mut self, waker: Waker) {
        self.feed.set_waker(waker);
    }

    fn streams(&mut self, streams: &mut Streams, now: Instant) {
        for command in streams.take_commands() {
            let StreamCommand::Open {
                key,
                module,
                channel,
                ..
            } = command
            else {
                continue;
            };
            if key.panel.panel != self.panel {
                continue;
            }
            let pipe = json!({"pipe": "none", "nonce": "none"});
            if let Some((key, gen, ..)) = streams.granted(&module, &channel, Ok(pipe)) {
                let frame = encode(&Frame::Text {
                    seq: 0,
                    append: self.text.clone(),
                });
                // Past the length prefix: what a pipe read hands over.
                streams.frame(&key, gen, &frame[4..], now);
            }
        }
        streams.tick(now);
        streams.present(now);
    }
}

struct Bench {
    ctx: egui::Context,
    hub: Hub,
    router: RouterEnd,
    out: egui::FullOutput,
    dir: PathBuf,
    v: Value,
    /// The window, in points.
    size: (u32, u32),
    /// A wheel turn over the list before the picture, in points.
    wheel: f32,
}

impl Bench {
    fn at(dir: PathBuf) -> Self {
        Self::with(dir, vector())
    }

    /// A hub whose feed serves the reply `v` holds.
    fn with(dir: PathBuf, v: Value) -> Self {
        let (router, feed) = channel();
        let feed = Replying {
            feed,
            panel: words(&v["reply"], "panel").to_string(),
            text: words(&v["reply"], "text").to_string(),
        };
        let ctx = ctx();
        ctx.enable_accesskit();
        let hub = hub_in(&dir, Some(Box::new(feed)));
        let mut b = Self {
            ctx,
            hub,
            router,
            out: Default::default(),
            dir,
            v,
            size: SIZE,
            wheel: 0.0,
        };
        b.frames();
        b
    }

    fn new(name: &str) -> Self {
        Self::at(temp_dir(name))
    }

    fn frames(&mut self) {
        for _ in 0..4 {
            let input = input(self.size.0 as f32, self.size.1 as f32, Vec::new());
            self.out = self.ctx.run(input, |c| self.hub.frame(c));
        }
    }

    /// Thicket's Workbench page, with `tree` as its own.
    fn register(&mut self, own: &str) {
        let params = serde_json::from_value(json!({"instance": "i1", "panels": [
            {"id": PAGE, "slot": "page", "title": "Workbench", "icon": "chat",
             "tree": self.v[own]}]}))
        .unwrap();
        self.router.push(Inbound::Register {
            call: 1,
            module: M.into(),
            name: "Thicket".into(),
            declared: None,
            actions: None,
            params,
        });
        self.frames();
    }

    fn list(&mut self, list: Value) {
        let list: UiChildren = serde_json::from_value(list).unwrap();
        self.router.push(Inbound::Children {
            module: M.into(),
            list,
        });
        self.frames();
    }

    /// A Thicket that registered and sent the list `which`, its own page on screen.
    fn listed(name: &str, own: &str, which: &str) -> Self {
        let mut b = Self::new(name);
        b.register(own);
        b.list(b.v["lists"][which].clone());
        b.hub.open(TabId::panel(M, PAGE));
        b.frames();
        b
    }

    /// The child tab of the captured page `name`.
    fn tab(&self, name: &str) -> TabId {
        let child = words(&self.v["pages"][name], "child");
        TabId::panel(M, format!("{PAGE}.{child}"))
    }

    /// Opens the tab of the captured page `name` and answers the hub's call for it with that
    /// page, or with `refusal`.
    fn open_with(&mut self, name: &str, refusal: Option<ChildError>) {
        let tab = self.tab(name);
        self.hub.open(tab);
        self.frames();
        let page = self.v["pages"][name].clone();
        let panel = format!("{PAGE}.{}", words(&page, "child"));
        let seq = self
            .router
            .take()
            .into_iter()
            .find_map(|o| match o {
                Outbound::ChildOpen(c) if c.params.panel == panel => Some(c.seq),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{name}: the page is not asked for"));
        let result = match refusal {
            Some(e) => Err(e),
            None => Ok(ChildOpened {
                child: None,
                title: words(&page, "title").to_string(),
                tree: page["tree"].clone(),
            }),
        };
        self.router.push(Inbound::ChildOpened {
            module: M.into(),
            seq,
            result,
        });
        self.frames();
    }

    fn open(&mut self, name: &str) {
        self.open_with(name, None);
    }

    fn said(&self) -> Vec<String> {
        node_labels(&self.out)
    }

    fn says(&self, part: &str) -> bool {
        self.said().iter().any(|l| l.contains(part))
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Every text a tree must put in front of the reader: labels, texts, values, buttons.
fn must_say(node: &Value, out: &mut Vec<String>) {
    let props = &node["props"];
    let name = match node["type"].as_str().unwrap_or_default() {
        "label" | "text" => props["text"].as_str(),
        "button" => props["label"].as_str(),
        "value" => props["value"].as_str(),
        _ => None,
    };
    out.extend(name.map(str::to_string));
    for child in node["children"].as_array().into_iter().flatten() {
        must_say(child, out);
    }
}

#[test]
fn thickets_pages_are_shown_as_sent() {
    let pages: Vec<String> = vector()["pages"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert_eq!(pages.len(), 9, "{pages:?}");
    for name in pages {
        let mut b = Bench::listed(&format!("wb-page-{name}"), "own_page", "full");
        b.open(&name);
        let mut texts = Vec::new();
        must_say(&b.v["pages"][&name]["tree"], &mut texts);
        assert!(!texts.is_empty(), "{name}");
        for text in texts {
            assert!(b.says(&text), "{name}: {text:?} not in {:?}", b.said());
        }
    }
}

#[test]
fn thickets_lists_are_taken() {
    for (which, own) in [
        ("full", "own_page"),
        ("empty", "own_page"),
        ("no_engine", "first_run"),
    ] {
        let b = Bench::listed(&format!("wb-list-{which}"), own, which);
        let list = &b.v["lists"][which];
        for group in list["groups"].as_array().unwrap() {
            assert!(b.says(words(group, "title")), "{which}: {:?}", b.said());
            if let Some(note) = group["note"].as_str() {
                assert!(b.says(note), "{which}: {note:?}");
            }
            for row in group["rows"].as_array().unwrap() {
                let name = match row["said"].as_str() {
                    Some(said) => format!("{}, {said}", words(row, "title")),
                    None => words(row, "title").to_string(),
                };
                // Rows past the bottom of the column are not drawn.
                if group["id"] == "recent" {
                    assert!(b.said().contains(&name), "{name:?}: {:?}", b.said());
                }
            }
        }
        assert_eq!(
            b.says("+ New conversation"),
            list["new"].is_string(),
            "{which}"
        );
    }
}

#[test]
fn the_reply_being_written_reaches_its_page() {
    let mut b = Bench::listed("wb-reply", "own_page", "full");
    b.open("writing");
    b.frames();
    assert!(b.says("Flash the left half first"), "{:?}", b.said());
}

/// The full list with 300 rows: the captured rows, repeated under new ids.
fn long_list(v: &Value) -> Value {
    let mut list = v["lists"]["full"].clone();
    let all = list["groups"][1]["rows"].as_array().unwrap().clone();
    let recent = list["groups"][0]["rows"].as_array().unwrap().len();
    let mut rows = all.clone();
    for i in rows.len()..300 - recent {
        let mut row = all[all.len() - 1 - i % 6].clone();
        row["id"] = json!(format!("more-{i}"));
        row["title"] = json!(format!("{} ({i})", words(&row, "title")));
        rows.push(row);
    }
    list["groups"][1]["rows"] = Value::Array(rows);
    list
}

/// The scenes of the review pictures, each a hub ready to draw.
fn scenes() -> Vec<(&'static str, Bench)> {
    let mut out = Vec::new();
    let mut scene = |name: &'static str, b: Bench| out.push((name, b));
    let at =
        |name: &str, own: &str, list: &str| Bench::listed(&format!("wb-png-{name}"), own, list);

    scene("list-marks", at("marks", "own_page", "full"));

    let mut b = at("long", "own_page", "full");
    b.list(long_list(&b.v));
    scene("list-300", b);
    let mut b = at("long-end", "own_page", "full");
    b.list(long_list(&b.v));
    b.wheel = -100_000.0;
    scene("list-300-end", b);

    scene("list-empty", at("empty", "own_page", "empty"));

    // Hideout started again with a conversation open; Thicket registered and has sent nothing.
    let mut first = at("starting", "own_page", "full");
    first.open("finished");
    let dir = first.dir.clone();
    first.dir = PathBuf::new();
    drop(first);
    let mut b = Bench::at(dir);
    b.register("own_page");
    scene("list-starting", b);

    // The same, and Thicket has not come at all.
    let mut first = at("absent", "own_page", "full");
    first.open("finished");
    let dir = first.dir.clone();
    first.dir = PathBuf::new();
    drop(first);
    scene("restored-no-thicket", Bench::at(dir));

    // Thicket stopped while a conversation was open.
    let mut b = at("stopped", "own_page", "full");
    b.open("finished");
    b.router.push(Inbound::ModuleGone {
        module: M.into(),
        state: "exited".into(),
    });
    b.frames();
    scene("thicket-stopped", b);

    for (name, page) in [
        ("page-writing", "writing"),
        ("page-finished", "finished"),
        ("page-broke", "broke"),
        ("page-declined", "declined"),
        ("page-elsewhere", "elsewhere"),
        ("page-waiting", "waiting"),
        ("page-gone", "gone"),
    ] {
        let mut b = at(page, "own_page", "full");
        b.open(page);
        scene(name, b);
    }

    let mut b = at("refused", "own_page", "full");
    let error = b.v["gone_refusal"]["data"].clone();
    b.open_with(
        "gone",
        Some(ChildError {
            id: Some(words(&error, "id").to_string()),
            reason: words(&error, "reason").to_string(),
        }),
    );
    scene("page-gone-on-open", b);

    let mut b = at("new", "own_page", "empty");
    b.open("new");
    scene("page-new", b);

    scene(
        "no-engine-first-run",
        at("first-run", "first_run", "no_engine"),
    );

    let mut b = at("no-engine", "first_run", "no_engine");
    b.open("no_engine");
    scene("no-engine-page", b);

    let mut b = at("hidden", "own_page", "full");
    b.open("finished");
    b.hub.press_rail(TabId::panel(M, PAGE));
    b.frames();
    assert!(!b.says("+ New conversation"), "{:?}", b.said());
    scene("column-hidden", b);

    // Too narrow for the column beside the page: it lies over the page when asked for.
    let mut b = at("narrow", "own_page", "full");
    b.size = (760, 600);
    b.open("finished");
    scene("narrow-page", b);
    let mut b = at("overlay", "own_page", "full");
    b.size = (760, 600);
    b.open("finished");
    b.hub.show_column(&hideout_panels::PanelKey::new(M, PAGE));
    b.frames();
    scene("narrow-overlay", b);

    out
}

/// The pictures of `b` at 100% and 150% in both themes, files `{name}-{percent}-{theme}.png`.
/// False when there is no system font to draw with.
fn draw_for_review(name: &str, b: &mut Bench) -> bool {
    for (ppp, percent) in [(1.0, 100), (1.5, 150)] {
        for (theme, tag) in [(ThemeChoice::Dark, "dark"), (ThemeChoice::Light, "light")] {
            let mut settled = vec![Vec::new(); 4];
            if b.wheel != 0.0 {
                settled.push(vec![
                    Event::PointerMoved(egui::pos2(170.0, 500.0)),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, b.wheel),
                        modifiers: Default::default(),
                    },
                ]);
            }
            // The scroll comes to rest.
            settled.resize(60, Vec::new());
            let size = b.size;
            let draw = |c: &egui::Context| b.hub.frame(c);
            let (w, h) = (scaled(size.0, ppp), scaled(size.1, ppp));
            let Some(rgba) = rasterise_scaled(theme, ppp, (w, h), settled, draw) else {
                eprintln!("no system font; render test skipped");
                return false;
            };
            save_png(&format!("{name}-{percent}-{tag}.png"), w, h, rgba);
        }
    }
    true
}

#[test]
fn renders_the_workbench_for_review() {
    for (name, mut b) in scenes() {
        if !draw_for_review(&format!("f3-{name}"), &mut b) {
            return;
        }
    }
}

#[path = "workbench_acp_tests.rs"]
mod acp;
#[path = "workbench_choice_tests.rs"]
mod choice;
#[path = "workbench_delete_tests.rs"]
mod delete;
#[path = "workbench_earlier_tests.rs"]
mod earlier;
#[path = "workbench_engines_tests.rs"]
mod engines;
#[path = "workbench_field_tests.rs"]
mod field;
#[path = "workbench_folders_tests.rs"]
mod folders;
#[path = "workbench_generate_tests.rs"]
mod generate;
#[path = "workbench_generate_page_tests.rs"]
mod generate_page;
#[path = "idle_repaint_tests.rs"]
mod idle_repaint;
#[path = "image_backing_tests.rs"]
mod image_backing;
#[path = "workbench_key_tests.rs"]
mod key;
#[path = "workbench_keyerrors_tests.rs"]
mod keyerrors;
#[path = "workbench_keyroute_tests.rs"]
mod keyroute;
#[path = "workbench_live_tests.rs"]
mod live;
#[path = "workbench_local_tests.rs"]
mod local;
#[path = "workbench_long_tests.rs"]
mod long;
#[path = "workbench_maker_tests.rs"]
mod maker;
#[path = "workbench_memory_tests.rs"]
mod memory;
#[path = "workbench_models_tests.rs"]
mod models;
#[path = "workbench_plugins_tests.rs"]
mod plugins;
#[path = "workbench_projects_tests.rs"]
mod projects;
#[path = "workbench_reply_pictures_tests.rs"]
mod reply_pictures;
#[path = "workbench_ring_tests.rs"]
mod ring;
#[path = "workbench_roles_tests.rs"]
mod roles;
#[path = "workbench_service_tests.rs"]
mod service;
#[path = "workbench_sleep_tests.rs"]
mod sleep;
#[path = "workbench_terminal_tests.rs"]
mod terminal;
#[path = "workbench_undo_tests.rs"]
mod undo;
#[path = "workbench_warm_tests.rs"]
mod warm;
