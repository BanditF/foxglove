//! Keyboard health (#705): the keyboard's self-report (D7 13, read and judged by
//! `foxglove_link::health`) and the rows Foxglove's own features add, for the App page's
//! "Keyboard health" card, `health.read` in the local API, Copy diagnostics and the log.
//!
//! - A read happens on events only: each keyboard connect (the devices bus), the card's
//!   "Check now", and `health.read`. One read at a time; nothing polls.
//! - The log gets one line per connect (the summary) and one whenever the set of failed rows
//!   changes.
//! - A WARN or FAIL that wasn't there at the previous read is a notification, at most once a day
//!   per kind (`health_notice`).
//! - Features register a function that returns their rows ([`register`]); the card and the API
//!   show them under the keyboard's. The row type is `foxglove_link::health::HealthRow` (the art
//!   keys #701, LampArray, lighting zones and colour-aware effects use the same one).

use std::sync::{Arc, Mutex, Weak};
use std::time::SystemTime;

use foxglove_devices::pc_lighting::{ZoneSource, Zones};
use foxglove_devices::Device as _;
use foxglove_link::diag;
pub use foxglove_link::diag::{Because, Code};
use foxglove_link::health::{self as kh, Thresholds};
pub use foxglove_link::health::{HealthRow, Level};
use foxglove_link::link::Link;

/// A feature's rows, read when the card draws or a caller asks. It must not block: return what the
/// feature already knows.
pub type Provider = fn() -> Vec<HealthRow>;

static PROVIDERS: Mutex<Vec<(&'static str, Provider)>> = Mutex::new(Vec::new());

/// Adds a feature's rows to the health view, once per `name` (a second call replaces the first).
pub fn register(name: &'static str, rows: Provider) {
    let mut p = PROVIDERS.lock().unwrap_or_else(|e| e.into_inner());
    p.retain(|(n, _)| *n != name);
    p.push((name, rows));
}

/// Every registered feature's rows now.
pub fn feature_rows() -> Vec<HealthRow> {
    let providers = PROVIDERS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    providers.into_iter().flat_map(|(_, rows)| rows()).collect()
}

/// The keyboard's last read.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// The keyboard's rows from the last read; empty before one.
    pub rows: Vec<HealthRow>,
    pub read_at: Option<SystemTime>,
    /// A read is running now.
    pub reading: bool,
}

static LAST: Mutex<Snapshot> = Mutex::new(Snapshot {
    rows: Vec::new(),
    read_at: None,
    reading: false,
});
/// One read of the keyboard at a time: the replies of two would interleave.
static ONE_READ: Mutex<()> = Mutex::new(());

/// The dropped replies the last read of this run saw, and the link it came over (#1548).
static DROPS: Mutex<Option<(Weak<Link>, kh::DropMark)>> = Mutex::new(None);

/// Keeps `now` for the next read. Gives the log's line for a rise since the read before over the
/// same link: another link's connection and unanswered counts don't compare with this one's.
fn note_drops<L>(
    slot: &mut Option<(Weak<L>, kh::DropMark)>,
    link: &Arc<L>,
    now: kh::DropMark,
) -> Option<String> {
    let link = Arc::downgrade(link);
    let (over, before) = slot.replace((link.clone(), now))?;
    if !over.ptr_eq(&link) {
        return None;
    }
    kh::drops_line(&before, &now)
}

/// A failure event raises its error code (`foxglove_link::diag`, docs/error-codes.toml); the
/// log gets the code's line when it is new.
pub fn code_raise(code: Code, because: Because, detail: &str) {
    code_log(diag::raise(code, because, detail));
}

/// The recovery event of `code`.
pub fn code_clear(code: Code) {
    code_log(diag::clear(code));
}

fn code_log(line: Option<String>) {
    if let Some(line) = line {
        // Not eprintln: a closed stderr must not panic the UI thread.
        let _ =
            std::io::Write::write_fmt(&mut std::io::stderr(), format_args!("Foxglove: {line}\n"));
    }
}

/// The left half's count of requests to the right that timed out, at the last read of this
/// run: the link it came over, the half's uptime then and the count.
type RelayMark<L> = Option<(Weak<L>, u32, u16)>;
static RELAY: Mutex<RelayMark<Link>> = Mutex::new(None);

/// What one read says about the relay to the right half.
#[derive(Debug, PartialEq, Eq)]
enum Relay {
    /// The input that was bad, and what it said.
    Silent(&'static str, String),
    Answering,
    /// This read can't tell (the left didn't answer, or the right's firmware has no report).
    Unknown,
}

/// A right half that gave no reading, or more timed-out requests than at the read before over
/// the same link and boot. The running total alone says nothing about now.
fn relay_finding<L>(mark: &mut RelayMark<L>, link: &Arc<L>, report: &kh::Report) -> Relay {
    let Ok(left) = &report.left else {
        return Relay::Unknown;
    };
    let link = Arc::downgrade(link);
    let before = mark.replace((link.clone(), left.uptime_s, left.relay_timeouts));
    match &report.right {
        Err(e) if e.is_relay_not_ready() => {
            Relay::Silent("right_half_read", format!("right half: no reading ({e})"))
        }
        Err(_) => Relay::Unknown,
        Ok(_) => match before {
            Some((over, uptime, count))
                if over.ptr_eq(&link) && left.uptime_s >= uptime && left.relay_timeouts > count =>
            {
                Relay::Silent(
                    "relay_timeouts",
                    format!(
                        "more requests timed out since the last read: {}",
                        left.relay_timeouts - count
                    ),
                )
            }
            _ => Relay::Answering,
        },
    }
}

/// Puts `code` on the row that shows the relay's trouble: the right half's own, else the
/// relay's or the split link's first row that isn't OK.
fn mark_relay(rows: &mut [HealthRow], code: Code) {
    let bad = |r: &HealthRow| r.level != Level::Ok;
    let at = rows
        .iter()
        .position(|r| r.item == "Right half" && bad(r))
        .or_else(|| {
            rows.iter()
                .position(|r| (r.subsystem == "relay" || r.subsystem == "split") && bad(r))
        });
    if let Some(i) = at {
        rows[i].code = Some(code);
    }
}

/// Both halves, with the left's drop mark. A right half that didn't answer while the relay to it
/// may still be coming up is read again if `wait_ready` says it came up (#944); the mark is the
/// one of the read kept. `pc` is [`kh::read_both_marked`]'s.
fn read_kept(
    t: &impl foxglove_link::Transport,
    capabilities: u32,
    pc: impl Fn() -> (u64, u32),
    wait_ready: impl FnOnce(&kh::Report) -> bool,
) -> (kh::Report, Option<kh::DropMark>) {
    let first = kh::read_both_marked(t, capabilities, &pc);
    let relay = capabilities & foxglove_link::protocol::capabilities::ART_RELAY != 0;
    let not_ready = first
        .0
        .right
        .as_ref()
        .is_err_and(kh::ReadError::is_relay_not_ready);
    if relay && not_ready && wait_ready(&first.0) {
        return kh::read_both_marked(t, capabilities, &pc);
    }
    first
}

/// The keyboard's last read.
pub fn snapshot() -> Snapshot {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The keyboard's rows, then the features'.
pub fn all_rows() -> Vec<HealthRow> {
    let mut rows = snapshot().rows;
    rows.extend(feature_rows());
    rows
}

/// Why a read ran, for its log line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Connect,
    Asked,
}

/// What the log says for a new read, given the failed rows of the one before. `None`: nothing new
/// to say (not a connect, and the failed set is the same).
pub fn log_line(why: Why, before: &[String], rows: &[HealthRow]) -> Option<String> {
    let failed = kh::failed_lines(rows);
    match why {
        Why::Connect => Some(format!("Foxglove: on connect, {}", kh::summary(rows))),
        Why::Asked if failed != before => Some(if failed.is_empty() {
            "Foxglove: keyboard health: nothing failed now".to_string()
        } else {
            format!("Foxglove: keyboard health failed: {}", failed.join("; "))
        }),
        Why::Asked => None,
    }
}

/// The thresholds in use: the shipped data (`crates/foxglove-link/data/health.toml`).
fn thresholds() -> Thresholds {
    Thresholds::default()
}

/// Reads both halves now over the keyboard's link and keeps the rows. `None` without a keyboard
/// with Foxglove's host link. Blocks for the read (the right's chunk 0 waits up to 8 s): call it
/// from a worker or an API call's own thread, never the UI.
pub fn read_now(why: Why) -> Option<Vec<HealthRow>> {
    let device = super::devices::device()?;
    let link = device.link().clone();
    let hello = link.state().connected.and_then(|c| c.hello);
    let capabilities = hello.map_or(0, |h| h.capabilities);
    let _one = ONE_READ.lock().unwrap_or_else(|e| e.into_inner());
    set_reading(true);
    // #944: a right half that didn't answer while the relay to it is still coming up is pending,
    // not failed. Show "waiting for the right half", sleep on the relay-ready event (no polling)
    // for at most RELAY_GRACE, then read again; a no-reply after that is a real failure.
    let (report, mark) = read_kept(
        link.as_ref(),
        capabilities,
        || (link.state().generation, link.unanswered()),
        |first| {
            {
                let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
                last.rows = kh::rows_waiting_for_relay(first, &thresholds());
            }
            matches!(
                foxglove_link::art::wait_relay_ready(&link, RELAY_GRACE),
                Ok(foxglove_link::art::RelayWait::Ready(_))
            )
        },
    );
    if let Some(mark) = mark {
        let mut slot = DROPS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(line) = note_drops(&mut slot, &link, mark) {
            eprintln!("{line}");
        }
    }
    let mut rows = kh::rows(&report, &thresholds());
    if capabilities & foxglove_link::protocol::capabilities::ART_RELAY != 0 {
        let mut mark = RELAY.lock().unwrap_or_else(|e| e.into_inner());
        match relay_finding(&mut mark, &link, &report) {
            Relay::Silent(input, detail) => {
                code_raise(Code::KbdRelay001, Because::Input(input), &detail)
            }
            Relay::Answering => code_clear(Code::KbdRelay001),
            Relay::Unknown => {}
        }
        drop(mark);
        if diag::is_active(Code::KbdRelay001) {
            mark_relay(&mut rows, Code::KbdRelay001);
        }
    } else if hello.is_some() {
        // A keyboard that says it has no relay: nothing is left of another one's trouble.
        *RELAY.lock().unwrap_or_else(|e| e.into_inner()) = None;
        code_clear(Code::KbdRelay001);
    }
    // HELLO v2: the capability words past HELLO's, asked only of firmware that offers them.
    let v2 = hello.map(|h| foxglove_link::hello_v2::read(link.as_ref(), &h));
    rows.push(foxglove_link::hello_v2::row(v2.as_ref()));
    rows.push(foxglove_link::hello_v2::caps_row(hello.as_ref()));
    in_zones(&mut rows, keyboard_zones().as_ref());
    let before = {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let before = kh::failed_lines(&last.rows);
        last.rows = rows.clone();
        last.read_at = Some(SystemTime::now());
        last.reading = false;
        before
    };
    if let Some(line) = log_line(why, &before, &rows) {
        eprintln!("{line}");
    }
    // A new warning or failure, the keyboard's or a feature's, as a notification (#814).
    let mut all = rows.clone();
    all.extend(feature_rows());
    super::health_notice::check(&all);
    Some(rows)
}

/// The connected keyboard's lighting zones (#703): the user's check, else the board profile's LED
/// groups, else the firmware's lamp counts. From the caches; asks the keyboard nothing.
fn keyboard_zones() -> Option<Zones> {
    let board = super::boards::current();
    let firmware = super::devices::firmware_lamp_parts();
    let drawing = super::boards::drawing(board.as_ref());
    super::light_zones::keyboard(board.as_ref(), &drawing, firmware.as_ref())
}

/// The lights self-test rows in the board's own zones (#703): "6 zones per half, ready" in place of
/// the firmware's LED count, from the profile's LED groups or the user's check. Rows stay as the
/// firmware said when only its lamp counts are known (they don't say which keys a lamp lights).
pub fn in_zones(rows: &mut [HealthRow], zones: Option<&Zones>) {
    let Some(z) = zones.filter(|z| z.source != ZoneSource::Reported) else {
        return;
    };
    let live = z.live();
    let Some(&first) = live.first() else {
        return;
    };
    let mirrored = live.len() > 1 && live.iter().all(|&n| n == first);
    let lights = rows.iter_mut().filter(|r| {
        r.subsystem == "self_test" && r.level == Level::Ok && r.item.ends_with(" lights")
    });
    for r in lights {
        let (n, each) = match (mirrored, live.len()) {
            (true, 2) => (first, " per half"),
            (true, _) => (first, " per part"),
            // The row names its half: "Left lights", "Right lights".
            _ => match live.get(usize::from(r.item.starts_with("Right"))) {
                Some(&n) => (n, ""),
                None => continue,
            },
        };
        r.detail = format!("{n} {}{each}, ready", if n == 1 { "zone" } else { "zones" });
    }
}

fn set_reading(on: bool) {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).reading = on;
}

/// "Check now": reads on a thread of its own and repaints when it's in. A click while a read runs
/// does nothing more.
pub fn request_read(ctx: &egui::Context) {
    if snapshot().reading {
        return;
    }
    set_reading(true);
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new()
        .name("health-read".into())
        .spawn(move || {
            if read_now(Why::Asked).is_none() {
                set_reading(false);
            }
            ctx.request_repaint();
        });
}

/// Reads once on each keyboard connect (the devices bus): the log's line, and fresh rows for the
/// card. Started once with the app (main.rs).
pub fn start() {
    if super::repaint_trace::disabled("health") {
        return;
    }
    register("art_keys", super::art_keys_health::rows_now); // #701
    register("dynamic_lighting", super::lamp_health::rows_now); // #691
    register("lighting_heal", super::lights_heal::row_now);
    register("wallpaper_sync", super::wallpaper_sync_health::rows_now); // #586
    register("art_playlist", super::art_health::rows); // #522, #521
    register("typing_art", super::typing_art::rows_now); // #886
    register("keymap", super::keymap_health::rows_now); // #582, #583
    register("via_writes", super::via_host::health_rows); // #581
    register("knob", super::knob_health::rows_now); // #719
    register("hold_lease", super::hold_lease::rows_now); // #847
    register("lights_owner", super::lights_owner::rows_now); // #491
    register("plugin_signing", super::plugin_trust::health_rows); // #381
    register("plugin_catalog_expiry", super::plugin_trust::expiry_rows); // #785
    register("settings", super::store::health_rows); // #741
    register("live_feed", super::live_feed::health_rows); // stale pairing token
    let events = super::services::First::new(super::devices::bus().subscribe(false));
    let _ = super::services::spawn_supervised("health", move || {
        let events = events.take_or(|| super::devices::bus().subscribe(false));
        for e in events {
            if e.event == foxglove_devices::DeviceEvent::Connected
                && super::devices::device()
                    .is_some_and(|d| d.info().id.to_string() == e.device.to_string())
            {
                relay_settle();
                read_now(Why::Connect);
            }
        }
    });
}

/// How long a connect's read waits for the relay to the right half: it comes up ~20 s after the
/// split link (discovery), and a read before then would only say "no relay link".
const RELAY_SETTLE: std::time::Duration = std::time::Duration::from_secs(45);

/// How long a read that found the right half silent waits for the relay-ready event before it
/// calls the silence a failure (#944).
const RELAY_GRACE: std::time::Duration = std::time::Duration::from_secs(30);

/// Waits (on the link's events, `art::wait_relay_ready`) until the relay is up or
/// [`RELAY_SETTLE`] passed, on a keyboard with the relay; at once otherwise.
fn relay_settle() {
    let Some(device) = super::devices::device() else {
        return;
    };
    let link = device.link().clone();
    let relay = link
        .state()
        .connected
        .and_then(|c| c.hello)
        .is_some_and(|h| h.capabilities & foxglove_link::protocol::capabilities::ART_RELAY != 0);
    if relay {
        let _ = foxglove_link::art::wait_relay_ready(&link, RELAY_SETTLE);
    }
}

/// Copy diagnostics' lines: every row, the worst first, then what the error codes say
/// (`codes`, [`foxglove_link::diag::report_lines`]). A row's code ends its line.
pub fn diagnostics_lines(rows: &[HealthRow], codes: &[String]) -> Vec<String> {
    let mut rows: Vec<&HealthRow> = rows.iter().collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.level));
    rows.into_iter()
        .map(|r| {
            let code = r.code.map_or(String::new(), |c| format!(" [{}]", c.id()));
            format!("{:<8}{}{code}", r.level.word(), r.line())
        })
        .chain(codes.iter().cloned())
        .collect()
}

/// The card's rows, grouped: failed first, then warnings, then OK, each in the order they came.
pub fn ordered(rows: &[HealthRow]) -> Vec<HealthRow> {
    let mut out = rows.to_vec();
    out.sort_by_key(|r| std::cmp::Reverse(r.level)); // stable: keeps the order within a level
    out
}

/// What the card draws: the rows and the state of the last read.
#[derive(Clone, Debug, Default)]
pub struct View {
    pub rows: Vec<HealthRow>,
    /// "Checked 10:42" or "Not checked yet".
    pub when: String,
    pub reading: bool,
    pub keyboard: bool,
}

/// The card's view now.
pub fn view() -> View {
    let s = snapshot();
    let mut rows = s.rows;
    rows.extend(feature_rows());
    View {
        rows: ordered(&rows),
        when: s.read_at.map_or("Not checked yet".into(), |t| {
            let secs = t.elapsed().map_or(0, |d| d.as_secs());
            if secs < 60 {
                "Checked just now".into()
            } else {
                format!("Checked {} ago", kh::duration_words(secs as u32))
            }
        }),
        reading: s.reading,
        keyboard: super::devices::host_link().is_some(),
    }
}

/// The App page's "Keyboard health" card: one line per feature, OK / warning / failed and why.
pub fn group(ui: &mut egui::Ui) {
    let v = view();
    if draw(ui, &v) {
        request_read(ui.ctx());
    }
}

/// Draws `v`; true when "Check now" was clicked.
pub fn draw(ui: &mut egui::Ui, v: &View) -> bool {
    use egui::RichText;
    let mut clicked = false;
    super::settings_ui::section(ui, "Keyboard health", |ui| {
        let p = super::theme::palette(ui);
        ui.horizontal_wrapped(|ui| {
            let button = ui.add_enabled(
                v.keyboard && !v.reading,
                egui::Button::new(if v.reading {
                    "Checking…"
                } else {
                    "Check now"
                }),
            );
            clicked = button
                .on_hover_text("Asks both halves how each part has done since they started")
                .clicked();
            ui.label(RichText::new(&v.when).color(p.muted));
        });
        if v.rows.is_empty() {
            ui.label(
                RichText::new(if v.keyboard {
                    "Not checked yet: Check now asks the keyboard."
                } else {
                    "No keyboard with Foxglove's firmware is connected."
                })
                .color(p.muted),
            );
            return;
        }
        ui.add_space(4.0);
        egui::Grid::new("keyboard-health")
            .num_columns(2)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                for r in &v.rows {
                    let (word, colour) = match r.level {
                        Level::Ok => ("OK", p.ok),
                        Level::Warn => ("Warning", p.warn),
                        Level::Fail => ("Failed", p.danger),
                    };
                    ui.label(RichText::new(word).color(colour).strong());
                    ui.add(egui::Label::new(r.line()).wrap());
                    ui.end_row();
                }
            });
    });
    clicked
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::Cell;
    use std::time::Duration;

    fn row(item: &str, level: Level, detail: &str) -> HealthRow {
        HealthRow::new("screens", item, level, detail)
    }

    /// What the review images show: a keyboard with a failing right screen and a slow relay.
    pub fn sample() -> View {
        View {
            rows: ordered(&[
                row("Left half", Level::Ok, "firmware 0.1.0 (dev) c068bcc, up 2 h 4 min, last reset: power on"),
                row("Right half", Level::Ok, "firmware 0.1.0 (dev) c068bcc, up 2 h 4 min, last reset: a software reset (a flash, the bootloader or a reset key)"),
                row("Right screen", Level::Fail, "5 art pushes failed (relay timeout or write failure)"),
                row("Relay to the right half", Level::Warn, "2 requests timed out"),
                row("Reports to the PC", Level::Ok, "no problems since start"),
                row("Left screen", Level::Ok, "started"),
                row("Right lights", Level::Ok, "6 zones per half, ready"),
                row("Link between the halves", Level::Warn, "Left half saw it drop 3 times"),
                row("Stay awake", Level::Ok, "held awake: the PC is on"),
                HealthRow::new("screens.art_keys", "Art keys", Level::Ok, "Foxglove holds them: 12 presses, 12 stepped"),
            ]),
            when: "Checked just now".into(),
            reading: false,
            keyboard: true,
        }
    }

    pub fn sample_none() -> View {
        View::default()
    }

    /// A keyboard for the drop marks: both halves answer with `drops`, except that while
    /// `right_silent` the right's request goes unanswered and the link counts it.
    #[derive(Default)]
    struct Halves {
        drops: Cell<u16>,
        right_silent: Cell<bool>,
        unanswered: Cell<u32>,
    }

    impl foxglove_link::Transport for Halves {
        fn send(&self, _: &[u8]) -> anyhow::Result<()> {
            anyhow::bail!("unexpected send")
        }

        fn request(
            &self,
            report: &[u8],
            _: u8,
            _: u8,
            _: Duration,
        ) -> anyhow::Result<[u8; foxglove_link::protocol::REPORT]> {
            let (half, chunk) = (report[2], report[3]);
            if half == 1 && self.right_silent.get() {
                self.unanswered.set(self.unanswered.get() + 1);
                anyhow::bail!("no reply from the keyboard");
            }
            let block = kh::Block {
                version: 1,
                half,
                uptime_s: 100,
                hid_reply_drops: self.drops.get(),
                ..kh::Block::default()
            };
            Ok(block.replies(1)[usize::from(chunk)])
        }
    }

    /// #1548: the right's request that goes unanswered after the left was read belongs to the next
    /// rise, unless the relay grace's second read, which starts after it, is the one kept.
    #[test]
    fn a_rise_counts_the_right_halfs_unanswered_request_of_the_read_before() {
        let capabilities = foxglove_link::protocol::capabilities::HEALTH
            | foxglove_link::protocol::capabilities::ART_RELAY;
        let link = Arc::new(());
        for (ready, since) in [(false, 1), (true, 0)] {
            let keyboard = Halves::default();
            let mut slot = None;
            let mut read = |drops: u16, silent: bool| {
                keyboard.drops.set(drops);
                keyboard.right_silent.set(silent);
                let (_, mark) = read_kept(
                    &keyboard,
                    capabilities,
                    || (1, keyboard.unanswered.get()),
                    |_| {
                        keyboard.right_silent.set(false);
                        ready
                    },
                );
                note_drops(&mut slot, &link, mark.expect("the left answered"))
            };
            assert_eq!(read(3, true), None);
            let line = read(4, false).expect("a rise");
            assert!(
                line.ends_with(&format!("requests unanswered since: {since})")),
                "{line}"
            );
        }
    }

    #[test]
    fn marks_from_another_link_are_not_compared() {
        let mark = |drops| kh::DropMark {
            drops,
            uptime_s: 100,
            at: std::time::Instant::now(),
            connection: 1,
            unanswered: 0,
        };
        let (one, other) = (Arc::new(()), Arc::new(()));
        let mut slot = None;
        assert_eq!(note_drops(&mut slot, &one, mark(1)), None);
        assert_eq!(note_drops(&mut slot, &other, mark(2)), None);
        assert!(note_drops(&mut slot, &other, mark(3)).is_some());
        assert_eq!(note_drops(&mut slot, &other, mark(3)), None);
    }

    /// The lights row says the board profile's zones (the Corne: 6 column groups per half), not
    /// the firmware's 21 LEDs; with only the firmware's counts it keeps the LEDs.
    #[test]
    fn the_lights_row_says_the_profiles_zones() {
        let board = super::super::boards::Board::parse(include_str!(
            "../../resources/boards/eyelash-corne.toml"
        ))
        .unwrap();
        let drawing = board.drawing.clone().unwrap_or_default();
        let zones = super::super::light_zones::keyboard(Some(&board), &drawing, None);
        let sample = || {
            vec![
                HealthRow::new("self_test", "Right lights", Level::Ok, "21 LEDs ready"),
                HealthRow::new("self_test", "Right screen", Level::Ok, "started"),
            ]
        };
        let mut rows = sample();
        in_zones(&mut rows, zones.as_ref());
        assert_eq!(rows[0].detail, "6 zones per half, ready");
        assert_eq!(rows[1].detail, "started");
        let reported = Zones::from_report(&[21, 21]);
        let mut rows = sample();
        in_zones(&mut rows, Some(&reported));
        assert_eq!(rows[0].detail, "21 LEDs ready");
        let mut rows = sample();
        in_zones(&mut rows, None);
        assert_eq!(rows[0].detail, "21 LEDs ready");
    }

    #[test]
    fn failed_rows_come_first_and_keep_their_order() {
        let rows = ordered(&[
            row("a", Level::Ok, ""),
            row("b", Level::Fail, ""),
            row("c", Level::Warn, ""),
            row("d", Level::Fail, ""),
        ]);
        let items: Vec<&str> = rows.iter().map(|r| r.item.as_str()).collect();
        assert_eq!(items, ["b", "d", "c", "a"]);
    }

    #[test]
    fn the_log_speaks_on_connect_and_when_failed_changes() {
        let ok = vec![row("Right screen", Level::Ok, "no problems since start")];
        let bad = vec![row(
            "Right screen",
            Level::Fail,
            "5 art pushes failed (relay timeout)",
        )];
        let line = log_line(Why::Connect, &[], &ok).unwrap();
        assert!(
            line.starts_with("Foxglove: on connect, keyboard health OK"),
            "{line}"
        );
        assert_eq!(log_line(Why::Asked, &[], &ok), None, "nothing changed");
        let line = log_line(Why::Asked, &[], &bad).unwrap();
        assert_eq!(
            line,
            "Foxglove: keyboard health failed: Right screen: 5 art pushes failed (relay timeout)"
        );
        let before = kh::failed_lines(&bad);
        assert_eq!(
            log_line(Why::Asked, &before, &bad),
            None,
            "the same failure again"
        );
        assert_eq!(
            log_line(Why::Asked, &before, &ok).unwrap(),
            "Foxglove: keyboard health: nothing failed now"
        );
    }

    #[test]
    fn features_register_rows_once_by_name() {
        fn mine() -> Vec<HealthRow> {
            vec![HealthRow::new(
                "screens.art_keys",
                "Art keys",
                Level::Warn,
                "not held",
            )]
        }
        register("test-art-keys", mine);
        register("test-art-keys", mine);
        let rows: Vec<HealthRow> = feature_rows()
            .into_iter()
            .filter(|r| r.item == "Art keys")
            .collect();
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn diagnostics_put_the_worst_first() {
        let lines = diagnostics_lines(
            &[
                row("Left screen", Level::Ok, "started"),
                row(
                    "Right screen",
                    Level::Fail,
                    "2 art pushes failed (relay timeout)",
                ),
            ],
            &[],
        );
        assert_eq!(
            lines[0],
            "failed  Right screen: 2 art pushes failed (relay timeout)"
        );
        assert_eq!(lines[1], "OK      Left screen: started");
    }

    #[test]
    fn diagnostics_print_the_codes_after_the_words() {
        let mut board = diag::Board::new();
        board.raise(
            Code::PopDraw001,
            Because::Input("window_state"),
            "popup knob",
        );
        board.raise(
            Code::KbdRelay001,
            Because::Input("right_half_read"),
            r"secret abc C:\Users\Name\x",
        );
        let rows = [row("Right half", Level::Fail, "no reading").with_code(Code::KbdRelay001)];
        let lines = diagnostics_lines(&rows, &board.report_lines());
        assert_eq!(lines[0], "failed  Right half: no reading [KBD-RELAY-001]");
        let all = lines.join("\n");
        assert!(all.contains("[KBD-RELAY-001; (removed)]"), "{all}");
        assert!(all.contains("[POP-DRAW-001; popup knob]"), "{all}");
        for secret in ["abc", "Users", "Name"] {
            assert!(!all.contains(secret), "{secret}: {all}");
        }
    }

    #[test]
    fn the_relay_code_follows_the_change_not_the_running_total() {
        let half = |uptime_s, relay_timeouts| kh::Block {
            uptime_s,
            relay_timeouts,
            ..kh::Block::default()
        };
        let report = |l, right_ok: bool| kh::Report {
            left: Ok(l),
            right: if right_ok {
                Ok(kh::Block::default())
            } else {
                Err(kh::ReadError::RightTimeout)
            },
        };
        let (link, other) = (Arc::new(()), Arc::new(()));
        let mut mark = None;
        let mut find = |link: &Arc<()>, r: kh::Report| relay_finding(&mut mark, link, &r);
        // An old total at the first read is not a failure now.
        assert_eq!(find(&link, report(half(10, 7), true)), Relay::Answering);
        assert_eq!(find(&link, report(half(20, 7), true)), Relay::Answering);
        assert!(matches!(
            find(&link, report(half(30, 9), true)),
            Relay::Silent("relay_timeouts", d) if d.ends_with(": 2")
        ));
        // Another link, or a half that restarted: the counts don't compare.
        assert_eq!(find(&other, report(half(40, 20), true)), Relay::Answering);
        assert_eq!(find(&other, report(half(5, 30), true)), Relay::Answering);
        assert!(matches!(
            find(&other, report(half(50, 30), false)),
            Relay::Silent("right_half_read", _)
        ));
        let no_left = kh::Report {
            left: Err(kh::ReadError::Busy),
            right: Err(kh::ReadError::Busy),
        };
        assert_eq!(find(&other, no_left), Relay::Unknown);
    }
}
