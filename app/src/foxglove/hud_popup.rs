//! The layer HUD's popup window (#1655 PR 3, the popup kit, `popup_window.rs`): the layer
//! overlay (the key popup) in a small window of its own instead of on the full-screen overlay.
//!
//! - The window is the HUD's size (the keys), placed at its anchor or where it was dragged
//!   (`overlay_place`), on the chosen display. It exists only while the HUD shows (D3a): it fades
//!   inside the window (egui opacity, as the overlay's own fade did) and the window is destroyed
//!   when the fade is done. Only when the first paint of a popup measured over 80 ms
//!   ([`popup_window::FIRST_PAINT_BUDGET_MS`], D3b) does the window stay a few seconds after the
//!   fade, fully transparent and click-through, so the next layer change shows at once.
//! - It is click-through and never takes focus. While Settings has the focus (or the editor is
//!   open) it takes the mouse, over the keys and a transparent band around them where a key's
//!   tooltip shows ([`TIP_BAND`]); it never activates on that click either.
//! - It is not shown while the PC is away, Foxglove is paused or an exclusive (D3D) full-screen
//!   game runs (D4a): read once per show event; the event is dropped, not queued.
//! - Where the host has no native windows (Wayland) or knows no display, the HUD is drawn on the
//!   overlay as before (`overlay_window/ui_overlay.rs`).
//! - A window Windows stops drawing is closed and made again, once. One that fails again, or never
//!   got on screen, waits for the next event: another layer, another place or size, or the HUD
//!   wanted anew.
//!
//! Polling: none. Start: the overlay becoming visible (a layer change, Settings' preview). Stop:
//! the frames of its own fade, then one `request_repaint_after` for a lingering window's end.
//! The state machine ([`Life`]), the places and the window's description are plain functions,
//! tested without a window.

use std::time::{Duration, Instant};

use egui::{pos2, Align2, Pos2, Rect, Vec2, ViewportCommand};

use super::popup_window::{self, Backend, Gate, Kind, Phase, Popup, Refusal, Spec};
use crate::monitors::Monitor;

/// The transparent band around the keys while the HUD takes the mouse, in points: room for a key's
/// tooltip (egui draws it in the HUD's own window).
pub const TIP_BAND: f32 = 56.0;

/// How long a window stays after its fade when D3b applies (the first paint was over budget).
pub const LINGER: Duration = Duration::from_secs(3);

/// D3b: how long a window lingers, given what the popups' first paints measured.
pub fn linger_for(stats: popup_window::PaintStats) -> Duration {
    if stats.over_budget > 0 {
        LINGER
    } else {
        Duration::ZERO
    }
}

/// Whether the HUD gets a window of its own: the host has native windows and the display is known.
/// Else it is drawn on the overlay, as it was before #1655.
pub fn in_own_window(embed_viewports: bool, monitor_known: bool) -> bool {
    !embed_viewports && monitor_known
}

/// The window's margin: the tooltip band while the HUD takes the mouse, else none.
pub fn margin(clickable: bool) -> f32 {
    if clickable {
        TIP_BAND
    } else {
        0.0
    }
}

/// The HUD's top-left at its alignment's anchor, on a work area `work` points large: the
/// overlay's `anchor(align, offset)`.
pub fn anchor_corner(align: Align2, offset: Vec2, work: Vec2, size: Vec2) -> Pos2 {
    align
        .align_size_within_rect(size, Rect::from_min_size(Pos2::ZERO, work))
        .min
        + offset
}

/// The HUD's window on `monitor`: the keys' size plus `margin`, the keys' corner at
/// `content_corner` (points from the work area's corner).
pub fn spec_for(monitor: &Monitor, content: Vec2, content_corner: Pos2, margin: f32) -> Spec {
    Spec {
        kind: Kind::LayerHud,
        content: [content.x, content.y],
        margin,
        monitor: monitor.clone(),
        corner: [content_corner.x - margin, content_corner.y - margin],
    }
}

/// Where the keys' corner is in the window, in the window's points: the margin, less what the
/// kit moved the window to keep it on its display (the keys stay where they are).
pub fn content_in_window(spec: &Spec, content_corner: Pos2) -> Pos2 {
    let s = popup_window::scale(&spec.monitor);
    let placed = popup_window::physical_rect(spec);
    let wa = spec.monitor.work_area;
    pos2(
        content_corner.x - (placed[0] - wa[0]) as f32 / s,
        content_corner.y - (placed[1] - wa[1]) as f32 / s,
    )
}

// ---- its life ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    /// No window.
    #[default]
    Idle,
    /// Refused at its show event; stays so until the HUD is no longer wanted (not queued).
    Dropped,
    Showing {
        since: Instant,
    },
    Fading {
        since: Instant,
    },
    /// Faded, window kept (D3b), transparent and click-through.
    Lingering {
        until: Instant,
    },
}

/// What a step says to draw.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Out {
    /// The opacity to draw with; `None`: no window.
    pub alpha: Option<f32>,
    /// The window may take the mouse (it is on screen, not fading).
    pub interactive: bool,
    /// The fade started this step.
    pub fading: bool,
    /// The gate dropped the show event this step.
    pub refused: Option<Refusal>,
    /// A frame is due in this long (the fade's, a lingering window's end).
    pub wake: Option<Duration>,
}

/// The HUD window's life: shown while wanted, faded when not, gone after.
#[derive(Debug, Default)]
pub struct Life {
    stage: Stage,
}

fn alpha_at(elapsed: Duration, anim: Duration) -> f32 {
    if anim.is_zero() {
        1.0
    } else {
        (elapsed.as_secs_f32() / anim.as_secs_f32()).clamp(0.0, 1.0)
    }
}

/// Frames to draw while a fade runs.
const FADE_FRAME: Duration = Duration::from_millis(16);

impl Life {
    /// Whether anything of it is left (a window, a fade, a linger).
    pub fn active(&self) -> bool {
        !matches!(self.stage, Stage::Idle | Stage::Dropped)
    }

    /// One frame: `want` the HUD showing; `anim` the fade's length (zero: none); `linger` how
    /// long the window stays after it (D3b). `gate` is read only on a show event.
    pub fn step(
        &mut self,
        want: bool,
        now: Instant,
        anim: Duration,
        linger: Duration,
        gate: &mut dyn FnMut() -> Gate,
    ) -> Out {
        let mut out = Out::default();
        match self.stage {
            Stage::Idle | Stage::Dropped if !want => self.stage = Stage::Idle,
            Stage::Dropped => {}
            Stage::Idle | Stage::Lingering { .. } if want => {
                if let Some(why) = popup_window::refusal(Kind::LayerHud, gate()) {
                    out.refused = Some(why);
                    self.stage = Stage::Dropped;
                } else {
                    // From a lingering window the HUD is at full strength at once.
                    let since = if matches!(self.stage, Stage::Lingering { .. }) {
                        now.checked_sub(anim).unwrap_or(now)
                    } else {
                        now
                    };
                    self.stage = Stage::Showing { since };
                }
            }
            _ => {}
        }
        match self.stage {
            Stage::Idle | Stage::Dropped => {}
            Stage::Showing { since } => {
                if want {
                    let a = alpha_at(now.saturating_duration_since(since), anim);
                    out.alpha = Some(a);
                    out.interactive = true;
                    if a < 1.0 {
                        out.wake = Some(FADE_FRAME);
                    }
                } else if anim.is_zero() {
                    self.after_fade(now, linger, &mut out);
                } else {
                    out.fading = true;
                    self.stage = Stage::Fading { since: now };
                    out.alpha = Some(1.0);
                    out.wake = Some(FADE_FRAME);
                }
            }
            Stage::Fading { since } => {
                if want {
                    // Back before it faded out: on from where the fade had got.
                    let a = 1.0 - alpha_at(now.saturating_duration_since(since), anim);
                    let back = now.checked_sub(anim.mul_f32(a)).unwrap_or(now);
                    self.stage = Stage::Showing { since: back };
                    out.alpha = Some(a);
                    out.interactive = true;
                    out.wake = Some(FADE_FRAME);
                } else {
                    let t = alpha_at(now.saturating_duration_since(since), anim);
                    if t >= 1.0 {
                        self.after_fade(now, linger, &mut out);
                    } else {
                        out.alpha = Some(1.0 - t);
                        out.wake = Some(FADE_FRAME);
                    }
                }
            }
            Stage::Lingering { until } => {
                if now >= until {
                    self.stage = Stage::Idle;
                } else {
                    out.alpha = Some(0.0);
                    out.wake = Some(until - now);
                }
            }
        }
        out
    }

    fn after_fade(&mut self, now: Instant, linger: Duration, out: &mut Out) {
        if linger.is_zero() {
            self.stage = Stage::Idle;
        } else {
            self.stage = Stage::Lingering {
                until: now + linger,
            };
            out.alpha = Some(0.0);
            out.wake = Some(linger);
        }
    }
}

// ---- the window --------------------------------------------------------------------------

/// The HUD's window while it exists.
struct Live {
    popup: Popup,
    /// The window's description as it was made: handed to egui unchanged every frame, so egui
    /// never patches the window (the kit places and sizes it).
    builder: egui::ViewportBuilder,
    /// The window passes the mouse through (the builder's start).
    passthrough: bool,
    /// It has been on screen.
    shown: bool,
    /// What it was last drawn for.
    asked: Asked,
}

/// A change of this is a new event for a window that failed: the window's description and the
/// keyboard's layers.
type Asked = (Spec, u64);

/// What the overlay wants of the HUD this frame.
pub struct Want {
    pub visible: bool,
    /// The keys' size, and where their corner is, in points from the display's work area.
    pub content: Vec2,
    pub corner: Pos2,
    /// The HUD takes the mouse (Settings has the focus, or the editor is open).
    pub clickable: bool,
    pub now: Instant,
    /// The fade's length ([`fade_length`]).
    pub anim: Duration,
    /// The keyboard's layers (`Keyboard::layer_bits`).
    pub layers: u64,
}

/// The HUD: its life and its window.
#[derive(Default)]
pub struct Hud {
    life: Life,
    live: Option<Live>,
    /// What a window lost on screen has already been made again for.
    remade: Option<Asked>,
}

/// The fade's length: egui's animation time, none while animations are off.
pub fn fade_length(ctx: &egui::Context, animations: bool) -> Duration {
    if animations {
        Duration::from_secs_f32(ctx.global_style().animation_time.max(0.0))
    } else {
        Duration::ZERO
    }
}

impl Hud {
    /// Something of it is left, so the frame needs the display list even when it is not wanted.
    pub fn active(&self) -> bool {
        self.life.active() || self.live.is_some()
    }

    /// Whether a window exists.
    #[cfg(test)]
    pub fn has_window(&self) -> bool {
        self.live.is_some()
    }

    /// One frame of the root: shows, moves, fades or drops the HUD's window. `paint` draws the
    /// keys in a `Ui` whose area is exactly the keys' (`alpha`: the fade's); its result comes back
    /// when the window was drawn this frame.
    pub fn frame<T>(
        &mut self,
        ctx: &egui::Context,
        want: &Want,
        monitor: &Monitor,
        b: &dyn Backend,
        gate: &mut dyn FnMut() -> Gate,
        paint: impl FnOnce(&mut egui::Ui, f32) -> T,
    ) -> Option<T> {
        let linger = linger_for(popup_window::first_paint_stats());
        let out = self
            .life
            .step(want.visible, want.now, want.anim, linger, gate);
        if let Some(why) = out.refused {
            // Not eprintln: a closed stderr must not panic the UI thread.
            let _ = std::io::Write::write_fmt(
                &mut std::io::stderr(),
                format_args!("Foxglove: layer HUD popup not shown ({why:?})\n"),
            );
            super::popup_window::note_skipped(super::popup_window::Kind::LayerHud, why);
        }
        let Some(alpha) = out.alpha else {
            if let Some(l) = self.live.as_mut() {
                l.popup.close();
            }
            self.live = None;
            self.remade = None;
            return None;
        };
        let clickable = want.clickable && out.interactive;
        let spec = spec_for(monitor, want.content, want.corner, margin(clickable));
        let asked = (spec.clone(), want.layers);
        if let Some(l) = self.live.as_ref() {
            if l.popup.phase() == Phase::Failed {
                // Not showing its viewport this pass closes the window.
                if !want.visible {
                    // Nothing to fade: the next time it is wanted is a new show.
                    *self = Hud::default();
                    return None;
                }
                let lost = l.shown && self.remade.as_ref() != Some(&asked);
                if lost || l.asked != asked {
                    if lost {
                        self.remade = Some(asked);
                    }
                    self.live = None;
                    ctx.request_repaint();
                } else if let Some(d) = out.wake {
                    ctx.request_repaint_after(d);
                }
                return None;
            }
        }
        let l = self.live.get_or_insert_with(|| Live {
            builder: popup_window::builder(&spec),
            popup: Popup::new(spec.clone()),
            passthrough: true,
            shown: false,
            asked: asked.clone(),
        });
        l.asked = asked;
        if out.fading {
            l.popup.start_fade();
        }
        if l.popup.spec != spec {
            // The HUD moved (dragged, another display or alignment) or the band came or went:
            // the same window, moved and sized.
            l.popup.re_place_with(spec.clone(), b);
        }
        let at = content_in_window(&spec, want.corner);
        let area = Rect::from_min_size(at, want.content);
        let builder = l.builder.clone();
        let mut paint = Some(paint);
        let drawn = ctx.show_viewport_immediate(Kind::LayerHud.viewport_id(), builder, |ui, _| {
            l.popup.on_frame_with(b);
            l.shown |= l.popup.phase().on_screen();
            if l.popup.is_starting() || l.popup.phase() == Phase::Failed {
                // Shown cloaked, then uncloaked a frame after its first paint: each asks for the
                // next. A failed one asks for the pass that closes it.
                ui.ctx().request_repaint();
            }
            if l.passthrough == clickable {
                // winit re-applies all its window flags for this (and would hide the window and
                // drop its layer); the kit's subclass keeps it shown and layered
                // (`popup_window::restyle`, `popup_window::keep_shown`).
                l.passthrough = !clickable;
                ui.ctx()
                    .send_viewport_cmd(ViewportCommand::MousePassthrough(!clickable));
                // One more pass after the style change: it checks the window is still drawn.
                ui.ctx().request_repaint();
            }
            let paint = paint.take()?;
            Some(
                ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| paint(ui, alpha))
                    .inner,
            )
        });
        if let Some(d) = out.wake {
            ctx.request_repaint_after(d);
        }
        drawn
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;
    use std::cell::{Cell, RefCell};

    const ANIM: Duration = Duration::from_millis(83);
    const KEYS: Vec2 = vec2(300.0, 100.0);

    #[test]
    fn a_host_with_one_surface_or_no_display_keeps_the_hud_on_the_overlay() {
        assert!(in_own_window(false, true));
        assert!(!in_own_window(true, true), "Wayland's one surface");
        assert!(!in_own_window(false, false), "no display list");
    }

    fn open(gate: Gate) -> impl FnMut() -> Gate {
        move || gate
    }

    #[test]
    fn the_anchor_is_where_the_overlay_put_it() {
        let work = vec2(1920.0, 1032.0);
        let at = |a, o| anchor_corner(a, o, work, KEYS);
        assert_eq!(at(Align2::LEFT_TOP, vec2(8.0, 8.0)), pos2(8.0, 8.0));
        assert_eq!(
            at(Align2::RIGHT_BOTTOM, vec2(-8.0, -8.0)),
            pos2(1920.0 - 300.0 - 8.0, 1032.0 - 100.0 - 8.0)
        );
        assert_eq!(
            at(Align2::CENTER_BOTTOM, vec2(0.0, -8.0)),
            pos2((1920.0 - 300.0) / 2.0, 1032.0 - 100.0 - 8.0)
        );
        assert_eq!(
            at(Align2::CENTER_TOP, vec2(0.0, 8.0)),
            pos2((1920.0 - 300.0) / 2.0, 8.0)
        );
    }

    #[test]
    fn the_band_is_there_only_while_it_takes_the_mouse() {
        assert_eq!(margin(false), 0.0);
        assert_eq!(margin(true), TIP_BAND);
    }

    #[test]
    fn the_keys_stay_put_when_the_window_is_kept_on_the_display() {
        let m = display(144);
        // At the display's corner the band would hang outside: the window is moved in, and the
        // keys sit at the band's inner edge, where they were.
        let spec = spec_for(&m, KEYS, pos2(0.0, 0.0), TIP_BAND);
        assert_eq!(content_in_window(&spec, pos2(0.0, 0.0)), pos2(0.0, 0.0));
        // Away from the edges the keys sit one margin in.
        let spec = spec_for(&m, KEYS, pos2(400.0, 300.0), TIP_BAND);
        let at = content_in_window(&spec, pos2(400.0, 300.0));
        assert!(
            (at.x - TIP_BAND).abs() < 1.0 && (at.y - TIP_BAND).abs() < 1.0,
            "{at:?}"
        );
    }

    #[test]
    fn it_is_drawn_for_the_whole_time_it_is_wanted_and_then_fades_out_and_goes() {
        let t0 = Instant::now();
        let mut life = Life::default();
        let mut gate = open(Gate::default());
        let out = life.step(true, t0, ANIM, Duration::ZERO, &mut gate);
        assert_eq!(out.alpha, Some(0.0), "fades in as the overlay's window did");
        assert!(out.interactive);
        let out = life.step(true, t0 + ANIM, ANIM, Duration::ZERO, &mut gate);
        assert_eq!(out.alpha, Some(1.0));
        assert_eq!(out.wake, None, "nothing to wake for once it is full");
        let t1 = t0 + ANIM * 2;
        let out = life.step(false, t1, ANIM, Duration::ZERO, &mut gate);
        assert!(out.fading);
        assert_eq!(out.alpha, Some(1.0));
        assert!(!out.interactive, "a fading HUD takes no mouse");
        let out = life.step(false, t1 + ANIM / 2, ANIM, Duration::ZERO, &mut gate);
        let a = out.alpha.unwrap();
        assert!(a > 0.0 && a < 1.0, "{a}");
        let out = life.step(false, t1 + ANIM, ANIM, Duration::ZERO, &mut gate);
        assert_eq!(out.alpha, None, "D3a: the window goes with the fade");
        assert!(!life.active());
    }

    #[test]
    fn without_animations_it_goes_at_once() {
        let t0 = Instant::now();
        let mut life = Life::default();
        let mut gate = open(Gate::default());
        let out = life.step(true, t0, Duration::ZERO, Duration::ZERO, &mut gate);
        assert_eq!(out.alpha, Some(1.0));
        let out = life.step(false, t0, Duration::ZERO, Duration::ZERO, &mut gate);
        assert_eq!(out.alpha, None);
        assert!(!life.active());
    }

    #[test]
    fn it_comes_back_from_a_fade_from_where_the_fade_got() {
        let t0 = Instant::now();
        let mut life = Life::default();
        let mut gate = open(Gate::default());
        life.step(true, t0, Duration::ZERO, Duration::ZERO, &mut gate);
        let t1 = t0 + Duration::from_secs(1);
        life.step(false, t1, ANIM, Duration::ZERO, &mut gate);
        let out = life.step(true, t1 + ANIM / 4, ANIM, Duration::ZERO, &mut gate);
        let a = out.alpha.unwrap();
        assert!((a - 0.75).abs() < 0.02, "{a}");
        assert!(out.interactive);
    }

    #[test]
    fn the_gate_is_read_once_per_show_event_and_a_refusal_is_not_queued() {
        let t0 = Instant::now();
        for (gate, why) in [
            (
                Gate {
                    away: true,
                    ..Gate::default()
                },
                Refusal::Away,
            ),
            (
                Gate {
                    paused: true,
                    ..Gate::default()
                },
                Refusal::Paused,
            ),
            (
                Gate {
                    exclusive_fullscreen: true,
                    ..Gate::default()
                },
                Refusal::ExclusiveFullscreen,
            ),
        ] {
            let reads = Cell::new(0);
            let mut read = || {
                reads.set(reads.get() + 1);
                gate
            };
            let mut life = Life::default();
            let out = life.step(true, t0, ANIM, Duration::ZERO, &mut read);
            assert_eq!((out.alpha, out.refused), (None, Some(why)));
            // Wanted on, the gate no longer refusing: still dropped, and not read again.
            let mut free = open(Gate::default());
            let out = life.step(true, t0 + ANIM, ANIM, Duration::ZERO, &mut free);
            assert_eq!(out.alpha, None, "{why:?}: not queued, not shown late");
            assert_eq!(reads.get(), 1);
            // Not wanted, then wanted again: a new event, the gate decides again.
            life.step(false, t0 + ANIM * 2, ANIM, Duration::ZERO, &mut free);
            let out = life.step(true, t0 + ANIM * 3, ANIM, Duration::ZERO, &mut free);
            assert!(out.alpha.is_some(), "{why:?}");
        }
        // Wanted for a long time: read once.
        let reads = Cell::new(0);
        let mut read = || {
            reads.set(reads.get() + 1);
            Gate::default()
        };
        let mut life = Life::default();
        for i in 0..10 {
            life.step(true, t0 + ANIM * i, ANIM, Duration::ZERO, &mut read);
        }
        assert_eq!(reads.get(), 1);
    }

    #[test]
    fn a_slow_first_paint_keeps_the_window_a_while_hidden() {
        let slow = popup_window::PaintStats {
            count: 1,
            last_ms: 120,
            max_ms: 120,
            over_budget: 1,
        };
        let fast = popup_window::PaintStats {
            count: 1,
            last_ms: 30,
            max_ms: 30,
            over_budget: 0,
        };
        assert_eq!(linger_for(fast), Duration::ZERO, "D3a: destroyed");
        assert_eq!(linger_for(slow), LINGER, "D3b");
        let t0 = Instant::now();
        let mut life = Life::default();
        let mut gate = open(Gate::default());
        life.step(true, t0, ANIM, LINGER, &mut gate);
        let t1 = t0 + Duration::from_secs(1);
        life.step(false, t1, ANIM, LINGER, &mut gate);
        let out = life.step(false, t1 + ANIM, ANIM, LINGER, &mut gate);
        assert_eq!(out.alpha, Some(0.0), "kept, drawn transparent");
        assert!(!out.interactive);
        assert!(life.active());
        // The next layer change shows at once, in the same window.
        let out = life.step(true, t1 + ANIM * 2, ANIM, LINGER, &mut gate);
        assert_eq!(out.alpha, Some(1.0));
        // Left alone it goes when its time is up.
        life.step(false, t1 + Duration::from_secs(5), ANIM, LINGER, &mut gate);
        life.step(
            false,
            t1 + Duration::from_secs(5) + ANIM,
            ANIM,
            LINGER,
            &mut gate,
        );
        let out = life.step(false, t1 + Duration::from_secs(9), ANIM, LINGER, &mut gate);
        assert_eq!(out.alpha, None);
        assert!(!life.active());
    }

    // ---- the window: no real window anywhere ------------------------------------------

    #[derive(Default)]
    struct Fake {
        calls: RefCell<Vec<String>>,
        /// Windows draws nothing of the window, and setting its alpha does not help.
        undrawn: Cell<bool>,
    }

    impl Fake {
        fn count(&self, what: &str) -> usize {
            self.calls
                .borrow()
                .iter()
                .filter(|c| c.starts_with(what))
                .count()
        }
    }

    impl Backend for Fake {
        fn find(&self, title: &str) -> Option<isize> {
            self.calls.borrow_mut().push(format!("find {title}"));
            Some(9)
        }
        fn prepare(&self, h: isize, _spec: &Spec) -> bool {
            self.calls.borrow_mut().push(format!("prepare {h}"));
            true
        }
        fn drawable(&self, _h: isize) -> bool {
            !self.undrawn.get()
        }
        fn show_no_activate(&self, h: isize) {
            self.calls
                .borrow_mut()
                .push(format!("show_no_activate {h}"));
        }
        fn uncloak(&self, h: isize) {
            self.calls.borrow_mut().push(format!("uncloak {h}"));
        }
        fn place(&self, h: isize, rect: [i32; 4]) {
            self.calls.borrow_mut().push(format!("place {h} {rect:?}"));
        }
        fn rename(&self, h: isize, name: &str) {
            self.calls.borrow_mut().push(format!("rename {h} {name}"));
        }
    }

    fn display(dpi: u32) -> Monitor {
        let s = dpi as f32 / 96.0;
        Monitor {
            id: "D".into(),
            label: "D".into(),
            primary: true,
            work_area: [100, 50, 100 + (1920.0 * s) as i32, 50 + (1032.0 * s) as i32],
            dpi,
        }
    }

    /// Runs `f` on a thread of its own with immediate viewports as eframe's, so
    /// `show_viewport_immediate` runs the HUD's pass. No window exists.
    fn headless<T: Send + 'static>(f: impl FnOnce(&egui::Context) -> T + Send + 'static) -> T {
        std::thread::spawn(move || {
            egui::Context::set_immediate_viewport_renderer(|ctx, viewport| {
                let mut input = egui::RawInput {
                    viewport_id: viewport.ids.this,
                    ..Default::default()
                };
                input
                    .viewports
                    .insert(viewport.ids.this, Default::default());
                input.viewports.insert(
                    crate::foxglove::overlay_viewport::overlay_viewport_id(),
                    Default::default(),
                );
                let mut cb = viewport.viewport_ui_cb;
                let mut out = ctx.run_ui(input, |ui| cb(ui));
                out.textures_delta.clear();
            });
            let ctx = super::super::pc_lights_ui::tests::test_ctx();
            ctx.set_embed_viewports(false);
            f(&ctx)
        })
        .join()
        .unwrap()
    }

    fn want(visible: bool, clickable: bool, now: Instant) -> Want {
        Want {
            visible,
            content: KEYS,
            corner: pos2(20.0, 30.0),
            clickable,
            now,
            anim: ANIM,
            layers: 1,
        }
    }

    /// `n` passes of a wanted HUD showing `layers`; whether the last one showed its viewport.
    fn passes(ctx: &egui::Context, hud: &mut Hud, layers: u64, n: u32, b: &Fake) -> bool {
        let mut w = want(true, false, Instant::now());
        w.anim = Duration::ZERO;
        w.layers = layers;
        let mut shown = false;
        for _ in 0..n {
            shown = pass(ctx, hud, &w, &display(96), b)
                .0
                .contains_key(&Kind::LayerHud.viewport_id());
        }
        shown
    }

    #[test]
    fn a_window_lost_on_screen_is_made_again_once() {
        headless(|ctx| {
            let (mut hud, fake) = (Hud::default(), Fake::default());
            passes(ctx, &mut hud, 1, 4, &fake);
            assert_eq!(fake.count("uncloak"), 1);
            fake.undrawn.set(true);
            passes(ctx, &mut hud, 1, 1, &fake);
            assert!(!passes(ctx, &mut hud, 1, 1, &fake), "closed");
            passes(ctx, &mut hud, 1, 1, &fake);
            assert_eq!(fake.count("find"), 2, "a new window, with no new event");
            // The new one never gets on screen: no more tries for the same event.
            assert!(!passes(ctx, &mut hud, 1, 8, &fake));
            assert_eq!(fake.count("find"), 2, "{:?}", fake.calls.borrow());
            // It works again: the next layer change brings it back.
            fake.undrawn.set(false);
            assert!(passes(ctx, &mut hud, 3, 5, &fake));
            assert_eq!((fake.count("find"), fake.count("uncloak")), (3, 2));
        });
    }

    #[test]
    fn a_window_that_never_got_on_screen_waits_for_the_next_event() {
        headless(|ctx| {
            let (mut hud, fake) = (Hud::default(), Fake::default());
            fake.undrawn.set(true);
            assert!(!passes(ctx, &mut hud, 1, 10, &fake));
            assert_eq!(fake.count("find"), 1);
            // Each layer change tries once more.
            passes(ctx, &mut hud, 3, 6, &fake);
            assert_eq!(fake.count("find"), 2);
            // No longer wanted, then wanted: a new show.
            let gone = want(false, false, Instant::now());
            pass(ctx, &mut hud, &gone, &display(96), &fake);
            passes(ctx, &mut hud, 3, 6, &fake);
            assert_eq!(fake.count("find"), 3);
            assert_eq!(fake.count("uncloak"), 0);
        });
    }

    /// One root pass; the viewports it showed, and what the paint closure was given.
    fn pass(
        ctx: &egui::Context,
        hud: &mut Hud,
        w: &Want,
        m: &Monitor,
        b: &Fake,
    ) -> (
        std::collections::BTreeMap<egui::ViewportId, egui::ViewportOutput>,
        Option<(Rect, f32)>,
    ) {
        let mut input = egui::RawInput::default();
        input.viewports.insert(
            crate::foxglove::overlay_viewport::overlay_viewport_id(),
            Default::default(),
        );
        let mut drawn = None;
        let mut out = ctx.run_ui(input, |ui| {
            drawn = hud.frame(ui.ctx(), w, m, b, &mut || Gate::default(), |ui, alpha| {
                (ui.max_rect(), alpha)
            });
        });
        out.textures_delta.clear();
        (out.viewport_output, drawn)
    }

    #[test]
    fn the_hud_is_a_window_of_its_own_that_never_takes_focus() {
        let (out, drawn, calls) = headless(|ctx| {
            let (mut hud, fake) = (Hud::default(), Fake::default());
            let (out, drawn) = pass(
                ctx,
                &mut hud,
                &want(true, false, Instant::now()),
                &display(96),
                &fake,
            );
            (out, drawn, fake.calls.into_inner())
        });
        let v = out
            .get(&Kind::LayerHud.viewport_id())
            .expect("the HUD has a viewport while it shows");
        let b = &v.builder;
        assert_eq!(b.title.as_deref(), Some(Kind::LayerHud.lookup_title()));
        assert_eq!(b.active, Some(false), "never created active");
        assert_eq!(b.mouse_passthrough, Some(true), "click-through");
        assert_eq!(b.window_level, Some(egui::WindowLevel::AlwaysOnTop));
        assert_eq!(b.decorations, Some(false));
        assert_eq!(b.transparent, Some(true));
        assert_eq!(b.taskbar, Some(false));
        assert_eq!(b.visible, Some(!cfg!(target_os = "windows")));
        assert_eq!(b.inner_size, Some(KEYS), "keys-sized, no margin");
        let (area, _) = drawn.expect("painted");
        assert_eq!(area.size(), KEYS);
        assert!(calls.iter().any(|c| c.starts_with("find")), "{calls:?}");
    }

    #[test]
    fn the_window_exists_only_while_the_hud_shows_and_fades() {
        let (before, during, fading, after, kept) = headless(|ctx| {
            let (mut hud, fake) = (Hud::default(), Fake::default());
            let (m, id) = (display(96), Kind::LayerHud.viewport_id());
            let t0 = Instant::now();
            let before = pass(ctx, &mut hud, &want(false, false, t0), &m, &fake)
                .0
                .contains_key(&id);
            let during = pass(ctx, &mut hud, &want(true, false, t0), &m, &fake)
                .0
                .contains_key(&id);
            let t1 = t0 + Duration::from_secs(1);
            let fading = pass(ctx, &mut hud, &want(false, false, t1), &m, &fake)
                .0
                .contains_key(&id);
            let after = pass(ctx, &mut hud, &want(false, false, t1 + ANIM), &m, &fake)
                .0
                .contains_key(&id);
            (before, during, fading, after, hud.has_window())
        });
        assert!(!before, "no window before the first layer");
        assert!(during);
        assert!(fading, "it fades inside its window");
        assert!(!after, "D3a: the pass after the fade does not show it");
        assert!(!kept, "and its state is dropped");
    }

    #[test]
    fn the_window_takes_the_mouse_only_while_settings_has_it() {
        let (clickable, size_clickable, size_plain) = headless(|ctx| {
            let (mut hud, fake) = (Hud::default(), Fake::default());
            let m = display(96);
            let t0 = Instant::now();
            for i in 0..4 {
                pass(ctx, &mut hud, &want(true, false, t0 + ANIM * i), &m, &fake);
            }
            let plain = fake.count("place 9");
            let (_, drawn) = pass(ctx, &mut hud, &want(true, true, t0 + ANIM * 5), &m, &fake);
            (
                drawn.unwrap().0.size(),
                fake.count("place 9") - plain,
                plain,
            )
        });
        assert_eq!(clickable, KEYS, "the keys keep their size inside the band");
        assert_eq!(size_clickable, 1, "the window grew by the band, once");
        assert_eq!(size_plain, 0, "and not before");
    }

    #[test]
    fn it_shows_without_activating_and_uncloaks_after_its_first_frames() {
        let fake = headless(|ctx| {
            let (mut hud, fake) = (Hud::default(), Fake::default());
            let t0 = Instant::now();
            for i in 0..6 {
                pass(
                    ctx,
                    &mut hud,
                    &want(true, false, t0 + ANIM * i),
                    &display(144),
                    &fake,
                );
            }
            fake
        });
        assert_eq!(fake.count("find"), 1, "one window for the whole time");
        assert_eq!(fake.count("show_no_activate"), 1);
        assert_eq!(fake.count("uncloak"), 1);
        let order: Vec<String> = fake
            .calls
            .borrow()
            .iter()
            .map(|c| c.split(' ').next().unwrap().to_string())
            .collect();
        let at = |w: &str| order.iter().position(|c| c == w).unwrap();
        assert!(at("find") < at("prepare") && at("prepare") < at("show_no_activate"));
        assert!(at("show_no_activate") < at("uncloak"));
    }

    #[test]
    fn a_refused_show_makes_no_window() {
        let (made, hud_active) = headless(|ctx| {
            let (mut hud, fake) = (Hud::default(), Fake::default());
            let mut input = egui::RawInput::default();
            input.viewports.insert(
                crate::foxglove::overlay_viewport::overlay_viewport_id(),
                Default::default(),
            );
            let mut out = ctx.run_ui(input, |ui| {
                hud.frame(
                    ui.ctx(),
                    &want(true, false, Instant::now()),
                    &display(96),
                    &fake,
                    &mut || Gate {
                        exclusive_fullscreen: true,
                        ..Gate::default()
                    },
                    |_, _| (),
                );
            });
            out.textures_delta.clear();
            (
                out.viewport_output
                    .contains_key(&Kind::LayerHud.viewport_id()),
                hud.active(),
            )
        });
        assert!(!made, "D4a: no HUD over an exclusive full-screen game");
        assert!(!hud_active);
    }
}
