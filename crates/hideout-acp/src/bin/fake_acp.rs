//! `hideout-fake-acp`: a scripted ACP v1 agent for window-free tests (step 3, A2). It speaks
//! ACP over stdio with the official crate's agent role and does what its scenario file says
//! (`hideout_acp::scenario`). It never reaches a network, a model or a key store.
//!
//!     hideout-fake-acp <scenario.json>
//!     hideout-fake-acp --spawn-child    (starts itself again, reports `child <pid> <class>`)
//!     hideout-fake-acp --wait-forever   (the grandchild: reports its pid and class, waits)
//!
//! Only this crate's tests start it, hidden and inside a kill-on-close Job Object.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use agent_client_protocol::v1::schema as s;
use agent_client_protocol::{Agent, ByteStreams, Error, Responder, V1};
use futures::channel::oneshot;
use hideout_acp::scenario::{RpcError, Scenario, Step};
use serde_json::{json, Value};

#[derive(Default)]
struct State {
    /// Session id -> (folder, prompts answered so far).
    sessions: HashMap<String, (PathBuf, usize)>,
    /// Session id -> its mode. Every session starts in "auto", as Claude Agent's do.
    modes: HashMap<String, String>,
    /// (session, config option id) -> its value, for options other than the mode.
    configs: HashMap<(String, String), Value>,
    /// Waiters for `session/cancel`, by session.
    cancels: HashMap<String, Vec<oneshot::Sender<()>>>,
    next: u64,
    /// How many mode changes were asked so far (`set_mode_ok_calls`).
    mode_calls: u32,
    /// (`keep_sessions`) The sessions' transcripts, held open until the process ends.
    held: Vec<std::fs::File>,
}

/// (`keep_sessions`) Writes session `id`'s transcript and its project's memory where Claude
/// Agent keeps them, and holds the transcript open with no delete sharing.
fn keep_session(st: &mut State, id: &str, cwd: &std::path::Path) {
    let Some(config) = std::env::var_os("CLAUDE_CONFIG_DIR") else {
        return;
    };
    if !hideout_acp::forget::is_session_id(id) {
        return;
    }
    let key =
        hideout_acp::forget::project_key(&hideout_acp::forget::real_path(cwd).to_string_lossy());
    let dir = PathBuf::from(config).join("projects").join(key);
    let _ = std::fs::create_dir_all(dir.join("memory"));
    let _ = std::fs::write(dir.join("memory").join("MEMORY.md"), "fake memory\n");
    let mut o = std::fs::OpenOptions::new();
    o.create(true).append(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(1); // FILE_SHARE_READ only: no delete while held
    }
    match o.open(dir.join(format!("{id}.jsonl"))) {
        Ok(mut f) => {
            let _ = std::io::Write::write_all(&mut f, b"{\"type\":\"fake\"}\n");
            st.held.push(f);
        }
        Err(e) => eprintln!("fake-acp: couldn't keep session {id}: {e}"),
    }
}

type Shared = Arc<Mutex<State>>;

/// The mode Claude Agent starts every session in (A0): no permission requests.
const AUTO: &str = "auto";
/// The error a prompt to a session still in "auto" gets.
const PROMPT_IN_AUTO: &str = "fake-acp: prompt sent while the session was in auto mode";

fn lock(s: &Shared) -> std::sync::MutexGuard<'_, State> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

fn rpc(e: &RpcError) -> Error {
    Error::new(e.code as i32, e.message.clone())
}

fn cast<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, Error> {
    serde_json::from_value(v).map_err(Error::into_internal_error)
}

/// The values of variables whose name ends in `_KEY`, for the canary steps.
fn key_values() -> Vec<String> {
    std::env::vars()
        .filter(|(k, _)| k.to_ascii_uppercase().ends_with("_KEY"))
        .map(|(_, v)| v)
        .collect()
}

/// Writes the environment's names (and key values) to stderr: the canary test checks they are
/// masked before anything logs them.
fn echo_env() {
    let names: Vec<String> = std::env::vars().map(|(k, _)| k).collect();
    eprintln!("fake-acp env: {}", names.join(","));
    for v in key_values() {
        eprintln!("fake-acp key: {v}");
    }
}

/// FNV-1a over `bytes`: a one-way figure a test recomputes from its own fake key, so the key is
/// never said but its arrival is checked.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ *b as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

/// `names: ...`, `args: ...`, `key: ...` and `scrub: ...` lines of the child's own start (see
/// [`Step::EchoChild`]).
fn child_lines() -> String {
    let mut names: Vec<String> = std::env::vars_os()
        .map(|(k, _)| k.to_string_lossy().into_owned())
        .collect();
    names.sort();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let key = match std::env::var_os("ANTHROPIC_API_KEY") {
        Some(v) => format!(
            "len={} fnv={:016x}",
            v.len(),
            fnv(v.to_string_lossy().as_bytes())
        ),
        None => "-".into(),
    };
    let scrub = std::env::var("CLAUDE_CODE_SUBPROCESS_ENV_SCRUB").unwrap_or_else(|_| "-".into());
    format!(
        "names: {}
args: {}
key: {key}
scrub: {scrub}",
        names.join(","),
        args.join(" ")
    )
}

/// The names `env_line` will say the value of: the context settings' own variables. Everything
/// else is answered `(hidden)`, so a test can never read a key or token through the fake agent.
const ECHOABLE: &[&str] = &[
    "DISABLE_AUTO_COMPACT",
    "CLAUDE_AUTOCOMPACT_PCT_OVERRIDE",
    "CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS",
    "CLAUDE_CODE_SUBAGENT_MODEL",
    "CLAUDE_CODE_MAX_CONTEXT_TOKENS",
    "ANTHROPIC_MODEL",
];

/// `env: NAME=value ...` for the named variables of this process (`NAME=-` when not set, and
/// `NAME=(hidden)` for a name not in [`ECHOABLE`]): the Workbench's context-settings tests
/// (plan C1) read the engine's variables through it.
fn env_line(names: &[String]) -> String {
    let each: Vec<String> = names
        .iter()
        .map(|n| {
            if !ECHOABLE.contains(&n.as_str()) {
                return format!("{n}=(hidden)");
            }
            match std::env::var(n) {
                Ok(v) => format!("{n}={v}"),
                Err(_) => format!("{n}=-"),
            }
        })
        .collect();
    format!("env: {}", each.join(" "))
}

/// This process's priority class (0 off Windows).
fn own_priority() -> u32 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetPriorityClass};
        // SAFETY: the pseudo handle of this process.
        unsafe { GetPriorityClass(GetCurrentProcess()) }
    }
    #[cfg(not(windows))]
    0
}

/// `--spawn-child`: starts a hidden copy of itself that waits, relays its line, then waits
/// for stdin to close. The job test checks the grandchild is held at below normal and ended
/// with the job.
fn spawn_child() {
    use std::io::{BufRead, Read};
    let mut cmd = std::process::Command::new(std::env::current_exe().expect("own path"));
    cmd.arg("--wait-forever")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().expect("grandchild");
    let mut line = String::new();
    let mut out = std::io::BufReader::new(child.stdout.take().expect("piped"));
    let _ = out.read_line(&mut line);
    println!("child {} {}", child.id(), line.trim());
    let _ = std::io::Write::flush(&mut std::io::stdout());
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    // Stdin closed: end the grandchild by its own handle (pid-exact).
    let _ = child.kill();
    let _ = child.wait();
}

fn main() {
    let first = std::env::args().nth(1);
    match first.as_deref() {
        Some("--spawn-child") => return spawn_child(),
        Some("--wait-forever") => {
            println!("{}", own_priority());
            let _ = std::io::Write::flush(&mut std::io::stdout());
            loop {
                std::thread::park();
            }
        }
        _ => {}
    }
    let path = first.expect("usage: hideout-fake-acp <scenario.json>");
    let text = std::fs::read_to_string(&path).expect("scenario file");
    let sc: Arc<Scenario> = Arc::new(serde_json::from_str(&text).expect("scenario JSON"));
    if sc.echo_env {
        echo_env();
    }
    let state: Shared = Arc::default();
    let transport = ByteStreams::new(
        blocking::Unblock::new(std::io::stdout()),
        blocking::Unblock::new(std::io::stdin()),
    );
    let r = futures::executor::block_on(serve(sc, state, transport));
    if let Err(e) = r {
        eprintln!("fake-acp: connection ended: {e:?}");
    }
}

fn session_result(sc: &Scenario, id: Option<&str>, request: &Value) -> Value {
    let mut v = match &sc.session {
        Value::Object(m) => Value::Object(m.clone()),
        _ => json!({}),
    };
    if let Some(id) = id {
        v["sessionId"] = json!(id);
    }
    if sc.echo_request {
        v["_meta"] = json!({"request": request});
    }
    v
}

fn init_result(sc: &Scenario) -> Value {
    let mut session_caps = json!({});
    if sc.resume {
        session_caps["resume"] = json!({});
    }
    if sc.close.is_some() {
        session_caps["close"] = json!({});
    }
    if sc.system_prompt {
        session_caps["systemPrompt"] = json!({});
    }
    json!({
        "protocolVersion": 1,
        "agentCapabilities": {"loadSession": sc.load, "sessionCapabilities": session_caps},
        "authMethods": [],
        "agentInfo": {"name": "hideout-fake-acp", "version": "0.1.0"}
    })
}

fn wire<T: serde::Serialize>(r: &T) -> Value {
    serde_json::to_value(r).unwrap_or_default()
}

/// `session/new`: a fresh id in the given folder.
fn open_new(sc: &Scenario, state: &Shared, v: &Value) -> Result<Value, Error> {
    if let Some(e) = &sc.new_error {
        return Err(rpc(e));
    }
    let cwd = PathBuf::from(v["cwd"].as_str().unwrap_or("."));
    let mut st = lock(state);
    st.next += 1;
    let id = if sc.keep_sessions {
        // UUID-shaped like Claude Agent's, distinct per process.
        format!("{:08x}-0000-4000-8000-{:012x}", std::process::id(), st.next)
    } else {
        format!("fake-{}", st.next)
    };
    if sc.keep_sessions {
        keep_session(&mut st, &id, &cwd);
    }
    st.sessions.insert(id.clone(), (cwd, 0));
    st.modes.insert(id.clone(), AUTO.into());
    Ok(session_result(sc, Some(&id), v))
}

/// `session/resume` and `session/load`: takes the id back; returns it.
fn open_existing(sc: &Scenario, state: &Shared, v: &Value) -> Result<String, Error> {
    if let Some(e) = &sc.resume_error {
        return Err(rpc(e));
    }
    let id = v["sessionId"].as_str().unwrap_or_default().to_string();
    let cwd = PathBuf::from(v["cwd"].as_str().unwrap_or("."));
    if sc.resume_delay_ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(sc.resume_delay_ms));
    }
    let mut st = lock(state);
    if sc.keep_sessions {
        keep_session(&mut st, &id, &cwd);
    }
    st.sessions.insert(id.clone(), (cwd, 0));
    st.modes.insert(id.clone(), AUTO.into());
    Ok(id)
}

/// `session/set_mode` (`modeId`) and `session/set_config_option` (`value`).
fn set_mode(sc: &Scenario, state: &Shared, v: &Value) -> Result<Value, Error> {
    if let Some(e) = &sc.set_mode_error {
        return Err(rpc(e));
    }
    let id = v["sessionId"].as_str().unwrap_or_default();
    let mode = v["modeId"]
        .as_str()
        .or(v["value"].as_str())
        .unwrap_or_default();
    let mut st = lock(state);
    st.mode_calls += 1;
    if let (Some(ok), Some(e)) = (sc.set_mode_ok_calls, &sc.set_mode_error_later) {
        if st.mode_calls > ok {
            return Err(rpc(e));
        }
    }
    if !st.sessions.contains_key(id) {
        return Err(Error::new(-32002, "Resource not found"));
    }
    st.modes.insert(id.to_string(), mode.to_string());
    Ok(json!({}))
}

/// `session/set_config_option`: the mode option sets the session's mode; any other option
/// (the model) is kept per session. Answers with every option as the session has it now.
fn set_config(sc: &Scenario, state: &Shared, v: &Value) -> Result<Value, Error> {
    let id = v["sessionId"].as_str().unwrap_or_default().to_string();
    let cfg = v["configId"].as_str().unwrap_or_default().to_string();
    let category = sc.session["configOptions"]
        .as_array()
        .and_then(|l| l.iter().find(|o| o["id"] == v["configId"]))
        .map(|o| o["category"].clone());
    match category {
        Some(c) if c == "mode" => {
            set_mode(sc, state, v)?;
        }
        Some(_) => {
            if let Some(e) = &sc.config_error {
                return Err(rpc(e));
            }
            let mut st = lock(state);
            if !st.sessions.contains_key(&id) {
                return Err(Error::new(-32002, "Resource not found"));
            }
            st.configs.insert((id.clone(), cfg), v["value"].clone());
        }
        None => return Err(Error::new(-32602, "fake-acp: no such config option")),
    }
    Ok(json!({"configOptions": config_now(sc, state, &id)}))
}

/// The scenario's config options as session `id` has them now.
fn config_now(sc: &Scenario, state: &Shared, id: &str) -> Value {
    let st = lock(state);
    let mut opts = sc.session["configOptions"].clone();
    for o in opts.as_array_mut().into_iter().flatten() {
        let key = (
            id.to_string(),
            o["id"].as_str().unwrap_or_default().to_string(),
        );
        if o["category"] == "mode" {
            if let Some(m) = st.modes.get(id) {
                o["currentValue"] = json!(m);
            }
        } else if let Some(v) = st.configs.get(&key) {
            o["currentValue"] = v.clone();
        }
    }
    opts
}

fn close(sc: &Scenario, state: &Shared, v: &Value) -> Result<Value, Error> {
    if sc.close_delay_ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(sc.close_delay_ms));
    }
    let id = v["sessionId"].as_str().unwrap_or_default();
    let known = lock(state).sessions.remove(id).is_some();
    if sc.close.as_deref() == Some("not_found") || !known {
        return Err(Error::new(-32002, "Resource not found"));
    }
    Ok(json!({}))
}

fn cancelled(state: &Shared, v: &Value) {
    let id = v["sessionId"].as_str().unwrap_or_default();
    if let Some(ws) = lock(state).cancels.remove(id) {
        for w in ws {
            let _ = w.send(());
        }
    }
}

fn respond<T: agent_client_protocol::JsonRpcResponse + serde::de::DeserializeOwned>(
    responder: Responder<T, V1>,
    r: Result<Value, Error>,
) -> Result<(), Error> {
    match r.and_then(cast) {
        Ok(v) => responder.respond(v),
        Err(e) => responder.respond_with_error(e),
    }
}

/// `session/prompt`: the session's next turn runs as its own task, so cancels and answers keep
/// flowing while it waits.
fn prompt(
    sc: &Scenario,
    state: &Shared,
    v: &Value,
    responder: Responder<s::PromptResponse, V1>,
    cx: &agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Client>,
) -> Result<(), Error> {
    let id = v["sessionId"].as_str().unwrap_or_default().to_string();
    let found = lock(state).sessions.get_mut(&id).map(|entry| {
        entry.1 += 1;
        (entry.0.clone(), entry.1 - 1)
    });
    let Some((cwd, n)) = found else {
        return responder.respond_with_error(Error::new(-32002, "Resource not found"));
    };
    // The client must never prompt a session still in "auto": the test fails loudly if it does.
    if lock(state).modes.get(&id).map(String::as_str) == Some(AUTO) {
        return responder.respond_with_error(Error::new(-32603, PROMPT_IN_AUTO));
    }
    let steps = sc.turn(n).to_vec();
    let said: String = v["prompt"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| b["text"].as_str())
        .collect();
    let (cx2, state2) = (cx.clone(), state.clone());
    // Registered here, on the dispatcher, so a `session/cancel` that follows the prompt is kept
    // even when the turn's task hasn't reached its stall yet (#2083).
    let cancel = cancel_waiter(state, &id);
    cx.spawn(async move {
        let r = turn(&cx2, &state2, &id, &cwd, &said, steps, cancel).await;
        respond(responder, r.map(|stop| json!({"stopReason": stop})))
    })
}

async fn serve(
    sc: Arc<Scenario>,
    state: Shared,
    transport: impl agent_client_protocol::ConnectTo<Agent> + 'static,
) -> Result<(), Error> {
    let (sc1, sc2, sc3, sc4, sc5) = (sc.clone(), sc.clone(), sc.clone(), sc.clone(), sc.clone());
    let (sc6, st7, sc7, st8) = (sc.clone(), state.clone(), sc.clone(), state.clone());
    let (st2, st3, st4, st5, st6) = (
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
    );
    Agent
        .v1()
        .name("hideout-fake-acp")
        .on_receive_request(
            async move |_r: s::InitializeRequest, responder, _cx| {
                respond(responder, Ok(init_result(&sc1)))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |r: s::NewSessionRequest, responder, _cx| {
                respond(responder, open_new(&sc2, &st2, &wire(&r)))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |r: s::ResumeSessionRequest, responder, _cx| {
                let req = wire(&r);
                if let Some(e) = &sc3.resume_only_error {
                    return responder.respond_with_error(rpc(e));
                }
                let opened = open_existing(&sc3, &st3, &req);
                respond(responder, opened.map(|_| session_result(&sc3, None, &req)))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |r: s::LoadSessionRequest, responder, cx| {
                let req = wire(&r);
                let opened = open_existing(&sc4, &st4, &req);
                if let Ok(id) = &opened {
                    for u in &sc4.replay {
                        let n: s::SessionNotification =
                            cast(json!({"sessionId": id, "update": u}))?;
                        cx.send_notification(n)?;
                    }
                }
                respond(responder, opened.map(|_| session_result(&sc4, None, &req)))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |r: s::SetSessionModeRequest, responder, _cx| {
                respond(responder, set_mode(&sc6, &st7, &wire(&r)))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |r: s::SetSessionConfigOptionRequest, responder, _cx| {
                respond(responder, set_config(&sc7, &st8, &wire(&r)))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |r: s::CloseSessionRequest, responder, _cx| {
                respond(responder, close(&sc5, &st5, &wire(&r)))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            async move |n: s::CancelNotification, _cx| {
                cancelled(&st6, &wire(&n));
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |r: s::PromptRequest, responder, cx| {
                prompt(&sc, &state, &wire(&r), responder, &cx)
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_to(transport)
        .await
}

fn cancel_waiter(state: &Shared, id: &str) -> oneshot::Receiver<()> {
    let (tx, rx) = oneshot::channel();
    lock(state)
        .cancels
        .entry(id.to_string())
        .or_default()
        .push(tx);
    rx
}

/// Writes `n` bytes with no newline straight to stdout.
fn flood(n: usize) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let chunk = vec![b'x'; 64 * 1024];
    let mut left = n;
    while left > 0 {
        let k = left.min(chunk.len());
        if out.write_all(&chunk[..k]).is_err() {
            break;
        }
        left -= k;
    }
    let _ = out.flush();
}

fn text(t: &str) -> Value {
    json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": t}})
}

async fn turn(
    cx: &agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Client>,
    state: &Shared,
    id: &str,
    cwd: &std::path::Path,
    said: &str,
    steps: Vec<Step>,
    cancel: oneshot::Receiver<()>,
) -> Result<String, Error> {
    let send = |u: Value| -> Result<(), Error> {
        let n: s::SessionNotification = cast(json!({"sessionId": id, "update": u}))?;
        cx.send_notification(n)
    };
    for step in steps {
        match step {
            Step::Update(u) => send(u)?,
            Step::Permission(p) => {
                let mut p = p;
                p["sessionId"] = json!(id);
                let req: s::RequestPermissionRequest = cast(p)?;
                let r = cx.send_request(req).block_task().await?;
                let v = serde_json::to_value(&r).unwrap_or_default();
                let said = match v["outcome"]["outcome"].as_str() {
                    Some("selected") => v["outcome"]["optionId"].as_str().unwrap_or("").to_string(),
                    _ => "cancelled".to_string(),
                };
                send(text(&format!("answer: {said}")))?;
                if said == "cancelled" {
                    return Ok("cancelled".into());
                }
            }
            Step::Error(e) => return Err(rpc(&e)),
            Step::Stop(r) => return Ok(r),
            Step::Crash(code) => std::process::exit(code),
            Step::Stall => {
                let _ = cancel.await;
                return Ok("cancelled".into());
            }
            Step::BigText(n) => send(text(&"x".repeat(n)))?,
            Step::WriteFile { path, text: body } => {
                std::fs::write(cwd.join(path), body).map_err(Error::into_internal_error)?
            }
            Step::EchoKeys => send(text(&key_values().join(" ")))?,
            Step::EchoMode => {
                let mode = lock(state).modes.get(id).cloned().unwrap_or_default();
                send(text(&format!("mode: {mode}")))?
            }
            Step::EchoEnv(names) => send(text(&env_line(&names)))?,
            Step::EchoChild => send(text(&child_lines()))?,
            Step::EchoPrompt => send(text(&format!("prompt: {said}")))?,
            Step::OwnMode(m) => {
                lock(state).modes.insert(id.to_string(), m.clone());
                send(json!({"sessionUpdate": "current_mode_update", "currentModeId": m}))?
            }
            Step::Flood(n) => {
                flood(n);
                let _ = cancel.await;
                return Ok("cancelled".into());
            }
        }
    }
    Ok("end_turn".into())
}
