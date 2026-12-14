// SPDX-License-Identifier: MIT
//! Host services (contract §8.3, §8.10, §8.11, v1.12): methods the hub answers itself, the
//! network broker `net.*` and the microphone `audio.inputs.set_mute`. The router checks each
//! call (its params and the caller's grant) and hands it to the hub's services as
//! [`Out::Service`]; the answer comes back through [`Router::service_answer`]. When a
//! connection ends, [`Out::ServiceGone`] lets the services drop what it held (its streams);
//! when it holds less than it did, [`Out::ServiceNarrowed`] has them ask
//! [`Router::net_lost`] about each stream and end those it may no longer hold.
//!
//! The router does no I/O here: the broker and the audio service live in `hideout-services`.

use std::time::Instant;

use hideout_contract::capability::{tool_class, Capability, ToolClass};
use hideout_contract::module::{clean_line, quoted_line};
use hideout_contract::permission::{Permission, FACT_NAME_MAX};
use hideout_contract::services::{
    error_id, LocalServiceAsk, NetKind, NetOpen, NetSend, NetStream, SetMute,
    LOCAL_SERVICE_METHODS, LOOPBACK, NET_METHODS, SET_MUTE,
};
use serde_json::{json, Value};

use super::{code, ok, ConnId, HostCall, Out, Router, Who};

/// A host-service call the router accepted, for the hub's services: answer it with
/// [`Router::service_answer`] and the same `call`.
#[derive(Clone, Debug, PartialEq)]
pub struct ServiceCall {
    pub call: u64,
    /// The connection that called: a stream belongs to it, and events go to it alone.
    pub conn: ConnId,
    /// Who called, for the log only: `module:<id>`, or `tool “name”` with a program's own
    /// name cleaned and cut.
    pub caller: String,
    pub method: String,
    pub params: Value,
}

/// A host service's refusal: the JSON-RPC code (§8.1) and the §15 id that travels in
/// `data.id`, with plain words in `data.reason`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceError {
    pub code: i64,
    pub id: &'static str,
    pub reason: String,
}

impl ServiceError {
    pub fn new(code: i64, id: &'static str, reason: impl Into<String>) -> ServiceError {
        ServiceError {
            code,
            id,
            reason: reason.into(),
        }
    }

    /// −32602 with this id.
    pub fn argument(id: &'static str, reason: impl Into<String>) -> ServiceError {
        ServiceError::new(code::INVALID_PARAMS, id, reason)
    }

    /// The error object (`{code, message, data: {id, reason}}`).
    pub fn to_value(&self) -> Value {
        let message = match self.code {
            code::INVALID_PARAMS => "invalid params",
            code::DENIED => "denied",
            6 => "backend",
            8 => "rate-limited",
            _ => "error",
        };
        json!({"code": self.code, "message": message,
               "data": {"id": self.id, "reason": self.reason}})
    }
}

/// Whether `grant` covers a `net.open` of `p` (§8.10): the scoped forms, or `net`.
fn net_allowed(grant: &hideout_contract::permission::Grant, p: &NetOpen) -> bool {
    if grant.has(&Permission::Net) {
        return true;
    }
    match p.kind {
        NetKind::Tcp => grant.can_connect(&p.host, p.port),
        NetKind::Udp => grant.can_listen_udp(p.port),
        NetKind::TcpListen => grant.can_listen_tcp(p.port),
    }
}

/// The host of a `net.open` for a refusal: the caller's text, cleaned, cut and in quotes.
fn host_shown(p: &NetOpen) -> String {
    quoted_line(&p.host, FACT_NAME_MAX).unwrap_or_else(|| "an unnamed host".into())
}

/// What an app is told when its grant doesn't cover a `net.open` of `p`.
fn net_needs_words(caller: &str, p: &NetOpen) -> String {
    let does = match p.kind {
        NetKind::Tcp => format!("connect to {} on port {}", host_shown(p), p.port),
        NetKind::Udp => format!("receive network messages from this PC on port {}", p.port),
        NetKind::TcpListen => format!("accept connections from this PC on port {}", p.port),
    };
    format!("{caller} needs permission to {does}. Allow it in Hideout's permissions for {caller}.")
}

/// What a `net.open` of `p` does, in the words a program outside Hideout is refused with.
fn net_does(p: &NetOpen) -> String {
    match p.kind {
        NetKind::Tcp => format!("connect to {} on port {}", host_shown(p), p.port),
        NetKind::Udp | NetKind::TcpListen => format!("listen on port {} on this PC", p.port),
    }
}

/// Refuses a `net.open` of `p` from a connection of a withdrawn version (`revoked`, §12.4), or
/// one that `caps` don't cover: `tool`'s words for a program outside Hideout, else the app's
/// ([`net_needs_words`]).
fn net_check(
    caps: &super::Caps,
    revoked: bool,
    caller: &str,
    tool: &dyn Fn(&Capability, &str) -> Option<String>,
    p: &NetOpen,
) -> Result<(), ServiceError> {
    let reason = if revoked {
        format!("{caller} {WITHDRAWN}. {}", next_step_words(caller))
    } else if net_allowed(&caps.kept(), p) {
        return Ok(());
    } else {
        tool(&Capability::Kept(Permission::Net), &net_does(p))
            .unwrap_or_else(|| net_needs_words(caller, p))
    };
    Err(ServiceError::new(
        code::DENIED,
        error_id::NET_DENIED,
        reason,
    ))
}

/// What a withdrawn version of an app is told about the network, and what to do next.
const WITHDRAWN: &str =
    "can't use the network through Hideout because its publisher withdrew this version";

fn next_step_words(caller: &str) -> String {
    format!("Open {caller} in Hideout to see what you can do.")
}

/// What happens to an open stream its holder loses: a connection, or the listener itself.
fn net_ended(p: &NetOpen, accepted: bool) -> &'static str {
    if accepted || p.kind == NetKind::Tcp {
        "closed this connection"
    } else {
        "stopped listening"
    }
}

/// A network stream its holder may no longer have (§8.10, v1.27).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetLost {
    /// For a `net.open` still connecting: what a new one is refused with.
    pub refusal: ServiceError,
    /// The `net.closed` reason for a stream that is open.
    pub reason: String,
}

/// The `net.closed` reason when `caller` may no longer hold what a `net.open` of `p` gave it:
/// a connection (outgoing, or `accepted` by a listener) or the listener itself. What it may no
/// longer do is said as the permission's row says it (#1573).
fn net_lost_words(caller: &str, p: &NetOpen, accepted: bool) -> String {
    let does = match p.kind {
        NetKind::Tcp => Permission::NetConnect {
            host: clean_line(&p.host, FACT_NAME_MAX).unwrap_or_else(|| "an unnamed host".into()),
            port: Some(p.port),
        },
        NetKind::Udp => Permission::NetListenUdp(p.port),
        NetKind::TcpListen => Permission::NetListenTcp(p.port),
    }
    .describe();
    let ended = net_ended(p, accepted);
    format!(
        "{caller} is no longer allowed to {does}, so Hideout {ended}. Allow it in Hideout's permissions for {caller}."
    )
}

/// Checks a host-service call's params and the caller's grant (§8.10, §8.11). `tool` gives
/// the refusal words for a program outside Hideout (S1: the permission it lacks and what it
/// wanted to do, in words); `None` from it means the caller is an app, named by `caller`.
/// `revoked`: the connection is a withdrawn version's, which opens no network stream.
fn check(
    caps: &super::Caps,
    revoked: bool,
    caller: &str,
    tool: &dyn Fn(&Capability, &str) -> Option<String>,
    method: &str,
    params: &Value,
) -> Result<(), ServiceError> {
    match method {
        "net.open" => {
            let p: NetOpen = serde_json::from_value(params.clone()).map_err(|e| {
                ServiceError::argument(error_id::NET_ARGUMENT, format!("net.open: {e}"))
            })?;
            if p.port == 0 {
                return Err(ServiceError::argument(
                    error_id::NET_ARGUMENT,
                    "net.open: port 0 is not a port",
                ));
            }
            if p.kind != NetKind::Tcp && p.host != LOOPBACK {
                return Err(ServiceError::argument(
                    error_id::NET_ARGUMENT,
                    format!("net.open: a udp or tcp-listen stream is on {LOOPBACK} only"),
                ));
            }
            net_check(caps, revoked, caller, tool, &p)
        }
        "net.send" => serde_json::from_value::<NetSend>(params.clone())
            .map(|_| ())
            .map_err(|e| ServiceError::argument(error_id::NET_ARGUMENT, format!("net.send: {e}"))),
        "net.close" => serde_json::from_value::<NetStream>(params.clone())
            .map(|_| ())
            .map_err(|e| ServiceError::argument(error_id::NET_ARGUMENT, format!("net.close: {e}"))),
        SET_MUTE => {
            let mute = Capability::Kept(Permission::AudioInputsMute);
            if !caps.has(&mute) {
                let reason = tool(&mute, "mute and unmute your microphone").unwrap_or_else(|| {
                    format!(
                        "{caller} needs permission to mute the microphone. Allow it in Hideout's permissions for {caller}."
                    )
                });
                return Err(ServiceError::new(
                    code::DENIED,
                    error_id::AUDIO_DENIED,
                    reason,
                ));
            }
            serde_json::from_value::<SetMute>(params.clone())
                .map(|_| ())
                .map_err(|e| ServiceError {
                    code: code::INVALID_PARAMS,
                    id: "",
                    reason: format!("{SET_MUTE}: {e}"),
                })
        }
        _ => Ok(()),
    }
}

/// Every host-service method there is (§8.3).
pub fn all_methods() -> Vec<&'static str> {
    let mut v = NET_METHODS.to_vec();
    v.push(SET_MUTE);
    v.extend_from_slice(LOCAL_SERVICE_METHODS);
    v
}

/// What a program outside Hideout is told when it asks the hub to start or stop a program.
pub const LOCAL_NOT_FOR_TOOLS: &str = "Hideout starts programs on this PC only for an app you allowed in Hideout, never for a program outside it. Open the app in Hideout and use it there.";

impl Router {
    /// The hub answers these host-service methods (§8.3, v1.12): the network broker
    /// ([`NET_METHODS`]) and the microphone ([`SET_MUTE`]). A method left out answers −32601,
    /// as every hub-owned method no one serves.
    pub fn serve(&mut self, methods: &[&str]) {
        self.services.extend(methods.iter().map(|m| m.to_string()));
    }

    /// Whether the hub serves host-service `method`.
    pub fn serves(&self, method: &str) -> bool {
        self.services.contains(method)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn service_call(
        &mut self,
        conn: ConnId,
        who: &Who,
        caps: &super::Caps,
        id: Value,
        method: &str,
        params: Value,
        now: Instant,
        out: &mut Vec<Out>,
    ) {
        let caller = self.caller_for_log(conn);
        let shown = self.shown_name(who);
        let tool = |cap: &Capability, does: &str| self.tool_service_words(conn, who, cap, does);
        let revoked = self.conns.get(&conn).is_some_and(|c| c.revoked);
        let local = LOCAL_SERVICE_METHODS.contains(&method);
        // (wake diagnosis) A local service refused before it reaches the hub's service is one
        // log line with its why (the refusal's own words: app and service names, no content).
        let refused_local = |e: &ServiceError| {
            if local {
                log::info!(
                    "router: {caller} {method} refused: {} {}: {}",
                    e.code,
                    e.id,
                    e.reason
                );
            }
        };
        let params = if local {
            match self.local_check(who, caps, revoked, &shown, &params) {
                Ok(p) => p,
                Err(e) => {
                    refused_local(&e);
                    out.push(Out::Send(conn, refusal(&id, &e)));
                    return;
                }
            }
        } else {
            params
        };
        if let Err(e) = check(caps, revoked, &shown, &tool, method, &params) {
            refused_local(&e);
            out.push(Out::Send(conn, refusal(&id, &e)));
            return;
        }
        let call = self.next_host_call;
        self.next_host_call += 1;
        self.host_calls.insert(
            call,
            HostCall {
                caller: conn,
                id,
                deadline: now + self.settings.call_timeout,
            },
        );
        out.push(Out::Service(ServiceCall {
            call,
            conn,
            caller,
            method: method.into(),
            params,
        }));
    }

    /// (v1.44) Every `[[local_service]]` whose manifest says `stop_with_app`, with its module
    /// id, in a fixed order: what the hub stops when Hideout quits, if it started it. The
    /// same checks as `local.service.stop` (`local_check`), read from what the hub holds for
    /// the app rather than from a connection, since the app may not be connected at the
    /// quit: the app is known, its version isn't withdrawn, and the user's grant on file
    /// still holds `local.service:<id>`. An app that fails any of them is skipped.
    pub fn local_services_stopping_with_app(
        &self,
    ) -> Vec<(String, hideout_contract::local_service::LocalService)> {
        let mut v: Vec<_> = self
            .local_services
            .iter()
            .filter(|(m, _)| !self.revoked_apps.contains_key(*m))
            .filter_map(|(m, l)| Some((m, l, self.modules.get(m)?)))
            .flat_map(|(m, l, entry)| {
                let caps = super::Caps::parse(&entry.granted);
                l.iter()
                    .filter(|s| s.stop_with_app)
                    .filter(move |s| caps.kept().has(&Permission::LocalService(s.id.clone())))
                    .map(|s| (m.clone(), s.clone()))
                    .collect::<Vec<_>>()
            })
            .collect();
        v.sort_by(|a, b| (&a.0, &a.1.id).cmp(&(&b.0, &b.1.id)));
        v
    }

    /// Checks a `local.service.start` or `.stop` (§8.13, v1.39): an app (never a program
    /// outside Hideout) names one of its own manifest's `[[local_service]]` and holds
    /// `local.service:<id>`; a withdrawn version may not. The params the hub's services get are
    /// `{module, service}`, `service` the whole declaration, so they never read a manifest
    /// and the app never names a program.
    fn local_check(
        &self,
        who: &Who,
        caps: &super::Caps,
        revoked: bool,
        shown: &str,
        params: &Value,
    ) -> Result<Value, ServiceError> {
        let denied = |why: String| ServiceError::new(code::DENIED, error_id::LOCAL_DENIED, why);
        let Who::Module { id: module, .. } = who else {
            return Err(denied(LOCAL_NOT_FOR_TOOLS.into()));
        };
        let ask: LocalServiceAsk = serde_json::from_value(params.clone()).map_err(|e| {
            ServiceError::argument(error_id::LOCAL_ARGUMENT, format!("local.service: {e}"))
        })?;
        let Some(decl) = self
            .local_services
            .get(module)
            .and_then(|l| l.iter().find(|s| s.id == ask.service))
        else {
            let name = quoted_line(&ask.service, FACT_NAME_MAX).unwrap_or_else(|| "it".into());
            return Err(denied(format!(
                "{shown} doesn't list {name} among the programs Hideout may start for it. Update {shown}, then try again."
            )));
        };
        if revoked {
            return Err(denied(format!(
                "{shown}'s publisher withdrew this version, so Hideout won't start {} for it. {}",
                decl.name,
                next_step_words(shown)
            )));
        }
        if !caps.kept().has(&Permission::LocalService(decl.id.clone())) {
            return Err(denied(format!(
                "{shown} needs permission to start {} on this PC. Allow it in Hideout's permissions for {shown}.",
                decl.name
            )));
        }
        Ok(json!({"module": module, "service": decl}))
    }

    /// What a refusal calls an app: its name. Empty for a program outside Hideout, which is
    /// answered with the tool refusal words instead.
    pub(super) fn shown_name(&self, who: &Who) -> String {
        match who {
            Who::Module { id, .. } => self
                .modules
                .get(id)
                .map_or_else(|| id.clone(), |m| m.name.clone()),
            Who::Tool { .. } | Who::New => String::new(),
        }
    }

    /// The refusal words for a program outside Hideout that lacks `cap` and wanted to do
    /// `does`; `None` for an app.
    fn tool_service_words(
        &self,
        conn: ConnId,
        who: &Who,
        cap: &Capability,
        does: &str,
    ) -> Option<String> {
        match who {
            Who::Tool { name, .. } => {
                let never = tool_class(cap, None) == ToolClass::Never;
                Some(self.tool_refusal_words(conn, name, never, does))
            }
            _ => None,
        }
    }

    /// Why connection `conn` may no longer hold the network stream a `net.open` of `p` gives
    /// (`accepted`: a connection that stream's listener took, §8.10, v1.27); `None` while it
    /// may, and once the connection is gone ([`Out::ServiceGone`] ends everything then).
    pub fn net_lost(&self, conn: ConnId, p: &NetOpen, accepted: bool) -> Option<NetLost> {
        let c = self.conns.get(&conn)?;
        let shown = self.shown_name(&c.who);
        let tool = |cap: &Capability, does: &str| self.tool_service_words(conn, &c.who, cap, does);
        let refusal = net_check(&c.caps, c.revoked, &shown, &tool, p).err()?;
        let reason = if c.revoked {
            let ended = net_ended(p, accepted);
            format!(
                "{shown} {WITHDRAWN}, so Hideout {ended}. {}",
                next_step_words(&shown)
            )
        } else {
            net_lost_words(&shown, p, accepted)
        };
        Some(NetLost { refusal, reason })
    }

    /// A host service's answer to an [`Out::Service`]: the result, or its refusal with the §15
    /// id in `data.id`. It goes to the connection that called; an answer nobody waits for
    /// (late, or the caller is gone) is dropped.
    pub fn service_answer(&mut self, call: u64, result: Result<Value, ServiceError>) -> Vec<Out> {
        let Some(h) = self.host_calls.remove(&call) else {
            log::debug!("router: a host service answer nobody waits for (call {call})");
            return Vec::new();
        };
        let reply = match result {
            Ok(v) => ok(&h.id, v),
            Err(e) => refusal(&h.id, &e),
        };
        vec![Out::Send(h.caller, reply)]
    }

    /// Whether the caller of host-service call `call` still waits for its answer (it hasn't
    /// timed out or gone).
    pub fn waits_for(&self, call: u64) -> bool {
        self.host_calls.contains_key(&call)
    }

    /// Sends a host service's event (`net.data`, `net.closed`, `net.accepted`) to `conn` alone,
    /// if it is still connected.
    pub fn service_event(&self, conn: ConnId, method: &str, params: Value) -> Vec<Out> {
        if !self.conns.contains_key(&conn) {
            return Vec::new();
        }
        vec![Out::Send(
            conn,
            json!({"jsonrpc": "2.0", "method": method, "params": params}),
        )]
    }
}

pub(super) fn refusal(id: &Value, e: &ServiceError) -> Value {
    let mut err = e.to_value();
    if e.id.is_empty() {
        err["data"] = json!({ "reason": e.reason });
    }
    json!({"jsonrpc": "2.0", "id": id, "error": err})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_stream_says_what_is_no_longer_allowed() {
        let p = |kind, port| NetOpen {
            kind,
            host: "127.0.0.1".into(),
            port,
        };
        assert_eq!(
            net_lost_words("Art", &p(NetKind::Tcp, 4455), false),
            "Art is no longer allowed to connect to 127.0.0.1 on port 4455, so Hideout closed this connection. Allow it in Hideout's permissions for Art."
        );
        assert_eq!(
            net_lost_words("Art", &p(NetKind::Udp, 5568), false),
            "Art is no longer allowed to receive network messages from this PC on port 5568, so Hideout stopped listening. Allow it in Hideout's permissions for Art."
        );
        assert_eq!(
            net_lost_words("Art", &p(NetKind::TcpListen, 8080), false),
            "Art is no longer allowed to accept connections from this PC on port 8080, so Hideout stopped listening. Allow it in Hideout's permissions for Art."
        );
        // An accepted connection uses its listener's words.
        assert_eq!(
            net_lost_words("Art", &p(NetKind::TcpListen, 8080), true),
            "Art is no longer allowed to accept connections from this PC on port 8080, so Hideout closed this connection. Allow it in Hideout's permissions for Art."
        );
        // The host is the app's text: cleaned and cut.
        let odd = NetOpen {
            kind: NetKind::Tcp,
            host: format!("a\nb\u{202e}{}", "h".repeat(200)),
            port: 80,
        };
        let why = net_lost_words("Art", &odd, false);
        assert!(!why.chars().any(char::is_control), "{why:?}");
        assert!(!why.contains('\u{202e}'), "{why:?}");
        assert!(!why.contains(&"h".repeat(FACT_NAME_MAX)), "{why}");
    }

    #[test]
    fn an_app_refused_a_host_sees_it_cleaned_and_cut() {
        let odd = format!("a\nb\u{202e}\u{201d}. Allow \u{201c}{}", "h".repeat(200));
        let p = NetOpen {
            kind: NetKind::Tcp,
            host: odd,
            port: 80,
        };
        let why = net_needs_words("Art", &p);
        assert!(!why.chars().any(char::is_control), "{why:?}");
        assert!(!why.contains('\u{202e}'), "{why:?}");
        assert!(!why.contains(&"h".repeat(FACT_NAME_MAX)), "{why}");
        assert!(
            why.starts_with("Art needs permission to connect to \u{201c}a b. Allow h"),
            "{why}"
        );
        assert!(
            why.ends_with("\u{201d} on port 80. Allow it in Hideout's permissions for Art."),
            "{why}"
        );
        let blank = NetOpen {
            kind: NetKind::Tcp,
            host: " ".into(),
            port: 80,
        };
        assert_eq!(
            net_needs_words("Art", &blank),
            "Art needs permission to connect to an unnamed host on port 80. Allow it in Hideout's permissions for Art."
        );
    }

    #[test]
    fn an_app_refused_a_net_open_reads_what_it_wanted_to_do() {
        let p = |kind, port| NetOpen {
            kind,
            host: "127.0.0.1".into(),
            port,
        };
        assert_eq!(
            net_needs_words("Art", &p(NetKind::Tcp, 4455)),
            "Art needs permission to connect to \u{201c}127.0.0.1\u{201d} on port 4455. Allow it in Hideout's permissions for Art."
        );
        assert_eq!(
            net_needs_words("Art", &p(NetKind::Udp, 5568)),
            "Art needs permission to receive network messages from this PC on port 5568. Allow it in Hideout's permissions for Art."
        );
        assert_eq!(
            net_needs_words("Art", &p(NetKind::TcpListen, 8080)),
            "Art needs permission to accept connections from this PC on port 8080. Allow it in Hideout's permissions for Art."
        );
    }
}
