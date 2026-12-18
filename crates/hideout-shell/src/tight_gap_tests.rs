// SPDX-License-Identifier: MIT
//! A `column` with `gap: "tight"` (§5.2, spec v1.53) with the hub's own theme and fonts: the
//! space around captioned pictures at 100% and 150%, on both themes and in a narrow window.
//! Window-free, mock-only. The review pictures go to `HIDEOUT_REVIEW_DIR` (files `tg-*.png`).

use super::tests::{rasterise_scaled, save_png};
use super::*;
use hideout_contract::messages::UiAssetPut;
use hideout_contract::panel::Register;
use hideout_panels::{panel_ui, PanelHost, PanelKey};
use serde_json::{json, Value};
use std::collections::HashMap;

const M: &str = "an.app";

/// Standard base64 (the shell has no crate for it).
fn base64(bytes: &[u8]) -> String {
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                char::from(SET[(n >> (18 - 6 * i)) as usize & 63])
            } else {
                '='
            });
        }
    }
    out
}

/// A picture of one colour, and its hash in the page.
fn asset(host: &mut PanelHost, hash: char, colour: [u8; 3]) -> String {
    let hash = hash.to_string().repeat(64);
    let [r, g, b] = colour;
    let img = image::RgbaImage::from_pixel(64, 40, image::Rgba([r, g, b, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    host.assets
        .put(&UiAssetPut {
            hash: hash.clone(),
            mime: "image/png".into(),
            data: base64(&out.into_inner()),
        })
        .unwrap();
    hash
}

/// A step line, three captioned pictures and a last line; `gap` on each picture's column.
fn page(gap: bool) -> PanelHost {
    let mut host = PanelHost::default();
    let pictures = [
        ('a', [200, 80, 20], "fox.png, as Claude saw it"),
        ('b', [60, 110, 170], "harbour.png, as Claude saw it"),
        (
            'c',
            [90, 140, 90],
            "A chart of the week with a longer caption that wraps in a narrow window",
        ),
    ];
    let mut children =
        vec![json!({"type": "label", "id": "step", "props": {"text": "Read three pictures"}})];
    for (i, (hash, colour, words)) in pictures.into_iter().enumerate() {
        let hash = asset(&mut host, hash, colour);
        let mut column = json!({"type": "column", "id": format!("col{i}"), "children": [
            {"type": "image", "id": format!("pic{i}"), "props":
                {"hash": hash, "aspect": 1.6, "width": 220, "label": words}},
            {"type": "label", "id": format!("cap{i}"), "props": {"text": words}}]});
        if gap {
            column["props"] = json!({"gap": "tight"});
        }
        children.push(column);
    }
    children.push(json!({"type": "label", "id": "end", "props": {"text": "That is all three."}}));
    let tree: Value = json!({"type": "column", "id": "root", "children": children});
    let params: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "page", "slot": "page", "title": "Page", "icon": "image", "tree": tree}]}))
    .unwrap();
    let rejected = host.register(M, "An app", None, &params);
    assert!(rejected.is_empty(), "{rejected:?}");
    host
}

#[test]
fn a_caption_sits_by_its_own_picture_in_the_hubs_theme() {
    let shapes = [("", 420_u32, 620_u32), ("-narrow", 260, 660)];
    for (theme, tag) in [(ThemeChoice::Dark, "dark"), (ThemeChoice::Light, "light")] {
        for (scale, at) in [(1.0_f32, 100), (1.5, 150)] {
            for (shape, w, h) in shapes {
                for gap in [true, false] {
                    let mut host = page(gap);
                    let mut rects = HashMap::new();
                    let size = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
                    let drawn = rasterise_scaled(theme, scale, size, Vec::new(), |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            rects = panel_ui(&mut host, ui, &PanelKey::new(M, "page")).rects;
                        });
                    });
                    let Some(rgba) = drawn else {
                        eprintln!("no system font; render test skipped");
                        return;
                    };
                    let what = format!("{tag} {at}{shape} gap={gap}");
                    let apart = |a: &str, b: &str, want: f32| {
                        let got = rects[b].top() - rects[a].bottom();
                        assert!(
                            (got - want).abs() <= 0.5,
                            "{what}: {a} to {b}: {got}, not {want}"
                        );
                    };
                    let (within, after) = if gap { (4.0, 16.0) } else { (8.0, 8.0) };
                    apart("step", "pic0", 8.0);
                    for i in 0..3 {
                        apart(&format!("pic{i}"), &format!("cap{i}"), within);
                    }
                    apart("cap0", "pic1", after);
                    apart("cap1", "pic2", after);
                    apart("cap2", "end", after);
                    // The page as before (no gap) is kept for one size, to compare.
                    if gap || (at == 100 && shape.is_empty()) {
                        let before = if gap { "" } else { "-without" };
                        let name = format!("tg-{at}-{tag}{shape}{before}.png");
                        save_png(&name, size.0, size.1, rgba);
                    }
                }
            }
        }
    }
}
