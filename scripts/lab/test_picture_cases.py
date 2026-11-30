"""The lab cases that change the right half's picture or the screens' Dark / Light (#1449): each reads
what it changes first, notes the way back for restore_guard.py before the first change, puts it back,
and drops a note only once that worked. No app, no keyboard: the app's API and the HID call are fakes.

    python -m unittest discover -s scripts/lab -p "test_*.py"
"""
import contextlib
import io
import os
import sys
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

LAB = Path(__file__).resolve().parent
sys.path.insert(0, str(LAB))
os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)

try:
    import PIL.Image  # noqa: F401  polarity_push reads captures with it
except ImportError:  # these tests read none
    sys.modules['PIL'] = types.SimpleNamespace(Image=None)

import labkit  # noqa: E402
import polarity_push  # noqa: E402
import restart_parity  # noqa: E402
import restore_guard  # noqa: E402

BACK = ({'slot': 2}, 'kept place 2')


class Folder(unittest.TestCase):
    """A temp note and a user store that isn't there; the right half's earlier picture is `self.back`."""

    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.folder = Path(d.name)
        self.note = self.folder / 'note.txt'
        self.back = BACK
        self.did = []  # what was asked of the app and the keyboard, in order
        self.noted = []  # the note's lines while the case ran
        self.refused = False  # the app's answer to the art.select that puts the picture back
        self.patch(labkit, 'lights_note', lambda pid=None: self.note)
        self.patch(labkit, 'art_put_back', lambda start, store: self.back)
        self.patch(labkit, 'REAL_STORE', self.folder / 'no-store.toml')
        self.out = io.StringIO()
        redirect = contextlib.redirect_stdout(self.out)
        redirect.__enter__()
        self.addCleanup(redirect.__exit__, None, None, None)
        case = self

        class Api:
            def call(self, method, params):
                case.did.append((method, params.get('target')))
                if case.refused and params.get('target') == BACK[0]:
                    raise RuntimeError('art.select: refused')
                return {}

        self.api = Api()
        self.check = labkit.Checks()

    def patch(self, target, name, new):
        p = mock.patch.object(target, name, new)
        p.start()
        self.addCleanup(p.stop)

    def left(self):
        """What the run's note says is not put back."""
        return self.note.read_text(encoding='utf-8').splitlines() if self.note.exists() else []

    def logged(self):
        """lab-restore.log after the guard reads this run's note."""
        self.patch(restore_guard, 'lights_note', lambda pid: str(self.note))
        with mock.patch.dict(os.environ, {'LOCALAPPDATA': str(self.folder)}):
            restore_guard.lights_left(1)
        return (self.folder / 'Foxglove' / 'lab-restore.log').read_text(encoding='utf-8')


class Words(unittest.TestCase):
    def test_a_pushed_set_reads_as_one(self):
        way = labkit.right_way_back('the pushed set again, from C:\\art\\mine.bin')
        self.assertIn('before the run it showed a pushed set from C:\\art\\mine.bin.', way)
        self.assertNotIn('\n', way)


class RestartParity(Folder):
    def setUp(self):
        super().setUp()
        self.ends = None  # what restart_parity.restart_parity raises
        self.patch(restart_parity, 'connect', lambda name, permissions: self.api)
        self.patch(restart_parity, 'device', lambda api: 'kb')
        self.patch(restart_parity, 'feed_art_row', lambda api, dev: 'ok')
        self.patch(restart_parity, 'log_lines', lambda cfg, text: [])

        def parity(app, check, name, establish, read):
            establish()
            self.noted = self.left()
            if self.ends:
                raise self.ends

        self.patch(restart_parity, 'restart_parity', parity)

    def run_case(self):
        restart_parity.pushed_set(types.SimpleNamespace(cfg=self.folder), self.check, 1)

    def test_the_way_back_is_noted_before_the_push_and_dropped_once_back(self):
        self.run_case()
        self.assertEqual(self.noted, [labkit.right_way_back(BACK[1])])
        self.assertEqual((self.did[-1], self.left()), (('art.select', BACK[0]), []))
        self.assertNotIn('FAIL', self.check.results)

    def test_an_interrupted_case_still_puts_the_picture_back(self):
        self.ends = KeyboardInterrupt()
        with self.assertRaises(KeyboardInterrupt):
            self.run_case()
        self.assertEqual((self.did[-1], self.left()), (('art.select', BACK[0]), []))

    def test_a_picture_not_put_back_stays_noted_for_the_log(self):
        self.refused = True
        self.run_case()
        way = labkit.right_way_back(BACK[1])
        self.assertIn('FAIL', self.check.results)
        self.assertIn(f'art.select: refused. {way}', self.out.getvalue())
        self.assertIn(way, self.logged())

    def test_a_picture_that_cannot_be_put_back_blocks_before_anything_changes(self):
        self.back = (None, 'an unknown picture')
        self.run_case()
        self.assertEqual(self.check.results, ['BLOCKED'])
        self.assertEqual(([d[0] for d in self.did], self.left()), (['art.status'], []))


class PolarityPush(Folder):
    def setUp(self):
        super().setUp()
        self.screens = polarity_push.LIGHT  # what the keyboard has
        self.reads = True  # D7 12 answers
        self.writes = True  # and takes a write
        self.stops_writing = False  # once the checks have changed the screens
        self.ends = None  # what the checks raise

        def polarity(value):
            self.did.append(('polarity', value))
            if not self.reads:
                raise OSError('open failed')
            if value != polarity_push.READ and self.writes:
                self.screens = value
            return self.screens, f'status 0 polarity {self.screens} right {self.screens}'

        def checks(check, api, dev):
            api.call('art.select', {'device': dev, 'target': {'file': 'fixture'}})
            polarity_push.ask_polarity(polarity_push.DARK)
            self.writes = not self.stops_writing
            self.noted = self.left()
            if self.ends:
                raise self.ends

        self.patch(polarity_push, 'polarity', polarity)
        self.patch(polarity_push, 'push_checks', checks)

    def run_case(self):
        polarity_push.push_cases(self.check, self.api, 'kb')

    def ways(self):
        return [labkit.right_way_back(BACK[1]), polarity_push.screens_way_back(polarity_push.LIGHT)]

    def test_both_are_noted_while_it_runs_and_both_go_back(self):
        self.run_case()
        self.assertEqual(self.noted, self.ways())
        self.assertEqual((self.screens, self.left()), (polarity_push.LIGHT, []))
        self.assertEqual(self.check.results, ['PASS', 'PASS'])
        self.assertIn('choose Light beside Screens', self.ways()[1])

    def test_an_interrupted_run_puts_both_back(self):
        self.ends = KeyboardInterrupt()
        with self.assertRaises(KeyboardInterrupt):
            self.run_case()
        self.assertEqual((self.screens, self.left()), (polarity_push.LIGHT, []))

    def test_screens_that_stay_changed_are_said_and_logged(self):
        self.stops_writing = True
        self.run_case()
        way = self.ways()[1]
        self.assertEqual((self.check.results, self.left()), (['PASS', 'FAIL'], [way]))
        self.assertIn(way, self.out.getvalue())
        self.assertIn(way, self.logged())

    def test_a_picture_that_stays_changed_does_not_stop_the_screens_going_back(self):
        self.refused = True
        self.run_case()
        self.assertEqual((self.screens, self.left()), (polarity_push.LIGHT, [self.ways()[0]]))
        self.assertEqual(self.check.results, ['FAIL', 'PASS'])

    def test_a_cut_short_run_that_can_put_nothing_back_has_both_in_the_log(self):
        self.stops_writing, self.refused, self.ends = True, True, KeyboardInterrupt()
        with self.assertRaises(KeyboardInterrupt):
            self.run_case()
        log = self.logged()
        for way in self.ways():
            self.assertIn(way, log)

    def test_screens_that_cannot_be_read_block_before_anything_changes(self):
        self.reads = False
        self.run_case()
        self.assertEqual(self.check.results, ['BLOCKED'])
        self.assertEqual(([d[0] for d in self.did], self.left()), (['polarity'], []))

    def test_a_picture_that_cannot_be_put_back_blocks_before_anything_changes(self):
        self.back = (None, 'an unknown picture')
        self.run_case()
        self.assertEqual(self.check.results, ['BLOCKED'])
        self.assertEqual(self.did, [('polarity', polarity_push.READ), ('art.status', None)])
        self.assertEqual(self.left(), [])


class OverlayTray(unittest.TestCase):
    """overlay_tray.py reads its command line as it loads, so its wiring is read from its source."""

    def test_the_picture_cases_run_inside_the_note_and_the_restore(self):
        text = (LAB / 'overlay_tray.py').read_text(encoding='utf-8')
        body = text[text.index('def keyboard_cases('):text.index('def right_half_cases(')]
        order = [body.index(x) for x in ('right_half_before(check, start)', 'try:', 'right_half_cases(',
                                         'finally:', 'put_right_half_back(check')]
        self.assertEqual(order, sorted(order))
        self.assertNotIn("'art.select'", body[:order[2]])
        self.assertIn("'--keep-art'", text)


if __name__ == '__main__':
    unittest.main()
