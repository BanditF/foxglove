// SPDX-License-Identifier: MIT
//! Pictures in a Workbench conversation (#1848 row 3, PR 1) as `hideout-workbench` builds the
//! page (`hideout-panels/tests/vectors/workbench-reply-pictures.json`, written by that crate's
//! `tests/reply_pictures.rs`): a picture Claude looked at in a step, a picture in a reply, the
//! page before the picture is made, a black and a white mark on a clear background, the lines for
//! pictures that cannot be shown, ten pictures in one reply, and linked picture files (one shown,
//! the others with their lines and Show file). Through the real frame code with a mock
//! feed, window-free; the review pictures at 100% and 150% in both themes, and in a narrow
//! window, go to `HIDEOUT_REVIEW_DIR` (files `rp-*.png`).
//!
//! What must hold: every page says what it carries; each picture is drawn from its asset
//! (its colour is on the screen, at the place the Image node says) and the Image's accessible
//! name is its caption, word for word; no picture is left saying "Loading picture" or "didn't
//! arrive"; stacked pictures each have their own caption close under them (contract 1.53).

use super::*;
use eframe::egui::accesskit::Role;
use hideout_contract::messages::UiAssetPut;

/// Room for a whole page, so that nothing is left out for being scrolled away.
const TALL: (u32, u32) = (1280, 3000);
/// The review pictures' window.
const REVIEW: (u32, u32) = (1100, 820);
/// A narrow window: the page beside no room for the column.
const NARROW: (u32, u32) = (520, 820);
/// A column narrower than the 360 px a picture may be.
const TINY: (u32, u32) = (300, 820);

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-reply-pictures.json"
    ))
    .unwrap()
}

fn names() -> Vec<String> {
    vectors()["pages"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

/// The manifest the hub holds for the Workbench's page here: the hub the real `module.toml`
/// declares (1.19, #2076), under this test's module id. A page with no manifest known keeps the
/// layout rule for its cards.
fn manifest() -> hideout_contract::module::Module {
    let real = hideout_contract::module::Module::parse(
        include_str!("../../hideout-workbench/module.toml"),
        &Default::default(),
    )
    .unwrap();
    let text = format!(
        "id = \"{M}\"\nname = \"Workbench\"\nversion = \"1.0.0\"\nkind = \"service\"\n\
         family = \"vulpes\"\nhub = \"{}\"\nrun = [\"workbench.exe\"]\n",
        real.hub
    );
    hideout_contract::module::Module::parse(&text, &Default::default()).unwrap()
}

/// A hub of `size` with page `name` as the Workbench's page, its pictures' assets put, on
/// screen.
fn shown(name: &str, size: (u32, u32)) -> Bench {
    shown_held(name, size, true)
}

/// [`shown`], with the Workbench's manifest known to the hub or not.
fn shown_held(name: &str, size: (u32, u32), held: bool) -> Bench {
    let mut v = vectors();
    v["reply"] = json!({"panel": "none", "text": ""});
    v["own_page"] = v["pages"][name]["tree"].clone();
    let mut b = Bench::with(temp_dir(&format!("wbrp-{name}")), v);
    b.size = size;
    b.register("own_page");
    if held {
        b.hub.panels.set_manifest(manifest());
        b.hub
            .panels
            .set_fact(&format!("module.{M}.state"), json!("running"));
    }
    let assets = b.v["assets"].as_object().unwrap().clone();
    for (n, (hash, a)) in assets.into_iter().enumerate() {
        b.router.push(Inbound::AssetPut {
            call: 100 + n as u64,
            module: M.into(),
            asset: UiAssetPut {
                hash,
                mime: words(&a, "mime").to_string(),
                data: words(&a, "data").to_string(),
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

fn images(node: &Value, out: &mut Vec<String>) {
    if node["type"] == "image" {
        out.extend(node["props"]["label"].as_str().map(str::to_string));
    }
    for child in node["children"].as_array().into_iter().flatten() {
        images(child, out);
    }
}

/// The accessible names of the Image nodes on screen.
fn image_names(b: &Bench) -> Vec<String> {
    b.out
        .platform_output
        .accesskit_update
        .iter()
        .flat_map(|u| u.nodes.iter())
        .filter(|(_, n)| n.role() == Role::Image)
        .filter_map(|(_, n)| n.label().map(str::to_string))
        .collect()
}

#[test]
fn the_picture_pages_are_taken_and_each_picture_is_named_by_its_caption() {
    let pages = names();
    assert_eq!(pages.len(), 10, "{pages:?}");
    for name in pages {
        let b = shown(&name, TALL);
        assert!(!b.says("Needs a newer Hideout"), "{name}: {:?}", b.said());
        let tree = b.v["pages"][&name]["tree"].clone();
        let mut texts = Vec::new();
        must_say(&tree, &mut texts);
        assert!(!texts.is_empty(), "{name}");
        for text in texts {
            assert!(b.says(&text), "{name}: {text:?} not in {:?}", b.said());
        }
        let mut want = Vec::new();
        images(&tree, &mut want);
        let mut got = image_names(&b);
        want.sort();
        got.sort();
        assert_eq!(
            got, want,
            "{name}: the Image nodes are named by their captions"
        );
        // The caption is on the page as words too, once beside each picture.
        for caption in &want {
            assert!(
                b.said().iter().filter(|s| *s == caption).count() >= 2,
                "{name}: {caption:?}"
            );
        }
        for bad in [
            "Loading picture",
            "didn't arrive",
            "Couldn't show this picture",
        ] {
            assert!(!b.says(bad), "{name}: {bad:?} in {:?}", b.said());
        }
    }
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
        .unwrap_or_else(|| panic!("no Image {label:?}: {:?}", image_names(b)));
    egui::Rect::from_min_max(
        egui::pos2(r.x0 as f32, r.y0 as f32),
        egui::pos2(r.x1 as f32, r.y1 as f32),
    )
}

#[test]
fn the_picture_is_drawn_from_its_asset_at_the_place_its_image_says() {
    for (ppp, theme) in [
        (1.0, ThemeChoice::Dark),
        (1.0, ThemeChoice::Light),
        (1.5, ThemeChoice::Dark),
    ] {
        let mut b = shown("step", REVIEW);
        let label = "Picture Claude looked at, 160 by 100";
        let at = bounds_of(&b, label);
        // The picture is drawn at its own size, its shape kept: 160 by 100.
        assert!((at.width() / at.height() - 1.6).abs() < 0.02, "{at:?}");
        assert!((at.width() - 160.0).abs() < 2.0, "{at:?}");
        let size = REVIEW;
        let (w, h) = (scaled(size.0, ppp), scaled(size.1, ppp));
        let draw = |c: &egui::Context| b.hub.frame(c);
        let mut settled = vec![Vec::new(); 60];
        settled.truncate(60);
        let Some(rgba) = rasterise_scaled(theme, ppp, (w, h), settled, draw) else {
            eprintln!("no system font; render test skipped");
            return;
        };
        // The centre texel of the picture is the colour of fox.png.
        let c = at.center();
        let (x, y) = ((c.x * ppp) as usize, (c.y * ppp) as usize);
        let px = &rgba[(y * w as usize + x) * 4..][..4];
        for (got, want) in px.iter().zip([230u8, 80, 40]) {
            assert!(
                got.abs_diff(want) <= 6,
                "{px:?} at {x},{y} ({ppp}) {theme:?}"
            );
        }
    }
}

#[test]
fn a_clear_picture_reads_on_either_page() {
    let label = "Picture from Claude, 120 by 120";
    let paper = [0xfa, 0xf8, 0xf6];
    let ink = [0x17, 0x15, 0x14];
    // Each page: the mark's colour, and what must be behind it on the dark and light theme.
    // A black mark gets a light plate on dark, a white one a dark plate on light.
    let cases = [
        ("clear", [0u8; 3], paper, paper),
        ("clear-white", [255; 3], ink, ink),
    ];
    for (page, mark, behind_dark, behind_light) in cases {
        for ppp in [1.0, 1.5] {
            for (theme, behind, bg) in [
                (ThemeChoice::Dark, behind_dark, ink),
                (ThemeChoice::Light, behind_light, paper),
            ] {
                let what = format!("{page} {ppp} {theme:?}");
                let mut b = shown(page, REVIEW);
                // The shell's fonts and metrics, as the rasteriser lays the page out, so the
                // bounds are where the texels are.
                install_fonts(&b.ctx);
                set_theme(&b.ctx, theme);
                b.frames();
                b.frames();
                let at = bounds_of(&b, label);
                let (w, h) = (scaled(REVIEW.0, ppp), scaled(REVIEW.1, ppp));
                let draw = |c: &egui::Context| b.hub.frame(c);
                let settled = vec![Vec::new(); 60];
                let Some(rgba) = rasterise_scaled(theme, ppp, (w, h), settled, draw) else {
                    eprintln!("no system font; render test skipped");
                    return;
                };
                let px = |p: egui::Pos2| -> [u8; 3] {
                    let (x, y) = ((p.x * ppp) as usize, (p.y * ppp) as usize);
                    let i = (y * w as usize + x) * 4;
                    [rgba[i], rgba[i + 1], rgba[i + 2]]
                };
                let near = |got: [u8; 3], want: [u8; 3], where_: &str| {
                    let near = got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 6);
                    assert!(near, "{what} {where_}: {got:?}, want {want:?}");
                };
                near(px(at.left_center() - egui::vec2(6.0, 0.0)), bg, "the page");
                // 3 px inside a corner, where the picture itself is clear.
                let corner = px(at.left_top() + egui::vec2(3.0, 3.0));
                near(corner, behind, "the corner");
                let centre = px(at.center());
                near(centre, mark, "the mark");
                let rgb = |c: [u8; 3]| crate::theme::Rgb(c[0], c[1], c[2]);
                let ratio = crate::theme::contrast(rgb(centre), rgb(corner));
                assert!(ratio >= 3.0, "{what}: {ratio}");
            }
        }
    }
}

/// The bounds of every node of `role` that reads `text`, top first, in points.
fn rects_of(b: &Bench, role: Role, text: &str) -> Vec<egui::Rect> {
    let mut out: Vec<egui::Rect> = b
        .out
        .platform_output
        .accesskit_update
        .iter()
        .flat_map(|u| u.nodes.iter())
        .filter(|(_, n)| n.role() == role && n.label().or(n.value()) == Some(text))
        .filter_map(|(_, n)| n.bounds())
        .map(|r| {
            egui::Rect::from_min_max(
                egui::pos2(r.x0 as f32, r.y0 as f32),
                egui::pos2(r.x1 as f32, r.y1 as f32),
            )
        })
        .collect();
    out.sort_by(|a, b| a.top().total_cmp(&b.top()));
    out
}

#[test]
fn stacked_captions_sit_by_their_own_picture() {
    let caption = "Picture from Claude, 160 by 100";
    for ppp in [1.0, 1.5] {
        let mut b = shown("more", TALL);
        b.ctx.set_pixels_per_point(ppp);
        b.frames();
        b.frames();
        let pictures = rects_of(&b, Role::Image, caption);
        let captions = rects_of(&b, Role::Label, caption);
        let buttons = rects_of(&b, Role::Button, "Save a copy");
        assert_eq!((pictures.len(), captions.len()), (8, 8), "{ppp}");
        assert_eq!(buttons.len(), 8, "{ppp}");
        for k in 0..8 {
            let own = captions[k].top() - pictures[k].bottom();
            assert!(
                (own - 4.0).abs() <= 1.0,
                "picture {k} to its caption: {own} ({ppp})"
            );
            let under = buttons[k].top() - captions[k].bottom();
            assert!(
                (under - 4.0).abs() <= 1.0,
                "caption {k} to its button: {under} ({ppp})"
            );
            if let Some(next) = pictures.get(k + 1) {
                let apart = next.top() - buttons[k].bottom();
                assert!(
                    (apart - 16.0).abs() <= 1.0,
                    "after button {k}: {apart} ({ppp})"
                );
            }
        }
    }
}

/// A picture's buttons don't make it a card that asks: the page stays at its end.
#[test]
fn pictures_with_buttons_leave_the_page_at_its_end() {
    // "linked" has a refused picture's line with Show file under it.
    // With the hub's copy of the manifest (hub 1.19) and with none known (the layout rule, as for
    // an older installed copy): the picture's buttons stand in a column of their own.
    for held in [true, false] {
        for page in ["more", "saved", "step", "reply", "linked"] {
            let b = shown_held(page, REVIEW, held);
            assert!(
                !b.says("Jump to latest"),
                "{page} held {held}: {:?}",
                b.said()
            );
        }
    }
}

/// The pictures of `b` in `name` at 100% and 150% in both themes.
fn draw(name: &str, page: &str, size: (u32, u32)) -> bool {
    let mut b = shown(page, size);
    b.size = size;
    draw_for_review(name, &mut b)
}

#[test]
fn renders_the_pictures_for_review() {
    for page in names() {
        if !draw(&format!("rp-{page}"), &page, REVIEW) {
            return;
        }
    }
    // A narrow window: the column of the page shrinks, the caption wraps.
    for page in [
        "step", "reply", "refused", "more", "first", "linked", "saved",
    ] {
        if !draw(&format!("rp-narrow-{page}"), page, NARROW) {
            return;
        }
    }
    for page in ["reply", "refused", "linked", "saved"] {
        if !draw(&format!("rp-tiny-{page}"), page, TINY) {
            return;
        }
    }
}
