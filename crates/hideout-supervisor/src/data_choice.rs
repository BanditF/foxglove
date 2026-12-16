// SPDX-License-Identifier: MIT
//! What Remove does with an app's data (#1972, contract §7.4): the one rule that turns the
//! manifest's `[lifecycle] data` policy and the user's answer into Keep or Delete. No I/O.

use hideout_contract::module::DataPolicy;

/// What happens to the data Hideout keeps for an app when it is removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DataChoice {
    /// The data stays on this PC (the safe default).
    #[default]
    Keep,
    /// The data is deleted, after the app is stopped and its record and secrets are gone.
    Delete,
}

/// Keep or Delete, from the app's policy (`None`: unknown, the manifest could not be read) and
/// the user's `answer` (`None`: nobody was asked).
///
/// - no answer keeps, whatever the policy;
/// - `keep` never deletes, even when the user asks;
/// - `remove` and `ask` do what the user picked (`remove` is not a silent delete: only the
///   user's pick deletes);
/// - an unknown policy keeps.
pub fn resolve(policy: Option<DataPolicy>, answer: Option<DataChoice>) -> DataChoice {
    match (policy, answer) {
        (Some(DataPolicy::Remove | DataPolicy::Ask), Some(DataChoice::Delete)) => {
            DataChoice::Delete
        }
        _ => DataChoice::Keep,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POLICIES: [Option<DataPolicy>; 4] = [
        Some(DataPolicy::Keep),
        Some(DataPolicy::Remove),
        Some(DataPolicy::Ask),
        None,
    ];
    const ANSWERS: [Option<DataChoice>; 3] =
        [None, Some(DataChoice::Keep), Some(DataChoice::Delete)];

    /// Every combination, written out: only `remove`/`ask` with the user's Delete deletes.
    #[test]
    fn the_rule_table() {
        use DataChoice::{Delete as D, Keep as K};
        let table = [
            // (policy, answer, result)
            (Some(DataPolicy::Keep), None, K),
            (Some(DataPolicy::Keep), Some(K), K),
            (Some(DataPolicy::Keep), Some(D), K),
            (Some(DataPolicy::Remove), None, K),
            (Some(DataPolicy::Remove), Some(K), K),
            (Some(DataPolicy::Remove), Some(D), D),
            (Some(DataPolicy::Ask), None, K),
            (Some(DataPolicy::Ask), Some(K), K),
            (Some(DataPolicy::Ask), Some(D), D),
            (None, None, K),
            (None, Some(K), K),
            (None, Some(D), K),
        ];
        assert_eq!(table.len(), POLICIES.len() * ANSWERS.len());
        for (policy, answer, want) in table {
            assert_eq!(resolve(policy, answer), want, "{policy:?} + {answer:?}");
        }
    }

    #[test]
    fn keep_is_the_default() {
        assert_eq!(DataChoice::default(), DataChoice::Keep);
    }
}
