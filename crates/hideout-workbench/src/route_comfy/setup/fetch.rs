//! Getting a file through the download core and its approval card (G4f). The install never
//! downloads by itself: each request goes through [`CardFetch`], which makes a [`Card`] for it,
//! asks its [`Press`] what the user pressed, and drives the card and the downloader exactly as the
//! card's own runner does ([`crate::download::card::run`]). The yes is the card's own
//! ([`crate::download::Approval`], bound to the whole request and used once); nothing here can make
//! one, and a request that is not valid or that the card refuses is never fetched.

use std::path::PathBuf;

use crate::download::card::{self, Fail};
use crate::download::core::Limits;
use crate::download::disk::Disk;
use crate::download::net::Transport;
use crate::download::{Action, Card, Control, Destination, Downloader, Item, Request, State, Why};

/// How a request ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    /// The right file is at this path (checked against the pinned size and SHA-256 by the core).
    Here(PathBuf),
    /// The user left the card (Not now, Close, Cancel) or nothing more was pressed.
    Declined,
    /// Paused: by Pause or by Gaming mode. What is downloaded is kept.
    Stopped(Why),
    /// Not enough room.
    NoRoom { need: u64, free: u64 },
    /// It failed in a way the card says (the words are the card's).
    Failed(Fail),
    /// The request or its place is not one the downloader may use.
    Unusable,
}

/// Gets one pinned file, or the several files of one model behind one card.
pub trait Fetch {
    fn fetch(&mut self, req: &Request, to: &Destination, key: &str) -> Fetched;

    /// The files of one model, under one card and one yes (G4f part 2, plan M1): `title` is the
    /// card's title (the model's), `on_file(n, of, id)` is told when file `n` of the `of` still to
    /// come begins. The paths are in the order of `reqs`; the first file that did not end in its
    /// file is the answer instead. The default asks for each file through [`Fetch::fetch`] (a fake
    /// that has no card), keyed by its own id.
    fn fetch_many(
        &mut self,
        _title: &str,
        reqs: &[Request],
        to: &Destination,
        _key: &str,
        on_file: &mut dyn FnMut(usize, usize, &str),
    ) -> Result<Vec<PathBuf>, Fetched> {
        let mut out = Vec::new();
        for (i, r) in reqs.iter().enumerate() {
            on_file(i + 1, reqs.len(), &r.id);
            match self.fetch(r, to, &r.id) {
                Fetched::Here(p) => out.push(p),
                why => return Err(why),
            }
        }
        Ok(out)
    }
}

/// What the user pressed. The real one is the page's controls; tests press by id.
pub trait Press {
    /// The id of the control pressed now on this card (`None`: the user left it). Called each time
    /// the card is waiting for the user.
    fn press(&mut self, card: &Card) -> Option<String>;
    /// The card changed while a download ran (draw it again).
    fn redraw(&mut self, _card: &Card) {}
    /// The card is paused for a game. `true`: the page held the run until the game ended, and the
    /// card carries on with the yes it already has (it is drawn again first). `false` (the
    /// default): the run ends here, the download kept.
    fn held(&mut self, _card: &Card) -> bool {
        false
    }
    /// A game holds now: no download starts, whatever was pressed (the default: none does).
    fn gaming(&self) -> bool {
        false
    }
}

/// The real way: a card, the downloader, the network and the disk.
pub struct CardFetch<'a> {
    pub net: &'a dyn Transport,
    pub disk: &'a dyn Disk,
    pub control: &'a Control,
    pub press: &'a mut dyn Press,
    pub log: &'a dyn Fn(&str),
    pub now_ms: &'a dyn Fn() -> u64,
    pub limits: Limits,
}

/// The most presses one card may take, so a press that never fits ends it.
const MAX_PRESSES: usize = 64;

impl Fetch for CardFetch<'_> {
    fn fetch(&mut self, req: &Request, to: &Destination, key: &str) -> Fetched {
        match self.drive(
            &req.title,
            std::slice::from_ref(req),
            to,
            key,
            &mut |_, _, _| {},
        ) {
            Ok(mut paths) => paths.pop().map_or(Fetched::Unusable, Fetched::Here),
            Err(why) => why,
        }
    }

    fn fetch_many(
        &mut self,
        title: &str,
        reqs: &[Request],
        to: &Destination,
        key: &str,
        on_file: &mut dyn FnMut(usize, usize, &str),
    ) -> Result<Vec<PathBuf>, Fetched> {
        self.drive(title, reqs, to, key, on_file)
    }
}

impl CardFetch<'_> {
    /// One card for `reqs`; the user's yes (one press) covers every file the card still has to get.
    fn drive(
        &mut self,
        title: &str,
        reqs: &[Request],
        to: &Destination,
        key: &str,
        on_file: &mut dyn FnMut(usize, usize, &str),
    ) -> Result<Vec<PathBuf>, Fetched> {
        let Some(first) = reqs.first() else {
            return Ok(Vec::new());
        };
        let dl = Downloader {
            net: self.net,
            disk: self.disk,
            dest: to,
            log: self.log,
            now_ms: self.now_ms,
            limits: self.limits,
        };
        let items: Vec<Item> = reqs
            .iter()
            .map(|req| {
                let have = match dl.held(req) {
                    crate::download::core::Held::Partial(n) => n,
                    _ => 0,
                };
                Item {
                    req: req.clone(),
                    on_pc: dl.on_pc(req),
                    have,
                }
            })
            .collect();
        let Ok(mut card) = Card::new(key, title, items, dl.free(first), to) else {
            return Err(Fetched::Unusable);
        };
        let mut paths = Vec::new();
        for req in reqs {
            match to.file_for(req) {
                Ok(p) => paths.push(p),
                Err(_) => return Err(Fetched::Unusable),
            }
        }
        let mut told: Option<(usize, usize)> = None;
        for _ in 0..MAX_PRESSES {
            let action = match card.state() {
                State::Done | State::Already => return Ok(paths),
                State::Cancelled => return Err(Fetched::Declined),
                State::Paused {
                    why: Why::Gaming, ..
                } => {
                    // A game: the page may hold the run here until it ends, and the yes already
                    // given then carries the download on (the card's own rule). Anything else
                    // ends the run, and the card's pause stays what it is.
                    if !self.press.held(&card) {
                        return Err(Fetched::Stopped(Why::Gaming));
                    }
                    match card.resume_after_gaming() {
                        Action::Nothing => return Err(Fetched::Stopped(Why::Gaming)),
                        a => a,
                    }
                }
                _ => {
                    let Some(id) = self.press.press(&card) else {
                        return Err(Self::resting(&card));
                    };
                    card.on_control(&id, (self.now_ms)())
                }
            };
            match action {
                Action::Nothing => {}
                // A press that came while a game began is not a go for a download.
                Action::Start(_) if self.press.gaming() => {
                    return Err(Fetched::Stopped(Why::Gaming));
                }
                Action::Start(start) => {
                    let press = &mut *self.press;
                    let mut tell = |c: &Card| {
                        if let Some((n, of, id)) = c.position() {
                            if told != Some((n, of)) {
                                told = Some((n, of));
                                on_file(n, of, &id);
                            }
                        }
                    };
                    tell(&card);
                    let control = self.control;
                    card::run(&mut card, &dl, start, self.control, &mut |c| {
                        tell(c);
                        // `card::run` clears every stop before it starts: a game that began between
                        // the check above and that clear is met here, at the first event, and the
                        // download stops between pieces.
                        if press.gaming() {
                            control.stop(Why::Gaming);
                        }
                        press.redraw(c)
                    });
                }
                Action::Stop(why) => self.control.stop(why),
                Action::Discard(reqs) => reqs.iter().for_each(|r| dl.discard(r)),
                Action::Recheck => card.recheck(dl.free(first)),
                Action::Dismiss => return Err(Fetched::Declined),
            }
        }
        Err(Self::resting(&card))
    }
}

impl CardFetch<'_> {
    /// What a card that nobody presses further stands for.
    fn resting(card: &Card) -> Fetched {
        match card.state() {
            State::Paused { why, .. } => Fetched::Stopped(*why),
            State::NoRoom { need, free } => Fetched::NoRoom {
                need: *need,
                free: *free,
            },
            State::Failed(Fail::Unusable) => Fetched::Unusable,
            State::Failed(f) => Fetched::Failed(f.clone()),
            _ => Fetched::Declined,
        }
    }
}
