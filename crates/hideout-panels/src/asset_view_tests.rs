// SPDX-License-Identifier: MIT
//! Window-free tests of `image` and `gallery` assets: painted textures, kept aspects, the plain
//! words for a bad asset, the decode caps, the enlarged view and the gallery's wrapped row.

use super::*;
use crate::model::{PanelHost, PanelKey};
use base64::Engine;
use egui::epaint::{ClippedPrimitive, Primitive};
use egui::{Event, Key, RawInput, TextureId};
use hideout_contract::messages::UiAssetPut;
use hideout_contract::panel::Register;
use image::{DynamicImage, ImageFormat, RgbImage, RgbaImage};
use serde_json::json;

const PNG: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const JPEG: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SQUARE: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const WIDE: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";

fn encoded(img: DynamicImage, f: ImageFormat) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, f).unwrap();
    out.into_inner()
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let img = RgbaImage::from_pixel(w, h, image::Rgba([200, 80, 20, 255]));
    encoded(DynamicImage::ImageRgba8(img), ImageFormat::Png)
}

fn jpeg(w: u32, h: u32) -> Vec<u8> {
    let img = RgbImage::from_pixel(w, h, image::Rgb([20, 80, 200]));
    encoded(DynamicImage::ImageRgb8(img), ImageFormat::Jpeg)
}

/// A host with one page whose tree is `tree`, and `assets` uploaded.
fn host(tree: Value, assets: &[(&str, &str, Vec<u8>)]) -> (PanelHost, PanelKey) {
    let mut h = PanelHost::default();
    let params: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "page", "slot": "page", "title": "T", "icon": "x", "tree": tree}]}))
    .unwrap();
    assert!(h.register("m", "Example", None, &params).is_empty());
    for (hash, mime, bytes) in assets {
        let put = UiAssetPut {
            hash: hash.to_string(),
            mime: mime.to_string(),
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        };
        h.assets.put(&put).unwrap();
    }
    (h, PanelKey::new("m", "page"))
}

struct Seen {
    rects: HashMap<String, Rect>,
    /// Each mesh drawn with a texture other than the font atlas: its bounds.
    textured: Vec<Rect>,
    texts: Vec<String>,
    out: egui::FullOutput,
}

fn textured(prims: &[ClippedPrimitive]) -> Vec<Rect> {
    prims
        .iter()
        .filter_map(|p| match &p.primitive {
            Primitive::Mesh(m) if m.texture_id != TextureId::default() => {
                let mut r = Rect::NOTHING;
                for v in &m.vertices {
                    r.extend_with(v.pos);
                }
                Some(r)
            }
            _ => None,
        })
        .collect()
}

fn frame(ctx: &Context, h: &mut PanelHost, k: &PanelKey, size: Vec2, events: Vec<Event>) -> Seen {
    let input = RawInput {
        events,
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        ..Default::default()
    };
    let mut rects = HashMap::new();
    let out = ctx.run(input, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            rects = crate::render::panel_ui(h, ui, k).rects;
        });
    });
    let texts = out
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some(t.galley.text().to_string()),
            _ => None,
        })
        .collect();
    let prims = ctx.tessellate(out.shapes.clone(), out.pixels_per_point);
    Seen {
        rects,
        textured: textured(&prims),
        texts,
        out,
    }
}

fn ctx() -> Option<Context> {
    let fonts = crate::render::test_fonts()?;
    let ctx = Context::default();
    ctx.set_fonts(fonts);
    Some(ctx)
}

const SCREEN: Vec2 = Vec2::new(800.0, 600.0);

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.6
}

#[test]
fn png_and_jpeg_assets_paint_textures_one_decode_a_frame() {
    let Some(ctx) = ctx() else {
        eprintln!("no system font; render test skipped");
        return;
    };
    let tree = json!({"type": "column", "id": "root", "children": [
        {"type": "image", "id": "a", "props": {"hash": PNG, "aspect": 2.0, "width": 200,
          "label": "Sunset"}},
        {"type": "image", "id": "b", "props": {"hash": JPEG, "aspect": 2.0, "width": 200}}]});
    let (mut h, k) = host(
        tree,
        &[
            (PNG, "image/png", png(40, 20)),
            (JPEG, "image/jpeg", jpeg(40, 20)),
        ],
    );
    let first = frame(&ctx, &mut h, &k, SCREEN, vec![]);
    assert_eq!(first.textured.len(), 1, "one decode a frame");
    let seen = frame(&ctx, &mut h, &k, SCREEN, vec![]);
    assert_eq!(seen.textured.len(), 2, "both pictures painted, not boxes");
    for (t, node) in seen.textured.iter().zip(["a", "b"]) {
        let r = seen.rects[node];
        assert!(
            near(t.width(), 200.0) && near(t.height(), 100.0),
            "{node} {t:?}"
        );
        assert!(r.contains_rect(*t), "{node} {t:?} in {r:?}");
    }
    assert!(!seen.texts.iter().any(|t| t == BAD_PICTURE));
}

#[test]
fn the_aspect_is_kept_and_the_picture_never_stretched() {
    let Some(ctx) = ctx() else {
        eprintln!("no system font; render test skipped");
        return;
    };
    let tree = json!({"type": "column", "id": "root", "children": [
        // A square picture in a 2:1 box: contained, 100 x 100 in the middle.
        {"type": "image", "id": "wide", "props": {"hash": SQUARE, "aspect": 2.0, "width": 200}},
        // No aspect, no width: the asset's own, 40 x 20.
        {"type": "image", "id": "own", "props": {"hash": PNG}},
        // Wider than the window: fitted to the available width, still 4:1.
        {"type": "image", "id": "big", "props": {"hash": WIDE, "aspect": 4.0, "width": 5000}}]});
    let (mut h, k) = host(
        tree,
        &[
            (SQUARE, "image/png", png(30, 30)),
            (PNG, "image/png", png(40, 20)),
            (WIDE, "image/png", png(40, 20)),
        ],
    );
    let mut seen = frame(&ctx, &mut h, &k, SCREEN, vec![]);
    for _ in 0..3 {
        seen = frame(&ctx, &mut h, &k, SCREEN, vec![]);
    }
    assert_eq!(seen.textured.len(), 3);
    let wide = seen.textured[0];
    assert!(
        near(wide.width(), 100.0) && near(wide.height(), 100.0),
        "{wide:?}"
    );
    assert!(near(wide.center().x, seen.rects["wide"].center().x));
    let own = seen.textured[1];
    assert!(
        near(own.width(), 40.0) && near(own.height(), 20.0),
        "{own:?}"
    );
    let big = seen.textured[2];
    assert!(
        big.width() < SCREEN.x && near(big.width() / big.height(), 2.0),
        "{big:?}"
    );
    let bx = seen.rects["big"];
    assert!(near(bx.width() / bx.height(), 4.0), "{bx:?}");
}

#[test]
fn a_bad_asset_shows_the_plain_words_and_no_texture() {
    let Some(ctx) = ctx() else {
        eprintln!("no system font; render test skipped");
        return;
    };
    let tree = json!({"type": "image", "id": "x", "props": {"hash": PNG, "aspect": 1.0,
        "width": 160}});
    let (mut h, k) = host(
        tree,
        &[(PNG, "image/png", b"not a picture at all".to_vec())],
    );
    frame(&ctx, &mut h, &k, SCREEN, vec![]);
    let seen = frame(&ctx, &mut h, &k, SCREEN, vec![]);
    assert!(seen.textured.is_empty());
    assert!(
        seen.texts.iter().any(|t| t == BAD_PICTURE),
        "{:?}",
        seen.texts
    );
    assert_ne!(h.panel(&k).unwrap().state, crate::model::PanelState::Broken);
}

#[test]
fn decodes_are_capped() {
    assert!(decode("image/png", &png(64, 32)).is_ok());
    assert!(decode("image/jpeg", &jpeg(64, 32)).is_ok());
    // The bytes' signature wins over a wrong mime.
    assert!(decode("image/jpeg", &png(8, 8)).is_ok());
    assert_eq!(
        decode("image/png", &png(MAX_SIDE + 1, 1)).unwrap_err(),
        Refused::TooBig
    );
    // Within the side cap, over the memory cap (3000 x 3000 RGBA is 36 MB).
    assert_eq!(
        decode("image/png", &png(3000, 3000)).unwrap_err(),
        Refused::TooBig
    );
    assert_eq!(
        decode("image/png", b"\x89PNG\r\n\x1a\n broken").unwrap_err(),
        Refused::Unreadable
    );
    assert_eq!(decode("image/png", &[]).unwrap_err(), Refused::Unreadable);
}

#[test]
fn a_dropped_asset_frees_its_texture() {
    let mut c = Cache::default();
    let ctx = Context::default();
    let mut assets = Assets::default();
    assets
        .put(&UiAssetPut {
            hash: PNG.into(),
            mime: "image/png".into(),
            data: base64::engine::general_purpose::STANDARD.encode(png(4, 4)),
        })
        .unwrap();
    let tex = ctx.load_texture(
        "t",
        egui::ColorImage::filled([4, 4], Color32::RED),
        TextureOptions::LINEAR,
    );
    for (h, b) in [(PNG, 64), (SQUARE, 64)] {
        c.entries.insert(
            (h.to_string(), false),
            Entry {
                picture: Picture::Ready(tex.clone(), Vec2::splat(4.0)),
                bytes: b,
                used: 0,
            },
        );
    }
    c.sweep(&assets, 1);
    assert_eq!(
        c.entries.len(),
        1,
        "only the asset still in the store keeps its texture"
    );
    assert_eq!(c.total, 64);
}

fn key(k: Key) -> Event {
    Event::Key {
        key: k,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    }
}

/// A click at `at`: the press in one frame, the release in the next.
fn click(ctx: &Context, h: &mut PanelHost, k: &PanelKey, at: Pos2) {
    let b = |pressed| Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    frame(ctx, h, k, SCREEN, vec![Event::PointerMoved(at), b(true)]);
    frame(ctx, h, k, SCREEN, vec![b(false)]);
}

#[test]
fn click_and_enter_open_the_enlarged_view_escape_closes_and_focus_returns() {
    let Some(ctx) = ctx() else {
        eprintln!("no system font; render test skipped");
        return;
    };
    let tree = json!({"type": "image", "id": "x", "props": {"hash": PNG, "aspect": 2.0,
        "width": 120, "label": "Sunset"}});
    let (mut h, k) = host(tree, &[(PNG, "image/png", png(40, 20))]);
    let seen = frame(&ctx, &mut h, &k, SCREEN, vec![]);
    let at = seen.rects["x"].center();
    frame(&ctx, &mut h, &k, SCREEN, vec![]);

    // Keyboard: Tab reaches the picture, Enter opens it, Escape closes it, focus comes back.
    frame(&ctx, &mut h, &k, SCREEN, vec![key(Key::Tab)]);
    let picture = ctx
        .memory(|m| m.focused())
        .expect("the picture takes focus");
    frame(&ctx, &mut h, &k, SCREEN, vec![key(Key::Enter)]);
    assert!(is_enlarged(&ctx));
    let view = frame(&ctx, &mut h, &k, SCREEN, vec![]);
    assert!(view.texts.iter().any(|t| t == "Close"));
    assert!(
        view.texts.iter().any(|t| t == "Sunset"),
        "titled with its label"
    );
    assert!(
        view.textured.iter().any(|r| r.width() > 400.0),
        "{:?}",
        view.textured
    );
    assert_ne!(
        ctx.memory(|m| m.focused()),
        Some(picture),
        "focus is in the view"
    );
    frame(&ctx, &mut h, &k, SCREEN, vec![key(Key::Escape)]);
    assert!(!is_enlarged(&ctx));
    frame(&ctx, &mut h, &k, SCREEN, vec![]);
    assert_eq!(ctx.memory(|m| m.focused()), Some(picture), "focus returns");

    // A click opens it; a click outside the view closes it.
    click(&ctx, &mut h, &k, at);
    assert!(is_enlarged(&ctx));
    frame(&ctx, &mut h, &k, SCREEN, vec![]);
    click(&ctx, &mut h, &k, Pos2::new(798.0, 598.0));
    assert!(!is_enlarged(&ctx));
    frame(&ctx, &mut h, &k, SCREEN, vec![]);
    assert_eq!(ctx.memory(|m| m.focused()), Some(picture), "focus returns");
}

#[test]
fn the_accessible_name_is_the_label_or_picture() {
    let Some(ctx) = ctx() else {
        eprintln!("no system font; render test skipped");
        return;
    };
    ctx.enable_accesskit();
    let tree = json!({"type": "column", "id": "root", "children": [
        {"type": "image", "id": "a", "props": {"hash": PNG, "label": "Sunset"}},
        {"type": "image", "id": "b", "props": {"hash": PNG}}]});
    let (mut h, k) = host(tree, &[(PNG, "image/png", png(40, 20))]);
    frame(&ctx, &mut h, &k, SCREEN, vec![]);
    let seen = frame(&ctx, &mut h, &k, SCREEN, vec![]);
    let update = seen
        .out
        .platform_output
        .accesskit_update
        .expect("accesskit");
    let mut names: Vec<String> = update
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == egui::accesskit::Role::Image)
        .filter_map(|(_, n)| n.label().map(str::to_string))
        .collect();
    names.sort();
    assert_eq!(names, [NO_LABEL, "Sunset"]);
}

#[test]
fn a_gallery_lays_its_pictures_out_in_a_wrapped_row() {
    let Some(ctx) = ctx() else {
        eprintln!("no system font; render test skipped");
        return;
    };
    let tree = json!({"type": "gallery", "id": "g", "props": {"hashes": [PNG, JPEG, SQUARE]}});
    let (mut h, k) = host(
        tree,
        &[
            (PNG, "image/png", png(40, 20)),
            (JPEG, "image/jpeg", jpeg(20, 40)),
            (SQUARE, "image/png", png(30, 30)),
        ],
    );
    let narrow = Vec2::new(250.0, 600.0);
    let mut seen = frame(&ctx, &mut h, &k, narrow, vec![]);
    for _ in 0..3 {
        seen = frame(&ctx, &mut h, &k, narrow, vec![]);
    }
    let t = &seen.textured;
    assert_eq!(t.len(), 3, "{t:?}");
    for r in t {
        assert!(
            r.width() <= THUMB + 0.5 && r.height() <= THUMB + 0.5,
            "{r:?}"
        );
    }
    // Two thumbnails share the first row; the third wraps below.
    assert!(t[1].left() > t[0].right());
    assert!(
        t[2].top() > t[0].bottom() && t[2].top() > t[1].bottom(),
        "{t:?}"
    );
    // Each kept its aspect inside its square.
    assert!(near(t[0].width() / t[0].height(), 2.0) && near(t[1].height() / t[1].width(), 2.0));
}

#[test]
fn pixel_scaling_takes_whole_steps_and_smooth_does_not() {
    let r = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
    let s = Vec2::new(30.0, 15.0);
    assert_eq!(fit(r, s, true).size(), Vec2::new(90.0, 45.0));
    let smooth = fit(r, s, false).size();
    assert!(near(smooth.x, 100.0) && near(smooth.y, 50.0));
    // Down-scaling cannot take whole steps: both contain.
    let big = Vec2::new(300.0, 150.0);
    assert_eq!(fit(r, big, true).size(), fit(r, big, false).size());
}
