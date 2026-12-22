//! The Workbench's use of the ACP client (step 3, wave 2; plan in
//! `review\workbench\step3-acp-engine-plan.md`). UI-free logic and the page as a Hideout panel
//! tree; the Workbench service (A3) feeds it events and sends the trees.
//!
//! - [`conversation`]: one conversation folded from the engine's events. A mode the engine
//!   left by itself is set back at once and said in one line; a card nobody answered in time
//!   says so.
//! - [`page`]: the conversation's page: Mode and Model (only the route's own models), the
//!   engine's state (Starting, working, Compacting…, Waiting for you), a quiet context meter,
//!   the cost only where the route's figures are real, the transcript with its cards. Engine
//!   text only through the client's `shown_*` accessors.
//! - [`delete`]: a deleted conversation also leaves the engine's own config folder; what stays
//!   ([`delete::Kept`]) says why, with Try again or Show folder. (A3 S5) The whole cleanup
//!   ([`delete::cleanup`]: the engine's copy, the transcript, Undo's copies through S4's
//!   [`undo::Undo::remove_copies`]) and the row's confirm question ([`delete::ask`]).
//! - [`route_local`] (A3 S2): the local route as data (`runtimes/lm-studio.toml` + `models.toml`, G1): the reservation
//!   check, the shared model server (never started or stopped here), the model that fits, its load under
//!   Thicket's GPU lock, the engine's route variables, and unloading only what it loaded.
//! - [`route_comfy`] (G4a): the picture and video maker's pin as data (`runtimes/comfyui.toml`, its lock) and
//!   the check that the pinned copy is on this PC and intact. Nothing runs and nothing is downloaded here.
//! - [`download`] (G4e): the safe, resumable downloader and the approval card that asks first: one file
//!   at a time, a partial file with a sidecar, the pinned SHA-256 read before the final name, redirects only
//!   to the request's hosts, and only under the app's own data folder. Nothing is placed on a page yet.
//! - [`engines`] (A3 S2): the Engines section of the Workbench page, with Test.
//! - [`store`] (A3): the conversation index, written atomically with a `.bak`, and the
//!   transcripts.
//! - [`service`] (A3): the app the hub hosts (`hideout-workbench.exe`): the Workbench page, the
//!   list by folder, a new conversation's page with its folder, and (S3) live conversations.
//! - [`live`] (A3 S3): an engine's start off the page's thread, and the app's one channel.
//! - [`transcript`] (A3 S3): every event as a transcript line, and a conversation read back.
//! - [`earlier`] (A3 S7): the earlier Workbench's conversations, read through its methods:
//!   listed, opened read-only with their pictures ([`pictures`]: checked on the disk, made
//!   small, sent once), and deleted forever through it.
//! - [`generate`] (G5a): pictures and videos as Workbench pages: the job store, the section with
//!   its gallery, the list's group and a job's page with Show file, Play and Delete. Fake jobs
//!   only, behind a switch (`generate.toml`, `fake_jobs`) that is off in shipped data: no PC shows
//!   any of it yet. The job store is `<data>\generate\jobs.json` (an index, written atomically,
//!   at most 500 jobs, newest first; nothing is created until a job exists) with a record per job
//!   under `jobs\` (the recap) and a cache of small pictures under `thumbs\`; results live in
//!   the outputs folder (`C:\AI\outputs\Workbench`), named in the index by file name only. Every
//!   file the app shows, plays, reveals or deletes is checked first (plain local path, fixed
//!   drive, inside the outputs folder, no link, one name, an allowed kind) and the shell is never
//!   asked for one that fails. A [`generate::Surface`] value holds the controls a private app
//!   would not have.
//! - [`undo`] (A3 S4): Undo and Redo of Claude's file edits: a copy before each edit, a mark
//!   after it, a journal per conversation, and the note to Claude after an Undo.
//! - [`search`] (C5): project search: the tool server the engine is given for a conversation's
//!   folder, and the pause file Gaming mode and the reservation write for it.
//! - [`sleep`] (SD3): the sleep setting of the Engines section: how long Claude on this PC may sit
//!   unused before its model is let go, saved as `local_sleep_after_s`, and its words.
//! - [`key`] (W3-4a): the API-key row of Engines: what the app knows of the saved key (a yes or no),
//!   Save, Replace and Remove, and the words; the key goes to the hub and nowhere else.
//! - [`memory`] (W3-3): the Memory picker: Everyday or Long per conversation, the default in
//!   Engines, and which Long sizes are offered.
//! - [`layer`], [`layer_page`] (#2123 L3d): chat-only conversations through the conversation layer,
//!   behind the Engines switch (off by default): one streamed request to the model on this PC, no
//!   helper program, saved in the layer's own database (never in `conversations.json`) or, when
//!   Private, in memory only; Saving, the Active context meter, Stop, Retry, delete forever.
//! - [`settings`] (A3 S6): `workbench.toml`, the engine's install folder, defaulting to the
//!   hub's runtime folder for the pinned engine.

pub mod context;
pub mod conversation;
pub mod copy;
pub mod delete;
pub mod diag;
pub mod download;
pub mod earlier;
pub mod engines;
pub mod folders;
pub mod gaming;
pub mod generate;
pub mod key;
pub mod keyroute;
pub mod layer;
pub mod layer_page;
pub mod library;
pub mod linked;
pub mod live;
pub mod long;
pub mod maker;
pub mod memory;
pub mod migrate;
pub mod outcome;
pub mod page;
pub mod pictures;
pub mod quiet;
pub mod recall;
pub mod reply_pictures;
pub mod route_comfy;
pub mod route_local;
pub mod saved;
pub mod search;
pub mod sent;
pub mod service;
pub mod settings;
pub mod sleep;
pub mod store;
pub mod transcript;
pub mod undo;

/// The Workbench app's job memory ask, in MiB: its manifest's `[limits] memory_mb` (contract
/// §7.7, v1.38 clarification; A3 S0). 6 GiB covers the service (about 0.3 GiB) and three
/// engines at about 1 GiB each, with room for long sessions near 262K tokens (measured in
/// `review\workbench\a3-engine-footprint.md`: one engine peaked at 782 MB private). Above the
/// hub's 4 GiB default and under its 8 GiB most, so the hub honours it; CPU keeps the default.
/// The app's `module.toml` (A3 S1) writes `[limits] memory_mb = 6144`, and
/// `tests/job_memory.rs` holds the two together.
pub const JOB_MEMORY_MB: u32 = 6144;

/// What `hideout-workbench.exe` carries in its own bytes (A3 S6), with the build's profile: the
/// deploy script ships an exe beside Hideout only when it is a Windows program holding
/// [`PACKAGE_MARK_RELEASE`], so neither a test program (the fake ACP agent, the fake model server
/// tool) nor a debug build is packaged in its place. `scripts/ops/shipped-apps.json` names the
/// release line; the lab script also takes [`PACKAGE_MARK_DEBUG`].
#[cfg(not(debug_assertions))]
pub const PACKAGE_MARK: &str = PACKAGE_MARK_RELEASE;
/// [`PACKAGE_MARK`] in a debug build.
#[cfg(debug_assertions)]
pub const PACKAGE_MARK: &str = PACKAGE_MARK_DEBUG;
/// The mark of a release build: the only one the deploy script ships.
pub const PACKAGE_MARK_RELEASE: &str = "hideout-app: hideout.workbench; profile=release";
/// The mark of a debug build.
pub const PACKAGE_MARK_DEBUG: &str = "hideout-app: hideout.workbench; profile=debug";

pub use conversation::{Conversation, Notice, Ops, Phase};
pub use delete::{Kept, KeptAction};
