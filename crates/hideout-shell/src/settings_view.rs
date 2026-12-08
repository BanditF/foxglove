// SPDX-License-Identifier: MIT
//! The hub's built-in **Settings** page (#991, the #1087 design review): the page the plans
//! name beside Modules (`hideout-tabs-ux.md`), shown in safe mode too. Sections in order:
//! **Privacy** (what the app watch keeps, and **Forget seen apps**), then **Start with Windows**
//! (H5.2, only when the hub gives it a row), then **Developer** (R5: the **Use dev folders**
//! switch and, while it is on, the folder list; only when the hub gives it a control), then **About** (the version). The hub binary owns the page and its action; this draws it.

use crate::dev_settings::{self, DevApp, DevClick, DevView, Note, Saving};
use crate::startup_switch::{self, Click, Row};
use crate::theme::{Rgb, Tokens};
use eframe::egui::{self, RichText};

pub const ID: &str = "hub.settings";
pub const TITLE: &str = "Settings";
/// A published icon name (the gear).
pub const ICON: &str = "gear";

pub const PRIVACY: &str = "Privacy";
pub const ABOUT: &str = "About";
/// The privacy line (the #1040 review, without examples: the hub names no app, #1087).
pub const PRIVACY_LINE: &str = "Hideout notices when other apps that your apps work with start or \
quit, so their tiles show up. It keeps a list of those apps on this PC only.";
pub const OPEN_LOGS: &str = "Open log folder";
pub const FORGET: &str = "Forget seen apps";
pub const FORGOTTEN: &str =
    "Hideout forgot the apps it has seen. Their tiles hide until the apps start again.";

/// "Hideout 0.3.0".
pub fn version_line(version: &str) -> String {
    format!("{} {version}", crate::PRODUCT)
}

fn c(x: Rgb) -> egui::Color32 {
    egui::Color32::from_rgb(x.0, x.1, x.2)
}

/// A section's label: small and muted, over its card.
fn heading(ui: &mut egui::Ui, t: &Tokens, text: &str) {
    ui.label(
        RichText::new(text)
            .size(crate::kit::SMALL)
            .strong()
            .color(c(t.text_muted)),
    );
}

/// One section of the page: its label, then its rows in a card.
fn section<R>(
    ui: &mut egui::Ui,
    t: &Tokens,
    title: &str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    heading(ui, t, title);
    let r = crate::kit::card(t)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner;
    ui.add_space(crate::kit::SECTION);
    r
}

/// Draws the page without a Start with Windows section.
pub fn settings_ui(ui: &mut egui::Ui, t: &Tokens, version: &str, forgotten: bool) -> bool {
    settings_ui_with(ui, t, version, forgotten, None).forget
}

/// Draws the page with a Start with Windows row and no Developer section.
pub fn settings_ui_with(
    ui: &mut egui::Ui,
    t: &Tokens,
    version: &str,
    forgotten: bool,
    startup: Option<&Row>,
) -> Actions {
    settings_ui_full(ui, t, version, forgotten, startup, None)
}

/// What a frame of the page did.
#[derive(Default)]
pub struct Actions {
    pub forget: bool,
    /// Open log folder was pressed.
    pub logs: bool,
    pub startup: Option<Click>,
    /// A Developer section click (R5).
    pub dev: Option<DevClick>,
}

fn startup_section(ui: &mut egui::Ui, t: &Tokens, row: &Row) -> Option<Click> {
    section(ui, t, startup_switch::HEADING, |ui| {
        startup_rows(ui, t, row)
    })
}

fn startup_rows(ui: &mut egui::Ui, t: &Tokens, row: &Row) -> Option<Click> {
    let mut click = None;
    ui.add(egui::Label::new(RichText::new(&row.status).color(c(t.text))).wrap());
    ui.add_space(8.0);
    if let Some(replaces) = row.dialog {
        // The confirmation: the only way to Turn on. Not now is the first button, so Enter on
        // the opening focus never turns it on by itself.
        egui::Frame::new()
            .stroke(egui::Stroke::new(1.0_f32, c(t.text_muted)))
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(startup_switch::DIALOG_TITLE)
                        .strong()
                        .color(c(t.text)),
                );
                ui.add(
                    egui::Label::new(RichText::new(startup_switch::DIALOG_BODY).color(c(t.text)))
                        .wrap(),
                );
                if row.apps {
                    ui.add(
                        egui::Label::new(
                            RichText::new(startup_switch::dialog_apps(
                                &startup_switch::join_names(&row.app_names),
                                row.app_names.len() <= 1,
                            ))
                            .color(c(t.text)),
                        )
                        .wrap(),
                    );
                }
                if replaces {
                    ui.label(RichText::new(startup_switch::DIALOG_REPLACES).color(c(t.text)));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    // Not now is first and takes the focus when nothing else has it.
                    let not_now = ui.button(startup_switch::DIALOG_CANCEL);
                    if ui.memory(|m| m.focused().is_none()) {
                        not_now.request_focus();
                    }
                    if not_now.clicked() {
                        click = Some(Click::Cancel);
                    }
                    if ui.button(startup_switch::DIALOG_CONFIRM).clicked() {
                        click = Some(Click::Confirm);
                    }
                });
            });
        ui.add_space(8.0);
    }
    ui.horizontal_wrapped(|ui| {
        if row.turn_on && ui.button(startup_switch::TURN_ON).clicked() {
            click = Some(Click::Ask);
        }
        if row.turn_off && ui.button(startup_switch::TURN_OFF).clicked() {
            click = Some(Click::TurnOff);
        }
        if row.remove && ui.button(startup_switch::REMOVE).clicked() {
            click = Some(Click::Remove);
        }
        if let Some(m) = &row.message {
            ui.label(RichText::new(m).color(c(t.text_muted)));
        }
    });
    click
}

/// Where focus goes on the frame after the Remove confirm closes: the row's own **Remove...**
/// first (Cancel, Esc, or a save that failed and left the row), then the fallback row (the next
/// one, else the previous one), else **Add a folder...**.
#[derive(Clone, Default)]
struct DevFocus {
    primary: String,
    fallback: Option<String>,
}

/// What the Developer section keeps between frames (egui temp memory, so the hub holds none).
#[derive(Clone, Default)]
struct DevUi {
    /// The folder the Remove confirm is open for.
    ask: Option<String>,
    /// The confirm was just opened: Cancel takes the focus once.
    fresh: bool,
    focus: Option<DevFocus>,
    /// `focus` had to wait for a save: it moves only if nothing else has the focus by then.
    waited: bool,
    /// The control that was off while its save was on its way, to give the focus back to.
    refocus: Option<egui::Id>,
    /// The switch's state at the last frame.
    seen_on: Option<bool>,
    /// The last change of that state: its number and when it was seen (egui's clock).
    said: Option<(u32, f64)>,
}

/// The bold face when the shell installed one (a context without the shell's fonts, as in some
/// tests, has none, and egui panics on an unknown named family).
fn bold_family(ctx: &egui::Context) -> egui::FontFamily {
    let bold = egui::FontFamily::Name(crate::shell::BOLD_FAMILY.into());
    if ctx.fonts(|f| f.definitions().families.contains_key(&bold)) {
        bold
    } else {
        egui::FontFamily::Proportional
    }
}

/// The Remove confirm (DF1). Cancel is first, filled and focused; Esc and a click outside are
/// Cancel. Returns `Some(true)` for Remove folder, `Some(false)` for Cancel.
fn remove_confirm(
    ctx: &egui::Context,
    t: &Tokens,
    path: &str,
    apps: &[String],
    fresh: bool,
) -> Option<bool> {
    let body = dev_settings::confirm_body(apps);
    let mut answer = None;
    let mut ids: Vec<egui::Id> = Vec::new();
    let modal = egui::Modal::new(egui::Id::new("hideout.dev.remove-confirm"))
        .frame(crate::kit::dialog_frame(&ctx.style()))
        .show(ctx, |ui| {
            // 440 wide at most, and a 16 px margin each side on a narrow window (the dialog frame
            // takes its own padding, so 100 leaves the margin).
            ui.set_width((ctx.content_rect().width() - 100.0).clamp(200.0, 440.0));
            ui.label(
                RichText::new(dev_settings::CONFIRM_TITLE)
                    .heading()
                    .color(c(t.text)),
            );
            ui.add_space(6.0);
            ui.add(
                egui::Label::new(
                    RichText::new(path)
                        .family(bold_family(ui.ctx()))
                        .color(c(t.text)),
                )
                .wrap(),
            );
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(&body).color(c(t.text))).wrap());
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                let cancel = ui.add(
                    egui::Button::new(
                        RichText::new(dev_settings::CONFIRM_CANCEL).color(c(t.on_accent)),
                    )
                    .fill(c(t.accent)),
                );
                if fresh {
                    cancel.request_focus();
                }
                if cancel.clicked() {
                    answer = Some(false);
                }
                let go = ui.add(
                    egui::Button::new(RichText::new(dev_settings::CONFIRM_OK).color(c(t.danger)))
                        .stroke(egui::Stroke::new(1.0_f32, c(t.danger))),
                );
                if go.clicked() {
                    answer = Some(true);
                }
                ids.push(cancel.id);
                ids.push(go.id);
            });
        });
    // Tab stays inside the dialog.
    let (tab, shift) = ctx.input(|i| (i.key_pressed(egui::Key::Tab), i.modifiers.shift));
    if tab
        && !ctx
            .memory(|m| m.focused())
            .is_some_and(|f| ids.contains(&f))
    {
        let to = if shift { ids.last() } else { ids.first() };
        if let Some(to) = to {
            ctx.memory_mut(|m| m.request_focus(*to));
        }
    }
    ctx.accesskit_node_builder(modal.response.id, |n| {
        n.set_role(egui::accesskit::Role::Dialog);
        n.set_label(dev_settings::CONFIRM_TITLE);
        n.set_description(format!("{path}. {body}"));
    });
    if modal.should_close() || crate::dismiss::dismissed(ctx) {
        answer = answer.or(Some(false));
    }
    answer
}

/// Tests: opens the Remove confirm for `path` the way a click on its **Remove...** does.
#[cfg(test)]
pub(crate) fn open_remove_confirm(ctx: &egui::Context, path: &str) {
    ctx.data_mut(|d| {
        d.insert_temp(
            egui::Id::new("hub.dev.ui"),
            DevUi {
                ask: Some(path.into()),
                fresh: true,
                focus: None,
                waited: false,
                ..DevUi::default()
            },
        )
    });
}

/// One app line: "{name} \u{b7} {state}", and **Review...** or **Set up...** after it when the
/// state has one. The line is one label for a screen reader; the link names the app.
fn app_line(ui: &mut egui::Ui, t: &Tokens, app: &DevApp) -> Option<DevClick> {
    let mut click = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        // Needs-attention states read at full strength; the rest are quiet.
        let colour = if app.state.action().is_some() {
            c(t.text)
        } else {
            c(t.text_muted)
        };
        let l = ui.add(egui::Label::new(RichText::new(app.line()).color(colour)).wrap());
        let label = app.label();
        ui.ctx()
            .accesskit_node_builder(l.id, |n| n.set_label(label));
        if let (Some(act), Some(name)) = (app.state.action(), app.action_name()) {
            // The separator is for the eye only: the screen reader gets the line label and the
            // link, not a spoken "dot".
            let dot = ui.label(RichText::new("\u{b7}").color(c(t.text_muted)));
            ui.ctx().accesskit_node_builder(dot.id, |n| n.set_hidden());
            let b = ui.link(RichText::new(act.label()).color(c(t.accent)).underline());
            ui.ctx().accesskit_node_builder(b.id, |n| {
                n.set_role(egui::accesskit::Role::Link);
                n.set_label(name);
            });
            if b.clicked() {
                click = Some(match act {
                    dev_settings::AppAction::Review => DevClick::Review(app.id.clone()),
                    dev_settings::AppAction::SetUp => DevClick::SetUp(app.id.clone()),
                });
            }
        }
    });
    click
}

/// The Developer section (R5): the switch always, the list and its controls only while it is on.
fn dev_section(ui: &mut egui::Ui, t: &Tokens, v: &DevView) -> Option<DevClick> {
    section(ui, t, dev_settings::HEADING, |ui| dev_rows(ui, t, v))
}

/// How long the node that says a state change stays in the tree. No frame is asked for: a stale
/// one goes with the next frame that comes anyway.
const SAID_FOR: f64 = 2.0;

/// A line after an action: a refusal in the problem colour, news in the plain one. `live`:
/// announced politely, like the other pages' notes.
fn note_label(ui: &mut egui::Ui, t: &Tokens, n: &Note, live: bool) {
    let colour = if n.error { c(t.danger) } else { c(t.text) };
    let l = ui.add(egui::Label::new(RichText::new(&n.text).color(colour)).wrap());
    if live {
        ui.ctx().accesskit_node_builder(l.id, |x| {
            x.set_live(egui::accesskit::Live::Polite);
        });
    }
}

/// A checkbox of this section: the empty box must read against the page (3:1), so its border is
/// at full strength.
fn boxed(ui: &mut egui::Ui, t: &Tokens) {
    ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::new(1.5_f32, c(t.text_muted));
}

/// Dev folders are on by default (slice 8b): while on, the section's line only; the **Use dev
/// folders** switch shows only while they are off (`[dev] on = false`), to turn them back on.
/// And what was last said about it.
fn use_switch(ui: &mut egui::Ui, t: &Tokens, v: &DevView, st: &mut DevUi) -> Option<DevClick> {
    let saving = v.saving.as_ref();
    let mut on = v.on;
    if v.on && saving != Some(&Saving::Folders) {
        ui.add(egui::Label::new(RichText::new(dev_settings::INTRO).color(c(t.text_muted))).wrap());
        // "Dev folders are on..." after turning them back on: said once, by SAID_ON below.
        if let Some(n) = &v.switch_note {
            note_label(ui, t, n, n.text != dev_settings::TURNED_ON);
        }
        said_on(ui, v, st);
        return None;
    }
    let changed = ui
        .horizontal_wrapped(|ui| {
            boxed(ui, t);
            let switch = egui::Checkbox::new(&mut on, dev_settings::USE_SWITCH);
            let switch = ui.add_enabled(saving.is_none() && !v.from_env, switch);
            let described = if v.from_env {
                format!("{} {}", dev_settings::USE_SUB, dev_settings::FROM_ENV)
            } else {
                dev_settings::USE_SUB.to_string()
            };
            ui.ctx()
                .accesskit_node_builder(switch.id, |n| n.set_description(described));
            if saving == Some(&Saving::Folders) {
                st.refocus = Some(switch.id);
                saving_label(ui, t);
            }
            switch.changed()
        })
        .inner;
    ui.add(egui::Label::new(RichText::new(dev_settings::USE_SUB).color(c(t.text_muted))).wrap());
    if v.from_env {
        ui.add(
            egui::Label::new(RichText::new(dev_settings::FROM_ENV).color(c(t.text_muted))).wrap(),
        );
    }
    if let Some(n) = &v.switch_note {
        // A change of state is said once, by its own short words below.
        let state_news = n.text == dev_settings::TURNED_ON || n.text == dev_settings::TURNED_OFF;
        note_label(ui, t, n, !state_news);
    }
    said_on(ui, v, st);
    changed.then_some(DevClick::Folders(on))
}

/// "Dev folders on" or "off", said once when the saved state changes.
fn said_on(ui: &mut egui::Ui, v: &DevView, st: &mut DevUi) {
    let now = ui.input(|i| i.time);
    if st.seen_on.replace(v.on).is_some_and(|was| was != v.on) {
        st.said = Some((st.said.map_or(0, |(n, _)| n.wrapping_add(1)), now));
    }
    if let Some((n, _)) = st.said.filter(|(_, at)| now - at < SAID_FOR) {
        let words = if v.on {
            dev_settings::SAID_ON
        } else {
            dev_settings::SAID_OFF
        };
        ui.ctx()
            .accesskit_node_builder(egui::Id::new(("hub.dev.said", n)), |x| {
                x.set_role(egui::accesskit::Role::Status);
                x.set_live(egui::accesskit::Live::Polite);
                x.set_label(words);
            });
    }
}

/// Gives the focus back to the control that was off while its save was on its way, unless the
/// user has moved on to something else meanwhile.
fn give_focus_back(ui: &egui::Ui, saving: Option<&Saving>, st: &mut DevUi) {
    if saving.is_some() {
        return;
    }
    if let Some(id) = st.refocus.take() {
        ui.ctx().memory_mut(|m| {
            if m.focused().is_none() {
                m.request_focus(id);
            }
        });
    }
}

/// "Saving…" at the control that waits, announced politely.
fn saving_label(ui: &mut egui::Ui, t: &Tokens) {
    let l = ui.label(RichText::new(dev_settings::SAVING).color(c(t.text_muted)));
    ui.ctx().accesskit_node_builder(l.id, |x| {
        x.set_live(egui::accesskit::Live::Polite);
    });
}

fn dev_rows(ui: &mut egui::Ui, t: &Tokens, v: &DevView) -> Option<DevClick> {
    let sid = egui::Id::new("hub.dev.ui");
    let mut st: DevUi = ui.data(|d| d.get_temp(sid)).unwrap_or_default();
    let mut click = use_switch(ui, t, v, &mut st);
    if v.on {
        ui.add_space(10.0);
        click = folder_rows(ui, t, v, &mut st).or(click);
    } else {
        // Nothing to ask about or return to: the list's controls are gone.
        st.ask = None;
        st.focus = None;
        st.waited = false;
        off_rows(ui, t, v);
        give_focus_back(ui, v.saving.as_ref(), &mut st);
    }
    ui.data_mut(|d| d.insert_temp(sid, st));
    click
}

/// Off: the listed folders, if any, read-only.
fn off_rows(ui: &mut egui::Ui, t: &Tokens, v: &DevView) {
    if let Some(n) = &v.note {
        note_label(ui, t, n, true);
    }
    if v.folders.is_empty() {
        return;
    }
    ui.add_space(10.0);
    // The note after turning off already says what the off line says.
    if v.switch_note
        .as_ref()
        .is_none_or(|n| n.text != dev_settings::TURNED_OFF)
    {
        ui.add(egui::Label::new(RichText::new(dev_settings::MODE_OFF).color(c(t.text))).wrap());
        ui.add_space(6.0);
    }
    for row in &v.folders {
        ui.add(egui::Label::new(RichText::new(&row.path).color(c(t.text_muted))).wrap());
    }
}

/// On: the list and its controls.
fn folder_rows(ui: &mut egui::Ui, t: &Tokens, v: &DevView, st: &mut DevUi) -> Option<DevClick> {
    let mut click = None;
    // Taken now, applied at the end of this frame: it was set by a click on the frame before.
    // A control that is off while a save is on its way takes no focus, so it waits for that.
    let saving = v.saving.as_ref();
    let pending_focus = match saving {
        Some(_) => {
            st.waited |= st.focus.is_some();
            None
        }
        None => st.focus.take(),
    };
    let waited = saving.is_none() && std::mem::take(&mut st.waited);
    // The folder went (removed elsewhere, or the view changed): its confirm goes with it.
    if st
        .ask
        .as_ref()
        .is_some_and(|p| !v.folders.iter().any(|r| &r.path == p))
    {
        st.ask = None;
    }
    let mut remove_ids: Vec<(String, egui::Id)> = Vec::new();
    ui.label(
        RichText::new(dev_settings::FOLDERS_HEADING)
            .strong()
            .color(c(t.text)),
    );
    ui.add_space(4.0);
    if v.folders.is_empty() {
        ui.label(RichText::new(dev_settings::EMPTY).color(c(t.text_muted)));
    }
    for row in &v.folders {
        // On the page's colour, so a folder stands apart inside the section's card.
        egui::Frame::new()
            .fill(c(t.bg))
            .stroke(egui::Stroke::new(1.0_f32, c(t.border)))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(&row.path).strong().color(c(t.text))).wrap());
                if let Some(parent) = &row.also_inside {
                    ui.add(
                        egui::Label::new(
                            RichText::new(dev_settings::also_inside_line(parent))
                                .color(c(t.text_muted)),
                        )
                        .wrap(),
                    );
                }
                // A problem row says so, and still lists its apps (from what was stored), so
                // the user sees who is affected before choosing Remove.
                if let Some(p) = row.problem {
                    ui.add(egui::Label::new(RichText::new(p.row_line()).color(c(t.danger))).wrap());
                } else if row.apps.is_empty() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(dev_settings::NO_APPS).color(c(t.text_muted)),
                        )
                        .wrap(),
                    );
                }
                for app in &row.apps {
                    if let Some(k) = app_line(ui, t, app) {
                        click = Some(k);
                    }
                }
                ui.add_space(4.0);
                let b = ui
                    .horizontal(|ui| {
                        let remove = egui::Button::new(dev_settings::REMOVE_BUTTON);
                        let b = ui.add_enabled(saving.is_none(), remove);
                        if matches!(saving, Some(Saving::Remove(p)) if *p == row.path) {
                            saving_label(ui, t);
                        }
                        b
                    })
                    .inner;
                let name = dev_settings::remove_name(&row.path);
                ui.ctx().accesskit_node_builder(b.id, |n| {
                    n.set_label(name);
                });
                remove_ids.push((row.path.clone(), b.id));
                // Only asks: nothing is sent until Remove folder.
                if b.clicked() {
                    st.ask = Some(row.path.clone());
                    st.fresh = true;
                }
            });
        ui.add_space(6.0);
    }
    ui.add_space(2.0);
    let mut add_id = None;
    ui.horizontal_wrapped(|ui| {
        let add = ui.add_enabled(saving.is_none(), egui::Button::new(dev_settings::ADD));
        add_id = Some(add.id);
        if add.clicked() {
            click = Some(DevClick::Add);
        }
        if saving == Some(&Saving::Add) {
            st.refocus = Some(add.id);
            saving_label(ui, t);
        } else if let Some(n) = &v.note {
            note_label(ui, t, n, true);
        }
    });
    ui.add_space(10.0);
    let mut restart = v.restart;
    let changed = ui
        .horizontal_wrapped(|ui| {
            boxed(ui, t);
            let switch = egui::Checkbox::new(&mut restart, dev_settings::RESTART_SWITCH);
            let switch = ui.add_enabled(saving.is_none(), switch);
            if saving == Some(&Saving::Restart) {
                st.refocus = Some(switch.id);
                saving_label(ui, t);
            }
            switch.changed()
        })
        .inner;
    if changed {
        click = Some(DevClick::Restart(restart));
    }
    ui.label(RichText::new(dev_settings::RESTART_SUB).color(c(t.text_muted)));
    if let Some(path) = st.ask.clone() {
        let apps = v
            .folders
            .iter()
            .find(|r| r.path == path)
            .map(|r| dev_settings::kept_names(&r.apps))
            .unwrap_or_default();
        let fresh = std::mem::take(&mut st.fresh);
        match remove_confirm(ui.ctx(), t, &path, &apps, fresh) {
            Some(true) => {
                let at = v.folders.iter().position(|r| r.path == path);
                let fallback = at.and_then(|i| {
                    v.folders
                        .get(i + 1)
                        .or_else(|| i.checked_sub(1).and_then(|j| v.folders.get(j)))
                        .map(|r| r.path.clone())
                });
                st.focus = Some(DevFocus {
                    primary: path.clone(),
                    fallback,
                });
                st.ask = None;
                click = Some(DevClick::Remove(path));
                ui.ctx().request_repaint();
            }
            Some(false) => {
                st.focus = Some(DevFocus {
                    primary: path,
                    fallback: None,
                });
                st.ask = None;
                ui.ctx().request_repaint();
            }
            None => {}
        }
    }
    give_focus_back(ui, saving, st);
    if let Some(f) = pending_focus {
        let row = |p: &str| remove_ids.iter().find(|(x, _)| x == p).map(|(_, id)| *id);
        let to = row(&f.primary)
            .or_else(|| f.fallback.as_deref().and_then(row))
            .or(add_id);
        if let Some(to) = to {
            ui.ctx().memory_mut(|m| {
                if !waited || m.focused().is_none() {
                    m.request_focus(to);
                }
            });
        }
    }
    click
}

/// Draws the page. `forgotten`: Forget seen apps was pressed (its line shows beside the button,
/// which stays, so the focus stays on it). `startup`: the Start with Windows row, when the hub
/// has one. `dev`: the Developer section, when the hub has one.
pub fn settings_ui_full(
    ui: &mut egui::Ui,
    t: &Tokens,
    version: &str,
    forgotten: bool,
    startup: Option<&Row>,
    dev: Option<&DevView>,
) -> Actions {
    ui.set_max_width(crate::kit::COLUMN);
    let pressed = section(ui, t, PRIVACY, |ui| {
        ui.add(egui::Label::new(RichText::new(PRIVACY_LINE).color(c(t.text))).wrap());
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let pressed = ui.button(FORGET).clicked();
            if forgotten || pressed {
                ui.label(RichText::new(FORGOTTEN).color(c(t.text_muted)));
            }
            pressed
        })
        .inner
    });
    let startup = startup.and_then(|row| startup_section(ui, t, row));
    let dev = dev.and_then(|v| dev_section(ui, t, v));
    let logs = section(ui, t, ABOUT, |ui| {
        ui.label(RichText::new(version_line(version)).color(c(t.text)));
        ui.add_space(4.0);
        ui.button(OPEN_LOGS).clicked()
    });
    Actions {
        forget: pressed,
        logs,
        startup,
        dev,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_reads_as_the_review_says() {
        assert_eq!((ID, TITLE, ICON), ("hub.settings", "Settings", "gear"));
        assert!(hideout_contract::panel::ICONS.contains(&ICON));
        assert_eq!(version_line("0.3.0"), "Hideout 0.3.0");
        assert_eq!(
            PRIVACY_LINE,
            "Hideout notices when other apps that your apps work with start or quit, so their \
             tiles show up. It keeps a list of those apps on this PC only."
        );
    }
}
