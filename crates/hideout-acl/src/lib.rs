// SPDX-License-Identifier: MIT
//! Current-user-only ACLs (docs/hideout-contract.md §2.3: "every file and pipe here MUST have a
//! current-user-only ACL").
//!
//! - [`Descriptor::current_user_only`]: full access for the current user's SID alone, protected
//!   (the channel and router pipes, #929).
//! - [`Descriptor::private_tree`]: the current user, SYSTEM and Administrators, protected, and
//!   inherited by what is created inside (the hub's config folder).
//! - [`Descriptor::job`]: the current user and SYSTEM, closed to lower integrity (a module's job).
//! - [`ensure_private_dir`] fixes an existing folder (returns whether it changed anything),
//!   [`create_private_dir_all`] makes a missing one private on creation, [`dacl`] reads a DACL.
//! - [`write_replace`], [`write_replace_with`] and [`replace_file`]: the one atomic, flushed file
//!   replace for every writer (#1827). [`write_temp_then`] is its form for a caller with its own
//!   temp name or move; [`write_flushed`] and [`copy_flushed`] are for staged folders.
//! - [`hold_hub_file`] changes a settings file with one writer at a time across processes.
//!
//! On other platforms the folder helpers only create the folder.

mod atomic;
pub use atomic::{
    copy_flushed, create_temp, replace_file, write_flushed, write_replace, write_replace_with,
    write_temp, write_temp_then,
};
mod hub_file;
#[cfg(feature = "test-probes")]
pub use hub_file::probes as hub_file_probes;
pub use hub_file::{hold_hub_file, HUB_FILE_WAIT};
#[cfg(windows)]
pub mod signin_event;
#[cfg(windows)]
mod win;

#[cfg(test)]
#[path = "../../../tests/support/scratch.rs"]
mod scratch;

#[cfg(windows)]
pub use win::*;

#[cfg(not(windows))]
mod other {
    use std::{io, path::Path};
    pub fn ensure_private_dir(_path: &Path) -> io::Result<bool> {
        Ok(false)
    }
    pub fn create_private_dir_all(path: &Path) -> io::Result<()> {
        std::fs::create_dir_all(path)
    }
}
#[cfg(not(windows))]
pub use other::*;
