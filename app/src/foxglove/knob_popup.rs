//! The knob's popup (#719, option A "Flyout twin", the user's pick): a card in the place, size
//! and look of Windows' volume flyout (bottom centre of the display's work area, just above the
//! taskbar), with the app's icon, name, level and its place in the cycle.
//!
//! - It lives in a window of its own (#1655 PR 2, the popup kit, `popup_window.rs`): a small
//!   always-on-top tool window the size of the card, made when the card is first shown and gone
//!   with it (no window exists while no card shows). It is click-through and never activates, so
//!   it takes no focus and no clicks, and it is not shown at all while an exclusive (D3D)
//!   full-screen game runs, while the PC is away or Foxglove is paused (the event is dropped,
//!   not queued). Its place is the chosen display's work area, as before. Where the host has no
//!   native windows (Wayland, which draws every viewport inside its one surface) the card is
//!   drawn on the overlay as it was.
//! - On master, while Foxglove holds master volume (#855, firmware with D7 16), the turns and a
//!   double click come to Foxglove: it sets master's level and mute and shows this card for
//!   master (Windows shows no flyout: no volume keys went). On firmware without it Foxglove
//!   draws no second popup: Windows' own flyout shows (the knob sends the volume keys), and while
//!   Foxglove holds the knob a small "Knob · Master" tab sits on top of it, on the display
//!   Windows shows its flyout on (the main one).
//! - Timing, as the storyboard has it: a click 2 s; a turn keeps the card up until 1.5 s after
//!   the last detent; master (past the last app, or a hold) 2 s; mute 2 s; "<app> stopped ·
//!   knob: master" 3 s; the tab 2 s after master's level last changed.
//!
//! Polling: none. Start: [`show`] (the knob service, on a knob event or a session/master
//! change). Stop: the card's own deadline, one `request_repaint_after` for it; the first frames
//! of a new window each ask for the next one until it is on screen.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect};

use super::popup_window::{self, Backend, Gate, Kind, Native, Popup, Spec};
use crate::monitors::Monitor;

/// What the card says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Card {
    /// The knob is on an app: its name, place in the cycle (1-based, of how many), level, mute.
    App {
        name: String,
        place: Option<(usize, usize)>,
        level: Option<u8>,
        muted: bool,
    },
    /// Master: back to it (past the last app, or a hold), with why; or a turn or a double click
    /// on it while Foxglove holds master volume (#855; no note). Windows' level, and its mute.
    Master {
        level: Option<u8>,
        note: &'static str,
        muted: bool,
    },
    /// The target's sound ended; the knob is on master again.
    Stopped { name: String },
    /// The target was hidden from the knob (#952): "<app> hidden" / "knob: <next> · n of m" or
    /// "knob: master".
    Hidden { name: String, note: String },
    /// On master while Foxglove holds the knob: the tab over Windows' own flyout.
    MasterTab,
    /// On a device Foxglove sets the volume of (#1064): Windows' flyout or the volume keys moved
    /// master. Master's card, directly above Windows' flyout; on the first such change of a run
    /// a third row says why Windows' slider goes back ("Windows' slider goes back to 100 % on
    /// this device.").
    Outside {
        level: Option<u8>,
        muted: bool,
        first: bool,
    },
    /// The first hold on master while Foxglove sets the device's volume: master's card with a
    /// third row asking for a second hold (3 s).
    ResetAsk { level: Option<u8> },
    /// "App levels reset" and its second line (done, master muted, some failed).
    Reset { title: String, note: String },
}

impl Card {
    /// The log's words for it.
    pub fn words(&self) -> String {
        match self {
            Card::App {
                name,
                place,
                level,
                muted,
            } => {
                let mut s = name.clone();
                if let Some((i, n)) = place {
                    s.push_str(&format!(" {i} of {n}"));
                }
                if *muted {
                    s.push_str(" muted");
                } else if let Some(l) = level {
                    s.push_str(&format!(" {l} %"));
                }
                s
            }
            Card::Master { muted: true, .. } => "Master volume muted".into(),
            Card::Master {
                note: "",
                level: Some(l),
                ..
            } => format!("Master volume {l} %"),
            Card::Master { note, .. } => format!("Master volume ({note})"),
            Card::Stopped { name } => format!("{name} stopped · knob: master"),
            Card::Hidden { name, note } => format!("{name} hidden · {note}"),
            Card::MasterTab => "Knob · Master tab".into(),
            Card::ResetAsk { level } => format!(
                "Master volume {} % ({})",
                level.unwrap_or(0),
                super::knob_master::RESET_ASK
            ),
            Card::Reset { title, note } => format!("{title} · {note}"),
            Card::Outside { muted: true, .. } => "Master volume muted (above the flyout)".into(),
            Card::Outside { level, first, .. } => format!(
                "Master volume {} % (above the flyout{})",
                level.unwrap_or(0),
                if *first { ", with the slider row" } else { "" }
            ),
        }
    }
}

/// How long each card shows.
pub const CLICK: Duration = Duration::from_millis(2000);
pub const TURN: Duration = Duration::from_millis(1500);
pub const MASTER: Duration = Duration::from_millis(2000);
pub const MUTE: Duration = Duration::from_millis(2000);
pub const STOPPED: Duration = Duration::from_millis(3000);
pub const TAB: Duration = Duration::from_millis(2000);
/// The first hold's card and the window for the second hold; the done card.
pub const RESET_ASK: Duration = Duration::from_millis(3000);
pub const RESET_DONE: Duration = Duration::from_millis(3000);

struct Shown {
    card: Card,
    until: Instant,
    /// The time [`show`] was asked for, until the log has said what became of it.
    owed: Option<Duration>,
}

/// The card on screen and its deadline.
#[derive(Default)]
struct Slot(Option<Shown>);

impl Slot {
    /// Puts `card` up until `until`; the same card keeps a later deadline (turning keeps it up).
    fn put(&mut self, card: Card, until: Instant) {
        let until = match &self.0 {
            Some(s) if s.card == card => s.until.max(until),
            _ => until,
        };
        self.0 = Some(Shown {
            card,
            until,
            owed: None,
        });
    }

    /// The card just put up still has to be reported, as shown for `time` or as failed.
    fn owe(&mut self, time: Duration) {
        if let Some(s) = &mut self.0 {
            s.owed = Some(time);
        }
    }

    /// What became of `card`, once per [`show`]: the log's line. `None` when nothing is owed
    /// (or another card has taken its place).
    fn report(&mut self, card: &Card, on_screen: bool) -> Option<String> {
        let s = self.0.as_mut().filter(|s| s.card == *card)?;
        let time = s.owed.take()?;
        let words = card.words();
        Some(if on_screen {
            format!(
                "Foxglove: knob popup shown: {words} ({:.1} s)",
                time.as_secs_f32()
            )
        } else {
            format!("Foxglove: knob popup failed, nothing on screen: {words}")
        })
    }

    /// The card showing at `now`, if any (it goes once its time is up).
    fn current(&mut self, now: Instant) -> Option<(Card, Instant)> {
        match &self.0 {
            Some(s) if s.until > now => Some((s.card.clone(), s.until)),
            Some(_) => {
                self.0 = None;
                None
            }
            None => None,
        }
    }
}

static SHOWN: Mutex<Slot> = Mutex::new(Slot(None));
static WAKE: std::sync::OnceLock<crate::ui_wake::UiWake> = std::sync::OnceLock::new();

/// What is read once per show event (never polled): the PC away, Foxglove paused, an exclusive
/// full-screen game running (#1655 D4a).
pub(crate) fn gate_now() -> Gate {
    Gate {
        away: super::away::away(),
        paused: super::pause::paused(),
        exclusive_fullscreen: super::notify_windows::exclusive_fullscreen(),
    }
}

/// Puts `card` up unless the gate drops the event; says why when it does.
fn offer(
    slot: &mut Slot,
    card: Card,
    until: Instant,
    gate: Gate,
) -> Result<(), popup_window::Refusal> {
    match popup_window::refusal(Kind::KnobCard, gate) {
        Some(why) => Err(why),
        None => {
            slot.put(card, until);
            Ok(())
        }
    }
}

/// Shows `card` for `time` from now (a later deadline of the same card is kept: turning keeps
/// it up). Any thread; draws a frame. The log and the health view say it was shown only once it
/// is on screen ([`draw`]). Dropped, not queued, while the PC is away, Foxglove is paused or an
/// exclusive full-screen game runs.
pub fn show(card: Card, time: Duration) {
    let until = Instant::now() + time;
    let words = card.words();
    let gate = gate_now();
    let offered = {
        let mut slot = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
        offer(&mut slot, card, until, gate).map(|()| slot.owe(time))
    };
    if let Err(why) = offered {
        eprintln!("Foxglove: knob popup not shown ({why:?}): {words}");
        super::popup_window::note_skipped(super::popup_window::Kind::KnobCard, why);
        return;
    }
    if let Some(w) = WAKE.get() {
        w.request_repaint();
    }
}

/// Size of Windows 11's volume flyout, in points.
pub const SIZE: egui::Vec2 = vec2(236.0, 48.0);
/// The master card above the flyout with its third row (#1064): 16 pt taller, grown upwards.
pub const TALL: f32 = 64.0;
/// The third row's room: the card less its 12 pt margins (the plan's limit).
pub const ROW_WIDTH: f32 = 212.0;
/// Where the tall master card goes when Windows shows no flyout: its bottom where the flyout's is,
/// grown upwards.
pub fn tall_spot(work: Rect) -> Rect {
    let flyout = spot(work);
    Rect::from_min_size(
        pos2(flyout.left(), flyout.bottom() - TALL),
        vec2(SIZE.x, TALL),
    )
}

/// Its gap above the taskbar (the work area's bottom), in points.
pub const GAP: f32 = 12.0;

/// Where Windows shows its flyout on a work area of `work` (points, the window's own
/// coordinates): centred, `GAP` above the bottom.
pub fn spot(work: Rect) -> Rect {
    Rect::from_min_size(
        pos2(work.center().x - SIZE.x / 2.0, work.bottom() - GAP - SIZE.y),
        SIZE,
    )
}

/// Where the master card goes above Windows' flyout (#1064), where the "Knob · Master" tab
/// sits: its bottom 8 pt above the flyout's top; 64 pt tall with the third row, else 48.
pub fn above(work: Rect, first: bool) -> Rect {
    let flyout = spot(work);
    let h = if first { TALL } else { SIZE.y };
    Rect::from_min_size(pos2(flyout.left(), flyout.top() - 8.0 - h), vec2(SIZE.x, h))
}

/// The third row's type size: 10 pt, or smaller when the words at 10 pt (`width_at_10`) are
/// wider than [`ROW_WIDTH`], so they never run past the card.
pub fn row_size(width_at_10: f32) -> f32 {
    if width_at_10 <= ROW_WIDTH {
        10.0
    } else {
        10.0 * ROW_WIDTH / width_at_10
    }
}

const CARD: Color32 = Color32::from_rgb(0x2c, 0x2c, 0x2e);
const EDGE: Color32 = Color32::from_rgb(0x3c, 0x3c, 0x40);
const TRACK: Color32 = Color32::from_rgb(0x5a, 0x5a, 0x5e);
const TEXT: Color32 = Color32::from_rgb(0xf2, 0xf2, 0xf2);
const DIM: Color32 = Color32::from_rgb(0xa8, 0xa8, 0xae);
const GREY: Color32 = Color32::from_rgb(0x60, 0x60, 0x66);

/// An app's colour for its round icon: steady per name (the exe's icon comes later).
fn tint(name: &str) -> Color32 {
    let h = name
        .bytes()
        .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    let palette = [
        Color32::from_rgb(0x1d, 0xb9, 0x54),
        Color32::from_rgb(0x58, 0x65, 0xf2),
        Color32::from_rgb(0xe0, 0x6c, 0x3c),
        Color32::from_rgb(0xc0, 0x4c, 0xa8),
        Color32::from_rgb(0x2e, 0x9c, 0xc8),
        Color32::from_rgb(0xb8, 0x98, 0x2a),
    ];
    palette[(h % palette.len() as u32) as usize]
}

fn bar(p: &Painter, r: Rect, level: u8, fill: Color32) {
    p.rect_filled(r, 2.0, TRACK);
    let w = r.width() * f32::from(level.min(100)) / 100.0;
    p.rect_filled(Rect::from_min_size(r.min, vec2(w, r.height())), 2.0, fill);
}

fn round_icon(p: &Painter, c: Pos2, fill: Color32, glyph: &str) {
    p.circle_filled(c, 12.0, fill);
    p.text(
        c,
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(14.0),
        Color32::WHITE,
    );
}

/// Where `card` goes on a work area of `work` (points): the card itself, without its 1 pt edge.
pub fn bounds(work: Rect, card: &Card) -> Rect {
    let s = spot(work);
    match card {
        Card::MasterTab => {
            Rect::from_min_size(pos2(s.left() + 12.0, s.top() - 18.0), vec2(96.0, 18.0))
        }
        Card::Outside { first, .. } => above(work, *first),
        Card::ResetAsk { .. } => tall_spot(work),
        _ => s,
    }
}

/// The transparent margin around the card in its window, in points: its 1 pt edge and the
/// anti-aliasing of it.
pub const MARGIN: f32 = 2.0;

/// The card's work area in points: the display's work area (physical pixels) over its scale.
pub(crate) fn work_points(monitor: &Monitor) -> Rect {
    let wa = monitor.work_area;
    let s = popup_window::scale(monitor);
    Rect::from_min_size(
        Pos2::ZERO,
        vec2((wa[2] - wa[0]) as f32 / s, (wa[3] - wa[1]) as f32 / s),
    )
}

/// The card's window on `monitor`: the card's size plus its margin, placed at the card's spot.
pub fn spec_for(card: &Card, monitor: &Monitor) -> Spec {
    let r = bounds(work_points(monitor), card);
    Spec {
        kind: Kind::KnobCard,
        content: [r.width(), r.height()],
        margin: MARGIN,
        monitor: monitor.clone(),
        corner: [r.min.x - MARGIN, r.min.y - MARGIN],
    }
}

/// The display's work area in the window's own points: what [`paint`] gets as `work` so that
/// the card lands inside its window (the window's left-top, in physical pixels as placed, is
/// the new origin).
fn work_in_window(spec: &Spec) -> Rect {
    let s = popup_window::scale(&spec.monitor);
    let placed = popup_window::physical_rect(spec);
    let wa = spec.monitor.work_area;
    let origin = vec2(
        (placed[0] - wa[0]) as f32 / s,
        (placed[1] - wa[1]) as f32 / s,
    );
    work_points(&spec.monitor).translate(-origin)
}

/// Paints `card` in its place on a work area of `work` (points).
pub fn paint(p: &Painter, work: Rect, card: &Card) {
    use egui_phosphor::regular as icon;
    let s = bounds(work, card);
    if *card == Card::MasterTab {
        let tab = s;
        p.rect_filled(tab, 5.0, CARD);
        p.text(
            tab.center(),
            Align2::CENTER_CENTER,
            "Knob · Master",
            FontId::proportional(11.0),
            TEXT,
        );
        return;
    }
    p.rect_filled(s.expand(1.0), 9.0, EDGE);
    p.rect_filled(s, 8.0, CARD);
    if let Card::Outside { first: true, .. } = card {
        let row = super::knob_master::SLIDER_ROW;
        let at_10 = p
            .layout_no_wrap(row.to_string(), FontId::proportional(10.0), DIM)
            .size()
            .x;
        p.text(
            pos2(s.left() + 12.0, s.bottom() - 12.0),
            Align2::LEFT_CENTER,
            row,
            FontId::proportional(row_size(at_10)),
            DIM,
        );
    }
    if matches!(card, Card::ResetAsk { .. }) {
        let row = super::knob_master::RESET_ASK;
        let at_10 = p
            .layout_no_wrap(row.to_string(), FontId::proportional(10.0), DIM)
            .size()
            .x;
        p.text(
            pos2(s.left() + 12.0, s.bottom() - 12.0),
            Align2::LEFT_CENTER,
            row,
            FontId::proportional(row_size(at_10)),
            super::theme::DARK.accent,
        );
    }
    let (glyph, fill, title, note, level, muted) = match card {
        Card::ResetAsk { level } => (
            icon::SPEAKER_HIGH.to_string(),
            GREY,
            "Master volume".to_string(),
            String::new(),
            *level,
            false,
        ),
        Card::Reset { title, note } => (
            icon::ARROW_COUNTER_CLOCKWISE.to_string(),
            GREY,
            title.clone(),
            note.clone(),
            None,
            false,
        ),
        Card::App {
            name,
            place,
            level,
            muted,
        } => (
            // Muted: the slash takes the badge; the title stays plain.
            if *muted {
                icon::SPEAKER_SLASH.to_string()
            } else {
                name.chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_default()
            },
            tint(name),
            name.clone(),
            if *muted {
                "muted".to_string()
            } else {
                place
                    .map(|(i, n)| format!("{i} of {n}"))
                    .unwrap_or_default()
            },
            *level,
            *muted,
        ),
        Card::Outside { level, muted, .. } => (
            if *muted {
                icon::SPEAKER_SLASH
            } else {
                icon::SPEAKER_HIGH
            }
            .to_string(),
            GREY,
            "Master volume".to_string(),
            if *muted {
                "muted".to_string()
            } else {
                String::new()
            },
            *level,
            *muted,
        ),
        Card::Master { level, note, muted } => (
            // Muted as an app's card shows it: slash in the badge (#855).
            if *muted {
                icon::SPEAKER_SLASH
            } else {
                icon::SPEAKER_HIGH
            }
            .to_string(),
            GREY,
            "Master volume".to_string(),
            if *muted {
                "muted".to_string()
            } else {
                note.to_string()
            },
            *level,
            *muted,
        ),
        Card::Stopped { name } => (
            icon::SPEAKER_X.to_string(),
            GREY,
            format!("{name} stopped"),
            "knob: master".to_string(),
            None,
            false,
        ),
        Card::Hidden { name, note } => (
            icon::EYE_SLASH.to_string(),
            GREY,
            format!("{name} hidden"),
            note.clone(),
            None,
            false,
        ),
        Card::MasterTab => unreachable!(),
    };
    // On the 48 pt row with the title and bar (the tall card's third row is below it).
    round_icon(
        p,
        pos2(s.left() + 24.0, s.top() + SIZE.y / 2.0),
        fill,
        &glyph,
    );
    let left = s.left() + 46.0;
    let title_w = p
        .layout_no_wrap(title.clone(), FontId::proportional(13.0), TEXT)
        .size()
        .x;
    let note_w = p
        .layout_no_wrap(note.clone(), FontId::proportional(10.0), DIM)
        .size()
        .x;
    p.text(
        pos2(left, s.top() + 15.0),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(13.0),
        TEXT,
    );
    if !note.is_empty() {
        let fits = left + title_w + 8.0 + note_w <= s.right() - 12.0;
        // Beside the title when it fits; else on the second row when that is free (a long
        // name with a level keeps only the level).
        let at = if fits {
            Some((pos2(s.right() - 12.0, s.top() + 15.0), Align2::RIGHT_CENTER))
        } else if level.is_none() {
            Some((pos2(left, s.top() + 33.0), Align2::LEFT_CENTER))
        } else {
            None
        };
        if let Some((at, align)) = at {
            p.text(at, align, note, FontId::proportional(10.0), DIM);
        }
    }
    if let Some(level) = level {
        bar(
            p,
            Rect::from_min_max(
                pos2(left, s.top() + 31.0),
                pos2(s.right() - 44.0, s.top() + 35.0),
            ),
            level,
            if muted {
                TRACK
            } else {
                // The level is Foxglove's own: the palette's accent, as on the other surfaces.
                super::theme::DARK.accent
            },
        );
        p.text(
            pos2(s.right() - 12.0, s.top() + 33.0),
            Align2::RIGHT_CENTER,
            level.to_string(),
            FontId::proportional(13.0),
            if muted { DIM } else { TEXT },
        );
    }
}

/// The card's window while it shows.
struct Live {
    popup: Popup,
    /// The window's description as it was made: handed to egui unchanged every frame, so egui
    /// never patches the window (its place and size follow the card through the kit).
    builder: egui::ViewportBuilder,
    /// The card its window is named for.
    named: Option<Card>,
    /// The show it was last drawn for (the card and its deadline).
    asked: (Card, Instant),
}

static LIVE: Mutex<Option<Live>> = Mutex::new(None);

/// Draws the card showing now, in its own window, or nothing: the window goes the frame the
/// card's time is up (egui closes a viewport that a pass does not show). `monitor_id`: the
/// display the overlay is on (the tab goes only on the main one). Called each frame of the root.
pub fn draw(ctx: &egui::Context, monitor_id: &str) {
    let _ = WAKE.set(crate::ui_wake::UiWake::from_ctx(ctx));
    let now = Instant::now();
    let shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner()).current(now);
    let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((card, until)) = shown else {
        *live = None;
        return;
    };
    let monitors = crate::monitors::list();
    let monitor = crate::monitors::find(&monitors, monitor_id);
    let became = match monitor {
        // A host with native windows and displays it knows: the card's own window.
        Some(m) if !ctx.embed_viewports() => {
            let shown = Some((card.clone(), until));
            frame(&mut live, ctx, shown, &m, now, &Native)
        }
        // Wayland's one surface (or no display list): on the overlay, as before.
        other => {
            *live = None;
            let here = card != Card::MasterTab || other.is_none_or(|m| m.primary);
            if here {
                draw_on_overlay(ctx, &card, until, now);
            }
            here.then_some(true)
        }
    };
    if let Some(on_screen) = became {
        announce(&card, on_screen);
    }
}

/// Logs what became of a card asked for, and counts it in the health view only if it showed.
fn announce(card: &Card, on_screen: bool) {
    let line = SHOWN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .report(card, on_screen);
    let Some(line) = line else { return };
    eprintln!("{line}");
    if on_screen {
        super::knob_health::note(|h| {
            h.popups += 1;
            h.last_popup = Some(card.words());
        });
    }
}

/// One frame of the root: shows, moves or drops the card's window. `Some(true)` once the card is
/// on screen, `Some(false)` when its window failed, `None` while it starts or none is wanted.
fn frame(
    live: &mut Option<Live>,
    ctx: &egui::Context,
    shown: Option<(Card, Instant)>,
    monitor: &Monitor,
    now: Instant,
    b: &dyn Backend,
) -> Option<bool> {
    let Some((card, until)) = shown else {
        *live = None;
        return None;
    };
    if card == Card::MasterTab && !monitor.primary {
        *live = None;
        return None;
    }
    let asked = (card.clone(), until);
    if let Some(l) = live.as_ref() {
        if l.popup.phase() == popup_window::Phase::Failed {
            // Not showing its viewport closes the window. The same show is not retried; the
            // next one (another card, a later deadline) gets a new window on the next pass.
            if l.asked == asked {
                ctx.request_repaint_after(until.saturating_duration_since(now));
                return Some(false);
            }
            *live = None;
            ctx.request_repaint();
            return None;
        }
    }
    let spec = spec_for(&card, monitor);
    let l = live.get_or_insert_with(|| Live {
        builder: popup_window::builder(&spec),
        popup: Popup::new(spec.clone()),
        named: None,
        asked: asked.clone(),
    });
    l.asked = asked;
    if l.popup.spec != spec {
        // Another card (or display) before this one ended: the same window, moved and sized.
        l.popup.re_place_with(spec.clone(), b);
    }
    let work = work_in_window(&spec);
    let words = card.words();
    let builder = l.builder.clone();
    ctx.show_viewport_immediate(Kind::KnobCard.viewport_id(), builder, |ui, _class| {
        l.popup.on_frame_with(b);
        if l.popup.has_window() && l.named.as_ref() != Some(&card) {
            // The window's name is what the card says, so a screen reader reads what is shown.
            l.popup.rename_with(&words, b);
            l.named = Some(card.clone());
        }
        if l.popup.is_starting() || l.popup.phase() == popup_window::Phase::Failed {
            // Shown cloaked, then uncloaked a frame after its first paint: each asks for the next.
            // A failed one asks for the pass that closes it.
            ui.ctx().request_repaint();
        }
        paint(ui.painter(), work, &card);
    });
    // Its one deadline: the frame that takes it down.
    ctx.request_repaint_after(until.saturating_duration_since(now));
    match l.popup.phase() {
        popup_window::Phase::Failed => Some(false),
        phase => phase.on_screen().then_some(true),
    }
}

/// The old way, for a host whose viewports are all drawn inside its one surface.
fn draw_on_overlay(ctx: &egui::Context, card: &Card, until: Instant, now: Instant) {
    // The overlay's work area, in the window's own points.
    let work = ctx
        .input(|i| i.viewport().inner_rect)
        .map(|r| Rect::from_min_size(Pos2::ZERO, r.size()))
        .unwrap_or_else(|| ctx.content_rect());
    egui::Area::new(egui::Id::new("foxglove-knob-popup"))
        .order(egui::Order::Tooltip)
        .interactable(false)
        .fixed_pos(Pos2::ZERO)
        .show(ctx, |ui| paint(ui.painter(), work, card));
    ctx.request_repaint_after(until.saturating_duration_since(now));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_sits_where_windows_flyout_does() {
        // A 1920 x 1032-point work area (a 1080p display at 100 %, taskbar at the bottom).
        let work = Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1032.0));
        let s = spot(work);
        assert_eq!(s.center().x, 960.0);
        assert_eq!(s.bottom(), 1032.0 - GAP);
        assert_eq!(s.size(), SIZE);
        // At 150 % the window is smaller in points; the card keeps its size in points.
        let work = Rect::from_min_size(Pos2::ZERO, vec2(1706.0, 918.0));
        assert_eq!(spot(work).size(), SIZE);
        assert_eq!(spot(work).bottom(), 918.0 - GAP);
        assert_eq!(spot(work).center().x, 853.0);
    }

    #[test]
    fn a_turn_keeps_the_card_up_and_another_card_replaces_it() {
        let app = Card::App {
            name: "Spotify".into(),
            place: None,
            level: Some(44),
            muted: false,
        };
        let now = Instant::now();
        let mut slot = Slot::default();
        slot.put(app.clone(), now + TURN);
        slot.put(app.clone(), now + Duration::from_millis(100));
        assert_eq!(
            slot.current(now),
            Some((app.clone(), now + TURN)),
            "kept the later deadline"
        );
        assert!(
            slot.current(now + TURN).is_none(),
            "gone 1.5 s after the last detent"
        );
        slot.put(app, now + CLICK);
        slot.put(Card::MasterTab, now + Duration::from_millis(10));
        assert_eq!(slot.current(now).unwrap().0, Card::MasterTab);
        assert!(slot.current(now + Duration::from_millis(10)).is_none());
    }

    #[test]
    fn the_outside_card_sits_above_the_flyout_and_its_row_fits() {
        let work = Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1032.0));
        let flyout = spot(work);
        let plain = above(work, false);
        let tall = above(work, true);
        assert_eq!(plain.size(), SIZE);
        assert_eq!(tall.height(), TALL);
        assert_eq!(tall.bottom(), plain.bottom(), "grows upwards");
        assert!(plain.bottom() < flyout.top(), "above Windows' flyout");
        assert_eq!(plain.center().x, flyout.center().x);
        // The row fits 212 pt at a full 10 pt (about 176 pt); `row_size` stays as a guard.
        let row = super::super::knob_master::SLIDER_ROW;
        let ctx = super::super::pc_lights_ui::tests::test_ctx();
        let mut width = 0.0;
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            let at = |size: f32| {
                ui.painter()
                    .layout_no_wrap(row.to_string(), FontId::proportional(size), DIM)
                    .size()
                    .x
            };
            width = at(row_size(at(10.0)));
        });
        frame.textures_delta.clear();
        assert!(width <= ROW_WIDTH + 0.5, "{width} pt");
        let mut at_10 = 0.0;
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            at_10 = ui
                .painter()
                .layout_no_wrap(row.to_string(), FontId::proportional(10.0), DIM)
                .size()
                .x;
        });
        frame.textures_delta.clear();
        assert_eq!(row_size(at_10), 10.0, "{at_10} pt at 10 pt");
        assert_eq!(row_size(200.0), 10.0);
        assert!((row_size(224.0) - 10.0 * 212.0 / 224.0).abs() < 1e-4);
    }

    #[test]
    fn the_log_says_what_showed() {
        let card = Card::App {
            name: "Spotify".into(),
            place: Some((1, 3)),
            level: Some(42),
            muted: false,
        };
        assert_eq!(card.words(), "Spotify 1 of 3 42 %");
        assert_eq!(
            Card::Stopped {
                name: "Spotify".into()
            }
            .words(),
            "Spotify stopped · knob: master"
        );
        assert_eq!(
            Card::Master {
                level: Some(64),
                note: "held: master",
                muted: false
            }
            .words(),
            "Master volume (held: master)"
        );
        let turned = Card::Master {
            level: Some(66),
            note: "",
            muted: false,
        };
        assert_eq!(turned.words(), "Master volume 66 %");
        let muted = Card::Master {
            level: Some(66),
            note: "",
            muted: true,
        };
        assert_eq!(muted.words(), "Master volume muted");
    }

    // ---- the card's own window (#1655 PR 2): no real window anywhere ----------------------

    use std::cell::RefCell;

    #[derive(Default)]
    struct Fake {
        calls: RefCell<Vec<String>>,
        undrawable: bool,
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
            !self.undrawable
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

    fn display(primary: bool, dpi: u32) -> Monitor {
        let s = dpi as f32 / 96.0;
        Monitor {
            id: "D".into(),
            label: "D".into(),
            primary,
            work_area: [100, 50, 100 + (1920.0 * s) as i32, 50 + (1032.0 * s) as i32],
            dpi,
        }
    }

    fn master() -> Card {
        Card::Master {
            level: Some(40),
            note: "",
            muted: false,
        }
    }

    fn app(level: u8) -> Card {
        Card::App {
            name: "Spotify".into(),
            place: Some((1, 3)),
            level: Some(level),
            muted: false,
        }
    }

    fn outside(first: bool) -> Card {
        Card::Outside {
            level: Some(30),
            muted: false,
            first,
        }
    }

    /// Runs `f` on a thread of its own with a fake backend that has immediate viewports as
    /// eframe's, so `show_viewport_immediate` runs the card's pass. No window exists.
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

    /// One root pass; the viewports it showed.
    fn pass(
        ctx: &egui::Context,
        live: &mut Option<Live>,
        shown: Option<(Card, Instant)>,
        monitor: &Monitor,
        b: &Fake,
    ) -> std::collections::BTreeMap<egui::ViewportId, egui::ViewportOutput> {
        let mut input = egui::RawInput::default();
        input.viewports.insert(
            crate::foxglove::overlay_viewport::overlay_viewport_id(),
            Default::default(),
        );
        let mut out = ctx.run_ui(input, |ui| {
            frame(live, ui.ctx(), shown.clone(), monitor, Instant::now(), b);
        });
        out.textures_delta.clear();
        out.viewport_output
    }

    #[test]
    fn a_failed_window_is_closed_and_the_next_show_gets_a_new_one() {
        let (same, fake) = headless(|ctx| {
            let fake = Fake {
                undrawable: true,
                ..Default::default()
            };
            let (mut live, m) = (None, display(true, 96));
            let id = Kind::KnobCard.viewport_id();
            let first = Instant::now() + TURN;
            for _ in 0..4 {
                pass(ctx, &mut live, Some((app(40), first)), &m, &fake);
            }
            let same = pass(ctx, &mut live, Some((app(40), first)), &m, &fake).contains_key(&id);
            assert_eq!(fake.count("find"), 1, "the same show is not retried");
            // The knob turns on: a later deadline, before the first one passed.
            let next = first + Duration::from_millis(100);
            for _ in 0..3 {
                pass(ctx, &mut live, Some((app(41), next)), &m, &fake);
            }
            (same, fake)
        });
        assert!(
            !same,
            "a failed window's viewport is not shown, so it closes"
        );
        assert_eq!(fake.count("find"), 2, "{:?}", fake.calls.borrow());
    }

    #[test]
    fn the_card_is_a_window_of_its_own_that_never_takes_focus() {
        let (out, calls) = headless(|ctx| {
            let (mut live, fake) = (None, Fake::default());
            let until = Instant::now() + TURN;
            let out = pass(
                ctx,
                &mut live,
                Some((master(), until)),
                &display(true, 96),
                &fake,
            );
            (out, fake.calls.into_inner())
        });
        let v = out
            .get(&Kind::KnobCard.viewport_id())
            .expect("the card has a viewport while it shows");
        let b = &v.builder;
        assert_eq!(b.title.as_deref(), Some(Kind::KnobCard.lookup_title()));
        assert_eq!(b.active, Some(false), "never created active");
        assert_eq!(b.mouse_passthrough, Some(true), "click-through");
        assert_eq!(b.window_level, Some(egui::WindowLevel::AlwaysOnTop));
        assert_eq!(b.decorations, Some(false));
        assert_eq!(b.transparent, Some(true));
        assert_eq!(b.taskbar, Some(false));
        assert_eq!(b.visible, Some(!cfg!(target_os = "windows")));
        assert_eq!(
            b.inner_size,
            Some(vec2(SIZE.x + 2.0 * MARGIN, SIZE.y + 2.0 * MARGIN)),
            "content-sized"
        );
        assert!(calls.iter().any(|c| c.starts_with("find")), "{calls:?}");
    }

    #[test]
    fn the_window_exists_only_while_the_card_shows() {
        let (before, during, after, live_after) = headless(|ctx| {
            let (mut live, fake) = (None, Fake::default());
            let m = display(true, 96);
            let id = Kind::KnobCard.viewport_id();
            let before = pass(ctx, &mut live, None, &m, &fake).contains_key(&id);
            let card = Some((master(), Instant::now() + TURN));
            let during = pass(ctx, &mut live, card, &m, &fake).contains_key(&id);
            let after = pass(ctx, &mut live, None, &m, &fake).contains_key(&id);
            (before, during, after, live.is_some())
        });
        assert!(!before, "no window before the first card");
        assert!(during);
        assert!(!after, "the pass that does not show it closes it");
        assert!(!live_after, "and its state is dropped");
    }

    #[test]
    fn a_new_card_moves_and_renames_the_same_window() {
        let fake = headless(|ctx| {
            let (mut live, fake) = (None, Fake::default());
            let m = display(true, 144);
            let until = Instant::now() + TURN;
            for _ in 0..5 {
                pass(ctx, &mut live, Some((app(40), until)), &m, &fake);
            }
            for _ in 0..2 {
                pass(ctx, &mut live, Some((app(41), until)), &m, &fake);
            }
            fake
        });
        assert_eq!(fake.count("find"), 1, "one window for the whole lifetime");
        assert_eq!(fake.count("show_no_activate"), 1);
        assert_eq!(fake.count("uncloak"), 1, "uncloaked once, after its frames");
        assert_eq!(
            fake.count(&format!("rename 9 {}", app(40).words())),
            1,
            "named for what it shows: {:?}",
            fake.calls.borrow()
        );
        assert_eq!(fake.count(&format!("rename 9 {}", app(41).words())), 1);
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
    fn another_card_of_another_size_moves_the_window() {
        let fake = headless(|ctx| {
            let (mut live, fake) = (None, Fake::default());
            let m = display(true, 96);
            let until = Instant::now() + TURN;
            for _ in 0..4 {
                pass(ctx, &mut live, Some((master(), until)), &m, &fake);
            }
            pass(ctx, &mut live, Some((outside(true), until)), &m, &fake);
            fake
        });
        assert_eq!(fake.count("find"), 1);
        assert_eq!(fake.count("place 9"), 1, "{:?}", fake.calls.borrow());
    }

    #[test]
    fn a_card_is_reported_shown_only_once_it_is_on_screen() {
        for undrawable in [false, true] {
            let became = headless(move |ctx| {
                let mut live = None;
                let fake = Fake {
                    undrawable,
                    ..Default::default()
                };
                let until = Instant::now() + TURN;
                let m = display(true, 96);
                let mut became = Vec::new();
                for _ in 0..5 {
                    let mut input = egui::RawInput::default();
                    input.viewports.insert(
                        crate::foxglove::overlay_viewport::overlay_viewport_id(),
                        Default::default(),
                    );
                    let mut out = ctx.run_ui(input, |ui| {
                        let card = Some((master(), until));
                        let now = Instant::now();
                        became.push(frame(&mut live, ui.ctx(), card, &m, now, &fake));
                    });
                    out.textures_delta.clear();
                }
                became
            });
            assert_eq!(became[0], None, "not before it is on screen: {became:?}");
            assert_eq!(became.last(), Some(&Some(!undrawable)), "{became:?}");
            assert!(!undrawable || !became.contains(&Some(true)), "{became:?}");
        }
        let mut slot = Slot::default();
        slot.put(master(), Instant::now() + TURN);
        slot.owe(TURN);
        assert_eq!(slot.report(&app(1), true), None, "another card's frame");
        let line = slot.report(&master(), false).unwrap();
        assert!(!line.contains("knob popup shown"), "{line}");
        assert_eq!(slot.report(&master(), true), None, "once per show");
        slot.owe(TURN);
        assert_eq!(
            slot.report(&master(), true).unwrap(),
            "Foxglove: knob popup shown: Master volume 40 % (1.5 s)"
        );
    }

    #[test]
    fn the_first_paint_is_counted() {
        let before = popup_window::first_paint_stats().count;
        headless(|ctx| {
            let (mut live, fake) = (None, Fake::default());
            let until = Instant::now() + TURN;
            for _ in 0..5 {
                pass(
                    ctx,
                    &mut live,
                    Some((master(), until)),
                    &display(true, 96),
                    &fake,
                );
            }
        });
        assert!(popup_window::first_paint_stats().count > before);
    }

    #[test]
    fn the_tab_is_only_on_the_main_display() {
        let (main, other, live_other) = headless(|ctx| {
            let id = Kind::KnobCard.viewport_id();
            let (mut live, fake) = (None, Fake::default());
            let until = Instant::now() + TURN;
            let tab = Some((Card::MasterTab, until));
            let main =
                pass(ctx, &mut live, tab.clone(), &display(true, 96), &fake).contains_key(&id);
            let other = pass(ctx, &mut live, tab, &display(false, 96), &fake).contains_key(&id);
            (main, other, live.is_some())
        });
        assert!(main);
        assert!(!other);
        assert!(!live_other);
    }

    #[test]
    fn the_gate_drops_the_card_and_never_queues_it() {
        let until = Instant::now() + TURN;
        for gate in [
            Gate {
                away: true,
                ..Gate::default()
            },
            Gate {
                paused: true,
                ..Gate::default()
            },
            Gate {
                exclusive_fullscreen: true,
                ..Gate::default()
            },
        ] {
            let mut slot = Slot::default();
            assert!(offer(&mut slot, master(), until, gate).is_err(), "{gate:?}");
            assert!(
                slot.current(Instant::now()).is_none(),
                "{gate:?}: dropped, not kept"
            );
        }
        let mut slot = Slot::default();
        assert!(offer(&mut slot, master(), until, Gate::default()).is_ok());
        assert_eq!(slot.current(Instant::now()).unwrap().0, master());
    }

    #[test]
    fn the_window_is_the_card_and_its_margin_at_every_scale() {
        for dpi in [96, 120, 144, 192] {
            let m = display(true, dpi);
            for card in [
                app(40),
                master(),
                Card::Stopped {
                    name: "Spotify".into(),
                },
                Card::MasterTab,
                outside(true),
                outside(false),
                Card::ResetAsk { level: Some(50) },
            ] {
                let spec = spec_for(&card, &m);
                let r = bounds(work_points(&m), &card);
                assert_eq!(spec.content, [r.width(), r.height()], "{dpi} {card:?}");
                assert_eq!(spec.margin, MARGIN);
                // The window's physical rectangle lies inside the display's work area.
                let p = popup_window::physical_rect(&spec);
                let wa = m.work_area;
                assert!(
                    p[0] >= wa[0] && p[1] >= wa[1] && p[2] <= wa[2] && p[3] <= wa[3],
                    "{p:?} {wa:?}"
                );
                // Every shape of the card lies inside its window.
                let win = Rect::from_min_size(
                    Pos2::ZERO,
                    vec2(
                        spec.content[0] + 2.0 * MARGIN,
                        spec.content[1] + 2.0 * MARGIN,
                    ),
                )
                .expand(1.0 / m.scale());
                let ctx = super::super::pc_lights_ui::tests::test_ctx();
                let w = work_in_window(&spec);
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    paint(ui.painter(), w, &card)
                });
                out.textures_delta.clear();
                assert!(!out.shapes.is_empty());
                for s in &out.shapes {
                    let b = s.shape.visual_bounding_rect();
                    assert!(
                        win.contains_rect(b),
                        "{dpi} {card:?}: {b:?} outside {win:?}"
                    );
                }
            }
        }
    }
}
