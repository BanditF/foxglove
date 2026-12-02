//! The popup kit (BanditF/foxglove#1655, PR 1): one small window per popup surface instead of one
//! full-screen overlay carrying them all. Nothing uses it yet; the layer HUD, the knob card and
//! the tray panel move onto it in the following PRs (`review/ux-plan-1655.md` section 6).
//!
//! What a kit popup is:
//! - it exists only while showing: made on its show event at its final place and size, dropped
//!   when done (egui closes an immediate viewport that a pass doesn't show);
//! - created hidden ([`builder`]), found by its unique lookup title, styled as a tool window that
//!   never activates, given DWM per-pixel alpha, placed in physical pixels (two steps, so a
//!   display with other scaling takes the right size), cloaked, shown with `SW_SHOWNOACTIVATE`,
//!   and uncloaked only once its first frame has been presented, so nobody sees an unpainted
//!   window ([`Phase`]);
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
// Unused until the surfaces move here (PRs 2 to 5 of #1655). `expect`, not `allow`: it fails the
// build once everything here is used, which is the reminder to drop this line.
#![expect(dead_code, reason = "no surface uses the popup kit yet (#1655 PR 1)")]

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
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
const WS_EX_APPWINDOW: u32 = 0x0004_0000;

/// A popup's extended style, as the subclass hook keeps it through every style rewrite by winit:
/// a tool window that never activates (no taskbar button, no Alt+Tab entry), and click-through
/// for good when `always_click_through` (the HUD's passthrough changes at run time, winit's
/// `set_cursor_hittest`, so the hook leaves its bits alone).
pub fn popup_ex_style(ex: u32, always_click_through: bool) -> u32 {
    let ex = super::overlay_restore::tool_window_ex_style(ex);
    if always_click_through {
        ex | WS_EX_TRANSPARENT | WS_EX_LAYERED
    } else {
        ex
    }
}

/// A popup's window style: no caption, border, system menu or sizing frame.
pub fn popup_style(style: u32) -> u32 {
    super::overlay_restore::borderless_style(style)
}

/// The facts the lab and tests check about a popup's extended style.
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
    let (w, h) = (rect[2] - rect[0], rect[3] - rect[1]);
    let left = rect[0].min(area[2] - w).max(area[0]);
    let top = rect[1].min(area[3] - h).max(area[1]);
    [left, top, left + w, top + h]
}

/// The window's rectangle in physical desktop pixels: left, top, right, bottom.
pub fn physical_rect(spec: &Spec) -> [i32; 4] {
    let s = spec.monitor.scale();
    let [w, h] = physical_size(spec.content, spec.margin, s);
    let left = spec.monitor.work_area[0] + (spec.corner[0] * s).round() as i32;
    let top = spec.monitor.work_area[1] + (spec.corner[1] * s).round() as i32;
    fit_inside([left, top, left + w, top + h], spec.monitor.work_area)
}

/// The window's description: hidden (Windows), transparent, undecorated, topmost, never active,
/// no taskbar button, no shadow, not resizable, sized by its content (never winit's 800 px
/// default) and placed at its final spot. The Win32 side ([`Popup::on_frame`]) then places it
/// exactly, in physical pixels.
pub fn builder(spec: &Spec) -> egui::ViewportBuilder {
    let s = spec.monitor.scale();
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
    /// Never got a window (counted).
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The window was found by its lookup title and styled, placed and cloaked.
    Prepared,
    /// The lookup found no window yet.
    NotFound,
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

fn record_first_paint(kind: Kind, took: Duration) {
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
pub fn run_root_ui_while_hidden(on: bool) {
    eframe::RUN_ROOT_UI_WHILE_HIDDEN.store(on, std::sync::atomic::Ordering::Relaxed);
}

// ---- the popup --------------------------------------------------------------------------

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

    pub fn builder(&self) -> egui::ViewportBuilder {
        builder(&self.spec)
    }

    fn step(&mut self, event: Event) -> Option<Phase> {
        let next = self.phase.next(event)?;
        self.phase = next;
        Some(next)
    }

    /// Called at the start of each pass of the popup's viewport. Steps the window through
    /// prepare, show (no activation) and uncloak; does nothing once it is on screen. Never
    /// shows with an activating call and never focuses (the lint checks this file).
    pub fn on_frame(&mut self) {
        match self.phase {
            Phase::Requested { .. } => match imp::find(self.spec.kind.lookup_title()) {
                Some(h) => {
                    self.hwnd = h;
                    imp::prepare(h, &self.spec);
                    self.step(Event::Prepared);
                }
                None => {
                    if self.step(Event::NotFound) == Some(Phase::Failed) {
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
                imp::show_no_activate(self.hwnd);
                self.step(Event::Shown);
            }
            Phase::ShownCloaked { .. } => {
                let uncloak = self.phase.uncloaks(Event::Frame);
                self.step(Event::Frame);
                if uncloak {
                    imp::uncloak(self.hwnd);
                    record_first_paint(self.spec.kind, self.born.elapsed());
                }
            }
            _ => {}
        }
    }

    /// Starts the fade (the caller draws it with egui opacity).
    pub fn start_fade(&mut self) {
        self.step(Event::FadeStarted);
    }

    /// The caller is done: stops showing it (the viewport is no longer passed to egui).
    pub fn close(&mut self) {
        self.step(Event::Closed);
    }

    /// Moves a showing popup onto a new place (a display change), in two steps, never
    /// activating it.
    pub fn re_place(&mut self, spec: Spec) {
        self.spec = spec;
        if self.phase.on_screen() || matches!(self.phase, Phase::ShownCloaked { .. }) {
            imp::place(self.hwnd, physical_rect(&self.spec));
        }
    }

    /// The window's accessible name, updated (the knob card's words).
    pub fn rename(&self, name: &str) {
        if self.hwnd != 0 {
            imp::rename(self.hwnd, name);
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
    pub fn prepare(_h: isize, _spec: &Spec) {}
    pub fn show_no_activate(_h: isize) {}
    pub fn uncloak(_h: isize) {}
    pub fn place(_h: isize, _rect: [i32; 4]) {}
    pub fn rename(_h: isize, _name: &str) {}
}

#[cfg(target_os = "windows")]
mod imp_win {
    use windows::core::{BOOL, HSTRING};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Dwm::{
        DwmEnableBlurBehindWindow, DwmSetWindowAttribute, DWMWA_CLOAK,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND,
    };
    use windows::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject, HGDIOBJ};
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
        GWL_EXSTYLE, GWL_STYLE, STYLESTRUCT, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, SWP_NOZORDER, SW_SHOWNOACTIVATE, WM_MOUSEACTIVATE, WM_NCDESTROY,
        WM_STYLECHANGING,
    };

    /// Our subclass of a popup window ("FoxP").
    const HOOK: usize = 0x466F_7850;
    /// `WM_MOUSEACTIVATE`'s `MA_NOACTIVATE`: a click on the popup never activates it.
    const MA_NOACTIVATE: isize = 3;

    fn hwnd(h: isize) -> HWND {
        HWND(h as *mut core::ffi::c_void)
    }

    pub fn find(title: &str) -> Option<isize> {
        crate::foxglove::settings_window::find_window(title)
    }

    /// Styles, hooks, renames, cloaks and places the new (still hidden) window: nothing here
    /// shows, activates or focuses it.
    pub fn prepare(h: isize, spec: &super::Spec) {
        let always = spec.kind.always_click_through();
        // SAFETY: calls on a window of this (the UI) thread; a stale handle just fails. Values
        // outlive the calls.
        unsafe {
            // Per window: its `always click-through` bit rides in the subclass' data.
            if !SetWindowSubclass(hwnd(h), Some(proc), HOOK, always as usize).as_bool() {
                let _ = std::io::Write::write_fmt(
                    &mut std::io::stderr(),
                    format_args!("Foxglove: can't hook a popup window (no-activate style)\n"),
                );
            }
            let ex = GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE) as u32;
            let _ = SetWindowLongPtrW(
                hwnd(h),
                GWL_EXSTYLE,
                super::popup_ex_style(ex, always) as isize,
            );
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

    /// A popup's messages, before winit's: keeps the tool-window, no-activate (and, for a
    /// card, click-through) extended style and the borderless style through winit's rewrites,
    /// and answers a click with "do not activate".
    unsafe extern "system" fn proc(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        always_click_through: usize,
    ) -> LRESULT {
        // SAFETY (whole body): Windows calls this on the window's own thread with valid
        // arguments for `message`; `lparam` of WM_STYLECHANGING points at a STYLESTRUCT that may
        // be changed for the call.
        unsafe {
            if message == WM_MOUSEACTIVATE {
                return LRESULT(MA_NOACTIVATE);
            }
            if message == WM_STYLECHANGING {
                let result = DefSubclassProc(window, message, wparam, lparam);
                let s = &mut *(lparam.0 as *mut STYLESTRUCT);
                if wparam.0 as i32 == GWL_EXSTYLE.0 {
                    s.styleNew = super::popup_ex_style(s.styleNew, always_click_through != 0);
                } else if wparam.0 as i32 == GWL_STYLE.0 {
                    s.styleNew = super::popup_style(s.styleNew);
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
                let out = popup_ex_style(ex, always);
                assert!(is_non_activating_tool_window(out), "{ex:#x} -> {out:#x}");
                assert_eq!(
                    out & WS_EX_TRANSPARENT != 0,
                    always || ex & WS_EX_TRANSPARENT != 0
                );
            }
        }
        // The HUD's own click-through (set by winit at run time) is left alone.
        assert_eq!(
            popup_ex_style(WS_EX_TRANSPARENT, false) & WS_EX_TRANSPARENT,
            WS_EX_TRANSPARENT
        );
        assert_eq!(popup_ex_style(0, false) & WS_EX_TRANSPARENT, 0);
        assert!(!is_non_activating_tool_window(0));
        assert!(!is_non_activating_tool_window(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_APPWINDOW
        ));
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

    #[test]
    fn a_popup_steps_through_its_phases() {
        // Window-free: only on a platform whose `imp` does nothing (the Win32 one needs a real
        // window, which no test here makes).
        if cfg!(target_os = "windows") {
            return;
        }
        let mut p = Popup::new(spec(96, [100.0, 50.0], 0.0, [0.0, 0.0]));
        let mut seen = vec![p.phase()];
        for _ in 0..6 {
            p.on_frame();
            seen.push(p.phase());
        }
        assert_eq!(*seen.last().unwrap(), Phase::Visible);
        p.close();
        assert_eq!(p.phase(), Phase::Gone);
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
