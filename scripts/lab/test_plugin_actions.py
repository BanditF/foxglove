"""The pure helpers of plugin_actions (#212): the focus timer's facts and the lab's verdicts.

    python -m unittest test_plugin_actions -v   # from scripts/lab/
"""
import ast
import ctypes
import io
import os
import subprocess
import sys
import tempfile
import time
import unittest
import unittest.mock as mock
from pathlib import Path

os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
LAB = Path(__file__).resolve().parent
sys.path.insert(0, str(LAB))

import labkit  # noqa: E402  (puts scripts/ on the path)
import appdata_redirect  # noqa: E402


READING = [dict(on=False, hue=19, sat=100, brt=20, effect=0)] * 2


def with_keymap(appdata):
    cfg = Path(appdata) / 'Foxglove' / 'config'
    cfg.mkdir(parents=True)
    (cfg / 'keymap-test.studio').write_bytes(b'keymap')


def load(plugin, reading=READING, pauses=True, private=None, exit_raises=False, calls=None, out=None, paused_from_read=None):
    """Imports plugin_actions with the board check faked (timer counting, F13 passing); (module, [exits])."""
    argv = ['plugin_actions.py', '--app', sys.executable, '--cli', sys.executable,
            '--lab', sys.executable, '--plugin', str(plugin)]
    state = {'taps': 0, 'reads': 0, 'exits': [], 'asked': []}
    def run(args, **kw):
        if calls is not None:
            calls.append(args)
        if args and args[0] == 'powershell':
            out = ''
        elif '--suite' in args:
            state['taps'] += 1
            out = 'PASS f13-tap\n'
        elif paused_from_read and not state['taps'] and state['reads'] + 1 >= paused_from_read:
            state['reads'] += 1  # paused before any key was tapped
            out = 'focus.paused = true\nfocus.remaining = 40\n'
        elif pauses and state['taps'] % 2:  # a tap paused the timer: the remaining holds still
            out = 'focus.paused = true\nfocus.remaining = 40\n'
        else:
            state['reads'] += 1
            out = f'focus.paused = false\nfocus.remaining = {max(10, 100 - 10 * state["reads"])}\n'
        return subprocess.CompletedProcess(args, 0, stdout=out, stderr='')

    # On-call's OK and switch, and the lab build, are faked; so is the board
    asked = state['asked']
    state['lights'] = []  # what was asked of the lights, in order

    def put_back(check, exe, lab, original):
        state['lights'].append(('put back', original))
        return check('the underglow is as before the run', True, original)
    def left(code=None):
        state['exits'].append(code)
        if exit_raises:
            raise SystemExit(code)
    sys.modules.pop('plugin_actions', None)
    with mock.patch.object(sys, 'argv', argv), mock.patch.object(sys, 'stdout', out or io.StringIO()), \
            mock.patch.object(labkit, 'require_app_ok', lambda: asked.append('app ok')), \
            mock.patch.object(labkit, 'require_lab_build', lambda exe: asked.append(('lab build', str(exe)))), \
            mock.patch.object(labkit, 'require_real_keyboard', lambda: None), \
            mock.patch.object(labkit, 'rgb', lambda lab, env: [dict(h) for h in reading]), \
            mock.patch.object(labkit, 'start_guard', lambda pid, previous: state['lights'].append('guard')), \
            mock.patch.object(labkit, 'lights_changing', lambda way: state['lights'].append(('changing', way))), \
            mock.patch.object(labkit, 'put_lights_back', put_back), \
            mock.patch.object(sys, 'exit', side_effect=left), \
            mock.patch.object(appdata_redirect, 'check', lambda path, **kw: private), \
            mock.patch.object(subprocess, 'run', side_effect=run), \
            mock.patch.object(subprocess, 'Popen', return_value=mock.MagicMock()), \
            mock.patch.object(time, 'sleep'), \
            mock.patch.object(ctypes, 'windll', mock.MagicMock(**{'user32.OpenInputDesktop.return_value': 1}), create=True):  # no windll on Linux CI
        import plugin_actions
    plugin_actions.asked, plugin_actions.lights = asked, state['lights']
    plugin_actions.taps = state['taps']
    return plugin_actions, state['exits']


class PluginActions(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls._tmp = tempfile.TemporaryDirectory()
        appdata = Path(cls._tmp.name) / 'appdata'
        cls.plugin = Path(cls._tmp.name) / 'plugin'
        cls.plugin.mkdir()
        (cls.plugin / 'plugin.toml').write_text('schema = 1\n', encoding='utf-8')
        with_keymap(appdata)
        old = os.environ.get('APPDATA')
        os.environ['APPDATA'] = str(appdata)  # labkit reads it at import; the user's files stay put
        try:
            cls.pa, cls.exits = load(cls.plugin)
            cls.checks_at_load = list(cls.pa.results)
        finally:
            if old is None: del os.environ['APPDATA']
            else: os.environ['APPDATA'] = old

    @classmethod
    def tearDownClass(cls):
        cls._tmp.cleanup()

    def test_remaining_reads_the_focus_fact(self):
        self.assertEqual(self.pa.remaining({'focus.remaining': '123'}), 123)
        self.assertEqual(self.pa.remaining({'focus.remaining': '-5'}), -5)
        self.assertIsNone(self.pa.remaining({}))
        self.assertIsNone(self.pa.remaining({'focus.remaining': '3.5'}))
        self.assertIsNone(self.pa.remaining({'focus.remaining': 'n/a'}))

    def test_facts_reads_the_timer_from_the_cli(self):
        done = subprocess.CompletedProcess(['cli'], 0, stdout='focus.paused = false\nfocus.remaining = 30\n', stderr='')
        with mock.patch.object(subprocess, 'run', return_value=done) as r:
            self.assertEqual(self.pa.facts(), {'focus.paused': 'false', 'focus.remaining': '30'})
        self.assertEqual(r.call_args[0][0][-2:], ['facts', 'focus.*'])

    def test_check_prints_the_verdict_and_records_it(self):
        out = io.StringIO()
        with mock.patch.object(sys, 'stdout', out):
            self.pa.check('the timer runs', True, 'focus.remaining 90 -> 80')
            self.pa.check('the key fires', False, 'no hotkey')
        self.assertEqual(self.pa.results[-2:], [True, False])
        self.assertEqual(out.getvalue(), 'PASS the timer runs: focus.remaining 90 -> 80\nFAIL the key fires: no hotkey\n')

    def test_counting_sees_the_timer_run_and_hold(self):
        outs = iter(['focus.remaining = 90\n', 'focus.remaining = 80\n', 'focus.remaining = 80\n', 'focus.remaining = 80\n'])
        run = lambda *a, **q: subprocess.CompletedProcess(a, 0, stdout=next(outs), stderr='')
        with mock.patch.object(subprocess, 'run', side_effect=run), mock.patch.object(time, 'sleep'):
            self.assertEqual([self.pa.counting(0), self.pa.counting(0)], [(True, (90, 80)), (False, (80, 80))])

    def test_wait_facts_returns_the_facts_or_gives_up_at_the_deadline(self):
        clock = {'t': 1000.0}
        with mock.patch.object(subprocess, 'run',
                               return_value=subprocess.CompletedProcess(['cli'], 0, stdout='focus.paused = false\n', stderr='')), \
                mock.patch.object(time, 'time', side_effect=lambda: clock['t']), \
                mock.patch.object(time, 'sleep', side_effect=lambda s: clock.update(t=clock['t'] + s)):
            ok, f = self.pa.wait_facts(lambda f: f.get('focus.paused') == 'true', 3)
        self.assertEqual((ok, f), (False, {'focus.paused': 'false'}))

    def test_tap_f13_reads_the_lab_verdict(self):
        done = subprocess.CompletedProcess(['lab'], 0, stdout='running suite\nPASS f13-tap\n', stderr='')
        with mock.patch.object(subprocess, 'run', return_value=done) as r:
            self.assertEqual(self.pa.tap_f13(), (True, ['PASS f13-tap']))
        self.assertIn('app-actions.toml', ' '.join(map(str, r.call_args[0][0])))
        with mock.patch.object(subprocess, 'run', return_value=subprocess.CompletedProcess(['lab'], 0, stdout='FAIL f13-tap\n', stderr='')):
            self.assertEqual(self.pa.tap_f13(), (False, ['FAIL f13-tap']))

    def test_it_asks_for_the_ok_and_a_lab_build_before_it_stops_anything(self):
        self.assertEqual(self.pa.asked, ['app ok', ('lab build', str(Path(sys.executable)))])
        tree = ast.parse((LAB / 'plugin_actions.py').read_text(encoding='utf-8'))
        calls = {n.value.func.id: n.lineno for n in tree.body
                 if isinstance(n, ast.Expr) and isinstance(n.value, ast.Call) and isinstance(n.value.func, ast.Name)}
        stop = next(n.lineno for n in ast.walk(tree)
                    if isinstance(n, ast.Assign) and 'STOP_FOXGLOVE' in ast.dump(n.value))
        self.assertLess(calls['require_app_ok'], stop)
        self.assertLess(calls['require_lab_build'], stop)

    def test_the_test_app_keeps_the_lab_marker(self):
        """With the temp settings folder it is what makes the run a lab run (#1449)."""
        self.assertEqual(self.pa.env['FOXGLOVE_APP_OK'], '1')
        self.assertNotIn("del env['FOXGLOVE_APP_OK']", (LAB / 'plugin_actions.py').read_text(encoding='utf-8'))

    def test_the_lights_are_on_record_first_and_put_back_at_the_end(self):
        self.assertEqual(self.pa.lights, ['guard', ('changing', labkit.underglow_way_back(READING)), ('put back', READING)])

    def test_the_board_check_passes_end_to_end_under_the_fakes(self):
        self.assertEqual(self.checks_at_load, [True] * 7)
        self.assertEqual(self.exits, [0])


class Blocked(unittest.TestCase):
    """What the run says when the key is dropped, or the keymap cache can't be had."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        (self.root / 'plugin.toml').write_text('schema = 1\n', encoding='utf-8')
        env = mock.patch.dict(os.environ, {'APPDATA': str(self.root / 'appdata')})
        env.start()
        self.addCleanup(env.stop)

    def test_an_accepted_tap_that_pauses_nothing_fails(self):
        with_keymap(self.root / 'appdata')
        clock = {'t': 0.0}

        def tick():
            clock['t'] += 1
            return clock['t']
        with mock.patch.object(time, 'time', side_effect=tick):
            said = io.StringIO()
            pa, exits = load(self.root, pauses=False, out=said)
        lines = said.getvalue().splitlines()
        tap, = [x for x in lines if 'keyboard taps F13' in x]
        self.assertTrue(tap.startswith('FAIL ') and '#1564' in tap, tap)
        resume, = [x for x in lines if 'second F13 resumes' in x]
        self.assertTrue(resume.startswith('FAIL '), resume)
        counts, = [x for x in lines if 'resumed timer counts down' in x]
        self.assertTrue(counts.startswith('FAIL '), 'nothing resumed: ' + counts)
        still, = [x for x in lines if pa.KEY_CHECKS[1] in x]
        self.assertTrue(still.startswith('BLOCKED ') and 'not seen to pause' in still, still)
        self.assertEqual(exits, [1])

    def paused_before_the_key(self, from_read):
        with_keymap(self.root / 'appdata')
        clock = {'t': 0.0}

        def tick():
            clock['t'] += 1
            return clock['t']
        with mock.patch.object(time, 'time', side_effect=tick):
            said = io.StringIO()
            pa, exits = load(self.root, out=said, paused_from_read=from_read)
        self.assertEqual(pa.taps, 0, 'nothing was tapped')
        lines = said.getvalue().splitlines()
        for name in pa.KEY_CHECKS:
            line, = [x for x in lines if name in x]
            self.assertTrue(line.startswith('BLOCKED ') and 'run again' in line, line)
        return lines, exits

    def test_a_timer_paused_just_before_the_key_is_blocked(self):
        lines, exits = self.paused_before_the_key(4)  # after the three reads that saw it running
        self.assertEqual(lines[-1], 'RESULT BLOCKED')
        self.assertEqual(exits, [2])

    def test_a_timer_paused_from_the_start_fails_and_taps_nothing(self):
        lines, exits = self.paused_before_the_key(1)
        self.assertEqual(lines[-1], 'RESULT FAIL')
        self.assertEqual(exits, [1])

    def refused(self, **kw):
        calls = []
        with self.assertRaises(SystemExit) as e:
            load(self.root, exit_raises=True, calls=calls, **kw)
        self.assertEqual(e.exception.code, 2)
        self.assertEqual(calls, [], 'nothing was stopped or started')

    def test_no_keymap_cache_is_blocked(self):
        self.refused()

    def test_a_private_appdata_copy_is_blocked(self):
        with_keymap(self.root / 'appdata')
        self.refused(private=('Some.Package', 'C:/private'))


if __name__ == '__main__':
    unittest.main()
