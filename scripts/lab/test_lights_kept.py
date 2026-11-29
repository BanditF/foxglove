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


if __name__ == '__main__':
    unittest.main()
