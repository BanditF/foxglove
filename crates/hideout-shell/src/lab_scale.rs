// SPDX-License-Identifier: MIT
//! A lab-only way to draw Hideout at 125 % or 150 % without touching a display setting.
//!
//! A lab hub started with `HIDEOUT_LAB_SCALE=1.25` or `1.5` zooms egui so its window draws at
//! exactly that many pixels per point; Windows and every display keep their own settings. A
//! lab capture (`capture`) then shows the pages as a display of that scaling would.
//!
//! Only in a build with the `lab-switches` feature (never the installed Hideout) and only for a
//! hub that serves lab control (lab mode on a folder of its own). Any other hub never reads the
//! variable, and the installed build's [`apply`] does nothing.

#[cfg(feature = "lab-switches")]
use std::sync::OnceLock;

use crate::egui;
use crate::paths::HubPaths;

/// The variable naming the scale.
#[cfg(feature = "lab-switches")]
pub const ENV: &str = "HIDEOUT_LAB_SCALE";

/// The scales a lab may ask for.
#[cfg(any(test, feature = "lab-switches"))]
const SCALES: [f32; 2] = [1.25, 1.5];

/// The scale asked for, if this hub may ask and the words are one of [`SCALES`].
#[cfg(any(test, feature = "lab-switches"))]
fn scale_if_allowed(lab_hub: bool, asked: Option<&str>) -> Option<f32> {
    let asked: f32 = asked?.trim().parse().ok()?;
    (lab_hub && SCALES.contains(&asked)).then_some(asked)
}

/// Brings `ctx` to `forced` pixels per point once its window's own scaling is known. True when
/// the zoom changed (it takes effect on the next pass).
#[cfg(any(test, feature = "lab-switches"))]
fn zoom_to(ctx: &egui::Context, forced: f32) -> bool {
    let Some(native) = ctx.native_pixels_per_point().filter(|n| *n > 0.0) else {
        return false;
    };
    let zoom = forced / native;
    if (ctx.zoom_factor() - zoom).abs() < 1e-4 {
        return false;
    }
    ctx.set_zoom_factor(zoom);
    true
}

/// Each frame of the hub window: holds a lab hub's asked scale. The variable is read once.
#[cfg(feature = "lab-switches")]
pub fn apply(paths: &HubPaths, ctx: &egui::Context) {
    static ASKED: OnceLock<Option<f32>> = OnceLock::new();
    let lab_hub = crate::lab_control::enabled(paths);
    if !lab_hub {
        return;
    }
    let forced =
        ASKED.get_or_init(|| scale_if_allowed(lab_hub, std::env::var(ENV).ok().as_deref()));
    if let Some(forced) = *forced {
        if zoom_to(ctx, forced) {
            log::info!(
                "lab: drawing at {} %; no display setting is changed",
                (forced * 100.0).round()
            );
            ctx.request_repaint();
        }
    }
}

/// The installed Hideout never reads the variable.
#[cfg(not(feature = "lab-switches"))]
pub fn apply(_: &HubPaths, _: &egui::Context) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_lab_hub_takes_a_known_scale() {
        assert_eq!(scale_if_allowed(true, Some("1.5")), Some(1.5));
        assert_eq!(scale_if_allowed(true, Some(" 1.25 ")), Some(1.25));
        assert_eq!(scale_if_allowed(false, Some("1.5")), None);
        for other in ["", "1", "2", "150", "1.4", "NaN", "big"] {
            assert_eq!(scale_if_allowed(true, Some(other)), None, "{other}");
        }
        assert_eq!(scale_if_allowed(true, None), None);
    }

    /// On displays of two scalings the context ends at the asked pixels per point, and is left
    /// alone once there.
    #[test]
    fn a_headless_context_is_brought_to_the_asked_scale() {
        for native in [1.0_f32, 2.0] {
            for forced in SCALES {
                let ctx = egui::Context::default();
                let input = || {
                    let mut input = egui::RawInput::default();
                    input
                        .viewports
                        .entry(egui::ViewportId::ROOT)
                        .or_default()
                        .native_pixels_per_point = Some(native);
                    input
                };
                let _ = ctx.run(input(), |ctx| {
                    assert!(zoom_to(ctx, forced) || forced == native);
                });
                let _ = ctx.run(input(), |ctx| {
                    assert!((ctx.pixels_per_point() - forced).abs() < 1e-3);
                    assert!(!zoom_to(ctx, forced), "already there");
                });
            }
        }
    }

    #[test]
    fn the_variable_is_read_in_a_lab_switches_build_only() {
        let source = include_str!("lab_scale.rs").replace("\r\n", "\n");
        let at = source.find("pub const ENV").expect("the variable");
        assert!(source[..at]
            .trim_end()
            .ends_with("#[cfg(feature = \"lab-switches\")]"));
        assert!(source.contains("#[cfg(not(feature = \"lab-switches\"))]\npub fn apply("));
        let shell = include_str!("shell.rs");
        assert!(shell.contains("crate::lab_scale::apply(&self.shared.paths, ctx);"));
    }
}
