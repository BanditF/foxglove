// SPDX-License-Identifier: MIT
//! The check behind a `launch` button (§4.11, v1.29): which program a `[[launch]]` entry may
//! start. It must pass the same identity and file check as the app's own `run[0]`, and is refused
//! when that can't be done. Starts nothing.
//!
//! Only an added app (`adopted`) may declare one. It has no file list; the only recorded program
//! is the one the user allowed. So its entry starts that very file, with a live Allow that holds
//! its hash. An app whose OK is for one run (#1452) starts nothing this way. Any other app
//! (catalog, sideload, lab) starts nothing, whatever its manifest says.

use std::path::PathBuf;

use hideout_contract::error::ErrorId;

use crate::inventory::ADOPTED;
use crate::keyboard::{canonical_path, same_path};
use crate::{Failure, Registry};

/// Why a press starts nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchRefused {
    /// Not installed any more.
    Gone,
    /// Turned off.
    Off,
    /// This version was withdrawn.
    Withdrawn,
    /// The app declares no such entry.
    NoEntry,
    /// An added app without a current Allow for its program.
    NeedsReview,
    /// An app whose OK is for one run: only its own start is covered.
    OneRun,
    /// Not an added app: only those may start a program from their page.
    NotAdded,
    /// A file couldn't be read.
    Unreadable,
}

/// A `[[launch]]` entry of an installed app, found but not yet checked against a pinned file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclaredLaunch {
    pub id: String,
    /// The file to pin, check and start.
    pub program: PathBuf,
    /// The entry's fixed arguments.
    pub args: Vec<String>,
    /// The app's own program and arguments (`run`).
    own: (PathBuf, Vec<String>),
}

impl Registry {
    /// The entry `launch` of `id`, if the app may start one at all: installed, on, not
    /// withdrawn, and passing [`Registry::pre_launch`].
    pub fn declared_launch(&self, id: &str, launch: &str) -> Result<DeclaredLaunch, LaunchRefused> {
        let m = self.inventory.modules.get(id).ok_or(LaunchRefused::Gone)?;
        if !self.hub.enabled(id) {
            return Err(LaunchRefused::Off);
        }
        if self.revocation_of(id).is_some() {
            return Err(LaunchRefused::Withdrawn);
        }
        // Only an added app: a program of any other app is never started this way.
        if m.source != ADOPTED {
            return Err(LaunchRefused::NotAdded);
        }
        if m.one_run.is_some() || self.one_run(id).is_some() {
            return Err(LaunchRefused::OneRun);
        }
        if !m
            .bound
            .as_ref()
            .is_some_and(|b| !b.void && !b.exe_sha256.is_empty())
        {
            return Err(LaunchRefused::NeedsReview);
        }
        let l = self.pre_launch(id).map_err(|e| match e {
            Failure::Io(_) => LaunchRefused::Unreadable,
            _ if self.app_file_unreadable(id) => LaunchRefused::Unreadable,
            Failure::Check(e) if e.id == ErrorId::TrustRevoked => LaunchRefused::Withdrawn,
            _ => LaunchRefused::NeedsReview,
        })?;
        let manifest = self.manifest(id).ok_or(LaunchRefused::Unreadable)?;
        let entry = manifest
            .launches
            .iter()
            .find(|e| e.id == launch)
            .ok_or(LaunchRefused::NoEntry)?;
        let (run0, args) = entry.run.split_first().ok_or(LaunchRefused::NoEntry)?;
        // As `run[0]` of a start: relative to the version's folder unless absolute.
        let under = |p: &str| {
            let p = PathBuf::from(p);
            if p.is_absolute() {
                p
            } else {
                l.dir.join(p)
            }
        };
        let run = l.run.as_deref().unwrap_or_default();
        let (own0, own_args) = run.split_first().ok_or(LaunchRefused::NeedsReview)?;
        Ok(DeclaredLaunch {
            id: id.into(),
            program: under(run0),
            args: args.to_vec(),
            own: (under(own0), own_args.to_vec()),
        })
    }

    /// The check of the file the hub holds open for `d`: `path` (canonical) and `sha256` come
    /// from that one handle.
    pub fn check_launch_file(
        &self,
        d: &DeclaredLaunch,
        path: &str,
        sha256: &str,
    ) -> Result<(), LaunchRefused> {
        let (own, own_args) = &d.own;
        let own = canonical_path(own).map_err(|_| LaunchRefused::NeedsReview)?;
        // The app's own program, with the bytes and the app's arguments as allowed.
        if same_path(path, &own)
            && self
                .binding_void_launch(&d.id, path, sha256, own_args, false)
                .is_none()
        {
            Ok(())
        } else {
            Err(LaunchRefused::NeedsReview)
        }
    }
}
