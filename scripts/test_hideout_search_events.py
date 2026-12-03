"""scripts/lab/hideout_search_events.py's pure parts (#1050): the seeded safe-mode start, the folder it
accepts and puts back, the commands, the verdicts and the FOXGLOVE_APP_OK gate. Window-free: nothing is
launched, no UI Automation call is made.

    python -m unittest scripts/test_hideout_search_events.py
"""
import contextlib
import io
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
LAB = ROOT / 'scripts' / 'lab'
os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
sys.path.insert(0, str(LAB))
import hideout_search_events as s  # noqa: E402

GOOD = ['', 'Round 1 of 2 started. A and B are on.', '', 'Round 1 was fine. Round 2 of 2 started. A is on.']
LINE = 'This round ends in {} min if Hideout stays open.'
SILENT = 'the minute line is not announced'


def region_tree(minutes=4):
    """The Apps page afterwards; `minutes` None: no minute line."""
    line = [] if minutes is None else [{'role': 'Text', 'name': LINE.format(minutes)}]
    return {'role': 'Window', 'name': 'x', 'children': [{'role': 'Group', 'name': s.REGION, 'children': line}]}


REGION_TREE = region_tree()


def verdicts(names, tree=REGION_TREE, pressed=(f'Hyperlink:{s.FIND}', f"Button:{s.FINE}"), second_ms=10_000,
             event_ms=11_000):
    heard = {'seconds': s.LISTEN_S,
             'pressed': [{'target': t, 'atMs': at} for t, at in zip(pressed, (5_000, second_ms))],
             'events': [{'name': n, 'atMs': event_ms} for n in names]}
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

    def test_a_late_second_press_blocks_the_minute_line(self):
        last = s.LISTEN_S * 1000 - s.CHANGE_MS
        self.assertEqual(verdicts(GOOD, second_ms=last, event_ms=last)[SILENT], (True, False))
        self.assertEqual(verdicts(GOOD, second_ms=last + 1)[SILENT], (False, True))
        # pressed in time, but round 2 itself was announced too late (the element took long to find)
        self.assertEqual(verdicts(GOOD, event_ms=last + 1)[SILENT], (False, True))
        self.assertEqual(verdicts(GOOD, pressed=(f'Hyperlink:{s.FIND}',))[SILENT], (False, True))

    def test_a_line_not_seen_to_change_blocks(self):
        for tree in (region_tree(5), region_tree(None), region_tree(14), None):
            self.assertEqual(verdicts(GOOD, tree=tree)[SILENT], (False, True), tree)
        for minutes in (1, 4):
            self.assertEqual(verdicts(GOOD, tree=region_tree(minutes))[SILENT], (True, False))

    def test_a_spoken_minute_line_fails_even_without_the_rest(self):
        v = verdicts(GOOD + [LINE.format(4)], tree=None, second_ms=10**9)
        self.assertEqual(v[SILENT], (False, False))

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
        self.assertGreater(s.LISTEN_S * 1000 - 2 * s.GAP_MS - s.CHANGE_MS, 30_000, 'slack for slow presses')
        self.assertLessEqual(s.LISTEN_S, 300, 'uia_events -Seconds')
        self.assertGreater(s.RUN_S, s.LISTEN_S + 45 + 2 * 60 + 60, 'the hub outlives the reads and the listening')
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

    def run_main(self, exe_bytes, hub):
        """main() with the app's OK assumed and the hub a mock: nothing can start."""
        with tempfile.TemporaryDirectory() as tmp:
            lab, exe = Path(tmp) / 'lab', Path(tmp) / 'hideout.exe'
            exe.write_bytes(exe_bytes)
            for i in range(s.MIN_MODULES):
                (lab / 'lab-modules' / f'm{i}').mkdir(parents=True)
                (lab / 'lab-modules' / f'm{i}' / 'module.toml').write_text('', encoding='utf-8')
            out = io.StringIO()
            with mock.patch.object(sys, 'argv', ['x', '--app', str(exe), '--lab', str(lab)]), \
                    mock.patch.object(s, 'require_app_ok'), mock.patch.object(s, 'QuietHub', hub), \
                    mock.patch.object(s, 'on_desktop', side_effect=AssertionError('nothing is read')), \
                    mock.patch.dict(os.environ, {'LOCALAPPDATA': str(Path(tmp) / 'local')}), \
                    contextlib.redirect_stdout(out), self.assertRaises(SystemExit) as done:
                s.main()
        return done.exception.code, out.getvalue()

    def test_only_a_lab_switches_build_is_started(self):
        for data in (b'', s.hideout_build_mark.OFF):
            hub = mock.Mock()
            code, out = self.run_main(data, hub)
            self.assertEqual(code, 2, out)
            self.assertIn('not a lab-switches build', out)
            hub.assert_not_called()

    def test_a_running_hideout_blocks_and_is_left_alone(self):
        hub = mock.Mock()
        hub.return_value.do.return_value = {'ok': False}
        hub.return_value.said = ['refused: hideout.exe is already running (pid 7): stop that one yourself\n']
        hub.return_value.start.side_effect = RuntimeError('quiet-launch did not start the lab hub')
        code, out = self.run_main(s.hideout_build_mark.ON, hub)
        self.assertEqual(code, 2, out)
        self.assertIn('BLOCKED no other Hideout is running', out)
        self.assertNotIn('FAIL', out)
        self.assertNotIn('stop', out.split('BLOCKED no other Hideout is running')[1].lower())
        quiet = (LAB / 'quiet-launch.ps1').read_text(encoding='utf-8')
        self.assertIn('Refuse "$image is already running', quiet)
        self.assertIn('Say "refused: $why"', quiet)

    def test_another_launch_failure_still_fails(self):
        hub = mock.Mock()
        hub.return_value.do.return_value = {'ok': False}
        hub.return_value.said = ['refused: desktop ql-x is already in use by a live launch\n']
        hub.return_value.start.side_effect = RuntimeError('quiet-launch did not start the lab hub')
        code, out = self.run_main(s.hideout_build_mark.ON, hub)
        self.assertEqual(code, 1, out)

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
