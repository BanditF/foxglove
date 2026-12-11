//! The context ladder (plan W3-1, C2a): the sizes a model is tried at, what each needs from the
//! graphics memory, and the one line said when Claude starts with less memory than the everyday
//! size. Pure: nothing here reads the server, runs a tool or looks at a clock.
//!
//! What must hold:
//! - A model is tried at its everyday size first, then at each ladder step below it, largest
//!   first; its floor is the last step. A model whose everyday size is at or under the floor has
//!   only that size.
//! - A step's need is a measured value (`vram_mib_at`) when the data has one; else a straight
//!   line between the weights alone (size times share, plus the reserve) and the measured
//!   `vram_mib` at the everyday size, scaled by the step; else what is known. An estimate never
//!   asks for less than the weights.
//! - (W3-2) A Long size is one more step above the everyday one, tried first, and only when the
//!   per-PC model file has a pass for exactly that model and size ([`super::models`]). Its need
//!   is the measured `vram_mib_long` when the file has one; else the same straight line carried
//!   up (never below the everyday need); with no measured peak, the everyday need scaled by the
//!   step, so a guess errs toward the everyday size. Long that doesn't fit goes down the
//!   everyday steps, and the line says the Long size was asked.
//! - The line says the size got and the size asked, in plain words, never an error.

use super::models::Long;
use super::{LocalSpec, ModelSpec};

/// The most graphics memory (MiB) a measured Long need may say when a route file has none.
pub fn default_long_mib_max() -> u64 {
    262_144
}

/// The largest Long size when a hand-edited route file has none (1M).
pub fn default_long_max() -> u64 {
    1_048_576
}

/// The ladder when a hand-edited route file has none.
pub fn default_ladder() -> Vec<u64> {
    vec![262_144, 131_072, 65_536, 32_768]
}

/// Why Claude started with less memory than the everyday size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// Our own load went down the ladder (or the server gave less than was asked): not enough
    /// free graphics memory.
    Memory,
    /// Another app had already loaded the model at that size: used as it is.
    Loaded,
    /// (W3-3) Our own smaller load stays because Claude was answering in another conversation:
    /// swapping it would have cut that reply.
    Busy,
    /// (W3-3) A Long load failed this run: Long is not asked for again until the app restarts
    /// (or one works), so no message upgrades it.
    LongFailed,
}

/// Claude started with `got` tokens of memory where `asked` was the everyday size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Short {
    pub asked: u64,
    pub got: u64,
    pub cause: Cause,
}

/// A size as the page writes it: thousands (`262K`) or millions (`1M`), rounded down.
pub fn size_words(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{}M", n / 1_000_000)
    } else {
        format!("{}K", n / 1_000)
    }
}

/// The shorter-memory line. What happened and what it means, then the next step. After W3-3 the
/// next message in the conversation gets the larger size by itself once it fits, so the step is
/// to free the graphics memory (or, for another program's load, to unload it there).
pub fn short_words(s: &Short) -> String {
    let (got, asked) = (size_words(s.got), size_words(s.asked));
    match s.cause {
        Cause::Memory => format!(
            "Started with a shorter memory, {got}, because there wasn't enough free graphics memory, so Claude keeps less of a long conversation in mind. To get {asked}, close games or apps that use the graphics card, then send your next message here."
        ),
        Cause::Loaded => format!(
            "Started with a shorter memory, {got}, because another program on this PC had already loaded the model at that size, so Claude keeps less of a long conversation in mind. To get {asked}, unload the model in the app that runs it, then start a new conversation."
        ),
        Cause::Busy => format!(
            "Started with a shorter memory, {got}, because Claude was answering in another conversation. To get {asked}, send your next message here when that reply is done."
        ),
        Cause::LongFailed => format!(
            "Started with a shorter memory, {got}, because Long memory, {asked}, didn't load on this PC, so Claude keeps less of a long conversation in mind. To try {asked} again, restart the app, then send your next message here."
        ),
    }
}

impl LocalSpec {
    /// The sizes a model is tried at, largest first: its everyday size, then each ladder step
    /// below it.
    pub fn rungs(&self, m: &ModelSpec) -> Vec<u64> {
        let mut v = vec![m.everyday_context];
        v.extend(
            self.ladder
                .iter()
                .copied()
                .filter(|r| *r < m.everyday_context),
        );
        v.sort_unstable_by(|a, b| b.cmp(a));
        v.dedup();
        v
    }

    /// The sizes a model is tried at when Long may be used: the Long size first, then
    /// [`LocalSpec::rungs`].
    pub fn rungs_with(&self, m: &ModelSpec, long: Option<Long>) -> Vec<u64> {
        let mut v = self.rungs(m);
        if let Some(l) = long {
            v.insert(0, l.context);
        }
        v
    }

    /// The size a Long size must be above: the ladder's top and the model's everyday size.
    pub fn long_floor(&self, m: &ModelSpec) -> u64 {
        self.ladder
            .first()
            .copied()
            .unwrap_or(0)
            .max(m.everyday_context)
    }

    /// The graphics memory (MiB) a model needs at a Long size, or None when nothing is known.
    pub fn need_long(&self, m: &ModelSpec, size_mib: Option<u64>, long: Long) -> Option<u64> {
        // A measured value never goes below what the everyday size is known to need.
        if let Some(v) = long.vram_mib {
            return Some(v.max(self.need_mib(m, size_mib).unwrap_or(0)));
        }
        let everyday = self.need_mib(m, size_mib)?;
        let scale = long.context as f64 / m.everyday_context as f64;
        let line = match (m.vram_mib, size_mib) {
            (Some(peak), Some(size)) => {
                let weights =
                    ((size as f64 * self.share(m)).ceil() as u64 + self.reserve_mib).min(peak);
                weights + ((peak - weights) as f64 * scale).ceil() as u64
            }
            _ => (everyday as f64 * scale).ceil() as u64,
        };
        Some(line.max(everyday))
    }

    /// The graphics memory (MiB) a model needs at `rung`, or None when nothing is known.
    pub fn need_at(&self, m: &ModelSpec, size_mib: Option<u64>, rung: u64) -> Option<u64> {
        if let Some(v) = m.vram_mib_at.get(&rung.to_string()) {
            return Some(*v);
        }
        let everyday = self.need_mib(m, size_mib)?;
        if rung >= m.everyday_context {
            return Some(everyday);
        }
        // Below the everyday size: the weights stay, the rest of the measured peak is the
        // context's, and it scales with the step. Without a measured peak, or without the size
        // to take the weights from, nothing is known to shrink: the everyday need stands.
        let (Some(peak), Some(size)) = (m.vram_mib, size_mib) else {
            return Some(everyday);
        };
        let weights = ((size as f64 * self.share(m)).ceil() as u64 + self.reserve_mib).min(peak);
        let context = (peak - weights) as f64 * rung as f64 / m.everyday_context as f64;
        Some(weights + context.ceil() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> LocalSpec {
        LocalSpec::shipped()
    }

    #[test]
    fn rungs_start_at_the_everyday_size_and_end_at_the_floor() {
        let s = spec();
        assert_eq!(
            s.rungs(&s.model[0]),
            [262_144, 131_072, 65_536, 32_768],
            "qwen4"
        );
        assert_eq!(
            s.rungs(&s.model[1]),
            [32_768],
            "the fallback has only its size"
        );
        let mut m = s.model[0].clone();
        m.everyday_context = 100_000;
        assert_eq!(s.rungs(&m), [100_000, 65_536, 32_768]);
        m.everyday_context = 8_192;
        assert_eq!(s.rungs(&m), [8_192], "below the floor: only its size");
    }

    #[test]
    fn a_step_needs_a_straight_line_between_the_weights_and_the_measured_peak() {
        let s = spec();
        let q = &s.model[0];
        let size = Some(21 * 1024); // 21 GiB of weights
        let weights = 21 * 1024 + s.reserve_mib;
        assert_eq!(s.need_at(q, size, 262_144), Some(28_200));
        assert_eq!(
            s.need_at(q, size, 131_072),
            Some(weights + (28_200 - weights) / 2)
        );
        assert_eq!(
            s.need_at(q, size, 65_536),
            Some(weights + (28_200 - weights) / 4)
        );
        assert_eq!(
            s.need_at(q, size, 32_768),
            Some(weights + (28_200 - weights) / 8)
        );
    }

    #[test]
    fn a_measured_step_beats_the_estimate_and_missing_facts_never_shrink_the_need() {
        let s = spec();
        let mut q = s.model[0].clone();
        q.vram_mib_at.insert("131072".into(), 25_000);
        assert_eq!(s.need_at(&q, Some(21 * 1024), 131_072), Some(25_000));
        // No size: the peak stands for every step.
        assert_eq!(s.need_at(&q, None, 65_536), Some(28_200));
        // No measured peak: the weights and the reserve, as everyday always was.
        q.vram_mib = None;
        assert_eq!(
            s.need_at(&q, Some(1_000), 65_536),
            Some(1_000 + s.reserve_mib)
        );
        // Neither: nothing is known.
        assert_eq!(s.need_at(&q, None, 65_536), None);
        // A peak under the weights never goes below the peak.
        let mut q = s.model[0].clone();
        q.vram_mib = Some(100);
        assert_eq!(s.need_at(&q, Some(21 * 1024), 32_768), Some(100));
    }

    #[test]
    fn sizes_and_words() {
        assert_eq!(size_words(262_144), "262K");
        assert_eq!(size_words(131_072), "131K");
        assert_eq!(size_words(32_768), "32K");
        assert_eq!(size_words(1_048_576), "1M");
        let said = |asked, got, cause| short_words(&Short { asked, got, cause });
        assert_eq!(
            said(262_144, 131_072, Cause::Memory),
            "Started with a shorter memory, 131K, because there wasn't enough free graphics memory, so Claude keeps less of a long conversation in mind. To get 262K, close games or apps that use the graphics card, then send your next message here."
        );
        assert_eq!(
            said(262_144, 32_768, Cause::Loaded),
            "Started with a shorter memory, 32K, because another program on this PC had already loaded the model at that size, so Claude keeps less of a long conversation in mind. To get 262K, unload the model in the app that runs it, then start a new conversation."
        );
        assert_eq!(
            said(1_048_576, 262_144, Cause::Busy),
            "Started with a shorter memory, 262K, because Claude was answering in another conversation. To get 1M, send your next message here when that reply is done."
        );
        assert_eq!(
            said(1_048_576, 262_144, Cause::LongFailed),
            "Started with a shorter memory, 262K, because Long memory, 1M, didn't load on this PC, so Claude keeps less of a long conversation in mind. To try 1M again, restart the app, then send your next message here."
        );
    }
}
