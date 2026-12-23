// SPDX-License-Identifier: MIT
//! Drawing for the module permission dialog (#1178), from the words and rules of
//! `permission_dialog`: the dialog, the header lines and the Permissions section. Drawn by the
//! hub, never by a module panel. Same frame as the keyboard grant (`keyboard_grant_ui`): a modal,
//! Not now focused and carrying the accent fill, Esc / close / Enter on the focused Not now
//! answer Not now, Tab stays inside.

use crate::dismiss::dismissed;
use crate::egui;
use crate::keyboard_grant::{DIALOG_FOOTER, DIALOG_ITEMS, OWN_PERMISSION};
use crate::keyboard_grant_ui::rgb as c;
use crate::permission_dialog::{
    earlier_label, item_mark, keyboard_line, needs_ok_heading, All, FirstRun, Group, ItemWord,
    KeepAnswer, KeepConfirm, PermAnswer, PermDialog, PermHeader, Section, ARGS_NOTE,
    ARGS_OPEN_LINES, CANCEL, CHANGE, FIRST_RUN_INTRO, HIDE, HISTORY_SHOWN, KEEP_CONFIRM_CARE,
    KEEP_CONFIRM_OK, KEEP_CONFIRM_TITLE, KEEP_LABEL, NETWORK_INFO, NOT_NOW, NO_SWITCH,
    NO_SWITCH_LINE, SHOW, TURN_ALL_OFF, TURN_OFF, UNDERSTAND,
};
use crate::theme::Tokens;

/// Where the dialog keeps whether the list overflowed last frame.
pub(crate) const LIST_OVERFLOW: &str = "hideout.permission-dialog.overflow";

/// Where it keeps which scroll is live (`true`: the whole body; `false`: the list), the pinned
/// error line's rect and where the body ends, for the tests.
pub(crate) const MODE_BODY: &str = "hideout.permission-dialog.mode-body";
pub(crate) const ERROR_RECT: &str = "hideout.permission-dialog.error-rect";
pub(crate) const BODY_BOTTOM: &str = "hideout.permission-dialog.body-bottom";

/// Where it keeps how far the list is scrolled (points), for the tests.
pub(crate) const LIST_OFFSET: &str = "hideout.permission-dialog.offset";

/// Whether content of `content_h` is cut by a scroll area `view_h` high.
pub(crate) fn list_overflows(content_h: f32, view_h: f32) -> bool {
    content_h > view_h + 0.5
}

/// A solid bar for this list only, drawn in the text colour at rest, on hover and while dragged
/// (3:1 or better on the surface in both themes), on a visible track. The accent stays on the
/// buttons. The track is the scope's `extreme_bg_color`.
fn list_bar_style(ui: &mut egui::Ui, t: &Tokens) {
    ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
    let v = ui.visuals_mut();
    v.widgets.inactive.bg_fill = c(t.text_muted);
    v.widgets.hovered.bg_fill = c(t.text);
    v.widgets.active.bg_fill = c(t.text);
    v.extreme_bg_color = c(crate::theme::meter_track(t, t.surface));
}

/// Page Up / Page Down (no modifier: Ctrl+Page is the tab strip's) scroll the list by nine
/// tenths of a view, without moving focus. The dialog has no text field to type in.
fn page_keys(ui: &mut egui::Ui) {
    let page = ui.clip_rect().height().max(40.0) * 0.9;
    // The key event's own modifiers: a Page key with Ctrl, Shift or Alt is someone else's.
    let bare = |key: egui::Key| {
        ui.input(|i| {
            i.events.iter().any(|e| {
                matches!(e, egui::Event::Key { key: k, pressed: true, modifiers, .. }
                    if *k == key && modifiers.is_none())
            })
        })
    };
    let (up, down) = (bare(egui::Key::PageUp), bare(egui::Key::PageDown));
    let dy = match (up, down) {
        (true, false) => page,
        (false, true) => -page,
        _ => return,
    };
    ui.scroll_with_delta(egui::vec2(0.0, dy));
}

/// Where the dialog remembers which row had the focus last frame.
const LIST_FOCUS: &str = "hideout.permission-dialog.focus";

/// Brings a row that just got the keyboard focus (Tab) into the list's view: egui does not do it
/// on its own. `from` is how many ids were pushed before the list was drawn.
fn scroll_focused_row(ui: &egui::Ui, ids: &[egui::Id], from: usize) {
    let ctx = ui.ctx();
    let focus_id = egui::Id::new(LIST_FOCUS);
    let now = ctx
        .memory(|m| m.focused())
        .filter(|f| ids[from..].contains(f));
    let before = ctx
        .data(|m| m.get_temp::<Option<egui::Id>>(focus_id))
        .flatten();
    if now != before {
        ctx.data_mut(|m| m.insert_temp(focus_id, now));
        if let Some(r) = now.and_then(|f| ctx.read_response(f)) {
            r.scroll_to_me(None);
        }
    }
}

fn group_colour(t: &Tokens, g: Group) -> egui::Color32 {
    c(match g {
        Group::Sensitive | Group::CantBeAllowed => t.danger,
        Group::MakeChanges => t.attention,
        Group::AnswerQuestions | Group::ShareStatus => t.text_muted,
    })
}

/// Text one point under body size (the old `.small()` was about 9 px).
fn fine(ui: &egui::Ui, text: impl Into<String>) -> egui::RichText {
    let body = ui
        .style()
        .text_styles
        .get(&egui::TextStyle::Body)
        .map_or(14.0, |f| f.size);
    egui::RichText::new(text).size(body - 1.0)
}

fn check(ui: &mut egui::Ui, on: &mut bool, text: impl Into<egui::WidgetText>) -> egui::Response {
    hideout_panels::render::toggle_box(ui, |ui| ui.checkbox(on, text))
}

/// Height the dialog's frame and margins take beyond its content, kept clear of the 80% cap.
const FRAME_SLACK: f32 = 76.0;

/// The dialog frame's own margins and stroke (about 50) plus 16 of window left clear on each
/// side: what the whole dialog needs beyond its content once the list is at its floor.
const CHROME: f32 = 82.0;

/// The least the list is squeezed to before the whole body scrolls instead: three rows.
fn list_floor(ctx: &egui::Context) -> f32 {
    let s = ctx.style();
    3.0 * (s.spacing.interact_size.y + s.spacing.item_spacing.y)
}

/// What the list drew: its whole height, the height it showed, whether it was cut, its offset.
struct ListOut {
    content_h: f32,
    view_h: f32,
    overflow: bool,
    offset: Option<f32>,
}

/// What the scrolling part of the dialog drew (everything above the pinned footer).
struct BodyOut {
    body_h: f32,
    list: ListOut,
}

/// The dialog. `first`: the first frame, when Not now takes the focus.
pub fn perm_dialog_ui(
    ctx: &egui::Context,
    t: &Tokens,
    d: &mut PermDialog,
    first: bool,
) -> Option<PermAnswer> {
    perm_dialog_ids(ctx, t, d, first).0
}

/// [`perm_dialog_ui`] and the focusable widgets in Tab order (for the focus-trap test); the last
/// two are Allow and Not now.
pub(crate) fn perm_dialog_ids(
    ctx: &egui::Context,
    t: &Tokens,
    d: &mut PermDialog,
    first: bool,
) -> (Option<PermAnswer>, Vec<egui::Id>) {
    let mut answer = None;
    let mut ids: Vec<egui::Id> = Vec::new();
    let screen_h = ctx.content_rect().height();
    // The height of everything but the list, as drawn last frame; the first frame guesses.
    let fixed_id = egui::Id::new("hideout.permission-dialog.fixed");
    let fixed: f32 = ctx.data(|m| m.get_temp::<f32>(fixed_id)).unwrap_or(250.0);
    // The pinned footer's height and the list's whole height, also from last frame.
    let foot_id = egui::Id::new("hideout.permission-dialog.foot");
    let foot_h: f32 = ctx.data(|m| m.get_temp::<f32>(foot_id)).unwrap_or(90.0);
    let full_id = egui::Id::new("hideout.permission-dialog.list-full");
    let list_full: f32 = ctx.data(|m| m.get_temp::<f32>(full_id)).unwrap_or(f32::MAX);
    // Which scrolls: the list alone while the window leaves it room for its floor (three rows);
    // below that the list stops scrolling and the whole body (title to binding lines) scrolls
    // instead, so only one scroll area is ever live (no nested trap). The footer is outside both.
    let body_scrolls = fixed - FRAME_SLACK + list_floor(ctx).min(list_full) + CHROME > screen_h;
    let body_max = (screen_h - CHROME - foot_h).max(60.0);
    // After the live scroll area changes, the row that has the focus is scrolled into view again.
    let mode_id = egui::Id::new(MODE_BODY);
    if ctx.data(|m| m.get_temp::<bool>(mode_id)) != Some(body_scrolls) {
        ctx.data_mut(|m| {
            m.insert_temp(mode_id, body_scrolls);
            m.remove_temp::<Option<egui::Id>>(egui::Id::new(LIST_FOCUS));
        });
    }
    // With room to spare the list keeps its old 140 pt: the three-row floor is only a minimum.
    let list_min = list_floor(ctx).max(140.0_f32.min(screen_h - CHROME - (fixed - FRAME_SLACK)));
    let title = d.title();
    let modal = egui::Modal::new(egui::Id::new("hideout.permission-dialog"))
        .frame(crate::kit::dialog_frame(&ctx.style()))
        .show(ctx, |ui| {
            ui.set_width(620.0_f32.min(ctx.content_rect().width() - 92.0));
            // The bar is drawn solid only while something overflows (last frame's answer), so a
            // fitting list or body reserves no bar width. Both modes share the flag: only one of
            // them scrolls at a time.
            let overflow_id = egui::Id::new(LIST_OVERFLOW);
            let overflowed = ctx
                .data(|m| m.get_temp::<bool>(overflow_id))
                .unwrap_or(false);
            let mut body = |ui: &mut egui::Ui, whole: bool| -> BodyOut {
                let top = ui.cursor().top();
                if whole && overflowed {
                    page_keys(ui);
                }
                ui.label(egui::RichText::new(&title).heading().color(c(t.text)));
                ui.add_space(6.0);
                for (i, line) in d.reason_lines().iter().enumerate() {
                    let rt = egui::RichText::new(line).color(c(t.attention));
                    ui.label(if i == 0 { rt.strong() } else { rt });
                }
                if d.reason.is_some() || !d.before_lines().is_empty() {
                    ui.add_space(6.0);
                }
                head_ui(ui, t, d, &mut ids);
                ui.add_space(6.0);
                let list = if whole {
                    let y0 = ui.cursor().top();
                    list_ui(ui, t, d, &mut ids);
                    let h = ui.cursor().top() - y0;
                    ListOut {
                        content_h: h,
                        view_h: h,
                        overflow: false,
                        offset: None,
                    }
                } else {
                    // Scrolls inside when the list is taller than the window allows; the buttons
                    // stay. egui's default bar is invisible until hover, so a cut list looked
                    // finished (#2041): while the list overflows, its own bar is drawn solid.
                    // Other scroll areas keep the theme's bar. The overflow is last frame's.
                    let scroll = ui
                        .scope(|ui| {
                            // The bar's colours are the scope's; the rows keep the dialog's own.
                            let keep = ui.style().clone();
                            if overflowed {
                                list_bar_style(ui, t);
                            }
                            egui::ScrollArea::vertical()
                                .max_height((screen_h * 0.8 - fixed).max(list_min))
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    *ui.style_mut() = (*keep).clone();
                                    if overflowed {
                                        page_keys(ui);
                                    }
                                    let from = ids.len();
                                    list_ui(ui, t, d, &mut ids);
                                    scroll_focused_row(ui, &ids, from);
                                })
                        })
                        .inner;
                    let view_h = scroll.inner_rect.height();
                    ListOut {
                        content_h: scroll.content_size.y,
                        view_h,
                        overflow: list_overflows(scroll.content_size.y, view_h),
                        offset: Some(scroll.state.offset.y),
                    }
                };
                ui.add_space(8.0);
                ui.separator();
                binding_ui(ui, t, d, &mut ids, false);
                if whole {
                    // Tab into a row or checkbox below the fold brings it into view.
                    scroll_focused_row(ui, &ids, 0);
                }
                BodyOut {
                    body_h: ui.cursor().top() - top,
                    list,
                }
            };
            let out = if body_scrolls {
                let scroll = ui
                    .scope(|ui| {
                        let keep = ui.style().clone();
                        if overflowed {
                            list_bar_style(ui, t);
                        }
                        egui::ScrollArea::vertical()
                            .id_salt("hideout.permission-dialog.body")
                            .max_height(body_max)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                *ui.style_mut() = (*keep).clone();
                                body(ui, true)
                            })
                    })
                    .inner;
                let mut out = scroll.inner;
                out.list.overflow =
                    list_overflows(scroll.content_size.y, scroll.inner_rect.height());
                out.list.offset = Some(scroll.state.offset.y);
                out
            } else {
                body(ui, false)
            };
            if let Some(o) = out.list.offset {
                ctx.data_mut(|m| m.insert_temp(egui::Id::new(LIST_OFFSET), o));
            }
            if out.list.overflow != overflowed {
                ctx.data_mut(|m| m.insert_temp(overflow_id, out.list.overflow));
                ctx.request_repaint();
            }
            ctx.data_mut(|m| m.insert_temp(full_id, out.list.content_h));
            // Pinned: the error line and the buttons stay in view whatever the body does.
            ctx.data_mut(|m| m.insert_temp(egui::Id::new(BODY_BOTTOM), ui.cursor().top()));
            let foot_top = ui.cursor().top();
            if body_scrolls {
                // The body is cut here: a rule marks where it ends and the buttons begin.
                ui.add_space(4.0);
                ui.separator();
            }
            if let Some(e) = &d.error {
                ui.add_space(4.0);
                let l = ui.label(egui::RichText::new(e).color(c(t.attention)));
                ctx.data_mut(|m| m.insert_temp(egui::Id::new(ERROR_RECT), l.rect));
                ui.ctx().accesskit_node_builder(l.id, |n| {
                    n.set_live(egui::accesskit::Live::Polite);
                });
            }
            ui.add_space(12.0);
            let code = format!("List code {}", d.code);
            let small = |ui: &mut egui::Ui| {
                ui.add(egui::Label::new(fine(ui, code).color(c(t.text_muted))).selectable(true));
            };
            crate::kit::dialog_footer(ui, small, |ui| {
                let allow = ui.add(
                    egui::Button::new(egui::RichText::new(d.allow_label()).color(c(t.accent)))
                        .stroke(egui::Stroke::new(1.0_f32, c(t.accent))),
                );
                if allow.clicked() {
                    answer = Some(PermAnswer::Allow(d.allowed()));
                }
                let not_now = ui.add(
                    egui::Button::new(egui::RichText::new(NOT_NOW).color(c(t.on_accent)))
                        .fill(c(t.accent)),
                );
                if first {
                    not_now.request_focus();
                }
                if not_now.clicked() {
                    answer = Some(PermAnswer::NotNow);
                }
                ids.push(allow.id);
                ids.push(not_now.id);
            });
            let foot = ui.cursor().top() - foot_top;
            ui.ctx().data_mut(|m| {
                m.insert_temp(foot_id, foot);
                m.insert_temp(
                    fixed_id,
                    (out.body_h + foot - out.list.view_h + FRAME_SLACK).max(120.0),
                );
            });
        });
    // Tab wraps inside: out of the dialog it goes to the first widget (the last with Shift).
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
    let said = d.said();
    ctx.accesskit_node_builder(modal.response.id, |n| {
        n.set_role(egui::accesskit::Role::Dialog);
        n.set_label(title);
        n.set_description(said);
    });
    if modal.should_close() || dismissed(ctx) {
        answer = answer.or(Some(PermAnswer::NotNow));
    }
    (answer, ids)
}

/// What the first-run dialog answered: Allow carries each section's own choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FirstRunAnswer {
    Allow(Vec<(String, crate::permission_dialog::Allowed)>),
    NotNow,
}

pub fn first_run_dialog_ui(
    ctx: &egui::Context,
    t: &Tokens,
    d: &mut FirstRun,
    first: bool,
) -> Option<FirstRunAnswer> {
    first_run_dialog_ids(ctx, t, d, first).0
}

/// The first-run review (UX cut 3): one dialog, a section per app. Every section keeps its own
/// list, its own "I understand" for sensitive items and its own keep box; Allow sends each
/// section's own list code with its own counted items. Not now, Esc and close grant nothing.
pub(crate) fn first_run_dialog_ids(
    ctx: &egui::Context,
    t: &Tokens,
    d: &mut FirstRun,
    first: bool,
) -> (Option<FirstRunAnswer>, Vec<egui::Id>) {
    let mut answer = None;
    let mut ids: Vec<egui::Id> = Vec::new();
    let screen_h = ctx.content_rect().height();
    let title = d.title();
    let modal = egui::Modal::new(egui::Id::new("hideout.first-run-dialog"))
        .frame(crate::kit::dialog_frame(&ctx.style()))
        .show(ctx, |ui| {
            ui.set_width(620.0_f32.min(ctx.content_rect().width() - 92.0));
            ui.label(egui::RichText::new(&title).heading().color(c(t.text)));
            ui.add_space(6.0);
            ui.label(FIRST_RUN_INTRO);
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .max_height((screen_h * 0.8 - 190.0).max(160.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for sec in d.sections.iter_mut() {
                        ui.push_id(sec.id.clone(), |ui| {
                            ui.add_space(8.0);
                            ui.separator();
                            let head =
                                ui.label(egui::RichText::new(&sec.name).heading().color(c(t.text)));
                            let said = format!("{}, its permissions", sec.name);
                            ui.ctx()
                                .accesskit_node_builder(head.id, |n| n.set_label(said));
                            for (i, line) in sec.reason_lines().iter().enumerate() {
                                let rt = egui::RichText::new(line).color(c(t.attention));
                                ui.label(if i == 0 { rt.strong() } else { rt });
                            }
                            head_ui(ui, t, sec, &mut ids);
                            ui.add_space(6.0);
                            list_ui(ui, t, sec, &mut ids);
                            ui.add_space(8.0);
                            binding_ui(ui, t, sec, &mut ids, true);
                        });
                    }
                });
            if let Some(e) = &d.error {
                ui.add_space(4.0);
                let l = ui.label(egui::RichText::new(e).color(c(t.attention)));
                ui.ctx().accesskit_node_builder(l.id, |n| {
                    n.set_live(egui::accesskit::Live::Polite);
                });
            }
            ui.add_space(12.0);
            crate::kit::dialog_buttons(ui, |ui| {
                let allow = ui.add(
                    egui::Button::new(egui::RichText::new(d.allow_label()).color(c(t.accent)))
                        .stroke(egui::Stroke::new(1.0_f32, c(t.accent))),
                );
                if allow.clicked() {
                    answer = Some(FirstRunAnswer::Allow(d.allowed()));
                }
                let not_now = ui.add(
                    egui::Button::new(egui::RichText::new(NOT_NOW).color(c(t.on_accent)))
                        .fill(c(t.accent)),
                );
                if first {
                    not_now.request_focus();
                }
                if not_now.clicked() {
                    answer = Some(FirstRunAnswer::NotNow);
                }
                ids.push(allow.id);
                ids.push(not_now.id);
            });
        });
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
    let said = d.said();
    ctx.accesskit_node_builder(modal.response.id, |n| {
        n.set_role(egui::accesskit::Role::Dialog);
        n.set_label(title);
        n.set_description(said);
    });
    if modal.should_close() || dismissed(ctx) {
        answer = answer.or(Some(FirstRunAnswer::NotNow));
    }
    (answer, ids)
}

/// The intro, what the app can do (always visible, bold) and where it comes from.
fn head_ui(ui: &mut egui::Ui, t: &Tokens, d: &mut PermDialog, ids: &mut Vec<egui::Id>) {
    if let Some(line) = d.capability_line() {
        ui.label(egui::RichText::new(line).strong().color(c(t.text)));
        ui.add_space(4.0);
    }
    if let Some(line) = d.handover_line() {
        ui.add(egui::Label::new(egui::RichText::new(line).color(c(t.text))).wrap());
        ui.add_space(4.0);
    }
    if let Some(src) = d.source_line() {
        crate::kit::plate(t).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(fine(ui, src).monospace().color(c(t.text_muted)))
                    .wrap()
                    .selectable(true),
            );
            args_ui(ui, t, d, ids);
        });
        ui.add_space(8.0);
    }
    // The capability line says what the app can do; the count intro would contradict the
    // collapsed list under it.
    if d.capability_line().is_none() {
        ui.label(d.intro());
    }
}

/// The arguments the program is run with, under its path in the same plate (#1452): one per
/// line in quotes, the first few of a long list with a link that opens the rest (in a scroll
/// area, so a long list can't push the buttons away). Nothing is drawn for no arguments.
fn args_ui(ui: &mut egui::Ui, t: &Tokens, d: &mut PermDialog, ids: &mut Vec<egui::Id>) {
    let Some(heading) = d.args_heading() else {
        return;
    };
    let line = |ui: &mut egui::Ui, text: String| {
        ui.add(
            egui::Label::new(fine(ui, text).monospace().color(c(t.text_muted)))
                .wrap()
                .selectable(true),
        );
    };
    ui.add_space(4.0);
    line(ui, heading);
    let lines = d.args_drawn();
    let open = d.args_fold() && d.view.args_open;
    // One scope either way, so the link under it keeps its id (and the focus) when it is used.
    ui.scope(|ui| {
        if open {
            let row =
                ui.text_style_height(&egui::TextStyle::Monospace) + ui.spacing().item_spacing.y;
            egui::ScrollArea::vertical()
                .id_salt(("hideout.permission-dialog.args", &d.id))
                .max_height(row * ARGS_OPEN_LINES as f32)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for text in lines {
                        line(ui, text);
                    }
                });
        } else {
            for text in lines {
                line(ui, text);
            }
        }
    });
    if d.args_note() {
        ui.label(fine(ui, ARGS_NOTE).color(c(t.text_muted)));
    }
    if let Some(word) = d.args_link() {
        let b =
            ui.add(egui::Button::new(egui::RichText::new(&word).color(c(t.accent))).frame(false));
        if b.clicked() {
            d.view.args_open = !d.view.args_open;
        }
        ids.push(b.id);
    }
}

/// "17 everyday items . Show": the everyday items' box (every one at once) and the link that
/// lists them. The box is the old All box, kept for the items that are not sensitive.
fn everyday_ui(ui: &mut egui::Ui, t: &Tokens, d: &mut PermDialog, ids: &mut Vec<egui::Id>) {
    ui.add_space(6.0);
    let state = d.all_state();
    let mut all_on = state == All::All;
    let forced = d.everyday_forced();
    let label = d.everyday_label();
    let shown = d.everyday_shown();
    ui.horizontal(|ui| {
        let all = hideout_panels::render::toggle_box(ui, |ui| {
            ui.add(
                egui::Checkbox::new(
                    &mut all_on,
                    egui::RichText::new(&label).strong().color(c(t.text)),
                )
                .indeterminate(state == All::Some),
            )
        });
        if all.changed() {
            d.toggle_all();
        }
        ids.push(all.id);
        if !forced {
            ui.label(fine(ui, "\u{b7}").color(c(t.text_muted)));
            let word = if shown { HIDE } else { SHOW };
            let b = ui
                .add(egui::Button::new(egui::RichText::new(word).color(c(t.accent))).frame(false));
            let said = format!("{word} the {label}");
            ui.ctx().accesskit_node_builder(b.id, |n| n.set_label(said));
            if b.clicked() {
                d.view.everyday_open = !d.view.everyday_open;
            }
            ids.push(b.id);
        }
    });
}

/// The groups of items and the keyboard choice of one dialog, in Tab order.
fn list_ui(ui: &mut egui::Ui, t: &Tokens, d: &mut PermDialog, ids: &mut Vec<egui::Id>) {
    let mut everyday_head = false;
    let held = d.held();
    let local = d.stays_local();
    // The limits line under the list already says what an ordinary program is not limited in,
    // and the binding lines where to turn things off.
    let said_below = held.ordinary() && !d.items.is_empty();
    for g in Group::ALL {
        if g == Group::CantBeAllowed {
            no_switch_ui(ui, t, d);
        }
        let n = d.group(g).count();
        if n == 0 {
            continue;
        }
        let everyday = matches!(
            g,
            Group::MakeChanges | Group::AnswerQuestions | Group::ShareStatus
        );
        if everyday && !everyday_head && d.everyday() > 0 {
            everyday_head = true;
            everyday_ui(ui, t, d, ids);
        }
        if everyday && !d.everyday_shown() {
            continue;
        }
        let heading = if g == Group::Sensitive {
            needs_ok_heading(d.sensitive_count())
        } else {
            g.heading().to_string()
        };
        let said = format!("{heading}, {n} item{}", if n == 1 { "" } else { "s" });
        let note = (g == Group::Sensitive).then(|| d.sensitive_note());
        // With one "I understand" for the group, it and what it covers come before the items,
        // so a short window shows both without scrolling the list.
        let ack_first = g == Group::Sensitive && d.view.group_ack.is_some();
        let grp = ui.vertical(|ui| {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(&heading)
                    .strong()
                    .color(group_colour(t, g)),
            );
            if ack_first {
                if let Some(note) = &note {
                    ui.add_space(2.0);
                    ui.label(fine(ui, note).color(c(t.text_muted)));
                }
                ui.add_space(4.0);
                let mut on = d.group_understood();
                let u = check(ui, &mut on, UNDERSTAND);
                let said = format!("{UNDERSTAND}: {}", d.sensitive_note());
                ui.ctx().accesskit_node_builder(u.id, |n| n.set_label(said));
                if u.changed() {
                    d.set_group_ack(on);
                }
                ids.push(u.id);
                ui.add_space(4.0);
            }
            let name = d.name.clone();
            let grouped = d.view.group_ack;
            for item in d
                .items
                .iter_mut()
                .filter(|i| i.group == g && !i.no_switch())
            {
                if !item.allowable {
                    ui.horizontal(|ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                        ui.label(egui::RichText::new(&item.line).color(c(t.text)));
                        if item.new {
                            ui.label(fine(ui, "New").strong().color(c(t.attention)));
                        }
                        if item.kept {
                            ui.label(
                                fine(ui, crate::permission_dialog::EARLIER_MARK)
                                    .color(c(t.text_muted)),
                            );
                        }
                    });
                    if let Some(r) = &item.reason {
                        ui.label(fine(ui, r.replace("this app", &name)).color(c(t.text_muted)));
                    }
                    if let Some(why) = held.open(&item.raw) {
                        ui.label(fine(ui, item_mark(why)).color(c(t.text_muted)));
                    }
                    continue;
                }
                let r = ui
                    .horizontal(|ui| {
                        // A plain-words line can be long (a whole family of readings): it wraps
                        // inside the dialog instead of widening it past a narrow window.
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                        let text = egui::RichText::new(&item.line);
                        let text = if item.sensitive {
                            text.color(c(t.danger))
                        } else {
                            text
                        };
                        // Until the group "I understand" is ticked the sensitive boxes are
                        // greyed: a tick would show as on and count for nothing.
                        let waits = item.sensitive && grouped == Some(false);
                        let r = ui
                            .add_enabled_ui(!waits, |ui| check(ui, &mut item.checked, text))
                            .inner;
                        if item.new {
                            ui.label(fine(ui, "New").strong().color(c(t.attention)));
                        }
                        if item.kept {
                            ui.label(
                                fine(ui, crate::permission_dialog::EARLIER_MARK)
                                    .color(c(t.text_muted)),
                            );
                        }
                        if item.before {
                            ui.label(
                                fine(ui, crate::permission_dialog::BEFORE_MARK)
                                    .color(c(t.text_muted)),
                            );
                        }
                        if item.asked {
                            ui.label(
                                fine(ui, crate::permission_dialog::ASKED_MARK)
                                    .color(c(t.text_muted)),
                            );
                        }
                        r
                    })
                    .inner;
                let waits = (item.sensitive && grouped == Some(false))
                    || (item.before && item.sensitive && !item.confirmed);
                let said = if waits {
                    format!("{}, tick I understand first", item.said_with(held))
                } else {
                    item.said_with(held)
                };
                ui.ctx().accesskit_node_builder(r.id, |n| n.set_label(said));
                if r.changed() && !item.checked {
                    item.confirmed = false;
                } else if r.changed() && item.sensitive && grouped == Some(true) {
                    // The group "I understand" is on: a ticked item is covered by it.
                    item.confirmed = true;
                }
                if !waits {
                    ids.push(r.id);
                }
                if let Some(s) = item.sub_line_with(held) {
                    ui.scope(|ui| {
                        // The not limited line is as tall as its text, not as a row of controls:
                        // under several items it would push the group's "I understand" out of
                        // the list's visible part (#1529).
                        if held.not_limited(&item.raw) {
                            ui.spacing_mut().interact_size.y = 0.0;
                        }
                        ui.horizontal(|ui| {
                            ui.add_space(24.0);
                            // What a live stream carries can be longer than the row is wide.
                            let text = fine(ui, s).color(c(t.text_muted));
                            ui.add(egui::Label::new(text).wrap());
                        });
                    });
                }
                if grouped.is_some() {
                    if let Some(risk) = item.group_risk_line(&name) {
                        ui.horizontal(|ui| {
                            ui.add_space(24.0);
                            ui.label(fine(ui, risk).color(c(t.text_muted)));
                        });
                    }
                }
                if item.sensitive && item.checked && grouped.is_none() {
                    ui.horizontal(|ui| {
                        ui.add_space(24.0);
                        ui.vertical(|ui| {
                            ui.label(
                                egui::RichText::new(item.confirm_line(&name)).color(c(t.attention)),
                            );
                            let u = check(ui, &mut item.confirmed, UNDERSTAND);
                            ids.push(u.id);
                        });
                    });
                }
            }
            d.sync_group_ack();
            if let Some(note) = note.filter(|_| !ack_first) {
                ui.add_space(2.0);
                ui.label(fine(ui, note).color(c(t.text_muted)));
            }
        });
        ui.ctx().accesskit_node_builder(grp.response.id, |n| {
            n.set_role(egui::accesskit::Role::Group);
            n.set_label(said);
        });
    }
    if let Some(k) = d.keyboard.as_mut() {
        ui.add_space(10.0);
        let word = keyboard_line(&d.name, k.on);
        let sign = if k.expanded { "\u{2212}" } else { "+" };
        let b = ui.add(
            egui::Button::new(egui::RichText::new(format!("{sign}  {word}")).color(c(t.accent)))
                .frame(false),
        );
        if b.clicked() {
            k.expanded = !k.expanded;
        }
        ids.push(b.id);
        if k.expanded {
            ui.horizontal(|ui| {
                ui.add_space(24.0);
                ui.vertical(|ui| {
                    for i in DIALOG_ITEMS {
                        ui.label(format!("\u{2022} {i}"));
                    }
                    for (n, f) in DIALOG_FOOTER.into_iter().enumerate() {
                        if n == 1 && said_below {
                            continue;
                        }
                        // The first line's promise about this PC only where it holds (#1529).
                        let f = if n == 0 && !local { OWN_PERMISSION } else { f };
                        ui.label(egui::RichText::new(f).color(c(t.text_muted)));
                    }
                    let on = check(ui, &mut k.on, "Allow this too");
                    ids.push(on.id);
                });
            });
        }
    }
}

/// The items with no switch (#1534): plain text, no box, nothing in the Tab order. A network
/// item that Allow records as allowed (#2062) is drawn below them as a plain row of its own: it
/// has a switch in Apps afterwards, so it is not under "No switch".
fn no_switch_ui(ui: &mut egui::Ui, t: &Tokens, d: &PermDialog) {
    let n = d.no_switches().filter(|i| !i.info).count();
    let held = d.held();
    let row = |ui: &mut egui::Ui, item: &crate::permission_dialog::ListItem| {
        ui.horizontal(|ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            ui.label(egui::RichText::new(&item.line).color(c(t.text)));
            if item.new {
                ui.label(fine(ui, "New").strong().color(c(t.attention)));
            }
            if item.kept {
                ui.label(fine(ui, crate::permission_dialog::EARLIER_MARK).color(c(t.text_muted)));
            }
        });
        if item.info {
            // Information, not a warning: muted, no icon (#2062).
            ui.add(egui::Label::new(fine(ui, NETWORK_INFO).color(c(t.text_muted))).wrap());
        } else if let Some(why) = held.open(&item.raw) {
            ui.label(fine(ui, item_mark(why)).color(c(t.text_muted)));
        }
    };
    if n > 0 {
        let said = format!("{NO_SWITCH}, {n} item{}", if n == 1 { "" } else { "s" });
        let grp = ui.vertical(|ui| {
            ui.add_space(6.0);
            ui.label(egui::RichText::new(NO_SWITCH).strong().color(c(t.text)));
            ui.label(fine(ui, NO_SWITCH_LINE).color(c(t.text_muted)));
            for item in d.no_switches().filter(|i| !i.info) {
                row(ui, item);
            }
        });
        ui.ctx().accesskit_node_builder(grp.response.id, |n| {
            n.set_role(egui::accesskit::Role::Group);
            n.set_label(said);
        });
    }
    if d.no_switches().any(|i| i.info) {
        ui.vertical(|ui| {
            ui.add_space(6.0);
            for item in d.no_switches().filter(|i| i.info) {
                row(ui, item);
            }
        });
    }
}

/// The limits line, the binding lines (which say whether the Allow carries to new builds) and
/// the list code of one dialog.
/// `code`: the list code is drawn here (a dialog of one app has it in its last row).
fn binding_ui(
    ui: &mut egui::Ui,
    t: &Tokens,
    d: &mut PermDialog,
    _ids: &mut Vec<egui::Id>,
    code: bool,
) {
    if let Some(line) = d.limits_line() {
        ui.add(egui::Label::new(egui::RichText::new(line).color(c(t.text))).wrap());
        ui.add_space(4.0);
    }
    let mut lines = d.binding_text().into_iter();
    if let Some(first) = lines.next() {
        ui.label(first);
    }
    for line in lines {
        ui.add(egui::Label::new(fine(ui, line).color(c(t.text_muted))).wrap());
    }
    if code {
        ui.add(
            egui::Label::new(fine(ui, format!("List code {}", d.code)).color(c(t.text_muted)))
                .selectable(true),
        );
    }
}

/// The small confirm of the Modules page's Turn on. Cancel takes the focus on the first frame
/// and carries the accent fill; Esc, close and Cancel answer Cancel. The ids are in Tab order,
/// the last two Keep my OK and Cancel.
pub(crate) fn keep_confirm_ids(
    ctx: &egui::Context,
    t: &Tokens,
    k: &KeepConfirm,
    first: bool,
) -> (Option<KeepAnswer>, Vec<egui::Id>) {
    let mut answer = None;
    let mut ids: Vec<egui::Id> = Vec::new();
    let modal = egui::Modal::new(egui::Id::new("hideout.keep-confirm"))
        .frame(crate::kit::dialog_frame(&ctx.style()))
        .show(ctx, |ui| {
            ui.set_width(480.0);
            ui.label(
                egui::RichText::new(KEEP_CONFIRM_TITLE)
                    .heading()
                    .color(c(t.text)),
            );
            ui.add_space(6.0);
            ui.add(egui::Label::new(egui::RichText::new(k.line()).color(c(t.attention))).wrap());
            ui.add(
                egui::Label::new(egui::RichText::new(KEEP_CONFIRM_CARE).color(c(t.attention)))
                    .wrap(),
            );
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(egui::RichText::new(&k.folder).monospace())
                    .wrap()
                    .selectable(true),
            );
            if let Some(e) = &k.error {
                ui.add_space(4.0);
                let l = ui.label(egui::RichText::new(e).color(c(t.attention)));
                ui.ctx().accesskit_node_builder(l.id, |n| {
                    n.set_live(egui::accesskit::Live::Polite);
                });
            }
            ui.add_space(10.0);
            crate::kit::dialog_buttons(ui, |ui| {
                let keep = ui.add(
                    egui::Button::new(egui::RichText::new(KEEP_CONFIRM_OK).color(c(t.accent)))
                        .stroke(egui::Stroke::new(1.0_f32, c(t.accent))),
                );
                if keep.clicked() {
                    answer = Some(KeepAnswer::Keep);
                }
                let cancel = ui.add(
                    egui::Button::new(egui::RichText::new(CANCEL).color(c(t.on_accent)))
                        .fill(c(t.accent)),
                );
                if first {
                    cancel.request_focus();
                }
                if cancel.clicked() {
                    answer = Some(KeepAnswer::Cancel);
                }
                ids.push(keep.id);
                ids.push(cancel.id);
            });
        });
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
    let said = k.said();
    ctx.accesskit_node_builder(modal.response.id, |n| {
        n.set_role(egui::accesskit::Role::Dialog);
        n.set_label(KEEP_CONFIRM_TITLE);
        n.set_description(said);
    });
    if modal.should_close() || dismissed(ctx) {
        answer = answer.or(Some(KeepAnswer::Cancel));
    }
    (answer, ids)
}

pub fn keep_confirm_ui(
    ctx: &egui::Context,
    t: &Tokens,
    k: &KeepConfirm,
    first: bool,
) -> Option<KeepAnswer> {
    keep_confirm_ids(ctx, t, k, first).0
}

/// A header line over the page. `Some((true, id))`: Review…; `Some((false, id))`: the dismiss
/// button (Not now, or OK for the command-line line). A polite live region.
pub fn perm_header_ui(ui: &mut egui::Ui, t: &Tokens, h: &PermHeader) -> Option<(bool, egui::Id)> {
    let mut out = None;
    egui::Frame::new()
        .fill(c(t.surface))
        .stroke(egui::Stroke::new(1.0_f32, c(t.border)))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let head = ui.label(egui::RichText::new(&h.title).strong().color(c(t.text)));
            let said = format!("{}. {}", h.title, h.body);
            ui.ctx().accesskit_node_builder(head.id, |n| {
                n.set_live(egui::accesskit::Live::Polite);
                n.set_label(said);
            });
            ui.label(egui::RichText::new(&h.body).color(c(t.text_muted)));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let review = ui.add(
                    egui::Button::new(egui::RichText::new(h.review).color(c(t.on_accent)))
                        .fill(c(t.accent)),
                );
                if review.clicked() {
                    out = Some((true, review.id));
                }
                let dismiss = ui.button(h.dismiss);
                if dismiss.clicked() {
                    out = Some((false, dismiss.id));
                }
            });
        });
    out
}

/// What a button in the Permissions section asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SectionAsk {
    /// Turn off one item (its permission string).
    TurnOff(String),
    TurnAllOff,
    Change,
    /// Open the confirm of "Keep my OK after updates in this folder".
    KeepOn,
    /// Stop keeping it.
    KeepOff,
}

const STATE_W: f32 = 120.0;
const BUTTON_W: f32 = 80.0;

/// A fixed-width cell in a row.
fn cell<R>(
    ui: &mut egui::Ui,
    w: f32,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    ui.allocate_ui_with_layout(
        egui::vec2(w, 24.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_width(w);
            add(ui)
        },
    )
}

/// A row's left cell: the permission's line and, directly under it, its not limited line. The
/// returned response is the permission's line, whose accessible name carries both; the mark has
/// no node of its own.
fn line_cell(
    ui: &mut egui::Ui,
    t: &Tokens,
    w: f32,
    line: &str,
    mark: Option<&str>,
) -> egui::Response {
    ui.allocate_ui_with_layout(
        egui::vec2(w, 24.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_width(w);
            ui.spacing_mut().item_spacing.y = 0.0;
            let l = cell(ui, w, |ui| {
                ui.add(egui::Label::new(egui::RichText::new(line).color(c(t.text))).wrap())
            })
            .inner;
            if let Some(mark) = mark {
                let text = fine(ui, mark).color(c(t.text_muted));
                let m = ui.add(egui::Label::new(text).wrap());
                ui.ctx().accesskit_node_builder(m.id, |n| n.set_hidden());
            }
            l
        },
    )
    .inner
}

fn word_colour(t: &Tokens, w: ItemWord) -> egui::Color32 {
    c(match w {
        ItemWord::Allowed => t.ok,
        ItemWord::Off => t.text_muted,
        ItemWord::Waits => t.attention,
        ItemWord::CantBeAllowed | ItemWord::NoSwitch => t.text,
    })
}

/// "2 allowed, 1 with no switch" as one text: the allowed count in the colour of Allowed, the
/// rest plain.
fn counts_job(
    ui: &egui::Ui,
    t: &Tokens,
    allowed: Option<&str>,
    none: &str,
) -> egui::text::LayoutJob {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    let mut add = |text: &str, colour: egui::Color32| {
        job.append(text, 0.0, egui::TextFormat::simple(font.clone(), colour));
    };
    if let Some(a) = allowed {
        add(a, c(t.ok));
        add(", ", c(t.text));
    }
    add(none, c(t.text));
    job
}

/// The Permissions section of one module: the list of items in groups, each with its state in
/// words (never colour alone), Turn off per allowed item, Turn all off and Change…. `open`: the
/// list starts open.
pub fn section_ui(
    ui: &mut egui::Ui,
    t: &Tokens,
    s: &Section,
    open: bool,
) -> Option<(SectionAsk, egui::Id)> {
    let mut out = None;
    let id = ui.make_persistent_id(("hideout.permissions", &s.id));
    let group = ui.push_id(id, |ui| {
        ui.vertical(|ui| {
            ui.label(fine(ui, s.heading()).color(c(t.text_muted)));
            ui.horizontal_wrapped(|ui| {
                match s.counts() {
                    (allowed, Some(none)) => {
                        ui.label(counts_job(ui, t, allowed.as_deref(), &none));
                    }
                    (_, None) => {
                        ui.label(egui::RichText::new(s.counts_text()).strong().color(c(t.ok)));
                    }
                }
                if let Some(a) = &s.allowed_on {
                    ui.label(egui::RichText::new(a).color(c(t.text_muted)));
                }
            });
            if let Some(v) = &s.kept_void {
                ui.label(fine(ui, v).color(c(t.attention)));
            }
            let older = s.history.len().saturating_sub(HISTORY_SHOWN);
            if older > 0 {
                egui::CollapsingHeader::new(fine(ui, earlier_label(older)).color(c(t.text_muted)))
                    .id_salt(("hideout.permissions.earlier", &s.id))
                    .show(ui, |ui| {
                        for h in s.history.iter().take(older) {
                            ui.label(fine(ui, h).color(c(t.text_muted)));
                        }
                    });
            }
            for h in s.history.iter().skip(older) {
                ui.label(fine(ui, h).color(c(t.text_muted)));
            }
            egui::CollapsingHeader::new(
                egui::RichText::new("Show each permission").color(c(t.text)),
            )
            .id_salt(("hideout.permissions.list", &s.id))
            .default_open(open)
            .show(ui, |ui| {
                for g in Group::ALL {
                    let items: Vec<_> = s.items.iter().filter(|i| s.group_of(i) == g).collect();
                    if items.is_empty() {
                        continue;
                    }
                    let said = s.group_said(g);
                    let grp = ui.vertical(|ui| {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(g.heading())
                                .strong()
                                .color(group_colour(t, g)),
                        );
                        // Fixed columns: the line, the state word, the Turn off button.
                        // Where the three columns don't fit even with the narrowest line
                        // (a 360 px window), the button moves below.
                        let line_w = ui.available_width() - STATE_W - BUTTON_W - 16.0;
                        let narrow = line_w < 96.0;
                        let line_w = line_w.max(96.0);
                        for i in items {
                            let mark = s.row_line(i);
                            let row = egui::Layout::left_to_right(egui::Align::Min)
                                .with_main_wrap(narrow);
                            let size = egui::vec2(ui.available_width(), 24.0);
                            ui.allocate_ui_with_layout(size, row, |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let l = line_cell(ui, t, line_w, &i.line, mark.as_deref());
                                cell(ui, STATE_W, |ui| {
                                    ui.label(
                                        egui::RichText::new(i.word.word())
                                            .strong()
                                            .color(word_colour(t, i.word)),
                                    )
                                });
                                let said = s.row_said(i);
                                ui.ctx().accesskit_node_builder(l.id, |n| n.set_label(said));
                                cell(ui, BUTTON_W, |ui| {
                                    if i.word == ItemWord::Allowed {
                                        let b = ui.button(TURN_OFF);
                                        let said = format!("{TURN_OFF}: {}", i.line);
                                        let about = mark.clone();
                                        ui.ctx().accesskit_node_builder(b.id, |n| {
                                            n.set_label(said);
                                            if let Some(about) = about {
                                                n.set_description(about);
                                            }
                                        });
                                        if b.clicked() {
                                            out = Some((SectionAsk::TurnOff(i.raw.clone()), b.id));
                                        }
                                    }
                                });
                            });
                        }
                    });
                    ui.ctx().accesskit_node_builder(grp.response.id, |n| {
                        n.set_role(egui::accesskit::Role::Group);
                        n.set_label(said);
                    });
                }
            });
            ui.horizontal(|ui| {
                if s.allowed() > 0 {
                    let b = ui.button(TURN_ALL_OFF);
                    if b.clicked() {
                        out = Some((SectionAsk::TurnAllOff, b.id));
                    }
                }
                if s.can_change {
                    let b = ui.button(CHANGE);
                    if b.clicked() {
                        out = Some((SectionAsk::Change, b.id));
                    }
                }
            });
            if let Some(k) = &s.keep {
                ui.add_space(6.0);
                let row_said = k.said();
                // As the app row: the button stays whole, and moves below where the window is
                // too narrow for it; the label wraps in its column.
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let keep_w = (ui.available_width() - 60.0 - 100.0 - 16.0).clamp(120.0, 360.0);
                    let l = cell(ui, keep_w, |ui| {
                        let text = egui::RichText::new(KEEP_LABEL).color(c(t.text));
                        ui.add(egui::Label::new(text).wrap())
                    })
                    .inner;
                    ui.ctx()
                        .accesskit_node_builder(l.id, |n| n.set_label(row_said));
                    let on = k.word() == "On";
                    cell(ui, 60.0, |ui| {
                        ui.label(egui::RichText::new(k.word()).strong().color(if on {
                            c(t.ok)
                        } else {
                            c(t.text_muted)
                        }))
                    });
                    if let (Some(text), Some(said)) = (k.button(), k.button_said()) {
                        let b =
                            ui.add(egui::Button::new(text).wrap_mode(egui::TextWrapMode::Extend));
                        ui.ctx().accesskit_node_builder(b.id, |n| n.set_label(said));
                        if b.clicked() {
                            let ask = if on {
                                SectionAsk::KeepOff
                            } else {
                                SectionAsk::KeepOn
                            };
                            out = Some((ask, b.id));
                        }
                    }
                });
                for line in k.helper_lines() {
                    ui.add(egui::Label::new(fine(ui, line).color(c(t.text_muted))).wrap());
                }
                ui.label(fine(ui, k.folder.as_str()).color(c(t.text_muted)));
            }
            if let Some(n) = &s.note {
                let l = ui.label(egui::RichText::new(n).color(c(t.text_muted)));
                ui.ctx().accesskit_node_builder(l.id, |nb| {
                    nb.set_live(egui::accesskit::Live::Polite);
                });
            }
        })
        .response
    });
    let said = format!("{}, {}", s.heading(), s.counts_text());
    ui.ctx().accesskit_node_builder(group.inner.id, |n| {
        n.set_role(egui::accesskit::Role::Group);
        n.set_label(said);
    });
    out
}
