"""How pc_away.py ends (#1449): the test app stopped, the user's Foxglove running again and the
underglow put back, each tried whatever became of the others, and a failed one never a PASS.

Also its verdicts: BLOCKED, not PASS or FAIL, where the run cannot test.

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
import time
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
                self.assertEqual('dark steps that see no dark are BLOCKED' in said, warned, said)

    def test_lights_that_cannot_be_read_are_not_changed(self):
        change = mock.Mock()
        code, said = self.real_steps([], change)
        self.assertIn('BLOCKED PA1: the underglow is read before the run turns it on', said)
        change.assert_not_called()
        self.assertEqual(self.set, [])
        self.assertIn(BACK, said)


class Clock:
    """Stands in for pc_away's `time`: only sleeping and reading it move it."""

    def __init__(self):
        self.now = 1000.0

    def time(self):
        self.now += 0.001
        return self.now

    def sleep(self, seconds):
        self.now += seconds

    def time_ns(self):
        return int(self.time() * 1e9)


def own_effect(hook, since, relit):
    """A healthy keyboard on its own effect: dark at display off, and once the hold ended."""
    return hook != 'display off' if since is None else since < 600


class Steps(unittest.TestCase):
    """pc_away's own run() over a made-up keyboard, rgb-watch and pc-state: rgb-watch says a
    baseline and then changes only, and the hold ends 600 s after the quit."""

    setUp, temp_config, main = PutBack.setUp, PutBack.temp_config, PutBack.main

    def steps(self, owner, lit, answers=10_000, right=None, usb=False, failed=(), reread=True):
        """`lit(hook text, seconds since the quit or None, after P3)`: whether both halves are
        lit then. `owner`: the lights owner, or `owner(since)`. `answers`: seconds after the quit
        from which nothing is read any more. `right`: as `lit`, for a right half that differs
        (None from it: not read). `usb`: the right half is on USB. `failed`: the pc-state reads
        (counted from 1 after the quit) that fail. `reread` False: the owner is read once, then
        not again until the quit."""
        clock, quit_at, after_p3 = Clock(), [], []
        owned = owner if callable(owner) else lambda since: owner
        run_cfg = self.dir / f'config-{self.configs + 1}'
        owner_reads, state_reads = [], []

        def since():
            if self.world.lab in self.world.running:
                return None
            quit_at[:] = quit_at or [clock.now]
            return clock.now - quit_at[0]

        def halves():
            hook = (run_cfg.parent / 'away.txt').read_text(encoding='utf-8').strip()
            at = (hook, since(), bool(after_p3))

            def half(now):
                return None if now is None else {'lit': now, 'wanted': True, 'host': False}
            return {'left': half(lit(*at)), 'right': half((right or lit)(*at))}

        def gone():
            return (since() or 0) >= answers

        class Watch:
            def __init__(_, lab, env, seconds):
                end = clock.now + seconds
                _.proc = mock.Mock(poll=lambda: 0 if clock.now >= end else None)
                _.log, _.stopped = [] if gone() else [(clock.time(), {'baseline': halves()})], False

            @property
            def events(_):
                if not (_.stopped or gone()) and halves() != pc_away.state_of(_.log[-1][1]):
                    _.log.append((clock.time(), {'rgb_state': halves()}))
                return _.log

            def started(_, seconds=20):
                return bool(_.log)

            def stop(_):
                _.events
                _.stopped = True
                return ''

        def status(*argv, **k):
            if 'usb' in argv:
                where = 'right on USB power with peripheral firmware' if usb else 'right is not on USB (on battery)'
                return 0, f'left: Ok: running\nright: Info: {where}', ''
            if gone():
                return 1, '', 'made-up: no answer'
            return 0, '\n'.join(('RGB_SHOWN: ' + json.dumps(halves()), 'PC_STATE: {"held": true, "reason": 0}',
                                 'LIGHTS_OWNER: ' + json.dumps({'owner': told(since())}))), ''

        def told(at):
            owner_reads.append(at)
            return owned(at) if reread or at is not None or len(owner_reads) == 1 else None

        def read(lab, env):
            if gone():
                return 1, {'error': 'made-up: no answer'}
            ended = (since() or 0) >= 600
            if since() is not None:
                state_reads.append(since())
                if len(state_reads) in failed:
                    return 1, {'error': 'made-up: no answer'}
            return 0, {'state': 'Awake', 'held': not ended, 'reason': 4 if ended else 0}

        def once(read, pred, seconds, poll=0.5):
            value = read()
            return pred(value), value

        def right_moves(check, lab, env):
            after_p3.append(True)
            check("P3: the right's picture moves", True, '')
        with mock.patch.multiple(
                pc_away, Watch=Watch, wait=once, pc_state=read, lab_out=status, time=clock,
                user_idle=lambda: (9999.0, ''), right_moves=right_moves,
                log_lines=lambda cfg, piece: ['made up'] if piece == pc_away.CONNECT_LINE else []):
            return self.main(False)[1]

    def assert_lines(self, said, wanted):
        for status, start in wanted:
            lines = [l for l in said.splitlines() if l.split(' ', 1)[-1].startswith(start)]
            self.assertEqual([l.split(' ', 1)[0] for l in lines], [status], f'{start}\n{said}')

    P2, P3, LOCK = 'P2 (display off): both halves dark', 'P3 (display on): both halves lit', 'lock alone'
    P4, HOLD, DARK = 'P4: the lease', 'P5: the hold has ended', 'P5: both halves dark'

    def verdicts(self, said, *statuses):
        self.assert_lines(said, zip(statuses, (self.P2, self.P3, self.LOCK, self.P4, self.HOLD, self.DARK)))

    def test_a_lamp_array_keyboard_that_stays_lit_is_blocked_not_failed(self):
        said = self.steps(1, lambda hook, since, p3: True)
        self.verdicts(said, 'BLOCKED', 'BLOCKED', 'BLOCKED', 'BLOCKED', 'PASS', 'BLOCKED')
        self.assert_lines(said, (('BLOCKED', "P3: the right's picture moves"),))
        self.assertIn(pc_away.HAND_BACK, said)

    def test_a_lamp_array_that_draws_black_then_lit_proves_nothing(self):
        for owner in (1, 2):
            with self.subTest(owner=owner):
                self.world.running = [self.world.user]
                self.verdicts(self.steps(owner, own_effect), 'BLOCKED', 'BLOCKED', 'BLOCKED', 'BLOCKED', 'PASS',
                              'BLOCKED')

    def test_the_keyboards_own_effect_is_judged(self):
        said = self.steps(0, own_effect)
        self.verdicts(said, 'PASS', 'PASS', 'PASS', 'PASS', 'PASS', 'PASS')
        self.assert_lines(said, (('PASS', "P3: the right's picture moves"),))

    def test_the_keyboards_own_effect_that_stays_lit_fails(self):
        self.verdicts(self.steps(0, lambda hook, since, p3: True),
                      'FAIL', 'BLOCKED', 'BLOCKED', 'PASS', 'PASS', 'FAIL')

    def test_a_keyboard_stuck_dark_fails(self):
        said = self.steps(0, lambda hook, since, p3: False)
        self.verdicts(said, 'BLOCKED', 'FAIL', 'FAIL', 'FAIL', 'PASS', 'BLOCKED')

    def test_halves_dark_again_before_the_lock_fail_it(self):
        said = self.steps(0, lambda hook, since, p3: own_effect(hook, since, p3) and not (p3 and since is None))
        self.assert_lines(said, (('PASS', self.P2), ('PASS', self.P3), ('FAIL', self.LOCK)))

    def test_dark_after_the_quit_must_come_with_the_end_of_the_hold_and_stay(self):
        for name, dark, p4 in (('early, then lit', lambda t: 5 <= t < 20, 'FAIL'),
                               ('early and for good', lambda t: t >= 5, 'FAIL'),
                               ('a blink while held', lambda t: 300 <= t < 302 or t >= 600, 'FAIL'),
                               ('a blink at the end', lambda t: 600 <= t < 610, 'PASS')):
            with self.subTest(name):
                self.world.running = [self.world.user]
                said = self.steps(0, lambda hook, since, p3: own_effect(hook, since, p3) if since is None
                                  else not dark(since))
                self.assert_lines(said, ((p4, self.P4), ('PASS', self.HOLD), ('FAIL', self.DARK)))

    def test_a_keyboard_already_dark_at_the_quit_proves_nothing(self):
        said = self.steps(0, lambda hook, since, p3: False if since is not None or 'unlocked' in hook
                          else own_effect(hook, since, p3))
        self.assert_lines(said, (('FAIL', self.P4), ('BLOCKED', self.DARK)))

    def test_a_keyboard_that_stops_answering_fails_and_says_so(self):
        said = self.steps(0, own_effect, answers=200)
        self.assert_lines(said, (('PASS', self.P4), ('FAIL', self.HOLD), ('FAIL', self.DARK)))
        self.assertEqual(said.count(pc_away.NO_ANSWER), 2, said)

    def test_a_right_half_on_battery_is_not_failed_for_going_dark_while_held(self):
        def right(hook, since, p3):  # dark 20 s after the quit, long before the left's hold ends
            return own_effect(hook, since, p3) if since is None else since < 20
        for usb, p4, dark in ((False, 'BLOCKED', 'BLOCKED'), (True, 'FAIL', 'FAIL')):
            with self.subTest(usb=usb):
                self.world.running = [self.world.user]
                said = self.steps(0, own_effect, right=right, usb=usb)
                self.assert_lines(said, ((p4, self.P4), ('PASS', self.HOLD), (dark, self.DARK)))
                self.assertEqual(pc_away.RIGHT_BATTERY in said, not usb, said)
        # The right on battery hides no dark of the left's while held.
        self.world.running = [self.world.user]
        said = self.steps(0, lambda hook, since, p3: own_effect(hook, since, p3) if since is None else since < 500,
                          right=right)
        self.assert_lines(said, (('FAIL', self.P4), ('FAIL', self.DARK)))

    def test_a_right_half_on_battery_dark_before_the_lock(self):
        def right(hook, since, p3):
            return own_effect(hook, since, p3) and not (p3 and since is None)
        for usb, lock in ((False, 'BLOCKED'), (True, 'FAIL')):
            with self.subTest(usb=usb):
                self.world.running = [self.world.user]
                self.assert_lines(self.steps(0, own_effect, right=right, usb=usb), ((lock, self.LOCK),))

    def test_a_failed_pc_state_read_drops_no_dark(self):
        # A blink, then the read after it fails; the next finds the hold still on (100) or ended (500).
        for at, failed in ((100, (1,)), (500, (5,))):
            def lit(hook, since, p3):
                return own_effect(hook, since, p3) if since is None else not (at <= since < at + 2 or since >= 600)
            with self.subTest(at=at):
                self.world.running = [self.world.user]
                said = self.steps(0, lit, failed=failed)
                self.assertIn('held None', said)
                self.assert_lines(said, (('FAIL', self.P4), ('FAIL', self.DARK)))
        # A failed read with no dark before it costs nothing.
        self.world.running = [self.world.user]
        self.assert_lines(self.steps(0, own_effect, failed=(2,)), (('PASS', self.P4), ('PASS', self.DARK)))

    def test_an_owner_not_read_again_is_never_a_pass(self):
        said = self.steps(0, own_effect, reread=False)
        self.assert_lines(said, (('BLOCKED', self.P2), ('BLOCKED', self.P3), ('BLOCKED', self.LOCK)))

    def test_an_unread_right_half_is_named(self):
        said = self.steps(0, own_effect, right=lambda hook, since, p3: own_effect(hook, since, p3) if since is None
                          else None)
        self.assert_lines(said, (('FAIL', self.DARK),))
        self.assertIn(pc_away.NO_RIGHT, said)
        self.assertNotIn(pc_away.NO_ANSWER, said)

    def test_the_host_link_long_after_the_quit_fails(self):
        said = self.steps(lambda since: 0 if since is None or since < 600 else 3,
                          lambda hook, since, p3: True if since is not None else own_effect(hook, since, p3))
        self.assert_lines(said, (('PASS', self.P4), ('FAIL', self.DARK)))
        self.assertIn('time out after 30 s', said)


class Verdicts(unittest.TestCase):
    """(ok, detail, blocked) from what was read; no hardware."""

    PASS, FAIL, BLOCKED = (True, False), (False, False), (False, True)

    def said(self, verdict):
        return verdict[0], verdict[2]

    def test_dark_at_display_off(self):
        for ok, was_dark, seen, owners, want in (
                (True, False, True, (0, 0), self.PASS), (True, False, True, (0, None), self.BLOCKED),
                (True, False, True, (1, 1), self.BLOCKED), (True, False, True, (0, 2), self.BLOCKED),
                (True, False, True, (1, None), self.BLOCKED), (True, False, True, (1, 0), self.PASS),
                (True, False, True, (None, None), self.BLOCKED),
                (False, False, False, (0, 0), self.FAIL), (False, False, False, (3, 3), self.FAIL),
                (False, False, False, (None, None), self.FAIL), (False, False, False, (1, 0), self.FAIL),
                (False, False, False, (1, 1), self.BLOCKED), (False, False, False, (0, 2), self.BLOCKED),
                (False, False, False, (1, None), self.BLOCKED), (False, False, True, (1, 1), self.FAIL),
                (True, True, True, (0, 0), self.BLOCKED), (False, True, False, (0, 0), self.BLOCKED)):
            with self.subTest(ok=ok, was_dark=was_dark, seen=seen, owners=owners):
                self.assertEqual(self.said(pc_away.dark_verdict(ok, 'd', was_dark, seen, owners)), want)
        self.assertIn(pc_away.HAND_BACK, pc_away.dark_verdict(False, 'd', False, False, (2,))[1])

    def test_lit_again(self):
        for ok, went_dark, dark_end, owner, want in (
                (True, True, False, 0, self.PASS), (True, False, False, 0, self.BLOCKED),
                (False, True, False, 0, self.FAIL), (True, True, True, 0, self.FAIL),
                (False, False, True, 0, self.FAIL), (False, False, True, 3, self.FAIL),
                (False, False, True, None, self.FAIL), (False, False, True, 1, self.BLOCKED),
                (True, True, False, 2, self.BLOCKED), (True, True, False, None, self.BLOCKED)):
            with self.subTest(ok=ok, went_dark=went_dark, dark_end=dark_end, owner=owner):
                got = pc_away.lit_verdict(ok, 'd', went_dark, dark_end, (owner, owner))
                self.assertEqual(self.said(got), want)
        self.assertEqual(self.said(pc_away.lit_verdict(True, 'd', True, False, (0, None))), self.BLOCKED)

    def test_lock_alone(self):
        for told, dark_at, went_dark, watched, lit_before, owner, want in (
                ([], None, True, True, True, 0, self.PASS), ([], None, False, True, True, 0, self.BLOCKED),
                ([], None, True, False, False, 0, self.BLOCKED), (['told'], None, False, True, True, 1, self.FAIL),
                ([], 5.0, True, True, True, 0, self.FAIL), ([], None, True, True, False, 0, self.FAIL),
                ([], None, False, True, False, 0, self.FAIL), ([], None, True, True, True, 1, self.BLOCKED),
                ([], 5.0, True, True, True, 2, self.BLOCKED), ([], None, True, True, True, None, self.BLOCKED)):
            with self.subTest(told=told, dark_at=dark_at, lit_before=lit_before, owner=owner):
                got = pc_away.lock_verdict(told, dark_at, went_dark, watched, lit_before, (owner, owner))
                self.assertEqual(self.said(got), want)
        self.assertEqual(self.said(pc_away.lock_verdict([], None, True, True, True, (0, None))), self.BLOCKED)

    def test_the_hold_ends_whatever_the_halves_show(self):
        held, idle = (30, True, 0, 'lease'), (602, False, 4, 'idle')
        for reads, touched, want in (
                ([held, idle], False, self.PASS), ([idle], True, self.PASS), ([held], False, self.FAIL),
                ([held], True, self.BLOCKED), ([held, (700, None, None, None)], True, self.FAIL),
                ([], False, self.FAIL)):
            with self.subTest(reads=reads, touched=touched):
                self.assertEqual(self.said(pc_away.hold_verdict(reads, touched)), want)

    def test_lit_while_held(self):
        first = [(120, True, 0, 'lease')]
        two, right = {'left', 'right'}, {'right'}
        for reads, held, want in (
                (first, [(0, (), True)], self.PASS), (first, [(0, two, False)], self.FAIL),
                (first, [(0, two, False), (1, (), True)], self.FAIL),
                (first, [(1, two, False)], self.BLOCKED), (first, [(1, (), True)], self.BLOCKED),
                (first, [(None, (), True)], self.BLOCKED), (first, [(0, (), False)], self.FAIL),
                (first, [(0, (), True), (0, (), None)], self.BLOCKED),
                (first, [(0, two, None)], self.FAIL), (first, [(0, right, False)], self.BLOCKED),
                (first, [(0, {'left'}, False)], self.FAIL),
                (first, [(0, right, False), (0, {'left'}, False)], self.FAIL),
                ([(120, False, 4, 'idle')], [], self.FAIL), ([(120, None, None, None)], [], self.FAIL),
                ([], [], self.FAIL)):
            with self.subTest(reads=reads, held=held):
                self.assertEqual(self.said(pc_away.held_lit_verdict(reads, held, False)), want)

    def test_dark_after_the_quit(self):
        both, lit = ['left', 'right'], (True, 'd', False)
        for owner, dark, ended, held, was_dark, touched, after, want in (
                (0, both, True, lit, False, False, 630, self.PASS), (0, [], True, lit, False, False, 700, self.FAIL),
                (0, ['left'], True, lit, False, False, 700, self.FAIL),
                (0, [], True, lit, False, True, 700, self.BLOCKED), (0, [], True, lit, True, False, 700, self.FAIL),
                (0, both, True, lit, True, False, 630, self.BLOCKED),
                (0, both, True, (False, 'early', False), False, False, 630, self.FAIL),
                (0, both, False, lit, False, False, 700, self.FAIL), (0, None, True, lit, False, True, 700, self.FAIL),
                (1, [], True, lit, False, False, 700, self.BLOCKED),
                (2, both, True, lit, False, False, 630, self.BLOCKED),
                (3, [], True, lit, False, False, 700, self.FAIL), (3, both, True, lit, False, False, 630, self.FAIL),
                (3, [], False, lit, False, False, 10, self.BLOCKED),
                (None, both, True, lit, False, False, 630, self.BLOCKED),
                (None, [], True, lit, False, False, 700, self.FAIL)):
            with self.subTest(owner=owner, dark=dark, ended=ended, was_dark=was_dark, after=after):
                got = pc_away.quit_dark_verdict(owner, dark, ended, held, was_dark, touched, after)
                self.assertEqual(self.said(got), want)


if __name__ == '__main__':
    unittest.main()
