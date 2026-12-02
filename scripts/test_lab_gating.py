"""The lab cases that launch Foxglove refuse to run without On-call's OK (#618): the soak and the
overlay/tray cases exit 2 (BLOCKED) before anything starts when FOXGLOVE_APP_OK isn't 1, and every
labkit.App does the same. Nothing here launches anything.

    python -m unittest scripts/test_lab_gating.py
"""
import os
import subprocess
import sys
import unittest
from pathlib import Path

LAB = Path(__file__).resolve().parent / 'lab'
# --app and --lab must name files that exist (#618 follow-up); any will do, as nothing gets launched.
SOME_EXE = sys.executable


def run(script, *args):
    env = {k: v for k, v in os.environ.items() if k != 'FOXGLOVE_APP_OK'}
    env.setdefault('APPDATA', str(Path.home()))
    env.setdefault('USERNAME', 'test')
    return subprocess.run([sys.executable, str(LAB / script), *args], capture_output=True, text=True,
                          env=env, cwd=LAB, timeout=60, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))


class AppLaunchesNeedOnCall(unittest.TestCase):
    def test_the_soak_refuses_without_the_ok(self):
        r = run('soak.py', '--app', SOME_EXE, '--lab', SOME_EXE)
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn('FOXGLOVE_APP_OK=1', r.stdout)

    def test_the_overlay_and_tray_cases_refuse_without_the_ok(self):
        r = run('overlay_tray.py', '--app', SOME_EXE, '--lab', SOME_EXE)
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn('RESULT BLOCKED', r.stdout)

    def test_the_lights_page_case_refuses_without_the_ok(self):
        r = run('lights_page.py', '--app', SOME_EXE, '--lab', SOME_EXE)
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn('FOXGLOVE_APP_OK=1', r.stdout)

    def test_the_release_gates_app_cases_refuse_without_the_ok(self):
        for script, args in (('release_art.py', ('--app', SOME_EXE, '--lab', SOME_EXE, '--out', 'nowhere')),
                             ('release_refuses.py', ('--release-app', SOME_EXE))):
            r = run(script, *args)
            self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
            self.assertIn('FOXGLOVE_APP_OK=1', r.stdout)

    def test_the_real_microphone_cases_refuse_without_their_own_switch(self):
        """#1526: without FOXGLOVE_LAB_REAL_MIC=1 the refusal exits 2 (BLOCKED). The case itself is
        never run here: a test must not be able to reach the real microphone."""
        os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
        sys.path.insert(0, str(LAB))
        try:
            import labkit
        finally:
            sys.path.pop(0)
        saved = os.environ.pop('FOXGLOVE_LAB_REAL_MIC', None)
        try:
            self.assertFalse(labkit.real_mic_ok())
            with self.assertRaises(SystemExit) as e:
                labkit.require_real_mic()
            self.assertEqual(e.exception.code, 2)
            os.environ['FOXGLOVE_LAB_REAL_MIC'] = '1'
            self.assertTrue(labkit.real_mic_ok())
            labkit.require_real_mic()
        finally:
            os.environ.pop('FOXGLOVE_LAB_REAL_MIC', None)
            if saved is not None:
                os.environ['FOXGLOVE_LAB_REAL_MIC'] = saved

    def test_only_the_microphone_cases_hand_the_switch_to_their_app(self):
        """#1526: labkit.App drops FOXGLOVE_LAB_REAL_MIC from the test app's environment unless the
        case passed real_mic=True and On-call set the switch. Nothing is started here."""
        os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
        sys.path.insert(0, str(LAB))
        try:
            import labkit
        finally:
            sys.path.pop(0)
        name = 'FOXGLOVE_LAB_REAL_MIC'
        saved = os.environ.pop(name, None)
        try:
            app = lambda **kw: labkit.App(SOME_EXE, Path('cfg'), **kw).env
            # Not set by On-call: no case hands it on, not even through its own env.
            self.assertNotIn(name, app())
            self.assertNotIn(name, app(real_mic=True))
            self.assertNotIn(name, app(env={name: '1'}, real_mic=True))
            os.environ[name] = '1'
            self.assertNotIn(name, app())
            self.assertNotIn(name, app(env={name: '1'}))
            self.assertEqual(app(real_mic=True)[name], '1')
            self.assertEqual(os.environ[name], '1', "the harness's own environment is left alone")
        finally:
            os.environ.pop(name, None)
            if saved is not None:
                os.environ[name] = saved
        # Only the two microphone cases opt in (labkit.py is where the argument is defined).
        askers = [p.name for p in sorted(LAB.glob('*.py'))
                  if p.name != 'labkit.py' and 'real_mic=' in p.read_text(encoding='utf-8')]
        self.assertEqual(askers, ['api_tools.py', 'mic_mute.py'])

    def test_no_lab_case_reaches_the_real_audio_without_the_switch(self):
        """#1526: a lab script reaches Core Audio only through coreaudio.ps1, and each script that
        names it asks for the microphone switch before its first call."""
        users = [p.name for p in sorted(LAB.glob('*.py'))
                 if not p.name.startswith('test_') and 'coreaudio.ps1' in p.read_text(encoding='utf-8')]
        self.assertEqual(users, ['api_tools.py', 'mic_mute.py'])
        mic = (LAB / 'mic_mute.py').read_text(encoding='utf-8')
        self.assertLess(mic.index('\nrequire_real_mic()'), mic.index("\noriginal_audio = audio('get')"))
        api = (LAB / 'api_tools.py').read_text(encoding='utf-8')
        body = api[api.index('with App('):]
        self.assertTrue(body[body.index("audio('"):].startswith("audio('get') if real_mic_ok() else []"),
                        'the first Core Audio read is behind the switch')

    def test_every_app_run_needs_the_ok(self):
        os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
        sys.path.insert(0, str(LAB))
        try:
            import labkit
        finally:
            sys.path.pop(0)
        saved = os.environ.pop('FOXGLOVE_APP_OK', None)
        try:
            with self.assertRaises(SystemExit) as e:
                with labkit.App(SOME_EXE, Path('.')):
                    self.fail('the app would have started')
            self.assertEqual(e.exception.code, 2)
        finally:
            if saved is not None:
                os.environ['FOXGLOVE_APP_OK'] = saved


if __name__ == '__main__':
    unittest.main()
