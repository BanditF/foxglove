//! One live engine: its process in its own Job Object, and an ACP v1 client connection over the
//! process's pipes (plan §2.3). The API is blocking and thread-safe so the Workbench app (a
//! plain module process) can drive it from its own loop; the connection runs on one thread of
//! its own, driven by `futures`' executor (the ACP crate is runtime-neutral).
//!
//! Everything the engine sends arrives as [`EngineEvent`]s on the channel given at start, as
//! wire JSON (the transcript stores it as received; [`crate::model`] reads it). A permission
//! request is held until [`Engine::answer`]; a cancel answers every held one `cancelled`, as
//! ACP requires.
//!
//! The client advertises no file system, no terminal and no sign-in capability: the engine
//! runs its own tools, and an auth-required answer becomes the "paste your API key" refusal.

use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use agent_client_protocol::ByteStreams;
use futures::channel::mpsc as fmpsc;
use serde_json::{json, Value};

use crate::conn::{Cmd, Conn, Method, ModeState, Shared};
use crate::engine::{EngineProblem, EngineSpec};
use crate::env::{mask_secrets, ChildEnv};
use crate::install::VerifiedInstall;
use crate::model::{Answer, EngineFilesWhy, Failure, Modes, TurnEnd, NOT_FOUND};
use crate::pipes::{read_capped_line, CappedLines, LINE_LIMIT, STDERR_LINE};
use crate::sink::Sink;

/// Something the engine sent, or the end of it.
#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    /// A `session/update`: its `update` object as received.
    Update { session: String, update: Value },
    /// A `session/request_permission`, held as `ticket` until [`Engine::answer`].
    Permission {
        session: String,
        ticket: u64,
        params: Value,
    },
    /// A prompt finished.
    TurnEnded { session: String, end: TurnEnd },
    /// A held permission request passed its deadline and was answered `cancelled`.
    PermissionExpired { session: String, ticket: u64 },
    /// The engine moved a session out of its safe mode (or the user's pick) by itself. The
    /// session gets no prompt until [`Engine::reapply_safe`] or [`Engine::set_mode`] succeeds.
    ModeLeft { session: String, mode: String },
    /// The engine moved a session to a model its route doesn't offer, by itself (a `/model`
    /// command, say). The session gets no prompt until [`Engine::set_model`] succeeds.
    ModelLeft { session: String, model: String },
    /// A line the engine wrote to stderr, key-shaped words masked.
    Stderr(String),
    /// The connection ended (the engine exited, closed its pipes, or broke the protocol, for
    /// one with an overlong line); the engine's job is ended before this comes.
    Ended,
}

/// A JSON-RPC error answer, or the connection gone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallError {
    Rpc {
        code: i64,
        message: String,
    },
    /// No answer within the limit.
    Timeout,
    /// The engine is gone.
    Closed,
    /// The session is not in its safe mode (the engine refused `session/set_mode`, or it was
    /// never set): no prompt goes to it.
    ModeNotSet,
    /// The session's model is not one its route serves (the engine lists no model on a route
    /// with a rule, offers none the route serves, refused the pin or didn't confirm it, or the
    /// pick is not offered on this route): no prompt goes to it.
    ModelNotSet,
}

impl CallError {
    /// The refusal this error means.
    pub fn failure(&self) -> Failure {
        match self {
            CallError::Rpc { code, message } => Failure::classify(*code, message),
            CallError::Timeout | CallError::Closed => Failure::EngineStopped,
            CallError::ModeNotSet => Failure::ModeNotSet,
            CallError::ModelNotSet => Failure::ModelNotSet,
        }
    }
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallError::Rpc { code, message } => write!(f, "engine error {code}: {message}"),
            CallError::Timeout => f.write_str("the engine did not answer in time"),
            CallError::Closed => f.write_str("the engine is gone"),
            CallError::ModeNotSet => f.write_str("the session is not in its safe mode"),
            CallError::ModelNotSet => {
                f.write_str("the session's model is not one its route serves")
            }
        }
    }
}

impl std::error::Error for CallError {}

/// Why a start failed.
#[derive(Debug)]
pub enum StartError {
    Engine(EngineProblem),
    Io(std::io::Error),
    Call(CallError),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartError::Engine(e) => e.fmt(f),
            StartError::Io(e) => write!(f, "starting the engine: {e}"),
            StartError::Call(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for StartError {}

impl StartError {
    pub fn failure(&self) -> Failure {
        match self {
            // (#2015) The check that failed is kept, not folded into "not installed".
            StartError::Engine(e) => Failure::EngineFiles(match e {
                EngineProblem::NotInstalled => EngineFilesWhy::NoProgram,
                EngineProblem::NotPinned => EngineFilesWhy::NotPinned,
                EngineProblem::Damaged { path } => EngineFilesWhy::Changed { file: path.clone() },
                EngineProblem::Denied { .. } => EngineFilesWhy::Blocked,
                EngineProblem::Spec(_) => EngineFilesWhy::CantStart,
            }),
            // Windows said no to the program itself (access denied): what to do differs from a
            // program that ran and failed.
            StartError::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                Failure::EngineFiles(EngineFilesWhy::Blocked)
            }
            StartError::Io(_) => Failure::EngineFiles(EngineFilesWhy::CantStart),
            StartError::Call(c) => c.failure(),
        }
    }
}

/// What `initialize` said the engine can do.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineInfo {
    /// The `initialize` result as received.
    pub raw: Value,
    pub load: bool,
    pub resume: bool,
    pub close: bool,
    /// `sessionCapabilities.systemPrompt`: the engine takes appended instructions (the
    /// project notes go there).
    pub system_prompt: bool,
}

impl EngineInfo {
    fn read(raw: Value) -> EngineInfo {
        let caps = raw.get("agentCapabilities").cloned().unwrap_or(Value::Null);
        let has = |v: Option<&Value>| v.is_some_and(|x| !x.is_null() && x != &Value::Bool(false));
        EngineInfo {
            load: caps
                .get("loadSession")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            resume: has(caps.pointer("/sessionCapabilities/resume")),
            close: has(caps.pointer("/sessionCapabilities/close")),
            system_prompt: has(caps.pointer("/sessionCapabilities/systemPrompt")),
            raw,
        }
    }
}

/// A session the engine opened.
#[derive(Debug, Clone, PartialEq)]
pub struct Opened {
    pub session: String,
    /// The `session/new`, `session/resume` or `session/load` result as received.
    pub raw: Value,
    pub modes: Option<crate::model::Modes>,
    /// The models this session may use on its route (the engine's list, filtered by the
    /// route's rule), current one set; None when the engine lists none.
    pub models: Option<crate::model::Modes>,
    /// Opened by `session/load`: the updates it replayed came as events before this answer and
    /// are already in the transcript.
    pub replayed: bool,
}

/// Time and size limits of one engine.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// How long each request may take before it counts as no answer.
    pub call: Duration,
    /// The longest stdout line (one message); a longer one ends the engine.
    pub line: usize,
    /// How long a permission card waits for the user before it is answered `cancelled`.
    pub permission: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            call: Duration::from_secs(120),
            line: LINE_LIMIT,
            permission: Duration::from_secs(30 * 60),
        }
    }
}

/// How to start one engine.
pub struct StartSpec<'a> {
    pub spec: &'a EngineSpec,
    /// The install folder (absolute). [`Engine::start`] verifies it against the spec's pins
    /// and holds it until the engine ends; there is no way to start an unverified program.
    pub install: PathBuf,
    /// Extra arguments after the spec's (the fake agent's scenario path in tests).
    pub extra_args: Vec<String>,
    /// From [`ChildEnv::build`], which requires the engine's own config folder.
    pub env: ChildEnv,
    /// The engine's working folder (the conversation's folder).
    pub cwd: PathBuf,
    pub limits: Limits,
    pub client_name: String,
    pub client_version: String,
    /// (C5) Tool servers every session of this engine gets in its `mcpServers`, `{folder}` in
    /// an argument filled with the session's folder. Empty: none, as before.
    pub mcp_servers: Vec<crate::mcp::McpServer>,
}

/// One running engine. Dropping it ends the engine and everything it started.
/// A card taken for the user's answer ([`Engine::take`]): no deadline or cancel can answer it
/// any more.
pub struct TakenCard(Box<crate::conn::HeldCard>);

pub struct Engine {
    cmd: fmpsc::UnboundedSender<Cmd>,
    info: EngineInfo,
    limits: Limits,
    #[cfg(windows)]
    job: Arc<crate::job::EngineJob>,
    child: Child,
    pid: u32,
    threads: Vec<std::thread::JoinHandle<()>>,
    /// Ended by [`Engine::shutdown`]: the drop has nothing left to do.
    stopped: bool,
    shared: Arc<Shared>,
    /// The checked install, held open against change while the engine runs.
    install: VerifiedInstall,
    /// The spec's `[session_meta]` and `notes_files`, for every session the engine opens.
    open: OpenSpec,
    /// This start's route rule (the spec's `routes` entry for the auth's route), if any.
    route: Option<crate::engine::RouteSpec>,
}

/// What every `session/new`, `session/load` and `session/resume` carries, from the spec.
#[derive(Debug, Clone, Default)]
struct OpenSpec {
    meta: serde_json::Map<String, Value>,
    notes_files: Vec<String>,
    mcp: Vec<crate::mcp::McpServer>,
}

/// The params of a `session/new`, `session/load` or `session/resume`: `base` plus the spec's
/// `_meta` and, if the engine takes appended instructions, the project notes.
///
/// What must hold (S5 probe, 2026-12-07): this is the one place session-opening params are
/// made, so every open carries the spec's `_meta` (for Claude Agent the SDK option
/// `settingSources = ["user"]` and `strictMcpConfig`: the engine's sessions load user settings
/// only, never a project's or a local `.claude`). The adapter's own `claude auth status` check is
/// not covered: it still runs in the project folder with every settings source loaded
/// (`review\workbench\security-review-1752.md`, probe P2). The notes are plain text, appended,
/// never a replacement prompt.
pub fn open_params(
    mut base: Value,
    meta: &serde_json::Map<String, Value>,
    notes: Option<&crate::notes::Notes>,
    takes_system_prompt: bool,
) -> Value {
    if !meta.is_empty() {
        base["_meta"] = Value::Object(meta.clone());
    }
    match notes {
        Some(n) if takes_system_prompt => {
            base["systemPrompt"] = json!({
                "mode": "append",
                "content": [{
                    "type": "text",
                    "text": format!(
                        "Project notes ({}), as the project wrote them:\n\n{}",
                        n.file, n.text
                    )
                }]
            });
        }
        Some(n) => log::warn!(
            "acp: the engine takes no system prompt; project notes {} are not sent",
            n.file
        ),
        None => {}
    }
    base
}

fn stderr_lines(stderr: std::process::ChildStderr, ev: Sink) {
    let mut r = BufReader::new(stderr);
    let mut buf = Vec::new();
    while let Ok(true) = read_capped_line(&mut r, STDERR_LINE, &mut buf) {
        let line = String::from_utf8_lossy(&buf);
        let masked = mask_secrets(&crate::visible::one_line(line.trim_end()));
        log::debug!("acp engine: {masked}");
        let _ = ev.send(EngineEvent::Stderr(masked));
    }
}

impl Engine {
    /// Verifies the install, starts the engine in a new Job Object and runs `initialize`.
    /// Events go to `events`.
    pub fn start(
        start: StartSpec<'_>,
        events: mpsc::Sender<EngineEvent>,
    ) -> Result<Engine, StartError> {
        // The one choke point: nothing the engine sends reaches `events` but through the sink.
        let events = Sink::new(events);
        let install = start
            .spec
            .verify(&start.install)
            .map_err(StartError::Engine)?;
        let safe_mode = start.spec.safe_mode.clone().ok_or_else(|| {
            StartError::Engine(EngineProblem::Spec("the spec names no safe mode".into()))
        })?;
        let mut cmd = Command::new(install.program());
        crate::job::no_window(&mut cmd);
        cmd.args(&start.spec.args)
            .args(&start.extra_args)
            .current_dir(&start.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        start.env.apply(&mut cmd);
        let route = start
            .env
            .route()
            .and_then(|r| start.spec.routes.get(r))
            .cloned();
        drop(start.env);
        #[cfg(windows)]
        let job =
            Arc::new(crate::job::EngineJob::create(start.spec.memory_mib).map_err(StartError::Io)?);
        #[cfg(windows)]
        let mut child = job.spawn(cmd).map_err(StartError::Io)?;
        #[cfg(not(windows))]
        let mut child = cmd.spawn().map_err(StartError::Io)?;
        let pid = child.id();
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");

        let mut threads = Vec::new();
        let ev = events.clone();
        threads.push(
            std::thread::Builder::new()
                .name("acp-stderr".into())
                .spawn(move || stderr_lines(stderr, ev))
                .map_err(StartError::Io)?,
        );
        let limits = start.limits;
        let mut shared = Shared::new(safe_mode, limits.permission);
        shared.route = route.clone();
        let shared = Arc::new(shared);
        let (tx, rx) = fmpsc::unbounded::<Cmd>();
        let conn = Conn {
            transport: ByteStreams::new(
                blocking::Unblock::new(stdin),
                CappedLines::new(blocking::Unblock::new(stdout), limits.line),
            ),
            rx,
            tx: tx.clone(),
            events: events.clone(),
            shared: shared.clone(),
        };
        #[cfg(windows)]
        let conn_job = job.clone();
        threads.push(
            std::thread::Builder::new()
                .name("acp-client".into())
                .spawn(move || {
                    crate::conn::run(conn);
                    // However it ended (exit, EOF, a broken protocol), the engine ends too.
                    #[cfg(windows)]
                    conn_job.kill();
                    let _ = events.send(EngineEvent::Ended);
                })
                .map_err(StartError::Io)?,
        );

        let mut engine = Engine {
            cmd: tx,
            info: EngineInfo::read(Value::Null),
            limits,
            #[cfg(windows)]
            job,
            child,
            pid,
            threads,
            stopped: false,
            shared,
            install,
            open: OpenSpec {
                meta: start.spec.session_meta.clone(),
                notes_files: start.spec.notes_files.clone(),
                mcp: start.mcp_servers.clone(),
            },
            route,
        };
        let init = json!({
            "protocolVersion": 1,
            "clientCapabilities": {
                "fs": {"readTextFile": false, "writeTextFile": false},
                "terminal": false
            },
            "clientInfo": {"name": start.client_name, "version": start.client_version}
        });
        let raw = engine
            .call(Method::Initialize, init)
            .map_err(StartError::Call)?;
        engine.info = EngineInfo::read(raw);
        Ok(engine)
    }

    pub fn info(&self) -> &EngineInfo {
        &self.info
    }

    /// This start's route rule: which models it offers and whether cost figures are shown.
    /// None: every model, no cost.
    pub fn route(&self) -> Option<&crate::engine::RouteSpec> {
        self.route.as_ref()
    }

    /// The engine process's id (for logs and the stop-by-pid rule).
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// The held install the engine runs from.
    pub fn install(&self) -> &VerifiedInstall {
        &self.install
    }

    fn enqueue(
        &self,
        method: Method,
        params: Value,
    ) -> Result<mpsc::Receiver<Result<Value, CallError>>, CallError> {
        let (reply, answer) = mpsc::channel();
        self.cmd
            .unbounded_send(Cmd::Call {
                method,
                params,
                reply,
            })
            .map_err(|_| CallError::Closed)?;
        Ok(answer)
    }

    fn wait(&self, answer: mpsc::Receiver<Result<Value, CallError>>) -> Result<Value, CallError> {
        match answer.recv_timeout(self.limits.call) {
            Ok(r) => r,
            Err(mpsc::RecvTimeoutError::Timeout) => Err(CallError::Timeout),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(CallError::Closed),
        }
    }

    fn call(&self, method: Method, params: Value) -> Result<Value, CallError> {
        let answer = self.enqueue(method, params)?;
        self.wait(answer)
    }

    fn opened(raw: Value, session: Option<&str>, replayed: bool) -> Opened {
        Opened {
            session: raw
                .get("sessionId")
                .and_then(Value::as_str)
                .or(session)
                .unwrap_or_default()
                .to_string(),
            modes: Modes::from_session(&raw),
            models: Modes::models_of(&raw),
            raw,
            replayed,
        }
    }

    /// Records a session as just opened (unsafe), keeping the config option that carries its
    /// mode.
    fn track(&self, opened: &Opened) {
        // A route with a rule holds prompts until its model is set (pin_model); with no model
        // list to check, it holds them for good (fails closed).
        let st = self
            .shared
            .fresh(opened.modes.as_ref().and_then(|m| m.config_id.clone()));
        self.shared.sessions().insert(opened.session.clone(), st);
    }

    /// [`open_params`] with this engine's spec and `cwd`'s project notes.
    fn session_params(&self, mut base: Value, cwd: &Path) -> Value {
        let notes = crate::notes::read(cwd, &self.open.notes_files);
        base["mcpServers"] = crate::mcp::wire_all(&self.open.mcp, cwd);
        open_params(
            base,
            &self.open.meta,
            notes.as_ref(),
            self.info.system_prompt,
        )
    }

    /// `session/new` in `cwd`, with the start's MCP servers (none unless asked), the spec's `_meta` and the project
    /// notes (see [`open_params`]).
    /// Then the safe mode (see [`Engine::reapply_safe`]); a session the engine would not
    /// switch is [`CallError::ModeNotSet`] and never gets a prompt.
    pub fn new_session(&self, cwd: &Path) -> Result<Opened, CallError> {
        let params = self.session_params(json!({"cwd": cwd}), cwd);
        let raw = self.call(Method::NewSession, params)?;
        let mut opened = Engine::opened(raw, None, false);
        self.track(&opened);
        self.make_safe(&opened.session, opened.modes.as_mut())?;
        self.pin_model(&mut opened)?;
        Ok(opened)
    }

    /// A0 MUST (2026-12-07): each route offers only its own models. Right after the safe
    /// mode, the session's model is set to the route's pin (or, with a filter, kept when
    /// allowed, else the first allowed one), and `opened.models` lists only what the route
    /// allows. Until that succeeds the session gets no prompt ([`CallError::ModelNotSet`]).
    /// A route with a rule and an engine that lists no models is refused too: nothing could
    /// be checked. The route's `model_name` says which field names the models it shows.
    fn pin_model(&self, opened: &mut Opened) -> Result<(), CallError> {
        let Some(rule) = self.route.as_ref() else {
            return Ok(());
        };
        let Some(models) = opened.models.as_mut() else {
            if rule.has_rule() {
                log::warn!("acp: the engine lists no models; this route needs one of its own");
                return Err(CallError::ModelNotSet);
            }
            return Ok(());
        };
        let ids = models.available.iter().map(|(id, _)| id.as_str());
        let target = rule.target(&models.current, ids).map_err(|_| {
            log::warn!("acp: the engine offers no model this route serves");
            CallError::ModelNotSet
        })?;
        if let Some(id) = target {
            self.send_model(&opened.session, models.config_id.as_deref(), &id)?;
            models.current = id;
        }
        *models = models.only(rule);
        if let Some(opts) = opened.raw.get("configOptions") {
            models.named_for(rule, opts);
        }
        if let Some(st) = self.shared.sessions().get_mut(&opened.session) {
            st.model_ok = true;
        }
        Ok(())
    }

    /// Sets the session's model config option to `id` and checks the answer lists it as
    /// current. An answer without the model option (ACP v1 always sends them) is not a
    /// confirmation.
    fn send_model(
        &self,
        session: &str,
        config_id: Option<&str>,
        id: &str,
    ) -> Result<(), CallError> {
        let cfg = config_id.ok_or(CallError::ModelNotSet)?;
        let r = self.call(
            Method::SetConfigOption,
            json!({"sessionId": session, "configId": cfg, "value": id}),
        );
        let now = r
            .as_ref()
            .ok()
            .and_then(Modes::models_of)
            .map(|m| m.current);
        match (r, now) {
            (Ok(_), Some(cur)) if cur == id => Ok(()),
            (r, now) => {
                log::warn!(
                    "acp: the engine refused model {id:?}: {:?} {now:?}",
                    r.err()
                );
                Err(CallError::ModelNotSet)
            }
        }
    }

    /// The user picked model `id`, or the app sets the session's model again after
    /// [`EngineEvent::ModelLeft`]. Refused ([`CallError::ModelNotSet`]) when the session's
    /// route doesn't offer it; the session's model stays as it was when the engine refuses.
    /// Once the engine confirms it, the session may get prompts again.
    pub fn set_model(&self, session: &str, config_id: &str, id: &str) -> Result<(), CallError> {
        if self.route.as_ref().is_some_and(|r| !r.allows(id)) {
            return Err(CallError::ModelNotSet);
        }
        self.send_model(session, Some(config_id), id)?;
        if let Some(st) = self.shared.sessions().get_mut(session) {
            st.model_ok = true;
        }
        Ok(())
    }

    /// Sends a mode change the way the session's modes came (config option, else the legacy
    /// `session/set_mode`). An answer that lists the mode option with another current value
    /// counts as refused.
    fn send_mode(
        &self,
        session: &str,
        config_id: Option<&str>,
        id: &str,
    ) -> Result<Value, CallError> {
        let r = match config_id {
            Some(cfg) => self.call(
                Method::SetConfigOption,
                json!({"sessionId": session, "configId": cfg, "value": id}),
            )?,
            None => self.call(Method::SetMode, json!({"sessionId": session, "modeId": id}))?,
        };
        let now = r
            .get("configOptions")
            .and_then(Modes::from_config_options)
            .map(|m| m.current);
        match now {
            Some(cur) if cur != id => Err(CallError::Rpc {
                code: -32603,
                message: format!("the engine stayed in mode {cur:?}"),
            }),
            _ => Ok(r),
        }
    }

    /// Changes `session` to `target` and records the outcome: `done` is the state on success.
    /// Fails if the engine refused, or if the session's state moved while the change was in
    /// flight; on failure the state is `on_fail`.
    fn switch(
        &self,
        session: &str,
        target: &str,
        done: ModeState,
        on_fail: impl FnOnce(&ModeState) -> ModeState,
    ) -> Result<Value, CallError> {
        let (config_id, before) = {
            let fresh = self.shared.fresh(None);
            let mut all = self.shared.sessions();
            let st = all.entry(session.to_string()).or_insert(fresh);
            let before = std::mem::replace(&mut st.mode, ModeState::Switching(target.into()));
            (st.config_id.clone(), before)
        };
        let r = self.send_mode(session, config_id.as_deref(), target);
        let mut all = self.shared.sessions();
        let Some(st) = all.get_mut(session) else {
            return Err(CallError::ModeNotSet);
        };
        let still = st.mode == ModeState::Switching(target.into());
        match r {
            Ok(v) if still => {
                st.mode = done;
                Ok(v)
            }
            Ok(_) => Err(CallError::ModeNotSet),
            Err(e) => {
                if still {
                    st.mode = on_fail(&before);
                }
                Err(e)
            }
        }
    }

    /// Safety (A0, 2026-12-07): Claude Agent starts every session, a resumed or loaded one
    /// included, in mode "auto", where the model edits and deletes files with no permission
    /// request. So right after a session opens, and before any prompt may go to it, the client
    /// sets the spec's `safe_mode` ("default": ask before acting) and waits for the engine's
    /// OK. Until then [`Engine::prompt`] refuses the session.
    fn make_safe(&self, session: &str, modes: Option<&mut Modes>) -> Result<(), CallError> {
        let safe = self.shared.safe_mode.clone();
        match self.switch(session, &safe, ModeState::Safe, |_| ModeState::Unsafe) {
            Ok(_) => {
                if let Some(m) = modes {
                    m.current = safe;
                }
                Ok(())
            }
            Err(e) => {
                log::warn!("acp: the engine refused mode {safe:?}: {e}");
                Err(CallError::ModeNotSet)
            }
        }
    }

    /// Sets the safe mode again, for a session after [`EngineEvent::ModeLeft`] or a
    /// [`CallError::ModeNotSet`].
    pub fn reapply_safe(&self, session: &str) -> Result<(), CallError> {
        self.make_safe(session, None)
    }

    /// Whether prompts may go to `session` (in its safe mode, or the mode the user picked).
    pub fn is_safe(&self, session: &str) -> bool {
        self.shared
            .sessions()
            .get(session)
            .is_some_and(|s| s.mode.may_prompt())
    }

    /// Picks an existing session up: `session/resume` when offered (no replay); when it isn't
    /// offered or the engine refuses it, `session/load` (replays as events first, before its
    /// answer); else [`Failure::ResumeRefused`]. Both carry the spec's `_meta` and the project
    /// notes, as `session/new` does.
    pub fn resume(&self, session: &str, cwd: &Path) -> Result<Opened, Failure> {
        if self.info.resume {
            match self.open_existing(Method::ResumeSession, false, session, cwd) {
                Err(Failure::ResumeRefused) if self.info.load => {
                    log::info!("acp: the engine refused to resume; loading the session instead");
                }
                r => return r,
            }
        }
        if self.info.load {
            return self.open_existing(Method::LoadSession, true, session, cwd);
        }
        Err(Failure::ResumeRefused)
    }

    fn open_existing(
        &self,
        method: Method,
        replayed: bool,
        session: &str,
        cwd: &Path,
    ) -> Result<Opened, Failure> {
        let params = self.session_params(json!({"sessionId": session, "cwd": cwd}), cwd);
        // Marked unsafe and the resume queued under one lock: a prompt checked before this
        // is on the wire before the resume, one checked after is refused.
        let answer = {
            let fresh = self.shared.fresh(None);
            let model_free = self.shared.model_free();
            let mut all = self.shared.sessions();
            let st = all.entry(session.to_string()).or_insert(fresh);
            // A resume holds prompts until the mode and, on a route with a rule, the model are
            // set again (a resume that fails or times out leaves it so).
            st.mode = ModeState::Unsafe;
            st.model_ok = model_free;
            self.enqueue(method, params).map_err(|e| e.failure())?
        };
        match self.wait(answer) {
            Ok(raw) => {
                let mut opened = Engine::opened(raw, Some(session), replayed);
                self.track(&opened);
                self.make_safe(session, opened.modes.as_mut())
                    .map_err(|e| e.failure())?;
                self.pin_model(&mut opened).map_err(|e| e.failure())?;
                Ok(opened)
            }
            Err(CallError::Rpc { code, message }) => match Failure::classify(code, &message) {
                Failure::Other(_) => Err(Failure::ResumeRefused),
                f => Err(f),
            },
            Err(e) => Err(e.failure()),
        }
    }

    /// Sends a prompt. Returns at once; the end comes as [`EngineEvent::TurnEnded`].
    /// Refused with [`CallError::ModeNotSet`] for a session not in its safe mode or the user's
    /// pick. The check and the send happen under one lock (see [`Engine::resume`]).
    pub fn prompt(&self, session: &str, text: &str) -> Result<(), CallError> {
        let all = self.shared.sessions();
        match all.get(session) {
            Some(s) if s.may_prompt() => {}
            Some(s) if s.mode.may_prompt() => return Err(CallError::ModelNotSet),
            _ => return Err(CallError::ModeNotSet),
        }
        self.cmd
            .unbounded_send(Cmd::Prompt {
                session: session.to_string(),
                params: json!({
                    "sessionId": session,
                    "prompt": [{"type": "text", "text": text}]
                }),
            })
            .map_err(|_| CallError::Closed)
    }

    /// Answers a held permission request. An option id the request did not offer counts as
    /// `cancelled`. `Ok(false)`: the card was no longer held (its deadline passed, Stop or the
    /// engine's end answered it no), so this answer goes nowhere and nothing should record it.
    pub fn answer(&self, ticket: u64, answer: Answer) -> Result<bool, CallError> {
        match self.take(ticket) {
            Some(card) => self.answer_taken(card, answer).map(|()| true),
            None => Ok(false),
        }
    }

    /// Takes card `ticket` for the user's answer, so no deadline or cancel answers it first;
    /// None when it is no longer held. The app records the answer, then sends it with
    /// [`Engine::answer_taken`]; a taken card must always be answered (`cancelled` at least).
    pub fn take(&self, ticket: u64) -> Option<TakenCard> {
        self.shared
            .take_held(ticket)
            .map(|c| TakenCard(Box::new(c)))
    }

    /// Sends a taken card its answer.
    pub fn answer_taken(&self, card: TakenCard, answer: Answer) -> Result<(), CallError> {
        self.cmd
            .unbounded_send(Cmd::Answer {
                card: card.0,
                answer,
            })
            .map_err(|_| CallError::Closed)
    }

    /// Stop: `session/cancel`, and every held card of the session answered `cancelled`.
    pub fn cancel(&self, session: &str) -> Result<(), CallError> {
        self.cmd
            .unbounded_send(Cmd::Cancel {
                session: session.to_string(),
            })
            .map_err(|_| CallError::Closed)
    }

    /// The user picked mode `id` on the chip. Prompts wait while the change is in flight; a
    /// refused change leaves the session as it was.
    pub fn set_mode(&self, session: &str, id: &str) -> Result<Value, CallError> {
        let done = if id == self.shared.safe_mode {
            ModeState::Safe
        } else {
            ModeState::User(id.to_string())
        };
        self.switch(session, id, done, ModeState::clone)
    }

    /// `session/close` if the engine offers it. An unknown session (-32002) counts as closed.
    pub fn close_session(&self, session: &str) -> Result<(), CallError> {
        self.shared.sessions().remove(session);
        if !self.info.close {
            return Ok(());
        }
        match self.call(Method::CloseSession, json!({"sessionId": session})) {
            Ok(_) => Ok(()),
            Err(CallError::Rpc { code, .. }) if code == NOT_FOUND => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Whether the engine process has ended.
    pub fn exited(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }

    /// Ends the engine and every process it started (the Job Object), and waits for the
    /// connection's threads. True once the engine and every process of its job have ended
    /// (each bounded at 10 s): only then are the files they held free.
    pub fn shutdown(mut self) -> bool {
        let ended = self.stop();
        self.stopped = true;
        ended
    }

    fn stop(&mut self) -> bool {
        if self.stopped {
            return true;
        }
        // Held cards are answered `cancelled` before the engine goes.
        let (done, wait) = mpsc::channel();
        if self.cmd.unbounded_send(Cmd::Shutdown { done }).is_ok() {
            let _ = wait.recv_timeout(Duration::from_secs(2));
        }
        self.cmd.close_channel();
        #[cfg(windows)]
        let ended = {
            self.job.kill();
            crate::job::wait_exit(&self.child, 10_000) && self.job.empty_within(10_000)
        };
        #[cfg(not(windows))]
        let ended = {
            let _ = self.child.kill();
            self.child.wait().is_ok()
        };
        if !ended {
            log::warn!("acp: engine {} did not end in time", self.pid);
            return false;
        }
        let _ = self.child.try_wait();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        true
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::Notes;

    #[test]
    fn open_params_carry_the_specs_meta_and_appended_notes() {
        let meta = crate::claude_agent().session_meta;
        let notes = Notes {
            file: "CLAUDE.md".into(),
            text: "plain".into(),
            cut: false,
        };
        let p = open_params(
            json!({"cwd": "C:/p", "mcpServers": []}),
            &meta,
            Some(&notes),
            true,
        );
        assert_eq!(
            p["_meta"]["claudeCode"]["options"]["settingSources"],
            json!(["user"])
        );
        assert_eq!(p["_meta"].as_object().unwrap().len(), 1);
        assert_eq!(p["systemPrompt"]["mode"], "append");
        assert_eq!(p["systemPrompt"]["content"][0]["type"], "text");
        assert!(p["systemPrompt"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .ends_with("plain"));
        // Not advertised: no system prompt; the settings sources still go.
        let p = open_params(json!({}), &meta, Some(&notes), false);
        assert!(p.get("systemPrompt").is_none());
        assert_eq!(
            p["_meta"]["claudeCode"]["options"]["settingSources"],
            json!(["user"])
        );
        // The typed ACP requests keep both fields.
        for base in [
            json!({"cwd": "C:/p", "mcpServers": []}),
            json!({"sessionId": "s", "cwd": "C:/p", "mcpServers": []}),
        ] {
            let p = open_params(base, &meta, Some(&notes), true);
            let back = if p.get("sessionId").is_some() {
                let r: agent_client_protocol::v1::schema::ResumeSessionRequest =
                    serde_json::from_value(p.clone()).unwrap();
                let l: agent_client_protocol::v1::schema::LoadSessionRequest =
                    serde_json::from_value(p.clone()).unwrap();
                assert_eq!(serde_json::to_value(&l).unwrap()["_meta"], p["_meta"]);
                serde_json::to_value(&r).unwrap()
            } else {
                let r: agent_client_protocol::v1::schema::NewSessionRequest =
                    serde_json::from_value(p.clone()).unwrap();
                serde_json::to_value(&r).unwrap()
            };
            assert_eq!(back["_meta"], p["_meta"]);
            assert_eq!(back["systemPrompt"], p["systemPrompt"]);
        }
    }

    #[test]
    fn a_start_failure_keeps_which_check_failed() {
        use EngineFilesWhy::*;
        let f = |e: StartError| e.failure();
        assert_eq!(
            f(StartError::Engine(EngineProblem::NotInstalled)),
            Failure::EngineFiles(NoProgram)
        );
        assert_eq!(
            f(StartError::Engine(EngineProblem::NotPinned)),
            Failure::EngineFiles(NotPinned)
        );
        assert_eq!(
            f(StartError::Engine(EngineProblem::Damaged {
                path: "claude.exe".into()
            })),
            Failure::EngineFiles(Changed {
                file: "claude.exe".into()
            })
        );
        assert_eq!(
            f(StartError::Engine(EngineProblem::Spec("x".into()))),
            Failure::EngineFiles(CantStart)
        );
        assert_eq!(
            f(StartError::Io(std::io::Error::other("no"))),
            Failure::EngineFiles(CantStart)
        );
        assert_eq!(
            f(StartError::Engine(EngineProblem::Denied {
                path: "claude.exe".into()
            })),
            Failure::EngineFiles(Blocked)
        );
        // Access denied is its own refusal: the next step is not "restart Hideout".
        assert_eq!(
            f(StartError::Io(std::io::Error::from(
                std::io::ErrorKind::PermissionDenied
            ))),
            Failure::EngineFiles(Blocked)
        );
        // Old transcripts hold the plain word; it still reads.
        let old: Failure = serde_json::from_str("\"NotInstalled\"").unwrap();
        assert_eq!(old, Failure::NotInstalled);
    }
}
