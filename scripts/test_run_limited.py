"""scripts/run_limited.py: the gate's time limit on a test run (#2093)."""
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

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


if __name__ == '__main__':
    unittest.main()
