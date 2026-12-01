"""leases.py (#236/#250): the real script runs against a fake app, API and keyboard, so no GUI, network, hardware or files outside a temp dir. Run from scripts/lab: python -m unittest test_leases -v
"""
import contextlib
import io
import os
import sys
import tempfile
import types
import unittest
import unittest.mock as m
from pathlib import Path

os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
LAB = Path(__file__).resolve().parent
sys.path.insert(0, str(LAB))

import labkit  # noqa: E402

A, B = 'test-lab-leases-a', 'test-lab-leases-b'
BEFORE = [{'on': True, 'hue': 30, 'sat': 80, 'brt': 60, 'effect': 2}] * 2


class FakeBoard:
    def __init__(self, broken=None):
        self.broken, self.issued, self.leases = broken, [], []
        self.noted, self.restored = [], []  # the note's lines at each lease; the readings put back
        self.state, self.calls, self.closes, self.connects = [dict(h) for h in BEFORE], [], [], []

    def connect(self, name, permissions):
        self.connects.append((name, permissions))
        api = types.SimpleNamespace(name=name)
        api.call, api.close = lambda meth, params: self.call(name, meth, params), lambda: self.close(name)
        return api

    def call(self, owner, method, params):
        self.calls.append((owner, method, params))
        if method == 'devices.list':
            return {'devices': [{'id': 'mouse', 'caps': ['lighting']},
                                {'id': 'kb', 'caps': ['lighting', 'settings']}, {'id': 'screen', 'caps': ['feed']}]}
        if method == 'lighting.lease':
            note = labkit.lights_note()
            self.noted.append(note.read_text(encoding='utf-8').splitlines() if note.exists() else [])
            self.issued.append((owner, params['color']['hue'], params['priority'], 'lease-%d' % (len(self.issued) + 1)))
            self.leases.append(self.issued[-1])
            self.refresh()
            return {'lease': self.issued[-1][3]}
        if method == 'lighting.release':
            if self.broken == 'dies':
                raise RuntimeError('the app went away')
            if self.broken != 'release-ignored':
                self.leases = [l for l in self.leases if not (l[0] == owner and l[3] == params['lease'])]
                self.refresh()
            return {}
        raise AssertionError('unexpected API call ' + method)

    def close(self, owner):
        self.closes.append(owner)
        if self.broken in ('stuck', 'close-ignored'):
            return
        self.leases = [l for l in self.leases if l[0] != owner]
        self.refresh()

    def refresh(self):
        if self.broken == 'ignores':
            return
        if not self.leases:
            self.state = [dict(h) for h in BEFORE]
            return
        l = self.leases[-1] if self.broken == 'latest-wins' else max(self.leases, key=lambda l: {'low': 0, 'normal': 1, 'high': 2}[l[2]])
        self.state = [{'on': True, 'hue': l[1], 'sat': 100, 'brt': 100, 'effect': 0}] * 2


@contextlib.contextmanager
def FakeApp(exe, cfg, real_keyboard=False):
    yield types.SimpleNamespace(env={'FOXGLOVE_CONFIG_DIR': str(cfg)})


NAMES = ('A low green shows', 'B normal blue shows over A low', 'A high red shows over B normal',
         'B low yellow does not take over from red', 'A releases red: B normal blue is back',
         "B's connection closes: A low green is back", 'last lease ends: the lights are as before',
         '...and still as before 5 s later')


def run_leases(broken=None, reading=None):
    board, saved_argv, buf, clock = FakeBoard(broken), sys.argv, io.StringIO(), {'t': 1000.0}  # a fake clock: sleeping only advances it
    sys.argv = ['leases.py', '--app', sys.executable, '--lab', str(LAB / 'labkit.py')]
    code = None
    # The real %TEMP%: only a name in it.
    nobody = Path(tempfile.gettempdir()) / 'leases-test-no-settings'  # never made: the user's keymap files stay unread
    folder = tempfile.TemporaryDirectory(prefix='leases-test-')

    def restore(exe, lab, original):  # restore_lights starts an app: only that it is asked is seen here
        board.restored.append(original)
        return False
    try:
        with m.patch.object(labkit, 'App', FakeApp), m.patch.object(labkit, 'connect', board.connect), \
                m.patch.object(labkit, 'lights_note', lambda pid=None: Path(folder.name) / 'note.txt'), \
                m.patch.object(labkit, 'restore_lights', restore), \
                m.patch.object(labkit, 'REAL_CONFIG', nobody), \
                m.patch.object(labkit, 'require_real_keyboard', lambda: None), \
                m.patch.object(labkit, 'rgb', lambda lab, env: [dict(h) for h in board.state] if reading is None else reading), \
                m.patch('time.sleep', side_effect=lambda s: clock.update(t=clock['t'] + s)), \
                m.patch('time.time', side_effect=lambda: clock['t']), contextlib.redirect_stdout(buf):
            sys.modules.pop('leases', None)
            try:
                import leases  # noqa: F401
            except SystemExit as e:
                code = e.code
            except RuntimeError as e:
                code = str(e)
            note = labkit.lights_note()
            board.left = note.read_text(encoding='utf-8').splitlines() if note.exists() else []
    finally:
        sys.argv = saved_argv
        sys.modules.pop('leases', None)
        folder.cleanup()
    return board, code, buf.getvalue()


class Leases(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.board, cls.code, cls.out = run_leases()

    def test_lease_order_is_low_green_normal_blue_high_red_low_yellow(self):
        self.assertEqual([(c[0], c[1]) for c in self.board.calls], [(A, 'devices.list'), (A, 'lighting.lease'), (B, 'lighting.lease'), (A, 'lighting.lease'), (B, 'lighting.lease'), (A, 'lighting.release')])
        leases = [c[2] for c in self.board.calls if c[1] == 'lighting.lease']
        self.assertEqual(([p['color']['hue'] for p in leases], [p['priority'] for p in leases]),
                         ([120, 240, 0, 60], ['low', 'normal', 'high', 'low']))
        self.assertTrue(all(p['device'] == 'kb' and p['color']['saturation'] == 100 and p['color']['brightness'] == 100 for p in leases))
        self.assertEqual(self.board.connects, [(A, ['devices.read', 'lighting.write']), (B, ['devices.read', 'lighting.write'])])

    def test_it_gives_back_its_own_high_lease_and_closes_b_then_a(self):
        high = next(i for owner, hue, prio, i in self.board.issued if owner == A and hue == 0)
        self.assertEqual([c[2] for c in self.board.calls if c[1] == 'lighting.release'], [{'lease': high}])
        self.assertEqual(self.board.closes, [B, A])

    def test_every_readback_matches_and_the_script_says_pass(self):
        self.assertEqual(self.code, 0)
        self.assertIn('RESULT PASS', self.out)
        self.assertNotIn('FAIL', self.out)
        for n in ('A low green shows', 'B normal blue shows over A low', 'A high red shows over B normal', 'B low yellow does not take over from red', 'A releases red: B normal blue is back', "B's connection closes: A low green is back", 'last lease ends: the lights are as before', '...and still as before 5 s later'):
            self.assertIn('PASS ' + n + ':', self.out)

    def test_the_way_back_is_on_record_from_the_first_lease_until_the_lights_are_as_before(self):
        way_back = labkit.underglow_way_back(BEFORE)
        self.assertEqual(self.board.noted, [[way_back]] * 4)
        self.assertEqual((self.board.left, self.board.restored), ([], []))  # as before: nothing more to write
        self.assertIn('lights: if this run is cut short, nothing puts them back. ' + way_back, self.out)

    def test_lights_left_changed_are_put_back_and_a_failure_says_the_way_back(self):
        board, code, out = run_leases('stuck')
        self.assertEqual((code, board.restored), (1, [BEFORE]))
        self.assertIn('FAIL the underglow is as before the run: ' + labkit.underglow_way_back(BEFORE), out)
        self.assertEqual(board.left, [labkit.underglow_way_back(BEFORE)])  # kept for the guard

    def test_a_run_that_dies_still_puts_the_lights_back(self):
        board, code, out = run_leases('dies')
        self.assertEqual((code, board.restored), ('the app went away', [BEFORE]))
        self.assertIn('FAIL the underglow is as before the run: ', out)

    def test_without_a_reading_nothing_is_changed(self):
        board, code, out = run_leases(reading=[])
        self.assertEqual((code, board.issued, board.restored, board.left), (2, [], [], []))
        self.assertIn('BLOCKED the underglow is read before the run changes it: RGB_STATE []', out)

    def before(self, hue, broken=None):
        """A run on an underglow that already reads exactly as the lease of `hue`: (exit, verdicts in NAMES' order)."""
        state = [{'on': True, 'hue': hue, 'sat': 100, 'brt': 100, 'effect': 0}] * 2
        with m.patch.object(sys.modules[__name__], 'BEFORE', state):
            _, code, out = run_leases(broken)
        said = [next((v for v in ('PASS', 'FAIL', 'BLOCKED') for line in out.splitlines()
                      if line.startswith(f'{v} {name}:')), None) for name in NAMES]
        return code, said

    def test_before_blue_a_close_that_releases_nothing_fails(self):
        code, said = self.before(240, 'stuck')
        self.assertEqual((code, said[1], said[5]), (1, 'PASS', 'FAIL'))

    def test_before_red_a_board_that_ignores_priority_fails(self):
        code, said = self.before(0, 'latest-wins')
        self.assertEqual((code, said[2:5]), (1, ['PASS', 'FAIL', 'FAIL']))

    def test_before_red_a_working_board_proves_every_step_from_the_one_before(self):
        self.assertEqual(self.before(0), (0, ['PASS'] * 8))

    def test_before_green_the_first_and_last_steps_cannot_be_proven(self):
        self.assertEqual(self.before(120), (2, ['BLOCKED'] + ['PASS'] * 5 + ['BLOCKED'] * 2))

    def test_a_last_close_that_releases_nothing_is_not_passed_on_a_green_underglow(self):
        close = FakeBoard.close

        def only_b(board, owner):
            if owner == B:
                close(board, owner)
        with m.patch.object(FakeBoard, 'close', only_b):
            code, said = self.before(120)
        self.assertEqual((code, said[5:]), (2, ['PASS', 'BLOCKED', 'BLOCKED']))

    def test_before_yellow_a_board_that_ignores_leases_fails_the_yellow_line(self):
        code, said = self.before(60, 'ignores')
        self.assertEqual((code, said[3], said[6]), (1, 'FAIL', 'BLOCKED'))

    def test_red_read_but_never_proven_blocks_the_yellow_line(self):
        code, said = self.before(0, 'ignores')
        self.assertEqual((code, said[0], said[2:4]), (1, 'FAIL', ['BLOCKED', 'BLOCKED']))

    def test_a_broken_board_fails(self):
        _, code, out = run_leases('latest-wins')
        self.assertTrue(code == 1 and 'RESULT FAIL' in out and 'FAIL B low yellow does not take over from red:' in out)
        _, code, out = run_leases('release-ignored')
        self.assertTrue(code == 1 and 'RESULT FAIL' in out and 'FAIL A releases red: B normal blue is back:' in out)


if __name__ == '__main__':
    unittest.main()