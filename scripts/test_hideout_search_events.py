"""scripts/lab/hideout_search_events.py's pure parts (#1050): the seeded safe-mode start, the folder it
accepts and puts back, the commands, the verdicts and the FOXGLOVE_APP_OK gate. Window-free: nothing is
launched, no UI Automation call is made.

    python -m unittest scripts/test_hideout_search_events.py
"""
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LAB = ROOT / 'scripts' / 'lab'
os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
sys.path.insert(0, str(LAB))
import hideout_search_events as s  # noqa: E402

GOOD = ['', 'Round 1 of 2 started. A and B are on.', '', 'Round 1 was fine. Round 2 of 2 started. A is on.']
REGION_TREE = {'role': 'Window', 'name': 'x', 'children': [{'role': 'Group', 'name': s.REGION, 'children': []}]}


def verdicts(names, tree=REGION_TREE, pressed=(f'Hyperlink:{s.FIND}', f"Button:{s.FINE}")):
    heard = {'pressed': [{'target': t} for t in pressed], 'events': [{'name': n} for n in names]}
    return {name: (ok, blocked) for name, ok, _d, blocked in s.judge(0, heard, tree)}


class Pure(unittest.TestCase):
    def test_a_good_run_passes_every_check(self):
        v = verdicts(GOOD)
        self.assertEqual(len(v), 7)
        self.assertTrue(all(ok for ok, _b in v.values()), v)

    def test_a_repeated_round_or_a_spoken_minute_line_fails(self):
        v = verdicts(GOOD + [GOOD[-1]])
        self.assertEqual(v['round 2 is announced once'], (False, False))
        self.assertEqual(v['no round text is announced twice'], (False, False))
        v = verdicts(GOOD + ['This round ends in 4 min if Hideout stays open.'])
        self.assertEqual(v['the minute line is not announced'], (False, False))

    def test_no_named_event_blocks_never_passes(self):
        v = verdicts(['', ''])
        for name in ('a live-region event arrives', 'round 1 is announced once', 'the minute line is not announced',
                     'no round text is announced twice'):
            self.assertEqual(v[name], (False, True), name)

    def test_the_region(self):
        self.assertEqual(verdicts(GOOD, tree={'role': 'Window', 'name': 'x'})['the bar is a named region'], (False, False))
        self.assertEqual(verdicts(GOOD, tree=None)['the bar is a named region'], (False, True))

    def test_a_refused_listener(self):
        self.assertEqual([(ok, b) for _n, ok, _d, b in s.judge(3, None, None)], [(False, True)])
        self.assertEqual([(ok, b) for _n, ok, _d, b in s.judge(4, None, None)], [(False, False)])

    def test_the_words_are_the_hubs(self):
        words = (ROOT / 'crates' / 'hideout-supervisor' / 'src' / 'words.rs').read_text(encoding='utf-8')
        bisect = (ROOT / 'crates' / 'hideout-supervisor' / 'src' / 'bisect.rs').read_text(encoding='utf-8')
        self.assertIn(f'FIND_CULPRIT: &str = "{s.FIND}"', words)
        for text in (s.REGION, s.FINE, s.STOP, ' started. ', ' was fine.', 'This round ends in {m} min'):
            self.assertIn(text, bisect)

    def test_the_commands(self):
        cmd = s.events_command(r'C:\lab\e.json')
        for part in ('-ProcessId {pid}', '-ProcessName hideout', "[char]0xB7", f"'Hyperlink:{s.FIND}'",
                     "'Button:It''s fine'", f'-Seconds {s.LISTEN_S}', 'exit $LASTEXITCODE'):
            self.assertIn(part, cmd)
        self.assertGreater(s.LISTEN_S * 1000 - 2 * s.GAP_MS, 60_000, 'the minute line changes while it listens')
        self.assertNotIn('-Invoke', s.tree_command(r'C:\lab\t.json'))

    def test_the_seed_is_two_recent_closes_and_an_open_run(self):
        run = s.seeded_run(10_000_000)
        self.assertEqual(len(run['unclean_ms']), 2)
        self.assertTrue(all(0 < 10_000_000 - t < 5 * 60_000 for t in run['unclean_ms']))
        self.assertIsNotNone(run['running'])
        closes = (ROOT / 'crates' / 'hideout-supervisor' / 'src' / 'closes.rs').read_text(encoding='utf-8')
        for field in (*run, *run['running']):
            self.assertIn(f'pub {field}:', closes)

    def test_the_folder_needs_three_modules_outside_local_appdata(self):
        with tempfile.TemporaryDirectory() as tmp:
            lab, local = Path(tmp) / 'lab', Path(tmp) / 'local'
            self.assertIn('0 module(s)', s.refusal(lab, str(local)))
            for i in range(3):
                (lab / 'lab-modules' / f'm{i}').mkdir(parents=True)
                (lab / 'lab-modules' / f'm{i}' / 'module.toml').write_text('', encoding='utf-8')
            self.assertIsNone(s.refusal(lab, str(local)))
            self.assertIn('LOCALAPPDATA', s.refusal(lab, tmp))

    def test_the_folders_files_are_put_back(self):
        with tempfile.TemporaryDirectory() as tmp:
            lab = Path(tmp)
            (lab / 'hideout.toml').write_bytes(b'before')
            kept = s.keep(lab)
            (lab / 'hideout.toml').write_bytes(b'safe_mode = true')
            (lab / 'run').mkdir()
            (lab / 'run' / 'bisect.json').write_bytes(b'{}')
            s.put_back(lab, kept)
            self.assertEqual((lab / 'hideout.toml').read_bytes(), b'before')
            self.assertFalse((lab / 'run' / 'bisect.json').exists())

    def test_the_case_is_blocked_without_the_apps_ok(self):
        env = {k: v for k, v in os.environ.items() if k != 'FOXGLOVE_APP_OK'}
        with tempfile.TemporaryDirectory() as tmp:
            r = subprocess.run([sys.executable, str(LAB / 'hideout_search_events.py'), '--app', sys.executable,
                                '--lab', tmp], env=env, capture_output=True, text=True, timeout=60,
                               creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn('RESULT BLOCKED', r.stdout)


if __name__ == '__main__':
    unittest.main()
