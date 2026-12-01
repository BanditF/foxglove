"""Tests leave nothing in %TEMP% (#1540: thousands of their folders had piled up there).

Rust tests make their folders with tests/support/scratch.rs (`crate::scratch::temp_dir()`), in the
build target. Python tests use tempfile.TemporaryDirectory, or register the removal on the line(s)
right after making the folder; lab scripts use labkit.temp_folder or temp_config. This reads the
source only and catches the usual ways around that.

    python -m unittest scripts/test_temp_folders.py
"""
import re
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

RUST = re.compile(r'\benv::temp_dir\b|\buse\s+std::env::\{[^}]*\btemp_dir\b|\bGetTempPath2?[AW]?\b|\bGetTempFileName')
MARK = '// The real %TEMP%:'  # why a test names the real folder, in the 3 lines above or on the line
# Uses outside tests, by file and count.
RUST_PRODUCT = {
    'app/src/foxglove/firmware_update.rs': 1,   # the flash lock
    'app/src/foxglove/overlay_profile.rs': 1,   # an .ini it removes itself
    'app/src/foxglove/plugin_install.rs': 1,    # cfg(not(test)): unpacking a plugin
    'crates/foxglove-lab/src/changes.rs': 1,    # where the lab's guard keeps its notes
    'crates/foxglove-lab/src/injections.rs': 1,  # fallback without LOCALAPPDATA
    'crates/hideout/src/discover.rs': 1,        # cfg(not(test)): staging an install
}

PYTHON = re.compile(r'\b(?:mkdtemp|mkstemp|mktemp)\(|\bNamedTemporaryFile\([^\n]*\bdelete\s*=\s*False')
PYTHON_HELPERS = {'scripts/lab/labkit.py': 1}  # temp_folder, which removes at exit


def rust_sites(text):
    """Line numbers that name the real %TEMP% with no reason given."""
    lines = text.split('\n')
    # Comment lines are blanked, so a mention in prose is not a use.
    code = '\n'.join('' if line.lstrip().startswith('//') else line for line in lines)
    found = []
    for m in RUST.finditer(code):
        at = code.count('\n', 0, m.start())
        if not any(MARK in line for line in lines[max(0, at - 3):at + 1]):
            found.append(at + 1)
    return found


def python_sites(text):
    """Line numbers that make a temp file or folder with no removal next to it."""
    lines = text.split('\n')
    found = []
    for at, line in enumerate(lines):
        if line.lstrip().startswith('#') or not PYTHON.search(line):
            continue
        inside = re.search(r'\bdir\s*=', line)  # in a folder the caller names and removes
        cleaned = any(re.search(r'\badd(?:Class|Module)?Cleanup\(', near) for near in lines[at:at + 4])
        if not inside and not cleaned:
            found.append(at + 1)
    return found


def sources(pattern):
    out = subprocess.run(['git', 'ls-files', '-z', '--cached', '--others', '--exclude-standard', '--', pattern],
                         cwd=ROOT, check=True, capture_output=True, timeout=60).stdout
    for name in filter(None, out.decode('utf-8').split('\0')):
        path = ROOT / name
        if path.is_file() and path != Path(__file__).resolve():
            yield name, path.read_text(encoding='utf-8', errors='replace')


class TempFolders(unittest.TestCase):
    def check(self, pattern, scan, allowed, advice):
        found = {name: sites for name, text in sources(pattern) if (sites := scan(text))}
        wrong = {name: sites for name, sites in found.items() if len(sites) != allowed.get(name, 0)}
        self.assertEqual(wrong, {}, f'{advice} (file: lines)')
        self.assertEqual(sorted(set(allowed) - set(found)), [], 'listed here but no longer using it')

    def test_rust(self):
        self.check('*.rs', rust_sites, RUST_PRODUCT,
                   f'a test uses crate::scratch::temp_dir(); one that only looks at the real folder says why: {MARK}')

    def test_python(self):
        self.check('*.py', python_sites, PYTHON_HELPERS,
                   'use TemporaryDirectory, addCleanup right after, or labkit.temp_folder')


class Scans(unittest.TestCase):
    def test_rust_uses_are_found(self):
        for use in ('let d = std::env::temp_dir();', 'let d = env::temp_dir().join("x");',
                    '.unwrap_or_else(std::env::temp_dir)', 'use std::env::{\n    args, temp_dir,\n};',
                    'unsafe { GetTempPath2W(Some(&mut buf)) };'):
            self.assertTrue(rust_sites(use), use)

    def test_rust_scratch_comments_and_marked_sites_pass(self):
        for fine in ('let d = crate::scratch::temp_dir();', '/// in place of `std::env::temp_dir()`',
                     f'{MARK} only read.\nlet d = std::env::temp_dir();'):
            self.assertEqual(rust_sites(fine), [], fine)

    def test_python_uses_are_found(self):
        for use in ('d = tempfile.mkdtemp()', 'p = mktemp(suffix=".x")',
                    'f = tempfile.NamedTemporaryFile("w", delete=False)'):
            self.assertEqual(python_sites(use), [1], use)

    def test_python_removed_ones_pass(self):
        for fine in ('d = mkdtemp()\nself.addCleanup(shutil.rmtree, d)', 'd = mkdtemp(dir=TMP.name)',
                     'with tempfile.TemporaryDirectory() as d:\n    pass', 'f = tempfile.NamedTemporaryFile("w")'):
            self.assertEqual(python_sites(fine), [], fine)


if __name__ == '__main__':
    unittest.main()
