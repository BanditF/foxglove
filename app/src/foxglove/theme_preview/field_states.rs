//! Text-field edge and focus ring, and a focused unchecked checkbox (#2030), before and after,
//! dark and light: a resting field, a focused one and a disabled one on the ground, a card and a
//! raised row, then unchecked, focused unchecked and checked boxes. Kept with
//! `FOXGLOVE_UI_PREVIEW_DIR` set as `ui-2030-{before,after}-{field-focus,checkbox-focus}-
//! {dark,light}.png`.

use super::{keep, preview_ctx, render_ui};
use crate::foxglove::theme::{self, Choice, ThemedUi};
use egui::{Id, Stroke};

#[derive(Clone, Copy, PartialEq)]
enum Focus {
    Field,
    Checkbox,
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
    if after {
        ui.themed_text_edit(edit)
    } else {
        ui.add(edit)
    }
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
                if focus == Focus::Field && name == "Card" {
                    r.request_focus();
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
        ] {
            let before = shot(choice, false, focus);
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
