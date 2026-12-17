// SPDX-License-Identifier: MIT
//! Drives a [`Router`] over real connections: the router pipe and its alias (§8.2, §8.6), the
//! legacy stdio bridge, and in-process streams for tests. One reader and one writer thread per
//! connection; a timer thread that sleeps until the next call deadline (no polling).

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

use serde_json::Value;

use crate::router::{ConnId, NetLost, Origin, Out, Router, ServiceCall, ServiceError, MAX_MESSAGE};
use hideout_contract::services::NetOpen;

/// `<user>` for the pipe names (§8.2): `%USERNAME%` keeping ASCII letters, digits, `-`, `_`.
pub fn user() -> String {
    std::env::var("USERNAME")
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect()
}

/// `\\.\pipe\hideout-<user>`: the default hub folder's router pipe (§8.2).
pub fn router_pipe_name() -> String {
    router_pipe_name_for("")
}

/// `\\.\pipe\foxglove-<user>`, served as an alias once `foxglove.exe` no longer owns it.
pub fn alias_pipe_name() -> String {
    alias_pipe_name_for("")
}

/// `\\.\pipe\hideout-<user><suffix>`, `suffix` from [`folder_suffix`]; empty for the default
/// hub folder, whose name stays `\\.\pipe\hideout-<user>`.
pub fn router_pipe_name_for(suffix: &str) -> String {
    format!(r"\\.\pipe\hideout-{}{suffix}", user())
}

/// `\\.\pipe\foxglove-<user><suffix>`: the alias of the hub on that folder.
pub fn alias_pipe_name_for(suffix: &str) -> String {
    format!(r"\\.\pipe\foxglove-{}{suffix}", user())
}

/// The folder part of a hub's names (§8.2, #1010) for any hub folder but the default: `.` and
/// 16 lower-case hex digits, FNV-1a 64 of [`folder_key`]. The default folder has none.
pub fn folder_suffix(root: &Path) -> String {
    format!(".{:016x}", fnv1a(&folder_key(root)))
}

/// One spelling per folder: its canonical path when it exists (else the absolute path), without
/// the `\\?\` prefix, lower case, `/` separators, no trailing `/`.
pub fn folder_key(root: &Path) -> String {
    let full = std::fs::canonicalize(root)
        .or_else(|_| std::path::absolute(root))
        .unwrap_or_else(|_| root.to_path_buf());
    let s = full.to_string_lossy().replace('\\', "/");
    let s = if let Some(unc) = s.strip_prefix("//?/UNC/") {
        format!("//{unc}")
    } else if let Some(local) = s.strip_prefix("//?/") {
        local.to_string()
    } else {
        s
    };
    s.to_lowercase().trim_end_matches('/').to_string()
}

fn fnv1a(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

/// One connection's writer: its queue and how many bytes wait in it (the backlog cap of the
/// network broker, contract §8.10).
#[derive(Clone)]
struct Writer {
    tx: Sender<Option<String>>,
    queued: Arc<AtomicUsize>,
}

impl Writer {
    fn send(&self, line: String) -> bool {
        let n = line.len() + 1;
        self.queued.fetch_add(n, Ordering::Relaxed);
        if self.tx.send(Some(line)).is_err() {
            self.queued.fetch_sub(n, Ordering::Relaxed);
            return false;
        }
        true
    }
}

/// The hub's host services (contract §8.3, §8.10, §8.11, v1.12): what answers
/// [`Out::Service`]. Set with [`Hub::set_services`].
pub trait Services: Send + Sync {
    /// The host-service methods it serves (the router answers the others -32601).
    fn methods(&self) -> Vec<&'static str>;
    /// A call the router already checked. Answer it, now or later, with [`Sink::answer`]. It
    /// runs on the caller's reader thread: anything slow (a connect) goes to a thread of its own.
    fn call(&self, call: ServiceCall, sink: &Sink);
    /// Connection `conn` ended: drop everything it held.
    fn gone(&self, conn: ConnId);
    /// Connection `conn` holds less than it did (v1.27): end what it may no longer hold
    /// ([`Sink::net_lost`]). It runs on the thread that narrowed it.
    fn narrowed(&self, conn: ConnId, sink: &Sink);
}

/// What a host service sends back through: answers, events to one connection, and hub facts.
/// It holds the hub weakly, so a service never keeps a hub alive.
#[derive(Clone)]
pub struct Sink(Weak<Shared>);

/// What became of the answer to a `net.open` ([`Sink::answer_open`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenAnswer {
    /// The caller got the result.
    Given,
    /// The caller may no longer hold the stream and got the refusal.
    Refused,
    /// Nobody waited for it any more.
    Nobody,
}

/// What became of an event a host service sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// Queued for the connection.
    Sent,
    /// The connection (or the hub) is gone.
    Gone,
    /// More than the backlog cap already waits for the connection: not queued (§8.10).
    Backlogged,
}

impl Sink {
    /// Answers [`Out::Service`] call `call`. False when nobody waited for it any more (the
    /// call timed out, or its connection ended): whatever it opened should be undone.
    pub fn answer(&self, call: u64, result: Result<Value, ServiceError>) -> bool {
        let Some(shared) = self.0.upgrade() else {
            return false;
        };
        let mut waited = false;
        Hub(shared).act(|r| {
            waited = r.waits_for(call);
            r.service_answer(call, result)
        });
        waited
    }

    /// [`Sink::answer`] for a `net.open` of `p` by connection `conn`: asked
    /// [`Router::net_lost`] and answered in one step on the router, so a narrowing comes before
    /// both or after both. A `conn` that may no longer hold the stream is answered the refusal
    /// instead of `result`.
    pub fn answer_open(
        &self,
        conn: ConnId,
        call: u64,
        p: &NetOpen,
        result: Result<Value, ServiceError>,
    ) -> OpenAnswer {
        let Some(shared) = self.0.upgrade() else {
            return OpenAnswer::Nobody;
        };
        let mut answered = OpenAnswer::Nobody;
        Hub(shared).act(|r| {
            let lost = r.net_lost(conn, p, false);
            if r.waits_for(call) {
                answered = match lost {
                    Some(_) => OpenAnswer::Refused,
                    None => OpenAnswer::Given,
                };
            }
            r.service_answer(call, lost.map_or(result, |l| Err(l.refusal)))
        });
        answered
    }

    /// Sends `net.accepted` (`params`) for a connection taken by the listener a `net.open` of
    /// `p` gave `conn`, as [`Sink::event`] does; `None`, with nothing sent, once `conn` may no
    /// longer hold it. Asked and queued under one lock of the router (which takes the
    /// writers' lock inside it, never the other way round).
    pub fn accepted(
        &self,
        conn: ConnId,
        p: &NetOpen,
        params: Value,
        backlog: usize,
    ) -> Option<Delivery> {
        let Some(shared) = self.0.upgrade() else {
            return Some(Delivery::Gone);
        };
        let router = shared.router.lock().unwrap();
        if router.net_lost(conn, p, true).is_some() {
            return None;
        }
        Some(self.event(conn, "net.accepted", params, backlog))
    }

    /// Sends notification `method` to connection `conn` alone, unless more than `backlog`
    /// bytes already wait for it.
    pub fn event(&self, conn: ConnId, method: &str, params: Value, backlog: usize) -> Delivery {
        let Some(shared) = self.0.upgrade() else {
            return Delivery::Gone;
        };
        let Some(w) = shared.writers.lock().unwrap().get(&conn).cloned() else {
            return Delivery::Gone;
        };
        if w.queued.load(Ordering::Relaxed) > backlog {
            return Delivery::Backlogged;
        }
        let line = serde_json::json!({"jsonrpc": "2.0", "method": method, "params": params});
        if w.send(line.to_string()) {
            Delivery::Sent
        } else {
            Delivery::Gone
        }
    }

    /// [`Router::net_lost`]: why `conn` may no longer hold a stream; `None` while it may, and
    /// once the connection or the hub is gone. It takes the router's lock, and a service may
    /// hold a lock of its own across it: the router never calls a service while holding its.
    pub fn net_lost(&self, conn: ConnId, p: &NetOpen, accepted: bool) -> Option<NetLost> {
        let shared = self.0.upgrade()?;
        Hub(shared).read(|r| r.net_lost(conn, p, accepted))
    }

    /// Sets (or with `null` removes) hub fact `key`, as any hub fact (§8.3).
    pub fn publish(&self, key: &str, value: Value) {
        if let Some(shared) = self.0.upgrade() {
            Hub(shared).act(|r| r.publish(key, value));
        }
    }
}

struct Shared {
    router: Mutex<Router>,
    writers: Mutex<HashMap<ConnId, Writer>>,
    /// The host services (§8.3, v1.12), once set.
    services: Mutex<Option<Arc<dyn Services>>>,
    events: Mutex<Sender<Out>>,
    nudge: Mutex<Sender<()>>,
    /// The hub folder's [`folder_suffix`]; empty for the default folder.
    suffix: Mutex<String>,
    /// Who besides the current user may open the router pipe (contract §7.7).
    pipe_acl: Mutex<PipeAcl>,
    /// How a pipe peer's program is named (S1); the system's unless a test sets another.
    peers: Mutex<Arc<dyn crate::tool_id::PeerLookup>>,
}

/// The router pipe's AppContainer guests, and its keeper: the first instance, the only one
/// Windows lets the hub change the pipe's descriptor through. The hub holds the keeper's
/// client end itself, so no module ever lands on it. The pipe's instances share one
/// descriptor: a guest set through the keeper is let in on every instance, the one waiting
/// now included.
#[derive(Default)]
struct PipeAcl {
    guests: Vec<String>,
    /// One per served pipe (the router pipe and its alias).
    #[cfg(windows)]
    keepers: Vec<Keeper>,
}

/// One served pipe name: its keeper, the hub's client end on it, and who else holds it.
#[cfg(windows)]
struct Keeper {
    name: String,
    pipe: foxglove_plugin::channel::ServerPipe,
    client: std::fs::File,
    served: Arc<Served>,
}

/// The accept thread and connections of one served name, so [`Hub::release_pipe`] can end them
/// and wait for the name to be free.
#[cfg(windows)]
#[derive(Default)]
struct Served {
    state: Mutex<ServedState>,
    let_go: std::sync::Condvar,
}

#[cfg(windows)]
#[derive(Default)]
struct ServedState {
    stopped: bool,
    /// The accept thread and each live connection: whoever has an instance of the name.
    holders: usize,
    /// How to cut each live connection.
    closers: Vec<(std::sync::Weak<Hold>, Cut)>,
}

/// Cuts one connection.
#[cfg(windows)]
type Cut = Box<dyn Fn() + Send>;

/// Counts one holder of a served name until dropped.
#[cfg(windows)]
struct Hold(Arc<Served>);

#[cfg(windows)]
impl Hold {
    fn new(served: &Arc<Served>) -> Hold {
        served.state.lock().unwrap().holders += 1;
        Hold(served.clone())
    }
}

#[cfg(windows)]
impl Drop for Hold {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().holders -= 1;
        self.0.let_go.notify_all();
    }
}

/// One end of an accepted connection. The pipe is declared first, so it is dropped before the
/// hold: a name counted as free really is.
#[cfg(windows)]
struct Held {
    pipe: foxglove_plugin::channel::PipeConn,
    _hold: Arc<Hold>,
}

#[cfg(windows)]
impl Read for Held {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.pipe.read(buf)
    }
}

#[cfg(windows)]
impl Write for Held {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.pipe.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.pipe.flush()
    }
}

/// A router with its connections. Cheap to clone; clones share everything.
#[derive(Clone)]
pub struct Hub(Arc<Shared>);

impl Hub {
    /// Starts the timer thread. Every [`Out`] that isn't a write or a close goes to `events`
    /// (the supervisor and the panel host).
    pub fn new(router: Router, events: Sender<Out>) -> Hub {
        let (nudge, wake) = mpsc::channel();
        let hub = Hub(Arc::new(Shared {
            router: Mutex::new(router),
            writers: Mutex::new(HashMap::new()),
            services: Mutex::new(None),
            events: Mutex::new(events),
            nudge: Mutex::new(nudge),
            suffix: Mutex::new(String::new()),
            pipe_acl: Mutex::new(PipeAcl::default()),
            peers: Mutex::new(Arc::new(crate::tool_id::SystemLookup)),
        }));
        let weak = Arc::downgrade(&hub.0);
        std::thread::Builder::new()
            .name("hideout-router-timer".into())
            .spawn(move || timer(weak, wake))
            .expect("router timer thread");
        hub
    }

    /// Replaces how a pipe peer's program is named (tests).
    pub fn set_peer_lookup(&self, lookup: Arc<dyn crate::tool_id::PeerLookup>) {
        *self.0.peers.lock().unwrap() = lookup;
    }

    /// Names this hub after its folder (#1010): `suffix` from [`folder_suffix`], empty (the
    /// default) for the default folder. Set before serving the pipes and starting modules.
    pub fn set_folder_suffix(&self, suffix: &str) {
        *self.0.suffix.lock().unwrap() = suffix.to_string();
    }

    /// The suffix [`Hub::set_folder_suffix`] set.
    pub fn folder_suffix(&self) -> String {
        self.0.suffix.lock().unwrap().clone()
    }

    /// This hub's router pipe, the one its modules get in `HIDEOUT_PIPE` (§7.5).
    pub fn router_pipe(&self) -> String {
        router_pipe_name_for(&self.folder_suffix())
    }

    /// This hub's `foxglove-<user>` alias.
    pub fn alias_pipe(&self) -> String {
        alias_pipe_name_for(&self.folder_suffix())
    }

    /// The hub's host services (§8.3, v1.12): the router serves the methods they name.
    pub fn set_services(&self, services: Arc<dyn Services>) {
        let methods = services.methods();
        self.0.router.lock().unwrap().serve(&methods);
        *self.0.services.lock().unwrap() = Some(services);
    }

    /// What a host service answers and sends through.
    pub fn sink(&self) -> Sink {
        Sink(Arc::downgrade(&self.0))
    }

    /// Runs `f` on the router and carries out what it returns.
    pub fn act(&self, f: impl FnOnce(&mut Router) -> Vec<Out>) {
        let out = {
            let mut r = self.0.router.lock().unwrap();
            f(&mut r)
        };
        self.dispatch(out);
        let _ = self.0.nudge.lock().unwrap().send(());
    }

    /// Reads the router without changing it.
    pub fn read<T>(&self, f: impl FnOnce(&Router) -> T) -> T {
        f(&self.0.router.lock().unwrap())
    }

    fn dispatch(&self, out: Vec<Out>) {
        for o in out {
            match o {
                Out::Send(c, v) => {
                    let w = self.0.writers.lock().unwrap().get(&c).cloned();
                    if let Some(w) = w {
                        w.send(v.to_string());
                    }
                }
                Out::Close(c) => {
                    if let Some(w) = self.0.writers.lock().unwrap().remove(&c) {
                        let _ = w.tx.send(None);
                    }
                    let more = self.0.router.lock().unwrap().disconnect(c);
                    self.dispatch(more);
                }
                Out::Service(call) => {
                    let services = self.0.services.lock().unwrap().clone();
                    match services {
                        Some(s) => s.call(call, &self.sink()),
                        None => self.act(|r| {
                            r.service_answer(
                                call.call,
                                Err(ServiceError::new(-32601, "", "method not found")),
                            )
                        }),
                    }
                }
                Out::ServiceGone(conn) => {
                    let services = self.0.services.lock().unwrap().clone();
                    if let Some(s) = services {
                        s.gone(conn);
                    }
                }
                Out::ServiceNarrowed(conn) => {
                    let services = self.0.services.lock().unwrap().clone();
                    if let Some(s) = services {
                        s.narrowed(conn, &self.sink());
                    }
                }
                Out::Log(line) => log::info!("{line}"),
                other => {
                    let _ = self.0.events.lock().unwrap().send(other);
                }
            }
        }
    }

    /// Serves one connection over any reader and writer (a pipe instance, a child's stdio, an
    /// in-process stream). Returns at once; the connection lives on its own threads.
    pub fn attach(
        &self,
        origin: Origin,
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
    ) -> ConnId {
        self.attach_peer(origin, None, reader, writer)
    }

    /// [`Hub::attach`] for a peer whose process id the transport knows (the router pipe's
    /// client): the supervisor's launch check at `initialize` compares it (§7.5).
    pub fn attach_peer(
        &self,
        origin: Origin,
        pid: Option<u32>,
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
    ) -> ConnId {
        self.attach_in(origin, pid, None, reader, writer)
    }

    /// [`Hub::attach_peer`] for a peer that may run in an AppContainer (`container`, its SID
    /// as its token says, §7.7): recorded before the connection's first line is read.
    pub fn attach_in(
        &self,
        origin: Origin,
        pid: Option<u32>,
        container: Option<&str>,
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
    ) -> ConnId {
        // The peer's process is opened now, at connect (S1).
        let hold = match pid {
            Some(pid) if origin == Origin::Pipe => Some(self.open_peer(pid)),
            _ => None,
        };
        self.attach_held(origin, pid, container, hold, reader, writer)
    }

    /// Opens a handle on the connecting process `pid` through the hub's lookup.
    pub fn open_peer(&self, pid: u32) -> Box<dyn crate::tool_id::PeerHold> {
        let lookup = self.0.peers.lock().unwrap().clone();
        lookup.open(pid)
    }

    /// [`Hub::attach_in`] for a peer whose process the caller already opened (`hold`): the
    /// transport's admission check and the program's identity then come from one handle.
    /// The program is read from that handle only when the connection's first line is an
    /// outside tool's `initialize` (S1): an app's connection, which carries its launch
    /// token, is never read or hashed.
    pub fn attach_held(
        &self,
        origin: Origin,
        pid: Option<u32>,
        container: Option<&str>,
        mut hold: Option<Box<dyn crate::tool_id::PeerHold>>,
        reader: impl Read + Send + 'static,
        mut writer: impl Write + Send + 'static,
    ) -> ConnId {
        let conn = {
            let mut r = self.0.router.lock().unwrap();
            let conn = r.connect(origin);
            if let Some(pid) = pid {
                r.set_peer_pid(conn, pid);
            }
            if let Some(sid) = container {
                r.set_peer_container(conn, sid);
            }
            conn
        };
        let (tx, rx) = mpsc::channel::<Option<String>>();
        let queued = Arc::new(AtomicUsize::new(0));
        self.0.writers.lock().unwrap().insert(
            conn,
            Writer {
                tx,
                queued: queued.clone(),
            },
        );
        std::thread::Builder::new()
            .name(format!("hideout-router-w{conn}"))
            .spawn(move || {
                while let Ok(Some(line)) = rx.recv() {
                    let written = writer
                        .write_all(format!("{line}\n").as_bytes())
                        .and_then(|_| writer.flush());
                    queued.fetch_sub(line.len() + 1, Ordering::Relaxed);
                    if written.is_err() {
                        break;
                    }
                }
            })
            .expect("router writer thread");
        let hub = self.clone();
        std::thread::Builder::new()
            .name(format!("hideout-router-r{conn}"))
            .spawn(move || {
                let mut reader = BufReader::new(reader);
                while let Ok(Some(line)) = read_line(&mut reader) {
                    let line = line.trim_end_matches(['\r', '\n']);
                    if line.is_empty() {
                        continue;
                    }
                    // The handle serves the first line only.
                    if let Some(mut h) = hold.take() {
                        if is_tool_initialize(line) {
                            let id = h.identity();
                            hub.act(|r| {
                                r.set_peer_identity(conn, id);
                                Vec::new()
                            });
                        }
                    }
                    hub.act(|r| r.receive(conn, line, Instant::now()));
                    if !hub.0.writers.lock().unwrap().contains_key(&conn) {
                        break;
                    }
                }
                hub.0.writers.lock().unwrap().remove(&conn);
                hub.act(|r| r.disconnect(conn));
            })
            .expect("router reader thread");
        conn
    }

    /// The legacy stdio bridge (§8.2): starts a `transport = "stdio"` plugin with its stdin and
    /// stdout on the router as module `id`. The caller (the supervisor) owns the child and sets
    /// its stderr (the module's log, §7.7); it is left as the caller set it.
    pub fn spawn_stdio(&self, id: &str, mut command: Command) -> io::Result<Child> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        self.attach_peer(Origin::Bridged(id.into()), Some(child.id()), stdout, stdin);
        Ok(child)
    }

    /// Serves the router pipe `name` (§8.2): current-user ACL, remote clients rejected. The
    /// first instance is made here, so a name another process owns fails now.
    #[cfg(windows)]
    pub fn serve_pipe(&self, name: &str) -> io::Result<std::thread::JoinHandle<()>> {
        use foxglove_plugin::channel::ServerPipe;
        let served = Arc::new(Served::default());
        {
            // The keeper takes the name first (a squatter makes this fail), then the hub
            // connects to it itself.
            let mut acl = self.0.pipe_acl.lock().unwrap();
            let keeper = ServerPipe::create_keeper(name, &acl.guests)?;
            let client = foxglove_plugin::hideout::open_pipe(name)?;
            acl.keepers.push(Keeper {
                name: name.to_string(),
                pipe: keeper,
                client,
                served: served.clone(),
            });
        }
        let first = ServerPipe::create(name, false)?;
        let hub = self.clone();
        let name = name.to_string();
        let accepting = Hold::new(&served);
        std::thread::Builder::new()
            .name("hideout-router-accept".into())
            .spawn(move || {
                // Declared first, dropped last: after the instances this thread holds.
                let _accepting = accepting;
                let mut next = Some(first);
                loop {
                    let pipe = match next.take() {
                        Some(p) => p,
                        None => {
                            // Made under the lock: after a release no further instance appears.
                            let state = served.state.lock().unwrap();
                            if state.stopped {
                                return;
                            }
                            match ServerPipe::create(&name, false) {
                                Ok(p) => p,
                                Err(e) => {
                                    log::error!("router: {name}: {e}");
                                    return;
                                }
                            }
                        }
                    };
                    let handle = pipe.raw_handle();
                    match pipe.accept() {
                        Ok(conn) => {
                            // The handle stays open while `conn` lives.
                            let pid = client_pid(handle);
                            // One handle on the process serves the admission check and the
                            // program's identity (a pid reused between them can't mix them).
                            let hold = pid.map(|p| hub.open_peer(p));
                            let peer = match hub.admit_held(pid, hold.as_deref()) {
                                Ok(p) => p,
                                Err(why) => {
                                    // Dropping the connection closes it.
                                    log::warn!("router: {name}: client refused: {why}");
                                    continue;
                                }
                            };
                            let sid = peer.app_container.as_deref();
                            let counted = Arc::new(Hold::new(&served));
                            {
                                let mut state = served.state.lock().unwrap();
                                if state.stopped {
                                    return;
                                }
                                state.closers.retain(|(h, _)| h.strong_count() > 0);
                                let cut: Cut = Box::new(conn.closer());
                                state.closers.push((Arc::downgrade(&counted), cut));
                            }
                            let reader = Held {
                                pipe: conn.clone(),
                                _hold: counted.clone(),
                            };
                            let writer = Held {
                                pipe: conn,
                                _hold: counted,
                            };
                            hub.attach_held(Origin::Pipe, pid, sid, hold, reader, writer);
                        }
                        Err(e) => log::warn!("router: {name}: accept: {e}"),
                    }
                }
            })
    }
}

#[cfg(windows)]
impl Hub {
    /// Stops serving `name` (§8.6: the alias is given back to a standalone app about to start):
    /// no new client, every connection on it cut, and the call returns once no instance is left,
    /// waiting at most `limit` for the threads to say so. True when the name was let go (also
    /// when this hub never served it).
    pub fn release_pipe(&self, name: &str, limit: std::time::Duration) -> bool {
        let keeper = {
            let mut acl = self.0.pipe_acl.lock().unwrap();
            match acl
                .keepers
                .iter()
                .position(|k| k.name.eq_ignore_ascii_case(name))
            {
                Some(i) => acl.keepers.remove(i),
                None => return true,
            }
        };
        let Keeper {
            pipe,
            client,
            served,
            ..
        } = keeper;
        let closers = {
            let mut state = served.state.lock().unwrap();
            state.stopped = true;
            std::mem::take(&mut state.closers)
        };
        // Ends the accept thread's wait for a next client.
        drop(foxglove_plugin::hideout::open_pipe(name));
        for (_, cut) in &closers {
            cut();
        }
        drop(client);
        drop(pipe);
        let state = served.state.lock().unwrap();
        let (state, _) = served
            .let_go
            .wait_timeout_while(state, limit, |s| s.holders > 0)
            .unwrap();
        state.holders == 0
    }

    /// Lets the AppContainer `sid` open the router pipe (contract §7.7), on every instance.
    /// Call before starting a contained module. Before [`Hub::serve_pipe`] it is kept for the
    /// pipe's first descriptor.
    pub fn allow_pipe_client(&self, sid: &str) -> io::Result<()> {
        let mut acl = self.0.pipe_acl.lock().unwrap();
        if acl.guests.iter().any(|g| g == sid) {
            return Ok(());
        }
        let mut guests = acl.guests.clone();
        guests.push(sid.to_string());
        let sd = hideout_acl::Descriptor::current_user_and(&guests)?;
        for keeper in &acl.keepers {
            hideout_acl::apply_to_handle(keeper.pipe.raw_handle(), &sd)?;
        }
        acl.guests = guests;
        Ok(())
    }

    /// Takes the AppContainer `sid` off the router pipe (the module was removed, §7.7).
    pub fn disallow_pipe_client(&self, sid: &str) -> io::Result<()> {
        let mut acl = self.0.pipe_acl.lock().unwrap();
        if !acl.guests.iter().any(|g| g == sid) {
            return Ok(());
        }
        let guests: Vec<String> = acl.guests.iter().filter(|g| *g != sid).cloned().collect();
        let sd = hideout_acl::Descriptor::current_user_and(&guests)?;
        for keeper in &acl.keepers {
            hideout_acl::apply_to_handle(keeper.pipe.raw_handle(), &sd)?;
        }
        acl.guests = guests;
        Ok(())
    }

    /// Whether a router pipe client with process id `pid` is let in (contract §2.3, §7.7).
    /// While the pipe has AppContainer guests it carries a Low label, so a Low-integrity
    /// process could open it: below Medium only the hub's own containers are admitted; the
    /// user's Medium processes (modules, outside tools) are as before. A container that isn't
    /// (or no longer is) a guest is refused either way, and so is a client whose process or
    /// token can't be read (an elevated tool the hub can't look into, a process already gone).
    /// Admitted, the peer as its token says (its AppContainer SID goes on its connection).
    pub fn admit(&self, pid: Option<u32>) -> Result<hideout_acl::Peer, String> {
        self.admit_held(pid, None)
    }

    /// [`Hub::admit`] reading the token from `hold`'s process handle when it has one, so the
    /// check and the program's identity name the same process.
    pub fn admit_held(
        &self,
        pid: Option<u32>,
        hold: Option<&dyn crate::tool_id::PeerHold>,
    ) -> Result<hideout_acl::Peer, String> {
        let guests = self.pipe_guests();
        // A client the router can't name is refused, guests or not (#1089 re-check).
        let pid = pid.ok_or("its process is unknown")?;
        let token = match hold.and_then(|h| h.token()) {
            Some(t) => t,
            None => hideout_acl::peer(pid),
        };
        let peer = token.map_err(|e| format!("pid {pid}: token not read: {e}"))?;
        if hideout_acl::admits(&peer, &guests) {
            Ok(peer)
        } else {
            Err(format!(
                "pid {pid} runs at integrity {:#x}{} and isn't one of the hub's AppContainers",
                peer.integrity,
                peer.app_container
                    .as_deref()
                    .map_or(String::new(), |s| format!(" in {s}"))
            ))
        }
    }

    /// The AppContainer SIDs that may open the router pipe.
    pub fn pipe_guests(&self) -> Vec<String> {
        self.0.pipe_acl.lock().unwrap().guests.clone()
    }
}

/// Whether a first line is an outside tool's `initialize`: no launch token (an app's own
/// connection carries one and is never read or hashed).
fn is_tool_initialize(line: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(line)
        .is_ok_and(|v| v["method"] == "initialize" && v["params"].get("token").is_none())
}

/// The process id of a connected router pipe's client.
#[cfg(windows)]
fn client_pid(handle: std::os::windows::io::RawHandle) -> Option<u32> {
    use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
    let mut pid = 0u32;
    // SAFETY: `handle` is a connected pipe instance kept open by its `PipeConn`.
    let ok = unsafe { GetNamedPipeClientProcessId(handle as _, &mut pid) };
    (ok != 0 && pid != 0).then_some(pid)
}

/// One line of at most [`MAX_MESSAGE`] bytes (a longer one is returned too long, for the router
/// to refuse); `None` at the end of the stream.
fn read_line(r: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut buf = Vec::new();
    let n = r.take(MAX_MESSAGE as u64 + 2).read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

/// Sleeps until the next call deadline, or until nudged after any change; fails late calls.
fn timer(hub: std::sync::Weak<Shared>, wake: Receiver<()>) {
    loop {
        let Some(shared) = hub.upgrade() else { return };
        let deadline = shared.router.lock().unwrap().next_deadline();
        drop(shared);
        let got = match deadline {
            None => wake.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(d) => wake.recv_timeout(d.saturating_duration_since(Instant::now())),
        };
        match got {
            Ok(()) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                let Some(shared) = hub.upgrade() else { return };
                Hub(shared).act(|r| r.tick(Instant::now()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Settings, ToolId};
    use std::collections::HashMap;
    use std::path::PathBuf;

    fn hub() -> Hub {
        let (events, _rx) = mpsc::channel();
        Hub::new(
            Router::new(Settings::default(), Box::new(|_, a| a.to_vec())),
            events,
        )
    }

    #[test]
    fn the_default_folder_keeps_the_old_names() {
        let user = user();
        assert_eq!(router_pipe_name(), format!(r"\\.\pipe\hideout-{user}"));
        assert_eq!(alias_pipe_name(), format!(r"\\.\pipe\foxglove-{user}"));
        let h = hub();
        assert_eq!(h.folder_suffix(), "");
        assert_eq!(h.router_pipe(), router_pipe_name());
        assert_eq!(h.alias_pipe(), alias_pipe_name());
    }

    #[test]
    fn two_hubs_on_two_folders_get_two_pipe_names() {
        let (a, b) = (hub(), hub());
        a.set_folder_suffix(&folder_suffix(Path::new(r"C:\Lab\One")));
        b.set_folder_suffix(&folder_suffix(Path::new(r"C:\Lab\Two")));
        assert_ne!(a.router_pipe(), b.router_pipe());
        assert_ne!(a.alias_pipe(), b.alias_pipe());
        assert_ne!(a.router_pipe(), router_pipe_name());
        assert!(a.router_pipe().starts_with(&router_pipe_name()));
        let s = a.folder_suffix();
        assert_eq!(s.len(), 17);
        assert!(s.starts_with('.') && s[1..].bytes().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn one_folder_one_suffix_however_it_is_spelled() {
        assert_eq!(
            folder_suffix(Path::new(r"C:\Lab\Cfg\")),
            folder_suffix(Path::new("c:/lab/cfg"))
        );
        // An existing folder hashes by its canonical path, with or without `\\?\`.
        let dir = crate::scratch::temp_dir().join(format!("hideout-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let canon = std::fs::canonicalize(&dir).unwrap();
        let upper = PathBuf::from(dir.to_string_lossy().to_uppercase() + "\\");
        assert_eq!(folder_key(&canon), folder_key(&dir));
        assert_eq!(folder_key(&upper), folder_key(&dir));
        assert!(!folder_key(&dir).starts_with("//?/"));
        let _ = std::fs::remove_dir(&dir);
    }

    /// A lookup whose table can change after `open`: what was true at open is what is kept.
    struct Table(Mutex<HashMap<u32, ToolId>>);

    struct Snap(Option<ToolId>);
    impl crate::tool_id::PeerHold for Snap {
        fn identity(&mut self) -> Option<ToolId> {
            self.0.clone()
        }
    }

    struct TableLookup(Arc<Table>);
    impl crate::tool_id::PeerLookup for TableLookup {
        fn open(&self, pid: u32) -> Box<dyn crate::tool_id::PeerHold> {
            Box::new(Snap(self.0 .0.lock().unwrap().get(&pid).cloned()))
        }
    }

    /// A stream with no lines that stays open until its sender is dropped.
    struct Silent(mpsc::Receiver<()>);
    impl Read for Silent {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            let _ = self.0.recv();
            Ok(0)
        }
    }

    /// One `initialize` line from an outside tool, then silence until the sender is dropped.
    struct HelloThenSilent(Option<Vec<u8>>, mpsc::Receiver<()>);
    impl Read for HelloThenSilent {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if let Some(line) = self.0.take() {
                buf[..line.len()].copy_from_slice(&line);
                return Ok(line.len());
            }
            let _ = self.1.recv();
            Ok(0)
        }
    }

    fn hello() -> Vec<u8> {
        br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"client":{"name":"t","version":"1"},"api":"1.1","permissions":[]}}
"#
        .to_vec()
    }

    #[test]
    fn pid_reuse_uses_handle_opened_at_connect() {
        let id = |p: &str| ToolId {
            image_path: p.into(),
            image_sha256: "aa".into(),
        };
        let table = Arc::new(Table(Mutex::new(HashMap::from([(77, id(r"C:\A.exe"))]))));
        let h = hub();
        h.set_peer_lookup(Arc::new(TableLookup(table.clone())));
        let (keep, rx) = mpsc::channel();
        let conn = h.attach_in(
            Origin::Pipe,
            Some(77),
            None,
            HelloThenSilent(Some(hello()), rx),
            io::sink(),
        );
        // The pid now belongs to another program; the connection keeps what was opened.
        table.0.lock().unwrap().insert(77, id(r"C:\B.exe"));
        let mut got = None;
        for _ in 0..100 {
            got = h.read(|r| r.peer_identity(conn));
            if got.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(got, Some(id(r"C:\A.exe")));
        // A peer with no pid, or no known program, stays unknown.
        let (keep2, rx2) = mpsc::channel();
        let none = h.attach_in(Origin::Pipe, None, None, Silent(rx2), io::sink());
        assert_eq!(h.read(|r| r.peer_identity(none)), None);
        drop((keep, keep2));
    }
}
