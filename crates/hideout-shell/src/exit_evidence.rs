// SPDX-License-Identifier: MIT
//! Evidence of how the hub ended (#2093). A hub that dies without a word (a Rust abort, a kill)
//! leaves nothing, so every other end says why in `hideout.log`: a missing reason line then means
//! an uncontrolled death. Three parts, none of which changes how the process ends:
//!
//! - [`install_panic_hook`]: one line for a panic on any thread, then the default hook runs.
//! - [`reason`]: the `exit reason:` line of every orderly end.
//! - [`previous_run_summary`]: at the next start, when the previous run's log last spoke and
//!   which target said it, from a bounded read of the log's tail.
//!
//! Lines are for the log, not for the user: no user text and no path beyond `file:line`.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

/// The most of the log's end that a start reads to find the previous run's last line.
pub const TAIL_BYTES: u64 = 64 * 1024;

/// Longest panic message the line keeps, in characters.
const MESSAGE_CHARS: usize = 80;

/// Logs `exit reason: <why>` and flushes, so the line is on the disk before the process ends.
/// Bounded: a logger lock held by a stuck thread can't keep the process from ending.
pub fn reason(why: &str) {
    let line = reason_line(why);
    bounded(Duration::from_secs(2), move || {
        log::info!("{line}");
        log::logger().flush();
    });
}

/// The text of an exit-reason line.
pub fn reason_line(why: &str) -> String {
    format!("exit reason: {}", one_line(why, 120))
}

/// Sets a panic hook that logs one line, then runs the hook that was set before (the default one,
/// which prints to stderr and lets the panic unwind or abort as before). Any thread. Once per
/// process: a second call chains on the first, so the line would repeat; callers call it once.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_owned();
        let at = info.location().map(|l| (l.file().to_owned(), l.line()));
        let text = if let Some(s) = info.payload().downcast_ref::<&str>() {
            Some((*s).to_owned())
        } else {
            info.payload().downcast_ref::<String>().cloned()
        };
        let line = panic_line(
            &thread,
            at.as_ref().map(|(f, l)| (f.as_str(), *l)),
            text.as_deref(),
        );
        // On its own thread: the panicking thread may hold the logger's lock itself.
        bounded(Duration::from_secs(2), move || {
            log::error!("{line}");
            log::logger().flush();
        });
        previous(info);
    }));
}

/// `panic: thread 'x' at src\a.rs:12: message`. The message is cut short and dropped when it
/// looks like it holds a path; the thread name is cut short too.
pub fn panic_line(thread: &str, at: Option<(&str, u32)>, message: Option<&str>) -> String {
    let place = match at {
        Some((file, line)) => format!("{file}:{line}"),
        None => "unknown location".to_owned(),
    };
    let msg = match message {
        None => "(no text)".to_owned(),
        Some(m) if m.contains(['\\', '/']) || m.contains(":\\") => {
            "(withheld: may hold a path)".to_owned()
        }
        Some(m) => one_line(m, MESSAGE_CHARS),
    };
    format!("panic: thread '{}' at {place}: {msg}", one_line(thread, 40))
}

/// One line of at most `max` characters (control characters become spaces).
fn one_line(s: &str, max: usize) -> String {
    let mut out: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max + 1)
        .collect();
    if out.chars().count() > max {
        out = out.chars().take(max).collect();
        out.push_str("...");
    }
    out
}

/// Runs `f` on a thread and waits at most `limit` for it. If the thread can't start, `f` is lost.
fn bounded(limit: Duration, f: impl FnOnce() + Send + 'static) {
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().spawn(move || {
        f();
        let _ = tx.send(());
    });
    if spawned.is_ok() {
        let _ = rx.recv_timeout(limit);
    }
}

/// The last at most `max` bytes of the file (the whole file when it is shorter). A read, never
/// more than `max` bytes in memory.
pub fn read_tail(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(max)))?;
    let mut buf = Vec::new();
    f.take(max).read_to_end(&mut buf)?;
    Ok(buf)
}

/// What the previous run's log last said, read from `log` before this run writes to it: the
/// summary for the start's "ended without a clean exit" line. `None` for no log, an empty one or
/// a last line without a time.
pub fn previous_run_summary(log: &Path, now_secs: u64) -> Option<String> {
    let tail = read_tail(log, TAIL_BYTES).ok()?;
    summarize_tail(&tail, now_secs)
}

/// [`previous_run_summary`] on the bytes already read.
pub fn summarize_tail(tail: &[u8], now_secs: u64) -> Option<String> {
    let text = String::from_utf8_lossy(tail);
    let last = text.lines().rev().find(|l| !l.trim().is_empty())?;
    let (stamp, rest) = last.split_once(' ')?;
    let at = parse_stamp(stamp)?;
    // `LEVEL target: message`: keep the level and the target, not the message.
    let who: Vec<&str> = rest.split_whitespace().take(2).collect();
    let who = who.join(" ");
    let who = who.trim_end_matches(':');
    let silent = now_secs.saturating_sub(at);
    Some(format!(
        "its log last spoke at {stamp} ({who}), {} before this start",
        human(silent)
    ))
}

/// `2026-11-09T14:03:07Z` to seconds since 1970.
pub fn parse_stamp(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if b.len() != 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'Z'
    {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (h, mi, se) = (n(11..13)?, n(14..16)?, n(17..19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || se > 60 {
        return None;
    }
    // Howard Hinnant's days_from_civil.
    let y = y - i64::from(mo <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + mi * 60 + se).ok()
}

/// `45 s`, `12 min 5 s`, `3 h 2 min`.
pub fn human(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs} s"),
        60..=3599 => format!("{} min {} s", secs / 60, secs % 60),
        _ => format!("{} h {} min", secs / 3600, secs / 60 % 60),
    }
}

/// The name of a console control event, for the log.
pub fn ctrl_name(kind: u32) -> &'static str {
    match kind {
        0 => "CTRL_C",
        1 => "CTRL_BREAK",
        2 => "CTRL_CLOSE",
        5 => "CTRL_LOGOFF",
        6 => "CTRL_SHUTDOWN",
        _ => "unknown console event",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_lines_are_one_short_line() {
        assert_eq!(
            reason_line("quit from the tray"),
            "exit reason: quit from the tray"
        );
        let long = reason_line(&format!("a\nb{}", "x".repeat(500)));
        assert!(!long.contains('\n') && long.len() < 160 && long.ends_with("..."));
    }

    #[test]
    fn panic_lines_keep_place_and_a_short_message_only() {
        assert_eq!(
            panic_line(
                "main",
                Some(("crates/a/src/b.rs", 12)),
                Some("index out of bounds")
            ),
            "panic: thread 'main' at crates/a/src/b.rs:12: index out of bounds"
        );
        let l = panic_line("w", Some(("x.rs", 1)), Some(&"y".repeat(300)));
        assert!(l.len() < 140 && l.ends_with("..."), "{l}");
        for m in [r"C:\Users\someone\notes.txt", "/home/x/y", "a\\b"] {
            let l = panic_line("w", Some(("x.rs", 1)), Some(m));
            assert!(l.contains("withheld") && !l.contains("someone"), "{l}");
        }
        assert_eq!(
            panic_line("w", None, None),
            "panic: thread 'w' at unknown location: (no text)"
        );
        assert!(!panic_line("t\nx", None, Some("a\nb")).contains('\n'));
    }

    #[test]
    fn stamps_parse_to_unix_seconds() {
        assert_eq!(parse_stamp("2026-11-09T14:03:07Z"), Some(1_794_232_987));
        assert_eq!(parse_stamp("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_stamp("2024-02-29T00:00:00Z"), Some(19_782 * 86_400));
        for bad in [
            "",
            "2026-11-09 14:03:07Z",
            "2026-13-09T14:03:07Z",
            "2026-11-09T24:03:07Z",
            "xxxx-11-09T14:03:07Z",
        ] {
            assert_eq!(parse_stamp(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_log_tail_says_when_the_last_run_went_silent() {
        let log = "2026-12-22T07:48:00Z INFO  a: one\n2026-12-22T07:49:15Z INFO  hideout_shell::wake: 700 wakes\n";
        let now = parse_stamp("2026-12-22T08:00:15Z").unwrap();
        assert_eq!(
            summarize_tail(log.as_bytes(), now).unwrap(),
            "its log last spoke at 2026-12-22T07:49:15Z (INFO hideout_shell::wake), 11 min 0 s before this start"
        );
        // Trailing blank lines, a cut first line, a clock before the line.
        let cut = "ne\n2026-12-22T07:49:15Z WARN  t: x\n\n";
        assert!(summarize_tail(cut.as_bytes(), now)
            .unwrap()
            .contains("(WARN t)"));
        assert!(summarize_tail(cut.as_bytes(), 0)
            .unwrap()
            .contains("0 s before"));
        assert_eq!(summarize_tail(b"", now), None);
        assert_eq!(summarize_tail(b"not a log line\n", now), None);
        assert_eq!(human(3 * 3600 + 125), "3 h 2 min");
    }

    #[test]
    fn the_tail_read_is_bounded() {
        let dir = crate::scratch::temp_dir().join(format!("exit-evidence-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("hideout.log");
        let mut body = "2026-12-22T00:00:00Z INFO  old: first\n".to_owned();
        body.push_str(&"2026-12-22T00:00:01Z INFO  filler: x\n".repeat(5000));
        body.push_str("2026-12-22T07:49:15Z ERROR t: last\n");
        std::fs::write(&p, &body).unwrap();
        assert!(body.len() as u64 > TAIL_BYTES);
        assert_eq!(read_tail(&p, TAIL_BYTES).unwrap().len() as u64, TAIL_BYTES);
        let now = parse_stamp("2026-12-22T07:50:00Z").unwrap();
        assert!(previous_run_summary(&p, now)
            .unwrap()
            .contains("(ERROR t), 45 s before"));
        assert_eq!(previous_run_summary(&dir.join("none.log"), now), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn console_events_have_names() {
        assert_eq!(ctrl_name(0), "CTRL_C");
        assert_eq!(ctrl_name(6), "CTRL_SHUTDOWN");
        assert_eq!(ctrl_name(9), "unknown console event");
    }
}
