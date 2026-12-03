// SPDX-License-Identifier: MIT
//! `follow_end` (§5.2, spec v1.33) drawn in egui's headless context: a page opens at its end and
//! follows its growth until the user scrolls up, and comes back at its end or where it was.

use std::time::{Duration, Instant};

use hideout_contract::panel::Register;
use hideout_panels::egui;
use hideout_panels::{page_ui, PanelHost, PanelKey};
use serde_json::{json, Value};

const M: &str = "example.module";

fn key() -> PanelKey {
    PanelKey::new(M, "main")
}

fn line(i: usize) -> Value {
    json!({"type": "label", "id": format!("l{i}"), "props": {"text": format!("Line {i}")}})
}

fn register(host: &mut PanelHost, instance: &str, lines: usize) {
    let children: Vec<Value> = (0..lines).map(line).collect();
    let params: Register = serde_json::from_value(json!({"instance": instance, "panels": [
        {"id": "main", "slot": "page", "title": "Main", "icon": "image", "tree":
            {"type": "column", "id": "root", "props": {"follow_end": true},
             "children": children}}]}))
    .unwrap();
    assert!(host.register(M, "Example", None, &params).is_empty());
}

struct Window {
    ctx: egui::Context,
    host: PanelHost,
    lines: usize,
    now: Instant,
}

impl Window {
    fn new(lines: usize) -> Option<Window> {
        let mut host = PanelHost::default();
        register(&mut host, "inst-1", lines);
        let mut w = Window {
            ctx: context()?,
            host,
            lines,
            now: Instant::now(),
        };
        w.settle();
        Some(w)
    }

    fn frame(&mut self, draw: bool, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 400.0),
            )),
            events,
            ..Default::default()
        };
        let host = &mut self.host;
        let _ = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                if draw {
                    page_ui(host, ui, &key(), false);
                } else {
                    ui.label("Another page");
                }
            });
        });
    }

    fn settle(&mut self) {
        for _ in 0..40 {
            self.frame(true, vec![]);
        }
    }

    /// The wheel over the page; positive `y` goes up.
    fn wheel(&mut self, y: f32) {
        let at = egui::pos2(300.0, 200.0);
        self.frame(
            true,
            vec![
                egui::Event::PointerMoved(at),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, y),
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        self.settle();
    }

    fn grow(&mut self, by: usize) {
        let ops: Vec<Value> = (self.lines..self.lines + by)
            .map(|i| json!({"op": "insert", "node": "root", "tree": line(i)}))
            .collect();
        self.lines += by;
        self.now += Duration::from_secs(1);
        let patch = serde_json::from_value(json!({"panel": "main", "ops": ops})).unwrap();
        self.host.patch(M, &patch, self.now).unwrap();
    }

    fn offset(&self) -> f32 {
        self.host.view(&key()).unwrap().scroll["root"][1]
    }

    fn at_end(&self) -> bool {
        self.host.view(&key()).unwrap().at_end
    }
}

fn context() -> Option<egui::Context> {
    let fonts = hideout_panels::render::test_fonts()?;
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts);
    Some(ctx)
}

#[test]
fn a_follow_page_opens_at_its_end_and_follows_until_scrolled_up() {
    let Some(mut w) = Window::new(80) else {
        eprintln!("no system font; render test skipped");
        return;
    };
    let first = w.offset();
    assert!(first > 0.0 && w.at_end(), "opens at the end");
    w.grow(10);
    w.settle();
    let grown = w.offset();
    assert!(grown > first && w.at_end(), "follows");

    w.wheel(200.0);
    let up = w.offset();
    assert!(up < grown && !w.at_end());
    w.grow(10);
    w.settle();
    assert_eq!(w.offset(), up, "stays where the user put it");

    w.wheel(-5000.0);
    assert!(w.at_end());
    let end = w.offset();
    w.grow(10);
    w.settle();
    assert!(w.offset() > end, "follows again");
}

#[test]
fn a_follow_page_comes_back_at_its_new_end_or_where_it_was() {
    let Some(mut w) = Window::new(80) else {
        eprintln!("no system font; render test skipped");
        return;
    };
    // Hidden at the end.
    let end = w.offset();
    w.frame(false, vec![]);
    w.grow(10);
    w.settle();
    assert!(w.offset() > end && w.at_end());

    // Hidden mid-way.
    w.wheel(300.0);
    let mid = w.offset();
    w.frame(false, vec![]);
    w.grow(10);
    w.settle();
    assert_eq!(w.offset(), mid);

    // The same through a restart, with nothing left in egui's own memory.
    w.host.module_gone(M, "restarting");
    register(&mut w.host, "inst-2", w.lines + 10);
    w.lines += 10;
    w.ctx = context().unwrap();
    w.settle();
    assert_eq!(w.offset(), mid);
    assert!(!w.at_end());
    w.grow(5);
    w.settle();
    assert_eq!(w.offset(), mid, "a restored place doesn't start following");

    w.wheel(-5000.0);
    let end = w.offset();
    w.host.module_gone(M, "restarting");
    register(&mut w.host, "inst-3", w.lines + 10);
    w.lines += 10;
    w.ctx = context().unwrap();
    w.settle();
    assert!(w.offset() > end && w.at_end());
}
