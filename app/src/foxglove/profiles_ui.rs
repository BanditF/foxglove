//! The profile picker at the top of Foxglove's settings, and the rules that switch profiles by
//! the program in front (docs/profiles.md, phases 2-3). While a profile is active, changes to
//! screens, lighting and art are saved into that profile.

use super::theme::ThemedUi;
use std::cell::RefCell;

use super::store::{self, Rule};

#[derive(Default)]
struct UiState {
    /// Read when the settings open and after each change, not every frame.
    rules: Option<(bool, Vec<Rule>)>,
    new_program: String,
    new_profile: String,
    dialog: egui_file_dialog::FileDialog,
    /// What the open file dialog is for: export (with the profiles to write) or import.
    exporting: Option<Vec<String>>,
    /// A profile file read for import, waiting for the user's OK: (text, names, clashes).
    importing: Option<(String, Vec<String>, Vec<String>)>,
    message: Option<String>,
}

thread_local! { static UI: RefCell<UiState> = RefCell::new(UiState::default()); }

/// The profile combo box; switches when another profile is picked.
fn combo(
    ui: &mut egui::Ui,
    id: &str,
    width: Option<f32>,
    names: &[String],
    active: &Option<String>,
    prefix: &str,
) -> Result<(), String> {
    let shown = format!("{prefix}{}", active.as_deref().unwrap_or("Default"));
    let mut chosen = None;
    // One line, cut with "…": a long name never makes the header taller.
    let mut combo = egui::ComboBox::from_id_salt(id)
        .selected_text(shown)
        .truncate();
    if let Some(width) = width {
        combo = combo.width(width);
    }
    let shown_combo = combo.show_ui(ui, |ui| {
        if ui.selectable_label(active.is_none(), "Default").clicked() {
            chosen = Some(None);
        }
        for name in names {
            if ui
                .selectable_label(active.as_deref() == Some(name.as_str()), name)
                .clicked()
            {
                chosen = Some(Some(name.clone()));
            }
        }
    });
    super::theme::named(shown_combo.response, "Profile");
    match chosen.filter(|n| n != active) {
        Some(name) => store::set_active(name.as_deref()).map_err(|e| e.to_string()),
        None => Ok(()),
    }
}

/// The profile picker in the window's header (#535), on every page. Managing profiles stays
/// in App › Profiles.
pub fn header_picker(ui: &mut egui::Ui, width: f32) {
    let (names, active) = store::cached_profiles();
    if let Err(e) = combo(
        ui,
        "foxglove-profile-header",
        Some(width),
        &names,
        &active,
        // In the header it has no label of its own.
        "Profile: ",
    ) {
        eprintln!("Foxglove: can't switch profile: {e}");
    }
}

pub fn picker(ui: &mut egui::Ui) {
    let (names, active) = store::cached_profiles();
    super::settings_ui::section(ui, "Profile", |ui| {
        ui.horizontal(|ui| {
            ui.label("Editing");
            if let Err(e) = combo(ui, "foxglove-profile", None, &names, &active, "") {
                ui.colored_label(ui.visuals().error_fg_color, format!("Can't switch: {e}"));
            }
            if active.is_some() {
                ui.weak("Changes to screens, lights and art are saved in this profile.");
            }
        });
        if names.is_empty() {
            // A rule switches to a profile, so there's nothing to pick until one exists.
            ui.weak("Switch profile by program: import a profile below first.");
        } else {
            egui::CollapsingHeader::new("Switch profile by program")
                .show(ui, |ui| rules(ui, &names));
        }
        egui::CollapsingHeader::new("Share profiles")
            .show(ui, |ui| share(ui, &names, active.as_deref()));
    });
}

/// Export to a `.foxprofile` file, or import one (asking before replacing a profile).
fn share(ui: &mut egui::Ui, names: &[String], active: Option<&str>) {
    UI.with_borrow_mut(|state| {
        state.dialog.update(ui.ctx());
        if let Some(path) = state.dialog.take_picked() {
            match state.exporting.take() {
                Some(export) => {
                    let path = path.with_extension("foxprofile");
                    state.message = Some(match store::export(&export).and_then(|text| std::fs::write(&path, text).map_err(|e| e.to_string())) {
                        Ok(()) => format!("Saved {}", path.display()),
                        Err(e) => format!("Can't export: {e}"),
                    });
                    // Spoken: the file's name, never the whole path; errors cut short.
                    let spoken = match &state.message {
                        Some(m) if m.starts_with("Saved ") => {
                            let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                            format!("Profile saved: {}", name.unwrap_or_default())
                        }
                        Some(m) => super::announce::brief(m),
                        None => String::new(),
                    };
                    super::announce::notice(ui.ctx(), spoken);
                }
                None => {
                    state.importing = None;
                    match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|text| {
                        store::import_names(&text).map(|(names, clashes)| (text, names, clashes))
                    }) {
                        Ok(read) => {
                            let ask = format!("Import {}? Import button below", read.1.join(", "));
                            super::announce::notice(ui.ctx(), super::announce::brief(&ask));
                            state.importing = Some(read);
                        }
                        Err(e) => {
                            let m = format!("Can't import: {e}");
                            super::announce::notice(ui.ctx(), super::announce::brief(&m));
                            state.message = Some(m);
                        }
                    }
                }
            }
        }
        ui.horizontal(|ui| {
            let current = active.map(str::to_string);
            if ui.add_enabled(current.is_some(), egui::Button::new("Export this profile…")).clicked() {
                state.exporting = current.map(|n| vec![n]);
                state.dialog.save_file();
            }
            if ui.add_enabled(!names.is_empty(), egui::Button::new("Export all…")).clicked() {
                state.exporting = Some(names.to_vec());
                state.dialog.save_file();
            }
            if ui.button("Import…").clicked() {
                state.exporting = None;
                state.dialog.pick_file();
            }
        });
        ui.weak("Profile files hold your profiles and their program rules, never this PC's keyboard connection.");
        if let Some((text, incoming, clashes)) = state.importing.clone() {
            ui.label(format!("Import {}?", incoming.join(", ")));
            if !clashes.is_empty() {
                ui.colored_label(ui.visuals().warn_fg_color, format!("This replaces your {}.", clashes.join(", ")));
            }
            ui.horizontal(|ui| {
                if ui.button("Import").clicked() {
                    state.message = Some(match store::import(&text) {
                        Ok(done) => format!("Imported {}", done.join(", ")),
                        Err(e) => format!("Can't import: {e}"),
                    });
                    if let Some(m) = &state.message {
                        super::announce::notice(ui.ctx(), super::announce::brief(m));
                    }
                    state.importing = None;
                    state.rules = None;
                }
                if ui.button("Cancel").clicked() {
                    state.importing = None;
                }
            });
        }
        if let Some(m) = &state.message {
            ui.weak(m);
        }
    });
}

fn rules(ui: &mut egui::Ui, names: &[String]) {
    UI.with_borrow_mut(|state| {
        let (mut auto, mut rules) = state.rules.get_or_insert_with(store::rules).clone();
        let mut changed = ui
            .themed_checkbox(
                &mut auto,
                "Switch automatically when a listed program comes to the front",
            )
            .changed();
        let mut remove = None;
        egui::Grid::new("profile-rules")
            .num_columns(3)
            .show(ui, |ui| {
                for (i, rule) in rules.iter_mut().enumerate() {
                    ui.label(&rule.program);
                    egui::ComboBox::from_id_salt(("profile-rule", i))
                        .selected_text(rule.profile.clone())
                        .show_ui(ui, |ui| {
                            for name in names {
                                changed |= ui
                                    .selectable_value(&mut rule.profile, name.clone(), name)
                                    .changed();
                            }
                        });
                    if ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                    ui.end_row();
                }
            });
        if let Some(i) = remove {
            rules.remove(i);
            changed = true;
        }
        ui.horizontal(|ui| {
            ui.themed_text_edit(
                egui::TextEdit::singleline(&mut state.new_program)
                    .hint_text("game.exe")
                    .desired_width(140.0),
            );
            if let Some(foxglove_devices::facts::Value::Text(front)) =
                super::devices::bus().facts().get("app.foreground")
            {
                if ui
                    .small_button("Program in front")
                    .on_hover_text(&front)
                    .clicked()
                {
                    state.new_program = front;
                }
            }
            if state.new_profile.is_empty() {
                state.new_profile = names.last().cloned().unwrap_or_default();
            }
            egui::ComboBox::from_id_salt("profile-rule-new")
                .selected_text(state.new_profile.clone())
                .show_ui(ui, |ui| {
                    for name in names {
                        ui.selectable_value(&mut state.new_profile, name.clone(), name);
                    }
                });
            let program = state.new_program.trim().to_lowercase();
            if ui
                .add_enabled(!program.is_empty(), egui::Button::new("Add"))
                .clicked()
            {
                rules.retain(|r| r.program != program);
                rules.push(Rule {
                    program,
                    profile: state.new_profile.clone(),
                });
                state.new_program.clear();
                changed = true;
            }
        });
        if changed {
            match store::set_rules(auto, &rules) {
                Ok(()) => state.rules = Some((auto, rules)),
                Err(e) => {
                    ui.colored_label(ui.visuals().error_fg_color, format!("Can't save: {e}"));
                }
            }
        }
    });
}
