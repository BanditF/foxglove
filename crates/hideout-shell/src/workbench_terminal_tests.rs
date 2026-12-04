// SPDX-License-Identifier: MIT
//! The Workbench's Terminal pane and command cards (#1698, hub 1.12) as Thicket sends them
//! (`hideout-panels/tests/vectors/workbench-terminal.json`, see its `SOURCE-terminal.md`),
//! through the real frame code with a mock feed, window-free: every page is taken, the buttons
//! that matter are inside the window, and the review pictures are drawn at 100% and 150% in both
//! themes (all of them with `HIDEOUT_REVIEW_DIR` set, files `f9-*.png`). No command is run.

use super::*;
use egui::accesskit::{Action, ActionRequest, Role};
use hideout_panels::PanelKey;

pub(super) const WIDE: (u32, u32) = (1280, 800);
/// A window whose page is under 720 points: one pane at a time.
pub(super) const NARROW: (u32, u32) = (760, 600);
/// Room for a whole pane, so that nothing is left out for being scrolled away.
pub(super) const TALL: (u32, u32) = (1280, 4000);
/// The Terminal pane with its earlier runs.
pub(super) const LONG: (u32, u32) = (1280, 1500);

fn vectors() -> Value {
    let terminal: Value = serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-terminal.json"
    ))
    .unwrap();
    let mut v = vector();
    for part in ["pages", "lists"] {
        v[part] = terminal[part].clone();
    }
    v
}

/// The channel feed. A command's output channel is granted; a page captured while a command was
/// writing gets what came after the capture on it. Any other channel is granted and stays empty.
struct Output {
    feed: ChannelFeed,
    panel: String,
    stream: Option<(String, String)>,
}

impl PanelFeed for Output {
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
                let append = match &self.stream {
                    Some((node, text)) if *node == key.node => text.clone(),
                    _ => String::new(),
                };
                let frame = encode(&Frame::Text { seq: 0, append });
                streams.frame(&key, gen, &frame[4..], now);
            }
        }
        streams.tick(now);
        streams.present(now);
    }
}

/// A hub of `size` with the captured page `name` open and on screen.
fn shown(tag: &str, name: &str, size: (u32, u32)) -> Bench {
    shown_in(vectors(), tag, name, size)
}

/// [`shown`] for a page of the vectors `v`.
pub(super) fn shown_in(v: Value, tag: &str, name: &str, size: (u32, u32)) -> Bench {
    let page = &v["pages"][name];
    let stream = page
        .get("stream")
        .map(|s| (words(s, "node").to_string(), words(s, "text").to_string()));
    let (router, feed) = channel();
    let feed = Output {
        feed,
        panel: format!("{PAGE}.{}", words(page, "child")),
        stream,
    };
    let dir = temp_dir(&format!("wbt-{tag}"));
    let ctx = ctx();
    ctx.enable_accesskit();
    let hub = hub_in(&dir, Some(Box::new(feed)));
    let mut b = Bench {
        ctx,
        hub,
        router,
        out: Default::default(),
        dir,
        v,
        size,
        wheel: 0.0,
    };
    b.frames();
    b.register("own_page");
    b.list(b.v["lists"][name].clone());
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b.open(name);
    b.frames();
    b
}

pub(super) type Control = (egui::accesskit::NodeId, egui::accesskit::Node);

impl Bench {
    fn page_key(&self, name: &str) -> PanelKey {
        let child = words(&self.v["pages"][name], "child");
        PanelKey::new(M, format!("{PAGE}.{child}"))
    }

    pub(super) fn controls(&self, label: &str) -> Vec<Control> {
        let Some(update) = self.out.platform_output.accesskit_update.as_ref() else {
            return Vec::new();
        };
        update
            .nodes
            .iter()
            .filter(|(_, n)| n.label() == Some(label) && n.role() != Role::Label)
            .cloned()
            .collect()
    }

    /// Presses the first control named `label`, as a screen reader would.
    pub(super) fn click(&mut self, label: &str) {
        let (target, _) = self
            .controls(label)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("no control {label:?}: {:?}", self.said()));
        let request = ActionRequest {
            action: Action::Click,
            target,
            data: None,
        };
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let events = vec![Event::AccessKitActionRequest(request)];
        self.out = self.ctx.run(input(w, h, events), |c| self.hub.frame(c));
        self.frames();
        self.frames();
    }

    /// The Terminal tab, whatever it is called now; in a narrow window the side panes first.
    pub(super) fn terminal(&mut self) {
        if self.controls("Terminal").is_empty() && self.controls("Terminal ●").is_empty() {
            self.click("Side panes");
        }
        let name = if self.controls("Terminal").is_empty() {
            "Terminal ●"
        } else {
            "Terminal"
        };
        self.click(name);
    }

    /// `(left, top, right, bottom)` of the first control named `label`.
    pub(super) fn bounds(&self, label: &str) -> Option<(f64, f64, f64, f64)> {
        let b = self.controls(label).into_iter().next()?.1.bounds()?;
        Some((b.x0, b.y0, b.x1, b.y1))
    }

    /// `(left, top, right, bottom)` of the first node that reads `words`.
    pub(super) fn words_at(&self, words: &str) -> Option<(f64, f64, f64, f64)> {
        let update = self.out.platform_output.accesskit_update.as_ref()?;
        let b = update
            .nodes
            .iter()
            .filter(|(_, n)| n.label() == Some(words) || n.value() == Some(words))
            .find_map(|(_, n)| n.bounds())?;
        Some((b.x0, b.y0, b.x1, b.y1))
    }

    /// Turns the wheel to the end with the pointer at `at`, and lets the scroll come to rest.
    pub(super) fn scroll_down(&mut self, at: (f32, f32)) {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let events = vec![
            Event::PointerMoved(egui::pos2(at.0, at.1)),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -100_000.0),
                modifiers: Default::default(),
            },
        ];
        self.out = self.ctx.run(input(w, h, events), |c| self.hub.frame(c));
        for _ in 0..15 {
            self.frames();
        }
    }

    pub(super) fn inside(&self, label: &str) -> bool {
        self.bounds(label).is_some_and(|(x0, y0, x1, y1)| {
            x0 >= 0.0 && y0 >= 0.0 && x1 <= f64::from(self.size.0) && y1 <= f64::from(self.size.1)
        })
    }

    /// Whether the words `text` are painted, wholly inside the clip they are painted in.
    pub(super) fn painted(&self, text: &str) -> bool {
        self.clips(text)
            .into_iter()
            .any(|(clip, words)| clip.expand(1.0).contains_rect(words))
    }

    /// Whether the control `label` is wholly inside the clip of the area its words are painted
    /// in: on screen where the area scrolls, not just within the window.
    pub(super) fn in_area(&self, label: &str) -> bool {
        self.bounds(label).is_some_and(|(x0, y0, x1, y1)| {
            let control = egui::Rect::from_min_max(
                egui::pos2(x0 as f32, y0 as f32),
                egui::pos2(x1 as f32, y1 as f32),
            );
            self.clips(label)
                .into_iter()
                .any(|(clip, _)| clip.expand(1.0).contains_rect(control))
        })
    }

    /// The clip and the place of each painting of exactly `text` in the last frame.
    pub(super) fn clips(&self, text: &str) -> Vec<(egui::Rect, egui::Rect)> {
        fn walk(
            shape: &egui::Shape,
            clip: egui::Rect,
            text: &str,
            out: &mut Vec<(egui::Rect, egui::Rect)>,
        ) {
            match shape {
                egui::Shape::Vec(all) => all.iter().for_each(|s| walk(s, clip, text, out)),
                egui::Shape::Text(t) if t.galley.text() == text => {
                    out.push((clip, t.galley.rect.translate(t.pos.to_vec2())));
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for c in &self.out.shapes {
            walk(&c.shape, c.clip_rect, text, &mut out);
        }
        out
    }
}

fn page_names() -> Vec<String> {
    vectors()["pages"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

#[test]
fn thickets_terminal_pages_are_taken_as_sent() {
    let pages = page_names();
    assert_eq!(pages.len(), PAGES, "{pages:?}");
    for name in pages {
        let mut b = shown(&name, &name, TALL);
        let tree = b.v["pages"][&name]["tree"].clone();
        // The hub refusing a tree leaves its own words and a stand-in tree.
        let held = &b.hub.panels.panel(&b.page_key(&name)).unwrap().tree;
        assert_eq!(
            serde_json::to_value(held).unwrap(),
            serde_json::to_value(
                serde_json::from_value::<hideout_contract::panel::Node>(tree).unwrap()
            )
            .unwrap(),
            "{name}: refused"
        );
        b.terminal();
        assert!(!b.says("Needs a newer Hideout"), "{name}");
        assert!(b.says("Command"), "{name}: {:?}", b.said());
        if let Some(s) = b.v["pages"][&name].get("stream") {
            let last = words(s, "text").lines().last().unwrap().trim().to_string();
            assert!(b.says(&last), "{name}: {last:?} not in {:?}", b.said());
        }
    }
}

const PAGES: usize = 35;

#[test]
fn stop_run_and_the_cards_buttons_are_inside_the_window() {
    for (size, tag) in [(WIDE, "wide"), (NARROW, "narrow")] {
        for name in ["running", "running_long", "busy", "claude_running"] {
            let mut b = shown(&format!("stop-{name}-{tag}"), name, size);
            b.terminal();
            let stop = "Stop command";
            assert!(b.inside(stop), "{name} {tag}: {:?}", b.bounds(stop));
            assert!(b.inside("Run"), "{name} {tag}: {:?}", b.bounds("Run"));
        }
        for name in [
            "card_short",
            "card_long",
            "card_4k",
            "card_too_long",
            "card_unbroken",
        ] {
            let mut b = shown(&format!("card-{name}-{tag}"), name, size);
            // A card the window can't hold opens at its start, its buttons further down.
            let title = "Claude wants to run a command";
            let at = b.words_at(title).unwrap_or_else(|| panic!("{name} {tag}"));
            assert!(b.painted(title), "{name} {tag}: the start, {at:?}");
            let whole = b.in_area("Deny");
            println!("{name} {tag}: whole {whole}");
            match name {
                "card_short" => assert!(whole, "{tag}"),
                "card_4k" | "card_too_long" => assert!(!whole, "{name} {tag}"),
                _ => {}
            }
            if !whole {
                assert!(!b.in_area("Allow"), "{name} {tag}");
                b.scroll_down((at.0 as f32 + 5.0, at.3 as f32 + 40.0));
            }
            assert!(b.in_area("Deny"), "{name} {tag}: {:?}", b.bounds("Deny"));
            assert_eq!(
                b.in_area("Allow"),
                name != "card_too_long",
                "{name} {tag}: {:?}",
                b.bounds("Allow")
            );
            if name == "card_too_long" {
                assert!(b.controls("Allow").is_empty());
                assert!(b.controls("Always allow this command").is_empty());
            }
        }
    }
}

#[test]
fn a_command_that_did_not_start_can_be_run_again_from_the_window() {
    for (size, tag) in [(WIDE, "wide"), (NARROW, "narrow")] {
        for name in ["no_powershell", "wont_start"] {
            let mut b = shown(&format!("again-{name}-{tag}"), name, size);
            b.terminal();
            let again = "Run again";
            assert!(b.inside(again), "{name} {tag}: {:?}", b.bounds(again));
        }
    }
}

/// The Run button and the command field beside it share a line; the field's width.
fn field_beside_run(b: &Bench) -> Option<f64> {
    let (rx, top, _, bottom) = b.bounds("Run")?;
    let update = b.out.platform_output.accesskit_update.as_ref()?;
    update
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::TextInput)
        .filter_map(|(_, n)| n.bounds())
        .find(|f| {
            let middle = (f.y0 + f.y1) / 2.0;
            middle > top && middle < bottom && f.x1 <= rx
        })
        .map(|f| f.x1 - f.x0)
}

/// A window whose side pane holds 360 points beside the conversation, and a narrow one whose
/// only pane does.
pub(super) const SPLIT_360: (u32, u32) = (1252, 800);
pub(super) const ONE_360: (u32, u32) = (464, 800);

#[test]
fn the_command_field_and_run_share_a_line_down_to_360_points() {
    for (size, tag) in [
        (WIDE, "wide"),
        (SPLIT_360, "split-360"),
        (NARROW, "narrow"),
        (ONE_360, "one-360"),
    ] {
        let mut b = shown(&format!("field-{tag}"), "running", size);
        b.terminal();
        let width = field_beside_run(&b);
        println!("{tag}: field {width:?}, Run {:?}", b.bounds("Run"));
        assert!(width.is_some_and(|w| w >= 120.0), "{tag}: {width:?}");
        assert!(b.inside("Run"), "{tag}");
        assert!(b.inside("Stop command"), "{tag}");
    }
}

#[test]
fn show_in_terminal_brings_the_terminal_tab() {
    for (size, tag) in [(WIDE, "wide"), (NARROW, "narrow")] {
        let mut b = shown(&format!("reveal-{tag}"), "tool_lines", size);
        assert!(!b.says("Earlier runs"), "{tag}: {:?}", b.said());
        b.click("Show in Terminal");
        assert!(b.says("Earlier runs"), "{tag}: {:?}", b.said());
        // The first line's run is the oldest, so its row is the last: the pane scrolls to it.
        for _ in 0..30 {
            b.frames();
        }
        let lowest = b
            .controls("Show")
            .into_iter()
            .filter_map(|(_, n)| n.bounds())
            .map(|r| (r.y0, r.y1))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap_or_else(|| panic!("{tag}: no Show"));
        println!("{tag}: the row's Show at {lowest:?}");
        assert!(
            lowest.0 >= 0.0 && lowest.1 <= f64::from(size.1),
            "{tag}: {lowest:?}"
        );
    }
}

/// The press that brings the Terminal tab (see [`Bench::terminal`]).
const T: &str = "terminal";

/// Name, page, window and the presses before the picture.
type Scene = (
    &'static str,
    &'static str,
    (u32, u32),
    &'static [&'static str],
);

/// The scenes of the review pictures.
const SCENES: &[Scene] = &[
    ("empty", "empty", WIDE, &[T]),
    ("running-no-output", "running_quiet", WIDE, &[T]),
    ("running", "running", WIDE, &[T]),
    ("running-long-log", "running_long", WIDE, &[T]),
    ("finished-ok", "finished_ok", WIDE, &[T]),
    ("finished-exit-1", "finished_fail", WIDE, &[T]),
    ("stopped", "stopped", WIDE, &[T]),
    ("limit-yours", "limit_yours", WIDE, &[T]),
    ("claude-running", "claude_running", WIDE, &[T]),
    ("limit-claude", "limit_claude", WIDE, &[T]),
    ("thicket-ended", "thicket_ended", WIDE, &[T]),
    ("earlier", "earlier", WIDE, &[T]),
    ("earlier-whole", "earlier", LONG, &[T]),
    (
        "earlier-while-running",
        "earlier_picked_while_running",
        LONG,
        &[T],
    ),
    ("busy", "busy", WIDE, &[T]),
    ("four-running", "full", WIDE, &[T]),
    ("no-powershell", "no_powershell", WIDE, &[T]),
    ("wont-start", "wont_start", WIDE, &[T]),
    ("folder-gone", "folder_gone", WIDE, &[T]),
    ("card-short", "card_short", WIDE, &[T]),
    ("card-long", "card_long", WIDE, &[T]),
    ("card-long-whole", "card_long", LONG, &[T]),
    ("card-4k", "card_4k", WIDE, &[T]),
    ("card-4k-whole", "card_4k", LONG, &[T]),
    ("card-too-long", "card_too_long", WIDE, &[T]),
    ("card-too-long-whole", "card_too_long", LONG, &[T]),
    ("card-unbroken", "card_unbroken", WIDE, &[T]),
    ("card-denied", "card_denied", WIDE, &[T]),
    ("card-too-long-denied", "too_long_denied", WIDE, &[T]),
    ("card-allowed-running", "card_allowed", WIDE, &[T]),
    ("tool-lines", "tool_lines", WIDE, &[T]),
    ("tool-lines-whole", "tool_lines", LONG, &[T]),
    ("tool-lines-refused", "tool_lines_refused", WIDE, &[T]),
    (
        "tool-line-pressed",
        "tool_lines",
        WIDE,
        &["Show in Terminal"],
    ),
    ("changes-ran-commands", "changes_ran", WIDE, &[]),
    ("show-claude", "show_claude", WIDE, &[T]),
    ("show-claude-two", "show_claude_two", WIDE, &[T]),
    ("hub111-empty", "hub111_empty", WIDE, &[T]),
    ("hub111-finished", "hub111", WIDE, &[T]),
    ("hub111-tool-line-pressed", "hub111_shown", WIDE, &[T]),
    ("hub111-running", "hub111_running", WIDE, &[T]),
    ("narrow-empty", "empty", NARROW, &[T]),
    ("narrow-running", "running", NARROW, &[T]),
    ("narrow-exit-1", "finished_fail", NARROW, &[T]),
    ("narrow-earlier", "earlier", (760, 1500), &[T]),
    ("narrow-card-short", "card_short", NARROW, &[]),
    ("narrow-card-long", "card_long", NARROW, &[]),
    ("narrow-card-4k", "card_4k", NARROW, &[]),
    ("narrow-card-too-long", "card_too_long", NARROW, &[]),
    ("narrow-tool-lines", "tool_lines", NARROW, &[]),
    (
        "narrow-tool-line-pressed",
        "tool_lines",
        NARROW,
        &["Show in Terminal"],
    ),
    ("narrow-show-claude", "show_claude_two", NARROW, &[]),
    ("pane360-split-running", "running", SPLIT_360, &[T]),
    ("pane360-empty", "empty", ONE_360, &[T]),
    ("pane360-running", "running", ONE_360, &[T]),
    ("pane360-earlier", "earlier", (464, 1700), &[T]),
    ("pane360-card-too-long", "card_too_long", ONE_360, &[]),
];

/// The scenes drawn when nobody asked for the pictures: all of them take minutes in a debug
/// build.
const SMOKE: &[&str] = &["narrow-card-too-long", "pane360-running"];

/// Every scene is built and pressed through; all are drawn only with `HIDEOUT_REVIEW_DIR` set.
#[test]
fn renders_the_terminal_pane_for_review() {
    let all = std::env::var_os("HIDEOUT_REVIEW_DIR").is_some();
    for (name, page, size, presses) in SCENES {
        let mut b = shown(&format!("png-{name}"), page, *size);
        for label in *presses {
            if *label == T {
                b.terminal();
            } else {
                b.click(label);
            }
        }
        if (all || SMOKE.contains(name)) && !draw_for_review(&format!("f9-{name}"), &mut b) {
            return;
        }
    }
}
