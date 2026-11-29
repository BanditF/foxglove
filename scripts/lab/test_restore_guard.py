"""Tests for restore_guard's process-wait and cleanup logic (no GUI, no keyboard).

- foxglove_running(): returns True only when Get-Process reports a non-zero count.
- main(lab_pid, app_pid, paths): waits for the lab's handle, then cleans up the test app, and starts Foxglove paths only when none is running (mocked kernel32).
- lights_left(lab_pid): says once what the ended run had changed on the lights and not put back.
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
        for name, new in (('lights_note', lambda pid: str(self.note)), ('say', self.said.append)):
            p = unittest.mock.patch.object(rg, name, new)
            p.start()
            self.addCleanup(p.stop)


class LightsLeft(OwnNote):
    def test_both_files_name_the_same_note(self):
        self.assertEqual(Path(GUARDS_NOTE(4321)), labkit.lights_note(4321))

    def test_each_way_back_is_said_once_with_what_may_be_left_changed(self):
        self.note.write_text('Set zone 1 back.\nSet the underglow back.\n', encoding='utf-8')
        rg.lights_left(1)
        rg.lights_left(1)  # a second guard of the same run
        self.assertEqual(self.said[1:], ['Set zone 1 back.', 'Set the underglow back.'])
        for part in ('without putting the lights back', 'underglow colour', 'held by the PC'):
            self.assertIn(part, self.said[0])
        self.assertFalse(self.note.exists())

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

    def test_a_run_that_has_not_ended_keeps_its_note(self):
        self.note.write_text('Set the underglow back.\n', encoding='utf-8')
        with windll(MockKernel(lab_done=False)):
            rg.main(12345, 67890, [])
        self.assertEqual((self.said, self.note.exists()), ([], True))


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
