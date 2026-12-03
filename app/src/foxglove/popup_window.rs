//! The popup kit (BanditF/foxglove#1655): one small window per popup surface instead of one
//! full-screen overlay carrying them all. The knob card uses it (PR 2, `knob_popup.rs`); the layer
//! HUD and the tray panel move onto it in the following PRs (`review/ux-plan-1655.md` section 6).
//!
//! What a kit popup is:
//! - it exists only while showing: made on its show event at its final place and size, dropped
//!   when done (egui closes an immediate viewport that a pass doesn't show);
//! - created hidden ([`builder`]), found by its unique lookup title, styled as a tool window that
//!   never activates, given DWM per-pixel alpha, placed in physical pixels (two steps, so a
//!   display with other scaling takes the right size), cloaked, shown with `SW_SHOWNOACTIVATE`,
//!   and uncloaked only once its first frame has been presented, so nobody sees an unpainted
//!   window ([`Phase`]);
//! - it is a layered window for good, given its layer alpha (opaque; the per-pixel alpha is
//!   DWM's), without which Windows draws nothing of it. A window that can't be given it fails:
//!   never uncloaked, never counted as painted;
//! - winit never hides it nor takes its layer away: the subclass keeps its visibility, layered
//!   bit and tool-window bits through every flag re-apply of winit's ([`restyle`],
//!   [`keep_shown`]), and a pass that finds it hidden or undrawn shows it again (no activation)
//!   or gives it up;
//! - it NEVER takes focus by itself. The only calls here that show or place a window are the
//!   no-activate ones, and `scripts/check_popup_focus.py` (in the gate) fails when any popup
//!   code shows a window with an activating call. A surface that must take focus (the tray
//!   panel, the editor) does it through `foxglove::focus::bring_to_front`, from the user's own
//!   click, and not here;
//! - it is content-sized and placed from the display's work area, in physical pixels
//!   ([`physical_size`], [`physical_rect`]).
//!
//! The first-paint time (create to uncloak) is counted in [`first_paint_stats`] and logged as
//! `Foxglove: popup first paint ...` so the lab can read D3's 80 ms ([`FIRST_PAINT_BUDGET_MS`]).
//!
//! The geometry, style bits, gate and state machine are plain functions, tested without a
//! window. Only the `imp` module touches Win32.
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::monitors::Monitor;

/// Which popup. The kit knows only what the surfaces need to differ in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The layer HUD: click-through except while Settings has focus.
    LayerHud,
    /// The knob card: always click-through.
    KnobCard,
    /// The tray panel: clickable; its caller takes the focus on the user's click.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "used by the layer HUD, tray panel and fade PRs (3-5); the tests use it"
        )
    )]
    TrayPanel,
}

impl Kind {
    pub fn slug(self) -> &'static str {
        match self {
            Kind::LayerHud => "layer_hud",
            Kind::KnobCard => "knob_card",
            Kind::TrayPanel => "tray_panel",
        }
    }

    /// The window title it is made with and found by (unique per kind, unlike every other
    /// window's title), renamed to [`Kind::name`] once found.
    pub fn lookup_title(self) -> &'static str {
        match self {
            Kind::LayerHud => "Foxglove layer overlay popup",
            Kind::KnobCard => "Foxglove knob card popup",
            Kind::TrayPanel => "Foxglove tray panel popup",
        }
    }

    /// The accessible name: the setting's own label for the HUD (it has no visible title), the
    /// panel's name; the knob card's is its words, set per card by [`rename`].
    pub fn name(self) -> &'static str {
        match self {
            Kind::LayerHud => "Layer overlay",
            Kind::KnobCard => "Knob",
            Kind::TrayPanel => "Foxglove",
        }
    }

    /// Never takes mouse input (a card, nothing to click).
    pub fn always_click_through(self) -> bool {
        matches!(self, Kind::KnobCard)
    }

    /// Starts click-through (the HUD turns clickable while Settings has focus).
    pub fn starts_click_through(self) -> bool {
        matches!(self, Kind::LayerHud | Kind::KnobCard)
    }

    /// A click on it never activates it. Every kind but the tray panel, which takes the keyboard
    /// focus on the user's own click on the tray icon (`focus::bring_to_front`, in its own file,
    /// and that PR turns this off for it).
    pub fn never_activates(self) -> bool {
        !matches!(self, Kind::TrayPanel)
    }

    /// Held back while an exclusive full-screen game runs (D4a): a topmost window over it can
    /// knock it out of exclusive mode. The panel opens from the user's own click.
    pub fn yields_to_exclusive_fullscreen(self) -> bool {
        !matches!(self, Kind::TrayPanel)
    }

    pub fn viewport_id(self) -> egui::ViewportId {
        egui::ViewportId::from_hash_of(("foxglove-popup", self.slug()))
    }
}

// ---- style bits -------------------------------------------------------------------------

const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
const WS_EX_LAYERED: u32 = 0x0008_0000;
const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "used by the layer HUD, tray panel and fade PRs (3-5); the tests use it"
    )
)]
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "used by the layer HUD, tray panel and fade PRs (3-5); the tests use it"
    )
)]
const WS_EX_APPWINDOW: u32 = 0x0004_0000;

/// A popup's extended style, as the subclass hook keeps it through every style rewrite by winit:
/// a tool window that never activates (no taskbar button, no Alt+Tab entry), layered for good,
/// and click-through for good when `always_click_through` (the HUD's passthrough changes at run
/// time, winit's `set_cursor_hittest`, so the hook leaves that bit alone).
///
/// Always layered: winit ties `WS_EX_LAYERED` to its click-through flag, so turning the HUD's
/// passthrough off and on again would drop the layer and make it anew, and a window newly made
/// layered has no layer alpha (Windows draws nothing of it). Kept layered, the alpha set once at
/// [`Popup::on_frame_with`]'s prepare stays. A layer with only an alpha (no colour key) is
/// hit-tested like any window, so a clickable popup still takes the mouse everywhere.
pub fn popup_ex_style(ex: u32, always_click_through: bool, never_activates: bool) -> u32 {
    let ex = super::overlay_restore::tool_window_ex_style(ex) | WS_EX_LAYERED;
    // A kind that may take focus (the tray panel, later) loses the no-activate bit; the others
    // keep it whatever winit writes.
    let ex = if never_activates {
        ex
    } else {
        ex & !WS_EX_NOACTIVATE
    };
    if always_click_through {
        ex | WS_EX_TRANSPARENT
    } else {
        ex
    }
}

/// A popup's window style: no caption, border, system menu or sizing frame.
pub fn popup_style(style: u32) -> u32 {
    super::overlay_restore::borderless_style(style)
}

const GWL_EXSTYLE: i32 = -20;
const GWL_STYLE: i32 = -16;
const WS_VISIBLE: u32 = 0x1000_0000;
const SWP_HIDEWINDOW: u32 = 0x0080;

/// What a popup's subclass writes into a style change winit asked for (`WM_STYLECHANGING`):
/// `which` is the message's `wparam` (`GWL_EXSTYLE` or `GWL_STYLE`), `old` and `new` the
/// message's styles; any other `which` is left as it is.
///
/// The window style keeps the visibility it had: winit rewrites the whole style from its own
/// flags whenever any flag changes, and it never learns that the kit showed the window (made
/// with `with_visible(false)`, shown here with `SW_SHOWNOACTIVATE`), so its style says hidden.
pub fn restyle(
    which: i32,
    old: u32,
    new: u32,
    always_click_through: bool,
    never_activates: bool,
) -> u32 {
    match which {
        GWL_EXSTYLE => popup_ex_style(new, always_click_through, never_activates),
        GWL_STYLE => (popup_style(new) & !WS_VISIBLE) | (old & WS_VISIBLE),
        _ => new,
    }
}

/// What a popup's subclass leaves of a placement's flags (`WM_WINDOWPOSCHANGING`): never a hide.
///
/// winit 0.30 (`WindowFlags::apply_diff`) calls `ShowWindow(SW_HIDE)` on every change of any of
/// its window flags (click-through, level, resizable, decorations, ...) while its flags say the
/// window is hidden, and they always do for a popup (see [`restyle`]). The kit never hides a
/// popup: it goes only when egui drops its viewport, which destroys the window.
pub fn keep_shown(flags: u32) -> u32 {
    flags & !SWP_HIDEWINDOW
}

/// The facts the lab and tests check about a popup's extended style.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "used by the layer HUD, tray panel and fade PRs (3-5); the tests use it"
    )
)]
pub fn is_non_activating_tool_window(ex: u32) -> bool {
    ex & WS_EX_NOACTIVATE != 0 && ex & WS_EX_TOOLWINDOW != 0 && ex & WS_EX_APPWINDOW == 0
}

// ---- geometry ---------------------------------------------------------------------------

/// What a popup is: its content in points, the transparent margin around it, and where it goes.
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub kind: Kind,
    /// The content's size in points.
    pub content: [f32; 2],
    /// A transparent margin on every side, in points (a tooltip band, a shadow); 0 for none.
    pub margin: f32,
    /// The display it opens on.
    pub monitor: Monitor,
    /// The window's left-top corner, in points from the display's work-area corner.
    pub corner: [f32; 2],
}

/// Physical pixels for `points` at `scale`, rounded up (a tiny float error never costs a pixel
/// row: 100.0000001 x 1.5 stays 150).
pub fn physical_len(points: f32, scale: f32) -> i32 {
    ((points * scale) - 0.001).ceil().max(1.0) as i32
}

/// The window's size in physical pixels: content plus its margins, times the display's scale.
pub fn physical_size(content: [f32; 2], margin: f32, scale: f32) -> [i32; 2] {
    [
        physical_len(content[0] + 2.0 * margin, scale),
        physical_len(content[1] + 2.0 * margin, scale),
    ]
}

/// `rect` moved (never resized) to lie inside `area` when it fits; when it is larger, its
/// left-top corner is the area's.
pub fn fit_inside(rect: [i32; 4], area: [i32; 4]) -> [i32; 4] {
    let (w, h) = (
        rect[2].saturating_sub(rect[0]),
        rect[3].saturating_sub(rect[1]),
    );
    let left = rect[0].min(area[2].saturating_sub(w)).max(area[0]);
    let top = rect[1].min(area[3].saturating_sub(h)).max(area[1]);
    [left, top, left.saturating_add(w), top.saturating_add(h)]
}

/// Physical pixels per point a popup on `monitor` is placed, sized and drawn at: the display's
/// own scaling (times a lab build's forced scale, `foxglove::lab_scale`; 1 in a release).
pub fn scale(monitor: &Monitor) -> f32 {
    monitor.scale() * super::lab_scale::zoom()
}

/// The window's rectangle in physical desktop pixels: left, top, right, bottom.
pub fn physical_rect(spec: &Spec) -> [i32; 4] {
    let s = scale(&spec.monitor);
    let [w, h] = physical_size(spec.content, spec.margin, s);
    let left = spec.monitor.work_area[0].saturating_add((spec.corner[0] * s).round() as i32);
    let top = spec.monitor.work_area[1].saturating_add((spec.corner[1] * s).round() as i32);
    fit_inside(
        [left, top, left.saturating_add(w), top.saturating_add(h)],
        spec.monitor.work_area,
    )
}

/// The window's description: hidden (Windows), transparent, undecorated, topmost, never active,
/// no taskbar button, no shadow, not resizable, sized by its content (never winit's 800 px
/// default) and placed at its final spot. The Win32 side ([`Popup::on_frame`]) then places it
/// exactly, in physical pixels. On Windows `with_has_shadow(false)` does nothing (egui-winit
/// asks winit for its undecorated shadow anyway); the subclass undoes that shadow's 1 px frame
/// (`imp_win::answer_before_winit`).
pub fn builder(spec: &Spec) -> egui::ViewportBuilder {
    let s = scale(&spec.monitor);
    let rect = physical_rect(spec);
    egui::ViewportBuilder::default()
        .with_title(spec.kind.lookup_title())
        .with_inner_size(egui::vec2(
            spec.content[0] + 2.0 * spec.margin,
            spec.content[1] + 2.0 * spec.margin,
        ))
        .with_position(egui::pos2(rect[0] as f32 / s, rect[1] as f32 / s))
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_has_shadow(false)
        .with_taskbar(false)
        .with_always_on_top()
        .with_active(false)
        .with_close_button(false)
        .with_minimize_button(false)
        .with_maximize_button(false)
        .with_mouse_passthrough(spec.kind.starts_click_through())
        // Shown by `Popup::on_frame`, cloaked, with the no-activate call; never by winit.
        .with_visible(!cfg!(target_os = "windows"))
}

// ---- the gate ---------------------------------------------------------------------------

/// What the caller reads once per show event (no polling): the PC being away or the surface
/// paused, and `SHQueryUserNotificationState` saying an exclusive D3D full-screen app runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gate {
    pub away: bool,
    pub paused: bool,
    pub exclusive_fullscreen: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Away,
    Paused,
    ExclusiveFullscreen,
}

/// Why a popup does not show now. The event is dropped, not queued: a layer HUD from two
/// minutes ago is noise.
pub fn refusal(kind: Kind, gate: Gate) -> Option<Refusal> {
    if gate.away {
        Some(Refusal::Away)
    } else if gate.paused {
        Some(Refusal::Paused)
    } else if gate.exclusive_fullscreen && kind.yields_to_exclusive_fullscreen() {
        Some(Refusal::ExclusiveFullscreen)
    } else {
        None
    }
}

// ---- the state machine -------------------------------------------------------------------

/// Frames after the show that must pass before the window is uncloaked: the first pass after
/// the show paints (the window counted as hidden when that pass began), and the next pass
/// begins after that frame was presented. Counted by the lab's first-paint measurement.
pub const FRAMES_BEFORE_UNCLOAK: u8 = 2;
/// How many frames a window may take to be found by its lookup title before the popup gives up
/// (counted, one log line; the next event tries again).
pub const FIND_ATTEMPTS: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Asked for; the egui window may not exist yet.
    Requested { tries: u8 },
    /// Found, styled, alpha on, placed, cloaked. Still hidden.
    Prepared,
    /// Shown without activation but cloaked: painting, nothing on screen.
    ShownCloaked { frames: u8 },
    /// Uncloaked: on screen.
    Visible,
    /// Fading inside the window (egui opacity); the window goes when it is done.
    Fading,
    /// Dropped by the caller; the window goes with the viewport.
    Gone,
    /// Never got a window, or has one Windows no longer draws. The caller stops showing its
    /// viewport (which closes it) and makes a new popup at its next event.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The window was found by its lookup title and styled, placed and cloaked.
    Prepared,
    /// The lookup found no window yet.
    NotFound,
    /// Windows would draw nothing of the window (a layered window without its alpha).
    NotDrawable,
    /// Shown without activating it.
    Shown,
    /// One frame of the viewport's pass began.
    Frame,
    /// The fade started.
    FadeStarted,
    /// The caller is done with it.
    Closed,
}

impl Phase {
    pub fn start() -> Phase {
        Phase::Requested { tries: 0 }
    }

    /// The next phase, or `None` when the event makes no sense here (it never shows an
    /// unstyled window, never uncloaks before frames were presented, never comes back).
    pub fn next(self, event: Event) -> Option<Phase> {
        use Phase::*;
        match (self, event) {
            (Gone | Failed, _) => None,
            (_, Event::Closed) => Some(Gone),
            (Requested { .. }, Event::Prepared) => Some(Prepared),
            (Requested { .. } | ShownCloaked { .. } | Visible | Fading, Event::NotDrawable) => {
                Some(Failed)
            }
            (Requested { tries }, Event::NotFound) => Some(if tries + 1 >= FIND_ATTEMPTS {
                Failed
            } else {
                Requested { tries: tries + 1 }
            }),
            (Prepared, Event::Shown) => Some(ShownCloaked { frames: 0 }),
            (ShownCloaked { frames }, Event::Frame) => {
                Some(if frames + 1 >= FRAMES_BEFORE_UNCLOAK {
                    Visible
                } else {
                    ShownCloaked { frames: frames + 1 }
                })
            }
            (Visible, Event::FadeStarted) => Some(Fading),
            (Visible | Fading, Event::Frame) => Some(self),
            _ => None,
        }
    }

    /// The step that takes the window off its cloak.
    pub fn uncloaks(self, event: Event) -> bool {
        matches!(self, Phase::ShownCloaked { .. }) && self.next(event) == Some(Phase::Visible)
    }

    /// Something is on screen.
    pub fn on_screen(self) -> bool {
        matches!(self, Phase::Visible | Phase::Fading)
    }
}

// ---- first-paint timing (the lab's hook, D3) -----------------------------------------------

/// D3b's line: a popup slower than this to its first paint keeps the HUD window hidden for a
/// while after a fade instead of destroying it.
pub const FIRST_PAINT_BUDGET_MS: u64 = 80;

/// Create-to-first-paint times of every popup so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PaintStats {
    pub count: u32,
    pub last_ms: u64,
    pub max_ms: u64,
    pub over_budget: u32,
}

impl PaintStats {
    pub fn record(&mut self, took: Duration) {
        let ms = took.as_millis() as u64;
        self.count += 1;
        self.last_ms = ms;
        self.max_ms = self.max_ms.max(ms);
        if ms > FIRST_PAINT_BUDGET_MS {
            self.over_budget += 1;
        }
    }
}

static PAINTS: Mutex<PaintStats> = Mutex::new(PaintStats {
    count: 0,
    last_ms: 0,
    max_ms: 0,
    over_budget: 0,
});

/// The first-paint counter (the lab reads the log line; a future Health row can read this).
pub fn first_paint_stats() -> PaintStats {
    *PAINTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The log line for one popup's first paint, the lab's measurement hook.
pub fn first_paint_line(kind: Kind, took: Duration) -> String {
    let ms = took.as_millis() as u64;
    format!(
        "Foxglove: popup first paint kind={} ms={ms} over_budget={}",
        kind.slug(),
        ms > FIRST_PAINT_BUDGET_MS
    )
}

/// A card was held back on purpose: the note's code, for the next report.
pub fn note_skipped(kind: Kind, why: Refusal) {
    let input = match why {
        Refusal::Away => "pc_away",
        Refusal::Paused => "paused",
        Refusal::ExclusiveFullscreen => "full_screen_game",
    };
    super::health::code_raise(
        super::health::Code::PopSkip001,
        super::health::Because::Input(input),
        &format!("popup {}", kind.slug()),
    );
}

/// A card was due and Windows isn't drawing it.
fn note_undrawn(kind: Kind, input: &'static str) {
    super::health::code_raise(
        super::health::Code::PopDraw001,
        super::health::Because::Input(input),
        &format!("popup {}", kind.slug()),
    );
}

fn record_first_paint(kind: Kind, took: Duration) {
    // A card on screen is the recovery of both popup codes.
    super::health::code_clear(super::health::Code::PopDraw001);
    super::health::code_clear(super::health::Code::PopSkip001);
    PAINTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .record(took);
    // Not eprintln: a closed stderr must not panic the UI thread.
    let _ = std::io::Write::write_fmt(
        &mut std::io::stderr(),
        format_args!("{}\n", first_paint_line(kind, took)),
    );
}

/// Opts the root window into running its UI pass while hidden (the vendored eframe patch,
/// #1655), for the PR that hides the overlay. Off by default: upstream behaviour.
#[expect(
    dead_code,
    reason = "used by the layer HUD, tray panel and fade PRs (3-5)"
)]
pub fn run_root_ui_while_hidden(on: bool) {
    eframe::RUN_ROOT_UI_WHILE_HIDDEN.store(on, std::sync::atomic::Ordering::Relaxed);
}

// ---- the popup --------------------------------------------------------------------------

/// What a popup asks of the window system. [`Native`] is the real one; the tests pass a fake that
/// only records, so the sequence (find, style, show without activation, uncloak after the first
/// frames) is tested without a window. There is deliberately no "activate" or "focus" here.
pub trait Backend {
    /// The window made from [`builder`], found by its lookup title.
    fn find(&self, title: &str) -> Option<isize>;
    /// Styles, hooks, renames, cloaks and places it (still hidden). `false`: Windows would draw
    /// nothing of it (said in the log), so it is not shown.
    fn prepare(&self, h: isize, spec: &Spec) -> bool;
    /// Read before the uncloak and on each pass after it: the window exists and Windows would
    /// draw it.
    fn drawable(&self, h: isize) -> bool;
    /// One try at making an on-screen window drawable again. `false`: it stays undrawn.
    fn recover(&self, _h: isize) -> bool {
        false
    }
    /// Shows it without activating it (and cloaked).
    fn show_no_activate(&self, h: isize);
    fn uncloak(&self, h: isize);
    /// Places it, in physical pixels (left, top, right, bottom), never activating it.
    fn place(&self, h: isize, rect: [i32; 4]);
    fn rename(&self, h: isize, name: &str);
}

/// The window system of this platform.
pub struct Native;

impl Backend for Native {
    fn find(&self, title: &str) -> Option<isize> {
        imp::find(title)
    }
    fn prepare(&self, h: isize, spec: &Spec) -> bool {
        imp::prepare(h, spec)
    }
    fn drawable(&self, h: isize) -> bool {
        imp::drawable(h)
    }
    fn recover(&self, h: isize) -> bool {
        imp::recover(h)
    }
    fn show_no_activate(&self, h: isize) {
        imp::show_no_activate(h)
    }
    fn uncloak(&self, h: isize) {
        imp::uncloak(h)
    }
    fn place(&self, h: isize, rect: [i32; 4]) {
        imp::place(h, rect)
    }
    fn rename(&self, h: isize, name: &str) {
        imp::rename(h, name)
    }
}

/// One popup's life, driven by its viewport's callback: [`Popup::on_frame`] once per pass.
#[derive(Debug)]
pub struct Popup {
    pub spec: Spec,
    phase: Phase,
    born: Instant,
    hwnd: isize,
}

impl Popup {
    pub fn new(spec: Spec) -> Popup {
        Popup {
            spec,
            phase: Phase::start(),
            born: Instant::now(),
            hwnd: 0,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Its window exists and was found (it can be renamed and placed).
    pub fn has_window(&self) -> bool {
        self.hwnd != 0
    }

    /// Still on its way to the screen: the caller asks for another frame.
    pub fn is_starting(&self) -> bool {
        matches!(
            self.phase,
            Phase::Requested { .. } | Phase::Prepared | Phase::ShownCloaked { .. }
        )
    }

    #[expect(dead_code, reason = "used by the layer HUD and tray panel (PR 3, 5)")]
    pub fn builder(&self) -> egui::ViewportBuilder {
        builder(&self.spec)
    }

    fn step(&mut self, event: Event) -> Option<Phase> {
        let next = self.phase.next(event)?;
        self.phase = next;
        Some(next)
    }

    /// [`Popup::on_frame_with`] on this platform's windows.
    #[expect(dead_code, reason = "used by the layer HUD and tray panel (PR 3, 5)")]
    pub fn on_frame(&mut self) -> Option<Duration> {
        self.on_frame_with(&Native)
    }

    /// Called at the start of each pass of the popup's viewport. Steps the window through
    /// prepare, show (no activation) and uncloak; does nothing once it is on screen. Never
    /// shows with an activating call and never focuses (the lint checks this file). Returns the
    /// create-to-first-paint time on the frame that uncloaks it (also counted and logged).
    pub fn on_frame_with(&mut self, b: &dyn Backend) -> Option<Duration> {
        match self.phase {
            Phase::Requested { .. } => match b.find(self.spec.kind.lookup_title()) {
                Some(h) => {
                    self.hwnd = h;
                    if b.prepare(h, &self.spec) {
                        self.step(Event::Prepared);
                    } else {
                        self.not_drawable();
                    }
                }
                None => {
                    if self.step(Event::NotFound) == Some(Phase::Failed) {
                        note_undrawn(self.spec.kind, "window_not_found");
                        let _ = std::io::Write::write_fmt(
                            &mut std::io::stderr(),
                            format_args!(
                                "Foxglove: popup {} found no window; dropped until the next event\n",
                                self.spec.kind.slug()
                            ),
                        );
                    }
                }
            },
            Phase::Prepared => {
                b.show_no_activate(self.hwnd);
                self.step(Event::Shown);
            }
            Phase::ShownCloaked { .. } => {
                let uncloak = self.phase.uncloaks(Event::Frame);
                if uncloak && !b.drawable(self.hwnd) {
                    self.not_drawable();
                    return None;
                }
                self.step(Event::Frame);
                if uncloak {
                    b.uncloak(self.hwnd);
                    let took = self.born.elapsed();
                    record_first_paint(self.spec.kind, took);
                    return Some(took);
                }
            }
            // On screen: a window that lost its alpha since (a later style change) must not
            // go on counting as visible.
            Phase::Visible | Phase::Fading if !b.drawable(self.hwnd) && !b.recover(self.hwnd) => {
                self.not_drawable();
            }
            _ => {}
        }
        None
    }

    /// Gives the window up: it stays hidden or cloaked until the caller drops it.
    fn not_drawable(&mut self) {
        self.step(Event::NotDrawable);
        note_undrawn(self.spec.kind, "window_state");
        let _ = std::io::Write::write_fmt(
            &mut std::io::stderr(),
            format_args!(
                "Foxglove: popup {} can't be drawn; dropped until the next event\n",
                self.spec.kind.slug()
            ),
        );
    }

    /// Starts the fade (the caller draws it with egui opacity).
    pub fn start_fade(&mut self) {
        self.step(Event::FadeStarted);
    }

    /// The caller is done: stops showing it (the viewport is no longer passed to egui).
    pub fn close(&mut self) {
        self.step(Event::Closed);
    }

    /// Moves a popup onto a new place (another card, a display change), in two steps, never
    /// activating it. Before its window is found it just takes the new spec.
    #[expect(dead_code, reason = "used by the layer HUD and tray panel (PR 3, 5)")]
    pub fn re_place(&mut self, spec: Spec) {
        self.re_place_with(spec, &Native);
    }

    pub fn re_place_with(&mut self, spec: Spec, b: &dyn Backend) {
        self.spec = spec;
        if self.hwnd != 0 && !matches!(self.phase, Phase::Gone | Phase::Failed) {
            b.place(self.hwnd, physical_rect(&self.spec));
        }
    }

    /// The window's accessible name, updated (the knob card's words).
    pub fn rename_with(&self, name: &str, b: &dyn Backend) {
        if self.hwnd != 0 {
            b.rename(self.hwnd, name);
        }
    }
}

#[cfg(not(target_os = "windows"))]
use imp_other as imp;
#[cfg(target_os = "windows")]
use imp_win as imp;

#[cfg(not(target_os = "windows"))]
mod imp_other {
    //! Without Win32 the window is made visible by its builder and nothing else is done here.
    use super::Spec;
    pub fn find(_title: &str) -> Option<isize> {
        Some(0)
    }
    pub fn prepare(_h: isize, _spec: &Spec) -> bool {
        true
    }
    pub fn drawable(_h: isize) -> bool {
        true
    }
    pub fn recover(_h: isize) -> bool {
        true
    }
    pub fn show_no_activate(_h: isize) {}
    pub fn uncloak(_h: isize) {}
    pub fn place(_h: isize, _rect: [i32; 4]) {}
    pub fn rename(_h: isize, _name: &str) {}
}

#[cfg(target_os = "windows")]
mod imp_win {
    use windows::core::{BOOL, HSTRING};
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Dwm::{
        DwmEnableBlurBehindWindow, DwmSetWindowAttribute, DWMWA_CLOAK,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND,
    };
    use windows::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject, InvalidateRect, HGDIOBJ};
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetLayeredWindowAttributes, GetWindowLongPtrW, IsWindow, IsWindowVisible,
        SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
        GWL_EXSTYLE, GWL_STYLE, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, SET_WINDOW_POS_FLAGS,
        STYLESTRUCT, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        SW_SHOWNOACTIVATE, WINDOWPOS, WM_MOUSEACTIVATE, WM_NCCALCSIZE, WM_NCDESTROY,
        WM_STYLECHANGED, WM_STYLECHANGING, WM_WINDOWPOSCHANGING,
    };

    /// Our subclass of a popup window ("FoxP").
    const HOOK: usize = 0x466F_7850;
    /// `WM_MOUSEACTIVATE`'s `MA_NOACTIVATE`: a click on the popup never activates it.
    const MA_NOACTIVATE: isize = 3;

    /// The subclass' data: bit 0 always click-through, bit 1 never activates.
    pub fn flags(always_click_through: bool, never_activates: bool) -> usize {
        always_click_through as usize | (never_activates as usize) << 1
    }

    fn hwnd(h: isize) -> HWND {
        HWND(h as *mut core::ffi::c_void)
    }

    pub fn find(title: &str) -> Option<isize> {
        crate::foxglove::settings_window::find_window(title)
    }

    /// The extended style and layer alpha of a window. [`Win`] is the real one; the test's fake
    /// keeps Windows' rule that a window newly made layered has no alpha and is not drawn.
    pub(super) trait Layer {
        /// The handle still names a window (a stale one reads as style 0, "not layered").
        fn exists(&self, h: isize) -> bool;
        /// The window is shown (`IsWindowVisible`).
        fn visible(&self, h: isize) -> bool;
        /// Shows it again, never activating it.
        fn show(&self, h: isize);
        fn ex_style(&self, h: isize) -> u32;
        fn set_ex_style(&self, h: isize, ex: u32);
        fn set_alpha(&self, h: isize, alpha: u8) -> Result<(), String>;
        /// The window's layer alpha; `None` while none was ever set.
        fn alpha(&self, h: isize) -> Option<u8>;
    }

    struct Win;

    impl Layer for Win {
        fn exists(&self, h: isize) -> bool {
            // SAFETY: a read; any value may be passed.
            unsafe { IsWindow(Some(hwnd(h))).as_bool() }
        }
        fn visible(&self, h: isize) -> bool {
            // SAFETY: a read; any value may be passed.
            unsafe { IsWindowVisible(hwnd(h)).as_bool() }
        }
        fn show(&self, h: isize) {
            show_no_activate(h);
        }
        fn ex_style(&self, h: isize) -> u32 {
            // SAFETY: a read on a window handle; a stale one gives 0.
            unsafe { GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE) as u32 }
        }
        fn set_ex_style(&self, h: isize, ex: u32) {
            // SAFETY: a style change on a window of this thread; a stale handle just fails.
            unsafe {
                let _ = SetWindowLongPtrW(hwnd(h), GWL_EXSTYLE, ex as isize);
            }
        }
        fn set_alpha(&self, h: isize, alpha: u8) -> Result<(), String> {
            // SAFETY: a layer attribute on a window of this process; a stale handle just fails.
            unsafe { SetLayeredWindowAttributes(hwnd(h), COLORREF(0), alpha, LWA_ALPHA) }
                .map_err(|e| e.to_string())
        }
        fn alpha(&self, h: isize) -> Option<u8> {
            let mut alpha = 0u8;
            let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
            // SAFETY: both out values live across the call.
            unsafe {
                GetLayeredWindowAttributes(hwnd(h), None, Some(&mut alpha), Some(&mut flags))
            }
            .ok()?;
            (flags.0 & LWA_ALPHA.0 != 0).then_some(alpha)
        }
    }

    /// The alpha of the whole layer: opaque. What shows through is the per-pixel alpha (DWM).
    const OPAQUE: u8 = 255;

    /// Gives a layered window its alpha and reads it back.
    fn set_opaque(w: &dyn Layer, h: isize) -> Result<(), String> {
        w.set_alpha(h, OPAQUE)?;
        match w.alpha(h) {
            Some(a) if a > 0 => Ok(()),
            other => Err(format!("layer alpha reads back as {other:?}")),
        }
    }

    /// Writes the popup's extended style and, when that makes or keeps it layered, gives it the
    /// alpha without which Windows draws nothing of it.
    pub(super) fn apply_ex_style(
        w: &dyn Layer,
        h: isize,
        always_click_through: bool,
        never_activates: bool,
    ) -> Result<(), String> {
        let ex = super::popup_ex_style(w.ex_style(h), always_click_through, never_activates);
        w.set_ex_style(h, ex);
        if ex & super::WS_EX_LAYERED != 0 {
            set_opaque(w, h)?;
        }
        Ok(())
    }

    /// After a style change: a window that has just been made layered again (winit turning
    /// click-through back on) has lost its alpha and gets it back.
    pub(super) fn after_style_change(
        w: &dyn Layer,
        h: isize,
        which: i32,
        old: u32,
        new: u32,
    ) -> Result<(), String> {
        if which == super::GWL_EXSTYLE && new & !old & super::WS_EX_LAYERED != 0 {
            set_opaque(w, h)?;
        }
        Ok(())
    }

    /// Windows draws the window: it exists, is shown, and is not layered or its layer has an
    /// alpha above zero. Read only once the kit has shown it.
    pub(super) fn can_draw(w: &dyn Layer, h: isize) -> bool {
        w.exists(h)
            && w.visible(h)
            && (w.ex_style(h) & super::WS_EX_LAYERED == 0 || w.alpha(h).is_some_and(|a| a > 0))
    }

    /// Shows an on-screen popup found hidden again (no activation) and gives an undrawn layered
    /// one its alpha again.
    pub(super) fn restore(w: &dyn Layer, h: isize) -> Result<(), String> {
        if w.exists(h) && !w.visible(h) {
            w.show(h);
        }
        if w.exists(h) && w.ex_style(h) & super::WS_EX_LAYERED != 0 {
            set_opaque(w, h)?;
        }
        if can_draw(w, h) {
            Ok(())
        } else {
            Err("the window can't be drawn".into())
        }
    }

    pub fn recover(h: isize) -> bool {
        restore(&Win, h)
            .map_err(|why| log_alpha_failure(&why))
            .is_ok()
    }

    pub fn drawable(h: isize) -> bool {
        can_draw(&Win, h)
    }

    fn log_alpha_failure(why: &str) {
        let _ = std::io::Write::write_fmt(
            &mut std::io::stderr(),
            format_args!("Foxglove: can't set a popup window's layer alpha: {why}\n"),
        );
    }

    /// Styles, hooks, renames, cloaks and places the new (still hidden) window: nothing here
    /// shows, activates or focuses it. `false`: Windows would draw nothing of it.
    pub fn prepare(h: isize, spec: &super::Spec) -> bool {
        let always = spec.kind.always_click_through();
        let never_activates = spec.kind.never_activates();
        // SAFETY: calls on a window of this (the UI) thread; a stale handle just fails. Values
        // outlive the calls.
        unsafe {
            // Per window: its `always click-through` bit rides in the subclass' data.
            if !SetWindowSubclass(hwnd(h), Some(proc), HOOK, flags(always, never_activates))
                .as_bool()
            {
                let _ = std::io::Write::write_fmt(
                    &mut std::io::stderr(),
                    format_args!("Foxglove: can't hook a popup window (no-activate style)\n"),
                );
            }
            if let Err(why) = apply_ex_style(&Win, h, always, never_activates) {
                log_alpha_failure(&why);
                return false;
            }
            let style = GetWindowLongPtrW(hwnd(h), GWL_STYLE) as u32;
            let _ = SetWindowLongPtrW(hwnd(h), GWL_STYLE, super::popup_style(style) as isize);
            let pref: i32 = crate::foxglove::overlay_restore::CORNER_DO_NOT_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd(h),
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &pref as *const i32 as *const core::ffi::c_void,
                core::mem::size_of::<i32>() as u32,
            );
            // A region covering the whole window makes DWM honor its per-pixel alpha.
            let region = CreateRectRgn(0, 0, -1, -1);
            let blur = DWM_BLURBEHIND {
                dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
                fEnable: BOOL(1),
                hRgnBlur: region,
                ..Default::default()
            };
            let _ = DwmEnableBlurBehindWindow(hwnd(h), &blur);
            let _ = DeleteObject(HGDIOBJ(region.0));
            set_cloak(h, true);
            let _ = SetWindowPos(
                hwnd(h),
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
            );
        }
        rename(h, spec.kind.name());
        place(h, super::physical_rect(spec));
        true
    }

    fn set_cloak(h: isize, on: bool) {
        let value = BOOL(on as i32);
        // SAFETY: a DWM attribute on a window of this process; the value outlives the call.
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd(h),
                DWMWA_CLOAK,
                &value as *const BOOL as *const core::ffi::c_void,
                core::mem::size_of::<BOOL>() as u32,
            );
        }
    }

    pub fn uncloak(h: isize) {
        set_cloak(h, false);
    }

    /// The only way a popup is shown: no activation, no focus.
    pub fn show_no_activate(h: isize) {
        // SAFETY: shows a window of this thread without activating it.
        unsafe {
            let _ = ShowWindow(hwnd(h), SW_SHOWNOACTIVATE);
        }
    }

    /// Two steps, as `eframe_host::place_window` does: arriving on a display with other
    /// scaling makes Windows rescale the window (WM_DPICHANGED), so move first, then size.
    pub fn place(h: isize, [left, top, right, bottom]: [i32; 4]) {
        // SAFETY: placement of a window of this thread, never activating it.
        unsafe {
            let _ = SetWindowPos(
                hwnd(h),
                None,
                left,
                top,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let _ = SetWindowPos(
                hwnd(h),
                None,
                left,
                top,
                right - left,
                bottom - top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    pub fn rename(h: isize, name: &str) {
        // SAFETY: a title change on a window of this thread.
        unsafe {
            let _ = SetWindowTextW(hwnd(h), &HSTRING::from(name));
        }
    }

    /// The messages a popup's subclass answers itself, never passing them on to winit:
    /// - a click (`WM_MOUSEACTIVATE`) on a kind that never activates: "do not activate";
    /// - `WM_NCCALCSIZE`, always: 0 with the rectangle untouched, so the client area is the
    ///   whole window. egui-winit 0.36 turns winit's undecorated shadow on for every undecorated
    ///   window on Windows (`with_has_shadow(false)` is ignored there), and winit 0.30.13 then
    ///   answers this message with the client area moved down 1 px (`top += 1; bottom += 1`).
    ///   That left a 1 px non-client row at the window's top, which Windows drew as a white
    ///   line, and pushed the card 1 px down with its last row cut off. A popup is never
    ///   maximized, so winit's other branch (maximized: the work area) never applies.
    pub(super) fn answer_before_winit(message: u32, flags: usize) -> Option<isize> {
        match message {
            WM_MOUSEACTIVATE if flags & 2 != 0 => Some(MA_NOACTIVATE),
            WM_NCCALCSIZE => Some(0),
            _ => None,
        }
    }

    const WM_MOUSEMOVE: u32 = 0x0200;
    const WM_MOUSELEAVE: u32 = 0x02A3;
    /// Bit 2 of the subclass' data: the pointer left and has not moved in the window since.
    const POINTER_LEFT: usize = 4;

    /// The pointer's return to a popup: the subclass' data after `message`, and a position to
    /// hand winit before it. winit 0.30.13 reports a move only when the position differs from
    /// the last one it saw in the window, and keeps that one when the pointer leaves, while
    /// egui forgets the pointer then and drops a click until a move is reported. So a pointer
    /// put back on the very pixel it left from would click into nothing: winit is first told of
    /// the pixel beside it.
    pub(super) fn pointer_back(
        message: u32,
        lparam: isize,
        flags: usize,
    ) -> (usize, Option<isize>) {
        match message {
            WM_MOUSELEAVE => (flags | POINTER_LEFT, None),
            WM_MOUSEMOVE if flags & POINTER_LEFT != 0 => {
                // The client position: x in the low word, y in the next, both signed.
                let x = lparam as u16 as i16;
                let aside = if x > 0 { x - 1 } else { x + 1 };
                let aside = (lparam & !0xFFFF) | aside as u16 as isize;
                (flags & !POINTER_LEFT, Some(aside))
            }
            _ => (flags, None),
        }
    }

    /// `WM_WINDOWPOSCHANGING`: takes the hide out of a placement ([`super::keep_shown`]) before
    /// winit or Windows acts on it. `lparam` is the message's `WINDOWPOS` (null: nothing done).
    ///
    /// # Safety
    /// `lparam` is null or points at a `WINDOWPOS` that may be changed for the call.
    pub(super) unsafe fn keep_shown(lparam: LPARAM) {
        if lparam.0 != 0 {
            // SAFETY: the caller's contract.
            let pos = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
            pos.flags = SET_WINDOW_POS_FLAGS(super::keep_shown(pos.flags.0));
        }
    }

    /// A popup's messages, before winit's: keeps the tool-window, no-activate, layered (and, for
    /// a card, click-through) extended style, the borderless style and the window's visibility
    /// through winit's rewrites (any flag change of winit's would otherwise hide the window:
    /// [`super::keep_shown`]), answers a click with "do not activate" and gives the client area
    /// the whole window ([`answer_before_winit`]). A pointer that comes back is always reported
    /// ([`pointer_back`]).
    pub(super) unsafe extern "system" fn proc(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        flags: usize,
    ) -> LRESULT {
        // SAFETY (whole body): Windows calls this on the window's own thread with valid
        // arguments for `message`; `lparam` of WM_STYLECHANGING points at a STYLESTRUCT that may
        // be changed for the call, and that of WM_WINDOWPOSCHANGING at a WINDOWPOS.
        unsafe {
            if let Some(answer) = answer_before_winit(message, flags) {
                return LRESULT(answer);
            }
            let (data, aside) = pointer_back(message, lparam.0, flags);
            if data != flags {
                // The same hook again only changes its data.
                let _ = SetWindowSubclass(window, Some(proc), HOOK, data);
            }
            if let Some(aside) = aside {
                DefSubclassProc(window, message, wparam, LPARAM(aside));
            }
            if message == WM_STYLECHANGING {
                let result = DefSubclassProc(window, message, wparam, lparam);
                let s = &mut *(lparam.0 as *mut STYLESTRUCT);
                s.styleNew = super::restyle(
                    wparam.0 as i32,
                    s.styleOld,
                    s.styleNew,
                    flags & 1 != 0,
                    flags & 2 != 0,
                );
                return result;
            }
            if message == WM_WINDOWPOSCHANGING {
                keep_shown(lparam);
            }
            if message == WM_STYLECHANGED {
                let result = DefSubclassProc(window, message, wparam, lparam);
                let s = &*(lparam.0 as *const STYLESTRUCT);
                let h = window.0 as isize;
                if let Err(why) =
                    after_style_change(&Win, h, wparam.0 as i32, s.styleOld, s.styleNew)
                {
                    log_alpha_failure(&why);
                    // Ask for a paint, so a pass runs: [`super::Popup::on_frame_with`] then
                    // retries or gives up.
                    let _ = InvalidateRect(Some(window), None, false);
                }
                return result;
            }
            if message == WM_NCDESTROY {
                let _ = RemoveWindowSubclass(window, Some(proc), HOOK);
            }
            DefSubclassProc(window, message, wparam, lparam)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(dpi: u32, work: [i32; 4]) -> Monitor {
        Monitor {
            id: "m".into(),
            label: "m".into(),
            primary: true,
            work_area: work,
            dpi,
        }
    }

    fn spec(dpi: u32, content: [f32; 2], margin: f32, corner: [f32; 2]) -> Spec {
        Spec {
            kind: Kind::KnobCard,
            content,
            margin,
            monitor: monitor(dpi, [1920, 0, 3840, 1040]),
            corner,
        }
    }

    #[test]
    fn size_rounds_up_and_ignores_float_noise() {
        assert_eq!(physical_len(100.0, 1.5), 150);
        assert_eq!(physical_len(100.000_01, 1.5), 150);
        assert_eq!(physical_len(100.1, 1.5), 151);
        assert_eq!(physical_len(0.0, 1.0), 1, "never an empty window");
        assert_eq!(physical_size([200.0, 80.0], 8.0, 1.5), [324, 144]);
    }

    #[test]
    fn rect_is_in_physical_pixels_from_the_work_area() {
        let r = physical_rect(&spec(144, [200.0, 80.0], 0.0, [10.0, 20.0]));
        assert_eq!(r, [1920 + 15, 30, 1920 + 15 + 300, 30 + 120]);
    }

    #[test]
    fn rect_is_moved_back_inside_the_work_area_but_not_resized() {
        let r = physical_rect(&spec(96, [200.0, 80.0], 0.0, [5000.0, 5000.0]));
        assert_eq!(r, [3840 - 200, 1040 - 80, 3840, 1040]);
        let r = physical_rect(&spec(96, [200.0, 80.0], 0.0, [-50.0, -50.0]));
        assert_eq!(r, [1920, 0, 1920 + 200, 80]);
        // Larger than the area: its corner is the area's.
        assert_eq!(
            fit_inside([-10, -10, 5000, 5000], [0, 0, 100, 100])[..2],
            [0, 0]
        );
    }

    #[test]
    fn odd_input_never_overflows() {
        // Huge or infinite corners and content saturate instead of panicking (debug) or
        // wrapping (release); NaN is a zero.
        for corner in [
            f32::MAX,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NAN,
            -1.0e30,
        ] {
            for content in [
                [f32::MAX, f32::MAX],
                [f32::INFINITY, 1.0],
                [f32::NAN, f32::NAN],
            ] {
                let r = physical_rect(&spec(144, content, 0.0, [corner, corner]));
                assert!(r[0] <= r[2] && r[1] <= r[3], "{r:?}");
            }
        }
        let r = fit_inside(
            [i32::MAX - 5, i32::MAX - 5, i32::MAX, i32::MAX],
            [i32::MIN, i32::MIN, i32::MAX, i32::MAX],
        );
        assert_eq!(r[2] - r[0], 5);
        assert_eq!(
            fit_inside([i32::MIN, i32::MIN, i32::MAX, i32::MAX], [0, 0, 10, 10])[..2],
            [0, 0]
        );
    }

    #[test]
    fn builder_sizes_by_content_and_never_by_the_default() {
        let s = spec(144, [200.0, 80.0], 4.0, [0.0, 0.0]);
        let b = builder(&s);
        assert_eq!(b.inner_size, Some(egui::vec2(208.0, 88.0)));
        assert_eq!(b.title.as_deref(), Some(Kind::KnobCard.lookup_title()));
        assert_eq!(b.decorations, Some(false));
        assert_eq!(b.transparent, Some(true));
        assert_eq!(b.taskbar, Some(false));
        assert_eq!(b.active, Some(false));
        assert_eq!(b.resizable, Some(false));
        assert_eq!(b.mouse_passthrough, Some(true));
        assert_eq!(b.visible, Some(!cfg!(target_os = "windows")));
        assert_eq!(b.window_level, Some(egui::WindowLevel::AlwaysOnTop));
    }

    #[test]
    fn lookup_titles_are_unique_and_differ_from_every_name() {
        let kinds = [Kind::LayerHud, Kind::KnobCard, Kind::TrayPanel];
        for a in kinds {
            for b in kinds {
                assert_eq!(a == b, a.lookup_title() == b.lookup_title());
                assert_eq!(a == b, a.viewport_id() == b.viewport_id());
            }
            assert_ne!(a.lookup_title(), a.name());
            // Not Settings' title, nor the overlay's: the lookup must never hook another window.
            assert_ne!(
                a.lookup_title(),
                super::super::settings_window::LOOKUP_TITLE
            );
            assert_ne!(
                a.lookup_title(),
                super::super::settings_window::OVERLAY_TITLE
            );
        }
    }

    #[test]
    fn ex_style_is_a_non_activating_tool_window_that_is_never_an_app_window() {
        for always in [false, true] {
            for ex in [0, WS_EX_APPWINDOW, u32::MAX, 0x0000_0008] {
                let out = popup_ex_style(ex, always, true);
                assert!(is_non_activating_tool_window(out), "{ex:#x} -> {out:#x}");
                assert_ne!(out & WS_EX_LAYERED, 0, "layered for good: {out:#x}");
                assert_eq!(
                    out & WS_EX_TRANSPARENT != 0,
                    always || ex & WS_EX_TRANSPARENT != 0
                );
            }
        }
        // The HUD's own click-through (set by winit at run time) is left alone.
        assert_eq!(
            popup_ex_style(WS_EX_TRANSPARENT, false, true) & WS_EX_TRANSPARENT,
            WS_EX_TRANSPARENT
        );
        assert_eq!(popup_ex_style(0, false, true) & WS_EX_TRANSPARENT, 0);
        assert!(!is_non_activating_tool_window(0));
        assert!(!is_non_activating_tool_window(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_APPWINDOW
        ));
    }

    #[test]
    fn a_kind_that_may_take_focus_loses_only_the_no_activate_bit() {
        // The tray panel (a later PR): a tool window, never an app window, but may activate.
        let out = popup_ex_style(u32::MAX, false, false);
        assert_eq!(out & WS_EX_NOACTIVATE, 0);
        assert_ne!(out & WS_EX_TOOLWINDOW, 0);
        assert_eq!(out & WS_EX_APPWINDOW, 0);
        for k in [Kind::KnobCard, Kind::LayerHud] {
            assert!(k.never_activates(), "{k:?}");
        }
        assert!(!Kind::TrayPanel.never_activates());
    }

    #[test]
    fn winit_cannot_rewrite_a_popups_style_into_an_activating_one() {
        // What the subclass writes for each style change winit asks for (WM_STYLECHANGING).
        let ex = restyle(GWL_EXSTYLE, 0, 0, true, true);
        assert!(is_non_activating_tool_window(ex));
        assert_ne!(ex & WS_EX_TRANSPARENT, 0, "the card stays click-through");
        let ex = restyle(GWL_EXSTYLE, 0, WS_EX_APPWINDOW, false, true);
        assert!(is_non_activating_tool_window(ex), "{ex:#x}");
        assert_eq!(
            restyle(GWL_STYLE, 0, u32::MAX, false, true) & 0x00C0_0000,
            0
        );
        assert_eq!(
            restyle(0, 0, 0x1234, true, true),
            0x1234,
            "any other change is left"
        );
    }

    #[test]
    fn winit_cannot_hide_a_popup_or_take_its_layer() {
        // winit writes a style without WS_VISIBLE (its flags say hidden): the shown window
        // stays shown, a hidden one stays hidden (the kit shows it, never winit).
        assert_ne!(
            restyle(GWL_STYLE, WS_VISIBLE, 0, false, true) & WS_VISIBLE,
            0
        );
        assert_eq!(
            restyle(GWL_STYLE, 0, WS_VISIBLE, false, true) & WS_VISIBLE,
            0
        );
        // Click-through off in winit's flags: no layered bit in what it writes; kept anyway.
        for kind in [Kind::LayerHud, Kind::KnobCard, Kind::TrayPanel] {
            let ex = restyle(
                GWL_EXSTYLE,
                WS_EX_LAYERED,
                0x0000_0118,
                kind.always_click_through(),
                kind.never_activates(),
            );
            assert_ne!(ex & WS_EX_LAYERED, 0, "{kind:?}: {ex:#x}");
        }
        // A hide never gets through; every other placement flag does.
        assert_eq!(keep_shown(SWP_HIDEWINDOW | 0x0017), 0x0017);
        assert_eq!(keep_shown(0x0040), 0x0040, "a show is left alone");
    }

    /// The real subclass procedure: a click on a popup answers "do not activate" (no window
    /// needed: the message is answered before anything is passed on).
    #[cfg(target_os = "windows")]
    #[test]
    fn a_click_on_a_popup_never_activates_it() {
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::WM_MOUSEACTIVATE;
        let ask = |flags: usize| {
            // SAFETY: WM_MOUSEACTIVATE is answered at once with no pointer read; with the bit
            // clear nothing else is called either here (the test only passes the bit set).
            unsafe {
                imp_win::proc(
                    HWND(std::ptr::null_mut()),
                    WM_MOUSEACTIVATE,
                    WPARAM(0),
                    LPARAM(0),
                    0,
                    flags,
                )
            }
        };
        assert_eq!(ask(imp_win::flags(true, true)).0, 3, "MA_NOACTIVATE");
        assert_eq!(ask(imp_win::flags(false, true)).0, 3);
        assert_eq!(
            imp_win::flags(true, false) & 2,
            0,
            "a focusable kind keeps the default"
        );
    }

    /// The client area is the whole window: the subclass answers `WM_NCCALCSIZE` itself, so
    /// winit's undecorated-shadow answer (client moved 1 px down, a white top row) never runs.
    #[cfg(target_os = "windows")]
    #[test]
    fn a_popups_client_area_is_its_whole_window() {
        use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{NCCALCSIZE_PARAMS, WM_NCCALCSIZE};
        for flags in [0, 1, 2, 3] {
            assert_eq!(
                imp_win::answer_before_winit(WM_NCCALCSIZE, flags),
                Some(0),
                "never passed on to winit ({flags})"
            );
        }
        let window = RECT {
            left: 1160,
            top: 1378,
            right: 1400,
            bottom: 1430,
        };
        let mut params = NCCALCSIZE_PARAMS {
            rgrc: [window; 3],
            ..Default::default()
        };
        // SAFETY: WM_NCCALCSIZE is answered at once (nothing passed on, no window used); the
        // params outlive the call.
        let answer = unsafe {
            imp_win::proc(
                HWND(std::ptr::null_mut()),
                WM_NCCALCSIZE,
                WPARAM(1),
                LPARAM(&mut params as *mut NCCALCSIZE_PARAMS as isize),
                0,
                imp_win::flags(true, true),
            )
        };
        assert_eq!(answer.0, 0);
        let c = params.rgrc[0];
        assert_eq!(
            (c.left, c.top, c.right, c.bottom),
            (1160, 1378, 1400, 1430),
            "no non-client row, nothing moved down"
        );
        // Other messages still go on to winit (the click answer only for a never-activating kind).
        assert_eq!(imp_win::answer_before_winit(WM_NCCALCSIZE + 1, 3), None);
        assert_eq!(
            imp_win::answer_before_winit(
                windows::Win32::UI::WindowsAndMessaging::WM_MOUSEACTIVATE,
                1
            ),
            None
        );
    }

    /// winit's and egui's memory of the pointer over one window: winit reports a move only for a
    /// new position and keeps the last one through a leave; egui forgets the pointer on a leave
    /// and takes a click only while it knows where the pointer is.
    #[cfg(target_os = "windows")]
    #[derive(Default)]
    struct PointerMemory {
        flags: usize,
        winit_last: Option<isize>,
        egui_at: Option<isize>,
    }

    #[cfg(target_os = "windows")]
    impl PointerMemory {
        fn winit(&mut self, message: u32, lparam: isize) {
            match message {
                0x02A3 => self.egui_at = None,
                0x0200 if self.winit_last != Some(lparam) => {
                    self.winit_last = Some(lparam);
                    self.egui_at = Some(lparam);
                }
                _ => {}
            }
        }

        /// A message through the subclass' rule, then to winit, in the subclass' order.
        fn message(&mut self, message: u32, lparam: isize) {
            let (flags, aside) = imp_win::pointer_back(message, lparam, self.flags);
            self.flags = flags;
            if let Some(aside) = aside {
                self.winit(message, aside);
            }
            self.winit(message, lparam);
        }
    }

    /// The pointer leaves a HUD key (for the editor's close button, say) and is put back on the
    /// same pixel: the next click there still counts.
    #[cfg(target_os = "windows")]
    #[test]
    fn a_pointer_back_on_the_pixel_it_left_from_can_click_again() {
        let (moved, left) = (0x0200, 0x02A3);
        // y 40 and x 120; x 0, the window's first column.
        for at in [(40_isize << 16) | 120, 40_isize << 16] {
            let mut without = PointerMemory::default();
            without.winit(moved, at);
            without.winit(left, 0);
            without.winit(moved, at);
            assert_eq!(without.egui_at, None, "what goes wrong without the rule");

            let mut popup = PointerMemory {
                flags: imp_win::flags(false, true),
                ..Default::default()
            };
            for _ in 0..3 {
                popup.message(moved, at);
                assert_eq!(popup.egui_at, Some(at));
                popup.message(left, 0);
                assert_eq!(popup.egui_at, None);
            }
            popup.message(moved, at);
            assert_eq!(popup.egui_at, Some(at));
            assert_eq!(
                popup.flags,
                imp_win::flags(false, true),
                "its kind's bits stay"
            );
        }
        // A move with no leave before it is passed on alone.
        assert_eq!(imp_win::pointer_back(moved, 5, 2), (2, None));
    }

    /// One window's layer state, with Windows' rule: newly layered means no alpha yet.
    #[cfg(target_os = "windows")]
    #[derive(Default)]
    struct FakeLayer {
        ex: std::cell::Cell<u32>,
        alpha: std::cell::Cell<Option<u8>>,
        refuses: bool,
        gone: bool,
        hidden: std::cell::Cell<bool>,
        shows: std::cell::Cell<u32>,
    }

    #[cfg(target_os = "windows")]
    impl imp_win::Layer for FakeLayer {
        fn exists(&self, _h: isize) -> bool {
            !self.gone
        }
        fn visible(&self, _h: isize) -> bool {
            !self.hidden.get()
        }
        fn show(&self, _h: isize) {
            self.shows.set(self.shows.get() + 1);
            self.hidden.set(false);
        }
        fn ex_style(&self, _h: isize) -> u32 {
            self.ex.get()
        }
        fn set_ex_style(&self, _h: isize, ex: u32) {
            if ex & !self.ex.get() & WS_EX_LAYERED != 0 {
                self.alpha.set(None);
            }
            self.ex.set(ex);
        }
        fn set_alpha(&self, _h: isize, alpha: u8) -> Result<(), String> {
            if self.refuses || self.ex.get() & WS_EX_LAYERED == 0 {
                return Err("refused".into());
            }
            self.alpha.set(Some(alpha));
            Ok(())
        }
        fn alpha(&self, _h: isize) -> Option<u8> {
            self.alpha.get()
        }
    }

    /// A layered window with no attributes is not drawn at all (the card was invisible).
    #[cfg(target_os = "windows")]
    #[test]
    fn a_layered_popup_is_given_its_alpha_so_windows_draws_it() {
        // Fresh, and as winit made it (click-through, so layered already, without alpha).
        for ex in [0, WS_EX_LAYERED | WS_EX_TRANSPARENT] {
            let w = FakeLayer::default();
            w.ex.set(ex);
            assert_eq!(imp_win::apply_ex_style(&w, 1, true, true), Ok(()));
            assert!(imp_win::can_draw(&w, 1), "{ex:#x}");
            assert_eq!(w.alpha.get(), Some(255), "opaque: DWM's per-pixel alpha");
        }
        // A kind that takes the mouse (the HUD while Settings has it, the panel) is layered too.
        let w = FakeLayer::default();
        assert_eq!(imp_win::apply_ex_style(&w, 1, false, false), Ok(()));
        assert!(imp_win::can_draw(&w, 1));
        assert_eq!(w.alpha.get(), Some(255));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_popup_found_hidden_is_shown_again_without_activation() {
        let w = FakeLayer::default();
        assert_eq!(imp_win::apply_ex_style(&w, 1, false, true), Ok(()));
        w.hidden.set(true);
        assert!(!imp_win::can_draw(&w, 1), "hidden is not drawn");
        assert_eq!(imp_win::restore(&w, 1), Ok(()));
        assert_eq!(w.shows.get(), 1);
        assert!(imp_win::can_draw(&w, 1));
        // Shown already: not shown again.
        assert_eq!(imp_win::restore(&w, 1), Ok(()));
        assert_eq!(w.shows.get(), 1);
    }

    /// winit 0.30's `WindowFlags::apply_diff`, as it runs for any one flag change of a popup
    /// (the HUD's `MousePassthrough`, a level, title-bar buttons, resizable): its flags never
    /// say VISIBLE (the window was made with `with_visible(false)`, the kit showed it), so it
    /// hides the window, then writes both styles from its flags, layered only while it ignores
    /// the mouse. Each Windows call goes through the popup's subclass as Windows sends it.
    #[cfg(target_os = "windows")]
    fn winit_reapplies_its_flags(w: &FakeLayer, style: &std::cell::Cell<u32>, ignore_mouse: bool) {
        use imp_win::Layer;
        const SWP_NOSIZE: u32 = 0x1;
        const SWP_NOMOVE: u32 = 0x2;
        const SWP_NOZORDER: u32 = 0x4;
        // ShowWindow(SW_HIDE): Windows places it with SWP_HIDEWINDOW (WM_WINDOWPOSCHANGING).
        let pos = keep_shown(SWP_HIDEWINDOW | SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER);
        if pos & SWP_HIDEWINDOW != 0 {
            w.hidden.set(true);
        }
        // `to_window_styles` without VISIBLE: caption, border, clip siblings, system menu.
        let winit_style = 0x00C0_0000 | 0x0080_0000 | 0x0400_0000 | 0x0008_0000;
        let mut winit_ex = 0x0000_0100 | 0x0000_0010 | 0x0000_0008; // edge, accept files, topmost
        if ignore_mouse {
            winit_ex |= WS_EX_TRANSPARENT | WS_EX_LAYERED;
        }
        // SetWindowLongW(GWL_STYLE) and (GWL_EXSTYLE): WM_STYLECHANGING, then WM_STYLECHANGED.
        let new = restyle(GWL_STYLE, style.get(), winit_style, false, true);
        style.set(new);
        if new & WS_VISIBLE == 0 {
            w.hidden.set(true);
        }
        let old_ex = w.ex_style(1);
        let new_ex = restyle(GWL_EXSTYLE, old_ex, winit_ex, false, true);
        w.set_ex_style(1, new_ex);
        assert_eq!(
            imp_win::after_style_change(w, 1, GWL_EXSTYLE, old_ex, new_ex),
            Ok(())
        );
    }

    /// The lab's failure (PR 1682 at 5529487d): the HUD shown with Settings open, then its
    /// passthrough turned off as Settings takes the focus: hidden 60 ms later, ex style
    /// 0x80800B8 -> 0x8000098. Now no re-apply of winit's flags hides it or takes its layer.
    #[cfg(target_os = "windows")]
    #[test]
    fn winits_flag_re_apply_never_hides_or_unlayers_a_popup() {
        let w = FakeLayer::default();
        // Made by winit click-through, hidden; prepared and shown by the kit.
        w.ex.set(WS_EX_TRANSPARENT | WS_EX_LAYERED | 0x0000_0100 | 0x0000_0010 | 0x0000_0008);
        w.hidden.set(true);
        assert_eq!(imp_win::apply_ex_style(&w, 1, false, true), Ok(()));
        w.hidden.set(false);
        let style = std::cell::Cell::new(WS_VISIBLE | 0x0400_0000);
        assert!(imp_win::can_draw(&w, 1));
        // Settings takes the focus, loses it, takes it: passthrough off, on, off; then any other
        // flag change (a level, a title-bar button) re-applies the same flags.
        for ignore_mouse in [false, true, false, false, true] {
            winit_reapplies_its_flags(&w, &style, ignore_mouse);
            let ex = w.ex.get();
            assert!(!w.hidden.get(), "still shown ({ignore_mouse})");
            assert_ne!(style.get() & WS_VISIBLE, 0, "its style says shown");
            assert_ne!(ex & WS_EX_LAYERED, 0, "still layered: {ex:#x}");
            assert_eq!(w.alpha.get(), Some(255), "its alpha was never lost");
            assert!(is_non_activating_tool_window(ex), "{ex:#x}");
            assert_eq!(
                ex & WS_EX_TRANSPARENT != 0,
                ignore_mouse,
                "winit's click-through still applies"
            );
            assert!(imp_win::can_draw(&w, 1));
        }
        assert_eq!(w.shows.get(), 0, "nothing had to be shown again");
    }

    /// The subclass's own handling of `WM_WINDOWPOSCHANGING` on a real `WINDOWPOS`.
    #[cfg(target_os = "windows")]
    #[test]
    fn the_subclass_takes_the_hide_out_of_a_placement() {
        use windows::Win32::Foundation::LPARAM;
        use windows::Win32::UI::WindowsAndMessaging::{
            SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, WINDOWPOS,
        };
        let mut pos = WINDOWPOS {
            flags: SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOACTIVATE,
            ..Default::default()
        };
        // SAFETY: a WINDOWPOS that outlives the call.
        unsafe { imp_win::keep_shown(LPARAM(&mut pos as *mut WINDOWPOS as isize)) };
        assert_eq!(pos.flags, SWP_NOMOVE | SWP_NOACTIVATE);
        assert_eq!(pos.flags.0 & SWP_HIDEWINDOW.0, 0);
        // SAFETY: null is allowed and does nothing.
        unsafe { imp_win::keep_shown(LPARAM(0)) };
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn the_alpha_comes_back_when_a_popup_is_made_layered_again() {
        use imp_win::Layer;
        let w = FakeLayer::default();
        let (off, on) = (WS_EX_NOACTIVATE, WS_EX_NOACTIVATE | WS_EX_LAYERED);
        w.set_ex_style(1, on);
        assert!(!imp_win::can_draw(&w, 1));
        assert_eq!(
            imp_win::after_style_change(&w, 1, GWL_EXSTYLE, off, on),
            Ok(())
        );
        assert!(imp_win::can_draw(&w, 1));
        w.alpha.set(None);
        for (which, old, new) in [(GWL_EXSTYLE, on, on), (GWL_STYLE, off, on)] {
            assert_eq!(imp_win::after_style_change(&w, 1, which, old, new), Ok(()));
            assert_eq!(w.alpha.get(), None, "nothing newly layered");
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_window_that_refuses_the_alpha_is_not_drawable() {
        let w = FakeLayer {
            refuses: true,
            ..Default::default()
        };
        assert!(imp_win::apply_ex_style(&w, 1, true, true).is_err());
        assert!(!imp_win::can_draw(&w, 1));
        // The real calls on no window at all: prepare says so.
        let none = spec(96, [10.0, 10.0], 0.0, [0.0, 0.0]);
        assert!(!imp_win::prepare(0, &none));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_stale_handle_is_not_drawable() {
        let w = FakeLayer {
            gone: true,
            ..Default::default()
        };
        assert!(!imp_win::can_draw(&w, 1));
        assert!(imp_win::restore(&w, 1).is_err());
        // The real read on no window at all.
        assert!(!imp_win::drawable(0));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_lost_alpha_is_set_again() {
        let w = FakeLayer::default();
        w.ex.set(WS_EX_LAYERED);
        assert_eq!(imp_win::restore(&w, 1), Ok(()));
        assert_eq!(w.alpha.get(), Some(255));
        let w = FakeLayer {
            refuses: true,
            ..Default::default()
        };
        w.ex.set(WS_EX_LAYERED);
        assert!(imp_win::restore(&w, 1).is_err());
    }

    #[test]
    fn a_visible_popup_that_stops_being_drawn_recovers_or_fails() {
        for recovers in [true, false] {
            let fake = Fake {
                found: true,
                recovers,
                ..Default::default()
            };
            let mut p = Popup::new(spec(96, [100.0, 50.0], 0.0, [0.0, 0.0]));
            for _ in 0..4 {
                p.on_frame_with(&fake);
            }
            assert_eq!(p.phase(), Phase::Visible);
            fake.lost.set(true);
            p.on_frame_with(&fake);
            let want = if recovers {
                Phase::Visible
            } else {
                Phase::Failed
            };
            assert_eq!(p.phase(), want);
        }
    }

    #[test]
    fn a_popup_that_cannot_be_drawn_is_never_uncloaked_or_counted() {
        for (prepares, draws) in [(false, true), (true, false)] {
            let fake = Fake {
                found: true,
                refuses_prepare: !prepares,
                undrawable: !draws,
                ..Default::default()
            };
            let mut p = Popup::new(spec(96, [100.0, 50.0], 0.0, [0.0, 0.0]));
            for _ in 0..6 {
                assert_eq!(p.on_frame_with(&fake), None, "no first paint");
            }
            assert_eq!(p.phase(), Phase::Failed);
            assert!(!p.phase().on_screen());
            let calls = fake.calls.borrow();
            assert!(!calls.iter().any(|c| c.starts_with("uncloak")), "{calls:?}");
            assert_eq!(
                calls.iter().any(|c| c.starts_with("show_no_activate")),
                prepares
            );
        }
    }

    #[test]
    fn style_has_no_chrome() {
        let s = popup_style(u32::MAX);
        assert_eq!(s & 0x00C0_0000, 0, "caption");
        assert_eq!(s & 0x0008_0000, 0, "system menu");
        assert_eq!(s & 0x0004_0000, 0, "sizing frame");
    }

    #[test]
    fn click_through_by_kind() {
        assert!(Kind::KnobCard.always_click_through());
        assert!(!Kind::LayerHud.always_click_through());
        assert!(Kind::LayerHud.starts_click_through());
        assert!(!Kind::TrayPanel.starts_click_through());
    }

    #[test]
    fn gate_drops_the_event() {
        let none = Gate::default();
        assert_eq!(refusal(Kind::LayerHud, none), None);
        assert_eq!(
            refusal(Kind::KnobCard, Gate { away: true, ..none }),
            Some(Refusal::Away)
        );
        assert_eq!(
            refusal(
                Kind::LayerHud,
                Gate {
                    paused: true,
                    ..none
                }
            ),
            Some(Refusal::Paused)
        );
        let d3d = Gate {
            exclusive_fullscreen: true,
            ..none
        };
        assert_eq!(
            refusal(Kind::LayerHud, d3d),
            Some(Refusal::ExclusiveFullscreen)
        );
        assert_eq!(
            refusal(Kind::KnobCard, d3d),
            Some(Refusal::ExclusiveFullscreen)
        );
        assert_eq!(
            refusal(Kind::TrayPanel, d3d),
            None,
            "the panel opens from the user's click"
        );
    }

    #[test]
    fn the_state_machine_never_shows_unstyled_or_uncloaks_early() {
        use Phase::*;
        let mut p = Phase::start();
        assert_eq!(p.next(Event::Shown), None, "no show before it is prepared");
        assert_eq!(p.next(Event::Frame), None);
        p = p.next(Event::Prepared).unwrap();
        assert_eq!(p, Prepared);
        assert_eq!(
            p.next(Event::Frame),
            None,
            "no frames count before the show"
        );
        p = p.next(Event::Shown).unwrap();
        assert_eq!(p, ShownCloaked { frames: 0 });
        assert!(!p.uncloaks(Event::Shown));
        assert!(!p.on_screen());
        let mut uncloaks = 0;
        for _ in 0..FRAMES_BEFORE_UNCLOAK {
            uncloaks += p.uncloaks(Event::Frame) as u32;
            p = p.next(Event::Frame).unwrap();
        }
        assert_eq!(p, Visible);
        assert_eq!(
            uncloaks, 1,
            "uncloaked exactly once, on the last of its frames"
        );
        assert!(p.on_screen());
        assert_eq!(p.next(Event::Frame), Some(Visible));
        assert!(!Visible.uncloaks(Event::Frame));
        p = p.next(Event::FadeStarted).unwrap();
        assert_eq!(p, Fading);
        assert!(p.on_screen());
        assert_eq!(p.next(Event::Prepared), None);
        assert_eq!(p.next(Event::Closed), Some(Gone));
    }

    #[test]
    fn the_state_machine_gives_up_and_stays_gone() {
        use Phase::*;
        let mut p = Phase::start();
        for _ in 0..FIND_ATTEMPTS {
            assert!(matches!(p, Requested { .. }));
            p = p.next(Event::NotFound).unwrap();
        }
        assert_eq!(p, Failed);
        assert_eq!(p.next(Event::Prepared), None);
        for p in [
            Requested { tries: 0 },
            Prepared,
            ShownCloaked { frames: 1 },
            Visible,
            Fading,
        ] {
            assert_eq!(p.next(Event::Closed), Some(Gone), "{p:?}");
        }
        assert_eq!(Gone.next(Event::Closed), None);
        assert_eq!(Gone.next(Event::Shown), None);
    }

    use std::cell::RefCell;

    /// Records what the popup asks of the window system. It has no activate or focus call, so a
    /// popup that wanted one could not be written against it.
    #[derive(Default)]
    struct Fake {
        calls: RefCell<Vec<String>>,
        found: bool,
        refuses_prepare: bool,
        undrawable: bool,
        lost: std::cell::Cell<bool>,
        recovers: bool,
    }

    impl Backend for Fake {
        fn find(&self, title: &str) -> Option<isize> {
            self.calls.borrow_mut().push(format!("find {title}"));
            self.found.then_some(7)
        }
        fn prepare(&self, h: isize, _spec: &Spec) -> bool {
            self.calls.borrow_mut().push(format!("prepare {h}"));
            !self.refuses_prepare
        }
        fn drawable(&self, _h: isize) -> bool {
            !self.undrawable && !self.lost.get()
        }
        fn recover(&self, _h: isize) -> bool {
            if self.recovers {
                self.lost.set(false);
            }
            self.recovers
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

    #[test]
    fn a_popup_is_shown_without_activation_and_uncloaked_after_its_first_frames() {
        let fake = Fake {
            found: true,
            ..Default::default()
        };
        let mut p = Popup::new(spec(96, [100.0, 50.0], 0.0, [0.0, 0.0]));
        let mut painted = None;
        let mut seen = vec![p.phase()];
        for _ in 0..6 {
            if let Some(took) = p.on_frame_with(&fake) {
                assert!(
                    painted.replace(took).is_none(),
                    "first paint is counted once"
                );
            }
            seen.push(p.phase());
        }
        assert_eq!(*seen.last().unwrap(), Phase::Visible);
        assert!(painted.is_some(), "the first paint is measured");
        let calls = fake.calls.borrow();
        let order: Vec<&str> = calls.iter().map(|c| c.split(' ').next().unwrap()).collect();
        assert_eq!(
            order,
            ["find", "prepare", "show_no_activate", "uncloak"],
            "found and styled before it is shown, shown cloaked, uncloaked last: {calls:?}"
        );
        assert!(!p.is_starting());
        p.close();
        assert_eq!(p.phase(), Phase::Gone);
    }

    #[test]
    fn a_window_that_is_not_found_is_given_up_without_showing_anything() {
        let fake = Fake::default();
        let mut p = Popup::new(spec(96, [100.0, 50.0], 0.0, [0.0, 0.0]));
        for _ in 0..FIND_ATTEMPTS {
            assert!(p.is_starting());
            assert_eq!(p.on_frame_with(&fake), None);
        }
        assert_eq!(p.phase(), Phase::Failed);
        assert!(!p.is_starting());
        assert!(!p.has_window());
        assert!(fake.calls.borrow().iter().all(|c| c.starts_with("find")));
    }

    #[test]
    fn a_popup_is_moved_by_its_window_and_named_only_once_it_has_one() {
        let fake = Fake {
            found: true,
            ..Default::default()
        };
        let mut p = Popup::new(spec(96, [100.0, 50.0], 0.0, [0.0, 0.0]));
        // Before its window is found the new place is just kept (prepare will use it).
        p.re_place_with(spec(96, [100.0, 50.0], 0.0, [10.0, 10.0]), &fake);
        p.rename_with("early", &fake);
        assert!(fake.calls.borrow().is_empty());
        p.on_frame_with(&fake);
        p.re_place_with(spec(96, [120.0, 60.0], 0.0, [10.0, 10.0]), &fake);
        p.rename_with("Master volume 40 %", &fake);
        let calls = fake.calls.borrow();
        assert!(
            calls.contains(&"place 7 [1930, 10, 2050, 70]".to_string()),
            "{calls:?}"
        );
        assert!(calls.contains(&"rename 7 Master volume 40 %".to_string()));
    }

    #[test]
    fn first_paint_is_counted_against_the_budget() {
        let mut s = PaintStats::default();
        s.record(Duration::from_millis(30));
        s.record(Duration::from_millis(FIRST_PAINT_BUDGET_MS));
        s.record(Duration::from_millis(FIRST_PAINT_BUDGET_MS + 1));
        assert_eq!(
            s,
            PaintStats {
                count: 3,
                last_ms: 81,
                max_ms: 81,
                over_budget: 1
            }
        );
        assert_eq!(
            first_paint_line(Kind::LayerHud, Duration::from_millis(95)),
            "Foxglove: popup first paint kind=layer_hud ms=95 over_budget=true"
        );
        assert!(first_paint_line(Kind::KnobCard, Duration::from_millis(12))
            .ends_with("over_budget=false"));
    }

    #[test]
    fn the_vendored_eframe_carries_the_root_patch_and_it_is_off_by_default() {
        // Upstream eframe has no such flag: this does not compile without the #1655 patch. The
        // test never sets it (other tests share the process).
        assert!(!eframe::RUN_ROOT_UI_WHILE_HIDDEN.load(std::sync::atomic::Ordering::Relaxed));
    }
}
