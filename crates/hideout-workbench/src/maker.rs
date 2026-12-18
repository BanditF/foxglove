//! The Engines block "Pictures and videos on this PC" (G4d part 2, G4f part 2; plan
//! `review\workbench\ux-plan-engines-pictures.md`): a third row of the Engines section, with every
//! state of the picture and video maker (the plan's E1 to E18), the setup's progress lines, the
//! three approvals, and every failure line with its next step.
//!
//! What must hold:
//! - **Driven by events.** The pre-check ([`probe`]) runs off the page's thread when the page first
//!   comes into sight and on a press of Check or Check again; its answer comes back as one input
//!   ([`Made`]). Progress comes from the install's events, never a timer. Nothing is polled.
//! - **Fail closed.** Before the pre-check answers the block says "Checking\u{2026}"; a reading that
//!   can't be made is a refusal; nothing says "Ready" unless the install check passed in this run
//!   and the version can make a picture ([`Ready`]); an unknown size reads "not known".
//! - **The Engines row pattern.** One value (the state, live), the state's line, an optional note,
//!   the step's meter and words while setting up, at most one card or question, the buttons, Which
//!   folders, and the answer to the last press. Every line that names a next step has that button
//!   drawn in the same state.
//! - **Set up, Carry on and Get start a run only where the pre-check passed.** They are drawn only
//!   where a run can be started ([`Maker::can_run`]) and the state is the one they belong to, and a
//!   press checks that state again ([`Maker::press`]): one run at a time ([`run`]), on a thread of
//!   its own, with the install engine's own judgements first. Progress, cards and the end come
//!   back as events; a game's start and end are told by `hub.gaming`. A run that stops never marks
//!   the maker as set up or checked; only the run's own last check does.
//! - Panel nodes are the contract's existing ones: `value`, `label`, `meter`, `row`, `button`,
//!   `section`, `column`.

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::gaming::Cause;
use crate::generate::files::Outcome;
use crate::page::{node, toned, with_children};
use crate::route_comfy::install::Verdict;
use crate::route_comfy::pin::Pin;
use crate::route_comfy::setup::{Asked, Done, Event, Failure, Step, WheelsAsk, WheelsYes};
use probe::{Disked, Found, ModelNote, Seams};
use run::{Active, Engine, Say};
use words::{Cant, Cx, Folder, Land, Landing};

pub mod probe;
pub mod run;
pub mod words;

/// The block's ids.
pub const BLOCK: &str = "wb-engine-gen";
pub const STATE: &str = "wb-engine-gen-state";
pub const LINE: &str = "wb-engine-gen-line";
pub const NOTE: &str = "wb-engine-gen-note";
pub const METER: &str = "wb-engine-gen-meter";
pub const STEP: &str = "wb-engine-gen-step";
pub const BUTTONS: &str = "wb-engine-gen-buttons";
pub const FOLDERS: &str = "wb-engine-gen-folders";
pub const SAID: &str = "wb-engine-gen-said";
pub const SETUP: &str = "wb-engine-gen-setup";
pub const CARRY: &str = "wb-engine-gen-carry";
pub const CHECK: &str = "wb-engine-gen-check";
pub const RECHECK: &str = "wb-engine-gen-recheck";
pub const SHOW: &str = "wb-engine-gen-show";
pub const GET: &str = "wb-engine-gen-get";
pub const MODELS: &str = "wb-engine-gen-models";
/// The online parts question and its two controls.
pub const PARTS: &str = "wb-setup-wheels";
pub const PARTS_NO: &str = "wb-setup-wheels-no";

/// What this version can do about making: the event stream is the websocket adapter, the kinds
/// are the pinned node classes, the templates are the shipped template data (G5b PR 3). Until all
/// three are there no job can run, so the block never says Ready (plan fact 3, E17) and the
/// Generate page says V3 and has no field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ready {
    pub stream: bool,
    pub kinds: bool,
    pub templates: bool,
}

impl Ready {
    /// This build: no websocket client, and the pinned list of node classes as shipped.
    pub fn shipped() -> Ready {
        use crate::route_comfy::socket::{Connector, NoSocket};
        Ready {
            stream: NoSocket.available(),
            kinds: !crate::route_comfy::job::classes(crate::route_comfy::NODES_TXT).is_empty(),
            templates: crate::route_comfy::TEMPLATES_SHIPPED,
        }
    }

    /// A build that can make pictures (tests and renders).
    pub fn all() -> Ready {
        Ready {
            stream: true,
            kinds: true,
            templates: true,
        }
    }

    pub fn ok(&self) -> bool {
        self.stream && self.kinds && self.templates
    }
}

/// What a setting-up run shows besides its step.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    None,
    /// A download card ([`crate::download::Card::tree`]); `waits` when it needs the user's press.
    Card {
        tree: Value,
        waits: bool,
    },
    /// The online parts question.
    Parts {
        parts: usize,
        hosts: Vec<String>,
        free: Option<u64>,
        drive: String,
    },
}

impl Ask {
    /// A card as the block draws it.
    pub fn card(card: &crate::download::Card) -> Ask {
        use crate::download::card::State;
        let waits = matches!(
            card.state(),
            State::Asking | State::NoRoom { .. } | State::Failed(_)
        ) || matches!(
            card.state(),
            State::Paused {
                why: crate::download::Why::User,
                ..
            }
        );
        Ask::Card {
            tree: card.tree(),
            waits,
        }
    }

    /// The question for the online parts.
    pub fn parts(ask: &WheelsAsk, free: Option<u64>, drive: &str) -> Ask {
        Ask::Parts {
            parts: ask.parts,
            hosts: ask.hosts.clone(),
            free,
            drive: drive.to_string(),
        }
    }
}

/// A setting-up run, as the block shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Setting {
    /// The step now: `(n, of, step)`.
    pub step: Option<(usize, usize, Step)>,
    /// The online parts were said yes to (the step's words say it may take a while).
    pub online: bool,
    /// A model file's turn: the model's title, the file's number and how many.
    pub model: Option<(String, usize, usize)>,
    pub ask: Ask,
    /// Paused for Gaming mode, with the words' cause.
    pub paused: Option<Cause>,
    /// The hold is "not known yet whether a game runs", not a game.
    pub unheard: bool,
}

impl Setting {
    /// A run that has just begun.
    pub fn new() -> Setting {
        Setting {
            step: None,
            online: false,
            model: None,
            ask: Ask::None,
            paused: None,
            unheard: false,
        }
    }

    /// The install said something.
    pub fn on_event(&mut self, ev: &Event, model_title: &str) {
        match ev {
            Event::Step { n, of, step } => {
                self.step = Some((*n, *of, *step));
                self.model = None;
                self.ask = Ask::None;
                self.paused = None;
            }
            Event::Skipped(_) => {}
            Event::Model { n, of, .. } => {
                self.model = Some((model_title.to_string(), *n, *of));
                self.ask = Ask::None;
            }
        }
    }
}

impl Default for Setting {
    fn default() -> Setting {
        Setting::new()
    }
}

/// The engine's state, in the plan's words (E1 to E18).
#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    /// E1. `line` replaces the default line (a failed run's words); `model`: what Set up asks for next.
    NotSet {
        free: Option<u64>,
        model: Option<ModelNote>,
        line: Option<String>,
    },
    /// E2.
    Cant { why: Cant, folders: Vec<Folder> },
    /// E3.
    Checking,
    /// E4.
    NotChecked,
    /// E5 and E6: set up and checked, asleep. `model`: the video model, when none is all here.
    Asleep { model: Option<ModelNote> },
    /// E6 after Set up without the model (P3's line).
    Declined { model: ModelNote, line: String },
    /// E7.
    Waking,
    /// E8 (`video`).
    Making { video: bool },
    /// E9.
    Awake,
    /// E13.
    Repair { line: String },
    /// E14.
    NotFinished { line: Option<String>, show: bool },
    /// E15.
    Setting(Setting),
    /// E16.
    CantStart(crate::route_comfy::gen::GenFailure),
    /// E17.
    NotReadyVersion,
    /// E18.
    NotKnown,
}

/// What the page knows beside the block's own state.
#[derive(Debug, Clone, Default)]
pub struct Around {
    /// Gaming mode (`hub.gaming`) holds; the cause is for the setup's own words.
    pub gaming: bool,
    pub cause: Cause,
    /// The graphics card is set aside for a game.
    pub reserved: bool,
    /// A job is still being finished while Gaming mode holds: `Some(video)`.
    pub finishing: Option<bool>,
    /// The Models section is on this page (Go to Models has somewhere to go).
    pub models: bool,
}

/// An answer to a press, in the last button's label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub label: String,
    pub text: String,
    pub tone: &'static str,
}

/// Everything the tree is built from.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub phase: Phase,
    pub cx: Cx,
    /// A run can be started from here (Set up, Carry on, Get are drawn).
    pub runs: bool,
    /// `generator_idle_s`.
    pub idle_s: u64,
    pub said: Option<Said>,
    /// Show folder is drawn with this state.
    pub show_folder: bool,
    /// A job is still being finished while Gaming mode holds: `Some(video)`.
    pub finishing: Option<bool>,
    /// Which folders is drawn open (the renders of long paths).
    pub folders_open: bool,
}

impl View {
    /// `phase` with the usual rest: a run can start, the pin's idle time, no answer.
    pub fn of(phase: Phase, cx: Cx) -> View {
        let show_folder = matches!(phase, Phase::Repair { .. })
            || matches!(&phase, Phase::Cant { why, .. } if why.shows_folder());
        View {
            phase,
            cx,
            runs: true,
            idle_s: 60,
            said: None,
            show_folder,
            finishing: None,
            folders_open: false,
        }
    }
}

/// Which of the block's three presses starts a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Start {
    Setup,
    Carry,
    Get,
}

/// What a press comes to; the service acts on it.
#[derive(Debug, PartialEq, Eq)]
pub enum Press {
    /// Not the block's, or nothing to do.
    None,
    /// The page shows something that is no more: draw it again.
    Stale,
}

/// What the off-thread work answers (one input each).
#[derive(Debug)]
pub enum Made {
    /// The pre-check or Check ended: what was found, and the install check's verdict when the copy
    /// was recorded and the press was a check.
    Probed {
        found: Box<Found>,
        verdict: Option<Verdict>,
        press: Option<&'static str>,
    },
    /// Show folder ended.
    Shown(Outcome),
    /// What the run that is going said (`gen` names the run; an older one's words are dropped).
    Run { gen: u64, say: Say },
}

/// The block's own state, on a PC.
struct Live {
    pin: Pin,
    seams: Seams,
    data: PathBuf,
    ready: Ready,
    runs: bool,
    probe: ProbeState,
    found: Option<Found>,
    /// The install check passed in this run.
    checked: bool,
    /// The last failed run's landing.
    landing: Option<Landing>,
    setting: Option<Setting>,
    said: Option<Said>,
    start: Option<crate::route_comfy::gen::GenFailure>,
    showing: usize,
    tx: Option<Sender<crate::live::Input>>,
    pick: Option<String>,
    /// What runs the install (None: a build that can't start a run).
    engine: Option<Arc<dyn Engine>>,
    /// The run that is going, if one is.
    run: Option<Active>,
    /// Counts runs: what an older one says later is dropped.
    runs_made: u64,
    /// The key of the card the run shows now (its controls are `wb-dl-<key>-*`).
    card_key: Option<String>,
    /// The ask for the online parts, while its question is drawn.
    wheels: Option<WheelsAsk>,
    /// `hub.gaming` holds, as last told.
    gaming: bool,
    /// The hub has answered "is a game running?" at least once. Until then the answer is not
    /// known, and not known holds like a game does: a press waits for the first answer.
    told: bool,
    /// A run waits for Gaming mode to end: the model files it asks for, and the yes to the online
    /// parts when one was given.
    resume: Option<(Vec<String>, Option<WheelsYes>)>,
    /// The model files the last run asked for (what Carry on asks again after the question).
    asked: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProbeState {
    Unread,
    Running,
    Done,
}

/// The block.
pub struct Maker {
    live: Option<Live>,
    /// A view that is always drawn (tests and renders).
    fixed: Option<View>,
    idle_s: u64,
}

impl Maker {
    /// Draws nothing.
    pub fn none() -> Maker {
        Maker {
            live: None,
            fixed: None,
            idle_s: 60,
        }
    }

    /// The shipped pin on this PC. Nothing is read until the page is in sight.
    pub fn shipped(data: PathBuf) -> Maker {
        match Pin::shipped() {
            Ok(pin) => Maker::new(pin, Seams::real(), data, Ready::shipped())
                .with_run(Arc::new(run::SetupEngine::real())),
            Err(_) => Maker::none(),
        }
    }

    pub fn new(pin: Pin, seams: Seams, data: PathBuf, ready: Ready) -> Maker {
        let idle_s = pin.generator_idle_s;
        Maker {
            live: Some(Live {
                pin,
                seams,
                data,
                ready,
                runs: false,
                probe: ProbeState::Unread,
                found: None,
                checked: false,
                landing: None,
                setting: None,
                said: None,
                start: None,
                showing: 0,
                tx: None,
                pick: None,
                engine: None,
                run: None,
                runs_made: 0,
                card_key: None,
                wheels: None,
                gaming: false,
                told: false,
                resume: None,
                asked: Vec::new(),
            }),
            fixed: None,
            idle_s,
        }
    }

    /// A block that always draws `view` (the tests' and renders' way in; nothing is read).
    pub fn fixed(view: View) -> Maker {
        Maker {
            live: None,
            idle_s: view.idle_s,
            fixed: Some(view),
        }
    }

    pub fn attach(&mut self, tx: Sender<crate::live::Input>) {
        if let Some(l) = &mut self.live {
            l.tx = Some(tx);
        }
    }

    /// Whether a run can be started from here (Set up, Carry on and Get are drawn).
    pub fn can_run(&self) -> bool {
        self.live.as_ref().is_some_and(|l| l.runs)
    }

    /// A build that can start a run (the next part's wiring says so).
    pub fn with_runs(mut self, runs: bool) -> Maker {
        if let Some(l) = &mut self.live {
            l.runs = runs;
        }
        self
    }

    /// A build that can start a run: Set up, Carry on and Get are drawn where the pre-check
    /// passed, and a press of one starts `engine` on a thread of its own.
    pub fn with_run(mut self, engine: Arc<dyn Engine>) -> Maker {
        if let Some(l) = &mut self.live {
            l.engine = Some(engine);
            l.runs = true;
        }
        self
    }

    /// The stored video model's id (`[generate] video_model`), read by the service.
    pub fn set_pick(&mut self, pick: Option<String>) {
        if let Some(l) = &mut self.live {
            l.pick = pick;
        }
    }

    /// Whether this maker draws anything.
    /// Whether this build can make a picture or video at all ([`Ready`]): a maker that is
    /// installed but can't make one here is still "can't make here", never "damaged".
    pub fn can_make(&self) -> bool {
        match (&self.fixed, &self.live) {
            (Some(_), _) => true,
            (None, Some(l)) => l.ready.ok(),
            (None, None) => false,
        }
    }

    pub fn shown(&self) -> bool {
        self.live.is_some() || self.fixed.is_some()
    }

    /// Whether Show folder is still being answered (tests wait for none).
    pub fn pending(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|l| l.showing > 0 || l.probe == ProbeState::Running)
    }

    /// The page came into sight. The first time, this PC is read (off the page's thread).
    /// Returns whether the page must be drawn again.
    pub fn set_in_sight(&mut self, state: &str) -> bool {
        if state != "visible" {
            return false;
        }
        match &self.live {
            Some(l) if l.probe == ProbeState::Unread => {
                self.spawn_probe(None);
                true
            }
            _ => false,
        }
    }

    fn spawn_probe(&mut self, press: Option<&'static str>) {
        let Some(l) = &mut self.live else { return };
        l.probe = ProbeState::Running;
        let (pin, seams, data, pick, tx) = (
            l.pin.clone(),
            l.seams.clone(),
            l.data.clone(),
            l.pick.clone(),
            l.tx.clone(),
        );
        let work = move || {
            let found = probe::probe(&pin, &seams, &data, pick.as_deref());
            // The copy's own files are read only where a press asked for the check.
            let verdict =
                (press.is_some() && found.cant.is_none() && found.disk == Disked::Recorded)
                    .then(|| crate::route_comfy::install::check(&*seams.fs, &pin, false));
            if let Some(tx) = tx {
                let _ = tx.send(crate::live::Input::Maker(Made::Probed {
                    found: Box::new(found),
                    verdict,
                    press,
                }));
            }
        };
        if !crate::live::background("workbench-maker-probe", work) {
            // The reading couldn't start: not known, never "ready".
            l.probe = ProbeState::Done;
            l.found = None;
        }
    }

    /// A press on the block's own controls.
    pub fn press(&mut self, node: &str, kind: &str) -> Press {
        if kind != "click" {
            return Press::None;
        }
        let Some(l) = &self.live else {
            return Press::None;
        };
        match node {
            CHECK | RECHECK => {
                // Nothing is read while a run goes or waits for a game: its end says what is there.
                if l.run.is_some() || l.resume.is_some() {
                    return Press::Stale;
                }
                if l.probe == ProbeState::Running {
                    return Press::None;
                }
                let label = if node == CHECK {
                    words::CHECK
                } else {
                    words::CHECK_AGAIN
                };
                if let Some(l) = &mut self.live {
                    l.said = None;
                    l.start = None;
                    l.landing = None;
                }
                self.spawn_probe(Some(label));
                Press::None
            }
            SHOW => {
                if let Some(l) = &mut self.live {
                    l.said = None;
                }
                self.spawn_show();
                Press::None
            }
            SETUP => self.start(Start::Setup),
            CARRY => self.start(Start::Carry),
            GET => self.start(Start::Get),
            n if n == crate::route_comfy::setup::WHEELS_YES_ID => self.parts_yes(n),
            PARTS_NO => self.parts_no(),
            n if n.starts_with("wb-dl-") => self.card_press(n),
            n if n.starts_with(BLOCK) || n.starts_with(PARTS) => Press::Stale,
            _ => Press::None,
        }
    }

    /// Whether a run is going (tests wait on a card, not on this).
    pub fn running(&self) -> bool {
        self.live.as_ref().is_some_and(|l| l.run.is_some())
    }

    /// Whether a press of Set up, Carry on or Get may start a run now: this build can run, none
    /// is going, nothing is being read, the pre-check passed and the state is the one the button
    /// was drawn in. Anything else is a page that is no more.
    fn may_start(&self, what: Start) -> bool {
        let Some(l) = &self.live else { return false };
        let Some(f) = &l.found else { return false };
        l.engine.is_some()
            && l.tx.is_some()
            && l.run.is_none()
            && l.resume.is_none()
            && l.probe == ProbeState::Done
            && f.cant.is_none()
            && l.landing
                .as_ref()
                .is_none_or(|x| !matches!(x.land, Land::Cant(_) | Land::Repair | Land::Paused(_)))
            && match what {
                Start::Setup => {
                    f.disk == Disked::Nothing
                        || l.landing
                            .as_ref()
                            .is_some_and(|x| matches!(x.land, Land::NotSet))
                }
                Start::Carry => f.disk == Disked::Unfinished,
                Start::Get => {
                    f.disk == Disked::Recorded
                        && l.checked
                        && f.model.as_ref().is_some_and(|m| !m.all_here())
                }
            }
    }

    /// Set up, Carry on or Get was pressed.
    fn start(&mut self, what: Start) -> Press {
        if !self.may_start(what) {
            return Press::Stale;
        }
        let Some(l) = &mut self.live else {
            return Press::Stale;
        };
        // What the used video model still lacks: Set up asks for it after the maker, Get for it
        // alone (plan 2.3 C2).
        let models = l
            .found
            .as_ref()
            .and_then(|f| f.model.as_ref())
            .map(|m| m.missing.clone())
            .unwrap_or_default();
        l.said = None;
        l.start = None;
        self.begin(models, None);
        Press::None
    }

    /// The run, or, while Gaming mode holds, the press that starts it by itself when it ends.
    fn begin(&mut self, models: Vec<String>, yes: Option<WheelsYes>) {
        let Some(l) = &mut self.live else { return };
        l.landing = None;
        l.wheels = None;
        if l.gaming || !l.told {
            // The press was the user's go: nothing starts now, and it starts when the hold ends
            // (or when the hub first says no game runs).
            l.setting = None;
            l.asked = models.clone();
            let line = if l.gaming {
                Cause::Unnamed.setup()
            } else {
                words::game_not_known()
            };
            l.landing = Some(Landing::at(Land::Paused(Cause::Unnamed), line));
            l.resume = Some((models, yes));
            return;
        }
        self.spawn_run(models, yes);
    }

    fn spawn_run(&mut self, models: Vec<String>, yes: Option<WheelsYes>) {
        let Some(l) = &mut self.live else { return };
        let (Some(engine), Some(tx)) = (l.engine.clone(), l.tx.clone()) else {
            return;
        };
        l.runs_made += 1;
        let online = yes.is_some();
        l.asked = models.clone();
        let asked = Asked {
            models,
            wheels: yes,
        };
        let started = run::spawn(
            engine,
            l.pin.clone(),
            l.seams.clone(),
            l.data.clone(),
            asked,
            l.runs_made,
            l.gaming,
            tx,
        );
        match started {
            Some(active) => {
                l.run = Some(active);
                l.card_key = None;
                l.setting = Some(Setting {
                    online,
                    ..Setting::new()
                });
            }
            None => self.failed(&Failure::Unfinished("the run could not start")),
        }
    }

    /// The question's two buttons answer only while the pre-check still passes: the reading is
    /// done, finds no refusal, and nothing runs or waits.
    fn parts_open(&self) -> bool {
        self.live.as_ref().is_some_and(|l| {
            l.engine.is_some()
                && l.run.is_none()
                && l.resume.is_none()
                && l.probe == ProbeState::Done
                && l.found.as_ref().is_some_and(|f| f.cant.is_none())
        })
    }

    /// The online parts were said yes to: a new run, with that yes only.
    fn parts_yes(&mut self, id: &str) -> Press {
        let Some(l) = &mut self.live else {
            return Press::None;
        };
        let asking = matches!(l.setting.as_ref().map(|s| &s.ask), Some(Ask::Parts { .. }));
        if !asking || !self.parts_open() {
            return Press::Stale;
        }
        let Some(l) = &mut self.live else {
            return Press::Stale;
        };
        let Some(yes) = l.wheels.as_ref().and_then(|a| a.on_control(id)) else {
            return Press::Stale;
        };
        let models = l.asked.clone();
        l.setting = None;
        l.said = None;
        self.begin(models, Some(yes));
        Press::None
    }

    /// Not now to the online parts: nothing is downloaded, and what was done is kept.
    fn parts_no(&mut self) -> Press {
        let Some(l) = &mut self.live else {
            return Press::None;
        };
        let asking = matches!(l.setting.as_ref().map(|s| &s.ask), Some(Ask::Parts { .. }));
        if !asking || !self.parts_open() {
            return Press::Stale;
        }
        let Some(l) = &mut self.live else {
            return Press::Stale;
        };
        l.wheels = None;
        l.setting = None;
        if let Some(f) = &mut l.found {
            f.disk = Disked::Unfinished;
        }
        l.landing = Some(Landing::at(Land::NotFinished, words::PARTS_DECLINED));
        Press::None
    }

    /// A control of the card the run shows: on to the run, which holds the card.
    fn card_press(&mut self, id: &str) -> Press {
        let Some(l) = &self.live else {
            return Press::None;
        };
        let mine = match (&l.run, &l.card_key) {
            (Some(run), Some(key)) if id.starts_with(&format!("wb-dl-{key}-")) => Some(run),
            _ => None,
        };
        match mine {
            Some(run) => {
                run.press(id);
                Press::None
            }
            None => Press::Stale,
        }
    }

    /// `hub.gaming` was told. On: a download is stopped between pieces and no step starts. Off: a
    /// card held for the game carries on, and a press that waited starts. Returns whether the
    /// page must be drawn again.
    pub fn set_gaming(&mut self, on: bool) -> bool {
        let Some(l) = &mut self.live else {
            return false;
        };
        let first = !l.told;
        l.told = true;
        if l.gaming == on && !first {
            return false;
        }
        l.gaming = on;
        if let Some(run) = &l.run {
            run.gaming(on);
        }
        if on {
            return l.run.is_some();
        }
        match (l.run.is_none(), l.resume.take()) {
            (true, Some((models, yes))) => {
                l.landing = None;
                self.spawn_run(models, yes);
                true
            }
            (_, resume) => {
                l.resume = resume;
                false
            }
        }
    }

    /// What a run said.
    fn on_say(&mut self, gen: u64, say: Say) -> bool {
        let Some(l) = &mut self.live else {
            return false;
        };
        if l.run.as_ref().map(|a| a.gen) != Some(gen) {
            return false;
        }
        let model = l
            .found
            .as_ref()
            .and_then(|f| f.model.as_ref().map(|m| m.title.clone()))
            .unwrap_or_default();
        match say {
            Say::Event(ev) => {
                if let Some(s) = &mut l.setting {
                    s.on_event(&ev, &model);
                }
                if matches!(ev, Event::Step { .. }) {
                    l.card_key = None;
                }
                true
            }
            Say::Card {
                tree,
                waits,
                key,
                position,
            } => {
                let Some(s) = &mut l.setting else {
                    return false;
                };
                // A model's card tells which file of the model is in turn, before and while it runs.
                if key.starts_with("model-") && s.model.is_none() {
                    if let Some((n, of)) = position {
                        s.model = Some((model, n, of));
                    }
                }
                s.ask = Ask::Card { tree, waits };
                l.card_key = Some(key);
                true
            }
            Say::Ended(r) => {
                l.run = None;
                l.card_key = None;
                match r {
                    Ok(d) => self.done(&d),
                    Err(f) => self.failed(&f),
                }
                true
            }
        }
    }

    fn spawn_show(&mut self) {
        let Some(l) = &mut self.live else { return };
        let (root, dir, opener, tx) = (
            l.pin.root.clone(),
            l.pin.dir(),
            l.seams.opener.clone(),
            l.tx.clone(),
        );
        let work = move || {
            let outcome = if crate::pictures::check_folder(&root, false).is_err() {
                Outcome::Refused
            } else {
                let r = if std::fs::symlink_metadata(&dir)
                    .is_ok_and(|m| m.is_dir() && !crate::download::disk::is_reparse(&m))
                {
                    opener.show_file(&dir)
                } else {
                    opener.open_folder(&root)
                };
                match r {
                    Ok(()) => Outcome::Opened,
                    Err(e) => {
                        log::warn!("workbench: couldn't open the maker's folder: {e}");
                        Outcome::Failed
                    }
                }
            };
            if let Some(tx) = tx {
                let _ = tx.send(crate::live::Input::Maker(Made::Shown(outcome)));
            }
        };
        l.showing += 1;
        if !crate::live::background("workbench-maker-show", work) {
            l.showing -= 1;
            self.shown_done(Outcome::Failed);
        }
    }

    fn shown_done(&mut self, outcome: Outcome) -> bool {
        let Some(l) = &mut self.live else {
            return false;
        };
        l.showing = l.showing.saturating_sub(1);
        if outcome == Outcome::Opened {
            return l.said.take().is_some();
        }
        let path = crate::generate::files::shown_path(&l.pin.root);
        l.said = Some(Said {
            label: words::SHOW_FOLDER.into(),
            text: words::no_explorer(&path),
            tone: "attention",
        });
        true
    }

    /// An off-thread answer arrived. Returns whether the page changed.
    pub fn made(&mut self, made: Made) -> bool {
        match made {
            Made::Shown(o) => self.shown_done(o),
            Made::Run { gen, say } => self.on_say(gen, say),
            Made::Probed {
                found,
                verdict,
                press,
            } => {
                let Some(l) = &mut self.live else {
                    return false;
                };
                l.probe = ProbeState::Done;
                l.checked = false;
                let found = *found;
                // A press of Check on a copy that matches is said; a changed copy is the state.
                let mut said = None;
                let mut found = found;
                match verdict {
                    Some(Verdict::Ok) => {
                        l.checked = true;
                        said = press.map(|label| Said {
                            label: label.into(),
                            text: words::CHECKED.into(),
                            tone: "ok",
                        });
                    }
                    Some(Verdict::NeedsRepair { .. }) => found.disk = Disked::Changed,
                    Some(Verdict::NotInstalled) => found.disk = Disked::Nothing,
                    None => {}
                }
                if said.is_none() && found.cant.is_some() {
                    said = press.map(|label| Said {
                        label: label.into(),
                        text: words::STILL_CANT.into(),
                        tone: "attention",
                    });
                }
                if found.cant.is_some() {
                    // A question that was drawn is no more: nothing is asked of a PC that refuses.
                    l.setting = None;
                    l.wheels = None;
                }
                l.found = Some(found);
                l.said = said;
                true
            }
        }
    }

    /// A run ended in failure: where it leaves the block and what it says. Nothing here marks the
    /// maker as set up or checked, except a model file's failure after the maker's own steps all
    /// passed (the run's last check is what says so); every other stop leaves the block to say what
    /// it found, never "Ready".
    pub fn failed(&mut self, f: &Failure) {
        let Some(l) = &mut self.live else { return };
        l.run = None;
        l.card_key = None;
        let cx = l
            .found
            .as_ref()
            .map_or_else(|| probe::context(&l.pin, None), |f| f.cx.clone());
        // The online parts: the question stays drawn (the run is over, the block holds the ask).
        if let Failure::NeedsWheels(ask) = f {
            let (free, drive) = (l.found.as_ref().and_then(|f| f.free), cx.drive.clone());
            let mut s = l.setting.take().unwrap_or_default();
            s.ask = Ask::parts(ask, free, &drive);
            s.paused = None;
            l.setting = Some(s);
            l.wheels = Some(ask.clone());
            l.landing = None;
            if let Some(found) = &mut l.found {
                // The folder was unpacked and the record isn't written yet.
                found.disk = Disked::Unfinished;
            }
            return;
        }
        let top = match (&l.found, f) {
            (
                Some(Found {
                    cant: Some((_, lines)),
                    ..
                }),
                _,
            ) => lines.first().map(|x| x.path.clone()).unwrap_or_default(),
            _ => String::new(),
        };
        let landing = words::landing(f, &cx, &top);
        l.setting = None;
        l.wheels = None;
        if let Some(said) = &landing.said {
            l.said = Some(Said {
                label: words::SET_UP.into(),
                text: said.clone(),
                tone: "attention",
            });
        }
        let mut again = None;
        match &landing.land {
            // What a run leaves behind is kept: Carry on finishes it.
            Land::NotFinished => {
                if let Some(found) = &mut l.found {
                    found.disk = Disked::Unfinished;
                }
            }
            // A pause for a game carries on by itself when it ends.
            // The game may have ended while the run was still stopping: then it goes on now.
            Land::Paused(_) if l.gaming => l.resume = Some((l.asked.clone(), None)),
            Land::Paused(_) => again = Some(l.asked.clone()),
            _ => {}
        }
        // The maker itself was set up and checked in this run; only a model's file is missing.
        if matches!(
            f,
            Failure::Fetch {
                what: crate::route_comfy::setup::What::Model(_),
                ..
            }
        ) {
            l.checked = true;
            if let Some(found) = &mut l.found {
                found.disk = Disked::Recorded;
                found.cant = None;
            }
        }
        // A download that can't be used: the card's own line, and the way back.
        if matches!(landing.land, Land::Card) {
            l.said = Some(Said {
                label: words::SET_UP.into(),
                text: words::download_unusable(),
                tone: "attention",
            });
            if let (
                Failure::Fetch {
                    what: crate::route_comfy::setup::What::Archive,
                    ..
                },
                Some(found),
            ) = (f, &mut l.found)
            {
                found.disk = Disked::Unfinished;
            }
        }
        l.landing = Some(landing);
        if let Some(models) = again {
            l.landing = None;
            self.spawn_run(models, None);
        }
    }

    /// The run ended in success.
    pub fn done(&mut self, d: &Done) {
        let Some(l) = &mut self.live else { return };
        l.run = None;
        l.card_key = None;
        l.setting = None;
        l.landing = None;
        l.wheels = None;
        l.resume = None;
        l.checked = true;
        // What was set up is on the disk now: the block says so without another reading.
        if let Some(f) = &mut l.found {
            f.disk = Disked::Recorded;
            f.cant = None;
            // The model files that came are here.
            if let Some(m) = &mut f.model {
                m.missing
                    .retain(|id| !d.models.iter().any(|(got, _)| got == id));
                if m.missing.is_empty() {
                    m.to_get = Some(0);
                }
            }
        }
        let model = l.found.as_ref().and_then(|f| f.model.clone());
        let text = match (&model, d.models.is_empty()) {
            (Some(m), false) => words::set_up_done_with(&m.title),
            _ => words::SET_UP_DONE.to_string(),
        };
        l.said = Some(Said {
            label: words::SET_UP.into(),
            text,
            tone: "ok",
        });
    }

    /// The engine could not start: shown until a Check or a good start.
    pub fn cant_start(&mut self, f: Option<crate::route_comfy::gen::GenFailure>) {
        if let Some(l) = &mut self.live {
            l.start = f;
        }
    }

    /// The state as the page draws it.
    pub fn phase(&self) -> Option<(Phase, Cx, bool)> {
        if let Some(v) = &self.fixed {
            return Some((v.phase.clone(), v.cx.clone(), v.show_folder));
        }
        let l = self.live.as_ref()?;
        let cx = l
            .found
            .as_ref()
            .map_or_else(|| probe::context(&l.pin, None), |f| f.cx.clone());
        if let Some(s) = &l.setting {
            return Some((Phase::Setting(s.clone()), cx, false));
        }
        if let Some(land) = &l.landing {
            if let Some(mut p) = phase_of_landing(land, l) {
                // Asleep (and its model's answer) says Ready only where a picture can be made.
                if matches!(p, Phase::Declined { .. }) && !l.ready.ok() {
                    p = Phase::NotReadyVersion;
                }
                let show = land.show_folder;
                return Some((p, cx, show));
            }
        }
        let phase = match (&l.found, l.probe) {
            (None, ProbeState::Done) => Phase::NotKnown,
            (None, _) => Phase::Checking,
            (Some(f), _) => {
                if l.probe == ProbeState::Running {
                    // A check that is running is said first, whatever was found before.
                    Phase::Checking
                } else if let Some((why, folders)) = &f.cant {
                    Phase::Cant {
                        why: why.clone(),
                        folders: folders.clone(),
                    }
                } else {
                    match f.disk {
                        Disked::Nothing => Phase::NotSet {
                            free: f.free,
                            model: f.model.clone().filter(|m| !m.all_here()),
                            line: None,
                        },
                        Disked::Unfinished => Phase::NotFinished {
                            line: None,
                            show: false,
                        },
                        Disked::Changed => Phase::Repair {
                            line: words::needs_repair(&cx.folder),
                        },
                        Disked::Recorded if !l.checked => Phase::NotChecked,
                        Disked::Recorded if !l.ready.ok() => Phase::NotReadyVersion,
                        Disked::Recorded => {
                            if let Some(g) = &l.start {
                                Phase::CantStart(g.clone())
                            } else {
                                Phase::Asleep {
                                    model: f.model.clone().filter(|m| !m.all_here()),
                                }
                            }
                        }
                    }
                }
            }
        };
        let show = matches!(phase, Phase::Repair { .. })
            || matches!(&phase, Phase::Cant { why, .. } if why.shows_folder());
        Some((phase, cx, show))
    }

    /// The block's nodes (the last children of the Engines section); none where it isn't drawn.
    pub fn rows(&self, around: &Around) -> Option<Value> {
        let (phase, cx, show) = self.phase()?;
        let (runs, said) = match (&self.fixed, &self.live) {
            (Some(v), _) => (v.runs, v.said.clone()),
            (_, Some(l)) => (l.runs, l.said.clone()),
            _ => return None,
        };
        let view = View {
            phase,
            cx,
            runs,
            idle_s: self.idle_s,
            said,
            show_folder: show,
            finishing: self.fixed.as_ref().and_then(|v| v.finishing),
            folders_open: self.fixed.as_ref().is_some_and(|v| v.folders_open),
        };
        Some(tree(&view, around))
    }
}

fn phase_of_landing(land: &Landing, l: &Live) -> Option<Phase> {
    let cx_model = l.found.as_ref().and_then(|f| f.model.clone());
    Some(match &land.land {
        Land::NotSet => Phase::NotSet {
            free: l.found.as_ref().and_then(|f| f.free),
            model: cx_model.filter(|m| !m.all_here()),
            line: land.line.clone(),
        },
        Land::Cant(c) => Phase::Cant {
            why: c.clone(),
            folders: l
                .found
                .as_ref()
                .and_then(|f| f.cant.as_ref())
                .map(|(_, v)| v.clone())
                .unwrap_or_default(),
        },
        Land::Repair => Phase::Repair {
            line: land.line.clone().unwrap_or_default(),
        },
        Land::NotFinished => Phase::NotFinished {
            line: land.line.clone(),
            show: land.show_folder,
        },
        Land::Paused(c) => Phase::Setting(Setting {
            paused: Some(c.clone()),
            unheard: !l.told,
            ..Setting::new()
        }),
        Land::ModelDeclined => Phase::Declined {
            model: cx_model?,
            line: land.line.clone().unwrap_or_default(),
        },
        Land::Card | Land::Question => return None,
    })
}

// ---- the tree ----

fn button(id: &str, label: &str, focus: bool) -> Value {
    let mut props = json!({"label": label});
    if focus {
        props["focus_after"] = json!(STATE);
    }
    node("button", id, props)
}

/// The block's tree for `view`, with what the page knows around it.
pub fn tree(view: &View, around: &Around) -> Value {
    let cx = &view.cx;
    let mut kids: Vec<Value> = Vec::new();
    let mut buttons: Vec<Value> = Vec::new();
    let mut folders: Option<(&Cant, &[Folder])> = None;
    let mut ask: Option<Value> = None;
    let (value, tone_, line, note): (String, &str, Option<(String, &str)>, Option<String>);
    let mut step: Option<(Value, String)> = None;
    let phase = &view.phase;
    // Gaming mode and the reservation speak only over a maker that is set up and checked: a
    // state that isn't ready never reads Paused or "Ready after the game." instead of its own.
    let held = !matches!(
        phase,
        Phase::Asleep { .. }
            | Phase::Declined { .. }
            | Phase::Waking
            | Phase::Making { .. }
            | Phase::Awake
    );
    if around.gaming && !held {
        // The section's own gaming line says why and what to do; the block adds only a job's.
        value = crate::engines::PAUSED.to_string();
        tone_ = "attention";
        line = view
            .finishing
            .or(around.finishing)
            .map(|v| (words::finishing(v), "off"));
        note = None;
    } else if around.reserved && !held {
        value = "Ready after the game.".to_string();
        tone_ = "attention";
        line = Some((words::RESERVED.to_string(), "attention"));
        note = None;
    } else {
        match phase {
            Phase::NotSet {
                free,
                model,
                line: own,
            } => {
                value = words::NOT_SET_UP.into();
                tone_ = "off";
                // A failed run's own line names Set up, so where Set up isn't drawn it isn't said.
                let own = own.as_ref().filter(|_| view.runs);
                let mut text = own.cloned().unwrap_or_else(|| words::not_set_up(&cx.drive));
                if own.is_none() && !view.runs {
                    text.push(' ');
                    text.push_str(NO_RUN);
                }
                line = Some((text, if own.is_some() { "attention" } else { "" }));
                // The model's step is said only where setting up can run.
                note = Some(words::not_set_up_note(
                    *free,
                    &cx.drive,
                    model
                        .as_ref()
                        .filter(|_| view.runs)
                        .map(|m| (m.title.as_str(), m.to_get)),
                ));
                if view.runs {
                    buttons.push(button(SETUP, words::SET_UP, true));
                }
            }
            Phase::Cant { why, folders: f } => {
                value = words::CANT_HERE.into();
                tone_ = "attention";
                let top = f.first().map(|x| x.path.as_str()).unwrap_or(&cx.root);
                line = Some((why.line(cx, top), "attention"));
                note = None;
                buttons.push(button(RECHECK, words::CHECK_AGAIN, true));
                if why.shows_folder() {
                    buttons.push(button(SHOW, words::SHOW_FOLDER, false));
                }
                if why.lists_folders() && !f.is_empty() {
                    folders = Some((why, f));
                }
            }
            Phase::Checking => {
                value = words::CHECKING.into();
                tone_ = "active";
                line = None;
                note = None;
            }
            Phase::NotChecked => {
                value = words::NOT_CHECKED.into();
                tone_ = "off";
                line = None;
                note = None;
                buttons.push(button(CHECK, words::CHECK, true));
            }
            Phase::Asleep { model } => {
                value = crate::engines::READY_ASLEEP.into();
                tone_ = "ok";
                match model {
                    None => {
                        line = Some((words::asleep(view.idle_s), "off"));
                        buttons.push(button(CHECK, words::CHECK, true));
                    }
                    Some(m) => {
                        if view.runs {
                            line = Some((words::no_video_model(&m.title), "attention"));
                            buttons.push(button(GET, &words::get(&m.title), true));
                        } else {
                            line = Some((words::no_video_model_yet(), "attention"));
                        }
                        if around.models {
                            buttons.push(models_button());
                        }
                        buttons.push(button(CHECK, words::CHECK, true));
                    }
                }
                note = None;
            }
            Phase::Declined { model, line: l } => {
                value = crate::engines::READY_ASLEEP.into();
                tone_ = "ok";
                line = Some((
                    if view.runs {
                        l.clone()
                    } else {
                        words::no_video_model_yet()
                    },
                    "attention",
                ));
                note = None;
                if view.runs {
                    buttons.push(button(GET, &words::get(&model.title), true));
                }
                if around.models {
                    buttons.push(models_button());
                }
                buttons.push(button(CHECK, words::CHECK, true));
            }
            Phase::Waking => {
                value = crate::engines::READY_WAKING.into();
                tone_ = "active";
                line = None;
                note = None;
            }
            Phase::Making { video } => {
                value = if *video {
                    words::MAKING_VIDEO
                } else {
                    words::MAKING_PICTURE
                }
                .into();
                tone_ = "active";
                line = None;
                note = None;
            }
            Phase::Awake => {
                value = crate::engines::READY_AWAKE.into();
                tone_ = "ok";
                line = Some((words::awake(view.idle_s), "off"));
                note = None;
                buttons.push(button(CHECK, words::CHECK, true));
            }
            Phase::Repair { line: l } => {
                value = words::NEEDS_REPAIR.into();
                tone_ = "attention";
                line = Some((l.clone(), "attention"));
                note = None;
                buttons.push(button(SHOW, words::SHOW_FOLDER, false));
                buttons.push(button(RECHECK, words::CHECK_AGAIN, true));
            }
            Phase::NotFinished { line: l, show } => {
                value = words::NOT_FINISHED.into();
                tone_ = "attention";
                let text = match l.as_ref().filter(|_| view.runs) {
                    Some(t) => t.clone(),
                    None if view.runs => words::NOT_FINISHED_LINE.to_string(),
                    None => format!("{} {NO_RUN}", words::STOPPED_EARLY),
                };
                line = Some((text, "attention"));
                note = None;
                if *show {
                    buttons.push(button(SHOW, words::SHOW_FOLDER, false));
                }
                if view.runs {
                    buttons.push(button(CARRY, words::CARRY_ON, true));
                } else {
                    buttons.push(button(RECHECK, words::CHECK_AGAIN, true));
                }
            }
            Phase::Setting(s) => {
                let (v, t) = match (&s.paused, &s.ask) {
                    (Some(_), _) => (crate::engines::PAUSED, "attention"),
                    (None, Ask::Parts { .. }) => (words::NEEDS_YES, "attention"),
                    (None, Ask::Card { waits: true, .. }) => (words::NEEDS_YES, "attention"),
                    _ => (words::SETTING_UP, "active"),
                };
                value = v.into();
                tone_ = t;
                // One gaming line: a card paused for the game says it itself.
                let card_says = matches!(&s.ask, Ask::Card { .. }) && s.paused.is_some();
                line = match (&s.paused, card_says) {
                    (Some(_), false) if s.unheard => Some((words::game_not_known(), "attention")),
                    // The game or the toggle as the page knows it now, else the run's own cause.
                    (Some(c), false) => Some((
                        if around.gaming { &around.cause } else { c }.setup(),
                        "attention",
                    )),
                    _ => None,
                };
                note = None;
                // "Getting {model}" is said once the user has said yes, not while the card asks.
                let asking = matches!(s.ask, Ask::Card { waits: true, .. });
                let model_words = |m: &str, i: usize, total: usize| {
                    if asking {
                        String::new()
                    } else {
                        words::getting(m, i, total)
                    }
                };
                if let Some((n, of, st)) = s.step {
                    step = Some((
                        node(
                            "meter",
                            METER,
                            json!({"label": words::meter(n, of), "value": n, "max": of}),
                        ),
                        match &s.model {
                            Some((m, i, total)) => model_words(m, *i, *total),
                            None => words::step(st, s.online).to_string(),
                        },
                    ));
                } else if let Some((m, i, total)) = &s.model {
                    step = Some((Value::Null, model_words(m, *i, *total)));
                }
                match &s.ask {
                    Ask::None => {}
                    Ask::Card { tree, .. } => ask = Some(tree.clone()),
                    Ask::Parts {
                        parts,
                        hosts,
                        free,
                        drive,
                    } => ask = Some(parts_question(*parts, hosts, *free, drive)),
                }
            }
            Phase::CantStart(g) => {
                value = words::CANT_START.into();
                tone_ = "attention";
                line = words::cant_start(g, words::Form::Engines).map(|t| (t, "attention"));
                note = None;
                buttons.push(button(CHECK, words::CHECK, true));
            }
            Phase::NotReadyVersion => {
                value = words::NOT_READY_VERSION.into();
                tone_ = "attention";
                line = Some((words::NOT_READY_LINE.to_string(), "attention"));
                note = None;
                buttons.push(button(CHECK, words::CHECK, true));
            }
            Phase::NotKnown => {
                value = words::NOT_KNOWN.into();
                tone_ = "off";
                line = None;
                note = None;
                buttons.push(button(CHECK, words::CHECK, true));
            }
        }
    }
    kids.push(node(
        "value",
        STATE,
        json!({"label": words::LABEL, "value": value, "tone": tone_, "live": true}),
    ));
    if let Some((text, t)) = line {
        kids.push(if t.is_empty() {
            node("label", LINE, json!({"text": text}))
        } else {
            toned(LINE, text, t)
        });
    }
    if let Some(n) = note {
        kids.push(toned(NOTE, n, "off"));
    }
    if let Some((meter, words)) = step {
        if !meter.is_null() {
            kids.push(meter);
        }
        if !words.is_empty() {
            kids.push(toned(STEP, words, "off"));
        }
    }
    // A card or the question is drawn alone: the block's own buttons wait until it is gone.
    if let Some(a) = ask {
        kids.push(a);
    } else if !buttons.is_empty() {
        kids.push(with_children(node("row", BUTTONS, json!({})), buttons));
    }
    if let Some((_, list)) = folders {
        let mut rows: Vec<Value> = list
            .iter()
            .take(words::MAX_FOLDERS)
            .enumerate()
            .map(|(i, f)| toned(format!("{FOLDERS}-{i}"), f.words(), "off"))
            .collect();
        if list.len() > words::MAX_FOLDERS {
            rows.push(toned(
                format!("{FOLDERS}-more"),
                words::and_more(list.len() - words::MAX_FOLDERS),
                "off",
            ));
        }
        kids.push(with_children(
            node(
                "section",
                FOLDERS,
                json!({"title": words::WHICH_FOLDERS, "open": view.folders_open}),
            ),
            rows,
        ));
    }
    if let Some(s) = &view.said {
        kids.push(node(
            "value",
            SAID,
            json!({"label": s.label, "value": s.text, "tone": s.tone, "live": true}),
        ));
    }
    with_children(node("column", BLOCK, json!({})), kids)
}

fn models_button() -> Value {
    node(
        "button",
        MODELS,
        json!({"label": words::GO_TO_MODELS, "opens": "page#wb-models"}),
    )
}

/// Said where a run can't be started yet (this build), in place of a line that names Set up.
pub const NO_RUN: &str =
    "This version of Hideout can't set it up yet. Update Hideout when a newer version is out.";

/// The question for the online parts.
fn parts_question(parts: usize, hosts: &[String], free: Option<u64>, drive: &str) -> Value {
    let mut question = crate::page::heading(format!("{PARTS}-title"), 3, words::PARTS_TITLE);
    question["props"]["focus_on_show"] = json!(true);
    let kids = vec![
        question,
        toned(format!("{PARTS}-why"), words::PARTS_WHY, ""),
        toned(format!("{PARTS}-from"), words::parts_from(hosts), ""),
        toned(format!("{PARTS}-size"), words::PARTS_SIZE, ""),
        toned(format!("{PARTS}-free"), words::parts_free(free, drive), ""),
        toned(format!("{PARTS}-check"), words::parts_check(parts), "off"),
        with_children(
            node("row", format!("{PARTS}-buttons"), json!({})),
            vec![
                button(
                    crate::route_comfy::setup::WHEELS_YES_ID,
                    words::DOWNLOAD,
                    true,
                ),
                button(PARTS_NO, words::NOT_NOW, true),
            ],
        ),
    ];
    with_children(node("column", PARTS, json!({})), kids)
}
