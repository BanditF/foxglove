//! The download core and its approval card (G4e; plan `review\workbench\g4-plan.md` section 3,
//! shared by G4f's install and G6's Models). Nothing downloads without the user's own press of
//! a card that says what, from where, how big and where it lands.
//!
//! - [`request`]: one file as data (the pin's, never the network's) and the one place it may
//!   land: `<app data>\downloads\<folder>\<file>`, names from `[A-Za-z0-9._-]` only.
//! - [`net`] and [`disk`]: the network and the disk as small traits, so tests are fakes.
//!   [`winhttp`] is the real network (Windows' own stack, system TLS, no redirect followed by
//!   the stack).
//! - [`core`]: the downloader: a partial file with a sidecar, `Range` with `If-Range`, the
//!   pinned SHA-256 read before the final name, the host list on every redirect, records in the
//!   shape of `local-model-downloads.json`.
//! - [`card`]: the approval card, its states and its tree, and [`card::run`], which drives a
//!   press to the end one file at a time.
//! - [`words`]: every user word of it, in one place.
//!
//! No window, no clock loop and no poll: everything happens when a press, data or a stop
//! arrives. The card is placed by its user (G4f's Engines block, G6's Models); this slice only
//! builds it.

pub mod card;
pub mod core;
pub mod disk;
pub mod net;
pub mod request;
#[cfg(windows)]
pub mod winhttp;
pub mod words;

pub use self::card::{Action, Button, Card, Item, State};
pub use self::core::{Approval, Control, Downloader, Event, Outcome, Why};
pub use self::request::{Destination, Request};
