//! The Generate page (G5b; plan `review\workbench\ux-plan-g5b-generate.md` section 2 and 3.1):
//! what the page says before Make it, in the plan's order of precedence, and the form's tree.
//!
//! Pure: a [`World`] (what the app knows of the maker, the models on this PC, the saved picks, the
//! history of times and Gaming mode) and a [`Draft`] in, a [`Page`] and a tree out. Nothing here
//! reads a disk or starts anything.
//!
//! What must hold:
//! - **One line at a time**, the highest of the plan's table wins (B1 to B7, M1 to M3, G1, G2).
//!   A state that blocks hides the form; a model state hides only the field.
//! - **A choice is drawn only with two or more options** from the chosen model's own data, and
//!   nothing from the pin alone. With no data the page is V3, with no form and no field.
//! - **Never silent.** A saved model the pin no longer lists is named (V5, or S78 with no title
//!   saved) and its key is not rewritten. A saved model with files gone is M1, M2 or M3.
//! - **Unknown is unknown.** No history and no table: Time says it isn't known, nothing says
//!   "quick", and the unknown never decides a card.
//! - **The description is a value.** [`clean`] is the only change made to it; it is never put in
//!   a title, a log line, a file name or a settings file.

use std::sync::Arc;

use serde_json::{json, Value};

use super::words::{self, Cause};
use crate::page::{heading, node, toned, with_children};
use crate::route_comfy::options::{Options, Picks};
use crate::route_comfy::pin::VideoModel;
use crate::route_comfy::times::{self, Times};

/// A job estimated at more than this many seconds asks first (plan 3.4: `show_progress_s`).
pub const SHOW_PROGRESS_S: u64 = 120;
/// A job estimated at this many seconds or fewer shows only "Making it…" and "Done".
pub const JUST_DO_S: u64 = 30;
/// The most characters of a description.
pub const MAX_CHARS: usize = 2_000;

// ---- the draft page's ids (focus order = tree order) ----
pub const PAGE: &str = "wb-gen-new";
pub const H: &str = "wb-gen-h";
pub const LOCAL: &str = "wb-gen-local";
pub const ONLY: &str = "wb-gen-only";
pub const LINE: &str = "wb-gen-line";
pub const LINE_ROW: &str = "wb-gen-line-row";
pub const LINE_GO: &str = "wb-gen-line-go";
pub const NOTE: &str = "wb-gen-note";
pub const REFUSED: &str = "wb-gen-refused";
pub const MODEL: &str = "wb-gen-model";
pub const SHAPE: &str = "wb-gen-shape";
pub const LENGTH: &str = "wb-gen-length";
pub const QUALITY: &str = "wb-gen-quality";
pub const STYLE: &str = "wb-gen-style";
pub const TIME: &str = "wb-gen-time";
pub const PROMPT: &str = "wb-gen-prompt";

/// A local time of day, to the second, and the same instant as seconds since 1970.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub year: u32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub epoch_s: u64,
}

impl Stamp {
    /// This PC's local time now.
    pub fn now() -> Stamp {
        let epoch_s = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::SystemInformation::GetLocalTime;
            // SAFETY: a plain out value.
            let t = unsafe {
                let mut t = std::mem::zeroed();
                GetLocalTime(&mut t);
                t
            };
            Stamp {
                year: u32::from(t.wYear),
                month: u32::from(t.wMonth),
                day: u32::from(t.wDay),
                hour: u32::from(t.wHour),
                minute: u32::from(t.wMinute),
                second: u32::from(t.wSecond),
                epoch_s,
            }
        }
        #[cfg(not(windows))]
        {
            Stamp::of_epoch(epoch_s)
        }
    }

    /// UTC `epoch_s` (the days since 1970 by the civil-calendar rule).
    pub fn of_epoch(epoch_s: u64) -> Stamp {
        let days = (epoch_s / 86_400) as i64;
        let rest = (epoch_s % 86_400) as u32;
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let year = (yoe + era * 400 + i64::from(month <= 2)) as u32;
        Stamp {
            year,
            month,
            day,
            hour: rest / 3600,
            minute: rest % 3600 / 60,
            second: rest % 60,
            epoch_s,
        }
    }

    /// The name files get, from the time and the kind only: `2026-12-14_14-02-11_video`.
    pub fn stem(&self, video: bool) -> String {
        format!(
            "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}_{}",
            self.year,
            self.month,
            self.day,
            self.hour,
            self.minute,
            self.second,
            if video { "video" } else { "picture" }
        )
    }

    /// "2026-12-14 14:02", for a recap.
    pub fn made(&self) -> String {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute
        )
    }
}

/// Where the app gets the time: a closure, so a test's clock can stand still.
pub type Clock = Arc<dyn Fn() -> Stamp + Send + Sync>;

/// What the maker says, as the page needs it (the Engines block's phase, folded).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Base {
    /// Set up (or not known to be otherwise): the page may make something.
    Ready,
    /// B1: not set up, or not finished.
    NotSet,
    /// B2: setting up.
    Setting,
    /// B3: can't be set up here.
    Cant,
    /// B4: needs repair.
    Repair,
    /// B5: this version can't make anything.
    NotReadyVersion,
}

/// What making room for a job costs, in the estimate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Room {
    /// Nothing to put to sleep.
    #[default]
    None,
    Known(u64),
    /// A model must be put to sleep and how long that takes isn't known: so is the estimate.
    Unknown,
}

/// A video model as the page sees it: the pin's entry, how many of its files are on this PC, and
/// the option data of its template (None: none shipped, or damaged).
#[derive(Debug, Clone, PartialEq)]
pub struct ModelView {
    pub entry: VideoModel,
    /// How many files the model has, and how many are on this PC.
    pub files: usize,
    pub here: usize,
    /// The names of the files that are not here, in the entry's order.
    pub missing: Vec<String>,
    pub options: Option<Options>,
}

impl ModelView {
    pub fn id(&self) -> &str {
        &self.entry.id
    }

    pub fn title(&self) -> &str {
        &self.entry.title
    }

    /// Every file is here (a model with no files is never "all here").
    pub fn all_here(&self) -> bool {
        self.files > 0 && self.here == self.files
    }
}

/// The last picks, saved in `workbench.toml` `[generate]`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Saved {
    pub model: Option<String>,
    /// The title saved beside the id, so a model the app no longer lists can still be named.
    pub model_title: Option<String>,
    pub picks: Picks,
}

fn plain(s: &str) -> bool {
    (1..=40).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn plain_title(s: &str) -> bool {
    (1..=80).contains(&s.chars().count())
        && !s
            .chars()
            .any(|c| c.is_control() || super::age::invisible(c))
}

impl Saved {
    /// Reads `[generate]` of `<data>\workbench.toml`; a key that isn't a plain id reads as nothing.
    pub fn read(data: &std::path::Path) -> Saved {
        let Some(table) = crate::context::read_capped(&data.join(crate::settings::FILE))
            .ok()
            .flatten()
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|t| toml::from_str::<toml::Table>(&t).ok())
        else {
            return Saved::default();
        };
        let Some(t) = table.get(crate::library::TABLE).and_then(|v| v.as_table()) else {
            return Saved::default();
        };
        let id = |k: &str| {
            t.get(k)
                .and_then(|v| v.as_str())
                .filter(|s| plain(s))
                .map(str::to_string)
        };
        Saved {
            model: id("video_model"),
            model_title: t
                .get("video_model_title")
                .and_then(|v| v.as_str())
                .filter(|s| plain_title(s))
                .map(str::to_string),
            picks: Picks {
                shape: id("shape").unwrap_or_default(),
                length: id("length").unwrap_or_default(),
                quality: id("quality").unwrap_or_default(),
                style: id("style").unwrap_or_default(),
            },
        }
    }
}

/// One edit of the saved picks: each key and its value (a plain id, or a title).
pub fn edit(pairs: &[(&'static str, String)], table: &mut toml::Table) {
    let entry = table
        .entry(crate::library::TABLE)
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    if !entry.is_table() {
        *entry = toml::Value::Table(toml::Table::new());
    }
    if let Some(t) = entry.as_table_mut() {
        for (k, v) in pairs {
            t.insert((*k).into(), toml::Value::String(v.clone()));
        }
    }
}

/// Everything the page knows beside its own draft.
#[derive(Debug, Clone, PartialEq)]
pub struct World {
    pub base: Base,
    /// This build can make something (`maker::Ready::ok`).
    pub ready: bool,
    /// The pin's video models in rank order.
    pub models: Vec<ModelView>,
    pub saved: Saved,
    pub gaming: bool,
    pub cause: crate::gaming::Cause,
    pub reserved: bool,
    /// The Models section is on the Workbench page (Go to Models has somewhere to go).
    pub models_page: bool,
    pub times: Times,
    /// The maker would have to be started for this job (its own runs are of two kinds).
    pub cold: bool,
    pub room: Room,
    /// `job_max_s` of the pin.
    pub job_max_s: u64,
}

impl Default for World {
    /// Nothing known: the page says it can't make anything here.
    fn default() -> World {
        World {
            base: Base::NotReadyVersion,
            ready: false,
            models: Vec::new(),
            saved: Saved::default(),
            gaming: false,
            cause: crate::gaming::Cause::Unnamed,
            reserved: false,
            models_page: true,
            times: Times::default(),
            cold: true,
            room: Room::None,
            job_max_s: 3600,
        }
    }
}

impl World {
    pub fn model(&self, id: &str) -> Option<&ModelView> {
        self.models.iter().find(|m| m.id() == id)
    }

    fn usable(&self) -> impl Iterator<Item = (usize, &ModelView)> {
        self.models
            .iter()
            .enumerate()
            .filter(|(_, m)| m.options.is_some())
    }

    /// The model used when nothing is picked: the lowest rank all here, else the lowest rank.
    fn default_model(&self) -> Option<usize> {
        self.usable()
            .find(|(_, m)| m.all_here())
            .or_else(|| self.usable().next())
            .map(|(i, _)| i)
    }

    /// The first model other than `not` that is all here.
    pub fn other_here(&self, not: &str) -> Option<&ModelView> {
        self.usable()
            .map(|(_, m)| m)
            .find(|m| m.id() != not && m.all_here())
    }

    /// How long `picks` take with model `mi`: this PC's own runs, else the model's table, plus
    /// the room cost; None when any of it isn't known.
    pub fn estimate(&self, mi: usize, picks: &Picks) -> Option<u64> {
        let m = self.models.get(mi)?;
        let key = m.options.as_ref()?.size_key(picks)?;
        let base = times::estimate(&self.times, &m.entry, &key, self.cold)?;
        match self.room {
            Room::None => Some(base),
            Room::Known(s) => Some(base.saturating_add(s)),
            Room::Unknown => None,
        }
    }
}

/// A draft's own picks: what the user changed on this page (None: the saved pick or the first).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub model: Option<String>,
    pub shape: Option<String>,
    pub length: Option<String>,
    pub quality: Option<String>,
    pub style: Option<String>,
    /// The field's id counter: a fresh id makes the hub take a new `value` (Change it).
    pub field: u32,
    /// Words to start the field with (Change it and make another), or the description a stale
    /// submit gave back. In memory only: a draft is never stored.
    pub text: Option<String>,
    /// V8: the model's files went between drawing the page and pressing Make it. The field stays
    /// (with the text) and the line shows under the page's own line, while the files are missing.
    pub refused: Option<String>,
}

/// The code of a page state (the plan's table), for the tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    B1,
    B2,
    B3,
    B4,
    B5,
    B6,
    B7,
    M1,
    M2,
    M3,
    G1,
    G2,
    Ok,
}

/// The button a line names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    SetUp,
    GoToEngines,
    GoToModels,
}

impl Btn {
    pub fn label(self) -> &'static str {
        match self {
            Btn::SetUp => words::SET_UP,
            Btn::GoToEngines => words::GO_TO_ENGINES,
            Btn::GoToModels => words::GO_TO_MODELS,
        }
    }

    pub fn opens(self) -> &'static str {
        match self {
            Btn::SetUp | Btn::GoToEngines => "page#wb-engine-gen",
            Btn::GoToModels => "page#wb-models",
        }
    }
}

/// What the page says and draws before Make it.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub code: Code,
    pub line: Option<String>,
    pub button: Option<Btn>,
    /// The choices and Time are drawn.
    pub form: bool,
    /// The description field is drawn.
    pub field: bool,
    /// V5 or S78: the saved model isn't in this version.
    pub note: Option<String>,
    /// The model the form is for (an index into the world's models).
    pub model: Option<usize>,
}

fn blocked(code: Code, line: &str, button: Option<Btn>) -> Page {
    Page {
        code,
        line: Some(line.into()),
        button,
        form: false,
        field: false,
        note: None,
        model: None,
    }
}

/// The model the page is for, and the note when a saved model isn't listed.
fn chosen(w: &World, d: &Draft) -> (Option<usize>, Option<String>) {
    let by = |id: &str| w.usable().find(|(_, m)| m.id() == id).map(|(i, _)| i);
    if let Some(i) = d.model.as_deref().and_then(by) {
        return (Some(i), None);
    }
    if let Some(i) = w.saved.model.as_deref().and_then(by) {
        return (Some(i), None);
    }
    let default = w.default_model();
    // A saved model that the pin no longer lists is said, with the title saved beside it.
    let note = match (&w.saved.model, default) {
        (Some(id), Some(i)) if w.model(id).is_none() => Some(words::v5(
            w.saved.model_title.as_deref(),
            w.models[i].title(),
        )),
        _ => None,
    };
    (default, note)
}

/// The page's state: the plan's table, highest first (3.1).
pub fn page(w: &World, d: &Draft) -> Page {
    match w.base {
        Base::NotSet => return blocked(Code::B1, words::NOT_SET_UP, Some(Btn::SetUp)),
        Base::Setting => return blocked(Code::B2, words::V4, Some(Btn::GoToEngines)),
        Base::Cant => return blocked(Code::B3, words::V1, Some(Btn::GoToEngines)),
        Base::Repair => return blocked(Code::B4, words::V2, Some(Btn::GoToEngines)),
        Base::NotReadyVersion => return blocked(Code::B5, words::V3, None),
        Base::Ready => {}
    }
    if !w.ready {
        return blocked(Code::B5, words::V3, None);
    }
    if w.models.is_empty() {
        return blocked(Code::B6, words::V5B, None);
    }
    let (mi, note) = chosen(w, d);
    let Some(mi) = mi else {
        return blocked(Code::B7, words::S33, None);
    };
    let m = &w.models[mi];
    let models = |b: Btn| w.models_page.then_some(b);
    let (code, line, button) = if m.all_here() {
        if w.gaming {
            (Code::G1, Some(words::S29.to_string()), None)
        } else if w.reserved {
            (Code::G2, Some(words::S30.to_string()), None)
        } else {
            (Code::Ok, None, None)
        }
    } else if let Some(o) = w.other_here(m.id()) {
        (
            Code::M3,
            Some(words::s76(m.title(), o.title())),
            models(Btn::GoToModels),
        )
    } else if m.here == 0 {
        (
            Code::M1,
            Some(words::s31(m.title())),
            models(Btn::GoToModels),
        )
    } else {
        (
            Code::M2,
            Some(words::s77(
                m.title(),
                m.files.saturating_sub(m.here),
                m.files,
            )),
            models(Btn::GoToModels),
        )
    };
    Page {
        code,
        line,
        button,
        form: true,
        field: !matches!(code, Code::M1 | Code::M2 | Code::M3) || d.refused.is_some(),
        note,
        model: Some(mi),
    }
}

/// The picks a draft means for model `mi`: its own, else the saved ones, else the first option of
/// each; a pick the data no longer lists falls back with no line.
pub fn picks(w: &World, mi: usize, d: &Draft) -> Picks {
    let Some(o) = w.models.get(mi).and_then(|m| m.options.as_ref()) else {
        return Picks::default();
    };
    let own = |draft: &Option<String>, saved: &str| draft.clone().unwrap_or_else(|| saved.into());
    o.defaults(&Picks {
        shape: own(&d.shape, &w.saved.picks.shape),
        length: own(&d.length, &w.saved.picks.length),
        quality: own(&d.quality, &w.saved.picks.quality),
        style: own(&d.style, &w.saved.picks.style),
    })
}

/// What to do about a job estimated at `est` seconds (plan 3.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// 30 seconds or fewer: runs, phases folded, no meter.
    Folded,
    /// 30 seconds to 2 minutes: runs, with phases, meter and time left.
    Progress,
    /// Over 2 minutes: asks first.
    Card,
    /// Not known: runs with phases and meter, never asks, never "quick".
    Unknown,
}

pub fn rule(est: Option<u64>) -> Rule {
    match est {
        None => Rule::Unknown,
        Some(s) if s <= JUST_DO_S => Rule::Folded,
        Some(s) if s <= SHOW_PROGRESS_S => Rule::Progress,
        Some(_) => Rule::Card,
    }
}

/// Cleans a description (plan 2.4): CR LF becomes LF, every other control character but LF and TAB
/// becomes a space, then trim. Nothing else is changed: it is data, never spliced into anything.
pub fn clean(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .filter(|c| !super::age::invisible(*c))
        .map(|c| {
            if c.is_control() && !matches!(c, '\n' | '\t') {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Why a description was refused at submit: the words the hub shows while putting the text back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Empty,
    TooLong,
    Age,
}

impl Refusal {
    pub fn words(&self) -> &'static str {
        match self {
            Refusal::Empty => words::V7,
            Refusal::TooLong => words::S28,
            Refusal::Age => words::AGE,
        }
    }
}

/// The description as it will be used, or why not. The age check is last, so its refusal is the
/// only one that reads the words; a refused description is never stored.
pub fn check_text(raw: &str) -> Result<String, Refusal> {
    let text = clean(raw);
    if text.is_empty() {
        return Err(Refusal::Empty);
    }
    if text.chars().count() > MAX_CHARS {
        return Err(Refusal::TooLong);
    }
    if super::age::refused(&text) {
        return Err(Refusal::Age);
    }
    Ok(text)
}

/// The title of a job: the description's first line, cut to 60 characters with "…".
pub fn title_of(text: &str) -> String {
    let first = text.lines().map(str::trim).find(|l| !l.is_empty());
    let line: String = first.unwrap_or_default().chars().collect();
    let n = super::store::TITLE;
    if line.chars().count() <= n {
        line
    } else {
        let cut: String = line.chars().take(n - 1).collect();
        format!("{}\u{2026}", cut.trim_end())
    }
}

// ---- the tree ----

fn choice(id: &str, label: &str, options: Vec<String>, value: &str) -> Value {
    node(
        "choice",
        id,
        json!({"label": label, "options": options, "value": value}),
    )
}

/// What the form needs to be drawn, for the page and for "Change it and make another".
pub struct FormView<'a> {
    pub w: &'a World,
    pub page: &'a Page,
    pub d: &'a Draft,
    /// The picks as resolved.
    pub picks: &'a Picks,
}

/// The id of the description field now: the first draw's, then one per fresh counter.
pub fn field_id(n: u32) -> String {
    if n == 0 {
        PROMPT.into()
    } else {
        format!("{PROMPT}-{n}")
    }
}

/// The choices, Time and the field (when the page has them), in the plan's order.
pub fn form_nodes(v: &FormView) -> Vec<Value> {
    let mut kids = Vec::new();
    let (w, page) = (v.w, v.page);
    let Some(mi) = page.model.filter(|_| page.form) else {
        return kids;
    };
    let m = &w.models[mi];
    let Some(o) = m.options.as_ref() else {
        return kids;
    };
    // Video model: two or more entries in the pin, in rank order.
    if w.models.len() >= 2 {
        let opts: Vec<String> = w
            .models
            .iter()
            .map(|x| words::model_option(x.title(), x.entry.sound, x.all_here()))
            .collect();
        let now = words::model_option(m.title(), m.entry.sound, m.all_here());
        kids.push(choice(MODEL, words::VIDEO_MODEL, opts, &now));
    }
    if o.shapes.len() >= 2 {
        let title = o.shape(&v.picks.shape).map_or("", |s| s.title.as_str());
        let opts = o.shapes.iter().map(|s| s.title.clone()).collect();
        kids.push(choice(SHAPE, words::SHAPE, opts, title));
    }
    if o.lengths.len() >= 2 {
        let title = o.length(&v.picks.length).map_or("", |s| s.title.as_str());
        let opts = o.lengths.iter().map(|s| s.title.clone()).collect();
        kids.push(choice(LENGTH, words::LENGTH, opts, title));
    }
    if o.qualities.len() >= 2 {
        let title = o.quality(&v.picks.quality).map_or("", |s| s.title.as_str());
        let opts = o.qualities.iter().map(|s| s.title.clone()).collect();
        kids.push(choice(QUALITY, words::QUALITY, opts, title));
    }
    if !o.styles.is_empty() {
        let title = o
            .style(&v.picks.style)
            .map_or(words::NO_STYLE, |s| s.title.as_str());
        let mut opts = vec![words::NO_STYLE.to_string()];
        opts.extend(o.styles.iter().map(|s| s.title.clone()));
        kids.push(choice(STYLE, words::STYLE, opts, title));
    }
    let est = w.estimate(mi, v.picks);
    let faster = o.cheaper_picks(v.picks).is_some();
    kids.push(node(
        "value",
        TIME,
        json!({"label": words::TIME, "value": words::time_line(est, faster), "live": true}),
    ));
    if page.field {
        let mut props = json!({"label": words::DESCRIPTION, "hint": words::HINT,
                               "multiline": true, "send": words::MAKE_IT, "home": true});
        if let Some(t) = &v.d.text {
            props["value"] = json!(t);
        }
        kids.push(node("text_input", field_id(v.d.field), props));
    }
    kids
}

/// The page's lines (the line, its button, the note), in the plan's order.
pub fn line_nodes(page: &Page) -> Vec<Value> {
    let mut kids = Vec::new();
    if let Some(l) = &page.line {
        kids.push(toned(LINE, l.clone(), "attention"));
        if let Some(b) = page.button {
            kids.push(with_children(
                node("row", LINE_ROW, json!({})),
                vec![node(
                    "button",
                    LINE_GO,
                    json!({"label": b.label(), "opens": b.opens()}),
                )],
            ));
        }
    }
    if let Some(n) = &page.note {
        kids.push(toned(NOTE, n.clone(), "attention"));
    }
    kids
}

/// The draft page's tree.
pub fn draft_tree(w: &World, d: &Draft) -> Value {
    let page = page(w, d);
    let picks = page.model.map(|mi| picks(w, mi, d)).unwrap_or_default();
    let mut kids = vec![
        heading(H, 1, words::GENERATE_H),
        toned(LOCAL, words::LOCAL, "off"),
    ];
    if page.form {
        kids.push(toned(ONLY, words::VIDEO_ONLY, "off"));
    }
    // The note sits among the choices, after the line.
    kids.extend(line_nodes(&page));
    if let (Some(said), Code::M1 | Code::M2 | Code::M3) = (&d.refused, page.code) {
        // A live value, not a label: a screen reader is told when it appears (#2059).
        kids.push(node(
            "value",
            REFUSED,
            json!({"value": said, "tone": "attention", "live": true, "focus_on_show": true}),
        ));
    }
    kids.extend(form_nodes(&FormView {
        w,
        page: &page,
        d,
        picks: &picks,
    }));
    with_children(node("column", PAGE, json!({})), kids)
}

/// The words of every option of the form, for the banned-word tests.
pub fn option_words(o: &Options) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    v.extend(o.shapes.iter().map(|s| s.title.clone()));
    v.extend(o.lengths.iter().map(|s| s.title.clone()));
    v.extend(o.qualities.iter().map(|s| s.title.clone()));
    v.extend(o.styles.iter().map(|s| s.title.clone()));
    v.extend(o.cheaper.iter().map(|c| c.words.clone()));
    v
}

/// The user's reasons a job can't be made right now, as a cause (for a job that is run again).
pub fn gone_cause(w: &World, model_id: &str, title: &str) -> Option<Cause> {
    match w.model(model_id) {
        None => Some(Cause::ModelUnlisted {
            model: title.to_string(),
        }),
        Some(m) if m.all_here() => None,
        Some(m) => Some(match w.other_here(m.id()) {
            Some(o) => Cause::ModelGoneOther {
                model: m.title().to_string(),
                other: o.title().to_string(),
            },
            None => match m.missing.first() {
                Some(f) => Cause::ModelFile {
                    model: m.title().to_string(),
                    file: f.clone(),
                },
                None => Cause::ModelGone {
                    model: m.title().to_string(),
                },
            },
        }),
    }
}
