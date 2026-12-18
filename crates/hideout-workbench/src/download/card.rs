//! The approval card (G4e; plan `g4-plan.md` section 3.3): one card for one or more files, and
//! the only maker of the user's yes ([`super::core::Approval`]).
//!
//! What must hold:
//! - The card says what (the title and each file's own name), from where (the host), how big
//!   (a size from the pinned record, or "not known until it starts", never 0), where it lands
//!   (the app's own downloads folder) and how much room is left, before Download can be pressed.
//! - Only a press of Download (or Carry on, Download again) on this card makes an approval, one
//!   per file, each bound to that file's `id` and checksum. A press that does not fit the
//!   card's state does nothing, so a second press never adds a yes.
//! - A file already on this PC needs no yes and is listed as such; when all are, the card says
//!   so and asks nothing.
//! - Not enough room, or an unknown size, never reads as "fits": too little room replaces
//!   Download with Check again; an unknown size says "Free space now".
//! - Every refusal says what to do next and has a button to leave by. A control's words are its
//!   accessible name.
//! - After a restart a partial file shows as Paused and never carries on by itself.
//! - Pure: a state in, a tree out. The runner ([`run`]) feeds it what the downloader says.

use serde_json::{json, Value};

use super::core::{need, Approval, Control, Downloader, Event, Outcome, Why};
use super::request::{Destination, Invalid, Request};
use super::words;
use crate::page::{heading, node, toned, with_children};

/// Something went wrong that the words say; the card's own id is never user text.
fn key_ok(k: &str) -> bool {
    (1..=48).contains(&k.len())
        && k.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// One file of a card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub req: Request,
    /// The right file is already there (checked by the caller with the checksum).
    pub on_pc: bool,
    /// Bytes of this request's own partial file (0 when none).
    pub have: u64,
}

/// What a refused or stopped download shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    /// The file was not the tested one; the second time there is no more offer.
    Mismatch {
        second: bool,
    },
    /// The host can't be reached.
    Offline,
    /// An answer that is not a file (a server error, a certificate failure, a short body).
    BadAnswer,
    SignIn,
    Gone,
    /// A redirect left the list (`to` empty: no usable address), or there were too many.
    Host {
        from: String,
        to: String,
        many: bool,
    },
    Exists,
    /// Another run of this request holds the file.
    Busy,
    /// The disk filled.
    Full,
    /// The disk refused a write.
    Disk,
    Unusable,
}

/// Where the card is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Asking,
    NoRoom { need: u64, free: u64 },
    Running { done: u64 },
    Checking,
    Paused { why: Why, done: u64 },
    Done,
    Already,
    Cancelled,
    Failed(Fail),
}

/// The buttons, by the end of their ids (`wb-dl-<key>-<end>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Download,
    NotNow,
    Pause,
    Cancel,
    CarryOn,
    DownloadAgain,
    CheckAgain,
    Close,
}

impl Button {
    const ALL: [(Button, &'static str, &'static str); 8] = [
        (Button::Download, "download", words::DOWNLOAD),
        (Button::NotNow, "not-now", words::NOT_NOW),
        (Button::Pause, "pause", words::PAUSE),
        (Button::Cancel, "cancel", words::CANCEL),
        (Button::CarryOn, "carry-on", words::CARRY_ON),
        (Button::DownloadAgain, "again", words::DOWNLOAD_AGAIN),
        (Button::CheckAgain, "check", words::CHECK_AGAIN),
        (Button::Close, "close", words::CLOSE),
    ];

    fn end(self) -> &'static str {
        Self::ALL.iter().find(|b| b.0 == self).map_or("", |b| b.1)
    }

    fn words(self) -> &'static str {
        Self::ALL.iter().find(|b| b.0 == self).map_or("", |b| b.2)
    }
}

/// What a press asks the owner of the card to do.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// Nothing: the press did not fit the card's state.
    Nothing,
    /// Download these, in this order, one at a time ([`run`]), each with its yes.
    Start(Vec<(Request, Approval)>),
    /// Stop the running transfer.
    Stop(Why),
    /// Delete the partial files of these requests.
    Discard(Vec<Request>),
    /// Read the free space once, then call [`Card::recheck`].
    Recheck,
    /// Remove the card. Nothing was requested and nothing re-asks by itself.
    Dismiss,
}

/// One card.
#[derive(Debug)]
pub struct Card {
    key: String,
    title: String,
    items: Vec<Item>,
    /// Indexes into `items` of the files that still need downloading, in order.
    pending: Vec<usize>,
    cursor: usize,
    finished: u64,
    free: Option<u64>,
    drive: String,
    folder: String,
    /// Where each item goes, as shown (the same order as `items`).
    folders: Vec<String>,
    state: State,
    yes_at: Option<u64>,
    mismatches: Vec<(String, u32)>,
    restarted: bool,
    last_pct: Option<u64>,
    last_ms: u64,
    /// The size the server stated for the one file, when none was pinned.
    learned: Option<u64>,
}

impl Card {
    /// A card for `items` under `title`. `free` is the free space on the destination's volume
    /// (`None` when unknown). The key names the card's controls: `wb-dl-<key>-*`.
    pub fn new(
        key: &str,
        title: &str,
        items: Vec<Item>,
        free: Option<u64>,
        dest: &Destination,
    ) -> Result<Card, Invalid> {
        if !key_ok(key)
            || title.is_empty()
            || title.chars().any(char::is_control)
            || items.is_empty()
        {
            return Err(Invalid("card"));
        }
        for i in &items {
            i.req.validate()?;
        }
        let folder = dest.dir_for(&items[0].req)?;
        let mut folders = Vec::new();
        for i in &items {
            folders.push(crate::service::shown(
                &dest.dir_for(&i.req)?.display().to_string(),
                200,
            ));
        }
        let pending: Vec<usize> = (0..items.len()).filter(|&i| !items[i].on_pc).collect();
        let mut c = Card {
            key: key.to_string(),
            title: title.to_string(),
            items,
            pending,
            cursor: 0,
            finished: 0,
            free,
            drive: dest.drive().unwrap_or_else(|| "this drive".into()),
            folder: crate::service::shown(&folder.display().to_string(), 200),
            folders,
            state: State::Asking,
            yes_at: None,
            mismatches: Vec::new(),
            restarted: false,
            last_pct: None,
            last_ms: 0,
            learned: None,
        };
        c.state = c.start_state();
        Ok(c)
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// The file now (or next) in turn: its place among the files still to get (1-based), how many
    /// there are, and its request id. `None` once every file is done.
    pub fn position(&self) -> Option<(usize, usize, String)> {
        let &i = self.pending.get(self.cursor)?;
        Some((
            self.cursor + 1,
            self.pending.len(),
            self.items[i].req.id.clone(),
        ))
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    /// The card's control a UI event named, if it is one of this card's.
    pub fn button_for(&self, id: &str) -> Option<Button> {
        let end = id.strip_prefix(&format!("wb-dl-{}-", self.key))?;
        Button::ALL.iter().find(|b| b.1 == end).map(|b| b.0)
    }

    fn id(&self, end: &str) -> String {
        format!("wb-dl-{}-{end}", self.key)
    }

    fn pending_items(&self) -> impl Iterator<Item = &Item> {
        self.pending.iter().map(|&i| &self.items[i])
    }

    /// The bytes still to come for the pending files; `None` when any size is unknown.
    fn total(&self) -> Option<u64> {
        self.pending_items().map(|i| i.req.bytes).sum()
    }

    fn have_total(&self) -> u64 {
        self.pending_items().map(|i| i.have).sum()
    }

    /// The size shown: the pinned total, else what the server stated for a card of one file.
    fn shown_total(&self) -> Option<u64> {
        self.total()
            .or_else(|| self.learned.filter(|_| self.pending.len() == 1))
    }

    /// The files still to download (those not yet finished).
    fn remaining(&self) -> impl Iterator<Item = &Item> {
        self.pending[self.cursor.min(self.pending.len())..]
            .iter()
            .map(|&i| &self.items[i])
    }

    /// What the files still to come need free, with the margin; `None` when any size is unknown.
    fn need(&self) -> Option<u64> {
        let total: Option<u64> = self.remaining().map(|i| i.req.bytes).sum();
        let have: u64 = self.remaining().map(|i| i.have).sum();
        need(total, have)
    }

    fn start_state(&self) -> State {
        if self.pending.is_empty() {
            return State::Already;
        }
        // A partial file after a restart: Paused, never carried on by itself.
        if self.have_total() > 0 {
            return State::Paused {
                why: Why::User,
                done: self.have_total(),
            };
        }
        match (self.need(), self.free) {
            (Some(need), Some(free)) if free < need => State::NoRoom { need, free },
            // Some files are finished: the rest carries on with a press.
            _ if self.cursor > 0 => State::Paused {
                why: Why::User,
                done: self.finished,
            },
            _ => State::Asking,
        }
    }

    /// The free space was read again (Check again).
    pub fn recheck(&mut self, free: Option<u64>) {
        if matches!(self.state, State::NoRoom { .. }) {
            self.free = free;
            self.state = self.start_state();
        }
    }

    /// The id of one of this card's controls: what the page sends back when it is pressed.
    pub fn control_id(&self, b: Button) -> String {
        self.id(b.end())
    }

    /// A press of the control named `id` (a UI event). The only way in from outside: a press that
    /// is not one of this card's controls, or does not fit its state, does nothing.
    pub fn on_control(&mut self, id: &str, now_ms: u64) -> Action {
        match self.button_for(id) {
            Some(b) => self.press(b, now_ms),
            None => Action::Nothing,
        }
    }

    /// A press. A press that does not fit the state does nothing.
    pub(crate) fn press(&mut self, b: Button, now_ms: u64) -> Action {
        use Button::*;
        match (&self.state, b) {
            (State::Asking, Download) => self.begin(now_ms, true),
            (State::NoRoom { .. }, CheckAgain) => Action::Recheck,
            (State::Running { .. }, Pause) => Action::Stop(Why::User),
            (State::Running { .. }, Cancel) => Action::Stop(Why::Cancel),
            (State::Paused { why: Why::User, .. }, CarryOn) => self.begin(now_ms, false),
            (State::Failed(Fail::Mismatch { second: false } | Fail::Exists), DownloadAgain) => {
                self.begin(now_ms, false)
            }
            (State::Failed(Fail::Offline | Fail::BadAnswer | Fail::Full | Fail::Disk), CarryOn) => {
                self.begin(now_ms, false)
            }
            (
                State::Paused { .. }
                | State::Failed(Fail::Offline | Fail::BadAnswer | Fail::Full | Fail::Disk),
                Cancel,
            ) => {
                let reqs = self.pending_items().map(|i| i.req.clone()).collect();
                self.state = State::Cancelled;
                Action::Discard(reqs)
            }
            (State::Asking | State::NoRoom { .. }, NotNow) => Action::Dismiss,
            (
                State::Done
                | State::Already
                | State::Cancelled
                | State::Failed(
                    Fail::Mismatch { .. }
                    | Fail::SignIn
                    | Fail::Gone
                    | Fail::Host { .. }
                    | Fail::Exists
                    | Fail::Busy
                    | Fail::Unusable,
                ),
                Close,
            ) => Action::Dismiss,
            _ => Action::Nothing,
        }
    }

    /// The user's yes (a press): one approval for each file still to download, each bound to
    /// all of that file's request. `fresh` starts from the first file; carrying on keeps the
    /// files already finished.
    fn begin(&mut self, now_ms: u64, fresh: bool) -> Action {
        self.yes_at = Some(now_ms);
        if fresh {
            self.cursor = 0;
            self.finished = 0;
        }
        self.restarted = false;
        self.last_pct = None;
        let have = self
            .pending
            .get(self.cursor)
            .map_or(0, |&i| self.items[i].have);
        self.state = State::Running {
            done: self.finished + have,
        };
        Action::Start(self.requests(now_ms))
    }

    fn requests(&self, now_ms: u64) -> Vec<(Request, Approval)> {
        self.pending[self.cursor..]
            .iter()
            .map(|&i| {
                let r = self.items[i].req.clone();
                let a = Approval::given(&r, now_ms);
                (r, a)
            })
            .collect()
    }

    /// Gaming ended: the yes already given still holds, so the paused download carries on with no
    /// press. Only a card paused by gaming, after a yes, does.
    pub fn resume_after_gaming(&mut self) -> Action {
        match (&self.state, self.yes_at) {
            (
                State::Paused {
                    why: Why::Gaming,
                    done,
                },
                Some(at),
            ) => {
                let done = *done;
                self.state = State::Running { done };
                Action::Start(self.requests(at))
            }
            _ => Action::Nothing,
        }
    }

    /// What the downloader said about the file at `pending[cursor]`. Returns whether the page
    /// needs drawing again: at most one draw per percent (or per second when no size is known).
    pub fn event(&mut self, ev: &Event, now_ms: u64) -> bool {
        match ev {
            Event::Started { have } => {
                self.state = State::Running {
                    done: self.finished + have,
                };
                true
            }
            Event::Progress { done, total } => {
                if self.total().is_none() {
                    self.learned = *total;
                }
                let overall = self.finished + done;
                self.state = State::Running { done: overall };
                match self.shown_total() {
                    Some(t) if t > 0 => {
                        let pct = u64::try_from(u128::from(overall.min(t)) * 100 / u128::from(t))
                            .unwrap_or(100);
                        let moved = self.last_pct != Some(pct);
                        self.last_pct = Some(pct);
                        moved
                    }
                    _ => {
                        let due = now_ms.saturating_sub(self.last_ms) >= 1000 || self.last_ms == 0;
                        if due {
                            self.last_ms = now_ms.max(1);
                        }
                        due
                    }
                }
            }
            Event::Restarted => {
                self.restarted = true;
                true
            }
            Event::Checking => {
                self.state = State::Checking;
                true
            }
        }
    }

    /// How the file at `pending[cursor]` ended. `free` is the free space now, when the download
    /// stopped for room.
    pub fn outcome(&mut self, o: &Outcome, free: Option<u64>) {
        let cur = self.pending.get(self.cursor).copied();
        match o {
            Outcome::Done { bytes } => self.advance(*bytes),
            Outcome::AlreadyThere => {
                let b = cur.and_then(|i| self.items[i].req.bytes).unwrap_or(0);
                self.advance(b);
            }
            Outcome::Paused { why, done } => {
                self.state = State::Paused {
                    why: *why,
                    done: self.finished + done,
                };
            }
            Outcome::Cancelled => self.state = State::Cancelled,
            Outcome::NoApproval | Outcome::Unusable => self.state = State::Failed(Fail::Unusable),
            Outcome::Mismatch { .. } => {
                let id = cur
                    .map(|i| self.items[i].req.id.clone())
                    .unwrap_or_default();
                let n = match self.mismatches.iter_mut().find(|m| m.0 == id) {
                    Some(m) => {
                        m.1 += 1;
                        m.1
                    }
                    None => {
                        self.mismatches.push((id, 1));
                        1
                    }
                };
                self.state = State::Failed(Fail::Mismatch { second: n >= 2 });
            }
            Outcome::Offline { .. } => self.state = State::Failed(Fail::Offline),
            Outcome::BadAnswer { .. } => self.state = State::Failed(Fail::BadAnswer),
            Outcome::SignIn => self.state = State::Failed(Fail::SignIn),
            Outcome::Gone => self.state = State::Failed(Fail::Gone),
            Outcome::Host { from, to, many } => {
                self.state = State::Failed(Fail::Host {
                    from: from.clone(),
                    to: to.clone(),
                    many: *many,
                });
            }
            Outcome::Exists => self.state = State::Failed(Fail::Exists),
            Outcome::Busy => self.state = State::Failed(Fail::Busy),
            Outcome::DiskError { .. } => self.state = State::Failed(Fail::Disk),
            Outcome::NoRoom { need, free } => {
                self.free = Some(*free);
                self.state = State::NoRoom {
                    need: *need,
                    free: *free,
                };
            }
            Outcome::NoSpace { .. } => {
                self.free = free;
                self.state = State::Failed(Fail::Full);
            }
        }
    }

    fn advance(&mut self, bytes: u64) {
        self.finished += bytes;
        self.cursor += 1;
        self.last_pct = None;
        self.learned = None;
        self.state = if self.cursor >= self.pending.len() {
            State::Done
        } else {
            State::Running {
                done: self.finished,
            }
        };
    }

    /// The host of the file now (or next) in turn.
    fn host(&self) -> String {
        let i = self.pending.get(self.cursor).or(self.pending.first());
        i.map(|&i| self.items[i].req.host()).unwrap_or_default()
    }

    /// The card as a panel tree.
    pub fn tree(&self) -> Value {
        let mut kids = Vec::new();
        let status = self.id("status");
        let mut buttons: Vec<Button> = Vec::new();
        match &self.state {
            State::Asking | State::NoRoom { .. } => self.ask_lines(&mut kids),
            State::Paused { .. }
            | State::Failed(Fail::Offline | Fail::BadAnswer | Fail::Full | Fail::Disk) => {
                self.what_lines(&mut kids);
            }
            _ => {}
        }
        let t = &self.title;
        let (text, tone): (String, &str) = match &self.state {
            State::Asking => (String::new(), ""),
            State::NoRoom { need, free } => (
                words::no_space(t, *need, *free, &self.drive, self.cursor > 0),
                "attention",
            ),
            State::Running { done } => (words::progress(t, *done, self.shown_total()), "active"),
            State::Checking => (words::checking(t), "active"),
            State::Paused {
                why: Why::Gaming, ..
            } => (words::GAMING.to_string(), "attention"),
            State::Paused { done, .. } => (words::paused(*done, self.shown_total()), "attention"),
            State::Done => (words::done(t), "ok"),
            State::Already => (words::already(t), "ok"),
            State::Cancelled => (words::cancelled(self.pending.len() > 1), "off"),
            State::Failed(f) => (self.fail_words(f), "attention"),
        };
        match &self.state {
            State::Asking => buttons.extend([Button::Download, Button::NotNow]),
            State::NoRoom { .. } => buttons.extend([Button::CheckAgain, Button::NotNow]),
            State::Running { .. } => buttons.extend([Button::Pause, Button::Cancel]),
            State::Checking => {}
            State::Paused {
                why: Why::Gaming, ..
            } => buttons.push(Button::Cancel),
            State::Paused { .. } => buttons.extend([Button::CarryOn, Button::Cancel]),
            State::Done | State::Already | State::Cancelled => buttons.push(Button::Close),
            State::Failed(f) => match f {
                Fail::Mismatch { second: false } | Fail::Exists => {
                    buttons.extend([Button::DownloadAgain, Button::Close])
                }
                Fail::Offline | Fail::BadAnswer | Fail::Full | Fail::Disk => {
                    buttons.extend([Button::CarryOn, Button::Cancel])
                }
                _ => buttons.push(Button::Close),
            },
        }
        if !text.is_empty() {
            kids.push(node(
                "value",
                &status,
                json!({"label": self.title, "value": text, "tone": tone, "live": true}),
            ));
        }
        if self.restarted && matches!(self.state, State::Running { .. } | State::Checking) {
            kids.push(toned(
                self.id("restarted"),
                words::restarted(&self.host()),
                "attention",
            ));
        }
        if matches!(
            self.state,
            State::Running { .. }
                | State::Paused { .. }
                | State::Failed(Fail::Offline | Fail::BadAnswer | Fail::Full | Fail::Disk)
        ) {
            kids.push(toned(
                self.id("cancel-note"),
                words::cancel_note(self.pending.len() > 1),
                "off",
            ));
        }
        if !buttons.is_empty() {
            let row = buttons
                .iter()
                .map(|b| {
                    let mut props = json!({"label": b.words()});
                    if !matches!(b, Button::NotNow | Button::Close) {
                        props["focus_after"] = json!(status);
                    }
                    node("button", self.id(b.end()), props)
                })
                .collect();
            kids.push(with_children(
                node("row", self.id("buttons"), json!({})),
                row,
            ));
        }
        with_children(
            node("column", format!("wb-dl-{}", self.key), json!({})),
            kids,
        )
    }

    /// The file names and sources, for a card that is carrying on (no size or room lines).
    fn what_lines(&self, kids: &mut Vec<Value>) {
        for (n, it) in self.pending_items().enumerate() {
            kids.push(toned(
                self.id(&format!("file-{n}")),
                words::file(&it.req.file),
                "",
            ));
            kids.push(toned(
                self.id(&format!("from-{n}")),
                words::from(&it.req.host()),
                "",
            ));
        }
    }

    fn ask_lines(&self, kids: &mut Vec<Value>) {
        // The question: the hub announces it when the card appears, and takes the focus to it
        // when the keyboard is free (`focus_on_show`, #2059). Never a button.
        let mut question = heading(self.id("title"), 3, &words::title(&self.title));
        question["props"]["focus_on_show"] = json!(true);
        kids.push(question);
        for (n, it) in self.items.iter().enumerate() {
            if it.on_pc {
                kids.push(toned(
                    self.id(&format!("have-{n}")),
                    words::have_file(&it.req.file),
                    "ok",
                ));
                continue;
            }
            kids.push(toned(
                self.id(&format!("file-{n}")),
                words::file(&it.req.file),
                "",
            ));
            kids.push(toned(
                self.id(&format!("from-{n}")),
                words::from(&it.req.host()),
                "",
            ));
            kids.push(toned(
                self.id(&format!("size-{n}")),
                words::size(it.req.bytes),
                "",
            ));
            // Files of one card that go to different folders each say where.
            if self.mixed() {
                kids.push(toned(
                    self.id(&format!("to-{n}")),
                    words::saved_to(&self.folders[n]),
                    "",
                ));
            }
        }
        if !self.mixed() {
            kids.push(toned(self.id("to"), words::saved_to(&self.folder), ""));
        }
        // "After" only when every size is known, the free space is known and it all fits.
        let after = match (self.total(), self.free) {
            (Some(t), Some(f)) => f.checked_sub(t.saturating_sub(self.have_total())),
            _ => None,
        };
        kids.push(toned(
            self.id("free"),
            words::free(self.free, after, &self.drive),
            "",
        ));
        let mut seen: Vec<&str> = Vec::new();
        for it in self.pending_items() {
            if !seen.contains(&it.req.licence.as_str()) {
                seen.push(&it.req.licence);
                kids.push(toned(
                    self.id(&format!("licence-{}", seen.len() - 1)),
                    &it.req.licence,
                    "",
                ));
            }
        }
        kids.push(toned(self.id("note"), words::NOTE, "off"));
    }

    /// The files still to get go to more than one folder.
    fn mixed(&self) -> bool {
        let mut seen = self.pending.iter().map(|&i| &self.folders[i]);
        seen.next().is_some_and(|first| seen.any(|f| f != first))
    }

    fn fail_words(&self, f: &Fail) -> String {
        let host = self.host();
        match f {
            Fail::Mismatch { second: false } => words::MISMATCH.to_string(),
            Fail::Mismatch { second: true } => words::MISMATCH_AGAIN.to_string(),
            Fail::Offline => words::offline(&host),
            Fail::BadAnswer => words::bad_answer(&host),
            Fail::SignIn => words::sign_in(&host),
            Fail::Gone => words::gone(&host),
            Fail::Host { from, to, many } => words::unexpected_host(from, to, *many),
            Fail::Exists => {
                let file = self
                    .pending
                    .get(self.cursor)
                    .map(|&i| self.items[i].req.file.clone())
                    .unwrap_or_default();
                words::exists(&file, &self.folder)
            }
            Fail::Busy => words::busy(&self.title),
            Fail::Full => words::disk_full(&self.drive),
            Fail::Disk => words::DISK_ERROR.to_string(),
            Fail::Unusable => words::UNUSABLE.to_string(),
        }
    }
}

/// Runs what a press asked for ([`Action::Start`]) one file at a time, telling the card and
/// `redraw` as it goes. It stops at the first file that does not end `Done` or `AlreadyThere`.
/// Gaming (`control.stop(Why::Gaming)`) and Pause stop it between pieces.
pub fn run(
    card: &mut Card,
    downloader: &Downloader,
    start: Vec<(Request, Approval)>,
    control: &Control,
    redraw: &mut dyn FnMut(&Card),
) {
    // A new yes starts with no stop left over from the last run.
    control.clear();
    for (req, approval) in start {
        let ms = (downloader.now_ms)();
        let mut emit = |ev: Event| {
            if card.event(&ev, ms) {
                redraw(card);
            }
        };
        let out = downloader.run(&req, approval, control, &mut emit);
        let free = downloader.free(&req);
        card.outcome(&out, free);
        redraw(card);
        if !matches!(out, Outcome::Done { .. } | Outcome::AlreadyThere) {
            return;
        }
    }
}
