"""The safe deletes of clean-worktrees.ps1 (scripts/remove-tree.ps1): a folder goes only when it is
strictly under the worktrees folder, and a junction in it is removed as a link, never followed
(Windows PowerShell 5.1's Remove-Item -Recurse follows them). Scratch is in the build target, never
%TEMP%. Window-free: hidden PowerShell and cmd processes only.

    python -m unittest scripts/test_clean_worktrees.py
"""
import os
import shutil
import subprocess
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
HELPER = HERE / 'remove-tree.ps1'
BS = chr(92)
LONG = BS * 2 + '?' + BS  # the long-path prefix, no 260-character limit


def target_dir():
    return Path(os.environ.get('CARGO_TARGET_DIR') or HERE.parent / 'target')


def powershell(script):
    return subprocess.run(
        ['powershell', '-NoProfile', '-NonInteractive', '-Command', script],
        capture_output=True, text=True, timeout=120, creationflags=subprocess.CREATE_NO_WINDOW)


def junction(link, real):
    r = subprocess.run(['cmd', '/c', 'mklink', '/J', str(link), str(real)], capture_output=True,
                       text=True, creationflags=subprocess.CREATE_NO_WINDOW)
    assert r.returncode == 0, r.stdout + r.stderr


@unittest.skipUnless(sys.platform == 'win32', 'Windows PowerShell')
class SafeDeletes(unittest.TestCase):
    def setUp(self):
        self.base = target_dir() / f'test-clean-worktrees-{os.getpid()}'
        shutil.rmtree(self.base, ignore_errors=True)
        self.root = self.base / 'worktrees'
        self.root.mkdir(parents=True)
        self.addCleanup(self.drop)

    def drop(self):
        # `rd` on the long-path form: a junction left by a failed test goes as a link.
        subprocess.run(['cmd', '/c', 'rd', '/s', '/q', LONG + str(self.base)],
                       capture_output=True, creationflags=subprocess.CREATE_NO_WINDOW)
        shutil.rmtree(self.base, ignore_errors=True)

    def under(self, path, root=None):
        out = powershell(f". '{HELPER}'; Test-StrictlyUnder '{path}' '{root or self.root}'")
        self.assertEqual(out.returncode, 0, out.stderr)
        return (out.stdout.strip().splitlines() or [''])[-1] == 'True'

    def test_only_a_path_strictly_under_the_root_qualifies(self):
        self.assertTrue(self.under(self.root / 'wt'))
        self.assertTrue(self.under(self.root / 'wt' / 'target'))
        self.assertFalse(self.under(self.root))
        self.assertFalse(self.under(self.root) or self.under(str(self.root) + BS))
        self.assertFalse(self.under(self.base / 'elsewhere'))
        # A sibling that only starts with the same letters.
        self.assertFalse(self.under(str(self.root) + '-other' + BS + 'wt'))
        # `..` is resolved first: out of the root, or back into it.
        self.assertFalse(self.under(BS.join([str(self.root), 'wt', '..', '..', 'elsewhere'])))
        self.assertFalse(self.under(BS.join([str(self.root), 'wt', '..'])))
        self.assertTrue(self.under(BS.join([str(self.root), 'a', '..', 'wt'])))
        self.assertFalse(self.under('C:' + BS))
        self.assertFalse(self.under('C:' + BS + 'worktrees' + BS + 'wt', 'C:' + BS))
        self.assertFalse(self.under(''))

    def test_a_path_outside_the_root_is_refused_and_kept(self):
        outside = self.base / 'outside'
        outside.mkdir()
        (outside / 'keep.txt').write_text('x')
        out = powershell(f". '{HELPER}'; Remove-TreeNoFollow '{outside}' '{self.root}'")
        self.assertEqual((out.stdout.strip().splitlines() or [''])[-1], 'False', out.stderr)
        self.assertTrue((outside / 'keep.txt').exists())
        # The root itself, and a `..` out of it.
        for p in (self.root, BS.join([str(self.root), 'wt', '..', '..', 'outside'])):
            out = powershell(f". '{HELPER}'; Remove-TreeNoFollow '{p}' '{self.root}'")
            self.assertEqual((out.stdout.strip().splitlines() or [''])[-1], 'False', out.stderr)
        self.assertTrue((outside / 'keep.txt').exists())
        self.assertTrue(self.root.exists())

    def test_a_junction_inside_is_removed_as_a_link_and_its_target_survives(self):
        wt = self.root / 'wt'
        (wt / 'target' / 'debug').mkdir(parents=True)
        (wt / 'target' / 'debug' / 'a.o').write_text('built')
        real = self.base / 'shared-pool'
        real.mkdir()
        (real / 'canary.txt').write_text('keep me')
        (real / 'sub').mkdir()
        (real / 'sub' / 'deep.txt').write_text('keep me too')
        junction(wt / 'target' / 'pool', real)
        out = powershell(f". '{HELPER}'; Remove-TreeNoFollow '{wt}' '{self.root}'")
        self.assertEqual((out.stdout.strip().splitlines() or [''])[-1], 'True', out.stdout + out.stderr)
        self.assertFalse(wt.exists())
        self.assertEqual((real / 'canary.txt').read_text(), 'keep me')
        self.assertEqual((real / 'sub' / 'deep.txt').read_text(), 'keep me too')

    def test_the_size_count_never_enters_a_junction(self):
        wt = self.root / 'wt'
        (wt / 'target').mkdir(parents=True)
        (wt / 'target' / 'a.o').write_bytes(b'x' * 10)
        real = self.base / 'shared-pool'
        real.mkdir()
        (real / 'big.bin').write_bytes(b'y' * 5000)
        junction(wt / 'target' / 'pool', real)
        out = powershell(f". '{HELPER}'; Get-TreeBytesNoFollow '{wt / 'target'}'")
        self.assertEqual((out.stdout.strip().splitlines() or [''])[-1], '10', out.stdout + out.stderr)

    def test_the_worktree_script_uses_the_safe_helpers_and_says_retried(self):
        text = (HERE / 'clean-worktrees.ps1').read_text(encoding='utf-8')
        self.assertIn('Get-TreeBytesNoFollow $dir', text)
        self.assertNotIn('Remove-Item -LiteralPath $dir', text)
        self.assertEqual(text.count('retried next run'), 3)

    def test_a_folder_past_260_characters_goes(self):
        deep = self.root / 'wt'
        while len(str(deep)) < 320:
            deep = deep / 'a-folder-with-a-long-name'
        os.makedirs(LONG + str(deep))
        out = powershell(f". '{HELPER}'; Remove-TreeNoFollow '{self.root / 'wt'}' '{self.root}'")
        self.assertEqual((out.stdout.strip().splitlines() or [''])[-1], 'True', out.stdout + out.stderr)
        self.assertFalse((self.root / 'wt').exists())


if __name__ == '__main__':
    unittest.main()
