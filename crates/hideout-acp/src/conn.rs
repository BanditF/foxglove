//! The connection thread of one engine: the ACP v1 client over the engine's pipes, the held
//! permission cards, and the per-session mode state it shares with [`crate::Engine`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use agent_client_protocol::v1::schema as s;
use agent_client_protocol::{ByteStreams, Client, Responder, V1};
use futures::channel::mpsc as fmpsc;
use futures::{FutureExt, StreamExt};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};

use crate::client::{CallError, EngineEvent};
use crate::env::mask_secrets;
use crate::model::{Answer, Modes, TurnEnd};
use crate::sink::{mask_params, mask_text, Sink};

/// Which typed request a call is.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Method {
    Initialize,
    NewSession,
    LoadSession,
    ResumeSession,
    CloseSession,
    SetMode,
    SetConfigOption,
}

pub(crate) enum Cmd {
    Call {
        method: Method,
        params: Value,
        reply: mpsc::Sender<Result<Value, CallError>>,
    },
    Prompt {
        session: String,
        params: Value,
    },
    /// The user's answer to a card the app's thread already took from the held ones (so a
    /// deadline or a cancel can no longer answer it first).
    Answer {
        card: Box<HeldCard>,
        answer: Answer,
    },
    Cancel {
        session: String,
    },
    /// A held card's deadline passed.
    Expire {
        ticket: u64,
    },
    /// Answer every held card `cancelled`, then end the connection.
    Shutdown {
        done: mpsc::Sender<()>,
    },
}

/// Where a session's mode stands. Only `Safe` and `User` sessions get prompts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ModeState {
    /// Just opened or resumed, or the engine moved it on its own: no prompts.
    Unsafe,
    /// A mode change to this id was sent and has not been answered.
    Switching(String),
    /// In the spec's safe mode.
    Safe,
    /// In a mode the user picked through [`crate::Engine::set_mode`].
    User(String),
}

impl ModeState {
    pub(crate) fn may_prompt(&self) -> bool {
        matches!(self, ModeState::Safe | ModeState::User(_))
    }
}

/// One session as the client tracks it.
#[derive(Debug, Clone)]
pub(crate) struct SessionState {
    pub mode: ModeState,
    /// The config option that carries the mode, when the engine uses config options.
    pub config_id: Option<String>,
    /// The session's model is one its route serves (always true on a route with no rule).
    /// False holds every prompt, like an unsafe mode.
    pub model_ok: bool,
}

impl SessionState {
    /// A session just seen: unsafe, and with its model set only when `model_ok` (no route
    /// rule). Made through [`Shared::fresh`], which knows the route.
    fn opened(config_id: Option<String>, model_ok: bool) -> SessionState {
        SessionState {
            mode: ModeState::Unsafe,
            config_id,
            model_ok,
        }
    }

    pub(crate) fn may_prompt(&self) -> bool {
        self.mode.may_prompt() && self.model_ok
    }
}

/// A permission request waiting for the user.
pub(crate) struct HeldCard {
    session: String,
    options: Vec<String>,
    responder: Responder<s::RequestPermissionResponse, V1>,
    /// Dropped with the card: wakes its deadline thread.
    _done: mpsc::Sender<()>,
}

/// State the app's thread and the connection thread share.
pub(crate) struct Shared {
    pub safe_mode: String,
    pub sessions: Mutex<HashMap<String, SessionState>>,
    held: Mutex<HashMap<u64, HeldCard>>,
    next_ticket: AtomicU64,
    pub permission_limit: Duration,
    /// The start's route rule: a model it doesn't offer, reported by the engine, holds prompts.
    pub route: Option<crate::engine::RouteSpec>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    pub(crate) fn new(safe_mode: String, permission_limit: Duration) -> Shared {
        Shared {
            safe_mode,
            sessions: Mutex::default(),
            held: Mutex::default(),
            next_ticket: AtomicU64::new(1),
            permission_limit,
            route: None,
        }
    }

    /// The engine reported `session` runs on `model` now. A model its route doesn't offer
    /// holds the session's prompts until the app sets the model again. Returns true when the
    /// session left the route's models. Ignored while the model isn't set yet (the pin's
    /// answer decides, as for modes).
    fn reported_model(&self, session: &str, model: &str) -> bool {
        let Some(rule) = self.route.as_ref() else {
            return false;
        };
        let mut all = self.sessions();
        let Some(st) = all.get_mut(session) else {
            return false;
        };
        if !st.model_ok || rule.allows(model) {
            return false;
        }
        st.model_ok = false;
        true
    }

    pub(crate) fn sessions(&self) -> MutexGuard<'_, HashMap<String, SessionState>> {
        lock(&self.sessions)
    }

    /// Whether a session's model is set when its record is made: only on a route with no
    /// model rule. Every record (opened, resumed, or met first in a mode switch, after a close
    /// or a resume that failed) starts so, so no prompt reaches a session whose model was
    /// never pinned.
    pub(crate) fn model_free(&self) -> bool {
        !self.route.as_ref().is_some_and(|r| r.has_rule())
    }

    /// A new session record (see [`Shared::model_free`]).
    pub(crate) fn fresh(&self, config_id: Option<String>) -> SessionState {
        SessionState::opened(config_id, self.model_free())
    }

    /// The engine reported `session` is in `mode` now. Anything but the safe mode or the mode
    /// the user asked for makes the session unsafe (no prompts) until the app sets it again.
    /// Returns true when the session left its expected mode.
    ///
    /// While a switch is in flight, reports are ignored: the wire is ordered, so a report that
    /// arrives before the switch's answer predates it, and the answer decides.
    fn reported(&self, session: &str, mode: &str) -> bool {
        let mut all = self.sessions();
        let Some(st) = all.get_mut(session) else {
            return false;
        };
        match &st.mode {
            ModeState::Unsafe | ModeState::Switching(_) => false,
            _ if mode == self.safe_mode => {
                st.mode = ModeState::Safe;
                false
            }
            ModeState::User(m) if mode == m => false,
            _ => {
                st.mode = ModeState::Unsafe;
                true
            }
        }
    }
}

pub(crate) fn to_value<T: Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

fn from_value<T: DeserializeOwned>(v: Value) -> Result<T, CallError> {
    serde_json::from_value(v).map_err(|e| CallError::Rpc {
        code: -32602,
        message: format!("client built a bad request: {e}"),
    })
}

/// A crate error as code and message, key-shaped words masked.
fn call_error(e: &agent_client_protocol::Error) -> CallError {
    if agent_client_protocol::is_connection_terminated(e)
        || agent_client_protocol::is_incoming_transport_closed(e)
    {
        return CallError::Closed;
    }
    CallError::Rpc {
        code: i64::from(i32::from(e.code)),
        message: mask_secrets(&e.message),
    }
}

type AgentLink = agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Agent>;

async fn typed<Req>(cx: &AgentLink, params: Value) -> Result<Value, CallError>
where
    Req: agent_client_protocol::JsonRpcRequest + DeserializeOwned,
    Req::Response: Serialize,
{
    answered(cx.send_request(from_value::<Req>(params)?)).await
}

/// The answer to a request that was sent, masked.
async fn answered<R>(sent: agent_client_protocol::SentRequest<R, V1>) -> Result<Value, CallError>
where
    R: agent_client_protocol::JsonRpcResponse + Serialize,
{
    match sent.block_task().await {
        Ok(r) => {
            // What the engine answers (titles, model names, replayed text) is its text too.
            let mut v = to_value(&r);
            mask_params(&mut v);
            Ok(v)
        }
        Err(e) => Err(call_error(&e)),
    }
}

async fn call(cx: &AgentLink, method: Method, params: Value) -> Result<Value, CallError> {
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

/// The mode an update reports, if it reports one.
fn reported_mode(update: &Value) -> Option<String> {
    match update.get("sessionUpdate").and_then(Value::as_str)? {
        "current_mode_update" => update
            .get("currentModeId")
            .and_then(Value::as_str)
            .map(str::to_string),
        "config_option_update" => update
            .get("configOptions")
            .and_then(Modes::from_config_options)
            .map(|m| m.current),
        _ => None,
    }
}

/// The model a `config_option_update` reports, if it reports one.
fn reported_model(update: &Value) -> Option<String> {
    if update.get("sessionUpdate").and_then(Value::as_str)? != "config_option_update" {
        return None;
    }
    Modes::from_category(update.get("configOptions")?, "model").map(|m| m.current)
}

/// Everything the connection thread owns.
pub(crate) struct Conn {
    pub transport: ByteStreams<
        blocking::Unblock<std::process::ChildStdin>,
        crate::pipes::CappedLines<blocking::Unblock<std::process::ChildStdout>>,
    >,
    pub rx: fmpsc::UnboundedReceiver<Cmd>,
    /// For the cards' deadline threads.
    pub tx: fmpsc::UnboundedSender<Cmd>,
    pub events: Sink,
    pub shared: Arc<Shared>,
}

fn on_update(shared: &Shared, events: &Sink, n: &s::SessionNotification) {
    let v = to_value(n);
    let session = v
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let update = v.get("update").cloned().unwrap_or(Value::Null);
    let left = reported_mode(&update).filter(|m| shared.reported(&session, m));
    let off_route = reported_model(&update).filter(|m| shared.reported_model(&session, m));
    let _ = events.send(EngineEvent::Update {
        session: session.clone(),
        update,
    });
    if let Some(mode) = left {
        log::warn!(
            "acp: the engine moved a session to mode {:?} by itself",
            mask_text(&mode)
        );
        let _ = events.send(EngineEvent::ModeLeft {
            session: session.clone(),
            mode,
        });
    }
    if let Some(model) = off_route {
        log::warn!(
            "acp: the engine moved a session to model {:?} by itself",
            mask_text(&model)
        );
        let _ = events.send(EngineEvent::ModelLeft { session, model });
    }
}

/// Holds a permission request until the user answers, its deadline passes, or nobody listens
/// (then it is answered `cancelled` at once: default deny).
fn on_permission(
    conn: (&Shared, &Sink, &fmpsc::UnboundedSender<Cmd>),
    r: &s::RequestPermissionRequest,
    responder: Responder<s::RequestPermissionResponse, V1>,
) -> Result<(), agent_client_protocol::Error> {
    let (shared, events, tx) = conn;
    let params = to_value(r);
    let session = params
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let options: Vec<String> = params
        .get("options")
        .and_then(Value::as_array)
        .map(|o| {
            o.iter()
                .filter_map(|x| x.get("optionId").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let ticket = shared.next_ticket.fetch_add(1, Ordering::Relaxed);
    let (done, wake) = mpsc::channel::<()>();
    lock(&shared.held).insert(
        ticket,
        HeldCard {
            session: session.clone(),
            options,
            responder,
            _done: done,
        },
    );
    let delivered = events
        .send(EngineEvent::Permission {
            session,
            ticket,
            params,
        })
        .is_ok();
    if !delivered {
        return answer(shared, ticket, Answer::Cancelled);
    }
    // The deadline: one thread per card, woken (and ended) when the card is answered.
    let (tx, limit) = (tx.clone(), shared.permission_limit);
    let _ = std::thread::Builder::new()
        .name("acp-card".into())
        .spawn(move || {
            if let Err(mpsc::RecvTimeoutError::Timeout) = wake.recv_timeout(limit) {
                let _ = tx.unbounded_send(Cmd::Expire { ticket });
            }
        });
    Ok(())
}

impl Shared {
    /// Takes held card `ticket` for the user's answer; None when it is no longer held (its
    /// deadline passed, Stop answered it, or the engine ended).
    pub(crate) fn take_held(&self, ticket: u64) -> Option<HeldCard> {
        lock(&self.held).remove(&ticket)
    }
}

/// Answers held card `ticket`: an option id it did not offer counts as `cancelled`.
fn answer(shared: &Shared, ticket: u64, a: Answer) -> Result<(), agent_client_protocol::Error> {
    let Some(card) = lock(&shared.held).remove(&ticket) else {
        return Ok(());
    };
    respond(card, a)
}

/// Sends `card` its answer: an option id it did not offer counts as `cancelled`.
fn respond(card: HeldCard, a: Answer) -> Result<(), agent_client_protocol::Error> {
    let a = match a {
        Answer::Selected(id) if card.options.contains(&id) => Answer::Selected(id),
        _ => Answer::Cancelled,
    };
    let r: s::RequestPermissionResponse =
        serde_json::from_value(a.to_json()).unwrap_or_else(|_| cancelled_answer());
    card.responder.respond(r)
}

/// Answers every held card of `session` (all of them for None) `cancelled`.
fn cancel_held(shared: &Shared, session: Option<&str>) -> Result<(), agent_client_protocol::Error> {
    let mine: Vec<HeldCard> = {
        let mut h = lock(&shared.held);
        let ids: Vec<u64> = h
            .iter()
            .filter(|(_, c)| session.is_none_or(|s| c.session == s))
            .map(|(k, _)| *k)
            .collect();
        ids.into_iter().filter_map(|k| h.remove(&k)).collect()
    };
    for c in mine {
        c.responder.respond(cancelled_answer())?;
    }
    Ok(())
}

/// Runs the connection until the engine's side ends, the app shuts it down, or a protocol
/// error (an overlong line) ends the transport. The caller ends the engine's job and emits
/// [`EngineEvent::Ended`] after.
pub(crate) fn run(conn: Conn) {
    let Conn {
        transport,
        mut rx,
        tx,
        events,
        shared,
    } = conn;
    let (sh_update, ev_update) = (shared.clone(), events.clone());
    let (sh_perm, ev_perm, tx_perm) = (shared.clone(), events.clone(), tx);
    let (sh_main, ev_main) = (shared.clone(), events.clone());
    let result = futures::executor::block_on(
        Client
            .v1()
            .name("hideout-acp")
            .on_receive_notification(
                async move |n: s::SessionNotification, _cx| {
                    on_update(&sh_update, &ev_update, &n);
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                async move |r: s::RequestPermissionRequest,
                            responder: Responder<s::RequestPermissionResponse, V1>,
                            _cx| {
                    on_permission((&sh_perm, &ev_perm, &tx_perm), &r, responder)
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_with(transport, async move |cx| {
                // Commands until the app shuts down, or the engine's side ends (a clean EOF
                // when it exits, a termination on a protocol error).
                let eof = cx.incoming_closed().fuse();
                let ended = cx.terminated().fuse();
                futures::pin_mut!(eof, ended);
                loop {
                    let next = futures::select! {
                        c = rx.next() => c,
                        _ = eof => None,
                        _ = ended => None,
                    };
                    match next {
                        None => break,
                        Some(Cmd::Shutdown { done }) => {
                            cancel_held(&sh_main, None)?;
                            let _ = done.send(());
                            break;
                        }
                        Some(cmd) => handle(cmd, &cx, &sh_main, &ev_main)?,
                    }
                }
                Ok(())
            }),
    );
    if let Err(e) = result {
        log::warn!("acp: connection ended: {}", mask_secrets(&format!("{e:?}")));
    }
}

/// One command from the app. Calls and prompts run as their own tasks, so the dispatch loop
/// never waits on the engine.
fn handle(
    cmd: Cmd,
    cx: &AgentLink,
    shared: &Shared,
    events: &Sink,
) -> Result<(), agent_client_protocol::Error> {
    match cmd {
        Cmd::Call {
            method,
            params,
            reply,
        } => {
            let (cx2, ev) = (cx.clone(), events.clone());
            let opened = params
                .get("sessionId")
                .and_then(Value::as_str)
                .map(str::to_string);
            cx.spawn(async move {
                let r = call(&cx2, method, params).await;
                if matches!(
                    method,
                    Method::NewSession | Method::LoadSession | Method::ResumeSession
                ) {
                    // A load's replay ends here: its held text goes out before the answer.
                    // Only the session that was opened (a new one has no stream yet).
                    if let Some(s) = &opened {
                        ev.flush(s);
                    }
                }
                let _ = reply.send(r);
                Ok(())
            })
        }
        Cmd::Prompt { session, params } => {
            let ev = events.clone();
            // Sent here, in the command loop, and only the answer awaited in the task: sent from
            // the task, a Stop right behind could reach the engine first and be lost (#2083).
            let sent = from_value::<s::PromptRequest>(params).map(|r| cx.send_request(r));
            cx.spawn(async move {
                let answer = match sent {
                    Ok(sent) => answered(sent).await,
                    Err(e) => Err(e),
                };
                let end = match answer {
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
        Cmd::Answer { card, answer: a } => respond(*card, a),
        Cmd::Expire { ticket } => {
            let session = lock(&shared.held).get(&ticket).map(|c| c.session.clone());
            answer(shared, ticket, Answer::Cancelled)?;
            if let Some(session) = session {
                let _ = events.send(EngineEvent::PermissionExpired { session, ticket });
            }
            Ok(())
        }
        Cmd::Cancel { session } => {
            // ACP: every card still waiting is answered `cancelled` before the cancel.
            cancel_held(shared, Some(&session))?;
            let n: s::CancelNotification = serde_json::from_value(json!({"sessionId": session}))
                .map_err(agent_client_protocol::Error::into_internal_error)?;
            cx.send_notification(n)
        }
        Cmd::Shutdown { .. } => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared_with(mode: ModeState) -> Shared {
        let s = Shared::new("default".into(), Duration::from_secs(60));
        s.sessions().insert(
            "s".into(),
            SessionState {
                mode,
                config_id: None,
                model_ok: true,
            },
        );
        s
    }

    fn mode(s: &Shared) -> ModeState {
        s.sessions()["s"].mode.clone()
    }

    #[test]
    fn the_engine_moving_a_session_out_of_safe_mode_makes_it_unsafe() {
        let s = shared_with(ModeState::Safe);
        assert!(!s.reported("s", "default"));
        assert_eq!(mode(&s), ModeState::Safe);
        assert!(s.reported("s", "auto"), "left on its own");
        assert_eq!(mode(&s), ModeState::Unsafe);
        assert!(!mode(&s).may_prompt());
    }

    #[test]
    fn a_users_own_choice_and_a_move_back_to_safe_are_kept() {
        let s = shared_with(ModeState::User("acceptEdits".into()));
        assert!(!s.reported("s", "acceptEdits"));
        assert!(!s.reported("s", "default"), "back to safe is fine");
        assert_eq!(mode(&s), ModeState::Safe);
        let s = shared_with(ModeState::Switching("plan".into()));
        assert!(
            !s.reported("s", "auto"),
            "a switch's answer decides, not older reports"
        );
        assert_eq!(mode(&s), ModeState::Switching("plan".into()));
    }

    #[test]
    fn a_model_off_the_route_holds_prompts_once() {
        let mut s = shared_with(ModeState::Safe);
        s.route = Some(crate::engine::RouteSpec {
            models: vec!["default".into()],
            pin: Some("default".into()),
            ..Default::default()
        });
        assert!(!s.reported_model("s", "default"));
        assert!(s.reported_model("s", "fable"), "left the route by itself");
        assert!(!s.sessions()["s"].may_prompt());
        assert!(!s.reported_model("s", "opus"), "already held: said once");
        let cfg = json!({"sessionUpdate": "config_option_update", "configOptions": [
            {"id": "model", "category": "model", "currentValue": "fable", "options": []}]});
        assert_eq!(reported_model(&cfg), Some("fable".into()));
        assert_eq!(reported_mode(&cfg), None);
        let no_route = shared_with(ModeState::Safe);
        assert!(!no_route.reported_model("s", "fable"));
    }

    #[test]
    fn mode_reports_are_read_from_both_update_kinds() {
        assert_eq!(
            reported_mode(
                &json!({"sessionUpdate": "current_mode_update", "currentModeId": "auto"})
            ),
            Some("auto".into())
        );
        let cfg = json!({"sessionUpdate": "config_option_update", "configOptions": [
            {"id": "mode", "category": "mode", "currentValue": "plan", "options": []}]});
        assert_eq!(reported_mode(&cfg), Some("plan".into()));
        assert_eq!(reported_mode(&json!({"sessionUpdate": "plan"})), None);
    }
}
