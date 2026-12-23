//! Hideout's conversation layer (#2123). L1 adds the neutral graph, the append-only event store,
//! per-turn sent records, capture scopes and the off switch (see `convo`). L0 was the SQLite store skeleton: open a
//! database in a directory the caller names, WAL on, a schema-version table, and a wipe that
//! leaves no sidecar file behind. No product wiring, no migration of existing conversations.

pub mod convo;
pub mod graph;
pub mod guard;
pub mod import;
pub mod openai;
pub mod reader;
pub mod scope;
pub mod store;

#[cfg(test)]
#[path = "../../../tests/support/scratch.rs"]
mod scratch;
