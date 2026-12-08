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
//!   ([`delete::Kept`]) says why, with Try again or Show folder.

pub mod conversation;
pub mod delete;
pub mod page;

pub use conversation::{Conversation, Notice, Ops, Phase};
pub use delete::{Kept, KeptAction};
