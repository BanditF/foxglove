// SPDX-License-Identifier: MIT
//! What a `hosted` `[[launch]]` entry's program leaves to look at (§4.11, §7.8, v1.37): its
//! output, as a log file and the last lines in memory, both capped; where it stands, as the
//! window reads it; and the folder it runs in. The processes are
//! [`crate::launch_button`]'s, the starting and stopping [`crate::driver::Supervisor`]'s.
//!
//! The output is a program's own words: it is kept as plain text, with nothing in it that can
//! hide or reorder what a row shows, and nothing here reads it for a meaning.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use hideout_contract::messages::{LaunchBy, LaunchState};
use hideout_contract::module::{hidden_in_name, id_grammar_ok, launch_id_ok, Head};

use crate::words;

/// Lines kept in memory, and shown by **Show log**.
pub const RING_LINES: usize = 400;
/// One line's cap; the rest of a longer one is dropped.
pub const LINE_BYTES: usize = 2000;
/// The log file's cap. One earlier file (`.1`) is kept beside it.
pub const FILE_CAP: u64 = 1 << 20;
/// An installed app's own log (`logs\<id>.log`) is rotated at each start once it holds this
/// much; one earlier file (`.1`) is kept.
pub const MODULE_LOG_CAP: u64 = FILE_CAP;

/// How much of a log file is read back for an entry nothing started in this run.
const TAIL_BYTES: u64 = 512 * 1024;
const CUT: &str = "\u{2026}";

/// Where an entry stands, for its row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostView {
    pub state: LaunchState,
    /// The local time of day it entered `state`; `None` for one never started in this run.
    pub since: Option<String>,
    /// Only once it ended on its own.
    pub exit: Option<u32>,
    /// Who made the latest start.
    pub by: LaunchBy,
    /// The row's line.
    pub words: String,
    /// It ended with a failure the user should look at.
    pub attention: bool,
    /// Why the latest try started nothing; gone with the next start.
    pub refusal: Option<String>,
    /// Stopped because the app is off, and it still is: the row offers **Open Apps**.
    pub off: bool,
    /// There is a log to show.
    pub has_log: bool,
}

/// Why a start started nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostRefusal {
    /// A line of [`crate::launch_button`].
    Line(&'static str),
    SafeMode,
    /// A newer build of the app is there than the one that runs.
    NewBuild,
    /// The hub is under lab control.
    Lab,
}

impl HostRefusal {
    /// The line under the row of the app `name`.
    pub fn row(self, name: &str) -> String {
        match self {
            HostRefusal::NewBuild => words::host_new_build(name),
            other => other.short().into(),
        }
    }

    /// The line a `launch` button shows: at most 64 bytes.
    pub fn short(self) -> &'static str {
        match self {
            HostRefusal::Line(l) => l,
            HostRefusal::SafeMode => words::HOST_SAFE_MODE,
            HostRefusal::NewBuild => words::HOST_NEW_BUILD_SHORT,
            HostRefusal::Lab => words::HOST_LAB,
        }
    }
}

/// `<home>\logs\<id>@<entry>.log`. `@` is in neither id's grammar, so no app's own log
/// (`logs\<id>.log`) and no other entry's has this name. An id outside the grammar (never one
/// from the manifest) gets a name no entry has.
pub(crate) fn log_path(home: &Path, id: &str, entry: &str) -> PathBuf {
    let ok = id_grammar_ok(id) && launch_id_ok(entry);
    let name = if ok {
        format!("{id}@{entry}.log")
    } else {
        "@.log".to_string()
    };
    home.join("logs").join(name)
}

/// Opens an app's own log (`logs\<id>.log`) for append, first moving it to `<name>.1` (the one
/// earlier file kept, an older one replaced) when it already holds `cap` bytes or more (#1830).
/// The child writes to the handle itself, so the cap is applied at each start: a log is at most
/// `cap` plus what one run writes. Where the full file can't be moved aside it is emptied, so
/// the newest run's lines are never lost to an old one. `None` only when the file can't be
/// opened at all (the caller then discards stderr); no state of the file panics.
pub(crate) fn open_module_log(path: &Path, cap: u64) -> Option<File> {
    let full = std::fs::metadata(path)
        .map(|m| m.len() >= cap)
        .unwrap_or(false);
    let mut o = OpenOptions::new();
    o.create(true);
    if full {
        if std::fs::rename(path, earlier(path)).is_err() {
            o.write(true).truncate(true);
        } else {
            o.append(true);
        }
    } else {
        o.append(true);
    }
    o.open(path).ok()
}

fn earlier(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".1");
    p.into()
}

/// A line as it is kept: a tab is a space, nothing that hides or reorders text stays, and it is
/// no longer than [`LINE_BYTES`].
fn plain(raw: &[u8]) -> String {
    plain_within(raw, LINE_BYTES)
}

/// [`plain`] with another cap.
fn plain_within(raw: &[u8], cap: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(cap));
    for c in String::from_utf8_lossy(raw).chars() {
        let c = if c == '\t' { ' ' } else { c };
        if hidden_in_name(c) {
            continue;
        }
        if out.len() + c.len_utf8() > cap {
            break;
        }
        out.push(c);
    }
    out
}

/// One entry's output, kept across its starts in this run.
pub(crate) struct Output {
    ring: VecDeque<String>,
    /// Lines ever kept: a reader compares it with what it showed last.
    serial: u64,
    path: PathBuf,
    file: Option<File>,
    size: u64,
    partial: Vec<u8>,
    /// The line being read passed its cap; the rest up to its end is dropped.
    over: bool,
}

impl Output {
    pub(crate) fn new(path: PathBuf) -> Output {
        Output {
            ring: VecDeque::new(),
            serial: 0,
            path,
            file: None,
            size: 0,
            partial: Vec::new(),
            over: false,
        }
    }

    pub(crate) fn serial(&self) -> u64 {
        self.serial
    }

    pub(crate) fn lines(&self) -> Vec<String> {
        self.ring.iter().cloned().collect()
    }

    /// Takes what was read from the pipe. Whether a line was added.
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> bool {
        let before = self.serial;
        for &b in bytes {
            if b == b'\n' {
                if !self.over {
                    self.keep(false);
                }
                self.over = false;
            } else if !self.over {
                if self.partial.len() == LINE_BYTES {
                    self.keep(true);
                    self.over = true;
                } else {
                    self.partial.push(b);
                }
            }
        }
        self.serial != before
    }

    /// The pipe ended: a last line without its end is kept too.
    pub(crate) fn finish(&mut self) -> bool {
        self.over = false;
        if self.partial.is_empty() {
            return false;
        }
        self.keep(false);
        true
    }

    fn keep(&mut self, cut: bool) {
        if self.partial.last() == Some(&b'\r') {
            self.partial.pop();
        }
        let mut line = plain(&self.partial);
        self.partial.clear();
        if cut {
            line.push_str(CUT);
        }
        if let Err(e) = self.write(&line) {
            // The lines in memory go on; the next one tries the file again.
            log::debug!("supervisor: {}: not written: {e}", self.path.display());
            self.file = None;
        }
        if self.ring.len() == RING_LINES {
            self.ring.pop_front();
        }
        self.ring.push_back(line);
        self.serial += 1;
    }

    fn open(&mut self, empty: bool) -> io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if empty {
            File::create(&self.path)?;
        }
        let file = OpenOptions::new()
            .append(true)
            .create(true)
            .open(&self.path)?;
        self.size = file.metadata()?.len();
        self.file = Some(file);
        Ok(())
    }

    fn write(&mut self, line: &str) -> io::Result<()> {
        let add = line.len() as u64 + 1;
        if self.file.is_none() {
            self.open(false)?;
        }
        if self.size + add > FILE_CAP {
            self.file = None;
            // Where the old file can't be moved aside (held open without sharing), it is
            // emptied: the cap holds either way.
            let moved = std::fs::rename(&self.path, earlier(&self.path)).is_ok();
            self.open(!moved)?;
        }
        let Some(file) = self.file.as_mut() else {
            return Ok(());
        };
        file.write_all(format!("{line}\n").as_bytes())?;
        self.size += add;
        Ok(())
    }
}

/// The last [`RING_LINES`] lines of a log file, for an entry nothing started in this run.
pub(crate) fn tail(path: &Path) -> Vec<String> {
    let read = || -> io::Result<(bool, Vec<u8>)> {
        let mut f = File::open(path)?;
        let from = f.metadata()?.len().saturating_sub(TAIL_BYTES);
        f.seek(SeekFrom::Start(from))?;
        let mut bytes = Vec::new();
        f.take(TAIL_BYTES).read_to_end(&mut bytes)?;
        Ok((from > 0, bytes))
    };
    let Ok((cut, bytes)) = read() else {
        return Vec::new();
    };
    let mut lines: Vec<&[u8]> = bytes.split(|b| *b == b'\n').collect();
    if lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    // A read from the middle begins inside a line.
    if cut && !lines.is_empty() {
        lines.remove(0);
    }
    let skip = lines.len().saturating_sub(RING_LINES);
    // A line kept cut ends in its mark, past the cap.
    lines[skip..]
        .iter()
        .map(|l| plain_within(l, LINE_BYTES + CUT.len()))
        .collect()
}

/// The folder `program` of the app `id` runs in: the nearest folder at or above the program
/// whose `module.toml` is this app's, else the program's own. Never one that doesn't hold the
/// program.
pub(crate) fn app_folder(program: &Path, id: &str) -> PathBuf {
    const ABOVE: usize = 8;
    const MANIFEST_BYTES: u64 = 64 * 1024;
    let own = program.parent().unwrap_or(program);
    let is_ours = |dir: &&Path| {
        let manifest = dir.join("module.toml");
        std::fs::metadata(&manifest).is_ok_and(|m| m.is_file() && m.len() <= MANIFEST_BYTES)
            && std::fs::read_to_string(&manifest)
                .ok()
                .and_then(|text| Head::parse(&text).ok())
                .is_some_and(|head| head.id == id)
    };
    own.ancestors()
        .take(ABOVE)
        .find(is_ours)
        .unwrap_or(own)
        .to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch;

    #[test]
    fn a_line_is_plain_text_and_capped() {
        let dir = scratch::Scratch::new("hideout-host-unit", "plain");
        let mut o = Output::new(dir.join("logs").join("a@web.log"));
        assert!(o.feed("a\tb\u{202e}c\u{1b}[31md\r\n".as_bytes()));
        assert!(!o.feed(b"half"));
        o.feed(b" a line\n");
        o.feed(&vec![b'x'; 3 * LINE_BYTES]);
        o.feed(b"\nlast");
        assert!(o.finish());
        let lines = o.lines();
        assert_eq!(lines[0], "a bc[31md");
        assert_eq!(lines[1], "half a line");
        assert_eq!(lines[2], format!("{}{CUT}", "x".repeat(LINE_BYTES)));
        assert_eq!(lines[3], "last");
        assert_eq!(o.serial(), 4);
        assert_eq!(tail(&dir.join("logs").join("a@web.log")), lines);
    }

    #[test]
    fn a_module_log_rotates_at_the_cap_and_keeps_the_newest() {
        let dir = scratch::Scratch::new("hideout-host-unit", "modlog");
        let path = dir.join("m.log");
        let cap = 100u64;
        // Missing file: created, empty, no rotation.
        let mut f = open_module_log(&path, cap).unwrap();
        f.write_all(b"run1 ").unwrap();
        f.write_all(&[b'a'; 95]).unwrap();
        drop(f);
        // Exactly at the cap: moved aside, new run starts empty.
        let mut f = open_module_log(&path, cap).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        f.write_all(b"run2 newest").unwrap();
        drop(f);
        assert!(std::fs::read_to_string(earlier(&path))
            .unwrap()
            .starts_with("run1"));
        // Under the cap: appended, nothing moved.
        let mut f = open_module_log(&path, cap).unwrap();
        f.write_all(b"+more").unwrap();
        drop(f);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "run2 newest+more");
        // A third full run replaces the older file; the previous one is the one kept.
        std::fs::write(&path, vec![b'b'; 150]).unwrap();
        drop(open_module_log(&path, cap).unwrap());
        assert_eq!(std::fs::metadata(earlier(&path)).unwrap().len(), 150);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
    }

    #[test]
    fn a_module_log_in_an_odd_state_does_not_panic() {
        let dir = scratch::Scratch::new("hideout-host-unit", "modlog-odd");
        // The path is a folder: no handle, no panic.
        let as_dir = dir.join("d.log");
        std::fs::create_dir_all(&as_dir).unwrap();
        assert!(open_module_log(&as_dir, 10).is_none());
        // The parent is missing: no handle, no panic.
        assert!(open_module_log(&dir.join("nope").join("x.log"), 10).is_none());
        // The earlier slot is a folder (rename fails): the full file is emptied instead.
        let path = dir.join("e.log");
        std::fs::write(&path, vec![b'z'; 50]).unwrap();
        std::fs::create_dir_all(earlier(&path)).unwrap();
        let f = open_module_log(&path, 10);
        assert!(f.is_some());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
    }

    #[test]
    fn the_module_log_cap_is_one_mib() {
        assert_eq!(MODULE_LOG_CAP, 1 << 20);
    }

    #[test]
    fn the_ring_and_the_file_stay_at_their_caps() {
        let dir = scratch::Scratch::new("hideout-host-unit", "caps");
        let path = dir.join("a.web.log");
        let mut o = Output::new(path.clone());
        let line = format!("{}\n", "y".repeat(99));
        for _ in 0..30_000 {
            o.feed(line.as_bytes());
        }
        assert_eq!(o.lines().len(), RING_LINES);
        assert_eq!(o.serial(), 30_000);
        assert!(std::fs::metadata(&path).unwrap().len() <= FILE_CAP);
        assert!(std::fs::metadata(earlier(&path)).unwrap().len() <= FILE_CAP);
        assert_eq!(tail(&path).len(), RING_LINES);
    }

    #[test]
    fn the_folder_is_the_apps_own_or_the_programs() {
        let dir = scratch::Scratch::new("hideout-host-unit", "folder");
        let app = dir.join("app");
        std::fs::create_dir_all(app.join("target").join("release")).unwrap();
        let program = app.join("target").join("release").join("web.exe");
        let own = program.parent().unwrap().to_path_buf();
        assert_eq!(app_folder(&program, "hello"), own);
        let manifest = "id = \"hello\"\nname = \"Hello\"\nversion = \"1.0.0\"\nhub = \"1.14\"\n";
        std::fs::write(app.join("module.toml"), manifest).unwrap();
        assert_eq!(app_folder(&program, "hello"), app);
        assert_eq!(app_folder(&program, "other"), own);
        assert_eq!(app_folder(&app.join("web.exe"), "hello"), app);
    }
}
