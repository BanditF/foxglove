// SPDX-License-Identifier: MIT
//! One log line when the hub's window draws frames fast for a long while (#2093).
//!
//! An idle page asks for no frame; a live preview asks for at most 30 a second. A frame that
//! asks for the next one at once, on every frame, makes the hub draw as fast as the display
//! lets it, and behind a full-screen game (which no longer holds the window to the display's
//! rate) over 1000 times a second. The wake report (`wake`) counts those wakes every 10
//! minutes; this line says, as it happens, which call asked for the frames: egui's repaint
//! causes (file, line and why) of the frame that tripped it. At most one line per
//! [`LOG_EVERY`], and nothing is counted while the hub draws slower than [`HIGH`].

use std::time::{Duration, Instant};

/// The span the frames are counted over.
pub const SPAN: Duration = Duration::from_secs(10);

/// Frames in one [`SPAN`] that count as drawing without rest: 45 a second, kept up for the whole
/// span, so a window held to a 59.94 Hz display (about 599 frames) trips it too. A live preview
/// (30 a second) stays under it; a held drag or a scroll may pass it, and then costs one line.
pub const HIGH: u32 = 450;

/// One repaint cause as the line says it: the source file's name only (an egui caller's path is
/// the build machine's, under the user's folder), its line and egui's reason.
pub fn cause_words(file: &str, line: u32, reason: &str) -> String {
    let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
    format!("{name}:{line} {reason}")
}

/// The shortest gap between two lines.
pub const LOG_EVERY: Duration = Duration::from_secs(600);

/// The frame count of the current span, and when the last line was written.
#[derive(Debug, Default)]
pub struct FrameRate {
    since: Option<Instant>,
    frames: u32,
    logged: Option<Instant>,
}

impl FrameRate {
    /// One frame at `now`. When the span that ends here held [`HIGH`] frames or more, and no
    /// line was written in the last [`LOG_EVERY`], the line, with `causes()` (called only then).
    pub fn frame(&mut self, now: Instant, causes: impl FnOnce() -> Vec<String>) -> Option<String> {
        let since = *self.since.get_or_insert(now);
        self.frames = self.frames.saturating_add(1);
        let span = now.saturating_duration_since(since);
        if span < SPAN {
            return None;
        }
        let frames = std::mem::take(&mut self.frames);
        self.since = Some(now);
        let quiet = self
            .logged
            .is_none_or(|t| now.saturating_duration_since(t) >= LOG_EVERY);
        if frames < HIGH || !quiet {
            return None;
        }
        self.logged = Some(now);
        let mut causes = causes();
        causes.dedup();
        let causes = if causes.is_empty() {
            "none named (window events)".to_string()
        } else {
            causes.join("; ")
        };
        Some(format!(
            "frames: {frames} in {} s ({:.0} a second); the last frame was asked for by: {causes} \
             (#2093)",
            span.as_secs(),
            f64::from(frames) / span.as_secs_f64()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(r: &mut FrameRate, t0: Instant, per_s: u64, secs: u64) -> Vec<String> {
        let mut lines = Vec::new();
        for i in 0..per_s * secs {
            let now = t0 + Duration::from_micros(i * 1_000_000 / per_s);
            lines.extend(r.frame(now, || vec!["shell.rs:1 RepaintAfter".into()]));
        }
        lines
    }

    #[test]
    fn a_hub_drawing_without_rest_says_so_once_with_the_cause() {
        let t0 = Instant::now();
        let mut r = FrameRate::default();
        // 1300 frames a second for five minutes: one line, at the end of the first span.
        let lines = run(&mut r, t0, 1300, 300);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(" in 10 s (1300 a second)"), "{lines:?}");
        assert!(lines[0].contains("shell.rs:1 RepaintAfter"), "{lines:?}");
        // After LOG_EVERY, it says so again.
        let lines = run(&mut r, t0 + Duration::from_secs(300), 1300, 320);
        assert_eq!(lines.len(), 1, "{lines:?}");
    }

    #[test]
    fn a_cause_names_only_the_file_its_line_and_why() {
        let home = r"C:\Users\someone\.cargo\registry\src\index.crates.io-1949cf8c6b5b557f\egui-0.33.3\src\animation_manager.rs";
        let w = cause_words(home, 42, "animation");
        assert_eq!(w, "animation_manager.rs:42 animation");
        let w = cause_words("/home/someone/src/egui/context.rs", 7, "request_repaint");
        assert_eq!(w, "context.rs:7 request_repaint");
        for w in [cause_words(home, 1, "x"), w] {
            assert!(!w.contains("Users") && !w.contains("someone"), "{w}");
            assert!(
                !w.contains("C:") && !w.contains('\\') && !w.contains('/'),
                "{w}"
            );
        }
        assert_eq!(cause_words("shell.rs", 3, "why"), "shell.rs:3 why");
    }

    #[test]
    fn a_live_preview_and_an_idle_hub_say_nothing() {
        let t0 = Instant::now();
        let mut r = FrameRate::default();
        assert!(run(&mut r, t0, 30, 120).is_empty());
        let mut r = FrameRate::default();
        assert!(run(&mut r, t0, 1, 3600).is_empty());
        // A window held to a 59.94 Hz display, drawing every frame: it says so.
        let mut r = FrameRate::default();
        let lines = run(&mut r, t0, 60, 11);
        assert_eq!(lines.len(), 1, "{lines:?}");
        // The causes are read only for the line.
        let mut r = FrameRate::default();
        for i in 0..100u64 {
            let now = t0 + Duration::from_millis(i * 200);
            assert!(r.frame(now, || panic!("read without a line")).is_none());
        }
    }
}
