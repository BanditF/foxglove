use super::OverlayApp;
use crate::key_paint::{self, KeyDisplay};
use crate::keyboard::Keyboard;
use crate::layout_key::KeycodeKind;
use crate::settings::LegendMode;
use egui::Window;
use std::time::Instant;

/// What the keys' drawing says about the pointer.
pub(super) struct Keys {
    /// The key under the pointer: row, column and the layer it shows.
    pub hovered: Option<(usize, usize, usize)>,
    pub clicked: bool,
    pub dragging: bool,
    pub stopped: bool,
}

impl OverlayApp {
    /// Draws the layer HUD: in a window of its own while the host has native windows (#1655),
    /// else on the overlay as it always was.
    pub(super) fn draw_overlay_window(
        &mut self,
        ctx: &egui::Context,
        keyboard: &Keyboard,
        visible: bool,
    ) {
        let embedded = ctx.embed_viewports();
        if !embedded {
            if !visible && !self.ui.hud.active() {
                return;
            }
            let monitors = crate::monitors::list();
            let monitor = crate::monitors::find(&monitors, &self.settings.active.monitor);
            if crate::foxglove::hud_popup::in_own_window(embedded, monitor.is_some()) {
                if let Some(monitor) = monitor {
                    self.ui.hud_on_overlay = false;
                    self.draw_hud_popup(ctx, keyboard, visible, &monitor);
                    return;
                }
            }
        }
        // Wayland's one surface, or no display list: the HUD is drawn on the overlay.
        self.ui.hud = Default::default();
        self.ui.hud_on_overlay = true;
        crate::foxglove::editor_window::set_anchor(None);
        self.draw_hud_on_overlay(ctx, keyboard, visible);
    }

    /// The HUD in its own window (`foxglove::hud_popup`).
    fn draw_hud_popup(
        &mut self,
        ctx: &egui::Context,
        keyboard: &Keyboard,
        visible: bool,
        monitor: &crate::monitors::Monitor,
    ) {
        use crate::foxglove::hud_popup::{self, Want};
        let size = self.settings.active.size as f32;
        let dims = keyboard.layout().get_dimensions();
        let content = egui::vec2(dims.0 * size, dims.1 * size);
        let work = crate::foxglove::knob_popup::work_points(monitor);
        let corner = self
            .overlay_position_on(monitor, work, content)
            .unwrap_or_else(|| {
                let (align, offset) = self.get_anchor_params();
                hud_popup::anchor_corner(align, offset, work.size(), content)
            });
        let hit_test_enabled = self.is_any_window_open();
        // Foxglove (#1655): where the editor's window opens beside it.
        crate::foxglove::editor_window::set_anchor(Some(hud_anchor(monitor, corner, content)));
        let want = Want {
            visible,
            content,
            corner,
            // The editor, or Settings with the focus (the overlay is armed), takes the mouse.
            clickable: self.editor.target.is_some()
                || (self.ui.settings_visible && self.ui.overlay_armed),
            now: Instant::now(),
            anim: hud_popup::fade_length(ctx, crate::foxglove::screen_glow::animations_on()),
            layers: keyboard.layer_bits(),
        };
        // The window is the HUD's; the keys are drawn from this app's state.
        let mut hud = std::mem::take(&mut self.ui.hud);
        let keys = hud.frame(
            ctx,
            &want,
            monitor,
            &crate::foxglove::popup_window::Native,
            &mut crate::foxglove::knob_popup::gate_now,
            |ui, alpha| self.paint_keys(ui, keyboard, alpha, hit_test_enabled),
        );
        self.ui.hud = hud;
        // The root draws no HUD: nothing of it for the overlay's hit region.
        self.ui.overlay_rect = None;
        self.ui.overlay_hovered = false;
        let Some(keys) = keys else {
            return;
        };
        self.ui.overlay_size = content;
        if hit_test_enabled && (keys.dragging || keys.stopped || self.ui.overlay_grab.is_some()) {
            let space = (
                [monitor.work_area[0], monitor.work_area[1]],
                monitor.scale(),
            );
            self.overlay_dragged(
                ctx,
                Some(space),
                egui::Rect::from_min_size(corner, content),
                keys.dragging,
                keys.stopped,
            );
        }
        self.key_clicked(keyboard, &keys, hit_test_enabled);
    }

    /// The HUD on the overlay (the old way, for a host with no native windows).
    fn draw_hud_on_overlay(&mut self, ctx: &egui::Context, keyboard: &Keyboard, visible: bool) {
        let anchor_params = self.get_anchor_params();
        let mut window_open = visible;
        // Keys can be clicked whenever either window is open (window is not clickthrough).
        let hit_test_enabled = self.is_any_window_open();

        let overlay_window = Window::new("Foxglove")
            .open(&mut window_open)
            .auto_sized()
            .interactable(hit_test_enabled)
            .frame(egui::Frame::NONE.fill(egui::Color32::TRANSPARENT))
            .fade_out(true)
            .title_bar(false);
        // Foxglove: where it was dragged (overlay_place), else its anchor.
        let overlay_window = match self.overlay_position(ctx) {
            // While dragged it may hang over the display's edge, toward the next one.
            Some(at) => overlay_window
                .fixed_pos(at)
                .constrain(self.ui.overlay_drag.is_none()),
            None => overlay_window.anchor(anchor_params.0, anchor_params.1),
        };
        let overlay_response = overlay_window.show(ctx, |ui| {
            self.paint_keys(ui, keyboard, 1.0, hit_test_enabled)
        });

        // Foxglove: where the overlay is, for its hit region while Settings is open.
        if let Some(response) = overlay_response.as_ref() {
            self.ui.overlay_rect = Some(response.response.rect);
            self.ui.overlay_size = response.response.rect.size();
            self.ui.overlay_hovered = response
                .inner
                .as_ref()
                .is_some_and(|keys| keys.hovered.is_some());
            if hit_test_enabled {
                if let Some(keys) = response.inner.as_ref() {
                    self.overlay_dragged(
                        ctx,
                        None,
                        response.response.rect,
                        keys.dragging,
                        keys.stopped,
                    );
                }
            }
        }
        if let Some(keys) = overlay_response.and_then(|r| r.inner) {
            self.key_clicked(keyboard, &keys, hit_test_enabled);
        }
    }

    /// A click on a key opens the editor on it (after the drawing, so the editor's state can be
    /// changed).
    fn key_clicked(&mut self, keyboard: &Keyboard, keys: &Keys, hit_test_enabled: bool) {
        if !hit_test_enabled {
            return;
        }
        // A closing editor is saving; it must not be retargeted.
        if keys.clicked && !self.editor.closing {
            if let Some((row, col, target_layer)) = keys.hovered {
                if self.editor.target.is_none() {
                    // Foxglove (#1655): the user's own click opens the editor's window, which
                    // may take the focus once; a click on another key only retargets it.
                    self.editor.window.user_opens();
                }
                self.editor.retarget(
                    keyboard,
                    crate::keymap_editor::EditTarget {
                        layer_index: target_layer,
                        row,
                        col,
                    },
                );
            }
        }
    }

    /// The keys, drawn in `ui` (the HUD's window or the overlay's); `alpha` is the fade's opacity.
    fn paint_keys(
        &self,
        ui: &mut egui::Ui,
        keyboard: &Keyboard,
        alpha: f32,
        hit_test_enabled: bool,
    ) -> Keys {
        let size = self.settings.active.size as f32;
        // Pinned while the editor is targeting a specific layer; otherwise automatic (active).
        let pinned = self.editor.target.as_ref().map(|t| t.layer_index);

        // One shared painter for every key this frame; painting itself lives
        // in `key_paint` so pickers render identically.
        // Foxglove: the HUD's and the key labels' opacity (overlay_opacity).
        let hud = self.settings.active.opacity;
        let labels =
            crate::foxglove::overlay_opacity::label(hud, self.settings.active.label_opacity);
        let (whole, face, text) = crate::foxglove::overlay_opacity::factors(hud, labels);
        let style = self.paint_style(size).with_opacity(face, text);
        // Foxglove: when it can't be seen (0%), a faint outline shows where it is, whether it's
        // dragged, previewed from Settings or shown for a layer.
        let outline = crate::foxglove::overlay_opacity::outline(hud, labels);

        let layout = keyboard.layout();
        let layout_size = layout.get_dimensions();
        let overlay_space =
            ui.allocate_space(egui::vec2(layout_size.0 * size, layout_size.1 * size));
        let overlay_rect = overlay_space.1;
        if outline {
            crate::foxglove::overlay_opacity::paint_outline(ui, overlay_rect, alpha);
        }
        // Foxglove: the overlay's opacity settings, on top of its fade.
        ui.multiply_opacity(whole * alpha);
        let window_pos = overlay_rect.min;

        // Route pointer input through egui so a click on a key under an
        // overlapping settings window is not misread.
        let overlay_response = ui.interact(
            overlay_rect,
            ui.id().with("overlay_keys"),
            egui::Sense::click_and_drag(), // Foxglove: drag to move it
        );

        let mut hovered_key: Option<(usize, usize, usize)> = None;

        // Only walk the matrix for live modifier state when the preview can
        // actually use it; same reasoning as `is_key_pressed` elsewhere.
        // A pinned layer renders flat, so the live preview does not apply.
        let live_preview_active =
            pinned.is_none() && self.settings.active.legend_mode == LegendMode::SingleLive;
        let shift_held = live_preview_active && keyboard.is_shift_held();
        let ralt_held = live_preview_active && keyboard.is_ralt_held();

        for key in &layout.keys {
            let (effective_layer, is_background_key) = match pinned {
                Some(layer) => (layer as u8, false),
                None => keyboard.get_effective_key_layer(key.row, key.col),
            };

            // A pinned transparent binding (a slot with no label) renders as a
            // dimmed empty key; an absent slot is a plain empty key.
            let transparent = pinned.is_some()
                && keyboard
                    .get_action(effective_layer as usize, key.row, key.col)
                    .is_some()
                && keyboard
                    .get_key(effective_layer as usize, key.row, key.col)
                    .is_none();

            let layout_key = keyboard
                .get_key(effective_layer as usize, key.row, key.col)
                .unwrap_or_default();

            let first_layer_key_kind = keyboard
                .get_key(0, key.row, key.col)
                .map(|k| k.kind)
                .unwrap_or(KeycodeKind::Basic);

            let is_selected_for_edit = self
                .editor
                .target
                .as_ref()
                .is_some_and(|t| t.row == key.row && t.col == key.col);
            let pressed = keyboard.is_key_pressed(key.row, key.col) || is_selected_for_edit;
            let mut colors = style.colors_for(
                layout_key.layer_ref.unwrap_or(effective_layer),
                first_layer_key_kind,
                is_background_key,
                pressed,
            );

            if transparent {
                colors = colors.ghosted();
            }

            let rect = egui::Rect::from_min_size(
                egui::pos2(key.x * size, key.y * size) + window_pos.to_vec2(),
                egui::vec2(key.w * size, key.h * size),
            );

            let angle = key.r.to_radians();
            let center = rect.center();

            // Only keys with an existing binding slot are clickable; a
            // transparent slot counts, an absent one does not.
            let clickable = hit_test_enabled
                && keyboard
                    .get_action(effective_layer as usize, key.row, key.col)
                    .is_some();
            // Hover tests the visible key face: `paint` shrinks the raw
            // cell by its 0.06*unit margin before drawing.
            let face = rect.shrink(0.06 * size);
            let hovered = clickable
                && overlay_response
                    .hover_pos()
                    .is_some_and(|p| face.contains(key_paint::rotate_point(p, center, -angle)));
            if hovered {
                hovered_key = Some((key.row, key.col, effective_layer as usize));
                if let Some(tooltip) = key_tooltip(&layout_key, transparent) {
                    show_pointer_tooltip(
                        ui,
                        ui.id().with(("overlay_key_tooltip", key.row, key.col)),
                        &tooltip,
                    );
                }
            }

            key_paint::paint(
                ui,
                rect,
                angle,
                &KeyDisplay {
                    key: &layout_key,
                    colors,
                    hovered,
                    pressed,
                    shift_held,
                    ralt_held,
                },
                &style,
            );
        }

        Keys {
            hovered: hovered_key,
            clicked: overlay_response.clicked(),
            dragging: overlay_response.dragged(),
            stopped: overlay_response.drag_stopped(),
        }
    }
}

fn key_tooltip(key: &crate::layout_key::LayoutKey, transparent: bool) -> Option<String> {
    if transparent {
        Some("Transparent".to_string())
    } else {
        key.tooltip_text()
    }
}

fn show_pointer_tooltip(ui: &egui::Ui, id: egui::Id, text: &str) {
    egui::Tooltip::always_open(
        ui.ctx().clone(),
        ui.layer_id(),
        id,
        egui::PopupAnchor::Pointer,
    )
    .gap(12.0)
    .show(|ui| {
        ui.add(egui::Label::new(text).wrap_mode(egui::TextWrapMode::Extend));
    });
}

/// Where the HUD is in physical desktop pixels, while it takes the mouse: its window (the keys
/// and the tooltip band around them, kept on the display) and the keys. `corner` and `content`
/// are the keys', in points of `monitor` from its work area's corner.
pub(crate) fn hud_anchor(
    monitor: &crate::monitors::Monitor,
    corner: egui::Pos2,
    content: egui::Vec2,
) -> crate::foxglove::editor_window::Anchor {
    use crate::foxglove::{hud_popup, popup_window};
    let window = popup_window::physical_rect(&hud_popup::spec_for(
        monitor,
        content,
        corner,
        hud_popup::margin(true),
    ));
    let s = popup_window::scale(monitor);
    let left = monitor.work_area[0] + (corner.x * s).round() as i32;
    let top = monitor.work_area[1] + (corner.y * s).round() as i32;
    crate::foxglove::editor_window::Anchor {
        window,
        keys: [
            left,
            top,
            left + (content.x * s).round() as i32,
            top + (content.y * s).round() as i32,
        ],
        monitor: monitor.id.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::hud_anchor;
    use crate::monitors::Monitor;

    /// Only a click on a key with no editor open lets the new window take the focus; retargeting
    /// an open editor never does.
    #[test]
    fn only_a_click_that_opens_the_editor_asks_for_the_focus() {
        // A Windows checkout may end lines with CR LF.
        let source = include_str!("ui_overlay.rs").replace('\r', "");
        let body = &source[source.find("fn key_clicked").unwrap()..];
        let body = &body[..body
            .find(
                "
    }
",
            )
            .unwrap()];
        assert_eq!(body.matches("user_opens()").count(), 1);
        assert!(
            body.find("target.is_none()").unwrap() < body.find("user_opens()").unwrap(),
            "asked for only when no editor is open"
        );
        assert!(body.find("user_opens()").unwrap() < body.find("retarget(").unwrap());
    }

    #[test]
    fn the_editor_is_told_where_the_hud_is_in_pixels() {
        let monitor = |dpi| Monitor {
            id: "B".into(),
            label: "B".into(),
            primary: false,
            work_area: [1920, 0, 3840, 1040],
            dpi,
        };
        let at = egui::pos2(100.0, 200.0);
        let size = egui::vec2(300.0, 120.0);
        let anchor = hud_anchor(&monitor(96), at, size);
        assert_eq!(anchor.keys, [2020, 200, 2320, 320]);
        assert_eq!(anchor.window, [1964, 144, 2376, 376]);
        assert_eq!(anchor.monitor, "B");
        // 150 %: points are 1.5 pixels, from the work area's corner.
        let anchor = hud_anchor(&monitor(144), at, size);
        assert_eq!(anchor.keys, [2070, 300, 2520, 480]);
        assert_eq!(anchor.window, [1986, 216, 2604, 564]);
    }
}
