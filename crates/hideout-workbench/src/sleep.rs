//! The sleep setting of the Engines section (SD3; plan `review\workbench\sd3-ux-plan.md`): how
//! long Claude on this PC may sit unused before the app lets its model go and the graphics card
//! is free for games and other apps.
//!
//! One `choice`, a line when the stored value couldn't be used, and a note, drawn under Test by
//! [`crate::engines::section`]. A pick is saved at once through [`crate::settings::save`] as
//! `local_sleep_after_s` in `<data>\workbench.toml`, and the idle timer counts again from then
//! with no restart ([`crate::route_local::warm::Warm::set_idle_s`]). The page reads the file when
//! it is drawn, so a value written by hand is seen at the next draw. With no key the data's own
//! idle time (`idle_s` in `runtimes/lm-studio.toml`) is shown, with no "(default)" tag.
//!
//! What must hold:
//! - The box never lies: a value written by hand (10 to 3600 seconds) is shown in its place in
//!   the list, a value that can't be used shows the default and says so with the next step.
//! - A press is understood only as a value the page shows; a stale one redraws and refuses with
//!   C4a's words ([`crate::long::STALE`]).
//! - Words say "app" and "Claude", never an internal word; every refusal says what to do next.
//! - A missing reading is never 0: an unreadable file is the default, and says so.

use std::path::Path;

use serde_json::{json, Value};

use crate::page::{node, toned};
use crate::route_local::{IDLE_MAX_S, IDLE_MIN_S};
use crate::settings::FILE;

/// The setting's key, at the top of `workbench.toml`.
pub const KEY: &str = "local_sleep_after_s";
/// The choice, the line about a value that couldn't be used, and the note.
pub const CHOICE: &str = "wb-engine-sleep";
pub const DAMAGED: &str = "wb-engine-sleep-damaged";
pub const NOTE: &str = "wb-engine-sleep-note";

/// What the page offers, in seconds: 30 seconds to an hour.
pub const OFFERED: [u64; 7] = [30, 60, 120, 300, 600, 1800, 3600];

/// "Claude on this PC": the subject of every sleep and wake line.
pub fn subject(engine: &str) -> String {
    format!("{engine} on this PC")
}

/// The choice's label; the accessible name is "label, value".
pub fn label(engine: &str) -> String {
    format!("{} sleeps when unused for", subject(engine))
}

/// The line under the choice when the stored value couldn't be used. `seconds` is the time in
/// effect (the default).
pub fn damaged_words(engine: &str, seconds: u64) -> String {
    format!(
        "The saved sleep time couldn't be used, so {} sleeps when unused for {}. Pick a time \
         above to save it again.",
        subject(engine),
        words(seconds)
    )
}

/// The note under the choice. No number: how long a wake takes is measured, not promised.
pub fn note_words(engine: &str) -> String {
    format!(
        "{} sleeps when you aren't using it, so games and other apps get the graphics card. It \
         wakes when you open the Workbench or a conversation, or send a message, and the first \
         reply waits for it. A shorter time frees the graphics card sooner; a longer one means \
         fewer waits.",
        subject(engine)
    )
}

/// A time as the box says it: "45 seconds", "1 minute", "1 minute 30 seconds", "15 minutes",
/// "1 hour".
pub fn words(s: u64) -> String {
    let n = |n: u64, unit: &str| {
        if n == 1 {
            format!("1 {unit}")
        } else {
            format!("{n} {unit}s")
        }
    };
    if s < 60 {
        n(s, "second")
    } else if s.is_multiple_of(3600) {
        n(s / 3600, "hour")
    } else if s.is_multiple_of(60) {
        n(s / 60, "minute")
    } else {
        format!("{} {}", n(s / 60, "minute"), n(s % 60, "second"))
    }
}

/// How often a read the OS refused is tried (with a short wait between).
const READ_TRIES: u32 = 5;

/// The sleep time as the page shows it, read from the settings file when the page is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setting {
    /// The time in effect: the file's, else the data's.
    pub seconds: u64,
    /// The file holds a value that couldn't be used (or couldn't be read at all): `seconds` is
    /// the data's.
    pub damaged: bool,
}

impl Setting {
    /// The setting in `<data>\workbench.toml`; `default_s` is the data's idle time.
    pub fn read(data: &Path, default_s: u64) -> Setting {
        Setting::read_keeping(data, default_s, default_s)
    }

    /// As [`Setting::read`], for a file the OS won't let go of for a moment (a scan, a backup):
    /// the read is tried again a few times, and when it still fails the time in effect (`last`)
    /// stays, not damaged. The file may be fine, so no damage is claimed.
    pub fn read_keeping(data: &Path, default_s: u64, last: u64) -> Setting {
        let mut tries = 0;
        let table = loop {
            match crate::context::read_capped(&data.join(FILE)) {
                Ok(None) => return Setting::unset(default_s),
                Err(e) if e.io.is_some() => {
                    tries += 1;
                    if tries >= READ_TRIES {
                        return Setting {
                            seconds: last,
                            damaged: false,
                        };
                    }
                    std::thread::sleep(std::time::Duration::from_millis(40));
                }
                Err(_) => return Setting::unusable(default_s),
                Ok(Some(bytes)) => {
                    break std::str::from_utf8(&bytes)
                        .ok()
                        .and_then(|t| toml::from_str::<toml::Table>(t).ok())
                }
            }
        };
        match table {
            Some(t) => Setting::from_table(&t, default_s),
            None => Setting::unusable(default_s),
        }
    }

    /// The setting in a parsed file.
    pub fn from_table(table: &toml::Table, default_s: u64) -> Setting {
        match table.get(KEY) {
            None => Setting::unset(default_s),
            Some(v) => match v
                .as_integer()
                .and_then(|n| u64::try_from(n).ok())
                .filter(|n| (IDLE_MIN_S..=IDLE_MAX_S).contains(n))
            {
                Some(seconds) => Setting {
                    seconds,
                    damaged: false,
                },
                None => Setting::unusable(default_s),
            },
        }
    }

    fn unset(default_s: u64) -> Setting {
        Setting {
            seconds: default_s,
            damaged: false,
        }
    }

    fn unusable(default_s: u64) -> Setting {
        Setting {
            seconds: default_s,
            damaged: true,
        }
    }

    /// The options of the choice: the offered times, plus the one in effect in its place when it
    /// isn't one (a value written by hand, or a data default that isn't offered).
    pub fn options(&self) -> Vec<(String, u64)> {
        let mut all: Vec<u64> = OFFERED.to_vec();
        if !all.contains(&self.seconds) {
            all.push(self.seconds);
            all.sort_unstable();
        }
        all.into_iter().map(|n| (words(n), n)).collect()
    }

    /// The seconds a press asks for, when `said` is one of the words the page shows now.
    pub fn pick(&self, said: &str) -> Option<u64> {
        self.options()
            .into_iter()
            .find(|(w, _)| w == said)
            .map(|(_, n)| n)
    }
}

/// Writes the pick into the settings table (only its own key).
pub fn edit(seconds: u64, table: &mut toml::Table) {
    table.insert(KEY.into(), toml::Value::Integer(seconds as i64));
}

/// The rows under Test: the choice, the line when the stored value couldn't be used, the note.
pub fn rows(engine: &str, s: &Setting) -> Vec<Value> {
    let opts = s.options();
    let shown: Vec<&str> = opts.iter().map(|(w, _)| w.as_str()).collect();
    let value = words(s.seconds);
    let mut props = json!({"label": label(engine), "options": shown, "value": value});
    if s.damaged {
        // Contract 1.45: the time shown stands in for one that couldn't be read, so picking it
        // is still a pick that saves it.
        props["repick"] = json!(true);
    }
    let mut out = vec![node("choice", CHOICE, props)];
    if s.damaged {
        out.push(toned(
            DAMAGED,
            damaged_words(engine, s.seconds),
            "attention",
        ));
    }
    out.push(toned(NOTE, note_words(engine), "off"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_said_in_words() {
        let said: Vec<String> = [10, 30, 45, 60, 61, 90, 120, 600, 900, 3599, 3600]
            .into_iter()
            .map(words)
            .collect();
        assert_eq!(
            said,
            [
                "10 seconds",
                "30 seconds",
                "45 seconds",
                "1 minute",
                "1 minute 1 second",
                "1 minute 30 seconds",
                "2 minutes",
                "10 minutes",
                "15 minutes",
                "59 minutes 59 seconds",
                "1 hour"
            ]
        );
    }

    #[test]
    fn a_time_in_effect_that_is_not_offered_takes_its_place_in_the_list() {
        let at = |seconds| Setting {
            seconds,
            damaged: false,
        };
        let w = |s: &Setting| s.options().into_iter().map(|(w, _)| w).collect::<Vec<_>>();
        assert_eq!(
            w(&at(45)),
            [
                "30 seconds",
                "45 seconds",
                "1 minute",
                "2 minutes",
                "5 minutes",
                "10 minutes",
                "30 minutes",
                "1 hour"
            ]
        );
        assert_eq!(w(&at(600)).len(), 7, "an offered one adds none");
        assert_eq!(at(45).pick("45 seconds"), Some(45));
        assert_eq!(at(600).pick("45 seconds"), None, "only what the page shows");
        assert_eq!(at(600).pick("5 minutes"), Some(300));
    }
}
