//! One owner for the keyboard's Raw HID interface, shared by everything that talks to it.
//!
//! A blocking reader hands reports to a writer waiting on a channel. Only outstanding requests
//! and reconnect retries use timed waits; an idle Windows connection has no timer.
//! HidDevice is Send, not Sync. The Windows transport uses a separate overlapped input handle
//! and a mutex-protected hidapi output handle (Windows permits multiple opens). hidapi exposes
//! no read cancellation, so input uses the same Win32 overlapped read with an extra stop event;
//! Drop/reconnect signal it, cancel and finish the pending I/O, then join before closing handles.
//! Other platforms retain bounded hidapi reads until they have a cancellable input backend.
//! A failed open is retried a few times ([`RETRIES`], [`RETRY`] apart), then the link waits for
//! [`Link::reconnect`] (a device arrival or a Bluetooth connect, from the app) or for Drop: a
//! keyboard that is gone costs no wake-ups and no HID enumeration while it stays gone.
//! Reports are dispatched on the writer thread:
//! - replies to our protocols (0xD5-0xD7 with byte 1 = command | 0x80) complete the request
//!   waiting for that (proto, command); unsolicited art STATUS also reaches subscribers;
//! - everything else goes to the subscribers whose filter matches (the overlay's 0xFF/0xF1, a
//!   debug tap, later integrations).
//!
//! The firmware's replies carry no sequence number, so only one request per (proto, command) is
//! on the wire at a time; later ones wait their turn, and a request whose caller has given up is
//! never sent. At most [`MAX_IN_FLIGHT`] requests of any kind are, too (#739): the keyboard keeps
//! its replies and its own events in one 4-deep queue, and a connect's burst of requests from
//! several threads overran it (health: "replies dropped"). Commands after a request held back
//! wait with it, so nothing overtakes it. A request's reply timeout starts when it is written,
//! not while it waits its turn (#755); the wait has its own bound, [`QUEUE_WAIT`]. The link reconnects by itself; whatever was queued for a
//! lost connection is dropped, never sent to the next one.
//!
//! A request written and not answered within its timeout is counted ([`Link::unanswered`]) and
//! logged with what else was on the wire, the first [`UNANSWERED_LOGGED`] of each connection
//! (#1548): a reply the keyboard dropped shows there if it answered a request.
//!
//! A callback that panics (an event sink, a report observer or a subscriber's filter) is dropped
//! on the spot: it can't take the link thread down or poison the lists (#587). A poisoned lock
//! is recovered; a poisoned state also reconnects, so the state is read afresh.

use std::collections::{HashMap, VecDeque};
use std::ops::Deref;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};

use crate::protocol::{self, Hello, REPORT};
use crate::Transport;

/// Consecutive read errors, or consecutive write errors, that count as the keyboard being gone.
const MAX_ERRORS: u32 = 5;
const RETRY: Duration = Duration::from_secs(3);
/// Failed opens retried on a timer before the link waits for [`Link::reconnect`] alone. The
/// timer only covers a keyboard that is present but not answering yet; a keyboard that is
/// gone comes back with an arrival event.
const RETRIES: u32 = 3;

/// How a failed open is retried: `tries` times, `delay` apart, then only on [`Link::reconnect`].
#[derive(Clone, Copy, Debug)]
struct Retry {
    delay: Duration,
    tries: u32,
}
/// Reports a subscriber may fall behind by; past that, new ones are dropped for it.
const SUBSCRIBER_BUFFER: usize = 1024;
/// After a request times out, its (proto, command) is held this long: a late reply in that
/// window is dropped instead of answering the next request of the same kind.
const LATE_REPLY_GRACE: Duration = Duration::from_millis(500);
/// Requests on the wire at once, a reply still owed for each (timed-out ones within their
/// [`LATE_REPLY_GRACE`] count too): the firmware's reply queue holds 4 (`reply_msgq`,
/// widgets/host_link.c), and its own events (art STATUS, the frames' hand-back, PC_STATE's lease
/// ask, the lights owner) need the rest.
pub const MAX_IN_FLIGHT: usize = 2;
/// How long a request may wait in the link's queue (behind [`MAX_IN_FLIGHT`] or its own
/// (proto, command)) before it is sent; its reply timeout only starts once it is on the wire
/// (#755: the art STATUS on connect timed out while queued behind the connect's burst). A request
/// not sent by then is dropped, never sent, and its caller gets "no reply".
#[cfg(not(test))]
pub const QUEUE_WAIT: Duration = Duration::from_secs(5);
// In tests: past LATE_REPLY_GRACE, as the real one is (a request behind a timed-out key goes).
#[cfg(test)]
pub const QUEUE_WAIT: Duration = Duration::from_millis(1000);
/// Unanswered requests logged per connection; later ones are only counted.
const UNANSWERED_LOGGED: u32 = 8;

pub type Report = [u8; REPORT];

/// An open Raw HID interface.
pub trait RawHid: Send + Sync {
    /// Blocks until input arrives or `interrupt` is called. Only the reader calls this.
    fn read(&self, buf: &mut Report) -> Result<usize>;
    /// Permanently wakes this connection's reader; safe before a read starts, too.
    fn interrupt(&self);
    /// Writes one output report (at most [`REPORT`] bytes; the rest is zero).
    fn write(&self, report: &[u8]) -> Result<()>;
}

/// The keyboard the link is talking to.
#[derive(Clone, Debug, PartialEq)]
pub struct Connected {
    pub product: String,
    /// `None` when the keyboard has no host link (only with [`crate::hid::Match::without_host_link`]).
    pub hello: Option<Hello>,
    /// The bus of the interface this link opened. A keyboard on USB and Bluetooth at once shows
    /// both interfaces; only this one says which the link uses.
    pub bus: Bus,
}

/// How the opened Raw HID interface reaches the PC.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Bus {
    /// A transport that doesn't say (a test fake, a custom transport).
    #[default]
    Unknown,
    Usb,
    Bluetooth,
}

impl Bus {
    /// For the log and the Diagnostics page: "BLE" on Bluetooth, "USB" otherwise.
    pub fn label(self) -> &'static str {
        match self {
            Bus::Bluetooth => "BLE",
            Bus::Usb | Bus::Unknown => "USB",
        }
    }
}

/// Finds and opens the keyboard; called again after every disconnect.
pub type Opener = Box<dyn FnMut() -> Result<(Box<dyn RawHid>, Connected)> + Send>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// Counts connections, so a reconnect is visible even to the same keyboard.
    pub generation: u64,
    pub connected: Option<Connected>,
    /// Why the link is waiting, while it is.
    pub error: Option<String>,
}

/// Connection changes and unsolicited art STATUS reports. Solicited replies stay private.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    State(State),
    ArtStatus { generation: u64, report: Report },
}

struct EventSubscriber {
    notify: Box<dyn Fn(Event) + Send>,
    alive: Arc<AtomicBool>,
}

/// Keeps an event listener registered until dropped.
pub struct EventSubscription(Arc<AtomicBool>);

impl Drop for EventSubscription {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

struct Request {
    key: (u8, u8),
    /// The reply, or `None` when the link gave up on it (no reply within the timeout, or never
    /// sent within [`QUEUE_WAIT`]).
    tx: Sender<Option<Report>>,
    /// The caller's reply timeout, counted from the write.
    timeout: Duration,
    /// When the link stops waiting: while queued, the caller's give-up time (enqueued +
    /// [`QUEUE_WAIT`] + timeout); once written, the write + timeout (never later than that).
    deadline: Instant,
}

enum Message {
    Command(Command),
    Input(Report),
    ReadError(String),
    Wake,
}

struct Command {
    report: Vec<u8>,
    reply: Option<Request>,
}

type Filter = Box<dyn Fn(&[u8]) -> bool + Send>;

struct Subscriber {
    filter: Filter,
    tx: SyncSender<Report>,
    alive: Arc<AtomicBool>,
}

/// Reports from [`Link::subscribe`]; use it like a `Receiver`. Dropping it unsubscribes.
pub struct Subscription {
    rx: Receiver<Report>,
    alive: Arc<AtomicBool>,
}

impl Deref for Subscription {
    type Target = Receiver<Report>;
    fn deref(&self) -> &Receiver<Report> {
        &self.rx
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

type ReportListener = (Box<dyn Fn(u64, &Report) + Send>, Arc<AtomicBool>);

/// Locks `m`, recovering it if a panic poisoned it: the lists and handles it guards are
/// whole between operations.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs a callback; false if it panicked, so the caller drops it.
fn survives(name: &str, callback: impl FnOnce()) -> bool {
    let ok = catch_unwind(AssertUnwindSafe(callback)).is_ok();
    if !ok {
        eprintln!("Foxglove link: a {name} panicked and was unsubscribed");
    }
    ok
}

struct Shared {
    state: Mutex<State>,
    subscribers: Mutex<Vec<Subscriber>>,
    events: Mutex<Vec<EventSubscriber>>,
    reports: Mutex<Vec<ReportListener>>,
    stop: AtomicBool,
    reconnect: AtomicBool,
    unanswered: Arc<AtomicU32>,
}

pub struct Link {
    commands: Mutex<Sender<Message>>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Link {
    /// Starts the link thread; it connects with `open` and keeps reconnecting.
    pub fn start(open: Opener) -> Link {
        Self::start_with(
            open,
            Retry {
                delay: RETRY,
                tries: RETRIES,
            },
        )
    }

    fn start_with(open: Opener, retry: Retry) -> Link {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            subscribers: Mutex::new(Vec::new()),
            events: Mutex::new(Vec::new()),
            reports: Mutex::new(Vec::new()),
            stop: AtomicBool::new(false),
            reconnect: AtomicBool::new(false),
            unanswered: Arc::default(),
        });
        let thread_shared = shared.clone();
        let thread = std::thread::Builder::new()
            .name("foxglove-link".into())
            .spawn({
                let tx = tx.clone();
                move || run(open, rx, tx, &thread_shared, retry)
            })
            .expect("link thread");
        Link {
            commands: Mutex::new(tx),
            shared,
            thread: Some(thread),
        }
    }

    /// Re-enumerate after a device-interface change, preferring the current transport. No I/O on the caller.
    pub fn reconnect(&self) {
        self.shared.reconnect.store(true, Ordering::Relaxed);
        let _ = lock(&self.commands).send(Message::Wake);
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }

    pub fn state(&self) -> State {
        self.shared.state().clone()
    }

    /// Requests written to the keyboard and not answered within their timeout, since the link
    /// started (every connection).
    pub fn unanswered(&self) -> u32 {
        self.shared.unanswered.load(Ordering::Relaxed)
    }

    /// Waits until the link is connected, for one-shot tools.
    pub fn wait_connected(&self, timeout: Duration) -> Result<Connected> {
        let end = Instant::now() + timeout;
        loop {
            let s = self.state();
            if let Some(c) = s.connected {
                return Ok(c);
            }
            if Instant::now() >= end {
                return Err(anyhow!(s
                    .error
                    .unwrap_or_else(|| "keyboard not connected".into())));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Input reports that aren't replies and match `filter`. A subscriber more than
    /// [`SUBSCRIBER_BUFFER`] reports behind misses the newest ones.
    pub fn subscribe(&self, filter: impl Fn(&[u8]) -> bool + Send + 'static) -> Subscription {
        let (tx, rx) = mpsc::sync_channel(SUBSCRIBER_BUFFER);
        let alive = Arc::new(AtomicBool::new(true));
        lock(&self.shared.subscribers).push(Subscriber {
            filter: Box::new(filter),
            tx,
            alive: alive.clone(),
        });
        Subscription { rx, alive }
    }

    /// Registers a nonblocking event sink and immediately sends the current state. The sink
    /// runs on the link thread: only enqueue events here, never perform I/O or call the link.
    pub fn subscribe_events(&self, notify: impl Fn(Event) + Send + 'static) -> EventSubscription {
        let state = self.shared.state();
        let mut events = lock(&self.shared.events);
        let alive = Arc::new(AtomicBool::new(true));
        let current = Event::State(state.clone());
        if !survives("link event sink", || notify(current)) {
            alive.store(false, Ordering::Relaxed);
            return EventSubscription(alive);
        }
        events.push(EventSubscriber {
            notify: Box::new(notify),
            alive: alive.clone(),
        });
        EventSubscription(alive)
    }

    /// Observes incoming reports, including HELLO/STATUS replies, without consuming them.
    /// The callback runs on the reader thread and must only enqueue work.
    pub fn subscribe_reports(
        &self,
        notify: impl Fn(u64, &Report) + Send + 'static,
    ) -> EventSubscription {
        let alive = Arc::new(AtomicBool::new(true));
        lock(&self.shared.reports).push((Box::new(notify), alive.clone()));
        EventSubscription(alive)
    }

    fn queue(&self, command: Command) -> Result<()> {
        if self.shared.state().connected.is_none() {
            return Err(anyhow!("keyboard not connected"));
        }
        lock(&self.commands)
            .send(Message::Command(command))
            .map_err(|_| anyhow!("link stopped"))
    }
}

impl Transport for Link {
    fn send(&self, report: &[u8]) -> Result<()> {
        self.queue(Command {
            report: report.to_vec(),
            reply: None,
        })
    }

    fn request(&self, report: &[u8], proto: u8, cmd: u8, timeout: Duration) -> Result<Report> {
        let (tx, rx) = mpsc::channel();
        // The timeout runs from the write (#755); the queue before it has its own bound.
        let wait = timeout + QUEUE_WAIT;
        let deadline = Instant::now() + wait;
        self.queue(Command {
            report: report.to_vec(),
            reply: Some(Request {
                key: (proto, cmd),
                tx,
                timeout,
                deadline,
            }),
        })?;
        match rx.recv_timeout(wait) {
            Ok(Some(r)) => Ok(r),
            Ok(None) => Err(anyhow!("no reply from the keyboard")),
            // The link drops a request at its deadline, which can beat our own timeout.
            Err(RecvTimeoutError::Disconnected) if Instant::now() < deadline => {
                Err(anyhow!("keyboard disconnected"))
            }
            Err(_) => Err(anyhow!("no reply from the keyboard")),
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        let _ = lock(&self.commands).send(Message::Wake);
        if let Some(t) = self.thread.take() {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}

impl Shared {
    /// The state, recovered if a panic poisoned it; the link then reconnects, so a state left
    /// half-written is replaced by a fresh connection's.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| {
            self.state.clear_poison();
            self.reconnect.store(true, Ordering::Relaxed);
            e.into_inner()
        })
    }
}

fn set_state(shared: &Shared, f: impl FnOnce(&mut State)) {
    let mut state = shared.state();
    let before = state.clone();
    f(&mut state);
    if state.connected != before.connected || state.generation != before.generation {
        publish(shared, Event::State(state.clone()));
    }
}

fn publish(shared: &Shared, event: Event) {
    lock(&shared.events).retain(|s| {
        s.alive.load(Ordering::Relaxed) && survives("link event sink", || (s.notify)(event.clone()))
    });
}

/// Drops whatever is queued; dropping a request's sender fails it right away.
fn discard(commands: &Receiver<Message>) {
    while commands.try_recv().is_ok() {}
}

fn run(
    mut open: Opener,
    commands: Receiver<Message>,
    tx: Sender<Message>,
    shared: &Shared,
    retry: Retry,
) {
    // Failed opens since the last success or reconnect request.
    let mut failures = 0;
    while !shared.stop.load(Ordering::Relaxed) {
        if shared.reconnect.swap(false, Ordering::Relaxed) {
            failures = 0; // an arrival starts a fresh burst of tries
        }
        let (dev, connected) = match open() {
            Ok(c) => c,
            Err(e) => {
                set_state(shared, |s| s.error = Some(e.to_string()));
                failures += 1;
                // Start: the failed open. Stop: reconnect, Drop, or (for the first few
                // failures only) the retry delay. Past those, no timer: it waits for an event.
                let end = (failures <= retry.tries).then(|| Instant::now() + retry.delay);
                while end.is_none_or(|end| Instant::now() < end)
                    && !shared.stop.load(Ordering::Relaxed)
                    && !shared.reconnect.load(Ordering::Relaxed)
                {
                    discard(&commands);
                    match end {
                        Some(end) => {
                            std::thread::park_timeout(end.saturating_duration_since(Instant::now()))
                        }
                        None => std::thread::park(),
                    }
                }
                continue;
            }
        };
        failures = 0;
        set_state(shared, |s| {
            s.generation += 1;
            s.connected = Some(connected);
            s.error = None;
        });

        let error = serve(Arc::from(dev), &commands, &tx, shared);
        set_state(shared, |s| {
            s.connected = None;
            s.error = error;
        });
        // Meant for the connection that just ended, not for the next one.
        discard(&commands);
    }
}

/// Requests on the wire, and those waiting for their (proto, command) to be free.
#[derive(Default)]
struct Requests {
    in_flight: HashMap<(u8, u8), Request>,
    waiting: VecDeque<Command>,
    /// Keys whose request timed out, held until the time given (see [`LATE_REPLY_GRACE`]).
    held: HashMap<(u8, u8), Instant>,
    /// The link's count of unanswered requests ([`Link::unanswered`]).
    unanswered: Arc<AtomicU32>,
    /// This connection's unanswered requests, for the log's bound.
    missed: u32,
    /// When this connection came up.
    since: Option<Instant>,
}

/// The log line for a request the keyboard didn't answer: which one, and what else was going on.
fn unanswered_line(
    key: (u8, u8),
    timeout: Duration,
    connected_for: Duration,
    others: &[(u8, u8)],
    waiting: usize,
) -> String {
    let name = |(proto, cmd): (u8, u8)| format!("{proto:02X} {cmd:02X}");
    let mut others: Vec<String> = others.iter().copied().map(name).collect();
    others.sort();
    let others = if others.is_empty() {
        "none".to_string()
    } else {
        others.join(", ")
    };
    format!(
        "Foxglove link: no reply to {} within {} ms (connected {} s; also awaiting a reply: \
         {others}; {waiting} queued)",
        name(key),
        timeout.as_millis(),
        connected_for.as_secs(),
    )
}

/// Talks to one connection until it fails (returns why) or the link stops (returns None).
fn serve(
    dev: Arc<dyn RawHid>,
    commands: &Receiver<Message>,
    tx: &Sender<Message>,
    shared: &Shared,
) -> Option<String> {
    let finished = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let finished_ref = &finished;
        let reading = dev.clone();
        let reader = scope.spawn(move || {
            let mut errors = 0;
            let mut buf = [0; REPORT];
            while !finished_ref.load(Ordering::Relaxed)
                && !shared.stop.load(Ordering::Relaxed)
                && !shared.reconnect.load(Ordering::Relaxed)
            {
                match reading.read(&mut buf) {
                    Ok(n) => {
                        errors = 0;
                        if n > 0 && tx.send(Message::Input(buf)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        errors += 1;
                        if errors >= MAX_ERRORS {
                            let _ = tx.send(Message::ReadError(format!("lost keyboard: {e}")));
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        });
        let error = write_loop(dev.as_ref(), commands, shared);
        finished.store(true, Ordering::Relaxed);
        dev.interrupt();
        // interrupt is latched: even a reader not yet scheduled cannot miss it.
        let _ = reader.join();
        error
    })
}

impl Requests {
    /// A new connection's, adding to the link's count of unanswered requests.
    fn for_connection(unanswered: Arc<AtomicU32>, now: Instant) -> Requests {
        Requests {
            unanswered,
            since: Some(now),
            ..Requests::default()
        }
    }

    fn expire(&mut self, now: Instant) {
        let late: Vec<(u8, u8)> = self
            .in_flight
            .iter()
            .filter(|(_, r)| r.deadline <= now)
            .map(|(key, _)| *key)
            .collect();
        for key in late {
            let Some(r) = self.in_flight.remove(&key) else {
                continue;
            };
            self.held.insert(key, r.deadline + LATE_REPLY_GRACE);
            // Counted before its caller hears.
            if let Some(line) = self.miss(key, r.timeout, now) {
                eprintln!("{line}");
            }
            let _ = r.tx.send(None); // its caller hears now, not at the end of its queue allowance
        }
        self.held.retain(|_, until| *until > now);
        self.waiting
            .retain(|c| c.reply.as_ref().is_none_or(|r| r.deadline > now));
    }

    /// Counts a request that went unanswered. Gives the log's line for each of this connection's
    /// first few, then one line that says the rest are only counted.
    fn miss(&mut self, key: (u8, u8), timeout: Duration, now: Instant) -> Option<String> {
        self.unanswered.fetch_add(1, Ordering::Relaxed);
        self.missed = self.missed.saturating_add(1);
        if self.missed <= UNANSWERED_LOGGED {
            let others: Vec<_> = self.in_flight.keys().copied().collect();
            let connected_for = self
                .since
                .map_or(Duration::ZERO, |s| now.saturating_duration_since(s));
            Some(unanswered_line(
                key,
                timeout,
                connected_for,
                &others,
                self.waiting.len(),
            ))
        } else if self.missed == UNANSWERED_LOGGED + 1 {
            Some(
                "Foxglove link: more unanswered requests on this connection are counted, not logged"
                    .to_string(),
            )
        } else {
            None
        }
    }

    /// The log line for a reply that came after its request timed out (slow, not lost), only
    /// while this connection's timeouts are still logged.
    fn late_line(&self, (proto, cmd): (u8, u8)) -> Option<String> {
        (self.missed <= UNANSWERED_LOGGED).then(|| {
            format!(
                "Foxglove link: a late reply to {proto:02X} {cmd:02X} came after its timeout; \
                 dropped"
            )
        })
    }

    /// Replies the keyboard still owes: requests in flight and timed-out ones still held.
    fn owed(&self) -> usize {
        self.in_flight.len() + self.held.len()
    }

    fn next_deadline(&self) -> Option<Instant> {
        let waiting = self.waiting.iter().filter_map(|c| c.reply.as_ref());
        let held = waiting
            .clone()
            .filter_map(|r| self.held.get(&r.key).copied());
        self.in_flight
            .values()
            .map(|r| r.deadline)
            // A queued one's end of QUEUE_WAIT, when the writer tells its caller it gave up.
            .chain(waiting.map(|r| r.deadline.checked_sub(r.timeout).unwrap_or(r.deadline)))
            .chain(held)
            .min()
    }
}

fn write_loop(dev: &dyn RawHid, commands: &Receiver<Message>, shared: &Shared) -> Option<String> {
    let mut requests = Requests::for_connection(shared.unanswered.clone(), Instant::now());
    let mut write_errors = 0;
    loop {
        if shared.stop.load(Ordering::Relaxed) {
            return None;
        }
        if shared.reconnect.load(Ordering::Relaxed) {
            return Some("device interfaces changed".into());
        }
        requests.expire(Instant::now());
        let queued: Vec<_> = requests.waiting.drain(..).collect();
        // Set once a request waits for room on the wire: everything after it waits too.
        let mut full = false;
        for c in queued {
            if let Some(r) = &c.reply {
                // Its caller gave up, or it waited past QUEUE_WAIT (a whole timeout would outlast
                // the caller's wait): never send it, and say so.
                if r.deadline <= Instant::now() + r.timeout {
                    let _ = r.tx.send(None);
                    continue;
                }
                if requests.in_flight.contains_key(&r.key) || requests.held.contains_key(&r.key) {
                    requests.waiting.push_back(c);
                    continue;
                }
                full |= requests.owed() >= MAX_IN_FLIGHT;
            }
            if full {
                requests.waiting.push_back(c);
                continue;
            }
            match dev.write(&c.report) {
                Ok(()) => write_errors = 0,
                Err(e) => {
                    write_errors += 1;
                    if write_errors >= MAX_ERRORS {
                        return Some(format!("lost keyboard: {e}"));
                    }
                    continue;
                }
            }
            if let Some(mut r) = c.reply {
                // The reply timeout starts now, not when the caller queued it (#755).
                r.deadline = r.deadline.min(Instant::now() + r.timeout);
                requests.in_flight.insert(r.key, r);
            }
        }
        let message = match requests.next_deadline() {
            Some(deadline) => {
                match commands.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(m) => m,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => return None,
                }
            }
            None => match commands.recv() {
                Ok(m) => m,
                Err(_) => return None,
            },
        };
        match message {
            Message::Command(c) => requests.waiting.push_back(c),
            Message::Input(r) => dispatch(&r, &mut requests, shared),
            Message::ReadError(e) => return Some(e),
            Message::Wake => (),
        }
    }
}

fn dispatch(r: &Report, requests: &mut Requests, shared: &Shared) {
    requests.expire(Instant::now());
    let generation = shared.state().generation;
    lock(&shared.reports).retain(|(notify, alive)| {
        alive.load(Ordering::Relaxed) && survives("report observer", || notify(generation, r))
    });
    if matches!(r[0], protocol::PANEL | protocol::ART | protocol::SETTINGS) && r[1] & 0x80 != 0 {
        // A reply goes to its request. Unasked art STATUS may be a firmware notification;
        // other replies stay private. A key held after a timeout drops the late reply.
        let key = (r[0], r[1] & 0x7f);
        if protocol::is_frame_event(r) || protocol::is_pc_state_event(r) {
            // SET_FRAME's hand-back event and PC_STATE's lease ask are never the answer to a
            // request: report observers (above) see them, and the request in flight keeps
            // waiting for its own reply.
            return;
        }
        if requests.held.remove(&key).is_some() {
            if let Some(line) = requests.late_line(key) {
                eprintln!("{line}");
            }
            return;
        }
        if let Some(req) = requests.in_flight.remove(&key) {
            let _ = req.tx.send(Some(*r));
            return;
        }
        if key != (protocol::ART, protocol::art::STATUS) {
            return;
        }
    }
    if r[0] == protocol::ART && r[1] & 0x7f == protocol::art::STATUS {
        let generation = shared.state().generation;
        publish(
            shared,
            Event::ArtStatus {
                generation,
                report: *r,
            },
        );
    }
    lock(&shared.subscribers).retain(|s| {
        if !s.alive.load(Ordering::Relaxed) {
            return false;
        }
        let mut wanted = false;
        if !survives("report filter", || wanted = (s.filter)(r)) {
            return false;
        }
        if !wanted {
            return true;
        }
        // A subscriber that has fallen far behind misses this one but stays subscribed.
        !matches!(s.tx.try_send(*r), Err(TrySendError::Disconnected(_)))
    });
}

#[cfg(feature = "hid")]
mod hid_open {
    use super::*;
    use crate::hid::{Keyboard, Match};

    #[cfg(windows)]
    struct Device {
        writer: Mutex<Keyboard>,
        reader: crate::hid::Input,
    }

    #[cfg(windows)]
    impl RawHid for Device {
        fn read(&self, buf: &mut Report) -> Result<usize> {
            self.reader.read(buf)
        }

        fn interrupt(&self) {
            self.reader.interrupt();
        }

        fn write(&self, report: &[u8]) -> Result<()> {
            Transport::send(&*lock(&self.writer), report)
        }
    }

    // hidapi has no portable cancellation API. Keep the existing single-handle bounded
    // reads off Windows rather than leave a thread blocked forever at shutdown.
    #[cfg(not(windows))]
    struct Device {
        keyboard: Mutex<Keyboard>,
        interrupted: AtomicBool,
    }

    #[cfg(not(windows))]
    impl RawHid for Device {
        fn read(&self, buf: &mut Report) -> Result<usize> {
            if self.interrupted.load(Ordering::Relaxed) {
                return Ok(0);
            }
            lock(&self.keyboard).read_timeout(buf, 10)
        }

        fn interrupt(&self) {
            self.interrupted.store(true, Ordering::Relaxed);
        }

        fn write(&self, report: &[u8]) -> Result<()> {
            Transport::send(&*lock(&self.keyboard), report)
        }
    }

    impl Link {
        /// A link to the first keyboard matching `m` that answers HELLO.
        pub fn hid(m: Match) -> Result<Link> {
            // Refused here too, so a run that may not reach the keyboard starts no link at all.
            crate::hid::guard()?;
            let mut api = hidapi::HidApi::new()?;
            Ok(Link::start(Box::new(move || {
                let kb = Keyboard::open_matching(&mut api, &m)?;
                let connected = Connected {
                    product: kb.product.clone(),
                    hello: kb.hello,
                    bus: kb.bus(),
                };
                #[cfg(windows)]
                let device = Device {
                    reader: kb.input()?,
                    writer: Mutex::new(kb),
                };
                #[cfg(not(windows))]
                let device = Device {
                    keyboard: Mutex::new(kb),
                    interrupted: AtomicBool::new(false),
                };
                Ok((Box::new(device) as Box<dyn RawHid>, connected))
            })))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{self, art, panel};

    const WAIT: Duration = Duration::from_secs(2);

    /// A keyboard in memory. It answers every report whose byte 2 is an id by echoing that id,
    /// right away or once released, and it can send its own reports and die.
    #[derive(Clone, Default)]
    struct Fake {
        inbox: Arc<(Mutex<VecDeque<Report>>, std::sync::Condvar)>,
        interrupted: Arc<AtomicBool>,
        reads: Arc<std::sync::atomic::AtomicUsize>,
        held: Arc<Mutex<VecDeque<Report>>>,
        written: Arc<Mutex<Vec<Vec<u8>>>>,
        dead: Arc<AtomicBool>,
        silent: Arc<AtomicBool>,
        hold: Arc<AtomicBool>,
    }

    fn report(bytes: &[u8]) -> Report {
        let mut r = [0u8; REPORT];
        r[..bytes.len()].copy_from_slice(bytes);
        r
    }

    impl Fake {
        fn push(&self, bytes: &[u8]) {
            self.inbox.0.lock().unwrap().push_back(report(bytes));
            self.inbox.1.notify_all();
        }

        /// Lets the oldest held reply through.
        fn release_one(&self) {
            let r = self.held.lock().unwrap().pop_front().expect("a held reply");
            self.inbox.0.lock().unwrap().push_back(r);
            self.inbox.1.notify_all();
        }

        fn disconnect(&self) {
            let _inbox = self.inbox.0.lock().unwrap();
            self.dead.store(true, Ordering::Relaxed);
            self.inbox.1.notify_all();
        }

        fn written(&self) -> Vec<Vec<u8>> {
            self.written.lock().unwrap().clone()
        }

        fn wait_written(&self, n: usize) {
            let end = Instant::now() + WAIT;
            while self.written.lock().unwrap().len() < n && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    impl RawHid for Fake {
        fn read(&self, buf: &mut Report) -> Result<usize> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            let mut inbox = self.inbox.0.lock().unwrap();
            loop {
                if self.interrupted.load(Ordering::Relaxed) {
                    return Ok(0);
                }
                if self.dead.load(Ordering::Relaxed) {
                    return Err(anyhow!("device gone"));
                }
                if let Some(r) = inbox.pop_front() {
                    *buf = r;
                    return Ok(REPORT);
                }
                inbox = self.inbox.1.wait(inbox).unwrap();
            }
        }

        fn interrupt(&self) {
            let _inbox = self.inbox.0.lock().unwrap();
            self.interrupted.store(true, Ordering::Relaxed);
            self.inbox.1.notify_all();
        }

        fn write(&self, out: &[u8]) -> Result<()> {
            if self.dead.load(Ordering::Relaxed) {
                return Err(anyhow!("device gone"));
            }
            self.written.lock().unwrap().push(out.to_vec());
            if !self.silent.load(Ordering::Relaxed) {
                let reply = report(&[out[0], 0x80 | out[1], out.get(2).copied().unwrap_or(0)]);
                if self.hold.load(Ordering::Relaxed) {
                    self.held.lock().unwrap().push_back(reply);
                } else {
                    // Another app's traffic arrives first, then the reply.
                    self.push(&[0xFF, 1, 0, 2]);
                    self.inbox.0.lock().unwrap().push_back(reply);
                    self.inbox.1.notify_all();
                }
            }
            Ok(())
        }
    }

    fn link(fake: &Fake) -> Link {
        let fake = fake.clone();
        let l = Link::start(Box::new(move || {
            if fake.dead.load(Ordering::Relaxed) {
                return Err(anyhow!("no keyboard"));
            }
            let c = Connected {
                product: "Fake".into(),
                hello: None,
                bus: Bus::Unknown,
            };
            let mut connection = fake.clone();
            connection.interrupted = Arc::new(AtomicBool::new(false));
            Ok((Box::new(connection) as Box<dyn RawHid>, c))
        }));
        l.wait_connected(WAIT).unwrap();
        l
    }

    /// An art STATUS request tagged with `id` (the firmware ignores byte 2).
    fn status(l: &Link, id: u8, timeout: Duration) -> Result<u8> {
        l.request(
            &[protocol::ART, art::STATUS, id],
            protocol::ART,
            art::STATUS,
            timeout,
        )
        .map(|r| r[2])
    }

    #[test]
    fn idle_reader_stays_blocked_and_drop_wakes_it() {
        let fake = Fake::default();
        let l = link(&fake);
        let end = Instant::now() + WAIT;
        while fake.reads.load(Ordering::Relaxed) == 0 && Instant::now() < end {
            std::thread::yield_now();
        }
        assert_eq!(fake.reads.load(Ordering::Relaxed), 1);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            fake.reads.load(Ordering::Relaxed),
            1,
            "idle input must not poll"
        );
        let (tx, rx) = mpsc::channel();
        let dropping = std::thread::spawn(move || {
            drop(l);
            tx.send(()).unwrap();
        });
        rx.recv_timeout(WAIT)
            .expect("Drop must wake the blocked reader");
        dropping.join().unwrap();
    }

    #[test]
    fn reconnect_wakes_idle_input_and_fails_outstanding_requests() {
        let fake = Fake::default();
        fake.hold.store(true, Ordering::Relaxed);
        let l = Arc::new(link(&fake));
        let first = l.state().generation;
        let pending = std::thread::spawn({
            let l = l.clone();
            move || status(&l, 1, WAIT)
        });
        fake.wait_written(1);
        l.reconnect();
        assert_eq!(
            pending.join().unwrap().unwrap_err().to_string(),
            "keyboard disconnected"
        );
        let end = Instant::now() + WAIT;
        while l.state().generation == first && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(l.state().generation, first + 1);
        assert!(l.state().connected.is_some());
    }

    #[test]
    fn held_key_expires_and_wakes_a_waiting_request_without_input() {
        let fake = Fake::default();
        fake.silent.store(true, Ordering::Relaxed);
        let l = Arc::new(link(&fake));
        assert!(status(&l, 1, Duration::from_millis(50)).is_err());
        let second = std::thread::spawn({
            let l = l.clone();
            move || status(&l, 2, WAIT)
        });
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            fake.written().len(),
            1,
            "the timed-out key stays quarantined"
        );
        fake.wait_written(2);
        assert_eq!(fake.written().len(), 2, "grace expiry must wake the writer");
        fake.push(&[protocol::ART, 0x80 | art::STATUS, 2]);
        assert_eq!(second.join().unwrap().unwrap(), 2);
    }

    #[test]
    fn a_frame_hand_back_event_is_not_the_reply_to_a_frame() {
        let key = (protocol::SETTINGS, protocol::settings::FRAME);
        let (tx, rx) = mpsc::channel();
        let mut requests = Requests::default();
        requests.in_flight.insert(
            key,
            Request {
                key,
                tx,
                timeout: WAIT,
                deadline: Instant::now() + WAIT,
            },
        );
        let fake = Fake::default();
        let l = link(&fake);
        let event = report(&[protocol::SETTINGS, 0x8C, 0, 0, 30, 1, 1]);
        dispatch(&event, &mut requests, &l.shared);
        assert!(rx.try_recv().is_err(), "the event isn't the reply");
        let reply = report(&[protocol::SETTINGS, 0x8C, 0, 3, 30, 1, 0]);
        dispatch(&reply, &mut requests, &l.shared);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), Some(reply));
    }

    #[test]
    fn a_pc_state_lease_ask_is_not_the_reply_to_a_pc_state_request() {
        let key = (protocol::SETTINGS, protocol::settings::PC_STATE);
        let (tx, rx) = mpsc::channel();
        let mut requests = Requests::default();
        requests.in_flight.insert(
            key,
            Request {
                key,
                tx,
                timeout: WAIT,
                deadline: Instant::now() + WAIT,
            },
        );
        let fake = Fake::default();
        let l = link(&fake);
        let (seen_tx, seen) = mpsc::channel();
        let _observer = l.subscribe_reports(move |_, r| {
            let _ = seen_tx.send(*r);
        });
        let ask = report(&[protocol::SETTINGS, 0x91, 0, 1, 1, 0b1011, 60, 0]);
        dispatch(&ask, &mut requests, &l.shared);
        assert!(rx.try_recv().is_err(), "the ask isn't the reply");
        assert_eq!(
            seen.recv_timeout(WAIT).unwrap(),
            ask,
            "observers see the ask"
        );
        let reply = report(&[protocol::SETTINGS, 0x91, 0, 0, 1, 0b1011, 0x58, 2]);
        dispatch(&reply, &mut requests, &l.shared);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), Some(reply));
    }

    #[test]
    fn expiry_uses_the_request_deadline_and_cleans_held_keys_on_touch() {
        let now = Instant::now();
        let key = (protocol::ART, art::STATUS);
        let (tx, _rx) = mpsc::channel();
        let mut requests = Requests::default();
        requests.in_flight.insert(
            key,
            Request {
                key,
                tx,
                timeout: WAIT,
                deadline: now,
            },
        );
        requests.expire(now + Duration::from_millis(100));
        assert!(requests.in_flight.is_empty());
        assert_eq!(requests.held[&key], now + LATE_REPLY_GRACE);
        assert_eq!(
            requests.next_deadline(),
            None,
            "an idle held key needs no timer"
        );
        requests.expire(now + LATE_REPLY_GRACE);
        assert!(requests.held.is_empty());
    }

    #[test]
    fn report_observers_see_replies_without_consuming_them_and_drop_unsubscribes() {
        let fake = Fake::default();
        let l = link(&fake);
        let (tx, rx) = mpsc::channel();
        let subscription = l.subscribe_reports(move |generation, r| {
            if r[0] == protocol::ART {
                let _ = tx.send((generation, *r));
            }
        });
        assert_eq!(status(&l, 42, WAIT).unwrap(), 42);
        let (generation, reply) = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(generation, l.state().generation);
        assert_eq!(reply[2], 42);
        drop(subscription);
        assert_eq!(status(&l, 43, WAIT).unwrap(), 43);
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
    }

    /// #587: a callback that panics is dropped; the link keeps serving requests, and later
    /// subscriptions (which used to panic on the poisoned list) work.
    #[test]
    fn a_panicking_callback_is_dropped_and_the_link_keeps_going() {
        let fake = Fake::default();
        let l = link(&fake);
        let _bad_reports = l.subscribe_reports(|_, r| {
            if r[0] == protocol::ART {
                panic!("deliberate observer failure");
            }
        });
        let (fired_tx, fired) = mpsc::channel();
        let _bad_events = l.subscribe_events(move |event| {
            if matches!(event, Event::ArtStatus { .. }) {
                let _ = fired_tx.send(());
                panic!("deliberate sink failure");
            }
        });
        let _bad_filter = l.subscribe(|r| r[0] == 0xFF && panic!("deliberate filter failure"));
        // Unasked art STATUS reaches the observers and the event sinks, before any request.
        fake.push(&[protocol::ART, 0x80 | art::STATUS, 9]);
        fired.recv_timeout(WAIT).unwrap();
        assert_eq!(status(&l, 1, WAIT).unwrap(), 1);
        let (tx, rx) = mpsc::channel();
        let _good = l.subscribe_reports(move |_, r| {
            if r[0] == protocol::ART && r[2] == 2 {
                let _ = tx.send(r[2]);
            }
        });
        assert_eq!(status(&l, 2, WAIT).unwrap(), 2);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), 2);
        assert!(l.state().connected.is_some());
        assert!(!l.shared.reports.is_poisoned() && !l.shared.events.is_poisoned());
        assert_eq!(
            lock(&l.shared.reports).len(),
            1,
            "the panicking observer was dropped"
        );
        assert!(
            lock(&l.shared.subscribers).is_empty(),
            "the panicking filter was dropped"
        );
    }

    #[test]
    fn arrival_during_failed_open_skips_retry_delay() {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let mut first = true;
        let l = Link::start(Box::new(move || {
            if first {
                first = false;
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                return Err(anyhow!("not present"));
            }
            Ok((
                Box::new(Fake::default()),
                Connected {
                    product: "USB".into(),
                    hello: None,
                    bus: Bus::Unknown,
                },
            ))
        }));
        entered_rx.recv_timeout(WAIT).unwrap();
        l.reconnect();
        release_tx.send(()).unwrap();
        assert_eq!(l.wait_connected(WAIT).unwrap().product, "USB");
    }

    #[test]
    fn a_keyboard_that_stays_gone_is_retried_a_few_times_then_only_on_reconnect() {
        let opens = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let present = Arc::new(AtomicBool::new(false));
        let (o, p) = (opens.clone(), present.clone());
        let l = Link::start_with(
            Box::new(move || {
                o.fetch_add(1, Ordering::Relaxed);
                if !p.load(Ordering::Relaxed) {
                    return Err(anyhow!("not present"));
                }
                Ok((
                    Box::new(Fake::default()) as Box<dyn RawHid>,
                    Connected {
                        product: "Back".into(),
                        hello: None,
                        bus: Bus::Unknown,
                    },
                ))
            }),
            Retry {
                delay: Duration::from_millis(20),
                tries: 2,
            },
        );
        // The first open and two timed retries, then nothing: no timer while it stays gone.
        let end = Instant::now() + WAIT;
        while opens.load(Ordering::Relaxed) < 3 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(
            opens.load(Ordering::Relaxed),
            3,
            "no retries past the burst"
        );
        // The keyboard arrives: the app's arrival event reconnects it at once.
        present.store(true, Ordering::Relaxed);
        l.reconnect();
        assert_eq!(l.wait_connected(WAIT).unwrap().product, "Back");
        assert_eq!(opens.load(Ordering::Relaxed), 4);
        // Drop still wakes a link that is waiting with no timer.
        let gone = Link::start_with(
            Box::new(|| Err(anyhow!("never"))),
            Retry {
                delay: Duration::ZERO,
                tries: 0,
            },
        );
        std::thread::sleep(Duration::from_millis(50));
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            drop(gone);
            tx.send(()).unwrap();
        });
        rx.recv_timeout(WAIT)
            .expect("Drop must wake a link waiting for an arrival");
    }

    #[test]
    fn transport_change_replaces_a_handle_that_still_reads_successfully() {
        let fake = Fake::default();
        let l = link(&fake);
        let first = l.state().generation;
        let (tx, rx) = mpsc::channel();
        let _subscription = l.subscribe_events(move |event| {
            let _ = tx.send(event);
        });
        rx.recv_timeout(WAIT).unwrap();
        l.reconnect();
        let Event::State(away) = rx.recv_timeout(WAIT).unwrap() else {
            panic!("state")
        };
        assert!(away.connected.is_none());
        let Event::State(back) = rx.recv_timeout(WAIT).unwrap() else {
            panic!("state")
        };
        assert!(back.connected.is_some());
        assert_eq!(back.generation, first + 1);
    }

    #[test]
    fn replies_reach_the_request_and_other_reports_the_subscriber() {
        let fake = Fake::default();
        let l = link(&fake);
        let layers = l.subscribe(|r| r[0] == 0xFF);
        let everything = l.subscribe(|_| true);
        let r = l
            .request(
                &[0xD5, panel::HELLO, 42],
                protocol::PANEL,
                panel::HELLO,
                WAIT,
            )
            .unwrap();
        assert_eq!((r[0], r[1], r[2]), (0xD5, 0x81, 42));
        assert_eq!(&layers.recv_timeout(WAIT).unwrap()[..4], &[0xFF, 1, 0, 2]);
        // The catch-all saw the layer report but not the reply.
        assert_eq!(everything.recv_timeout(WAIT).unwrap()[0], 0xFF);
        assert!(everything.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn unsolicited_art_status_and_other_protocols_pass() {
        let fake = Fake::default();
        let l = link(&fake);
        let everything = l.subscribe(|_| true);
        fake.push(&[0xD5, 0x81, 9]); // an unasked HELLO stays private
        fake.push(&[0xD6, 0x85, 9]); // future firmware may announce art STATUS
        fake.push(&[0x01, 0x81, 7]); // someone else's protocol with the high bit set
        assert_eq!(
            &everything.recv_timeout(WAIT).unwrap()[..3],
            &[0xD6, 0x85, 9]
        );
        assert_eq!(
            &everything.recv_timeout(WAIT).unwrap()[..3],
            &[0x01, 0x81, 7]
        );
        assert!(everything.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn state_events_include_initial_state_disconnect_and_new_generation() {
        let fake = Fake::default();
        let l = link(&fake);
        let (tx, rx) = mpsc::channel();
        let subscription = l.subscribe_events(move |event| {
            let _ = tx.send(event);
        });
        let first = l.state();
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), Event::State(first.clone()));
        set_state(&l.shared, |s| s.connected = None);
        let Event::State(away) = rx.recv_timeout(WAIT).unwrap() else {
            panic!("state")
        };
        assert!(away.connected.is_none());
        set_state(&l.shared, |s| {
            s.generation += 1;
            s.connected = first.connected;
        });
        let Event::State(back) = rx.recv_timeout(WAIT).unwrap() else {
            panic!("state")
        };
        assert_eq!(back.generation, first.generation + 1);
        assert!(back.connected.is_some());
        drop(subscription);
        set_state(&l.shared, |s| s.connected = None);
        assert!(rx.try_recv().is_err());
        assert!(l.shared.events.lock().unwrap().is_empty());
    }

    #[test]
    fn status_events_exclude_solicited_and_quarantined_replies() {
        let fake = Fake::default();
        let l = link(&fake);
        let (tx, rx) = mpsc::channel();
        let _subscription = l.subscribe_events(move |event| {
            let _ = tx.send(event);
        });
        assert!(matches!(rx.recv_timeout(WAIT).unwrap(), Event::State(_)));
        assert_eq!(status(&l, 7, WAIT).unwrap(), 7);
        assert!(rx.try_recv().is_err());
        let report = report(&[protocol::ART, 0x80 | art::STATUS, 9]);
        let mut requests = Requests::default();
        requests
            .held
            .insert((protocol::ART, art::STATUS), Instant::now() + WAIT);
        dispatch(&report, &mut requests, &l.shared);
        assert!(rx.try_recv().is_err());
        dispatch(&report, &mut requests, &l.shared);
        assert_eq!(
            rx.recv_timeout(WAIT).unwrap(),
            Event::ArtStatus {
                generation: l.state().generation,
                report
            }
        );
        let report = self::report(&[protocol::ART, art::STATUS, 0]);
        dispatch(&report, &mut requests, &l.shared);
        assert_eq!(
            rx.recv_timeout(WAIT).unwrap(),
            Event::ArtStatus {
                generation: l.state().generation,
                report
            }
        );
    }

    #[test]
    fn same_key_requests_take_turns_and_get_their_own_replies() {
        let fake = Fake::default();
        fake.hold.store(true, Ordering::Relaxed);
        let l = Arc::new(link(&fake));
        let first = std::thread::spawn({
            let l = l.clone();
            move || status(&l, 1, WAIT)
        });
        fake.wait_written(1);
        let second = std::thread::spawn({
            let l = l.clone();
            move || status(&l, 2, WAIT)
        });
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            fake.written().len(),
            1,
            "the second waits until the first is answered"
        );

        fake.release_one();
        assert_eq!(first.join().unwrap().unwrap(), 1);
        fake.wait_written(2);
        fake.release_one();
        assert_eq!(second.join().unwrap().unwrap(), 2);
    }

    /// A tagged request of its own (proto, command): `cmd` keeps the keys apart.
    fn ask(l: &Link, cmd: u8, timeout: Duration) -> Result<u8> {
        l.request(
            &[protocol::SETTINGS, cmd, cmd],
            protocol::SETTINGS,
            cmd,
            timeout,
        )
        .map(|r| r[2])
    }

    #[test]
    fn at_most_max_in_flight_requests_are_on_the_wire() {
        // #739: a connect's burst from several threads, each its own command.
        let fake = Fake::default();
        fake.hold.store(true, Ordering::Relaxed);
        let l = Arc::new(link(&fake));
        let asks: Vec<_> = (1..=5u8)
            .map(|cmd| {
                let l = l.clone();
                std::thread::spawn(move || ask(&l, cmd, WAIT))
            })
            .collect();
        fake.wait_written(MAX_IN_FLIGHT);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            fake.written().len(),
            MAX_IN_FLIGHT,
            "the rest wait for a reply"
        );
        // Each reply makes room for one more, and every caller gets its own answer.
        for n in MAX_IN_FLIGHT + 1..=5 {
            fake.release_one();
            fake.wait_written(n);
            assert_eq!(fake.written().len(), n);
        }
        for _ in 0..MAX_IN_FLIGHT {
            fake.release_one();
        }
        let mut got: Vec<u8> = asks
            .into_iter()
            .map(|a| a.join().unwrap().unwrap())
            .collect();
        got.sort();
        assert_eq!(got, [1, 2, 3, 4, 5]);
    }

    #[test]
    fn nothing_overtakes_a_request_waiting_for_room() {
        let fake = Fake::default();
        fake.hold.store(true, Ordering::Relaxed);
        let l = Arc::new(link(&fake));
        let first: Vec<_> = (1..=MAX_IN_FLIGHT as u8)
            .map(|cmd| {
                let l = l.clone();
                std::thread::spawn(move || ask(&l, cmd, WAIT))
            })
            .collect();
        fake.wait_written(MAX_IN_FLIGHT);
        let third = std::thread::spawn({
            let l = l.clone();
            move || ask(&l, 9, WAIT)
        });
        std::thread::sleep(Duration::from_millis(50));
        l.send(&[protocol::SETTINGS, 0x20, 0x20]).unwrap(); // a plain send after it
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(
            fake.written().len(),
            MAX_IN_FLIGHT,
            "the send waits behind the request"
        );
        fake.release_one();
        fake.wait_written(MAX_IN_FLIGHT + 2);
        let order: Vec<u8> = fake.written()[MAX_IN_FLIGHT..]
            .iter()
            .map(|w| w[1])
            .collect();
        assert_eq!(order, [9, 0x20], "in the order they were asked");
        while !fake.held.lock().unwrap().is_empty() {
            fake.release_one();
        }
        for a in first {
            a.join().unwrap().unwrap();
        }
        assert_eq!(third.join().unwrap().unwrap(), 9);
    }

    #[test]
    fn queued_time_does_not_count_against_the_reply_timeout() {
        // #755: on connect the art STATUS (1 s) queued behind the burst's slow requests and timed
        // out before it was ever written ("art: no reply from the keyboard").
        let fake = Fake::default();
        fake.hold.store(true, Ordering::Relaxed);
        let l = Arc::new(link(&fake));
        let slow: Vec<_> = (1..=MAX_IN_FLIGHT as u8)
            .map(|cmd| {
                let l = l.clone();
                std::thread::spawn(move || ask(&l, cmd, WAIT))
            })
            .collect();
        fake.wait_written(MAX_IN_FLIGHT);
        let timeout = Duration::from_millis(100);
        let art = std::thread::spawn({
            let l = l.clone();
            move || ask(&l, 9, timeout)
        });
        // Queued longer than its own timeout, then room on the wire.
        std::thread::sleep(timeout * 2);
        assert_eq!(fake.written().len(), MAX_IN_FLIGHT, "still queued");
        fake.release_one();
        fake.wait_written(MAX_IN_FLIGHT + 1);
        assert_eq!(
            fake.written()[MAX_IN_FLIGHT][1],
            9,
            "sent once there was room"
        );
        // Answered within its timeout from the write: a reply, not "no reply".
        while !fake.held.lock().unwrap().is_empty() {
            fake.release_one();
        }
        assert_eq!(art.join().unwrap().unwrap(), 9);
        for a in slow {
            a.join().unwrap().unwrap();
        }
    }

    #[test]
    fn a_request_queued_past_the_queue_wait_is_never_sent() {
        let fake = Fake::default();
        fake.hold.store(true, Ordering::Relaxed);
        let l = Arc::new(link(&fake));
        let slow: Vec<_> = (1..=MAX_IN_FLIGHT as u8)
            .map(|cmd| {
                let l = l.clone();
                std::thread::spawn(move || ask(&l, cmd, WAIT))
            })
            .collect();
        fake.wait_written(MAX_IN_FLIGHT);
        let started = Instant::now();
        let err = ask(&l, 9, Duration::from_millis(100)).unwrap_err();
        assert_eq!(err.to_string(), "no reply from the keyboard");
        let waited = started.elapsed();
        assert!(
            waited >= QUEUE_WAIT && waited < QUEUE_WAIT + Duration::from_millis(100),
            "told at the end of the queue wait, not its timeout later: {waited:?}"
        );
        while !fake.held.lock().unwrap().is_empty() {
            fake.release_one();
        }
        for a in slow {
            a.join().unwrap().unwrap();
        }
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(fake.written().len(), MAX_IN_FLIGHT, "never sent");
    }

    #[test]
    fn a_request_timing_out_on_the_wire_is_told_at_its_timeout() {
        let fake = Fake::default();
        fake.silent.store(true, Ordering::Relaxed);
        let l = link(&fake);
        let started = Instant::now();
        assert_eq!(
            status(&l, 1, Duration::from_millis(50))
                .unwrap_err()
                .to_string(),
            "no reply from the keyboard"
        );
        assert!(
            started.elapsed() < QUEUE_WAIT,
            "not held for the queue allowance"
        );
    }

    #[test]
    fn an_unanswered_request_is_counted_and_an_answered_or_unsent_one_isnt() {
        // #1548: what tells a reply the keyboard dropped from one it never owed.
        let fake = Fake::default();
        let l = Arc::new(link(&fake));
        status(&l, 1, WAIT).unwrap();
        l.send(&[protocol::SETTINGS, 0x20]).unwrap();
        assert_eq!(l.unanswered(), 0);
        fake.silent.store(true, Ordering::Relaxed);
        status(&l, 2, Duration::from_millis(50)).unwrap_err();
        assert_eq!(l.unanswered(), 1, "counted before its caller hears");
        // Queued past QUEUE_WAIT and never written: not the keyboard's silence.
        let slow: Vec<_> = (1..=MAX_IN_FLIGHT as u8)
            .map(|cmd| {
                let l = l.clone();
                std::thread::spawn(move || ask(&l, cmd, QUEUE_WAIT * 2))
            })
            .collect();
        std::thread::sleep(LATE_REPLY_GRACE + Duration::from_millis(100));
        ask(&l, 9, Duration::from_millis(50)).unwrap_err();
        assert_eq!(l.unanswered(), 1);
        for a in slow {
            a.join().unwrap().unwrap_err();
        }
        assert_eq!(l.unanswered(), 1 + MAX_IN_FLIGHT as u32);
    }

    #[test]
    fn the_unanswered_line_says_what_else_was_going_on() {
        assert_eq!(
            unanswered_line(
                (0xD7, 0x13),
                Duration::from_secs(1),
                Duration::from_millis(125_400),
                &[(0xD7, 0x01), (0xD6, 0x01)],
                2,
            ),
            "Foxglove link: no reply to D7 13 within 1000 ms (connected 125 s; also awaiting a \
             reply: D6 01, D7 01; 2 queued)"
        );
        assert!(
            unanswered_line((0xD5, 6), Duration::ZERO, Duration::ZERO, &[], 0)
                .contains("also awaiting a reply: none; 0 queued")
        );
    }

    #[test]
    fn each_connection_logs_its_first_unanswered_requests_and_the_count_goes_on() {
        let count = Arc::new(AtomicU32::new(0));
        let now = Instant::now();
        let key = (0xD7, 0x13);
        for connection in 1..=2 {
            let mut requests = Requests::for_connection(count.clone(), now);
            for n in 1..=UNANSWERED_LOGGED {
                let line = requests.miss(key, WAIT, now).unwrap();
                assert!(line.contains("no reply to D7 13"), "{n}: {line}");
                assert_eq!(
                    requests.late_line(key).unwrap(),
                    "Foxglove link: a late reply to D7 13 came after its timeout; dropped"
                );
            }
            let line = requests.miss(key, WAIT, now).unwrap();
            assert!(line.ends_with("counted, not logged"), "{line}");
            assert_eq!(requests.late_line(key), None);
            assert_eq!(requests.miss(key, WAIT, now), None);
            assert_eq!(
                count.load(Ordering::Relaxed),
                connection * (UNANSWERED_LOGGED + 2)
            );
        }
    }

    #[test]
    fn a_request_whose_caller_gave_up_is_never_sent() {
        let fake = Fake::default();
        fake.hold.store(true, Ordering::Relaxed);
        let l = Arc::new(link(&fake));
        let first = std::thread::spawn({
            let l = l.clone();
            move || status(&l, 1, WAIT)
        });
        fake.wait_written(1);
        assert_eq!(
            status(&l, 2, Duration::from_millis(100))
                .unwrap_err()
                .to_string(),
            "no reply from the keyboard"
        );
        fake.release_one();
        assert_eq!(first.join().unwrap().unwrap(), 1);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(fake.written().len(), 1);
    }

    #[test]
    fn a_late_reply_does_not_answer_the_next_request() {
        let fake = Fake::default();
        fake.hold.store(true, Ordering::Relaxed);
        let l = link(&fake);
        // The first request times out; its reply only arrives afterwards.
        assert!(status(&l, 1, Duration::from_millis(100)).is_err());
        fake.wait_written(1);
        let second = std::thread::spawn({
            let l = Arc::new(l);
            let fake = fake.clone();
            move || {
                std::thread::sleep(Duration::from_millis(50));
                fake.release_one(); // the late reply to request 1
                let got = status(&l, 2, WAIT);
                fake.wait_written(2);
                (got, l)
            }
        });
        std::thread::sleep(Duration::from_millis(700));
        fake.release_one(); // the real reply to request 2
        let (got, _l) = second.join().unwrap();
        assert_eq!(got.unwrap(), 2);
    }

    #[test]
    fn unanswered_request_times_out() {
        let fake = Fake::default();
        fake.silent.store(true, Ordering::Relaxed);
        let l = link(&fake);
        let start = Instant::now();
        let e = status(&l, 1, Duration::from_millis(200)).unwrap_err();
        assert_eq!(e.to_string(), "no reply from the keyboard");
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn sends_go_out_in_order() {
        let fake = Fake::default();
        fake.silent.store(true, Ordering::Relaxed);
        let l = link(&fake);
        for y in 0..5u8 {
            l.send(&[0xD5, 0x03, y]).unwrap();
        }
        fake.wait_written(5);
        let ys: Vec<u8> = fake.written().iter().map(|w| w[2]).collect();
        assert_eq!(ys, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn dropped_subscriptions_are_forgotten() {
        let fake = Fake::default();
        let l = link(&fake);
        drop(l.subscribe(|_| false));
        fake.push(&[0xFF, 1, 0, 0]);
        let end = Instant::now() + WAIT;
        while !l.shared.subscribers.lock().unwrap().is_empty() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(l.shared.subscribers.lock().unwrap().is_empty());
    }

    #[test]
    fn reconnects_after_the_keyboard_goes_away() {
        let fake = Fake::default();
        let l = link(&fake);
        let first = l.state().generation;
        let (tx, rx) = mpsc::channel();
        let _subscription = l.subscribe_events(move |event| {
            let _ = tx.send(event);
        });
        assert!(matches!(rx.recv_timeout(WAIT).unwrap(), Event::State(_)));

        fake.disconnect();
        let Event::State(s) = rx.recv_timeout(WAIT).unwrap() else {
            panic!("state")
        };
        assert!(s.connected.is_none());
        assert!(s.error.is_some());
        assert!(
            l.send(&protocol::present()).is_err(),
            "sends fail fast while away"
        );

        fake.dead.store(false, Ordering::Relaxed);
        let Event::State(s) = rx.recv_timeout(Duration::from_secs(5)).unwrap() else {
            panic!("state")
        };
        assert!(s.connected.is_some());
        assert_eq!(s.generation, first + 1);
    }

    /// The state names the bus the opener used, and follows it across a reconnect: the left
    /// half unplugged (USB to Bluetooth) and plugged back in (an arrival reconnects to USB).
    #[test]
    fn the_state_names_the_opened_bus_across_reconnects() {
        let route = Arc::new(Mutex::new(Bus::Usb));
        let r = route.clone();
        let l = Link::start(Box::new(move || {
            Ok((
                Box::new(Fake::default()) as Box<dyn RawHid>,
                Connected {
                    product: "Eyelash Corne".into(),
                    hello: None,
                    bus: *r.lock().unwrap(),
                },
            ))
        }));
        assert_eq!(l.wait_connected(WAIT).unwrap().bus, Bus::Usb);
        let (tx, rx) = mpsc::channel();
        let _subscription = l.subscribe_events(move |event| {
            if let Event::State(s) = event {
                if let Some(c) = s.connected {
                    let _ = tx.send((s.generation, c.bus));
                }
            }
        });
        for (bus, label) in [(Bus::Bluetooth, "BLE"), (Bus::Usb, "USB")] {
            let before = l.state().generation;
            *route.lock().unwrap() = bus;
            l.reconnect();
            // Start: the reconnect. Stop: the next connection's State event (or WAIT).
            let seen = loop {
                let (generation, seen) = rx.recv_timeout(WAIT).expect("reconnected");
                if generation > before {
                    break seen;
                }
            };
            assert_eq!((seen, seen.label()), (bus, label));
        }
        assert_eq!(Bus::Unknown.label(), "USB");
    }
}
