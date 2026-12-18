// SPDX-License-Identifier: MIT
//! The headless rasteriser of the Hideout hub's render tests: egui's tessellated meshes into an
//! opaque RGBA image (premultiplied blending, nearest texel). Test support only. It is a crate of
//! its own so that the test profile can build the per-pixel loop optimised (root Cargo.toml): at
//! opt-level 0 the hub's render tests ran for many minutes (#2093).

use epaint::{ClippedPrimitive, ColorImage, TextureId};
use std::collections::HashMap;

/// Paints `prims` (in points, at `scale` pixels per point) over black into `w` x `h` pixels.
pub fn paint(
    prims: Vec<ClippedPrimitive>,
    textures: &HashMap<TextureId, ColorImage>,
    scale: f32,
    (w, h): (u32, u32),
) -> Vec<u8> {
    let mut px = vec![[0f32; 4]; (w * h) as usize];
    for prim in prims {
        let epaint::Primitive::Mesh(mut mesh) = prim.primitive else {
            continue;
        };
        let Some(tex) = textures.get(&mesh.texture_id) else {
            continue;
        };
        // Shapes are in points; the image is in pixels.
        let clip = prim.clip_rect * scale;
        for v in &mut mesh.vertices {
            v.pos = (v.pos.to_vec2() * scale).to_pos2();
        }
        for tri in mesh.indices.chunks(3) {
            let v = [
                &mesh.vertices[tri[0] as usize],
                &mesh.vertices[tri[1] as usize],
                &mesh.vertices[tri[2] as usize],
            ];
            let (minx, maxx) = (
                v.iter()
                    .map(|v| v.pos.x)
                    .fold(f32::MAX, f32::min)
                    .max(clip.left())
                    .max(0.0),
                v.iter()
                    .map(|v| v.pos.x)
                    .fold(f32::MIN, f32::max)
                    .min(clip.right())
                    .min(w as f32),
            );
            let (miny, maxy) = (
                v.iter()
                    .map(|v| v.pos.y)
                    .fold(f32::MAX, f32::min)
                    .max(clip.top())
                    .max(0.0),
                v.iter()
                    .map(|v| v.pos.y)
                    .fold(f32::MIN, f32::max)
                    .min(clip.bottom())
                    .min(h as f32),
            );
            let area = (v[1].pos.x - v[0].pos.x) * (v[2].pos.y - v[0].pos.y)
                - (v[2].pos.x - v[0].pos.x) * (v[1].pos.y - v[0].pos.y);
            if area.abs() < 1e-6 {
                continue;
            }
            let mut y = miny.floor();
            while y < maxy {
                let mut x = minx.floor();
                while x < maxx {
                    let (cx, cy) = (x + 0.5, y + 0.5);
                    let e = |a: &epaint::Vertex, b: &epaint::Vertex| {
                        (b.pos.x - a.pos.x) * (cy - a.pos.y) - (cx - a.pos.x) * (b.pos.y - a.pos.y)
                    };
                    let (w0, w1, w2) = (
                        e(v[1], v[2]) / area,
                        e(v[2], v[0]) / area,
                        e(v[0], v[1]) / area,
                    );
                    if w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0 && cx >= clip.left() && cy >= clip.top()
                    {
                        let u = w0 * v[0].uv.x + w1 * v[1].uv.x + w2 * v[2].uv.x;
                        let vv = w0 * v[0].uv.y + w1 * v[1].uv.y + w2 * v[2].uv.y;
                        let tx = ((u * tex.size[0] as f32) as usize).min(tex.size[0] - 1);
                        let ty = ((vv * tex.size[1] as f32) as usize).min(tex.size[1] - 1);
                        let t = tex.pixels[ty * tex.size[0] + tx].to_array();
                        let mut src = [0f32; 4];
                        for k in 0..4 {
                            let vc = w0 * v[0].color[k] as f32
                                + w1 * v[1].color[k] as f32
                                + w2 * v[2].color[k] as f32;
                            src[k] = vc / 255.0 * t[k] as f32 / 255.0;
                        }
                        let d = &mut px[(y as u32 * w + x as u32) as usize];
                        for k in 0..4 {
                            d[k] = src[k] + d[k] * (1.0 - src[3]);
                        }
                    }
                    x += 1.0;
                }
                y += 1.0;
            }
        }
    }
    px.iter()
        .flat_map(|p| {
            [
                (p[0] * 255.0).round().clamp(0.0, 255.0) as u8,
                (p[1] * 255.0).round().clamp(0.0, 255.0) as u8,
                (p[2] * 255.0).round().clamp(0.0, 255.0) as u8,
                255,
            ]
        })
        .collect()
}
