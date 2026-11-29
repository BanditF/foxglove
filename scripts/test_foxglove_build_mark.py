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
        self.assertIn('lab build', mark.release_problem(FIXTURES['on']))
        self.assertIn('lab build', mark.release_problem(FIXTURES['both']))
        self.assertIn('no build marker', mark.release_problem(FIXTURES['unmarked']))
        self.assertIn('no build marker', mark.release_problem(b''))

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
        self.assertIn('cannot be read', said)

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
            yield popen, out

    def test_give_back_starts_all_but_the_lab_build(self):
        with self.mocked() as (popen, out):
            self.assertEqual(labkit.give_back(self.paths()), self.kept())
        self.assertEqual(self.started(popen), self.kept())
        self.assertEqual(out.getvalue().splitlines(), [mark.refusal(self.exe['on'])])

    def test_a_lab_run_keeps_no_lab_build_to_start_again(self):
        app = labkit.App.__new__(labkit.App)
        app.plugins = ()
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
        self.assertEqual(self.guard(print_error=OSError('no console'))[0], self.kept())

    def test_the_restore_guard_looks_for_the_same_line(self):
        self.assertEqual(restore_guard.LAB_MARK, mark.ON)
        for name, path in self.exe.items():
            self.assertEqual(restore_guard.is_lab(path), name in LABS, name)
        self.assertFalse(restore_guard.is_lab(self.missing))


class PowerShellPaths(Fixtures):
    RESTARTS = {LAB / 'sitting.ps1': '${p}', SCRIPTS / 'release-test.ps1': '${p}',
                SCRIPTS / 'ops' / 'demo-up.ps1': '${FoxgloveExe}'}

    def test_each_restart_asks_first_and_says_the_same_line(self):
        for script, name in self.RESTARTS.items():
            text = script.read_text(encoding='utf-8')
            self.assertIn('foxglove_build_mark.py', text, script.name)
            self.assertIn(f'"{mark.refusal(name)}"', text, script.name)
            asked = text.index(f'"{mark.refusal(name)}"')
            self.assertLess(asked, text.index('Start-Process -FilePath ' + name.replace('{', '').replace('}', ''), asked),
                            script.name)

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

        def quoted(path):
            return "'" + str(path).replace("'", "''") + "'"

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
