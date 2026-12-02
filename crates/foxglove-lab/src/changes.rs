//! The way back for each thing a suite run changes on the keyboard (#1449), one line each in this
//! run's note from before the first change until the thing reads back as it was.
//! `scripts/lab/restore_guard.py` waits for this process to end and adds what is still noted to
//! `%LOCALAPPDATA%\Foxglove\lab-restore.log`, so a killed run says what it left changed. The note
//! and the guard are the lab scripts' own (`scripts/lab/labkit.py`).
//!
//! A step whose way back can't be recorded changes nothing: it is BLOCKED.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use foxglove_link::{
    art,
    protocol::{ArtStatus, RgbHalf},
    settings, Transport,
};

/// A thing on the keyboard a step is about to change.
pub enum Change<'a> {
    /// `&rgb_ug`. The earlier look is the one [`Changes::underglow_before`] was given.
    Underglow,
    /// `&bl` or `&ext_power`: nothing reads their state back.
    LightKeys,
    /// The right half's picture; `before` is ART STATUS read before the change.
    Picture { before: &'a ArtStatus },
    /// A kept flash place about to be written; `backup` is its backup's path without extension.
    KeptPlace { slot: u8, backup: &'a str },
    /// The keyboard is about to be told the PC is away.
    PcAway,
    /// A test picture on the left screen, which stays until released or drawn over.
    LeftScreen,
}

/// What a note's line is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Underglow,
    LightKeys,
    Picture,
    KeptPlace(u8),
    PcAway,
    LeftScreen,
}

impl Change<'_> {
    fn item(&self) -> Item {
        match self {
            Change::Underglow => Item::Underglow,
            Change::LightKeys => Item::LightKeys,
            Change::Picture { .. } => Item::Picture,
            Change::KeptPlace { slot, .. } => Item::KeptPlace(*slot),
            Change::PcAway => Item::PcAway,
            Change::LeftScreen => Item::LeftScreen,
        }
    }
}

/// Both halves' underglow as the user set it (`on` is their switch, not whether a half is dark
/// from idle right now). `right` is `None` where the keyboard has no reading of it, and
/// `right_age` is how many seconds old that reading is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Underglow {
    pub left: RgbHalf,
    pub right: Option<RgbHalf>,
    pub right_age: u8,
}

/// A right-half reading this old or older doesn't show what the run left there.
const FRESH_S: u8 = 2;
/// The left answers from its last relay read and asks again: the gap before the second call.
const RELAY: Duration = Duration::from_millis(300);
/// How long the end of a run waits for the underglow to read as before (the right half lags).
const SETTLE: Duration = Duration::from_secs(2);

fn underglow_once<T: Transport>(t: &T) -> Result<Underglow> {
    let (state, shown) = settings::rgb_output(t)?;
    let set = |mut h: RgbHalf, wanted: Option<bool>| {
        h.on = wanted.unwrap_or(h.on);
        h
    };
    Ok(Underglow {
        left: set(state.left, shown.left.map(|s| s.wanted)),
        right: state
            .right
            .map(|(h, _)| set(h, shown.right.map(|s| s.wanted))),
        right_age: state.right.map_or(u8::MAX, |(_, age)| age),
    })
}

/// Reads the underglow twice, so the right half's part is the one the first call asked for.
pub fn read_underglow<T: Transport>(t: &T) -> Result<Underglow> {
    underglow_once(t)?;
    std::thread::sleep(RELAY);
    underglow_once(t)
}

enum Guard {
    Waiting(Box<dyn FnOnce() -> Result<()>>),
    Started,
    Failed(String),
}

pub struct Changes {
    note: PathBuf,
    guard: Guard,
    keep_lights: bool,
    keep_art: bool,
    underglow: Option<Underglow>,
    /// The right's set before the first change of its picture.
    picture: Option<i8>,
    /// This run's lines in the note.
    noted: Vec<(Item, String)>,
}

impl Changes {
    /// Notes in `note`, running `start` (the guard) once, before the first line. With
    /// `keep_lights` or `keep_art` the caller keeps the way back for the lights, or for the
    /// right half's picture and the kept places, itself.
    pub fn new(
        note: PathBuf,
        start: impl FnOnce() -> Result<()> + 'static,
        keep_lights: bool,
        keep_art: bool,
    ) -> Self {
        Self {
            note,
            guard: Guard::Waiting(Box::new(start)),
            keep_lights,
            keep_art,
            underglow: None,
            picture: None,
            noted: Vec::new(),
        }
    }

    /// `foxglove-lab run`'s: this process's note, and `scripts/lab/restore_guard.py` beside the
    /// suites in `golden_dir` (tests/hil).
    pub fn for_run(golden_dir: &Path, keep_lights: bool, keep_art: bool) -> Self {
        let script = golden_dir.join("../../scripts/lab/restore_guard.py");
        let pid = std::process::id();
        Self::new(
            note_path(&temp_folder(), pid),
            move || start_guard(&script, pid),
            keep_lights,
            keep_art,
        )
    }

    /// The underglow as it was before the run, for the way back and the check at the end.
    pub fn underglow_before(&mut self, before: Underglow) {
        self.underglow = Some(before);
    }

    fn kept(&self, item: Item) -> bool {
        match item {
            Item::Underglow | Item::LightKeys => self.keep_lights,
            Item::Picture | Item::KeptPlace(_) => self.keep_art,
            Item::PcAway | Item::LeftScreen => false,
        }
    }

    fn has(&self, item: Item) -> bool {
        self.noted.iter().any(|(i, _)| *i == item)
    }

    /// Call before the change. The first one of an item starts the guard (once a run) and notes
    /// the way back; an error means nothing is on record, so change nothing.
    pub fn changing(&mut self, change: Change) -> Result<()> {
        let item = change.item();
        if self.kept(item) || self.has(item) {
            return Ok(());
        }
        let way = self.way_back(&change);
        self.guarded().with_context(|| {
            format!("nothing was changed, because this could not be put on record: {way}")
        })?;
        self.write(|lines| {
            if !lines.contains(&way) {
                lines.push(way.clone());
            }
        })
        .with_context(|| {
            format!(
                "nothing was changed, because {} could not be written; free it or set TEMP to a \
                 folder you can write, then run again",
                self.note.display()
            )
        })?;
        println!("lab: if this run is cut short, nothing puts this back. {way}");
        if let Change::Picture { before } = change {
            self.picture = Some(before.right_set);
        }
        self.noted.push((item, way));
        Ok(())
    }

    /// `item` is as it was before the run: its line leaves the note.
    pub fn put_back(&mut self, item: Item) {
        let Some(at) = self.noted.iter().position(|(i, _)| *i == item) else {
            return;
        };
        let way = self.noted[at].1.clone();
        match self.write(|lines| lines.retain(|l| *l != way)) {
            Ok(()) => {
                self.noted.remove(at);
            }
            Err(e) => println!(
                "lab: {} could not be updated ({e:#}); the log will still list: {way}",
                self.note.display()
            ),
        }
    }

    /// The run's end, after its own restores: what the keyboard reads back as before leaves the
    /// note. Everything else stays for the guard, and is said now.
    pub fn check_back<T: Transport>(&mut self, t: &T) {
        if self.has(Item::Underglow) && self.underglow_is_back(t) {
            self.put_back(Item::Underglow);
        }
        if self.has(Item::Picture) && self.picture_is_back(t) {
            self.put_back(Item::Picture);
        }
        for (_, way) in &self.noted {
            println!("lab: NOT confirmed as put back; lab-restore.log will list it. {way}");
        }
    }

    fn underglow_is_back<T: Transport>(&self, t: &T) -> bool {
        // Without an earlier reading of both halves there is nothing to compare with.
        let Some(before) = self.underglow.filter(|b| b.right.is_some()) else {
            return false;
        };
        let end = Instant::now() + SETTLE;
        loop {
            let same = underglow_once(t).is_ok_and(|now| {
                now.left == before.left && now.right == before.right && now.right_age <= FRESH_S
            });
            if same || Instant::now() >= end {
                return same;
            }
            std::thread::sleep(RELAY);
        }
    }

    fn picture_is_back<T: Transport>(&self, t: &T) -> bool {
        // A pushed set (below 0) can't be told from another one.
        let Some(before) = self.picture.filter(|set| *set >= 0) else {
            return false;
        };
        let now = art::status(t).and_then(|_| {
            std::thread::sleep(RELAY);
            art::status(t)
        });
        now.is_ok_and(|s| s.right_set == before)
    }

    fn way_back(&self, change: &Change) -> String {
        match change {
            Change::Underglow => underglow_way_back(self.underglow.as_ref()),
            Change::LightKeys => "Keyboard backlight or LED power (a lab run presses their keys): \
                                  set it as you want it with the keyboard's own light keys; there \
                                  is no earlier reading."
                .into(),
            Change::Picture { before } => format!(
                "Right half picture (a lab run changes it): pick it again in Foxglove (tray Next, \
                 or the art picker); before the run it showed {}.",
                picture_words(before)
            ),
            Change::KeptPlace { slot, backup } => format!(
                "Keyboard kept place {slot} (a lab run writes it): {}",
                crate::slot_safe::manual_instructions(*slot, backup)
            ),
            Change::PcAway => {
                "Keyboard told the PC is away (an idle wait of a lab run): a half \
                               may stay idle and dark. Press any key on the keyboard, and start \
                               your own Foxglove from the Start menu so it is told the PC is awake."
                    .into()
            }
            Change::LeftScreen => "Left half screen (a lab run draws a test picture there): start \
                                   your own Foxglove from the Start menu so it draws its screen \
                                   again; if the test picture stays, restart the left half (unplug \
                                   its USB cable, then switch it off and on)."
                .into(),
        }
    }

    fn guarded(&mut self) -> Result<()> {
        match std::mem::replace(&mut self.guard, Guard::Started) {
            Guard::Waiting(start) => start().map_err(|e| {
                self.guard = Guard::Failed(format!("{e:#}"));
                e
            }),
            Guard::Started => Ok(()),
            Guard::Failed(why) => {
                self.guard = Guard::Failed(why.clone());
                anyhow::bail!(why)
            }
        }
    }

    /// Rewrites the note with `change` applied to its lines; no lines, no file.
    fn write(&self, change: impl FnOnce(&mut Vec<String>)) -> Result<()> {
        let mut lines: Vec<String> = match std::fs::read_to_string(&self.note) {
            Ok(text) => text.lines().map(str::to_string).collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        change(&mut lines);
        if lines.is_empty() {
            match std::fs::remove_file(&self.note) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            }
        } else {
            let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
            Ok(std::fs::write(&self.note, text)?)
        }
    }
}

fn picture_words(s: &ArtStatus) -> String {
    match s.right_set {
        set if set < 0 => "a pushed set".into(),
        set if set < s.right_set_count as i8 => format!("built-in set {set}"),
        set => format!("kept place {}", set - s.right_set_count as i8),
    }
}

fn underglow_way_back(before: Option<&Underglow>) -> String {
    let back = "Underglow (on or off, colour, effect, brightness, speed): set it back on \
                Foxglove's Lights page.";
    let Some(before) = before else {
        return format!(
            "{back} There is no earlier reading, so look at the keyboard and set it as you want it."
        );
    };
    let words = |h: &RgbHalf| {
        let effect = match h.effect {
            0 => "Solid".into(),
            1 => "Breathe".into(),
            2 => "Spectrum".into(),
            3 => "Swirl".into(),
            n => format!("number {n}"),
        };
        format!(
            "{}, colour hue {} saturation {}, effect {effect}, brightness {}, speed {}",
            if h.on { "on" } else { "off" },
            h.hue,
            h.sat,
            h.brightness,
            h.speed
        )
    };
    let left = words(&before.left);
    match before.right.as_ref().map(words) {
        None => format!(
            "{back} Before the run, left half: {left}; there is no earlier reading of the right half."
        ),
        Some(right) if right == left => format!("{back} Before the run, both halves: {left}."),
        Some(right) => format!(
            "{back} Before the run, left half: {left}; right half: {right}. The PC writes both \
             halves at once, so the right half's own earlier values cannot be set from here."
        ),
    }
}

/// `labkit.lights_note`'s name, which `restore_guard.py` reads.
pub fn note_path(folder: &Path, pid: u32) -> PathBuf {
    folder.join(format!("foxglove-lab-lights-{pid}.txt"))
}

/// Python's `tempfile.gettempdir()` order: the guard, started with this process's environment,
/// must look in the same folder.
fn temp_folder() -> PathBuf {
    ["TMPDIR", "TEMP", "TMP"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .find(|p| p.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

/// Starts the guard, detached, for the run in process `pid`, with no test app to stop (0) and no
/// app to start again: it only logs what is still noted when the run ends.
fn start_guard(script: &Path, pid: u32) -> Result<()> {
    ensure!(
        script.is_file(),
        "{} is missing; run foxglove-lab from the repository's root folder",
        script.display()
    );
    let python = || {
        let mut c = Command::new("python");
        crate::host::no_window(&mut c);
        c.arg("-I")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        c
    };
    const NO_PYTHON: &str = "python did not run; install Python, put it on PATH, then run again";
    let ran = python().args(["-c", ""]).status().context(NO_PYTHON)?;
    ensure!(ran.success(), "{NO_PYTHON} ({ran})");
    let mut guard = python();
    guard.arg(script).arg(pid.to_string()).arg("0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        guard.creation_flags(0x0000_0008 | 0x0000_0200); // detached, its own group
    }
    guard.spawn().context("starting restore_guard.py")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use foxglove_link::protocol::REPORT;
    use std::{
        cell::{Cell, RefCell},
        collections::VecDeque,
        rc::Rc,
    };

    /// A temp folder, the note in it, and how often the guard was started.
    struct Folder(PathBuf, Rc<Cell<u32>>);
    impl Folder {
        fn new(name: &str) -> Self {
            let dir = crate::scratch::temp_dir().join(format!(
                "foxglove-lab-changes-{}-{name}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir, Rc::default())
        }
        fn note(&self) -> PathBuf {
            note_path(&self.0, 7)
        }
        fn changes(&self, keep_lights: bool, keep_art: bool) -> Changes {
            let started = self.1.clone();
            Changes::new(
                self.note(),
                move || {
                    started.set(started.get() + 1);
                    Ok(())
                },
                keep_lights,
                keep_art,
            )
        }
        fn lines(&self) -> Vec<String> {
            std::fs::read_to_string(self.note())
                .map(|t| t.lines().map(str::to_string).collect())
                .unwrap_or_default()
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// An ART STATUS reply: the right half shows `set` and has 4 built-in sets.
    fn art_reply(set: i8) -> [u8; REPORT] {
        let mut r = [0; REPORT];
        r[..2].copy_from_slice(&[0xd6, 0x85]);
        r[15] = set as u8;
        r[16] = 4;
        r
    }
    fn picture(set: i8) -> ArtStatus {
        ArtStatus::parse(&art_reply(set))
    }

    #[test]
    fn each_item_is_noted_once_in_one_line_and_leaves_when_put_back() {
        let f = Folder::new("lines");
        let mut c = f.changes(false, false);
        assert_eq!(f.1.get(), 0, "no guard before the first change");
        let before = picture(5);
        for _ in 0..2 {
            c.changing(Change::PcAway).unwrap();
            c.changing(Change::Picture { before: &before }).unwrap();
        }
        c.changing(Change::LeftScreen).unwrap();
        c.changing(Change::LightKeys).unwrap();
        c.changing(Change::KeptPlace {
            slot: 1,
            backup: "C:\\lab\\place",
        })
        .unwrap();
        assert_eq!(f.1.get(), 1);
        let lines = f.lines();
        assert_eq!(lines.len(), 5, "{lines:?}");
        assert!(
            lines[1].ends_with("before the run it showed kept place 1."),
            "{}",
            lines[1]
        );
        assert!(lines[4].contains("C:\\lab\\place.bin"), "{}", lines[4]);
        c.put_back(Item::PcAway);
        c.put_back(Item::PcAway);
        assert_eq!(f.lines().len(), 4);
        for item in [
            Item::Picture,
            Item::LeftScreen,
            Item::LightKeys,
            Item::KeptPlace(1),
        ] {
            c.put_back(item);
        }
        assert!(!f.note().exists(), "no lines, no note");
    }

    #[test]
    fn the_words_for_a_picture_name_what_it_showed() {
        assert_eq!(picture_words(&picture(0)), "built-in set 0");
        assert_eq!(picture_words(&picture(4)), "kept place 0");
        assert_eq!(picture_words(&picture(-1)), "a pushed set");
    }

    #[test]
    fn a_guard_that_cannot_start_blocks_every_change_and_notes_nothing() {
        let f = Folder::new("no-guard");
        let tries = Rc::new(Cell::new(0));
        let t = tries.clone();
        let mut c = Changes::new(
            f.note(),
            move || {
                t.set(t.get() + 1);
                anyhow::bail!("python did not run; install it")
            },
            false,
            false,
        );
        for change in [Change::PcAway, Change::LeftScreen] {
            let e = format!("{:#}", c.changing(change).unwrap_err());
            assert!(e.starts_with("nothing was changed"), "{e}");
            assert!(e.contains("install it"), "{e}");
        }
        assert_eq!(tries.get(), 1);
        assert!(!f.note().exists());
    }

    #[test]
    fn a_note_that_cannot_be_written_blocks_the_change() {
        let f = Folder::new("no-note");
        let mut c = Changes::new(
            f.0.join("missing").join("note.txt"),
            || Ok(()),
            false,
            false,
        );
        let e = format!("{:#}", c.changing(Change::PcAway).unwrap_err());
        assert!(e.contains("could not be written"), "{e}");
    }

    #[test]
    fn kept_lights_and_art_are_the_callers_to_note() {
        let f = Folder::new("kept");
        let mut c = f.changes(true, true);
        let before = picture(0);
        c.changing(Change::Underglow).unwrap();
        c.changing(Change::LightKeys).unwrap();
        c.changing(Change::Picture { before: &before }).unwrap();
        c.changing(Change::KeptPlace {
            slot: 0,
            backup: "b",
        })
        .unwrap();
        assert_eq!((f.1.get(), f.note().exists()), (0, false));
        // Neither flag covers what only this run knows about.
        c.changing(Change::PcAway).unwrap();
        c.changing(Change::LeftScreen).unwrap();
        assert_eq!(f.lines().len(), 2);
    }

    /// Answers RGB_STATE and ART STATUS from queues; the last answer repeats.
    struct Fake {
        rgb: RefCell<VecDeque<[u8; REPORT]>>,
        set: i8,
    }
    impl Transport for Fake {
        fn send(&self, _: &[u8]) -> Result<()> {
            unreachable!()
        }
        fn request(&self, _: &[u8], p: u8, c: u8, _: Duration) -> Result<[u8; REPORT]> {
            if p == foxglove_link::protocol::SETTINGS {
                let mut q = self.rgb.borrow_mut();
                return match q.len() {
                    0 => anyhow::bail!("scripted timeout"),
                    1 => Ok(q[0]),
                    _ => Ok(q.pop_front().unwrap()),
                };
            }
            let mut r = art_reply(self.set);
            r[..2].copy_from_slice(&[p, c | 0x80]);
            Ok(r)
        }
    }

    /// RGB_STATE: both halves on, left hue `left`, right hue `right` read `age` seconds ago.
    fn rgb(left: u8, right: Option<u8>, age: u8) -> [u8; REPORT] {
        let mut r = [0; REPORT];
        r[..9].copy_from_slice(&[0xd7, 0x83, 1, left, 0, 100, 42, 3, 2]);
        match right {
            Some(hue) => {
                r[9] = age;
                r[10..17].copy_from_slice(&[1, hue, 0, 100, 42, 3, 2]);
            }
            None => r[9] = 0xff,
        }
        r
    }
    fn fake(answers: Vec<[u8; REPORT]>, set: i8) -> Fake {
        Fake {
            rgb: RefCell::new(answers.into()),
            set,
        }
    }

    /// Notes both from `before`, ends the run against `after`, and returns the note's lines.
    fn ended(name: &str, before: Fake, shown: i8, after: Fake) -> Vec<String> {
        let f = Folder::new(name);
        let mut c = f.changes(false, false);
        c.underglow_before(read_underglow(&before).unwrap());
        c.changing(Change::Underglow).unwrap();
        c.changing(Change::Picture {
            before: &picture(shown),
        })
        .unwrap();
        c.check_back(&after);
        f.lines()
    }

    #[test]
    fn what_reads_back_as_before_leaves_the_note() {
        let before = fake(vec![rgb(23, Some(23), 0)], 1);
        let after = fake(vec![rgb(23, Some(23), 1)], 1);
        assert_eq!(ended("back", before, 1, after), Vec::<String>::new());
    }

    #[test]
    fn the_right_half_catching_up_within_the_wait_counts() {
        let before = fake(vec![rgb(23, Some(23), 0)], 1);
        let after = fake(vec![rgb(23, Some(99), 0), rgb(23, Some(23), 0)], 1);
        assert_eq!(ended("lag", before, 1, after), Vec::<String>::new());
    }

    #[test]
    fn a_changed_underglow_or_picture_stays_noted_with_the_earlier_values() {
        let before = fake(vec![rgb(23, Some(40), 0)], 1);
        let after = fake(vec![rgb(99, Some(40), 0)], 2);
        let lines = ended("changed", before, 1, after);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[0].contains("left half: on, colour hue 23"),
            "{}",
            lines[0]
        );
        assert!(
            lines[0].contains("right half: on, colour hue 40"),
            "{}",
            lines[0]
        );
        assert!(
            lines[0].contains("effect Swirl, brightness 42, speed 2"),
            "{}",
            lines[0]
        );
        assert!(lines[1].ends_with("showed built-in set 1."), "{}", lines[1]);
    }

    #[test]
    fn what_cannot_be_confirmed_stays_noted() {
        // No earlier reading of the right half, and a pushed set.
        let before = fake(vec![rgb(23, None, 0)], -1);
        let after = fake(vec![rgb(23, None, 0)], -1);
        assert_eq!(ended("unknown", before, -1, after).len(), 2);
        // The right half's reading at the end is old; the keyboard stops answering.
        let before = fake(vec![rgb(23, Some(23), 0)], 1);
        let after = fake(vec![rgb(23, Some(23), 60)], 1);
        assert_eq!(ended("stale", before, 1, after).len(), 1);
        let before = fake(vec![rgb(23, Some(23), 0)], 1);
        assert_eq!(ended("gone", before, 1, fake(vec![], 2)).len(), 2);
    }

    #[test]
    fn without_a_reading_the_underglow_line_says_so_and_stays() {
        let f = Folder::new("no-reading");
        let mut c = f.changes(false, false);
        c.changing(Change::Underglow).unwrap();
        c.check_back(&fake(vec![rgb(23, Some(23), 0)], 0));
        assert!(f.lines()[0].contains("There is no earlier reading"));
    }

    #[test]
    fn the_guard_script_is_where_a_run_looks_for_it() {
        let hil = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/hil");
        assert!(hil.join("../../scripts/lab/restore_guard.py").is_file());
        let e = start_guard(&hil.join("no-such-script.py"), 1).unwrap_err();
        assert!(e.to_string().contains("repository's root folder"), "{e}");
    }
}
