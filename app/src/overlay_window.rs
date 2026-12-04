use crate::device_discovery::DiscoveredDevice;
use crate::platform::OverlayHost;
use crate::settings::Settings;
use crate::ui_wake::UiWake;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

mod connection_flow;
mod foxglove_connect;
mod foxglove_focus;
mod foxglove_place;
mod foxglove_settings;
mod settings_sync;
mod state;
mod ui_overlay;
mod ui_settings;
use state::{
    AppConnectionState, ConnectDraftState, ConnectionDraft, SessionState, SettingsState, UiState,
};
#[cfg(test)]
pub(crate) use ui_overlay::hud_anchor;

/// Whether the overlay's window takes the mouse over the whole display for the editor or
/// Settings: only where they are drawn inside it (`embedded`: no native windows) or the HUD
/// they are clicked from is (`hud_on_overlay`). Otherwise both are windows of their own and
/// the HUD's own window takes the clicks on its keys.
fn root_takes_mouse(embedded: bool, hud_on_overlay: bool, editor: bool, settings: bool) -> bool {
    (editor && (embedded || hud_on_overlay)) || (settings && embedded)
}

pub struct OverlayApp {
    _tray: crate::tray::Tray,
    settings_requested: Arc<AtomicBool>,
    ui_wake: UiWake,
    pub(crate) ui: UiState,
    settings: SettingsState,
    session: SessionState,
    connect: ConnectDraftState,
    serial_watch: foxglove_connect::SerialWatch,
    pub(crate) editor: crate::keymap_editor::EditorState,
    /// Foxglove: the last profile switch the overlay applied.
    profile_seen: u64,
    /// Foxglove (#801): the keyboard the overlay's view named when last checked.
    focus_seen: Option<String>,
}

impl OverlayApp {
    pub fn new(
        tray: crate::tray::Tray,
        settings_requested: Arc<AtomicBool>,
        ui_wake: UiWake,
        base_settings: Settings,
        available_devices: Vec<DiscoveredDevice>,
    ) -> Self {
        Self {
            _tray: tray,
            settings_requested,
            ui_wake,
            ui: UiState {
                // Foxglove: a start in the tray (`--tray`: sign-in, On-call's restarts) keeps it
                // closed (#992).
                // Foxglove (#1528): never at a lab run's start unless it shows windows.
                settings_visible: !crate::foxglove::settings_open::tray_start()
                    && crate::foxglove::lab_run::windows(),
                settings_error: None,
                settings_warning: None,
                mouse_passthrough: None,
                hit_region: None,
                file_dialog: egui_file_dialog::FileDialog::new(),
                settings_window: Default::default(),
                overlay_rect: None,
                overlay_hovered: false,
                overlay_size: egui::Vec2::ZERO,
                overlay_place: crate::foxglove::overlay_place::load(),
                overlay_drag: None,
                overlay_grab: None,
                overlay_armed: false,
                hud: Default::default(),
                hud_on_overlay: false,
            },
            settings: SettingsState {
                active: base_settings.clone(),
                draft: base_settings,
            },
            session: SessionState {
                connection: AppConnectionState::Disconnected,
                ever_connected: false,
                last_spec: None,
                reopen: None,
                connected_definition: None,
                layout_names: Vec::new(),
                active_layout_name: String::new(),
                draft_layout_name: String::new(),
            },
            connect: ConnectDraftState {
                available_devices,
                selected_device_index: None,
                draft: ConnectionDraft::Via {
                    json_path: String::new(),
                },
                pending_connect: None,
            },
            editor: crate::keymap_editor::EditorState::new(),
            serial_watch: foxglove_connect::SerialWatch::default(),
            profile_seen: 0,
            focus_seen: None,
        }
    }

    /// The display the overlay should be shown on (empty: the main display).
    pub fn monitor(&self) -> &str {
        &self.settings.active.monitor
    }

    pub(crate) fn is_any_window_open(&self) -> bool {
        self.ui.settings_visible || self.editor.target.is_some()
    }

    fn sync_mouse_passthrough(&mut self, ctx: &egui::Context, host: &mut dyn OverlayHost) {
        // Foxglove (#391): the tray panel takes the mouse too, but only over itself (#405): a
        // click anywhere else goes straight to the window underneath, and the panel closes when
        // the overlay loses the focus to it. The Settings window is a window of its own; while
        // it's open and has the focus the overlay takes the mouse only over the keys (to open the
        // editor), and over the whole display only while a key's tooltip shows or the editor is
        // open. Minimized, or another app in front, the overlay is click-through
        // (`foxglove::overlay_grab`).
        // A host without native windows (Wayland) draws Settings inside the overlay: the whole
        // overlay takes the mouse then, as the editor does.
        // Foxglove (#1655): the editor is a window of its own on a native host, with the HUD
        // in its own window too: the overlay takes no mouse for it. Drawn on the overlay (the
        // HUD or the editor), it does.
        let editor = root_takes_mouse(
            ctx.embed_viewports(),
            self.ui.hud_on_overlay,
            self.editor.target.is_some(),
            self.ui.settings_visible,
        );
        let tray = crate::foxglove::tray_panel::is_open();
        let settings = self.ui.settings_visible && self.ui.overlay_armed;
        // A drag (of the overlay) takes the whole display, so the overlay never draws clipped.
        let busy = self.ui.overlay_hovered || self.ui.overlay_drag.is_some();
        let keys = self.ui.overlay_rect.filter(|_| settings && !busy);
        let region = if editor || (settings && busy) {
            None
        } else if tray {
            crate::foxglove::tray_panel::hit_region(ctx)
        } else {
            keys.map(|r| crate::foxglove::settings_window::keys_region(r, ctx.pixels_per_point()))
        };
        if region != self.ui.hit_region {
            host.set_hit_region(region);
            self.ui.hit_region = region;
        }
        let takes_mouse = editor || tray || (settings && self.ui.overlay_rect.is_some());
        let mouse_passthrough = !takes_mouse;
        if self.ui.mouse_passthrough == Some(mouse_passthrough) {
            return;
        }

        host.set_passthrough(mouse_passthrough);
        self.ui.mouse_passthrough = Some(mouse_passthrough);
    }

    /// Draw a centered modal with `message` and an OK button that clears `slot`.
    fn message_window(ctx: &egui::Context, title: &str, slot: &mut Option<String>) {
        let Some(message) = slot.clone() else {
            return;
        };
        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(message);
                ui.add_space(10.0);
                if ui.button("OK").clicked() {
                    *slot = None;
                }
            });
    }

    /// Requests the editor window to close, initiating a ZMK save first if changes
    /// are pending; otherwise closes immediately.
    pub(crate) fn request_close_editor(&mut self) {
        if self.editor.request_close() {
            if let AppConnectionState::Connected { keyboard } = &self.session.connection {
                keyboard.end_edit_session();
            }
        }
    }

    /// Closes the editor window immediately and ends any open ZMK write session on the
    /// connected keyboard, if one is present.
    pub(crate) fn close_editor(&mut self) {
        self.editor.reset();
        if let AppConnectionState::Connected { keyboard } = &self.session.connection {
            keyboard.end_edit_session();
        }
    }

    /// Opens Settings (tray, tray panel, second launch). Foxglove: already open, it may be
    /// minimized, behind other windows, on another display or made but hidden: it's shown
    /// whatever its state (settings_open.rs). The first frame of a new opening shows it itself.
    fn open_settings(&mut self, ctx: &egui::Context) {
        // Foxglove (#1528): a lab run that shows no windows opens none, whatever asked.
        if !crate::foxglove::lab_run::windows() {
            eprintln!("Foxglove: Settings stays closed: this lab run shows no windows");
            return;
        }
        if self.ui.settings_visible {
            self.ui.settings_window.reshow(ctx);
        }
        self.ui.settings_visible = true;
    }

    /// Wakes the UI up when the overlay is due to appear or disappear on its own. Foxglove
    /// (#1655): `now` is the instant the pass read the overlay's visibility at
    /// ([`Self::overlay_visible`]), so an overlay drawn as shown always has its wake.
    fn schedule_overlay_repaint(&self, ctx: &egui::Context, now: Instant) {
        // Foxglove (#404): paused, the overlay stays hidden, so nothing is due; and while
        // "Show layer overlay" is off.
        if self.is_any_window_open()
            || crate::foxglove::pause::paused()
            || !crate::foxglove::overlay_shown::on()
        {
            return;
        }

        let AppConnectionState::Connected { keyboard } = &self.session.connection else {
            return;
        };

        if let Some(delay) = keyboard.overlay_changes_in(now) {
            ctx.request_repaint_after(delay);
        }
    }
}

impl OverlayApp {
    /// Backdrop color the host clears to before egui paints: always transparent, so only the
    /// overlay is visible. Foxglove: Settings and the keymap editor are windows of their own
    /// and dim nothing (#1655).
    pub fn clear_color(&self) -> egui::Rgba {
        egui::Rgba::TRANSPARENT
    }

    /// A [`KeyPaintStyle`] tuned for the given unit size (pixels per key-unit):
    /// `active.size`-scaled keys on the overlay, miniature ones in pickers.
    pub(crate) fn paint_style(&self, unit: f32) -> crate::key_paint::KeyPaintStyle {
        crate::key_paint::KeyPaintStyle::from_settings(&self.settings.active).with_unit(unit)
    }

    pub fn ui(&mut self, ctx: &egui::Context, host: &mut dyn OverlayHost) {
        // Foxglove (#1655): the one instant this pass reads the layer overlay's timeout at, for
        // drawing it and for its wake alike. Read twice, a pass that began just before the
        // timeout drew the HUD and then (after presenting the HUD's own window) found the
        // timeout passed and asked for no wake: the HUD stayed until something else woke the UI.
        let now = Instant::now();
        if self.settings_requested.swap(false, Ordering::Acquire) {
            // The Hub's panel buttons (#1143 P8) ask for a page; the tray's ask for none.
            if let Some(page) = crate::foxglove::settings_open::take_page() {
                crate::foxglove::shell::set_page(page);
            }
            self.open_settings(ctx);
        }

        crate::foxglove::overlay_shown::watch(ctx); // Foxglove: an API change wakes the frame
        crate::foxglove::tray::watch(ctx); // Foxglove (#1142): a lease change wakes the frame
        self.poll_connect_result();
        self.auto_connect(); // Foxglove
        self.follow_focus(); // Foxglove (#801)
        self.maintain_connection(ctx);
        // Foxglove (#1696): a layer colour saved from Hideout, before it is compared below.
        crate::foxglove::overlay_profile::take_outside(
            &mut self.settings.active,
            &mut self.settings.draft,
        );
        self.apply_live_visual_settings();
        self.apply_live_layout_settings();
        if !self.ui.settings_visible {
            // Foxglove: with Settings open these draw in its window (ui_settings.rs).
            self.ui.file_dialog.update(ctx);
            crate::foxglove::art_ui::update(ctx);
        }
        // Foxglove: a profile switch reloads the overlay's settings.
        if crate::foxglove::overlay_profile::switched(ctx, &mut self.profile_seen) {
            let s = crate::foxglove::overlay_profile::effective(
                crate::settings::Settings::load().unwrap_or_default(),
            );
            self.settings.active = s.clone();
            self.settings.draft = s;
        }
        self._tray.update();
        // Foxglove (#391): the tray panel; its "Open Foxglove" opens the settings.
        if crate::foxglove::tray_panel::show(ctx) {
            crate::foxglove::settings_open::requested_in_frame(
                crate::foxglove::settings_open::Source::TrayPanel,
            );
            self.open_settings(ctx);
        }
        // Foxglove (#719): the knob's card, where Windows' volume flyout sits; click-through. Its
        // own window (#1655), made while it shows.
        crate::foxglove::knob_popup::draw(ctx, self.monitor());

        if let Some(path) = self.ui.file_dialog.take_picked() {
            if let ConnectionDraft::Via { json_path } = &mut self.connect.draft {
                *json_path = path.to_string_lossy().to_string();
            }
            self.connect_from_ui();
        }

        self.sync_mouse_passthrough(ctx, host);
        let drawn = (self.ui.overlay_rect, self.ui.overlay_hovered);
        self.ui.overlay_rect = None;
        self.ui.overlay_hovered = false;
        if let AppConnectionState::Connected { keyboard } = &self.session.connection {
            // Clone the shared keyboard so drawing can mutate app state (the
            // editor) without holding a borrow on `self.session`.
            let keyboard = Arc::clone(keyboard);
            self.draw_overlay_window(ctx, &keyboard, self.overlay_visible(now));
            if self.editor.target.is_some() {
                let style = self.paint_style(crate::keymap_editor::KEY_UNIT);
                self.editor.draw_window(ctx, &keyboard, &style);
            }
        } else if self.editor.target.is_some() {
            // The connection dropped; close the editor. Unsaved ZMK changes
            // died with the connection, so the dirty flag goes too.
            self.close_editor();
        }

        if (self.ui.overlay_rect, self.ui.overlay_hovered) != drawn {
            // The overlay's hit region follows it on the next frame.
            ctx.request_repaint();
        }

        if self.ui.settings_visible {
            self.draw_settings_window(ctx, host);
        }

        if !self.ui.settings_visible {
            Self::message_window(ctx, "Error", &mut self.ui.settings_error);
            Self::message_window(ctx, "Notice", &mut self.ui.settings_warning);
        }

        self.schedule_overlay_repaint(ctx, now);
    }
}

#[cfg(test)]
mod tests {
    use super::root_takes_mouse;

    #[test]
    fn the_editor_in_its_own_window_leaves_the_overlay_click_through() {
        // #1655: native host, HUD in its own window: nothing of the editor or Settings goes
        // through the overlay's window, so the HUD (above both) takes the clicks on its keys.
        assert!(!root_takes_mouse(false, false, true, true));
        assert!(!root_takes_mouse(false, false, false, true));
        assert!(!root_takes_mouse(false, false, true, false));
    }

    #[test]
    fn drawn_on_the_overlay_it_still_takes_the_mouse() {
        // Wayland: the editor and Settings are drawn inside the overlay.
        assert!(root_takes_mouse(true, false, true, false));
        assert!(root_takes_mouse(true, false, false, true));
        // Native, but the HUD fell back to the overlay (no display list): its keys must click.
        assert!(root_takes_mouse(false, true, true, false));
        // Nothing open: click-through everywhere.
        assert!(!root_takes_mouse(true, true, false, false));
    }

    /// The overlay is never dimmed behind the editor (pick D1a): its backdrop is transparent
    /// whatever is open.
    #[test]
    fn the_overlay_is_never_dimmed() {
        // A Windows checkout may end lines with CR LF.
        let source = include_str!("overlay_window.rs").replace('\r', "");
        let from = source.find("pub fn clear_color").unwrap();
        let body = &source[from..source[from..]
            .find(
                "
    }
",
            )
            .unwrap()
            + from];
        assert!(body.contains("TRANSPARENT"));
        assert!(!body.contains(&["from_black_", "alpha"].concat()), "{body}");
        assert!(!body.contains("editor"), "{body}");
    }
}
