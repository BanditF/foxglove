//! The trees of pictures and videos (G5a; plan §2, §4): the Workbench page's section with the
//! gallery, and a job's own page. Pure: a view in, a tree out; the state is [`super::Generate`]'s.
//!
//! **One `Surface` in every builder.** The controls and words that a private app must never have
//! (plan §7: opening a file or folder, a path on screen, a description in a title, a record or a
//! cache on disk) are reachable only through the [`Surface`] the builder is given. The app only
//! ever has [`Surface::NORMAL`]; a private surface is one value, made later (G10b), and the tests
//! list every control behind it.
//!
//! Every control's words are its accessible name. A tile's picture is named by the title line
//! under it (its job's title, cut to one line), and its caption is visible text beside it. Nothing here says a number or a time it doesn't have.

use serde_json::{json, Value};

use super::store::{Detail, Job, Kind, State};
use super::words::{self, Removes};
use super::{Order, Show, Surface};
use crate::page::{heading, node, toned, with_children};

/// The section's id.
pub const SECTION: &str = "wb-gen";
/// The group's id in the list, and the page button's `group`.
pub const GROUP: &str = "gen";
/// A tile of the gallery holds at most this many results at first, and each Show more adds as many.
pub const TILES: usize = 24;
/// The most rows the list's group shows (the gallery shows the rest).
pub const ROWS: usize = 100;
/// Tiles in a row of the gallery.
pub const PER_ROW: usize = 3;
/// A tile's natural width in layout pixels.
pub const TILE_WIDTH: u32 = 160;

// The ids of the section.
pub const TITLE: &str = "wb-gen-title";
pub const SETUP: &str = "wb-gen-setup";
pub const SETUP_GO: &str = "wb-gen-setup-go";
pub const NOW: &str = "wb-gen-now";
pub const LEAD: &str = "wb-gen-lead";
pub const NEW_ROW: &str = "wb-gen-new-row";
pub const NEW: &str = "wb-gen-new";
pub const FOLDER: &str = "wb-gen-folder";
pub const SAID: &str = "wb-gen-said";
pub const VIEW: &str = "wb-gen-view";
pub const SHOW: &str = "wb-gen-show";
pub const ORDER: &str = "wb-gen-order";
pub const COUNT: &str = "wb-gen-count";
pub const GRID: &str = "wb-gen-grid";
pub const EMPTY_KIND: &str = "wb-gen-empty-kind";
pub const MORE: &str = "wb-gen-more";

// The ids of a job's page.
pub const JOB: &str = "wb-job";
pub const JOB_H: &str = "wb-job-h";
pub const JOB_STATE: &str = "wb-job-state";
pub const JOB_BUTTONS: &str = "wb-job-buttons";
pub const JOB_PLAY: &str = "wb-job-play";
pub const JOB_SHOW: &str = "wb-job-show";
pub const JOB_DELETE: &str = "wb-job-delete";
pub const JOB_SAID: &str = "wb-job-said";
pub const JOB_CONFIRM: &str = "wb-job-confirm";
pub const JOB_CONFIRM_LINE: &str = "wb-job-confirm-line";
pub const JOB_CONFIRM_BUTTONS: &str = "wb-job-confirm-buttons";
pub const JOB_YES: &str = "wb-job-confirm-yes";
pub const JOB_KEEP: &str = "wb-job-keep";
pub const JOB_RESULT: &str = "wb-job-result";
pub const JOB_CAP: &str = "wb-job-cap";
pub const JOB_PLAYS: &str = "wb-job-plays";
pub const JOB_RECAP: &str = "wb-job-recap";
// (G5b) The rest of a job's page.
pub const JOB_METER: &str = "wb-job-meter";
pub const JOB_LEFT: &str = "wb-job-left";
pub const JOB_NOTE: &str = "wb-job-note";
pub const JOB_GO: &str = "wb-job-go";
pub const JOB_GO_LINE: &str = "wb-job-go-line";
pub const JOB_GO_BUTTONS: &str = "wb-job-go-buttons";
pub const JOB_GO_YES: &str = "wb-job-go-yes";
pub const JOB_GO_FASTER: &str = "wb-job-go-faster";
pub const JOB_GO_CHANGE: &str = "wb-job-go-change";
pub const JOB_CANCEL: &str = "wb-job-cancel";
pub const JOB_NEXT: &str = "wb-job-next";
pub const JOB_STOP: &str = "wb-job-stop";
pub const JOB_RETRY: &str = "wb-job-retry";
pub const JOB_AGAIN: &str = "wb-job-again";
pub const JOB_ANOTHER: &str = "wb-job-another";
pub const JOB_FASTER: &str = "wb-job-faster";
pub const JOB_MODELS: &str = "wb-job-models";
pub const JOB_SETUP: &str = "wb-job-setup";
pub const JOB_CHANGE: &str = "wb-job-change";
pub const JOB_CHANGE_BTN: &str = "wb-job-change-btn";

/// A button of a job's page that G5b adds: its words are its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    pub id: &'static str,
    pub label: String,
    /// The line that takes the keyboard after the press.
    pub focus: Option<&'static str>,
    /// A page or section it takes the user to (it starts nothing).
    pub opens: Option<&'static str>,
}

impl Button {
    pub fn new(id: &'static str, label: impl Into<String>) -> Button {
        Button {
            id,
            label: label.into(),
            focus: Some(JOB_STATE),
            opens: None,
        }
    }

    fn node(&self) -> Value {
        let mut props = json!({"label": self.label});
        if let Some(f) = self.focus {
            props["focus_after"] = json!(f);
        }
        if let Some(o) = self.opens {
            props["opens"] = json!(o);
        }
        node("button", self.id, props)
    }
}

/// The time card of a job that needs the user's go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoCard {
    pub text: String,
    pub buttons: Vec<Button>,
}

/// What G5b adds to a job's page: the live state line, the meter, the time left, the card, the
/// buttons that come before Play, Show file and Delete, and the form of "Change it and make
/// another". `Ui::default()` is the G5a page, unchanged.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ui {
    /// The state line when it isn't the stored state's own words.
    pub line: Option<(String, &'static str)>,
    pub meter: Option<(u64, u64)>,
    pub left: Option<String>,
    pub note: Option<String>,
    pub card: Option<GoCard>,
    pub buttons: Vec<Button>,
    /// The form's nodes, drawn in the collapsed section "Change it and make another".
    pub change: Option<Vec<Value>>,
    pub change_open: bool,
}

/// Whether the runtime that makes pictures is on this PC (G4's to answer; in G5a only a switch).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setup {
    /// G4's runtime isn't there: the section says so, with Set up…
    NotInstalled,
    Installed,
}

/// A thumbnail the page may name: it is on the hub already.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub hash: String,
    pub width: u32,
    pub height: u32,
}

/// What the section draws.
pub struct SectionView<'a> {
    pub setup: Setup,
    /// Every job, newest first.
    pub jobs: &'a [Job],
    pub show: Show,
    pub order: Order,
    /// How many results the gallery holds now (24, and 24 more per Show more).
    pub shown: usize,
    pub gaming: bool,
    /// Why Gaming mode holds, for Making's line (gaming v2).
    pub cause: &'a crate::gaming::Cause,
    /// The answer to the last Open folder: words and tone.
    pub said: Option<(&'a str, &'a str)>,
    /// The thumbnail of a job's tile, when it is on the hub.
    pub thumb: &'a dyn Fn(&Job) -> Option<Shown>,
}

/// The title of a job as a row, a heading or a picture's name: the description's first line, or
/// on a surface that keeps no text from a description "Picture {n}" / "Video {n}" (plan §7.3).
pub fn title_of(surface: &Surface, jobs: &[Job], job: &Job) -> String {
    if !surface.text_titles {
        let n = 1 + jobs
            .iter()
            .filter(|o| o.kind == job.kind && (o.at, &o.id) < (job.at, &job.id))
            .count();
        let word = match job.kind {
            Kind::Picture => words::PICTURE,
            Kind::Video => words::VIDEO,
        };
        return format!("{word} {n}");
    }
    if job.title.is_empty() {
        match job.kind {
            Kind::Picture => words::PICTURE.into(),
            Kind::Video => words::VIDEO.into(),
        }
    } else {
        job.title.clone()
    }
}

/// The room of a tile's title line, in hundredths of the text's size: [`TILE_WIDTH`] is about
/// 11.4 of them.
const LINE_ROOM: u32 = 1100;

/// The most a letter takes of [`LINE_ROOM`], by its kind. The hub has no one-line text, so the
/// line is cut here, on the generous side.
fn letter_width(c: char) -> u32 {
    match c {
        ' ' | 'i' | 'j' | 'l' | 'I' | '.' | ',' | ':' | ';' | '\'' | '|' | '!' => 28,
        'f' | 'r' | 't' | '(' | ')' | '[' | ']' | '-' | '/' => 42,
        'm' | 'w' | 'M' | 'W' | '@' | '%' | '\u{2026}' => 95,
        'A'..='Z' | '&' => 72,
        c if c.is_ascii() => 58,
        c if u32::from(c) >= 0x1f000 => 140,
        c if u32::from(c) >= 0x1100 => 105,
        _ => 72,
    }
}

/// A job's title as a tile says it: one line under its picture, ending "\u{2026}" when cut. The
/// picture is named by the same words.
pub fn tile_line(title: &str) -> String {
    if title.chars().map(letter_width).sum::<u32>() <= LINE_ROOM {
        return title.to_string();
    }
    let mut room = LINE_ROOM - letter_width('\u{2026}');
    let cut: String = title
        .chars()
        .take_while(|c| {
            let w = letter_width(*c);
            let fits = w <= room;
            room = if fits { room - w } else { 0 };
            fits
        })
        .collect();
    format!("{}\u{2026}", cut.trim_end())
}

/// The caption of a result (S9).
pub fn caption(job: &Job) -> String {
    match job.kind {
        Kind::Picture => words::picture_caption(job.width, job.height),
        Kind::Video => words::video_caption(job.seconds, job.sound),
    }
}

/// The mark and its words for a job's row (S16). A mark always has its words.
pub fn mark_of(job: &Job) -> Option<(&'static str, &'static str)> {
    match &job.state {
        State::Waiting => Some(("running", words::WAITING)),
        State::Making => Some(("running", words::MAKING)),
        State::NeedsGo => Some(("attention", words::NEEDS_GO)),
        State::Failed(_) => Some(("attention", words::DIDNT_FINISH)),
        State::Done if !job.opened => Some(("ok", words::DONE)),
        State::Done | State::Stopped | State::StuckStop | State::Cancelled => None,
    }
}

/// What Delete removes for a job, for its question (S17).
pub fn removes(job: &Job) -> Removes {
    if job.is_live() {
        Removes::Making
    } else if job.file.is_some() {
        match job.kind {
            Kind::Picture => Removes::Picture,
            Kind::Video => Removes::Video,
        }
    } else {
        Removes::Nothing
    }
}

/// The results the gallery may show, in the order asked: finished jobs of the wanted kind.
pub fn results(jobs: &[Job], show: Show, order: Order) -> Vec<&Job> {
    let mut out: Vec<&Job> = jobs
        .iter()
        .filter(|j| j.is_result())
        .filter(|j| match show {
            Show::All => true,
            Show::Pictures => j.kind == Kind::Picture,
            Show::Videos => j.kind == Kind::Video,
        })
        .collect();
    // `jobs` is newest first already.
    if order == Order::Oldest {
        out.reverse();
    }
    out
}

/// The jobs that wait or are being made, the one being made first, then the line in order.
pub fn busy(jobs: &[Job]) -> Vec<&Job> {
    let mut out: Vec<&Job> = jobs
        .iter()
        .filter(|j| matches!(j.state, State::Waiting | State::Making))
        .collect();
    // Oldest first within a state: the line moves forward; the one being made leads.
    out.sort_by(|a, b| {
        (a.state != State::Making)
            .cmp(&(b.state != State::Making))
            .then(a.at.cmp(&b.at))
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

fn choice(id: &str, label: &str, options: &[&str], value: &str) -> Value {
    node(
        "choice",
        id,
        json!({"label": label, "options": options, "value": value}),
    )
}

/// The Workbench page's section (§2.1, §2.3).
pub fn section(surface: &Surface, v: &SectionView) -> Value {
    let mut kids = vec![heading(TITLE, 2, words::HEADING)];
    if v.setup == Setup::NotInstalled {
        kids.push(toned(SETUP, words::NOT_SET_UP, "attention"));
        kids.push(with_children(
            node("row", "wb-gen-setup-row", json!({})),
            vec![node("button", SETUP_GO, json!({"label": words::SET_UP}))],
        ));
        return with_children(node("column", SECTION, json!({})), kids);
    }
    let busy = busy(v.jobs);
    if let Some(first) = busy.first() {
        let (text, tone) = if v.gaming {
            (v.cause.making(busy.len()), "attention")
        } else {
            let title = title_of(surface, v.jobs, first);
            (words::making(&title, busy.len() - 1), "active")
        };
        // With nothing being made (`busy` puts that one first), the label says they only wait.
        let label = if first.state == State::Making {
            words::MAKING_NOW
        } else {
            words::WAITING
        };
        kids.push(node(
            "value",
            NOW,
            json!({"label": label, "value": text, "tone": tone, "live": true}),
        ));
    }
    if v.jobs.is_empty() {
        kids.push(node("label", LEAD, json!({"text": words::LEAD})));
    }
    let mut buttons = vec![node(
        "button",
        NEW,
        json!({"label": words::NEW, "new": true, "group": GROUP}),
    )];
    // Open folder leaves a trace (recent places): not on a surface that opens no files.
    if surface.files {
        buttons.push(node(
            "button",
            FOLDER,
            json!({"label": words::OPEN_FOLDER, "focus_after": SAID}),
        ));
    }
    kids.push(with_children(node("row", NEW_ROW, json!({})), buttons));
    if let Some((text, tone)) = v.said {
        kids.push(node(
            "value",
            SAID,
            json!({"label": words::OPEN_FOLDER, "value": text, "tone": tone, "live": true}),
        ));
    }
    let all = results(v.jobs, Show::All, Order::Newest);
    if all.len() >= 2 {
        kids.push(with_children(
            node("row", VIEW, json!({})),
            vec![
                choice(
                    SHOW,
                    words::SHOW_LABEL,
                    &[words::SHOW_ALL, words::SHOW_PICTURES, words::SHOW_VIDEOS],
                    v.show.words(),
                ),
                choice(
                    ORDER,
                    words::ORDER_LABEL,
                    &[words::NEWEST, words::OLDEST],
                    v.order.words(),
                ),
            ],
        ));
    }
    if all.is_empty() {
        return with_children(node("column", SECTION, json!({})), kids);
    }
    let wanted = results(v.jobs, v.show, v.order);
    if wanted.is_empty() {
        let none = match v.show {
            Show::Videos => words::NO_VIDEOS,
            _ => words::NO_PICTURES,
        };
        kids.push(toned(EMPTY_KIND, none, "off"));
        return with_children(node("column", SECTION, json!({})), kids);
    }
    let n = v.shown.min(wanted.len());
    // Live, so the last Show more can leave it the keyboard when its button goes (#1875).
    kids.push(node(
        "value",
        COUNT,
        json!({"value": words::count(n, wanted.len()), "tone": "off", "live": true}),
    ));
    let tiles: Vec<Value> = wanted
        .iter()
        .take(n)
        .map(|job| tile(surface, v, job))
        .collect();
    // A `row` doesn't wrap its children as blocks and a `grid` sizes its columns by what it held
    // when it was first drawn (a picture still arriving), so the tiles stand in rows of
    // [`PER_ROW`]: three at 160 px fit the narrowest window.
    let rows: Vec<Value> = tiles
        .chunks(PER_ROW)
        .enumerate()
        .map(|(i, r)| with_children(node("row", format!("{GRID}-{i}"), json!({})), r.to_vec()))
        .collect();
    kids.push(with_children(node("column", GRID, json!({})), rows));
    if wanted.len() > n {
        let next = TILES.min(wanted.len() - n);
        kids.push(node(
            "button",
            MORE,
            json!({"label": words::more(next), "focus_after": COUNT}),
        ));
    }
    with_children(node("column", SECTION, json!({})), kids)
}

fn tile(surface: &Surface, v: &SectionView, job: &Job) -> Value {
    let id = format!("wb-gen-t-{}", job.id);
    let mut kids = Vec::new();
    // A tile with no thumbnail (a video with no poster, a file that can't be shown, one not made
    // yet) is its two lines, never an empty box.
    let line = tile_line(&title_of(surface, v.jobs, job));
    let mut column = json!({});
    if let Some(t) = (v.thumb)(job) {
        // (contract 1.53) The caption stands close to its picture.
        column = json!({"gap": "tight"});
        let mut props = json!({"hash": t.hash, "aspect": aspect(t.width, t.height),
                               "width": TILE_WIDTH, "label": line});
        // (contract 1.49) `opens` takes a click or Enter on the picture to the job's page, as
        // its list row does. Only for a job the list holds (its newest [`ROWS`]): a tile past
        // them keeps opening its picture larger, since the hub has no row to open.
        if v.jobs.iter().take(ROWS).any(|j| j.id == job.id) {
            props["opens"] = json!(format!("child:{}", job.id));
        }
        kids.push(node("image", format!("{id}-img"), props));
    }
    kids.push(toned(format!("{id}-title"), line, "off"));
    kids.push(toned(format!("{id}-cap"), caption(job), "off"));
    with_children(node("column", id, column), kids)
}

fn aspect(w: u32, h: u32) -> f64 {
    (f64::from(w) / f64::from(h.max(1)) * 10_000.0).round() / 10_000.0
}

/// What a job's page draws.
pub struct JobView<'a> {
    pub job: &'a Job,
    pub detail: &'a Detail,
    pub ui: Ui,
    /// The row's title (the page's heading and the picture's name).
    pub title: String,
    /// A finished job's file is in the outputs folder.
    pub file_there: bool,
    /// The 512 px picture (a picture, or a video's poster), when it is on the hub.
    pub result: Option<Shown>,
    /// The picture couldn't be made small (`earlier::words::unshown` says so).
    pub unshown: bool,
    /// Delete was pressed: the question is open.
    pub confirming: bool,
    /// The last answer to a press: words and tone.
    pub said: Option<(&'a str, &'a str, &'a str)>,
    /// The outputs folder and the file's path, for the lines that name them.
    pub folder: &'a str,
    pub path: &'a str,
}

/// The state line's words and tone (§4.2, the G5a states).
fn state_line(surface: &Surface, v: &JobView) -> (String, &'static str) {
    match &v.job.state {
        State::Waiting => (words::WAITING.into(), "active"),
        State::Making => (words::MAKING.into(), "active"),
        State::NeedsGo => (words::NEEDS_GO.into(), "attention"),
        State::Failed(cause) => (cause.words_in(surface.paths), "attention"),
        State::Done if !v.file_there => (
            words::file_missing(surface.paths.then_some(v.folder)),
            "attention",
        ),
        State::Done => (words::done(v.job.took), "ok"),
        State::Stopped => (words::STOPPED.into(), "off"),
        State::StuckStop => (words::STUCK.into(), "off"),
        State::Cancelled => (words::CANCELLED.into(), "off"),
    }
}

/// A job's page (§4.1): the title, the state, the buttons, the answer, the question when Delete
/// was pressed, the picture, its caption and the recap.
pub fn job_page(surface: &Surface, v: &JobView) -> Value {
    let job = v.job;
    let mut kids = vec![heading(JOB_H, 1, &v.title)];
    let (line, tone) = v.ui.line.clone().unwrap_or_else(|| state_line(surface, v));
    let label = match job.kind {
        Kind::Picture => words::PICTURE,
        Kind::Video => words::VIDEO,
    };
    kids.push(node(
        "value",
        JOB_STATE,
        json!({"label": label, "value": line, "tone": tone, "live": true}),
    ));
    if let Some((k, n)) = v.ui.meter {
        kids.push(node(
            "meter",
            JOB_METER,
            json!({"label": words::step_of(k, n), "value": k, "max": n}),
        ));
    }
    if let Some(left) = &v.ui.left {
        kids.push(toned(JOB_LEFT, left.clone(), "off"));
    }
    if let Some(note) = &v.ui.note {
        kids.push(toned(JOB_NOTE, note.clone(), "off"));
    }
    if let Some(card) = &v.ui.card {
        kids.push(with_children(
            node("column", JOB_GO, json!({})),
            vec![
                node(
                    "value",
                    JOB_GO_LINE,
                    json!({"label": words::GO_CARD, "value": card.text, "tone": "attention",
                           "live": true}),
                ),
                with_children(
                    node("row", JOB_GO_BUTTONS, json!({})),
                    card.buttons.iter().map(Button::node).collect(),
                ),
            ],
        ));
    }
    let mut buttons: Vec<Value> = v.ui.buttons.iter().map(Button::node).collect();
    // Play, Show file: they leave traces in recent files and the player's history, so a surface
    // that opens no files has neither (plan §7.1). Both need the file to be there.
    let finished = job.state == State::Done && v.file_there;
    if surface.files && finished {
        if job.kind == Kind::Video {
            buttons.push(node(
                "button",
                JOB_PLAY,
                json!({"label": words::PLAY, "focus_after": JOB_SAID}),
            ));
        }
        buttons.push(node(
            "button",
            JOB_SHOW,
            json!({"label": words::SHOW_FILE, "focus_after": JOB_SAID}),
        ));
    }
    buttons.push(node(
        "button",
        JOB_DELETE,
        json!({"label": words::DELETE, "focus_after": JOB_CONFIRM_LINE}),
    ));
    kids.push(with_children(node("row", JOB_BUTTONS, json!({})), buttons));
    if let Some((text, tone, button)) = v.said {
        kids.push(node(
            "value",
            JOB_SAID,
            json!({"label": button, "value": text, "tone": tone, "live": true}),
        ));
    }
    if v.confirming {
        kids.push(with_children(
            node("column", JOB_CONFIRM, json!({})),
            vec![
                node(
                    "value",
                    JOB_CONFIRM_LINE,
                    json!({"label": label, "value": words::ask(&v.title, removes(job)),
                           "tone": "attention", "live": true}),
                ),
                with_children(
                    node("row", JOB_CONFIRM_BUTTONS, json!({})),
                    vec![
                        node("button", JOB_YES, json!({"label": words::DELETE_FOREVER})),
                        node(
                            "button",
                            JOB_KEEP,
                            json!({"label": words::KEEP, "focus_after": JOB_STATE}),
                        ),
                    ],
                ),
            ],
        ));
    }
    if finished {
        if let Some(t) = &v.result {
            kids.push(node(
                "image",
                JOB_RESULT,
                json!({"hash": t.hash, "aspect": aspect(t.width, t.height), "width": t.width,
                       "label": v.title}),
            ));
        } else if v.unshown {
            let name = v.title.clone();
            kids.push(toned(
                "wb-job-unshown",
                crate::earlier::words::unshown(&name),
                "attention",
            ));
        }
        kids.push(toned(JOB_CAP, caption(job), "off"));
        if job.kind == Kind::Video && surface.files {
            kids.push(toned(JOB_PLAYS, words::PLAYS, "off"));
        }
    }
    kids.push(recap(surface, v));
    if let Some(form) = &v.ui.change {
        kids.push(with_children(
            node(
                "section",
                JOB_CHANGE,
                json!({"title": words::CHANGE_SECTION, "open": v.ui.change_open}),
            ),
            form.clone(),
        ));
    }
    with_children(node("column", JOB, json!({})), kids)
}

fn recap(surface: &Surface, v: &JobView) -> Value {
    let d = v.detail;
    let mut kids = vec![heading("wb-job-recap-title", 2, words::RECAP)];
    kids.push(node(
        "label",
        "wb-job-recap-label",
        json!({"text": words::DESCRIPTION}),
    ));
    kids.push(node(
        "text",
        "wb-job-recap-text",
        json!({"text": d.description}),
    ));
    let mut settings = vec![d.kind.as_str(), d.shape.as_str()];
    if let Some(l) = d.length.as_deref().filter(|_| v.job.kind == Kind::Video) {
        settings.push(l);
    }
    settings.push(d.quality.as_str());
    if let Some(s) = d.style.as_deref() {
        settings.push(s);
    }
    kids.push(toned(
        "wb-job-recap-settings",
        settings
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" \u{b7} "),
        "off",
    ));
    kids.push(toned(
        "wb-job-recap-made",
        words::made_with(&d.model, d.seed, &d.made),
        "off",
    ));
    if surface.paths && v.job.state == State::Done && v.file_there {
        kids.push(toned("wb-job-recap-file", words::file_line(v.path), "off"));
    }
    with_children(node("column", JOB_RECAP, json!({})), kids)
}
