// SPDX-License-Identifier: MIT
//! What you see of a program Hideout keeps running for an app (§4.11 `hosted`, spec v1.37;
//! issue #1700, slice 8 F15): the strip Hideout draws at the top of the app's page, and the
//! ribbon's **In progress** group.
//!
//! - **Stage line** (an app that runs from a dev folder and is not on the ribbon): "In progress,
//!   from <folder>" with **Add to ribbon**.
//! - **One row per entry Hideout keeps running**: its state in words (never colour alone), the
//!   address with **Copy** and **Open in browser** while it runs, **Start / Stop / Restart**,
//!   **Show log** (the last lines, live, in the page) and **Start with Hideout**.
//!
//! Every row is drawn from the hub's fact `module.<id>.launch.<entry>` (§7.8) as it is now: a
//! missing or unreadable fact reads "Stopped", never a made-up time or exit code. What a press
//! does is the [`HostControl`]'s: the shell only reports the user's clicks. The address is shown
//! and opened only as [`LaunchAddress`]'s own text, rebuilt from its parsed parts; names, paths,
//! labels and log lines are untrusted plain text, cleaned of anything that hides or reorders
//! what a line says. Nothing here polls: the facts, the control's saves and the program's output
//! each ask for a frame when they change.

use std::collections::{BTreeMap, BTreeSet};

use hideout_contract::messages::{LaunchBy, LaunchFact, LaunchState};
use hideout_contract::module::{hidden_in_name, LaunchAddress, ModuleLaunch};
use serde_json::Value;

pub use crate::dev_settings::Note;

/// Asks for a frame (any thread).
pub type Waker = std::sync::Arc<dyn Fn() + Send + Sync>;

/// The ribbon's group of apps that run from a dev folder and were not added to it.
pub const IN_PROGRESS: &str = "In progress";
pub const ADD_TO_RIBBON: &str = "Add to ribbon";
pub const MOVE_TO_IN_PROGRESS: &str = "Move to In progress";
pub const START: &str = "Start";
pub const STOP: &str = "Stop";
pub const RESTART: &str = "Restart";
pub const SHOW_LOG: &str = "Show log";
pub const HIDE_LOG: &str = "Hide log";
pub const OPEN_LOG_FILE: &str = "Open log file";
pub const COPY: &str = "Copy";
pub const OPEN_IN_BROWSER: &str = "Open in browser";
pub const OPEN_APPS: &str = "Open Apps";
pub const START_WITH_HIDEOUT: &str = "Start with Hideout";
/// The line under **Start with Hideout**: what it does, so it needs no dialog.
pub const START_WITH_LINE: &str =
    "Starts when Hideout starts. Off: it starts when you press Start.";
/// An entry with no `label`.
pub const PROGRAM: &str = "Program";
/// Never started in this run of Hideout, or nothing readable is known of it.
pub const STOPPED: &str = "Stopped";
pub const STARTING: &str = "Starting\u{2026}";
/// After **Copy** of an address or a log.
pub const COPIED: &str = "Copied.";
/// The log box before the program has written anything.
pub const LOG_EMPTY: &str = "Nothing in the log yet.";
/// A switch or ribbon save waiting for a held settings file (#1553).
pub const SAVING: &str = crate::dev_settings::SAVING;
/// A save that failed: nothing changed (#1553).
pub const FAILED: &str = crate::dev_settings::FAILED;
pub const START_WITH_BUSY: &str =
    "Hideout was busy, so Start with Hideout stayed as it was. Try again in a moment.";
/// Start with Hideout on an app whose page has no engine to start it with (this Hideout).
pub const START_LATER: &str = "This Hideout can't start it yet. Update Hideout, then try again.";
/// **Open log file** before the program has written anything.
pub const NO_LOG_FILE: &str =
    "There is no log file yet. It starts when the program writes something; try again then.";
/// **Open in browser** that Windows didn't do.
pub const OPEN_ADDRESS_FAILED: &str =
    "Windows couldn't open it. Copy the address and paste it into your browser.";
/// **Open log file** that Windows didn't do.
pub const OPEN_LOG_FAILED: &str =
    "Windows couldn't open the log file. Show log, then Copy, to read it here.";

/// Lines a log box shows (the newest).
pub const LOG_LINES: usize = 400;
/// The most characters of one log line drawn; the rest is cut.
pub const LOG_LINE_CHARS: usize = 2000;
/// The most characters of a folder, a name or a time drawn.
const TEXT_CHARS: usize = 260;
const CUT: char = '\u{2026}';

/// "In progress, from C:\dev\hello".
pub fn stage_line(folder: &str) -> String {
    format!("In progress, from {}", plain(folder, TEXT_CHARS))
}

/// Said once, politely, after **Add to ribbon**.
pub fn on_ribbon(app: &str) -> String {
    format!("{} is on the ribbon.", plain(app, TEXT_CHARS))
}

/// Said once, politely, after **Move to In progress**.
pub fn in_progress_again(app: &str) -> String {
    format!("{} is under In progress.", plain(app, TEXT_CHARS))
}

pub fn ribbon_busy(app: &str) -> String {
    format!(
        "Hideout was busy, so {} stayed where it was on the ribbon. Try again in a moment.",
        plain(app, TEXT_CHARS)
    )
}

/// The strip's region name: "hello in Hideout".
pub fn region_name(app: &str) -> String {
    format!("{} in Hideout", plain(app, TEXT_CHARS))
}

/// An In progress icon's name: "hello, in progress".
pub fn in_progress_name(app: &str) -> String {
    format!("{app}, in progress")
}

/// **Copy**'s accessible name: which address it copies.
pub fn copy_name(label: &str) -> String {
    format!("Copy the address of {label}")
}

/// **Open in browser**'s accessible name: its visible words first.
pub fn open_name(label: &str) -> String {
    format!("{OPEN_IN_BROWSER}: {label}")
}

/// The log box's **Copy**: which log it copies.
pub fn copy_log_name(label: &str) -> String {
    format!("Copy the log of {label}")
}

/// The row of a running entry; `since` is the local time of day it started.
pub fn running(since: &str, by_hideout: bool) -> String {
    if by_hideout {
        format!("Running since {since} \u{b7} started with Hideout")
    } else {
        format!("Running since {since}")
    }
}

/// The row of an entry that ended; `failed` only when it ended on its own with a failure.
pub fn stopped_at(at: &str, failed: Option<u32>) -> String {
    match failed {
        Some(code) => format!(
            "Stopped at {at} \u{b7} exit code {code}. Show the log to see why, then press Start."
        ),
        None => format!("Stopped at {at}"),
    }
}

/// The row of an entry stopped while its app is off.
pub fn stopped_off(app: &str) -> String {
    format!(
        "Stopped because {} is off. Turn it on in Apps, then press Start.",
        plain(app, TEXT_CHARS)
    )
}

/// Said once when the row's program starts running.
pub fn said_running(label: &str) -> String {
    format!("{label} running")
}

/// Said once when it stops; `failed` with an exit code that is not 0.
pub fn said_stopped(label: &str, failed: Option<u32>) -> String {
    match failed {
        Some(code) => format!("{label} stopped with exit code {code}"),
        None => format!("{label} stopped"),
    }
}

/// An Apps row's second line for its running entries: "On · Web page running".
pub fn row_running(state: &str, labels: &[String]) -> String {
    let mut s = state.to_string();
    for l in labels {
        s.push_str(&format!(" \u{b7} {}", said_running(l)));
    }
    s
}

/// Untrusted text as one plain line: a tab or line break is a space, nothing that hides or
/// reorders text stays, and at most `max` characters (the cut ends with an ellipsis).
pub fn plain(raw: &str, max: usize) -> String {
    let mut out = String::new();
    let mut n = 0;
    for c in raw.chars() {
        let c = if c == '\t' || c == '\n' || c == '\r' {
            ' '
        } else {
            c
        };
        if hidden_in_name(c) || c.is_control() {
            continue;
        }
        if n == max {
            out.pop();
            out.push(CUT);
            break;
        }
        out.push(c);
        n += 1;
    }
    out
}

/// A log's lines as the box shows them: the newest [`LOG_LINES`], each [`plain`] and at most
/// [`LOG_LINE_CHARS`] characters.
pub fn log_lines(lines: &[String]) -> Vec<String> {
    let from = lines.len().saturating_sub(LOG_LINES);
    lines[from..]
        .iter()
        .map(|l| plain(l, LOG_LINE_CHARS))
        .collect()
}

/// Where an entry stands, as its fact says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Not started in this run, or no readable fact.
    Never,
    Starting,
    Running {
        since: String,
        by_hideout: bool,
    },
    /// Ended; `exit` only when it ended on its own (Stop and a quiet end have none).
    Ended {
        at: String,
        exit: Option<u32>,
    },
    /// Ended while its app is off.
    Off,
}

impl Phase {
    /// What a screen reader is told once when a row comes to this phase; `None` for a phase
    /// that isn't news (never started, starting).
    pub fn said(&self, label: &str) -> Option<String> {
        match self {
            Phase::Running { .. } => Some(said_running(label)),
            Phase::Ended { exit, .. } => Some(said_stopped(label, exit.filter(|c| *c != 0))),
            Phase::Off => Some(said_stopped(label, None)),
            Phase::Never | Phase::Starting => None,
        }
    }

    /// The same kind of phase (a new start is news even at the same words).
    pub fn kind(&self) -> u8 {
        match self {
            Phase::Never => 0,
            Phase::Starting => 1,
            Phase::Running { .. } => 2,
            Phase::Ended { .. } => 3,
            Phase::Off => 4,
        }
    }
}

/// The phase of an entry from its fact, and whether its app is off now.
pub fn phase_of(fact: Option<&Value>, app_off: bool) -> Phase {
    let Some(f) = fact.and_then(|v| serde_json::from_value::<LaunchFact>(v.clone()).ok()) else {
        return Phase::Never;
    };
    let since = plain(&f.since, 16);
    if since.is_empty() {
        return Phase::Never;
    }
    match f.state {
        LaunchState::Starting => Phase::Starting,
        LaunchState::Running => Phase::Running {
            since,
            by_hideout: f.by == LaunchBy::Hideout,
        },
        LaunchState::Stopped if app_off => Phase::Off,
        LaunchState::Stopped => Phase::Ended {
            at: since,
            exit: f.exit,
        },
    }
}

/// One entry's row, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct RowView {
    pub entry: String,
    /// Its `label`, plain, else [`PROGRAM`].
    pub label: String,
    pub phase: Phase,
    /// The state in words.
    pub line: String,
    /// It ended with a failure the user should look at: the line in the attention colour.
    pub attention: bool,
    /// The address, drawn and offered only while it runs.
    pub address: Option<LaunchAddress>,
    pub start: bool,
    pub stop: bool,
    pub restart: bool,
    pub show_log: bool,
    pub open_apps: bool,
    /// **Start with Hideout** is on.
    pub start_with: bool,
    /// The switch's save waits for a held settings file.
    pub saving: bool,
    /// The line under the row after a press (a refusal, a save's outcome).
    pub note: Option<Note>,
    /// The log box is open, with these lines (oldest first).
    pub log: Option<Vec<String>>,
}

/// An entry's row name: its `label`, plain, else [`PROGRAM`].
pub fn row_name(l: &ModuleLaunch) -> String {
    l.label
        .as_deref()
        .map(|s| plain(s, TEXT_CHARS))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| PROGRAM.to_string())
}

/// The row of `l`, an entry of the app named `app`, from its fact.
pub fn row_view(
    l: &ModuleLaunch,
    app: &str,
    fact: Option<&Value>,
    app_off: bool,
    has_log: bool,
    start_with: bool,
) -> RowView {
    let label = row_name(l);
    let phase = phase_of(fact, app_off);
    let mut r = RowView {
        entry: l.id.clone(),
        label,
        phase: phase.clone(),
        line: String::new(),
        attention: false,
        address: None,
        start: false,
        stop: false,
        restart: false,
        show_log: false,
        open_apps: false,
        start_with,
        saving: false,
        note: None,
        log: None,
    };
    match phase {
        Phase::Never => {
            r.line = STOPPED.into();
            r.start = true;
            r.show_log = has_log;
        }
        Phase::Starting => r.line = STARTING.into(),
        Phase::Running { since, by_hideout } => {
            r.line = running(&since, by_hideout);
            r.stop = true;
            r.restart = true;
            r.show_log = true;
            r.address = l.loopback();
        }
        Phase::Ended { at, exit } => {
            let failed = exit.filter(|c| *c != 0);
            r.line = stopped_at(&at, failed);
            r.attention = failed.is_some();
            r.start = true;
            // Stopped by Stop: nothing to read about why.
            r.show_log = exit.is_some();
        }
        Phase::Off => {
            r.line = stopped_off(app);
            r.open_apps = true;
        }
    }
    r
}

/// The strip of one app's page.
#[derive(Clone, Debug, PartialEq)]
pub struct StripView {
    /// The app's name (plain).
    pub app: String,
    /// The folder it runs from, while it is under In progress: the stage line.
    pub stage: Option<String>,
    /// The stage line's save waits for a held settings file.
    pub stage_saving: bool,
    /// The line after **Add to ribbon**.
    pub stage_note: Option<Note>,
    pub rows: Vec<RowView>,
}

impl StripView {
    /// Whether there is anything to draw.
    pub fn shown(&self) -> bool {
        self.stage.is_some() || self.stage_note.is_some() || !self.rows.is_empty()
    }
}

/// What the user pressed on a strip or an Apps row that the [`HostControl`] carries out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostClick {
    /// **Add to ribbon** (the strip's stage line, an Apps row's menu).
    AddToRibbon(String),
    /// **Move to In progress** (an Apps row's menu).
    MoveToInProgress(String),
    /// **Start with Hideout**, to this state.
    StartWith {
        id: String,
        entry: String,
        on: bool,
    },
    Start {
        id: String,
        entry: String,
    },
    Stop {
        id: String,
        entry: String,
    },
    Restart {
        id: String,
        entry: String,
    },
    /// The log box's **Open log file**.
    OpenLogFile {
        id: String,
        entry: String,
    },
    /// The row of an entry stopped because its app is off.
    OpenApps,
}

/// What a strip asks of the shell (the view's own parts) or of the control.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StripAct {
    Click(HostClick),
    /// **Show log** / **Hide log** on the row of `entry`.
    ToggleLog(String),
    /// **Copy** of the address of `entry`.
    CopyAddress(String),
    /// **Open in browser** of `entry`.
    OpenAddress(String),
    /// The log box's **Copy**.
    CopyLog(String),
}

/// The ribbon and page choices of every app, as saved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostApps {
    /// `[ribbon] added`, in the order the user added them.
    pub added: Vec<String>,
    /// The apps that run from a dev folder now, each with the folder it runs from.
    pub dev: BTreeMap<String, String>,
    /// `start_with_hideout`, per app.
    pub start_with: BTreeMap<String, Vec<String>>,
    /// The entries Hideout keeps running, per app: (entry, its row's name).
    pub hosted: BTreeMap<String, Vec<(String, String)>>,
}

impl HostApps {
    /// The row names of `id`'s entries whose fact says they run now, for its Apps row.
    pub fn running(&self, id: &str, fact: impl Fn(&str) -> Option<Value>) -> Vec<String> {
        self.hosted
            .get(id)
            .into_iter()
            .flatten()
            .filter(|(entry, _)| {
                let f = fact(&format!("module.{id}.launch.{entry}"));
                matches!(phase_of(f.as_ref(), false), Phase::Running { .. })
            })
            .map(|(_, label)| label.clone())
            .collect()
    }

    /// Under In progress: from a dev folder and not added to the ribbon.
    pub fn in_progress(&self, id: &str) -> bool {
        self.dev.contains_key(id) && !self.added.iter().any(|a| a == id)
    }
}

/// The lines a control has for one app after the user's clicks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostNotes {
    pub stage: Option<Note>,
    /// The ribbon choice is being saved.
    pub stage_saving: bool,
    pub rows: BTreeMap<String, Note>,
    /// Entries whose Start with Hideout is being saved.
    pub saving: BTreeSet<String>,
}

/// What Hideout's side of the strip does (object safe, like `DevControl`). The shell reads it
/// on each frame it draws a strip or the ribbon; an implementation reads its saved settings
/// again only when something changed, never on a timer.
pub trait HostControl {
    /// The saved ribbon and page choices. `ids` are the apps the shell shows now: when they
    /// change (an app added or removed), the choices are read again.
    fn apps(&mut self, ids: &[String]) -> HostApps;
    /// What the last clicks on `id`'s strip left to say.
    fn notes(&mut self, id: &str) -> HostNotes;
    /// Whether this Hideout can start an app's entries at all: without it the strip has no
    /// rows, only its stage line.
    fn can_start(&self) -> bool;
    /// Whether the entry has a log to show.
    fn has_log(&mut self, id: &str, entry: &str) -> bool;
    /// Why the latest start of the entry, the user's or Hideout's own (Start with Hideout, a
    /// restart after a build), started nothing, as the engine says it; `None` once it starts.
    fn refusal(&mut self, _id: &str, _entry: &str) -> Option<String> {
        None
    }
    /// The entry's last log lines, oldest first.
    fn log(&mut self, id: &str, entry: &str) -> Vec<String>;
    /// The user's click. Only these clicks change a saved choice or start or stop anything.
    fn click(&mut self, c: HostClick);
    /// **Open in browser**: hands the address to Windows. Takes only a parsed address, never
    /// text, so nothing but its rebuilt URL can be opened.
    fn open_address(&mut self, id: &str, entry: &str, a: &LaunchAddress);
    /// The row of the entry changed phase: a line left by a press is over.
    fn phase_changed(&mut self, _id: &str, _entry: &str) {}
    /// How to ask for a frame once a save or the program's output changes off the window's
    /// thread.
    fn on_answer(&mut self, _wake: Waker) {}
}

/// The ribbon's app pages in order: (above the divider, under In progress). Above: the apps
/// as today (`shown`, in the shell's order) that are not from a dev folder and not added, then
/// the added apps in the order the user added them. Under: the dev-folder apps not added, in
/// the shell's order.
pub fn ribbon_order(shown: &[String], apps: &HostApps) -> (Vec<String>, Vec<String>) {
    let mut above: Vec<String> = shown
        .iter()
        .filter(|id| !apps.dev.contains_key(*id) && !apps.added.contains(id))
        .cloned()
        .collect();
    above.extend(apps.added.iter().filter(|a| shown.contains(a)).cloned());
    let under = shown
        .iter()
        .filter(|id| apps.in_progress(id))
        .cloned()
        .collect();
    (above, under)
}

#[cfg(windows)]
pub use draw::strip_ui;

/// **Open in browser**: hands the address's rebuilt text, whole, to Windows. Takes only a
/// parsed address, so nothing else can be opened from here. Whether Windows took it.
#[cfg(windows)]
pub fn open_in_browser(a: &LaunchAddress) -> bool {
    let url = a.to_string();
    log::info!("open in browser: {url}");
    crate::platform::try_open_url(&url)
}

#[cfg(windows)]
mod draw {
    use super::*;
    use crate::theme::{Rgb, Tokens};
    use eframe::egui::{self, Color32, RichText};

    fn c(rgb: Rgb) -> Color32 {
        Color32::from_rgb(rgb.0, rgb.1, rgb.2)
    }

    /// A button whose accessible name is its visible words.
    fn button(ui: &mut egui::Ui, text: &str, on: bool) -> egui::Response {
        ui.add_enabled(on, egui::Button::new(text))
    }

    /// A button with an accessible name longer than its words ("Copy the address of …").
    fn named(ui: &mut egui::Ui, text: &str, said: String) -> egui::Response {
        let b = ui.button(text);
        ui.ctx().accesskit_node_builder(b.id, |n| n.set_label(said));
        b
    }

    fn note_ui(ui: &mut egui::Ui, t: &Tokens, n: &Note) {
        let col = if n.error { t.attention } else { t.text_muted };
        let l = ui.add(egui::Label::new(RichText::new(&n.text).color(c(col))).wrap());
        let said = n.text.clone();
        ui.ctx().accesskit_node_builder(l.id, |b| {
            b.set_live(egui::accesskit::Live::Polite);
            b.set_label(said);
        });
    }

    /// The strip of `v` for the app `id`: a region named "<app> in Hideout". Returns what the
    /// user pressed. Nothing takes the focus by itself.
    pub fn strip_ui(ui: &mut egui::Ui, t: &Tokens, id: &str, v: &StripView) -> Vec<StripAct> {
        let mut acts = Vec::new();
        if !v.shown() {
            return acts;
        }
        ui.push_id(("hideout.host-strip", id), |ui| {
            let region = region_name(&v.app);
            ui.ctx().accesskit_node_builder(ui.unique_id(), |n| {
                n.set_role(egui::accesskit::Role::Region);
                n.set_label(region);
            });
            egui::Frame::new()
                .fill(c(t.surface))
                .stroke(egui::Stroke::new(1.0_f32, c(t.border)))
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if let Some(folder) = &v.stage {
                        stage_ui(ui, t, id, folder, v.stage_saving, &mut acts);
                    }
                    if let Some(n) = &v.stage_note {
                        note_ui(ui, t, n);
                    }
                    for (i, r) in v.rows.iter().enumerate() {
                        if i > 0 || v.stage.is_some() || v.stage_note.is_some() {
                            ui.separator();
                        }
                        ui.push_id(("row", &r.entry), |ui| row_ui(ui, t, id, r, &mut acts));
                    }
                });
        });
        ui.add_space(12.0);
        acts
    }

    fn stage_ui(
        ui: &mut egui::Ui,
        t: &Tokens,
        id: &str,
        folder: &str,
        saving: bool,
        acts: &mut Vec<StripAct>,
    ) {
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::Label::new(RichText::new(stage_line(folder)).color(c(t.text))).wrap());
            let words = if saving { SAVING } else { ADD_TO_RIBBON };
            if button(ui, words, !saving).clicked() {
                acts.push(StripAct::Click(HostClick::AddToRibbon(id.into())));
            }
        });
    }

    fn row_ui(ui: &mut egui::Ui, t: &Tokens, id: &str, r: &RowView, acts: &mut Vec<StripAct>) {
        let click = |c: fn(String, String) -> HostClick| c(id.to_string(), r.entry.clone());
        // A group named by its label.
        let label = r.label.clone();
        ui.ctx().accesskit_node_builder(ui.unique_id(), |n| {
            n.set_role(egui::accesskit::Role::Group);
            n.set_label(label);
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::Label::new(RichText::new(&r.label).strong().color(c(t.text))).wrap());
            let col = if r.attention {
                t.attention
            } else {
                t.text_muted
            };
            ui.add(egui::Label::new(RichText::new(&r.line).color(c(col))).wrap());
        });
        // Tab order: Start/Stop, Restart, Show log, Copy, Open in browser, Start with Hideout.
        ui.horizontal_wrapped(|ui| {
            if r.start && button(ui, START, true).clicked() {
                acts.push(StripAct::Click(click(|id, entry| HostClick::Start {
                    id,
                    entry,
                })));
            }
            if r.stop && button(ui, STOP, true).clicked() {
                acts.push(StripAct::Click(click(|id, entry| HostClick::Stop {
                    id,
                    entry,
                })));
            }
            if r.restart && button(ui, RESTART, true).clicked() {
                acts.push(StripAct::Click(click(|id, entry| HostClick::Restart {
                    id,
                    entry,
                })));
            }
            if r.show_log || r.log.is_some() {
                let words = if r.log.is_some() { HIDE_LOG } else { SHOW_LOG };
                if button(ui, words, true).clicked() {
                    acts.push(StripAct::ToggleLog(r.entry.clone()));
                }
            }
            if r.open_apps && button(ui, OPEN_APPS, true).clicked() {
                acts.push(StripAct::Click(HostClick::OpenApps));
            }
        });
        if let Some(a) = &r.address {
            ui.horizontal_wrapped(|ui| {
                // The rebuilt address only: plain mono text that wraps, never the file's text.
                ui.add(
                    egui::Label::new(RichText::new(a.to_string()).monospace().color(c(t.text)))
                        .wrap(),
                );
                if named(ui, COPY, copy_name(&r.label)).clicked() {
                    acts.push(StripAct::CopyAddress(r.entry.clone()));
                }
                if named(ui, OPEN_IN_BROWSER, open_name(&r.label)).clicked() {
                    acts.push(StripAct::OpenAddress(r.entry.clone()));
                }
            });
        }
        let mut on = r.start_with;
        let words = if r.saving { SAVING } else { START_WITH_HIDEOUT };
        let sw = ui.add_enabled(!r.saving, egui::Checkbox::new(&mut on, words));
        if sw.clicked() && on != r.start_with {
            acts.push(StripAct::Click(HostClick::StartWith {
                id: id.into(),
                entry: r.entry.clone(),
                on,
            }));
        }
        ui.label(
            RichText::new(START_WITH_LINE)
                .size(crate::kit::SMALL)
                .color(c(t.text_muted)),
        );
        if let Some(n) = &r.note {
            note_ui(ui, t, n);
        }
        if let Some(lines) = &r.log {
            log_ui(ui, t, id, r, lines, acts);
        }
    }

    /// The log box: the last lines, mono, following the end while scrolled to it.
    fn log_ui(
        ui: &mut egui::Ui,
        t: &Tokens,
        id: &str,
        r: &RowView,
        lines: &[String],
        acts: &mut Vec<StripAct>,
    ) {
        ui.add_space(6.0);
        egui::Frame::new()
            .fill(c(t.bg))
            .stroke(egui::Stroke::new(1.0_f32, c(t.border)))
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical()
                    .id_salt(("hideout.host-log", id, &r.entry))
                    .max_height(240.0)
                    .auto_shrink([false, true])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        if lines.is_empty() {
                            ui.label(RichText::new(LOG_EMPTY).color(c(t.text_muted)));
                        }
                        for l in lines {
                            ui.add(
                                egui::Label::new(RichText::new(l).monospace().color(c(t.text)))
                                    .wrap(),
                            );
                        }
                    });
            });
        ui.horizontal_wrapped(|ui| {
            if named(ui, COPY, copy_log_name(&r.label)).clicked() {
                acts.push(StripAct::CopyLog(r.entry.clone()));
            }
            if button(ui, OPEN_LOG_FILE, true).clicked() {
                acts.push(StripAct::Click(HostClick::OpenLogFile {
                    id: id.into(),
                    entry: r.entry.clone(),
                }));
            }
            if button(ui, HIDE_LOG, true).clicked() {
                acts.push(StripAct::ToggleLog(r.entry.clone()));
            }
        });
    }
}
