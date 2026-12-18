// SPDX-License-Identifier: MIT
//! The sections the hub adds after a module's page tree (§4.7): **Keys**, one row per
//! `[[actions]]` entry whose `when` is true, with its bound key or Set key (v1.4); and
//! **Settings**, the form generated from `[[settings]]`. A module never draws either.

use crate::model::{PanelHost, PanelKey};
use crate::render::key_chip;
use egui::{RichText, Ui};
use foxglove_plugin::wipe::WipeString;
use hideout_contract::capability::SecretsAccess;
use hideout_contract::module::ModuleSettingKind;
use serde_json::Value;

/// The node id the Settings section answers to (`opens = "settings"` scrolls here).
pub const SETTINGS_ID: &str = "hub.settings";

/// Whether the page `key` gets a generated section at all.
pub fn has_sections(host: &PanelHost, module: &str) -> bool {
    host.manifest(module).is_some_and(|m| {
        m.actions.iter().any(|a| host.when(a.when.as_deref()))
            || m.settings.iter().any(|s| host.when(s.when.as_deref()))
            || !m.secrets.is_empty()
    })
}

/// A page without a Settings section has nothing to bring into view, now or later.
fn no_settings(host: &mut PanelHost, key: &PanelKey) {
    let view = host.view_mut(key);
    if view.focus.as_deref() == Some(SETTINGS_ID) {
        view.focus = None;
    }
}

/// Draws Keys and Settings for the page `key`'s module. Changes go out as `settings.set`
/// ([`PanelHost::set_setting`]); the first draw asks for the values (`settings.get`).
pub fn page_sections_ui(host: &mut PanelHost, ui: &mut Ui, key: &PanelKey) {
    let Some(m) = host.manifest(&key.module).cloned() else {
        no_settings(host, key);
        return;
    };
    let module = key.module.as_str();
    let live = host.panel(key).is_none_or(|p| p.live());
    let actions: Vec<_> = m
        .actions
        .iter()
        .filter(|a| host.when(a.when.as_deref()))
        .collect();
    if !actions.is_empty() {
        egui::CollapsingHeader::new("Keys")
            .id_salt(("hideout.keys", module))
            .default_open(true)
            .show(ui, |ui| {
                // Bound keys are global (the #1087 review): one plain line, always shown.
                ui.label(RichText::new(crate::keys::GLOBAL_LINE).weak());
                egui::Grid::new(("hideout.keys.grid", module))
                    .num_columns(2)
                    .spacing([16.0, 6.0])
                    .show(ui, |ui| {
                        for a in &actions {
                            ui.label(&a.decl.name);
                            key_row(ui, host, module, &a.decl.id, &a.decl.name);
                            ui.end_row();
                            if let Some(note) = host.key_note(module, &a.decl.id) {
                                ui.label("");
                                ui.label(RichText::new(note).color(ui.visuals().error_fg_color));
                                ui.end_row();
                            }
                        }
                    });
            });
    }
    let settings: Vec<_> = m
        .settings
        .iter()
        .filter(|s| host.when(s.when.as_deref()))
        .cloned()
        .collect();
    if settings.is_empty() && m.secrets.is_empty() {
        no_settings(host, key);
        return;
    }
    let values = if settings.is_empty() {
        Default::default()
    } else {
        host.settings_values(module)
    };
    let module_name = host.module_name(module);
    let focus = host
        .view(key)
        .and_then(|v| v.focus.clone())
        .is_some_and(|f| f == SETTINGS_ID);
    let r = egui::CollapsingHeader::new("Settings")
        .id_salt(("hideout.settings", module))
        .default_open(true)
        .open(focus.then_some(true))
        .show(ui, |ui| {
            if !live {
                ui.label(
                    RichText::new(format!(
                        "{module_name} isn't running; settings come back when it is."
                    ))
                    .weak(),
                );
            }
            ui.add_enabled_ui(live, |ui| {
                for s in &settings {
                    let current = values.get(&s.name).cloned().unwrap_or(Value::Null);
                    if let Some(v) = setting_row(ui, host, module, s, &current) {
                        host.set_setting(module, &s.name, v);
                    }
                }
            });
            // Secrets are kept by the hub, so they can be set while the module is down.
            let unread = host
                .secrets_unread_reason(module)
                .filter(|_| !m.secrets.is_empty())
                .map(str::to_string);
            if let Some(why) = &unread {
                ui.label(RichText::new(why).color(ui.visuals().error_fg_color));
            }
            for s in &m.secrets {
                if let Some(v) = secret_row(ui, host, key, module, &s.name, &s.label) {
                    host.set_secret(module, &s.name, v);
                }
            }
            // A refused save can give the reason shown above the rows: it is said once.
            if let Some(n) = host
                .settings_notice
                .get(module)
                .filter(|n| unread.as_ref() != Some(*n))
            {
                ui.label(RichText::new(n).color(ui.visuals().error_fg_color));
            }
        });
    if focus {
        r.header_response.scroll_to_me(Some(egui::Align::TOP));
        host.view_mut(key).focus = None;
    }
}

/// A Keys row's key cell (#991): the bound key with Change and Remove, or **Set key**; while
/// it waits for a key, "Press a key…" with Cancel (the shell hands it the key presses, see
/// [`PanelHost::capture_press`]).
fn key_row(ui: &mut Ui, host: &mut PanelHost, module: &str, action: &str, name: &str) {
    use crate::keys::{stop_setting, CANCEL, CHANGE, PRESS_A_KEY, REMOVE, SET_KEY};
    let row = ui.horizontal(|ui| {
        if host.capturing() == Some((module, action)) {
            ui.label(RichText::new(PRESS_A_KEY).strong());
            let cancel = ui.button(CANCEL);
            // Focus on Cancel: a screen reader says the row is waiting, by the button's name
            // and the refusal as its description; Esc or Enter on it cancels.
            let said = stop_setting(name);
            let note = host.key_note(module, action).map(str::to_string);
            ui.ctx().accesskit_node_builder(cancel.id, |n| {
                n.set_label(said);
                if let Some(note) = note {
                    n.set_description(note);
                }
            });
            if !cancel.has_focus() {
                cancel.request_focus();
            }
            if cancel.clicked() {
                host.cancel_capture();
            }
            return true;
        }
        // After a bind, Esc, Cancel or Remove the focus comes back to this row's first button.
        let focus = host.take_key_focus(module, action);
        match host.key(module, action).map(str::to_string) {
            Some(k) => {
                key_chip(ui, &k);
                let change = ui
                    .small_button(CHANGE)
                    .on_hover_text(format!("{CHANGE} the key for {name}"));
                if focus {
                    change.request_focus();
                }
                if change.clicked() {
                    host.start_capture(module, action);
                }
                if ui
                    .small_button(REMOVE)
                    .on_hover_text(format!("{REMOVE} the key for {name}"))
                    .clicked()
                {
                    host.unbind_key(module, action);
                }
            }
            None => {
                let set = ui.button(SET_KEY);
                if focus {
                    set.request_focus();
                }
                if set.clicked() {
                    host.start_capture(module, action);
                }
            }
        }
        false
    });
    if row.inner && host.capturing() == Some((module, action)) {
        host.note_capture_row(ui.ctx().viewport_id(), row.response.rect);
    }
}

/// One row of the generated form; the new value when the user changed it.
fn setting_row(
    ui: &mut Ui,
    host: &mut PanelHost,
    module: &str,
    s: &hideout_contract::module::ModuleSetting,
    current: &Value,
) -> Option<Value> {
    let id = egui::Id::new(("hideout.setting", module, &s.name));
    match s.kind {
        ModuleSettingKind::Bool => {
            let mut on = current.as_bool().unwrap_or(false);
            crate::render::toggle_box(ui, |ui| ui.checkbox(&mut on, &s.label))
                .changed()
                .then_some(Value::Bool(on))
        }
        ModuleSettingKind::Int => {
            let mut n = current.as_i64().unwrap_or(0);
            let changed = ui
                .horizontal(|ui| {
                    ui.label(&s.label);
                    let mut drag = egui::DragValue::new(&mut n);
                    if let (Some(lo), Some(hi)) = (s.min, s.max) {
                        drag = drag.range(lo..=hi);
                    }
                    ui.add(drag).changed()
                })
                .inner;
            changed.then(|| Value::from(n))
        }
        ModuleSettingKind::Text | ModuleSettingKind::File => {
            // Typed text is kept in egui's memory until Enter or leaving the field sends it.
            let shown = current.as_str().unwrap_or_default().to_string();
            ui.label(&s.label);
            let mut text = ui
                .data_mut(|d| d.get_temp::<String>(id))
                .unwrap_or_else(|| shown.clone());
            let hint = if s.kind == ModuleSettingKind::File {
                "Full path of the file"
            } else {
                ""
            };
            let (r, picked) = ui
                .horizontal(|ui| {
                    let r = crate::render::field_box(ui, |ui| {
                        let edit = egui::TextEdit::singleline(&mut text)
                            .id(id)
                            .hint_text(hint)
                            .desired_width(320.0);
                        ui.add(crate::render::one_line(ui, edit))
                    });
                    // Choose file (v1.4): the system picker with the manifest's filter. The
                    // field stays for pasting a path.
                    let mut picked = None;
                    if s.kind == ModuleSettingKind::File
                        && host.picker.is_some()
                        && ui.button("Choose file").clicked()
                    {
                        picked = host.pick_file(s.filter.as_deref());
                    }
                    (r, picked)
                })
                .inner;
            if let Some(path) = picked {
                ui.data_mut(|d| d.remove::<String>(id));
                return (path != shown).then_some(Value::String(path));
            }
            // Accessibility SetValue (#1755): kept as typed text is, sent on leaving the field.
            let set = crate::render::accept_set_value(ui.ctx(), r.id, &mut text, false);
            if r.changed() || set {
                ui.data_mut(|d| d.insert_temp(id, text.clone()));
            }
            if text != shown {
                crate::card::unsent(ui, &r);
            }
            if r.lost_focus() {
                ui.data_mut(|d| d.remove::<String>(id));
                if text != shown {
                    return Some(Value::String(text));
                }
            }
            None
        }
    }
}

/// Under a secret with no saved value, when one saved earlier exists and isn't used.
pub const SECRET_USED_BEFORE: &str = "Hideout can't be sure this is the same app (for example, \
     an update put it in a new folder), so it doesn't use the value saved before. Enter it again. \
     If you go back to the earlier one, you'll need to enter it there again too.";

/// Under a secret field when the hub doesn't hand the value to the app (#1534): what to do
/// about it. `None` when it does. The line speaks only of what Hideout hands over.
pub fn secret_withheld(name: &str, access: SecretsAccess) -> Option<String> {
    match access {
        SecretsAccess::NotAllowed => Some(format!(
            "Hideout doesn't give this to {name}. Allow “Keep its own secrets” for it on the \
             Apps page."
        )),
        SecretsAccess::NotYet => Some(format!(
            "Hideout doesn't give this to {name} yet. It gets it when it starts again: on the \
             Apps page open More actions on its row, choose Turn off, then choose Turn on."
        )),
        SecretsAccess::Allowed => None,
    }
}

/// Gives the widget `id` its accessible description.
fn describe(ui: &Ui, id: egui::Id, words: String) {
    ui.ctx().accesskit_node_builder(id, |n| {
        n.set_description(words);
    });
}

/// The withheld line, in the attention colour; the words carry the meaning.
fn withheld_label(ui: &mut Ui, line: String) {
    ui.label(RichText::new(line).color(ui.visuals().warn_fg_color));
}

/// One `[[secrets]]` row: a masked field, never filled with the stored value. Once saved it
/// reads "Saved" with **Change**; then **Cancel** goes back to "Saved". The typed text is sent
/// on Enter or **Save**.
fn secret_row(
    ui: &mut Ui,
    host: &mut PanelHost,
    page: &PanelKey,
    module: &str,
    name: &str,
    label: &str,
) -> Option<WipeString> {
    let id = egui::Id::new(("hideout.secret", module, name));
    let changing_id = id.with("changing");
    let saved = host.secret_saved(module, name);
    let changing = ui
        .data(|d| d.get_temp::<bool>(changing_id))
        .unwrap_or(false);
    let withheld = host
        .secrets_withheld(module)
        .and_then(|access| secret_withheld(&host.module_name(module), access));
    ui.label(label);
    if saved && !changing {
        let change = ui
            .horizontal(|ui| {
                ui.label(RichText::new("Saved").weak());
                ui.button("Change")
            })
            .inner;
        if change.clicked() {
            ui.data_mut(|d| d.insert_temp(changing_id, true));
        }
        if let Some(line) = withheld {
            describe(ui, change.id, line.clone());
            withheld_label(ui, line);
        }
        return None;
    }
    // Held by the host, not in egui's memory, so it is wiped when let go (#1835).
    let mut text = host.typed_setting(page, name);
    let (r, save, cancel) = ui
        .horizontal(|ui| {
            let r = crate::render::field_box(ui, |ui| {
                let edit = egui::TextEdit::singleline(&mut text)
                    .id(id)
                    .password(true)
                    .desired_width(240.0);
                ui.add(crate::render::one_line(ui, edit))
            });
            let save = ui
                .add_enabled(!text.0.is_empty(), egui::Button::new("Save"))
                .clicked();
            // After Change, Cancel keeps the saved value and drops what was typed (#991).
            let cancel = saved && ui.button("Cancel").clicked();
            (r, save, cancel)
        })
        .inner;
    // Accessibility SetValue (#1755), as for a plain field.
    crate::render::accept_set_value(ui.ctx(), r.id, &mut text, false);
    crate::render::forget_undo(ui.ctx(), r.id);
    let used_before = host.secret_used_before(module, name);
    let said: Vec<&str> = [
        used_before.then_some(SECRET_USED_BEFORE),
        withheld.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !said.is_empty() {
        describe(ui, r.id, said.join(" "));
    }
    if used_before {
        ui.label(RichText::new(SECRET_USED_BEFORE).weak());
    }
    if let Some(line) = withheld {
        withheld_label(ui, line);
    }
    if cancel {
        ui.data_mut(|d| d.remove::<bool>(changing_id));
        host.keep_typed_setting(page, name, Default::default());
        return None;
    }
    if !text.0.is_empty() {
        crate::card::unsent(ui, &r);
    }
    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    if (save || enter) && !text.0.is_empty() {
        ui.data_mut(|d| d.remove::<bool>(changing_id));
        host.keep_typed_setting(page, name, Default::default());
        return Some(text.0);
    }
    host.keep_typed_setting(page, name, text);
    None
}
