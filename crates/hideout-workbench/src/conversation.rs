//! One conversation as the engine's events fold it (step 3, wave 2). The Workbench feeds every
//! [`EngineEvent`] of the conversation's session in; this keeps the thread, the engine's state
//! (starting, working, compacting, waiting for the user), its context use, and the one line the
//! user must read when the engine did something by itself:
//!
//! - **Mode left** ([`EngineEvent::ModeLeft`]): the engine moved the session out of the mode it
//!   was in (Manual, or the user's pick). The client already holds prompts; this sets the mode
//!   back at once ([`Ops`]) and says so in one line. If the engine won't go back, the line says
//!   Hideout won't send messages until it does and offers Retry; Send is paused till then.
//! - **Model left** ([`EngineEvent::ModelLeft`]): the engine moved the session to a model its
//!   route doesn't offer (a `/model` command, say). The same: set back, one line, or paused
//!   with Retry.
//! - **Card expired** ([`EngineEvent::PermissionExpired`]): the client answered a card nobody
//!   answered in time `cancelled`; the card says so and what to do.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use hideout_acp::model::{
    Answer, Approval, Failure, Item, Modes, PictureKey, Thread, TurnEnd, Update,
};
use hideout_acp::{CallError, EngineEvent};

use crate::reply_pictures::{self as rp, Job, Pic, PicState, Refusal};

/// What the conversation asks of its engine when the engine moves by itself. The live
/// [`hideout_acp::Engine`] in the app; a recorder in tests.
pub trait Ops {
    /// Sets the engine's safe mode ("default", Manual) again.
    fn reapply_safe(&self, session: &str) -> Result<(), CallError>;
    /// Sets the mode the user picked again.
    fn set_mode(&self, session: &str, id: &str) -> Result<(), CallError>;
    /// Sets the session's model (config option `config_id`) to `id` again.
    fn set_model(&self, session: &str, config_id: &str, id: &str) -> Result<(), CallError>;
}

impl Ops for hideout_acp::Engine {
    fn reapply_safe(&self, session: &str) -> Result<(), CallError> {
        hideout_acp::Engine::reapply_safe(self, session)
    }

    fn set_mode(&self, session: &str, id: &str) -> Result<(), CallError> {
        hideout_acp::Engine::set_mode(self, session, id).map(|_| ())
    }

    fn set_model(&self, session: &str, config_id: &str, id: &str) -> Result<(), CallError> {
        hideout_acp::Engine::set_model(self, session, config_id, id)
    }
}

/// Where the engine of this conversation stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// No engine yet, or a turn has ended: the composer is the next step.
    Ready,
    /// Starting the engine or opening the session.
    Starting,
    /// A turn runs.
    Working,
    /// The engine was closed to save memory; the next Send picks it up again.
    Closed,
}

/// The one line about something the engine did by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// The engine left `left` by itself and is back in `back`.
    ModeRestored { left: String, back: String },
    /// The engine left for `left` and refused to go back to `back`: Send is paused.
    ModeStuck { left: String, back: String },
    /// The engine moved to model `left`, which the route doesn't offer, and is back on `back`.
    ModelRestored { left: String, back: String },
    /// The engine moved to model `left` and refused to go back to `back`: Send is paused.
    ModelStuck { left: String, back: String },
    /// (#2117 slice 5) The message went out in Manual because the last change (`because`) may
    /// not have finished; the user's Mode `back` returns after the card about `about`.
    AsksFirst {
        because: String,
        about: String,
        back: String,
    },
    /// (#2117 slice 5) The card was answered (or the reply ended): the user's Mode is back.
    ModeBack { back: String },
    /// (#2117 slice 5) The user's Mode could not be set again: it stays Manual.
    BackFailed { back: String },
    /// (#2117 slice 5) The engine would not switch to Manual, so the message was not sent.
    AskFailed {
        because: String,
        about: String,
        /// The safe Mode's name as the engine gives it.
        manual: String,
    },
}

impl Notice {
    /// Send is paused until Retry puts the engine back.
    pub fn pauses(&self) -> bool {
        matches!(self, Notice::ModeStuck { .. } | Notice::ModelStuck { .. })
    }
}

/// One conversation.
#[derive(Debug, Clone)]
pub struct Conversation {
    /// The conversation's folder.
    pub folder: PathBuf,
    /// The engine's name in sentences ([`hideout_acp::EngineSpec::short`]: "Claude").
    pub engine: String,
    pub session: Option<String>,
    pub thread: Thread,
    /// The start of its record was too long to read ([`crate::store::Store::read_record`]).
    pub cut: bool,
    /// Turns from before the part that was read: empty, and never drawn.
    pub turn_base: usize,
    /// Show file on that start couldn't open File Explorer: the line that says where it is.
    pub record_note: Option<String>,
    /// The engine's modes, current one as last known.
    pub modes: Option<Modes>,
    /// The models the route offers, current one set (from [`hideout_acp::Opened::models`]).
    pub models: Option<Modes>,
    /// The engine's safe mode id ("default").
    pub safe_mode: String,
    /// A mode the user picked on the chip; None while in the safe mode.
    pub user_mode: Option<String>,
    /// Whether this route's cost figures are shown ([`hideout_acp::RouteSpec::cost`]).
    pub show_cost: bool,
    /// (W3-4b) The conversation runs with the user's own API key (its title says so); false is
    /// Claude on this PC. Set when it is made or folded, and never changes.
    pub key_route: bool,
    /// (Gaming v2) A failed turn that Gaming mode held says why, as the app was last told: the
    /// service sets it before each page. None: today's words.
    pub gaming_turn: Option<String>,
    pub phase: Phase,
    pub notice: Option<Notice>,
    /// How long a card waits before it is answered `cancelled`, for its words.
    pub card_limit: Duration,
    /// While [`Phase::Starting`] on a route that prepares first (the local route's server and
    /// model, plan A3 §4.2 E): the step it is on, in words. None shows "Starting {engine}…".
    pub preparing: Option<String>,
    /// A quiet line about how the route served this conversation (the local route's fallback
    /// model: "{fallback} is loaded instead of {model}: {reason}.").
    pub route_note: Option<String>,
    /// The shorter-memory line (plan W3-1): shown from the start that began with less memory
    /// than the everyday size until the next start.
    pub memory_short: Option<String>,
    /// (W3-3) The header's Memory choice, set by the service where Long is offered for this
    /// conversation's model (None: no box).
    pub memory: Option<crate::memory::Header>,
    /// (W3-3) What the next message does after a Memory change, until Claude starts again.
    pub memory_next: Option<String>,
    /// An engine runs for this conversation now (the Workbench service sets it). With none, a
    /// turn that failed leaves the status at "Not running" rather than "Ready".
    pub engine_live: bool,
    /// The message waits for room: as many engines as may live are working (plan A3 §4.2 M).
    pub waiting_room: bool,
    /// (W3-4e) A key conversation's reply has been silent for the quiet time
    /// ([`crate::quiet::STILL_WAITING_AFTER`]): the status line says so, until anything moves.
    /// Set by the service's deadline only, never saved.
    pub still_waiting: bool,
    /// The model's name as the index keeps it (the route's shown name): the header says it when
    /// the engine lists no models of its own (plan A3 §4.2 G).
    pub model_name: Option<String>,
    /// (A3 S4) The Undo row of each completed step that changed files, by tool call id: the
    /// Workbench service sets it from the conversation's undo journal.
    pub undo: HashMap<String, crate::undo::StepView>,
    /// (#2117) The line a press on an open step's button left (Explorer didn't open), by tool
    /// call id. Never saved.
    pub open_said: HashMap<String, String>,
    /// (#2117) What the file check found for each open step, by tool call id: read from the
    /// transcript's `outcome` lines, and set as each check ends.
    pub outcomes: HashMap<String, crate::outcome::Checked>,
    /// (#2117 slice 4) Open steps the next message to Claude already told about, by tool call
    /// id: read from the transcript's `told` lines, and set as the note goes out.
    pub told: std::collections::HashSet<String>,
    /// Of those, the steps the note only counted ("2 more steps were running"), not named.
    pub counted: std::collections::HashSet<String>,
    /// (#2117 slice 5) Steps Hideout no longer asks again about, by tool call id: read from the
    /// transcript's `guard_clear` lines, and set as each is written.
    pub cleared: std::collections::HashSet<String>,
    /// (#2117 slice 6) Steps Claude started without asking about a target it is asked about
    /// again, for which Hideout stopped the reply, by tool call id: read from the transcript's
    /// `unasked` lines, and set as each is written.
    pub unasked: std::collections::HashSet<String>,
    /// (#2117 slice 6) The guards a stop was made for, by tool call id: a guard stops a reply at
    /// most once. Read from the `unasked` lines' `guards`.
    pub stopped_guards: std::collections::HashSet<String>,
    /// (#2117 slice 5) The user's Mode to give back once the card that asks again is answered
    /// (or the reply ends): set when a message went out in Manual in its place. Read from the
    /// transcript's `guard` line, so it survives a restart; any Mode pick ends it.
    pub back: Option<String>,
    /// The name the engine gave that Mode, kept with it (the engine may not be open yet).
    pub back_name: Option<String>,
    /// While the message waits for the files it asks about again to be read: what is read.
    /// Never saved.
    pub send_checking: Option<String>,
    /// (#2117 slice 5) The cards that ask again, by (turn, item): what was asked last time.
    /// Decided when the card comes, from the thread and these fields, so a transcript read
    /// back draws the same.
    pub again: HashMap<(usize, usize), crate::outcome::Again>,
    /// Open steps a check is reading the files of now. Never saved.
    pub checking: std::collections::HashSet<String>,
    /// Open steps whose Check again found what was said before: the line says so. Never saved.
    pub rechecked: std::collections::HashSet<String>,
    /// Open steps whose Check again was pressed in this session: their line is announced.
    pub pressed: std::collections::HashSet<String>,
    /// (#1848) The pictures of replies and steps, as this conversation knows them: set from the
    /// updates, and by the service as they are made.
    pub pics: HashMap<PictureKey, Pic>,
    /// Pictures past [`rp::PER_TURN`] in a turn, by turn: the turn's "more pictures" line.
    pub pic_more: HashMap<usize, usize>,
    /// Pictures made or refused in a turn (those not counted in `pic_more`).
    pic_made: HashMap<usize, usize>,
    /// Set on a scratch conversation made to make some pictures again from the record: only
    /// these get a job (no budget, no limit on how many), and nothing is logged.
    pub only: Option<Vec<(PictureKey, rp::Ident)>>,
    /// Pictures taken from the updates and not yet handed to the picture queue
    /// ([`Conversation::take_jobs`]): [`rp::PENDING_CHARS`] of text at most.
    jobs: Vec<Job>,
    jobs_chars: usize,
    /// Held card ticket -> its tool call id.
    tickets: HashMap<u64, String>,
    /// (#2123 L3e) The page's rows about copying it to chat only, set by the app before each
    /// draw. Empty (the default): the page is as it was.
    pub copy_rows: Vec<serde_json::Value>,
}

impl Conversation {
    pub fn new(folder: PathBuf, engine: &str, safe_mode: &str) -> Conversation {
        Conversation {
            folder,
            engine: engine.to_string(),
            session: None,
            thread: Thread::default(),
            cut: false,
            turn_base: 0,
            record_note: None,
            modes: None,
            models: None,
            safe_mode: safe_mode.to_string(),
            user_mode: None,
            show_cost: false,
            key_route: false,
            gaming_turn: None,
            phase: Phase::Ready,
            notice: None,
            card_limit: hideout_acp::Limits::default().permission,
            preparing: None,
            route_note: None,
            memory_short: None,
            memory: None,
            memory_next: None,
            engine_live: false,
            waiting_room: false,
            still_waiting: false,
            model_name: None,
            undo: HashMap::new(),
            open_said: HashMap::new(),
            outcomes: HashMap::new(),
            told: Default::default(),
            counted: Default::default(),
            cleared: Default::default(),
            unasked: Default::default(),
            stopped_guards: Default::default(),
            back: None,
            back_name: None,
            send_checking: None,
            again: HashMap::new(),
            checking: Default::default(),
            rechecked: Default::default(),
            pressed: Default::default(),
            pics: HashMap::new(),
            pic_more: HashMap::new(),
            pic_made: HashMap::new(),
            only: None,
            jobs: Vec::new(),
            jobs_chars: 0,
            tickets: HashMap::new(),
            copy_rows: Vec::new(),
        }
    }

    /// Folds `u` into the thread and takes the bytes of any picture in it out of the thread:
    /// each is filed as a job, or as the line that says why it is left out.
    pub fn apply_update(&mut self, u: &Update) {
        self.thread.update(u);
        for t in self.thread.take_pictures(u) {
            self.note_picture(t);
        }
    }

    fn note_picture(&mut self, t: hideout_acp::model::TakenPicture) {
        let id = rp::Ident {
            chars: t.chars,
            sig: t.sig,
        };
        // The same result sent again is the same picture; other bytes under the same name
        // replace it (a step's id reused, a result with its pictures in another order).
        // (A linked file that was not there yet is looked for again when its link comes again.)
        if self.pics.get(&t.key).is_some_and(|p| {
            p.id == id
                && !(t.link.is_some() && matches!(p.state, PicState::Line(Refusal::Missing(..))))
        }) {
            return;
        }
        if let Some(old) = self.pics.remove(&t.key) {
            let keep = |j: &Job| j.key != t.key;
            self.jobs.retain(keep);
            self.jobs_chars = self.jobs.iter().map(|j| j.data.len()).sum();
            let count = if old.state == PicState::Over {
                &mut self.pic_more
            } else {
                &mut self.pic_made
            };
            if let Some(n) = count.get_mut(&old.turn) {
                *n = n.saturating_sub(1);
            }
        }
        let link = t.link.as_deref().map(|uri| rp::Linked {
            name: crate::linked::name_of(uri),
            path: crate::linked::path_of(uri),
            show: None,
            note: None,
        });
        let pic = |state| Pic {
            turn: t.turn,
            id,
            state,
            link: link.clone(),
            acts: Default::default(),
        };
        if self.pic_made.get(&t.turn).copied().unwrap_or(0) >= rp::PER_TURN {
            *self.pic_more.entry(t.turn).or_default() += 1;
            if self.only.is_none() {
                log::info!(
                    "workbench: a picture is left out: too many: {}, {} characters",
                    t.kind.word(),
                    t.chars
                );
            }
            self.pics.insert(t.key, pic(PicState::Over));
            return;
        }
        *self.pic_made.entry(t.turn).or_default() += 1;
        // A linked file is judged whole on the picture thread.
        let refusal = if t.link.is_some() {
            None
        } else if t.kind == hideout_acp::model::PictureKind::Svg {
            Some(Refusal::Svg)
        } else if !t.kind.shown() {
            Some(Refusal::Kind)
        } else if t.chars > rp::MAX_PICTURE_CHARS {
            Some(Refusal::TooLarge(t.chars / 4 * 3))
        } else if t.data.is_none() {
            Some(Refusal::Unreadable)
        } else {
            None
        };
        let mut pushed = false;
        // A linked file's job carries its uri and no text.
        let data = t.data.or_else(|| t.link.as_ref().map(|_| String::new()));
        let state = match (refusal, data) {
            (Some(r), _) => {
                if self.only.is_none() {
                    log::info!(
                        "workbench: a picture is left out: {}: {}, {} characters",
                        r.reason(),
                        t.kind.word(),
                        t.chars
                    );
                }
                PicState::Line(r)
            }
            (None, Some(data)) => {
                let wanted = self
                    .only
                    .as_ref()
                    .map(|o| o.iter().any(|(k, i)| *k == t.key && *i == id));
                if wanted != Some(false) {
                    if wanted.is_none() {
                        self.jobs_chars += data.len();
                    }
                    self.jobs.push(Job {
                        key: t.key.clone(),
                        kind: t.kind,
                        id,
                        data,
                        link: t.link,
                        roots: None,
                    });
                    pushed = true;
                }
                PicState::Waiting
            }
            (None, None) => PicState::Line(Refusal::Unreadable),
        };
        self.pics.insert(t.key, pic(state));
        if pushed && self.only.is_none() {
            self.trim_jobs();
        }
    }

    /// The newest pictures win: the oldest waiting ones are let go past what a page draws and
    /// past what can be held at once (newest first is what the page needs).
    fn trim_jobs(&mut self) {
        while self.jobs.len() > rp::PER_PAGE {
            self.let_go(Refusal::Page);
        }
        while self.jobs_chars > rp::PENDING_CHARS && self.jobs.len() > 1 {
            self.let_go(Refusal::InTime);
        }
    }

    fn let_go(&mut self, why: Refusal) {
        let j = self.jobs.remove(0);
        self.jobs_chars = self.jobs_chars.saturating_sub(j.data.len());
        log::info!(
            "workbench: a picture is left out: {}: {} characters",
            why.reason(),
            j.id.chars
        );
        if let Some(p) = self.pics.get_mut(&j.key) {
            p.state = PicState::Line(why);
        }
    }

    /// The pictures waiting to be made, handed over (their text goes with them), the newest
    /// first.
    pub fn take_jobs(&mut self) -> Vec<Job> {
        self.jobs_chars = 0;
        let mut jobs = std::mem::take(&mut self.jobs);
        jobs.reverse();
        jobs
    }

    /// The pictures whose jobs wait to be handed to the picture queue.
    pub fn job_keys(&self) -> Vec<PictureKey> {
        self.jobs.iter().map(|j| j.key.clone()).collect()
    }

    /// Whether pictures wait to be handed to the picture queue.
    pub fn has_jobs(&self) -> bool {
        !self.jobs.is_empty()
    }

    /// The session opened (new, resumed or loaded) on an engine whose route says `show_cost`.
    pub fn opened(&mut self, o: &hideout_acp::Opened, show_cost: bool) {
        self.session = Some(o.session.clone());
        self.modes = o.modes.clone();
        self.models = o.models.clone();
        self.show_cost = show_cost;
        if let Some(m) = &self.modes {
            self.thread.mode = Some(m.current.clone());
        }
    }

    /// The user pressed Send with `text`. Refused (false, nothing added) while Send is paused
    /// ([`Conversation::held`]): the page shows no Send then, and Retry is the next step.
    pub fn send(&mut self, text: &str) -> bool {
        if self.held() {
            return false;
        }
        self.notice = None;
        self.thread.send(text);
        self.phase = if self.session.is_some() {
            Phase::Working
        } else {
            Phase::Starting
        };
        true
    }

    /// The route refused the start this message needed (the local route's refusals, plan A3
    /// §4.2 F): the message's turn ends with `f` and its Retry, no engine involved.
    pub fn refused(&mut self, f: Failure) {
        self.thread.end(TurnEnd::Failed(f));
        self.tickets.clear();
        self.preparing = None;
        self.phase = Phase::Ready;
    }

    /// The user's mode pick was accepted by the engine.
    pub fn picked_mode(&mut self, id: &str) {
        // A pick is the user's own Mode: nothing is left to give back.
        self.back = None;
        self.back_name = None;
        self.user_mode = (id != self.safe_mode).then(|| id.to_string());
        self.set_current_mode(id);
    }

    fn set_current_mode(&mut self, id: &str) {
        if let Some(m) = self.modes.as_mut() {
            m.current = id.to_string();
        }
        self.thread.mode = Some(id.to_string());
    }

    /// Whether Mode `id` lets Claude change things without asking (accept edits, auto, bypass):
    /// not the safe Mode, and not planning, which changes nothing.
    pub fn changes_without_asking(&self, id: &str) -> bool {
        id != self.safe_mode && id != "plan"
    }

    /// A Mode's name as shown: the engine's own, or the one saved with the conversation while
    /// the engine is not open yet.
    pub fn mode_shown(&self, id: &str) -> String {
        if self.modes.is_none() && self.back.as_deref() == Some(id) {
            if let Some(n) = &self.back_name {
                return n.clone();
            }
        }
        self.mode_name(id)
    }

    /// The notice about Manual and the Mode coming back goes (the user moved the Mode, the
    /// reply ended or was stopped, nothing is asked about any more).
    pub fn clear_asks_notice(&mut self) {
        if matches!(
            self.notice,
            Some(
                Notice::AsksFirst { .. }
                    | Notice::ModeBack { .. }
                    | Notice::BackFailed { .. }
                    | Notice::AskFailed { .. }
            )
        ) {
            self.notice = None;
        }
    }

    /// The mode the conversation should be in: the user's pick, else the safe mode.
    pub fn intended_mode(&self) -> &str {
        self.user_mode.as_deref().unwrap_or(&self.safe_mode)
    }

    /// A mode's shown name.
    pub fn mode_name(&self, id: &str) -> String {
        self.modes
            .as_ref()
            .map(|m| m.name_of(id))
            .unwrap_or_else(|| hideout_acp::visible::one_line(id))
    }

    /// Retry on a paused conversation: sets the intended mode, or the route's model, again.
    pub fn retry(&mut self, ops: &dyn Ops) {
        match self.notice.clone() {
            Some(Notice::ModeStuck { left, .. }) => self.restore(ops, &left),
            Some(Notice::ModelStuck { left, .. }) => self.restore_model(ops, &left),
            _ => {}
        }
    }

    /// Sets the model this conversation runs on (the route's, as opened) again after the
    /// engine moved to `left`.
    fn restore_model(&mut self, ops: &dyn Ops, left: &str) {
        let (Some(session), Some(m)) = (self.session.clone(), self.models.clone()) else {
            return;
        };
        let back = m.name_of(&m.current);
        let left = hideout_acp::visible::cut(&hideout_acp::visible::one_line(left), 120);
        let r = match m.config_id.as_deref() {
            Some(cfg) => ops.set_model(&session, cfg, &m.current),
            None => Err(CallError::ModelNotSet),
        };
        self.notice = Some(match r {
            Ok(()) => Notice::ModelRestored { left, back },
            Err(e) => {
                log::warn!("workbench: the engine would not go back to its model: {e}");
                Notice::ModelStuck { left, back }
            }
        });
    }

    fn restore(&mut self, ops: &dyn Ops, left: &str) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let back = self.intended_mode().to_string();
        let r = match &self.user_mode {
            Some(id) => ops.set_mode(&session, id),
            None => ops.reapply_safe(&session),
        };
        let (left, back_name) = (self.mode_name(left), self.mode_name(&back));
        self.notice = Some(match r {
            Ok(()) => {
                self.set_current_mode(&back);
                Notice::ModeRestored {
                    left,
                    back: back_name,
                }
            }
            Err(e) => {
                log::warn!("workbench: the engine would not go back to {back:?}: {e}");
                Notice::ModeStuck {
                    left,
                    back: back_name,
                }
            }
        });
    }

    /// One event of this conversation's engine. Events of other sessions are left alone.
    pub fn on_event(&mut self, ev: &EngineEvent, ops: &dyn Ops) {
        let mine = |s: &String| self.session.as_ref() == Some(s);
        match ev {
            EngineEvent::Update { session, update } if mine(session) => {
                let u = Update::parse(update);
                if let Update::Mode(m) = &u {
                    self.set_current_mode(m);
                }
                if let Update::ConfigOptions(v) = &u {
                    if let Some(m) = Modes::from_config_options(v) {
                        self.set_current_mode(&m.current);
                    }
                }
                self.apply_update(&u);
            }
            EngineEvent::Permission {
                session,
                ticket,
                params,
            } if mine(session) => {
                let known = params
                    .pointer("/toolCall/toolCallId")
                    .and_then(|v| v.as_str())
                    .and_then(|id| self.thread.tool(id));
                if let Some(a) = Approval::parse(params, known) {
                    self.tickets.insert(*ticket, a.tool.id.clone());
                    // (#2117 slice 5) A card about a step that may not have finished asks again.
                    let again = crate::outcome::again_for(self, &a);
                    self.thread.approval(a);
                    if let (Some(again), Some(turn)) = (again, self.thread.turns.last()) {
                        let at = (self.thread.turns.len() - 1, turn.items.len() - 1);
                        self.again.insert(at, again);
                    }
                }
            }
            EngineEvent::PermissionExpired { session, ticket } if mine(session) => {
                if let Some(tool) = self.tickets.remove(ticket) {
                    self.thread.expired(&tool);
                }
            }
            EngineEvent::ModeLeft { session, mode } if mine(session) => {
                self.set_current_mode(mode);
                self.restore(ops, mode);
            }
            EngineEvent::ModelLeft { session, model } if mine(session) => {
                self.restore_model(ops, model);
            }
            EngineEvent::TurnEnded { session, end } if mine(session) => {
                self.thread.end(end.clone());
                self.tickets.clear();
                self.phase = Phase::Ready;
            }
            EngineEvent::Ended => {
                if self.phase == Phase::Working {
                    self.thread.end(TurnEnd::Failed(Failure::EngineStopped));
                }
                self.tickets.clear();
                self.phase = Phase::Ready;
            }
            _ => {}
        }
    }

    /// The card answered by the user.
    pub fn answered(&mut self, ticket: u64, answer: Answer) {
        if let Some(tool) = self.tickets.remove(&ticket) {
            self.thread.answered(&tool, answer);
        }
    }

    /// Every waiting card as (ticket, tool call id), oldest ticket first: Stop answers each no.
    pub fn waiting_tickets(&self) -> Vec<(u64, String)> {
        let mut v: Vec<(u64, String)> = self.tickets.iter().map(|(k, t)| (*k, t.clone())).collect();
        v.sort();
        v
    }

    /// The ticket of the waiting card for tool call `tool`, to answer it.
    pub fn ticket_of(&self, tool: &str) -> Option<u64> {
        self.tickets
            .iter()
            .find(|(_, t)| t.as_str() == tool)
            .map(|(k, _)| *k)
    }

    /// (W3-4e) A tool call of the open turn is pending or in progress (compaction is one): the
    /// engine is busy with something the user's key doesn't wait on.
    pub fn tool_running(&self) -> bool {
        self.thread.turns.last().is_some_and(|t| {
            t.end.is_none()
                && t.items
                    .iter()
                    .any(|i| matches!(i, Item::Tool(c) if c.running()))
        })
    }

    /// Send is paused: the engine is out of the intended mode or the route's model and won't
    /// go back.
    pub fn held(&self) -> bool {
        self.notice.as_ref().is_some_and(Notice::pauses)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Rec {
        calls: RefCell<Vec<String>>,
        refuse: bool,
    }

    impl Ops for Rec {
        fn reapply_safe(&self, s: &str) -> Result<(), CallError> {
            self.calls.borrow_mut().push(format!("safe {s}"));
            if self.refuse {
                Err(CallError::ModeNotSet)
            } else {
                Ok(())
            }
        }

        fn set_mode(&self, s: &str, id: &str) -> Result<(), CallError> {
            self.calls.borrow_mut().push(format!("mode {s} {id}"));
            if self.refuse {
                Err(CallError::ModeNotSet)
            } else {
                Ok(())
            }
        }

        fn set_model(&self, s: &str, cfg: &str, id: &str) -> Result<(), CallError> {
            self.calls
                .borrow_mut()
                .push(format!("model {s} {cfg} {id}"));
            if self.refuse {
                Err(CallError::ModelNotSet)
            } else {
                Ok(())
            }
        }
    }

    pub(crate) fn modes() -> Modes {
        Modes {
            current: "default".into(),
            available: [
                ("default", "Manual"),
                ("acceptEdits", "Accept edits"),
                ("auto", "Auto"),
            ]
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
            config_id: Some("mode".into()),
        }
    }

    fn open() -> Conversation {
        let mut c = Conversation::new(PathBuf::from("C:\\dev\\fox-den"), "Claude", "default");
        c.session = Some("s".into());
        c.modes = Some(modes());
        c
    }

    #[test]
    fn a_mode_left_by_itself_is_set_back_and_said_once() {
        let mut c = open();
        let rec = Rec::default();
        c.on_event(
            &EngineEvent::ModeLeft {
                session: "s".into(),
                mode: "auto".into(),
            },
            &rec,
        );
        assert_eq!(rec.calls.borrow().as_slice(), ["safe s"]);
        assert_eq!(
            c.notice,
            Some(Notice::ModeRestored {
                left: "Auto".into(),
                back: "Manual".into()
            })
        );
        assert_eq!(c.modes.as_ref().unwrap().current, "default");
        assert!(!c.held());
        c.send("next");
        assert_eq!(c.notice, None, "said once: gone with the next message");

        // The user's own pick is what goes back.
        c.picked_mode("acceptEdits");
        c.on_event(
            &EngineEvent::ModeLeft {
                session: "s".into(),
                mode: "auto".into(),
            },
            &rec,
        );
        assert_eq!(rec.calls.borrow().last().unwrap(), "mode s acceptEdits");
        // Another session's events are not this conversation's.
        c.on_event(
            &EngineEvent::ModeLeft {
                session: "other".into(),
                mode: "auto".into(),
            },
            &rec,
        );
        assert_eq!(rec.calls.borrow().len(), 2);
    }

    #[test]
    fn a_mode_that_wont_go_back_holds_messages_until_retry() {
        let mut c = open();
        let stuck = Rec {
            refuse: true,
            ..Rec::default()
        };
        c.on_event(
            &EngineEvent::ModeLeft {
                session: "s".into(),
                mode: "auto".into(),
            },
            &stuck,
        );
        assert!(c.held());
        assert!(!c.send("kept"), "Send is paused");
        assert!(c.thread.turns.is_empty() && c.held());
        c.retry(&Rec::default());
        assert!(!c.held());
        assert!(matches!(c.notice, Some(Notice::ModeRestored { .. })));
        assert!(c.send("now"));
    }

    #[test]
    fn a_model_off_the_route_is_set_back_or_pauses_send() {
        let mut c = open();
        c.models = Some(Modes {
            current: "default".into(),
            available: vec![("default".into(), "qwen/qwen4-35b-a3b[1m]".into())],
            config_id: Some("model".into()),
        });
        let rec = Rec::default();
        let left = EngineEvent::ModelLeft {
            session: "s".into(),
            model: "fable".into(),
        };
        c.on_event(&left, &rec);
        assert_eq!(rec.calls.borrow().as_slice(), ["model s model default"]);
        assert_eq!(
            c.notice,
            Some(Notice::ModelRestored {
                left: "fable".into(),
                back: "qwen/qwen4-35b-a3b[1m]".into()
            })
        );
        let stuck = Rec {
            refuse: true,
            ..Rec::default()
        };
        c.on_event(&left, &stuck);
        assert!(c.held() && !c.send("x"));
        c.retry(&rec);
        assert!(!c.held());
    }

    #[test]
    fn an_expired_card_is_marked_by_its_ticket() {
        let mut c = open();
        c.send("edit");
        let params = json!({"sessionId": "s", "toolCall": {"toolCallId": "t1", "title": "Write a.txt",
            "kind": "edit"}, "options": [{"optionId": "a", "name": "Allow", "kind": "allow_once"}]});
        let rec = Rec::default();
        c.on_event(
            &EngineEvent::Permission {
                session: "s".into(),
                ticket: 7,
                params,
            },
            &rec,
        );
        assert_eq!(c.ticket_of("t1"), Some(7));
        assert_eq!(c.thread.waiting(), 1);
        c.on_event(
            &EngineEvent::PermissionExpired {
                session: "s".into(),
                ticket: 7,
            },
            &rec,
        );
        assert_eq!(c.thread.waiting(), 0);
        let answered = c.thread.turns[0].items.iter().any(|i| {
            matches!(
                i,
                hideout_acp::model::Item::Approval {
                    answer: Some(Answer::Expired),
                    ..
                }
            )
        });
        assert!(answered);
    }

    #[test]
    fn an_engine_that_stops_mid_turn_ends_the_turn() {
        let mut c = open();
        c.send("x");
        assert_eq!(c.phase, Phase::Working);
        c.on_event(&EngineEvent::Ended, &Rec::default());
        assert_eq!(c.phase, Phase::Ready);
        assert_eq!(
            c.thread.turns[0].end,
            Some(TurnEnd::Failed(Failure::EngineStopped))
        );
    }
}
