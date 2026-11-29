"""Builds run at BelowNormal priority on half the processors (build-slot.ps1): the slot's process
drops to that class, what it starts inherits it, and leaving the slot puts the old class back;
CARGO_BUILD_JOBS is filled in unless already set. Window-free: hidden PowerShell processes only,
and no build slot is taken."""
import os
import subprocess
import sys
import unittest
from pathlib import Path

SLOT = Path(__file__).resolve().parent / 'build-slot.ps1'

SCRIPT = r'''
$ErrorActionPreference = 'Stop'
. '{slot}'
$me = Get-Process -Id $PID
$me.PriorityClass = 'Normal'
$was = Set-BuildPriority
$me.Refresh()
$own = $me.PriorityClass
$child = powershell -NoProfile -NonInteractive -Command '(Get-Process -Id $PID).PriorityClass.ToString()'
Restore-BuildPriority $was
$me.Refresh()
"$was,$own,$child,$($me.PriorityClass)"
'''

# A command run through the script, as a nested call: FOXGLOVE_BUILD_SLOT says a slot is already
# held, so no mutex is touched. The command stands in for cargo and prints what it was given.
PRINT_JOBS = "@([Environment]::ProcessorCount, $env:CARGO_BUILD_JOBS) -join ','"


def powershell(args, env=None):
    return subprocess.run(
        ['powershell', '-NoProfile', '-NonInteractive', *args], env=env,
        capture_output=True, text=True, timeout=120, creationflags=subprocess.CREATE_NO_WINDOW)


@unittest.skipUnless(sys.platform == 'win32', 'Windows PowerShell')
class BuildJobs(unittest.TestCase):
    def jobs_in_slot(self, preset=None):
        env = {k: v for k, v in os.environ.items() if k.upper() != 'CARGO_BUILD_JOBS'}
        env['FOXGLOVE_BUILD_SLOT'] = '0'
        if preset is not None:
            env['CARGO_BUILD_JOBS'] = preset
        out = powershell(['-ExecutionPolicy', 'Bypass', '-File', str(SLOT),
                          'powershell', '-NoProfile', '-NonInteractive', '-Command', PRINT_JOBS], env)
        self.assertEqual(out.returncode, 0, out.stderr)
        processors, jobs = out.stdout.strip().splitlines()[-1].split(',')
        return int(processors), jobs

    def test_unset_jobs_become_half_the_processors(self):
        processors, jobs = self.jobs_in_slot()
        self.assertEqual(jobs, str(max(1, processors // 2)))

    def test_jobs_already_set_are_kept(self):
        self.assertEqual(self.jobs_in_slot('3')[1], '3')


@unittest.skipUnless(sys.platform == 'win32', 'Windows priority classes')
class BuildPriority(unittest.TestCase):
    def test_slot_lowers_itself_and_its_children_then_restores(self):
        out = powershell(['-Command', SCRIPT.replace('{slot}', str(SLOT))])
        self.assertEqual(out.returncode, 0, out.stderr)
        self.assertEqual(out.stdout.strip().splitlines()[-1], 'Normal,BelowNormal,BelowNormal,Normal')


if __name__ == '__main__':
    unittest.main()
