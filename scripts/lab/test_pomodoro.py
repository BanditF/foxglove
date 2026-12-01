"""Pure helpers of scripts/lab/pomodoro.py: remaining() (focus.remaining to seconds) and frames()
(distinct panel frames in a window). Nothing here launches the app or touches the board.

pomodoro.py runs its argparse, its temp config and the whole board check at import time, so the
helpers are taken from its source via AST, as test_api_tools.py does for api_tools.py.

    python -m unittest test_pomodoro -v   # from scripts/lab/
"""
import ast
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

SRC = Path(__file__).resolve().with_name('pomodoro.py')


def _load(name, **g):
    """The real code of `name` from pomodoro.py, exec'd with `g` standing in for its module state."""
    tree = ast.parse(SRC.read_text(encoding='utf-8'))
    for node in ast.walk(tree):
        if isinstance(node, ast.FunctionDef) and node.name == name:
            module = ast.Module(body=[node], type_ignores=[])
            ast.fix_missing_locations(module)
            ns = dict(g)
            exec(compile(module, str(SRC), 'exec'), ns)  # noqa: S102
            return ns[name]
    raise LookupError(f'{name}: not found in pomodoro.py')


def _boom():
    raise AssertionError('facts() ran: the CLI must not be called when the facts are given')


class _Clock:
    """A deterministic stand-in for the `time` module: sleep() advances the clock instead of waiting."""

    def __init__(self, on_sleep=None):
        self.now, self.on_sleep = 0.0, on_sleep

    def time(self):
        return self.now

    def sleep(self, seconds):
        self.now += seconds
        if self.on_sleep:
            self.on_sleep(self.now)


REMAINING = _load('remaining', facts=_boom)


class Remaining(unittest.TestCase):
    def test_a_numeric_fact_is_the_seconds_as_int(self):
        self.assertEqual(REMAINING({'focus.remaining': '1500'}), 1500)
        self.assertIsInstance(REMAINING({'focus.remaining': '30'}), int)

    def test_a_clock_string_is_not_seconds(self):
        self.assertIsNone(REMAINING({'focus.remaining': '25:00'}))

    def test_facts_without_a_numeric_remaining_are_none(self):
        self.assertIsNone(REMAINING({'focus.state': 'focus', 'focus.paused': 'false'}))
        self.assertIsNone(REMAINING({'focus.remaining': ''}))

    def test_no_facts_means_reading_them(self):
        # f is absent or falsy: remaining() falls back to facts() (the CLI), which must not run here.
        for f in (None, {}):
            with self.assertRaises(AssertionError):
                REMAINING(f)


class Frames(unittest.TestCase):
    def dump(self, directory, data):
        path = Path(directory) / 'panel.pbm'
        path.write_bytes(data)
        return path

    def test_a_missing_dump_is_no_frames(self):
        # The real %TEMP%: only a name in it, for a file that is not there.
        missing = Path(tempfile.gettempdir()) / 'no-such-pomodoro-dump.pbm'
        frames = _load('frames', time=_Clock(), dump=missing)
        self.assertEqual(frames(2.0), 0)

    def test_a_stable_dump_counts_as_one_frame(self):
        with tempfile.TemporaryDirectory() as d:
            frames = _load('frames', time=_Clock(), dump=self.dump(d, b'P4\n8 2\n\xff\xff'))
            self.assertEqual(frames(1.0), 1)

    def test_each_distinct_dump_counts_once(self):
        with tempfile.TemporaryDirectory() as d:
            dump = self.dump(d, b'P4\n8 2\n\x00\x00')
            clock = _Clock(on_sleep=lambda t: dump.write_bytes(b'P4\n8 2\n\xff\xff') if t >= 0.5 else None)
            self.assertEqual(_load('frames', time=clock, dump=dump)(1.0), 2)

    def test_a_zero_window_reads_nothing(self):
        reads = []
        with tempfile.TemporaryDirectory() as d:
            dump = self.dump(d, b'P4\n8 2\n\xff\xff')

            class ReadingDump:
                def read_bytes(self):
                    reads.append(True)
                    return dump.read_bytes()

            self.assertEqual(_load('frames', time=_Clock(), dump=ReadingDump())(0.0), 0)
        self.assertEqual(reads, [])


class KeyCheck(unittest.TestCase):
    """A timer key passes only when the timer did what the key does (#1564)."""

    def run_key(self, readings, sent=True):
        said, tapped = [], []
        readings = iter(readings)

        def check(name, ok, detail='', blocked=False):
            said.append('BLOCKED' if blocked else 'PASS' if ok else 'FAIL')
            return ok and not blocked

        def wait(read, want, seconds):
            f = read()
            return want(f), f
        key = _load('key_check', check=check, wait=wait)
        ok = key('F13', lambda u: tapped.append(u) or sent, 0x70068, lambda: next(readings),
                 lambda f: f == 'paused')
        return ok, said, tapped

    def test_the_timer_changed(self):
        self.assertEqual(self.run_key(['running', 'paused']), (True, ['PASS'], [0x70068]))

    def test_an_accepted_tap_that_changed_nothing_fails(self):
        self.assertEqual(self.run_key(['running', 'running'])[:2], (False, ['FAIL']))

    def test_a_tap_the_keyboard_refused_fails(self):
        self.assertEqual(self.run_key(['running', 'paused'], sent=False)[:2], (False, ['FAIL']))

    def test_an_end_state_that_was_already_there_is_blocked_without_a_tap(self):
        self.assertEqual(self.run_key(['paused']), (False, ['BLOCKED'], []))


class UnreadableTimer(unittest.TestCase):
    def test_a_timer_that_cannot_be_read_before_the_key_is_blocked_without_a_tap(self):
        said, tapped = [], []

        def check(name, ok, detail='', blocked=False):
            said.append(blocked)
            return ok and not blocked
        key = _load('key_check', check=check, wait=None)
        self.assertFalse(key('F13', tapped.append, 1, dict, lambda f: False, lambda f: 'focus.paused' in f))
        self.assertEqual((said, tapped), ([True], []))


class CrashChecks(unittest.TestCase):
    """Nothing after the crash passes unless the plugin crashed and came back."""

    def run_crash(self, *pid_readings, timer_readings=(1400, 1398, 1397), paused='false'):
        said, killed = [], []
        readings = iter(pid_readings)
        process = []

        def pids():
            process[:] = [next(readings, process[0] if process else [])]
            return process[0]

        def check(name, ok, detail='', blocked=False):
            said.append(('BLOCKED' if blocked else 'PASS' if ok else 'FAIL', str(detail)))
            return ok and not blocked

        timer = iter(timer_readings)
        last = []

        def facts():
            last[:] = [next(timer, last[0] if last else None)]
            return {} if last[0] is None else {'focus.remaining': last[0], 'focus.paused': paused}

        def poll(read, want, seconds):
            v = read()
            for _ in range(3):
                if want(v):
                    break
                v = read()
            return want(v), v

        clock = _Clock()
        crash = _load('crash_checks', check=check, wait=poll, kill=killed.append, time=clock, FRESH=1500, SETTLE=15,
                      carried_on=_load('carried_on', wait=poll, time=clock, FRESH=1500), RIGHT_LAG=1,
                      leased_colour=lambda check, name, *a: check(name, True))
        crash(pids, facts, lambda f: f.get('focus.remaining'), lambda: 0, [])
        self.slept = clock.now
        return [s for s, _ in said], [d for _, d in said], killed

    def test_a_restart_is_judged(self):
        self.assertEqual(self.run_crash(['1'], ['2'])[::2], (['PASS'] * 3, ['focus-timer']))

    def test_a_kill_that_did_nothing_is_blocked(self):
        said, details, _ = self.run_crash(['1'], ['1'])
        self.assertEqual(said, ['BLOCKED'] * 3)
        self.assertIn('Task Manager and run again', details[0])

    def test_a_plugin_that_did_not_come_back_fails_all_three(self):
        self.assertEqual(self.run_crash(['1'], [])[0], ['FAIL'] * 3)

    def countdown(self, *timer_readings, paused='false'):
        return self.run_crash(['1'], ['2'], timer_readings=timer_readings, paused=paused)[0][1]

    def test_a_reset_fails_even_when_it_reads_below_the_old_time(self):
        self.assertEqual(self.countdown(1485, 1500, 1499, 1498), 'FAIL')
        self.assertEqual(self.countdown(1400, 1500, 1499, 1498), 'FAIL')

    def test_a_reading_that_never_ticks_or_is_missing_fails(self):
        self.assertEqual(self.countdown(1400, 1399), 'FAIL')
        self.assertEqual(self.countdown(1400, None), 'FAIL')

    def test_a_period_just_begun_is_waited_out_before_the_kill(self):
        self.assertEqual(self.countdown(1499, 1485, 1483, 1482), 'PASS')
        self.assertEqual(self.slept, 14)

    def test_a_countdown_that_cannot_be_told_from_a_reset_is_blocked(self):
        self.assertEqual(self.countdown(1499, 1499), 'BLOCKED')  # it did not run on
        self.assertEqual(self.countdown(1400, 1398, 1397, paused='true'), 'BLOCKED')
        self.assertEqual(self.countdown(None), 'BLOCKED')

    def test_no_plugin_to_kill_is_blocked(self):
        said, details, killed = self.run_crash([])
        self.assertEqual((said, killed), (['BLOCKED'] * 3, []))
        self.assertIn('run again', details[0])


if __name__ == '__main__':
    unittest.main()
