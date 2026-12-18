// SPDX-License-Identifier: MIT
//! The pictures the Workbench has put to the hub (`ui.asset.put`), in one place for every set
//! that sends them: Earlier conversations, pictures in replies, and the Generate page.
//!
//! The hub keeps one store of 64 MiB for them and lets the oldest **put** go first. So the sets
//! share one budget, [`SENT_BYTES`], and one queue: what is remembered here is the newest tail
//! of what was put, in the order it goes out, and the hub therefore still has all of it (the
//! rest of the store is room for other apps). A picture that fell out of the tail is no longer
//! taken to be there: its page puts it again, or makes it again, the next time it is in sight.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

use base64::Engine as _;
use hideout_contract::messages::UiAssetPut;

/// Bytes of pictures taken to be on the hub, for all the sets together.
pub const SENT_BYTES: usize = 48 * 1024 * 1024;

#[derive(Default)]
struct Inner {
    /// Names put, oldest first, with their sizes ([`SENT_BYTES`] in all at most).
    sent: VecDeque<(String, usize)>,
    outbox: Vec<UiAssetPut>,
}

/// A handle on the one ledger; a clone is the same ledger.
#[derive(Clone, Default)]
pub struct Sent(Arc<Mutex<Inner>>);

impl Sent {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A page in sight needs picture `hash`: true when it is queued to be put. One put lately
    /// (within the newer half of the budget) is left alone; an older one is put again, so that
    /// what a page shows now is not the next to go.
    pub fn put(&self, hash: &str, mime: &str, data: &[u8]) -> bool {
        let mut inner = self.inner();
        let mut newer = 0;
        for (h, n) in inner.sent.iter().rev() {
            newer += n;
            if h == hash {
                if newer <= SENT_BYTES / 2 {
                    return false;
                }
                break;
            }
        }
        inner.sent.retain(|(h, _)| h != hash);
        inner.sent.push_back((hash.to_string(), data.len()));
        let mut total: usize = inner.sent.iter().map(|(_, n)| n).sum();
        while total > SENT_BYTES {
            match inner.sent.pop_front() {
                Some((_, n)) => total -= n,
                None => break,
            }
        }
        inner.outbox.push(UiAssetPut {
            hash: hash.to_string(),
            mime: mime.to_string(),
            data: base64::engine::general_purpose::STANDARD.encode(data),
        });
        true
    }

    /// Whether the hub still has `hash`, as far as this app knows.
    pub fn has(&self, hash: &str) -> bool {
        self.inner().sent.iter().any(|(h, _)| h == hash)
    }

    /// The pictures to put now, in the order they were asked for.
    pub fn take(&self) -> Vec<UiAssetPut> {
        std::mem::take(&mut self.inner().outbox)
    }

    /// Nothing is taken to be on the hub any more.
    pub fn clear(&self) {
        self.inner().sent.clear();
    }
}

/// The hub's own store, as it is (it needs only what this crate has): the tests' judge.
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../hideout-panels/src/assets.rs"]
mod hub_store;

#[cfg(test)]
mod tests {
    use super::*;

    use super::hub_store;

    const PICTURE: usize = 180 * 1024;

    fn name(set: usize, i: usize) -> String {
        format!("{set:032x}{i:032x}")
    }

    /// Three sets, each putting more than its old share: every picture the app takes to be on
    /// the hub is there.
    #[test]
    fn all_the_sets_together_never_pass_the_hubs_store() {
        const { assert!(SENT_BYTES < hub_store::MAX_TOTAL_BYTES) };
        let ledger = Sent::default();
        let sets = [ledger.clone(), ledger.clone(), ledger.clone()];
        let mut hub = hub_store::Assets::default();
        let data = vec![7u8; PICTURE];
        for i in 0..400 {
            for (s, set) in sets.iter().enumerate() {
                set.put(&name(s, i), "image/png", &data);
                // Old ones are looked at again now and then.
                if i % 7 == 0 {
                    set.put(&name(s, i / 2), "image/png", &data);
                }
            }
            for a in ledger.take() {
                hub.put(&a).unwrap();
            }
            for s in 0..3 {
                for j in 0..=i {
                    let h = name(s, j);
                    assert!(!ledger.has(&h) || hub.get(&h).is_some(), "{s} {j} at {i}");
                }
            }
            if i % 50 != 0 {
                continue;
            }
            let held: usize = ledger.inner().sent.iter().map(|(_, n)| n).sum();
            assert!(held <= SENT_BYTES);
        }
        assert!(!ledger.has(&name(0, 1)), "the oldest went");
    }

    /// What was put lately is not put twice; what is old is put again when a page needs it,
    /// and what fell out is put again.
    #[test]
    fn a_picture_is_put_again_only_when_it_is_old_or_gone() {
        let ledger = Sent::default();
        let data = vec![1u8; PICTURE];
        assert!(ledger.put(&name(0, 0), "image/png", &data));
        assert!(!ledger.put(&name(0, 0), "image/png", &data));
        let half = SENT_BYTES / 2 / PICTURE;
        for i in 1..=half {
            ledger.put(&name(1, i), "image/png", &data);
        }
        assert!(ledger.has(&name(0, 0)));
        assert!(ledger.put(&name(0, 0), "image/png", &data), "old: again");
        for i in 0..=2 * half {
            ledger.put(&name(2, i), "image/png", &data);
        }
        assert!(!ledger.has(&name(0, 0)));
        assert!(ledger.put(&name(0, 0), "image/png", &data), "gone: again");
    }
}
