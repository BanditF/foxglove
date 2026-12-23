"""scripts/run_limited.py: the gate's time limit on a test run (#2093)."""
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parent / 'run_limited.py'
NO_WINDOW = getattr(subprocess, 'CREATE_NO_WINDOW', 0)


def limited(seconds, code, env=None):
    base = {k: v for k, v in os.environ.items() if k != 'FOXGLOVE_TEST_LIMIT_S'}
    return subprocess.run([sys.executable, str(SCRIPT), str(seconds), sys.executable, '-c', code],
                          env={**base, **(env or {})}, capture_output=True, text=True, timeout=120,
                          creationflags=NO_WINDOW)


class RunLimitedTests(unittest.TestCase):
    def test_the_command_keeps_its_exit_code_and_output(self):
        r = limited(60, 'print("hello"); raise SystemExit(3)')
        self.assertEqual((r.returncode, r.stdout.strip()), (3, 'hello'), r.stderr)

    def test_a_hang_is_killed_with_what_it_started(self):
        with tempfile.TemporaryDirectory() as d:
            late = Path(d) / 'late'
            child = f'import time, pathlib; time.sleep(8); pathlib.Path({str(late)!r}).touch()'
            code = (f'import subprocess, sys, time; subprocess.Popen([sys.executable, "-c", {child!r}], '
                    f'creationflags={NO_WINDOW}); time.sleep(60)')
            start = time.monotonic()
            r = limited(3, code)
            self.assertEqual(r.returncode, 124, r.stderr)
            self.assertIn('process tree killed', r.stderr)
            self.assertLess(time.monotonic() - start, 45)
            time.sleep(max(0, 11 - (time.monotonic() - start)))
            self.assertFalse(late.exists(), 'the grandchild outlived the limit')

    def test_the_variable_replaces_the_limit(self):
        r = limited(60, 'import time; time.sleep(60)', {'FOXGLOVE_TEST_LIMIT_S': '2'})
        self.assertEqual(r.returncode, 124, r.stderr)


sys.path.insert(0, str(SCRIPT.parent))
import run_limited  # noqa: E402


def fake_proc(wait_effects):
    p = mock.Mock(pid=4242)
    p.wait.side_effect = wait_effects
    return p


class KillTreeTests(unittest.TestCase):
    def run_win(self, proc, run_effect):
        with mock.patch.object(run_limited.sys, 'platform', 'win32'), \
                mock.patch.object(run_limited.subprocess, 'run', side_effect=run_effect) as run:
            return run_limited.kill_tree(proc, grace=0.5), run

    def ok(self, code=0):
        return subprocess.CompletedProcess([], code)

    def test_success_path_is_one_taskkill_and_a_bounded_wait(self):
        proc = fake_proc([0])
        done, run = self.run_win(proc, [self.ok()])
        self.assertEqual(done, run_limited.TREE_KILLED)
        self.assertEqual(run.call_count, 1)
        proc.kill.assert_not_called()
        proc.wait.assert_called_once_with(timeout=0.5)

    def test_nonzero_taskkill_is_retried_once_then_the_process_is_killed(self):
        proc = fake_proc([0])
        done, run = self.run_win(proc, [self.ok(1), self.ok(1)])
        self.assertEqual(done, run_limited.ROOT_KILLED)
        self.assertEqual(run.call_count, 2)
        proc.kill.assert_called_once()

    def test_a_retry_that_works_needs_no_fallback(self):
        proc = fake_proc([0])
        done, run = self.run_win(proc, [self.ok(1), self.ok(0)])
        self.assertEqual(done, run_limited.TREE_KILLED)
        proc.kill.assert_not_called()

    def test_a_stalled_taskkill_is_given_up_on(self):
        stall = subprocess.TimeoutExpired('taskkill', 0.5)
        proc = fake_proc([0])
        done, run = self.run_win(proc, [stall, stall])
        self.assertEqual(done, run_limited.ROOT_KILLED)
        self.assertEqual(run.call_count, 2)
        proc.kill.assert_called_once()

    def test_a_missing_taskkill_falls_back_to_kill(self):
        proc = fake_proc([0])
        done, run = self.run_win(proc, FileNotFoundError('taskkill'))
        self.assertEqual(done, run_limited.ROOT_KILLED)
        proc.kill.assert_called_once()

    def test_a_process_that_will_not_die_is_reported_not_waited_on_forever(self):
        proc = fake_proc(subprocess.TimeoutExpired('x', 0.5))
        done, _ = self.run_win(proc, [self.ok(1), self.ok(1)])
        self.assertEqual(done, run_limited.NOT_CONFIRMED)

    def test_run_says_so_when_the_kill_is_unconfirmed(self):
        proc = mock.Mock(pid=77)
        proc.wait.side_effect = subprocess.TimeoutExpired('x', 1)
        with mock.patch.object(run_limited.subprocess, 'Popen', return_value=proc), \
                mock.patch.object(run_limited, 'kill_tree', return_value=run_limited.NOT_CONFIRMED), \
                mock.patch('sys.stderr') as err:
            self.assertEqual(run_limited.run(1, ['x']), 124)
        text = ''.join(c.args[0] for c in err.write.call_args_list)
        self.assertIn('could NOT confirm', text)
        self.assertNotIn('process tree killed', text)

    def run_message(self, state):
        proc = mock.Mock(pid=77)
        proc.wait.side_effect = subprocess.TimeoutExpired('x', 1)
        with mock.patch.object(run_limited.subprocess, 'Popen', return_value=proc), \
                mock.patch.object(run_limited, 'kill_tree', return_value=state), \
                mock.patch('sys.stderr') as err:
            self.assertEqual(run_limited.run(1, ['x']), 124)
        return ''.join(c.args[0] for c in err.write.call_args_list)

    def test_run_says_children_unconfirmed_after_a_root_only_kill(self):
        text = self.run_message(run_limited.ROOT_KILLED)
        self.assertIn('killed the process (pid 77) but could NOT confirm its children are gone', text)
        self.assertNotIn('process tree killed', text)

    def test_run_keeps_the_success_message(self):
        self.assertIn('process tree killed', self.run_message(run_limited.TREE_KILLED))

    def test_a_real_sleeper_is_killed(self):
        proc = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'],
                                creationflags=NO_WINDOW, start_new_session=sys.platform != 'win32')
        try:
            # the real taskkill (or killpg) did it: not the root-only fallback
            self.assertEqual(run_limited.kill_tree(proc, grace=20), run_limited.TREE_KILLED)
            self.assertIsNotNone(proc.poll())
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()


if __name__ == '__main__':
    unittest.main()
