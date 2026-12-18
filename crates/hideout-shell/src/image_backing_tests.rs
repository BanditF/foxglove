// SPDX-License-Identifier: MIT
//! The plate behind see-through pictures (#2063) on the screen: four captioned pictures as a
//! Workbench page (a black and a white mark on clear, an opaque one, an opaque one with clear
//! rounded corners) through the real frame code with the shell's themes, window-free. The
//! texels at each picture's corners and centre are checked at 100% and 150% in both themes;
//! the review pictures go to `HIDEOUT_REVIEW_DIR` (files `ib-*.png`).

use super::*;
use eframe::egui::accesskit::Role;
use hideout_contract::messages::UiAssetPut;

const REVIEW: (u32, u32) = (900, 1300);
/// Too narrow for a 240 px picture: it shrinks, and its plate with it.
const NARROW: (u32, u32) = (300, 1300);

type Rgb8 = [u8; 3];
const BLACK: Rgb8 = [0, 0, 0];
const WHITE: Rgb8 = [255, 255, 255];
const FOX: Rgb8 = [230, 80, 40];
const SHOT: Rgb8 = [60, 110, 180];
const PAPER: Rgb8 = [0xfa, 0xf8, 0xf6];
const INK: Rgb8 = [0x17, 0x15, 0x14];

/// Each picture: its caption, its colour, and the plate it needs on the dark and light theme.
const PICTURES: [(&str, Rgb8, Option<Rgb8>, Option<Rgb8>); 4] = [
    ("Black on clear", BLACK, Some(PAPER), None),
    ("White on clear", WHITE, None, Some(INK)),
    ("Fox, opaque", FOX, None, None),
    ("Screenshot, clear corners", SHOT, None, None),
];

/// Picture `i`, 240 by 240: a middle square of its colour on clear, or filled with it, or
/// filled but for corners rounded at 24 px.
fn picture(i: usize) -> String {
    let [r, g, b] = PICTURES[i].1;
    let img = image::RgbaImage::from_fn(240, 240, |x, y| {
        let is = match i {
            0 | 1 => (60..180).contains(&x) && (60..180).contains(&y),
            2 => true,
            _ => {
                let near = |v: u32| (24 - v.min(239 - v).min(24)) as i32;
                near(x).pow(2) + near(y).pow(2) <= 576
            }
        };
        image::Rgba(if is { [r, g, b, 255] } else { [0, 0, 0, 0] })
    });
    let mut png = std::io::Cursor::new(Vec::new());
    img.write_to(&mut png, image::ImageFormat::Png).unwrap();
    base64(&png.into_inner())
}

/// Standard base64 with padding (the shell has no base64 crate).
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = c
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= c.len() {
                out.push(ABC[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn hash(i: usize) -> String {
    format!("{i}").repeat(64)
}

/// A hub of `size` with the four pictures as the Workbench's page, decoded and on screen.
fn shown(tag: &str, size: (u32, u32)) -> Bench {
    let children: Vec<Value> = PICTURES
        .iter()
        .enumerate()
        .map(|(i, p)| {
            json!({"type": "column", "id": format!("p{i}"), "children": [
                {"type": "image", "id": format!("i{i}"),
                 "props": {"hash": hash(i), "label": p.0}},
                {"type": "label", "id": format!("c{i}"), "props": {"text": p.0}}]})
        })
        .collect();
    let v = json!({"reply": {"panel": "none", "text": ""},
        "own_page": {"type": "column", "id": "workbench", "children": children}});
    let mut b = Bench::with(temp_dir(&format!("wbib-{tag}")), v);
    // The shell's own fonts and metrics, as the rasteriser lays the page out, so the bounds
    // are where the texels are.
    install_fonts(&b.ctx);
    set_theme(&b.ctx, ThemeChoice::Dark);
    b.size = size;
    b.register("own_page");
    for i in 0..PICTURES.len() {
        b.router.push(Inbound::AssetPut {
            call: 100 + i as u64,
            module: M.into(),
            asset: UiAssetPut {
                hash: hash(i),
                mime: "image/png".into(),
                data: picture(i),
            },
        });
    }
    b.frames();
    b.hub.open(TabId::panel(M, PAGE));
    // A decode a frame: the pictures come in over a few.
    for _ in 0..4 {
        b.frames();
    }
    b
}

/// The bounds of the Image node named `label`, in points.
fn bounds_of(b: &Bench, label: &str) -> egui::Rect {
    let r = b
        .out
        .platform_output
        .accesskit_update
        .iter()
        .flat_map(|u| u.nodes.iter())
        .find(|(_, n)| n.role() == Role::Image && n.label() == Some(label))
        .and_then(|(_, n)| n.bounds())
        .unwrap_or_else(|| panic!("no Image {label:?}: {:?}", b.said()));
    egui::Rect::from_min_max(
        egui::pos2(r.x0 as f32, r.y0 as f32),
        egui::pos2(r.x1 as f32, r.y1 as f32),
    )
}

/// The window's texels at `ppp`, once the pictures are in.
fn texels(b: &mut Bench, theme: ThemeChoice, ppp: f32) -> Option<(u32, u32, Vec<u8>)> {
    let (w, h) = (scaled(b.size.0, ppp), scaled(b.size.1, ppp));
    let draw = |c: &egui::Context| b.hub.frame(c);
    let rgba = rasterise_scaled(theme, ppp, (w, h), vec![Vec::new(); 8], draw)?;
    Some((w, h, rgba))
}

fn assert_near(got: &[u8], want: &[u8], what: &str) {
    let near = got.iter().zip(want).all(|(g, w)| g.abs_diff(*w) <= 6);
    assert!(near, "{what}: {got:?}, want {want:?}");
}

#[test]
fn a_see_through_picture_reads_at_its_corners_on_either_page() {
    for (size, ppp) in [(REVIEW, 1.0), (REVIEW, 1.5), (NARROW, 1.0), (NARROW, 1.5)] {
        for (theme, dark) in [(ThemeChoice::Dark, true), (ThemeChoice::Light, false)] {
            let mut b = shown(&format!("px-{}-{}-{dark}", size.0, ppp), size);
            let at: Vec<egui::Rect> = PICTURES.iter().map(|p| bounds_of(&b, p.0)).collect();
            let Some((w, _, rgba)) = texels(&mut b, theme, ppp) else {
                eprintln!("no system font; render test skipped");
                return;
            };
            let px = |p: egui::Pos2| {
                let (x, y) = ((p.x * ppp) as usize, (p.y * ppp) as usize);
                &rgba[(y * w as usize + x) * 4..][..3]
            };
            for (p, r) in PICTURES.iter().zip(at) {
                assert_eq!(r.width() < 239.0, size == NARROW, "{}: {r:?}", p.0);
                let what = format!("{} {theme_dark} {ppp} {}", p.0, size.0, theme_dark = dark);
                let page = px(egui::pos2(r.left() - 6.0, r.center().y)).to_vec();
                assert_near(&page, if dark { &INK } else { &PAPER }, &what);
                let plate = if dark { p.2 } else { p.3 };
                // Four corners, 3 px in. The rounded picture's own corners are clear there.
                let corners = [
                    r.left_top() + egui::vec2(3.0, 3.0),
                    r.right_top() + egui::vec2(-3.0, 3.0),
                    r.left_bottom() + egui::vec2(3.0, -3.0),
                    r.right_bottom() + egui::vec2(-3.0, -3.0),
                ];
                for c in corners {
                    let want = match (plate, p.1) {
                        (Some(plate), _) => plate.to_vec(),
                        (None, FOX) => FOX.to_vec(),
                        (None, _) => page.clone(),
                    };
                    assert_near(px(c), &want, &what);
                }
                assert_near(px(r.center()), &p.1, &what);
            }
        }
    }
}

#[test]
fn renders_the_backed_pictures_for_review() {
    let mut b = shown("review", REVIEW);
    if !draw_for_review("ib", &mut b) {
        return;
    }
    let mut b = shown("review-narrow", NARROW);
    for (ppp, percent) in [(1.0, 100), (1.5, 150)] {
        let Some((w, h, rgba)) = texels(&mut b, ThemeChoice::Dark, ppp) else {
            return;
        };
        save_png(&format!("ib-narrow-{percent}-dark.png"), w, h, rgba);
    }
    // The larger view of the black mark, opened by a click.
    let mut b = shown("review-enlarged", REVIEW);
    let at = bounds_of(&b, PICTURES[0].0).center();
    let press = |pressed| Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    // The pictures come in, the click, then the view fades in.
    let mut events = vec![Vec::new(); 8];
    events.push(vec![Event::PointerMoved(at), press(true)]);
    events.push(vec![press(false)]);
    events.resize(60, Vec::new());
    let (w, h) = REVIEW;
    let draw = |c: &egui::Context| b.hub.frame(c);
    let Some(rgba) = rasterise_scaled(ThemeChoice::Dark, 1.0, (w, h), events, draw) else {
        return;
    };
    // Its plate beside the mark, and the mark, both about the window's middle.
    let px = |x: u32, y: u32| &rgba[((y * w + x) * 4) as usize..][..3];
    assert_near(px(w / 2 - 200, h / 2 + 18), &PAPER, "the large plate");
    assert_near(px(w / 2, h / 2 + 18), &BLACK, "the large mark");
    save_png("ib-enlarged-100-dark.png", w, h, rgba);
}
