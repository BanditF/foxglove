"""What labkit keeps of a lab run's temp folder before removing it (#1540). Files only, all of them
inside one TemporaryDirectory: no app, no window, no device.

    python -m unittest test_temp_evidence -v   (from scripts/lab)
"""
import io
import os
import shutil
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)

import labkit  # noqa: E402

TOKEN = 'abcdefgh0123456789abcdef'
EVIDENCE = (
    'config/logs/foxglove.log', 'config/logs/foxglove.log.1',
    'config/plugins/com.example.broadcast/plugin.log',
    'config/panel.pbm', 'config/last.pbm',
    'config/art/kept-0000abcd.bin',
    'config/rb-1/report.json', 'config/rb-1/junit.xml', 'config/rb-1/captures/right.png',
    'lab-2/report.json',
    'uia-tree.json',
)
NOT_EVIDENCE = (
    'config/foxglove.toml', 'config/keymap-board.studio', 'config/readback.toml',
    'config/art/pushed.bin', 'config/plugins/com.example.broadcast/data/settings.json',
    'wallpaper_engine/config.json',
)


class TempEvidence(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.repo, temp = root / 'repo', root / 'temp'
        self.repo.mkdir()
        temp.mkdir()
        for target, name, value in ((labkit, 'REPO', self.repo), (labkit, '_temp_folders', []),
                                    (labkit.atexit, 'register', mock.Mock()),
                                    (labkit.tempfile, 'tempdir', str(temp))):
            patch = mock.patch.object(target, name, value)
            patch.start()
            self.addCleanup(patch.stop)
        self.folder = labkit.temp_folder('foxglove-test-')
        self.kept = self.repo / 'lab-reports' / f'{self.folder.name}-kept'
        for name in EVIDENCE + NOT_EVIDENCE:
            self.write(name, name)
        self.write('config/foxglove.toml', f'[live_wallpaper]\ntoken = "{TOKEN}"\n')

    def write(self, name, text):
        path = self.folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding='utf-8')

    def remove(self, within=0.0):
        said = io.StringIO()
        with redirect_stdout(said):
            labkit.remove_temp_folders(within)
        return said.getvalue()

    def copied(self):
        return sorted(f.relative_to(self.kept).as_posix() for f in self.kept.rglob('*') if f.is_file())

    def whole(self):
        return all((self.folder / name).is_file() for name in EVIDENCE + NOT_EVIDENCE)

    def test_the_evidence_is_kept_and_no_settings_file(self):
        said = self.remove()
        self.assertEqual(self.copied(), sorted(EVIDENCE))
        self.assertEqual((self.kept / 'config/panel.pbm').read_text(encoding='utf-8'), 'config/panel.pbm')
        self.assertIn(str(self.kept), said)
        self.assertFalse(self.folder.exists())

    def test_nothing_holding_a_token_or_ticket_is_copied(self):
        held = {'config/logs/foxglove.log': f'asked with {TOKEN}\n',  # the settings' value, unnamed
                'lab-2/report.json': '{"foxglove_ticket": "0123456789abcdef"}',
                'uia-tree.json': '{"name": "token: zyxwvuts98765432"}'}
        for name, text in held.items():
            self.write(name, text)
        said = self.remove()
        self.assertEqual(self.copied(), sorted(set(EVIDENCE) - set(held)))
        self.assertTrue(self.whole(), 'the only copy of a withheld file stays')
        self.assertIn(str(self.folder), said)
        for name in held:
            self.assertIn(name, said)
        self.assertNotIn(TOKEN, said)

    def test_a_failed_copy_keeps_the_whole_folder(self):
        write = Path.write_bytes

        def full(path, data):
            if path.name == 'plugin.log':
                raise OSError(28, 'No space left on device')
            return write(path, data)

        with mock.patch.object(Path, 'write_bytes', full):
            said = self.remove()
        self.assertTrue(self.whole())
        self.assertIn(str(self.folder), said)
        self.assertIn('No space left', said)

    def test_a_subfolder_that_cannot_be_listed_keeps_the_whole_folder(self):
        scandir = os.scandir

        def denied(path='.'):
            if Path(path).name == 'rb-1':
                raise PermissionError(13, 'Access is denied', str(path))
            return scandir(path)

        with mock.patch.object(os, 'scandir', denied):
            said = self.remove()
        self.assertTrue(self.whole())
        self.assertIn(str(self.folder), said)

    def test_a_report_folder_without_its_report_keeps_the_captures(self):
        (self.folder / 'config/rb-1/report.json').unlink()
        (self.folder / 'config/rb-1/junit.xml').unlink()
        captures = ('config/rb-9/case-0.actual.png', 'lab-7/case-1.diff.PNG')
        for name in captures + ('config/plugins/com.example.broadcast/icon.png',
                                'wallpaper_engine/projects/myprojects/a/keyboard/left.png'):
            self.write(name, name)
        self.remove()
        self.assertEqual(self.copied(), sorted(set(EVIDENCE + captures)
                                               - {'config/rb-1/report.json', 'config/rb-1/junit.xml'}))

    def link(self, name, to):
        """A folder link inside the temp folder: a junction on Windows, which needs no rights."""
        path = self.folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        if os.name == 'nt':
            import _winapi
            _winapi.CreateJunction(str(to), str(path))
        else:
            os.symlink(to, path, target_is_directory=True)

    def outside(self):
        out = self.repo.parent / 'outside'
        out.mkdir()
        (out / 'users.log').write_text('not this run\n', encoding='utf-8')
        (out / 'report.json').write_text('{}', encoding='utf-8')
        return out

    def test_nothing_is_copied_through_a_link(self):
        out = self.outside()
        for name in ('config/logs/linked', 'config/rb-1/linked', 'linked'):
            self.link(name, out)
        said = self.remove()
        self.assertEqual(self.copied(), sorted(EVIDENCE))
        self.assertIn('config/logs/linked', said)
        self.assertFalse(self.folder.exists())
        self.assertEqual(sorted(f.name for f in out.iterdir()), ['report.json', 'users.log'],
                         'what a link leads to stays')

    def test_a_linked_logs_folder_is_not_read(self):
        shutil.rmtree(self.folder / 'config/logs')
        self.link('config/logs', self.outside())
        self.remove()
        self.assertEqual(self.copied(), sorted(f for f in EVIDENCE if not f.startswith('config/logs/')))

    def test_a_temp_folder_that_became_a_link_is_not_read(self):
        out = self.outside()
        shutil.rmtree(self.folder)
        self.link('.', out)  # '.' is the temp folder itself
        said = self.remove()
        self.assertFalse(self.kept.exists())
        self.assertIn('temp folder kept', said)
        self.assertTrue((out / 'users.log').is_file())

    def test_a_hard_link_keeps_the_whole_folder(self):
        log = self.folder / 'config/logs/other.log'
        os.link(self.outside() / 'users.log', log)
        said = self.remove()
        self.assertNotIn('config/logs/other.log', self.copied())
        self.assertTrue(self.whole())
        self.assertIn('hard link', said)

    def test_settings_that_cannot_be_listed_leave_nothing_copied(self):
        # The settings' folder holds the only name of the value that a log repeats.
        self.write('zz-locked/store.toml', f'token = "{TOKEN}"\n')
        (self.folder / 'config/foxglove.toml').write_text('', encoding='utf-8')
        self.write('config/logs/foxglove.log', f'asked with {TOKEN}\n')
        scandir = os.scandir

        def denied(path='.'):
            if Path(path).name == 'zz-locked':
                raise PermissionError(13, 'Access is denied', str(path))
            return scandir(path)

        with mock.patch.object(os, 'scandir', denied):
            said = self.remove()
        self.assertFalse(self.kept.exists(), 'nothing goes unchecked')
        self.assertTrue(self.whole())
        self.assertIn(str(self.folder), said)

    def test_a_folder_that_will_not_go_is_waited_for_and_said(self):
        for error in (FileNotFoundError(2, 'gone from under it'), PermissionError(13, 'in use')):
            with self.subTest(error=type(error).__name__):
                labkit._temp_folders[:] = [self.folder]
                clock = [0.0]

                def sleep(seconds):
                    clock[0] += seconds

                def tick():
                    clock[0] += 0.001  # so a loop that never sleeps still ends
                    return clock[0]

                with mock.patch.object(labkit.shutil, 'rmtree', side_effect=error) as rmtree, \
                        mock.patch.object(labkit.time, 'sleep', side_effect=sleep), \
                        mock.patch.object(labkit.time, 'monotonic', side_effect=tick):
                    said = self.remove(within=1.0)
                self.assertIn(f'temp folder left behind: {self.folder}', said)
                self.assertLess(rmtree.call_count, 10, 'it waits between tries')

    def test_a_folder_the_script_removed_itself_is_quiet(self):
        labkit.shutil.rmtree(self.folder)
        self.assertEqual(self.remove(), '')


if __name__ == '__main__':
    unittest.main()
