//! Hideout's conversation layer (#2123). Slice L0 is only the SQLite store skeleton: open a
//! database in a directory the caller names, WAL on, a schema-version table, and a wipe that
//! leaves no sidecar file behind. No product wiring, no migration of existing conversations.

pub mod store;

#[cfg(test)]
#[path = "../../../tests/support/scratch.rs"]
mod scratch;
