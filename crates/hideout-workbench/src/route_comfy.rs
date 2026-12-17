//! The picture and video maker (plan G4, `review\workbench\g4-plan.md`), first slice (G4a): the PIN
//! as data and the check that the pinned copy is on this PC and intact. Nothing here starts, runs,
//! downloads or installs anything: the install is On-call's script (`tools\comfyui-install.ps1`),
//! run only after the user's own yes for each download; the job client and the page come in later
//! slices.
//!
//! - [`pin`]: `runtimes/comfyui.toml` + the locked Python parts (`runtimes/comfyui-lock.txt`), read
//!   strictly: an odd key, a bad hash, a path under AppData or a host that is not a plain name
//!   refuses the whole file.
//! - [`install`]: the start check of the pinned copy (`install.json` against the files on disk),
//!   shallow (size, time, the files that run first) or full (every file's hash), through a small
//!   file-system trait so tests use fakes and scratch folders.
//! - [`job`] (G4d): the job client: submit with our own id, follow the events, collect the files into the
//!   outputs folder, stop, `/free`; with [`socket`] (the event stream behind a trait: the websocket crate
//!   is not added yet), [`template`], [`outputs`] and [`times`].
//! - [`setup`] (G4f): the in-app install of the pinned copy: the same steps as the script, the
//!   download core for each file, uv as the Workbench's own child, every step behind a fake in tests.
//! - [`gen`] (G4c): the service through the hub (start, `ours`, idle, gaming and quit stops) and the
//!   GPU stand-in; effects are traits, so tests use a fake hub and a fake clock.

pub mod gen;
pub mod install;
pub mod job;
pub mod options;
pub mod outputs;
pub mod pin;
pub mod setup;
pub mod socket;
pub mod template;
pub mod times;

/// The shipped pin: the version, the archive and its SHA-256, the hosts, the model files.
pub const PIN_TOML: &str = include_str!("../runtimes/comfyui.toml");
/// The shipped lock: Thicket's hash-locked Python environment for that version.
pub const LOCK_TXT: &str = include_str!("../runtimes/comfyui-lock.txt");
/// The built-in node classes of the pinned version (empty until On-call records them).
pub const NODES_TXT: &str = include_str!("../runtimes/comfyui-nodes.txt");

/// Whether this build ships template data (the graphs, slots and option lists of
/// `templates\<id>\`). PR 3 of G5b ships them and turns this on; until then no job can be made
/// here and the Generate page says so ([`crate::maker::Ready`]).
pub const TEMPLATES_SHIPPED: bool = false;
