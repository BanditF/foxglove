"""labkit's PowerShell time limit and App's way out. Fakes only: nothing is started or stopped.

    python -m unittest test_labkit_ps -v   # from scripts/lab/
"""
import subprocess
import sys
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import labkit  # noqa: E402

SLOW = subprocess.TimeoutExpired('powershell', 60)


class Ps(unittest.TestCase):
    def test_it_has_a_time_limit_and_does_not_answer_empty_when_it_passes(self):
        with mock.patch.object(subprocess, 'run', side_effect=SLOW) as run:
            with self.assertRaises(subprocess.TimeoutExpired):
                labkit.ps('anything')
        self.assertEqual(run.call_args.kwargs['timeout'], labkit.PS_TIMEOUT_S)

    def test_a_stop_that_times_out_is_said_not_raised(self):
        said = []
        with mock.patch.object(labkit, 'ps', side_effect=SLOW), \
                mock.patch.object(labkit, 'say_if_possible', said.append):
            labkit.kill('focus-timer')
        self.assertIn('focus-timer may still be running', said[0])

    def test_a_timeout_while_stopping_the_users_app_starts_it_again(self):
        app = labkit.App.__new__(labkit.App)
        app.plugins, app.release, app.exe = [], False, Path('foxglove.exe')
        slow = subprocess.TimeoutExpired('powershell', 60, output=b'C:\\Apps\\Foxglove\\foxglove.exe\r\n')
        back = []
        with mock.patch.object(labkit, 'require_app_ok', lambda: None), \
                mock.patch.object(labkit, 'require_lab_build', lambda exe: None), \
                mock.patch.dict(labkit.os.environ, {'FOXGLOVE_PIPE': ''}), \
                mock.patch.object(labkit, 'ps', side_effect=slow), mock.patch.object(labkit, 'give_back', back.append), \
                mock.patch.object(labkit, 'without_lab_builds', lambda paths: paths), \
                mock.patch.object(labkit, 'say_if_possible', lambda line: None):
            with self.assertRaises(subprocess.TimeoutExpired):
                app.__enter__()
        self.assertEqual(back, [['C:\\Apps\\Foxglove\\foxglove.exe']])


class SaidBeforeTimeout(unittest.TestCase):
    def test_bytes_text_and_nothing(self):
        for out, want in ((b'C:/a b/foxglove.exe\r\n\r\n', ['C:/a b/foxglove.exe']), ('x\ny\n', ['x', 'y']), (None, [])):
            self.assertEqual(labkit.said_before_timeout(subprocess.TimeoutExpired('powershell', 1, output=out)), want)


class WayOut(unittest.TestCase):
    def test_the_users_app_comes_back_even_when_stop_raises(self):
        app = labkit.App.__new__(labkit.App)
        app.stop, app.restore = mock.Mock(side_effect=RuntimeError('stop')), mock.Mock()
        with self.assertRaises(RuntimeError):
            app.__exit__(None, None, None)
        app.restore.assert_called_once()

    def test_an_unreadable_log_does_not_leave_the_test_app_running(self):
        app = labkit.App.__new__(labkit.App)
        app.proc = mock.MagicMock(**{'poll.return_value': 1})
        app.exit_report = mock.Mock(side_effect=PermissionError('log locked'))
        said = []
        with mock.patch.object(labkit, 'say_if_possible', said.append):
            try:
                app.stop()
            except PermissionError:
                self.fail('the report ended the stop')
            except Exception:  # what follows terminate() needs a real app
                pass
        self.assertIn('log locked', said[0])
        app.proc.terminate.assert_called_once()

    def test_an_unwritable_console_does_not_leave_the_test_app_running(self):
        app = labkit.App.__new__(labkit.App)
        app.proc = mock.MagicMock(**{'poll.return_value': 1})
        app.exit_report = lambda: 'exit 1'
        with mock.patch('builtins.print', side_effect=OSError('closed pipe')):
            try:
                app.stop()
            except OSError:
                self.fail('the message ended the stop')
            except Exception:  # what follows terminate() needs a real app
                pass
        app.proc.terminate.assert_called_once()


if __name__ == '__main__':
    unittest.main()
