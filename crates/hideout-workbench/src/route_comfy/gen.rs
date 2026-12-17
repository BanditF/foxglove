//! The picture and video maker as a hub-started local service (plan G4c, `g4-plan.md` 2.5 and
//! 4.2): [`Gen`] starts it through the hub, checks that it is ours, stops it once when idle, when
//! Gaming mode turns on after a job and at a quit, and takes the graphics card through the
//! [`GpuGate`] stand-in. It runs nothing itself: every outside effect is a trait ([`Hub`],
//! [`GpuGate`], the clock, the log's sink), so the tests use fakes and no process, card or
//! network is touched.
//!
//! What must hold:
//! - **Ours.** The hub's answer `running, ours: false` means another program answers on the port:
//!   nothing is used and nothing is stopped ([`GenFailure::PortTaken`]). Only a service the hub
//!   said it started (`ours`) is ever asked to stop, and the hub refuses the rest as a second guard.
//! - **Gaming and the card, at three points** (plan 4.2): before the start, under the card's lock
//!   (a second read), and at a job's end. `hub.gaming` true is the only gaming hold; the keyboard's
//!   game layer is not one. While it holds, nothing starts. A running job is never cut: at its end
//!   the service is stopped at once, with no idle wait.
//! - **One idle deadline.** [`Gen::end_job`] arms one deadline (`generator_idle_s` of the pin);
//!   [`Gen::deadline`] is what the app's loop sleeps on and [`Gen::on_deadline`] what it runs when
//!   it passes. A job that begins disarms it. No ticking, no polling.
//! - **A quit.** The manifest's `stop_with_app = true` is the hub's own backstop. [`Gen::on_quit`]
//!   stops an idle service at once and says when a job still runs, so the job client can interrupt
//!   it first.
//! - **Errors are codes.** [`GenFailure`] carries no words (they come with the job client, G4d).
//!   A log line names the service and what happened, never the hub's free text and never a path.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::RpcError;
use serde_json::{json, Value};

use super::pin::Pin;
use crate::diag::{self, Sink};
use crate::route_local::warm::{Clock, Server, START, STOP};
use crate::route_local::{Held, Machine};

/// The hub's id of the service (the manifest's `[[local_service]]`, the pin's `service`).
pub const SERVICE: &str = "comfyui";
/// The manifest's `start_s`: a cold start imports torch. A test keeps the two the same.
pub const START_S: u64 = 180;
/// The manifest's `stop_s`.
pub const STOP_S: u64 = 30;
/// Slack on top of the hub's own start limit for its answer and event to arrive.
pub const HUB_SLACK_S: u64 = 10;
/// How long a job waits for the card's lock held by another AI job (the Workbench's own
/// `lock_wait_s`, `runtimes/lm-studio.toml`).
pub const LOCK_WAIT_S: u64 = 120;
/// What the lock's holder record says.
pub const LOCK_PURPOSE: &str = "Workbench: make a picture or video";
/// The hub's error id for a permission the user has not given.
pub const DENIED: &str = "local.denied";

/// Why a job could not begin. Codes only: the words are the job client's (G4d).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenFailure {
    /// A job runs already.
    Busy,
    /// Gaming mode is on (`hub.gaming`): nothing starts.
    Gaming,
    /// The card is set aside for a game (the reservation file or `gpu.reserved`).
    Reserved,
    /// Another AI job held the card's lock past the wait.
    GpuBusy,
    /// The job needs more graphics memory than is free (both known, MiB).
    Room { need_mib: u64, free_mib: u64 },
    /// The hub refused for want of the user's permission (`local.denied`).
    NotAllowed,
    /// `running, ours: false`: another program answers where the service starts.
    PortTaken,
    /// The hub says the service failed or stopped, or never settled within its limit.
    StartFailed,
    /// The hub refused the call (an older hub, a withdrawn version, a lab hub): its code.
    HubRefused { code: i64 },
    /// The hub's answer could not be read.
    Unreadable,
}

/// A call to the hub. The app's loop owns the connection, so the real one queues the call and
/// waits; tests answer from a script. It must not call back into [`Gen`].
pub trait Hub: Send + Sync {
    /// `method` (`local.service.start` or `.stop`) for `service`: the hub's answer
    /// (`{service, state, ours}`), or its error.
    fn call(&self, method: &str, service: &str) -> Result<Value, RpcError>;
    /// The next `local.service.state` word for `service`, waiting at most `limit`; None if none came.
    fn settle(&self, service: &str, limit: Duration) -> Option<Value>;
}

/// What a job asks of the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Need {
    /// Graphics memory the job needs (MiB), when measured. None: not known, the job runs.
    pub mib: Option<u64>,
}

/// The answer of [`GpuGate::admit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admit {
    Go,
    Gaming,
    Reserved,
    Busy,
    Room { need_mib: u64, free_mib: u64 },
}

/// The one seam to the card (plan 4.2 and 4.3's `GpuGate { admit(need) -> Admit, done() }`): the
/// stand-in is [`LockGate`]; G3 replaces it with ledger admission and nothing else changes.
pub trait GpuGate: Send + Sync {
    /// Takes the card for one job, or says why not. After `Go`, [`GpuGate::done`] gives it back.
    fn admit(&self, need: Need) -> Admit;
    /// The job is over (and the card freed): gives the card back. A call with nothing held is fine.
    fn done(&self);
}

/// The stand-in until G3 lands (plan 4.2): gaming and the reservation read live, then the
/// existing GPU lock (Thicket's card lock) held for the whole job (the wait is the overlapped one,
/// no polling), then both read again under it, then a known need against a known free reading.
pub struct LockGate {
    machine: Arc<dyn Machine + Send + Sync>,
    wait: Duration,
    held: Mutex<Option<Held>>,
}

impl LockGate {
    pub fn new(machine: Arc<dyn Machine + Send + Sync>, wait: Duration) -> LockGate {
        LockGate {
            machine,
            wait,
            held: Mutex::new(None),
        }
    }

    fn hold(&self) -> MutexGuard<'_, Option<Held>> {
        self.held.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn set_aside(&self) -> Option<Admit> {
        if self.machine.gaming() {
            Some(Admit::Gaming)
        } else if self.machine.reserved_file() {
            Some(Admit::Reserved)
        } else {
            None
        }
    }
}

impl GpuGate for LockGate {
    fn admit(&self, need: Need) -> Admit {
        // One job holds the card at a time: a second ask is busy, not a wait on our own lock.
        if self.hold().is_some() {
            return Admit::Busy;
        }
        if let Some(no) = self.set_aside() {
            return no;
        }
        let Some(held) = self.machine.lock(LOCK_PURPOSE, self.wait, &mut || {}) else {
            return Admit::Busy;
        };
        // Read again under the lock: a game may have started while this job waited for it.
        if let Some(no) = self.set_aside() {
            drop(held);
            return no;
        }
        if let (Some(need_mib), Some(free_mib)) = (need.mib, self.machine.free_vram_mib()) {
            if free_mib < need_mib {
                drop(held);
                return Admit::Room { need_mib, free_mib };
            }
        }
        *self.hold() = Some(held);
        Admit::Go
    }

    fn done(&self) {
        drop(self.hold().take());
    }
}

/// What a quit found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quit {
    /// The service was ours and idle: the hub was asked to stop it.
    Stopped,
    /// A job runs: the job client interrupts it first; the hub's `stop_with_app` is the backstop.
    JobRunning,
    /// Nothing of ours is running.
    Nothing,
}

struct Inner {
    /// The hub said it started the service (its record): only then is it asked to stop it.
    ours: bool,
    /// A job holds the card.
    running: bool,
    /// The `hub.gaming` fact as last told (no fact is false).
    gaming: bool,
    /// When the idle stop is due; None when disarmed.
    deadline: Option<Instant>,
}

/// The picture and video maker's service.
pub struct Gen {
    hub: Arc<dyn Hub>,
    gate: Arc<dyn GpuGate>,
    clock: Clock,
    sink: Sink,
    idle: Duration,
    inner: Mutex<Inner>,
}

impl Gen {
    pub fn new(
        pin: &Pin,
        hub: Arc<dyn Hub>,
        gate: Arc<dyn GpuGate>,
        clock: Clock,
        sink: Sink,
    ) -> Gen {
        Gen {
            hub,
            gate,
            clock,
            sink,
            idle: Duration::from_secs(pin.generator_idle_s),
            inner: Mutex::new(Inner {
                ours: false,
                running: false,
                gaming: false,
                deadline: None,
            }),
        }
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn say(&self, text: &str) {
        (self.sink)(&diag::bounded(&format!("{SERVICE}: {text}")));
    }

    /// Whether the hub said it started the service.
    pub fn ours(&self) -> bool {
        self.inner().ours
    }

    /// Whether a job holds the card.
    pub fn running(&self) -> bool {
        self.inner().running
    }

    /// The `hub.gaming` fact was told (a missing fact is off). On with nothing running, an
    /// idle service of ours is stopped at once. On during a job, nothing is cut: [`Gen::end_job`]
    /// stops it.
    pub fn on_gaming(&self, on: bool) {
        let mut g = self.inner();
        if g.gaming == on {
            return;
        }
        g.gaming = on;
        self.say(if on {
            "gaming mode on"
        } else {
            "gaming mode off"
        });
        if on && !g.running {
            g.deadline = None;
            self.stop(&mut g, "gaming");
        }
    }

    /// A job begins: gaming, the card, then the service through the hub. On an error nothing is
    /// held. The caller then connects, submits and follows (G4d), then calls [`Gen::end_job`].
    pub fn begin_job(&self, need: Need) -> Result<(), GenFailure> {
        let mut g = self.inner();
        if g.running {
            return Err(GenFailure::Busy);
        }
        if g.gaming {
            self.say("job not started: gaming mode is on");
            return Err(GenFailure::Gaming);
        }
        // A queued job disarms the idle stop.
        g.deadline = None;
        match self.gate.admit(need) {
            Admit::Go => {}
            Admit::Gaming => {
                self.say("job not started: gaming mode is on");
                return Err(GenFailure::Gaming);
            }
            Admit::Reserved => {
                self.say("job not started: the graphics card is set aside for a game");
                return Err(GenFailure::Reserved);
            }
            Admit::Busy => {
                self.say("job not started: another AI job holds the graphics card");
                return Err(GenFailure::GpuBusy);
            }
            Admit::Room { need_mib, free_mib } => {
                self.say(&format!(
                    "job not started: needs {need_mib} MiB, {free_mib} MiB free"
                ));
                return Err(GenFailure::Room { need_mib, free_mib });
            }
        }
        match self.start(&mut g) {
            Ok(()) => {
                g.running = true;
                Ok(())
            }
            Err(e) => {
                self.gate.done();
                // Nothing runs and nothing holds the card: a service that is ours still idles out.
                if g.ours {
                    g.deadline = Some((self.clock)() + self.idle);
                }
                Err(e)
            }
        }
    }

    /// The hub's start, until it settles.
    fn start(&self, g: &mut Inner) -> Result<(), GenFailure> {
        self.say("start asked");
        let answer = match self.hub.call(START, SERVICE) {
            Ok(v) => v,
            Err(e) => return Err(self.refused(&e, START)),
        };
        let mut read = Server::read(&answer, SERVICE);
        if matches!(read, Some((Server::Starting, _))) {
            let limit = Duration::from_secs(START_S + HUB_SLACK_S);
            read = self
                .hub
                .settle(SERVICE, limit)
                .and_then(|v| Server::read(&v, SERVICE));
            if read.is_none() {
                self.say("start did not settle");
                return Err(GenFailure::StartFailed);
            }
        }
        match read {
            Some((Server::Running, true)) => {
                g.ours = true;
                self.say("running, started by Hideout");
                Ok(())
            }
            Some((Server::Running, false)) => {
                // Not ours: never used, never stopped.
                g.ours = false;
                self.say("running, but not started by Hideout: not used");
                Err(GenFailure::PortTaken)
            }
            Some((Server::Starting, _)) | None => {
                self.say("start answer not understood");
                Err(GenFailure::Unreadable)
            }
            Some((state, _)) => {
                g.ours = false;
                self.say(&format!("start ended {state:?}").to_lowercase());
                Err(GenFailure::StartFailed)
            }
        }
    }

    /// A call the hub answered with an error: the code and id only, never its words.
    fn refused(&self, e: &RpcError, method: &str) -> GenFailure {
        let id = e
            .data
            .as_ref()
            .and_then(|d| d.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("-");
        self.say(&format!("{method} refused: code {} id {id}", e.code));
        if id == DENIED {
            GenFailure::NotAllowed
        } else {
            GenFailure::HubRefused { code: e.code }
        }
    }

    /// The job is over and the card already freed (`/free`, G4d): with Gaming mode on, the
    /// service is stopped at once, otherwise the idle deadline is armed. The card goes back
    /// after the stop, so a chat model can't load while the service still holds memory.
    pub fn end_job(&self) {
        let mut g = self.inner();
        if !g.running {
            return;
        }
        g.running = false;
        if g.gaming {
            g.deadline = None;
            self.stop(&mut g, "gaming");
        } else if g.ours {
            g.deadline = Some((self.clock)() + self.idle);
        }
        self.gate.done();
    }

    /// When the idle stop is due, for the loop to sleep on; None when nothing is armed.
    pub fn deadline(&self) -> Option<Instant> {
        self.inner().deadline
    }

    /// The loop's deadline passed: stops an idle service of ours. True when the hub was asked.
    pub fn on_deadline(&self) -> bool {
        let mut g = self.inner();
        match g.deadline {
            Some(due) if (self.clock)() >= due && !g.running => {
                g.deadline = None;
                self.stop(&mut g, "idle")
            }
            _ => false,
        }
    }

    /// Hideout quit: an idle service of ours is stopped at once. With a job running it says so.
    pub fn on_quit(&self) -> Quit {
        let mut g = self.inner();
        if g.running {
            return Quit::JobRunning;
        }
        g.deadline = None;
        if self.stop(&mut g, "quit") {
            Quit::Stopped
        } else {
            Quit::Nothing
        }
    }

    /// Asks the hub to stop the service, only when it is ours. True when the call went out.
    fn stop(&self, g: &mut Inner, why: &str) -> bool {
        if !g.ours {
            return false;
        }
        self.say(&format!("stop asked: {why}"));
        match self.hub.call(STOP, SERVICE) {
            Ok(v) => match Server::read(&v, SERVICE) {
                Some((Server::Stopped | Server::Failed, _)) => {
                    g.ours = false;
                    self.say("stopped");
                }
                Some((state, _)) => {
                    // Still answering: it stays ours and is stopped at the next end or quit.
                    self.say(&format!("stop answered {state:?}").to_lowercase());
                }
                None => self.say("stop answer not understood"),
            },
            Err(e) => {
                let _ = self.refused(&e, STOP);
            }
        }
        true
    }
}

/// The hub's start answer in the contract's shape, for tests and docs.
pub fn answer(state: &str, ours: bool) -> Value {
    json!({"service": SERVICE, "state": state, "ours": ours})
}
