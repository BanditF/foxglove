//! The install run behind the Engines block (G4f part 2, PR B): one background thread that runs
//! the install engine ([`crate::route_comfy::setup`]) and talks to the block by events, never by a
//! timer or a poll.
//!
//! - **One run at a time.** The block holds one [`Active`]; a press that would start a second is
//!   not a press.
//! - **Events, not polling.** The thread tells the block what the install said ([`Say::Event`]),
//!   what a card now shows ([`Say::Card`]) and how it ended ([`Say::Ended`]), each as one input of
//!   the app's loop. What the user pressed on a card comes back as one [`Msg`]; a game ending comes
//!   back as one [`Msg::GamingOff`].
//! - **The user's yes is the card's.** The run's downloads go through the download core's own card
//!   ([`CardFetch`]); this module only carries the user's presses to it. A press that is not one of
//!   that card's controls is dropped.
//! - **Fail closed.** A run that panics ends as an unfinished run (the block says Carry on); a
//!   stopped page (the sender gone) ends the card as left, not as said yes to.
//! - **Nothing is started by a test.** The engine is a trait: tests give a fake that uses the same
//!   card, press and gaming rules with a scripted network; the real one ([`SetupEngine`]) is built
//!   only by the shipped app.

use std::ffi::OsString;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use serde_json::Value;

use super::probe::Seams;
use super::{Ask, Made};
use crate::download::core::{utc_text, Control, Limits};
use crate::download::net::Transport;
use crate::download::Card;
use crate::gaming::Cause;
use crate::route_comfy::pin::Pin;
use crate::route_comfy::setup::fetch::{CardFetch, Press};
use crate::route_comfy::setup::root::Roots;
use crate::route_comfy::setup::{uv, Asked, Done, Event, Failure, Setup};

/// What the page tells a run.
#[derive(Debug)]
pub enum Msg {
    /// The id of a control the user pressed.
    Control(String),
    /// Gaming mode ended.
    GamingOff,
}

/// What a run tells the block.
#[derive(Debug)]
pub enum Say {
    /// The install said something (a step, a model file's turn).
    Event(Event),
    /// A card, as it is drawn now: its tree, whether it waits for the user, its key and the place of
    /// the file in turn among the files it still has to get.
    Card {
        tree: Value,
        waits: bool,
        key: String,
        position: Option<(usize, usize)>,
    },
    /// The run is over.
    Ended(Result<Done, Failure>),
}

/// Everything one run is given. The engine builds its own downloader and uv runner from its seams.
pub struct Job<'a> {
    pub pin: &'a Pin,
    pub seams: &'a Seams,
    pub data: &'a Path,
    pub asked: Asked,
    pub control: &'a Control,
    pub press: &'a mut dyn Press,
    /// `hub.gaming`: the cause while it holds.
    pub gaming: &'a dyn Fn() -> Option<Cause>,
    pub emit: &'a mut dyn FnMut(Event),
}

/// Runs the install on the calling thread, to its end or its first stop.
pub trait Engine: Send + Sync {
    fn run(&self, job: Job<'_>) -> Result<Done, Failure>;
}

/// The real install: the network is Windows' own, uv is the Workbench's own child, every folder is
/// judged by the engine before it is used.
pub struct SetupEngine {
    net: Arc<dyn Transport>,
    uv: Arc<dyn uv::Runner + Send + Sync>,
}

/// No network where there is none to use (the engine is Windows' only).
#[cfg(not(windows))]
struct NoNet;

#[cfg(not(windows))]
impl Transport for NoNet {
    fn open(
        &self,
        _url: &str,
        _ask: &crate::download::net::Ask,
    ) -> Result<
        (crate::download::net::Head, Box<dyn std::io::Read + Send>),
        crate::download::net::NetError,
    > {
        Err(crate::download::net::NetError::Failed)
    }
}

impl SetupEngine {
    /// This PC: the system's HTTP stack and the real uv runner.
    pub fn real() -> SetupEngine {
        #[cfg(windows)]
        let net: Arc<dyn Transport> = Arc::new(crate::download::winhttp::WinHttp);
        #[cfg(not(windows))]
        let net: Arc<dyn Transport> = Arc::new(NoNet);
        SetupEngine {
            net,
            uv: Arc::new(uv::ProcRunner),
        }
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

impl Engine for SetupEngine {
    fn run(&self, job: Job<'_>) -> Result<Done, Failure> {
        // The folders are confirmed here again; a pin that names others is refused.
        let roots = Roots::confined(job.pin).map_err(Failure::Folder)?;
        // One line for the log: ids and error classes only, never an address or a path.
        let log = |line: &str| log::info!("workbench: {line}");
        let ms = now_ms;
        let text = || utc_text(now_ms());
        let mut fetch = CardFetch {
            net: &*self.net,
            disk: &*job.seams.disk,
            control: job.control,
            press: job.press,
            log: &log,
            now_ms: &ms,
            limits: Limits::default(),
        };
        let env: &(dyn Fn(&str) -> Option<OsString> + Send + Sync) = &*job.seams.env;
        let mut setup = Setup {
            pin: job.pin,
            roots: &roots,
            lock_text: crate::route_comfy::LOCK_TXT,
            data_dir: job.data,
            chain: &*job.seams.chain,
            fetch: &mut fetch,
            uv: &*self.uv,
            fs: &*job.seams.fs,
            disk: &*job.seams.disk,
            env,
            registry: &*job.seams.registry,
            gaming: job.gaming,
            limits: Default::default(),
            now: &text,
            log: &log,
        };
        setup.run(job.asked, job.emit)
    }
}

/// A run that is going.
pub struct Active {
    /// Which run: what an older run says later is dropped.
    pub gen: u64,
    to: Sender<Msg>,
    control: Arc<Control>,
    gaming: Arc<AtomicBool>,
}

impl Active {
    /// A control the user pressed, on to the run's card.
    pub fn press(&self, id: &str) {
        // A download runs on the run's own thread and reads no press, so Pause and Cancel reach
        // it through its control; the queued press is dropped before the next card is shown.
        if id.ends_with("-pause") {
            self.control.stop(crate::download::Why::User);
        } else if id.ends_with("-cancel") {
            self.control.stop(crate::download::Why::Cancel);
        }
        let _ = self.to.send(Msg::Control(id.to_string()));
    }

    /// Gaming mode changed: on stops a running download between pieces (what is downloaded is
    /// kept) and holds every step; off lets a held card carry on with the yes it has.
    pub fn gaming(&self, on: bool) {
        self.gaming.store(on, Ordering::SeqCst);
        if on {
            self.control.stop(crate::download::Why::Gaming);
        } else {
            let _ = self.to.send(Msg::GamingOff);
        }
    }
}

impl Drop for Active {
    /// The block is gone: a download in flight is stopped between pieces, what came is kept.
    fn drop(&mut self) {
        self.control.stop(crate::download::Why::User);
    }
}

/// The page's end of a card: shows it to the block, then waits for what the user presses.
struct PagePress {
    gen: u64,
    tx: Sender<crate::live::Input>,
    rx: Receiver<Msg>,
    gaming: Arc<AtomicBool>,
}

impl PagePress {
    fn say(&self, say: Say) {
        let _ = self
            .tx
            .send(crate::live::Input::Maker(Made::Run { gen: self.gen, say }));
    }

    fn show(&self, card: &Card) {
        if let Ask::Card { tree, waits } = Ask::card(card) {
            self.say(Say::Card {
                tree,
                waits,
                key: card.key().to_string(),
                position: card.position().map(|(n, of, _)| (n, of)),
            });
        }
    }
}

impl Press for PagePress {
    fn press(&mut self, card: &Card) -> Option<String> {
        // What was pressed while a download ran has been answered by its control.
        while self.rx.try_recv().is_ok() {}
        self.show(card);
        loop {
            match self.rx.recv() {
                // Only this card's own controls count.
                Ok(Msg::Control(id)) if card.button_for(&id).is_some() => return Some(id),
                Ok(_) => {}
                // The page is gone: the card is left as it is.
                Err(_) => return None,
            }
        }
    }

    fn redraw(&mut self, card: &Card) {
        self.show(card);
    }

    fn gaming(&self) -> bool {
        self.gaming.load(Ordering::SeqCst)
    }

    fn held(&mut self, card: &Card) -> bool {
        self.show(card);
        loop {
            match self.rx.recv() {
                // A game that ended earlier and one that began since are told apart by the flag.
                Ok(Msg::GamingOff) if !self.gaming.load(Ordering::SeqCst) => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
    }
}

/// Starts a run on a thread of its own. `None` when the thread could not start.
#[allow(clippy::too_many_arguments)]
pub fn spawn(
    engine: Arc<dyn Engine>,
    pin: Pin,
    seams: Seams,
    data: PathBuf,
    asked: Asked,
    gen: u64,
    gaming_now: bool,
    tx: Sender<crate::live::Input>,
) -> Option<Active> {
    let (to, rx) = mpsc::channel();
    let control = Arc::new(Control::new());
    let gaming = Arc::new(AtomicBool::new(gaming_now));
    let active = Active {
        gen,
        to,
        control: control.clone(),
        gaming: gaming.clone(),
    };
    let work = move || {
        let mut press = PagePress {
            gen,
            tx: tx.clone(),
            rx,
            gaming: gaming.clone(),
        };
        let say = |s: Say| {
            let _ = tx.send(crate::live::Input::Maker(Made::Run { gen, say: s }));
        };
        let flag = gaming.clone();
        let held = move || flag.load(Ordering::SeqCst).then_some(Cause::Unnamed);
        let ended = catch_unwind(AssertUnwindSafe(|| {
            let mut emit = |ev: Event| say(Say::Event(ev));
            engine.run(Job {
                pin: &pin,
                seams: &seams,
                data: &data,
                asked,
                control: &control,
                press: &mut press,
                gaming: &held,
                emit: &mut emit,
            })
        }))
        .unwrap_or_else(|_| {
            log::warn!("workbench: the maker's setup stopped unexpectedly");
            Err(Failure::Unfinished("the run stopped unexpectedly"))
        });
        say(Say::Ended(ended));
    };
    crate::live::background("workbench-maker-run", work).then_some(active)
}
