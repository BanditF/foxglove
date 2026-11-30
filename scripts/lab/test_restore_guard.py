"""Tests for restore_guard's process-wait and cleanup logic (no GUI, no keyboard).

- foxglove_running(): returns True only when Get-Process reports a non-zero count.
- main(lab_pid, app_pid, paths): waits for the lab's handle, then cleans up the test app, and starts Foxglove paths only when none is running (mocked kernel32).
- lights_left(lab_pid): says each thing the ended run had changed and not put back, and keeps the note
  until the log has it all.
- the give-up after GUARD_S says so, and stops, starts and writes nothing.
"""
import ctypes
import os
import subprocess
import sys
import tempfile
import unittest
import unittest.mock
from pathlib import Path

os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
sys.path.insert(0, str(Path(__file__).resolve().parent))

import labkit  # noqa: E402
import pc_away  # noqa: E402
import restore_guard as rg  # noqa: E402

GUARDS_NOTE = rg.lights_note  # the real one: the tests below put their own in its place


class MockKernel:
    """Minimal ctypes.windll.kernel32 mock for main's Windows-API calls.

    restore_guard opens lab first (returns truthy), then app (also returns truthy).
    WaitForSingleObject is called on lab first, then optionally on app. We use a counter
    to distinguish the two calls since both handles are truthy.
    """
    def __init__(self, lab_done=True, app_done=False):
        self.lab_done = lab_done
        self.app_done = app_done
        self._wait_count = 0
        # MagicMock accepts arbitrary attribute assignment (e.g. .restype/.argtypes) and is callable.
        self.OpenProcess = unittest.mock.MagicMock(return_value=True)
        self.TerminateProcess = unittest.mock.MagicMock()
        self.CloseHandle = unittest.mock.MagicMock()

        def wait_single(handle, timeout):
            """Return 0 for lab (first call), then based on app_done for subsequent calls."""
            self._wait_count += 1
            if self._wait_count == 1:
                return 0 if self.lab_done else rg.WAIT_TIMEOUT
            return 0 if self.app_done else rg.WAIT_TIMEOUT

        self.WaitForSingleObject = unittest.mock.MagicMock(side_effect=wait_single)


def windll(kernel):
    """ctypes.windll with `kernel` as its kernel32; made where there is none (the Linux CI runner)."""
    return unittest.mock.patch.object(ctypes, 'windll', unittest.mock.MagicMock(kernel32=kernel), create=True)


class FoxgloveRunning(unittest.TestCase):
    def test_zero_processes_returns_false(self):
        with unittest.mock.patch.object(subprocess, 'run', return_value=unittest.mock.Mock(
                stdout='0\n')):
            self.assertFalse(rg.foxglove_running())

    def test_empty_output_returns_false(self):
        with unittest.mock.patch.object(subprocess, 'run', return_value=unittest.mock.Mock(
                stdout='\n')):
            self.assertFalse(rg.foxglove_running())

    def test_nonzero_count_returns_true(self):
        with unittest.mock.patch.object(subprocess, 'run', return_value=unittest.mock.Mock(
                stdout=' 3\n')):
            self.assertTrue(rg.foxglove_running())


class OwnNote(unittest.TestCase):
    """The lights note in a temp folder, and what is said collected instead of logged."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix='restore-guard-test-')
        self.addCleanup(folder.cleanup)
        self.note, self.said = Path(folder.name) / 'note.txt', []
        self.logs = lambda line: True  # whether the log takes a line

        def say(line):
            self.said.append(line)
            return self.logs(line)
        for name, new in (('lights_note', lambda pid: str(self.note)), ('say', say)):
            p = unittest.mock.patch.object(rg, name, new)
            p.start()
            self.addCleanup(p.stop)


class LightsLeft(OwnNote):
    def test_both_files_name_the_same_note(self):
        self.assertEqual(Path(GUARDS_NOTE(4321)), labkit.lights_note(4321))

    def test_a_lab_crate_run_keeps_the_same_note_for_this_script(self):
        # `foxglove-lab run` notes what its steps change and starts this guard itself (changes.rs).
        source = Path(__file__).resolve().parents[2] / 'crates' / 'foxglove-lab' / 'src' / 'changes.rs'
        text = source.read_text(encoding='utf-8')
        for part in ('format!("foxglove-lab-lights-{pid}.txt")', '["TMPDIR", "TEMP", "TMP"]',
                     'golden_dir.join("../../scripts/lab/restore_guard.py")',
                     'guard.arg(script).arg(pid.to_string()).arg("0")'):
            self.assertIn(part, text)
        self.assertEqual(Path(GUARDS_NOTE(4321)).name, 'foxglove-lab-lights-4321.txt')

    def test_a_guard_with_no_test_app_and_no_paths_only_logs(self):
        self.note.write_text('Set the underglow back.\n', encoding='utf-8')
        kernel = MockKernel(lab_done=True)
        kernel.OpenProcess.side_effect = lambda access, inherit, pid: pid != 0  # no process 0 to open
        with windll(kernel), unittest.mock.patch.object(subprocess, 'Popen') as started, \
                unittest.mock.patch.object(subprocess, 'run') as ran:
            rg.main(12345, 0, [])
        self.assertEqual(self.said[-1], 'Set the underglow back.')
        for touched in (kernel.TerminateProcess, started, ran):
            touched.assert_not_called()

    def test_each_way_back_is_said_once_with_what_may_be_left_changed(self):
        self.note.write_text('Set zone 1 back.\nSet the underglow back.\n', encoding='utf-8')
        rg.lights_left(1)
        rg.lights_left(1)  # a second guard of the same run
        self.assertEqual(self.said[1:], ['Set zone 1 back.', 'Set the underglow back.'])
        for part in ('without putting back all it changed', 'writes nothing to the keyboard', 'its way back'):
            self.assertIn(part, self.said[0])
        self.assertFalse(self.note.exists())

    def test_the_note_goes_only_after_every_line_is_said(self):
        self.note.write_text('Set zone 1 back.\nSet the underglow back.\n', encoding='utf-8')
        there = []
        self.logs = lambda line: there.append(self.note.exists()) or True
        rg.lights_left(1)
        self.assertEqual((there, self.note.exists()), ([True, True, True], False))

    def test_a_note_the_log_did_not_take_stays(self):
        self.note.write_text('Set zone 1 back.\nSet the underglow back.\n', encoding='utf-8')
        for logs in (lambda line: False, lambda line: 'zone 1' not in line):
            self.said.clear()
            self.logs = logs
            rg.lights_left(1)
            self.assertEqual(self.said[1:], ['Set zone 1 back.', 'Set the underglow back.'])
            self.assertTrue(self.note.exists())

    def test_nothing_is_said_without_a_note_or_with_an_empty_one(self):
        rg.lights_left(1)
        self.note.write_text('\n', encoding='utf-8')
        rg.lights_left(1)
        self.assertEqual(self.said, [])

    def test_it_is_said_when_the_run_ended_even_if_nothing_else_is_left_to_do(self):
        self.note.write_text('Set the underglow back.\n', encoding='utf-8')
        with windll(MockKernel(lab_done=True, app_done=True)), \
                unittest.mock.patch.object(rg, 'foxglove_running', return_value=True):
            rg.main(12345, 67890, [])
        self.assertEqual(self.said[-1], 'Set the underglow back.')

    def test_giving_up_is_said_with_what_is_noted_and_keeps_the_note(self):
        for note, ways in ((None, []), ('Set the underglow back.\n', ['Not put back so far: Set the underglow back.'])):
            with self.subTest(note=note):
                self.said.clear()
                if note:
                    self.note.write_text(note, encoding='utf-8')
                with windll(MockKernel(lab_done=False)):
                    rg.main(12345, 67890, [])
                self.assertIn('Stopped waiting for a lab run after 3 hours.', self.said[0])
                self.assertIn('start it from the Start menu', self.said[0])
                self.assertEqual((self.said[1:], self.note.exists()), (ways, bool(note)))


class Log(unittest.TestCase):
    """The log itself, under a temp LOCALAPPDATA."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix='restore-guard-log-test-')
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.note = self.folder / 'note.txt'
        for p in (unittest.mock.patch.object(rg, 'lights_note', lambda pid: str(self.note)),
                  unittest.mock.patch.object(labkit, 'lights_note', lambda pid=None: self.note),
                  unittest.mock.patch.dict(os.environ, {'LOCALAPPDATA': str(self.folder)}),
                  unittest.mock.patch('sys.stdout')):
            p.start()
            self.addCleanup(p.stop)

    def test_every_item_a_killed_run_left_is_in_the_log_with_its_way_back(self):
        underglow = labkit.underglow_way_back([dict(on=False, hue=19, sat=100, brt=20, effect=1)] * 2)
        ways = [pc_away.HELD_WAY_BACK, underglow, labkit.right_way_back('the built-in 3')]
        for way in ways:
            labkit.lights_changing(way)
        rg.lights_left(1)
        log = (self.folder / 'Foxglove' / 'lab-restore.log').read_text(encoding='utf-8')
        said = [line.split(' ', 2)[2] for line in log.splitlines()]  # after the date and the time
        self.assertEqual(said, [rg.LEFT_CHANGED] + ways)
        for item in ('half may be left lit and held by the PC', 'off, colour hue 19 saturation 100, effect Breathe, '
                     'brightness 20', 'Right half picture', 'before the run it showed the built-in 3'):
            self.assertIn(item, log)
        self.assertFalse(self.note.exists())

    def test_a_killed_microphone_case_leaves_its_mute_and_volume_in_the_log(self):
        way = labkit.microphone_way_back([
            dict(role='console', id='a', name='Desk\nmic', muted=False, volume=0.8),
            dict(role='communications', id='b', name=None, muted=True, volume=0.5012)], 'C:/lab/audio.ps1')
        labkit.lights_changing(way, labkit.MICROPHONE_SAID)
        rg.lights_left(1)
        log = (self.folder / 'Foxglove' / 'lab-restore.log').read_text(encoding='utf-8')
        said = [line.split(' ', 2)[2] for line in log.splitlines()]
        self.assertEqual(said, [rg.LEFT_CHANGED, way])
        for item in ('default console microphone "Desk mic": not muted, volume 80%',
                     'default communications microphone "unnamed": muted, volume 50%',
                     '-File "C:/lab/audio.ps1" set console 0 0.8', '-File "C:/lab/audio.ps1" set communications 1 0.5012'):
            self.assertIn(item, way)

    def test_a_missing_microphone_reading_is_said_and_never_shown_as_zero(self):
        for original in ([], [dict(role='console', id=None, error='no device')]):
            way = labkit.microphone_way_back(original, 'C:/lab/audio.ps1')
            self.assertIn('no earlier reading', way)
            self.assertNotIn('volume 0', way)
            self.assertNotIn('audio.ps1', way)

    def test_a_log_that_cannot_be_written_is_told_apart_and_keeps_the_note(self):
        self.note.write_text('Set the underglow back.\n', encoding='utf-8')
        (self.folder / 'Foxglove').write_text('a file where the folder goes', encoding='utf-8')
        self.assertFalse(rg.log_line('a line'))
        rg.lights_left(1)
        self.assertTrue(self.note.exists())
        with unittest.mock.patch.dict(os.environ):
            del os.environ['LOCALAPPDATA']
            self.assertFalse(rg.log_line('a line'))


class MicrophoneCases(unittest.TestCase):
    """The two cases that drive the real microphone, read as text (neither is imported or run)."""

    def test_each_notes_the_way_back_before_the_first_change_and_drops_it_only_once_restored(self):
        lab = Path(rg.__file__).parent
        for name, first_change in (('mic_mute.py', 'set_mute(True)\n'),
                                   ('api_tools.py', "api.call('audio.inputs.set_mute', {'muted': want})")):
            with self.subTest(name):
                src = (lab / name).read_text(encoding='utf-8')
                noted = src.index('lights_changing(mic_back, MICROPHONE_SAID)')
                self.assertLess(noted, src.index(first_change, src.index('with App(')))
                self.assertEqual(src.count('lights_put_back(mic_back)'), 1)
                self.assertRegex(src, r'if back:\n +lights_put_back\(mic_back\)\n')


class MainCleanup(OwnNote):
    """Branches of main() when lab finishes normally (wait == 0)."""

    def test_foxglove_is_started_when_paths_and_not_running(self):
        """After cleaning up, Foxglove starts for each path when none is running."""
        kernel = MockKernel(lab_done=True, app_done=True)

        paths = ['C:/user/foxglove1.exe', 'C:/user/foxglove2.exe']
        with windll(kernel), \
                unittest.mock.patch.object(rg, 'foxglove_running', return_value=False), \
                unittest.mock.patch('subprocess.Popen') as popen_mock, \
                unittest.mock.patch('time.sleep'):
            rg.main(12345, 67890, paths)

        self.assertEqual(popen_mock.call_count, 2)
        args_list = [call[0][0] for call in popen_mock.call_args_list]
        self.assertIn(['C:/user/foxglove1.exe', '--tray'], args_list)  # #1528: no window opens
        self.assertIn(['C:/user/foxglove2.exe', '--tray'], args_list)
        for call in popen_mock.call_args_list:  # #1528: never with a lab run's local API name
            self.assertNotIn('FOXGLOVE_PIPE', {k.upper() for k in call[1]['env']})

    def test_foxglove_not_started_when_already_running(self):
        """If Foxglove is already running, paths are ignored even when provided."""
        kernel = MockKernel(lab_done=True, app_done=True)

        with windll(kernel), \
                unittest.mock.patch.object(rg, 'foxglove_running', return_value=True), \
                unittest.mock.patch('subprocess.Popen') as popen_mock:
            rg.main(12345, 67890, ['C:/user/foxglove.exe'])

        popen_mock.assert_not_called()

    def test_timeout_aborts_without_restart(self):
        """When lab times out, both handles are closed, the app is not terminated, nothing starts."""
        kernel = MockKernel(lab_done=False, app_done=True)

        with windll(kernel), \
                unittest.mock.patch.object(rg, 'foxglove_running', return_value=False), \
                unittest.mock.patch('subprocess.Popen') as popen_mock:
            rg.main(12345, 67890, ['C:/user/foxglove.exe'])

        popen_mock.assert_not_called()
        kernel.TerminateProcess.assert_not_called()
        self.assertEqual(kernel.CloseHandle.call_count, 2)


if __name__ == '__main__':
    unittest.main()
