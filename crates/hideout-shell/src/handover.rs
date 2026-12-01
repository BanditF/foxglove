// SPDX-License-Identifier: MIT
//! The words of the hand-over from a standalone copy (first-run plan FR5,
//! `ux-plan-first-run.md` section 2 and decision 5).
//!
//! When an app is open on its own and the user allows it in Hideout, Hideout may close that copy
//! and start the app inside Hideout. The allow dialog says so in one line; if the copy stays open
//! (Hideout was in any doubt, the copy did not close, or someone else answered), a note on the
//! Modules page says the copy is still open and offers **Start again**. A Hideout running as
//! administrator cannot close a copy that is known not to run that way: both lines then say so
//! and name the step that works (quit the app from its tray icon). The app's name always comes
//! from the app's own manifest, never from here, and the one noun is "app". A line shown on the
//! page takes no name when none is known and then says "this app", never the id (#1561).

/// The allow dialog's line, shown only when a standalone copy is open right now.
pub fn dialog_line(app: &str) -> String {
    format!(
        "{app} is open on its own right now. When you allow, Hideout closes that copy and starts \
         {app} inside Hideout. Your settings stay."
    )
}

/// The allow dialog's line when this Hideout runs as administrator and the open copy is known
/// not to: it cannot close that copy.
pub fn admin_dialog_line(app: &str) -> String {
    format!(
        "{app} is open on its own right now. Hideout can't close it while running as \
         administrator. Quit it from its tray icon before you allow. Your settings stay."
    )
}

/// The note when the copy stayed open.
pub fn refusal_line(app: Option<&str>) -> String {
    let app = app.unwrap_or("This app");
    format!("{app} is still open on its own. Quit it from its tray icon, then press Start again.")
}

/// The note when the copy stayed open, this Hideout runs as administrator and the copy is known
/// not to.
pub fn admin_refusal_line(app: Option<&str>) -> String {
    let app = app.unwrap_or("This app");
    format!(
        "{app} is still open on its own. Hideout can't close it while running as administrator. \
         Quit it from its tray icon, then press Start again."
    )
}

/// The quiet line while the copy is being asked to close.
pub fn closing_line(app: Option<&str>) -> String {
    let app = app.unwrap_or("this app");
    format!("Closing the other copy of {app}…")
}

/// The note's one button.
pub const START_AGAIN: &str = "Start again";

/// What a screen reader says for the button: two notes can show at once, so the app is named.
pub fn start_again_label(app: Option<&str>) -> String {
    let app = app.unwrap_or("this app");
    format!("Start {app} again")
}

/// The note on the Modules page after a hand-over that did not happen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// The app's id (what Start again starts).
    pub id: String,
    /// The app's name, from its manifest; `None` when none is known.
    pub name: Option<String>,
    /// This Hideout runs as administrator and the copy is known not to: it cannot close the
    /// copy, and the line says so. Words only.
    pub cannot_close: bool,
}

impl Note {
    pub fn line(&self) -> String {
        if self.cannot_close {
            admin_refusal_line(self.name.as_deref())
        } else {
            refusal_line(self.name.as_deref())
        }
    }
}

#[cfg(windows)]
pub use ui::{closing_ui, note_ui};

#[cfg(windows)]
mod ui {
    use super::{Note, START_AGAIN};
    use crate::theme::{Rgb, Tokens};
    use eframe::egui::{self, RichText};

    fn c(x: Rgb) -> egui::Color32 {
        egui::Color32::from_rgb(x.0, x.1, x.2)
    }

    /// The quiet line while a hand-over is under way (read out politely, no button).
    pub fn closing_ui(ui: &mut egui::Ui, t: &Tokens, app: Option<&str>) {
        let line = ui.label(RichText::new(super::closing_line(app)).color(c(t.text_muted)));
        ui.ctx().accesskit_node_builder(line.id, |n| {
            n.set_live(egui::accesskit::Live::Polite);
        });
        ui.add_space(8.0);
    }

    /// Draws the note above the rows; true when Start again was pressed.
    pub fn note_ui(ui: &mut egui::Ui, t: &Tokens, note: &Note) -> bool {
        let mut again = false;
        egui::Frame::new()
            .fill(c(t.surface))
            .stroke(egui::Stroke::new(1.0_f32, c(t.attention)))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let line = ui.label(RichText::new(note.line()).color(c(t.text)));
                ui.ctx().accesskit_node_builder(line.id, |n| {
                    n.set_live(egui::accesskit::Live::Polite);
                });
                ui.add_space(8.0);
                let button = ui.add(
                    egui::Button::new(RichText::new(START_AGAIN).color(c(t.on_accent)))
                        .fill(c(t.accent)),
                );
                let name = super::start_again_label(note.name.as_deref());
                button.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name)
                });
                if button.clicked() {
                    again = true;
                }
            });
        ui.add_space(8.0);
        again
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_are_the_plans_words_with_the_apps_own_name() {
        assert_eq!(
            dialog_line("Foxglove"),
            "Foxglove is open on its own right now. When you allow, Hideout closes that copy and \
             starts Foxglove inside Hideout. Your settings stay."
        );
        assert_eq!(
            refusal_line(Some("Gizmo")),
            "Gizmo is still open on its own. Quit it from its tray icon, then press Start again."
        );
        assert_eq!(
            admin_dialog_line("Gizmo"),
            "Gizmo is open on its own right now. Hideout can't close it while running as \
             administrator. Quit it from its tray icon before you allow. Your settings stay."
        );
        assert_eq!(
            admin_refusal_line(Some("Gizmo")),
            "Gizmo is still open on its own. Hideout can't close it while running as \
             administrator. Quit it from its tray icon, then press Start again."
        );
    }

    #[test]
    fn the_note_says_administrator_only_when_it_is_told_to() {
        let mut note = Note {
            id: "gizmo".into(),
            name: Some("Gizmo".into()),
            cannot_close: false,
        };
        assert_eq!(note.line(), refusal_line(Some("Gizmo")));
        note.cannot_close = true;
        assert_eq!(note.line(), admin_refusal_line(Some("Gizmo")));
    }

    /// #1561: with no name, each line says "this app" and never the id.
    #[test]
    fn an_app_with_no_name_is_this_app() {
        let id = "com.example.idonly";
        let name = hideout_supervisor::words::app_name(id, id);
        let mut note = Note {
            id: id.into(),
            name: name.map(str::to_owned),
            cannot_close: false,
        };
        let refused =
            "This app is still open on its own. Quit it from its tray icon, then press Start again.";
        assert_eq!(note.line(), refused);
        note.cannot_close = true;
        assert_eq!(
            note.line(),
            "This app is still open on its own. Hideout can't close it while running as \
             administrator. Quit it from its tray icon, then press Start again."
        );
        assert_eq!(
            closing_line(name),
            "Closing the other copy of this app\u{2026}"
        );
        assert_eq!(start_again_label(name), "Start this app again");
        assert_eq!(
            closing_line(Some("Gizmo")),
            "Closing the other copy of Gizmo\u{2026}"
        );
        assert_eq!(start_again_label(Some("Gizmo")), "Start Gizmo again");
        for line in [note.line(), closing_line(name), start_again_label(name)] {
            assert!(!line.contains(id), "{line}");
        }
    }

    #[test]
    fn no_banned_word_and_no_product_name_of_its_own() {
        let words = [
            dialog_line("Gizmo"),
            refusal_line(Some("Gizmo")),
            admin_dialog_line("Gizmo"),
            admin_refusal_line(Some("Gizmo")),
            closing_line(Some("Gizmo")),
            START_AGAIN.to_string(),
            start_again_label(Some("Gizmo")),
            // The dialog's line in safe mode (#1517).
            hideout_supervisor::words::held_copy_open("Gizmo"),
        ];
        for w in &words {
            let l = w.to_lowercase();
            for banned in [
                "module",
                "manifest",
                "grant",
                "capability",
                "pipe",
                "process",
            ] {
                assert!(!l.contains(banned), "{w:?} says {banned}");
            }
            // The only product named besides the app is the hub itself.
            assert!(!l.contains("foxglove"), "{w:?} names an app of its own");
        }
    }
}
