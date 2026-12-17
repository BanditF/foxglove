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

/// Gets one pinned file.
pub trait Fetch {
    fn fetch(&mut self, req: &Request, to: &Destination, key: &str) -> Fetched;
}

/// What the user pressed. The real one is the page's controls; tests press by id.
pub trait Press {
    /// The id of the control pressed now on this card (`None`: the user left it). Called each time
    /// the card is waiting for the user.
    fn press(&mut self, card: &Card) -> Option<String>;
    /// The card changed while a download ran (draw it again).
    fn redraw(&mut self, _card: &Card) {}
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
        let dl = Downloader {
            net: self.net,
            disk: self.disk,
            dest: to,
            log: self.log,
            now_ms: self.now_ms,
            limits: self.limits,
        };
        let held = dl.held(req);
        let on_pc = dl.on_pc(req);
        let have = match held {
            crate::download::core::Held::Partial(n) => n,
            _ => 0,
        };
        let item = Item {
            req: req.clone(),
            on_pc,
            have,
        };
        let Ok(mut card) = Card::new(key, &req.title, vec![item], dl.free(req), to) else {
            return Fetched::Unusable;
        };
        let Ok(path) = to.file_for(req) else {
            return Fetched::Unusable;
        };
        for _ in 0..MAX_PRESSES {
            match card.state() {
                State::Done | State::Already => return Fetched::Here(path),
                State::Cancelled => return Fetched::Declined,
                State::Paused {
                    why: Why::Gaming, ..
                } => return Fetched::Stopped(Why::Gaming),
                _ => {}
            }
            let Some(id) = self.press.press(&card) else {
                return Self::resting(&card);
            };
            match card.on_control(&id, (self.now_ms)()) {
                Action::Nothing => {}
                Action::Start(start) => {
                    let press = &mut *self.press;
                    card::run(&mut card, &dl, start, self.control, &mut |c| {
                        press.redraw(c)
                    });
                }
                Action::Stop(why) => self.control.stop(why),
                Action::Discard(reqs) => reqs.iter().for_each(|r| dl.discard(r)),
                Action::Recheck => card.recheck(dl.free(req)),
                Action::Dismiss => return Fetched::Declined,
            }
        }
        Self::resting(&card)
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
