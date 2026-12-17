//! Text-field edge and focus ring, and a focused unchecked checkbox (#2030), before and after,
//! dark and light: a resting field, a focused one and a disabled one on the ground, a card and a
//! raised row, then unchecked, focused unchecked and checked boxes. Kept with
//! `FOXGLOVE_UI_PREVIEW_DIR` set as `ui-2030-{before,after}-{field-focus,checkbox-focus}-
//! {dark,light}.png`.

use super::{keep, preview_ctx, render_ui};
use crate::foxglove::theme::{self, Choice, ThemedUi};
use egui::{Id, Stroke};
use std::cell::Cell;

thread_local! {
    /// Draws the fields as the first commit of #2030 did: the ring through `selection.stroke`,
    /// which also coloured the selected text (accent on accent).
    static BROKEN: Cell<bool> = const { Cell::new(false) };
    /// The rect of the "Card" zone's focus field in the last frame.
    static FIELD: Cell<Option<egui::Rect>> = const { Cell::new(None) };
}

#[derive(Clone, Copy, PartialEq)]
enum Focus {
    Field,
    Checkbox,
    /// The focused field has its first word selected.
    Selection,
}

/// The checkbox as it was drawn before #2030: the 3:1 resting edge of #1786, and the solid
/// accent fill when focused or pressed, checked or not.
fn before_checkbox(ui: &mut egui::Ui, checked: &mut bool, text: &str) -> egui::Response {
    let old = ui.visuals().clone();
    let edge = theme::palette(ui).control_edge;
    ui.visuals_mut().widgets.inactive.bg_stroke = Stroke::new(1.0, edge);
    let r = ui.checkbox(checked, text);
    *ui.visuals_mut() = old;
    r
}

fn field(ui: &mut egui::Ui, after: bool, id: &str, text: &str, hint: &str) -> egui::Response {
    let mut text = text.to_owned();
    let edit = egui::TextEdit::singleline(&mut text)
        .id(Id::new(id))
        .hint_text(hint)
        .desired_width(120.0);
    let r = if after {
        ui.themed_text_edit(edit)
    } else if BROKEN.get() {
        let old = ui.visuals().clone();
        let p = theme::palette(ui);
        ui.visuals_mut().widgets.inactive.bg_stroke = Stroke::new(1.0, p.control_edge);
        ui.visuals_mut().selection.stroke = Stroke::new(2.0, p.accent);
        let r = ui.add(edit);
        *ui.visuals_mut() = old;
        r
    } else {
        ui.add(edit)
    };
    if id == "Card-focus" {
        FIELD.set(Some(r.rect));
    }
    r
}

/// Selects "typed" in the field, as a drag or Ctrl+A would.
fn select_first_word(ctx: &egui::Context, id: Id) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(5))));
    state.store(ctx, id);
}

fn zone(ui: &mut egui::Ui, name: &str, fill: egui::Color32, after: bool, focus: Focus) {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(8)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(480.0);
            ui.label(name);
            ui.horizontal(|ui| {
                field(ui, after, &format!("{name}-rest"), "", "Rest");
                let r = field(ui, after, &format!("{name}-focus"), "typed text", "Focus");
                if focus != Focus::Checkbox && name == "Card" {
                    r.request_focus();
                    if focus == Focus::Selection {
                        select_first_word(ui.ctx(), r.id);
                    }
                }
                ui.add_enabled_ui(false, |ui| {
                    field(ui, after, &format!("{name}-off"), "", "Disabled");
                });
            });
            ui.horizontal(|ui| {
                let (mut unchecked, mut other, mut checked) = (false, false, true);
                let one = |ui: &mut egui::Ui, v: &mut bool, label: &str| {
                    if after {
                        ui.themed_checkbox(v, label)
                    } else {
                        before_checkbox(ui, v, label)
                    }
                };
                one(ui, &mut unchecked, "Unchecked");
                let r = one(ui, &mut other, "Focused");
                if focus == Focus::Checkbox && name == "Card" {
                    r.request_focus();
                }
                one(ui, &mut checked, "Checked");
            });
        });
}

fn shot(choice: Choice, after: bool, focus: Focus) -> image::RgbaImage {
    let ctx = preview_ctx();
    theme::apply_choice(&ctx, choice);
    let p = if choice == Choice::Dark {
        *theme::DARK
    } else {
        *theme::LIGHT
    };
    render_ui(&ctx, egui::vec2(520.0, 400.0), p.ground, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        zone(ui, "Ground", p.ground, after, focus);
        zone(ui, "Card", p.surface, after, focus);
        zone(ui, "Raised", p.surface_raised, after, focus);
    })
}

#[test]
fn field_and_checkbox_states_render() {
    for (choice, suffix) in [(Choice::Dark, "dark"), (Choice::Light, "light")] {
        for (focus, name) in [
            (Focus::Field, "field-focus"),
            (Focus::Checkbox, "checkbox-focus"),
            (Focus::Selection, "field-selected"),
        ] {
            // "Before" is the plain theme, except for the selection, where it is the first
            // commit of #2030, whose selected text could not be read.
            BROKEN.set(focus == Focus::Selection);
            let before = shot(choice, false, focus);
            BROKEN.set(false);
            let after = shot(choice, true, focus);
            keep(&format!("ui-2030-before-{name}-{suffix}.png"), &before);
            keep(&format!("ui-2030-after-{name}-{suffix}.png"), &after);
            assert_ne!(
                before, after,
                "{name} {suffix}: the helpers change the render"
            );
        }
    }
}

fn near(px: &image::Rgba<u8>, c: egui::Color32, tol: i32) -> bool {
    [(px.0[0], c.r()), (px.0[1], c.g()), (px.0[2], c.b())]
        .iter()
        .all(|(a, b)| (*a as i32 - *b as i32).abs() <= tol)
}

fn color_at(img: &image::RgbaImage, x: f32, y: f32) -> egui::Color32 {
    let px = img.get_pixel((x * super::PPP) as u32, (y * super::PPP) as u32);
    egui::Color32::from_rgb(px.0[0], px.0[1], px.0[2])
}

/// The focus ring is painted by the helper, so it is measured in the rendered pixels: the
/// middle of its 2 px band on the field's left edge is the accent, and it reaches 3:1 against
/// the card outside and the field's fill inside. Selected text keeps its readable colour on the
/// selection box, which the first commit of #2030 lost.
#[test]
fn the_painted_focus_ring_and_selected_text_are_readable() {
    let contrast = |a: egui::Color32, b: egui::Color32| {
        let l = |c: egui::Color32| {
            let ch = |v: u8| {
                let v = v as f32 / 255.0;
                if v <= 0.03928 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
        };
        let (x, y) = (l(a), l(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    };
    for choice in [Choice::Dark, Choice::Light] {
        let p = if choice == Choice::Dark {
            *theme::DARK
        } else {
            *theme::LIGHT
        };
        let img = shot(choice, true, Focus::Field);
        let rect = FIELD.get().expect("the field was drawn");
        let y = rect.center().y;
        let ring = color_at(&img, rect.left(), y);
        let outside = color_at(&img, rect.left() - 3.0, y);
        let inside = color_at(&img, rect.left() + 3.0, y);
        println!(
            "painted ring {ring:?} vs card {outside:?}: {:.2}, vs fill {inside:?}: {:.2}",
            contrast(ring, outside),
            contrast(ring, inside)
        );
        assert!(near(
            &image::Rgba([ring.r(), ring.g(), ring.b(), 255]),
            p.accent,
            6
        ));
        assert!(contrast(ring, outside) >= 3.0 && contrast(ring, inside) >= 3.0);
        // Nothing moved: the field is as wide as an unfocused one.
        let rest = shot(choice, true, Focus::Checkbox);
        assert_eq!(FIELD.get().unwrap(), rect, "focus does not move the field");
        drop(rest);

        // Selected text: glyphs in the selection stroke colour on the accent box.
        let count_text = |img: &image::RgbaImage| {
            let mut n = 0;
            for yy in (rect.top() + 4.0) as u32..(rect.bottom() - 4.0) as u32 {
                for xx in (rect.left() + 4.0) as u32..(rect.left() + 40.0) as u32 {
                    let px = img.get_pixel(
                        (xx as f32 * super::PPP) as u32,
                        (yy as f32 * super::PPP) as u32,
                    );
                    if near(px, p.on_accent, 40) {
                        n += 1;
                    }
                }
            }
            n
        };
        BROKEN.set(true);
        let broken = shot(choice, false, Focus::Selection);
        BROKEN.set(false);
        let fixed = shot(choice, true, Focus::Selection);
        let (b, a) = (count_text(&broken), count_text(&fixed));
        println!(
            "selected-text pixels, dark {}: before {b}, after {a}",
            p.dark
        );
        assert!(a > 10 && b < 3, "selected text: before {b}, after {a}");
    }
}
