// SPDX-License-Identifier: MIT
//! The network broker (contract §8.10, v1.12): the hub opens the connections a caller's grant
//! names (the router already checked it) and carries the bytes over the caller's own
//! connection as base64 (`net.send` in, `net.data` out). A contained module has no network of
//! its own; this is how it reaches exactly what it was granted.
//!
//! Every stream belongs to one router connection, with ids from 1 counted per connection. Each
//! open stream has one thread blocked on the OS (a read, an accept or a receive): data or a
//! close wakes it, nothing runs on a timer. Closing wakes a blocked reader by shutting the
//! socket down, a listener by connecting to it once, and a UDP receiver with one empty
//! datagram. When a connection ends, everything it held ends with it. When it holds less than
//! it did (v1.27), the streams a `net.open` would no longer give it end too
//! ([`Broker::narrowed`]).
//!
//! Locks, in order: one stream's [`Live::said`], the broker's, the router's. A stream's is
//! never taken while the broker's is held.
//!
//! The shape follows `foxglove-plugin-host`'s broker (MIT, this repository), re-keyed per
//! connection and with the hub-wide caps.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{
    IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use hideout_contract::services::{
    error_id, NetAccepted, NetClosed, NetData, NetKind, NetOpen, NetSend, NetStream,
    NET_BACKLOG_BYTES, NET_DATAGRAM, NET_OPEN_DEADLINE_S, NET_READ_CHUNK,
    NET_STREAMS_PER_CONNECTION, NET_STREAMS_PER_HUB, NET_TIMEOUT_S,
};
use hideout_router::server::{Delivery, OpenAnswer, Sink};
use hideout_router::{ConnId, NetLost, ServiceCall, ServiceError};
use serde_json::{json, Value};

const TIMEOUT: Duration = Duration::from_secs(NET_TIMEOUT_S);

/// The broker's caps (§8.10); tests lower them.
#[derive(Clone, Copy, Debug)]
pub struct Caps {
    pub per_connection: usize,
    pub per_hub: usize,
    pub backlog_bytes: usize,
    /// The most one open may take, name lookup included (§8.10).
    pub open_deadline: Duration,
}

impl Default for Caps {
    fn default() -> Caps {
        Caps {
            per_connection: NET_STREAMS_PER_CONNECTION,
            per_hub: NET_STREAMS_PER_HUB,
            backlog_bytes: NET_BACKLOG_BYTES,
            open_deadline: Duration::from_secs(NET_OPEN_DEADLINE_S),
        }
    }
}

/// What an open stream is, for writing and for closing.
enum Handle {
    Tcp(Arc<TcpStream>),
    /// The receiving socket's address: closing sends it one empty datagram.
    Udp(SocketAddr),
    /// The listener's address: closing connects to it once to wake the blocked accept.
    Listener(SocketAddr),
}

/// What an open stream shares with its reader.
#[derive(Default)]
struct Live {
    /// Set once nothing more is to be delivered or said about the stream.
    stop: AtomicBool,
    /// Held while the holder is told something about the stream (its open's answer,
    /// `net.accepted`, data, `net.closed`), so a `net.closed` comes after the rest.
    said: Mutex<()>,
}

impl Live {
    fn said(&self) -> MutexGuard<'_, ()> {
        self.said.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// One stream (it counts toward the caps). Whoever removes it says whatever is said about
/// its end.
struct Slot {
    /// The `net.open` it came from (an accepted connection's: its listener's), which is what
    /// the holder must still be allowed.
    target: NetOpen,
    state: SlotState,
}

enum SlotState {
    /// `net.open` call `call` is still connecting or binding.
    Opening {
        call: u64,
        /// Set once [`Broker::narrowed`] took the call over: it answers, the open doesn't.
        refused: Arc<AtomicBool>,
    },
    Open {
        handle: Handle,
        live: Arc<Live>,
        /// A connection a listener took.
        accepted: bool,
    },
}

impl Slot {
    fn accepted(&self) -> bool {
        matches!(self.state, SlotState::Open { accepted: true, .. })
    }
}

#[derive(Default)]
struct Streams {
    next: u64,
    slots: HashMap<u64, Slot>,
}

#[derive(Default)]
struct State {
    conns: HashMap<ConnId, Streams>,
    /// Connections that ended: an open finishing after its connection is gone is dropped.
    gone: HashSet<ConnId>,
    total: usize,
}

impl State {
    fn remove(&mut self, conn: ConnId, id: u64) -> Option<Slot> {
        let slot = self.conns.get_mut(&conn)?.slots.remove(&id)?;
        self.total -= 1;
        Some(slot)
    }

    fn slot(&mut self, conn: ConnId, id: u64) -> Option<&mut Slot> {
        self.conns.get_mut(&conn)?.slots.get_mut(&id)
    }

    /// Takes a stream id for `conn` and puts `slot` there, within the caps.
    fn reserve(&mut self, conn: ConnId, caps: &Caps, slot: Slot) -> Result<u64, ServiceError> {
        if self.gone.contains(&conn) {
            return Err(ServiceError::new(
                2,
                error_id::NET_IO,
                "the connection ended",
            ));
        }
        let streams = self.conns.entry(conn).or_default();
        if streams.slots.len() >= caps.per_connection {
            return Err(ServiceError::new(
                8,
                error_id::NET_LIMIT,
                format!(
                    "at most {} network streams per connection",
                    caps.per_connection
                ),
            ));
        }
        if self.total >= caps.per_hub {
            return Err(ServiceError::new(
                8,
                error_id::NET_LIMIT,
                format!("at most {} network streams in the hub", caps.per_hub),
            ));
        }
        streams.next += 1;
        let id = streams.next;
        streams.slots.insert(id, slot);
        self.total += 1;
        Ok(id)
    }
}

/// Wakes whatever blocks on a stream, once its `stop` flag is set.
fn wake(handle: Handle) {
    match handle {
        Handle::Tcp(s) => {
            let _ = s.shutdown(Shutdown::Both);
        }
        Handle::Udp(local) => {
            if let Ok(waker) = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)) {
                let _ = waker.send_to(&[], local);
            }
        }
        Handle::Listener(local) => {
            let _ = TcpStream::connect_timeout(&local, TIMEOUT);
        }
    }
}

/// [`wake`] for stopped streams without holding up the caller, which may have another
/// connection's streams to stop next: sockets at once (that never blocks), listeners on a
/// thread of their own.
fn wake_apart(conn: ConnId, handles: Vec<Handle>) {
    let mut listeners = Vec::new();
    for handle in handles {
        match handle {
            Handle::Listener(local) => listeners.push(local),
            h => wake(h),
        }
    }
    if listeners.is_empty() {
        return;
    }
    let wake_all = |all: Vec<SocketAddr>| all.into_iter().map(Handle::Listener).for_each(wake);
    let theirs = listeners.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("hideout-net-wake-{conn}"))
        .spawn(move || wake_all(theirs));
    if let Err(e) = spawned {
        log::warn!("net: no thread to end a listener: {e}");
        wake_all(listeners);
    }
}

/// Ends a removed stream with nothing said (its holder closed it, or is gone).
fn close_slot(slot: Slot) {
    if let SlotState::Open { handle, live, .. } = slot.state {
        live.stop.store(true, Ordering::SeqCst);
        wake(handle);
    }
}

/// Tells `conn` a removed stream ended, after whatever else is being said about it; nothing
/// if it was already stopped.
fn tell_closed(conn: ConnId, id: u64, sink: &Sink, live: &Live, reason: &str) {
    let _said = live.said();
    if !live.stop.swap(true, Ordering::SeqCst) {
        let closed = json!(NetClosed {
            stream: id,
            reason: reason.into()
        });
        sink.event(conn, "net.closed", closed, usize::MAX);
    }
}

/// Looks a host name up (the OS's resolver; tests give their own).
pub type Resolver = Arc<dyn Fn(&str, u16) -> std::io::Result<Vec<SocketAddr>> + Send + Sync>;

fn os_resolver() -> Resolver {
    Arc::new(|host, port| (host, port).to_socket_addrs().map(|a| a.collect()))
}

/// The network broker. Cheap to clone; clones share everything.
#[derive(Clone)]
pub struct Broker {
    state: Arc<Mutex<State>>,
    caps: Caps,
    resolve: Resolver,
}

impl Default for Broker {
    fn default() -> Broker {
        Broker::new(Caps::default())
    }
}

fn io(e: impl std::fmt::Display) -> ServiceError {
    ServiceError::new(6, error_id::NET_IO, e.to_string())
}

impl Broker {
    pub fn new(caps: Caps) -> Broker {
        Broker::with_resolver(caps, os_resolver())
    }

    /// A broker that looks names up with `resolve` (tests: a slow or rebinding resolver).
    pub fn with_resolver(caps: Caps, resolve: Resolver) -> Broker {
        Broker {
            state: Arc::default(),
            caps,
            resolve,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Open streams in the whole hub (opens still connecting included).
    pub fn open_streams(&self) -> usize {
        self.lock().total
    }

    /// Open streams of one connection.
    pub fn streams_of(&self, conn: ConnId) -> usize {
        self.lock().conns.get(&conn).map_or(0, |s| s.slots.len())
    }

    /// One checked call (§8.10); answered through `sink`, now or from the open's thread.
    pub fn call(&self, call: ServiceCall, sink: &Sink) {
        let answer = match call.method.as_str() {
            "net.open" => match serde_json::from_value::<NetOpen>(call.params.clone()) {
                Ok(p) => return self.open(call.conn, call.call, p, sink.clone()),
                Err(e) => Err(ServiceError::argument(
                    error_id::NET_ARGUMENT,
                    e.to_string(),
                )),
            },
            "net.send" => match serde_json::from_value::<NetSend>(call.params.clone()) {
                Ok(p) => self.send(call.conn, p, sink),
                Err(e) => Err(ServiceError::argument(
                    error_id::NET_ARGUMENT,
                    e.to_string(),
                )),
            },
            "net.close" => match serde_json::from_value::<NetStream>(call.params.clone()) {
                Ok(p) => {
                    self.close(call.conn, p.stream);
                    Ok(json!({}))
                }
                Err(e) => Err(ServiceError::argument(
                    error_id::NET_ARGUMENT,
                    e.to_string(),
                )),
            },
            m => Err(ServiceError::new(
                -32601,
                "",
                format!("{m}: not a network method"),
            )),
        };
        sink.answer(call.call, answer);
    }

    /// Connection `conn` ended: every stream it held ends, with no event (§8.10).
    pub fn gone(&self, conn: ConnId) {
        let slots: Vec<Slot> = {
            let mut st = self.lock();
            st.gone.insert(conn);
            let Some(streams) = st.conns.remove(&conn) else {
                return;
            };
            st.total -= streams.slots.len();
            streams.slots.into_values().collect()
        };
        if !slots.is_empty() {
            log::info!(
                "net: connection {conn} ended; {} stream(s) closed",
                slots.len()
            );
        }
        slots.into_iter().for_each(close_slot);
    }

    /// Connection `conn` holds less than it did (v1.27, §8.10): every stream a `net.open`
    /// would no longer give it ends, a listener together with the connections it accepted.
    /// Each open one gets one `net.closed`; an open still connecting is answered with the
    /// refusal. Streams still allowed stay as they are.
    ///
    /// An open or an accept that this look doesn't find asks the router again in the step that
    /// answers it or sends `net.accepted` ([`Sink::answer_open`], [`Sink::accepted`]), so
    /// neither succeeds once the router has taken the permission.
    pub fn narrowed(&self, conn: ConnId, sink: &Sink) {
        let mut ended: Vec<(u64, Slot, NetLost)> = {
            let mut st = self.lock();
            let Some(streams) = st.conns.get(&conn) else {
                return;
            };
            let lost: Vec<(u64, NetLost)> = streams
                .slots
                .iter()
                .filter_map(|(id, s)| Some((*id, sink.net_lost(conn, &s.target, s.accepted())?)))
                .collect();
            lost.into_iter()
                .filter_map(|(id, why)| {
                    let slot = st.remove(conn, id)?;
                    if let SlotState::Opening { refused, .. } = &slot.state {
                        refused.store(true, Ordering::SeqCst);
                    }
                    Some((id, slot, why))
                })
                .collect()
        };
        if !ended.is_empty() {
            log::info!(
                "net: connection {conn} may do less; {} stream(s) closed",
                ended.len()
            );
        }
        ended.sort_by_key(|(id, ..)| *id);
        // First everything lost stops carrying data; waking a listener can block, so after.
        let mut handles = Vec::new();
        for (id, slot, why) in ended {
            match slot.state {
                SlotState::Opening { call, .. } => {
                    sink.answer(call, Err(why.refusal));
                }
                SlotState::Open { handle, live, .. } => {
                    tell_closed(conn, id, sink, &live, &why.reason);
                    handles.push(handle);
                }
            }
        }
        wake_apart(conn, handles);
    }

    fn open(&self, conn: ConnId, call: u64, p: NetOpen, sink: Sink) {
        let refused = Arc::new(AtomicBool::new(false));
        let reserved = {
            // The router checked the call before it got here: asked again under the broker's
            // lock, so nothing narrows between the check and the slot [`Broker::narrowed`]
            // looks for.
            let mut st = self.lock();
            match sink.net_lost(conn, &p, false) {
                Some(lost) => Err(lost.refusal),
                None => {
                    let state = SlotState::Opening {
                        call,
                        refused: refused.clone(),
                    };
                    let target = p.clone();
                    st.reserve(conn, &self.caps, Slot { target, state })
                }
            }
        };
        let id = match reserved {
            Ok(id) => id,
            Err(e) => {
                sink.answer(call, Err(e));
                return;
            }
        };
        let broker = self.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("hideout-net-open-{conn}-{id}"))
            .spawn(move || {
                let opened = connect(&p, &broker.resolve, broker.caps.open_deadline);
                broker.opened(conn, id, call, &p, &refused, opened, sink);
            });
        if let Err(e) = spawned {
            self.lock().remove(conn, id);
            log::warn!("net: no thread for an open: {e}");
        }
    }

    /// An open finished: the stream goes live (and is answered) or its slot is freed.
    #[allow(clippy::too_many_arguments)]
    fn opened(
        &self,
        conn: ConnId,
        id: u64,
        call: u64,
        p: &NetOpen,
        refused: &AtomicBool,
        opened: Result<Opened, ServiceError>,
        sink: Sink,
    ) {
        let opened = match opened {
            Ok(o) => o,
            Err(e) => {
                self.lock().remove(conn, id);
                if !refused.load(Ordering::SeqCst) {
                    sink.answer_open(conn, call, p, Err(e));
                }
                return;
            }
        };
        let live = Arc::new(Live::default());
        let (handle, run): (Handle, Box<dyn FnOnce() + Send>) = match opened {
            Opened::Tcp(s) => {
                let s = Arc::new(s);
                let (b, sink, live, reader) = (self.clone(), sink.clone(), live.clone(), s.clone());
                (
                    Handle::Tcp(s),
                    Box::new(move || b.read_tcp(conn, id, reader, sink, live)),
                )
            }
            Opened::Udp(sock, local) => {
                let (b, sink, live) = (self.clone(), sink.clone(), live.clone());
                (
                    Handle::Udp(local),
                    Box::new(move || b.read_udp(conn, id, sock, sink, live)),
                )
            }
            Opened::Listener(l, local) => {
                let (b, sink, live) = (self.clone(), sink.clone(), live.clone());
                (
                    Handle::Listener(local),
                    Box::new(move || b.accept(conn, id, l, sink, live)),
                )
            }
        };
        // Held until the open is answered: a `net.closed` for the stream goes after that.
        let said = live.said();
        {
            let mut st = self.lock();
            match st.slot(conn, id) {
                Some(slot) => {
                    slot.state = SlotState::Open {
                        handle,
                        live: live.clone(),
                        accepted: false,
                    }
                }
                // Closed, refused or its connection ended while it opened: dropped, and
                // whoever removed it said what there was to say.
                None => {
                    drop(st);
                    live.stop.store(true, Ordering::SeqCst);
                    wake(handle);
                    return;
                }
            }
        }
        // The answer goes first, then what arrives (a client keeps early events anyway). The
        // permission is asked again in the step that answers.
        let answered = sink.answer_open(conn, call, p, Ok(json!(NetStream { stream: id })));
        if answered != OpenAnswer::Given {
            // The caller doesn't have this stream: refused, or it stopped waiting (the call
            // timed out). It closes at once and nothing is sent for it (§8.10). Stopped
            // before `said` goes, so a `narrowed` that took the slot says nothing either.
            live.stop.store(true, Ordering::SeqCst);
            drop(said);
            if answered == OpenAnswer::Nobody {
                log::info!(
                    "net: connection {conn}: stream {id} opened after its call ended; closed"
                );
            }
            self.close(conn, id);
            return;
        }
        drop(said);
        let spawned = std::thread::Builder::new()
            .name(format!("hideout-net-{conn}-{id}"))
            .spawn(run);
        if spawned.is_err() {
            self.end(conn, id, &sink, "the hub couldn't start a reader");
        }
    }

    /// Ends a stream the broker gave up on: removed, told with `net.closed` and woken. One
    /// already removed (its holder's close, its connection's end, a lost permission) is left.
    fn end(&self, conn: ConnId, id: u64, sink: &Sink, reason: &str) {
        let removed = self.lock().remove(conn, id);
        if let Some(Slot {
            state: SlotState::Open { handle, live, .. },
            ..
        }) = removed
        {
            tell_closed(conn, id, sink, &live, reason);
            wake(handle);
        }
    }

    /// Sends the stream's holder what arrived; false once the stream ends.
    fn deliver(&self, conn: ConnId, id: u64, sink: &Sink, live: &Live, data: Value) -> bool {
        let delivery = {
            let _said = live.said();
            if live.stop.load(Ordering::SeqCst) {
                return false;
            }
            sink.event(conn, "net.data", data, self.caps.backlog_bytes)
        };
        self.delivered(conn, id, sink, delivery)
    }

    /// What became of an event about a stream; false once the stream ends. Not for a caller
    /// holding the stream's [`Live::said`].
    fn delivered(&self, conn: ConnId, id: u64, sink: &Sink, delivery: Delivery) -> bool {
        match delivery {
            Delivery::Sent => true,
            Delivery::Gone => {
                self.lock().remove(conn, id);
                false
            }
            Delivery::Backlogged => {
                log::warn!("net: connection {conn} isn't reading; stream {id} closed");
                self.end(conn, id, sink, "the module isn't reading");
                false
            }
        }
    }

    fn read_tcp(&self, conn: ConnId, id: u64, s: Arc<TcpStream>, sink: Sink, live: Arc<Live>) {
        let mut buf = vec![0u8; NET_READ_CHUNK];
        let reason = loop {
            match (&*s).read(&mut buf) {
                Ok(0) => break "closed by the other side".to_string(),
                Ok(n) => {
                    let data = json!(NetData {
                        stream: id,
                        data: STANDARD.encode(&buf[..n]),
                        from: None
                    });
                    if !self.deliver(conn, id, &sink, &live, data) {
                        return;
                    }
                }
                Err(e) => break e.to_string(),
            }
        };
        self.end(conn, id, &sink, &reason);
    }

    fn read_udp(&self, conn: ConnId, id: u64, sock: UdpSocket, sink: Sink, live: Arc<Live>) {
        let mut buf = vec![0u8; NET_DATAGRAM];
        // Blocks until a datagram arrives; a close wakes it with an empty one after `stop`.
        loop {
            match sock.recv_from(&mut buf) {
                _ if live.stop.load(Ordering::SeqCst) => return,
                Ok((n, from)) => {
                    let data = json!(NetData {
                        stream: id,
                        data: STANDARD.encode(&buf[..n]),
                        from: Some(from.to_string())
                    });
                    if !self.deliver(conn, id, &sink, &live, data) {
                        return;
                    }
                }
                // Windows reports an earlier send's ICMP error on the next receive.
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
                Err(e) => return self.end(conn, id, &sink, &e.to_string()),
            }
        }
    }

    /// Accepts until the listener's stream closes; each connection is a stream of its own,
    /// counted toward the caps (one over them is closed at once, unannounced).
    fn accept(
        &self,
        conn: ConnId,
        listener_id: u64,
        l: TcpListener,
        sink: Sink,
        listener: Arc<Live>,
    ) {
        for accepted in l.incoming() {
            if listener.stop.load(Ordering::SeqCst) {
                return;
            }
            let s = match accepted {
                Ok(s) => s,
                // One connection that went away before it was taken: the next one may be fine.
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::ConnectionReset
                    ) =>
                {
                    continue
                }
                // Anything else would fail again at once: the listener ends (never a spin).
                Err(e) => return self.end(conn, listener_id, &sink, &e.to_string()),
            };
            let from = s.peer_addr().map(|a| a.to_string()).unwrap_or_default();
            let _ = s.set_write_timeout(Some(TIMEOUT));
            let s = Arc::new(s);
            let live = Arc::new(Live::default());
            // Held until `net.accepted` is sent: a `net.closed` for the stream goes after it.
            let said = live.said();
            let reserved = {
                let mut st = self.lock();
                // A listener already removed takes nobody: what is accepted under it is held
                // under its target, and ends with it.
                st.slot(conn, listener_id)
                    .map(|l| l.target.clone())
                    .map(|target| {
                        let state = SlotState::Open {
                            handle: Handle::Tcp(s.clone()),
                            live: live.clone(),
                            accepted: true,
                        };
                        let slot = Slot {
                            target: target.clone(),
                            state,
                        };
                        st.reserve(conn, &self.caps, slot).map(|id| (id, target))
                    })
            };
            let (id, target) = match reserved {
                Some(Ok(taken)) => taken,
                refused => {
                    if let Some(Err(e)) = refused {
                        log::info!(
                            "net: connection {conn}: an accepted connection refused: {}",
                            e.reason
                        );
                    }
                    let _ = s.shutdown(Shutdown::Both);
                    continue;
                }
            };
            let accepted = json!(NetAccepted {
                listener: listener_id,
                stream: id,
                from
            });
            // The permission is asked again in the step that sends it.
            let sent = sink.accepted(conn, &target, accepted, self.caps.backlog_bytes);
            let Some(delivery) = sent else {
                // Lost: nothing is said, here or by a `narrowed` that took the slot.
                live.stop.store(true, Ordering::SeqCst);
                drop(said);
                self.lock().remove(conn, id);
                let _ = s.shutdown(Shutdown::Both);
                continue;
            };
            drop(said);
            if !self.delivered(conn, id, &sink, delivery) {
                let _ = s.shutdown(Shutdown::Both);
                continue;
            }
            let (b, sink2) = (self.clone(), sink.clone());
            let spawned = std::thread::Builder::new()
                .name(format!("hideout-net-{conn}-{id}"))
                .spawn(move || b.read_tcp(conn, id, s, sink2, live));
            if spawned.is_err() {
                self.lock().remove(conn, id);
            }
        }
    }

    fn send(&self, conn: ConnId, p: NetSend, sink: &Sink) -> Result<Value, ServiceError> {
        let bytes = STANDARD.decode(&p.data).map_err(|e| {
            ServiceError::argument(error_id::NET_ARGUMENT, format!("bad base64: {e}"))
        })?;
        let s = {
            let st = self.lock();
            let slot = st.conns.get(&conn).and_then(|c| c.slots.get(&p.stream));
            match slot.map(|s| &s.state) {
                Some(SlotState::Open {
                    handle: Handle::Tcp(s),
                    ..
                }) => s.clone(),
                Some(SlotState::Open {
                    handle: Handle::Udp(_),
                    ..
                }) => {
                    return Err(ServiceError::argument(
                        error_id::NET_STREAM,
                        "a udp stream only receives",
                    ))
                }
                Some(SlotState::Open {
                    handle: Handle::Listener(_),
                    ..
                }) => {
                    return Err(ServiceError::argument(
                        error_id::NET_STREAM,
                        "send to an accepted stream, not the listener",
                    ))
                }
                Some(SlotState::Opening { .. }) => {
                    return Err(ServiceError::argument(
                        error_id::NET_STREAM,
                        "the stream isn't open yet",
                    ))
                }
                None => {
                    return Err(ServiceError::argument(
                        error_id::NET_STREAM,
                        format!("no stream {} on this connection", p.stream),
                    ))
                }
            }
        };
        // Outside the lock: a write may wait for the other side (10 s at most).
        match (&*s).write_all(&bytes) {
            Ok(()) => Ok(json!({})),
            Err(e) => {
                let reason = format!("write failed: {e}");
                self.end(conn, p.stream, sink, &reason);
                Err(io(reason))
            }
        }
    }

    /// `net.close`: ends the stream, with no `net.closed`; a stream already gone is fine.
    pub fn close(&self, conn: ConnId, id: u64) {
        let slot = self.lock().remove(conn, id);
        if let Some(slot) = slot {
            close_slot(slot);
        }
    }
}

enum Opened {
    Tcp(TcpStream),
    Udp(UdpSocket, SocketAddr),
    Listener(TcpListener, SocketAddr),
}

/// Whether `ip` is on this PC or a local network: loopback, private (RFC 1918, ULA),
/// link-local, shared (100.64/10), unspecified or broadcast, IPv4-mapped ones included.
pub fn is_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xc0) == 64)
        }
        IpAddr::V6(v) => {
            if let Some(m) = v.to_ipv4_mapped() {
                return is_local(IpAddr::V4(m));
            }
            let s = v.segments();
            v.is_loopback()
                || v.is_unspecified()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
        }
    }
}

/// The resolved addresses a `tcp` open may use (§8.10): a host written as an address may use
/// it; `localhost` only loopback; any other name only addresses off this PC and the local
/// networks, so a granted name can't be pointed (rebound) at the PC or the LAN.
fn reachable(host: &str, addrs: Vec<SocketAddr>) -> Result<Vec<SocketAddr>, ServiceError> {
    let literal = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
        .is_ok();
    if literal {
        return Ok(addrs);
    }
    let localhost = host.eq_ignore_ascii_case("localhost");
    let found = addrs.len();
    let kept: Vec<SocketAddr> = addrs
        .into_iter()
        .filter(|a| {
            if localhost {
                a.ip().is_loopback()
            } else {
                !is_local(a.ip())
            }
        })
        .collect();
    if kept.is_empty() && found > 0 {
        return Err(ServiceError::new(
            5,
            error_id::NET_DENIED,
            format!(
                "{host} points at this PC or the local network, which a name can't reach through Hideout; grant the address itself"
            ),
        ));
    }
    Ok(kept)
}

/// Looks `host` up within `deadline` (the lookup itself has no time limit, so it runs on a
/// thread of its own; one that answers late is ignored).
fn lookup(
    resolve: &Resolver,
    host: &str,
    port: u16,
    deadline: std::time::Instant,
) -> Result<Vec<SocketAddr>, ServiceError> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (r, h) = (resolve.clone(), host.to_string());
    std::thread::Builder::new()
        .name("hideout-net-lookup".into())
        .spawn(move || {
            let _ = tx.send(r(&h, port));
        })
        .map_err(io)?;
    match rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
        Ok(found) => found.map_err(|e| io(format!("{host}:{port}: {e}"))),
        Err(_) => Err(io(format!("{host}:{port}: the name lookup took too long"))),
    }
}

/// Connects or binds what `p` asks for (already permitted and checked by the router), all of
/// it within `limit`.
fn connect(p: &NetOpen, resolve: &Resolver, limit: Duration) -> Result<Opened, ServiceError> {
    let at = |e: std::io::Error| io(format!("{}:{}: {e}", p.host, p.port));
    match p.kind {
        NetKind::Tcp => {
            let deadline = std::time::Instant::now() + limit;
            let addrs = reachable(&p.host, lookup(resolve, &p.host, p.port, deadline)?)?;
            let mut last = std::io::Error::other("no address");
            for a in addrs {
                let left = deadline.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() {
                    last = std::io::Error::from(std::io::ErrorKind::TimedOut);
                    break;
                }
                match TcpStream::connect_timeout(&a, left.min(TIMEOUT)) {
                    Ok(s) => {
                        let _ = s.set_write_timeout(Some(TIMEOUT));
                        let _ = s.set_nodelay(true);
                        return Ok(Opened::Tcp(s));
                    }
                    Err(e) => last = e,
                }
            }
            Err(at(last))
        }
        NetKind::Udp => {
            let s = exclusive::udp(p.port).map_err(at)?;
            let local = s.local_addr().map_err(at)?;
            Ok(Opened::Udp(s, local))
        }
        NetKind::TcpListen => {
            let l = exclusive::tcp(p.port).map_err(at)?;
            let local = l.local_addr().map_err(at)?;
            Ok(Opened::Listener(l, local))
        }
    }
}

/// Loopback binds no other process can share (`SO_EXCLUSIVEADDRUSE` on Windows, #1107 review):
/// a second bind with `SO_REUSEADDR` can't take a module's connections or datagrams.
mod exclusive {
    use std::net::{Ipv4Addr, TcpListener, UdpSocket};

    #[cfg(windows)]
    fn bind(port: u16, stream: bool) -> std::io::Result<std::os::windows::io::RawSocket> {
        use std::sync::Once;
        use windows_sys::Win32::Networking::WinSock::*;
        static START: Once = Once::new();
        // SAFETY: plain WinSock calls on a socket this function owns until it returns it; on
        // any failure the socket is closed before the error goes back.
        unsafe {
            START.call_once(|| {
                let mut data: WSADATA = std::mem::zeroed();
                WSAStartup(0x0202, &mut data);
            });
            let (kind, proto) = if stream {
                (SOCK_STREAM, IPPROTO_TCP)
            } else {
                (SOCK_DGRAM, IPPROTO_UDP)
            };
            let s = WSASocketW(
                AF_INET as i32,
                kind,
                proto,
                std::ptr::null(),
                0,
                WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT,
            );
            if s == INVALID_SOCKET {
                return Err(std::io::Error::from_raw_os_error(WSAGetLastError()));
            }
            let fail = |s| {
                let e = std::io::Error::from_raw_os_error(WSAGetLastError());
                closesocket(s);
                Err(e)
            };
            let on: i32 = 1;
            if setsockopt(
                s,
                SOL_SOCKET,
                SO_EXCLUSIVEADDRUSE,
                &on as *const i32 as *const u8,
                std::mem::size_of::<i32>() as i32,
            ) != 0
            {
                return fail(s);
            }
            let mut addr: SOCKADDR_IN = std::mem::zeroed();
            addr.sin_family = AF_INET;
            addr.sin_port = port.to_be();
            addr.sin_addr.S_un.S_addr = u32::from(Ipv4Addr::LOCALHOST).to_be();
            if windows_sys::Win32::Networking::WinSock::bind(
                s,
                &addr as *const SOCKADDR_IN as *const SOCKADDR,
                std::mem::size_of::<SOCKADDR_IN>() as i32,
            ) != 0
            {
                return fail(s);
            }
            if stream && listen(s, SOMAXCONN as i32) != 0 {
                return fail(s);
            }
            Ok(s as std::os::windows::io::RawSocket)
        }
    }

    #[cfg(windows)]
    pub fn tcp(port: u16) -> std::io::Result<TcpListener> {
        use std::os::windows::io::FromRawSocket;
        // SAFETY: a fresh, bound, listening socket nothing else owns.
        bind(port, true).map(|s| unsafe { TcpListener::from_raw_socket(s) })
    }

    #[cfg(windows)]
    pub fn udp(port: u16) -> std::io::Result<UdpSocket> {
        use std::os::windows::io::FromRawSocket;
        // SAFETY: a fresh, bound socket nothing else owns.
        bind(port, false).map(|s| unsafe { UdpSocket::from_raw_socket(s) })
    }

    #[cfg(not(windows))]
    pub fn tcp(port: u16) -> std::io::Result<TcpListener> {
        TcpListener::bind((Ipv4Addr::LOCALHOST, port))
    }

    #[cfg(not(windows))]
    pub fn udp(port: u16) -> std::io::Result<UdpSocket> {
        UdpSocket::bind((Ipv4Addr::LOCALHOST, port))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_addresses_are_known() {
        for a in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.1",
            "192.168.1.1",
            "169.254.1.1",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "::1",
            "::",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.0.1",
        ] {
            assert!(is_local(a.parse().unwrap()), "{a}");
        }
        for a in [
            "8.8.8.8",
            "172.32.0.1",
            "100.128.0.1",
            "2606:4700::1111",
            "::ffff:1.1.1.1",
        ] {
            assert!(!is_local(a.parse().unwrap()), "{a}");
        }
    }

    #[test]
    fn a_name_is_never_rebound_to_this_pc_or_the_lan() {
        let at = |s: &str| -> SocketAddr { s.parse().unwrap() };
        // A name pointed at loopback or the LAN: refused, net.denied.
        let e = reachable(
            "api.example.com",
            vec![at("127.0.0.1:80"), at("192.168.1.5:80")],
        )
        .unwrap_err();
        assert_eq!((e.code, e.id), (5, error_id::NET_DENIED));
        // Mixed: only the public address is tried.
        assert_eq!(
            reachable("api.example.com", vec![at("10.0.0.1:80"), at("1.2.3.4:80")]).unwrap(),
            [at("1.2.3.4:80")]
        );
        // The address written in the grant itself, and localhost to loopback, still work.
        assert_eq!(
            reachable("127.0.0.1", vec![at("127.0.0.1:4455")])
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            reachable("192.168.1.5", vec![at("192.168.1.5:80")])
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            reachable("localhost", vec![at("127.0.0.1:1"), at("[::1]:1")])
                .unwrap()
                .len(),
            2
        );
        assert!(reachable("localhost", vec![at("10.0.0.1:1")]).is_err());
    }
}
