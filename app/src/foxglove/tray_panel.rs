//! The tray panel (#391, design B of epic #393): a left click on the tray icon opens a small
//! borderless panel next to the icon for daily things (both halves, profile, lights, right art,
//! the Info screen's pause) with "Open Foxglove →" for the rest. A right click keeps the native
//! menu.
//!
//! The panel is an egui area on the overlay window, which covers the work area, placed against
//! the taskbar's edge by [`place`]. While it's open the overlay takes the mouse only over the
//! panel ([`hit_region`], #405), so a click elsewhere reaches the window under it at once. It
//! closes on Esc, on a click outside it, and when the window loses focus (the window's focus
//! event); it opens from the tray icon's click event. Nothing here repeats or waits: each
//! frame comes from an event.

use std::sync::{Arc, Mutex};

use egui::{pos2, Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use foxglove_link::protocol::RgbHalf;

use super::shell::{StripState, Tone};
use super::theme;

pub const WIDTH: f32 = 400.0;

/// The taskbar edge the tray icon sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

/// The gap between the panel and the taskbar or the screen's edge, in points.
const MARGIN: f32 = 12.0;

/// Which edge the icon is on: the side of the work area it lies beyond, or (when the taskbar
/// hides and the icon is inside the work area) the nearest side.
pub fn edge(icon: Rect, work: Rect) -> Edge {
    let c = icon.center();
    if c.y >= work.bottom() {
        return Edge::Bottom;
    }
    if c.y <= work.top() {
        return Edge::Top;
    }
    if c.x <= work.left() {
        return Edge::Left;
    }
    if c.x >= work.right() {
        return Edge::Right;
    }
    let gaps = [
        (work.bottom() - c.y, Edge::Bottom),
        (c.y - work.top(), Edge::Top),
        (c.x - work.left(), Edge::Left),
        (work.right() - c.x, Edge::Right),
    ];
    gaps.into_iter()
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map_or(Edge::Bottom, |(_, e)| e)
}

/// Where the panel's top-left corner goes, all in screen points: against the taskbar's edge of
/// the work area, centred on the icon along it, and kept inside the work area.
pub fn place(icon: Rect, work: Rect, panel: Vec2) -> Pos2 {
    let clamp = |v: f32, lo: f32, hi: f32| if hi < lo { lo } else { v.clamp(lo, hi) };
    let x_along = clamp(
        icon.center().x - panel.x / 2.0,
        work.left() + MARGIN,
        work.right() - panel.x - MARGIN,
    );
    let y_along = clamp(
        icon.center().y - panel.y / 2.0,
        work.top() + MARGIN,
        work.bottom() - panel.y - MARGIN,
    );
    match edge(icon, work) {
        Edge::Bottom => pos2(x_along, (work.bottom() - panel.y - MARGIN).max(work.top())),
        Edge::Top => pos2(x_along, work.top() + MARGIN),
        Edge::Left => pos2(work.left() + MARGIN, y_along),
        Edge::Right => pos2((work.right() - panel.x - MARGIN).max(work.left()), y_along),
    }
}

/// A tray click waiting for the next frame: the icon's rectangle in physical pixels.
static CLICKED: Mutex<Option<Rect>> = Mutex::new(None);
static WAKE: std::sync::OnceLock<crate::ui_wake::UiWake> = std::sync::OnceLock::new();

/// The UI's wake, so a tray click (on the tray's thread) draws a frame.
pub fn set_wake(ctx: &egui::Context) {
    let _ = WAKE.set(crate::ui_wake::UiWake::from_ctx(ctx));
}

/// Draws a frame from another thread (Foxglove paused or resumed from the tray menu, #404).
pub fn wake() {
    if let Some(w) = WAKE.get() {
        w.request_repaint();
    }
}

/// The tray icon was left-clicked: `position` and `size` are its rectangle in physical pixels.
pub fn clicked(position: [f64; 2], size: [f64; 2]) {
    let min = pos2(position[0] as f32, position[1] as f32);
    let rect = Rect::from_min_size(min, egui::vec2(size[0] as f32, size[1] as f32));
    *CLICKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(rect);
    if let Some(w) = WAKE.get() {
        w.request_repaint();
    }
}

/// The tray icon as the last click had it, in screen points: an agent's open (`tray.set_panel`)
/// places the panel there too.
static LAST_ICON: Mutex<Option<Rect>> = Mutex::new(None);

/// An agent's open or close (#618, the local API's `tray.set_panel`), carried out by the next
/// frame like a click. `asked` counts requests and `done` the last one a frame carried out, so
/// the caller sleeps on [`HANDLED`] until its own is done (no polling).
#[derive(Debug, Default)]
struct Requests {
    want: Option<bool>,
    asked: u64,
    done: u64,
}

static REQUESTS: Mutex<Requests> = Mutex::new(Requests {
    want: None,
    asked: 0,
    done: 0,
});
static HANDLED: std::sync::Condvar = std::sync::Condvar::new();

/// Asks the next frame to open (true) or close the panel; returns the request's number.
fn ask(open: bool) -> u64 {
    let mut r = REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    r.want = Some(open);
    r.asked += 1;
    r.asked
}

/// The waiting request, for this frame: what it wants and the number to mark done.
fn take_request() -> Option<(bool, u64)> {
    let mut r = REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    let asked = r.asked;
    r.want.take().map(|want| (want, asked))
}

/// Marks requests up to `n` done (when dropped: after the frame drew the panel or closed it).
struct Done(u64);
impl Drop for Done {
    fn drop(&mut self) {
        let mut r = REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
        r.done = r.done.max(self.0);
        HANDLED.notify_all();
    }
}

/// Sleeps until request `n` was carried out, at most `timeout` (the fallback, when no frame
/// comes). True when it was.
fn wait_done(n: u64, timeout: std::time::Duration) -> bool {
    let r = REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    let (r, _) = HANDLED
        .wait_timeout_while(r, timeout, |r| r.done < n)
        .unwrap_or_else(|e| e.into_inner());
    r.done >= n
}

/// The tray icon an agent's open is placed by: the last click's, else a 24x32 icon just past the
/// work area's bottom-right corner, where the taskbar's tray usually is.
pub fn api_icon(last: Option<Rect>, work: Rect) -> Rect {
    last.unwrap_or_else(|| {
        Rect::from_min_size(
            pos2(work.right() - 96.0, work.bottom() + 8.0),
            egui::vec2(24.0, 32.0),
        )
    })
}

/// The log line for an agent's open or close: what it asked, what the panel was, what it is.
pub fn request_line(want: bool, was_open: bool, open: bool) -> String {
    let word = |o: bool| if o { "open" } else { "closed" };
    format!(
        "Foxglove: tray panel {} → {} (api asked {})",
        word(was_open),
        word(open),
        if want { "open" } else { "close" }
    )
}

/// The local API's `tray.set_panel` (#618): opens or closes the panel as a tray click does
/// (an open first un-minimizes the overlay, #612), and answers once a frame carried it out, or
/// after `timeout` with the panel as it is. Any thread but the UI's.
pub fn set_open(open: bool, timeout: std::time::Duration) -> (bool, Option<[i32; 4]>) {
    let n = ask(open);
    if open {
        super::overlay_restore::request(super::overlay_restore::Trigger::Api);
    }
    wake();
    if !wait_done(n, timeout) {
        eprintln!("Foxglove: tray panel: no overlay frame within {timeout:?} (api)");
    }
    state()
}

/// Whether the panel is open, and where it was last drawn in screen pixels.
pub fn state() -> (bool, Option<[i32; 4]>) {
    let open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    match open.as_ref() {
        Some(o) => (true, o.screen),
        None => (false, None),
    }
}

/// The panel while it's open.
struct Open {
    /// The tray icon, in screen points.
    icon: Rect,
    /// The window had focus since the panel opened (so losing it closes the panel).
    focused: bool,
    draft: Draft,
    /// Where the panel was last drawn, in window points.
    rect: Option<Rect>,
    /// The same in screen pixels (left, top, right, bottom), for the local API.
    screen: Option<[i32; 4]>,
    /// The app just hidden from the knob (#952): its row says so, with Undo, until the panel
    /// closes.
    hidden: Option<JustHidden>,
}

/// An app hidden from the tray panel's Knob row, and what Undo puts back.
#[derive(Clone, Debug, PartialEq)]
struct JustHidden {
    name: String,
    exe: String,
    before: Option<super::knob_hide::Choice>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Draft {
    /// Brightness while its slider is dragged, sent when it's let go.
    pub brightness: Option<u8>,
}

static OPEN: Mutex<Option<Open>> = Mutex::new(None);

/// When the panel last closed because the window lost focus. A click on the tray icon takes
/// the focus first, so a click that lands just after it closed the panel is the same click
/// asking to close it, not to open it again.
static LOST_FOCUS_AT: Mutex<Option<std::time::Instant>> = Mutex::new(None);
const SAME_CLICK: std::time::Duration = std::time::Duration::from_millis(400);

/// Whether the panel is open (the overlay then takes the mouse).
pub fn is_open() -> bool {
    OPEN.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// What the panel shows.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    /// Left and right: how each half is, and in words.
    /// Each part: its short name ("Left", "Keyboard"), tone and words (#559).
    pub halves: Vec<(String, Tone, String)>,
    pub profiles: Vec<String>,
    pub active_profile: Option<String>,
    /// The left half's lights as last read.
    pub lights: Option<RgbHalf>,
    /// The effects the keyboard draws in the chosen colour (RGB_STATE byte 29, #626).
    pub colour_effects: Option<u8>,
    /// The keymap has an RGB key, and nothing is being sent.
    pub lights_ready: bool,
    pub art_name: String,
    pub art_image: Option<Arc<egui::ColorImage>>,
    /// The right screen's badge (ON KEYBOARD, COMES WITH KEYBOARD, SHOWING UNTIL RESTART).
    pub art_badge: Option<super::art_words::Badge>,
    /// The sending strip, the same as the Screens page's (#518).
    pub art_strip: Option<super::art_words::Strip>,
    /// A keyboard with the art relay answers, and no transfer is running.
    pub art_ready: bool,
    /// What the left screen shows, in a few words.
    pub left_name: String,
    /// Foxglove draws the left screen (so Pause means something).
    pub left_driven: bool,
    pub panel_paused: bool,
    /// Foxglove is paused (#404).
    pub paused: bool,
    /// "Update available": v…", when there is one.
    pub update: Option<String>,
    /// The other devices' batteries (#504): name, level, and whether it's low.
    pub devices: Vec<(String, String, bool)>,
    /// The focused keyboard's name, in the title (#801); `None` before any keyboard was found.
    pub keyboard: Option<String>,
    /// The Knob row (#952): only while the knob is on an app, or just after hiding one.
    pub knob: Option<KnobRow>,
    /// "Reset app levels": while Foxglove sets this device's volume, its button and the last
    /// reset's line.
    pub reset: Option<super::knob::TrayReset>,
    /// The Screen glow row (#496): while it runs, with the gate's words while one holds it.
    pub screen: Option<ScreenRow>,
}

/// The tray panel's Screen glow row (#496): on top while Screen glow runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenRow {
    /// Frames are read now (the eye); else `held` says why not.
    pub reading: bool,
    /// What holds it, in the Scenes page's words.
    pub held: Option<String>,
}

/// The row from Screen glow's state: none while it doesn't run.
pub fn screen_row(s: &super::screen_glow::Status, who: Option<&str>) -> Option<ScreenRow> {
    s.on.then(|| ScreenRow {
        reading: s.reading,
        held: s.hold.map(|h| h.words(who)),
    })
}

/// The tray panel's Knob row (#952, `docs/knob-exclude-ux.md`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KnobRow {
    /// The knob is on an app: its name, "<n> of <m> · <level> %", and its program (`None`:
    /// Windows didn't tell it, so it can't be hidden).
    On {
        name: String,
        line: String,
        exe: Option<String>,
        /// On a device Foxglove sets the volume of (#1064): the line's tooltip.
        volume: Option<String>,
    },
    /// "<app> is hidden from the knob." with Undo and Change in Settings.
    Hidden { name: String },
    /// The knob is on master and Foxglove sets this device's volume: master's level, with
    /// Reset app levels.
    Master { master: u8 },
}

pub const HIDE: &str = "Hide from knob";
pub const UNDO: &str = "Undo";
pub const CHANGE_IN_SETTINGS: &str = "Change in Settings";

/// "<n> of <m> · <level> %" (or "muted").
pub fn knob_line(t: &super::knob::TrayLine) -> String {
    let level = if t.muted {
        Some("muted".to_string())
    } else {
        t.level.map(|l| format!("{l} %"))
    };
    let place = t.place.map(|(i, n)| format!("{i} of {n}"));
    [place, level]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The Knob row's tooltip (#1061 addendum): "<app> · <file> · matched by this file", the program
/// Hide from knob stores; `None` when Windows doesn't say which program it is.
pub fn knob_hover(name: &str, exe: Option<&str>) -> Option<String> {
    let file = super::knob_hide::file_name(exe?);
    Some(format!("{name} · {file} · matched by this file"))
}

/// "<app> is hidden from the knob."
pub fn hidden_line(name: &str) -> String {
    format!("{name} is hidden from the knob.")
}

/// The Knob row: the app just hidden wins; else the knob's target; on master, none.
pub fn knob_row(target: Option<&super::knob::TrayLine>, hidden: Option<&str>) -> Option<KnobRow> {
    if let Some(name) = hidden {
        return Some(KnobRow::Hidden { name: name.into() });
    }
    target.map(|t| KnobRow::On {
        name: t.name.clone(),
        line: knob_line(t),
        exe: t.exe.clone(),
        volume: t
            .volume
            .as_ref()
            .map(|v| super::knob_master::tray_hover(&t.name, v)),
    })
}

/// The title's keyboard name at most this wide, so the pause button keeps its room.
const NAME_ROOM: f32 = 150.0;

/// What a click asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Intent {
    Profile(Option<String>),
    Lights(bool),
    Effect(u8),
    Color {
        hue: u16,
        sat: u8,
        brightness: u8,
    },
    PreviousArt,
    NextArt,
    /// "Art…": the settings window on Screens.
    OpenArt,
    /// The strip's button: Cancel or Try again.
    ArtStrip(super::art_words::Button),
    PauseLeftPanel(bool),
    /// Pause (true) or resume Foxglove (#404).
    Pause(bool),
    OpenFoxglove,
    /// "Hide from knob" (#952): the app's name and program.
    HideFromKnob {
        name: String,
        exe: String,
    },
    /// Undo after a hide.
    UndoHide,
    /// "Reset app levels" (UX plan ux/reset-levels), and its Undo (the reset's token).
    ResetLevels,
    UndoReset(u64),
    /// "Change in Settings": the Keyboard page, with its Knob card.
    KnobSettings,
    /// The Screen glow row's Stop (#496): the Scenes page's Stop.
    StopScreenGlow,
}

/// Next to the title while Foxglove is paused.
pub const PAUSED_BADGE: &str = "PAUSED";

/// The header's pause button: its label and what a click asks for.
pub fn pause_button(paused: bool) -> (&'static str, Intent) {
    if paused {
        ("Resume Foxglove", Intent::Pause(false))
    } else {
        ("Pause Foxglove", Intent::Pause(true))
    }
}

/// Paused, the panel's controls that would change the keyboard rest.
pub fn while_paused(mut v: View) -> View {
    if v.paused {
        v.lights_ready = false;
        v.art_ready = false;
    }
    v
}

/// The board's parts in a few words, from the status strip's state: both halves of a split,
/// or the one piece (#559).
pub fn halves(s: &StripState) -> Vec<(String, Tone, String)> {
    let parts = s.parts();
    let named = |i: usize, (tone, text): (Tone, String)| (parts.short(i), tone, text);
    if !s.keyboard {
        return (0..parts.len().min(2))
            .map(|i| named(i, (Tone::Off, "not connected".into())))
            .collect();
    }
    let left = super::shell::left_link(s.usb, s.host_link);
    let mut out = vec![named(0, (Tone::Ok, left))];
    if parts.is_split() {
        let battery = s.right_battery.map(|b| format!("battery {b}%"));
        let right = match (&s.right_build, battery) {
            (Some(Err(_)), _) => (Tone::Warn, "no reply yet".to_string()),
            (None, None) => (Tone::Off, "asking…".to_string()),
            (_, Some(b)) => (Tone::Ok, b),
            (Some(Ok(_)), None) => (Tone::Ok, "linked".to_string()),
        };
        out.push(named(1, right));
    }
    out
}

/// The right screen from the art service's snapshot, read afresh each frame: its name,
/// picture and badge, the strip, and whether ‹ / Next › take a click. Each snapshot change
/// draws a frame (the art service's wake), so the panel follows the keyboard.
pub struct ArtPart {
    pub name: String,
    pub image: Option<Arc<egui::ColorImage>>,
    pub badge: Option<super::art_words::Badge>,
    pub strip: Option<super::art_words::Strip>,
    pub ready: bool,
}

fn art(s: &super::art_service::Snapshot, library: &super::art_library::Library) -> ArtPart {
    let (name, image) = super::art_ui::showing_now(s, library);
    ArtPart {
        name,
        image,
        badge: s
            .status
            .filter(|_| s.connected)
            .and_then(|st| super::art_words::showing_badge(super::art_words::showing(&st))),
        strip: super::art_words::strip(s),
        ready: s.connected && !s.busy,
    }
}

fn view(ctx: &egui::Context, hidden: Option<&str>) -> View {
    let reset = super::knob::tray_reset();
    let (profiles, active_profile) = super::store::cached_profiles();
    let rgb = super::keyboard_settings::rgb_state(ctx);
    let lights = rgb.map(|s| s.left);
    let colour_effects = rgb.and_then(|s| s.colour_effects);
    let lights_ready = super::keyboard_actions::underglow_behavior().is_some()
        && !super::keyboard_settings::invoking();
    let a = match super::art_service::handle() {
        Some(h) => art(&h.snapshot(), &super::art_library::snapshot()),
        None => art(&Default::default(), &Default::default()),
    };
    let (left, _, left_driven) = super::screens_ui::left_now();
    while_paused(View {
        halves: halves(&super::shell::strip_state(ctx)),
        profiles,
        active_profile,
        lights,
        colour_effects,
        lights_ready,
        art_name: a.name,
        art_image: a.image,
        art_badge: a.badge,
        art_strip: a.strip,
        art_ready: a.ready,
        left_name: left.to_string(),
        left_driven,
        panel_paused: super::screens::paused(),
        paused: super::pause::paused(),
        update: super::update::available_version().map(|v| format!("Update available: v{v}")),
        devices: devices(&super::peripherals::list()),
        keyboard: super::keyboard_focus::current().map(|k| k.name),
        knob: knob_row(super::knob::tray_line().as_ref(), hidden).or_else(|| {
            reset
                .as_ref()
                .and_then(|r| r.master)
                .map(|master| KnobRow::Master { master })
        }),
        reset,
        screen: screen_row(
            &super::screen_glow::status(),
            super::lights_owner::yielded_to(),
        ),
    })
}

/// The Devices part's rows (#504): name, level in words, low.
pub fn devices(list: &[super::peripherals::Peripheral]) -> Vec<(String, String, bool)> {
    list.iter()
        .map(|d| {
            (
                d.name.clone(),
                super::peripherals::level_text(d),
                d.percent < super::battery::THRESHOLDS[0] && !d.charging,
            )
        })
        .collect()
}

/// Draws the panel when it's open, opens it on a tray click, and closes it on Esc, a click
/// outside it or the window losing focus. Returns true when "Open Foxglove" was clicked.
pub fn show(ctx: &egui::Context) -> bool {
    set_wake(ctx);
    // The tray reports physical pixels; the window works in points.
    let ppp = ctx
        .input(|i| i.viewport().native_pixels_per_point)
        .unwrap_or_else(|| ctx.pixels_per_point());
    if let Some(icon) = CLICKED.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
        let just_closed = LOST_FOCUS_AT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .is_some_and(|at| at.elapsed() < SAME_CLICK);
        if open.is_some() || just_closed {
            // A second click on the icon closes it, as Windows' own flyouts do.
            *open = None;
            return false;
        }
        let icon = Rect::from_min_max(
            (icon.min.to_vec2() / ppp).to_pos2(),
            (icon.max.to_vec2() / ppp).to_pos2(),
        );
        *LAST_ICON.lock().unwrap_or_else(|e| e.into_inner()) = Some(icon);
        *open = Some(Open {
            icon,
            focused: false,
            draft: Draft::default(),
            rect: None,
            screen: None,
            hidden: None,
        });
        // Focus, so a click elsewhere (or Alt+Tab) closes the panel through the focus event.
        // Without faking input (#618, focus.rs): the tray click gave the app the foreground.
        super::focus::bring_to_front(
            ctx,
            super::overlay_viewport::overlay_viewport_id(),
            super::overlay_restore::hwnd(),
        );
        ctx.request_repaint();
    }
    // The work area the overlay covers, in screen points.
    let work = ctx
        .input(|i| i.viewport().inner_rect)
        .unwrap_or_else(|| ctx.content_rect());
    // An agent's open or close (#618), marked done when this frame ends.
    let _done = take_request().map(|(want, n)| {
        let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
        let was_open = open.is_some();
        if want && !was_open {
            let last = *LAST_ICON.lock().unwrap_or_else(|e| e.into_inner());
            *open = Some(Open {
                icon: api_icon(last, work),
                focused: false,
                draft: Draft::default(),
                rect: None,
                screen: None,
                hidden: None,
            });
            super::focus::bring_to_front(
                ctx,
                super::overlay_viewport::overlay_viewport_id(),
                super::overlay_restore::hwnd(),
            );
        } else if !want {
            *open = None;
        }
        eprintln!("{}", request_line(want, was_open, open.is_some()));
        ctx.request_repaint();
        Done(n)
    });
    let mut guard = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(open) = guard.as_mut() else {
        return false;
    };
    let focused = ctx.input(|i| i.viewport().focused);
    if focused == Some(true) {
        open.focused = true;
    } else if ctx.input(|i| i.pointer.any_pressed()) {
        // #912: the overlay is never activated by a click (WS_EX_NOACTIVATE), so when opening
        // didn't get the foreground, a press on the panel (the only part of the window that
        // takes clicks while it's open) asks for it, for Esc and closing on a click elsewhere.
        super::focus::bring_to_front(
            ctx,
            super::overlay_viewport::overlay_viewport_id(),
            super::overlay_restore::hwnd(),
        );
    }
    let lost_focus = open.focused && focused == Some(false);
    if lost_focus {
        *LOST_FOCUS_AT.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
    }
    if lost_focus || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        *guard = None;
        return false;
    }
    let id = egui::Id::new("foxglove-tray-panel");
    let size = egui::AreaState::load(ctx, id)
        .and_then(|s| s.size)
        .unwrap_or(egui::vec2(WIDTH, 560.0));
    let at = place(open.icon, work, size) - work.min.to_vec2();
    // #504: the controllers' levels stay fresh while the panel is open.
    super::peripherals::visible(ctx);
    let v = view(ctx, open.hidden.as_ref().map(|h| h.name.as_str()));
    let mut intents = Vec::new();
    let response = egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(at)
        .show(ctx, |ui| panel(ui, &v, &mut open.draft, &mut intents))
        .response;
    open.rect = Some(response.rect);
    let [l, t, r, b, _] = region(response.rect.translate(work.min.to_vec2()), ppp);
    open.screen = Some([l, t, r, b]);
    let clicked_outside = ctx.input(|i| i.pointer.any_pressed())
        && ctx
            .input(|i| i.pointer.interact_pos())
            .is_some_and(|p| !response.rect.contains(p));
    // #952: hide and Undo keep their state in the open panel.
    intents.retain(|intent| match intent {
        Intent::HideFromKnob { name, exe } => {
            if let Some(before) = super::knob_hide::hide(exe, name) {
                open.hidden = Some(JustHidden {
                    name: name.clone(),
                    exe: exe.clone(),
                    before,
                });
            }
            ctx.request_repaint();
            false
        }
        Intent::UndoHide => {
            if let Some(h) = open.hidden.take() {
                super::knob_hide::restore(&h.exe, h.before);
            }
            ctx.request_repaint();
            false
        }
        _ => true,
    });
    drop(guard);
    let mut open_settings = false;
    for intent in intents {
        open_settings |= act(ctx, intent);
    }
    if open_settings || clicked_outside {
        *OPEN.lock().unwrap_or_else(|e| e.into_inner()) = None;
        ctx.request_repaint();
    }
    open_settings
}

/// The panel's corner radius, in points.
const CORNER: u8 = 10;

/// While the panel is open and drawn: the part of the overlay window that takes the mouse, in
/// window pixels (see [`region`]).
pub fn hit_region(ctx: &egui::Context) -> Option<[i32; 5]> {
    let rect = OPEN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()?
        .rect?;
    Some(region(rect, ctx.pixels_per_point()))
}

/// A panel rectangle in window points as a window region in pixels: left, top, right, bottom
/// (right and bottom exclusive, rounded outward so no pixel of the panel falls outside) and
/// the corner's diameter.
pub fn region(rect: Rect, ppp: f32) -> [i32; 5] {
    let px = |v: f32| v * ppp;
    [
        px(rect.left()).floor() as i32,
        px(rect.top()).floor() as i32,
        px(rect.right()).ceil() as i32,
        px(rect.bottom()).ceil() as i32,
        (px(f32::from(CORNER)) * 2.0).round() as i32,
    ]
}

/// Carries out a click; true when the settings window should open.
fn act(ctx: &egui::Context, intent: Intent) -> bool {
    use super::keyboard_settings as ks;
    match intent {
        Intent::Profile(name) => {
            if let Err(e) = super::store::set_active(name.as_deref()) {
                eprintln!("Foxglove: can't switch profile: {e}");
            }
        }
        Intent::Lights(on) => {
            ks::set_lights(on, Some(ctx.clone()));
        }
        Intent::Effect(e) => {
            ks::set_effect(e, Some(ctx.clone()));
        }
        Intent::Color {
            hue,
            sat,
            brightness,
        } => {
            ks::set_color(hue, sat, brightness, Some(ctx.clone()));
        }
        Intent::PreviousArt => {
            if let Some(h) = super::art_service::handle() {
                h.previous();
            }
        }
        Intent::NextArt => {
            if let Some(h) = super::art_service::handle() {
                h.next();
            }
        }
        // Art is added and kept on the Screens page; the tray only steps through it (#519).
        Intent::OpenArt => {
            super::shell::set_page(super::shell::Page::Screens);
            return true;
        }
        Intent::ArtStrip(button) => {
            if let Some(h) = super::art_service::handle() {
                match button {
                    super::art_words::Button::Cancel => h.cancel(),
                    super::art_words::Button::TryAgain => {
                        if let Some(r) = h.snapshot().outcome.and_then(|o| o.job.again) {
                            h.again(r);
                        }
                    }
                }
            }
        }
        Intent::PauseLeftPanel(on) => super::screens::set_paused(on),
        Intent::Pause(on) => super::pause::set(on),
        Intent::OpenFoxglove => return true,
        Intent::KnobSettings => {
            super::shell::set_page(super::shell::Page::Keyboard);
            return true;
        }
        Intent::StopScreenGlow => super::scenes_ui::stop_look(),
        // Carried out in `show`, which keeps the Undo.
        Intent::HideFromKnob { .. } | Intent::UndoHide => {}
        Intent::ResetLevels => super::knob::reset_levels(),
        Intent::UndoReset(token) => super::knob::undo_reset(token),
    }
    false
}

/// A part of the panel: a line above it and a small label (not a settings section).
fn part(
    ui: &mut egui::Ui,
    label: &str,
    right: impl FnOnce(&mut egui::Ui),
    add: impl FnOnce(&mut egui::Ui),
) {
    let p = theme::palette(ui);
    let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(line, 0.0, p.line);
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(18, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(theme::caps_label(ui, label));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
            });
            ui.add_space(4.0);
            add(ui);
        });
}

/// Paints the panel; returns what was clicked.
pub fn panel(ui: &mut egui::Ui, v: &View, draft: &mut Draft, out: &mut Vec<Intent>) {
    let p = theme::palette(ui);
    egui::Frame::new()
        .fill(p.ground)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(CornerRadius::same(CORNER))
        .shadow(ui.visuals().popup_shadow)
        .show(ui, |ui| {
            ui.set_width(WIDTH);
            egui::Frame::new().inner_margin(egui::Margin::symmetric(18, 14)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    // #404: paused, the title dims and says so.
                    let title = if v.paused { p.muted } else { p.text_strong };
                    ui.label(RichText::new("FOXGLOVE").font(theme::hud(17.0)).color(title));
                    // #801: the focused keyboard, the one the panel is about.
                    if let Some(name) = &v.keyboard {
                        ui.scope(|ui| {
                            ui.set_max_width(NAME_ROOM);
                            ui.add(egui::Label::new(RichText::new(name).size(14.0).color(if v.paused { p.muted } else { p.text })).truncate())
                                .on_hover_text(format!("{name}. {}", super::focus_ui::TITLE_HOVER));
                        });
                    }
                    if v.paused {
                        ui.label(RichText::new(PAUSED_BADGE).font(theme::hud(13.0)).color(p.warn));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // #404: paused, the button is the selected pill that resumes.
                        let (label, intent) = pause_button(v.paused);
                        if theme::pill(ui, v.paused, label).clicked() {
                            out.push(intent);
                        }
                    });
                });
                if v.paused {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("Paused. Foxglove leaves the keyboard alone: its own lights, {} back to the firmware, no art changes and no layer overlay.", super::screen_roles::the(super::screen_roles::Role::Info)))
                            .color(p.warn),
                    );
                }
                ui.add_space(6.0);
                ui.columns(v.halves.len().max(1), |cols| {
                    for (col, (name, tone, text)) in cols.iter_mut().zip(&v.halves) {
                        half_chip(col, name, *tone, text);
                    }
                });
            });
            // #496: Screen glow first, while it runs.
            if let Some(row) = &v.screen {
                super::page_guard::tile(ui, "tile:screen-glow", "Tray: Screen glow", |ui| screen_glow_row(ui, row, out));
            }
            // #504: the other devices' batteries, only when one reports.
            if !v.devices.is_empty() {
                super::page_guard::tile(ui, "tile:batteries", "Tray: Batteries", |ui| part(ui, "Batteries", |_| {}, |ui| {
                    for (name, level, low) in &v.devices {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(name).color(p.text));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new(level).color(if *low { p.warn } else { p.text_strong }));
                            });
                        });
                    }
                }));
            }
            super::page_guard::tile(ui, "tile:profile", "Tray: Profile", |ui| part(ui, "Profile", |_| {}, |ui| {
                ui.horizontal_wrapped(|ui| theme::pill_group(ui, "Profile", |ui, g| {
                    if g.pill(ui, v.active_profile.is_none(), "Default").clicked() && v.active_profile.is_some() {
                        out.push(Intent::Profile(None));
                    }
                    for name in &v.profiles {
                        let on = v.active_profile.as_deref() == Some(name.as_str());
                        if g.pill(ui, on, name).clicked() && !on {
                            out.push(Intent::Profile(Some(name.clone())));
                        }
                    }
                }));
            }));
            if let Some(row) = &v.knob {
                super::page_guard::tile(ui, "tile:knob", "Tray: Knob", |ui| {
                    knob(ui, row, v.reset.as_ref(), out)
                });
            }
            super::page_guard::tile(ui, "tile:lights", "Tray: Lights", |ui| lights(ui, v, draft, out));
            // The two screens (#519): the left one's line with its pause, the right one's
            // piece with ‹ / Next › through Rotation, Art… to the page, and the strip.
            super::page_guard::tile(ui, "tile:screens", "Tray: Screens", |ui| part(ui, "Screens", |_| {}, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}: {}", super::screen_roles::name(super::screen_roles::Role::Info), v.left_name)).color(p.text));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let text = if v.panel_paused { "Resume" } else { "Pause" };
                        if ui
                            .add_enabled(!v.paused && v.left_driven, egui::Button::new(text).small())
                            .on_hover_text(format!("The keyboard shows its own {} meanwhile", super::parts::lower_first(&super::screen_roles::name(super::screen_roles::Role::Info))))
                            .clicked()
                        {
                            out.push(Intent::PauseLeftPanel(!v.panel_paused));
                        }
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    art_thumb(ui, v.art_image.as_ref());
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&v.art_name).font(theme::hud(15.0)).color(p.text_strong));
                        if let Some(b) = v.art_badge {
                            super::art_ui::badge_ui(ui, b);
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add_enabled_ui(v.art_ready, |ui| {
                                if ui.button("‹").on_hover_text("The keyboard's piece before").clicked() {
                                    out.push(Intent::PreviousArt);
                                }
                                if ui.button("Next ›").on_hover_text("The keyboard's next piece").clicked() {
                                    out.push(Intent::NextArt);
                                }
                            });
                            if ui.button("Art…").on_hover_text("Opens Screens: add, keep and remove art").clicked() {
                                out.push(Intent::OpenArt);
                            }
                        });
                    });
                });
                if let Some(strip) = &v.art_strip {
                    ui.add_space(6.0);
                    if let Some(b) = super::art_ui::strip_ui(ui, strip) {
                        out.push(Intent::ArtStrip(b));
                    }
                }
            }));
            let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
            ui.painter().rect_filled(line, 0.0, p.line);
            egui::Frame::new().fill(p.well).inner_margin(egui::Margin::symmetric(18, 12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let open = ui.add(egui::Button::new(RichText::new("Open Foxglove →").color(p.accent)).frame(false));
                    if open.clicked() {
                        out.push(Intent::OpenFoxglove);
                    }
                    if let Some(u) = &v.update {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(u).small().color(p.muted));
                        });
                    }
                });
            });
        });
}

/// The eye (#496): an almond with its pupil, in `c`; its shape, not its colour, says it.
pub fn eye(painter: &egui::Painter, centre: egui::Pos2, width: f32, c: Color32) {
    let (w, h) = (width / 2.0, width * 0.28);
    let n = 16;
    let mut points = Vec::with_capacity(2 * n);
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let x = -w + 2.0 * w * t;
        points.push(centre + egui::vec2(x, -h * (1.0 - (x / w).powi(2))));
    }
    for i in 1..n {
        let t = i as f32 / n as f32;
        let x = w - 2.0 * w * t;
        points.push(centre + egui::vec2(x, h * (1.0 - (x / w).powi(2))));
    }
    painter.add(egui::Shape::closed_line(points, Stroke::new(1.5, c)));
    painter.circle_filled(centre, h * 0.7, c);
}

/// The Screen glow row (#496): the eye, "Reading your screen for the lights" (or the gate's
/// words while one holds it) and Stop.
fn screen_glow_row(ui: &mut egui::Ui, row: &ScreenRow, out: &mut Vec<Intent>) {
    let p = theme::palette(ui);
    part(
        ui,
        super::screen_glow::NAME,
        |ui| {
            let stop = ui
                .button(super::screen_glow::TRAY_STOP)
                .on_hover_text("Stop Screen glow and give the lights their colours back");
            stop.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    true,
                    super::screen_glow::TRAY_ROW_SPOKEN,
                )
            });
            if stop.clicked() {
                out.push(Intent::StopScreenGlow);
            }
        },
        |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(20.0, 14.0), Sense::hover());
                let tint = if row.reading { p.accent } else { p.muted };
                if row.reading {
                    eye(ui.painter(), rect.center(), 18.0, tint);
                }
                let (text, colour) = match &row.held {
                    Some(words) => (words.as_str(), p.warn),
                    None => (super::screen_glow::TRAY_ROW_LINE, p.text),
                };
                ui.add(egui::Label::new(RichText::new(text).color(colour)).wrap());
            });
        },
    );
}

/// The Knob row (#952): the knob's app with Hide from knob, or the line after hiding it.
fn knob(
    ui: &mut egui::Ui,
    row: &KnobRow,
    reset: Option<&super::knob::TrayReset>,
    out: &mut Vec<Intent>,
) {
    let p = theme::palette(ui);
    part(
        ui,
        "Knob",
        |_| {},
        |ui| match row {
            KnobRow::On {
                name,
                line,
                exe,
                volume,
            } => {
                ui.horizontal(|ui| {
                    super::app_icon::show(ui, exe.as_deref());
                    ui.vertical(|ui| {
                        let label = ui.label(RichText::new(name).color(p.text_strong));
                        if let Some(hover) = knob_hover(name, exe.as_deref()) {
                            label.on_hover_text(hover);
                        }
                        let line = ui.label(RichText::new(line).small().color(p.muted));
                        if let Some(hover) = volume {
                            line.on_hover_text(hover);
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let hide = ui
                            .add_enabled(exe.is_some(), egui::Button::new(HIDE))
                            .on_hover_text("The knob skips this app from now on")
                            .on_disabled_hover_text("Windows doesn't say which program this is");
                        if hide.clicked() {
                            if let Some(exe) = exe {
                                out.push(Intent::HideFromKnob {
                                    name: name.clone(),
                                    exe: exe.clone(),
                                });
                            }
                        }
                    });
                });
                reset_block(ui, reset, out);
            }
            KnobRow::Master { master } => {
                ui.label(RichText::new(super::knob_master::MASTER_TITLE).color(p.text_strong));
                ui.label(
                    RichText::new(super::knob_master::tray_master_line(*master))
                        .small()
                        .color(p.muted),
                );
                reset_block(ui, reset, out);
            }
            KnobRow::Hidden { name } => {
                ui.label(RichText::new(hidden_line(name)).color(p.text));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button(UNDO).clicked() {
                        out.push(Intent::UndoHide);
                    }
                    let settings = ui.add(
                        egui::Button::new(RichText::new(CHANGE_IN_SETTINGS).color(p.accent))
                            .frame(false),
                    );
                    if settings.clicked() {
                        out.push(Intent::KnobSettings);
                    }
                });
            }
        },
    );
}

/// "Reset app levels" under the Knob row: the last reset's line with Undo, then the button.
/// Only while Foxglove sets this device's volume.
fn reset_block(ui: &mut egui::Ui, reset: Option<&super::knob::TrayReset>, out: &mut Vec<Intent>) {
    let Some(r) = reset.filter(|r| r.master.is_some()) else {
        return;
    };
    let p = theme::palette(ui);
    ui.add_space(6.0);
    if r.put_back {
        ui.label(RichText::new(super::knob_master::UNDONE).color(p.text));
    } else if let Some((words, token)) = &r.done {
        ui.label(RichText::new(words).color(p.text));
        ui.add_space(4.0);
        if ui.button(UNDO).clicked() {
            out.push(Intent::UndoReset(*token));
        }
    } else if let Some(words) = &r.finished {
        ui.label(RichText::new(words).color(p.text));
    }
    ui.add_space(4.0);
    if ui
        .button(super::knob_master::RESET_BUTTON)
        .on_hover_text(super::knob_master::RESET_HOVER)
        .clicked()
    {
        out.push(Intent::ResetLevels);
    }
}

fn half_chip(ui: &mut egui::Ui, name: &str, tone: Tone, text: &str) {
    let p = theme::palette(ui);
    theme::card(ui)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), Sense::hover());
                let color = match tone {
                    Tone::Ok => p.ok,
                    Tone::Warn => p.warn,
                    Tone::Off => p.muted,
                };
                ui.painter().circle_filled(dot.center(), 4.0, color);
                ui.label(RichText::new(name).strong().color(p.text_strong));
            });
            ui.label(text);
        });
}

fn lights(ui: &mut egui::Ui, v: &View, draft: &mut Draft, out: &mut Vec<Intent>) {
    let left = v.lights;
    let mut switched = None;
    part(
        ui,
        "Lights",
        |ui| {
            let mut on = left.is_some_and(|l| l.on);
            if ui
                .add_enabled(
                    v.lights_ready && left.is_some(),
                    egui::Checkbox::new(&mut on, "On"),
                )
                .changed()
            {
                switched = Some(on);
            }
        },
        |ui| {
            // #496: the scene drives the lights now; the keyboard's own effect and colour (what
            // it falls back to) would read as a contradiction under it.
            if v.screen.is_some() {
                ui.label(
                    RichText::new(super::screen_glow::LIGHTS_SCENE).color(theme::palette(ui).text),
                );
                return;
            }
            let Some(l) = left else {
                ui.weak("The lights show here once the keyboard reports them.");
                return;
            };
            ui.add_enabled_ui(v.lights_ready, |ui| {
                ui.horizontal_wrapped(|ui| {
                    theme::pill_group(ui, "Effect", |ui, g| {
                        for (i, name) in (0u8..).zip(super::lights_page::EFFECTS) {
                            if g.pill(ui, l.effect == i, name).clicked() && l.effect != i {
                                out.push(Intent::Effect(i));
                            }
                        }
                    })
                });
                ui.add_space(4.0);
                // What the keyboard shows decides the controls (#670).
                let rainbow = super::effect_controls::underglow_as(l.effect, v.colour_effects)
                    .is_some_and(super::lights_page::KeyboardEffect::rainbow);
                if rainbow {
                    let w = ui.available_width().min(200.0);
                    super::effect_controls::rainbow(ui, egui::vec2(w, 14.0));
                }
                ui.horizontal(|ui| {
                    if rainbow {
                        return;
                    }
                    ui.spacing_mut().item_spacing.x = 10.0;
                    for (name, rgb) in super::lights_page::SWATCHES {
                        let selected = super::lights_page::is_swatch((l.hue, l.sat), rgb);
                        let color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                        if super::theme::named_choice(
                            ui.unique_id(),
                            super::lights_page::swatch(ui, color, selected),
                            name,
                            selected,
                        )
                        .on_hover_text(name)
                        .clicked()
                            && !selected
                        {
                            let (hue, sat) = super::accent::hue_sat(rgb[0], rgb[1], rgb[2]);
                            out.push(Intent::Color {
                                hue,
                                sat,
                                brightness: l.brightness,
                            });
                        }
                    }
                });
                ui.add_space(4.0);
                ui.label(theme::caps_label(ui, "Brightness"));
                let mut b = draft.brightness.unwrap_or(l.brightness);
                ui.spacing_mut().slider_width = ui.available_width();
                let r = ui.add(egui::Slider::new(&mut b, 0..=100).show_value(false));
                if r.changed() {
                    draft.brightness = Some(b);
                }
                // Sent when the drag ends (or on a key press), not on every step.
                if r.drag_stopped() || (r.changed() && !r.dragged()) {
                    draft.brightness = None;
                    if b != l.brightness {
                        out.push(Intent::Color {
                            hue: l.hue,
                            sat: l.sat,
                            brightness: b,
                        });
                    }
                }
            });
        },
    );
    if let Some(on) = switched {
        out.push(Intent::Lights(on));
    }
}

/// The art playing on the right, drawn in the screen's two tones; a dark box when unknown.
fn art_thumb(ui: &mut egui::Ui, image: Option<&Arc<egui::ColorImage>>) {
    let p = theme::palette(ui);
    let size = egui::vec2(54.0, 112.0);
    match image {
        Some(stored) => {
            // Made once per picture, not every frame, and kept with the picture itself (so a
            // freed picture's address can't pass for a new one) in this context's data (so
            // another context never draws its texture id).
            type Cached = (Arc<egui::ColorImage>, egui::TextureHandle);
            let id = egui::Id::new("foxglove-tray-art");
            let cached = ui.ctx().data(|d| d.get_temp::<Cached>(id));
            let t = match cached {
                Some((k, t)) if Arc::ptr_eq(&k, stored) => t,
                _ => {
                    let half = super::art_ui::thumbnail(stored, true);
                    let t = ui.ctx().load_texture(
                        "foxglove-tray-art",
                        half,
                        egui::TextureOptions::NEAREST,
                    );
                    ui.ctx()
                        .data_mut(|d| d.insert_temp::<Cached>(id, (stored.clone(), t.clone())));
                    t
                }
            };
            ui.add(egui::Image::new((t.id(), t.size_vec2())).corner_radius(3));
        }
        None => {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.painter().rect(
                rect,
                CornerRadius::same(3),
                Color32::from_rgb(0x0b, 0x0d, 0x0c),
                Stroke::new(1.0, p.control_line),
                egui::StrokeKind::Inside,
            );
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), egui::vec2(w, h))
    }

    /// A 1920x1080 screen whose work area leaves a 48-point taskbar on one edge.
    fn screen(edge: Edge) -> Rect {
        match edge {
            Edge::Bottom => r(0.0, 0.0, 1920.0, 1032.0),
            Edge::Top => r(0.0, 48.0, 1920.0, 1032.0),
            Edge::Left => r(48.0, 0.0, 1872.0, 1080.0),
            Edge::Right => r(0.0, 0.0, 1872.0, 1080.0),
        }
    }

    const PANEL: Vec2 = egui::vec2(400.0, 600.0);

    #[test]
    fn the_panel_opens_against_the_taskbar_next_to_the_icon() {
        // Bottom: the icon near the right end of the taskbar; the panel above it, kept on screen.
        let work = screen(Edge::Bottom);
        let icon = r(1700.0, 1040.0, 24.0, 32.0);
        assert_eq!(edge(icon, work), Edge::Bottom);
        let at = place(icon, work, PANEL);
        assert_eq!(at, pos2(1920.0 - 400.0 - MARGIN, 1032.0 - 600.0 - MARGIN));
        // In the middle of the taskbar it centres on the icon.
        let at = place(r(900.0, 1040.0, 24.0, 32.0), work, PANEL);
        assert_eq!(at.x, 912.0 - 200.0);

        let work = screen(Edge::Top);
        let icon = r(1700.0, 8.0, 24.0, 32.0);
        assert_eq!(edge(icon, work), Edge::Top);
        assert_eq!(
            place(icon, work, PANEL),
            pos2(1920.0 - 400.0 - MARGIN, 48.0 + MARGIN)
        );

        let work = screen(Edge::Left);
        let icon = r(12.0, 1000.0, 24.0, 24.0);
        assert_eq!(edge(icon, work), Edge::Left);
        assert_eq!(
            place(icon, work, PANEL),
            pos2(48.0 + MARGIN, 1080.0 - 600.0 - MARGIN)
        );

        let work = screen(Edge::Right);
        let icon = r(1884.0, 300.0, 24.0, 24.0);
        assert_eq!(edge(icon, work), Edge::Right);
        assert_eq!(
            place(icon, work, PANEL),
            pos2(1872.0 - 400.0 - MARGIN, 312.0 - 300.0)
        );
    }

    #[test]
    fn a_hidden_taskbar_or_a_tiny_screen_still_fits() {
        // An auto-hiding taskbar: the icon lies inside the work area, near its bottom.
        let work = r(0.0, 0.0, 1920.0, 1080.0);
        let icon = r(1700.0, 1050.0, 24.0, 24.0);
        assert_eq!(edge(icon, work), Edge::Bottom);
        let at = place(icon, work, PANEL);
        assert!(Rect::from_min_size(at, PANEL).max.y <= work.bottom());
        // A work area smaller than the panel: pinned to its top-left, never off the top.
        let small = r(0.0, 0.0, 300.0, 400.0);
        let at = place(r(280.0, 410.0, 16.0, 16.0), small, PANEL);
        assert!(at.y >= small.top() && at.x >= small.left(), "{at:?}");
    }

    /// #618: an agent's open goes by the last click's icon, else next to the work area's
    /// bottom-right corner, so the panel opens against the taskbar like a click's.
    #[test]
    fn an_agent_open_is_placed_by_the_last_icon_or_the_tray_corner() {
        let work = screen(Edge::Bottom);
        let clicked = r(900.0, 1040.0, 24.0, 32.0);
        assert_eq!(api_icon(Some(clicked), work), clicked);
        let icon = api_icon(None, work);
        assert_eq!(edge(icon, work), Edge::Bottom);
        let at = place(icon, work, PANEL);
        assert!(Rect::from_min_size(at, PANEL).max.x <= work.right());
        assert_eq!(at, pos2(1920.0 - 400.0 - MARGIN, 1032.0 - 600.0 - MARGIN));
    }

    /// #618: an agent's open or close is carried out by the next frame and answered then; the
    /// latest ask wins, and a wait without a frame ends at its timeout.
    #[test]
    fn an_agent_request_is_answered_once_a_frame_carries_it_out() {
        use std::time::Duration;
        let _ = take_request();
        let first = ask(true);
        let second = ask(false);
        assert_eq!(second, first + 1);
        assert!(
            !wait_done(second, Duration::from_millis(20)),
            "no frame yet"
        );
        let waiter = std::thread::spawn(move || wait_done(second, Duration::from_secs(10)));
        let (want, n) = take_request().unwrap();
        assert_eq!((want, n), (false, second), "the latest ask wins");
        assert_eq!(take_request(), None, "taken once");
        drop(Done(n));
        assert!(
            waiter.join().unwrap(),
            "woken by the frame, not the timeout"
        );
        assert!(wait_done(first, Duration::ZERO));
    }

    #[test]
    fn an_agent_request_logs_one_line() {
        assert_eq!(
            request_line(true, false, true),
            "Foxglove: tray panel closed → open (api asked open)"
        );
        assert_eq!(
            request_line(false, true, false),
            "Foxglove: tray panel open → closed (api asked close)"
        );
        assert_eq!(
            request_line(true, true, true),
            "Foxglove: tray panel open → open (api asked open)"
        );
    }

    #[test]
    fn the_pause_button_pauses_and_resumes() {
        assert_eq!(pause_button(false), ("Pause Foxglove", Intent::Pause(true)));
        assert_eq!(
            pause_button(true),
            ("Resume Foxglove", Intent::Pause(false))
        );
    }

    /// The right art part names what the snapshot says plays now: after Next (a new status)
    /// it names the new set, not the one the panel opened with.
    #[test]
    fn the_art_part_follows_the_art_snapshot() {
        use foxglove_link::protocol::ArtStatus;
        let status = |set| ArtStatus {
            link: 2,
            right_state: 0,
            right_set: set,
            right_set_count: 12,
            ..ArtStatus::default()
        };
        let mut s = crate::foxglove::art_service::Snapshot {
            connected: true,
            status: Some(status(1)),
            ..Default::default()
        };
        let none = crate::foxglove::art_library::Library::default();
        let before = art(&s, &none).name;
        s.status = Some(status(4));
        let after = art(&s, &none);
        assert_ne!(before, after.name);
        assert_eq!(after.name, crate::foxglove::art_pieces::showing_name(&s));
        assert_eq!(
            after.badge,
            Some(crate::foxglove::art_words::Badge::ComesWithKeyboard)
        );
        s.busy = true;
        s.job = Some(crate::foxglove::art_service::Job {
            kind: crate::foxglove::art_service::JobKind::Show,
            name: "Bandit gem".into(),
            quiet: false,
            again: None,
        });
        let sending = art(&s, &none);
        assert!(!sending.ready, "no clicks while the art is being sent");
        assert_eq!(
            sending.strip,
            crate::foxglove::art_words::strip(&s),
            "the tray's strip is the page's strip"
        );
        assert_eq!(sending.strip.unwrap().text, "Showing Bandit gem…");
        s.connected = false;
        assert_eq!(art(&s, &none).name, "…");
    }

    #[test]
    fn paused_the_lights_and_art_rest() {
        let v = while_paused(sample());
        assert!(v.lights_ready && v.art_ready, "not paused: as they were");
        let v = while_paused(View {
            paused: true,
            ..sample()
        });
        assert!(!v.lights_ready && !v.art_ready);
        assert_eq!(v.profiles, sample().profiles, "profiles stay");
    }

    #[test]
    fn the_hit_region_covers_the_panel_in_pixels() {
        // 100 %: the panel's own rectangle; the corner is the radius doubled.
        assert_eq!(
            region(r(1508.0, 420.0, 400.0, 600.0), 1.0),
            [1508, 420, 1908, 1020, 20]
        );
        // 150 %: points become pixels, rounded outward.
        assert_eq!(
            region(r(10.3, 20.6, 400.0, 600.0), 1.5),
            [15, 30, 616, 931, 30]
        );
        // 125 % with a fractional size: the right and bottom edges round up.
        let [l, t, rgt, b, c] = region(r(0.0, 0.0, 400.4, 559.9), 1.25);
        assert_eq!((l, t, rgt, b, c), (0, 0, 501, 700, 25));
    }

    #[test]
    fn no_hit_region_while_the_panel_is_closed() {
        let ctx = egui::Context::default();
        assert_eq!(hit_region(&ctx), None);
    }

    #[test]
    fn halves_in_a_few_words() {
        let corne = crate::foxglove::fixtures::users_desk::board().parts();
        let words = |s: &StripState| -> Vec<(Tone, String)> {
            halves(s).into_iter().map(|(_, t, w)| (t, w)).collect()
        };
        let none = StripState {
            parts: corne.clone(),
            ..Default::default()
        };
        assert_eq!(
            halves(&none).into_iter().map(|h| h.2).collect::<Vec<_>>(),
            ["not connected", "not connected"]
        );
        let s = StripState {
            keyboard: true,
            usb: Some(true),
            right_battery: Some(61),
            right_build: Some(Ok("x".into())),
            parts: corne.clone(),
            ..Default::default()
        };
        assert_eq!(
            words(&s),
            [
                (Tone::Ok, "on USB".to_string()),
                (Tone::Ok, "battery 61%".to_string())
            ]
        );
        assert_eq!(halves(&s)[1].0, "Right");
        let s = StripState {
            keyboard: true,
            usb: Some(false),
            right_build: Some(Err("no reply".into())),
            parts: corne,
            ..Default::default()
        };
        assert_eq!(
            words(&s),
            [
                (Tone::Ok, "on Bluetooth".to_string()),
                (Tone::Warn, "no reply yet".to_string())
            ]
        );
        // #559: a one-piece board is the keyboard alone.
        let plank = StripState {
            keyboard: true,
            usb: Some(true),
            right_build: Some(Err("no right half".into())),
            parts: crate::foxglove::fixtures::second_desk::board().parts(),
            ..Default::default()
        };
        assert_eq!(
            halves(&plank),
            [("Keyboard".to_string(), Tone::Ok, "on USB".to_string())]
        );
    }

    /// The previews' panel: both halves seen, two profiles, the lights on, art playing.
    pub fn sample() -> View {
        let (snapshot, library) = super::super::art_ui::tests::sample();
        let a = art(&snapshot, &library);
        View {
            halves: vec![
                ("Left".into(), Tone::Ok, "on USB".into()),
                ("Right".into(), Tone::Ok, "battery 61%".into()),
            ],
            profiles: vec!["Work".into(), "Game".into()],
            active_profile: None,
            lights: Some(RgbHalf {
                on: true,
                hue: 26,
                sat: 76,
                brightness: 80,
                effect: 0,
                speed: 3,
            }),
            colour_effects: None,
            lights_ready: true,
            art_name: a.name,
            art_image: a.image,
            art_badge: a.badge,
            art_strip: None,
            art_ready: true,
            left_name: "Clock, media and hints".into(),
            left_driven: true,
            panel_paused: false,
            paused: false,
            update: Some("Update available: v0.2.1".into()),
            devices: devices(&super::super::peripherals::tests::sample()),
            keyboard: Some("Eyelash Corne".into()),
            knob: None,
            reset: None,
            screen: None,
        }
    }

    /// #496: the row shows while Screen glow runs, with the gate's words while one holds it.
    #[test]
    fn the_screen_glow_row_follows_screen_glow() {
        use crate::foxglove::screen_glow::{preview_status, Hold, Status};
        assert_eq!(screen_row(&Status::default(), None), None);
        assert_eq!(
            screen_row(&preview_status(true, None), None),
            Some(ScreenRow {
                reading: true,
                held: None
            })
        );
        assert_eq!(
            screen_row(&preview_status(false, Some(Hold::Game)), None),
            Some(ScreenRow {
                reading: false,
                held: Some("Paused while a game is full screen".into())
            })
        );
        assert_eq!(
            screen_row(
                &preview_status(false, Some(Hold::Yielded)),
                Some("Windows Dynamic Lighting")
            )
            .and_then(|r| r.held),
            Some("Paused for Windows Dynamic Lighting".into())
        );
    }

    #[test]
    fn the_knob_row_follows_the_knob_and_the_hide() {
        use super::super::knob::TrayLine;
        let t = TrayLine {
            name: "Player".into(),
            exe: Some(r"C:\Apps\Player.exe".into()),
            place: Some((1, 3)),
            level: Some(40),
            muted: false,
            volume: None,
        };
        // On master: no row.
        assert_eq!(knob_row(None, None), None);
        assert_eq!(
            knob_row(Some(&t), None),
            Some(KnobRow::On {
                name: "Player".into(),
                line: "1 of 3 · 40 %".into(),
                exe: t.exe.clone(),
                volume: None,
            })
        );
        // On a device Foxglove sets the volume of (#1064): the line's tooltip.
        let handled = TrayLine {
            volume: Some(foxglove_panel::master::AppVolume::Scaled {
                own: 84,
                applied: 29,
                master: 35,
            }),
            ..t.clone()
        };
        assert!(matches!(
            knob_row(Some(&handled), None),
            Some(KnobRow::On { volume: Some(v), .. })
                if v == "Player 84 % · Volume mixer shows 29 % with master at 35 %."
        ));
        assert_eq!(
            knob_line(&TrayLine {
                muted: true,
                ..t.clone()
            }),
            "1 of 3 · muted"
        );
        assert_eq!(
            knob_line(&TrayLine {
                place: None,
                ..t.clone()
            }),
            "40 %"
        );
        // Just hidden: the row says so (the knob already moved on), until the panel closes.
        assert_eq!(
            knob_row(Some(&t), Some("Vendor")),
            Some(KnobRow::Hidden {
                name: "Vendor".into()
            })
        );
        assert_eq!(hidden_line("Vendor"), "Vendor is hidden from the knob.");
        // The tooltip names the program Hide from knob stores (#1061 addendum).
        let hover = knob_hover("Player", t.exe.as_deref()).unwrap();
        assert_eq!(hover, "Player · Player.exe · matched by this file");
        assert_eq!(knob_hover("Player", None), None);
        // No session id, pid, "session", "mirror", "loopback" or "helper" in what the row draws.
        for s in [
            HIDE,
            UNDO,
            CHANGE_IN_SETTINGS,
            &hidden_line("Vendor"),
            &knob_line(&t),
            &hover,
        ] {
            let l = s.to_lowercase();
            for word in ["session", "mirror", "loopback", "helper"] {
                assert!(!l.contains(word), "{s}");
            }
            assert!(!s.contains("pid"));
        }
    }
}
