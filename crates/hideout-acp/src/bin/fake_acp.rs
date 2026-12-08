//! `hideout-fake-acp`: a scripted ACP v1 agent for window-free tests (step 3, A2). It speaks
//! ACP over stdio with the official crate's agent role and does what its scenario file says
//! (`hideout_acp::scenario`). It never reaches a network, a model or a key store.
//!
//!     hideout-fake-acp <scenario.json>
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
    /// Waiters for `session/cancel`, by session.
    cancels: HashMap<String, Vec<oneshot::Sender<()>>>,
    next: u64,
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

fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("usage: hideout-fake-acp <scenario.json>");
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

fn session_result(sc: &Scenario, id: Option<&str>) -> Value {
    let mut v = match &sc.session {
        Value::Object(m) => Value::Object(m.clone()),
        _ => json!({}),
    };
    if let Some(id) = id {
        v["sessionId"] = json!(id);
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
    let id = format!("fake-{}", st.next);
    st.sessions.insert(id.clone(), (cwd, 0));
    st.modes.insert(id.clone(), AUTO.into());
    Ok(session_result(sc, Some(&id)))
}

/// `session/resume` and `session/load`: takes the id back; returns it.
fn open_existing(sc: &Scenario, state: &Shared, v: &Value) -> Result<String, Error> {
    if let Some(e) = &sc.resume_error {
        return Err(rpc(e));
    }
    let id = v["sessionId"].as_str().unwrap_or_default().to_string();
    let cwd = PathBuf::from(v["cwd"].as_str().unwrap_or("."));
    let mut st = lock(state);
    st.sessions.insert(id.clone(), (cwd, 0));
    st.modes.insert(id.clone(), AUTO.into());
    Ok(id)
}

/// `session/set_mode`.
fn set_mode(sc: &Scenario, state: &Shared, v: &Value) -> Result<Value, Error> {
    if let Some(e) = &sc.set_mode_error {
        return Err(rpc(e));
    }
    let id = v["sessionId"].as_str().unwrap_or_default();
    let mode = v["modeId"].as_str().unwrap_or_default();
    let mut st = lock(state);
    if !st.sessions.contains_key(id) {
        return Err(Error::new(-32002, "Resource not found"));
    }
    st.modes.insert(id.to_string(), mode.to_string());
    Ok(json!({}))
}

fn close(sc: &Scenario, state: &Shared, v: &Value) -> Result<Value, Error> {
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
    let (cx2, state2) = (cx.clone(), state.clone());
    cx.spawn(async move {
        let r = turn(&cx2, &state2, &id, &cwd, steps).await;
        respond(responder, r.map(|stop| json!({"stopReason": stop})))
    })
}

async fn serve(
    sc: Arc<Scenario>,
    state: Shared,
    transport: impl agent_client_protocol::ConnectTo<Agent> + 'static,
) -> Result<(), Error> {
    let (sc1, sc2, sc3, sc4, sc5) = (sc.clone(), sc.clone(), sc.clone(), sc.clone(), sc.clone());
    let (sc6, st7) = (sc.clone(), state.clone());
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
                let opened = open_existing(&sc3, &st3, &wire(&r));
                respond(responder, opened.map(|_| session_result(&sc3, None)))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |r: s::LoadSessionRequest, responder, cx| {
                let opened = open_existing(&sc4, &st4, &wire(&r));
                if let Ok(id) = &opened {
                    for u in &sc4.replay {
                        let n: s::SessionNotification =
                            cast(json!({"sessionId": id, "update": u}))?;
                        cx.send_notification(n)?;
                    }
                }
                respond(responder, opened.map(|_| session_result(&sc4, None)))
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

fn text(t: &str) -> Value {
    json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": t}})
}

async fn turn(
    cx: &agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Client>,
    state: &Shared,
    id: &str,
    cwd: &std::path::Path,
    steps: Vec<Step>,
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
                let _ = cancel_waiter(state, id).await;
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
        }
    }
    Ok("end_turn".into())
}
