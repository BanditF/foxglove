"""labkit's harness fixes from the #618 exit-check run. Nothing here launches anything or makes input.

- UTF-8 out: a lab script printing "→" through labkit on a cp1252 stream (a piped Windows console)
  crashed with UnicodeEncodeError; labkit now writes UTF-8 whatever the stream was.
- The harness's own input: injections recorded by labkit (and foxglove-lab, same file format) are
  left out of the "user is working" gate, and the user's own input still blocks.
- Tool paths (#618 follow-up): release-test.ps1 passed `--lab target/release/foxglove-lab.exe` and
  overlay_tray.py crashed starting it (FileNotFoundError), so its last cases never ran. --lab,
  --app and the other tool flags are absolute now (relative ones from the repo root, whatever the
  cwd), a missing one stops the script with an error naming the flag, and the gate resolves its own.

    python -m unittest scripts/test_lab_harness.py
"""
import contextlib
import io
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
import unittest.mock
from pathlib import Path

LAB = Path(__file__).resolve().parent / 'lab'
REPO = LAB.parents[1]


def labkit():
    os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
    sys.path.insert(0, str(LAB))
    try:
        import labkit as k
    finally:
        sys.path.pop(0)
    return k


class Utf8Out(unittest.TestCase):
    def test_a_check_prints_an_arrow_under_a_cp1252_stdout(self):
        # PYTHONIOENCODING=cp1252 gives the child the strict cp1252 stdout a piped console has.
        env = {**os.environ, 'PYTHONIOENCODING': 'cp1252'}
        env.setdefault('APPDATA', str(Path.home()))
        env.setdefault('USERNAME', 'test')
        code = 'import labkit; labkit.Checks()("arrow", True, "Foxglove: overlay window → restored")'
        r = subprocess.run([sys.executable, '-c', code], capture_output=True, env=env, cwd=LAB, timeout=60, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
        self.assertEqual(r.returncode, 0, r.stderr.decode('utf-8', 'replace'))
        self.assertIn('PASS arrow: Foxglove: overlay window → restored', r.stdout.decode('utf-8'))

    def test_utf8_reconfigures_a_cp1252_stream(self):
        k = labkit()
        raw = io.BytesIO()
        stream = io.TextIOWrapper(raw, encoding='cp1252')
        print('a → b', file=k.utf8(stream), flush=True)
        self.assertEqual(raw.getvalue().decode('utf-8').strip(), 'a → b')

    def test_utf8_leaves_other_streams_alone(self):
        k = labkit()
        s = io.StringIO()
        self.assertIs(k.utf8(s), s)


class HarnessInput(unittest.TestCase):
    def setUp(self):
        self.k = labkit()
        self.dir = tempfile.TemporaryDirectory()
        self.path = Path(self.dir.name) / 'lab-injections.log'

    def tearDown(self):
        self.dir.cleanup()

    def test_input_just_after_an_injection_is_the_harness(self):
        # The user last typed at 1000; the lab clicked from 1100 to 1100.2; the PC saw input at 1101.
        self.k.record_injection(1100.0, 1100.2, 1000.0, 'tray click (lab hook)', self.path)
        idle, r = self.k.user_idle(now=1130.0, raw=1101.0, path=self.path)
        self.assertEqual(idle, 130.0)
        self.assertEqual(r[3], 'tray click (lab hook)')

    def test_the_users_own_input_still_blocks(self):
        self.k.record_injection(1100.0, 1100.2, 1000.0, 'tray click (lab hook)', self.path)
        # Input 2.5 s after the click is past the 2 s window: the user's.
        idle, r = self.k.user_idle(now=1130.0, raw=1102.7, path=self.path)
        self.assertAlmostEqual(idle, 27.3)
        self.assertIsNone(r)
        # Input before the injection (and before its 0.1 s slack) is the user's too.
        idle, r = self.k.user_idle(now=1130.0, raw=1099.5, path=self.path)
        self.assertAlmostEqual(idle, 30.5)
        self.assertIsNone(r)

    def test_back_to_back_injections_chain_to_the_users_last_input(self):
        # The second injection began while the PC's last input was the first's: the user's last
        # input recorded with it is the first's "before", so the chain ends at the user.
        self.k.record_injection(1100.0, 1100.2, 1000.0, 'position 11 tap', self.path)
        before, _ = self.k.user_last_input(1100.1, self.k.injections(self.path))
        self.k.record_injection(1105.0, 1105.1, before, 'position 12 tap', self.path)
        idle, r = self.k.user_idle(now=1200.0, raw=1105.5, path=self.path)
        self.assertEqual(idle, 200.0)

    def test_records_are_the_format_foxglove_lab_writes(self):
        # crates/foxglove-lab/src/injections.rs: "<start> <end> <user_last or -> <what>".
        self.path.write_text('100.000 100.250 40.500 position 11 tap\njunk\n1.000 2.000 - invoke 43\n',
                             encoding='utf-8')
        self.assertEqual(self.k.injections(self.path),
                         [(100.0, 100.25, 40.5, 'position 11 tap'), (1.0, 2.0, None, 'invoke 43')])
        # No user input known before an injection: idle since it began (the cautious reading).
        idle, _ = self.k.user_idle(now=10.0, raw=1.5, path=self.path)
        self.assertEqual(idle, 9.0)

    def test_injecting_records_the_block(self):
        with self.k.injecting('tray click (lab hook)', self.path):
            pass
        (start, end, _, what), = self.k.injections(self.path)
        self.assertLessEqual(start, end)
        self.assertEqual(what, 'tray click (lab hook)')


class ToolPaths(unittest.TestCase):
    def setUp(self):
        self.k = labkit()

    def test_a_relative_path_is_taken_from_the_repo_root_whatever_the_cwd(self):
        old = os.getcwd()
        # The real %TEMP%: only another working folder, nothing made.
        os.chdir(tempfile.gettempdir())
        try:
            p = self.k.tool('scripts/lab/labkit.py')
        finally:
            os.chdir(old)
        self.assertTrue(p.is_absolute())
        self.assertEqual(p, REPO / 'scripts' / 'lab' / 'labkit.py')

    def test_an_absolute_path_stays_and_a_folder_needs_dir(self):
        self.assertEqual(self.k.tool(sys.executable), Path(os.path.normpath(sys.executable)))
        self.assertEqual(self.k.tool('scripts', '--target', 'dir'), REPO / 'scripts')
        with self.assertRaises(ValueError):
            self.k.tool('scripts', '--lab')  # a folder isn't the file asked for

    def test_a_missing_tool_names_the_flag_and_where_it_looked(self):
        with self.assertRaises(ValueError) as e:
            self.k.tool('target/release/no-such-lab.exe', '--lab')
        msg = str(e.exception)
        self.assertIn('--lab target/release/no-such-lab.exe', msg)
        self.assertIn(str(REPO / 'target' / 'release' / 'no-such-lab.exe'), msg)

    def test_target_is_absolute(self):
        self.assertTrue(self.k.TARGET.is_absolute())

    def test_a_relative_cargo_target_dir_is_from_the_repo_root(self):
        env = {**os.environ, 'CARGO_TARGET_DIR': 'some-target'}
        env.setdefault('APPDATA', str(Path.home()))
        r = subprocess.run([sys.executable, '-c', 'import labkit; print(labkit.TARGET)'], capture_output=True,
                           text=True, env=env, cwd=LAB, timeout=60, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(Path(r.stdout.strip()), REPO / 'some-target')

    def script(self, *args):
        env = {k: v for k, v in os.environ.items() if k != 'FOXGLOVE_APP_OK'}
        env.setdefault('APPDATA', str(Path.home()))
        env.setdefault('USERNAME', 'test')
        # cwd is not the repo root on purpose: relative paths must still mean the repo's.
        # The real %TEMP%: only another working folder, nothing made.
        return subprocess.run([sys.executable, str(LAB / 'overlay_tray.py'), *args], capture_output=True,
                              text=True, env=env, cwd=tempfile.gettempdir(), timeout=60, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))

    def test_a_lab_script_refuses_a_missing_lab_before_anything_runs(self):
        r = self.script('--app', sys.executable, '--lab', 'target/release/no-such-lab.exe')
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn('--lab target/release/no-such-lab.exe: no such file', r.stderr)
        self.assertNotIn('RESULT', r.stdout)

    def test_a_lab_script_refuses_a_missing_app(self):
        r = self.script('--app', 'C:/nowhere/foxglove.exe', '--lab', sys.executable)
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn('--app C:/nowhere/foxglove.exe', r.stderr)

    def test_a_relative_lab_that_exists_is_accepted(self):
        # Parsed and resolved; the script then stops at the On-call gate (nothing launches).
        r = self.script('--app', sys.executable, '--lab', 'scripts/lab/labkit.py')
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn('RESULT BLOCKED', r.stdout)

    def test_every_lab_script_parses_its_tool_flags_through_labkit(self):
        for f in sorted(LAB.glob('*.py')):
            text = f.read_text(encoding='utf-8')
            for flag in ('--app', '--lab', '--cli', '--target', '--plugin'):
                for line in text.splitlines():
                    if f"add_argument('{flag}'" in line:
                        self.assertIn(f"tool_arg('{flag}'", line, f'{f.name}: {flag}')


class GateRunsTheLabTests(unittest.TestCase):
    """scripts/lab is not a package: discovery from `scripts` reaches none of its tests, so the
    gate and CI each run them by their own step, away from the user's settings."""

    def test_the_gate_and_ci_discover_scripts_lab(self):
        run = 'python -m unittest discover -s scripts/lab -p "test_*.py"'
        gate = (REPO / 'scripts' / 'check.ps1').read_text(encoding='utf-8')
        ci = (REPO / '.github' / 'workflows' / 'checks.yml').read_text(encoding='utf-8')
        for text in (gate, ci):
            self.assertIn(run, text)
        step = gate[gate.index("Step 'scripts: lab python tests'"):gate.index(run)]
        for name in ('APPDATA', 'LOCALAPPDATA'):
            self.assertIn(f'$env:{name} = "$scratch', step)
        self.assertIn('APPDATA: ${{ runner.temp }}', ci[ci.index('- name: Lab script tests'):ci.index(run)])

    def test_ci_sets_none_of_on_calls_switches(self):
        workflows = sorted((REPO / '.github' / 'workflows').glob('*.yml'))
        self.assertIn('checks.yml', [f.name for f in workflows])
        for f in workflows:
            text = f.read_text(encoding='utf-8')
            for switch in ('FOXGLOVE_APP_OK', 'FOXGLOVE_LAB_REAL_'):
                self.assertNotIn(switch, text, f.name)

    @unittest.skipUnless(sys.platform == 'win32' and shutil.which('powershell'), 'Windows PowerShell')
    def test_the_gate_clears_on_calls_switches_for_the_lab_tests_and_gives_them_back(self):
        """The step's own text, run with a stand-in for python: nothing else is started."""
        gate = (REPO / 'scripts' / 'check.ps1').read_text(encoding='utf-8')
        body = re.search(r"Step 'scripts: lab python tests' \{\r?\n(.*?)\r?\n    \}\r?\n", gate, re.DOTALL).group(1)
        switches = ('FOXGLOVE_APP_OK', 'FOXGLOVE_LAB_REAL_KEYBOARD', 'FOXGLOVE_LAB_REAL_ARETE')
        env = {k: v for k, v in os.environ.items() if not k.upper().startswith('FOXGLOVE_')}  # a known set
        env.update(dict.fromkeys(switches, '1'), FOXGLOVE_LAB_TEST_DIR='kept')
        show = ("function Show($at) { \"$at \" + ((Get-ChildItem Env: | Where-Object { $_.Name -like 'FOXGLOVE_*' } "
                "| ForEach-Object { \"$($_.Name)=$($_.Value)\" } | Sort-Object) -join ' ') }\n")
        kept = 'FOXGLOVE_LAB_TEST_DIR=kept'
        given = ' '.join(sorted([f'{s}=1' for s in switches] + [kept]))
        for end in ('', "throw 'made-up: the tests broke off'"):
            with self.subTest(end=end):
                script = (show + "function python { Write-Host (Show 'in'); " + end + ' }\n'
                          'try { & {\n' + body + '\n} } catch { }\nWrite-Host (Show \'after\')')
                r = subprocess.run(['powershell', '-NoProfile', '-NonInteractive', '-Command', script], env=env,
                                   capture_output=True, text=True, timeout=60,
                                   creationflags=subprocess.CREATE_NO_WINDOW)
                self.assertEqual(r.stdout.split('\n')[:2], [f'in {kept}', f'after {given}'], r.stdout + r.stderr)


class ReleaseGateScript(unittest.TestCase):
    """scripts/release-test.ps1 and its suites, read as text (the gate needs the keyboard)."""

    def setUp(self):
        self.text = (REPO / 'scripts' / 'release-test.ps1').read_text(encoding='utf-8')

    def test_tool_paths_are_resolved_from_the_repo_root(self):
        self.assertNotIn("$lab = 'target/", self.text)
        self.assertIn('$lab = Resolve-RepoPath', self.text)
        self.assertIn('$Firmware = Resolve-RepoPath', self.text)
        self.assertIn('$App = Resolve-RepoPath', self.text)

    def test_app_cases_and_the_sitting_take_the_lab_build(self):
        """#1449: where it is and how to build it are said the same in the scripts and the docs."""
        k = labkit()
        self.assertEqual(k.LAB_APP, k.REPO / 'app' / 'target' / 'lab' / 'release' / 'foxglove.exe')
        sitting = (REPO / 'scripts' / 'lab' / 'sitting.ps1').read_text(encoding='utf-8')
        for text in (self.text, sitting):
            self.assertIn(r'app\target\lab\release\foxglove.exe', text)
            self.assertIn(k.LAB_BUILD_COMMAND, text)
            self.assertNotIn("'--app', $App", text)
            self.assertNotIn('--app $App', text)
        for doc in ('docs/local-api.md', 'docs/scripts/labkit.md'):
            self.assertIn(k.LAB_BUILD_COMMAND, (REPO / doc).read_text(encoding='utf-8'))
        self.assertIn('sitting.ps1" -LabApp $LabApp ', self.text)

    def test_the_art_selects_run_in_a_lab_run_and_the_release_build_must_refuse(self):
        """#1449: no release-suite case needs a permission only the user can give; the art selects
        go through a lab build, and the release build is started only to be refused."""
        for name in self.toml('release.toml')['include']:
            for case in self.toml(name)['cases']:
                self.assertFalse([s for s in case['steps'] if 'art_select' in s], case['name'])
        art = self.toml('release-art.toml')['cases']
        self.assertEqual([c['name'] for c in art], ['art-select-builtin', 'right-art-select-golden'])
        for case in art:
            self.assertIn('release', case['tags'])
        self.assertIn("'scripts/lab/release_art.py', '--app', $LabApp, '--lab', $lab", self.text)
        self.assertIn('python scripts/lab/release_refuses.py --release-app $App ', self.text)

    def test_resilience_runs_before_the_app_stages_after_the_app_exits(self):
        resilience = self.text.index("Write-Host '== Suite resilience")
        suite = self.text.index('Write-Host "== Suite $Suite"')
        app_cases = self.text.index("Write-Host '== App lab cases")
        self.assertLess(resilience, suite)
        self.assertLess(suite, app_cases)
        self.assertIn('Wait-Process -Timeout', self.text)
        self.assertNotIn('Start-Sleep -Seconds 2', self.text)

    def toml(self, name):
        import tomllib
        return tomllib.loads((REPO / 'tests' / 'hil' / name).read_text(encoding='utf-8'))

    def test_the_activity_case_is_the_resilience_suites_first(self):
        case = self.toml('resilience.toml')['cases'][0]
        self.assertEqual(case['name'], 'right-follows-left-activity')
        # Its 1 s wake limit stays.
        self.assertIn({'expect_rgb': {'right_age_max_s': 2, 'right_on': True, 'within_ms': 1000}}, case['steps'])

    def test_the_idle_cpu_case_comes_first_and_settles_four_minutes(self):
        self.assertEqual(self.toml('release.toml')['include'][0], 'app-idle.toml')
        case = self.toml('app-idle.toml')['cases'][0]
        self.assertEqual(case['name'], 'app-idle-cpu')
        step = case['steps'][0]['idle_cpu']
        self.assertEqual((step['settle_s'], step['seconds'], step['max_cpu_ms']), (240, 20, 60))


class RestoreRetry(unittest.TestCase):
    """#655: right after a start the app hasn't read the keymap, and `lighting.set` answered "not
    supported", so restore_lights raised. The app now waits (5 s) and then says the lighting isn't
    known yet; restore_lights tries once more on that, and only on that."""

    class FakeApi:
        def __init__(self, k, errors):
            self.k, self.errors, self.calls = k, list(errors), []

        def call(self, method, params):
            self.calls.append((method, params))
            if self.errors:
                raise RuntimeError(f"{method}: {self.errors.pop(0)}")
            return {}

    def setUp(self):
        self.k = labkit()
        self.params = {'device': 'kb', 'on': True}

    def run_quietly(self, api):
        with unittest.mock.patch('sys.stdout', io.StringIO()):
            return self.k.set_lights(api, self.params)

    def test_not_known_yet_is_tried_once_more(self):
        api = self.FakeApi(self.k, [{'code': 4, 'message': self.k.LIGHTING_NOT_KNOWN}])
        self.assertEqual(self.run_quietly(api), {})
        self.assertEqual(api.calls, [('lighting.set', self.params)] * 2)

    def test_the_retry_is_bounded_to_one(self):
        err = {'code': 4, 'message': self.k.LIGHTING_NOT_KNOWN}
        api = self.FakeApi(self.k, [err, err, err])
        with self.assertRaises(RuntimeError):
            self.run_quietly(api)
        self.assertEqual(len(api.calls), 2)

    def test_not_supported_is_not_retried(self):
        api = self.FakeApi(self.k, [{'code': 1, 'message': 'not supported by this keyboard or keymap'}])
        with self.assertRaises(RuntimeError):
            self.run_quietly(api)
        self.assertEqual(len(api.calls), 1)

    def test_the_app_says_the_same_words(self):
        api_rs = (REPO / 'app' / 'src' / 'foxglove' / 'api.rs').read_text(encoding='utf-8')
        self.assertIn(f'"{self.k.LIGHTING_NOT_KNOWN}"', api_rs)


class ApiPairing(unittest.TestCase):
    """#669's gate: a lab client and an app from different trees. The app's "version not served"
    (code 7) ends the script BLOCKED, naming both versions, instead of a FAIL mid-run."""

    def setUp(self):
        self.k = labkit()

    def fake_api(self, reply):
        api = self.k.Api.__new__(self.k.Api)
        api.next = 0
        api.pipe = io.BytesIO()
        api.pipe.read = io.BytesIO((reply + chr(10)).encode()).read
        return api

    def test_a_version_error_carries_its_code_and_message(self):
        api = self.fake_api('{"jsonrpc":"2.0","id":1,"error":{"code":7,"message":"this Foxglove speaks API 1.6; the client needs 1.7"}}')
        with self.assertRaises(RuntimeError) as e:
            api.call('initialize', {})
        self.assertEqual(e.exception.code, self.k.API_VERSION_ERROR)
        self.assertIn('speaks API 1.6', e.exception.message)

    def test_connect_ends_blocked_on_a_mismatch(self):
        def mismatch(name, permissions, api='1.2'):
            raise self.k.ApiMismatch('this Foxglove speaks API 1.6; the client needs 1.7 (this lab client asks for API 1.7)')
        out = io.StringIO()
        with unittest.mock.patch.object(self.k, 'Api', mismatch), unittest.mock.patch('sys.stdout', out):
            with self.assertRaises(SystemExit) as e:
                self.k.connect('test', [])
        self.assertEqual(e.exception.code, 2)
        self.assertIn('BLOCKED test: this Foxglove speaks API 1.6; the client needs 1.7', out.getvalue())
        self.assertIn('RESULT BLOCKED', out.getvalue())


class LabGrants(unittest.TestCase):
    """#1449: a case ends BLOCKED, naming what the app did not give, instead of failing mid-run."""

    def setUp(self):
        self.k = labkit()

    def connect(self, asked, granted):
        """connect() against a fake client: what it returned or raised, the client, what it said."""
        client = unittest.mock.Mock(granted=granted)
        out = io.StringIO()
        with unittest.mock.patch.object(self.k, 'Api', lambda *a: client), unittest.mock.patch('sys.stdout', out):
            try:
                result = self.k.connect('test', asked)
            except SystemExit as e:
                result = e
        return result, client, out.getvalue()

    def test_a_permission_not_given_ends_blocked_by_name(self):
        result, client, said = self.connect(['devices.read', 'lighting.write', 'art.write', 'secrets'],
                                            ['devices.read'])
        self.assertIsInstance(result, SystemExit)
        self.assertEqual(result.code, 2)
        client.close.assert_called_once_with()
        self.assertIn('BLOCKED test: Foxglove did not give lighting.write, art.write. ', said)
        self.assertNotIn('secrets', said)
        self.assertIn(self.k.LAB_BUILD_COMMAND, said)
        self.assertIn('RESULT BLOCKED', said)

    def test_what_is_asked_only_to_be_refused_does_not_block(self):
        result, client, said = self.connect(['devices.read', 'secrets'], ['devices.read'])
        self.assertIs(result, client)
        client.close.assert_not_called()
        self.assertEqual(said, '')


class Lab678(unittest.TestCase):
    """#678: what the PC does to the app-level cases is BLOCKED by name, not FAIL."""

    def test_a_window_above_the_overlay_covers_the_hit_test(self):
        k = labkit()
        order = [7146262, 11012346, 196828]  # top to bottom: lock screen, overlay, desktop
        above = lambda h, other: order.index(other) < order.index(h)
        self.assertEqual(k.covering(11012346, 7146262, above), 7146262)
        self.assertIsNone(k.covering(11012346, 196828, above), 'below the overlay: a real result')
        self.assertIsNone(k.covering(11012346, 11012346, above))
        self.assertIsNone(k.covering(11012346, None, above))

    def test_away_is_what_foxglove_lab_says(self):
        k = labkit()
        done = subprocess.CompletedProcess([], 0, stdout='{"locked": false, "display_off": true, '
                                                         '"away": "the PC display is off"}')
        with unittest.mock.patch.object(k.subprocess, 'run', return_value=done):
            self.assertEqual(k.away('foxglove-lab.exe'), 'the PC display is off')
        done.stdout = '{"locked": false, "display_off": false, "away": null}'
        with unittest.mock.patch.object(k.subprocess, 'run', return_value=done):
            self.assertIsNone(k.away('foxglove-lab.exe'))

    def test_without_the_lab_the_lock_decides(self):
        k = labkit()
        with unittest.mock.patch.object(k.subprocess, 'run', side_effect=OSError('no lab')), \
                unittest.mock.patch.object(k, 'locked', return_value=True):
            self.assertEqual(k.away('missing.exe'), 'the PC is locked')

    def test_the_gate_records_the_away_state(self):
        text = (REPO / 'scripts' / 'release-test.ps1').read_text(encoding='utf-8')
        self.assertIn("& $lab away", text)
        self.assertLess(text.index("& $lab away"), text.index("Write-Host '== Suite resilience"))

    def test_the_clock_case_needs_the_app_panel(self):
        import tomllib
        cases = tomllib.loads((REPO / 'tests' / 'hil' / 'screens.toml').read_text(encoding='utf-8'))['cases']
        case = next(c for c in cases if c['name'] == 'left-clock-ticks')
        self.assertIn('app_panel', case['requires'])

    def test_overlay_tray_names_both_outside_causes(self):
        text = (LAB / 'overlay_tray.py').read_text(encoding='utf-8')
        self.assertIn('gone = away(args.lab)', text)
        self.assertIn("Windows sent a display change of its own", text)
        self.assertEqual(text.count('hit_check('), 4)  # the def and its three WindowFromPoint checks

class ApiRestore(unittest.TestCase):
    """#1542: overlay.restore is checked after the display change's settles, and only its own
    "restored to ... (api)" line counts. A fake app and clock; no window, no app."""

    OWN = 'Foxglove: overlay window minimized at [..], restored to [0, 0, 100, 99] (api)'
    CHANGE = 'Foxglove: overlay window minimized at [..], restored to [0, 0, 100, 99] (display change)'
    NOTHING = 'Foxglove: overlay window shown at [0, 0, 100, 99] on A, nothing to restore (api)'

    def setUp(self):
        self.k = labkit()
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        self.log = Path(self.dir.name) / 'logs' / 'foxglove.log'
        self.log.parent.mkdir()
        # Earlier lines of the run: they must not count.
        self.log.write_text(f'{self.OWN}\n{self.CHANGE}\n', encoding='utf-8')
        self.now, self.iconic, self.slept = 100.0, False, []

    def write(self, line):
        with self.log.open('a', encoding='utf-8') as f:
            f.write(line + '\n')

    def run_case(self, posted_at, windows_change=False, restore_line=None):
        """The app as overlay_restore.rs has it: it acted on the change DISPLAY_SETTLE_S after the
        post, and a minimize within RESTORE_SETTLE_S of that is restored as "(display change)"."""
        k, test = self.k, self
        acted = posted_at + k.DISPLAY_SETTLE_S

        class Win:
            def minimize(self, hwnd):
                test.iconic = True
                if windows_change or test.now - acted <= k.RESTORE_SETTLE_S:
                    test.iconic = False
                    test.write(test.CHANGE)

        def restore():
            line = restore_line or (self.OWN if self.iconic else self.NOTHING)
            if line == self.OWN:
                self.iconic = False
            self.write(line)
            return {'iconic': self.iconic, 'on_screen': not self.iconic}

        def sleep(s):
            self.slept.append(s)
            self.now += s

        check = k.Checks()
        # The fake window is read once: no real wait for a minimize that was undone at once.
        with unittest.mock.patch.object(k, 'wait', lambda read, pred, s: (bool(pred(read())), None)), \
                unittest.mock.patch('sys.stdout', io.StringIO()):
            k.api_restore_case(check, Win(), 1, self.dir.name, lambda: {'iconic': self.iconic}, restore,
                               posted_at, clock=lambda: self.now, sleep=sleep)
        return check.results

    def test_it_waits_out_both_settles_then_its_own_line_passes(self):
        self.assertEqual(self.run_case(posted_at=97.0), ['PASS', 'PASS'])
        self.assertEqual(self.slept, [10.5])  # 97 + 2.5 + 10 + 1 - 100

    def test_no_wait_once_the_settles_passed(self):
        self.assertEqual(self.run_case(posted_at=50.0), ['PASS', 'PASS'])
        self.assertEqual(self.slept, [])

    def test_nothing_to_restore_fails_both(self):
        self.assertEqual(self.run_case(posted_at=50.0, restore_line=self.NOTHING), ['FAIL', 'FAIL'])

    def test_a_display_change_that_restored_first_is_blocked(self):
        self.assertEqual(self.run_case(posted_at=50.0, windows_change=True), ['BLOCKED', 'BLOCKED'])

    def test_labkit_and_the_app_agree_on_the_settles(self):
        src = REPO / 'app' / 'src' / 'foxglove'
        settle = re.search(r'pub const SETTLE: Duration = Duration::from_millis\((\d+)\);',
                           (src / 'display_settle.rs').read_text(encoding='utf-8')).group(1)
        restore = re.search(r'pub const SETTLE: Duration = Duration::from_secs\((\d+)\);',
                            (src / 'overlay_restore.rs').read_text(encoding='utf-8')).group(1)
        self.assertEqual(self.k.DISPLAY_SETTLE_S, int(settle) / 1000)
        self.assertEqual(self.k.RESTORE_SETTLE_S, int(restore))

    def test_overlay_tray_runs_the_case_from_the_post(self):
        text = (LAB / 'overlay_tray.py').read_text(encoding='utf-8')
        posted = text.index('posted_at = time.monotonic()')
        self.assertLess(text.index("check('lab display change posted"), posted)
        self.assertLess(posted, text.index('api_restore_case(check, win, hwnd, cfg,'))


class LabDisplayChange(unittest.TestCase):
    """The display watcher's lab hook (#1189: an unchanged posted WM_DISPLAYCHANGE does nothing)."""

    def test_labkit_and_the_app_agree_on_the_message_and_the_line(self):
        k = labkit()
        rs = (REPO / 'app' / 'src' / 'foxglove' / 'overlay_restore.rs').read_text(encoding='utf-8')
        base, n = re.search(r'const LAB_DISPLAY_CHANGE: u32 = (0x[0-9A-Fa-f]+) \+ (0x[0-9A-Fa-f]+);', rs).groups()
        self.assertEqual(k.Windows.WM_LAB_DISPLAY_CHANGE, int(base, 16) + int(n, 16))
        line = re.search(r'const LAB_DISPLAY_CHANGE_LINE: &str =\s*"([^"]*)";', rs).group(1)
        self.assertEqual(k.LAB_DISPLAY_CHANGE_LINE, line)
        # The scripts count these in the log: the hook's line must not read as one of them.
        for piece in ('(display change)', 'restored to', 'error', 'failed', "can't", 'cannot', 'panick'):
            self.assertNotIn(piece, line.lower())

    def test_display_change_posts_the_hook_unless_told_not_to(self):
        k = labkit()
        win = object.__new__(k.Windows)  # no real window is looked for or posted to
        win.u = unittest.mock.Mock()
        win.find = lambda cls: [7]
        injected = []

        @contextlib.contextmanager
        def injecting(what):
            injected.append(what)
            yield

        with unittest.mock.patch.object(k, 'injecting', injecting):
            self.assertTrue(win.display_change())
            self.assertTrue(win.display_change(hook=False))
        self.assertEqual([c.args for c in win.u.PostMessageW.call_args_list],
                         [(7, k.Windows.WM_LAB_DISPLAY_CHANGE, 0, 0), (7, k.Windows.WM_DISPLAYCHANGE, 32, 0)])
        self.assertEqual(injected, ['display change (lab hook)', 'WM_DISPLAYCHANGE (lab hook)'])


if __name__ == '__main__':
    unittest.main()
