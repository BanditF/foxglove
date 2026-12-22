//! The Workbench's live engines (A3 S3): what starts one for a conversation, off the page's
//! thread, and how everything that happens comes back to the app's one loop as an [`Input`].
//!
//! A start ([`start`]) runs on a thread of its own, in order:
//! 1. the route's preparation ([`LocalRoute::prepare`], behind its Mutex: the GPU lock, a
//!    load), each step said as it comes and Stop looked at between them; with the local
//!    route's warm-up (A3 S2b), [`Warm::for_turn`] instead: it waits for the warm-up the page
//!    began (or begins one, the hub starting the server) and counts a turn on the model;
//! 2. the engine's environment: [`ChildEnv::build`] (or `from_process`) with the route's
//!    address, then the route's own variables ([`Prepared::apply`]);
//! 3. [`Engine::start`] (the install checked against its pins, a Job Object of its own);
//! 4. `session/new`, or for a conversation that had one `session/resume`, else `session/load`
//!    (the client falls back by itself), the safe mode and the route's model before any prompt;
//! 5. what the engine sent while opening is handed on, except the updates a load replayed:
//!    those go with [`Started::replayed`], and the app keeps only the ones its transcript lacks;
//!    then a thread forwards the rest as it comes.
//!
//! A conversation with the user's own API key (W3-4b) starts the same way minus the first step
//! ([`start_key`]): no route preparation, no Gaming re-read, no model; its environment is built
//! from the key the app's loop read from the hub for this start ([`ChildEnv::build`] with
//! [`Auth::ApiKey`]), which goes into the child's environment and nowhere else.
//!
//! The app's loop gets [`Input::Started`] and only then sends the message, after it wrote the
//! session to the index. Nothing here polls: every wait is a blocking receive or a call with a
//! limit.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use hideout_acp::model::{EngineFilesWhy, Failure};
use hideout_acp::{
    Auth, ChildEnv, Engine, EngineEvent, EngineSpec, Limits, Opened, Secret, StartSpec,
};

use crate::context::ContextSettings;
use crate::route_local::ladder::short_words;
use crate::route_local::warm::{Warm, Warmth};
use crate::route_local::{
    step_words, LocalRoute, Machine, Memory, NotPrepared, Prepared, Readiness, Reload, Step,
};
use crate::route_local::{Loads, Short};

/// Everything the app's loop hears, in one channel.
pub enum Input {
    /// Save a copy ended (see `Service::picture_saved`).
    PictureSaved {
        id: String,
        key: hideout_acp::model::PictureKey,
        outcome: Result<std::path::PathBuf, crate::saved::Failed>,
    },
    /// Show file beside a picture ended (see `Service::picture_shown`).
    PictureShown {
        id: String,
        key: hideout_acp::model::PictureKey,
        outcome: Result<bool, crate::reply_pictures::Refusal>,
    },
    /// Show file beside a long conversation's left-out start ended.
    RecordShown { id: String, opened: bool },
    /// A line from the hub; None when its pipe closed.
    Hub(Option<String>),
    /// A start's step, for the status line (plan A3 §4.2 E).
    Step { id: String, gen: u64, words: String },
    /// The route is ready: the quiet fallback line, if any. "Starting Claude…" follows.
    Prepared {
        id: String,
        gen: u64,
        note: Option<String>,
        /// The shorter-memory line (plan W3-1), when Claude starts with less memory than the
        /// everyday size.
        short: Option<String>,
        model: String,
    },
    /// (#2123 L3d) What a chat-only conversation's request said: no helper program is involved.
    Layer {
        id: String,
        gen: u64,
        say: crate::layer::Say,
    },
    /// A start ended: the engine with its session open, or why not.
    Started {
        id: String,
        gen: u64,
        result: Result<Box<Started>, NotStarted>,
    },
    /// Something the engine of conversation `id` (start `gen`) sent.
    Engine {
        id: String,
        gen: u64,
        ev: EngineEvent,
    },
    /// (SD1) A Send on a running engine: its model was looked for and, if gone, loaded again.
    Reloaded {
        id: String,
        gen: u64,
        result: Reload,
        /// (W3-3) The shorter-memory fact when the message's swap met a Long size that
        /// doesn't load on this PC: the conversation's line says so from now on.
        short: Option<Short>,
    },
    /// The Engines section's Test answered.
    Tested(Readiness),
    /// A line for the hub's own log (`module.log`, contract 1.52): why the engine couldn't be
    /// used, where it was looked for and which variables the app saw. Already one bounded line,
    /// no prompt, no key.
    HubLog(String),
    /// (A3 S2b) The local route's warm-up has news: the loop sends its hub calls, draws its
    /// status line and takes its idle deadline again.
    Wake,
    /// (A3 S5) A deleted conversation's cleanup ended: all gone, or what was kept.
    Forgot {
        id: String,
        result: Result<(), crate::delete::Kept>,
    },
    /// (#2151) A chat-only conversation's purge (a delete's second step, or a Try again) ended,
    /// off the loop thread.
    Purged {
        purge: crate::layer::Purge,
        result: Result<(), hideout_converse::store::StoreError>,
    },
    /// (#2123 L3e) A legacy conversation's transcript was read for its copy, off the loop thread.
    Copied {
        legacy: String,
        title: String,
        read: Result<crate::copy::Read, crate::copy::Failed>,
    },
    /// (#2123 L3e) The copy was written, off the loop thread.
    CopyWritten {
        legacy: String,
        title: String,
        result: Result<crate::layer::Copied, hideout_converse::store::StoreError>,
    },
    /// (A3 S5) One of `id`'s engines ended, off the loop (`released`: every process of it).
    Closed {
        id: String,
        session: Option<String>,
        released: bool,
    },
    /// (#2086) An unload of a closed engine's model was done, or dropped for a newer start.
    Released,
    /// (A3 S5) Show folder on `id`'s kept line ended.
    Shown {
        id: String,
        path: std::path::PathBuf,
        shown: crate::service::Shown,
    },
    /// (#2117) Show folder on an open step of `id` ended.
    StepShown {
        id: String,
        tool: String,
        shown: crate::service::Shown,
        /// The line if Explorer did not open, and the line if nothing was there.
        failed: String,
        gone: String,
    },
    /// (#2117) The file check of an open step of `id` ended (`again`: a press on Check again).
    StepChecked {
        id: String,
        tool: String,
        report: Box<crate::outcome::Report>,
        again: bool,
    },
    /// (#2117 slice 5) The files of the steps a message asks Claude about again were read just
    /// before it goes: the results, by step.
    SendChecked {
        id: String,
        token: u64,
        reports: Vec<(String, Box<crate::outcome::Report>)>,
    },
    /// (A3 S7) A batch of an earlier conversation's thumbnails is made.
    Earlier(crate::earlier::Made),
    /// (#1848) A batch of the pictures of replies and steps is made.
    Pictures(crate::reply_pictures::Made),
    /// (G5a) A batch of a picture's or video's thumbnails is made, or a press that opens a file or
    /// folder ended.
    Generate(crate::generate::Made),
    /// (G5c) A Show files press on a model in the Models section ended.
    Library(crate::library::Made),
    /// (G4f) The pictures and videos block's reading or Show folder ended.
    Maker(crate::maker::Made),
    /// (W3-3) A swap of the model's load asks the app to close the idle engines of every
    /// conversation but `except`'s, and waits for the answer (one event, with a limit).
    CloseIdle { except: String, ack: Sender<()> },
    /// (#1848) The unload press asks the app which of `loads` another conversation than
    /// `except`'s is starting or replying with, and waits for the answer (with a limit).
    LoadsInUse {
        except: String,
        loads: Loads,
        ack: Sender<Option<String>>,
    },
}

/// The longest the unload press waits for the app's loop to say whether a load is in use.
const IN_USE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// A started engine, its session open and safe.
pub struct Started {
    pub engine: Arc<Engine>,
    pub opened: Opened,
    /// The updates a load replayed (the session's history as the engine keeps it), in order.
    pub replayed: Vec<serde_json::Value>,
    /// How it was opened: `new`, `resume` or `load`.
    pub how: &'static str,
    /// The route's cost figures are real ones.
    pub show_cost: bool,
    /// What the local route got ready for this engine (its model, identifier and context): a
    /// Send on the running engine checks that model is still loaded (SD1). None without a route.
    pub prepared: Option<Prepared>,
}

/// Why a start ended without an engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotStarted {
    /// A refusal, for the turn's failure line.
    Refused(Failure),
    /// The user pressed Stop.
    Stopped,
}

/// The variables of this process, as the engine's block may copy them (the fixed Windows list
/// only, [`ChildEnv::build`]); tests pass a map.
pub type ParentEnv = Arc<dyn Fn(&str) -> Option<OsString> + Send + Sync>;

/// How the app starts engines: the engine, where it is installed, its own config folder, and
/// the local route with the machine it acts on.
pub struct Setup {
    pub spec: EngineSpec,
    /// The install folder; None when none is known yet ("Claude isn't installed").
    pub install: Option<PathBuf>,
    /// (#2015) How `install` was found (the setting file read, or the runtime folder): named in
    /// the log line of a start that fails on the engine's files. None: not known (tests).
    pub lookup: Option<crate::settings::Lookup>,
    /// The engine's own config folder (`<data>\engine\<id>`), never the user's.
    pub config_dir: PathBuf,
    /// Arguments after the spec's (the fake agent's scenario in tests).
    pub extra_args: Vec<String>,
    /// None: this process's variables ([`ChildEnv::from_process`]).
    pub parent: Option<ParentEnv>,
    pub limits: Limits,
    pub route: Arc<Mutex<LocalRoute>>,
    pub machine: Arc<dyn Machine + Send + Sync>,
    /// (C5) Project search: the tool server each engine is given, and the pause file. Its
    /// settings are read at every engine start (C4a), so a change needs no restart. None: search
    /// is never offered.
    pub search: Option<crate::search::Search>,
    /// The Workbench's own settings file (`<data>\workbench.toml`), where the engine's context
    /// settings are ([`crate::context`], plan C1); read at every start. None: the defaults.
    pub settings: Option<PathBuf>,
}

impl Setup {
    fn env(
        &self,
        p: &Prepared,
        route: &crate::route_local::LocalSpec,
    ) -> Result<ChildEnv, Failure> {
        let config = Some(self.config_dir.clone());
        let built = match &self.parent {
            Some(parent) => {
                let parent = parent.clone();
                ChildEnv::build(&self.spec, config, p.auth(), move |n| parent(n))
            }
            None => ChildEnv::from_process(&self.spec, config, p.auth()),
        };
        let mut env = built.map_err(|e| {
            log::warn!("workbench: the engine's variables: {e}");
            Failure::NotInstalled
        })?;
        p.apply(route, &mut env).map_err(|e| {
            log::warn!("workbench: the route's variables: {e}");
            Failure::NotInstalled
        })?;
        // The context settings (plan C1): the file is read now, so a change takes effect on the
        // next conversation. A refusal leaves the block as it was; it never stops the engine.
        let context = ContextSettings::load(self.settings.as_deref(), &self.spec.id);
        if let Err(e) = context.apply(&mut env, Some(p)) {
            log::warn!("workbench: the context variables: {e}");
        }
        Ok(env)
    }

    /// (W3-4b) The environment of a key start: the key only as the engine's key variable (and
    /// the engine's own option that keeps it from the commands it runs), the context settings
    /// that apply with a key. The key is moved in and lives only in the returned block, which
    /// is dropped (zeroed) when the engine has been spawned. A refusal logs no value.
    fn key_env(&self, key: Secret) -> Result<ChildEnv, Failure> {
        let config = Some(self.config_dir.clone());
        let built = match &self.parent {
            Some(parent) => {
                let parent = parent.clone();
                ChildEnv::build(&self.spec, config, Auth::ApiKey(key), move |n| parent(n))
            }
            None => ChildEnv::from_process(&self.spec, config, Auth::ApiKey(key)),
        };
        let mut env = built.map_err(|e| {
            log::warn!("workbench: the engine's variables: {e}");
            Failure::NotInstalled
        })?;
        let context = ContextSettings::load(self.settings.as_deref(), &self.spec.id);
        if let Err(e) = context.apply(&mut env, None) {
            log::warn!("workbench: the context variables: {e}");
        }
        Ok(env)
    }

    /// The route's lock, whoever panicked while holding it.
    pub fn route(&self) -> std::sync::MutexGuard<'_, LocalRoute> {
        self.route.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// What one start needs.
pub struct StartJob {
    pub id: String,
    pub gen: u64,
    pub folder: PathBuf,
    /// The conversation's session from before: resumed (or loaded) instead of a new one.
    pub session: Option<String>,
    /// The `gpu.reserved` fact as last told.
    pub reserved: bool,
    pub stop: Arc<AtomicBool>,
    /// (W3-3) The memory the conversation asks for (its own choice, kept on its entry).
    pub memory: Memory,
    /// (A3 S2b) The local route's warm-up: the start waits for it ([`Warm::for_turn`]) instead
    /// of preparing the route itself, so Send uses what the page's warm-up got ready.
    pub warm: Option<Warm>,
    /// (W3-4b) The conversation runs with the user's own key: [`start_key`], not [`start`].
    pub key: bool,
    /// (G2a) The role the conversation began with (its index entry's): the start walks only the
    /// models that serve it. None is the first role.
    pub role: Option<String>,
    /// (#1848) What the user's press on this turn's card may unload before the start. None for
    /// every start without that press.
    pub unload: Option<Loads>,
}

/// Starts conversation `job.id`'s engine on a thread of its own; everything comes back on `tx`.
pub fn start(setup: Arc<Setup>, job: StartJob, tx: Sender<Input>) {
    let (id, gen) = (job.id.clone(), job.gen);
    if job.key {
        // A key job given no key never starts on this PC's route.
        let _ = tx.send(Input::Started {
            id,
            gen,
            result: Err(NotStarted::Refused(Failure::NeedsKey)),
        });
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("workbench-start".into())
        .spawn({
            let tx = tx.clone();
            let id = id.clone();
            move || {
                // A panic must not leave the conversation starting for ever, nor a turn counted:
                // it ends as a refusal, like a thread that couldn't start.
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run(&setup, &job, &tx)
                }))
                .unwrap_or_else(|payload| {
                    eprintln!(
                        "hideout.workbench: a start panicked (conversation {id}): {}",
                        panic_message(&*payload)
                    );
                    Err(NotStarted::Refused(Failure::StartProblem))
                })
                .map(Box::new);
                let _ = tx.send(Input::Started { id, gen, result });
            }
        });
    if let Err(e) = spawned {
        log::warn!("workbench: couldn't start a thread: {e}");
        let _ = tx.send(Input::Started {
            id,
            gen,
            result: Err(NotStarted::Refused(Failure::StartProblem)),
        });
    }
}

/// (W3-4b) Starts conversation `job.id`'s engine with the user's own API key, on a thread of
/// its own; everything comes back on `tx`. `key` is moved into the engine's environment and
/// dropped (zeroed) right after the program is spawned; no copy is kept here, and a start that
/// ends early (Stop, a refusal, a panic) drops it where it stands. Never touches the local route
/// (no queue, no load, no GPU lock, no ownership record) and never reads Gaming mode: a key
/// start uses no graphics card.
pub fn start_key(setup: Arc<Setup>, job: StartJob, key: Secret, tx: Sender<Input>) {
    let (id, gen) = (job.id.clone(), job.gen);
    let spawned = std::thread::Builder::new()
        .name("workbench-start".into())
        .spawn({
            let tx = tx.clone();
            let id = id.clone();
            move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_key(&setup, &job, key, &tx)
                }))
                .unwrap_or_else(|payload| {
                    eprintln!(
                        "hideout.workbench: a key start panicked (conversation {id}): {}",
                        panic_message(&*payload)
                    );
                    Err(NotStarted::Refused(Failure::StartProblem))
                })
                .map(Box::new);
                let _ = tx.send(Input::Started { id, gen, result });
            }
        });
    if let Err(e) = spawned {
        // The closure, and the key in it, are dropped with the failed spawn.
        log::warn!("workbench: couldn't start a thread: {e}");
        let _ = tx.send(Input::Started {
            id,
            gen,
            result: Err(NotStarted::Refused(Failure::StartProblem)),
        });
    }
}

/// (SD1) Checks that the model of conversation `id`'s running engine is still loaded, and loads
/// it again under the same name and context if it isn't, on a thread of its own; the answer is
/// [`Input::Reloaded`]. The caller has counted a turn on the warm-up.
pub fn reload(
    warm: Warm,
    prepared: Prepared,
    id: String,
    gen: u64,
    stop: Arc<AtomicBool>,
    tx: Sender<Input>,
    // (W3-3) The conversation's Memory when its start was shorter than it asks: the message may
    // swap our smaller load for the larger one.
    upgrade: Option<Memory>,
) {
    let spawned = std::thread::Builder::new()
        .name("workbench-reload".into())
        .spawn({
            let (tx, id) = (tx.clone(), id.clone());
            move || {
                // A panic must not leave the turn counted and the conversation waiting for
                // ever: it ends as a refusal, like a thread that couldn't start.
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    warm.reload_for(
                        &prepared,
                        &stop,
                        &mut |step| {
                            let _ = tx.send(Input::Step {
                                id: id.clone(),
                                gen,
                                words: step_words(&step),
                            });
                        },
                        upgrade.map(|m| (id.as_str(), m)),
                        Some(id.as_str()),
                    )
                }))
                .unwrap_or_else(|payload| {
                    // The Workbench has no logger, so `log` lines are dropped: stderr is what
                    // reaches `hideout.workbench.log`, with Rust's own panic line before it.
                    eprintln!(
                        "hideout.workbench: the model check before a Send panicked \
                         (conversation {id}): {}",
                        panic_message(&*payload)
                    );
                    // The wake the check began has no end of its own now.
                    warm.reload_over();
                    Reload::Refused(NotPrepared::Refused(Failure::ReadyCheck))
                });
                // After the check, off the loop's thread: the route's own answer.
                let short = upgrade.and_then(|_| warm.long_failed_short(&prepared));
                let _ = tx.send(Input::Reloaded {
                    id,
                    gen,
                    result,
                    short,
                });
            }
        });
    if let Err(e) = spawned {
        log::warn!("workbench: couldn't start a thread: {e}");
        let _ = tx.send(Input::Reloaded {
            id,
            gen,
            result: Reload::Refused(NotPrepared::Refused(Failure::ReadyCheck)),
            short: None,
        });
    }
}

/// The longest panic message the log line carries.
pub const PANIC_MESSAGE_CHARS: usize = 300;

/// A character that could forge or hide a log line: a control character, the Unicode line and
/// paragraph separators, or a bidirectional control.
fn hides_a_line(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// A panic's payload as one short line for the log: its text when it is a `&str` or a `String`,
/// else "(no message)"; line breaks and control characters become spaces and it is cut to
/// [`PANIC_MESSAGE_CHARS`] characters. The check holds the load's facts and the server's list,
/// never a prompt, so no message text can reach it.
pub fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    let text = payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned());
    match text {
        Some(t) => {
            let one: String = t
                .chars()
                .map(|c| if hides_a_line(c) { ' ' } else { c })
                .take(PANIC_MESSAGE_CHARS)
                .collect();
            let one = one.trim();
            if one.is_empty() {
                "(no message)".to_string()
            } else {
                one.to_string()
            }
        }
        None => "(no message)".to_string(),
    }
}

fn stopped(stop: &AtomicBool) -> Result<(), NotStarted> {
    if stop.load(Ordering::SeqCst) {
        Err(NotStarted::Stopped)
    } else {
        Ok(())
    }
}

/// (#2015) The log line of an engine start that failed on the engine's files: the cause, the
/// folder looked in and where that folder came from (the settings file read, or the runtime
/// folder), and, in the cause, the file or pin that failed. One line, no secrets.
pub fn start_line(cause: &str, lookup: Option<&crate::settings::Lookup>) -> String {
    let looked = match lookup {
        Some(l) => l.describe(),
        None => "the folder looked in is not known".to_string(),
    };
    crate::diag::bounded_to(
        &format!("the engine didn't start: {cause}; {looked}"),
        crate::diag::START_LINE,
    )
}

/// (#2015) The start-up line that says where the engine is looked for. Bounded: an
/// `engine_install` value with line breaks or thousands of characters is still one line of at
/// most [`crate::diag::START_LINE`] characters, so it can't write many lines or fake others.
pub fn engine_line(lookup: &crate::settings::Lookup) -> String {
    crate::diag::bounded_to(
        &format!("engine: {}", lookup.describe()),
        crate::diag::START_LINE,
    )
}

/// Test's one check of the engine's files ([`crate::engines::engine_check`]): the card's case
/// and the cause for the log lines ("Test: ..."), or None when the engine matches its pins.
pub fn test_check(setup: &Setup) -> Option<(EngineFilesWhy, String)> {
    let saved = setup
        .lookup
        .as_ref()
        .is_some_and(|l| matches!(l.via, crate::settings::Via::Setting(_)));
    crate::engines::engine_check(&setup.spec, setup.install.as_deref(), saved)
        .map(|(why, cause)| (why, format!("Test: {cause}")))
}

/// (#2015) Test's stderr line for a failed check's `cause` (from [`test_check`]).
pub fn test_line_for(setup: &Setup, cause: &str) -> String {
    start_line(cause, setup.lookup.as_ref())
}

/// (#2015) The line Test logs when the engine isn't installed (None: it is).
pub fn test_line(setup: &Setup) -> Option<String> {
    test_check(setup).map(|(_, cause)| test_line_for(setup, &cause))
}

/// The line Test hands the hub's log when the engine isn't installed (None: it is): the
/// failed check, every place looked in and the variables seen ([`hub_line`]).
pub fn test_hub_line(setup: &Setup) -> Option<String> {
    test_check(setup).map(|(_, cause)| hub_line(&cause, setup))
}

/// The variables the engine lookup reads, as the app saw them: set or unset, never a value. PATH
/// only as its number of entries (it is not used to find the engine; the count shows whether
/// the app got a full environment). `HIDEOUT_PIPE` only as whose hub it names.
pub fn env_summary(var: &dyn Fn(&str) -> Option<OsString>) -> String {
    let set = |k: &str| var(k).is_some_and(|v| !v.is_empty());
    let path = var("PATH")
        .map(|p| {
            std::env::split_paths(&p)
                .filter(|e| !e.as_os_str().is_empty())
                .count()
        })
        .unwrap_or(0);
    let mut parts = vec![format!("PATH entries {path} (not used to find the engine)")];
    for k in [
        "LOCALAPPDATA",
        "HIDEOUT_HOME",
        "HIDEOUT_CONFIG_DIR",
        "FOXGLOVE_CONFIG_DIR",
    ] {
        parts.push(format!("{k} {}", if set(k) { "set" } else { "unset" }));
    }
    let pipe = match var("HIDEOUT_PIPE").map(|p| p.to_string_lossy().into_owned()) {
        Some(p) if p.is_empty() => "unset",
        Some(p) if crate::store::names_another_hub(&p) => "another hub's",
        Some(_) => "the user's hub",
        None => "unset",
    };
    parts.push(format!("HIDEOUT_PIPE {pipe}"));
    parts.join(", ")
}

impl Setup {
    /// The variables this setup's engines are built from: the test's map, else the process's.
    fn var(&self, k: &str) -> Option<OsString> {
        match &self.parent {
            Some(p) => p(k),
            None => std::env::var_os(k),
        }
    }
}

/// The line for `hideout.log` when the engine can't be used: the engine, the cause, every place
/// looked in with what each look found, and the variables seen ([`env_summary`]). One bounded
/// line ([`crate::diag::HUB_LINE`]); folder names, no prompt, no key, no variable's value. The
/// variables come before the places, so a cut at the end never drops them.
pub fn hub_line(cause: &str, setup: &Setup) -> String {
    let spec = &setup.spec;
    let places = match &setup.lookup {
        Some(l) => l.candidates(spec),
        None => match &setup.install {
            Some(f) => format!(
                "{}: {} (how it was chosen is not known)",
                f.display(),
                crate::settings::look(f, &spec.program).phrase()
            ),
            None => "no folder".into(),
        },
    };
    let env = env_summary(&|k| setup.var(k));
    crate::diag::hub_bounded(&format!(
        "engine {} {} ({}) can't be used: {cause}; env: {env}; looked for it in: {places}",
        spec.id, spec.version, spec.program
    ))
}

/// (#2015) The install folder, after the quick look at it. A refusal keeps its cause: the log
/// line names the folder and its source, the hub's log gets [`hub_line`], and the failure says
/// which check failed (not set up, the saved folder gone, or access denied).
fn quick_look(setup: &Setup, tx: &Sender<Input>) -> Result<PathBuf, NotStarted> {
    let no = |why: EngineFilesWhy, cause: String| {
        eprintln!("{}", start_line(&cause, setup.lookup.as_ref()));
        let _ = tx.send(Input::HubLog(hub_line(&cause, setup)));
        NotStarted::Refused(Failure::EngineFiles(why))
    };
    let Some(install) = setup.install.clone() else {
        return Err(no(
            EngineFilesWhy::NoFolder,
            "no folder to look for the engine in".into(),
        ));
    };
    if setup.spec.files.is_empty() {
        return Err(no(
            EngineFilesWhy::NotPinned,
            "this build has no list of the engine's files".into(),
        ));
    }
    let found = crate::settings::look(&install, &setup.spec.program);
    if found != crate::settings::Found::There {
        // The folder saved in `engine_install` is the user's (or On-call's) choice: it moved or
        // went. Any other folder is Hideout's default place, where nothing was set up.
        let saved = setup
            .lookup
            .as_ref()
            .is_some_and(|l| matches!(l.via, crate::settings::Via::Setting(_)));
        let why = match found {
            crate::settings::Found::Denied => EngineFilesWhy::Blocked,
            _ if saved => EngineFilesWhy::SavedGone,
            _ => EngineFilesWhy::NoProgram,
        };
        return Err(no(
            why,
            format!(
                "the program {} at {}: {}",
                setup.spec.program,
                install.display(),
                found.phrase()
            ),
        ));
    }
    Ok(install)
}

fn run(setup: &Setup, job: &StartJob, tx: &Sender<Input>) -> Result<Started, NotStarted> {
    let refused = NotStarted::Refused;
    // An engine that isn't there loads no model for nothing.
    // A quick look before the route loads a model for minutes: an engine with no pins, or no
    // program where the setting points, can't start (review 1764 S2). The full check of every
    // pinned file still runs in `Engine::start`.
    let install = quick_look(setup, tx)?;
    stopped(&job.stop)?;
    // (#1848) Only the user's press sets this: the other program's models go first, then the
    // ordinary start.
    if let Some(named) = &job.unload {
        let mut on_step = |step: Step| {
            let _ = tx.send(Input::Step {
                id: job.id.clone(),
                gen: job.gen,
                words: step_words(&step),
            });
        };
        // Asked of the app's loop just before each unload. No answer counts as in use.
        let in_use = |loads: &[(String, String)]| {
            let (ack, answer) = std::sync::mpsc::channel();
            let asked = tx.send(Input::LoadsInUse {
                except: job.id.clone(),
                loads: loads.to_vec(),
                ack,
            });
            match asked.ok().map(|()| answer.recv_timeout(IN_USE_WAIT)) {
                Some(Ok(model)) => model,
                _ => loads.first().map(|(m, _)| m.clone()),
            }
        };
        let unloaded = match &job.warm {
            Some(warm) => {
                warm.unload_others(named, warm.turn_limit(), &job.stop, &mut on_step, &in_use)
            }
            None => setup.route().unload_others(
                &*setup.machine,
                named,
                job.reserved,
                &job.stop,
                &mut on_step,
                &in_use,
            ),
        };
        unloaded.map_err(|e| match e {
            NotPrepared::Refused(f) => refused(f),
            NotPrepared::Stopped => NotStarted::Stopped,
        })?;
    }
    let (prepared, route_spec, _idle_s) = if let Some(warm) = &job.warm {
        // (SD3) A model that isn't ready is a wake: said once before the wait, so a first Send
        // never shows "Starting Claude…" for a minute. Gaming mode and the reservation win.
        if matches!(
            warm.warmth(),
            Warmth::Cold | Warmth::Starting | Warmth::Failed(_)
        ) && !warm.held_now()
        {
            let _ = tx.send(Input::Step {
                id: job.id.clone(),
                gen: job.gen,
                words: crate::route_local::warm::words::WAKING.into(),
            });
        }
        // (A3 S2b) On this thread, never the app's loop: the hub's answers arrive there.
        // (W3-3) A load smaller than this conversation asks for may be swapped, and says so as
        // a wake.
        let p = warm.for_turn_for(
            warm.turn_limit(),
            Some(&job.id),
            job.memory,
            &job.stop,
            &mut |step| {
                let _ = tx.send(Input::Step {
                    id: job.id.clone(),
                    gen: job.gen,
                    words: step_words(&step),
                });
            },
            job.role.as_deref(),
        );
        (p, setup.route().spec.clone(), warm.idle_s())
    } else {
        let mut route = setup.route();
        let p = route.prepare_role(
            &*setup.machine,
            job.reserved,
            &job.stop,
            &mut |step| {
                let _ = tx.send(Input::Step {
                    id: job.id.clone(),
                    gen: job.gen,
                    words: step_words(&step),
                });
            },
            job.memory,
            None,
            job.role.as_deref(),
            None,
        );
        (p, route.spec.clone(), route.idle_s())
    };
    let prepared = prepared.map_err(|e| match e {
        NotPrepared::Refused(f) => refused(f),
        NotPrepared::Stopped => NotStarted::Stopped,
    })?;
    // Gaming mode may have begun while the model loaded (a load takes minutes): the model is not
    // used. The start fails with Gaming's words, and what it loaded is unloaded as any failed
    // start's is.
    if setup.machine.gaming() {
        return Err(refused(Failure::Gaming));
    }
    let _ = tx.send(Input::Prepared {
        id: job.id.clone(),
        gen: job.gen,
        note: prepared.note.clone(),
        short: prepared.short.as_ref().map(short_words),
        model: prepared.model.clone(),
    });
    stopped(&job.stop)?;
    // (C5) The pause file says what is true now, just before a tool that reads it starts.
    if let Some(search) = &setup.search {
        search.rewrite_pause(setup.machine.gaming(), job.reserved);
    }
    let env = setup.env(&prepared, &route_spec).map_err(refused)?;
    open(setup, job, install, env, Some(prepared), tx)
}

/// (W3-4b) [`run`] for a key start: the install check, the environment, the engine.
fn run_key(
    setup: &Setup,
    job: &StartJob,
    key: Secret,
    tx: &Sender<Input>,
) -> Result<Started, NotStarted> {
    let refused = NotStarted::Refused;
    let install = quick_look(setup, tx)?;
    stopped(&job.stop)?;
    let env = setup.key_env(key).map_err(refused)?;
    // A Stop pressed while the block was built: nothing starts, and the block is dropped.
    stopped(&job.stop)?;
    open(setup, job, install, env, None, tx)
}

/// Starts the engine with `env` and opens the conversation's session (the tail both routes
/// share). `env` is consumed by [`Engine::start`], which drops it right after the spawn.
fn open(
    setup: &Setup,
    job: &StartJob,
    install: PathBuf,
    env: ChildEnv,
    prepared: Option<Prepared>,
    tx: &Sender<Input>,
) -> Result<Started, NotStarted> {
    let refused = NotStarted::Refused;
    let (ev_tx, ev_rx) = mpsc::channel();
    let engine = Engine::start(
        StartSpec {
            spec: &setup.spec,
            install,
            extra_args: setup.extra_args.clone(),
            env,
            cwd: job.folder.clone(),
            limits: setup.limits,
            client_name: "Hideout Workbench".into(),
            client_version: env!("CARGO_PKG_VERSION").into(),
            mcp_servers: setup
                .search
                .as_ref()
                .and_then(|s| s.server_for(&job.folder))
                .into_iter()
                .collect(),
        },
        ev_tx,
    )
    .map_err(|e| {
        eprintln!("{}", start_line(&e.to_string(), setup.lookup.as_ref()));
        // Only a refusal on the engine's files or its start goes to the hub's log, never an
        // engine's answer (which could carry text).
        if !matches!(e, hideout_acp::StartError::Call(_)) {
            let _ = tx.send(Input::HubLog(hub_line(&e.to_string(), setup)));
        }
        refused(e.failure())
    })?;
    let engine = Arc::new(engine);
    // Stop pressed while the engine started: it goes (dropped here, off the page's thread).
    stopped(&job.stop)?;
    let (opened, how) = match &job.session {
        Some(s) => {
            let o = engine.resume(s, &job.folder).map_err(refused)?;
            let how = if o.replayed { "load" } else { "resume" };
            (o, how)
        }
        None => (
            engine
                .new_session(&job.folder)
                .map_err(|e| refused(e.failure()))?,
            "new",
        ),
    };
    // What came while opening: a load's replay came before its answer, so it is all here
    // now. Those updates are in the transcript already; the rest goes on, in order.
    let mut replayed = Vec::new();
    while let Ok(ev) = ev_rx.try_recv() {
        if let (true, EngineEvent::Update { update, .. }) = (opened.replayed, &ev) {
            replayed.push(update.clone());
            continue;
        }
        let _ = tx.send(Input::Engine {
            id: job.id.clone(),
            gen: job.gen,
            ev,
        });
    }
    forward(job.id.clone(), job.gen, ev_rx, tx.clone());
    let show_cost = engine.route().is_some_and(|r| r.cost);
    Ok(Started {
        engine,
        opened,
        replayed,
        how,
        show_cost,
        prepared,
    })
}

/// Hands the engine's events on as they come, until its connection ends (`Ended` is the
/// last). One blocking receive per event.
fn forward(id: String, gen: u64, rx: mpsc::Receiver<EngineEvent>, tx: Sender<Input>) {
    let spawned = std::thread::Builder::new()
        .name("workbench-events".into())
        .spawn(move || {
            for ev in rx {
                let last = matches!(ev, EngineEvent::Ended);
                if tx
                    .send(Input::Engine {
                        id: id.clone(),
                        gen,
                        ev,
                    })
                    .is_err()
                    || last
                {
                    break;
                }
            }
        });
    if let Err(e) = spawned {
        log::warn!("workbench: couldn't start the events thread: {e}");
    }
}

/// Runs `work` on a thread of its own (closing an engine, unloading, Test): the page's thread
/// never waits on an engine or the model server.
pub fn background(name: &str, work: impl FnOnce() + Send + 'static) -> bool {
    match std::thread::Builder::new().name(name.into()).spawn(work) {
        Ok(_) => true,
        Err(e) => {
            log::warn!("workbench: couldn't start {name}: {e}");
            false
        }
    }
}
