// SPDX-License-Identifier: MIT
//! Draws `image` and `gallery` nodes from uploaded assets (§5.2 "Box sizes", `scaling`; §5.3
//! `ui.asset.put`). Each asset is decoded once, in bounds ([`MAX_SIDE`], [`MAX_DECODED_BYTES`]),
//! at most one a frame so a page of pictures never stalls, and kept as one egui texture per hash
//! and scaling. A texture goes when its asset leaves the store, or past [`MAX_CACHE_BYTES`] when
//! it was not drawn this frame. A picture with see-through parts whose marks would not read on
//! the surface gets a [`PLATE_LIGHT`] or [`PLATE_DARK`] plate behind it (#2063, [`marks`],
//! [`plate`]). An asset that does not decode shows its box with what went wrong
//! and what to do ([`UNREADABLE`], [`TOO_BIG`]), one that never arrives says so after
//! [`MISSING_AFTER`] ([`MISSING`]); nothing here panics on a module's bytes. A picture in the
//! page is at most [`MAX_INLINE_HEIGHT`] tall (or 60% of the window); the larger view is not.
//!
//! A click on a picture, or Enter or Space on a focused one, opens it larger over the page
//! inside the Hideout window, titled with its label. Escape, a click outside or Close closes it,
//! and the keyboard focus goes back to the picture. Renderer-only: no `ui.event` is sent.

use crate::assets::Assets;
use egui::{
    Color32, Context, FontId, Id, Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Ui,
    Vec2, WidgetInfo, WidgetType,
};
use hideout_contract::panel::Node;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

/// The longest side a decoded picture may have.
pub const MAX_SIDE: u32 = 4096;
/// The most memory one decode may take (RGBA, and the decoder's own buffers).
pub const MAX_DECODED_BYTES: u64 = 32 * 1024 * 1024;
/// The most texture memory all decoded pictures together keep.
pub const MAX_CACHE_BYTES: usize = 256 * 1024 * 1024;
/// What a picture that does not decode says in its box.
pub const UNREADABLE: &str = "Couldn't show this picture. Ask for it again as a PNG or JPEG.";
/// What a picture over the decode caps says in its box.
pub const TOO_BIG: &str = "This picture is too big to show. Ask for a smaller one.";
/// What a picture whose asset never came says in its box, after [`MISSING_AFTER`].
pub const MISSING: &str = "This picture didn't arrive. Ask for it again.";
/// The words in a box too narrow for the whole sentence (which is its tooltip and name).
pub const SHORT: &str = "Can't show";
/// The accessible name of a picture still coming.
pub const LOADING: &str = "Loading picture";
/// Seconds a picture's asset may take before the box says it didn't arrive.
pub const MISSING_AFTER: f64 = 5.0;
/// The tallest a picture is in the page (also at most 60% of the window's height).
pub const MAX_INLINE_HEIGHT: f32 = 480.0;
/// Boxes narrower than this show [`SHORT`].
const SHORT_BELOW: f32 = 160.0;
/// The most a `smooth` picture is scaled up in the larger view.
const MAX_UPSCALE: f32 = 2.0;
/// The accessible name of a picture without a `label`.
pub const NO_LABEL: &str = "Picture";
/// The plate behind dark marks: the light theme's page colour (the shell checks it).
pub const PLATE_LIGHT: Color32 = Color32::from_rgb(0xfa, 0xf8, 0xf6);
/// The plate behind light marks: the dark theme's page colour (the shell checks it).
pub const PLATE_DARK: Color32 = Color32::from_rgb(0x17, 0x15, 0x14);
/// The mark luminance at which both plates give the same contrast: below it the light plate.
const SPLIT: f32 = 0.189;
/// The most pixels [`marks`] reads.
const MARK_SAMPLES: usize = 1 << 20;
/// A gallery thumbnail's box.
const THUMB: f32 = 96.0;
/// An image's width before its asset arrived, when the node gives none.
const PLACE: f32 = 256.0;

const CACHE: &str = "hideout.asset-images";
const ENLARGED: &str = "hideout.image.enlarged";
const RESTORE: &str = "hideout.image.restore";

/// Why an asset was not decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    Unreadable,
    TooBig,
}

/// sRGB channel to linear light, one entry a byte.
static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let s = i as f32 / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    })
});

/// WCAG relative luminance, 0 to 1.
fn luminance(r: u8, g: u8, b: u8) -> f32 {
    let l = &*LINEAR;
    0.2126 * l[usize::from(r)] + 0.7152 * l[usize::from(g)] + 0.0722 * l[usize::from(b)]
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// The mean luminance of the visible marks of a picture of unmultiplied RGBA that is at least
/// 5% see-through. `None` when it never needs a plate: under 5% see-through, or no pixel to see.
/// Reads at most [`MARK_SAMPLES`] pixels, evenly spread.
fn marks(rgba: &[u8], w: u32, h: u32) -> Option<f32> {
    let w = w as usize;
    let n = w.saturating_mul(h as usize).min(rgba.len() / 4);
    let mut step = n.div_ceil(MARK_SAMPLES).max(1);
    // A stride that shares no factor with the width, so no column is always skipped.
    while step > 1 && gcd(step, w) > 1 {
        step += 1;
    }
    let (mut sampled, mut clear) = (0usize, 0usize);
    let (mut sum, mut weight) = (0.0_f64, 0.0_f64);
    for p in rgba.as_chunks::<4>().0.iter().take(n).step_by(step) {
        sampled += 1;
        let a = p[3];
        if a < 250 {
            clear += 1;
        }
        // A faint fringe is no mark.
        if a >= 32 {
            let k = f64::from(a) / 255.0;
            sum += k * f64::from(luminance(p[0], p[1], p[2]));
            weight += k;
        }
    }
    if clear * 20 < sampled || weight == 0.0 {
        return None;
    }
    Some((sum / weight) as f32)
}

/// The plate for marks of mean luminance `marks` drawn on `surface`: none when they already
/// stand at 3:1 or more, else the page colour that carries them.
fn plate(marks: f32, surface: Color32) -> Option<Color32> {
    let s = luminance(surface.r(), surface.g(), surface.b());
    let ratio = (marks.max(s) + 0.05) / (marks.min(s) + 0.05);
    if ratio >= 3.0 {
        return None;
    }
    Some(if marks < SPLIT {
        PLATE_LIGHT
    } else {
        PLATE_DARK
    })
}

/// Draws the picture at `at`, on its plate when its `marks` need one against `surface`.
fn draw(
    painter: &egui::Painter,
    tex: &TextureHandle,
    at: Rect,
    marks: Option<f32>,
    surface: Color32,
) {
    if let Some(c) = marks.and_then(|y| plate(y, surface)) {
        painter.rect_filled(at, 0.0, c);
    }
    painter.image(tex.id(), at, UV, Color32::WHITE);
}

/// Decodes PNG, JPEG, WebP or GIF (its first frame) in bounds. The bytes' own signature wins
/// over `mime`; `mime` names the format only when the bytes have none.
pub(crate) fn decode(mime: &str, bytes: &[u8]) -> Result<(egui::ColorImage, Option<f32>), Refused> {
    use image::{ImageError, ImageFormat, ImageReader, Limits};
    let named = match mime.split(';').next().unwrap_or("").trim() {
        m if m.eq_ignore_ascii_case("image/png") => Some(ImageFormat::Png),
        m if m.eq_ignore_ascii_case("image/jpeg") || m.eq_ignore_ascii_case("image/jpg") => {
            Some(ImageFormat::Jpeg)
        }
        m if m.eq_ignore_ascii_case("image/webp") => Some(ImageFormat::WebP),
        m if m.eq_ignore_ascii_case("image/gif") => Some(ImageFormat::Gif),
        _ => None,
    };
    let mut r = ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| Refused::Unreadable)?;
    match (r.format(), named) {
        (Some(_), _) => {}
        (None, Some(f)) => r.set_format(f),
        (None, None) => return Err(Refused::Unreadable),
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    r.limits(limits);
    let img = r.decode().map_err(|e| match e {
        ImageError::Limits(_) => Refused::TooBig,
        _ => Refused::Unreadable,
    })?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return Err(Refused::Unreadable);
    }
    if w > MAX_SIDE || h > MAX_SIDE || u64::from(w) * u64::from(h) * 4 > MAX_DECODED_BYTES {
        return Err(Refused::TooBig);
    }
    let rgba = img.into_rgba8();
    let marks = marks(rgba.as_raw(), w, h);
    let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw());
    Ok((img, marks))
}

/// One asset as the renderer has it.
#[derive(Clone)]
pub(crate) enum Picture {
    /// Not arrived yet, or not decoded yet.
    Waiting,
    /// Not arrived after [`MISSING_AFTER`].
    Missing,
    /// The texture, its size and its [`marks`].
    Ready(TextureHandle, Vec2, Option<f32>),
    Bad(Refused),
}

impl Picture {
    fn size(&self) -> Option<Vec2> {
        match self {
            Self::Ready(_, s, _) => Some(*s),
            _ => None,
        }
    }

    /// The sentence a box says in the picture's place, if any.
    fn words(&self) -> Option<&'static str> {
        match self {
            Self::Missing => Some(MISSING),
            Self::Bad(Refused::Unreadable) => Some(UNREADABLE),
            Self::Bad(Refused::TooBig) => Some(TOO_BIG),
            Self::Waiting | Self::Ready(..) => None,
        }
    }
}

struct Entry {
    picture: Picture,
    bytes: usize,
    used: u64,
}

/// The decoded pictures, keyed by hash and `pixel` scaling (the texture's filter).
#[derive(Default)]
struct Cache {
    entries: HashMap<(String, bool), Entry>,
    total: usize,
    decoded_at: Option<u64>,
    swept_at: Option<u64>,
    /// When each hash drawn without its asset was first seen so (egui input time).
    missing: HashMap<String, f64>,
}

impl Cache {
    /// Once a frame: drops the textures of assets that left the store.
    fn sweep(&mut self, assets: &Assets, frame: u64) {
        if self.swept_at == Some(frame) {
            return;
        }
        self.swept_at = Some(frame);
        self.entries.retain(|(h, _), _| assets.get(h).is_some());
        self.total = self.entries.values().map(|e| e.bytes).sum();
    }

    /// A picture without its asset: waiting, then after [`MISSING_AFTER`] missing. One
    /// repaint is asked for at the deadline; nothing polls.
    fn absent(&mut self, ctx: &Context, hash: &str) -> Picture {
        let now = ctx.input(|i| i.time);
        if self.missing.len() > 1024 {
            self.missing.clear();
        }
        let since = *self.missing.entry(hash.to_ascii_lowercase()).or_insert(now);
        let left = MISSING_AFTER - (now - since);
        if left <= 0.0 {
            return Picture::Missing;
        }
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
        Picture::Waiting
    }

    /// Past the budget, the least recently drawn pictures go (never one drawn this frame).
    fn evict(&mut self, frame: u64) {
        while self.total > MAX_CACHE_BYTES {
            let oldest = self
                .entries
                .iter()
                .filter(|(_, e)| e.used < frame)
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| k.clone());
            let Some(k) = oldest else { break };
            if let Some(e) = self.entries.remove(&k) {
                self.total -= e.bytes;
            }
        }
    }
}

fn cache(ctx: &Context) -> Arc<Mutex<Cache>> {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Arc<Mutex<Cache>>>(Id::new(CACHE))
            .clone()
    })
}

/// The picture for `hash`: decoded and cached on first sight, one decode a frame.
pub(crate) fn picture(ctx: &Context, assets: &Assets, hash: &str, pixel: bool) -> Picture {
    let frame = ctx.cumulative_pass_nr();
    let cache = cache(ctx);
    let mut c = cache.lock().unwrap_or_else(PoisonError::into_inner);
    c.sweep(assets, frame);
    let Some(asset) = assets.get(hash) else {
        return c.absent(ctx, hash);
    };
    let key = (hash.to_ascii_lowercase(), pixel);
    c.missing.remove(&key.0);
    if let Some(e) = c.entries.get_mut(&key) {
        e.used = frame;
        return e.picture.clone();
    }
    if c.decoded_at == Some(frame) {
        ctx.request_repaint();
        return Picture::Waiting;
    }
    c.decoded_at = Some(frame);
    let (picture, bytes) = match decode(&asset.mime, &asset.bytes) {
        Ok((img, marks)) => {
            let size = Vec2::new(img.size[0] as f32, img.size[1] as f32);
            let bytes = img.pixels.len() * 4;
            let opts = if pixel {
                TextureOptions::NEAREST
            } else {
                TextureOptions::LINEAR
            };
            let name = format!("asset-{}", &key.0[..key.0.len().min(16)]);
            (
                Picture::Ready(ctx.load_texture(name, img, opts), size, marks),
                bytes,
            )
        }
        Err(e) => {
            log::debug!("asset {} ({}) not shown: {e:?}", key.0, asset.mime);
            (Picture::Bad(e), 0)
        }
    };
    c.total += bytes;
    c.entries.insert(
        key,
        Entry {
            picture: picture.clone(),
            bytes,
            used: frame,
        },
    );
    c.evict(frame);
    picture
}

fn num(p: &Map<String, Value>, k: &str) -> Option<f32> {
    p.get(k)
        .and_then(Value::as_f64)
        .filter(|v| *v > 0.0 && v.is_finite())
        .map(|v| v as f32)
}

/// How a node's pictures look and what they are called.
#[derive(Clone)]
struct Look {
    pixel: bool,
    /// The node's `label`, or a gallery thumbnail's "<label>, N of M".
    label: Option<String>,
    /// The label, or [`NO_LABEL`].
    name: String,
}

impl Look {
    fn of(p: &Map<String, Value>) -> Self {
        let label = p
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string);
        Self {
            pixel: p.get("scaling").and_then(Value::as_str) == Some("pixel"),
            name: label.clone().unwrap_or_else(|| NO_LABEL.to_string()),
            label,
        }
    }

    /// Thumbnail `i` of `n`: "Photos, 2 of 5", or "Picture 2 of 5" without a label.
    fn nth(&self, i: usize, n: usize) -> Self {
        let name = match &self.label {
            Some(l) => format!("{l}, {} of {n}", i + 1),
            None => format!("{NO_LABEL} {} of {n}", i + 1),
        };
        Self {
            pixel: self.pixel,
            label: Some(name.clone()),
            name,
        }
    }

    /// The accessible name in `pic`'s state: the label first, then what the box says.
    fn said(&self, pic: &Picture) -> String {
        let state = match pic {
            Picture::Ready(..) => return self.name.clone(),
            Picture::Waiting => LOADING,
            _ => pic.words().unwrap_or(LOADING),
        };
        match &self.label {
            Some(l) => format!("{l}: {state}"),
            None => state.to_string(),
        }
    }
}

/// `size` fitted inside `rect` (contain), centred; `pixel` scales up in whole steps only.
fn fit(rect: Rect, size: Vec2, pixel: bool) -> Rect {
    let (w, h) = (size.x.max(1.0), size.y.max(1.0));
    let mut scale = (rect.width() / w).min(rect.height() / h);
    if pixel && scale >= 1.0 {
        scale = scale.floor();
    }
    Rect::from_center_size(rect.center(), Vec2::new(w * scale, h * scale))
}

const UV: Rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));

/// An `image` node with an asset: the box at the node's `aspect` and `width` (or the asset's),
/// fitted to the available width. `opens` (v1.49, a well-formed `child:<id>`): a click or Enter
/// opens a page instead of the larger view, and the result is whether the user did that.
pub(crate) fn image(
    ui: &mut Ui,
    n: &Node,
    p: &Map<String, Value>,
    assets: &Assets,
    opens: bool,
) -> bool {
    let look = Look::of(p);
    let hash = p.get("hash").and_then(Value::as_str).unwrap_or("");
    let pic = picture(ui.ctx(), assets, hash, look.pixel);
    let natural = pic.size();
    let aspect = num(p, "aspect")
        .or(natural.map(|s| s.x / s.y.max(1.0)))
        .unwrap_or(1.0);
    let w = num(p, "width")
        .or(natural.map(|s| s.x))
        .unwrap_or(PLACE)
        .min(ui.available_width());
    // Never taller than the inline cap: the width shrinks to keep the shape.
    let tallest = MAX_INLINE_HEIGHT.min(ui.ctx().content_rect().height() * 0.6);
    let w = w.min(tallest * aspect).max(1.0);
    let id = ui.id().with(("hideout.image", &n.id));
    one(ui, id, Vec2::new(w, w / aspect), &pic, &look, opens)
}

/// A `gallery`: its assets as thumbnails in a wrapped row.
pub(crate) fn gallery(ui: &mut Ui, n: &Node, p: &Map<String, Value>, assets: &Assets) {
    let look = Look::of(p);
    let hashes: Vec<&str> = p
        .get("hashes")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let id = ui.id().with(("hideout.gallery", &n.id));
    let count = hashes.len();
    ui.horizontal_wrapped(|ui| {
        for (i, h) in hashes.iter().enumerate() {
            let pic = picture(ui.ctx(), assets, h, look.pixel);
            let side = THUMB.min(ui.available_width().max(1.0));
            one(
                ui,
                id.with(i),
                Vec2::splat(side),
                &pic,
                &look.nth(i, count),
                false,
            );
        }
    });
}

/// One picture's box: painted, named, focusable once it can be opened or says why it can't, and
/// its enlarged view.
fn one(ui: &mut Ui, id: Id, size: Vec2, pic: &Picture, look: &Look, opens: bool) -> bool {
    let (_, rect) = ui.allocate_space(size);
    let ready = matches!(pic, Picture::Ready(..));
    // With `opens` (v1.49) the tile is a way to a page, so it is clickable and focusable in every
    // state of its picture; the words of the state stay its name and tooltip.
    let sense = match pic {
        _ if opens => Sense::click(),
        Picture::Ready(..) => Sense::click(),
        Picture::Missing | Picture::Bad(_) => Sense::focusable_noninteractive(),
        Picture::Waiting => Sense::hover(),
    };
    let mut resp = ui.interact(rect, id, sense);
    let short = paint(ui, rect, pic, look.pixel);
    if resp.has_focus() {
        let s = ui.visuals().selection.stroke;
        ui.painter()
            .rect_stroke(rect, 2.0, s, egui::StrokeKind::Outside);
    }
    let enabled = ui.is_enabled();
    let said = look.said(pic);
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Image, enabled, &said));
    let ctx = ui.ctx().clone();
    if ctx.data(|d| d.get_temp::<Id>(Id::new(RESTORE))) == Some(id) {
        ctx.data_mut(|d| d.remove::<Id>(Id::new(RESTORE)));
        resp.request_focus();
    }
    if ready || opens {
        resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    if let (true, Some(words)) = (short, pic.words()) {
        resp = resp.on_hover_text(words);
    }
    let pressed = resp.clicked();
    if pressed && !opens {
        ctx.data_mut(|d| d.insert_temp(Id::new(ENLARGED), (id, true)));
    }
    let Some((open, fresh)) = ctx.data(|d| d.get_temp::<(Id, bool)>(Id::new(ENLARGED))) else {
        return pressed && opens;
    };
    if open != id {
        return pressed && opens;
    }
    let close = match pic {
        Picture::Ready(tex, natural, marks) => enlarged(&ctx, tex, *natural, *marks, look, fresh),
        _ => true,
    };
    ctx.data_mut(|d| {
        if close {
            d.remove::<(Id, bool)>(Id::new(ENLARGED));
            d.insert_temp(Id::new(RESTORE), id);
        } else {
            d.insert_temp(Id::new(ENLARGED), (id, false));
        }
    });
    if close {
        ctx.request_repaint();
    }
    pressed && opens
}

/// The box's look: the picture fitted inside, "…" while it comes, or the plain words. True
/// when the box was too narrow for the sentence and says [`SHORT`].
fn paint(ui: &Ui, rect: Rect, pic: &Picture, pixel: bool) -> bool {
    let weak = ui.visuals().weak_text_color();
    match pic {
        Picture::Ready(tex, size, marks) => {
            let at = fit(rect, *size, pixel);
            draw(ui.painter(), tex, at, *marks, ui.visuals().panel_fill);
            false
        }
        Picture::Waiting => {
            frame(ui, rect);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "\u{2026}",
                FontId::proportional(14.0),
                weak,
            );
            false
        }
        Picture::Missing | Picture::Bad(_) => {
            frame(ui, rect);
            let short = rect.width() < SHORT_BELOW;
            let words = if short {
                SHORT
            } else {
                pic.words().unwrap_or(SHORT)
            };
            let color = ui.visuals().text_color();
            let galley = ui.painter().layout(
                words.to_string(),
                FontId::proportional(12.0),
                color,
                (rect.width() - 8.0).max(1.0),
            );
            let at = rect.center() - galley.size() / 2.0;
            ui.painter().with_clip_rect(rect).galley(at, galley, color);
            short
        }
    }
}

fn frame(ui: &Ui, rect: Rect) {
    ui.painter().rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0_f32, ui.visuals().weak_text_color()),
        egui::StrokeKind::Inside,
    );
}

/// The enlarged view: a modal over the page, fitted to the window, titled with the label.
/// True when it should close (Close, Escape or a click outside).
fn enlarged(
    ctx: &Context,
    tex: &TextureHandle,
    natural: Vec2,
    marks: Option<f32>,
    look: &Look,
    fresh: bool,
) -> bool {
    let screen = ctx.content_rect();
    let room = (screen.size() * 0.9 - Vec2::new(32.0, 96.0)).max(Vec2::splat(32.0));
    let mut shown = fit(Rect::from_min_size(Pos2::ZERO, room), natural, look.pixel).size();
    if !look.pixel && shown.x > natural.x * MAX_UPSCALE {
        // A small smooth picture stays sharp enough: at most twice its own size.
        shown = natural * MAX_UPSCALE;
    }
    let mut close = false;
    let modal = egui::Modal::new(Id::new("hideout.image.enlarged.view")).show(ctx, |ui| {
        ui.set_width(shown.x.max(240.0));
        ui.horizontal(|ui| {
            // The label is the module's text: one line, cut, whole on hover, so Close never moves.
            let title = look.name.replace(['\n', '\r'], " ");
            let room = Vec2::new((ui.available_width() - 80.0).max(40.0), 0.0);
            ui.allocate_ui(room, |ui| {
                ui.set_max_width(room.x);
                ui.add(egui::Label::new(egui::RichText::new(title).heading()).truncate())
                    .on_hover_text(&look.name);
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let b = ui.button("Close");
                if fresh {
                    b.request_focus();
                }
                close |= b.clicked();
            });
        });
        ui.add_space(6.0);
        let (r, _) = ui.allocate_exact_size(shown, Sense::hover());
        // The view's own fill is the surface, not the page.
        let surface = ui.ctx().style().visuals.window_fill;
        draw(ui.painter(), tex, r, marks, surface);
    });
    ctx.accesskit_node_builder(modal.response.id, |n| {
        n.set_role(egui::accesskit::Role::Dialog);
        n.set_label(look.name.clone());
    });
    close || modal.should_close()
}

/// The enlarged view is open (tests).
#[cfg(test)]
pub(crate) fn is_enlarged(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<(Id, bool)>(Id::new(ENLARGED)))
        .is_some()
}

#[cfg(test)]
#[path = "asset_view_tests.rs"]
mod tests;
