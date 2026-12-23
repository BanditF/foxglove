//! Pictures in a conversation's page (#1848 row 3, PR 1): an inline picture of a reply or a
//! step's result, as the page draws it and as the app puts it, window-free and mock-only: the
//! pictures are generated here, the conversations are read from transcript lines the way the
//! app reads one back, the app is driven whole through an in-process `Session`. The page states
//! are kept as `hideout-panels/tests/vectors/workbench-reply-pictures.json` for the render tests
//! of the panels and the shell (`HIDEOUT_BLESS=1` writes the file again; otherwise it must match).
//!
//! What must hold:
//! - a step's picture (Claude read `fox.png`) and a reply's picture are drawn in place, each
//!   with one caption that is also the image's label; the gap of #1848 row 3 is gone: no picture
//!   block comes to an empty page;
//! - until a picture is made the page says "Getting the picture ready…", and says why when it
//!   cannot be shown, with what to do next;
//! - more than 8 pictures in a turn: 8 are made, the rest are counted in one line;
//! - nothing is put to the hub while the page is not in sight, and each picture once;
//! - a picture is drawn from a recorded ACP image block, whatever carried it;
//! - Delete forever removes the record the pictures are read from.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine as _;
use foxglove_plugin::hideout::Session;
use hideout_acp::model::{PictureKey, TurnEnd};
use hideout_workbench::conversation::{Conversation, Phase};
use hideout_workbench::page::page;
use hideout_workbench::reply_pictures::{self as rp, Outcome, PicState, Refusal, Shown};
use hideout_workbench::service::{self, Engine, Service, PANEL};
use hideout_workbench::store::{Entry, ModelPin, Store, TitleFrom};
use hideout_workbench::transcript::{self, end_line, opened_line, prompt_line};
use serde_json::{json, Value};

const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-reply-pictures.json";
const FOLDER: &str = r"C:\dev\fox-den";
const MODEL: &str = "qwen/qwen4-35b-a3b";

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn encoded(img: image::DynamicImage, f: image::ImageFormat) -> Vec<u8> {
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), f)
        .unwrap();
    out
}

/// `fox.png` of #1848 row 3: a flat orange-red 160 by 100 PNG.
fn fox() -> Vec<u8> {
    let im = image::RgbImage::from_pixel(160, 100, image::Rgb([230, 80, 40]));
    encoded(image::DynamicImage::ImageRgb8(im), image::ImageFormat::Png)
}

/// A flat blue picture with a wide orange band, 640 by 480.
fn banner() -> Vec<u8> {
    let im = image::RgbImage::from_fn(640, 480, |_, y| {
        if (200..280).contains(&y) {
            image::Rgb([230, 80, 40])
        } else {
            image::Rgb([30, 60, 120])
        }
    });
    encoded(image::DynamicImage::ImageRgb8(im), image::ImageFormat::Png)
}

/// A black mark on a clear background, 120 by 120: hard to see on the dark theme.
fn mark() -> Vec<u8> {
    let im = image::RgbaImage::from_fn(120, 120, |x, y| {
        if (30..90).contains(&x) && (30..90).contains(&y) {
            image::Rgba([0, 0, 0, 255])
        } else {
            image::Rgba([0, 0, 0, 0])
        }
    });
    encoded(image::DynamicImage::ImageRgba8(im), image::ImageFormat::Png)
}

/// A white mark on a clear background, 120 by 120: hard to see on the light theme.
fn white_mark() -> Vec<u8> {
    let im = image::RgbaImage::from_fn(120, 120, |x, y| {
        if (30..90).contains(&x) && (30..90).contains(&y) {
            image::Rgba([255, 255, 255, 255])
        } else {
            image::Rgba([0, 0, 0, 0])
        }
    });
    encoded(image::DynamicImage::ImageRgba8(im), image::ImageFormat::Png)
}

fn update(u: Value) -> Value {
    json!({"dir": "in", "kind": "update", "session": "s1", "update": u})
}

fn words(t: &str) -> Value {
    update(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": t}}))
}

/// The reply says a picture itself: an ACP `image` block of an `agent_message_chunk`.
fn reply_picture(mime: &str, data: &str) -> Value {
    update(json!({"sessionUpdate": "agent_message_chunk",
        "content": {"type": "image", "mimeType": mime, "data": data}}))
}

/// A Read of a picture: the tool call, then its result with the picture in it (the shape the
/// ACP spec gives a tool's content; an engine's own recording replaces it in the same shape).
fn read_step(id: &str, title: &str, mime: &str, data: &str) -> Vec<Value> {
    vec![
        update(
            json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": title,
            "kind": "read", "status": "in_progress"}),
        ),
        update(
            json!({"sessionUpdate": "tool_call_update", "toolCallId": id,
            "status": "completed",
            "content": [{"type": "content",
                "content": {"type": "image", "mimeType": mime, "data": data}}]}),
        ),
    ]
}

fn finished(mut lines: Vec<Value>) -> Vec<Value> {
    lines.push(end_line(&TurnEnd::Stopped("end_turn".into())));
    lines
}

fn first(prompt: &str) -> Vec<Value> {
    vec![
        prompt_line(prompt),
        opened_line("s1", "new", Some("default")),
    ]
}

/// A conversation read from `lines`, as the app reads one back.
fn folded(lines: &[Value]) -> Conversation {
    let mut c = Conversation::new(FOLDER.into(), "Claude", "default");
    c.model_name = Some(MODEL.into());
    transcript::fold(&mut c, lines);
    c.phase = Phase::Closed;
    c
}

/// Makes every waiting picture of `c` as the picture thread would, and marks them shown the way
/// the app does once their page is in sight. Returns the thumbnails by name.
fn make_all(c: &mut Conversation) -> BTreeMap<String, rp::Outcome> {
    let mut assets = BTreeMap::new();
    for job in c.take_jobs() {
        let out = match &job.link {
            None => rp::make(job.kind, &job.data),
            Some(uri) => linked_as(uri),
        };
        let mut show = None;
        let state = match &out {
            Outcome::Thumb { thumb, original } => {
                assets.insert(thumb.hash.clone(), out.clone());
                PicState::Ready(Shown {
                    hash: thumb.hash.clone(),
                    thumb: (thumb.width, thumb.height),
                    original: *original,
                })
            }
            Outcome::Refused(r) => PicState::Line(r.clone()),
            Outcome::Unshown { why, show: at } => {
                show = Some(at.clone());
                PicState::Line(why.clone())
            }
        };
        let pic = c.pics.get_mut(&job.key).filter(|p| p.id == job.id).unwrap();
        pic.state = state;
        if let Some(l) = pic.link.as_mut() {
            l.show = show;
        }
    }
    assets
}

/// What the picture thread would answer for a linked file of the vectors' folder, with no disk
/// looked at: the folder is made up (`linked`'s own tests read real ones).
fn linked_as(uri: &str) -> Outcome {
    let at = |name: &str| PathBuf::from(format!(r"{FOLDER}\{name}"));
    match uri.rsplit('/').next().unwrap() {
        "banner.png" => rp::of_bytes(banner(), &mut hideout_workbench::pictures::thumbnail),
        "poster.png" => Outcome::Unshown {
            why: Refusal::TooLarge(12_400_000),
            show: at("poster.png"),
        },
        "gone.png" => Outcome::Refused(Refusal::Missing("gone.png".into(), FOLDER.into())),
        name => Outcome::Refused(Refusal::Outside(name.into())),
    }
}

fn link(uri: &str) -> Value {
    json!({"type": "resource_link", "uri": uri, "name": "a name the page never takes"})
}

fn reply_link(uri: &str) -> Value {
    update(json!({"sessionUpdate": "agent_message_chunk", "content": link(uri)}))
}

fn step_link(id: &str, title: &str, uri: &str) -> Value {
    update(
        json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": title, "kind": "other",
        "status": "completed", "content": [{"type": "content", "content": link(uri)}]}),
    )
}

/// A step and a reply that link to files: one shown, and one for each line.
fn linked_lines() -> Vec<Value> {
    let mut lines = first("Save the banner and show me.");
    lines.push(step_link(
        "w",
        "Saved banner.png",
        "file:///C:/dev/fox-den/banner.png",
    ));
    lines.push(words("Saved. Here are the others."));
    lines.push(reply_link("file:///C:/dev/fox-den/poster.png"));
    lines.push(reply_link("file:///C:/dev/fox-den/gone.png"));
    lines.push(reply_link("file://server/share/elsewhere.png"));
    lines.push(reply_link("https://example.invalid/web.png"));
    finished(lines)
}

#[test]
fn a_linked_picture_is_captioned_by_its_name_and_a_refused_one_says_what_to_do() {
    let mut c = folded(&linked_lines());
    make_all(&mut c);
    let tree = page(&c);
    check_tree(&tree);
    let img = find(&tree, "t0-0-p0-img").unwrap();
    assert_eq!(img["props"]["label"], "banner.png, 640 by 480");
    assert_eq!(
        find(&tree, "t0-0-p0-cap").unwrap()["props"]["text"],
        img["props"]["label"]
    );
    let line = |id: &str| find(&tree, id).unwrap()["props"]["text"].clone();
    assert_eq!(
        line("t0-2-line"),
        "A picture was left out: it is 13\u{a0}MB, and Hideout shows pictures of up to \
         10\u{a0}MB here. Ask Claude for a smaller picture, or for it as a JPEG."
    );
    let button = find(&tree, "t0-2-show").unwrap();
    assert_eq!(button["type"], "button");
    assert_eq!(button["props"]["label"], "Show file");
    assert_eq!(
        line("t0-3-line"),
        r"Couldn't find the picture gone.png in C:\dev\fox-den. It may have been moved or deleted; search for it in File Explorer."
    );
    assert_eq!(
        line("t0-4-line"),
        "This picture can't be shown here, because its file isn't a plain file in this \
         conversation's folder, or is too many folders down. Look for elsewhere.png in File \
         Explorer."
    );
    assert!(find(&tree, "t0-3-show").is_none() && find(&tree, "t0-4-show").is_none());
    // A web link stays words and nothing is made of it.
    assert_eq!(c.pics.len(), 4);
    assert_eq!(line("t0-5"), "https://example.invalid/web.png");
}

/// An app whose conversation's folder is `folder`.
fn app_in(root: &Path, folder: &Path, lines: &[Value]) -> Service {
    let data = root.join("data");
    let (mut store, _) = Store::open(&data);
    let mut e = entry(ID);
    e.folder = folder.display().to_string();
    store.put(e).unwrap();
    for l in lines {
        store.append(ID, l).unwrap();
    }
    drop(store);
    Service::new(Store::open(&data).0, Engine::claude_local(MODEL), "i1")
}

#[test]
fn a_linked_file_is_read_from_the_folder_and_show_file_checks_it_again() {
    let root = scratch("linked");
    let folder = root.join("project");
    std::fs::create_dir_all(folder.join("shots")).unwrap();
    std::fs::write(folder.join("shots").join("fox.png"), fox()).unwrap();
    let big = folder.join("big.png");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(rp::MAX_PICTURE_BYTES as u64 + 1)
        .unwrap();
    let uri = |p: &Path| format!("file:///{}", p.display().to_string().replace('\\', "/"));
    let mut lines = first("Show them.");
    lines.push(reply_link(&uri(&folder.join("shots").join("fox.png"))));
    lines.push(reply_link(&uri(&big)));
    let mut app = app_in(&root, &folder, &finished(lines));
    let revealed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<PathBuf>::new()));
    let seen = revealed.clone();
    app.set_reveal(std::sync::Arc::new(move |p: &Path| {
        seen.lock().unwrap().push(p.to_path_buf());
        Ok(())
    }));
    let panel = format!("{PANEL}.{ID}");
    hub(&mut app, call(1, "ui.child.open", json!({"panel": panel})));
    made(&mut app);
    let out = flush(&mut app);
    assert_eq!(puts(&out).len(), 1, "{out:?}");
    let tree = last_tree(&out, &panel).unwrap();
    check_tree(&tree);
    assert_eq!(
        find(&tree, "t0-0-img").unwrap()["props"]["label"],
        "fox.png, 160 by 100"
    );
    assert!(find(&tree, "t0-1-show").is_some(), "{tree:#}");
    let press = |id: u64| {
        call(
            id,
            "ui.event",
            json!({"panel": panel, "node": "t0-1-show", "kind": "click"}),
        )
    };
    hub(&mut app, press(2));
    made(&mut app);
    assert_eq!(*revealed.lock().unwrap(), std::slice::from_ref(&big));
    // Gone by the next press: nothing is shown, and the line says so.
    std::fs::remove_file(&big).unwrap();
    let mut out = hub(&mut app, press(3));
    made(&mut app);
    out.extend(flush(&mut app));
    assert_eq!(revealed.lock().unwrap().len(), 1);
    let tree = last_tree(&out, &panel).unwrap();
    check_tree(&tree);
    let line = find(&tree, "t0-1-line").unwrap()["props"]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        line.starts_with("Couldn't find the picture big.png in "),
        "{line}"
    );
    assert!(find(&tree, "t0-1-show").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

fn find<'a>(n: &'a Value, id: &str) -> Option<&'a Value> {
    if n["id"] == id {
        return Some(n);
    }
    n["children"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|c| find(c, id))
}

fn ids(n: &Value, out: &mut Vec<String>) {
    out.push(n["id"].as_str().unwrap_or_default().to_string());
    for c in n["children"].as_array().into_iter().flatten() {
        ids(c, out);
    }
}

fn texts(n: &Value, out: &mut Vec<String>) {
    for key in ["text", "label", "value"] {
        if let Some(t) = n["props"][key].as_str() {
            out.push(t.to_string());
        }
    }
    for c in n["children"].as_array().into_iter().flatten() {
        texts(c, out);
    }
}

/// (#2076) A picture's Save a copy and Show file sit in a row inside a column of their own
/// (`-acts`) in the picture's column, which says nothing of `asks`: neither the layout rule (a
/// hub holding an older copy of module.toml) nor the mark takes the picture for a card.
fn buttons_stand_in_the_acts_column(n: &Value, parent: Option<&Value>) {
    let id = n["id"].as_str().unwrap_or_default();
    assert!(n["props"].get("asks").is_none(), "{id} asks");
    // A picture's row (Save a copy / Show file) stands in the `-acts` column of its picture.
    let picture_row = n["type"] == "row"
        && n["children"].as_array().into_iter().flatten().any(|b| {
            let b = b["id"].as_str().unwrap_or_default();
            (b.ends_with("-save") || b.ends_with("-show"))
                && !b.contains("-o-")
                && !b.contains("-u-")
        })
        && id.starts_with('t');
    if picture_row {
        let up = parent.expect("a row has a parent");
        assert_eq!(up["type"], "column", "{id}");
        let pic = id.strip_suffix("-buttons").unwrap();
        assert_eq!(up["id"], format!("{pic}-acts"), "{id}");
        assert!(up["props"].get("asks").is_none());
    }
    for c in n["children"].as_array().into_iter().flatten() {
        buttons_stand_in_the_acts_column(c, Some(n));
    }
}

fn check_tree(tree: &Value) {
    buttons_stand_in_the_acts_column(tree, None);
    let panel: hideout_contract::panel::Panel = serde_json::from_value(
        json!({"id": PANEL, "slot": "page", "title": "Workbench", "icon": "chat", "tree": tree}),
    )
    .unwrap();
    hideout_contract::panel::validate(&panel, &hideout_contract::panel::LIMITS)
        .unwrap_or_else(|e| panic!("{e:?}: {tree:#}"));
    let mut all = Vec::new();
    texts(tree, &mut all);
    for text in all {
        let lower = text.to_lowercase();
        for banned in [
            "module",
            "plugin",
            "hash",
            "grant",
            "provider",
            "runner",
            "vendor",
            "token",
            "sdk",
            "acp",
            "hub",
            "vram",
            "base64",
            "mime",
            "decode",
            "asset",
            "thumbnail",
            "payload",
        ] {
            assert!(
                !lower
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|x| x == banned),
                "{text:?} says {banned:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The page

#[test]
fn a_picture_waits_then_is_drawn_in_place_with_one_caption_that_names_it() {
    let mut lines = first("Look at fox.png and tell me what it is.");
    lines.extend(read_step("r1", "Read fox.png", "image/png", &b64(&fox())));
    lines.push(words("It's a flat orange-red rectangle."));
    lines.push(reply_picture("image/png", &b64(&banner())));
    let mut c = folded(&finished(lines));
    // The jobs are made and none is drawn yet: one line says it is coming, in each place.
    assert_eq!(c.pics.len(), 2);
    assert!(c.pics.values().all(|p| p.state == PicState::Waiting));
    let tree = page(&c);
    check_tree(&tree);
    for id in ["t0-0-p0", "t0-2"] {
        let col = find(&tree, id).unwrap_or_else(|| panic!("{id}"));
        assert_eq!(col["type"], "column");
        assert!(col["props"]["gap"].is_null(), "a lone line: {col}");
        let line = find(col, &format!("{id}-line")).unwrap();
        assert_eq!(line["props"]["text"], "Getting the picture ready\u{2026}");
        assert_eq!(line["props"]["tone"], "off");
    }
    let assets = make_all(&mut c);
    assert_eq!(assets.len(), 2);
    let tree = page(&c);
    check_tree(&tree);
    // The step's picture sits under the step's own line, before the reply's words.
    let mut order = Vec::new();
    ids(&tree, &mut order);
    let at = |id: &str| {
        order
            .iter()
            .position(|i| i == id)
            .unwrap_or_else(|| panic!("{id}"))
    };
    assert!(at("t0-0") < at("t0-0-p0") && at("t0-0-p0") < at("t0-1") && at("t0-1") < at("t0-2"));
    for id in ["t0-0-p0", "t0-2"] {
        assert_eq!(find(&tree, id).unwrap()["props"]["gap"], "tight", "{id}");
    }
    let img = find(&tree, "t0-0-p0-img").unwrap();
    assert_eq!(img["type"], "image");
    assert_eq!(
        img["props"]["label"],
        "Picture Claude looked at, 160 by 100"
    );
    assert_eq!(
        find(&tree, "t0-0-p0-cap").unwrap()["props"]["text"],
        img["props"]["label"],
        "the caption is the name"
    );
    assert_eq!(img["props"]["aspect"], 1.6);
    assert_eq!(img["props"]["width"], 160);
    let hash = img["props"]["hash"].as_str().unwrap();
    assert!(assets.contains_key(hash) && hash.len() == 64);
    let rep = find(&tree, "t0-2-img").unwrap();
    assert_eq!(rep["props"]["label"], "Picture from Claude, 640 by 480");
    assert_eq!(
        find(&tree, "t0-2-cap").unwrap()["props"]["text"],
        rep["props"]["label"]
    );
    assert_eq!(rep["props"]["width"], 360, "at most 360 wide");
    assert_eq!(rep["props"]["aspect"], 1.3333);
    assert!(find(&tree, "t0-more").is_none());
}

#[test]
fn a_picture_the_page_cannot_show_says_why_and_what_to_do_never_an_empty_gap() {
    let svg = b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>";
    let mut lines = first("Show me things.");
    lines.extend(read_step("s", "Read a.svg", "image/svg+xml", &b64(svg)));
    lines.extend(read_step("k", "Read a.bmp", "image/bmp", "Qk0AAAAA"));
    lines.extend(read_step("d", "Read b.png", "image/png", "!!not base64!!"));
    lines.extend(read_step("n", "Read c.png", "image/png", ""));
    lines.push(reply_picture(
        "image/png",
        &"A".repeat(rp::MAX_PICTURE_CHARS + 1),
    ));
    // A picture block whose data is not text at all.
    lines.push(update(json!({"sessionUpdate": "agent_message_chunk",
        "content": {"type": "image", "mimeType": "image/png", "data": 7}})));
    let mut c = folded(&finished(lines));
    make_all(&mut c);
    let tree = page(&c);
    check_tree(&tree);
    let line = |id: &str| {
        find(&tree, &format!("{id}-line")).unwrap_or_else(|| panic!("{id}"))["props"].clone()
    };
    assert_eq!(line("t0-0-p0")["text"], Refusal::Svg.words("Claude"));
    assert_eq!(line("t0-1-p0")["text"], Refusal::Kind.words("Claude"));
    // Text that does not decode, a picture of no size, and data that is not text: unreadable.
    for id in ["t0-2-p0", "t0-3-p0", "t0-5"] {
        assert_eq!(
            line(id)["text"],
            Refusal::Unreadable.words("Claude"),
            "{id}"
        );
    }
    // Over the limit: the size is said.
    let big = line("t0-4")["text"].as_str().unwrap().to_string();
    assert_eq!(
        big,
        "A picture was left out: it is 11\u{a0}MB, and Hideout shows pictures of up to \
         10\u{a0}MB here. Ask Claude for a smaller picture, or for it as a JPEG."
    );
    for id in ["t0-0-p0", "t0-4"] {
        assert!(find(&tree, id).unwrap()["props"]["gap"].is_null(), "{id}");
    }
    for id in ["t0-0-p0", "t0-2-p0", "t0-4"] {
        assert_eq!(line(id)["tone"], "attention");
    }
    // The gap test: every picture of the turn drew something.
    let mut order = Vec::new();
    ids(&tree, &mut order);
    for id in ["t0-0-p0", "t0-1-p0", "t0-2-p0", "t0-3-p0", "t0-4", "t0-5"] {
        assert!(order.contains(&format!("{id}-line")), "{id}");
    }
}

#[test]
fn a_picture_that_is_too_big_in_pixels_says_how_big() {
    // A header that says 40000 by 30000 (and little else): refused before anything is made.
    let mut png = fox();
    png[16..20].copy_from_slice(&40_000u32.to_be_bytes());
    png[20..24].copy_from_slice(&30_000u32.to_be_bytes());
    let crc = {
        let mut crc = 0xffff_ffffu32;
        for b in &png[12..29] {
            crc ^= u32::from(*b);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    };
    png[29..33].copy_from_slice(&crc.to_be_bytes());
    let mut lines = first("Big.");
    lines.push(reply_picture("image/png", &b64(&png)));
    let mut c = folded(&finished(lines));
    make_all(&mut c);
    let tree = page(&c);
    assert_eq!(
        find(&tree, "t0-0-line").unwrap()["props"]["text"],
        "A picture was left out: it is 40000 by 30000 pixels, more than Hideout shows here. Ask Claude for a smaller picture."
    );
}

#[test]
fn more_than_eight_pictures_in_a_turn_are_counted_in_one_line() {
    let mut lines = first("Many.");
    let png = b64(&fox());
    // Six in a step's result and five in replies: 11 in the turn.
    lines.push(update(json!({"sessionUpdate": "tool_call", "toolCallId": "m", "title": "Read all",
        "kind": "read", "status": "completed",
        "content": (0..6).map(|_| json!({"type": "content",
            "content": {"type": "image", "mimeType": "image/png", "data": png}})).collect::<Vec<_>>()})));
    for _ in 0..5 {
        lines.push(reply_picture("image/png", &png));
    }
    let mut c = folded(&finished(lines));
    assert_eq!(c.take_jobs().len(), rp::PER_TURN);
    assert_eq!(c.pic_more.get(&0), Some(&3));
    let tree = page(&c);
    check_tree(&tree);
    assert_eq!(
        find(&tree, "t0-more").unwrap()["props"]["text"],
        "3 more pictures in this reply aren't shown here. Ask Claude to show them one at a time."
    );
    // The ones counted are not drawn at all; the others each draw their line.
    let mut order = Vec::new();
    ids(&tree, &mut order);
    let drawn = order.iter().filter(|i| i.ends_with("-line")).count();
    assert_eq!(drawn, rp::PER_TURN);
    let mut one = first("One over.");
    for _ in 0..9 {
        one.push(reply_picture("image/png", &png));
    }
    let c = folded(&finished(one));
    assert_eq!(
        find(&page(&c), "t0-more").unwrap()["props"]["text"],
        "1 more picture in this reply isn't shown here. Ask Claude to show it on its own."
    );
}

#[test]
fn a_result_sent_again_is_one_picture_and_other_bytes_replace_it() {
    let one = b64(&fox());
    let two = b64(&banner());
    let mut lines = first("Again.");
    lines.extend(read_step("r1", "Read", "image/png", &one));
    // The same result again, then a bare status: still one picture, made once.
    lines.extend(read_step("r1", "Read", "image/png", &one)[1..].to_vec());
    lines.push(update(
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "r1",
        "status": "completed"}),
    ));
    let mut c = folded(&lines);
    assert_eq!(c.take_jobs().len(), 1);
    assert_eq!(c.pics.len(), 1);
    // Other bytes under the same step: the picture is made again.
    let mut c = folded(&lines);
    lines.extend(read_step("r1", "Read", "image/png", &two)[1..].to_vec());
    let mut other = folded(&lines);
    assert_eq!(other.pics.len(), 1);
    assert_eq!(other.take_jobs().len(), 1);
    assert_eq!(c.take_jobs().len(), 1);
}

#[test]
fn another_picture_of_the_same_size_replaces_the_old_one() {
    // Two pictures with texts of one length under one name (a step's id used again): the new
    // one is the picture, never the old one under the new caption.
    let one = "A".repeat(400);
    let two = "B".repeat(400);
    let mut lines = first("Same size.");
    lines.extend(read_step("r1", "Read", "image/png", &one));
    lines.extend(read_step("r1", "Read", "image/png", &two)[1..].to_vec());
    let mut c = folded(&lines);
    let jobs = c.take_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].data, two);
    assert_eq!(c.pics.len(), 1);
}

#[test]
fn the_pictures_the_page_draws_are_the_newest_forty_eight() {
    let png = b64(&fox());
    let mut lines = first("Many turns.");
    for n in 0..60 {
        if n > 0 {
            lines.push(prompt_line("again"));
        }
        lines.push(reply_picture("image/png", &png));
        lines.push(end_line(&TurnEnd::Stopped("end_turn".into())));
    }
    let mut c = folded(&lines);
    assert_eq!(c.pics.len(), 60);
    let assets = make_all(&mut c);
    assert_eq!(assets.len(), 1, "the same picture is one thumbnail");
    let tree = page(&c);
    let mut order = Vec::new();
    ids(&tree, &mut order);
    let imgs = order.iter().filter(|i| i.ends_with("-img")).count();
    let past = order.iter().filter(|i| i.ends_with("-line")).count();
    assert_eq!((imgs, past), (rp::PER_PAGE, 60 - rp::PER_PAGE));
    // The oldest are the ones that give way.
    assert!(find(&tree, "t0-0-line").is_some() && find(&tree, "t59-0-img").is_some());
    assert_eq!(
        find(&tree, "t0-0-line").unwrap()["props"]["text"],
        "This picture isn't shown here to keep the page quick. Ask Claude to show it again."
    );
}

// ---------------------------------------------------------------------------------------------
// The app

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-rpic-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn sent(w: &[u8]) -> Vec<Value> {
    String::from_utf8(w.to_vec())
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// One hub message, then what the app sent after it.
fn hub(app: &mut Service, msg: Value) -> Vec<Value> {
    let mut s = Session::new(io::empty(), Vec::new());
    s.handle_line(&msg.to_string(), app).unwrap();
    app.flush(&mut s).unwrap();
    sent(s.writer_mut())
}

fn flush(app: &mut Service) -> Vec<Value> {
    let mut s = Session::new(io::empty(), Vec::new());
    app.flush_pages();
    app.flush(&mut s).unwrap();
    sent(s.writer_mut())
}

fn call(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn visibility(panel: &str, state: &str) -> Value {
    json!({"jsonrpc": "2.0", "method": "ui.visibility", "params": {"panel": panel, "state": state}})
}

fn of<'a>(out: &'a [Value], method: &str) -> Vec<&'a Value> {
    out.iter().filter(|m| m["method"] == method).collect()
}

fn entry(id: &str) -> Entry {
    Entry {
        id: id.into(),
        title: "Look at fox.png".into(),
        title_from: TitleFrom::Message,
        folder: FOLDER.into(),
        route: "local".into(),
        engine: "claude-agent".into(),
        engine_version: "0.115.1".into(),
        model: ModelPin {
            pin: Some("default".into()),
            name: MODEL.into(),
        },
        session: None,
        user_mode: None,
        created: 1,
        last_active: 1,
        memory: Default::default(),
        role: None,
        ws: None,
    }
}

const ID: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f9";

/// An app whose store holds one conversation made of `lines`.
fn app_with(root: &Path, lines: &[Value]) -> Service {
    let data = root.join("data");
    let (mut store, _) = Store::open(&data);
    store.put(entry(ID)).unwrap();
    for l in lines {
        store.append(ID, l).unwrap();
    }
    drop(store);
    Service::new(Store::open(&data).0, Engine::claude_local(MODEL), "i1")
}

fn fox_lines() -> Vec<Value> {
    let mut lines = first("Look at fox.png and tell me what it is.");
    lines.extend(read_step("r1", "Read fox.png", "image/png", &b64(&fox())));
    lines.push(words("It's a flat orange-red rectangle."));
    lines.push(reply_picture("image/png", &b64(&banner())));
    finished(lines)
}

/// Waits (bounded) for the picture thread's answer to reach the app.
fn made(app: &mut Service) {
    let until = Instant::now() + Duration::from_secs(30);
    while Instant::now() < until {
        if app.pump(Duration::from_millis(200)) {
            return;
        }
    }
    panic!("the pictures were not made");
}

fn puts(out: &[Value]) -> Vec<&Value> {
    of(out, "ui.asset.put")
}

fn last_tree(out: &[Value], panel: &str) -> Option<Value> {
    of(out, "ui.child.set")
        .into_iter()
        .rev()
        .find(|m| m["params"]["panel"] == panel)
        .map(|m| m["params"]["tree"].clone())
}

#[test]
fn a_picture_is_put_once_before_the_tree_that_names_it_and_only_while_the_page_is_in_sight() {
    let root = scratch("sight");
    let mut app = app_with(&root, &fox_lines());
    let panel = format!("{PANEL}.{ID}");
    // Opening the page: its pictures are waiting, and the page says so.
    let out = hub(&mut app, call(1, "ui.child.open", json!({"panel": panel})));
    let tree = out[0]["result"]["tree"].clone();
    check_tree(&tree);
    assert_eq!(
        find(&tree, "t0-0-p0-line").unwrap()["props"]["text"],
        "Getting the picture ready\u{2026}"
    );
    assert!(puts(&out).is_empty());
    // The page goes out of sight before the pictures are made: they are made, none is put.
    hub(&mut app, visibility(&panel, "hidden"));
    made(&mut app);
    let out = flush(&mut app);
    assert!(
        puts(&out).is_empty(),
        "nothing is put to a page out of sight: {out:?}"
    );
    // Back in sight: both are put, once, and only then the tree that names them.
    let mut out = hub(&mut app, visibility(&panel, "visible"));
    out.extend(flush(&mut app));
    let at_puts: Vec<usize> = out
        .iter()
        .enumerate()
        .filter(|(_, m)| m["method"] == "ui.asset.put")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(at_puts.len(), 2, "{out:?}");
    let at_tree = out
        .iter()
        .position(|m| m["method"] == "ui.child.set" && m["params"]["panel"] == panel.as_str())
        .expect("the page again");
    assert!(at_puts.iter().all(|i| *i < at_tree), "assets first");
    let tree = last_tree(&out, &panel).unwrap();
    check_tree(&tree);
    let step = find(&tree, "t0-0-p0-img").unwrap();
    assert_eq!(
        step["props"]["label"],
        "Picture Claude looked at, 160 by 100"
    );
    assert_eq!(
        find(&tree, "t0-2-img").unwrap()["props"]["label"],
        "Picture from Claude, 640 by 480"
    );
    let named: Vec<&str> = puts(&out)
        .iter()
        .map(|m| m["params"]["hash"].as_str().unwrap())
        .collect();
    assert!(named.contains(&step["props"]["hash"].as_str().unwrap()));
    for m in puts(&out) {
        assert_eq!(m["params"]["mime"], "image/png");
        assert!(!m["params"]["data"].as_str().unwrap().is_empty());
    }
    // Out of sight and back again: the hub has them; they are not put twice.
    hub(&mut app, visibility(&panel, "hidden"));
    let mut out = hub(&mut app, visibility(&panel, "visible"));
    out.extend(flush(&mut app));
    assert!(puts(&out).is_empty(), "never twice: {out:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_page_opened_again_after_it_was_closed_is_drawn_from_what_was_made() {
    let root = scratch("reopen");
    let mut app = app_with(&root, &fox_lines());
    let panel = format!("{PANEL}.{ID}");
    hub(&mut app, call(1, "ui.child.open", json!({"panel": panel})));
    made(&mut app);
    let out = flush(&mut app);
    assert_eq!(puts(&out).len(), 2);
    // Closed: the conversation is let go; opened again, the pictures are drawn at once (the
    // hub has them), with nothing made again and nothing put again.
    hub(&mut app, visibility(&panel, "closed"));
    let out = hub(&mut app, call(2, "ui.child.open", json!({"panel": panel})));
    let tree = out[0]["result"]["tree"].clone();
    check_tree(&tree);
    assert!(find(&tree, "t0-0-p0-img").is_some(), "{tree:#}");
    assert!(find(&tree, "t0-2-img").is_some());
    assert!(puts(&out).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_picture_that_cannot_be_made_is_a_line_on_the_page_in_sight() {
    let root = scratch("line");
    let mut lines = first("Show it.");
    lines.extend(read_step(
        "r1",
        "Read a.png",
        "image/png",
        &b64(&[0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0]),
    ));
    let mut app = app_with(&root, &finished(lines));
    let panel = format!("{PANEL}.{ID}");
    hub(&mut app, call(1, "ui.child.open", json!({"panel": panel})));
    made(&mut app);
    let out = flush(&mut app);
    assert!(puts(&out).is_empty());
    let tree = last_tree(&out, &panel).unwrap();
    check_tree(&tree);
    assert_eq!(
        find(&tree, "t0-0-p0-line").unwrap()["props"]["text"],
        Refusal::Unreadable.words("Claude")
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_conversation_read_from_its_record_makes_no_picture_until_its_page_is_in_sight() {
    // The record holds the pictures as they were received; reading it back files the jobs, and
    // the app hands them to the picture thread only for an open page or a running engine.
    let mut c = folded(&fox_lines());
    assert!(c.has_jobs());
    assert_eq!(c.job_keys().len(), 2);
    assert!(c.job_keys().contains(&PictureKey::Step("r1".into(), 0)));
    assert!(c.job_keys().contains(&PictureKey::Reply(0)));
    let root = scratch("quiet");
    let mut app = app_with(&root, &fox_lines());
    // Sending nothing and opening nothing: nothing is made, and no thread is waiting.
    assert!(!app.pump(Duration::from_millis(50)));
    let _ = c.take_jobs();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn delete_forever_removes_the_record_and_the_thumbnails_the_pictures_come_from() {
    // The pictures are kept only in the conversation's transcript; Delete forever removes it,
    // and what was made of them (and what the picture thread is still making) goes with it.
    let root = scratch("delete");
    let mut app = app_with(&root, &fox_lines());
    let file = root
        .join("data")
        .join("transcripts")
        .join(format!("{ID}.jsonl"));
    assert!(file.exists());
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains(&b64(&fox())),
        "the picture is in the record as received"
    );
    let panel = format!("{PANEL}.{ID}");
    hub(&mut app, call(1, "ui.child.open", json!({"panel": panel})));
    // The pictures are being made: the conversation is deleted before the thread answers.
    let out = hub(
        &mut app,
        call(2, "ui.child.action", json!({"panel": panel})),
    );
    assert!(of(&out, "ui.child.gone")
        .iter()
        .any(|m| m["params"]["panel"] == panel.as_str()));
    let until = Instant::now() + Duration::from_secs(60);
    while (app.cleaning() || app.pictures_held() > 0) && Instant::now() < until {
        app.pump(Duration::from_millis(100));
    }
    assert!(!app.cleaning() && app.pictures_held() == 0, "settled");
    assert!(!file.exists(), "the record is gone");
    assert_eq!(app.picture_cache_len(), 0, "the thumbnails are gone");
    let out = flush(&mut app);
    assert!(puts(&out).is_empty(), "nothing is put for it: {out:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_picture_let_go_from_the_cache_is_made_again_from_the_record_when_the_page_is_in_sight() {
    let root = scratch("again");
    let mut app = app_with(&root, &fox_lines());
    let panel = format!("{PANEL}.{ID}");
    hub(&mut app, call(1, "ui.child.open", json!({"panel": panel})));
    made(&mut app);
    let out = flush(&mut app);
    assert_eq!(puts(&out).len(), 2);
    // Both the cache and the hub let them go.
    app.picture_cache_clear();
    hub(&mut app, visibility(&panel, "hidden"));
    let mut out = hub(&mut app, visibility(&panel, "visible"));
    out.extend(flush(&mut app));
    assert!(puts(&out).is_empty(), "not made yet: {out:?}");
    let tree = last_tree(&out, &panel).unwrap();
    assert_eq!(
        find(&tree, "t0-0-p0-line").unwrap()["props"]["text"],
        "Getting the picture ready\u{2026}",
        "never `couldn't read it`"
    );
    made(&mut app);
    let mut out = flush(&mut app);
    while puts(&out).len() < 2 {
        made(&mut app);
        out.extend(flush(&mut app));
    }
    assert_eq!(puts(&out).len(), 2, "each put once: {out:?}");
    let tree = last_tree(&out, &panel).unwrap();
    assert!(find(&tree, "t0-0-p0-img").is_some() && find(&tree, "t0-2-img").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

/// Other pictures, enough that the hub is no longer taken to have the ones put before.
fn flood(app: &Service) {
    let ledger = app.sent_pictures();
    let other = vec![0u8; 200 * 1024];
    for n in 0..260 {
        ledger.put(&format!("{n:064x}"), "image/png", &other);
    }
    ledger.take();
}

#[test]
fn a_picture_the_hub_let_go_of_is_put_again_when_its_page_comes_back_into_sight() {
    let root = scratch("evicted");
    let mut app = app_with(&root, &fox_lines());
    let panel = format!("{PANEL}.{ID}");
    hub(&mut app, call(1, "ui.child.open", json!({"panel": panel})));
    made(&mut app);
    let first_puts: Vec<Value> = puts(&flush(&mut app)).into_iter().cloned().collect();
    assert_eq!(first_puts.len(), 2);
    hub(&mut app, visibility(&panel, "hidden"));
    flood(&app);
    let mut out = hub(&mut app, visibility(&panel, "visible"));
    out.extend(flush(&mut app));
    // From the cache: nothing is made again, and the same two go out.
    assert_eq!(app.pictures_held(), 0);
    let mut hashes: Vec<&str> = puts(&out)
        .iter()
        .map(|m| m["params"]["hash"].as_str().unwrap())
        .collect();
    let mut before: Vec<&str> = first_puts
        .iter()
        .map(|m| m["params"]["hash"].as_str().unwrap())
        .collect();
    hashes.sort_unstable();
    before.sort_unstable();
    assert_eq!(hashes, before);
    let _ = std::fs::remove_dir_all(&root);
}

/// Two turns, a picture in each.
fn two_turns() -> Vec<Value> {
    let mut lines = first("The banner, please.");
    lines.push(reply_picture("image/png", &b64(&banner())));
    lines.push(end_line(&TurnEnd::Stopped("end_turn".into())));
    lines.push(prompt_line("Now the fox."));
    lines.push(reply_picture("image/png", &b64(&fox())));
    finished(lines)
}

#[test]
fn show_file_under_a_left_out_start_selects_the_record_and_says_where_it_is_if_it_cannot() {
    let root = scratch("record-show");
    let shown = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = shown.clone();
    let mut app = app_with(&root, &two_turns());
    app.set_reveal(std::sync::Arc::new(move |p| {
        seen.lock().unwrap().push(p.to_path_buf());
        Err(io::Error::other("no"))
    }));
    let file = root
        .join("data")
        .join("transcripts")
        .join(format!("{ID}.jsonl"));
    app.set_record_limit(last_turn_bytes(&file));
    let panel = format!("{PANEL}.{ID}");
    hub(&mut app, call(1, "ui.child.open", json!({"panel": panel})));
    made(&mut app);
    flush(&mut app);
    hub(
        &mut app,
        call(
            2,
            "ui.event",
            json!({"panel": panel, "node": "wb-record-show", "kind": "click", "value": null}),
        ),
    );
    let until = Instant::now() + Duration::from_secs(30);
    while shown.lock().unwrap().is_empty() && Instant::now() < until {
        app.pump(Duration::from_millis(100));
    }
    app.pump(Duration::from_millis(500));
    let tree = last_tree(&flush(&mut app), &panel).unwrap();
    check_tree(&tree);
    assert_eq!(*shown.lock().unwrap(), std::slice::from_ref(&file));
    assert!(find(&tree, "wb-record-note").is_some(), "{tree:#}");
    let _ = std::fs::remove_dir_all(&root);
}

/// The bytes of the record from its last message of the user's on.
fn last_turn_bytes(file: &Path) -> u64 {
    let text = std::fs::read_to_string(file).unwrap();
    let at = text.rfind("Now the fox.").unwrap();
    (text.len() - text[..at].rfind('\n').unwrap() - 1) as u64
}

#[test]
fn a_record_too_long_to_read_opens_from_a_later_message_and_says_so() {
    let root = scratch("cut");
    let mut app = app_with(&root, &two_turns());
    let file = root
        .join("data")
        .join("transcripts")
        .join(format!("{ID}.jsonl"));
    let before = std::fs::read(&file).unwrap();
    app.set_record_limit(last_turn_bytes(&file) + 5);
    let panel = format!("{PANEL}.{ID}");
    let out = hub(&mut app, call(1, "ui.child.open", json!({"panel": panel})));
    let tree = out[0]["result"]["tree"].clone();
    check_tree(&tree);
    assert_eq!(
        find(&tree, "wb-earlier").unwrap()["props"]["text"],
        hideout_workbench::page::CUT_RECORD
    );
    // The turn keeps its number in the whole record.
    assert_eq!(
        find(&tree, "t1-you").unwrap()["props"]["text"],
        "Now the fox."
    );
    assert!(find(&tree, "t0-you").is_none());
    assert!(find(&tree, hideout_workbench::page::RECORD_SHOW).is_some());
    assert_eq!(std::fs::read(&file).unwrap(), before, "never rewritten");
    // Read from partway into that turn, with no message of the user's: still a page.
    let text = std::fs::read_to_string(&file).unwrap();
    let at = text.rfind("\"agent_message_chunk\"").unwrap();
    let from = text[..at].rfind('\n').unwrap() + 1;
    app.set_record_limit((text.len() - from) as u64);
    hub(&mut app, visibility(&panel, "closed"));
    let out = hub(&mut app, call(2, "ui.child.open", json!({"panel": panel})));
    let tree = out[0]["result"]["tree"].clone();
    check_tree(&tree);
    assert!(find(&tree, "wb-earlier").is_some());
    assert!(find(&tree, "t1-you").is_some(), "{tree:#}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_picture_of_a_record_read_from_partway_is_made_again_by_what_it_is() {
    let root = scratch("cut-again");
    let mut app = app_with(&root, &two_turns());
    let file = root
        .join("data")
        .join("transcripts")
        .join(format!("{ID}.jsonl"));
    let panel = format!("{PANEL}.{ID}");
    hub(&mut app, call(1, "ui.child.open", json!({"panel": panel})));
    made(&mut app);
    assert_eq!(puts(&flush(&mut app)).len(), 2);
    // The record has grown past what is read: the second picture is the first one read now.
    app.set_record_limit(last_turn_bytes(&file));
    app.picture_cache_clear();
    hub(&mut app, visibility(&panel, "hidden"));
    let mut out = hub(&mut app, visibility(&panel, "visible"));
    made(&mut app);
    out.extend(flush(&mut app));
    assert_eq!(puts(&out).len(), 1, "{out:?}");
    let tree = last_tree(&out, &panel).unwrap();
    assert!(find(&tree, "t1-0-img").is_some(), "{tree:#}");
    // The one from before it can't come back by opening again, and doesn't say it can.
    assert_eq!(
        find(&tree, "t0-0-line").unwrap()["props"]["text"],
        Refusal::Page.words("Claude")
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_newest_pictures_are_the_ones_kept_when_there_are_more_than_a_page_or_the_memory_holds() {
    // 60 pictures: the newest 48 have jobs, newest first; the oldest are past the page, with no
    // job and so no decode.
    let png = b64(&fox());
    let mut lines = first("Many turns.");
    for n in 0..60 {
        if n > 0 {
            lines.push(prompt_line("again"));
        }
        lines.push(reply_picture("image/png", &png));
        lines.push(end_line(&TurnEnd::Stopped("end_turn".into())));
    }
    let mut c = folded(&lines);
    let jobs = c.take_jobs();
    assert_eq!(jobs.len(), rp::PER_PAGE);
    assert_eq!(jobs[0].key, PictureKey::Reply(59));
    assert_eq!(jobs[47].key, PictureKey::Reply(12));
    for n in 0..12 {
        assert_eq!(
            c.pics[&PictureKey::Reply(n)].state,
            PicState::Line(Refusal::Page)
        );
    }
    // More text than may be held at once: the oldest give way, the newest are made.
    let big = "A".repeat(13_500_000);
    let mut lines = first("Big ones.");
    for n in 0..5 {
        lines.extend(read_step(
            &format!("r{n}"),
            "Read big.png",
            "image/png",
            &big,
        ));
    }
    let mut c = folded(&lines);
    let jobs = c.take_jobs();
    assert_eq!(
        jobs.len(),
        4,
        "5 x 13.5 M is more than {}",
        rp::PENDING_CHARS
    );
    assert_eq!(jobs[0].key, PictureKey::Step("r4".into(), 0));
    assert_eq!(
        c.pics[&PictureKey::Step("r0".into(), 0)].state,
        PicState::Line(Refusal::InTime)
    );
    // Made again from the record, one picture is not held up by the others before it.
    let want = jobs[3].clone();
    let mut again = Conversation::new(FOLDER.into(), "Claude", "default");
    again.only = Some(vec![(PictureKey::Step("r1".into(), 0), want.id)]);
    transcript::fold(&mut again, &lines);
    let got = again.take_jobs();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].key, PictureKey::Step("r1".into(), 0));
}

#[test]
fn a_reply_that_starts_with_a_picture_is_claudes() {
    let mut lines = first("Draw me a banner.");
    lines.push(reply_picture("image/png", &b64(&banner())));
    let mut c = folded(&finished(lines));
    make_all(&mut c);
    let tree = page(&c);
    let mut order = Vec::new();
    ids(&tree, &mut order);
    let at = |id: &str| {
        order
            .iter()
            .position(|i| i == id)
            .unwrap_or_else(|| panic!("{id}"))
    };
    assert!(
        at("t0-who") < at("t0-engine") && at("t0-engine") < at("t0-0-img"),
        "{order:?}"
    );
    assert_eq!(find(&tree, "t0-engine").unwrap()["props"]["text"], "Claude");
}

// ---------------------------------------------------------------------------------------------
// Save a copy and Show file (PR 3)

fn click(id: u64, panel: &str, node: &str) -> Value {
    call(
        id,
        "ui.event",
        json!({"panel": panel, "node": node, "kind": "click"}),
    )
}

/// Presses `node` and waits for what it started, then the page as it is.
fn press(app: &mut Service, panel: &str, node: &str) -> Value {
    let mut out = hub(app, click(9, panel, node));
    made(app);
    out.extend(flush(app));
    let tree = last_tree(&out, panel).unwrap();
    check_tree(&tree);
    tree
}

fn text_of(tree: &Value, id: &str) -> String {
    let n = find(tree, id).unwrap_or_else(|| panic!("{id}: {tree:#}"));
    assert_eq!(n["props"]["live"], true, "said when it arrives: {n}");
    n["props"]["value"].as_str().unwrap().to_string()
}

#[test]
fn save_a_copy_writes_the_pictures_bytes_and_show_file_selects_that_copy() {
    let root = scratch("save");
    let pictures = root.join("Pictures");
    let mut app = app_with(&root, &fox_lines());
    app.set_pictures_folder(Some(pictures.clone()));
    let revealed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<PathBuf>::new()));
    let seen = revealed.clone();
    app.set_reveal(std::sync::Arc::new(move |p: &Path| {
        seen.lock().unwrap().push(p.to_path_buf());
        Ok(())
    }));
    let panel = format!("{PANEL}.{ID}");
    hub(&mut app, call(1, "ui.child.open", json!({"panel": panel})));
    made(&mut app);
    let tree = last_tree(&flush(&mut app), &panel).unwrap();
    let save = find(&tree, "t0-0-p0-save").unwrap();
    assert_eq!(save["props"]["label"], "Save a copy");
    assert_eq!(save["props"]["focus_after"], "t0-0-p0-cap");
    assert!(find(&tree, "t0-0-p0-show").is_none(), "nothing saved yet");
    assert!(!pictures.exists(), "nothing is written without a press");

    let tree = press(&mut app, &panel, "t0-0-p0-save");
    let folder = pictures.join("Hideout");
    let first = folder.join("Picture from Claude.png");
    assert_eq!(std::fs::read(&first).unwrap(), fox());
    assert_eq!(
        text_of(&tree, "t0-0-p0-saved"),
        r"Saved as Picture from Claude.png in Pictures\Hideout."
    );
    assert!(find(&tree, "t0-0-p0-img").is_some());
    assert_eq!(
        find(&tree, "t0-0-p0-show").unwrap()["props"]["label"],
        "Show file"
    );
    assert!(
        find(&tree, "t0-2-saved").is_none(),
        "the other picture's own"
    );

    press(&mut app, &panel, "t0-0-p0-show");
    assert_eq!(*revealed.lock().unwrap(), std::slice::from_ref(&first));

    // Again, and the reply's picture: never over a file that is there.
    let tree = press(&mut app, &panel, "t0-0-p0-save");
    assert_eq!(
        text_of(&tree, "t0-0-p0-saved"),
        r"Saved as Picture from Claude (2).png in Pictures\Hideout."
    );
    let tree = press(&mut app, &panel, "t0-2-save");
    assert_eq!(
        text_of(&tree, "t0-2-saved"),
        r"Saved as Picture from Claude (3).png in Pictures\Hideout."
    );
    assert_eq!(
        std::fs::read(folder.join("Picture from Claude (3).png")).unwrap(),
        banner()
    );
    assert_eq!(std::fs::read(&first).unwrap(), fox());

    // The copy is gone: nothing is selected, the picture stays and a line says so.
    std::fs::remove_file(folder.join("Picture from Claude (2).png")).unwrap();
    let tree = press(&mut app, &panel, "t0-0-p0-show");
    assert_eq!(revealed.lock().unwrap().len(), 1);
    assert_eq!(
        text_of(&tree, "t0-0-p0-note"),
        r"Couldn't find the picture Picture from Claude (2).png in Pictures\Hideout. It may have been moved or deleted; search for it in File Explorer."
    );
    assert!(find(&tree, "t0-0-p0-img").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_copy_that_cannot_be_written_says_what_to_do() {
    let root = scratch("save-not");
    let mut app = app_with(&root, &fox_lines());
    let panel = format!("{PANEL}.{ID}");
    hub(&mut app, call(1, "ui.child.open", json!({"panel": panel})));
    made(&mut app);
    flush(&mut app);
    // No Pictures folder known; then a file where the Hideout folder should be.
    let pictures = root.join("Pictures");
    std::fs::create_dir_all(&pictures).unwrap();
    std::fs::write(pictures.join("Hideout"), b"x").unwrap();
    for folder in [None, Some(pictures.clone())] {
        app.set_pictures_folder(folder);
        let tree = press(&mut app, &panel, "t0-0-p0-save");
        assert_eq!(
            text_of(&tree, "t0-0-p0-note"),
            "Couldn't save this picture, because Hideout can't use the folder \
             Pictures\\Hideout. Check that your Pictures folder is on this PC and that neither \
             it nor Hideout in it is a link to another place, then press Save a copy again."
        );
        assert!(find(&tree, "t0-0-p0-saved").is_none());
    }
    // Mended: the same button writes it, and the line goes.
    std::fs::remove_file(pictures.join("Hideout")).unwrap();
    let tree = press(&mut app, &panel, "t0-0-p0-save");
    assert!(find(&tree, "t0-0-p0-note").is_none());
    assert!(find(&tree, "t0-0-p0-saved").is_some());
    // The record no longer holds the picture: nothing is written, and the line says so.
    let record = root
        .join("data")
        .join("transcripts")
        .join(format!("{ID}.jsonl"));
    std::fs::write(&record, b"").unwrap();
    let mut out = hub(&mut app, click(8, &panel, "t0-0-p0-save"));
    out.extend(flush(&mut app));
    let tree = last_tree(&out, &panel).unwrap();
    assert_eq!(
        text_of(&tree, "t0-0-p0-note"),
        "Couldn't save this picture, because Hideout can't read it from this conversation any \
         more. Ask Claude to show it again."
    );
    assert_eq!(
        std::fs::read_dir(pictures.join("Hideout")).unwrap().count(),
        1
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn show_file_under_a_shown_linked_picture_checks_the_file_again() {
    let root = scratch("linked-show");
    let folder = root.join("project");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("fox.png");
    std::fs::write(&file, fox()).unwrap();
    let uri = format!("file:///{}", file.display().to_string().replace('\\', "/"));
    let mut lines = first("Show it.");
    lines.push(reply_link(&uri));
    let mut app = app_in(&root, &folder, &finished(lines));
    let revealed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<PathBuf>::new()));
    let seen = revealed.clone();
    app.set_reveal(std::sync::Arc::new(move |p: &Path| {
        seen.lock().unwrap().push(p.to_path_buf());
        Ok(())
    }));
    let panel = format!("{PANEL}.{ID}");
    hub(&mut app, call(1, "ui.child.open", json!({"panel": panel})));
    made(&mut app);
    let tree = last_tree(&flush(&mut app), &panel).unwrap();
    let show = find(&tree, "t0-0-show").unwrap();
    assert_eq!(show["props"]["label"], "Show file");
    assert!(
        find(&tree, "t0-0-save").is_none(),
        "a linked file is a file already"
    );
    // A press of a button the page doesn't have does nothing.
    let out = hub(&mut app, click(2, &panel, "t0-0-save"));
    assert!(out.iter().any(|m| !m["error"].is_null()), "{out:?}");
    press(&mut app, &panel, "t0-0-show");
    assert_eq!(*revealed.lock().unwrap(), std::slice::from_ref(&file));
    std::fs::remove_file(&file).unwrap();
    let tree = press(&mut app, &panel, "t0-0-show");
    assert_eq!(revealed.lock().unwrap().len(), 1);
    assert!(text_of(&tree, "t0-0-note").starts_with("Couldn't find the picture fox.png in "));
    assert!(find(&tree, "t0-0-img").is_some(), "the picture stays");
    let _ = std::fs::remove_dir_all(&root);
}

// ---------------------------------------------------------------------------------------------
// The vectors for the panels' and the shell's render tests

/// Page `c` with every waiting picture made, and its thumbnails added to `assets`.
fn drawn(mut c: Conversation, assets: &mut BTreeMap<String, Value>) -> Value {
    for (hash, out) in make_all(&mut c) {
        let Outcome::Thumb { thumb, .. } = out else {
            continue;
        };
        assets.insert(
            hash,
            json!({"mime": thumb.mime, "width": thumb.width, "height": thumb.height,
                   "data": b64(&thumb.data)}),
        );
    }
    page(&c)
}

#[test]
fn the_states_are_kept_for_the_render_tests() {
    let mut assets = BTreeMap::new();
    let mut pages = serde_json::Map::new();
    let mut add = |name: &str, tree: Value| {
        check_tree(&tree);
        pages.insert(
            name.into(),
            json!({"title": "Look at fox.png", "tree": tree}),
        );
    };

    let mut lines = first("Look at fox.png and tell me what it is.");
    lines.extend(read_step("r1", "Read fox.png", "image/png", &b64(&fox())));
    lines.push(words("It's a flat orange-red rectangle, 160 by 100."));
    add("step", drawn(folded(&finished(lines.clone())), &mut assets));
    // The same page before the picture is made.
    add("getting", page(&folded(&finished(lines))));

    let mut lines = first("Draw me a banner.");
    lines.push(words("Here is the banner."));
    lines.push(reply_picture("image/png", &b64(&banner())));
    lines.push(words("The orange band is where the title goes."));
    add("reply", drawn(folded(&finished(lines)), &mut assets));

    let mut lines = first("Draw a black square on a clear background.");
    lines.push(words("Done."));
    lines.push(reply_picture("image/png", &b64(&mark())));
    add("clear", drawn(folded(&finished(lines)), &mut assets));

    let mut lines = first("Draw a white square on a clear background.");
    lines.push(words("Done."));
    lines.push(reply_picture("image/png", &b64(&white_mark())));
    add("clear-white", drawn(folded(&finished(lines)), &mut assets));

    let svg = b"<svg xmlns='http://www.w3.org/2000/svg'></svg>";
    let mut lines = first("Show me what you have.");
    lines.extend(read_step("a", "Read logo.svg", "image/svg+xml", &b64(svg)));
    lines.extend(read_step("b", "Read scan.bmp", "image/bmp", "Qk0AAAAA"));
    lines.extend(read_step(
        "c",
        "Read broken.png",
        "image/png",
        "!!not base64!!",
    ));
    lines.push(reply_picture(
        "image/png",
        &"A".repeat(rp::MAX_PICTURE_CHARS + 1),
    ));
    add("refused", drawn(folded(&finished(lines)), &mut assets));

    let mut lines = first("Show all of them.");
    let png = b64(&fox());
    for _ in 0..10 {
        lines.push(reply_picture("image/png", &png));
    }
    add("more", drawn(folded(&finished(lines)), &mut assets));

    // A reply that starts with its picture: still Claude's.
    let mut lines = first("Draw me a banner.");
    lines.push(reply_picture("image/png", &b64(&banner())));
    lines.push(words("That is the banner."));
    add("first", drawn(folded(&finished(lines)), &mut assets));

    add("linked", drawn(folded(&linked_lines()), &mut assets));

    // Save a copy was pressed under each: one written, one not.
    let mut c = folded(&finished({
        let mut lines = first("Look at fox.png and draw me a banner.");
        lines.extend(read_step("r1", "Read fox.png", "image/png", &b64(&fox())));
        lines.push(reply_picture("image/png", &b64(&banner())));
        lines
    }));
    for (key, pic) in c.pics.iter_mut() {
        match key {
            PictureKey::Step(..) => {
                pic.acts.saved = Some(r"C:\dev\Pictures\Hideout\Picture from Claude.png".into());
            }
            PictureKey::Reply(_) => {
                pic.acts.note = Some(rp::words::not_saved(
                    hideout_workbench::saved::Failed::Write,
                    "Claude",
                ));
            }
        }
    }
    add("saved", drawn(c, &mut assets));

    let v = json!({"pages": pages, "assets": assets, "engine": "Claude"});
    let text = serde_json::to_string_pretty(&v).unwrap() + "\n";
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(VECTORS);
    if std::env::var_os("HIDEOUT_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let kept = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        kept.replace("\r\n", "\n") == text,
        "{} is not what the states are now; run with HIDEOUT_BLESS=1 and review the diff",
        path.display()
    );
    // The vector holds no folder of this machine.
    let exe = std::env::current_exe().unwrap();
    let here = exe
        .parent()
        .unwrap()
        .display()
        .to_string()
        .replace('\\', "\\\\");
    assert!(
        !text.contains(&here),
        "the vector names the test binary's folder"
    );
    let _ = service::PANEL;
}
