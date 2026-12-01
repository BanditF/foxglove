"""suite() and typing() from resilience.py: the lab binary, the lock state and the repo root are
faked, so no keyboard, app or repo is needed and every file lands in a temp dir.

    python -m unittest test_resilience -v
"""
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib
import types
import unittest
import unittest.mock as mock
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)

import keytrace  # noqa: E402
import labkit  # noqa: E402


class NoHook(keytrace.Trace):
    """keytrace.Trace with no hook on this PC: sees `keys`, each a press and its release."""

    keys = ''

    def __enter__(self):
        for key in self.keys:
            self.see(ord(key.upper()), True, False)
            self.see(ord(key.upper()), False, False)
        return self

    def __exit__(self, *exc):
        return False


HOOKLESS = mock.patch.object(keytrace, 'Trace', NoHook)


def setUpModule():
    HOOKLESS.start()


def suite_case(cmd):
    """The case in the suite file a faked lab command names."""
    return tomllib.loads(Path(cmd[cmd.index('--suite') + 1]).read_text(encoding='utf-8'))['cases'][0]


# The GAME layer off: the preflight's expectation of it fails.
GAME_OFF = {'cases': [{'status': 'FAIL', 'steps': [
    {'actual': 'position 43 down: ok'}, {'actual': 'timeout after 2000 ms; last actual: no layer report'},
    {'actual': 'position 43 up: ok'}]}]}


class LabRun:
    """The foxglove-lab subprocess, faked: writes the report.json that suite() reads back. The
    GAME-layer preflight gets `game`, every other suite `report`."""

    def __init__(self, report, game=GAME_OFF):
        self.report, self.game, self.calls, self.names = report, game, [], []

    def __call__(self, cmd, **kw):
        self.calls.append((cmd, kw))
        self.names.append(suite_case(cmd)['name'])
        out = Path(cmd[cmd.index('--out') + 1])
        out.mkdir(parents=True, exist_ok=True)
        report = self.game if self.names[-1] == 'game-layer' else self.report
        (out / 'report.json').write_text(json.dumps(report), encoding='utf-8')
        return subprocess.CompletedProcess(cmd, 0)


# Removed after the tests, or at exit if the import below fails.
_TMP_REPO = tempfile.TemporaryDirectory(prefix='resilience-test-repo-', ignore_cleanup_errors=True)
TMP_REPO = Path(_TMP_REPO.name)
PASS_REPORT = {'cases': [{'status': 'PASS', 'steps': [{'actual': 'lab ok'}]}]}

# resilience.py runs its row at import and ends in check.finish() (a sys.exit): run row 1 once,
# faking the lab binary, the lock state and the repo root; --lab names an existing file because
# argparse validates the tool_arg defaults and the lab build is not here.
_old_argv = sys.argv
sys.argv = ['resilience.py', '--row', '1', '--lab', sys.executable]
ROW_1 = LabRun(PASS_REPORT)
with mock.patch.object(subprocess, 'run', ROW_1), \
        mock.patch.object(labkit, 'locked', lambda: True), \
        mock.patch.object(labkit, 'require_real_keyboard', lambda: None), \
        mock.patch.object(labkit, 'REPO', TMP_REPO), \
        mock.patch.object(sys, 'exit', lambda code=None: None), \
        mock.patch('sys.stdout', io.StringIO()) as _out:
    import resilience  # noqa: E402
sys.argv = _old_argv
IMPORT_OUT = _out.getvalue()


def tearDownModule():
    HOOKLESS.stop()
    _TMP_REPO.cleanup()


class Resilience(unittest.TestCase):
    def test_the_row_1_run_recorded_fresh_boot_pass_and_typing_blocked(self):
        self.assertEqual(resilience.check.results[:2], ['PASS', 'BLOCKED'])
        self.assertIn('PASS fresh boot: the right shows a built-in set', IMPORT_OUT)
        self.assertIn('BLOCKED typing on both halves: the PC is locked', IMPORT_OUT)
        self.assertIn('RESULT BLOCKED', IMPORT_OUT)
        self.assertTrue(TMP_REPO.is_relative_to(tempfile.gettempdir()))

    def test_the_fresh_boot_suite_is_valid_toml_under_the_temp_repo(self):
        suites = list((TMP_REPO / 'lab-reports').glob('resilience-fresh-boot-*.toml'))
        self.assertEqual(len(suites), 1, 'row 1 wrote its fresh-boot suite to the temp repo')
        text = suites[0].read_text(encoding='utf-8')
        self.assertIn('art_select', text)
        self.assertIn('expect_layer', text)
        case = tomllib.loads(text)['cases'][0]
        self.assertEqual(case['name'], 'fresh-boot')
        self.assertEqual(len(case['steps']), 9)  # the art select plus the eight layer-key steps

    def test_row_1_asks_about_the_game_layer_before_anything_else(self):
        self.assertEqual(ROW_1.names, ['game-layer', 'fresh-boot'])

    def test_the_game_layer_on_fails_saying_so(self):
        on = {'cases': [{'status': 'PASS', 'steps': [
            {'actual': 'position 43 down: ok'}, {'actual': 'active/default mask=0x19, top=Some(4)'},
            {'actual': 'position 43 up: ok'}]}]}
        run, out = LabRun(PASS_REPORT, game=on), io.StringIO()
        with mock.patch.object(subprocess, 'run', run), \
                mock.patch.object(resilience.check, 'results', []), \
                mock.patch('sys.stdout', out):
            self.assertTrue(resilience.game_layer_on({'FOXGLOVE_CONFIG_DIR': 'x'}))
            self.assertEqual(resilience.check.results, ['FAIL'])
        self.assertIn('FAIL the GAME layer is off: the GAME layer is on', out.getvalue())
        self.assertIn('mask=0x19', out.getvalue())
        cmd, kw = run.calls[0]
        self.assertEqual(kw['env'], {'FOXGLOVE_CONFIG_DIR': 'x'})
        down, expect, up = suite_case(cmd)['steps']
        self.assertEqual(down['press_position'], {'pos': 43, 'state': 'down'})
        self.assertEqual(expect['expect_layer']['active_contains'], [3])
        self.assertEqual(up['press_position'], {'pos': 43, 'state': 'up'})

    def test_no_game_layer_or_no_answer_records_nothing(self):
        blocked = {'cases': [{'status': 'BLOCKED', 'steps': []}]}
        for game in (GAME_OFF, blocked):
            with mock.patch.object(subprocess, 'run', LabRun(PASS_REPORT, game=game)), \
                    mock.patch.object(resilience.check, 'results', []):
                self.assertFalse(resilience.game_layer_on())
                self.assertEqual(resilience.check.results, [])

    def test_the_game_layer_is_still_the_keymaps_fourth(self):
        keymap = Path(__file__).resolve().parents[2] / 'config' / 'eyelash_corne.keymap'
        names = re.findall(r'display-name = "([^"]+)"', keymap.read_text(encoding='utf-8').split('compatible = "zmk,keymap"')[1])
        self.assertEqual(names[:5], ['QWERTY', 'NUMBER', 'SYMBOL', 'GAME', 'GAME+'])

    def test_suite_writes_a_runnable_toml_and_reads_the_report_back(self):
        run = LabRun({'cases': [{'status': 'PASS', 'steps': [{'actual': 'first'}, {'actual': 'second'}]}]})
        with mock.patch.object(subprocess, 'run', run):
            self.assertEqual(resilience.suite('my case', ['{ a = 1 }', '{ b = 2 }']), ('PASS', ['first', 'second']))
        cmd, kw = run.calls[0]
        self.assertEqual(kw['cwd'], TMP_REPO)
        self.assertIn('--non-interactive', cmd)
        case = tomllib.loads(Path(cmd[cmd.index('--suite') + 1]).read_text(encoding='utf-8'))['cases'][0]
        self.assertEqual(case['name'], 'my case')
        self.assertEqual(case['steps'], [{'a': 1}, {'b': 2}])

    def test_suite_passes_a_fail_status_and_each_steps_actual_through(self):
        run = LabRun({'cases': [{'status': 'FAIL', 'steps': [{'actual': 'ok'}, {'actual': 'the frame is gone'}]}]})
        with mock.patch.object(subprocess, 'run', run):
            self.assertEqual(resilience.suite('kept-10s', ['{ panel_dump = { path = "x" } }']),
                             ('FAIL', ['ok', 'the frame is gone']))

    def test_typing_is_blocked_and_runs_nothing_when_the_pc_is_locked(self):
        run = LabRun(PASS_REPORT)
        out = io.StringIO()
        with mock.patch.object(subprocess, 'run', run), \
                mock.patch.object(resilience, 'locked', lambda: True), \
                mock.patch('sys.stdout', out):
            self.assertFalse(resilience.typing())
        self.assertEqual(run.calls, [])
        self.assertIn('BLOCKED typing on both halves: the PC is locked: the typing sink needs it unlocked',
                      out.getvalue())

    def test_typing_drives_the_typing_suite_when_the_pc_is_unlocked(self):
        run = LabRun({'cases': [{'status': 'PASS', 'steps': [{'actual': 'qpfj'}]}]})
        out = io.StringIO()
        with mock.patch.object(subprocess, 'run', run), \
                mock.patch.object(resilience, 'locked', lambda: False), \
                mock.patch('sys.stdout', out):
            self.assertIsNone(resilience.typing())  # the unlocked branch records, it returns nothing
        self.assertEqual(resilience.check.results[-1], 'PASS')
        cmd, kw = run.calls[0]
        self.assertEqual(kw['cwd'], TMP_REPO)
        text = Path(cmd[cmd.index('--suite') + 1]).read_text(encoding='utf-8')
        self.assertIn('type_into_sink', text)
        self.assertIn('qpfj', text)
        self.assertIn('PASS typing on both halves:', out.getvalue())

    def typing(self, actual, keys):
        run = LabRun({'cases': [{'status': 'FAIL', 'steps': [{'actual': actual}]}]})
        out = io.StringIO()
        with mock.patch.object(subprocess, 'run', run), \
                mock.patch.object(resilience, 'locked', lambda: False), \
                mock.patch.object(resilience.check, 'results', []), \
                mock.patch.object(NoHook, 'keys', keys), \
                mock.patch('sys.stdout', out):
            resilience.typing()
            self.assertEqual(resilience.check.results, ['FAIL'])
        return out.getvalue()

    def traces(self):
        return set((TMP_REPO / 'lab-reports').glob('resilience-keys-*.json'))

    def test_a_wrong_text_says_which_side_and_keeps_the_trace(self):
        before = self.traces()
        out = self.typing('expected "qpfj", actual "qpfjj"', 'qpfjj')
        self.assertIn('j: 2 separate presses reached the PC for 1 tap(s)', out)
        kept, = self.traces() - before
        self.assertIn(kept.name, out)
        trace = json.loads(kept.read_text(encoding='utf-8'))
        self.assertEqual((trace['expect'], trace['read'], len(trace['events'])), ('qpfj', 'qpfjj', 10))

    def test_a_failure_with_no_text_read_adds_no_verdict(self):
        before = self.traces()
        out = self.typing('the sink never got the focus', '')
        self.assertIn('the sink never got the focus', out)
        self.assertEqual(self.traces(), before)


class Quoted(unittest.TestCase):
    def test_a_rust_debug_string_comes_back_as_typed(self):
        self.assertEqual(resilience.unquoted(r'q\"p\\f\nj\u{7f}'), 'q"p\\f\nj\x7f')

    def test_a_quote_mark_does_not_cut_the_text_read(self):
        found = []
        with mock.patch.object(resilience.keytrace, 'verdict', lambda read, *a: found.append(read) or []), \
                mock.patch.object(resilience, 'REPO', TMP_REPO):
            resilience.traced(types.SimpleNamespace(events=[], others=[], others_injected=0, error=None),
                              [r'expected "qpfj", actual "qp\"fj"'])
        self.assertEqual(found, ['qp"fj'])


if __name__ == '__main__':
    unittest.main()
