//! A lab-only way to draw Foxglove at 125 % or 150 % without touching a display setting.
//!
//! Layout faults at another scaling were found only by a person who changed Windows' own
//! setting. A lab build can be told a scale instead, `FOXGLOVE_LAB_SCALE=1.25` or `1.5`: egui is
//! zoomed so the main display draws at exactly that many pixels per point (every page and window
//! of the app), and the popup kit places and sizes the knob card's and the layer HUD's windows
//! with the same number ([`zoom`], `popup_window::scale`). Windows and every display keep their
//! own settings; a display scaled differently from the main one is zoomed by the same factor.
//! Dragging the HUD or the overlay is not covered (those read the display's real scaling).
//!
//! Only in a lab build (the `lab-hooks` feature, never released) and only in a lab run
//! (`lab_run::lab_run`). Any other run never reads the variable, and in a release build
//! [`zoom`] is the constant 1.

#[cfg(feature = "lab-hooks")]
use std::sync::OnceLock;

/// The variable naming the scale.
#[cfg(feature = "lab-hooks")]
pub const SCALE: &str = "FOXGLOVE_LAB_SCALE";

/// The scales a lab may ask for.
#[cfg(any(test, feature = "lab-hooks"))]
const SCALES: [f32; 2] = [1.25, 1.5];

#[cfg(feature = "lab-hooks")]
static ZOOM: OnceLock<f32> = OnceLock::new();

/// The scale asked for, if this run may ask and the words are one of [`SCALES`].
#[cfg(any(test, feature = "lab-hooks"))]
fn scale_if_allowed(lab_build: bool, lab_run: bool, asked: Option<&str>) -> Option<f32> {
    let asked: f32 = asked?.trim().parse().ok()?;
    let known = SCALES.contains(&asked);
    (lab_build && lab_run && known).then_some(asked)
}

/// The zoom that makes a display of `native` pixels per point draw at `forced`.
#[cfg(any(test, feature = "lab-hooks"))]
fn zoom_for(forced: f32, native: f32) -> f32 {
    if native > 0.0 {
        forced / native
    } else {
        forced
    }
}

/// How much this run's pixels per point differ from each display's own: 1 in every normal run.
#[cfg(feature = "lab-hooks")]
pub fn zoom() -> f32 {
    ZOOM.get().copied().unwrap_or(1.0)
}

/// A release build has no forced scale.
#[cfg(not(feature = "lab-hooks"))]
pub const fn zoom() -> f32 {
    1.0
}

/// Applies the asked scale to the app's context, once, before the first frame.
#[cfg(feature = "lab-hooks")]
pub fn start(ctx: &egui::Context) {
    let asked = std::env::var(SCALE).ok();
    let Some(forced) = scale_if_allowed(true, super::lab_run::lab_run(), asked.as_deref()) else {
        return;
    };
    let monitors = crate::monitors::list();
    let native = crate::monitors::find(&monitors, "").map_or(1.0, |m| m.scale());
    let zoom = *ZOOM.get_or_init(|| zoom_for(forced, native));
    ctx.set_zoom_factor(zoom);
    eprintln!(
        "Foxglove: lab: drawing at {} % (zoom {zoom:.3} over the main display's {} %); no \
         display setting is changed",
        (forced * 100.0).round(),
        (native * 100.0).round()
    );
}

/// A release build never reads the variable.
#[cfg(not(feature = "lab-hooks"))]
pub fn start(_: &egui::Context) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_lab_build_in_a_lab_run_takes_a_known_scale() {
        assert_eq!(scale_if_allowed(true, true, Some("1.5")), Some(1.5));
        assert_eq!(scale_if_allowed(true, true, Some(" 1.25 ")), Some(1.25));
        assert_eq!(scale_if_allowed(false, true, Some("1.5")), None);
        assert_eq!(scale_if_allowed(true, false, Some("1.5")), None);
        for other in ["", "1", "2", "150", "1.4", "-1.5", "NaN", "inf", "big"] {
            assert_eq!(scale_if_allowed(true, true, Some(other)), None, "{other}");
        }
        assert_eq!(scale_if_allowed(true, true, None), None);
    }

    #[test]
    fn the_zoom_brings_any_display_to_the_asked_scale() {
        for native in [1.0_f32, 1.25, 1.5, 2.0] {
            for forced in SCALES {
                assert!((zoom_for(forced, native) * native - forced).abs() < 1e-5);
            }
        }
        assert_eq!(zoom_for(1.5, 0.0), 1.5);
    }

    /// The knob card's window (236 x 48 points and a 2 point margin) at each asked scale, on
    /// displays of two scalings: the same physical pixels the kit would use there for real.
    #[test]
    fn a_forced_scale_sizes_a_popup_as_that_display_would() {
        use super::super::popup_window::physical_size;
        for native in [1.0_f32, 2.0] {
            let at = |forced| physical_size([236.0, 48.0], 2.0, native * zoom_for(forced, native));
            assert_eq!(at(1.25), [300, 65]);
            assert_eq!(at(1.5), [360, 78]);
        }
    }

    /// The seam: the app's one context is told before its first frame.
    #[test]
    fn the_app_starts_it() {
        let host = include_str!("../platform/eframe_host.rs");
        assert!(host.contains("lab_scale::start(&cc.egui_ctx);"));
    }

    #[test]
    fn a_run_nobody_asked_is_not_zoomed() {
        assert_eq!(zoom(), 1.0);
    }

    #[test]
    fn the_variable_is_read_by_lab_builds_only() {
        let source = include_str!("lab_scale.rs").replace("\r\n", "\n");
        let code = &source[..source
            .find("#[cfg(test)]\nmod tests")
            .unwrap_or(source.len())];
        let at = code.find("pub const SCALE").expect("the variable");
        assert!(code[..at]
            .trim_end()
            .ends_with("#[cfg(feature = \"lab-hooks\")]"));
        assert_eq!(code.matches("env::var").count(), 1);
        assert!(code.contains("#[cfg(not(feature = \"lab-hooks\"))]\npub const fn zoom()"));
    }
}
