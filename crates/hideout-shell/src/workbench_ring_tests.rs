// SPDX-License-Identifier: MIT
//! #1819 leftovers, through the real frame code, window-free: a focused tab or list row has the
//! 2 px ring painted inside it, and the settings form's file-path and secret fields are as tall
//! as the buttons beside them. Pictures (100% and 150%, light and dark) go to
//! `HIDEOUT_REVIEW_DIR` (files `ring-*.png`, `form-*.png`).

use super::choice::{px, states, tabs_to_the_box};
use super::*;
use crate::theme::{contrast, Rgb};
use egui::accesskit::{NodeId, Role};
use hideout_contract::module::ModuleSettingKind;

const RING: (u32, u32) = (900, 800);

fn page() -> Value {
    json!({"type": "column", "id": "workbench", "children": [
        {"type": "tabs", "id": "wb-tabs", "children": [
            {"type": "column", "id": "a", "props": {"title": "Alpha"}, "children": []},
            {"type": "column", "id": "b", "props": {"title": "Bravo"}, "children": []}]},
        {"type": "list", "id": "wb-list", "props": {"items": ["First row", "Second row"], "value": 1}}]})
}

fn shown(name: &str) -> Bench {
    let mut v = vector();
    v["own_page"] = page();
    let mut b = Bench::with(temp_dir(&format!("wbring-{name}")), v);
    b.size = RING;
    b.register("own_page");
    b.hub.open(TabId::panel(M, PAGE));
    b.frames();
    b
}

/// The child list's page: its rows are the hub's own list rows.
fn listed(name: &str) -> Bench {
    let mut b = Bench::listed(&format!("wbring-{name}"), "own_page", "full");
    b.size = RING;
    b.frames();
    b
}

fn nodes(b: &Bench) -> &[(NodeId, egui::accesskit::Node)] {
    &b.out
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
}

fn target(b: &Bench, tag: &str) -> (NodeId, egui::accesskit::Node) {
    let labelled = |label: &str| {
        b.control(label)
            .unwrap_or_else(|| panic!("no {label}: {:?}", b.said()))
    };
    match tag {
        "tab" => labelled("Bravo"),
        "tab-selected" => labelled("Alpha"),
        "row" => labelled("First row"),
        "row-selected" => labelled("Second row"),
        "rail-search" => labelled(SEARCH_NAME),
        "rail-page" => nodes(b)
            .iter()
            .find(|(_, n)| n.role() == Role::Tab && n.is_selected() == Some(true))
            .cloned()
            .expect("the rail's selected page"),
        "child-row" => nodes(b)
            .iter()
            .find(|(_, n)| n.role() == Role::ListItem)
            .cloned()
            .expect("a child row"),
        _ => unreachable!(),
    }
}

fn close(a: Rgb, b: Rgb) -> bool {
    a.0.abs_diff(b.0) <= 4 && a.1.abs_diff(b.1) <= 4 && a.2.abs_diff(b.2) <= 4
}

#[test]
fn a_focused_tab_or_list_row_has_a_two_pixel_ring_inside_it() {
    for tag in [
        "tab",
        "tab-selected",
        "row",
        "row-selected",
        "rail-search",
        "rail-page",
        "child-row",
    ] {
        let open = |name: &str| {
            if tag == "child-row" {
                listed(name)
            } else {
                shown(name)
            }
        };
        let mut b = open(tag);
        let (node, n) = target(&b, tag);
        let r = n.bounds().unwrap();
        let tabs = tabs_to_the_box(&mut b, node);
        let at = egui::pos2(((r.x0 + r.x1) / 2.0) as f32, ((r.y0 + r.y1) / 2.0) as f32);
        for (ppp, percent) in [(1.0_f32, 100_u32), (1.5, 150)] {
            for (theme, ttag, dark) in [
                (ThemeChoice::Dark, "dark", true),
                (ThemeChoice::Light, "light", false),
            ] {
                let t = theme::tokens(dark);
                // On a selected row whose fill is the accent, the ring is the words' colour.
                let selected = matches!(tag, "tab-selected" | "row-selected");
                let want = if selected { t.on_accent } else { t.accent };
                let (w, h) = (
                    (RING.0 as f32 * ppp).round() as u32,
                    (RING.1 as f32 * ppp).round() as u32,
                );
                for (state, frames) in states(at, tabs) {
                    if !matches!(state, "rest" | "focus") {
                        continue;
                    }
                    let mut hub = open(&format!("{tag}-{state}-{percent}-{ttag}"));
                    let draw = |c: &egui::Context| hub.hub.frame(c);
                    let Some(rgba) = rasterise_scaled(theme, ppp, (w, h), frames, draw) else {
                        eprintln!("no system font; render test skipped");
                        return;
                    };
                    let x = ((r.x0 + r.x1) / 2.0 * f64::from(ppp)) as u32;
                    let y0 = (r.y0 * f64::from(ppp)).round() as u32;
                    let row = |d: u32| px(&rgba, w, x, y0 + d);
                    let case = format!("{tag} {state} {percent}% {ttag}");
                    if state == "rest" {
                        let at_ring = if selected {
                            row((2.0 * ppp) as u32)
                        } else {
                            row(1)
                        };
                        assert!(!close(at_ring, want), "{case}: a ring at rest");
                        continue;
                    }
                    save_png(
                        &format!("ring-{tag}-{percent}-{ttag}.png"),
                        w,
                        h,
                        rgba.clone(),
                    );
                    // 2 points: two whole pixels at 100%, three at 150%. On an accent fill the
                    // ring starts its own width in, with the fill showing outside it.
                    let start = if selected { (2.0 * ppp) as u32 } else { 0 };
                    if selected {
                        // Past the 1 px border, before the ring.
                        assert!(
                            close(row(start - 1), t.accent),
                            "{case}: no fill outside the ring"
                        );
                    }
                    for d in start..start + 2 {
                        assert!(close(row(d), want), "{case}: row {d} is {:?}", row(d));
                    }
                    let past = row(start + 4);
                    assert!(!close(past, want), "{case}: the ring is too wide");
                    // Inside the row or beside it, the ring stands out.
                    let against = contrast(want, past);
                    assert!(against >= 3.0, "{case}: {against:.2}:1");
                }
            }
        }
    }
}

/// Selected text keeps its own colour: the ring is painted, `selection.stroke` is not changed.
#[test]
fn the_ring_leaves_the_colour_of_selected_text_alone() {
    let b = shown("selection");
    for (dark, choice) in [(true, ThemeChoice::Dark), (false, ThemeChoice::Light)] {
        set_theme(&b.ctx, choice);
        let v = b.ctx.style().visuals.clone();
        assert_eq!(v.selection.stroke.color, c(theme::tokens(dark).on_accent));
        assert_eq!(v.selection.stroke.width, 1.0);
    }
}

#[test]
fn the_settings_forms_file_and_secret_fields_are_as_tall_as_their_buttons() {
    use hideout_panels::{page_sections_ui, panel_ui};
    for (dark, choice, ttag) in [
        (true, ThemeChoice::Dark, "dark"),
        (false, ThemeChoice::Light, "light"),
    ] {
        for (ppp, percent) in [(1.0_f32, 100_u32), (1.5, 150)] {
            let t = theme::tokens(dark);
            let mut checked = Vec::new();
            // Each module is found by what its page draws, not by its name.
            for (button, tag) in [("Choose file", "file"), ("Save", "password")] {
                let (mut host, ids) = review_modules();
                host.picker = Some(hideout_panels::model::Picker(Box::new(|_| None)));
                let id = ids
                    .iter()
                    .find(|i| {
                        let m = host.manifest(i).expect("a review module's manifest");
                        if tag == "file" {
                            m.settings.iter().any(|s| s.kind == ModuleSettingKind::File)
                        } else {
                            !m.secrets.is_empty()
                        }
                    })
                    .unwrap_or_else(|| panic!("no module with a {tag} field"))
                    .clone();
                host.secrets_result(&id, Default::default());
                host.set_fact(&format!("module.{id}.state"), json!("running"));
                let page = host.navigate(&id, "page").expect("the module's page");
                let (w, h) = ((720.0 * ppp).round() as u32, (640.0 * ppp).round() as u32);
                let fill = egui::Frame::new()
                    .fill(c(t.bg))
                    .inner_margin(egui::Margin::same(16));
                let mut found = Vec::new();
                let Some(rgba) =
                    rasterise_scaled(choice, ppp, (w, h), vec![Vec::new(); 6], |ctx| {
                        egui::CentralPanel::default().frame(fill).show(ctx, |ui| {
                            panel_ui(&mut host, ui, &page);
                            page_sections_ui(&mut host, ui, &page);
                        });
                    })
                else {
                    eprintln!("no system font; render test skipped");
                    return;
                };
                save_png(&format!("form-{tag}-{percent}-{ttag}.png"), w, h, rgba);
                // The same page in a context whose accessibility tree can be read.
                let ctx = egui::Context::default();
                install_fonts(&ctx);
                set_theme(&ctx, choice);
                ctx.enable_accesskit();
                ctx.set_pixels_per_point(ppp);
                for _ in 0..4 {
                    let out = ctx.run(input(720.0, 640.0, Vec::new()), |ctx| {
                        egui::CentralPanel::default().frame(fill).show(ctx, |ui| {
                            panel_ui(&mut host, ui, &page);
                            page_sections_ui(&mut host, ui, &page);
                        });
                    });
                    if let Some(u) = out.platform_output.accesskit_update {
                        found = u.nodes;
                    }
                }
                let buttons: Vec<_> = found
                    .iter()
                    .filter(|(_, n)| n.role() == Role::Button && n.label() == Some(button))
                    .map(|(_, n)| n.bounds().unwrap())
                    .collect();
                assert!(!buttons.is_empty(), "{tag}: no {button}");
                for k in buttons {
                    let f = found
                        .iter()
                        .filter(|(_, n)| matches!(n.role(), Role::TextInput | Role::PasswordInput))
                        .map(|(_, n)| n.bounds().unwrap())
                        .find(|f| f.y0 < k.y1 && f.y1 > k.y0)
                        .unwrap_or_else(|| panic!("{tag}: no field beside {button}"));
                    let (field, btn) = (f.y1 - f.y0, k.y1 - k.y0);
                    eprintln!("{tag} {percent}% {ttag}: field {field} button {btn}");
                    assert!(
                        (field - btn).abs() < 0.01,
                        "{tag}: field {field} button {btn}"
                    );
                    assert!((f.y0 - k.y0).abs() < 0.01, "{tag}: tops differ");
                    checked.push(tag);
                }
            }
            assert!(checked.contains(&"file") && checked.contains(&"password"));
        }
    }
}
