//! The downloader (G4e; plan `g4-plan.md` sections 3.2 and 3.4): one file at a time, from the
//! request's data, after the user's yes.
//!
//! What must hold:
//! - **No yes, no byte.** [`Downloader::run`] takes an [`Approval`] by value, which only the card's
//!   own control press makes ([`super::card::Card::on_control`]). It is bound to a digest of the
//!   whole request ([`Request::consent_key`]: id, checksum, address, hosts, folder, name, size),
//!   so an edited request is [`Outcome::NoApproval`] before the network is touched, and one yes
//!   starts one run.
//! - **The bytes checked are the bytes moved.** The partial file is opened once per run with no
//!   write or delete sharing (a second run of the same request is [`Outcome::Busy`]), a link or a
//!   file with another hard link is refused, the part already there is read through the checksum
//!   from that same handle, the new bytes are appended through it, and the finished file is moved
//!   to its name through it, never over an existing file.
//! - **Partial files are named so a restart resumes** (`<file>.part` and `<file>.part.json`), but
//!   are never trusted: the sidecar must be this request's, else the partial file is emptied.
//! - **Checked before the final name.** Only a file that matches the pinned checksum (and the
//!   pinned size, when there is one) is moved to its name; a different one is deleted. A
//!   different file already at that name is never replaced.
//! - **Bounded.** A size nobody pinned is capped ([`Limits::max_unknown`]), the server's own stated
//!   length is the expected total, and every [`Limits::free_every`] bytes the free space is read:
//!   below [`margin`]`(0)` it stops and keeps what it has.
//! - **Redirects** are followed by hand, at most [`MAX_REDIRECTS`], each to an `https` address
//!   on the request's hosts (one parser, [`super::request::https_parts`], for the list and the
//!   network). An address with a signed query is never logged or stored.
//! - **Events, not polling.** The loop reacts to data arriving. A stop (Pause, Cancel, gaming)
//!   is read between pieces; a stalled read ends by the transport's own timeout.
//! - **Nothing outside the app's own downloads folder** is read, written or deleted.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::disk::{is_busy, is_reparse, Disk, Part};
use super::net::{parse_content_range, Ask, Head, NetError, Transport};
use super::request::{host_allowed, https_host, https_parts, Destination, Request, MAX_REDIRECTS};
use crate::route_comfy::install::hex;

/// The size of one piece read from the network.
pub const PIECE: usize = 64 * 1024;
/// The sidecar's format.
pub const SIDECAR_VERSION: u32 = 1;
/// The most bytes read from a sidecar or the record file.
pub const MAX_JSON: u64 = 1 << 20;
/// The most a download of no pinned size may be.
pub const MAX_UNKNOWN: u64 = 64 << 30;
/// Bytes between two reads of the free space.
pub const FREE_EVERY: u64 = 256 << 20;

/// The sizes a run keeps to. Tests use small ones.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_unknown: u64,
    pub free_every: u64,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_unknown: MAX_UNKNOWN,
            free_every: FREE_EVERY,
        }
    }
}

/// The user's yes for one request, bound to a digest of all of it. Made only by the card, used
/// once.
///
/// ```compile_fail
/// // Nothing outside this crate can make a yes.
/// let _ = hideout_workbench::download::Approval::given;
/// ```
#[derive(Debug, PartialEq, Eq)]
pub struct Approval {
    key: [u8; 32],
    at_ms: u64,
}

impl Approval {
    pub(crate) fn given(r: &Request, at_ms: u64) -> Approval {
        Approval {
            key: r.consent_key(),
            at_ms,
        }
    }

    /// Whether this yes is for exactly this request, every field of it.
    pub fn covers(&self, r: &Request) -> bool {
        self.key == r.consent_key()
    }
}

/// Why a transfer was asked to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The Pause button.
    User,
    /// Gaming mode turned on.
    Gaming,
    /// The Cancel button.
    Cancel,
}

/// The stop a running transfer reads between pieces.
#[derive(Debug, Default)]
pub struct Control(AtomicU8);

impl Control {
    pub fn new() -> Control {
        Control::default()
    }

    /// Asks the transfer to stop. Cancel outranks Gaming, which outranks Pause.
    pub fn stop(&self, why: Why) {
        let v = match why {
            Why::User => 1,
            Why::Gaming => 2,
            Why::Cancel => 3,
        };
        self.0.fetch_max(v, Ordering::SeqCst);
    }

    /// Forgets an earlier stop (a new run starts with none).
    pub fn clear(&self) {
        self.0.store(0, Ordering::SeqCst);
    }

    fn asked(&self) -> Option<Why> {
        match self.0.load(Ordering::SeqCst) {
            1 => Some(Why::User),
            2 => Some(Why::Gaming),
            3 => Some(Why::Cancel),
            _ => None,
        }
    }
}

/// What a running download says as it goes (on arrival, never on a timer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The first byte of this run is being asked for; `have` are already on the disk.
    Started { have: u64 },
    /// More arrived. `total` is the pinned size, or else the length the server stated.
    Progress { done: u64, total: Option<u64> },
    /// It couldn't carry on from where it stopped: started again from the beginning.
    Restarted,
    /// Everything arrived; the checksum is being read.
    Checking,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Downloaded, checked and moved to its name.
    Done { bytes: u64 },
    /// The right file was there already; nothing was requested.
    AlreadyThere,
    /// Stopped by [`Why::User`] or [`Why::Gaming`]; the partial file is kept.
    Paused { why: Why, done: u64 },
    /// Stopped by Cancel; the partial file and its sidecar are deleted.
    Cancelled,
    /// No yes for this request: nothing was requested.
    NoApproval,
    /// The file is not the tested one; it was deleted and nothing was used.
    Mismatch { want: String, got: String },
    /// The host can't be reached, or stopped answering; the partial file is kept.
    Offline { done: u64 },
    /// An answer that is not a file (a server error, an odd status, a certificate or protocol
    /// failure, a body that ended early); the partial file is kept.
    BadAnswer { done: u64 },
    /// 401 or 403: the file wants a signed-in account.
    SignIn,
    /// 404 or 410.
    Gone,
    /// A redirect left the allowed hosts, or was not `https`, or there were too many; nothing is
    /// kept. `to` is empty when there is no usable address.
    Host {
        from: String,
        to: String,
        many: bool,
    },
    /// Before the first byte: less room than the file needs (with room to spare).
    NoRoom { need: u64, free: u64 },
    /// The disk filled, or fell below the floor, while writing; the partial file is kept.
    NoSpace { done: u64 },
    /// A different file is already at the name; it was left alone.
    Exists,
    /// Another run holds this file's partial file.
    Busy,
    /// The disk refused something else; the partial file is kept.
    DiskError { done: u64 },
    /// The request or the folder is not one the downloader may use; nothing was done.
    Unusable,
}

/// The sidecar of a partial file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Sidecar {
    pub version: u32,
    pub id: String,
    /// The original address only, never a redirect's (those are signed).
    pub url: String,
    pub revision: String,
    pub sha256: String,
    pub bytes: Option<u64>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub approved_at: u64,
}

/// What the disk holds for a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    /// Nothing usable.
    Nothing,
    /// A partial file of this request's, with this many bytes.
    Partial(u64),
    /// A file with the right name whose size matches the pin (the checksum is read on use).
    Final,
}

/// Room needed beyond the bytes still to come: 1 GiB or 2 %, whichever is larger.
pub fn margin(bytes: u64) -> u64 {
    (1u64 << 30).max(bytes / 50)
}

/// What a download of `bytes` more needs free, with the margin. `None` when the size is unknown.
pub fn need(total: Option<u64>, have: u64) -> Option<u64> {
    let total = total?;
    let rest = total.saturating_sub(have);
    Some(rest.saturating_add(margin(total)))
}

/// The downloader: the network, the disk and where files land.
pub struct Downloader<'a> {
    pub net: &'a dyn Transport,
    pub disk: &'a dyn Disk,
    pub dest: &'a Destination,
    /// One diagnostic line (no URL, no query, no header).
    pub log: &'a dyn Fn(&str),
    pub now_ms: &'a dyn Fn() -> u64,
    pub limits: Limits,
}

enum Step {
    Go(Head, Box<dyn Read + Send>),
    End(Outcome),
}

impl Downloader<'_> {
    /// Runs one download to its end or its stop. See the module's rules. The yes is used up.
    pub fn run(
        &self,
        req: &Request,
        approval: Approval,
        control: &Control,
        emit: &mut dyn FnMut(Event),
    ) -> Outcome {
        // The yes, bound to all of this request, before anything else is looked at.
        if !approval.covers(req) {
            return Outcome::NoApproval;
        }
        self.go(req, approval.at_ms, control, emit, 0)
    }

    fn go(
        &self,
        req: &Request,
        at_ms: u64,
        control: &Control,
        emit: &mut dyn FnMut(Event),
        depth: u8,
    ) -> Outcome {
        let Ok(paths) = self.paths(req) else {
            return Outcome::Unusable;
        };
        if self.prepare(&paths.dir).is_err() {
            return Outcome::Unusable;
        }
        match self.final_state(req, &paths.file) {
            Final::Right => return Outcome::AlreadyThere,
            Final::Different => return Outcome::Exists,
            Final::Absent => {}
            Final::Unreadable => return Outcome::DiskError { done: 0 },
        }
        if let Some(why) = control.asked() {
            return self.stopped(why, 0, &paths);
        }
        // The one open of the partial file in this run.
        let mut part = match self.disk.open_part(&paths.part) {
            Ok(p) => p,
            Err(e) if is_busy(&e) => return Outcome::Busy,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Outcome::Unusable,
            Err(_) => return Outcome::DiskError { done: 0 },
        };
        // Leaves with the file closed, and an empty partial file and its sidecar removed.
        macro_rules! out {
            ($o:expr) => {{
                drop(part);
                self.tidy(&paths);
                return $o;
            }};
        }
        let Ok(len) = part.size() else {
            out!(Outcome::DiskError { done: 0 });
        };
        let mut restarted = false;
        // What of an earlier run may be used: only what this request's own sidecar vouches for.
        let (mut have, mut etag, mut last_modified) = match self.read_sidecar(req, &paths) {
            Some(side) if len > 0 && req.bytes.is_none_or(|b| len <= b) => {
                (len, side.etag, side.last_modified)
            }
            _ => {
                if len > 0 && part.set_len(0).is_err() {
                    out!(Outcome::DiskError { done: 0 });
                }
                let _ = std::fs::remove_file(&paths.sidecar);
                (0, None, None)
            }
        };
        if let Some(why) = control.asked() {
            drop(part);
            return self.stopped(why, have, &paths);
        }
        // Room, asked once before the first byte, when both the size and the free space are known.
        if let (Some(need), Some(free)) = (need(req.bytes, have), self.disk.free(&paths.dir)) {
            if free < need {
                out!(Outcome::NoRoom { need, free });
            }
        }
        let mut sha = Sha256::new();
        if have > 0 && hash_into(&mut sha, part.as_mut(), have).is_err() {
            // Not readable as long as the sidecar says: not ours to trust.
            if part.set_len(0).is_err() {
                out!(Outcome::DiskError { done: 0 });
            }
            have = 0;
            sha = Sha256::new();
            etag = None;
            last_modified = None;
            restarted = true;
        }
        // The range only goes with a validator, so a changed file can't be spliced on.
        let validator = etag.clone().or(last_modified.clone());
        if have > 0 && validator.is_none() {
            if part.set_len(0).is_err() {
                out!(Outcome::DiskError { done: 0 });
            }
            have = 0;
            sha = Sha256::new();
            restarted = true;
        }
        if part.seek(SeekFrom::Start(have)).is_err() {
            out!(Outcome::DiskError { done: have });
        }
        let ask = Ask {
            range_from: (have > 0).then_some(have),
            if_range: if have > 0 { validator } else { None },
        };
        emit(Event::Started { have });
        if restarted {
            emit(Event::Restarted);
        }
        (self.log)(&format!(
            "workbench: download {} started at {have} bytes ({})",
            req.id,
            req.host()
        ));
        let (head, body) = match self.open(req, &ask) {
            Step::Go(h, b) => (h, b),
            Step::End(o) => {
                drop(part);
                if matches!(o, Outcome::Host { .. }) {
                    self.drop_partial(&paths);
                }
                self.tidy(&paths);
                return o;
            }
        };
        // The answer's own words decide where the bytes go.
        let mut complete = false;
        match head.status {
            206 if have > 0 => {
                let ok = head
                    .content_range
                    .as_deref()
                    .and_then(parse_content_range)
                    .is_some_and(|(from, total)| {
                        from == Some(have) && (req.bytes.is_none() || total == req.bytes)
                    });
                if !ok {
                    drop(part);
                    return self.mismatch(req, &paths, "range");
                }
                if let (Some(total), Some(cl)) = (req.bytes, head.content_length) {
                    if have + cl != total {
                        drop(part);
                        return self.mismatch(req, &paths, "length");
                    }
                }
            }
            200 => {
                if have > 0 {
                    // Ranges ignored or the file changed: from the beginning, said once.
                    if part.set_len(0).is_err() {
                        out!(Outcome::DiskError { done: 0 });
                    }
                    have = 0;
                    sha = Sha256::new();
                    emit(Event::Restarted);
                }
                if let (Some(total), Some(cl)) = (req.bytes, head.content_length) {
                    if cl != total {
                        drop(part);
                        return self.mismatch(req, &paths, "length");
                    }
                }
            }
            416 => {
                // The server holds fewer bytes than we do, or exactly ours.
                let total = head
                    .content_range
                    .as_deref()
                    .and_then(parse_content_range)
                    .and_then(|(_, t)| t);
                if have > 0 && (total == Some(have) || req.bytes == Some(have)) {
                    complete = true;
                } else if have > 0 && depth == 0 {
                    // A partial file the server won't continue: from the beginning, said once.
                    // The yes still holds: it is the same request, and the partial file is ours.
                    drop(part);
                    self.drop_partial(&paths);
                    emit(Event::Restarted);
                    return self.go(req, at_ms, control, emit, depth + 1);
                } else {
                    drop(part);
                    return self.refused(416, req, &paths, have);
                }
            }
            s => {
                drop(part);
                return self.refused(s, req, &paths, have);
            }
        }
        // The size the run keeps to: the pinned one, else what the server states, under a cap.
        let stated = match head.status {
            200 => head.content_length,
            206 => head.content_length.map(|c| have + c),
            _ => None,
        };
        let expected = req.bytes.or(stated);
        let cap = req.bytes.unwrap_or(self.limits.max_unknown);
        if expected.is_some_and(|e| e > cap) {
            drop(part);
            return self.mismatch(req, &paths, "too long");
        }
        // From here the sidecar names this transfer's validator (new if the file started over).
        let side = Sidecar {
            version: SIDECAR_VERSION,
            id: req.id.clone(),
            url: req.url.clone(),
            revision: req.revision.clone(),
            sha256: req.sha256.clone(),
            bytes: req.bytes,
            etag: if head.status == 200 {
                head.etag.clone()
            } else {
                etag
            },
            last_modified: if head.status == 200 {
                head.last_modified.clone()
            } else {
                last_modified
            },
            approved_at: at_ms,
        };
        if self.write_sidecar(&paths.sidecar, &side).is_err() {
            out!(Outcome::DiskError { done: have });
        }
        let mut done = have;
        if !complete {
            let mut body = body;
            let mut buf = vec![0u8; PIECE];
            let mut since_free = 0u64;
            loop {
                if let Some(why) = control.asked() {
                    let _ = part.finish();
                    drop(part);
                    return self.stopped(why, done, &paths);
                }
                let n = match body.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(_) => {
                        // A stall or a dropped connection: what arrived is kept.
                        let _ = part.finish();
                        (self.log)(&format!("workbench: download {} stopped (network)", req.id));
                        out!(Outcome::Offline { done });
                    }
                };
                let after = done + n as u64;
                if after > cap || expected.is_some_and(|e| after > e) {
                    drop(part);
                    return self.mismatch(req, &paths, "too long");
                }
                if let Err(e) = part.write_all(&buf[..n]) {
                    let _ = part.finish();
                    out!(if is_full(&e) {
                        Outcome::NoSpace { done }
                    } else {
                        Outcome::DiskError { done }
                    });
                }
                sha.update(&buf[..n]);
                done = after;
                since_free += n as u64;
                emit(Event::Progress {
                    done,
                    total: expected,
                });
                if since_free >= self.limits.free_every {
                    since_free = 0;
                    if self.disk.free(&paths.dir).is_some_and(|f| f < margin(0)) {
                        let _ = part.finish();
                        (self.log)(&format!(
                            "workbench: download {} stopped (low space)",
                            req.id
                        ));
                        out!(Outcome::NoSpace { done });
                    }
                }
            }
            if part.finish().is_err() {
                out!(Outcome::DiskError { done });
            }
            if expected.is_some_and(|e| done < e) {
                // The body ended early: kept, to carry on.
                (self.log)(&format!("workbench: download {} stopped (short)", req.id));
                out!(Outcome::BadAnswer { done });
            }
        }
        emit(Event::Checking);
        let got = hex(&sha.finalize());
        if got != req.sha256 {
            drop(part);
            return self.mismatch_with(req, &paths, &got);
        }
        // Never over a different file; the same file is already fine. A verified partial file is
        // kept when the name is not free, so the next press only moves it.
        match self.final_state(req, &paths.file) {
            Final::Absent => {}
            Final::Right => {
                drop(part);
                self.drop_partial(&paths);
                return Outcome::AlreadyThere;
            }
            Final::Different => out!(Outcome::Exists),
            Final::Unreadable => out!(Outcome::DiskError { done }),
        }
        match part.rename_no_replace(&paths.file) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => out!(Outcome::Exists),
            Err(_) => out!(Outcome::DiskError { done }),
        }
        drop(part);
        let _ = std::fs::remove_file(&paths.sidecar);
        self.record(req, &paths.file, done);
        (self.log)(&format!("workbench: download {} finished, checked", req.id));
        Outcome::Done { bytes: done }
    }

    /// What the disk holds for `req`, without reading a whole file: a partial file only if its
    /// sidecar is this request's, a final file by its size when the size is known.
    pub fn held(&self, req: &Request) -> Held {
        let Ok(paths) = self.paths(req) else {
            return Held::Nothing;
        };
        if let Ok(m) = std::fs::symlink_metadata(&paths.file) {
            if m.is_file() && !is_reparse(&m) && req.bytes.is_none_or(|b| b == m.len()) {
                return Held::Final;
            }
        }
        let len = std::fs::symlink_metadata(&paths.part)
            .ok()
            .filter(|m| m.is_file() && !is_reparse(m))
            .map_or(0, |m| m.len());
        match self.read_sidecar(req, &paths) {
            Some(_) if len > 0 && req.bytes.is_none_or(|b| len <= b) => Held::Partial(len),
            _ => Held::Nothing,
        }
    }

    /// Whether the file is on this PC with the right checksum (reads it).
    pub fn on_pc(&self, req: &Request) -> bool {
        let Ok(paths) = self.paths(req) else {
            return false;
        };
        matches!(self.final_state(req, &paths.file), Final::Right)
    }

    /// Deletes the partial file and its sidecar of `req` (the Cancel button).
    pub fn discard(&self, req: &Request) {
        if let Ok(paths) = self.paths(req) {
            self.drop_partial(&paths);
        }
    }

    /// Free bytes on the volume the file would land on; `None` when unknown.
    pub fn free(&self, req: &Request) -> Option<u64> {
        let dir = self.dest.dir_for(req).ok()?;
        self.disk.free(&dir)
    }

    fn paths(&self, req: &Request) -> Result<Paths, super::request::Invalid> {
        req.validate()?;
        Ok(Paths {
            dir: self.dest.dir_for(req)?,
            file: self.dest.file_for(req)?,
            part: self.dest.part_for(req)?,
            sidecar: self.dest.sidecar_for(req)?,
        })
    }

    /// Makes the folders under the downloads folder, each a plain folder (no link between). The
    /// downloads folder itself is made private to the user (the repo's own ACL helper).
    fn prepare(&self, dir: &Path) -> io::Result<()> {
        let root = self.dest.root();
        let parent = root.parent().ok_or_else(|| io::Error::other("no parent"))?;
        // The app's own data folder must exist already and be a plain folder.
        let m = std::fs::symlink_metadata(parent)?;
        if !m.is_dir() || is_reparse(&m) {
            return Err(io::Error::other("not a plain folder"));
        }
        let rel = dir
            .strip_prefix(root)
            .map_err(|_| io::Error::other("outside"))?;
        if std::fs::symlink_metadata(root).is_err() {
            hideout_acl::create_private_dir_all(root)?;
        }
        let mut p = root.to_path_buf();
        let mut steps = vec![p.clone()];
        for part in rel.components() {
            p.push(part);
            steps.push(p.clone());
        }
        for step in steps {
            match std::fs::symlink_metadata(&step) {
                Ok(m) if m.is_dir() && !is_reparse(&m) => {}
                Ok(_) => return Err(io::Error::other("not a plain folder")),
                Err(e) if e.kind() == io::ErrorKind::NotFound => std::fs::create_dir(&step)?,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn final_state(&self, req: &Request, file: &Path) -> Final {
        let m = match std::fs::symlink_metadata(file) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Final::Absent,
            Err(_) => return Final::Unreadable,
        };
        if !m.is_file() || is_reparse(&m) {
            return Final::Different;
        }
        if req.bytes.is_some_and(|b| b != m.len()) {
            return Final::Different;
        }
        let mut sha = Sha256::new();
        let hashed =
            std::fs::File::open(file).and_then(|mut f| hash_reader(&mut sha, &mut f, m.len()));
        match hashed {
            Ok(()) if hex(&sha.finalize()) == req.sha256 => Final::Right,
            Ok(()) => Final::Different,
            Err(_) => Final::Unreadable,
        }
    }

    /// The sidecar of `req`, when it is this request's (every field).
    fn read_sidecar(&self, req: &Request, paths: &Paths) -> Option<Sidecar> {
        let sm = std::fs::symlink_metadata(&paths.sidecar).ok()?;
        if !sm.is_file() || is_reparse(&sm) || sm.len() > MAX_JSON {
            return None;
        }
        let text = std::fs::read(&paths.sidecar).ok()?;
        let side: Sidecar = serde_json::from_slice(&text).ok()?;
        let ours = side.version == SIDECAR_VERSION
            && side.id == req.id
            && side.url == req.url
            && side.revision == req.revision
            && side.sha256 == req.sha256
            && side.bytes == req.bytes;
        ours.then_some(side)
    }

    fn write_sidecar(&self, path: &Path, side: &Sidecar) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(side).map_err(io::Error::other)?;
        hideout_acl::write_replace(path, &bytes)
    }

    fn drop_partial(&self, paths: &Paths) {
        for p in [&paths.part, &paths.sidecar] {
            if let Ok(m) = std::fs::symlink_metadata(p) {
                if m.is_file() || is_reparse(&m) {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
    }

    /// An empty partial file holds nothing to carry on from: it and its sidecar go.
    fn tidy(&self, paths: &Paths) {
        if std::fs::symlink_metadata(&paths.part).is_ok_and(|m| m.is_file() && m.len() == 0) {
            self.drop_partial(paths);
        }
    }

    fn stopped(&self, why: Why, done: u64, paths: &Paths) -> Outcome {
        match why {
            Why::Cancel => {
                self.drop_partial(paths);
                Outcome::Cancelled
            }
            _ => {
                self.tidy(paths);
                (self.log)("workbench: download paused");
                Outcome::Paused { why, done }
            }
        }
    }

    /// The answer was not a body: what it means.
    fn refused(&self, status: u16, req: &Request, paths: &Paths, have: u64) -> Outcome {
        (self.log)(&format!(
            "workbench: download {} refused by {} ({status})",
            req.id,
            req.host()
        ));
        match status {
            401 | 403 => {
                self.drop_partial(paths);
                Outcome::SignIn
            }
            404 | 410 => {
                self.drop_partial(paths);
                Outcome::Gone
            }
            _ => {
                self.tidy(paths);
                Outcome::BadAnswer { done: have }
            }
        }
    }

    fn mismatch(&self, req: &Request, paths: &Paths, why: &str) -> Outcome {
        (self.log)(&format!("workbench: download {} mismatch ({why})", req.id));
        self.drop_partial(paths);
        Outcome::Mismatch {
            want: req.sha256.chars().take(8).collect(),
            got: String::new(),
        }
    }

    fn mismatch_with(&self, req: &Request, paths: &Paths, got: &str) -> Outcome {
        let want: String = req.sha256.chars().take(8).collect();
        let got8: String = got.chars().take(8).collect();
        (self.log)(&format!(
            "workbench: download {} mismatch (want {want}..., got {got8}...)",
            req.id
        ));
        self.drop_partial(paths);
        Outcome::Mismatch { want, got: got8 }
    }

    /// Asks the network, following redirects by hand, each to an allowed host over `https`.
    fn open(&self, req: &Request, ask: &Ask) -> Step {
        let mut url = req.url.clone();
        let mut from = req.host();
        for _ in 0..=MAX_REDIRECTS {
            let Some(host) = https_host(&url).filter(|h| host_allowed(h, &req.hosts)) else {
                // `url` came from a Location: name where it was going, when that is a name.
                let to = https_host(&url).unwrap_or_default();
                (self.log)(&format!(
                    "workbench: download {} refused a redirect from {from}",
                    req.id
                ));
                return Step::End(Outcome::Host {
                    from,
                    to,
                    many: false,
                });
            };
            let (head, body) = match self.net.open(&url, ask) {
                Ok(x) => x,
                Err(e) => {
                    (self.log)(&format!(
                        "workbench: download {} unreachable ({host})",
                        req.id
                    ));
                    let done = ask.range_from.unwrap_or(0);
                    return Step::End(match e {
                        NetError::Unreachable => Outcome::Offline { done },
                        NetError::Failed => Outcome::BadAnswer { done },
                    });
                }
            };
            if matches!(head.status, 301 | 302 | 303 | 307 | 308) {
                let Some(loc) = head.location.as_deref() else {
                    return Step::End(Outcome::Host {
                        from: host,
                        to: String::new(),
                        many: false,
                    });
                };
                url = if loc.starts_with('/') && !loc.starts_with("//") {
                    // The same host: the checked one, and the path as sent.
                    match https_parts(&format!("https://{host}{loc}")) {
                        Some(_) => format!("https://{host}{loc}"),
                        None => String::new(),
                    }
                } else {
                    loc.to_string()
                };
                from = host;
                continue;
            }
            return Step::Go(head, body);
        }
        Step::End(Outcome::Host {
            from,
            to: String::new(),
            many: true,
        })
    }

    /// Adds the finished file to the record file (Thicket's `sources.Record` fields, plus
    /// `source` and `at`), written whole and atomically. A record that can't be written never
    /// undoes a finished download. A record file that is too big or not a list is moved aside
    /// under a name of its own, never overwritten.
    fn record(&self, req: &Request, file: &Path, bytes: u64) {
        let path = self.dest.records();
        let now = (self.now_ms)();
        let mut list: Vec<Value> = Vec::new();
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.is_file() && !is_reparse(&m) => {
                let read = (m.len() <= MAX_JSON)
                    .then(|| std::fs::read(&path).ok())
                    .flatten()
                    .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
                match read {
                    Some(Value::Array(a)) => list = a,
                    _ => {
                        // A name that is not taken: an earlier bad file is never overwritten.
                        let aside = (0..100)
                            .map(|n| {
                                let name = if n == 0 {
                                    format!("records.bad-{now}.json")
                                } else {
                                    format!("records.bad-{now}-{n}.json")
                                };
                                path.with_file_name(name)
                            })
                            .find(|p| std::fs::symlink_metadata(p).is_err());
                        let Some(aside) = aside else {
                            (self.log)("workbench: download records left alone (unreadable)");
                            return;
                        };
                        if std::fs::rename(&path, &aside).is_err() {
                            (self.log)("workbench: download records left alone (unreadable)");
                            return;
                        }
                        (self.log)("workbench: download records moved aside (unreadable)");
                    }
                }
            }
            Ok(_) => {
                (self.log)("workbench: download records left alone (not a file)");
                return;
            }
            Err(_) => {}
        }
        list.retain(|r| {
            !(r["repo"] == req.repo.as_str()
                && r["revision"] == req.revision.as_str()
                && r["file"] == req.file.as_str())
        });
        list.push(serde_json::json!({
            "repo": req.repo,
            "revision": req.revision,
            "file": req.file,
            "bytes": bytes,
            "sha256": req.sha256,
            "destination": file.display().to_string(),
            "source": "workbench",
            "at": utc_text(now),
        }));
        let mut out = Vec::new();
        let fmt = serde_json::ser::PrettyFormatter::with_indent(b"    ");
        let mut ser = serde_json::Serializer::with_formatter(&mut out, fmt);
        if serde::Serialize::serialize(&Value::Array(list), &mut ser).is_ok() {
            out.push(b'\n');
            let _ = hideout_acl::write_replace(&path, &out);
        }
    }
}

struct Paths {
    dir: PathBuf,
    file: PathBuf,
    part: PathBuf,
    sidecar: PathBuf,
}

enum Final {
    Absent,
    Right,
    Different,
    Unreadable,
}

/// Whether a write failed because the disk is full.
pub fn is_full(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::StorageFull || matches!(e.raw_os_error(), Some(112 | 28))
}

/// Reads `len` bytes from the start of the open partial file through `sha`, and leaves it at
/// `len`: the very handle the new bytes are appended through.
fn hash_into(sha: &mut Sha256, part: &mut dyn Part, len: u64) -> io::Result<()> {
    part.seek(SeekFrom::Start(0))?;
    hash_reader(sha, part, len)
}

/// Reads exactly `len` bytes of `r` through `sha`.
fn hash_reader(sha: &mut Sha256, r: &mut dyn Read, len: u64) -> io::Result<()> {
    let mut f = r.take(len);
    let mut buf = vec![0u8; PIECE];
    let mut seen = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
        seen += n as u64;
    }
    if seen == len {
        Ok(())
    } else {
        Err(io::Error::from(io::ErrorKind::UnexpectedEof))
    }
}

/// `2026-12-16T09:30:00Z` for milliseconds since 1970.
pub fn utc_text(ms: u64) -> String {
    let secs = ms / 1000;
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Days since 1970-01-01 to a calendar date (Howard Hinnant's civil_from_days).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}
