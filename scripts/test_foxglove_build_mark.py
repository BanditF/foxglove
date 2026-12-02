"""A lab build of Foxglove (#1449) says so in its program file, and what reads that: a release build
is checked for it, and no script starts a lab build as the user's app. Nothing here starts a
Foxglove: the files are made-up bytes in a temp folder and every process start is a mock.

    python -m unittest discover -s scripts -p test_foxglove_build_mark.py
"""
import contextlib
import ctypes
import io
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import foxglove_build_mark as mark

SCRIPTS = Path(__file__).resolve().parent
REPO = SCRIPTS.parent
LAB = SCRIPTS / 'lab'
sys.path.insert(0, str(LAB))
os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
import labkit  # noqa: E402
import restore_guard  # noqa: E402

FIXTURES = {
    'on': b'MZ\x00' + mark.ON + b'\x00rest',
    'off': b'MZ\x00' + mark.OFF + b'\x00rest',
    'unmarked': b'MZ\x00 nothing here',
    'both': b'MZ\x00' + mark.OFF + b'\x00' + mark.ON + b'\x00',
}
LABS = ('on', 'both')


def run_main(*args):
    """main()'s exit code and what it printed."""
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        code = mark.main(['x', *args])
    return code, out.getvalue()


class Fixtures(unittest.TestCase):
    """One file per fixture, and `missing`, a path with no file."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.dir = Path(folder.name)
        self.exe = {}
        for name, data in FIXTURES.items():
            path = self.dir / f'{name}.exe'
            path.write_bytes(data)
            self.exe[name] = str(path)
        self.missing = str(self.dir / 'missing.exe')


class Marker(Fixtures):
    def test_only_a_file_with_the_on_line_is_a_lab_build(self):
        for name, path in self.exe.items():
            self.assertEqual(mark.is_lab_file(path), name in LABS, name)
        self.assertFalse(mark.is_lab_file(self.missing))

    def test_only_a_marked_build_that_is_no_lab_build_passes_for_a_release(self):
        self.assertIsNone(mark.release_problem(FIXTURES['off']))
        lab = 'it is a lab build. Build it again without --features lab-hooks, then check that file.'
        unsaid = ('it does not say which build it is. Build foxglove.exe from the current source, '
                  'then check that file.')
        self.assertEqual(mark.release_problem(FIXTURES['on']), lab)
        self.assertEqual(mark.release_problem(FIXTURES['both']), lab)
        self.assertEqual(mark.release_problem(FIXTURES['unmarked']), unsaid)
        self.assertEqual(mark.release_problem(b''), unsaid)

    def test_is_lab_answers_by_exit_code_and_prints_nothing(self):
        for name, path in self.exe.items():
            self.assertEqual(run_main('is-lab', path), (0 if name in LABS else 3, ''), name)
        self.assertEqual(run_main('is-lab', self.missing), (2, ''))
        # 1 is what a script that failed exits with, so it is no answer.
        self.assertNotIn(1, (mark.LAB, mark.UNKNOWN, mark.NOT_LAB))

    def test_release_ok_exits_0_only_for_a_new_ordinary_build(self):
        code, said = run_main('release-ok', self.exe['off'])
        self.assertEqual(code, 0)
        self.assertEqual(said.strip(), f"{self.exe['off']}: not a lab build")
        for name in ('on', 'both', 'unmarked'):
            code, said = run_main('release-ok', self.exe[name])
            self.assertEqual(code, 1, name)
            self.assertIn(self.exe[name], said)
        code, said = run_main('release-ok', self.missing)
        self.assertEqual(code, 1)
        self.assertTrue(said.startswith(f'{self.missing}: cannot be read ('), said)
        self.assertTrue(said.strip().endswith('). Check the path, then run this check again.'), said)

    def test_a_wrong_command_line_is_no_answer(self):
        for args in ((), ('is-lab',), ('other', self.exe['off']), ('is-lab', 'a', 'b')):
            self.assertEqual(run_main(*args)[0], 2, args)

    def test_it_answers_run_the_way_the_scripts_run_it(self):
        script = str(SCRIPTS / 'foxglove_build_mark.py')
        for name, code in (('on', 0), ('off', 3)):
            r = subprocess.run([sys.executable, '-I', script, 'is-lab', self.exe[name]], capture_output=True,
                               creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
            self.assertEqual((r.returncode, r.stdout, r.stderr), (code, b'', b''), name)


class Source(unittest.TestCase):
    def test_the_app_writes_these_markers(self):
        text = (REPO / 'app/src/foxglove/build_mark.rs').read_text(encoding='utf-8')
        found = dict(re.findall(
            r'#\[cfg\((not\(feature = "lab-hooks"\)|feature = "lab-hooks")\)\]\s*'
            r'pub const BUILD_MARK: &str = "([^"]+)";', text))
        self.assertEqual(found.get('feature = "lab-hooks"', '').encode(), mark.ON)
        self.assertEqual(found.get('not(feature = "lab-hooks")', '').encode(), mark.OFF)

    def test_no_other_code_spells_the_on_line(self):
        """A build without the feature must not carry it, from the app or a crate it links."""
        found = []
        for top in (REPO / 'app' / 'src', REPO / 'crates'):
            for folder, folders, files in os.walk(top):
                folders[:] = [f for f in folders if f != 'target']
                for name in files:
                    if name.endswith('.rs'):
                        path = Path(folder) / name
                        count = path.read_bytes().count(mark.ON)
                        found += [path.relative_to(REPO).as_posix()] * count
        self.assertEqual(found, ['app/src/foxglove/build_mark.rs'])

    def test_every_packaged_build_is_checked_before_it_is_packed(self):
        yml = (REPO / '.github/workflows/app.yml').read_text(encoding='utf-8')
        builds = [m.start() for m in re.finditer(r'cargo build --release', yml)]
        self.assertEqual(len(builds), 2)
        for at in builds:
            check = yml.find('foxglove_build_mark.py release-ok target/release/foxglove.exe', at)
            self.assertGreater(check, at)
            self.assertLess(check, yml.index('cargo wix --no-build', at))


class RestorePaths(Fixtures):
    """Every path that gives the user's Foxglove back leaves a lab build stopped and starts an
    ordinary one."""

    def paths(self):
        return [self.exe['on'], self.exe['off'], self.exe['unmarked']]

    def kept(self):
        return [self.exe['off'], self.exe['unmarked']]

    def log(self):
        """Where the restore guard logs inside `mocked`: in the test's own folder."""
        return self.dir / 'local' / 'Foxglove' / 'lab-restore.log'

    def logged(self):
        """The log's lines, each without the time it starts with."""
        lines = self.log().read_text(encoding='utf-8').splitlines()
        for line in lines:
            self.assertRegex(line, r'^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d \S')
        return [line[20:] for line in lines]

    def started(self, popen):
        for call in popen.call_args_list:
            self.assertEqual(call.args[0][1:], ['--tray'])
        return [call.args[0][0] for call in popen.call_args_list]

    @contextlib.contextmanager
    def mocked(self):
        """No process starts and nothing waits; yields (the mocked Popen, what was printed)."""
        out = io.StringIO()
        with mock.patch.dict(os.environ), mock.patch.object(subprocess, 'Popen') as popen, \
                mock.patch.object(labkit.time, 'sleep'), contextlib.redirect_stdout(out):
            os.environ.pop('FOXGLOVE_PIPE', None)
            os.environ['LOCALAPPDATA'] = str(self.dir / 'local')  # never the user's folder
            yield popen, out

    def test_give_back_starts_all_but_the_lab_build(self):
        with self.mocked() as (popen, out):
            self.assertEqual(labkit.give_back(self.paths()), self.kept())
        self.assertEqual(self.started(popen), self.kept())
        self.assertEqual(out.getvalue().splitlines(), [mark.refusal(self.exe['on'])])

    def test_a_lab_run_keeps_no_lab_build_to_start_again(self):
        app = labkit.App.__new__(labkit.App)
        app.plugins, app.exe = (), 'lab.exe'
        running = ['lab.exe', 'own.exe']
        with self.mocked() as (popen, out), \
                mock.patch.object(labkit, 'require_app_ok'), \
                mock.patch.object(labkit, 'ps', return_value='\n'.join(running)), \
                mock.patch.object(labkit.foxglove_build_mark, 'is_lab_file', lambda p: p == 'lab.exe'), \
                mock.patch.object(labkit.App, '_launch') as launch:
            app.__enter__()
        self.assertEqual(app.previous, ['own.exe'])  # what the restore guard is given too
        launch.assert_called_once_with()
        popen.assert_not_called()
        self.assertIn(mark.refusal('lab.exe'), out.getvalue())

    def test_a_lab_run_takes_only_a_lab_build_and_says_so_before_it_stops_anything(self):
        for exe in (self.exe['off'], self.exe['unmarked'], self.missing):
            app = labkit.App.__new__(labkit.App)
            app.plugins, app.exe = (), exe
            with self.mocked() as (popen, out),                     mock.patch.object(labkit, 'require_app_ok'),                     mock.patch.object(labkit, 'ps') as ps,                     mock.patch.object(labkit.App, '_launch') as launch,                     self.assertRaises(SystemExit) as ended:
                app.__enter__()
            self.assertEqual(ended.exception.code, 2, exe)
            ps.assert_not_called()  # the user's app was not stopped
            launch.assert_not_called()
            popen.assert_not_called()
            self.assertIn(f'BLOCKED: {exe} is not a lab build', out.getvalue())
            self.assertIn(labkit.LAB_BUILD_COMMAND, out.getvalue())
            self.assertIn('RESULT BLOCKED', out.getvalue())

    def failed_prints(self):
        """What a print raises with a closed pipe, and with a path its encoding cannot write."""
        return (OSError('closed pipe'), UnicodeEncodeError('cp1252', '\u2603', 0, 1, 'unwritable'))

    def test_a_print_that_fails_does_not_stop_the_give_back(self):
        for error in self.failed_prints():
            with self.mocked() as (popen, _), mock.patch('builtins.print', side_effect=error) as said:
                self.assertEqual(labkit.give_back(self.paths()), self.kept())
            said.assert_called_once()
            self.assertEqual(self.started(popen), self.kept())

    def enter(self, stopped, lab, print_error=None):
        """App.__enter__ where stopping Foxglove printed `stopped`; the App afterwards."""
        app = labkit.App.__new__(labkit.App)
        app.plugins, app.exe = (), lab
        with self.mocked() as (popen, _), \
                mock.patch.object(labkit, 'require_app_ok'), \
                mock.patch.object(labkit, 'ps', return_value=stopped), \
                mock.patch.object(labkit.foxglove_build_mark, 'is_lab_file', lambda p: p == lab), \
                mock.patch.object(labkit.App, '_launch') as launch, \
                (mock.patch('builtins.print', side_effect=print_error) if print_error
                 else contextlib.nullcontext()):
            app.__enter__()
        launch.assert_called_once_with()
        popen.assert_not_called()
        return app

    def test_a_lab_run_keeps_a_path_with_spaces_whole(self):
        own = r'C:\Made Up\Program Files\Foxglove\foxglove.exe'
        app = self.enter(f'lab.exe\r\n{own}\r\n', 'lab.exe')
        self.assertEqual(app.previous, [own])

    def test_a_print_that_fails_does_not_lose_the_app_to_give_back(self):
        for error in self.failed_prints():
            app = self.enter('lab.exe\nown.exe', 'lab.exe', print_error=error)
            self.assertEqual(app.previous, ['own.exe'])

    def test_the_lab_runs_restore_starts_and_checks_only_the_others(self):
        app = labkit.App.__new__(labkit.App)
        app.previous = self.paths()
        with self.mocked() as (popen, _), \
                mock.patch.object(labkit, 'ps', return_value='\n'.join(self.kept())):
            self.assertEqual(app.restore(), self.kept())
        self.assertEqual(self.started(popen), self.kept())

    def test_a_restore_with_only_a_lab_build_starts_nothing(self):
        app = labkit.App.__new__(labkit.App)
        app.previous = [self.exe['on']]
        with self.mocked() as (popen, _), mock.patch.object(labkit, 'ps') as ps:
            self.assertEqual(app.restore(), [])
        popen.assert_not_called()
        ps.assert_not_called()

    def guard(self, print_error=None):
        """restore_guard.main with neither process left to wait for and no Foxglove running."""
        windll = mock.MagicMock()
        windll.kernel32.OpenProcess.return_value = None
        with self.mocked() as (popen, out), \
                mock.patch.object(ctypes, 'windll', windll, create=True), \
                mock.patch.object(restore_guard, 'foxglove_running', return_value=False), \
                (mock.patch('builtins.print', side_effect=print_error) if print_error
                 else contextlib.nullcontext()):
            restore_guard.main(1, 2, self.paths())
        return self.started(popen), out.getvalue().splitlines()

    def test_the_restore_guard_starts_all_but_the_lab_build(self):
        self.assertEqual(self.guard(), (self.kept(), [mark.refusal(self.exe['on'])]))

    def test_the_restore_guard_restores_even_when_it_cannot_print(self):
        for error in self.failed_prints():
            self.assertEqual(self.guard(print_error=error)[0], self.kept())
        # The log has each one all the same.
        self.assertEqual(self.logged(), [mark.refusal(self.exe['on'])] * 2)

    def test_the_restore_guard_logs_the_lab_build_it_did_not_start(self):
        self.guard()
        self.assertEqual(self.logged(), [mark.refusal(self.exe['on'])])
        self.guard()  # a later run adds to it
        self.assertEqual(self.logged(), [mark.refusal(self.exe['on'])] * 2)

    def test_a_log_that_cannot_be_written_does_not_stop_the_restore(self):
        (self.dir / 'local').write_bytes(b'a file where the folder would be')
        self.assertEqual(self.guard(), (self.kept(), [mark.refusal(self.exe['on'])]))

    def test_with_no_local_app_data_folder_nothing_is_logged(self):
        with mock.patch.dict(os.environ), mock.patch('builtins.open') as opened:
            os.environ.pop('LOCALAPPDATA', None)
            restore_guard.log_line('a line')
        opened.assert_not_called()

    def test_the_restore_guard_looks_for_the_same_line(self):
        self.assertEqual(restore_guard.LAB_MARK, mark.ON)
        for name, path in self.exe.items():
            self.assertEqual(restore_guard.is_lab(path), name in LABS, name)
        self.assertFalse(restore_guard.is_lab(self.missing))


def quoted(path):
    """`path` as a PowerShell literal string."""
    return "'" + str(path).replace("'", "''") + "'"


class PowerShellPaths(Fixtures):
    RESTARTS = {LAB / 'sitting.ps1': '${p}', SCRIPTS / 'release-test.ps1': '${p}',
                SCRIPTS / 'ops' / 'demo-up.ps1': '${FoxgloveExe}'}

    def test_each_restart_asks_first_and_says_the_same_line(self):
        for script, name in self.RESTARTS.items():
            text = script.read_text(encoding='utf-8')
            self.assertIn('foxglove_build_mark.py', text, script.name)
            self.assertIn(f'"{mark.refusal(name)}"', text, script.name)
            asked = text.index(f'"{mark.refusal(name)}"')
            exe = name.replace('{', '').replace('}', '')
            starts = [text.find(w + exe, asked) for w in ('Start-Process -FilePath ', 'Start-Hidden -File ')]
            self.assertTrue([i for i in starts if i > asked], script.name)

    def test_an_install_that_cannot_ask_says_what_to_do(self):
        for script, option, name in (('dev-copy-in.ps1', '-NewExe', '$new'),
                                     ('demo-up.ps1', '-FoxgloveExe', '$FoxgloveExe')):
            text = (SCRIPTS / 'ops' / script).read_text(encoding='utf-8')
            self.assertIn(f'could not check whether {option} is a lab build: {name}. Check that the file '
                          'can be read and that python runs in this window, then run again.', text, script)

    def test_the_sittings_functions_exist_before_anything_can_end_it(self):
        """Its `finally` calls them, so an early failure must find them defined."""
        text = (LAB / 'sitting.ps1').read_text(encoding='utf-8')
        bodies = [m.start() for m in re.finditer(r'^try \{', text, re.M)]
        self.assertEqual(len(bodies), 1)
        for name in ('Step', 'Case', 'Quit-Foxglove', 'Test-LabBuild', 'Start-Foxglove'):
            found = re.search(r'^function ' + name + r'(?![\w-])', text, re.M)
            self.assertIsNotNone(found, name)
            self.assertLess(found.start(), bodies[0], name)

    @unittest.skipUnless(sys.platform == 'win32' and shutil.which('powershell'), 'needs Windows PowerShell')
    def test_the_release_summary_says_when_no_app_comes_back(self):
        """The give-back block of release-test.ps1, run with its two commands replaced."""
        text = (SCRIPTS / 'release-test.ps1').read_text(encoding='utf-8')
        found = re.search(r'^( *)\$startedAgain = 0$.*?^\1if \(\$running -and -not \$startedAgain\) \{.*?^\1\}',
                          text, re.S | re.M)
        self.assertIsNotNone(found)
        entry = ('release suite (the running Foxglove was a lab build and was not started again; start your '
                 'own Foxglove from the Start menu, then run again)')
        lab, own = r'C:\made-up\lab.exe', r'C:\made-up\own.exe'
        for running, started, blocked in (([lab], [], [entry]), ([lab, own], [own], []),
                                          ([own], [own], []), ([], [], [])):
            names = ', '.join(f"'{p}'" for p in running)
            code = '\n'.join([
                "$ErrorActionPreference = 'Stop'",
                f"function Test-LabBuild($p) {{ $p -eq '{lab}' }}",
                # A function comes before the command of the same name: nothing is started.
                'function Start-Process { param($FilePath, $ArgumentList) Write-Output "start $FilePath" }',
                f'$running = @({names})', '$blocked = @()', found.group(0),
                '$blocked | ForEach-Object { Write-Output "blocked $_" }'])
            r = subprocess.run(['powershell', '-NoProfile', '-NonInteractive', '-Command', code],
                               capture_output=True, text=True, timeout=60,
                               creationflags=subprocess.CREATE_NO_WINDOW)
            self.assertEqual(r.returncode, 0, r.stderr)
            said = r.stdout.splitlines()
            self.assertEqual([x for x in said if x.startswith('start ')], [f'start {p}' for p in started], said)
            self.assertEqual([x for x in said if x.startswith('blocked ')], [f'blocked {b}' for b in blocked], said)

    def test_a_wrong_lab_app_ends_a_runner_before_it_touches_the_users_app(self):
        """Where the question stands in each runner: before the first thing that stops, starts or
        drives the user's app."""
        for script, asked, touches in (
                (LAB / 'sitting.ps1', 'if (-not (Test-LabBuild $LabApp)) {',
                 ('build-slot.ps1', "Step 'HA0'", 'Start-Process python', '        Quit-Foxglove')),
                (SCRIPTS / 'release-test.ps1', 'if ($named -and -not $LabApp) {',
                 ('Push-Location $root', 'Get-Process -Name foxglove', 'Stop-Process', 'build-slot.ps1'))):
            text = script.read_text(encoding='utf-8')
            for touch in touches:
                self.assertLess(text.index(asked), text.index(touch, text.index('param(')), f'{script.name}: {touch}')

    @unittest.skipUnless(sys.platform == 'win32' and shutil.which('powershell'), 'needs Windows PowerShell')
    def test_a_wrong_lab_app_is_blocked_with_the_next_step(self):
        """Only the asking function and the check of -LabApp are taken out of each script and run,
        on the made-up files."""
        blocks = {
            LAB / 'sitting.ps1': r'^    if \(-not \$LabApp\) \{ \$LabApp = .*?(?=^    if \(-not \$Lab\) \{)',
            SCRIPTS / 'release-test.ps1': r'^\$named = \[bool\]\$LabApp$.*?^if \(\$named -and -not \$LabApp\) \{.*?^\}',
        }
        env = dict(os.environ, PATH=os.path.dirname(sys.executable) + os.pathsep + os.environ.get('PATH', ''))
        for script, pattern in blocks.items():
            text = script.read_text(encoding='utf-8')
            function = re.search(r'^function Test-LabBuild\(.*?^\}', text, re.S | re.M)
            block = re.search(pattern, text, re.S | re.M)
            self.assertIsNotNone(function, script.name)
            self.assertIsNotNone(block, script.name)
            for path, passes in ((self.exe['on'], True), (self.exe['off'], False),
                                 (self.exe['unmarked'], False), (self.missing, False)):
                code = '\n'.join([
                    "$ErrorActionPreference = 'Stop'", f'$root = {quoted(REPO)}',
                    'function Resolve-RepoPath($Path, $What) { if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) '
                    '{ throw "$What not found" }; $Path }',
                    f'$LabApp = {quoted(path)}', function.group(0), block.group(0), 'Write-Output "went on"'])
                r = subprocess.run(['powershell', '-NoProfile', '-NonInteractive', '-Command', code], env=env,
                                   capture_output=True, text=True, timeout=60,
                                   creationflags=subprocess.CREATE_NO_WINDOW)
                said = ' '.join(r.stdout.split())
                what = f'{script.name} {Path(path).name}: {r.stdout}{r.stderr}'
                self.assertEqual(r.returncode, 0 if passes else 2, what)
                self.assertEqual('went on' in said, passes, what)
                self.assertEqual('BLOCKED' in said, not passes, what)
                if not passes:  # the console may wrap a long line: spaces are left out of the comparison
                    self.assertIn(''.join(labkit.LAB_BUILD_COMMAND.split()), ''.join(r.stdout.split()), what)
                    self.assertIn('again', said, what)

    @unittest.skipUnless(sys.platform == 'win32' and shutil.which('powershell'), 'needs Windows PowerShell')
    def test_an_unusable_default_lab_app_only_leaves_the_gate_without_one(self):
        """No -LabApp named: the gate goes on, and its lab stages see no lab app."""
        text = (SCRIPTS / 'release-test.ps1').read_text(encoding='utf-8')
        function = re.search(r'^function Test-LabBuild\(.*?^\}', text, re.S | re.M).group(0)
        block = re.search(r'^\$named = \[bool\]\$LabApp$.*?^if \(\$named -and -not \$LabApp\) \{.*?^\}', text,
                          re.S | re.M).group(0)
        env = dict(os.environ, PATH=os.path.dirname(sys.executable) + os.pathsep + os.environ.get('PATH', ''))
        for found, left in ((self.exe['on'], self.exe['on']), (self.exe['off'], ''), (None, '')):
            answer = f'{quoted(found)}' if found else "throw 'not found'"
            code = '\n'.join(["$ErrorActionPreference = 'Stop'", f'$root = {quoted(REPO)}',
                              f'function Resolve-RepoPath($Path, $What) {{ {answer} }}', "$LabApp = ''",
                              function, block, 'Write-Output "lab app: $LabApp"'])
            r = subprocess.run(['powershell', '-NoProfile', '-NonInteractive', '-Command', code], env=env,
                               capture_output=True, text=True, timeout=60,
                               creationflags=subprocess.CREATE_NO_WINDOW)
            self.assertEqual((r.returncode, r.stdout.strip()), (0, f'lab app: {left}'.strip()), r.stderr)

    def test_the_copy_in_asks_before_it_changes_anything(self):
        text = (SCRIPTS / 'ops' / 'dev-copy-in.ps1').read_text(encoding='utf-8')
        self.assertIn("'..\\foxglove_build_mark.py') is-lab $new", text)
        self.assertLess(text.index('foxglove_build_mark.py\') is-lab'), text.index('DRY RUN (no -Apply'))

    @unittest.skipUnless(sys.platform == 'win32' and shutil.which('powershell'), 'needs Windows PowerShell')
    def test_the_question_as_each_script_asks_it(self):
        """Only the asking function is taken out of each script and run, on the made-up files."""
        asks = {LAB / 'sitting.ps1': ('Test-LabBuild', ['True', 'False', 'False']),
                SCRIPTS / 'release-test.ps1': ('Test-LabBuild', ['True', 'False', 'False']),
                SCRIPTS / 'ops' / 'demo-up.ps1': ('Get-LabAnswer', ['0', '3', '2'])}

        env = dict(os.environ, PATH=os.path.dirname(sys.executable) + os.pathsep + os.environ.get('PATH', ''))
        for script, (function, answers) in asks.items():
            found = re.search(r'^([ \t]*)function ' + function + r'\(.*?^\1\}', script.read_text(encoding='utf-8'),
                              re.S | re.M)
            self.assertIsNotNone(found, script.name)
            calls = [f'{function} {quoted(p)}' for p in (self.exe['on'], self.exe['off'], self.missing)]
            code = '; '.join(["$ErrorActionPreference = 'Stop'", f'$root = {quoted(REPO)}', '$script:Root = $root',
                              found.group(0), *calls])
            r = subprocess.run(['powershell', '-NoProfile', '-NonInteractive', '-Command', code], env=env,
                               capture_output=True, text=True, timeout=60,
                               creationflags=subprocess.CREATE_NO_WINDOW)
            self.assertEqual(r.stdout.split(), answers, f'{script.name}: {r.stderr}')


if __name__ == '__main__':
    unittest.main()
