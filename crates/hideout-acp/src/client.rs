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

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::v1::schema as s;
use agent_client_protocol::{ByteStreams, Client, Responder, V1};
use futures::channel::mpsc as fmpsc;
use futures::{FutureExt, StreamExt};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};

use crate::engine::{EngineProblem, EngineSpec};
use crate::env::{mask_secrets, ChildEnv};
use crate::model::{Answer, Failure, TurnEnd, NOT_FOUND};

/// The longest stderr line kept; the rest is cut (an engine can write huge lines).
const STDERR_LINE: usize = 4096;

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
    /// A line the engine wrote to stderr, key-shaped words masked.
    Stderr(String),
    /// The connection ended (the engine exited or closed its pipes).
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
}

impl CallError {
    /// The refusal this error means.
    pub fn failure(&self) -> Failure {
        match self {
            CallError::Rpc { code, message } => Failure::classify(*code, message),
            CallError::Timeout | CallError::Closed => Failure::EngineStopped,
            CallError::ModeNotSet => Failure::ModeNotSet,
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
            StartError::Engine(_) => Failure::NotInstalled,
            StartError::Io(_) => Failure::NotInstalled,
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
    /// Opened by `session/load`: the updates it replayed came as events before this answer and
    /// are already in the transcript.
    pub replayed: bool,
}

/// How to start one engine.
pub struct StartSpec<'a> {
    pub spec: &'a EngineSpec,
    /// The program, from [`EngineSpec::verify`] (or a test program).
    pub program: PathBuf,
    /// Extra arguments after the spec's (the fake agent's scenario path in tests).
    pub extra_args: Vec<String>,
    pub env: ChildEnv,
    /// The engine's working folder (the conversation's folder).
    pub cwd: PathBuf,
    /// How long each request may take before it counts as no answer.
    pub call_limit: Duration,
    pub client_name: String,
    pub client_version: String,
}

/// Which typed request a call is.
#[derive(Debug, Clone, Copy)]
enum Method {
    Initialize,
    NewSession,
    LoadSession,
    ResumeSession,
    CloseSession,
    SetMode,
    SetConfigOption,
}

enum Cmd {
    Call {
        method: Method,
        params: Value,
        reply: mpsc::Sender<Result<Value, CallError>>,
    },
    Prompt {
        session: String,
        params: Value,
    },
    Answer {
        ticket: u64,
        answer: Answer,
    },
    Cancel {
        session: String,
    },
}

type Held = Arc<Mutex<HashMap<u64, (String, Responder<s::RequestPermissionResponse, V1>)>>>;

/// One running engine. Dropping it ends the engine and everything it started.
pub struct Engine {
    cmd: fmpsc::UnboundedSender<Cmd>,
    info: EngineInfo,
    call_limit: Duration,
    #[cfg(windows)]
    job: crate::job::EngineJob,
    child: Child,
    pid: u32,
    threads: Vec<std::thread::JoinHandle<()>>,
    /// The mode every session is put in before its first prompt (the spec's `safe_mode`).
    safe_mode: Option<String>,
    /// Sessions whose `safe_mode` the engine accepted: the only ones a prompt may go to.
    safe: Mutex<std::collections::HashSet<String>>,
}

fn to_value<T: Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

fn from_value<T: DeserializeOwned>(v: Value) -> Result<T, CallError> {
    serde_json::from_value(v).map_err(|e| CallError::Rpc {
        code: -32602,
        message: format!("client built a bad request: {e}"),
    })
}

/// A crate error as code and message.
fn call_error(e: &agent_client_protocol::Error) -> CallError {
    if agent_client_protocol::is_connection_terminated(e)
        || agent_client_protocol::is_incoming_transport_closed(e)
    {
        return CallError::Closed;
    }
    CallError::Rpc {
        code: i64::from(i32::from(e.code)),
        message: e.message.clone(),
    }
}

async fn typed<Req>(
    cx: &agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Agent>,
    params: Value,
) -> Result<Value, CallError>
where
    Req: agent_client_protocol::JsonRpcRequest + DeserializeOwned,
    Req::Response: Serialize,
{
    let req: Req = from_value(params)?;
    match cx.send_request(req).block_task().await {
        Ok(r) => Ok(to_value(&r)),
        Err(e) => Err(call_error(&e)),
    }
}

async fn call(
    cx: &agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Agent>,
    method: Method,
    params: Value,
) -> Result<Value, CallError> {
    match method {
        Method::Initialize => typed::<s::InitializeRequest>(cx, params).await,
        Method::NewSession => typed::<s::NewSessionRequest>(cx, params).await,
        Method::LoadSession => typed::<s::LoadSessionRequest>(cx, params).await,
        Method::ResumeSession => typed::<s::ResumeSessionRequest>(cx, params).await,
        Method::CloseSession => typed::<s::CloseSessionRequest>(cx, params).await,
        Method::SetMode => typed::<s::SetSessionModeRequest>(cx, params).await,
        Method::SetConfigOption => typed::<s::SetSessionConfigOptionRequest>(cx, params).await,
    }
}

fn cancelled_answer() -> s::RequestPermissionResponse {
    serde_json::from_value(Answer::Cancelled.to_json()).expect("the cancelled answer is valid")
}

impl Engine {
    /// Starts the engine in a new Job Object and runs `initialize`. Events go to `events`.
    pub fn start(
        start: StartSpec<'_>,
        events: mpsc::Sender<EngineEvent>,
    ) -> Result<Engine, StartError> {
        let mut cmd = Command::new(&start.program);
        crate::job::no_window(&mut cmd);
        cmd.args(&start.spec.args)
            .args(&start.extra_args)
            .current_dir(&start.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        start.env.apply(&mut cmd);
        drop(start.env);
        #[cfg(windows)]
        let job = crate::job::EngineJob::create(start.spec.memory_mib).map_err(StartError::Io)?;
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
                .spawn(move || {
                    let mut r = BufReader::new(stderr);
                    let mut buf = Vec::new();
                    loop {
                        buf.clear();
                        match r.read_until(b'\n', &mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {
                                let line = String::from_utf8_lossy(&buf);
                                let line: String =
                                    line.trim_end().chars().take(STDERR_LINE).collect();
                                let masked = mask_secrets(&line);
                                log::debug!("acp engine: {masked}");
                                let _ = ev.send(EngineEvent::Stderr(masked));
                            }
                        }
                    }
                })
                .map_err(StartError::Io)?,
        );

        let (tx, rx) = fmpsc::unbounded::<Cmd>();
        let held: Held = Arc::new(Mutex::new(HashMap::new()));
        threads.push(
            std::thread::Builder::new()
                .name("acp-client".into())
                .spawn(move || run_connection(stdin, stdout, rx, events, held))
                .map_err(StartError::Io)?,
        );

        let mut engine = Engine {
            cmd: tx,
            info: EngineInfo::read(Value::Null),
            call_limit: start.call_limit,
            #[cfg(windows)]
            job,
            child,
            pid,
            threads,
            safe_mode: start.spec.safe_mode.clone(),
            safe: Mutex::default(),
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

    /// The engine process's id (for logs and the stop-by-pid rule).
    pub fn pid(&self) -> u32 {
        self.pid
    }

    fn call(&self, method: Method, params: Value) -> Result<Value, CallError> {
        let (reply, answer) = mpsc::channel();
        self.cmd
            .unbounded_send(Cmd::Call {
                method,
                params,
                reply,
            })
            .map_err(|_| CallError::Closed)?;
        match answer.recv_timeout(self.call_limit) {
            Ok(r) => r,
            Err(mpsc::RecvTimeoutError::Timeout) => Err(CallError::Timeout),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(CallError::Closed),
        }
    }

    fn opened(raw: Value, session: Option<&str>, replayed: bool) -> Opened {
        Opened {
            session: raw
                .get("sessionId")
                .and_then(Value::as_str)
                .or(session)
                .unwrap_or_default()
                .to_string(),
            modes: crate::model::Modes::from_session(&raw),
            raw,
            replayed,
        }
    }

    /// `session/new` in `cwd`, with no MCP servers of ours.
    /// Then the safe mode (see [`Engine::make_safe`]); a session the engine would not switch is
    /// [`CallError::ModeNotSet`] and never gets a prompt.
    pub fn new_session(&self, cwd: &Path) -> Result<Opened, CallError> {
        let raw = self.call(Method::NewSession, json!({"cwd": cwd, "mcpServers": []}))?;
        let mut opened = Engine::opened(raw, None, false);
        self.make_safe(&mut opened)?;
        Ok(opened)
    }

    /// Safety (A0, 2026-12-07): Claude Agent starts every session, a resumed or loaded one
    /// included, in mode "auto", where the model edits and deletes files with no permission
    /// request. So right after a session opens, and before any prompt may go to it, the client
    /// sets the spec's `safe_mode` ("default": ask before acting) with `session/set_mode` and
    /// waits for the engine's OK. Until then [`Engine::prompt`] refuses the session.
    fn make_safe(&self, opened: &mut Opened) -> Result<(), CallError> {
        let Some(mode) = &self.safe_mode else {
            self.mark_safe(&opened.session);
            return Ok(());
        };
        let params = json!({"sessionId": opened.session, "modeId": mode});
        match self.call(Method::SetMode, params) {
            Ok(_) => {
                if let Some(m) = opened.modes.as_mut() {
                    m.current = mode.clone();
                }
                self.mark_safe(&opened.session);
                Ok(())
            }
            Err(e) => {
                log::warn!("acp: the engine refused mode {mode:?}: {e}");
                Err(CallError::ModeNotSet)
            }
        }
    }

    fn mark_safe(&self, session: &str) {
        self.safe
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(session.to_string());
    }

    /// Whether prompts may go to `session` (its safe mode was accepted).
    pub fn is_safe(&self, session: &str) -> bool {
        self.safe
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(session)
    }

    /// Picks an existing session up: `session/resume` when offered (no replay), else
    /// `session/load` (replays as events first), else [`Failure::ResumeRefused`].
    pub fn resume(&self, session: &str, cwd: &Path) -> Result<Opened, Failure> {
        let params = json!({"sessionId": session, "cwd": cwd, "mcpServers": []});
        let (method, replayed) = if self.info.resume {
            (Method::ResumeSession, false)
        } else if self.info.load {
            (Method::LoadSession, true)
        } else {
            return Err(Failure::ResumeRefused);
        };
        self.safe
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(session);
        match self.call(method, params) {
            Ok(raw) => {
                let mut opened = Engine::opened(raw, Some(session), replayed);
                self.make_safe(&mut opened).map_err(|e| e.failure())?;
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
    /// Refused with [`CallError::ModeNotSet`] for a session whose safe mode was not accepted.
    pub fn prompt(&self, session: &str, text: &str) -> Result<(), CallError> {
        if !self.is_safe(session) {
            return Err(CallError::ModeNotSet);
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

    /// Answers a held permission request.
    pub fn answer(&self, ticket: u64, answer: Answer) -> Result<(), CallError> {
        self.cmd
            .unbounded_send(Cmd::Answer { ticket, answer })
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

    /// The user picked mode `id` on the chip: through the config option when the list came
    /// from one, else the legacy `session/set_mode`.
    pub fn set_mode(
        &self,
        session: &str,
        modes: &crate::model::Modes,
        id: &str,
    ) -> Result<Value, CallError> {
        match &modes.config_id {
            Some(cfg) => self.call(
                Method::SetConfigOption,
                json!({"sessionId": session, "configId": cfg, "value": id}),
            ),
            None => self.call(Method::SetMode, json!({"sessionId": session, "modeId": id})),
        }
    }

    /// `session/close` if the engine offers it. An unknown session (-32002) counts as closed.
    pub fn close_session(&self, session: &str) -> Result<(), CallError> {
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
    /// connection's threads.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        self.cmd.close_channel();
        #[cfg(windows)]
        self.job.kill();
        #[cfg(not(windows))]
        let _ = self.child.kill();
        let _ = self.child.wait();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_connection(
    stdin: std::process::ChildStdin,
    stdout: std::process::ChildStdout,
    mut rx: fmpsc::UnboundedReceiver<Cmd>,
    events: mpsc::Sender<EngineEvent>,
    held: Held,
) {
    let transport = ByteStreams::new(
        blocking::Unblock::new(stdin),
        blocking::Unblock::new(stdout),
    );
    let ev_update = events.clone();
    let ev_permission = events.clone();
    let ev_main = events.clone();
    let held_handler = held.clone();
    let next_ticket = Arc::new(std::sync::atomic::AtomicU64::new(1));
    let result = futures::executor::block_on(
        Client
            .v1()
            .name("hideout-acp")
            .on_receive_notification(
                async move |n: s::SessionNotification, _cx| {
                    let v = to_value(&n);
                    let session = v
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let update = v.get("update").cloned().unwrap_or(Value::Null);
                    let _ = ev_update.send(EngineEvent::Update { session, update });
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                async move |r: s::RequestPermissionRequest,
                            responder: Responder<s::RequestPermissionResponse, V1>,
                            _cx| {
                    let params = to_value(&r);
                    let session = params
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let ticket = next_ticket.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    held_handler
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(ticket, (session.clone(), responder));
                    let _ = ev_permission.send(EngineEvent::Permission {
                        session,
                        ticket,
                        params,
                    });
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_with(transport, async move |cx| {
                // Commands until the app drops the engine, or the engine's side ends.
                // The engine closing its stdout (exit or crash) is a clean EOF.
                let eof = cx.incoming_closed().fuse();
                let ended = cx.terminated().fuse();
                futures::pin_mut!(eof, ended);
                loop {
                    let next = futures::select! {
                        c = rx.next() => c,
                        _ = eof => None,
                        _ = ended => None,
                    };
                    let Some(cmd) = next else { break };
                    handle(cmd, &cx, &held, &ev_main)?;
                }
                Ok(())
            }),
    );
    if let Err(e) = result {
        log::debug!("acp: connection ended: {e:?}");
    }
    let _ = events.send(EngineEvent::Ended);
}

type AgentLink = agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Agent>;

/// One command from the app, on the connection's thread. Calls and prompts run as their own
/// tasks, so the dispatch loop never waits on the engine.
fn handle(
    cmd: Cmd,
    cx: &AgentLink,
    held: &Held,
    events: &mpsc::Sender<EngineEvent>,
) -> Result<(), agent_client_protocol::Error> {
    match cmd {
        Cmd::Call {
            method,
            params,
            reply,
        } => {
            let cx2 = cx.clone();
            cx.spawn(async move {
                let r = call(&cx2, method, params).await;
                let _ = reply.send(r);
                Ok(())
            })
        }
        Cmd::Prompt { session, params } => {
            let cx2 = cx.clone();
            let ev = events.clone();
            cx.spawn(async move {
                let end = match typed::<s::PromptRequest>(&cx2, params).await {
                    Ok(r) => TurnEnd::Stopped(
                        r.get("stopReason")
                            .and_then(Value::as_str)
                            .unwrap_or("end_turn")
                            .to_string(),
                    ),
                    Err(e) => TurnEnd::Failed(e.failure()),
                };
                let _ = ev.send(EngineEvent::TurnEnded { session, end });
                Ok(())
            })
        }
        Cmd::Answer { ticket, answer } => {
            let r = held
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&ticket);
            match r {
                Some((_, responder)) => {
                    let a: s::RequestPermissionResponse = serde_json::from_value(answer.to_json())
                        .unwrap_or_else(|_| cancelled_answer());
                    responder.respond(a)
                }
                None => Ok(()),
            }
        }
        Cmd::Cancel { session } => {
            // ACP: every card still waiting is answered `cancelled` before the cancel.
            let mine: Vec<_> = {
                let mut h = held.lock().unwrap_or_else(|e| e.into_inner());
                let ids: Vec<u64> = h
                    .iter()
                    .filter(|(_, (s, _))| *s == session)
                    .map(|(k, _)| *k)
                    .collect();
                ids.into_iter().filter_map(|k| h.remove(&k)).collect()
            };
            for (_, responder) in mine {
                responder.respond(cancelled_answer())?;
            }
            let n: s::CancelNotification = serde_json::from_value(json!({"sessionId": session}))
                .map_err(agent_client_protocol::Error::into_internal_error)?;
            cx.send_notification(n)
        }
    }
}
