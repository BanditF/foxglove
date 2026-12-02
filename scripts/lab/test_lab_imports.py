"""The lab case scripts import the way they are really run: `python scripts/lab/<case>.py`.

Each one gets a fresh interpreter whose only added path is scripts/lab, which is what Python adds for
a script. Only the script's module-level imports run, in their order, so no case starts: nothing is
launched, stopped or asked of a device. The other tests put paths on sys.path themselves and so
cannot see an import that comes too early (#1565: appdata_redirect before labkit).

    python -m unittest test_lab_imports -v   # from scripts/lab/
"""
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

LAB = Path(__file__).resolve().parent
CASES = ('broadcast', 'lights_page', 'mic_mute', 'plugin_actions', 'pomodoro', 'resilience')

IMPORTS_ONLY = '''
import ast, sys
script, folder = sys.argv[1:]
sys.path[:] = [folder] + [p for p in sys.path if p]
tree = ast.parse(open(script, encoding='utf-8').read(), script)
imports = [n for n in tree.body if isinstance(n, (ast.Import, ast.ImportFrom))]
exec(compile(ast.Module(body=imports, type_ignores=[]), script, 'exec'), {'__name__': '__main__', '__file__': script})
'''


def run_imports(script, cwd):
    """`script`'s imports in a fresh isolated interpreter (-I: no PYTHONPATH, no current folder)."""
    env = {**os.environ, 'APPDATA': str(cwd)}  # labkit builds paths from it; the user's stay out of it
    return subprocess.run([sys.executable, '-I', '-B', '-c', IMPORTS_ONLY, str(script), str(LAB)],
                          capture_output=True, text=True, env=env, cwd=cwd, timeout=60, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))


class AsReallyRun(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)

    def test_every_case_imports(self):
        for name in CASES:
            with self.subTest(name):
                r = run_imports(LAB / f'{name}.py', self.tmp)
                self.assertEqual(r.returncode, 0, r.stderr)

    def test_an_import_from_scripts_before_labkit_is_caught(self):
        script = self.tmp / 'early.py'
        script.write_text('import appdata_redirect\nimport labkit\n', encoding='utf-8')
        r = run_imports(script, self.tmp)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("No module named 'appdata_redirect'", r.stderr)


if __name__ == '__main__':
    unittest.main()
