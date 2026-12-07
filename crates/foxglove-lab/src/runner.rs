//! Bounded execution. Unknown firmware features fail closed before any injection.
use crate::{
    behaviors::Catalog,
    changes::{Change, Item},
    host::Verdict,
    report::{CaseResult, Status, StepResult},
    screen,
    spec::{Case, Invoke, Step},
};
use anyhow::{bail, ensure, Result};
use foxglove_link::{
    art,
    link::{Link, Subscription},
    panel,
    protocol::{self, capabilities as caps, Hello, InvokeStatus},
    settings, Transport,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

/// A step that couldn't run because a precondition outside the test isn't met (reported as
/// BLOCKED, not FAIL).
#[derive(Debug)]
pub struct Blocked(pub String);
impl std::fmt::Display for Blocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Blocked {}

const POSITION: u8 = 0x05;

/// Keymap positions wired to the right half (matrix columns 7-13 in the Eyelash Corne
/// transform; tests/zmk-sim/common/matrix.dtsi has the same map).
pub const RIGHT_POSITIONS: [u8; 23] = [
    6, 7, 8, 9, 10, 11, 12, 19, 20, 21, 22, 23, 24, 25, 26, 27, 35, 36, 37, 38, 39, 40, 41,
];
pub fn is_right(pos: u8) -> bool {
    RIGHT_POSITIONS.contains(&pos) || (45..=47).contains(&pos)
}

/// What a step the app refused for want of the user's yes needs (#1449).
const NOT_ALLOWED: &str = "Foxglove didn't let foxglove-lab do this. If it's waiting in Foxglove, \
     Settings, Other apps on this PC, allow it, then run the step again.";

/// An app API error, BLOCKED when the running app doesn't speak the lab's API (a lab/app pair
/// from different trees, #669's gate), doesn't let the lab make the call, or runs inside Hideout,
/// which doesn't pass the call to it (#1736), else as it came. A refusal by Hideout keeps the
/// hub's words: they name the permission and where to allow it.
fn app_error(path: &str, e: anyhow::Error) -> anyhow::Error {
    if let Some(d) = e.downcast_ref::<crate::app_api::Denied>() {
        if d.hosted {
            Blocked(format!("{path}: {d}")).into()
        } else {
            Blocked(NOT_ALLOWED.into()).into()
        }
    } else if e
        .downcast_ref::<crate::app_api::VersionMismatch>()
        .is_some()
        || e.downcast_ref::<crate::app_api::NotShared>().is_some()
    {
        Blocked(format!("{path}: {e:#}")).into()
    } else {
        anyhow::anyhow!("{path}: {e:#}")
    }
}

pub trait Device: Transport {
    fn layer(&self, timeout: Duration) -> Result<Option<u32>>;
    /// Unsolicited art-key events (D7 8D 01 <dir>, #302), from now on; `None` where the device
    /// can't deliver unsolicited reports.
    fn art_key_events(&self) -> Option<Events> {
        None
    }
    /// Art relay reports (D6 8x with the relay status: STATUS, SELECT, COMMIT, ...) as they
    /// arrive from now on: the left's relay events (HELLO bit 3) and the replies to every
    /// client's art commands, which Windows hands to each open handle of the HID collection
    /// (so the app's own push or select loop is heard too). `None` where the device can't
    /// deliver reports it didn't ask for.
    fn art_status_events(&self) -> Option<Events> {
        None
    }
}
/// Reports collected from the link until dropped.
pub struct Events {
    pub rx: std::sync::mpsc::Receiver<[u8; 32]>,
    _watch: Option<foxglove_link::link::EventSubscription>,
}
impl Events {
    /// Reports from a channel with no link behind it (offline tests' fake devices).
    pub fn from_channel(rx: std::sync::mpsc::Receiver<[u8; 32]>) -> Self {
        Self { rx, _watch: None }
    }
}
pub struct Hardware {
    pub link: Link,
    pub layers: Subscription,
    generation: u64,
}
impl Hardware {
    pub fn new(link: Link) -> Self {
        let generation = link.state().generation;
        let layers = link.subscribe(|r| r.first() == Some(&0xff));
        Self {
            link,
            layers,
            generation,
        }
    }
    fn check_connection(&self) -> Result<()> {
        let state = self.link.state();
        ensure!(
            state.connected.is_some() && state.generation == self.generation,
            "keyboard disconnected or reconnected; start a new run"
        );
        Ok(())
    }
}
impl Transport for Hardware {
    fn send(&self, r: &[u8]) -> Result<()> {
        self.check_connection()?;
        self.link.send(r)
    }
    fn request(&self, r: &[u8], p: u8, c: u8, t: Duration) -> Result<[u8; 32]> {
        self.check_connection()?;
        let result = self.link.request(r, p, c, t)?;
        self.check_connection()?;
        Ok(result)
    }
}
impl Device for Hardware {
    fn art_key_events(&self) -> Option<Events> {
        // Every incoming report: the link's dispatcher drops unsolicited replies before plain
        // subscribers see them.
        let (tx, rx) = std::sync::mpsc::channel();
        let watch = self.link.subscribe_reports(move |_, r| {
            if protocol::art_key_event(r).is_some() {
                let _ = tx.send(*r);
            }
        });
        Some(Events {
            rx,
            _watch: Some(watch),
        })
    }
    fn art_status_events(&self) -> Option<Events> {
        let (tx, rx) = std::sync::mpsc::channel();
        let watch = self.link.subscribe_reports(move |_, r| {
            if is_art_status(r) {
                let _ = tx.send(*r);
            }
        });
        Some(Events {
            rx,
            _watch: Some(watch),
        })
    }
    fn layer(&self, timeout: Duration) -> Result<Option<u32>> {
        self.check_connection()?;
        match self.layers.recv_timeout(timeout) {
            Ok(r) => {
                let n = usize::from(r[1]);
                ensure!((1..=4).contains(&n), "invalid layer mask size");
                let mask = |at| {
                    r[at..at + n]
                        .iter()
                        .rev()
                        .fold(0u32, |m, b| m << 8 | u32::from(*b))
                };
                Ok(Some(mask(2) | mask(2 + n)))
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}

/// Whether `r` is an art relay reply that carries the relay status (art_command in host_link.c:
/// every reply but SLOT's D6 87, which has its own layout; DATA has no reply).
pub fn is_art_status(r: &[u8; 32]) -> bool {
    use protocol::art;
    r[0] == protocol::ART
        && r[1] & 0x80 != 0
        && [
            art::BEGIN,
            art::COMMIT,
            art::SELECT,
            art::STATUS,
            art::SAVE,
            art::ERASE,
        ]
        .contains(&(r[1] & 0x7f))
}

/// #851: the sets the board's own art step visits, in order, as the left builds its list
/// (art_relay_central.c): the built-ins 0..set_count, then set_count + n for each kept slot n
/// that holds a set (flash_used bit n; a right before status version 3 reports none), below
/// INT8_MAX. The step wraps from the last back to the first.
pub fn art_step_order(s: &protocol::ArtStatus) -> Vec<i8> {
    let count = u16::from(s.right_set_count);
    let built_in = 0..count;
    let kept = (0..8u16)
        .filter(|n| s.flash_used & (1 << n) != 0)
        .map(|n| count + n);
    built_in
        .chain(kept)
        .filter(|&set| set < i8::MAX as u16)
        .map(|set| set as i8)
        .collect()
}

/// Where `presses` steps in direction `dir` (1 next, -1 previous) land, one set a press, going
/// round `order` from `start`. None when `start` isn't in it.
pub fn art_step_landings(order: &[i8], start: i8, dir: i8, presses: usize) -> Option<Vec<i8>> {
    let n = order.len();
    let mut i = order.iter().position(|&s| s == start)?;
    Some(
        (0..presses)
            .map(|_| {
                i = if dir > 0 {
                    (i + 1) % n
                } else {
                    (i + n - 1) % n
                };
                order[i]
            })
            .collect(),
    )
}

/// Whether the left's relay is in the middle of another job: a SELECT now would be refused
/// (PUSHING, -EBUSY in art_relay_select, with no error in the reply) or would cut another
/// client's blob short (RECEIVING).
pub fn left_busy(s: &protocol::ArtStatus) -> bool {
    use protocol::left_state;
    s.state == left_state::PUSHING || s.state == left_state::RECEIVING
}

/// How long the right's redraw count must hold before note_right_redraws takes it (#618): longer
/// than the 900 ms between a redraw's two shots (peripheral_status.c).
const REDRAW_SETTLE: Duration = Duration::from_millis(1200);

/// For a redraw count that didn't move (#618): the right's count reaches the PC only through the
/// left's relay reads, so a relay request that stays in flight with nothing answered (HELLO's
/// art_relay_debug, before and after the wait: byte 6 in flight, byte 5 answered) means the
/// left's relay queue is stuck and the right wasn't asked; not that it didn't redraw. Since the
/// left lets go of an unanswered request and goes on with a second slot, byte 6 can read 2.
fn relay_stuck_note(before: Option<[u8; 10]>, after: Option<[u8; 10]>) -> String {
    match (before, after) {
        (Some(b), Some(a)) if b[6] >= 1 && a[6] >= 1 && b[5] == a[5] => format!(
            "; the left's relay is stuck: a request in flight the whole wait with none answered \
             (HELLO debug: in flight {}, answered {}, timeouts {}), so the count wasn't read \
             again, the right may well have redrawn",
            a[6], a[5], a[4]
        ),
        _ => String::new(),
    }
}

/// Capabilities come only from HELLO's capability bits, never from the version number.
/// Position presses also need the refusal bit: a press resolves through whatever layers are
/// active, so the firmware must be known to refuse bt/out/reset/bootloader/soft_off.
pub fn unsupported(requirement: &str, hello: &Hello) -> Option<String> {
    let has = |bit| hello.capabilities & bit != 0;
    let reason = match requirement {
        "invoke_refusal" if has(caps::INVOKE_REFUSES) => return None,
        "invoke_refusal" => {
            "firmware doesn't advertise INVOKE refusal (HELLO bit 7); unsafe request was not sent"
        }
        // Firmware new enough to report its build (#133); the &bt refusal fix (#142) landed
        // with it, so the &bt cases also only send BT_SEL to the profile already in use.
        // The PC's lock state, checked when the case starts (Runner::locked).
        "unlocked" => return None,
        // Foxglove draws the Info screen (the clock, the PC load): checked as the case starts
        // (Runner::app_panel), since it's the app and the PC, not the firmware.
        "app_panel" => return None,
        "build_info" if has(caps::BUILD_INFO) => return None,
        "build_info" => "firmware doesn't report its build (HELLO bit 12)",
        "screen_readback" if has(caps::SCREEN) => return None,
        "screen_readback" => "firmware has no screen readback (HELLO bit 6, #67)",
        "activity_relay" if has(caps::ACTIVITY_RELAY) => return None,
        "activity_relay" => "the left doesn't relay its activity to the right (HELLO bit 23, #603)",
        "rgb_shown" if has(caps::RGB_SHOWN) => return None,
        "rgb_shown" => "RGB_STATE doesn't say what the LEDs show (HELLO bit 24, #605)",
        "right_redraws" if has(caps::RIGHT_REDRAWS) => return None,
        "right_redraws" => "the left doesn't report the right's redraw count (HELLO bit 25, #618)",
        "art_keys" if has(caps::ART_KEYS) => return None,
        "art_keys" => "firmware has no art keys (HELLO bit 16, #302)",
        "position_press" if has(caps::POSITION) && has(caps::INVOKE_REFUSES) => return None,
        "position_press" => {
            "firmware has no position press with refusal (HELLO bits 5 and 7; test-hooks build)"
        }
        "lamp_parts" if has(caps::LAMP_PARTS) => return None,
        "lamp_parts" => "firmware has no LAMP_PARTS (HELLO bit 22), so no LampArray counters",
        r if r.starts_with("host_link>=") => {
            if r[11..].parse::<u8>().is_ok_and(|v| hello.version >= v) {
                return None;
            }
            "host_link version requirement unmet"
        }
        _ => "unknown capability",
    };
    Some(reason.into())
}

pub struct Runner<'a, D: Device> {
    pub device: &'a D,
    pub catalog: &'a Catalog,
    pub hello: Hello,
    pub cancelled: Arc<AtomicBool>,
    pub non_interactive: bool,
    pub out: &'a Path,
    /// Where goldens named in specs live (tests/hil, relative to the repository root).
    pub golden_dir: PathBuf,
    held_until: Option<Instant>,
    /// Positions this case pressed down and hasn't released yet; released in cleanup.
    held_positions: Vec<u8>,
    /// Files (relative to `out`) the current step saved for the report.
    attachments: Vec<String>,
    /// screens.ini as it was before this case changed it; put back in cleanup.
    screens_ini: Option<(PathBuf, Option<Vec<u8>>)>,
    /// File-name prefix for this case's attachments.
    case_name: String,
    /// The last capture_screen per half in this case: expect_screen_change compares with it.
    baselines: std::collections::HashMap<String, image::GrayImage>,
    /// Whether the PC is locked, for cases that require "unlocked" (tests swap it out).
    pub locked: fn() -> bool,
    /// Why Foxglove isn't drawing the Info screen now (not running, drive_left off, a layout
    /// without a clock, or away: locked or display off, #410), or None when it is; for cases that
    /// require "app_panel" (tests swap it out).
    pub app_panel: fn() -> Option<String>,
    /// The current case requires "app_panel": a screen that didn't change is BLOCKED, not FAIL,
    /// when the app stopped drawing it mid-case (the display went off, #618 follow-up #678).
    needs_panel: bool,
    /// The right's redraw count at the case's note_right_redraws (#618).
    redraw_note: Option<u32>,
    /// The LampArray's counters at the case's note_lamp_array (#179).
    lamparray_note: Option<protocol::LampArrayState>,
    /// Where key presses are recorded as the harness's own input (`injections`, #618); None
    /// records nothing (offline tests). `foxglove-lab run` sets the shared file.
    pub injections: Option<PathBuf>,
    /// The running app's local API, while the app runs (#618): built-in art selects go through
    /// `art.select` then, because the app puts its own choice back after a direct SELECT (#622).
    /// `None`: the app isn't running, so SELECT goes to the keyboard directly.
    pub app: Option<&'a dyn crate::app_api::AppArt>,
    /// The PC state before this case's first `pc_away` (pc_hold.rs); put back in cleanup.
    pc_saved: Option<crate::pc_hold::Saved<'a, D>>,
    /// An art_key step asked for the art-key opt-in (D7 0D 01) and hasn't ended it yet (not
    /// `keep_opt_in`); cleanup sends D7 0D 00 (#864).
    art_keys_on: bool,
    /// Where the way back for each thing a step changes on the keyboard is noted before the
    /// change (changes.rs, #1449); None notes nothing (offline tests). `foxglove-lab run` sets it.
    pub changes: Option<crate::changes::Changes>,
}
impl<'a, D: Device> Runner<'a, D> {
    pub fn new(
        device: &'a D,
        catalog: &'a Catalog,
        hello: Hello,
        cancelled: Arc<AtomicBool>,
        non_interactive: bool,
        out: &'a Path,
    ) -> Self {
        Self {
            device,
            catalog,
            hello,
            cancelled,
            non_interactive,
            out,
            golden_dir: PathBuf::from("tests/hil"),
            held_until: None,
            held_positions: Vec::new(),
            attachments: Vec::new(),
            baselines: Default::default(),
            case_name: String::new(),
            screens_ini: None,
            locked: crate::platform::locked,
            app_panel: crate::host::app_panel_now,
            needs_panel: false,
            redraw_note: None,
            lamparray_note: None,
            injections: None,
            app: None,
            pc_saved: None,
            art_keys_on: false,
            changes: None,
        }
    }
    /// Notes the way back before a step changes something (changes.rs). BLOCKED, with nothing
    /// changed, when it can't be put on record.
    fn changing(&mut self, change: Change) -> Result<()> {
        match self.changes.as_mut() {
            Some(c) => c
                .changing(change)
                .map_err(|e| Blocked(format!("{e:#}")).into()),
            None => Ok(()),
        }
    }
    fn put_back(&mut self, item: Item) {
        if let Some(c) = self.changes.as_mut() {
            c.put_back(item);
        }
    }
    /// The run's end, after its own restores: what the keyboard reads back as before leaves the
    /// note, and the rest is said (changes.rs).
    pub fn settle_changes(&mut self) {
        if let Some(c) = self.changes.as_mut() {
            c.check_back(self.device);
        }
    }
    fn check(&self) -> Result<()> {
        ensure!(
            !self.cancelled.load(Ordering::Relaxed),
            "interrupted by Ctrl-C"
        );
        Ok(())
    }
    fn wait(&self, ms: u64, mut check: impl FnMut() -> Result<(bool, String)>) -> Result<String> {
        let end = Instant::now() + Duration::from_millis(ms);
        loop {
            self.check()?;
            let (matches, actual) = check()?;
            if matches {
                return Ok(actual);
            }
            ensure!(
                Instant::now() < end,
                "timeout after {ms} ms; last actual: {actual}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn resolve(&self, i: &Invoke) -> Result<u16> {
        i.local_id.or_else(|| i.behavior.as_ref().and_then(|b| self.catalog.ids.get(b.trim_start_matches('&')).copied())).ok_or_else(|| anyhow::anyhow!("behavior {:?} absent from cached Studio metadata; provide local_id or --keymap",i.behavior))
    }
    fn invoke(&mut self, i: &Invoke, typing: bool) -> Result<String> {
        i.validate()?;
        let id = self.resolve(i)?;
        // Explicit ids are allowed only when metadata proves the safe behavior too.
        let known = |n: &str| self.catalog.ids.get(n) == Some(&id);
        let safe = [
            "mo",
            "tog",
            "to",
            "sl",
            "rgb_ug",
            "bl",
            "ext_power",
            "none",
            "trans",
        ]
        .iter()
        .any(|n| known(n));
        // A dangerous behavior may be sent only as a refusal test, and only to firmware that
        // advertises refusal (HELLO bit 7); the case is BLOCKED before this otherwise.
        let refusal_test =
            i.expect_status == "refused" && unsupported("invoke_refusal", &self.hello).is_none();
        let silent_key = known("kp") && crate::spec::non_typing_key(i.param1) && i.hold_ms <= 200;
        ensure!(
            if typing { known("kp") && i.hold_ms == 0 } else { safe || refusal_test || silent_key },
            "injection blocked: needs verified non-typing behavior (or kp F13-F24), or kp tap inside sink; refusal support unknown"
        );
        self.check()?;
        // Discard prior cases' reports, but retain reports arriving during this invoke.
        for _ in 0..1024 {
            if self.device.layer(Duration::ZERO)?.is_none() {
                break;
            }
        }
        // Acknowledgement follows press, so allow the entire hold after the reply too.
        let prior_release = self.held_until;
        let deadline = Instant::now() + Duration::from_millis(u64::from(i.hold_ms) + 1500);
        self.held_until = Some(prior_release.map_or(deadline, |prior| prior.max(deadline)));
        let _injecting = self.injecting(|| format!("invoke {id} param1={:#x}", i.param1));
        // Busy: the last invoke's release hasn't run yet. A global behavior (&rgb_ug) goes to the
        // right through ZMK's split queue, whose send waits for the right's next listen (slave
        // latency 30 x 7.5 ms) and can hold the release past the 30 ms allowed after the reply
        // (right-relink-keeps-the-lefts-look's "expected ok, actual busy", #618). The firmware
        // refuses a busy invoke without doing anything, so it is asked again: every BUSY_RETRY,
        // for at most BUSY_FOR, unless the case expects busy.
        const BUSY_RETRY: Duration = Duration::from_millis(50);
        const BUSY_FOR: Duration = Duration::from_millis(1500);
        let busy_end = Instant::now() + BUSY_FOR;
        if i.expect_status != "refused" {
            if known("rgb_ug") {
                self.changing(Change::Underglow)?;
            } else if known("bl") || known("ext_power") {
                self.changing(Change::LightKeys)?;
            }
        }
        let mut status = settings::invoke(self.device, id, i.param1, i.param2, i.hold_ms)?;
        while status == InvokeStatus::Busy && i.expect_status != "busy" && Instant::now() < busy_end
        {
            self.check()?;
            std::thread::sleep(BUSY_RETRY);
            status = settings::invoke(self.device, id, i.param1, i.param2, i.hold_ms)?;
        }
        // The firmware schedules release even when the behavior press returns an error.
        if matches!(status, InvokeStatus::Ok | InvokeStatus::BehaviorFailed) {
            let deadline = Instant::now() + Duration::from_millis(u64::from(i.hold_ms) + 30);
            self.held_until = Some(prior_release.map_or(deadline, |prior| prior.max(deadline)));
        } else {
            self.held_until = prior_release;
        }
        let actual = match status {
            InvokeStatus::Ok => "ok",
            InvokeStatus::UnknownBehavior => "unknown_id",
            InvokeStatus::Busy => "busy",
            InvokeStatus::BehaviorFailed => "failed",
            InvokeStatus::NotBuiltIn => "not_built_in",
            InvokeStatus::BadLength => "bad_length",
            InvokeStatus::Refused => "refused",
            InvokeStatus::Other(_) => "unknown_status",
        };
        ensure!(
            actual == i.expect_status,
            "expected {}, actual {actual}",
            i.expect_status
        );
        Ok(format!(
            "local_id={id}, param1={}, param2={}, status={actual}",
            i.param1, i.param2
        ))
    }
    fn art_push(&mut self, a: &crate::spec::ArtPush) -> Result<String> {
        use crate::resilience::{bad_header, push, Cut};
        self.right_ready()?;
        let root = self.golden_dir.join("../..");
        let mut blob = std::fs::read(root.join(&a.blob))
            .map_err(|e| anyhow::anyhow!("blob {}: {e}", a.blob))?;
        ensure!(art::is_blob(&blob), "{} is not an art blob", a.blob);
        if a.corrupt == "header" {
            blob = bad_header(&blob);
        }
        // The left answers from its last relay read and asks again, so the second call is fresh.
        art::status(self.device)?;
        std::thread::sleep(Duration::from_millis(300));
        let before = art::status(self.device)?;
        self.changing(Change::Picture { before: &before })?;
        let cut = match a.cut.as_str() {
            "data" => Cut::Data,
            "commit" => Cut::Commit,
            _ => Cut::None,
        };
        let sent = match push(self.device, &blob, a.corrupt == "crc", cut, a.drop_link) {
            Err(e) if e.to_string().contains("not built in") => {
                return Err(Blocked(e.to_string()).into())
            }
            other => other?,
        };
        let want = |s: &protocol::ArtStatus| {
            s.state == a.expect_left_state
                && (a.expect_errors.is_empty() || a.expect_errors.contains(&s.error))
                && a.expect_right_state.is_none_or(|r| s.right_state == r)
                && (!a.right_keeps_set || s.right_set == before.right_set)
        };
        let end = Instant::now() + Duration::from_millis(a.within_ms);
        loop {
            self.check()?;
            std::thread::sleep(Duration::from_millis(500));
            // Status can time out while the split link is being rebuilt; keep asking.
            if let Ok(s) = art::status(self.device) {
                if want(&s) {
                    return Ok(format!(
                        "{sent}; then {s} (before: right set {})",
                        before.right_set
                    ));
                }
                ensure!(
                    Instant::now() < end,
                    "{sent}; after {} ms: {s} (before: right set {})",
                    a.within_ms,
                    before.right_set
                );
            } else {
                ensure!(
                    Instant::now() < end,
                    "{sent}; no art STATUS reply for {} ms",
                    a.within_ms
                );
            }
        }
    }
    /// Puts on record the way back for the right half's picture, as it shows now.
    fn picture_changing(&mut self) -> Result<()> {
        // The left answers from its last relay read and asks again, so the second call is fresh.
        art::status(self.device)?;
        std::thread::sleep(Duration::from_millis(300));
        let before = art::status(self.device)?;
        self.changing(Change::Picture { before: &before })
    }
    /// #911: backs up, writes, restores or verifies a kept flash place (see `slot_safe`). Never
    /// touches an empty place and never writes one without a verified backup on disk.
    fn art_slot(&mut self, k: &crate::spec::ArtSlot) -> Result<String> {
        use crate::slot_safe as ss;
        self.right_ready()?;
        let dev = ss::Real(self.device);
        let env = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let base = if k.path.is_empty() {
            env("FOXGLOVE_SLOT_READ_BACKUP").unwrap_or_default()
        } else {
            k.path.clone()
        };
        if k.action == "list" {
            ensure!(!base.is_empty(), "art_slot list needs a path");
            let list: Vec<_> = ss::kept(&dev)
                .iter()
                .map(|i| {
                    serde_json::json!({"slot": i.slot, "name": i.name, "len": i.len, "crc": i.crc})
                })
                .collect();
            std::fs::write(&base, serde_json::to_string(&list)?)?;
            return Ok(format!("{} kept place(s)", list.len()));
        }
        ensure!(
            !base.is_empty(),
            "art_slot needs a backup path (path, or FOXGLOVE_SLOT_READ_BACKUP)"
        );
        let want = k
            .slot
            .or_else(|| env("FOXGLOVE_SLOT_READ_SLOT").and_then(|v| v.parse().ok()));
        // A restore must work on a place a failed write left empty, so it does not need it kept.
        let n = match (k.action.as_str(), want) {
            ("restore", Some(n)) => n,
            ("restore", None) => ss::load_meta(&base)?.slot,
            _ => ss::pick(&dev, want)?.slot,
        };
        match k.action.as_str() {
            "backup" => ss::backup(&dev, n, &base),
            "verify" => ss::verify(&dev, n, &base),
            "restore" => {
                let restored = ss::restore(&dev, n, &base, || self.picture_changing())?;
                self.put_back(Item::KeptPlace(n));
                Ok(restored)
            }
            _ => {
                let root = self.golden_dir.join("../..");
                let blob = std::fs::read(root.join(&k.blob))
                    .map_err(|e| anyhow::anyhow!("blob {}: {e}", k.blob))?;
                self.picture_changing()?;
                self.changing(Change::KeptPlace {
                    slot: n,
                    backup: &base,
                })?;
                let msg = ss::write_fixture(&dev, n, &base, &blob, &k.name)?;
                // The live feed reads back the place on screen, so the fixture is shown.
                art::status(self.device)?;
                std::thread::sleep(Duration::from_millis(300));
                let count = art::status(self.device)?.right_set_count;
                art::select_slot(self.device, count, n)?;
                Ok(format!("{msg} and shown"))
            }
        }
    }
    fn art_key(&mut self, k: &crate::spec::ArtKey) -> Result<String> {
        self.right_ready()?;
        let dir: i8 = if k.pos == 11 { 1 } else { -1 };
        let fresh = |runner: &Self| -> Result<protocol::ArtStatus> {
            art::status(runner.device)?;
            std::thread::sleep(Duration::from_millis(300));
            art::status(runner.device)
        };
        let subscribe = |runner: &Self, on: bool| -> Result<()> {
            let r = runner.device.request(
                &protocol::art_keys(on),
                protocol::SETTINGS,
                protocol::settings::ART_KEYS,
                Duration::from_secs(1),
            )?;
            ensure!(
                r[2] == 0 && r[3] == u8::from(on),
                "ART_KEYS {on} answered {:02x?}",
                &r[..4]
            );
            Ok(())
        };
        // An app killed mid-run (the lab's own app restarts) never sends its D7 0D 00 on quit,
        // and the opt-in it left would send these presses to the host. Nothing reads the
        // opt-in back, so there's no found state to restore: off is the board's own state, and
        // the step leaves it off.
        let cleared = !k.subscribed && !k.keep_found_opt_in;
        if cleared {
            subscribe(self, false)?;
        }
        let before = fresh(self)?;
        let events = self
            .device
            .art_key_events()
            .ok_or_else(|| anyhow::anyhow!("this device can't deliver unsolicited reports"))?;
        self.changing(Change::Picture { before: &before })?;
        if k.laps > 0 {
            let laps = self.art_key_laps(k, before, &events)?;
            return Ok(format!(
                "{}{laps}",
                if cleared { "D7 0D 00 sent first; " } else { "" }
            ));
        }
        if k.subscribed {
            // Set first: a D7 0D 01 that wasn't answered may still have turned it on.
            self.art_keys_on = !k.keep_opt_in;
            subscribe(self, true)?;
        }
        let tap = crate::spec::Position {
            pos: k.pos,
            state: "tap".into(),
            hold_ms: 30,
            expect_status: "ok".into(),
        };
        let pressed = self.press(&tap);
        let outcome = (|| -> Result<String> {
            pressed?;
            if k.subscribed {
                let r = events
                    .rx
                    .recv_timeout(Duration::from_secs(2))
                    .map_err(|_| anyhow::anyhow!("no D7 8D 01 event within 2 s"))?;
                ensure!(
                    r[3] as i8 == dir,
                    "event direction {} (wanted {dir})",
                    r[3] as i8
                );
                std::thread::sleep(Duration::from_millis(1500));
                let after = fresh(self)?;
                ensure!(
                    after.right_set == before.right_set,
                    "the art stepped anyway: {} -> {}",
                    before.right_set,
                    after.right_set
                );
                return Ok(format!(
                    "D7 8D 01 {:02X} arrived; the art stayed on set {}",
                    r[3], after.right_set
                ));
            }
            ensure!(
                events.rx.try_recv().is_err(),
                "an art-key event arrived without the opt-in"
            );
            let after = self.board_landing(&before, k.lands_on)?;
            Ok(format!(
                "{}the board stepped the art: set {} -> {} ({after})",
                if cleared { "D7 0D 00 sent first; " } else { "" },
                before.right_set,
                after.right_set
            ))
        })();
        if k.subscribed && !k.keep_opt_in {
            subscribe(self, false)?;
            self.art_keys_on = false;
        }
        outcome
    }
    /// After a board-step press: waits up to 6 s for the right's set to change from `before`'s
    /// and, with `want`, checks it landed there.
    fn board_landing(
        &self,
        before: &protocol::ArtStatus,
        want: Option<i8>,
    ) -> Result<protocol::ArtStatus> {
        let end = Instant::now() + Duration::from_secs(6);
        loop {
            art::status(self.device)?;
            std::thread::sleep(Duration::from_millis(300));
            let after = art::status(self.device)?;
            if after.right_set != before.right_set {
                if let Some(want) = want {
                    ensure!(
                        after.right_set == want,
                        "the board stepped to set {} (wanted {want}) from {}: {after}",
                        after.right_set,
                        before.right_set
                    );
                }
                return Ok(after);
            }
            ensure!(
                Instant::now() < end,
                "the art didn't step within 6 s: {after}"
            );
        }
    }
    /// #851: `k.laps` full laps of the board's own order from the set the right shows now, every
    /// landing checked. Changes no kept place; a full lap ends on the start set, and a failure
    /// selects it again before it's reported.
    fn art_key_laps(
        &mut self,
        k: &crate::spec::ArtKey,
        before: protocol::ArtStatus,
        events: &Events,
    ) -> Result<String> {
        let start = before.right_set;
        if start < 0 {
            return Err(Blocked(format!(
                "the right shows pushed art, which the step would lose (RAM only); run with \
                 built-in or kept art showing ({before})"
            ))
            .into());
        }
        let order = art_step_order(&before);
        let built_in = usize::from(before.right_set_count);
        if order.len() <= built_in {
            return Err(Blocked(format!(
                "the right has no kept places (Screens: Kept: 0), so the step has nothing past \
                 the built-ins to visit; keep one first ({before})"
            ))
            .into());
        }
        let dir: i8 = if k.pos == 11 { 1 } else { -1 };
        let presses = usize::from(k.laps) * order.len();
        let Some(want) = art_step_landings(&order, start, dir, presses) else {
            bail!("the right is on set {start}, which isn't in the board's order {order:?}");
        };
        let tap = crate::spec::Position {
            pos: k.pos,
            state: "tap".into(),
            hold_ms: 30,
            expect_status: "ok".into(),
        };
        let (key, mut at, mut landed) = (if dir > 0 { "P" } else { "O" }, before, Vec::new());
        let mut failure = None;
        for (i, &w) in want.iter().enumerate() {
            let step = (|| -> Result<protocol::ArtStatus> {
                self.press(&tap)?;
                ensure!(
                    events.rx.try_recv().is_err(),
                    "an art-key event arrived without the opt-in"
                );
                self.board_landing(&at, Some(w))
            })();
            match step {
                Ok(s) => {
                    at = s;
                    landed.push(s.right_set);
                }
                Err(e) => {
                    failure = Some(format!("{key} press {} of {presses}: {e}", i + 1));
                    break;
                }
            }
        }
        let kept: Vec<i8> = order[built_in..].to_vec();
        let what = format!(
            "order {order:?} ({built_in} built-in, kept sets {kept:?}); {} laps of {key} \
             ({presses} presses) from set {start} landed on {landed:?}",
            k.laps
        );
        let Some(failure) = failure else {
            return Ok(format!("{what}; back on set {start}, where it started"));
        };
        // Put the start art back (a SELECT works for kept sets too: set_count + slot).
        let restored = match self.select_built_in(start, before.right_set_count, 5000, true) {
            Ok(_) => format!("set {start} selected again"),
            Err(e) => format!("putting set {start} back failed too: {e}"),
        };
        bail!("{failure}; {what}; {restored}")
    }
    fn panel_flood(&mut self, f: &crate::spec::PanelFlood) -> Result<String> {
        use crate::spec::Layer;
        let (w, h) = (self.hello.width, self.hello.height);
        let frames = [0u8, 1].map(|p| crate::resilience::test_frame(w, h, p));
        self.changing(Change::LeftScreen)?;
        let start = Instant::now();
        let (end, mut reports, mut shown, mut presses) =
            (start + Duration::from_secs(f.seconds), 0, 0usize, 0);
        let mut next_press = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end {
            self.check()?;
            reports += panel::show(self.device, &frames[shown % 2], None, w.div_ceil(8))?;
            shown += 1;
            // Paced: sends only queue, so an unpaced loop floods the PC's own queue, not the keyboard.
            let due = start + Duration::from_secs_f64(shown as f64 / f64::from(f.rate.max(1)));
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            if Instant::now() >= next_press {
                // NUMBER held and let go mid-flood, sent without waiting for POSITION's reply (a
                // flooded keyboard may drop replies); the layer reports must follow both ways.
                let raw = |state: u8| self.device.send(&[protocol::SETTINGS, POSITION, 43, state]);
                raw(1)?;
                let down = self.execute(&Step::ExpectLayer(Layer {
                    active_contains: vec![1],
                    top: None,
                    within_ms: 2000,
                    retrigger: None,
                }));
                raw(0)?;
                let up = self.execute(&Step::ExpectLayer(Layer {
                    active_contains: vec![],
                    top: Some(0),
                    within_ms: 2000,
                    retrigger: None,
                }));
                if let Err(e) = down.and(up) {
                    let _ = raw(0);
                    bail!("after {shown} frames, a NUMBER press wasn't followed: {e}");
                }
                presses += 1;
                next_press = Instant::now() + Duration::from_secs(2);
            }
        }
        let last = &frames[(shown + 1) % 2];
        let path = crate::host::expand_env(&f.save);
        std::fs::write(&path, crate::resilience::pbm(w, h, last))?;
        Ok(format!(
            "{shown} frames ({reports} reports) in {} s at {}/s, {presses} layer presses all followed; last frame saved to {path}",
            f.seconds, f.rate
        ))
    }
    fn art_select(&mut self, a: &crate::spec::Art) -> Result<String> {
        self.right_ready()?;
        ensure!(
            a.set >= 0,
            "pick a built-in set (0 or more) so the result can be checked"
        );
        // The left answers from its last relay read and asks again, so the second call is fresh.
        let fresh = |runner: &Self| -> Result<protocol::ArtStatus> {
            art::status(runner.device)?;
            std::thread::sleep(Duration::from_millis(300));
            art::status(runner.device)
        };
        let mut before = fresh(self)?;
        let mut waited = String::new();
        if left_busy(&before) {
            // Another client's relay job (the app's re-apply after a re-link, #618): a SELECT
            // now would be refused without an error, so wait for that job to end first.
            let started = Instant::now();
            self.left_idle(before, a.idle_within_ms)?;
            waited = format!(
                "the left was busy for {} ms first; ",
                started.elapsed().as_millis()
            );
            before = fresh(self)?;
        }
        ensure!(
            a.set < before.right_set_count as i8,
            "set {} out of range: the right has {} built-in sets ({before})",
            a.set,
            before.right_set_count
        );
        if before.right_set < 0 && !a.replace_pushed {
            return Err(Blocked(
                "the right shows pushed art, which a select would lose (RAM only); run with \
                 built-in art showing, or set replace_pushed = true"
                    .into(),
            )
            .into());
        }
        self.changing(Change::Picture { before: &before })?;
        let count = before.right_set_count;
        let (path, actual) = self.select_built_in(a.set, count, a.within_ms, a.direct)?;
        if a.restore && before.right_set >= 0 && before.right_set != a.set {
            self.select_built_in(before.right_set, count, a.within_ms, a.direct)?;
            return Ok(format!(
                "{path}: {waited}{actual}; restored set {}",
                before.right_set
            ));
        }
        Ok(format!("{path}: {waited}{actual}"))
    }
    /// Selects built-in `set` and checks the right shows it; answers with the path taken and
    /// what was read back. While the app runs (`self.app`), through its `art.select`, which
    /// answers once its art job ended, then one fresh D6 STATUS pair and `art.status`;
    /// otherwise, or when `direct` forces it (a select behind the app's back), the D6 SELECT
    /// itself, then STATUS until the right shows the set.
    fn select_built_in(
        &self,
        set: i8,
        count: u8,
        ms: u64,
        direct: bool,
    ) -> Result<(String, String)> {
        let app = self.app.filter(|_| !direct);
        let Some(app) = app else {
            art::select(self.device, set)?;
            let actual = self.wait(ms, || {
                std::thread::sleep(Duration::from_millis(250));
                let s = art::status(self.device)?;
                Ok((s.right_set == set, s.to_string()))
            })?;
            let path = if self.app.is_some() {
                "direct (forced) SELECT (D6 04, direct = true; the app is running)"
            } else {
                "direct SELECT (D6 04; the app isn't running)"
            };
            return Ok((path.into(), actual));
        };
        let label = crate::app_api::built_in_label(count, set);
        let path = format!("through the app's API (art.select {label:?}; the app is running)");
        // The app's own wait for its job (20 s), plus the time asked for.
        let limit = Duration::from_millis(ms) + Duration::from_secs(20);
        app.select_built_in(&label, limit)
            .map_err(|e| app_error(&path, e))?;
        art::status(self.device)?;
        std::thread::sleep(Duration::from_millis(300));
        let s = art::status(self.device)?;
        let shown = app
            .status(Duration::from_secs(5))
            .map_err(|e| app_error(&format!("{path}: art.status"), e))?;
        let says = shown
            .built_in
            .clone()
            .unwrap_or_else(|| format!("no built-in ({})", shown.name.as_deref().unwrap_or("?")));
        ensure!(
            s.right_set == set
                && shown
                    .built_in
                    .as_deref()
                    .is_some_and(|b| b.eq_ignore_ascii_case(&label)),
            "{path}: the right doesn't show set {set}: D6 STATUS {s}; art.status {says}"
        );
        Ok((path, format!("{s}; art.status {says}")))
    }
    /// Waits until the left's relay leaves another job (state PUSHING or RECEIVING) for at most
    /// `ms`. The firmware sends no event when a job ends (host_link_art_status() fires on relay
    /// up/down only), so this waits on the reports themselves: every art relay report that
    /// arrives (the busy client's own STATUS reads while it waits for its job, relay events) is
    /// checked, and nothing is read on a timer. One STATUS read after subscribing gives the
    /// state now; one more at the deadline is the fallback (a job whose client stopped
    /// reading). Fails when the left is still busy then.
    fn left_idle(&self, last: protocol::ArtStatus, ms: u64) -> Result<protocol::ArtStatus> {
        let end = Instant::now() + Duration::from_millis(ms);
        // Subscribed before the read, so a report between the two isn't missed.
        let events = self.device.art_status_events();
        let now = art::status(self.device).unwrap_or(last);
        if !left_busy(&now) {
            return Ok(now);
        }
        if let Some(events) = &events {
            loop {
                self.check()?;
                let left = end.saturating_duration_since(Instant::now());
                match events.rx.recv_timeout(left) {
                    Ok(r) => {
                        let s = protocol::ArtStatus::parse(&r);
                        if !left_busy(&s) {
                            return Ok(s);
                        }
                    }
                    Err(_) => break, // the deadline (or the link stopped)
                }
            }
        } else {
            std::thread::sleep(end.saturating_duration_since(Instant::now()));
        }
        let s = art::status(self.device)?;
        ensure!(
            !left_busy(&s),
            "the left's relay stayed busy for {ms} ms (another client's job?): {s}"
        );
        Ok(s)
    }
    /// D7 05: presses or releases keymap position `p.pos` as if the key moved. Positions on the
    /// right half travel over the relay and come back through the split link.
    fn press(&mut self, p: &crate::spec::Position) -> Result<String> {
        if is_right(p.pos) && p.state != "up" {
            self.right_ready()?;
        }
        let send = |state: u8| -> Result<u8> {
            let r = self.device.request(
                &[protocol::SETTINGS, POSITION, p.pos, state],
                protocol::SETTINGS,
                POSITION,
                Duration::from_secs(4),
            )?;
            ensure!(
                r[3] == p.pos,
                "position reply for {}, wanted {}",
                r[3],
                p.pos
            );
            Ok(r[2])
        };
        let name = |status: u8| match status {
            0 => "ok",
            2 => "busy_or_no_relay",
            3 => "relay_timeout",
            4 => "not_built_in",
            5 => "bad_request",
            6 => "refused",
            _ => "unknown_status",
        };
        let _injecting = self.injecting(|| format!("position {} {}", p.pos, p.state));
        let status = match p.state.as_str() {
            "down" => {
                let s = send(1)?;
                if s == 0 && !self.held_positions.contains(&p.pos) {
                    self.held_positions.push(p.pos);
                }
                s
            }
            "up" => {
                let s = send(0)?;
                // Still held until the up is answered ok: cleanup sends it again (#864).
                if s == 0 {
                    self.held_positions.retain(|&q| q != p.pos);
                }
                s
            }
            _ => {
                let s = send(1)?;
                if s == 0 {
                    std::thread::sleep(Duration::from_millis(u64::from(p.hold_ms)));
                    let up = send(0)?;
                    ensure!(up == 0, "release of {} answered {}", p.pos, name(up));
                }
                s
            }
        };
        ensure!(
            name(status) == p.expect_status,
            "position {} {}: expected {}, actual {}",
            p.pos,
            p.state,
            p.expect_status,
            name(status)
        );
        Ok(format!("position {} {}: {}", p.pos, p.state, name(status)))
    }
    /// Records the key press made while the guard lives as the harness's input (#618).
    fn injecting(&self, what: impl FnOnce() -> String) -> Option<crate::injections::Injection> {
        self.injections
            .as_ref()
            .map(|path| crate::injections::begin_at(path.clone(), what()))
    }
    /// Fails BLOCKED unless the left reports the right half's relay fully up (HELLO right link
    /// 2, relay discovery done). Steps that go to the right half over the relay check this
    /// first, so the harness never presses on a half-set-up split link (#122: poking it there
    /// once left the board not typing).
    fn right_ready(&self) -> Result<()> {
        let h = foxglove_link::panel::hello(self.device)?;
        if h.right_link == 2 && h.discovery == 4 {
            return Ok(());
        }
        Err(Blocked(format!(
            "right half relay not up (right link {}, discovery {}, tries {}); not touching the \
             right half (#122)",
            h.right_link, h.discovery, h.discovery_tries
        ))
        .into())
    }
    fn capture(&self, half: &str) -> Result<image::GrayImage> {
        if half == "right" {
            self.right_ready()?;
        }
        let bits = screen::snapshot(self.device, u8::from(half == "right")).map_err(|e| {
            match e.downcast_ref::<screen::SnapError>() {
                Some(screen::SnapError::NotBuiltIn) => {
                    anyhow::Error::from(Blocked(format!("{half} screen: {e}")))
                }
                _ => e.context(format!("{half} screen snapshot")),
            }
        })?;
        screen::portrait(&bits)
    }
    /// The right half's redraw count as the left last read it (D7 0E; each request starts a
    /// fresher read). BLOCKED when the right doesn't report it (right firmware before #618).
    fn right_redraws(&self) -> Result<u32> {
        let d = settings::battery_dim(self.device, None)?;
        d.right_redraws.ok_or_else(|| {
            Blocked("the right half reports no redraw count (no relay read yet, or right firmware before #618)".into()).into()
        })
    }
    /// Saves a portrait capture as a 4x PNG next to the report and attaches it to the step.
    fn save_png(&mut self, stem: &str, image: &image::GrayImage) -> Result<String> {
        // Prefixed with the case so captures from different cases in one run never overwrite.
        let name = format!("{}-{stem}.png", self.case_name);
        std::fs::write(self.out.join(&name), screen::png(image)?)?;
        self.attachments.push(name.clone());
        Ok(name)
    }
    /// Waits out the bounded firmware release even when cancelled; no unsupported release command.
    /// The `expect_rgb` wait: RGB_STATE (D7 83) with the shown blocks until it matches.
    fn expect_rgb(&self, r: &crate::spec::Rgb) -> Result<String> {
        self.wait(r.within_ms, || {
            let (s, shown) = settings::rgb_output(self.device)?;
            let look = |h: &protocol::RgbHalf| crate::spec::Look {
                hue: h.hue,
                sat: h.sat,
                brightness: h.brightness,
                effect: h.effect,
            };
            Ok((
                s.right.is_some_and(|(right, age)| {
                    age <= r.right_age_max_s
                        && r.right_on.is_none_or(|on| on == right.on)
                        && (!r.right_same_look || look(&right) == look(&s.left))
                }) && r.left_on.is_none_or(|on| on == s.left.on)
                    && r.left_look.is_none_or(|l| l == look(&s.left))
                    && (!r.shown || (shown.left.is_some() && shown.right.is_some())),
                format!("{s:?}, shown {shown:?}"),
            ))
        })
    }
    /// Tells the keyboard the PC is away before an idle wait (pc_hold.rs, #618 after #651): on USB
    /// it otherwise stays lit while the PC is awake. The first one in a case saves the state;
    /// cleanup puts it back. Firmware without PC_STATE (HELLO bit 26) has no hold: nothing sent.
    fn pc_away(&mut self) -> Result<String> {
        if self.hello.capabilities & caps::PC_STATE == 0 {
            return Ok("no PC state on this firmware (HELLO bit 26): nothing holds it lit".into());
        }
        if let Some(saved) = &self.pc_saved {
            return saved.again();
        }
        self.changing(Change::PcAway)?;
        let (saved, line) = crate::pc_hold::Saved::away(self.device)?;
        self.pc_saved = Some(saved);
        Ok(line)
    }
    /// Puts back the PC state a `pc_away` changed, and drops its note once the keyboard took it.
    fn restore_pc_state(&mut self) {
        if let Some(mut saved) = self.pc_saved.take() {
            if saved.restore() {
                self.put_back(Item::PcAway);
            }
        }
    }
    /// The case's end, after any failure too. Returns what it couldn't undo, for the report.
    fn cleanup(&mut self) -> Vec<String> {
        let mut left = Vec::new();
        self.restore_pc_state();
        self.baselines.clear();
        self.redraw_note = None;
        self.lamparray_note = None;
        if let Some((path, original)) = self.screens_ini.take() {
            let _ = match original {
                Some(bytes) => std::fs::write(&path, bytes),
                None => std::fs::remove_file(&path),
            };
        }
        let held = std::mem::take(&mut self.held_positions);
        let _injecting = (!held.is_empty()).then(|| self.injecting(|| format!("release {held:?}")));
        for pos in held.into_iter().rev() {
            // A right-half up goes over the relay, which can answer busy (2) or relay timeout
            // (3) right after a failed step: asked again, at most 3 times (#864). No answer at
            // all isn't (the link is gone). The firmware also releases owned downs after 10 s.
            let mut answer = String::new();
            for attempt in 0..3 {
                if attempt > 0 {
                    std::thread::sleep(Duration::from_millis(200));
                }
                match self.device.request(
                    &[protocol::SETTINGS, POSITION, pos, 0],
                    protocol::SETTINGS,
                    POSITION,
                    Duration::from_secs(4),
                ) {
                    Ok(r) if r[2] == 0 => {
                        answer.clear();
                        break;
                    }
                    Ok(r) => {
                        answer = format!("status {}", r[2]);
                        if ![2, 3].contains(&r[2]) {
                            break;
                        }
                    }
                    Err(e) => {
                        answer = format!("{e:#}");
                        break;
                    }
                }
            }
            if !answer.is_empty() {
                left.push(format!("release of position {pos} failed: {answer}"));
            }
        }
        if std::mem::take(&mut self.art_keys_on) {
            let off = self.device.request(
                &protocol::art_keys(false),
                protocol::SETTINGS,
                protocol::settings::ART_KEYS,
                Duration::from_secs(1),
            );
            if let Err(e) = off {
                left.push(format!(
                    "ending the art-key opt-in (D7 0D 00) failed: {e:#}"
                ));
            }
        }
        if let Some(end) = self.held_until.take() {
            std::thread::sleep(end.saturating_duration_since(Instant::now()));
        }
        left
    }
    /// A cleanup step (Step::is_cleanup). In the cleanup phase after a failure it runs even
    /// when the run was cancelled: a Ctrl-C mustn't leave keys held.
    fn cleanup_step(&mut self, step: &Step) -> Result<String> {
        match step {
            Step::PressPosition(p) => self.press(p),
            Step::PanelRelease(_) => {
                panel::release(self.device)?;
                self.put_back(Item::LeftScreen);
                Ok("PANEL RELEASE sent".into())
            }
            _ => bail!("not a cleanup step"),
        }
    }
    fn execute(&mut self, step: &Step) -> Result<String> {
        self.check()?;
        match step {
            Step::Invoke(i) => self.invoke(i, false),
            Step::ExpectLayer(l) => {
                let mut retried = 0;
                loop {
                    // The last report heard: silence after a wrong one doesn't hide it.
                    let mut last: Option<String> = None;
                    let got = self.wait(l.within_ms, || {
                        let Some(mask) = self.device.layer(Duration::from_millis(10))? else {
                            return Ok((
                                false,
                                last.clone().unwrap_or_else(|| "no layer report".into()),
                            ));
                        };
                        let top = (mask != 0).then(|| 31 - mask.leading_zeros());
                        let said = format!("active/default mask={mask:#x}, top={top:?}");
                        last = Some(said.clone());
                        Ok((
                            l.active_contains.iter().all(|n| mask & (1u32 << n) != 0)
                                && l.top.is_none_or(|n| top == Some(u32::from(n))),
                            said,
                        ))
                    });
                    let heard = last.is_some();
                    // Only a report that never came is pressed for again (bounded, twice): a
                    // wrong layer is a wrong layer.
                    match (got, l.retrigger) {
                        (Err(e), Some(pos)) if !heard && retried < 2 => {
                            retried += 1;
                            eprintln!("no layer report ({e}); pressing position {pos} again");
                            for state in ["up", "down"] {
                                self.press(&crate::spec::Position {
                                    pos,
                                    state: state.into(),
                                    hold_ms: 40,
                                    expect_status: "ok".into(),
                                })?;
                            }
                        }
                        (Ok(actual), _) if retried > 0 => {
                            break Ok(format!(
                                "{actual} (after pressing {} again {retried}x: a layer report \
                                 was dropped)",
                                l.retrigger.unwrap_or_default()
                            ));
                        }
                        (got, _) => break got,
                    }
                }
            }
            Step::ExpectConn(c) => self.wait(c.within_ms, || {
                let s = settings::conn_state(self.device)?;
                let h = panel::hello(self.device)?;
                Ok((
                    c.usb.is_none_or(|v| v == s.usb_ready)
                        && c.ble_connected.is_none_or(|v| v == s.connected)
                        && c.right_link.is_none_or(|v| v == (h.right_link != 0))
                        && (!c.usb_or_ble || s.usb_ready || s.connected),
                    format!("{s:?}, right_link={}", h.right_link),
                ))
            }),
            Step::ExpectRgb(r) => {
                let away = if r.pc_away {
                    Some(self.pc_away()?)
                } else {
                    None
                };
                let got = self.expect_rgb(r)?;
                Ok(away.map_or(got.clone(), |a| format!("{a}; {got}")))
            }
            Step::Prompt(p) => crate::platform::prompt(&p.ask, &self.cancelled),
            Step::TypeIntoSink(t) => {
                // Preflight everything before opening the sink or issuing a key.
                for s in &t.via {
                    match s {
                        Step::Invoke(i) => {
                            let id = self.resolve(i)?;
                            ensure!(
                                self.catalog.ids.get("kp") == Some(&id),
                                "sink accepts kp only"
                            );
                        }
                        Step::PressPosition(_) => {}
                        _ => bail!("sink accepts invoke and press_position taps only"),
                    }
                }
                let (actual, note) =
                    crate::platform::sink(&t.text, &t.via, &self.cancelled.clone(), |s| match s {
                        Step::Invoke(i) => self.invoke(i, true).map(|_| ()),
                        Step::PressPosition(p) => self.press(p).map(|_| ()),
                        _ => bail!("unexpected sink step"),
                    })?;
                ensure!(
                    actual == t.expect,
                    "expected {:?}, actual {:?}",
                    t.expect,
                    actual
                );
                Ok(match note {
                    Some(note) => format!("received {actual:?}; {note}"),
                    None => format!("received {actual:?}"),
                })
            }
            Step::ArtSelect(a) => self.art_select(a),
            Step::ScreensSetting(s) => {
                // Only ever a test config: the app under test must run with the same
                // FOXGLOVE_CONFIG_DIR. The user's real settings are never written.
                let Some(dir) = std::env::var_os("FOXGLOVE_CONFIG_DIR") else {
                    return Err(Blocked(
                        "screens_setting needs FOXGLOVE_CONFIG_DIR (a temp folder the app under \
                         test also uses); the user's real settings are never changed"
                            .into(),
                    )
                    .into());
                };
                // Foxglove's settings store (#196): foxglove.toml inside FOXGLOVE_CONFIG_DIR. The
                // screens service follows its [screens] table live.
                let path = PathBuf::from(dir).join("foxglove.toml");
                let current = std::fs::read(&path).ok();
                if self.screens_ini.is_none() {
                    self.screens_ini = Some((path.clone(), current.clone()));
                }
                let text = String::from_utf8_lossy(current.as_deref().unwrap_or_default());
                std::fs::write(
                    &path,
                    crate::host::set_store_screens(&text, &s.key, &s.value)?,
                )?;
                Ok(format!("foxglove.toml [screens] {}={}", s.key, s.value))
            }
            Step::PanelDump(d) => {
                let end = Instant::now() + Duration::from_millis(d.within_ms);
                loop {
                    self.check()?;
                    let path = crate::host::expand_env(&d.path);
                    let dump = std::fs::read(&path).map_err(|e| {
                        anyhow::anyhow!(
                            "no panel dump at {} ({e}): start Foxglove with FOXGLOVE_DUMP_PANEL",
                            d.path
                        )
                    })?;
                    let (w, h, bits) = screen::parse_pbm(&dump)?;
                    let image = self.capture("left")?;
                    let at = screen::find(&image, w, h, &bits);
                    if at.is_some() == d.shown {
                        self.save_png("left-panel", &image)?;
                        return Ok(match at {
                            Some((x, y)) => format!("{w}x{h} frame shown at portrait ({x}, {y})"),
                            None => format!("{w}x{h} frame not on the screen"),
                        });
                    }
                    if Instant::now() >= end {
                        self.save_png("left-panel", &image)?;
                        bail!(
                            "{w}x{h} frame {} the left screen after {} ms",
                            if d.shown { "not found on" } else { "still on" },
                            d.within_ms
                        );
                    }
                    std::thread::sleep(Duration::from_millis(300));
                }
            }
            Step::ExpectBuild(b) => {
                let half = u8::from(b.half == "right");
                let info = settings::build_info(self.device, half)?;
                let v = info.version;
                let (version, profile) = (
                    format!("{}.{}.{}", v.major, v.minor, v.patch),
                    if v.profile == 1 { "ga" } else { "dev" },
                );
                let actual = format!("{} {version} {profile} {}", b.half, info.sha);
                ensure!(
                    b.profile.as_deref().is_none_or(|p| p == profile)
                        && b.version.as_deref().is_none_or(|x| x == version)
                        && b.sha.as_deref().is_none_or(|s| info.sha.starts_with(s)),
                    "expected {:?}/{:?}/{:?}, running {actual}",
                    b.version,
                    b.profile,
                    b.sha
                );
                Ok(actual)
            }
            Step::ExpectHello(h) => {
                let raw = self.device.request(
                    &protocol::hello(),
                    protocol::PANEL,
                    protocol::panel::HELLO,
                    Duration::from_millis(500),
                )?;
                let hello = protocol::Hello::parse(&raw);
                let caps = hello.capabilities;
                let profile = hello
                    .firmware
                    .map(|f| if f.profile == 1 { "ga" } else { "dev" });
                // HELLO byte 31: how often the split guard (#147) dropped the right's link.
                let drops = raw[31];
                let mut wrong: Vec<String> = h
                    .caps_set
                    .iter()
                    .filter(|b| caps & (1 << **b) == 0)
                    .map(|b| format!("bit {b} clear"))
                    .chain(
                        h.caps_clear
                            .iter()
                            .filter(|b| caps & (1 << **b) != 0)
                            .map(|b| format!("bit {b} set")),
                    )
                    .collect();
                if let Some(p) = &h.profile {
                    if profile != Some(p.as_str()) {
                        wrong.push(format!("profile {profile:?}, expected {p}"));
                    }
                }
                if h.guard_drops_max.is_some_and(|max| drops > max) {
                    wrong.push(format!("split guard dropped the link {drops} times"));
                }
                ensure!(
                    wrong.is_empty(),
                    "HELLO caps {caps:#x}: {}",
                    wrong.join(", ")
                );
                Ok(format!(
                    "HELLO caps {caps:#x}, profile {profile:?}, split-guard drops {drops}"
                ))
            }
            Step::SplitGuardTest(g) => {
                let hello = |runner: &Self| -> Result<(u8, u8)> {
                    let raw = runner.device.request(
                        &protocol::hello(),
                        protocol::PANEL,
                        protocol::panel::HELLO,
                        Duration::from_millis(500),
                    )?;
                    Ok((raw[7], raw[31])) // right link, guard drops since boot
                };
                let (link, before) = hello(self)?;
                ensure!(
                    link == 2,
                    "right relay not up before the test (right link {link})"
                );
                let r = self.device.request(
                    &[protocol::SETTINGS, 0x0B],
                    protocol::SETTINGS,
                    0x0B,
                    Duration::from_secs(2),
                )?;
                match r[2] {
                    0 => {}
                    4 => {
                        return Err(Blocked(
                            "GUARD_TEST not built in (GA build, or no split guard)".into(),
                        )
                        .into())
                    }
                    s => bail!("GUARD_TEST answered status {s}"),
                }
                let started = Instant::now();
                let end = started + Duration::from_millis(g.within_ms);
                let (mut dropped_at, mut lowest) = (None, 2u8);
                let mut sent_down: Option<String> = None;
                loop {
                    self.check()?;
                    std::thread::sleep(Duration::from_millis(500));
                    // HELLO can time out while the split link is being rebuilt; keep waiting.
                    if let Ok((link, drops)) = hello(self) {
                        if link < 2 && dropped_at.is_none() {
                            dropped_at = Some(started.elapsed());
                        }
                        // The split link is down: only the left takes this (#624).
                        if let (0, Some(i), None) = (link, &g.while_down, &sent_down) {
                            sent_down = Some(self.invoke(i, false)?);
                        }
                        lowest = lowest.min(link);
                        if let (2, true, Some(dropped)) =
                            (link, drops == before.wrapping_add(1), dropped_at)
                        {
                            if g.while_down.is_some() && sent_down.is_none() {
                                return Err(Blocked(
                                    "the split link never read as down (right link 0): while_down wasn't sent".into(),
                                )
                                .into());
                            }
                            return Ok(format!(
                                "guard drops {before} -> {drops}; link dropped after {:.1} s (lowest {lowest}), relay back after {:.1} s",
                                dropped.as_secs_f32(),
                                started.elapsed().as_secs_f32()
                            ));
                        }
                        ensure!(
                            Instant::now() < end,
                            "after {} ms: right link {link}, guard drops {before} -> {drops}, link dropped: {}",
                            g.within_ms,
                            dropped_at.is_some()
                        );
                    } else {
                        ensure!(
                            Instant::now() < end,
                            "no HELLO reply for {} ms",
                            g.within_ms
                        );
                    }
                }
            }
            Step::ExpectNotBuiltIn(n) => {
                let (report, cmd): (&[u8], u8) = match n.command.as_str() {
                    "position" => (&[protocol::SETTINGS, POSITION, 1, 0], POSITION),
                    _ => (&[protocol::SETTINGS, 0x08, 0x00], 0x08),
                };
                let r =
                    self.device
                        .request(report, protocol::SETTINGS, cmd, Duration::from_secs(4))?;
                ensure!(
                    r[2] == 4,
                    "{} answered status {} (expected 4, not built in)",
                    n.command,
                    r[2]
                );
                Ok(format!("{}: status 4 (not built in)", n.command))
            }
            Step::UsbHalves(u) => {
                let entries = crate::host::usb_entries()?;
                if let Some(want) = u.right_on_usb {
                    let on = crate::host::right_on_usb(&entries);
                    if on != want {
                        let say = |b| if b { "on USB power" } else { "on its battery" };
                        return Err(Blocked(format!(
                            "the case needs the right {}; it is {} (its cable decides: the case runs the next time it is)",
                            say(want),
                            say(on)
                        ))
                        .into());
                    }
                }
                let halves = crate::host::classify(&entries);
                let text = halves
                    .iter()
                    .map(|h| format!("{}: {:?}, {}", h.half, h.verdict, h.message))
                    .collect::<Vec<_>>()
                    .join("; ");
                let bad = |v| v == Verdict::Fail || (u.strict && v == Verdict::Warn);
                ensure!(!halves.iter().any(|h| bad(h.verdict)), "{text}");
                Ok(text)
            }
            Step::ArtPush(a) => self.art_push(a),
            Step::ArtSlot(k) => self.art_slot(k),
            Step::PanelShow(p) => {
                let (w, h) = (self.hello.width, self.hello.height);
                let frame = crate::resilience::test_frame(w, h, p.pattern);
                self.changing(Change::LeftScreen)?;
                panel::show(self.device, &frame, None, w.div_ceil(8))?;
                let path = crate::host::expand_env(&p.save);
                std::fs::write(&path, crate::resilience::pbm(w, h, &frame))?;
                Ok(format!(
                    "test frame {} ({w}x{h}) shown, saved to {path}",
                    p.pattern
                ))
            }
            Step::PanelFlood(f) => self.panel_flood(f),
            Step::ArtKey(k) => self.art_key(k),
            Step::PanelRelease(_) => self.cleanup_step(step),
            Step::IdleCpu(i) => {
                ensure!((1..=600).contains(&i.seconds), "seconds must be 1..=600");
                ensure!(i.settle_s <= 600, "settle_s must be 0..=600");
                let mut settled = String::new();
                if i.settle_s > 0 {
                    // One timed wait for what's left of the settle, from the app's start.
                    let age = crate::host::process_age_s(&i.process)?;
                    let left = (i.settle_s as f64 - age).max(0.0);
                    if left > 0.0 {
                        std::thread::sleep(Duration::from_secs_f64(left));
                    }
                    self.check()?;
                    settled = format!(
                        "; measured {:.0} s after its start (settle {} s, waited {left:.0} s)",
                        age + left,
                        i.settle_s
                    );
                }
                let start = crate::host::process_cpu_ms(&i.process)?;
                let end = Instant::now() + Duration::from_secs(i.seconds);
                while Instant::now() < end {
                    self.check()?;
                    std::thread::sleep(Duration::from_millis(100));
                }
                let used = crate::host::process_cpu_ms(&i.process)? - start;
                // Which left-screen layout the app drew while measured (#618): stats samples
                // once a second, info redraws once a minute, the keyboard's own screen is none.
                let layout = crate::host::left_layout_now();
                let text = format!(
                    "{} used {used:.0} ms CPU in {} s ({:.2} % of one core; limit {} ms){settled}; \
                     left screen: {layout}",
                    i.process,
                    i.seconds,
                    used / (i.seconds as f64 * 10.0),
                    i.max_cpu_ms
                );
                ensure!(used <= i.max_cpu_ms as f64, "{text}");
                Ok(text)
            }
            Step::PressPosition(p) => self.press(p),
            Step::CaptureScreen(c) => {
                let image = self.capture(&c.half)?;
                let name = self.save_png(&format!("{}-screen", c.half), &image)?;
                self.baselines.insert(c.half.clone(), image);
                Ok(format!("saved {name}"))
            }
            Step::Screen(sc) => {
                let stem = Path::new(&sc.golden)
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| sc.half.clone());
                let path = self.golden_dir.join(&sc.golden);
                let goldens = crate::screen::goldens(&path, sc.any_frame);
                let end = Instant::now() + Duration::from_millis(sc.within_ms);
                loop {
                    let image = self.capture(&sc.half)?;
                    let Ok(golden) = std::fs::read(&path) else {
                        let name = self.save_png(&format!("{stem}.candidate"), &image)?;
                        return Err(Blocked(format!(
                            "no golden at {}; review {name} in the report and copy it there",
                            path.display()
                        ))
                        .into());
                    };
                    // The first frame's golden, then the animation's other frames.
                    let mut best = (screen::compare(&image, &golden, &sc.mask)?, path.clone());
                    for other in &goldens {
                        if best.0.different == 0 {
                            break;
                        }
                        let c = screen::compare(&image, &std::fs::read(other)?, &sc.mask)?;
                        if c.different < best.0.different {
                            best = (c, other.clone());
                        }
                    }
                    let name = best
                        .1
                        .file_name()
                        .map_or_else(|| sc.golden.clone(), |n| n.to_string_lossy().into_owned());
                    if best.0.different == 0 || Instant::now() >= end {
                        let actual = self.save_png(&format!("{stem}.actual"), &image)?;
                        let diff = format!("{}-{stem}.diff.png", self.case_name);
                        std::fs::write(self.out.join(&diff), &best.0.diff)?;
                        self.attachments.push(diff);
                        ensure!(
                            best.0.different == 0,
                            "{} pixels differ from {name}, the closest of {} golden(s) (see {actual} \
                             and the diff)",
                            best.0.different,
                            goldens.len() + 1
                        );
                        return Ok(format!("matches {name}"));
                    }
                    self.check()?;
                    std::thread::sleep(Duration::from_millis(300));
                }
            }
            Step::NoteRightRedraws(_) => {
                self.right_ready()?;
                // The first answer is the left's last read; it asks the right again, so the
                // next one is fresh. A redraw's second shot lands 1 s after its first (#621), so
                // the count must hold for REDRAW_SETTLE before it's noted (at most 5 tries).
                let _ = settings::battery_dim(self.device, None)?;
                let mut n = None;
                for _ in 0..5 {
                    self.check()?;
                    std::thread::sleep(REDRAW_SETTLE);
                    let now = self.right_redraws()?;
                    if n == Some(now) {
                        self.redraw_note = Some(now);
                        return Ok(format!("right redraws {now}"));
                    }
                    n = Some(now);
                }
                bail!("the right's redraw count kept changing: last {n:?}")
            }
            Step::WaitRelay(w) => {
                let started = Instant::now();
                let end = started + Duration::from_millis(w.within_ms);
                loop {
                    self.check()?;
                    let h = foxglove_link::panel::hello(self.device).ok();
                    if let Some(h) = &h {
                        if h.right_link == 2 && h.discovery == 4 {
                            return Ok(format!(
                                "relay up after {} ms",
                                started.elapsed().as_millis()
                            ));
                        }
                    }
                    if Instant::now() >= end {
                        bail!(
                            "relay not up within {} ms ({})",
                            w.within_ms,
                            match h {
                                Some(h) => format!(
                                    "right link {}, discovery {}, tries {}",
                                    h.right_link, h.discovery, h.discovery_tries
                                ),
                                None => "no HELLO reply".to_string(),
                            }
                        );
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
            Step::NoteLampArray(_) => {
                let s = settings::lamparray_state(self.device)?;
                if !s.built() {
                    return Err(Blocked(
                        "this firmware has no HID LampArray (LAMP_PARTS byte 12 is 0)".into(),
                    )
                    .into());
                }
                self.lamparray_note = Some(s);
                Ok(format!(
                    "LampArray owner {}, take-overs {}, hand-backs {}",
                    s.owner, s.takes, s.hand_backs
                ))
            }
            Step::ExpectLampArrayHeld(c) => {
                let base = self
                    .lamparray_note
                    .ok_or_else(|| anyhow::anyhow!("no note_lamp_array earlier in the case"))?;
                let started = Instant::now();
                let end = started + Duration::from_millis(c.hold_ms);
                loop {
                    self.check()?;
                    let s = settings::lamparray_state(self.device)?;
                    let takes = s.takes.wrapping_sub(base.takes);
                    if takes > c.max_takes || matches!(s.owner, 1 | 2) {
                        bail!(
                            "a LampArray took the lights while Foxglove held them: take-overs {} -> {}, \
                             owner {} after {} ms. H1 fails: draw the keyboard through Windows on \
                             its link's transport instead (docs/packaging.md, Dynamic Lighting)",
                            base.takes,
                            s.takes,
                            s.owner,
                            started.elapsed().as_millis()
                        );
                    }
                    if Instant::now() >= end {
                        return Ok(format!(
                            "no take-over in {} ms (take-overs {}, owner {})",
                            c.hold_ms, s.takes, s.owner
                        ));
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
            Step::ExpectRightRedraws(c) => {
                let base = self
                    .redraw_note
                    .ok_or_else(|| anyhow::anyhow!("no note_right_redraws earlier in the case"))?;
                let started = Instant::now();
                let end = started + Duration::from_millis(c.within_ms);
                let relay_before = foxglove_link::panel::hello(self.device)
                    .ok()
                    .map(|h| h.debug);
                loop {
                    self.check()?;
                    std::thread::sleep(Duration::from_millis(300));
                    let n = self.right_redraws()?;
                    if n >= base.saturating_add(c.at_least) {
                        return Ok(format!(
                            "right redraws {base} -> {n} after {} ms",
                            started.elapsed().as_millis()
                        ));
                    }
                    if Instant::now() >= end {
                        let after = foxglove_link::panel::hello(self.device)
                            .ok()
                            .map(|h| h.debug);
                        bail!(
                            "right redraws {base} -> {n} within {} ms; expected at least +{}{}",
                            c.within_ms,
                            c.at_least,
                            relay_stuck_note(relay_before, after)
                        );
                    }
                }
            }
            Step::ExpectScreenStill(c) => {
                let first = match self.baselines.remove(&c.half) {
                    Some(image) => image,
                    None => self.capture(&c.half)?,
                };
                let started = Instant::now();
                let end = started + Duration::from_millis(c.ms);
                let mut captures = 0;
                let mut last = first.clone();
                while Instant::now() < end {
                    self.check()?;
                    std::thread::sleep(Duration::from_millis(250));
                    last = self.capture(&c.half)?;
                    captures += 1;
                    let n = screen::changed(&first, &last, c.region.as_ref());
                    if n > 0 {
                        self.save_png(&format!("{}-still-before", c.half), &first)?;
                        self.save_png(&format!("{}-still-after", c.half), &last)?;
                        bail!(
                            "{} screen changed ({n} pixels) after {} ms; expected it still for {} ms",
                            c.half,
                            started.elapsed().as_millis(),
                            c.ms
                        );
                    }
                }
                self.baselines.insert(c.half.clone(), last);
                Ok(format!(
                    "still for {} ms ({captures} captures)",
                    started.elapsed().as_millis()
                ))
            }
            Step::ExpectScreenChange(c) => {
                let first = match self.baselines.remove(&c.half) {
                    Some(image) => image,
                    None => self.capture(&c.half)?,
                };
                let started = Instant::now();
                let end = started + Duration::from_millis(c.within_ms);
                loop {
                    self.check()?;
                    let now = self.capture(&c.half)?;
                    let n = screen::changed(&first, &now, c.region.as_ref());
                    if n > 0 {
                        self.save_png(&format!("{}-before", c.half), &first)?;
                        self.save_png(&format!("{}-after", c.half), &now)?;
                        return Ok(format!(
                            "{n} pixels changed after {} ms",
                            started.elapsed().as_millis()
                        ));
                    }
                    if Instant::now() >= end {
                        self.save_png(&format!("{}-unchanged", c.half), &now)?;
                        let what =
                            format!("{} screen didn't change within {} ms", c.half, c.within_ms);
                        // The app stopped drawing the panel mid-case (the display went off, the
                        // app quit): nothing on the screen was meant to move (#678).
                        if self.needs_panel {
                            if let Some(why) = (self.app_panel)() {
                                return Err(Blocked(format!("{what}, and {why}")).into());
                            }
                        }
                        bail!("{what}");
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
        }
    }
    pub fn case(&mut self, c: &Case, selected: bool) -> CaseResult {
        let started = Instant::now();
        self.case_name = c
            .name
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '-' {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        let mut blocked = c
            .requires
            .iter()
            .filter_map(|r| unsupported(r, &self.hello))
            .chain(c.steps.iter().filter_map(|s| match s {
                Step::Screen(_)
                | Step::CaptureScreen(_)
                | Step::ExpectScreenChange(_)
                | Step::ExpectScreenStill(_) => unsupported("screen_readback", &self.hello),
                Step::NoteRightRedraws(_) | Step::ExpectRightRedraws(_) => {
                    unsupported("right_redraws", &self.hello)
                }
                Step::NoteLampArray(_) | Step::ExpectLampArrayHeld(_) => {
                    unsupported("lamp_parts", &self.hello)
                }
                Step::PressPosition(p) => {
                    unsupported("position_press", &self.hello).or_else(|| {
                        (p.expect_status == "refused")
                            .then(|| unsupported("invoke_refusal", &self.hello))
                            .flatten()
                    })
                }
                Step::TypeIntoSink(t)
                    if t.via.iter().any(|v| matches!(v, Step::PressPosition(_))) =>
                {
                    unsupported("position_press", &self.hello)
                }
                Step::Prompt(p) if self.non_interactive => {
                    Some(format!("manual prompt: {}", p.ask))
                }
                Step::ExpectConn(_) if self.hello.capabilities & protocol::CAP_CONN_STATE == 0 => {
                    Some("CONN_STATE capability missing".into())
                }
                Step::ExpectRgb(_)
                    if self.hello.capabilities & protocol::capabilities::SETTINGS_RGB == 0 =>
                {
                    Some("RGB_STATE capability missing".into())
                }
                Step::Invoke(i) if i.expect_status == "refused" => {
                    unsupported("invoke_refusal", &self.hello)
                }
                _ => None,
            }))
            .collect::<Vec<_>>();
        // Checked as the case starts, not in unsupported(): it's the PC, not the firmware.
        if c.requires.iter().any(|r| r == "unlocked") && (self.locked)() {
            blocked.push(
                "the PC is locked: Foxglove hands the Info screen back while away (#410)".into(),
            );
        }
        self.needs_panel = c.requires.iter().any(|r| r == "app_panel");
        if self.needs_panel && selected && blocked.is_empty() {
            if let Some(why) = (self.app_panel)() {
                blocked.push(why);
            }
        }
        // RGB_STATE steps watch the keyboard's own lights (idle, on/off, colours): while a HID
        // LampArray host (Windows Dynamic Lighting) has them they never show, so the case is
        // BLOCKED, not FAIL (#753). Read with a report that changes nothing.
        if selected && blocked.is_empty() && c.steps.iter().any(|s| matches!(s, Step::ExpectRgb(_)))
        {
            if let Some(why) =
                crate::host_lights::lamp_array_holds(self.device, self.hello.capabilities)
            {
                blocked.push(why);
            }
        }
        if c.manual && self.non_interactive {
            blocked.push("manual case requires interactive confirmation".into());
        }
        let mut result = CaseResult {
            name: c.name.clone(),
            description: c.description.clone(),
            tags: c.tags.clone(),
            manual: c.manual || c.steps.iter().any(|s| matches!(s, Step::Prompt(_))),
            status: Status::Pass,
            elapsed_ms: 0,
            message: String::new(),
            steps: Vec::new(),
        };
        if !selected {
            result.status = Status::Skipped;
            result.message = "filtered by --only".into();
        } else if !blocked.is_empty() {
            result.status = Status::Blocked;
            result.message = blocked.join("; ");
        }
        let mut stop = result.status != Status::Pass;
        // A step ran: after a failure the cleanup steps still run (#864), unless nothing did.
        let mut ran = false;
        for s in &c.steps {
            let start = Instant::now();
            let (status, actual) = if stop && ran && s.is_cleanup() {
                match self.cleanup_step(s) {
                    Ok(actual) => (Status::Pass, format!("cleanup after the failure: {actual}")),
                    Err(e) => {
                        let e = format!("cleanup after the failure: {e:#}");
                        result.message = format!("{}; {e}", result.message);
                        (Status::Fail, e)
                    }
                }
            } else if stop {
                (
                    if result.status == Status::Blocked {
                        Status::Blocked
                    } else {
                        Status::Skipped
                    },
                    result.message.clone(),
                )
            } else {
                ran = true;
                match self.execute(s) {
                    Ok(actual) => {
                        if matches!(s, Step::Prompt(_))
                            && !["y", "yes"].contains(&actual.trim().to_lowercase().as_str())
                        {
                            stop = true;
                            result.status = Status::Fail;
                            result.message = "manual check was not confirmed".into();
                            (Status::Fail, actual)
                        } else {
                            (Status::Pass, actual)
                        }
                    }
                    Err(e) => {
                        stop = true;
                        result.status = if e.downcast_ref::<Blocked>().is_some() {
                            Status::Blocked
                        } else {
                            Status::Fail
                        };
                        result.message = format!("{e:#}");
                        (result.status, result.message.clone())
                    }
                }
            };
            result.steps.push(StepResult {
                status,
                elapsed_ms: start.elapsed().as_millis(),
                expected: serde_json::to_value(s).unwrap(),
                actual,
                attachments: std::mem::take(&mut self.attachments),
            });
        }
        let left = self.cleanup();
        if result.status == Status::Pass && result.manual {
            result.message = "manual, confirmed by user".into();
        }
        if !left.is_empty() {
            let left = format!("cleanup: {}", left.join("; "));
            eprintln!("{}: {left}", c.name);
            result.message = if result.message.is_empty() {
                left
            } else {
                format!("{}; {left}", result.message)
            };
        }
        result.elapsed_ms = started.elapsed().as_millis();
        result
    }
}
impl<D: Device> Drop for Runner<'_, D> {
    fn drop(&mut self) {
        self.restore_pc_state(); // if a case left it away
        if let Some(end) = self.held_until.take() {
            std::thread::sleep(end.saturating_duration_since(Instant::now()));
        }
    }
}

/// The report's `art_select_path` (#618): how the suite's art selects reach the keyboard.
/// While the app runs they go through its `art.select`, except steps with `direct = true`,
/// which always send the D6 SELECT ("direct (forced)", a select behind the app's back).
pub fn art_select_path(app_running: bool, cases: &[crate::spec::Case]) -> String {
    let selects: Vec<bool> = cases
        .iter()
        .flat_map(|c| &c.steps)
        .filter_map(|s| match s {
            Step::ArtSelect(a) => Some(a.direct),
            _ => None,
        })
        .collect();
    if !app_running {
        "direct D6 SELECT (the app isn't running)".into()
    } else if !selects.is_empty() && selects.iter().all(|d| *d) {
        "direct (forced)".into()
    } else if selects.iter().any(|d| *d) {
        "app API art.select (the app is running); direct (forced) on direct = true steps".into()
    } else {
        "app API art.select (the app is running)".into()
    }
}

#[cfg(test)]
mod relay_note_tests {
    use super::relay_stuck_note;

    #[test]
    fn a_stuck_relay_is_named_only_when_nothing_was_answered() {
        // The soak's #618 failure: in flight 1 and answered 23 before and after the wait.
        let stuck = [3, 1, 0, 0, 1, 23, 1, 2, 23, 0];
        let note = relay_stuck_note(Some(stuck), Some(stuck));
        assert!(note.contains("relay is stuck"), "{note}");
        assert!(note.contains("answered 23, timeouts 1"), "{note}");
        // Answers came meanwhile: busy, not stuck.
        let mut later = stuck;
        later[5] = 30;
        assert_eq!(relay_stuck_note(Some(stuck), Some(later)), "");
        // Nothing in flight, or no HELLO: nothing to add.
        let mut idle = stuck;
        idle[6] = 0;
        assert_eq!(relay_stuck_note(Some(idle), Some(idle)), "");
        // Both request slots held (two requests let go): still stuck.
        let mut both = stuck;
        both[6] = 2;
        assert!(relay_stuck_note(Some(both), Some(both)).contains("in flight 2"));
        assert_eq!(relay_stuck_note(None, Some(stuck)), "");
    }
}
