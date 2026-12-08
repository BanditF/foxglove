//! Write Hideout modules in Rust (docs/hideout-contract.md §7.5, §7.6, §8).
//!
//! A module is a program the hub starts with `HIDEOUT_PIPE`, `HIDEOUT_TOKEN` and
//! `HIDEOUT_INSTANCE` set. It connects to the router pipe and speaks JSON-RPC 2.0, one message per
//! line (§8.1). [`Session`] is the module's side of that wire, over any reader and writer: the
//! pipe ([`connect_env`]), or an in-process buffer in tests.
//!
//! - Calls the module makes are typed: [`Session::initialize`], [`Session::register`],
//!   [`Session::ui_register`], [`Session::ready`], [`Session::ui_patch`], [`Session::idle`], ...
//!   Each request returns its id; [`Session::call`] blocks for the answer.
//! - Calls the hub makes (`module.drain`, `state.export`/`state.import`, `ui.event`,
//!   `channel.create`, ...) go to a [`Handler`], with params parsed into the contract's types.
//!   [`Session::handle`] answers them; [`Session::run`] loops over the wire until it closes.
//!
//! The Foxglove v1 [`crate::Plugin`] API is unchanged; this is the Hideout contract beside it.
//!
//! ```no_run
//! use foxglove_plugin::hideout::{connect_env, Handler, InitializeModule};
//! struct Art;
//! impl Handler for Art {}
//! let (mut session, launch) = connect_env().unwrap();
//! session.call_initialize(&InitializeModule {
//!     id: "example.art".into(), version: "0.1.0".into(), instance: launch.instance.clone(),
//!     token: launch.token.clone(), hub: "1.0".into(), api: Default::default(),
//! }, &mut Art).unwrap();
//! session.run(&mut Art).unwrap();
//! ```

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};

/// `module.grants` (H -> M, v1.22): an Allow widened what the module holds while it runs.
pub use foxglove_plugin_api::hideout::messages::MODULE_GRANTS;
pub use foxglove_plugin_api::hideout::messages::{
    ActionInvoke, ChannelCreate, ChannelOpen, ChannelOpened, DrainReason, DrainResult, HubNotify,
    InitializeModule, ModuleDrain, ModuleReady, ModuleRegister, NotifyLevel, PatchOp, PatchOpKind,
    RegisterResult, SettingsSet, UiAssetPut, UiEvent, UiPatch, UiWindowOpen,
};
pub use foxglove_plugin_api::hideout::messages::{ChannelClosed, CHANNEL_CLOSED};
/// Child pages (§5.10, v1.33): the list under a `page` panel and the pages its rows open;
/// (v1.38) a row's one action and `ui.child.action`, its confirmed press, which arrives at
/// [`Handler::call`].
pub use foxglove_plugin_api::hideout::messages::{
    ChildGroup, ChildOpened, ChildRow, Mark, RowAction, UiChildAction, UiChildGone, UiChildOpen,
    UiChildSet, UiChildren,
};
pub use foxglove_plugin_api::hideout::panel::{Node, Panel, Register};

/// The most a message may be on the wire (§8.1).
pub const MAX_MESSAGE: usize = 256 * 1024;

/// The error codes of §8.1.
pub mod code {
    pub const PARSE: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL: i64 = -32603;
    pub const UNSUPPORTED: i64 = 1;
    pub const DISCONNECTED: i64 = 2;
    pub const BUSY: i64 = 3;
    pub const TIMEOUT: i64 = 4;
    pub const DENIED: i64 = 5;
    pub const BACKEND: i64 = 6;
    pub const VERSION: i64 = 7;
    pub const RATE_LIMITED: i64 = 8;
}

/// A JSON-RPC error, either side's. `data.reason` is plain words for the UI (§8.1).
#[derive(Clone, Debug, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> RpcError {
        RpcError {
            code,
            message: message.into(),
            data: None,
        }
    }

    /// A refusal with a plain-words reason for the UI.
    pub fn refused(code: i64, message: impl Into<String>, reason: impl Into<String>) -> RpcError {
        RpcError {
            data: Some(json!({ "reason": reason.into() })),
            ..RpcError::new(code, message)
        }
    }

    fn from_value(v: &Value) -> RpcError {
        RpcError {
            code: v
                .get("code")
                .and_then(Value::as_i64)
                .unwrap_or(code::INTERNAL),
            message: v
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            data: v.get("data").cloned(),
        }
    }

    fn to_value(&self) -> Value {
        let mut e = json!({ "code": self.code, "message": self.message });
        if let Some(data) = &self.data {
            e["data"] = data.clone();
        }
        e
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "error {}: {}", self.code, self.message)
    }
}

impl std::error::Error for RpcError {}

/// What went wrong on the module's side of the wire.
#[derive(Debug)]
pub enum SessionError {
    Io(io::Error),
    /// The hub answered with an error.
    Rpc(RpcError),
    /// A line that isn't a JSON-RPC 2.0 message, or a result of the wrong shape.
    Protocol(String),
    /// The pipe closed (the hub went: §7.9 grace applies).
    Closed,
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            SessionError::Io(e) => write!(f, "pipe: {e}"),
            SessionError::Rpc(e) => write!(f, "{e}"),
            SessionError::Protocol(e) => write!(f, "protocol: {e}"),
            SessionError::Closed => write!(f, "the hub closed the pipe"),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<io::Error> for SessionError {
    fn from(e: io::Error) -> SessionError {
        SessionError::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, SessionError>;

/// The hub's calls on a module. Every method has a default: a module overrides what it supports.
/// Params arrive parsed into the contract's types; params that don't parse answer -32602 before
/// the handler is called.
pub trait Handler {
    /// `module.drain` (§7.6): `Done`, or `Busy` with a reason; when busy, send
    /// [`Session::idle`] once the work ends, and the hub drains again.
    fn drain(&mut self, _drain: ModuleDrain) -> std::result::Result<DrainResult, RpcError> {
        Ok(DrainResult::Done)
    }
    /// `state.export` (handover): the blob for the next instance, at most 256 KiB, or `None`.
    fn state_export(&mut self) -> std::result::Result<Option<Value>, RpcError> {
        Ok(None)
    }
    /// `state.import {blob, from_version}` on the new instance.
    fn state_import(&mut self, _params: Value) -> std::result::Result<Value, RpcError> {
        Ok(json!({}))
    }
    /// `ui.event` from one of the module's panels.
    fn ui_event(&mut self, _event: UiEvent) -> std::result::Result<Value, RpcError> {
        Ok(json!({}))
    }
    /// `ui.child.open` (§5.10, v1.33): the title and tree of a child page, or with `new` a new
    /// child. Only a module that sends [`Session::ui_children`] is asked.
    fn child_open(&mut self, _open: UiChildOpen) -> std::result::Result<ChildOpened, RpcError> {
        Err(RpcError::new(code::UNSUPPORTED, "no child pages"))
    }
    /// `ui.window.open`.
    fn window_open(&mut self, _open: UiWindowOpen) -> std::result::Result<Value, RpcError> {
        Ok(json!({}))
    }
    /// `action.invoke` (a key, the tray, the palette, a panel).
    fn action(&mut self, _action: ActionInvoke) -> std::result::Result<Value, RpcError> {
        Ok(json!({}))
    }
    /// `settings.get`: the module's settings.
    fn settings_get(&mut self, _params: Value) -> std::result::Result<Value, RpcError> {
        Ok(json!({}))
    }
    /// `settings.set {name, value}`.
    fn settings_set(&mut self, _set: SettingsSet) -> std::result::Result<Value, RpcError> {
        Ok(json!({}))
    }
    /// `channel.create` (§8.4): make a one-time pipe for `consumer` and answer `{pipe}`; see
    /// `crate::channel::ChannelPipe` (current-user ACL, Windows).
    fn channel_create(&mut self, _create: ChannelCreate) -> std::result::Result<Value, RpcError> {
        Err(RpcError::new(code::UNSUPPORTED, "no channels"))
    }
    /// `module.exit`: finish up and exit with code 0.
    fn exit(&mut self) {}
    /// Any other notification (`facts.changed`, ...).
    fn notification(&mut self, _method: &str, _params: Value) {}
    /// Any other request: a provided method (`example.art.status`, ...).
    fn call(&mut self, method: &str, _params: Value) -> std::result::Result<Value, RpcError> {
        Err(RpcError::new(
            code::METHOD_NOT_FOUND,
            format!("no method {method}"),
        ))
    }
}

/// What [`Session::handle`] did with one incoming message.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    /// The answer to one of the module's requests, with the method it was for.
    Response {
        id: i64,
        method: String,
        outcome: std::result::Result<Value, RpcError>,
    },
    /// A hub request, answered.
    Answered { method: String },
    /// A hub notification, handled.
    Notified { method: String },
}

/// The launch values the hub sets (§7.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub pipe: String,
    pub token: String,
    pub instance: String,
}

impl Launch {
    pub fn from_env() -> Option<Launch> {
        let var = |k| std::env::var(k).ok().filter(|v: &String| !v.is_empty());
        Some(Launch {
            pipe: var("HIDEOUT_PIPE")?,
            token: var("HIDEOUT_TOKEN")?,
            instance: var("HIDEOUT_INSTANCE")?,
        })
    }
}

/// The router pipe's name for a user (§8.2): `\\.\pipe\hideout-<user>`, keeping ASCII letters,
/// digits, `-` and `_` of the name.
pub fn router_pipe_name(user: &str) -> String {
    let user: String = user
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    format!(r"\\.\pipe\hideout-{user}")
}

/// Opens a named pipe as a client: the router pipe, or a channel pipe a provider made. It asks
/// for read and write without `FILE_APPEND_DATA` (on a pipe, the right to create an instance),
/// the rights a module in an AppContainer is given on the router pipe (contract §7.7).
pub fn open_pipe(name: &str) -> io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_GENERIC_READ | FILE_GENERIC_WRITE without FILE_APPEND_DATA (0x4).
        o.access_mode(0x0012_019B);
        // SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION (std sets the first): a server may
        // learn who connected, never act as the module (#1089 re-check).
        o.security_qos_flags(0x0001_0000);
    }
    o.open(name)
}

/// Fails unless the process serving `pipe` (a connected client end) is `hub`, the hub's pid
/// from `HIDEOUT_HUB_PID` (contract §7.5): a module never talks to a squatter.
pub fn check_server(pipe: &std::fs::File, hub: u32) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
        let mut pid = 0u32;
        // SAFETY: an open pipe handle owned by `pipe`.
        if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle() as _, &mut pid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if pid != hub {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("the pipe is served by pid {pid}, not the hub's {hub}: nothing sent"),
            ));
        }
    }
    #[cfg(not(windows))]
    let _ = (pipe, hub);
    Ok(())
}

/// The module's connection to the router pipe: on Windows an overlapped handle (a clone can
/// write while another thread blocks in `read`), elsewhere a [`std::fs::File`].
#[cfg(windows)]
pub type ModulePipe = crate::channel::ChannelConn;
/// The module's connection to the router pipe (see the Windows type).
#[cfg(not(windows))]
pub type ModulePipe = std::fs::File;

/// Opens the router pipe the hub named for a module that reads on one thread and writes on
/// another, and returns two handles to the one connection (read, write). On Windows the pipe
/// is opened with `FILE_FLAG_OVERLAPPED`: a synchronous handle serialises I/O per file object,
/// so a reader blocked in `ReadFile` would starve every write on the same pipe (the hub then
/// drops a module that cannot send, #1347). Nothing is sent, the token least of all, until the
/// pipe is known to be the hub's own when `HIDEOUT_HUB_PID` says who that is (contract §7.5).
pub fn connect_pipe(pipe: &str) -> io::Result<(ModulePipe, ModulePipe)> {
    let hub = std::env::var("HIDEOUT_HUB_PID")
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok());
    #[cfg(windows)]
    {
        let conn = crate::channel::connect_router_opt(pipe, hub)?;
        Ok((conn.clone(), conn))
    }
    #[cfg(not(windows))]
    {
        let file = open_pipe(pipe)?;
        if let Some(hub) = hub {
            check_server(&file, hub)?;
        }
        Ok((file.try_clone()?, file))
    }
}

/// Connects to the router pipe the hub named at launch.
pub fn connect_env() -> io::Result<(Session<BufReader<ModulePipe>, ModulePipe>, Launch)> {
    let launch = Launch::from_env().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "HIDEOUT_PIPE, HIDEOUT_TOKEN and HIDEOUT_INSTANCE are not set: the hub starts modules",
        )
    })?;
    let (read, write) = connect_pipe(&launch.pipe)?;
    Ok((Session::new(BufReader::new(read), write), launch))
}

/// The module's side of one JSON-RPC connection.
pub struct Session<R, W> {
    reader: R,
    writer: W,
    next_id: i64,
    pending: HashMap<i64, String>,
    /// The params of each `facts.subscribe` not answered yet, by request id.
    subscribing: HashMap<i64, Value>,
    /// The params of each `facts.subscribe` the hub denied: sent again on `module.grants`.
    denied_subs: Vec<Value>,
    /// The params of each live subscription, by the hub's subscription id: one the hub ends
    /// (`module.grants {ended}`) goes back to the denied ones.
    live_subs: HashMap<u64, Value>,
}

/// Denied subscriptions a session keeps to send again (the oldest goes first).
const MAX_DENIED_SUBS: usize = 64;

impl<R: BufRead, W: Write> Session<R, W> {
    pub fn new(reader: R, writer: W) -> Session<R, W> {
        Session {
            reader,
            writer,
            next_id: 1,
            pending: HashMap::new(),
            subscribing: HashMap::new(),
            denied_subs: Vec::new(),
            live_subs: HashMap::new(),
        }
    }

    /// The writer (in tests: what the module sent).
    pub fn writer_mut(&mut self) -> &mut W {
        &mut self.writer
    }

    /// Requests sent and not answered yet, by id.
    pub fn pending(&self) -> &HashMap<i64, String> {
        &self.pending
    }

    fn write(&mut self, msg: &Value) -> Result<()> {
        let mut line =
            serde_json::to_vec(msg).map_err(|e| SessionError::Protocol(e.to_string()))?;
        if line.len() > MAX_MESSAGE {
            return Err(SessionError::Protocol(format!(
                "a message is at most {MAX_MESSAGE} bytes"
            )));
        }
        line.push(b'\n');
        self.writer.write_all(&line)?;
        self.writer.flush()?;
        Ok(())
    }

    /// Sends a request and returns its id; the answer comes back through [`Session::handle`].
    pub fn request(&mut self, method: &str, params: impl Serialize) -> Result<i64> {
        let id = self.next_id;
        self.next_id += 1;
        let params = to_value(params)?;
        self.write(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        self.pending.insert(id, method.to_string());
        if method == "facts.subscribe" {
            self.subscribing.insert(id, params);
        } else if method == "facts.unsubscribe" {
            if let Some(n) = params.get("subscription").and_then(Value::as_u64) {
                self.live_subs.remove(&n);
            }
        }
        Ok(id)
    }

    /// `facts.subscribe {pattern}`. One the hub denies (the user has not allowed it yet) is
    /// kept and sent again by itself when the hub says the module's grants widened
    /// (`module.grants`, v1.22): the new answer arrives as another [`Incoming::Response`].
    pub fn subscribe(&mut self, pattern: &str) -> Result<i64> {
        self.request("facts.subscribe", json!({ "pattern": pattern }))
    }

    /// The `facts.subscribe` params the hub denied and that wait for an Allow.
    pub fn denied_subscriptions(&self) -> &[Value] {
        &self.denied_subs
    }

    /// Forgets the denied or hub-ended `facts.subscribe {pattern}` that waits for an Allow: the
    /// module no longer wants it, so it is not asked for again. Returns whether one waited.
    pub fn forget_denied(&mut self, pattern: &str) -> bool {
        let before = self.denied_subs.len();
        self.denied_subs
            .retain(|p| p.get("pattern").and_then(Value::as_str) != Some(pattern));
        self.denied_subs.len() != before
    }

    /// `module.grants` arrived: every denied subscription is asked for once more. One that is
    /// denied again waits for the next `module.grants`; nothing is sent on a timer.
    fn resubscribe(&mut self) -> Result<()> {
        let mut again = std::mem::take(&mut self.denied_subs);
        while !again.is_empty() {
            let params = again.remove(0);
            if let Err(e) = self.request("facts.subscribe", params.clone()) {
                // Not sent: these still wait for the next `module.grants`.
                self.denied_subs.push(params);
                self.denied_subs.append(&mut again);
                return Err(e);
            }
        }
        Ok(())
    }

    fn keep_denied(&mut self, params: Value) {
        if !self.denied_subs.contains(&params) {
            if self.denied_subs.len() >= MAX_DENIED_SUBS {
                self.denied_subs.remove(0);
            }
            self.denied_subs.push(params);
        }
    }

    /// `module.grants`: subscriptions the hub ended wait for the next Allow; after an Allow
    /// the waiting ones are asked for again.
    fn grants_changed(&mut self, params: &Value) -> Result<()> {
        let list = |k: &str| params.get(k).and_then(Value::as_array);
        for n in list("ended").into_iter().flatten() {
            if let Some(p) = n.as_u64().and_then(|n| self.live_subs.remove(&n)) {
                self.keep_denied(p);
            }
        }
        if list("added").is_some_and(|a| !a.is_empty()) {
            self.resubscribe()?;
        }
        Ok(())
    }

    /// Sends a notification (no answer).
    pub fn notify(&mut self, method: &str, params: impl Serialize) -> Result<()> {
        let params = to_value(params)?;
        self.write(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    /// `initialize` (§7.5 step 2): first on the connection.
    pub fn initialize(&mut self, params: &InitializeModule) -> Result<i64> {
        self.request("initialize", params)
    }

    /// `module.register {methods, facts, channels, apis}` (§7.5 step 4).
    pub fn register(&mut self, params: &ModuleRegister) -> Result<i64> {
        self.request("module.register", params)
    }

    /// `ui.register {instance, panels}` (§5.2).
    pub fn ui_register(&mut self, params: &Register) -> Result<i64> {
        self.request("ui.register", params)
    }

    /// `module.ready {instance}` (§7.5 step 5): only now does the router send traffic.
    pub fn ready(&mut self, instance: &str) -> Result<()> {
        self.notify(
            "module.ready",
            ModuleReady {
                instance: instance.to_string(),
            },
        )
    }

    /// `ui.patch {panel, ops}` (§5.3).
    pub fn ui_patch(&mut self, params: &UiPatch) -> Result<()> {
        self.notify("ui.patch", params)
    }

    /// `ui.children` (§5.10, v1.33): the list under a `page` panel; it replaces the one before.
    pub fn ui_children(&mut self, params: &UiChildren) -> Result<()> {
        self.notify("ui.children", params)
    }

    /// `ui.child.gone` (§5.10, v1.38): a child's thing is gone, however it went; the hub closes
    /// and forgets every tab of it.
    pub fn ui_child_gone(&mut self, params: &UiChildGone) -> Result<()> {
        self.notify("ui.child.gone", params)
    }

    /// `ui.child.set` (§5.10, v1.33): replaces the tree of one open child page.
    pub fn ui_child_set(&mut self, params: &UiChildSet) -> Result<()> {
        self.notify("ui.child.set", params)
    }

    /// `ui.asset.put {hash, mime, data}`.
    pub fn asset_put(&mut self, params: &UiAssetPut) -> Result<i64> {
        self.request("ui.asset.put", params)
    }

    /// `hub.notify {title, body, level}`.
    pub fn hub_notify(&mut self, params: &HubNotify) -> Result<i64> {
        self.request("hub.notify", params)
    }

    /// `module.idle` (§7.6): the work a `busy` drain waited for has ended.
    pub fn idle(&mut self) -> Result<()> {
        self.notify("module.idle", json!({}))
    }

    /// `facts.set {key, value}`.
    pub fn set_fact(&mut self, params: Value) -> Result<i64> {
        self.request("facts.set", params)
    }

    /// `channel.open {module, channel}` (§8.4): the answer is a [`ChannelOpened`].
    pub fn channel_open(&mut self, params: &ChannelOpen) -> Result<i64> {
        self.request("channel.open", params)
    }

    /// Handles one line from the hub: an answer to a request, or a hub call for `handler`.
    pub fn handle_line(&mut self, line: &str, handler: &mut dyn Handler) -> Result<Incoming> {
        let msg: Value =
            serde_json::from_str(line).map_err(|e| SessionError::Protocol(e.to_string()))?;
        self.handle(msg, handler)
    }

    /// Handles one message from the hub.
    pub fn handle(&mut self, msg: Value, handler: &mut dyn Handler) -> Result<Incoming> {
        if msg.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Err(SessionError::Protocol("jsonrpc must be \"2.0\"".into()));
        }
        let Some(method) = msg.get("method").and_then(Value::as_str) else {
            let id = msg
                .get("id")
                .and_then(Value::as_i64)
                .ok_or_else(|| SessionError::Protocol("a response without an id".into()))?;
            let method = self
                .pending
                .remove(&id)
                .ok_or_else(|| SessionError::Protocol(format!("no request {id} is waiting")))?;
            let subscribed = self.subscribing.remove(&id);
            let outcome = match (msg.get("result"), msg.get("error")) {
                (Some(r), None) => Ok(r.clone()),
                (None, Some(e)) => Err(RpcError::from_value(e)),
                _ => return Err(SessionError::Protocol("one of result and error".into())),
            };
            if let Some(params) = subscribed {
                match &outcome {
                    Ok(r) => {
                        if let Some(n) = r.get("subscription").and_then(Value::as_u64) {
                            self.live_subs.insert(n, params);
                        }
                    }
                    Err(e) if e.code == code::DENIED => self.keep_denied(params),
                    Err(_) => {}
                }
            }
            return Ok(Incoming::Response {
                id,
                method,
                outcome,
            });
        };
        let method = method.to_string();
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
        let Some(id) = msg.get("id").cloned() else {
            match method.as_str() {
                "module.exit" => handler.exit(),
                MODULE_GRANTS => {
                    self.grants_changed(&params)?;
                    handler.notification(&method, params);
                }
                // (v1.24) A consumer lost a channel: the pipes `channel::serve` made for it
                // end here; the handler still hears of it, for pipes it made itself.
                CHANNEL_CLOSED => {
                    if let Ok(p) = serde_json::from_value::<ChannelClosed>(params.clone()) {
                        crate::channel::close_revoked(&p.channel, p.consumer_pid);
                    }
                    handler.notification(&method, params);
                }
                _ => handler.notification(&method, params),
            }
            return Ok(Incoming::Notified { method });
        };
        let outcome = dispatch(handler, &method, params);
        self.respond(id, outcome)?;
        Ok(Incoming::Answered { method })
    }

    /// Answers the hub's request `id`. [`Session::handle`] does this itself; a module that
    /// runs a call elsewhere (a worker, so the link stays free) sends the answer here later.
    pub fn respond(
        &mut self,
        id: Value,
        outcome: std::result::Result<Value, RpcError>,
    ) -> Result<()> {
        let reply = match outcome {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e.to_value()}),
        };
        self.write(&reply)
    }

    /// Reads the next line from the hub; `None` when the pipe closed.
    pub fn read_line(&mut self) -> Result<Option<String>> {
        let mut line = String::new();
        let n = (&mut self.reader)
            .take(MAX_MESSAGE as u64 + 2)
            .read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        Ok(Some(line))
    }

    /// Sends a request and waits for its answer, handling hub calls that arrive meanwhile.
    pub fn call(
        &mut self,
        method: &str,
        params: impl Serialize,
        handler: &mut dyn Handler,
    ) -> Result<Value> {
        let id = self.request(method, params)?;
        loop {
            let line = self.read_line()?.ok_or(SessionError::Closed)?;
            if line.trim().is_empty() {
                continue;
            }
            if let Incoming::Response {
                id: got, outcome, ..
            } = self.handle_line(&line, handler)?
            {
                if got == id {
                    return outcome.map_err(SessionError::Rpc);
                }
            }
        }
    }

    /// [`Session::call`] with a typed answer.
    pub fn call_typed<T: DeserializeOwned>(
        &mut self,
        method: &str,
        params: impl Serialize,
        handler: &mut dyn Handler,
    ) -> Result<T> {
        let value = self.call(method, params, handler)?;
        serde_json::from_value(value).map_err(|e| SessionError::Protocol(e.to_string()))
    }

    /// `initialize`, waiting for the result (`granted`, `settings_dir`, `data_dir`, ...).
    pub fn call_initialize(
        &mut self,
        params: &InitializeModule,
        handler: &mut dyn Handler,
    ) -> Result<Value> {
        self.call("initialize", params, handler)
    }

    /// `module.register`, waiting for what the hub refused.
    pub fn call_register(
        &mut self,
        params: &ModuleRegister,
        handler: &mut dyn Handler,
    ) -> Result<RegisterResult> {
        self.call_typed("module.register", params, handler)
    }

    /// Answers hub calls until the pipe closes or `module.exit` arrives.
    pub fn run(&mut self, handler: &mut dyn Handler) -> Result<()> {
        while let Some(line) = self.read_line()? {
            if line.trim().is_empty() {
                continue;
            }
            if let Incoming::Notified { method } = self.handle_line(&line, handler)? {
                if method == "module.exit" {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}

fn to_value(params: impl Serialize) -> Result<Value> {
    serde_json::to_value(params).map_err(|e| SessionError::Protocol(e.to_string()))
}

fn parse<T: DeserializeOwned>(params: Value) -> std::result::Result<T, RpcError> {
    serde_json::from_value(params).map_err(|e| RpcError::new(code::INVALID_PARAMS, e.to_string()))
}

fn dispatch(
    handler: &mut dyn Handler,
    method: &str,
    params: Value,
) -> std::result::Result<Value, RpcError> {
    match method {
        "module.drain" => ser(handler.drain(parse(params)?)?),
        "state.export" => ser(handler.state_export()?),
        "state.import" => handler.state_import(params),
        "ui.event" => handler.ui_event(parse(params)?),
        "ui.child.open" => ser(handler.child_open(parse(params)?)?),
        "ui.window.open" => handler.window_open(parse(params)?),
        "action.invoke" => handler.action(parse(params)?),
        "settings.get" => handler.settings_get(params),
        "settings.set" => handler.settings_set(parse(params)?),
        "channel.create" => handler.channel_create(parse(params)?),
        _ => handler.call(method, params),
    }
}

fn ser(value: impl Serialize) -> std::result::Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|e| RpcError::new(code::INTERNAL, e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Busy;
    impl Handler for Busy {
        fn drain(&mut self, d: ModuleDrain) -> std::result::Result<DrainResult, RpcError> {
            assert_eq!(d.reason, DrainReason::Update);
            Ok(DrainResult::Busy {
                reason: Some("a flash running".into()),
            })
        }
    }

    #[test]
    fn drain_busy_then_idle() {
        let mut s = Session::new(io::empty(), Vec::new());
        let got = s
            .handle_line(
                r#"{"jsonrpc":"2.0","id":10,"method":"module.drain","params":{"reason":"update"}}"#,
                &mut Busy,
            )
            .unwrap();
        assert_eq!(
            got,
            Incoming::Answered {
                method: "module.drain".into()
            }
        );
        s.idle().unwrap();
        let out = String::from_utf8(s.writer_mut().clone()).unwrap();
        let lines: Vec<Value> = out
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(
            lines[0]["result"],
            json!({"state": "busy", "reason": "a flash running"})
        );
        assert_eq!(lines[1]["method"], "module.idle");
    }

    #[test]
    fn bad_params_answer_invalid_params() {
        let mut s = Session::new(io::empty(), Vec::new());
        s.handle_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"module.drain","params":{"reason":"nope"}}"#,
            &mut Busy,
        )
        .unwrap();
        let reply: Value = serde_json::from_slice(s.writer_mut()).unwrap();
        assert_eq!(reply["error"]["code"], code::INVALID_PARAMS);
    }

    #[test]
    fn call_handles_hub_calls_meanwhile() {
        let hub = concat!(
            r#"{"jsonrpc":"2.0","id":7,"method":"module.drain","params":{"reason":"update"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":1,"result":{"rejected":[]}}"#,
            "\n"
        );
        let mut s = Session::new(hub.as_bytes(), Vec::new());
        let r = s
            .call_register(&ModuleRegister::default(), &mut Busy)
            .unwrap();
        assert!(r.rejected.is_empty());
        assert!(s.pending().is_empty());
    }

    /// #1347: a reader blocked in `read` on the module's pipe must not hold up a write from
    /// another thread (a synchronous handle serialises the two; the hub then drops the module).
    #[cfg(windows)]
    #[test]
    fn a_blocked_read_does_not_block_a_write() {
        use crate::channel::{unique_pipe_name, ServerPipe};
        use std::sync::mpsc;
        use std::time::Duration;
        let name = unique_pipe_name("test.module", "no-starve");
        let server = ServerPipe::create(&name, true).unwrap();
        let accept = std::thread::spawn(move || server.accept().unwrap());
        let (read, mut write) = connect_pipe(&name).unwrap();
        let mut hub = accept.join().unwrap();
        let (up_tx, up_rx) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut lines = BufReader::new(read);
            let mut line = String::new();
            up_tx.send(()).unwrap();
            lines.read_line(&mut line).unwrap(); // blocks until the hub speaks
            line
        });
        up_rx.recv().unwrap();
        std::thread::sleep(Duration::from_millis(300)); // let the read reach the kernel
        let (done_tx, done_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let r = write.write_all(
                b"facts.get
",
            );
            let _ = done_tx.send(r.is_ok());
        });
        let wrote = done_rx.recv_timeout(Duration::from_secs(5));
        // Let the reader go either way, so a failure does not hang the test process.
        hub.write_all(
            b"from-hub
",
        )
        .unwrap();
        assert_eq!(wrote, Ok(true), "the write waited for the blocked read");
        let mut got = [0u8; 10];
        io::Read::read_exact(&mut hub, &mut got).unwrap();
        assert_eq!(
            &got,
            b"facts.get
"
        );
        assert_eq!(
            reader.join().unwrap(),
            "from-hub
"
        );
    }

    #[test]
    fn pipe_name() {
        assert_eq!(router_pipe_name("Ana Ö-x_1"), r"\\.\pipe\hideout-Ana-x_1");
    }
}
