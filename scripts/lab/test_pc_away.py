"""How pc_away.py ends (#1449): the test app stopped, the user's Foxglove running again and the
underglow put back, each tried whatever became of the others, and a failed one never a PASS.

Nothing here starts a program or reaches an API or a keyboard: labkit's App runs for real over a
made-up process table, on made-up files in a temp folder.

    python -m unittest discover -s scripts/lab -p test_pc_away.py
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
import labkit  # noqa: E402
import pc_away  # noqa: E402

READING = [dict(on=False, hue=19, sat=100, brt=20, effect=0)] * 2
LIT = "PASS the underglow is as before the run"
BACK = "PASS P6: the user's Foxglove runs again"


class World:
    """The processes named foxglove: `running` is the paths they run from."""

    def __init__(self, user, lab):
        self.user, self.lab, self.running = user, lab, [user]
        self.stuck = False  # the next test app cannot be stopped

    def ps(self, script):
        said = '\n'.join(self.running)
        if 'Stop-Process' in script:
            self.running = []
        return said

    def popen(self, args, **_):
        if str(args[0]) == self.user:
            self.running.append(self.user)
            return Proc(self, None)
        if str(args[0]) == self.lab:
            self.running.append(self.lab)
            stuck, self.stuck = self.stuck, False
            return Proc(self, self.lab, stuck)
        return Proc(self, None)  # the restore guard


class Proc:
    pid = 4242

    def __init__(self, world, path, stuck=False):
        self.world, self.path, self.stuck, self.code = world, path, stuck, None

    def poll(self):
        return self.code

    def terminate(self):
        if self.stuck:
            raise PermissionError('made-up: access is denied')
        if self.path in self.world.running:
            self.world.running.remove(self.path)
        self.code = 1

    def wait(self, timeout=None):
        return self.code

    kill = terminate


class Api:
    def call(self, method, params):
        if method != 'devices.list':
            return {}
        return {'devices': [{'id': 'mouse', 'caps': ['lighting']}, {'id': 'kb', 'caps': ['lighting', 'settings']}]}

    def close(self):
        pass


class PutBack(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.dir = Path(folder.name)
        for name in ('user', 'lab'):
            (self.dir / name).mkdir()
            (self.dir / name / 'foxglove.exe').write_bytes(b'MZ made up')
        self.world = World(str(self.dir / 'user' / 'foxglove.exe'), str(self.dir / 'lab' / 'foxglove.exe'))
        self.set = []  # every lighting.set
        self.configs = 0
        self.status = ''  # what `foxglove-lab status` prints
        env = mock.patch.dict(os.environ)
        env.start()
        self.addCleanup(env.stop)
        os.environ.pop('FOXGLOVE_PIPE', None)
        for target, name, value in (
                (labkit, 'ps', self.world.ps), (labkit.subprocess, 'Popen', self.world.popen),
                (labkit.time, 'sleep', lambda s: None), (labkit, 'require_app_ok', lambda: None),
                (labkit, 'require_lab_build', lambda exe: None), (labkit, 'temp_config', self.temp_config),
                (labkit, 'connect', lambda *a: Api()), (labkit, 'set_lights', lambda api, p: self.set.append(p)),
                (labkit, 'rgb', lambda lab, env: READING), (pc_away, 'temp_config', self.temp_config),
                (pc_away, 'users_keyboard', lambda: ''), (pc_away, 'require_app_ok', lambda: None),
                (pc_away, 'require_real_keyboard', lambda: None), (pc_away, 'require_user_idle', lambda s: None),
                (pc_away, 'lab_out', lambda *a, **k: (0, self.status, '')),
                (labkit, 'lights_note', lambda pid=None: self.dir / 'lights.txt'),
                (sys, 'argv', ['pc_away.py', '--app', self.world.lab, '--lab', self.world.lab])):
            patch = mock.patch.object(target, name, value)
            patch.start()
            self.addCleanup(patch.stop)

    def temp_config(self, prefix, store=''):
        self.configs += 1
        cfg = self.dir / f'config-{self.configs}'
        cfg.mkdir()
        return cfg

    def main(self, run=None):
        """pc_away.main() with `run` in the place of its steps: (exit code, what it printed)."""
        def changed(args, check, app, cfg, hook, lights):
            lights['original'] = READING
            check('a step', True, '')
        out = io.StringIO()
        steps = mock.patch.object(pc_away, 'run', run or changed) if run is not False else contextlib.nullcontext()
        with steps, contextlib.redirect_stdout(out), contextlib.redirect_stderr(out), \
                self.assertRaises(SystemExit) as ended:
            pc_away.main()
        return ended.exception.code, out.getvalue()

    def test_a_clean_end_puts_the_lights_and_the_app_back(self):
        code, said = self.main()
        self.assertEqual(code, 0, said)
        self.assertIn(LIT, said)
        self.assertIn(BACK, said)
        self.assertEqual([(p['device'], p['on']) for p in self.set], [('kb', False)])
        self.assertEqual(self.world.running, [self.world.user])
        self.assertNotIn('FOXGLOVE_PIPE', os.environ)

    def test_a_test_app_that_cannot_be_stopped_skips_nothing(self):
        self.world.stuck = True
        code, said = self.main()
        self.assertEqual(code, 1, said)
        self.assertIn('FAIL the test app is stopped', said)
        self.assertIn(f'End the foxglove.exe from {self.world.lab} in Task Manager.', said)
        self.assertIn(LIT, said)
        self.assertIn(BACK, said)
        self.assertTrue(said.rstrip().endswith('RESULT FAIL'), said)

    def test_lights_that_are_not_put_back_are_never_a_pass(self):
        for how in (False, RuntimeError('made-up: no answer'), SystemExit(2)):
            with self.subTest(how=repr(how)):
                self.world.running = [self.world.user]
                restore = mock.Mock(return_value=how) if how is False else mock.Mock(side_effect=how)
                with mock.patch.object(pc_away, 'restore_lights', restore):
                    code, said = self.main()
                self.assertEqual(code, 1, said)
                self.assertEqual(restore.call_count, 1)
                self.assertNotIn(LIT, said)
                self.assertIn('FAIL the underglow is as before the run', said)
                self.assertIn(labkit.underglow_way_back(READING), said)
                self.assertIn(BACK, said)

    def test_a_keyboard_that_reads_otherwise_after_the_restore_fails(self):
        with mock.patch.object(labkit, 'wait', lambda *a, **k: (False, [])):
            code, said = self.main()
        self.assertEqual(code, 1, said)
        self.assertIn('lights NOT restored', said)
        self.assertIn('FAIL the underglow is as before the run', said)

    def test_an_app_that_cannot_be_started_again_says_how(self):
        real, calls = labkit.give_back, []

        def once(paths):
            calls.append(paths)
            if len(calls) == 1:
                raise OSError('made-up: cannot start')
            return real(paths)
        with mock.patch.object(labkit, 'give_back', once):
            code, said = self.main()
        self.assertEqual(code, 1, said)
        self.assertIn("FAIL the user's Foxglove is started again", said)
        self.assertIn(pc_away.START_YOURS, said)
        self.assertIn(LIT, said)  # the lights are still tried
        self.assertNotIn(BACK, said)
        self.assertIn("FAIL P6: the user's Foxglove runs again", said)

    def test_a_run_that_breaks_off_is_still_put_back_and_has_a_result(self):
        for how, code, status in ((RuntimeError('made-up: pipe closed'), 1, 'FAIL'), (SystemExit(2), 2, 'BLOCKED')):
            with self.subTest(how=repr(how)):
                self.world.running, self.set = [self.world.user], []

                def breaks(args, check, app, cfg, hook, lights):
                    lights['original'] = READING
                    check('a step', True, '')
                    raise how
                got, said = self.main(breaks)
                self.assertEqual(got, code, said)
                self.assertIn(f'{status} the run reaches its end', said)
                self.assertEqual(len(self.set), 1)
                self.assertIn(BACK, said)
                self.assertTrue(said.rstrip().endswith(f'RESULT {status}'), said)

    def real_steps(self, reading, set_lights):
        """pc_away's own run() up to turning the underglow on, which was off by choice."""
        patches = [mock.patch.object(pc_away, name, value) for name, value in (
            ('wait', lambda *a, **k: (True, [])), ('log_lines', lambda cfg, piece: []),
            ('lab_out', lambda *a, **k: (0, '', '')), ('rgb', lambda lab, env: reading),
            ('connect', lambda *a: Api()), ('set_lights', set_lights))]
        for p in patches:
            p.start()
        try:
            return self.main(False)
        finally:
            for p in patches:
                p.stop()

    def test_the_reading_is_kept_before_the_first_change(self):
        code, said = self.real_steps(READING, mock.Mock(side_effect=RuntimeError('made-up: refused')))
        self.assertEqual(code, 1, said)
        self.assertEqual([p['on'] for p in self.set], [False])  # put back although turning on failed
        self.assertIn(LIT, said)

    def test_the_reading_and_the_way_back_are_printed_before_the_first_change(self):
        said_by_then = []

        def change(api, params):
            self.assertEqual(params['device'], 'kb')
            said_by_then.append(sys.stdout.getvalue())
            raise RuntimeError('made-up: refused')
        self.real_steps(READING, change)
        self.assertEqual(len(said_by_then), 1)
        self.assertIn(f'the underglow before the run: {READING}.', said_by_then[0])
        self.assertIn('lights: if this run is cut short, nothing puts them back. ' + labkit.underglow_way_back(READING),
                      said_by_then[0])
        self.assertIn(pc_away.HELD_WAY_BACK, said_by_then[0])
        self.assertIn('half may be left lit and held by the PC', pc_away.HELD_WAY_BACK)

    def left(self):
        """What the run's note still says is not put back."""
        note = self.dir / 'lights.txt'
        return note.read_text(encoding='utf-8').splitlines() if note.exists() else []

    def test_a_clean_end_leaves_no_note(self):
        self.main()
        self.assertEqual(self.left(), [])

    def test_a_killed_run_has_the_way_back_on_record(self):
        seen = []

        def killed(args, check, app, cfg, hook, lights):
            seen.extend(self.left())
            check('a step', True, '')
        self.main(killed)
        self.assertEqual(seen, [pc_away.HELD_WAY_BACK])

    def test_a_half_left_lit_and_held_by_the_pc_fails_with_the_way_back(self):
        half = lambda lit, host: {'lit': lit, 'wanted': True, 'host': host}
        for left, right, status in ((half(True, True), half(False, False), 'FAIL'),
                                    (half(False, True), half(True, False), 'PASS'),
                                    (half(False, False), None, 'BLOCKED')):
            with self.subTest(status=status):
                self.world.running = []  # none of the user's was running: nothing takes the keyboard back
                (self.dir / 'lights.txt').unlink(missing_ok=True)
                self.status = 'RGB_SHOWN: ' + json.dumps({'left': left, 'right': right})
                code, said = self.main()
                self.assertIn(f'{status} the keyboard is not left lit and held by the PC', said)
                self.assertEqual(self.left(), [] if status == 'PASS' else [pc_away.HELD_WAY_BACK])
                self.assertEqual(code, {'PASS': 0, 'FAIL': 1, 'BLOCKED': 2}[status], said)
                if status != 'PASS':
                    self.assertIn(pc_away.HELD_WAY_BACK, said.split(f'{status} the keyboard is not left')[1])

    def test_a_missing_status_is_not_read_never_dark(self):
        self.world.running = []
        code, said = self.main()
        self.assertIn('BLOCKED the keyboard is not left lit and held by the PC: not read.', said)

    def test_who_has_the_lights_is_said_in_words(self):
        self.assertEqual(pc_away.owner_words(None), 'not read')
        self.assertEqual(pc_away.owner_words(0), "the keyboard's own effect")
        self.assertIn('USB', pc_away.owner_words(1))
        self.assertIn('9', pc_away.owner_words(9))
        for out, words, warned in (('LIGHTS_OWNER: {"owner":1,"lamp_array":true}', 'LampArray over USB (the PC)', True),
                                   ('LIGHTS_OWNER: unknown (no HELLO bit 14)', 'not read', False)):
            with self.subTest(out=out), mock.patch.object(pc_away, 'lab_out', lambda *a, **k: (0, out, '')):
                self.world.running = [self.world.user]
                with mock.patch.object(pc_away, 'wait', lambda *a, **k: (True, [])), \
                        mock.patch.object(pc_away, 'log_lines', lambda cfg, piece: []), \
                        mock.patch.object(pc_away, 'rgb', lambda lab, env: []):
                    code, said = self.main(False)
                self.assertIn(f'who has the lights now: {words}', said)
                self.assertEqual('the dark steps may fail' in said, warned, said)

    def test_lights_that_cannot_be_read_are_not_changed(self):
        change = mock.Mock()
        code, said = self.real_steps([], change)
        self.assertIn('BLOCKED PA1: the underglow is read before the run turns it on', said)
        change.assert_not_called()
        self.assertEqual(self.set, [])
        self.assertIn(BACK, said)


if __name__ == '__main__':
    unittest.main()
