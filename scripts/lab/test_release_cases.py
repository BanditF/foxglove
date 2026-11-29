"""The release gate's two app cases (#1449): release_art.py puts the right half back and takes only
answers that came through the app; release_refuses.py passes only when both writes are refused; and
each starts the build it says. Nothing here launches an app, opens a device or runs the lab tool:
the app, its API and the tool are faked.

    python -m unittest test_release_cases -v   (from scripts/lab)
"""
import contextlib
import io
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
sys.path.insert(0, str(Path(__file__).resolve().parent))

import labkit  # noqa: E402  (puts scripts/ on the path too)
import foxglove_build_mark  # noqa: E402
import release_art  # noqa: E402
import release_refuses  # noqa: E402
import restore_guard  # noqa: E402

THROUGH_APP = 'app API art.select (the app is running)'
NAMES = ('art-select-builtin', 'right-art-select-golden')


class Folder(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix='release-cases-test-')
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.out = io.StringIO()
        quiet = contextlib.redirect_stdout(self.out)
        quiet.__enter__()
        self.addCleanup(quiet.__exit__, None, None, None)

    def patch(self, target, name, new):
        p = mock.patch.object(target, name, new)
        p.start()
        self.addCleanup(p.stop)


class Art(Folder):
    def setUp(self):
        super().setUp()
        self.did = []  # what was asked of the app and the tool, in order
        self.report = self.answers()
        self.code = 0
        self.back = ({'set': 0}, 'built-in 0')
        self.refused = False  # the app's answer to art.select
        self.noted = []  # the note's lines while the suite ran
        self.note = self.folder / 'note.txt'
        self.patch(labkit, 'lights_note', lambda pid=None: self.note)
        did = self.did
        case = self

        class Api:
            def call(self, method, params):
                did.append((method, params.get('target')))
                if method == 'art.select' and case.refused:
                    raise RuntimeError('art.select: refused')
                return {}

        def connect(name, permissions):
            did.append(('connect', tuple(permissions)))
            return Api()

        def tool(command, cwd, timeout):
            did.append(('suite', command[1:4]))
            case.noted = case.left()
            if isinstance(self.report, BaseException):
                raise self.report
            if self.report is not None:
                (Path(command[-1]) / 'report.json').write_text(json.dumps(self.report), encoding='utf-8')
            return mock.Mock(returncode=self.code)

        self.patch(release_art, 'connect', connect)
        self.patch(release_art, 'keyboard', lambda api: 'kb')
        self.patch(release_art, 'art_put_back', lambda start, store: self.back)
        self.patch(release_art, 'REAL_STORE', self.folder / 'no-store.toml')
        self.patch(release_art.subprocess, 'run', tool)

    def answers(self, path=THROUGH_APP, statuses=('PASS', 'PASS')):
        return {'environment': {'art_select_path': path},
                'cases': [{'name': n, 'status': s, 'message': ''} for n, s in zip(NAMES, statuses)]}

    def left(self):
        """What the run's note says is not put back."""
        return self.note.read_text(encoding='utf-8').splitlines() if self.note.exists() else []

    def run_cases(self):
        check = labkit.Checks()
        release_art.art_cases(check, 'lab.exe', self.folder)
        return check.results

    def test_a_good_run_passes_and_puts_the_right_half_back(self):
        results = self.run_cases()
        self.assertEqual(set(results), {'PASS'}, self.out.getvalue())
        self.assertEqual(self.did, [('connect', ('devices.read', 'art.write')), ('art.status', None),
                                    ('suite', ['run', '--suite', str(release_art.SUITE)]),
                                    ('art.select', {'set': 0})])

    def test_the_suite_is_the_one_in_the_tree_with_both_cases(self):
        import tomllib
        cases = tomllib.loads(release_art.SUITE.read_text(encoding='utf-8'))['cases']
        self.assertEqual(tuple(c['name'] for c in cases), NAMES)

    def test_selects_that_went_round_the_app_fail(self):
        self.report = self.answers(path="direct D6 SELECT (the app isn't running)")
        self.assertIn('FAIL', self.run_cases())

    def test_a_case_that_failed_or_was_blocked_is_said_as_such(self):
        for status, said in (('FAIL', 'FAIL'), ('BLOCKED', 'BLOCKED'), ('SKIPPED', 'BLOCKED')):
            with self.subTest(status=status):
                self.report = self.answers(statuses=('PASS', status))
                self.code = 1 if status == 'FAIL' else 2
                results = self.run_cases()
                self.assertIn(said, results)
                self.assertEqual(results.count('PASS'), 3)  # through the app, the other case, put back

    def test_a_tool_that_ends_badly_with_every_case_passed_fails(self):
        self.code = 1
        self.assertIn('FAIL', self.run_cases())

    def test_no_report_or_a_dead_tool_fails_and_the_right_half_still_goes_back(self):
        old = self.folder / 'report.json'
        for report in (None, OSError('no tool'), {'cases': []}):
            with self.subTest(report=report):
                old.write_text(json.dumps(self.answers()), encoding='utf-8')  # an earlier run's
                self.report = report
                self.did.clear()
                self.assertIn('FAIL', self.run_cases())
                self.assertEqual(self.did[-1], ('art.select', {'set': 0}))

    def test_an_interrupted_suite_still_puts_the_right_half_back(self):
        self.report = KeyboardInterrupt()
        with self.assertRaises(KeyboardInterrupt):
            self.run_cases()
        self.assertEqual(self.did[-1], ('art.select', {'set': 0}))

    def test_a_right_half_that_cannot_be_put_back_blocks_before_anything_changes(self):
        self.back = (None, 'an unknown picture')
        self.assertEqual(self.run_cases(), ['BLOCKED'])
        self.assertEqual([d[0] for d in self.did], ['connect', 'art.status'])
        self.assertEqual(self.left(), [])

    def test_the_way_back_is_noted_while_the_suite_runs_and_dropped_once_back(self):
        way = release_art.right_way_back('built-in 0')
        self.run_cases()
        self.assertEqual((self.noted, self.left()), ([way], []))
        self.assertIn('Right half picture', way)
        self.assertIn('before the run it showed built-in 0.', way)

    def test_a_picture_that_was_not_put_back_stays_noted_and_is_said(self):
        way = release_art.right_way_back('built-in 0')
        self.refused = True
        self.assertIn('FAIL', self.run_cases())
        self.assertEqual(self.left(), [way])
        self.assertIn(f'art.select: refused. {way}', self.out.getvalue())

    def test_a_killed_run_has_the_picture_in_the_log(self):
        way = release_art.right_way_back('built-in 0')
        self.refused, self.report = True, KeyboardInterrupt()
        with self.assertRaises(KeyboardInterrupt):
            self.run_cases()
        self.patch(restore_guard, 'lights_note', lambda pid: str(self.note))
        with mock.patch.dict(os.environ, {'LOCALAPPDATA': str(self.folder)}):
            restore_guard.lights_left(1)
        log = (self.folder / 'Foxglove' / 'lab-restore.log').read_text(encoding='utf-8')
        self.assertIn(way, log)
        self.assertFalse(self.note.exists())


class Refused(RuntimeError):
    def __init__(self, code):
        super().__init__(f'error {code}')
        self.code, self.message = code, f'error {code}'


class App:
    """An app's end of the API: `granted`, and what each write answers."""

    def __init__(self, granted=('devices.read',), writes=5):
        self.granted, self.writes = list(granted), writes

    def call(self, method, params):
        if method == 'devices.list':
            return {'devices': []}
        if self.writes is None:
            return {}
        raise Refused(self.writes)


class Refusals(Folder):
    def results(self, app):
        check = labkit.Checks()
        release_refuses.refusals(check, app)
        return check.results

    def test_both_writes_refused_passes(self):
        self.assertEqual(self.results(App()), ['PASS'] * 6)

    def test_a_write_that_is_answered_or_fails_another_way_fails(self):
        for writes in (None, 3):
            with self.subTest(writes=writes):
                self.assertEqual(self.results(App(writes=writes)).count('FAIL'), 2)

    def test_a_write_permission_that_is_given_fails(self):
        for permission in ('lighting.write', 'art.write'):
            with self.subTest(permission=permission):
                self.assertEqual(self.results(App(granted=('devices.read', permission))).count('FAIL'), 1)

    def test_an_app_that_gives_nothing_fails(self):
        self.assertIn('FAIL', self.results(App(granted=())))


class Builds(Folder):
    """Which file each kind of lab app takes. Both only read it."""

    def exe(self, data):
        path = self.folder / 'foxglove.exe'
        path.write_bytes(data)
        return path

    def test_only_a_new_release_build_serves_the_release_case(self):
        labkit.require_release_build(self.exe(b'x' + foxglove_build_mark.OFF + b'x'))
        for data in (foxglove_build_mark.ON, foxglove_build_mark.ON + foxglove_build_mark.OFF, b'older'):
            with self.subTest(data=data):
                with self.assertRaises(SystemExit) as end:
                    labkit.require_release_build(self.exe(data))
                self.assertEqual(end.exception.code, 2)
        with self.assertRaises(SystemExit):
            labkit.require_release_build(self.folder / 'missing.exe')
        self.assertIn('RESULT BLOCKED', self.out.getvalue())

    def test_a_release_case_asks_for_a_release_build_before_anything_is_stopped(self):
        for release, data in ((True, foxglove_build_mark.ON), (False, foxglove_build_mark.OFF)):
            with self.subTest(release=release):
                app = labkit.App(self.exe(data), self.folder, release=release)
                with mock.patch.dict(os.environ, {'FOXGLOVE_APP_OK': '1'}), \
                        mock.patch.object(labkit, 'ps', side_effect=AssertionError('stopped an app')), \
                        self.assertRaises(SystemExit) as end:
                    app.__enter__()
                self.assertEqual(end.exception.code, 2)

    def test_a_permission_the_case_judges_itself_does_not_block_it(self):
        class Api:
            def __init__(self, name, permissions, api):
                self.granted = ['devices.read']

            def close(self):
                pass
        self.patch(labkit, 'Api', Api)
        asks = ['devices.read', 'art.write']
        self.assertEqual(labkit.connect('t', asks, may_refuse=('art.write',)).granted, ['devices.read'])
        with self.assertRaises(SystemExit):
            labkit.connect('t', asks)


if __name__ == '__main__':
    unittest.main()
