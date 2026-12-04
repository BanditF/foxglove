// SPDX-License-Identifier: MIT
//! Draws stream nodes (§5.4; UX: docs/hideout-streams-ux.md): the frame, and the hub's own
//! state marks around it. The box is laid out before the first frame and never moves when a
//! frame arrives or changes size; a frozen frame is dimmed only with words next to it.
//! Frames are never a live region: the node's accessible description carries its state.

use crate::model::PanelKey;
use crate::streams::{
    accessible_description, look_words, Look, Picture, StreamAct, StreamKey, Streams, TRIMMED_LINE,
};
use egui::{
    text::LayoutJob, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, TextureOptions,
    Ui, Vec2, WidgetInfo, WidgetType,
};
use hideout_contract::panel::Node;
use serde_json::{Map, Value};
use std::time::Instant;

/// Everything a stream node needs from the panel draw.
pub(crate) struct StreamDraw<'a> {
    pub key: &'a PanelKey,
    pub streams: &'a Streams,
    pub acts: &'a mut Vec<StreamAct>,
    /// The module's state is `running`.
    pub running: bool,
    pub now: Instant,
}

impl StreamDraw<'_> {
    fn look(&self, k: &StreamKey) -> Look {
        self.streams.look(k, self.running, self.now)
    }
}

fn num(p: &Map<String, Value>, k: &str) -> Option<f32> {
    p.get(k)
        .and_then(Value::as_f64)
        .filter(|v| *v > 0.0)
        .map(|v| v as f32)
}

/// The colour of a frozen frame's veil: the surface at about 60% over the frame (UX: the
/// stale view's greyed body, the frame at about 40%).
fn veil(ui: &Ui) -> Color32 {
    let bg = ui.visuals().panel_fill;
    Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), 153)
}

fn dims(look: Look) -> bool {
    matches!(look, Look::LastSeen(_) | Look::Stopped)
}

/// A small chip with `text` at `at` (top-left of the box).
fn chip(ui: &Ui, at: Pos2, text: &str) -> Rect {
    let r = Rect::from_min_size(at, chip_size(ui, text));
    paint_chip(ui, r, text);
    r
}

fn chip_size(ui: &Ui, text: &str) -> Vec2 {
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        FontId::proportional(12.0),
        ui.visuals().text_color(),
    );
    galley.size() + Vec2::new(12.0, 6.0)
}

fn paint_chip(ui: &Ui, r: Rect, text: &str) {
    let fg = ui.visuals().text_color();
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(12.0), fg);
    paint_backing(ui, r);
    ui.painter().galley(r.min + Vec2::new(6.0, 3.0), galley, fg);
}

/// The chip's fill, which keeps words readable on any frame: the text inputs' fill, since the
/// hub gives `extreme_bg_color` the meter track's darker colour on a page (#1689).
fn paint_backing(ui: &Ui, r: Rect) {
    ui.painter()
        .rect_filled(r, CornerRadius::same(6), ui.visuals().text_edit_bg_color());
}

/// A refused preview: the warning mark and the words on one chip backing, Open log below.
/// Nothing leaves `rect`: words too tall for it drop to 12 px and take its full width, and
/// what still does not fit is cut off above Open log: after the last whole line, which then
/// ends with "…" (a box too low for one line clips it). Hovering the backing shows the whole
/// line, cut or not.
fn refusal(ui: &mut Ui, rect: Rect, words: &str) -> egui::Response {
    const MARK: f32 = 16.0;
    const GAP: f32 = 6.0;
    const PAD: f32 = 8.0;
    // Between the backing and Open log, and from them to the box's edges.
    const EDGE: f32 = 4.0;
    const BUTTON: Vec2 = Vec2::new(88.0, 24.0);
    ui.set_clip_rect(rect.intersect(ui.clip_rect()));
    let warn = ui.visuals().warn_fg_color;
    let lay = |size: f32, side: f32, max_rows: usize| {
        let room = (rect.width() - 2.0 * (side + PAD) - MARK - GAP).max(1.0);
        let font = FontId::proportional(size);
        let mut job = LayoutJob::simple(words.to_string(), font, warn, room);
        job.wrap.max_rows = max_rows;
        job.wrap.overflow_character = Some('\u{2026}');
        ui.painter().layout_job(job)
    };
    let tall = |text: f32| text.max(MARK) + 2.0 * PAD;
    let fits = |text: f32| tall(text) + EDGE + BUTTON.y <= rect.height();
    let mut galley = lay(14.0, EDGE, usize::MAX);
    if !fits(galley.size().y) {
        galley = lay(12.0, 0.0, usize::MAX);
    }
    let whole = fits(galley.size().y);
    if !whole {
        // The rows that fit between the box's top edge and Open log; at least one.
        let room = rect.height() - 3.0 * EDGE - BUTTON.y;
        let shown = galley
            .rows
            .iter()
            .take_while(|row| tall(row.rect().bottom()) <= room)
            .count()
            .max(1);
        if shown < galley.rows.len() {
            galley = lay(12.0, 0.0, shown);
        }
    }
    let size = Vec2::new(
        2.0 * PAD + MARK + GAP + galley.size().x,
        tall(galley.size().y),
    );
    let total = size.y + EDGE + BUTTON.y;
    let c = rect.center();
    // Centred when it fits; otherwise from the top, with Open log kept at the bottom.
    let (top, button_top) = if whole {
        let top = c.y - total / 2.0;
        (top, top + size.y + EDGE)
    } else {
        (rect.top() + EDGE, rect.bottom() - EDGE - BUTTON.y)
    };
    let mut back = Rect::from_min_size(Pos2::new(c.x - size.x / 2.0, top), size);
    // Only a box too low for one line still reaches past this.
    back.max.y = back.max.y.min(button_top - EDGE);
    if back.is_positive() {
        paint_backing(ui, back);
        let p = ui.painter().with_clip_rect(back);
        let left = back.left() + PAD;
        let mid_y = back.center().y;
        // The warning mark is painted (a triangle with "!"), not a font glyph.
        let tri = vec![
            Pos2::new(left + MARK / 2.0, mid_y - MARK / 2.0),
            Pos2::new(left + MARK, mid_y + MARK / 2.0),
            Pos2::new(left, mid_y + MARK / 2.0),
        ];
        p.add(egui::Shape::convex_polygon(tri, warn, egui::Stroke::NONE));
        p.text(
            Pos2::new(left + MARK / 2.0, mid_y + 2.0),
            egui::Align2::CENTER_CENTER,
            "!",
            FontId::proportional(11.0),
            ui.visuals().text_edit_bg_color(),
        );
        // A single line sits in the middle of the mark's height.
        let y = back.top() + PAD + (MARK - galley.size().y).max(0.0) / 2.0;
        p.galley(Pos2::new(left + MARK + GAP, y), galley, warn);
        // Always, cut or not, so the box behaves the same at every size.
        ui.interact(back, ui.id().with("hideout.stream.refusal"), Sense::hover())
            .on_hover_text(words);
    }
    let w = BUTTON.x.min(rect.width() - 2.0 * EDGE).max(0.0);
    let b = Rect::from_min_size(Pos2::new(c.x - w / 2.0, button_top), Vec2::new(w, BUTTON.y));
    ui.put(b, egui::Button::new("Open log"))
}

/// A button with a visible word and its own accessible name ("Pause Room map").
fn named_button(ui: &mut Ui, r: Rect, word: &str, name: String) -> egui::Response {
    let b = ui.put(r, egui::Button::new(word));
    b.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &name));
    b
}

/// The hub's marks over a canvas or image box: dimming, the state chip, the Live dot (reduced
/// motion only), Pause/Play, Try again, Open log. `resp` is the box, which takes keyboard
/// focus: Space or Enter on it pauses or plays (WCAG 2.2.2).
///
/// The marks draw in a Ui of their own over the box, outside the panel's greyed scope, so
/// the words that explain a dimmed frame keep full contrast and their controls work.
fn overlay(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    k: &StreamKey,
    resp: &egui::Response,
    d: &mut StreamDraw,
) -> Look {
    let look = d.look(k);
    let mut o = Ui::new(
        ui.ctx().clone(),
        resp.id.with("hideout.stream.marks"),
        egui::UiBuilder::new()
            .layer_id(ui.layer_id())
            .max_rect(rect),
    );
    o.set_clip_rect(ui.clip_rect());
    let ui = &mut o;
    if dims(look) {
        ui.painter().rect_filled(rect, 0.0, veil(ui));
    }
    let pad = Vec2::splat(8.0);
    if let Some(words) = look_words(look) {
        if matches!(look, Look::NotAllowed | Look::TooMuch | Look::Refused) {
            if refusal(ui, rect, &words).clicked() {
                d.acts.push(StreamAct::OpenLog(k.clone()));
            }
        } else if look == Look::Connecting {
            // On a chip centred in the box, like the other states (4.5:1 on any frame).
            let r = Rect::from_center_size(rect.center(), chip_size(ui, &words));
            paint_chip(ui, r, &words);
        } else {
            chip(ui, rect.min + pad, &words);
        }
    }
    if look == Look::Live && d.streams.reduced_motion {
        // At 2 frames a second motion no longer says "live": a dot and the word, in the
        // `live` tone (§5.2), not colour alone.
        let r = chip(
            ui,
            Pos2::new(rect.right() - 56.0, rect.top() + 8.0),
            "  Live",
        );
        let (cr, cg, cb) =
            crate::render::tone_rgb("live", ui.visuals().dark_mode).unwrap_or((0xFF, 0x7A, 0x7A));
        ui.painter().circle_filled(
            r.left_center() + Vec2::new(8.0, 0.0),
            3.5,
            Color32::from_rgb(cr, cg, cb),
        );
    }
    let corner = |w: f32| {
        Rect::from_min_size(
            rect.right_bottom() - Vec2::new(w, 28.0) - pad,
            Vec2::new(w, 28.0),
        )
    };
    // Space or Enter on the focused box toggles Pause and Play.
    let keyed = resp.has_focus()
        && ui.input(|i| i.key_pressed(egui::Key::Space) || i.key_pressed(egui::Key::Enter));
    // Pause shows on hover, and while the box or the button itself has keyboard focus.
    let button_key = resp.id.with("hideout.stream.pause-button");
    let button_focused = ui
        .data(|m| m.get_temp::<egui::Id>(button_key))
        .is_some_and(|id| ui.memory(|m| m.has_focus(id)));
    match look {
        Look::Stopped => {
            if ui
                .put(corner(88.0), egui::Button::new("Try again"))
                .clicked()
            {
                d.acts.push(StreamAct::TryAgain(k.clone()));
            }
        }
        Look::Paused => {
            let b = named_button(ui, corner(56.0), "Play", format!("Play {label}"));
            ui.data_mut(|m| m.insert_temp(button_key, b.id));
            if b.clicked() || keyed {
                d.acts.push(StreamAct::Play(k.clone()));
            }
        }
        Look::Live
            if ui.rect_contains_pointer(rect) || resp.has_focus() || button_focused || keyed =>
        {
            let b = named_button(ui, corner(64.0), "Pause", format!("Pause {label}"));
            ui.data_mut(|m| m.insert_temp(button_key, b.id));
            if b.clicked() || keyed {
                d.acts.push(StreamAct::Pause(k.clone()));
            }
        }
        _ => {}
    }
    look
}

/// The canvas's scale: uniform to the node's width, the height capped at 60% of the visible
/// height, never below 50% (the page scrolls sideways instead).
pub(crate) fn canvas_scale(ui: &Ui, w: f32, h: f32) -> f32 {
    let avail = ui.available_width().max(1.0);
    let max_h = ui.ctx().content_rect().height() * 0.6;
    (avail / w).min(max_h / h).max(0.5)
}

/// The colour of shape `i` from the stream's last frame, if any.
pub(crate) fn shape_colour(streams: &Streams, k: &StreamKey, i: usize) -> Option<Color32> {
    match streams.get(k)?.picture.as_ref()? {
        Picture::Canvas(c) => c
            .get(i)
            .map(|[r, g, b, a]| Color32::from_rgba_unmultiplied(*r, *g, *b, *a)),
        Picture::Image { .. } => None,
    }
}

/// Marks over a streamed canvas the shapes are already drawn in, and its accessible name.
pub(crate) fn canvas_marks(
    ui: &mut Ui,
    rect: Rect,
    n: &Node,
    p: &Map<String, Value>,
    resp: &egui::Response,
    d: &mut StreamDraw,
) {
    let label = p.get("label").and_then(Value::as_str).unwrap_or("");
    let k = StreamKey::new(d.key.clone(), &n.id);
    let look = overlay(ui, rect, label, &k, resp, d);
    let desc = accessible_description(label, look);
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Other, true, &desc));
}

/// A streamed image: a box from `aspect` (or the first frame's, once), frames fitted inside
/// (contain), `pixel` scaling in whole steps without blur, `smooth` filtered.
pub(crate) fn image(ui: &mut Ui, n: &Node, p: &Map<String, Value>, d: &mut StreamDraw) {
    let k = StreamKey::new(d.key.clone(), &n.id);
    let s = d.streams.get(&k);
    let label = p.get("label").and_then(Value::as_str).unwrap_or("");
    let aspect = num(p, "aspect")
        .or_else(|| s.and_then(|s| s.first_aspect))
        .unwrap_or(16.0 / 9.0);
    let w = num(p, "width")
        .unwrap_or(f32::INFINITY)
        .min(ui.available_width());
    // Clickable so Tab reaches it (Pause, §5.4 UX); a click on an image does nothing else.
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, w / aspect), Sense::click());
    ui.painter()
        .rect_filled(rect, 0.0, ui.visuals().extreme_bg_color);
    let pixel = p.get("scaling").and_then(Value::as_str) == Some("pixel");
    if let Some((
        seq,
        Picture::Image {
            width,
            height,
            rgba,
        },
    )) = s.and_then(|s| s.picture.as_ref().map(|p| (s.picture_seq, p)))
    {
        let id = egui::Id::new(("hideout.stream", &k.panel.module, &k.panel.panel, &k.node));
        let cached: Option<(u64, egui::TextureHandle)> = ui.data(|m| m.get_temp(id));
        let tex = match cached {
            Some((s, t)) if s == seq => t,
            _ => {
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [*width as usize, *height as usize],
                    rgba.as_flattened(),
                );
                let opts = if pixel {
                    TextureOptions::NEAREST
                } else {
                    TextureOptions::LINEAR
                };
                let t = ui
                    .ctx()
                    .load_texture(format!("stream-{}", k.node), img, opts);
                ui.data_mut(|m| m.insert_temp(id, (seq, t.clone())));
                t
            }
        };
        let (fw, fh) = (f32::from(*width).max(1.0), f32::from(*height).max(1.0));
        let mut scale = (rect.width() / fw).min(rect.height() / fh);
        if pixel && scale >= 1.0 {
            scale = scale.floor();
        }
        let r = Rect::from_center_size(rect.center(), Vec2::new(fw * scale, fh * scale));
        ui.painter().image(
            tex.id(),
            r,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }
    let look = overlay(ui, rect, label, &k, &resp, d);
    let desc = accessible_description(label, look);
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Image, true, &desc));
}

/// The tallest a streamed text's box grows: 240 px, or `rows` lines of its face.
fn height(ui: &Ui, rows: Option<u64>, mono: bool) -> f32 {
    let Some(rows) = rows else {
        return 240.0;
    };
    let face = if mono {
        egui::TextStyle::Monospace
    } else {
        egui::TextStyle::Body
    };
    let (least, most) = hideout_contract::panel::STREAM_ROWS;
    rows.clamp(least, most) as f32 * ui.text_style_height(&face)
}

/// A streamed `text` or `markdown` node: the node's text plus what the stream appended, follow
/// at the bottom, Copy, and "Earlier text was trimmed." after a trim. Never announced per frame.
pub(crate) fn text(ui: &mut Ui, n: &Node, p: &Map<String, Value>, d: &mut StreamDraw) {
    let k = StreamKey::new(d.key.clone(), &n.id);
    let s = d.streams.get(&k);
    let mut all = p
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if let Some(s) = s {
        all.push_str(&s.text);
    }
    let mono = p.get("mono").and_then(Value::as_bool) == Some(true);
    // `rows` (v1.35): the box grows to that many lines of its face.
    let rows = p.get("rows").and_then(Value::as_u64);
    let look = d.look(&k);
    let muted = matches!(look, Look::LastSeen(_) | Look::Stopped);
    let trimmed = s.is_some_and(|s| s.trimmed);
    // A reply with no words yet (one that is only a tool call) draws no box and no Copy; what
    // its stream has to say about itself still shows.
    let empty = all.trim().is_empty() && !trimmed && look_words(look).is_none();
    let frame = egui::Frame::group(ui.style()).inner_margin(8.0);
    let node = (!empty).then(|| {
        let shown = frame.show(ui, |ui| {
            // The long refusal lines wrap on a line of their own, above Copy.
            let long = matches!(look, Look::NotAllowed | Look::TooMuch);
            if let Some(words) = look_words(look).filter(|_| long) {
                ui.add(egui::Label::new(RichText::new(words).small().weak()).wrap());
            }
            if let Some(words) = look_words(look).filter(|_| !long) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(words).small().weak());
                    if look == Look::Stopped && ui.button("Try again").clicked() {
                        d.acts.push(StreamAct::TryAgain(k.clone()));
                    }
                });
            }
            let copy_button = |ui: &mut Ui| {
                let copied_id = egui::Id::new(("hideout.stream.copied", &k.node));
                let until: Option<f64> = ui.data(|m| m.get_temp(copied_id));
                let t = ui.input(|i| i.time);
                let word = if until.is_some_and(|u| t < u) {
                    "Copied"
                } else {
                    "Copy"
                };
                // Wide enough for either word, so a press moves no line of the text.
                let copy = egui::Button::new(word).min_size(Vec2::new(72.0, 0.0));
                if ui.add(copy).clicked() {
                    ui.ctx().copy_text(all.clone());
                    ui.data_mut(|m| m.insert_temp(copied_id, t + 2.0));
                }
            };
            let body = |ui: &mut Ui| {
                ui.vertical(|ui| {
                    let jump_id = egui::Id::new(("hideout.stream.jump", &k.panel.module, &k.node));
                    let jump: bool = ui.data_mut(|m| m.remove_temp(jump_id)).unwrap_or(false);
                    let mut area = egui::ScrollArea::vertical()
                        .id_salt((
                            "hideout.stream.text",
                            &k.panel.module,
                            &k.panel.panel,
                            &k.node,
                        ))
                        .max_height(height(ui, rows, mono))
                        .stick_to_bottom(true)
                        .auto_shrink([false, true]);
                    if jump {
                        area = area.vertical_scroll_offset(f32::MAX / 4.0);
                    }
                    let out = area.show(ui, |ui| {
                        if trimmed {
                            ui.label(RichText::new(TRIMMED_LINE).italics().weak());
                        }
                        if muted {
                            ui.visuals_mut().override_text_color =
                                Some(ui.visuals().weak_text_color());
                        }
                        // Markdown reads while it is written as it will when it is done.
                        if n.kind == "markdown" && !mono {
                            crate::render::markdown(ui, &all);
                        } else {
                            let mut t = RichText::new(&all);
                            if mono {
                                t = t.monospace();
                            }
                            ui.add(egui::Label::new(t).wrap());
                        }
                    });
                    // Follow stops when the reader scrolls up; "Jump to latest" brings it back
                    // (UX17).
                    let bottom = out.state.offset.y + out.inner_rect.height();
                    if out.content_size.y - bottom > 4.0
                        && ui.small_button("Jump to latest").clicked()
                    {
                        ui.data_mut(|m| m.insert_temp(jump_id, true));
                        ui.ctx().request_repaint();
                    }
                });
            };
            if mono {
                // Mono text is output to read, in columns: Copy has a slim row above it, and
                // the text the whole width.
                ui.horizontal(|ui| {
                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        copy_button,
                    );
                });
                body(ui);
            } else {
                // Copy keeps the top right corner and the text starts beside it, so no empty
                // row lies above the words.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                    copy_button(ui);
                    body(ui);
                });
            }
        });
        shown.response
    });
    // One polite "New text in <label>" after a run of text ends (at most every 10 s, never
    // while focus is inside the node): a status node whose value changes, never the text.
    let inside = ui
        .ctx()
        .memory(|m| m.focused())
        .and_then(|f| ui.ctx().read_response(f))
        .is_some_and(|r| {
            node.as_ref()
                .is_some_and(|n| n.rect.contains(r.rect.center()))
        });
    if inside {
        d.acts.push(StreamAct::FocusInside(k.clone()));
    }
    let label = p
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or("this panel");
    let saying = s
        .and_then(|s| s.announcing_until)
        .is_some_and(|t| d.now < t);
    let status = ui.allocate_response(Vec2::ZERO, Sense::hover());
    let value = if saying {
        format!("New text in {label}")
    } else {
        String::new()
    };
    ui.ctx().accesskit_node_builder(status.id, |a| {
        a.set_role(egui::accesskit::Role::Status);
        a.set_live(egui::accesskit::Live::Polite);
        a.set_value(value);
    });
}
