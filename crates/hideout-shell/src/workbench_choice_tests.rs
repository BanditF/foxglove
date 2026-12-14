// SPDX-License-Identifier: MIT
//! The hub's `choice` (1797 must-fix 2 and 3), through the real frame code with a mock feed,
//! window-free: `repick` (a pick of the option already shown is sent too, and without it is not),
//! and the combo button's edge, which is 3:1 on what it stands on at rest and the text colour
//! under the pointer, with focus, a press and the open list. The review pictures (at 100% and
//! 150%, light and dark) go to `HIDEOUT_REVIEW_DIR` (files `choice-*.png`).

use super::*;

const LABEL: &str = "Claude on this PC sleeps when unused for";
const OPTIONS: [&str; 7] = [
    "30 seconds",
    "1 minute",
    "2 minutes",
    "5 minutes",
    "10 minutes",
    "30 minutes",
    "1 hour",
];
const REVIEW: (u32, u32) = (900, 560);

/// A Workbench-like page with one choice (and a second without `repick`), `repick` as given.
fn page(repick: Option<Value>) -> Value {
    let mut props = json!({"label": LABEL, "options": OPTIONS, "value": "10 minutes"});
    if let Some(r) = repick {
        props["repick"] = r;
    }
    json!({"type": "column", "id": "workbench", "children": [
        {"type": "markdown", "id": "wb-heading", "props": {"text": "# Workbench"}},
        {"type": "column", "id": "wb-engines", "props": {}, "children": [
            {"type": "markdown", "id": "wb-engines-title", "props": {"text": "## Engines"}},
            {"type": "choice", "id": "wb-engine-sleep", "props": props},
            {"type": "label", "id": "wb-engine-note", "props": {
                "text": "A shorter time frees the graphics card sooner."}}]}]})
}

fn shown(name: &str, repick: Option<Value>) -> Bench {
    let mut v = vector();
    v["own_page"] = page(repick);
    let mut b = Bench::with(temp_dir(&format!("wbchoice-{name}")), v);
    b.size = REVIEW;
    b.register("own_page");
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b
}

/// The changes sent for the box since the last call.
fn sent(b: &mut Bench) -> Vec<Value> {
    b.frames();
    b.router
        .take()
        .into_iter()
        .filter_map(|o| match o {
            Outbound::Event(e) if e.event.node == "wb-engine-sleep" => {
                assert_eq!(e.event.kind, "change");
                Some(e.event.value)
            }
            _ => None,
        })
        .collect()
}

/// Opens the box and presses `option`.
fn pick(b: &mut Bench, option: &str) {
    b.press(&format!("{LABEL}, 10 minutes"));
    b.press(option);
}

#[test]
fn a_pick_of_the_shown_option_is_sent_only_with_repick() {
    for (name, repick, sends) in [
        ("on", Some(json!(true)), true),
        ("off", Some(json!(false)), false),
        ("absent", None, false),
    ] {
        let mut b = shown(name, repick);
        pick(&mut b, "10 minutes");
        let got = sent(&mut b);
        if sends {
            assert_eq!(got, [json!("10 minutes")], "{name}");
        } else {
            assert!(got.is_empty(), "{name}: {got:?}");
        }
        // Any other option is sent in every case, and the name is unchanged.
        let mut b = shown(name, None);
        pick(&mut b, "30 seconds");
        assert_eq!(sent(&mut b), [json!("30 seconds")], "{name}");
    }
}

#[test]
fn a_bad_repick_is_refused_whole_and_the_page_is_not_drawn_from_it() {
    for bad in [json!("true"), json!(1), json!(null), json!([true])] {
        let tree = page(Some(bad.clone()));
        let params: hideout_contract::panel::Register = serde_json::from_value(json!({
            "instance": "i1",
            "panels": [{"id": PAGE, "slot": "page", "title": "Workbench", "icon": "chat",
                        "tree": tree}]}))
        .unwrap();
        let mut host = hideout_panels::PanelHost::default();
        let errors = host.register(M, "Thicket", None, &params);
        assert!(!errors.is_empty(), "{bad} was taken");
        assert!(
            format!("{errors:?}").contains("ui.prop"),
            "{bad}: {errors:?}"
        );
    }
}

/// The pointer's place over the box, in points.
fn over(b: &Bench) -> egui::Pos2 {
    let r = b
        .control(&format!("{LABEL}, 10 minutes"))
        .and_then(|(_, n)| n.bounds())
        .expect("the box is drawn");
    egui::pos2(((r.x0 + r.x1) / 2.0) as f32, ((r.y0 + r.y1) / 2.0) as f32)
}

pub(super) fn click(at: egui::Pos2) -> Vec<Event> {
    let b = |pressed| Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    vec![Event::PointerMoved(at), b(true), b(false)]
}

/// How many Tab presses bring the keyboard focus to the box from a fresh page, counted on the
/// page itself (the hub's own controls come first, so the number is not guessed).
pub(super) fn tabs_to_the_box(b: &mut Bench, node: egui::accesskit::NodeId) -> usize {
    let (w, h) = (b.size.0 as f32, b.size.1 as f32);
    for n in 1..=60 {
        let events = vec![key(Key::Tab, Modifiers::NONE)];
        b.out = b.ctx.run(input(w, h, events), |c| b.hub.frame(c));
        b.out = b.ctx.run(input(w, h, Vec::new()), |c| b.hub.frame(c));
        let focus = b
            .out
            .platform_output
            .accesskit_update
            .as_ref()
            .map(|u| u.focus);
        if focus == Some(node) {
            return n;
        }
    }
    panic!("Tab never reaches the box");
}

/// The event frames of each state of the box, from the frames that settle the page. Focus is
/// real Tab key presses, `tabs` of them, with the pointer away.
pub(super) fn states(at: egui::Pos2, tabs: usize) -> Vec<(&'static str, Vec<Vec<Event>>)> {
    let away = egui::pos2(880.0, 540.0);
    let settle = |mut v: Vec<Vec<Event>>| {
        v.resize(40, Vec::new());
        v
    };
    let mut focus = vec![vec![Event::PointerMoved(away)]];
    for _ in 0..tabs {
        focus.push(vec![key(Key::Tab, Modifiers::NONE)]);
        focus.push(Vec::new());
    }
    let press = Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    };
    vec![
        ("rest", settle(vec![Vec::new(); 4])),
        ("hover", settle(vec![vec![Event::PointerMoved(at)]])),
        ("focus", settle(focus)),
        // Held down, not yet let go.
        (
            "press",
            settle(vec![
                Vec::new(),
                Vec::new(),
                vec![Event::PointerMoved(at), press],
            ]),
        ),
        ("open", settle(vec![Vec::new(), Vec::new(), click(at)])),
    ]
}

/// The pixel in `rgba` (a `w` wide image) at `(x, y)`.
pub(super) fn px(rgba: &[u8], w: u32, x: u32, y: u32) -> crate::theme::Rgb {
    let i = ((y * w + x) * 4) as usize;
    crate::theme::Rgb(rgba[i], rgba[i + 1], rgba[i + 2])
}

/// The outer edges of the button drawn in `rgba`, found from its pixels: the first column in
/// from the left, the first from the right and the first row down from the top, each where the
/// pixel stops being what the button stands on. `r` is its box from the accessibility tree.
fn outer_edges(rgba: &[u8], w: u32, r: egui::accesskit::Rect, ppp: f32) -> (u32, u32, u32) {
    let y = (((r.y0 + r.y1) / 2.0) as f32 * ppp) as u32;
    let (x0, x1) = ((r.x0 as f32 * ppp) as u32, (r.x1 as f32 * ppp) as u32);
    let bg = px(rgba, w, x0 - 2, y);
    let left = (x0..x0 + 12).find(|x| px(rgba, w, *x, y) != bg).unwrap();
    let bg = px(rgba, w, x1 + 6, y);
    let right = (x1 - 20..x1 + 5)
        .rev()
        .find(|x| px(rgba, w, *x, y) != bg)
        .unwrap();
    let (x, y0) = (x0 + 40, (r.y0 as f32 * ppp) as u32);
    let bg = px(rgba, w, x, y0 - 6);
    let top = (y0 - 4..y0 + 12)
        .find(|y| px(rgba, w, x, *y) != bg)
        .unwrap();
    (left, right, top)
}

#[test]
fn renders_the_choice_edge_for_review_and_it_reaches_three_to_one() {
    let mut b = shown("render", None);
    let at = over(&b);
    let (node, _) = b.control(&format!("{LABEL}, 10 minutes")).unwrap();
    let r = b
        .control(&format!("{LABEL}, 10 minutes"))
        .and_then(|(_, n)| n.bounds())
        .unwrap();
    let tabs = tabs_to_the_box(&mut b, node);
    for (ppp, percent) in [(1.0_f32, 100), (1.5, 150)] {
        for (theme, tag, dark) in [
            (ThemeChoice::Dark, "dark", true),
            (ThemeChoice::Light, "light", false),
        ] {
            let mut at_rest = None;
            for (state, frames) in states(at, tabs) {
                let (w, h) = (scaled(REVIEW.0, ppp), scaled(REVIEW.1, ppp));
                let mut hub = shown(&format!("{state}-{percent}-{tag}"), None);
                let draw = |c: &egui::Context| hub.hub.frame(c);
                let Some(rgba) = rasterise_scaled(theme, ppp, (w, h), frames, draw) else {
                    eprintln!("no system font; render test skipped");
                    return;
                };
                save_png(
                    &format!("choice-{state}-{percent}-{tag}.png"),
                    w,
                    h,
                    rgba.clone(),
                );
                // The left edge of the button, mid-height, against what it stands on just
                // outside it. The strongest of the next twelve pixels is the stroke.
                let y = (((r.y0 + r.y1) / 2.0) as f32 * ppp) as u32;
                let x0 = (r.x0 as f32 * ppp) as u32;
                let bg = px(&rgba, w, x0 - 2, y);
                let (edge, best) = (x0..x0 + 12)
                    .map(|x| px(&rgba, w, x, y))
                    .map(|c| (c, crate::theme::contrast(c, bg)))
                    .fold((bg, 0.0), |a, b| if b.1 > a.1 { b } else { a });
                // At rest 3:1; the text colour (far above) under the pointer, with focus, a
                // press and open, and each a clear step from the rest edge.
                let need = if state == "rest" { 3.0 } else { 7.0 };
                assert!(
                    best >= need,
                    "{state} {percent}% dark={dark}: the edge is {best:.2}:1, wanted {need}"
                );
                // The button keeps its outer size and place in every state.
                let edges = outer_edges(&rgba, w, r, ppp);
                if state == "rest" {
                    at_rest = Some((edges, edge));
                } else {
                    let (rest_edges, rest_edge) = at_rest.unwrap();
                    assert_eq!(
                        edges, rest_edges,
                        "{state} {percent}% dark={dark}: the box moved"
                    );
                    let step = crate::theme::contrast(edge, rest_edge);
                    assert!(
                        step >= 2.0,
                        "{state} {percent}% dark={dark}: {step:.2}:1 from the rest edge"
                    );
                }
            }
        }
    }
}

/// A page with `n` options (the shown one is the first), the list open, and the hub's frames.
fn list_of(n: usize) -> Vec<(String, egui::accesskit::Rect)> {
    let options: Vec<String> = (1..=n).map(|i| format!("Option {i:02}")).collect();
    let mut v = vector();
    v["own_page"] = json!({"type": "column", "id": "workbench", "children": [
        {"type": "choice", "id": "wb-engine-sleep", "props": {
            "label": LABEL, "options": options, "value": "Option 01"}}]});
    let mut b = Bench::with(temp_dir(&format!("wbchoice-list-{n}")), v);
    b.size = (900, 900);
    b.register("own_page");
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b.press(&format!("{LABEL}, Option 01"));
    options
        .iter()
        .filter_map(|o| {
            let (_, n) = b.control(o)?;
            Some((o.clone(), n.bounds()?))
        })
        .collect()
}

#[test]
fn a_list_of_seven_shows_all_seven_and_one_of_eleven_scrolls() {
    let cap = |n: usize| {
        // The hub's own look: its fonts and spacing, as the list is drawn.
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        set_theme(&ctx, ThemeChoice::Light);
        let mut h = 0.0;
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                h = hideout_panels::render::choice_list_height(ui, n);
            });
        });
        h
    };
    // The real rows, from the open list: top of the first to the bottom of the last.
    let seven = list_of(7);
    assert_eq!(seven.len(), 7, "{seven:?}");
    let content = |l: &[(String, egui::accesskit::Rect)]| {
        (l.last().unwrap().1.y1 - l.first().unwrap().1.y0) as f32
    };
    assert!(
        content(&seven) <= cap(7),
        "seven rows need {} of {}",
        content(&seven),
        cap(7)
    );
    // The window under the list is tall enough, so only the cap could cut it.
    let eleven = list_of(11);
    assert!(eleven.len() >= 10, "{}", eleven.len());
    assert!(
        content(&eleven) > cap(11),
        "eleven rows ({}) must be cut by the cap ({})",
        content(&eleven),
        cap(11)
    );
    // The cap is ten rows, never more, so ten fit and an eleventh scrolls.
    assert_eq!(cap(11), cap(10));
    assert!(cap(7) < cap(10));
}
