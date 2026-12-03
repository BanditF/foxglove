//! The keymap editor ("Edit key") as a window of its own (#1655, PR 4): an ordinary owned
//! top-level window (an egui immediate viewport), not a panel on a dimmed full-screen overlay.
//! Nothing behind it is dimmed or blocked. The layer HUD stays a topmost window of its own, so
//! it is never under the editor and its keys stay clickable beside it (a click on another key
//! retargets the editor).
//!
//! - Owned by the Settings window: it stays in front of Settings, has no taskbar button of its
//!   own, and is gone with it (Settings closing closes it). With no Settings window (it was
//!   closed with unsaved changes asking first) it is an ordinary window.
//! - Placement: where it was last left if that is on a display and clear of the HUD's window;
//!   otherwise beside that window (right, left, below, above: the first that fits the display's
//!   work area); with no room there, beside the keys; otherwise centred on the HUD's display. The
//!   HUD's window is larger than its keys (the band its tooltips show in) and takes the clicks
//!   over all of it. Remembered in points of its display, like the Settings window
//!   ([`super::settings_window`]). A window opened elsewhere than its saved place leaves that
//!   place saved until the user moves it.
//! - Focus: it takes the focus once, when the user opens it by clicking a HUD key (their own
//!   action). Nothing else gives it the focus: no save, error, reconnect or retarget. Closing it
//!   (Esc, its close button) gives the focus back to Settings, but only if the editor had it.
//!
//! The window logic that decides things ([`choose`], [`title`], [`focus_returns_to`]) is plain
//! and tested without a window. This file is not part of the popup kit
//! (`popup_window.rs`): those windows never take the focus; this one does, once.

use std::sync::Mutex;

use super::settings_window::{self, Saved};
use crate::monitors::Monitor;

/// The window's title in its title bar (and to a screen reader).
pub const TITLE: &str = "Edit key";
/// The title while a ZMK change is waiting to be saved on the device.
pub const TITLE_UNSAVED: &str = "Edit key (Unsaved changes)";
/// The title the window is made with on Windows, until the Win32 side has found it by this
/// title (it is unique: the overlay, the HUD, the knob card and Settings each have their own)
/// and renamed it to [`title`]. The window starts hidden, so the rename lands before it shows.
pub const LOOKUP_TITLE: &str = "Foxglove edit key";
/// Its size in points: what the old in-overlay window opened at, and its smallest.
pub const SIZE: egui::Vec2 = egui::vec2(440.0, 525.0);
/// The gap between the HUD and the editor beside it, in physical pixels.
const GAP: i32 = 12;
/// The store section with the last place.
const SECTION: &str = "editor_window";
const STORE_OWNER: &str = "core";

pub fn id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("foxglove-edit-key")
}

/// The title for the editor's state.
pub fn title(dirty: bool) -> &'static str {
    if dirty {
        TITLE_UNSAVED
    } else {
        TITLE
    }
}

/// The native window's description. It starts hidden on Windows, so it never shows at the
/// default place before it's moved to its own. A normal window: decorated, resizable, not
/// topmost, in the taskbar only while it has no owner.
pub fn builder(dirty: bool) -> egui::ViewportBuilder {
    static ICON: std::sync::OnceLock<std::sync::Arc<egui::IconData>> = std::sync::OnceLock::new();
    let icon = ICON.get_or_init(|| {
        std::sync::Arc::new(
            eframe::icon_data::from_png_bytes(include_bytes!("../../resources/icon.png"))
                .unwrap_or_default(),
        )
    });
    egui::ViewportBuilder::default()
        // Windows finds it by this and renames it; elsewhere (and in an embedded window) it
        // carries the real title, which follows the unsaved state through the builder.
        .with_title(if cfg!(target_os = "windows") {
            LOOKUP_TITLE
        } else {
            title(dirty)
        })
        .with_inner_size(SIZE)
        .with_min_inner_size(SIZE)
        .with_resizable(true)
        .with_icon(icon.clone())
        .with_visible(!cfg!(target_os = "windows"))
        // Windows: never activated by showing (winit shows it without activating); the user's
        // own opening fronts it explicitly, so a window whose handle is not found cannot take
        // the focus either.
        .with_active(!cfg!(target_os = "windows"))
}

/// Where the HUD is, so the editor opens beside it: rectangles in physical desktop pixels and
/// the display it is on. Set by the HUD's frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Anchor {
    /// The HUD's window while it takes the mouse: all of it takes the clicks.
    pub window: [i32; 4],
    /// The keys drawn in it.
    pub keys: [i32; 4],
    pub monitor: String,
}

static ANCHOR: Mutex<Option<Anchor>> = Mutex::new(None);

/// The HUD's frame says where it is (`None`: it has no window of its own).
pub fn set_anchor(anchor: Option<Anchor>) {
    if let Ok(mut slot) = ANCHOR.lock() {
        if *slot != anchor {
            *slot = anchor;
        }
    }
}

fn anchor() -> Option<Anchor> {
    ANCHOR.lock().ok().and_then(|slot| slot.clone())
}

/// The two rectangles share some area.
fn touches(a: [i32; 4], b: [i32; 4]) -> bool {
    let o = settings_window::overlap(a, b);
    o[0] > 0 && o[1] > 0
}

/// A rectangle of `size` beside `hud` that lies wholly in `area` and doesn't cover the HUD: right
/// of it, else left, else below, else above. The other axis follows the HUD's edge, kept on
/// the display.
fn beside(hud: [i32; 4], size: [i32; 2], area: [i32; 4]) -> Option<[i32; 4]> {
    let [w, h] = size;
    let top = hud[1].clamp(area[1], (area[3] - h).max(area[1]));
    let left = hud[0].clamp(area[0], (area[2] - w).max(area[0]));
    [
        [hud[2] + GAP, top],
        [hud[0] - GAP - w, top],
        [left, hud[3] + GAP],
        [left, hud[1] - GAP - h],
    ]
    .into_iter()
    .map(|[l, t]| [l, t, l + w, t + h])
    .find(|r| {
        r[0] >= area[0]
            && r[1] >= area[1]
            && r[2] <= area[2]
            && r[3] <= area[3]
            && !touches(*r, hud)
    })
}

/// The saved place in physical desktop pixels, while its display is there.
fn saved_rect(saved: &Saved, monitors: &[Monitor]) -> Option<[i32; 4]> {
    let m = monitors
        .iter()
        .find(|m| !saved.monitor.is_empty() && m.id == saved.monitor)?;
    saved
        .place
        .map(|place| settings_window::to_physical(place, m))
}

/// The window opens at `opened` although another place is saved (that one is under the HUD or off
/// every display): the saved place is to be kept while the window stays where it was opened.
fn stands_in(saved: &Saved, monitors: &[Monitor], opened: [i32; 4]) -> bool {
    saved.place.is_some() && saved_rect(saved, monitors) != Some(opened)
}

/// Whether a window now at `rect` is where the user wants it: not the spot it only stood in at.
fn to_remember(rect: [i32; 4], standing_in: Option<[i32; 4]>) -> bool {
    standing_in != Some(rect)
}

/// Where to open the window, in physical desktop pixels: its saved place when enough of its
/// title bar is on a display and it is clear of the HUD's window; otherwise beside that window
/// (or, with no room, beside the keys) on the HUD's display; otherwise centred on that display (the HUD's, else the saved one, else `fallback`,
/// else the main one). `None` when no display is known: leave it where Windows put it.
pub fn choose(
    saved: &Saved,
    hud: Option<&Anchor>,
    monitors: &[Monitor],
    fallback: &str,
) -> Option<[i32; 4]> {
    let home = monitors
        .iter()
        .find(|m| !saved.monitor.is_empty() && m.id == saved.monitor);
    if let Some(r) = saved_rect(saved, monitors) {
        if settings_window::reachable(r, monitors) && hud.is_none_or(|h| !touches(r, h.window)) {
            return Some(r);
        }
    }
    let monitor = hud
        .and_then(|h| monitors.iter().find(|m| m.id == h.monitor).cloned())
        .or_else(|| home.cloned())
        .or_else(|| crate::monitors::find(monitors, fallback))
        .or_else(|| monitors.first().cloned())?;
    let points = saved.place.map_or([SIZE.x, SIZE.y], |p| [p[2], p[3]]);
    let s = monitor.scale();
    let area = monitor.work_area;
    let size = [
        ((points[0] * s).round() as i32)
            .min(area[2] - area[0])
            .max(1),
        ((points[1] * s).round() as i32)
            .min(area[3] - area[1])
            .max(1),
    ];
    let beside_hud = hud
        .filter(|h| h.monitor == monitor.id)
        .and_then(|h| beside(h.window, size, area).or_else(|| beside(h.keys, size, area)));
    Some(beside_hud.unwrap_or_else(|| settings_window::centred(size, area)))
}

/// The place to remember for a window at `rect` (physical pixels, scaling `dpi`): the display it
/// is mostly on and its rectangle in that display's points. `None` when it is on no display
/// (minimized windows sit far off).
pub fn remember(rect: [i32; 4], dpi: u32, monitors: &[Monitor]) -> Option<Saved> {
    let id = settings_window::monitor_of(rect, monitors);
    let monitor = monitors.iter().find(|m| !id.is_empty() && m.id == id)?;
    Some(Saved {
        monitor: id,
        place: Some(settings_window::to_points(rect, monitor, dpi)),
        rect: None,
    })
}

/// Who gets the focus back when the editor closes: the owner (Settings), but only if the editor
/// had the focus. Closed while the user is elsewhere (the connection dropped, Settings closed,
/// a game in front), nothing is fronted.
pub fn focus_returns_to(editor_focused: bool, owner: Option<isize>) -> Option<isize> {
    owner.filter(|_| editor_focused)
}

/// The owner the window should have now (0: none) when it has `have` and Settings' window is
/// `published`: `Some` only when it must change. Settings gone means no owner, so a window that
/// outlives Settings (an unsaved-changes question to answer) is not destroyed with it; Settings
/// back means it is owned again.
pub fn owner_update(have: isize, published: Option<isize>) -> Option<isize> {
    let want = published.unwrap_or(0);
    (want != have).then_some(want)
}

fn load() -> Saved {
    super::store::section(STORE_OWNER, SECTION)
        .try_load::<Saved>()
        .unwrap_or_default()
}

fn save(saved: &Saved) {
    if let Err(e) = super::store::section(STORE_OWNER, SECTION).save(saved) {
        eprintln!("Foxglove: can't save where the Edit key window is: {e}");
    }
}

/// The editor window's state in the app.
#[derive(Default)]
pub struct EditorWindow {
    /// The window has the keyboard focus (the viewport's own report).
    focused: bool,
    /// The user's click opened it and its one taking of the focus is still to come.
    want_front: bool,
    placed: bool,
    title: Option<&'static str>,
    theme: Option<egui::Theme>,
    #[cfg(target_os = "windows")]
    hwnd: Option<isize>,
    #[cfg(target_os = "windows")]
    lost: bool,
    /// The owner it has now (0: none).
    #[cfg(target_os = "windows")]
    owner: isize,
    /// Where it was opened while another place is saved ([`stands_in`]).
    #[cfg(target_os = "windows")]
    standing_in: Option<[i32; 4]>,
}

impl EditorWindow {
    /// The user opens the editor with their own click: it may take the focus, once, when it
    /// shows. Nothing else calls this.
    pub fn user_opens(&mut self) {
        self.want_front = true;
    }

    /// The window has the keyboard focus now (for `overlay_grab`).
    pub fn focused(&self) -> bool {
        self.focused
    }

    /// Runs inside the window's viewport each frame: finds, names, owns, places and shows it on
    /// its first frame, keeps its title bar in the app's theme and its title in the unsaved
    /// state, and saves its place when it loses the focus.
    pub fn frame(&mut self, ctx: &egui::Context, dirty: bool) {
        let theme = ctx.theme();
        if self.theme != Some(theme) {
            self.theme = Some(theme);
            ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(match theme {
                egui::Theme::Dark => egui::SystemTheme::Dark,
                egui::Theme::Light => egui::SystemTheme::Light,
            }));
        }
        #[cfg(target_os = "windows")]
        if self.hwnd.is_none() && !self.placed {
            self.hwnd = imp::find(LOOKUP_TITLE);
        }
        // Found first (by its lookup title), then renamed; elsewhere it is simply titled.
        let want = title(dirty);
        if self.title != Some(want) {
            self.title = Some(want);
            if cfg!(target_os = "windows") {
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(want.into()));
            }
        }
        #[cfg(target_os = "windows")]
        if !self.placed {
            self.placed = true;
            self.open(ctx);
        }
        #[cfg(target_os = "windows")]
        self.sync_owner(super::settings_open::published());
        let focused = ctx.input(|i| i.viewport().focused).unwrap_or(false);
        #[cfg(target_os = "windows")]
        if self.focused && !focused {
            if let Some(hwnd) = self.hwnd {
                save_place(hwnd, self.standing_in);
            }
        }
        self.focused = focused;
    }

    /// First frame (Windows): owned by Settings, placed, shown. It takes the foreground only
    /// when the user's click opened it; any other opening shows it without activating it.
    #[cfg(target_os = "windows")]
    fn open(&mut self, ctx: &egui::Context) {
        let front = std::mem::take(&mut self.want_front);
        let Some(hwnd) = self.hwnd else {
            if !self.lost {
                self.lost = true;
                eprintln!("Foxglove: can't find the Edit key window to place it");
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            return;
        };
        self.sync_owner(super::settings_open::published());
        let monitors = crate::monitors::list();
        let fallback = imp::cursor()
            .map(|p| settings_window::monitor_at(p, &monitors))
            .unwrap_or_default();
        let saved = load();
        if let Some(rect) = choose(&saved, anchor().as_ref(), &monitors, &fallback) {
            imp::place(hwnd, rect);
            // As Windows has it now, which is what a later look compares with.
            self.standing_in = imp::rect(hwnd).filter(|_| stands_in(&saved, &monitors, rect));
        }
        // Through winit, so it knows the window is visible; then shown now, with or without
        // the activation.
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        imp::show(hwnd, front);
        if front {
            super::focus::bring_to_front(ctx, ctx.viewport_id(), Some(hwnd));
        }
    }

    /// Owned by Settings while it is open, unowned otherwise.
    #[cfg(target_os = "windows")]
    fn sync_owner(&mut self, published: Option<isize>) {
        let Some(hwnd) = self.hwnd else { return };
        if let Some(owner) = owner_update(self.owner, published) {
            imp::set_owner(hwnd, owner);
            self.owner = owner;
        }
    }

    /// Settings is closing and the editor may stay (an unsaved-changes question): it lets go of
    /// its owner now, before Windows destroys the owned window with Settings.
    pub fn settings_closing(&mut self) {
        #[cfg(target_os = "windows")]
        self.sync_owner(None);
    }

    /// The editor closed (any way): remember where it was, and give the focus back to Settings
    /// when the editor had it.
    pub fn closed(&mut self) {
        #[cfg(target_os = "windows")]
        {
            if let Some(hwnd) = self.hwnd {
                save_place(hwnd, self.standing_in);
            }
            if let Some(owner) = focus_returns_to(self.focused, super::settings_open::published()) {
                super::focus::to_foreground(owner);
            }
        }
        *self = Self::default();
    }
}

#[cfg(target_os = "windows")]
fn save_place(hwnd: isize, standing_in: Option<[i32; 4]>) {
    let monitors = crate::monitors::list();
    let rect = imp::rect(hwnd).filter(|r| to_remember(*r, standing_in));
    if let Some(saved) = rect.and_then(|r| remember(r, imp::dpi(hwnd), &monitors)) {
        save(&saved);
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetWindowRect, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWLP_HWNDPARENT,
        SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_SHOW, SW_SHOWNOACTIVATE,
    };

    fn handle(hwnd: isize) -> HWND {
        HWND(hwnd as *mut core::ffi::c_void)
    }

    /// This thread's top-level window titled `title`.
    pub fn find(title: &str) -> Option<isize> {
        crate::foxglove::settings_window::find_window(title)
    }

    pub fn cursor() -> Option<[i32; 2]> {
        let mut p = windows::Win32::Foundation::POINT::default();
        // SAFETY: GetCursorPos writes the POINT we own; nothing is kept.
        unsafe { GetCursorPos(&mut p) }.ok()?;
        Some([p.x, p.y])
    }

    /// Makes `owner` the window's owner (not its parent): it stays above it, has no taskbar
    /// button and is destroyed with it.
    pub fn set_owner(hwnd: isize, owner: isize) {
        // SAFETY: both are windows of this (the UI) thread; GWLP_HWNDPARENT sets a top-level
        // window's owner.
        unsafe {
            SetWindowLongPtrW(handle(hwnd), GWLP_HWNDPARENT, owner);
        }
    }

    pub fn rect(hwnd: isize) -> Option<[i32; 4]> {
        let mut r = RECT::default();
        // SAFETY: a plain query on a window handle; `r` is ours.
        unsafe { GetWindowRect(handle(hwnd), &mut r) }.ok()?;
        Some([r.left, r.top, r.right, r.bottom])
    }

    pub fn dpi(hwnd: isize) -> u32 {
        // SAFETY: a plain query on a window handle; a stale one reads 0.
        unsafe { GetDpiForWindow(handle(hwnd)) }
    }

    /// Placed in two steps, the Settings window's way: moved first (so the window is on its
    /// display, at that display's scaling), then sized. Never activates it.
    pub fn place(hwnd: isize, r: [i32; 4]) {
        let h = handle(hwnd);
        // SAFETY: placing a window of this thread; no activation.
        unsafe {
            let _ = SetWindowPos(
                h,
                None,
                r[0],
                r[1],
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let _ = SetWindowPos(
                h,
                None,
                r[0],
                r[1],
                r[2] - r[0],
                r[3] - r[1],
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    /// Shows it: activating it only when `activate` (the user's own opening).
    pub fn show(hwnd: isize, activate: bool) {
        // SAFETY: shows a window of this thread.
        unsafe {
            let _ = ShowWindow(
                handle(hwnd),
                if activate { SW_SHOW } else { SW_SHOWNOACTIVATE },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(id: &str, work_area: [i32; 4], dpi: u32, primary: bool) -> Monitor {
        Monitor {
            id: id.into(),
            label: id.into(),
            primary,
            work_area,
            dpi,
        }
    }

    fn one() -> Vec<Monitor> {
        vec![monitor("A", [0, 0, 1920, 1040], 96, true)]
    }

    /// A HUD whose window is just its keys.
    fn hud_at(rect: [i32; 4], monitor: &str) -> Anchor {
        Anchor {
            window: rect,
            keys: rect,
            monitor: monitor.into(),
        }
    }

    fn size(r: [i32; 4]) -> [i32; 2] {
        [r[2] - r[0], r[3] - r[1]]
    }

    #[test]
    fn the_title_follows_the_unsaved_state() {
        assert_eq!(title(false), "Edit key");
        assert_eq!(title(true), "Edit key (Unsaved changes)");
    }

    #[test]
    fn the_lookup_title_is_the_editors_alone() {
        // Win32 finds the window by this exact title; no other window of the app may carry it,
        // nor any title it is renamed to.
        for other in [
            settings_window::LOOKUP_TITLE,
            settings_window::TITLE,
            settings_window::OVERLAY_TITLE,
            TITLE,
            TITLE_UNSAVED,
        ] {
            assert_ne!(LOOKUP_TITLE, other);
        }
        let builder = builder(true);
        assert_eq!(builder.resizable, Some(true));
        assert_ne!(builder.window_level, Some(egui::WindowLevel::AlwaysOnTop));
        assert_eq!(
            builder.decorations, None,
            "decorated: a window like any other"
        );
    }

    #[test]
    fn it_opens_right_of_the_hud_and_never_covers_it() {
        // A HUD at the bottom left of a 1920x1040 display.
        let hud = hud_at([40, 700, 640, 1000], "A");
        let r = choose(&Saved::default(), Some(&hud), &one(), "").unwrap();
        assert_eq!(size(r), [440, 525]);
        assert!(r[0] >= hud.window[2], "right of the HUD: {r:?}");
        assert!(!touches(r, hud.window));
        assert!(r[1] >= 0 && r[3] <= 1040, "on the display: {r:?}");
    }

    #[test]
    fn with_no_room_on_the_right_it_goes_left_then_below_then_above() {
        let area = [0, 0, 1920, 1040];
        let size = [440, 525];
        // HUD at the right edge: no room right, so left.
        let hud = [1500, 300, 1900, 500];
        let r = beside(hud, size, area).unwrap();
        assert!(r[2] <= hud[0], "left of it: {r:?}");
        // HUD spanning the width at the top: below.
        let hud = [0, 0, 1920, 200];
        let r = beside(hud, size, area).unwrap();
        assert!(r[1] >= hud[3], "below it: {r:?}");
        // HUD spanning the width at the bottom: above.
        let hud = [0, 840, 1920, 1040];
        let r = beside(hud, size, area).unwrap();
        assert!(r[3] <= hud[1], "above it: {r:?}");
        // No room anywhere: nothing beside; the caller centres it.
        assert_eq!(beside([0, 0, 1920, 1040], size, area), None);
    }

    #[test]
    fn it_opens_on_the_huds_display() {
        let monitors = vec![
            monitor("A", [0, 0, 1920, 1040], 96, true),
            monitor("B", [1920, 0, 3840, 1040], 96, false),
        ];
        let hud = hud_at([2000, 100, 2600, 400], "B");
        let r = choose(&Saved::default(), Some(&hud), &monitors, "A").unwrap();
        assert!(r[0] >= 1920, "on display B: {r:?}");
        assert!(!touches(r, hud.window));
    }

    #[test]
    fn a_saved_place_wins_unless_it_is_off_screen_or_under_the_hud() {
        let monitors = one();
        let saved = Saved {
            monitor: "A".into(),
            place: Some([900.0, 100.0, 440.0, 525.0]),
            rect: None,
        };
        let hud = hud_at([40, 700, 640, 1000], "A");
        assert_eq!(
            choose(&saved, Some(&hud), &monitors, ""),
            Some([900, 100, 1340, 625])
        );
        // The HUD moved under it: beside the HUD instead.
        let under = hud_at([1000, 200, 1500, 400], "A");
        let r = choose(&saved, Some(&under), &monitors, "").unwrap();
        assert_ne!(r, [900, 100, 1340, 625]);
        assert!(!touches(r, under.window));
        // Its display is gone: the HUD's display, at the remembered size.
        let gone = Saved {
            monitor: "Z".into(),
            ..saved.clone()
        };
        let r = choose(&gone, Some(&hud), &monitors, "").unwrap();
        assert_eq!(size(r), [440, 525]);
        assert!(!touches(r, hud.window));
        // Off every display (a display unplugged but the id kept): not reachable.
        let off = Saved {
            place: Some([5000.0, 100.0, 440.0, 525.0]),
            ..saved
        };
        let r = choose(&off, Some(&hud), &monitors, "").unwrap();
        assert!(r[0] < 1920 && r[2] > 0, "back on the display: {r:?}");
    }

    /// The HUD at the bottom right of a 2560x1440 display, as the real anchor reports it.
    fn bottom_right(dpi: u32, corner: [f32; 2]) -> (Vec<Monitor>, Anchor) {
        let monitors = vec![monitor("A", [0, 0, 2560, 1440], dpi, true)];
        let hud = crate::overlay_window::hud_anchor(
            &monitors[0],
            egui::pos2(corner[0], corner[1]),
            egui::vec2(600.0, 300.0),
        );
        (monitors, hud)
    }

    #[test]
    fn it_stays_clear_of_the_huds_whole_window_not_just_its_keys() {
        let (monitors, hud) = bottom_right(96, [1950.0, 1132.0]);
        assert_eq!(hud.keys, [1950, 1132, 2550, 1432]);
        assert_eq!(hud.window, [1848, 1028, 2560, 1440]);
        assert_eq!(
            choose(&Saved::default(), Some(&hud), &monitors, ""),
            Some([1396, 915, 1836, 1440])
        );
        // 150 %.
        let (monitors, hud) = bottom_right(144, [1096.0, 652.0]);
        assert_eq!(hud.keys, [1644, 978, 2544, 1428]);
        assert_eq!(hud.window, [1492, 822, 2560, 1440]);
        let r = choose(&Saved::default(), Some(&hud), &monitors, "").unwrap();
        assert_eq!(r, [820, 652, 1480, 1440]);
        assert!(!touches(r, hud.window));
    }

    #[test]
    fn with_no_room_beside_the_huds_window_it_stays_off_the_keys() {
        let hud = Anchor {
            window: [0, 400, 1920, 1040],
            keys: [600, 600, 1320, 900],
            monitor: "A".into(),
        };
        let r = choose(&Saved::default(), Some(&hud), &one(), "").unwrap();
        assert!(!touches(r, hud.keys), "{r:?}");
    }

    #[test]
    fn a_saved_place_under_the_huds_window_is_kept_until_the_user_moves_the_editor() {
        let (monitors, hud) = bottom_right(96, [1950.0, 1132.0]);
        // Clear of the keys, 90 px into the window's band.
        let saved = Saved {
            monitor: "A".into(),
            place: Some([1498.0, 915.0, 440.0, 525.0]),
            rect: None,
        };
        let opened = choose(&saved, Some(&hud), &monitors, "").unwrap();
        assert!(!touches(opened, hud.window));
        assert!(stands_in(&saved, &monitors, opened));
        assert!(!to_remember(opened, Some(opened)), "closed where it opened");
        assert!(to_remember([100, 100, 540, 625], Some(opened)), "moved");
        // Opened at its saved place, or with none saved: remembered as usual.
        let there = choose(&saved, None, &monitors, "").unwrap();
        assert!(!stands_in(&saved, &monitors, there));
        assert!(!stands_in(&Saved::default(), &monitors, opened));
        assert!(to_remember(there, None));
    }

    #[test]
    fn with_no_hud_it_centres_on_the_display() {
        let r = choose(&Saved::default(), None, &one(), "").unwrap();
        assert_eq!(r, [740, 257, 1180, 782]);
        assert_eq!(choose(&Saved::default(), None, &[], ""), None);
    }

    #[test]
    fn its_size_follows_the_displays_scaling() {
        // 150 %: the same size in points, so 1.5x the pixels, kept on the display.
        let monitors = vec![monitor("A", [0, 0, 2560, 1400], 144, true)];
        let hud = hud_at([60, 900, 960, 1350], "A");
        let r = choose(&Saved::default(), Some(&hud), &monitors, "").unwrap();
        assert_eq!(size(r), [660, 788]);
        assert!(!touches(r, hud.window));
        assert!(r[3] <= 1400);
        // A saved place keeps its size in points too.
        let saved = Saved {
            monitor: "A".into(),
            place: Some([100.0, 50.0, 500.0, 600.0]),
            rect: None,
        };
        assert_eq!(
            choose(&saved, None, &monitors, ""),
            Some([150, 75, 900, 975])
        );
    }

    #[test]
    fn a_remembered_place_comes_back_the_same() {
        let monitors = vec![monitor("A", [0, 0, 2560, 1400], 144, true)];
        let rect = [150, 75, 810, 863];
        let saved = remember(rect, 144, &monitors).unwrap();
        assert_eq!(saved.monitor, "A");
        assert_eq!(choose(&saved, None, &monitors, ""), Some(rect));
        // A minimized window sits off every display: nothing to remember.
        assert_eq!(
            remember([-32000, -32000, -31840, -31972], 96, &monitors),
            None
        );
    }

    #[test]
    fn closing_gives_the_focus_back_only_if_the_editor_had_it() {
        assert_eq!(focus_returns_to(true, Some(7)), Some(7));
        assert_eq!(
            focus_returns_to(false, Some(7)),
            None,
            "the user is elsewhere"
        );
        assert_eq!(focus_returns_to(true, None), None, "Settings is gone");
    }

    #[test]
    fn the_owner_follows_settings_and_lets_go_when_it_closes() {
        // Opened while Settings is up: owned.
        assert_eq!(owner_update(0, Some(7)), Some(7));
        assert_eq!(owner_update(7, Some(7)), None);
        // Settings closing with the editor staying: no owner, so it is not destroyed with it.
        assert_eq!(owner_update(7, None), Some(0));
        assert_eq!(owner_update(0, None), None);
        // Settings opened again (a new window): owned again.
        assert_eq!(owner_update(0, Some(9)), Some(9));
        assert_eq!(owner_update(7, Some(9)), Some(9));
    }

    #[test]
    fn a_window_whose_handle_is_not_found_is_not_shown_activating() {
        assert!(!builder(false).active.unwrap_or(true) || !cfg!(target_os = "windows"));
    }

    #[test]
    fn only_the_users_click_lets_it_take_the_focus() {
        let mut window = EditorWindow::default();
        assert!(!window.want_front);
        window.user_opens();
        assert!(window.want_front);
        window.closed();
        assert!(!window.want_front, "a closed editor forgets the click");
        assert!(!window.focused());
    }

    /// The file never names what would take the focus any other way, or keep the window above
    /// the HUD.
    #[test]
    fn it_never_steals_the_focus_or_sits_on_top() {
        let source = include_str!("editor_window.rs");
        let code = source.split("#[cfg(test)]").next().unwrap();
        for banned in [
            ["Send", "Input"].concat(),
            ["Flash", "Window"].concat(),
            ["ViewportCommand::", "Focus"].concat(),
            ["Always", "OnTop"].concat(),
            ["with_always_on_", "top"].concat(),
            ["SetWindowPos(", "HWND_TOPMOST"].concat(),
            ["popup_", "window::"].concat(),
        ] {
            assert!(!code.contains(&banned), "the editor window uses {banned}");
        }
        // The one foreground call is guarded by the user's click.
        assert_eq!(code.matches("bring_to_front(").count(), 1);
        assert!(code.contains("if front {"));
    }
}
