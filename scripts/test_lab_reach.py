"""A lab app reaches no real device, no switch from the shell and no local API name but its own
unless its case says so (#1528). Nothing here launches anything or opens a device.

    python -m unittest scripts/test_lab_reach.py
"""
import os
import re
import sys
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parent
LAB = SCRIPTS / 'lab'
SOME_EXE = sys.executable

os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
sys.path.insert(0, str(SCRIPTS))
sys.path.insert(0, str(LAB))
try:
    import check_lab_reach
    import lab_env
    import labkit
finally:
    sys.path.remove(str(LAB))
    sys.path.remove(str(SCRIPTS))

KEYBOARD, LIGHTS, MIC = 'FOXGLOVE_LAB_REAL_KEYBOARD', 'FOXGLOVE_LAB_REAL_LIGHTS', 'FOXGLOVE_LAB_REAL_MIC'
WINDOWS, TRAY = 'FOXGLOVE_LAB_REAL_WINDOWS', 'FOXGLOVE_LAB_REAL_TRAY'


class Shell:
    """os.environ with `names` set or taken out, put back after."""

    def __init__(self, **names):
        self.names = names

    def __enter__(self):
        self.saved = {k: os.environ.get(k) for k in self.names}
        for k, v in self.names.items():
            os.environ.pop(k, None)
            if v is not None:
                os.environ[k] = v

    def __exit__(self, *_):
        for k, v in self.saved.items():
            os.environ.pop(k, None)
            if v is not None:
                os.environ[k] = v


def scripts_with(text):
    return [p.name for p in sorted(LAB.glob('*.py'))
            if p.name not in ('labkit.py', 'lab_env.py') and not p.name.startswith('test_')
            and text in p.read_text(encoding='utf-8')]


class DeviceSwitches(unittest.TestCase):
    def test_a_device_case_refuses_without_its_own_switch(self):
        every = {KEYBOARD, LIGHTS, MIC, WINDOWS, TRAY}
        for name, ok, require in ((KEYBOARD, labkit.real_keyboard_ok, labkit.require_real_keyboard),
                                  (LIGHTS, labkit.real_lights_ok, labkit.require_real_lights),
                                  (WINDOWS, labkit.real_windows_ok, labkit.require_real_windows),
                                  (TRAY, labkit.real_tray_ok, labkit.require_real_tray)):
            with Shell(**dict.fromkeys(every)):
                self.assertFalse(ok())
                with self.assertRaises(SystemExit) as e:
                    require()
                self.assertEqual(e.exception.code, 2)
                for other in every - {name}:  # one switch never stands for another
                    os.environ[other] = '1'
                self.assertFalse(ok())
                os.environ[name] = 'true'  # only 1 counts
                self.assertFalse(ok())
                os.environ[name] = '1'
                self.assertTrue(ok())
                require()

    def test_a_switch_reaches_the_app_only_when_asked_and_set(self):
        app = lambda **kw: labkit.App(SOME_EXE, Path('cfg'), **kw).env
        flags = {'real_keyboard': KEYBOARD, 'real_lights': LIGHTS, 'real_mic': MIC,
                 'real_windows': WINDOWS, 'real_tray': TRAY}
        self.assertEqual(flags, lab_env.OPT_IN)
        with Shell(**dict.fromkeys(flags.values())):
            for flag, name in flags.items():
                self.assertNotIn(name, app())
                self.assertNotIn(name, app(**{flag: True}))
                self.assertNotIn(name, app(env={name: '1'}, **{flag: True}))
        with Shell(**dict.fromkeys(flags.values(), '1')):
            self.assertFalse(set(flags.values()) & set(app()))
            for flag, name in flags.items():
                env = app(**{flag: True})
                self.assertEqual(env[name], '1')
                self.assertFalse((set(flags.values()) - {name}) & set(env), 'one class never opens another')
                self.assertNotIn(name, app(env={name: '1'}))
            self.assertEqual(os.environ[KEYBOARD], '1', "the harness's own environment is left alone")
        with Shell(**{KEYBOARD: 'yes'}):
            self.assertNotIn(KEYBOARD, app(real_keyboard=True))
        with self.assertRaises(TypeError):
            lab_env.child_env({}, 'cfg', 'pipe', real_devices=True)

    def test_a_hidden_desktop_launch_gets_the_window_switch_and_never_the_trays(self):
        for shell in ({}, {WINDOWS: '0', TRAY: '1'}):
            env = lab_env.child_env(shell, 'cfg', 'pipe', hidden_desktop=True)
            self.assertEqual(env[WINDOWS], '1')
            self.assertNotIn(TRAY, env)
            self.assertNotIn(WINDOWS, lab_env.child_env(shell, 'cfg', 'pipe'))
        # Only a launch onto the lab's own desktop says so.
        self.assertEqual(scripts_with('hidden_desktop=True'), ['uia_start.py'])
        uia = (LAB / 'uia_start.py').read_text(encoding='utf-8')
        self.assertIn('launcher = started[\'launcher\'] = hidden_ps(launch_script(', uia)

    def test_the_cases_that_use_the_users_desktop(self):
        """Each case that asks for windows or the tray icon on the user's desktop is listed here,
        and asks On-call's switch before anything starts."""
        windows = ['broadcast.py', 'overlay_tray.py', 'soak.py']
        self.assertEqual(scripts_with('real_windows='), windows)
        self.assertEqual(scripts_with('real_tray=True'), ['overlay_tray.py'])
        for name, require, flag in [(n, 'require_real_windows()', 'real_windows=') for n in windows] + [
                ('overlay_tray.py', 'require_real_tray()', 'real_tray=True')]:
            text = (LAB / name).read_text(encoding='utf-8')
            self.assertRegex(text, r'\n\s*' + re.escape(require), name)
            self.assertLess(text.index(require + '  #'), text.index(flag), name)
        # broadcast.py opens a window only for the person using real OBS.
        broadcast = (LAB / 'broadcast.py').read_text(encoding='utf-8')
        self.assertIn('if args.real_obs:\n    require_real_windows()', broadcast)
        self.assertIn('real_windows=args.real_obs', broadcast)

    def test_the_cases_that_use_a_real_device(self):
        """Each case that hands a switch to its app is listed here, and asks On-call's switch
        before anything starts (api_tools.py blocks only its own two device checks)."""
        keyboard = ['api_tools.py', 'broadcast.py', 'labkit.py', 'leases.py', 'lights_page.py', 'mic_mute.py',
                    'overlay_tray.py', 'pc_away.py', 'plugin_actions.py', 'polarity_push.py', 'pomodoro.py',
                    'release_art.py', 'resilience.py', 'restart_parity.py', 'slot_read.py', 'soak.py',
                    'wallpaper_follow.py']
        askers = sorted(scripts_with('real_keyboard=True') + ['labkit.py'])
        self.assertEqual(askers, keyboard)
        for name in set(keyboard) - {'api_tools.py', 'labkit.py'}:
            text = (LAB / name).read_text(encoding='utf-8')
            self.assertRegex(text, r'\n\s*require_real_keyboard\(\)', name)
            self.assertLess(text.index('require_real_keyboard()  #'), text.index('real_keyboard=True'), name)
        self.assertEqual(scripts_with('real_lights=True'), ['api_tools.py'])
        api = (LAB / 'api_tools.py').read_text(encoding='utf-8')
        self.assertLess(api.index('if real_lights_ok():'), api.index("'pc_lighting.set_zone'"))
        self.assertIn('if not real_keyboard_ok():', api)
        # The lab tool talks to the real keyboard itself: its case asks too.
        self.assertRegex((LAB / 'right_redraws.py').read_text(encoding='utf-8'), r'\n\s*require_real_keyboard\(\)')


class ShellSwitches(unittest.TestCase):
    def test_no_widening_switch_comes_from_the_shell(self):
        shell = {'PATH': 'p', 'FOXGLOVE_VIA_WRITES': '1', 'foxglove_via_writes': '1', 'FOXGLOVE_DEV_UNSIGNED_PLUGINS': '1',
                 'FOXGLOVE_FLASH_HISTORY': 'x', 'HIDEOUT_ANYTHING': '1', 'FOXGLOVE_TRACE_REPAINT': '1',
                 'FOXGLOVE_CONFIG_DIR': 'the-users', 'FOXGLOVE_PIPE': 'the-users', KEYBOARD: '1'}
        env = lab_env.child_env(shell, 'cfg', 'own')
        self.assertEqual(env, {'PATH': 'p', 'FOXGLOVE_TRACE_REPAINT': '1', 'FOXGLOVE_CONFIG_DIR': 'cfg',
                               'FOXGLOVE_APP_OK': '1', 'FOXGLOVE_PIPE': 'own'})
        # A case that needs one names it in its own env; what the harness sets still wins.
        env = lab_env.child_env(shell, 'cfg', 'own', {'FOXGLOVE_VIA_WRITES': '1', 'FOXGLOVE_PIPE': 'other',
                                                      'FOXGLOVE_CONFIG_DIR': 'other'})
        self.assertEqual(env['FOXGLOVE_VIA_WRITES'], '1')
        self.assertEqual((env['FOXGLOVE_PIPE'], env['FOXGLOVE_CONFIG_DIR']), ('own', 'cfg'))

    def test_the_app_gets_the_built_environment(self):
        with Shell(FOXGLOVE_VIA_WRITES='1', HIDEOUT_LAB_TEST='1'):
            env = labkit.App(SOME_EXE, Path('cfg')).env
            self.assertNotIn('FOXGLOVE_VIA_WRITES', env)
            self.assertNotIn('HIDEOUT_LAB_TEST', env)
            self.assertEqual(env['FOXGLOVE_PIPE'], labkit.PIPE)
            self.assertEqual(labkit.App(SOME_EXE, Path('cfg'), {'FOXGLOVE_VIA_WRITES': '1'}).env['FOXGLOVE_VIA_WRITES'], '1')

    def test_every_switch_the_sources_read_is_decided(self):
        check_lab_reach.self_test()
        files = check_lab_reach.rust_files()
        self.assertEqual(check_lab_reach.check_names(files), [])
        self.assertEqual(check_lab_reach.check_opens(files), [])


class OwnApiName(unittest.TestCase):
    def test_a_lab_app_serves_a_name_of_its_own(self):
        user = lab_env.user_pipe('Some User!')
        self.assertEqual(user, r'\\.\pipe\foxglove-SomeUser')
        a, b = lab_env.own_pipe('Some User!'), lab_env.own_pipe('Some User!')
        self.assertNotEqual(a, b)
        self.assertRegex(a[len(user):], r'^\.lab[0-9a-f]{16}$')  # the only shape the app serves beside its default
        self.assertTrue(labkit.PIPE.startswith(labkit.USER_PIPE + '.lab'))
        self.assertNotEqual(labkit.PIPE, labkit.USER_PIPE)

    def test_a_second_lab_app_is_refused_while_one_is_up(self):
        never = AssertionError('the refusal comes before any process is looked at')
        with Shell(FOXGLOVE_PIPE=labkit.PIPE), mock.patch.object(labkit, 'require_app_ok'),                 mock.patch.object(labkit, 'ps', side_effect=never),                 mock.patch.object(labkit.subprocess, 'Popen', side_effect=never):
            with self.assertRaises(RuntimeError):
                labkit.App(SOME_EXE, Path('cfg')).__enter__()

    def test_the_users_app_is_started_again_without_the_lab_name(self):
        with Shell(FOXGLOVE_PIPE=labkit.PIPE):
            self.assertNotIn('FOXGLOVE_PIPE', labkit.users_env())
            self.assertEqual(labkit.api_pipe(), labkit.PIPE)
        # A stale name of another run, left in the shell, never reaches the user's app either.
        stale = labkit.USER_PIPE + '.lab0123456789abcdef'
        with Shell(FOXGLOVE_PIPE=stale):
            self.assertNotIn('FOXGLOVE_PIPE', labkit.users_env())
            sys.path.insert(0, str(LAB))
            try:
                import restore_guard
            finally:
                sys.path.remove(str(LAB))
            self.assertNotIn('FOXGLOVE_PIPE', restore_guard.users_env())
            self.assertEqual(restore_guard.users_env(), labkit.users_env())

        with Shell(FOXGLOVE_PIPE=None):
            self.assertEqual(labkit.api_pipe(), labkit.USER_PIPE)
            own = {k: v for k, v in os.environ.items() if k != 'FOXGLOVE_LAB_REALDESK_HELD'}  # this run's lab chain
            self.assertEqual(labkit.users_env(), own)

    def test_every_restart_of_the_users_app_drops_the_lab_name(self):
        """The user's app is started again from its saved paths (`Popen([p`): always to the tray,
        so no window opens, and with users_env(). Only labkit.give_back and the restore guard do
        it, so the other scripts go through them, and a lab build is never started (#1449)."""
        starts = re.compile(r'subprocess\.Popen\(\[p\b[^\n]*')
        found = {p.name: starts.findall(p.read_text(encoding='utf-8')) for p in sorted(LAB.glob('*.py'))
                 if not p.name.startswith('test_')}
        found = {name: calls for name, calls in found.items() if calls}
        self.assertEqual(sorted(found), ['labkit.py', 'restore_guard.py'])
        for name, calls in found.items():
            self.assertEqual(len(calls), 1, name)
            self.assertRegex(calls[0], r"^subprocess\.Popen\(\[p, '--tray'\], env=(users_env\(\)|env\b)", name)
        self.assertIn('app.restore()', (LAB / 'soak.py').read_text(encoding='utf-8'))
        self.assertIn('give_back(previous)', (LAB / 'plugin_actions.py').read_text(encoding='utf-8'))
        # The PowerShell sittings give the app back the same way, after asking about a lab build.
        for path in (LAB / 'sitting.ps1', SCRIPTS / 'release-test.ps1'):
            text = path.read_text(encoding='utf-8')
            lines = [x for x in text.splitlines() if 'Start-Process -FilePath $p' in x]
            self.assertEqual(len(lines), 1, path.name)
            self.assertIn("-ArgumentList '--tray'", lines[0], path.name)
            self.assertLess(text.index('foxglove_build_mark.py'), text.index(lines[0]), path.name)

    def test_no_lab_script_names_the_users_api_itself(self):
        """Every client goes through labkit (api_pipe), so it asks the lab app while one runs."""
        literal = re.compile(r'pipe\\\\?foxglove-')
        named = [p.name for p in sorted(LAB.glob('*.py'))
                 if p.name != 'lab_env.py' and literal.search(p.read_text(encoding='utf-8'))]
        # The stand-in server takes only a name with a suffix; the hub case reads its own hub's name.
        self.assertEqual(named, ['fake_pipe_server.py', 'hideout_ux_run.py'])


if __name__ == '__main__':
    unittest.main()
