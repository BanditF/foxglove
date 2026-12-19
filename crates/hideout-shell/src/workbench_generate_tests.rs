// SPDX-License-Identifier: MIT
//! Pictures and videos in the Workbench (G5a) as `hideout-workbench` builds them
//! (`hideout-panels/tests/vectors/workbench-generate.json`, written by that crate's
//! `tests/generate.rs` with fake jobs and real small pictures): the Workbench page's section in
//! each state, the list's group with its marks, a job's page (picture, video, the question under
//! Delete, a picture that can't be shown, a file that is gone) and a row's Delete. Through the
//! real frame code with a mock feed, window-free; the review pictures at 100% and 150% in both
//! themes, and two narrow cases at 100%, go to `HIDEOUT_REVIEW_DIR` (files `g5-*.png`).
//!
//! What must hold: every page and list is taken and says what it carries; each button's
//! accessible name is its visible words; a picture is drawn from its asset and named by its
//! label; a row's Delete opens the hub's confirm with the app's question.

use super::*;
use eframe::egui::accesskit::{Action as Ak, ActionRequest, NodeId, Role};
use hideout_contract::messages::UiAssetPut;

const APP: &str = "hideout.workbench";
const TALL: (u32, u32) = (1280, 4000);
const REVIEW: (u32, u32) = (1100, 1000);
const NARROW: (u32, u32) = (730, 1700);

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../hideout-panels/tests/vectors/workbench-generate.json"
    ))
    .unwrap()
}

fn shown(name: &str, own: &str, list: &str, size: (u32, u32)) -> Bench {
    let mut b = Bench::with(temp_dir(&format!("wbgen-{name}")), vectors());
    b.size = size;
    let params = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": PAGE, "slot": "page", "title": "Workbench", "icon": "chat",
         "tree": b.v["own"][own]}]}))
    .unwrap();
    b.router.push(Inbound::Register {
        call: 1,
        module: APP.into(),
        name: "Workbench".into(),
        declared: None,
        actions: None,
        params,
    });
    b.frames();
    let assets = b.v["assets"].as_object().unwrap().clone();
    for (n, (hash, a)) in assets.into_iter().enumerate() {
        b.router.push(Inbound::AssetPut {
            call: 100 + n as u64,
            module: APP.into(),
            asset: UiAssetPut {
                hash,
                mime: words(&a, "mime").to_string(),
                data: words(&a, "data").to_string(),
            },
        });
    }
    let list: UiChildren = serde_json::from_value(b.v["lists"][list].clone()).unwrap();
    b.router.push(Inbound::Children {
        module: APP.into(),
        list,
    });
    b.frames();
    b.hub.open(TabId::panel(APP, PAGE));
    // The pictures are decoded a few a frame.
    for _ in 0..6 {
        b.frames();
    }
    b
}

fn open(b: &mut Bench, name: &str) {
    let page = b.v["pages"][name].clone();
    let panel = format!("{PAGE}.{}", words(&page, "child"));
    b.hub.open(TabId::panel(APP, panel.clone()));
    b.frames();
    let seq = b
        .router
        .take()
        .into_iter()
        .find_map(|o| match o {
            Outbound::ChildOpen(c) if c.params.panel == panel => Some(c.seq),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{name}: the page is not asked for"));
    b.router.push(Inbound::ChildOpened {
        module: APP.into(),
        seq,
        result: Ok(ChildOpened {
            child: None,
            title: words(&page, "title").to_string(),
            tree: page["tree"].clone(),
        }),
    });
    for _ in 0..6 {
        b.frames();
    }
}

fn named(node: &Value, out: &mut Vec<String>) {
    if node["type"] == "button" || node["type"] == "image" {
        out.extend(node["props"]["label"].as_str().map(str::to_string));
    }
    for child in node["children"].as_array().into_iter().flatten() {
        named(child, out);
    }
}

fn says_all(b: &Bench, what: &str, tree: &Value) {
    let mut texts = Vec::new();
    must_say(tree, &mut texts);
    assert!(!texts.is_empty(), "{what}");
    for text in texts {
        assert!(b.says(&text), "{what}: {text:?} not in {:?}", b.said());
    }
    let mut names = Vec::new();
    named(tree, &mut names);
    for w in names {
        assert!(b.said().contains(&w), "{what}: {w:?} in {:?}", b.said());
    }
}

impl Bench {
    fn gen_role_node(&self, role: Role, label: &str) -> NodeId {
        let update = self.out.platform_output.accesskit_update.as_ref().unwrap();
        update
            .nodes
            .iter()
            .find(|(_, n)| n.role() == role && n.label() == Some(label))
            .map(|(id, _)| *id)
            .unwrap_or_else(|| panic!("no {role:?} {label:?}: {:?}", self.said()))
    }

    fn gen_press(&mut self, action: Ak, target: NodeId) {
        let events = vec![Event::AccessKitActionRequest(ActionRequest {
            action,
            target,
            data: None,
        })];
        let input = input(self.size.0 as f32, self.size.1 as f32, events);
        self.out = self.ctx.run(input, |c| self.hub.frame(c));
        self.frames();
    }

    /// The keyboard on the row `label`, then its Delete (named by `title`) pressed.
    fn gen_ask_delete(&mut self, label: &str, title: &str) {
        let row = self.gen_role_node(Role::ListItem, label);
        self.gen_press(Ak::Focus, row);
        let trash = self.gen_role_node(Role::Button, &format!("Delete {title}"));
        self.gen_press(Ak::Click, trash);
    }
}

/// (own page, list) of each Workbench page case.
const PAGES: [(&str, &str, &str); 9] = [
    ("g5-wb-not-set-up", "page_not_set_up", "list_not_set_up"),
    ("g5-wb-empty", "page_empty", "list_empty"),
    ("g5-wb-gallery", "page_gallery", "list_gallery"),
    ("g5-wb-gallery-more", "page_gallery_more", "list_gallery"),
    (
        "g5-wb-gallery-videos",
        "page_gallery_videos",
        "list_gallery",
    ),
    (
        "g5-wb-gallery-none-of-kind",
        "page_gallery_none_of_kind",
        "list_gallery",
    ),
    ("g5-wb-making", "page_making", "list_making"),
    ("g5-wb-waiting", "page_waiting", "list_waiting"),
    ("g5-list-marks", "page_marks", "list_marks"),
];

const JOBS: [(&str, &str); 5] = [
    ("g5-job-done-picture", "job_done_picture"),
    ("g5-job-done-video", "job_done_video"),
    ("g5-job-delete-confirm", "job_delete_confirm"),
    ("g5-job-unshown", "job_unshown"),
    ("g5-job-file-missing", "job_file_missing"),
];

#[test]
fn the_workbench_page_and_lists_are_taken_and_say_what_they_carry() {
    for (file, own, list) in PAGES {
        let b = shown(file, own, list, TALL);
        assert!(!b.says("Needs a newer Hideout"), "{file}: {:?}", b.said());
        let tree = b.v["own"][own].clone();
        says_all(&b, file, &tree);
        for group in b.v["lists"][list]["groups"].as_array().unwrap() {
            assert!(b.says(words(group, "title")), "{file}: {:?}", b.said());
            if let Some(note) = group["note"].as_str() {
                assert!(b.says(note), "{file}: {note:?} in {:?}", b.said());
            }
            for row in group["rows"].as_array().unwrap() {
                let name = match row["said"].as_str() {
                    Some(said) => format!("{}, {said}", words(row, "title")),
                    None => words(row, "title").to_string(),
                };
                assert!(b.said().contains(&name), "{name:?}: {:?}", b.said());
            }
        }
    }
}

#[test]
fn the_gallery_draws_its_pictures_from_their_assets() {
    let b = shown("pictures", "page_gallery", "list_gallery", TALL);
    assert!(!b.says("Loading picture"), "{:?}", b.said());
    assert!(!b.says("didn't arrive"), "{:?}", b.said());
    assert!(!b.says("Couldn't show this picture"), "{:?}", b.said());
    let mut labels = Vec::new();
    named(&b.v["own"]["page_gallery"], &mut labels);
    assert!(labels.iter().any(|l| l == "A red fox at dawn"));
}

#[test]
fn the_job_pages_are_taken_with_their_pictures() {
    for (file, name) in JOBS {
        let mut b = shown(file, "page_pages", "list_pages", TALL);
        open(&mut b, name);
        assert!(!b.says("Needs a newer Hideout"), "{name}: {:?}", b.said());
        let tree = b.v["pages"][name]["tree"].clone();
        says_all(&b, name, &tree);
        assert!(!b.says("Loading picture"), "{name}: {:?}", b.said());
        assert!(!b.says("didn't arrive"), "{name}: {:?}", b.said());
    }
}

fn row_of(b: &Bench, list: &str, title: &str) -> (String, String) {
    let group = b.v["lists"][list]["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == "gen")
        .unwrap()
        .clone();
    let row = group["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["title"] == title)
        .unwrap()
        .clone();
    let label = match row["said"].as_str() {
        Some(said) => format!("{title}, {said}"),
        None => title.to_string(),
    };
    (label, words(&row["action"], "ask").to_string())
}

#[test]
fn a_rows_delete_opens_the_hubs_confirm_with_the_apps_words() {
    for (list, title) in [
        ("list_rows", "A red fox at dawn"),
        ("list_rows", "A kite over the dunes"),
    ] {
        let mut b = shown("confirm", "page_rows", list, TALL);
        let (label, ask) = row_of(&b, list, title);
        b.gen_ask_delete(&label, title);
        assert!(b.says(&ask), "{ask:?} not in {:?}", b.said());
        assert!(b.said().iter().any(|l| l == "Delete forever"));
        assert!(b.said().iter().any(|l| l == "Cancel"));
    }
}

fn draw_narrow(name: &str, b: &mut Bench) -> bool {
    for (theme, tag) in [(ThemeChoice::Dark, "dark"), (ThemeChoice::Light, "light")] {
        let settled = vec![Vec::new(); 60];
        let size = b.size;
        let draw = |c: &egui::Context| b.hub.frame(c);
        let (w, h) = (scaled(size.0, 1.0), scaled(size.1, 1.0));
        let Some(rgba) = rasterise_scaled(theme, 1.0, (w, h), settled, draw) else {
            eprintln!("no system font; render test skipped");
            return false;
        };
        save_png(&format!("{name}-100-{tag}.png"), w, h, rgba);
    }
    true
}

impl Bench {
    /// One key, pressed and settled.
    fn gen_key(&mut self, key: egui::Key) {
        let event = Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        let input = input(self.size.0 as f32, self.size.1 as f32, vec![event]);
        self.out = self.ctx.run(input, |c| self.hub.frame(c));
        self.frames();
    }

    fn gen_focused(&self) -> (Role, String) {
        let update = self.out.platform_output.accesskit_update.as_ref().unwrap();
        let node = update.nodes.iter().find(|(id, _)| *id == update.focus);
        let (_, node) = node.expect("the focus is on a node");
        (node.role(), node.label().unwrap_or_default().to_string())
    }

    /// `label`'s Show more pressed from the keyboard, then the app's next page, `next`. The
    /// page comes as a new registration: the focus lasts because the node ids don't change.
    fn gen_show_more(&mut self, label: &str, next: &str) {
        let more = self.gen_role_node(Role::Button, label);
        self.gen_press(Ak::Focus, more);
        assert_eq!(self.gen_focused().1, label);
        self.gen_key(egui::Key::Enter);
        let params = serde_json::from_value(json!({"instance": "i1", "panels": [
            {"id": PAGE, "slot": "page", "title": "Workbench", "icon": "chat",
             "tree": self.v["own"][next]}]}))
        .unwrap();
        self.router.push(Inbound::Register {
            call: 2,
            module: APP.into(),
            name: "Workbench".into(),
            declared: None,
            actions: None,
            params,
        });
        for _ in 0..6 {
            self.frames();
        }
    }
}

/// (#1875) An earlier Show more stays, and keeps the keyboard.
#[test]
fn an_earlier_show_more_keeps_the_focus() {
    let mut b = shown("showmore-early", "page_gallery_long", "list_gallery", TALL);
    assert!(b.said().iter().any(|l| l == "Showing 24 of 60."));
    b.gen_show_more("Show 24 more", "page_gallery_long_more");
    assert!(b.said().iter().any(|l| l == "Showing 48 of 60."));
    assert_eq!(b.gen_focused(), (Role::Button, "Show 12 more".to_string()));
}

/// (#1875) The last Show more removes its own button: the keyboard goes to the count line.
#[test]
fn the_last_show_more_leaves_the_focus_on_the_count_line() {
    let mut b = shown("showmore", "page_gallery_more", "list_gallery", TALL);
    assert!(b.said().iter().any(|l| l == "Showing 24 of 30."));
    b.gen_show_more("Show 6 more", "page_gallery_all");
    assert!(
        !b.said().iter().any(|l| l == "Show 6 more"),
        "{:?}",
        b.said()
    );
    assert_eq!(
        b.gen_focused(),
        (Role::Status, "Showing 30 of 30.".to_string())
    );
}

/// (#1875) Each tile's title, as drawn, is whole and no wider than its picture: a long one
/// wraps under it, also in a tile without a picture, and every picture keeps its size.
#[test]
fn a_tiles_title_wraps_under_its_picture() {
    for (own, size) in [
        ("page_gallery", REVIEW),
        ("page_gallery_titles", REVIEW),
        ("page_gallery_titles", NARROW),
    ] {
        let b = shown("wrap", own, "list_gallery", size);
        let update = b.out.platform_output.accesskit_update.as_ref().unwrap();
        let bounds = |role: Role, t: &str| {
            let found: Vec<_> = update
                .nodes
                .iter()
                .filter(|(_, n)| n.role() == role && (n.value() == Some(t) || n.label() == Some(t)))
                .map(|(_, n)| n.bounds().unwrap())
                .collect();
            assert!(!found.is_empty(), "{own}: {t:?} is not drawn");
            found
        };
        let mut titles = Vec::new();
        title_lines(&b.v["own"][own], &mut titles);
        assert!(titles.len() >= 4, "{own}");
        for t in &titles {
            for at in bounds(Role::Label, t) {
                assert!(at.width() <= 160.5, "{own}: {t:?}: {at:?}");
            }
        }
        // A landscape picture is as wide as a tile.
        if own == "page_gallery_titles" {
            let wide = bounds(Role::Image, &"W".repeat(60))[0];
            assert!((wide.width() - 160.0).abs() < 1.0, "{wide:?}");
        }
    }
}

fn title_lines(node: &Value, out: &mut Vec<String>) {
    if node["id"]
        .as_str()
        .is_some_and(|i| i.starts_with("wb-gen-t-") && i.ends_with("-title"))
    {
        out.extend(node["props"]["text"].as_str().map(str::to_string));
    }
    for child in node["children"].as_array().into_iter().flatten() {
        title_lines(child, out);
    }
}

/// (#2106) The last Show more from the keyboard, then the app's next page, all in the frames
/// that are drawn (a new egui context holds no focus): the count line has the focus and wears
/// the ring. Saves the review pictures too.
#[test]
fn the_count_line_wears_the_focus_ring_after_the_last_show_more() {
    const COUNT: &str = "Showing 30 of 30.";
    let size = (REVIEW.0, 2600);
    let gallery = || shown("showmore-ring", "page_gallery_more", "list_gallery", size);
    let key = |key, pressed| Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers: Default::default(),
    };
    // Node ids are the same in every context.
    let mut probe = gallery();
    let more = probe.gen_role_node(Role::Button, "Show 6 more");
    probe.gen_show_more("Show 6 more", "page_gallery_all");
    let count = probe.gen_role_node(Role::Status, COUNT);

    // How many Tabs reach the button, found on a first run.
    let mut b = gallery();
    let (w, h) = (scaled(size.0, 1.0), scaled(size.1, 1.0));
    let frame = std::cell::Cell::new(0usize);
    let hit = std::cell::Cell::new(None);
    let mut events = vec![Vec::new(); 4];
    events.extend((0..70).map(|_| vec![key(egui::Key::Tab, true)]));
    let draw = |c: &egui::Context| {
        c.enable_accesskit();
        b.hub.frame(c);
        let n = frame.replace(frame.get() + 1);
        if hit.get().is_none()
            && c.memory(|m| m.focused())
                .is_some_and(|f| f.value() == more.0)
        {
            hit.set(Some(n));
        }
    };
    if rasterise_scaled(ThemeChoice::Dark, 1.0, (w, h), events, draw).is_none() {
        eprintln!("no system font; render test skipped");
        return;
    }
    let at = hit.get().expect("Tab never reached Show 6 more");

    for (ppp, percent) in [(1.0, 100), (1.5, 150)] {
        for (theme, tag) in [(ThemeChoice::Dark, "dark"), (ThemeChoice::Light, "light")] {
            let mut b = gallery();
            let next = b.v["own"]["page_gallery_all"].clone();
            let mut events = vec![Vec::new(); 4];
            events.extend((4..=at).map(|_| vec![key(egui::Key::Tab, true)]));
            events.push(Vec::new());
            let enter = events.len();
            events.push(vec![key(egui::Key::Enter, true)]);
            events.push(vec![key(egui::Key::Enter, false)]);
            events.resize(enter + 12, Vec::new());
            let accent = crate::theme::tokens(tag == "dark").accent;
            let accent = egui::Color32::from_rgb(accent.0, accent.1, accent.2);
            let frame = std::cell::Cell::new(0usize);
            let focused = std::cell::Cell::new(None);
            let ringed = std::cell::Cell::new(false);
            let draw = |c: &egui::Context| {
                c.enable_accesskit();
                let n = frame.replace(frame.get() + 1);
                // The app's answer to the press.
                if n == enter + 1 {
                    let params = serde_json::from_value(json!({"instance": "i1", "panels": [
                        {"id": PAGE, "slot": "page", "title": "Workbench", "icon": "chat",
                         "tree": next}]}))
                    .unwrap();
                    b.router.push(Inbound::Register {
                        call: 2,
                        module: APP.into(),
                        name: "Workbench".into(),
                        declared: None,
                        actions: None,
                        params,
                    });
                }
                b.hub.frame(c);
                focused.set(c.memory(|m| m.focused()).map(|f| f.value()));
                ringed.set(c.graphics_mut(|g| {
                    let shapes: Vec<_> =
                        g.entry(egui::LayerId::background()).all_entries().collect();
                    let words = shapes.iter().find_map(|s| match &s.shape {
                        epaint::Shape::Text(t) if t.galley.text() == COUNT => {
                            Some(t.visual_bounding_rect())
                        }
                        _ => None,
                    });
                    words.is_some_and(|words| {
                        shapes.iter().any(|s| {
                            matches!(&s.shape, epaint::Shape::Rect(r)
                                if r.stroke.color == accent
                                    && r.stroke.width == hideout_panels::render::RING_WIDTH
                                    && r.visual_bounding_rect().contains_rect(words))
                        })
                    })
                }));
            };
            let (w, h) = (scaled(size.0, ppp), scaled(size.1, ppp));
            let rgba = rasterise_scaled(theme, ppp, (w, h), events, draw).unwrap();
            let name = format!("g5-wb-gallery-show-more-focus-{percent}-{tag}");
            assert_eq!(focused.get(), Some(count.0), "{name}: the focus");
            assert!(ringed.get(), "{name}: no ring");
            save_png(&format!("{name}.png"), w, h, rgba);
        }
    }
}

#[test]
fn renders_pictures_and_videos_for_review() {
    for (file, own, list) in PAGES {
        // 30 results are tall: the window shows the Show 6 more button too.
        let size = if file == "g5-wb-gallery-more" {
            (REVIEW.0, 2600)
        } else {
            REVIEW
        };
        let mut b = shown(&format!("png-{file}"), own, list, size);
        if !draw_for_review(file, &mut b) {
            return;
        }
    }
    for (file, name) in JOBS {
        let mut b = shown(&format!("png-{file}"), "page_pages", "list_pages", REVIEW);
        open(&mut b, name);
        if !draw_for_review(file, &mut b) {
            return;
        }
    }
    for (file, title) in [
        ("g5-row-delete-confirm", "A red fox at dawn"),
        ("g5-row-delete-running", "A kite over the dunes"),
    ] {
        let mut b = shown(&format!("png-{file}"), "page_rows", "list_rows", REVIEW);
        let (label, _) = row_of(&b, "list_rows", title);
        b.gen_ask_delete(&label, title);
        if !draw_for_review(file, &mut b) {
            return;
        }
    }
    // A focused tile, for the focus ring's contrast (100%, light and dark): Tab until the tile
    // has the focus, found on a first run, then drawn on each theme.
    let mut b = shown("png-focus", "page_gallery", "list_gallery", REVIEW);
    let tile = b.gen_role_node(Role::Image, "A red fox at dawn");
    let tab = || Event::Key {
        key: egui::Key::Tab,
        physical_key: Some(egui::Key::Tab),
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    };
    let (w, h) = (scaled(b.size.0, 1.0), scaled(b.size.1, 1.0));
    let frame = std::cell::Cell::new(0usize);
    let hit = std::cell::Cell::new(None);
    let mut settled = vec![Vec::new(); 4];
    settled.extend((0..70).map(|_| vec![tab()]));
    let draw = |c: &egui::Context| {
        c.enable_accesskit();
        b.hub.frame(c);
        let n = frame.get();
        frame.set(n + 1);
        if hit.get().is_none()
            && c.memory(|m| m.focused())
                .is_some_and(|f| f.value() == tile.0)
        {
            hit.set(Some(n));
        }
    };
    if rasterise_scaled(ThemeChoice::Dark, 1.0, (w, h), settled, draw).is_none() {
        return;
    }
    let Some(at) = hit.get() else {
        panic!("Tab never reached the tile");
    };
    for (theme, tag) in [(ThemeChoice::Dark, "dark"), (ThemeChoice::Light, "light")] {
        let mut settled = vec![Vec::new(); 4];
        settled.extend((4..=at).map(|_| vec![tab()]));
        settled.resize(at + 10, Vec::new());
        let draw = |c: &egui::Context| {
            c.enable_accesskit();
            b.hub.frame(c)
        };
        let Some(rgba) = rasterise_scaled(theme, 1.0, (w, h), settled, draw) else {
            return;
        };
        save_png(&format!("g5-wb-gallery-focus-100-{tag}.png"), w, h, rgba);
    }
    // The longest titles, wrapped under their tiles.
    let mut b = shown("png-titles", "page_gallery_titles", "list_gallery", REVIEW);
    if !draw_for_review("g5-wb-gallery-titles", &mut b) {
        return;
    }
    let mut b = shown(
        "png-narrow-titles",
        "page_gallery_titles",
        "list_gallery",
        NARROW,
    );
    if !draw_narrow("g5-narrow-wb-gallery-titles", &mut b) {
        return;
    }
    let mut b = shown("png-narrow-gallery", "page_gallery", "list_gallery", NARROW);
    if !draw_narrow("g5-narrow-wb-gallery", &mut b) {
        return;
    }
    let mut b = shown("png-narrow-video", "page_pages", "list_pages", NARROW);
    open(&mut b, "job_done_video");
    draw_narrow("g5-narrow-job-done-video", &mut b);
}
