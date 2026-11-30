"""A case's lights (#1449): the way back is kept until they are as before, and a put-back that
fails or is skipped says it. No app, keyboard or network: the app run that writes is faked.

    python -m unittest test_lights_kept -v   (from scripts/lab)
"""
import contextlib
import io
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
sys.path.insert(0, str(Path(__file__).resolve().parent))

import labkit  # noqa: E402

READING = [dict(on=True, hue=30, sat=80, brt=60, effect=2)] * 2
WAY = labkit.underglow_way_back(READING)
NAME = 'the underglow is as before the run'


class Lights(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix='lights-kept-test-')
        self.addCleanup(folder.cleanup)
        self.note = Path(folder.name) / 'note.txt'
        self.writes = []
        self.result = (True, READING)  # what the app run that writes reads afterwards
        for name, new in (('lights_note', lambda pid=None: self.note), ('_set_underglow', self.write)):
            p = mock.patch.object(labkit, name, new)
            p.start()
            self.addCleanup(p.stop)
        self.out = io.StringIO()
        quiet = contextlib.redirect_stdout(self.out)
        quiet.__enter__()
        self.addCleanup(quiet.__exit__, None, None, None)

    def write(self, exe, lab, original):
        self.writes.append(original)
        if isinstance(self.result, BaseException):
            raise self.result
        return self.result

    def left(self):
        return self.note.read_text(encoding='utf-8').splitlines() if self.note.exists() else []

    def test_the_way_back_is_said_and_kept_until_put_back(self):
        labkit.lights_changing(WAY)
        labkit.lights_changing(WAY)  # once in the note
        labkit.lights_changing('Set zone 1 back.')
        self.assertEqual(self.left(), [WAY, 'Set zone 1 back.'])
        self.assertIn('lights: if this run is cut short, nothing puts them back. ' + WAY, self.out.getvalue())
        labkit.lights_put_back(WAY)
        self.assertEqual(self.left(), ['Set zone 1 back.'])
        labkit.lights_put_back('Set zone 1 back.')
        self.assertFalse(self.note.exists())

    def test_the_way_back_names_each_item_and_its_earlier_value_on_one_line(self):
        self.assertIn("(on or off, colour, effect, brightness): set it back on Foxglove's Lights page.", WAY)
        self.assertIn('both halves: on, colour hue 30 saturation 80, effect Spectrum, brightness 60.', WAY)
        self.assertNotIn('cannot be set from here', WAY)
        self.assertEqual(WAY.splitlines(), [WAY])

    def test_a_right_half_that_differed_is_named_with_its_own_values(self):
        way = labkit.underglow_way_back([READING[0], dict(on=False, hue=200, sat=10, brt=15, effect=9)])
        self.assertIn('left half: on, colour hue 30 saturation 80, effect Spectrum, brightness 60; '
                      'right half: off, colour hue 200 saturation 10, effect number 9, brightness 15.', way)
        self.assertIn("the right half's own earlier values cannot be set from here", way)
        self.assertEqual(way.splitlines(), [way])

    def test_without_a_reading_the_way_back_still_names_each_item(self):
        way = labkit.underglow_way_back([])
        self.assertIn('(on or off, colour, effect, brightness)', way)
        self.assertIn('There is no earlier reading', way)

    def test_a_note_that_cannot_be_written_is_said_and_stops_nothing(self):
        with mock.patch.object(labkit, 'lights_note', lambda pid=None: self.note.parent / 'missing' / 'note.txt'):
            labkit.lights_changing(WAY)
        self.assertIn('could not be updated', self.out.getvalue())

    def test_a_restore_that_reads_back_clears_the_note(self):
        labkit.lights_changing(WAY)
        self.assertTrue(labkit.restore_lights('app', 'lab', READING))
        self.assertEqual((self.writes, self.left()), ([READING], []))

    def test_every_failure_says_the_way_back_and_keeps_the_note(self):
        for result in ((False, []), RuntimeError('permission denied'), SystemExit(2)):
            with self.subTest(result=result):
                self.result = result
                labkit.lights_changing(WAY)
                self.out.seek(0)
                self.out.truncate()
                self.assertFalse(labkit.restore_lights('app', 'lab', READING))
                said = self.out.getvalue()
                self.assertIn('lights NOT restored: ', said)
                self.assertIn(WAY, said)
                self.assertEqual(self.left(), [WAY])

    def test_an_interrupt_passes_and_the_note_stays_for_the_guard(self):
        self.result = KeyboardInterrupt()
        labkit.lights_changing(WAY)
        with self.assertRaises(KeyboardInterrupt):
            labkit.restore_lights('app', 'lab', READING)
        self.assertEqual(self.left(), [WAY])

    def test_no_reading_is_never_written_back(self):
        self.assertFalse(labkit.restore_lights('app', 'lab', []))
        self.assertEqual(self.writes, [])
        self.assertIn('no reading from before the run', self.out.getvalue())

    def test_the_put_back_is_a_check(self):
        check = labkit.Checks()
        labkit.put_lights_back(check, 'app', 'lab', READING)
        self.result = (False, [])
        labkit.put_lights_back(check, 'app', 'lab', READING)
        self.assertEqual(check.results, ['PASS', 'FAIL'])
        self.assertIn(f'FAIL {NAME}: {WAY}', self.out.getvalue())

    def kept(self, body, original=READING):
        """Runs `body(changing)` inside underglow_kept with an app that notes when it was left."""
        check, order = labkit.Checks(), []

        @contextlib.contextmanager
        def app():
            try:
                yield
            finally:
                order.append(('app left', list(self.writes)))
        with contextlib.suppress(RuntimeError):
            with labkit.underglow_kept(check, 'app', 'lab', original) as changing, app():
                body(changing)
        return check, order

    def test_a_changed_underglow_is_put_back_after_the_app_is_left(self):
        def dies(changing):
            changing()
            raise RuntimeError('a step failed')
        for body in (lambda changing: changing(), dies):
            with self.subTest(body=body):
                self.writes.clear()
                check, order = self.kept(body)
                self.assertEqual(order, [('app left', [])])
                self.assertEqual((self.writes, check.results, self.left()), ([READING], ['PASS'], []))

    def test_a_case_that_changed_nothing_writes_nothing(self):
        check, _ = self.kept(lambda changing: None)
        self.assertEqual((self.writes, check.results), ([], []))

    def test_without_a_reading_the_case_is_blocked_before_it_starts(self):
        started = []
        with self.assertRaises(SystemExit) as end:
            self.kept(lambda changing: started.append(True), original=[])
        self.assertEqual((end.exception.code, started, self.writes), (2, [], []))
        self.assertIn('BLOCKED the underglow is read before the run changes it', self.out.getvalue())


class Writes(unittest.TestCase):
    """restore_lights with the real write, on a faked app and API."""

    def restore(self, original, reads):
        """Restores `original` on a board that then reads `reads`: (restored, writes, what was said)."""
        writes = []

        class Api:
            def call(self, method, params):
                return {'devices': [{'id': 'mouse', 'caps': ['lighting']},
                                    {'id': 'kb', 'caps': ['lighting', 'settings', 'behaviors']}]}

            def close(self):
                pass

        @contextlib.contextmanager
        def app(exe, cfg, real_keyboard=False):
            yield mock.Mock(env={})

        folder = tempfile.TemporaryDirectory(prefix='lights-write-test-')
        self.addCleanup(folder.cleanup)
        note = Path(folder.name) / 'note.txt'
        out = io.StringIO()
        with mock.patch.object(labkit, 'lights_note', lambda pid=None: note), \
                mock.patch.object(labkit, 'App', app), \
                mock.patch.object(labkit, 'temp_config', lambda *a: Path(folder.name)), \
                mock.patch.object(labkit, 'connect', lambda *a: Api()), \
                mock.patch.object(labkit, 'set_lights', lambda api, p: writes.append(p)), \
                mock.patch.object(labkit, 'rgb', lambda lab, env: reads), \
                mock.patch.object(labkit, 'wait', lambda read, pred, seconds: (pred(read()), read())), \
                contextlib.redirect_stdout(out):
            labkit.lights_changing(labkit.underglow_way_back(original))
            ok = labkit.restore_lights('app', 'lab', original)
        return ok, writes, out.getvalue(), note.exists()

    def test_only_the_keyboard_with_the_underglow_is_written(self):
        ok, writes, said, noted = self.restore(READING, READING)
        self.assertEqual((ok, noted), (True, False), said)
        self.assertEqual(writes, [{'device': 'kb', 'on': True, 'effect': '2',
                                   'color': {'hue': 30, 'saturation': 80, 'brightness': 60}}])

    def test_another_brightness_or_right_half_is_not_called_restored(self):
        dimmer = dict(READING[0], brt=40)
        for original, reads in ((READING, [dimmer, dimmer]), ([READING[0], dimmer], READING)):
            with self.subTest(original=original):
                ok, _, said, noted = self.restore(original, reads)
                self.assertEqual((ok, noted), (False, True))
                self.assertIn('lights NOT restored', said)
                self.assertIn(labkit.underglow_way_back(original), said)


if __name__ == '__main__':
    unittest.main()
