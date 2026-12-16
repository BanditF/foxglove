# MIT. Tests for scripts/feature_off_filter.py (#1831): which diffs run 'hub: build without lab switches'.
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(__file__))
import feature_off_filter as f

GATED = '#[cfg(feature = "lab-switches")]\nfn lab() {}\n'
PLAIN = 'fn plain() {}\n'


def decide(changed, new=None, base=None, full=False):
    new = new or {}
    base = base or {}
    return f.decide(changed, new.get, base.get, full)


class FeatureOffFilter(unittest.TestCase):
    def test_gated_file_runs(self):
        run, why = decide(['crates/hideout-shell/src/paths.rs'], {'crates/hideout-shell/src/paths.rs': GATED})
        self.assertTrue(run, why)

    def test_cfg_not_runs(self):
        t = '#[cfg(not(feature = "lab-switches"))]\nfn x() {}\n'
        self.assertTrue(decide(['crates/hideout/src/main.rs'], {'crates/hideout/src/main.rs': t})[0])

    def test_removing_last_cfg_runs(self):
        p = 'crates/hideout-registry/src/lab.rs'
        self.assertTrue(decide([p], {p: PLAIN}, {p: GATED})[0])

    def test_deleted_gated_file_runs(self):
        p = 'crates/hideout-supervisor/tests/lab_pipe.rs'
        self.assertTrue(decide([p], {}, {p: GATED})[0])

    def test_docs_only_skips(self):
        run, why = decide(['docs/hideout-lab.md', 'README.md', 'scripts/test_x.py'], {'docs/hideout-lab.md': 'the lab-switches feature'})
        self.assertFalse(run, why)

    def test_ungated_rust_skips(self):
        p = 'crates/hideout-shell/src/other.rs'
        self.assertFalse(decide([p], {p: PLAIN}, {p: PLAIN})[0])
        self.assertFalse(decide(['app/src/foxglove/x.rs'], {'app/src/foxglove/x.rs': PLAIN})[0])

    def test_full_gate_forces(self):
        self.assertTrue(decide(['docs/a.md'], full=True)[0])

    def test_check_ps1_itself_runs(self):
        self.assertTrue(decide(['scripts/check.ps1'])[0])
        self.assertTrue(decide(['scripts/feature_off_filter.py'])[0])
        self.assertTrue(decide(['scripts/hub-feature-off.ps1'])[0])

    def test_hub_manifest_and_lock_run(self):
        for p in ('crates/hideout-router/Cargo.toml', 'crates/hideout/Cargo.toml', 'Cargo.lock', 'Cargo.toml'):
            self.assertTrue(decide([p], {p: PLAIN})[0], p)

    def test_other_crate_manifest_without_feature_skips(self):
        p = 'crates/foxglove-link/Cargo.toml'
        self.assertFalse(decide([p], {p: '[package]\nname = "x"\n'})[0])

    def test_empty_diff_runs(self):
        self.assertTrue(decide([])[0])

    def test_every_hub_manifest_in_repo_has_the_feature(self):
        # the filter's crate list must match the crates that really have the feature
        root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
        have = set()
        for name in os.listdir(os.path.join(root, 'crates')):
            m = os.path.join(root, 'crates', name, 'Cargo.toml')
            if os.path.isfile(m) and 'lab-switches' in open(m, encoding='utf-8').read():
                have.add(name)
        self.assertEqual(have, set(f.HUB_CRATES))


if __name__ == '__main__':
    unittest.main()
