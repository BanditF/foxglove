"""The Hideout lab checks' verdicts (#1003): flicker, flyout placement, drawn texts, manifests and
the FOXGLOVE_APP_OK gate. Window-free: nothing is launched and no pipe is opened.

    python -m unittest scripts/test_hideout_lab_checks.py
"""
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

LAB = Path(__file__).resolve().parent / 'lab'
os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
sys.path.insert(0, str(LAB))
import hideout_lab_checks as hl  # noqa: E402

STATE = {'main': {'nodes': [
    {'role': 'Tab', 'name': 'Focus timer, running', 'selected': True},
    {'role': 'Label', 'value': "Corsair's iCUE SDK file (iCUESDK.x64_2019.dll)"},
    {'role': 'TextInput', 'value': ''},
    {'role': 'Button', 'name': 'Choose file'},
]}, 'tray': {'menu': [{'text': 'Hideout', 'enabled': False}, {'text': 'Open Hideout', 'enabled': True}]}}


class NeedsHub(unittest.TestCase):
    """#1096: which lab modules ask for a newer hub (#1093 step 2), and finding a drawn node."""

    def test_hub_newer_than_served(self):
        self.assertTrue(hl.hub_newer('1.9'))
        self.assertTrue(hl.hub_newer('2.0'))
        self.assertFalse(hl.hub_newer('1.2'))
        self.assertFalse(hl.hub_newer('1.0'))
        self.assertFalse(hl.hub_newer('0.9'))
        self.assertFalse(hl.hub_newer('1.9.1'))
        self.assertFalse(hl.hub_newer(''))

    @unittest.skipIf(hl.tomllib is None, 'tomllib needs Python 3.11')
    def test_needs_hub_modules_reads_module_toml(self):
        with tempfile.TemporaryDirectory() as lab:
            for mid, hub in (('org.example.new', '1.9'), ('org.example.ok', '1.0')):
                d = Path(lab) / 'lab-modules' / mid
                d.mkdir(parents=True)
                (d / 'module.toml').write_text(
                    f'id = "{mid}"\nname = "{mid[12:].title()}"\nhub = "{hub}"\nfuture_key = 1\n',
                    encoding='utf-8')
            self.assertEqual(hl.needs_hub_modules(lab), {'org.example.new': 'New'})

    def test_node_finds_an_exact_text(self):
        s = {'main': {'nodes': [{'role': 'Button', 'name': 'Review', 'disabled': True},
                                {'role': 'Label', 'value': 'Update waiting for you'}]}}
        self.assertTrue(hl.node(s, 'Review')['disabled'])
        self.assertIsNotNone(hl.node(s, 'Update waiting for you'))
        self.assertIsNone(hl.node(s, 'Revie'))


class Verdicts(unittest.TestCase):
    def test_flicker_needs_no_visible_flyout_frame_and_the_main_window(self):
        quiet = {'rows': [{'t': 10, 'w': 'main', 'flyout_visible': False}], 'counts': {'flyout': 2}}
        self.assertTrue(hl.flicker_verdict(quiet, True)[0])
        self.assertFalse(hl.flicker_verdict(quiet, False)[0])
        flash = {'rows': [{'t': 10, 'flyout_visible': True}, {'t': 160, 'flyout_visible': True}], 'counts': {}}
        ok, why = hl.flicker_verdict(flash, True)
        self.assertFalse(ok)
        self.assertIn('150 ms', why)
        # #1076: the first click's flyout before the double click is allowed; after it, not.
        self.assertTrue(hl.flicker_verdict(flash, True, dbl_t=160)[0])
        ok, why = hl.flicker_verdict(flash, True, dbl_t=100)
        self.assertFalse(ok)
        self.assertIn('after the double click', why)

    def test_tray_event_time_and_click_latency(self):
        self.assertEqual(hl.tray_event_t({'tray': {'last': 'DoubleClick at 1234'}}, 'DoubleClick'), 1234)
        self.assertIsNone(hl.tray_event_t({'tray': {'last': 'Flyout(Rect { x: 1 }) at 9'}}, 'DoubleClick'))
        self.assertIsNone(hl.tray_event_t({}, 'DoubleClick'))
        frames = {'rows': [{'t': 90, 'flyout_visible': False}, {'t': 140, 'flyout_visible': True}]}
        self.assertEqual(hl.click_latency(frames, 100), 40)
        self.assertIsNone(hl.click_latency({'rows': []}, 100))

    def test_the_flyout_sits_against_the_taskbar_inside_the_work_area(self):
        mon, work = [0, 0, 1920, 1080], [0, 0, 1920, 1032]  # taskbar at the bottom
        self.assertTrue(hl.against_taskbar({'rect': [1500, 700, 1860, 1020], 'monitor': mon, 'work': work})[0])
        self.assertFalse(hl.against_taskbar({'rect': [1500, 300, 1860, 600], 'monitor': mon, 'work': work})[0])
        self.assertFalse(hl.against_taskbar({'rect': [1500, 800, 1860, 1070], 'monitor': mon, 'work': work})[0])
        top = [0, 48, 1920, 1080]
        self.assertTrue(hl.against_taskbar({'rect': [1500, 56, 1860, 400], 'monitor': mon, 'work': top})[0])
        self.assertFalse(hl.against_taskbar(None)[0])

    def test_texts_fields_and_the_tray_line(self):
        self.assertTrue(hl.has(STATE, 'Focus timer', prefix=True))
        self.assertTrue(hl.contains(STATE, 'iCUE SDK'))
        self.assertEqual(hl.field_after(STATE, "Corsair's iCUE SDK file (iCUESDK.x64_2019.dll)"), 2)
        self.assertIsNone(hl.field_after(STATE, 'Nothing'))
        self.assertEqual(hl.tray_status(STATE), 'Hideout')
        self.assertIsNone(hl.tray_status({'tray': {'menu': None}}))

    def test_a_tile_title_comes_from_its_accessible_name(self):
        self.assertEqual(hl.tile_title('Focus timer, 18:42, Focus · round 2 of 4'), 'Focus timer')
        self.assertEqual(hl.tile_title('Mic mute'), 'Mic mute')
        self.assertEqual(hl.tile_title(None), '')

    def test_manifest_names_and_exe_come_from_the_lab_folder(self):
        with tempfile.TemporaryDirectory() as d:
            m = Path(d) / 'lab-modules' / 'org.foxglove.focus-timer'
            m.mkdir(parents=True)
            (m / 'module.toml').write_text('id = "org.foxglove.focus-timer"\nname = "Focus timer"\n'
                                           'run = ["focus-timer.exe"]\n', encoding='utf-8')
            self.assertEqual(hl.manifest_names(d), {'org.foxglove.focus-timer': 'Focus timer'})
            self.assertEqual(hl.module_exe(d, 'org.foxglove.focus-timer'), m / 'focus-timer.exe')
            self.assertIsNone(hl.module_exe(d, 'org.foxglove.none'))

    def test_it_refuses_without_on_calls_ok(self):
        env = {k: v for k, v in os.environ.items() if k != 'FOXGLOVE_APP_OK'}
        r = subprocess.run([sys.executable, str(LAB / 'hideout_lab_checks.py'), '--app', sys.executable,
                            '--lab', str(LAB)], capture_output=True, text=True, env=env, cwd=LAB, timeout=60, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn('RESULT BLOCKED', r.stdout)


class QuietStartTests(unittest.TestCase):
    """G5: --start goes through quiet-launch.ps1 on a hidden desktop; window-free."""

    def test_tray_status_prefers_the_model_line(self):
        s = {'tray': {'line': 'Focus 18:42', 'menu': [{'text': 'Hideout'}]}}
        self.assertEqual(hl.tray_status(s), 'Focus 18:42')

    def test_launch_goes_through_quiet_launch_and_stop_by_desktop(self):
        script = hl.launch_script('hideout.exe', 'lab', 'ql-hlcabc123', {'HIDEOUT_LAB': '1'}, 60)
        self.assertIn('quiet-launch.ps1', script)
        self.assertIn('ql-hlcabc123', script)
        self.assertNotIn('-AllowRunning', script)
        self.assertIn('-AllowRunning', hl.launch_script('h.exe', 'lab', 'ql-hlcabc123', {}, 60, True))
        self.assertIn('-Stop', hl.stop_script('ql-hlcabc123'))

    def test_main_desktop_name_passes_quiet_launchs_pattern(self):
        import re
        src = (LAB / 'hideout_lab_checks.py').read_text(encoding='utf-8')
        self.assertIn("'ql-hlc' + os.urandom(3).hex()", src)
        self.assertTrue(re.fullmatch(r'ql-[a-z0-9]{4,24}', 'ql-hlc' + os.urandom(3).hex()))

    def test_seconds_out_of_range_is_refused(self):
        r = subprocess.run([sys.executable, str(LAB / 'hideout_lab_checks.py'), '--app', sys.executable,
                            '--lab', str(LAB), '--start', '--seconds', '5000'],
                           capture_output=True, text=True, cwd=LAB, timeout=60, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn('--seconds', r.stderr)

    def test_a_failed_start_keeps_the_launcher_text(self):
        h, polls = self._start(['refused: bad -DesktopName\n'])
        with self.assertRaises(RuntimeError) as c:
            h.start()
        self.assertIn('bad -DesktopName', str(c.exception))
        self.assertEqual(polls, [1], 'only the look for a hub that already answers')

    def _start(self, lines, answers=True):
        """A QuietHub whose launcher is a fake that prints `lines`; `polls` gets, per `state` poll,
        how many launcher lines had been read by then."""
        import io

        class Proc:
            stdout = io.StringIO(''.join(lines))
            def poll(self): return 1
            def wait(self, t=None): return 1
        h = hl.QuietHub('x.exe', str(LAB), 'shots', 'ql-hlcabc123', {})
        polls = []

        def do(*a, **k):
            polls.append(len(h.said) if polls else 1)
            return {'ok': answers and len(polls) > 1}
        h.do = do
        h.log = lambda: f'folder {h.lab}'
        orig = hl.hidden_ps
        hl.hidden_ps = lambda script: Proc()
        self.addCleanup(setattr, hl, 'hidden_ps', orig)
        return h, polls

    def test_start_polls_the_pipe_only_after_the_launcher_started_the_hub(self):
        # A `state` poll is a process with the hub's image name: one alive while quiet-launch looks
        # for a running hub gets the launch refused ("already running").
        h, polls = self._start(['QUIET-LAUNCH desktop=ql-hlcabc123 pid=1 image=x.exe timeout=240\n'])
        h.start()
        self.assertEqual(len(polls), 2)
        self.assertGreaterEqual(polls[1], 1, 'the second poll came after the QUIET-LAUNCH line')

    def test_a_launcher_that_says_nothing_fails_without_polling(self):
        h, polls = self._start([])
        with self.assertRaises(RuntimeError) as c:
            h.start()
        self.assertIn('it said nothing', str(c.exception))
        self.assertEqual(len(polls), 1)

    def test_an_already_running_refusal_is_reported_in_the_launchers_words(self):
        h, polls = self._start(['refused: x.exe is already running (pid 7)\n'])
        with self.assertRaises(RuntimeError) as c:
            h.start()
        self.assertIn('already running', str(c.exception))
        self.assertEqual(len(polls), 1)


class HarnessFixesTests(unittest.TestCase):
    """G6: slow-verb timeouts, the clean Quit, the hello fixture and the UIA verdict; window-free."""

    def _hub(self):
        h = hl.QuietHub('x.exe', str(LAB), 'shots', 'ql-hlcabc123', {})
        calls = []
        h.do = lambda *a, **k: calls.append((a, k)) or {'ok': False}
        return h, calls

    def test_stop_quits_through_the_tray_first(self):
        h, calls = self._hub()
        orig = hl.hidden_ps
        hl.hidden_ps = lambda script: type('P', (), {'wait': lambda self, t=None: 0})()
        h.launcher = type('L', (), {'wait': lambda self, t=None: 0})()
        try:
            h.stop()
        finally:
            hl.hidden_ps = orig
        self.assertEqual(calls[0][0], ('menu-pick', 'Quit Hideout'))
        self.assertIsNone(h.launcher)

    def test_slow_verbs_get_a_long_timeout(self):
        seen = []
        orig = subprocess.run
        subprocess.run = lambda *a, **k: seen.append(k['timeout']) or type('R', (), {'stdout': '{"ok":true}', 'stderr': ''})()
        try:
            hub = hl.Hub('x.exe', str(LAB), 'shots')
            hub.do('update-ready')
            hub.do('state')
        finally:
            subprocess.run = orig
        self.assertEqual(seen, [90, 30])


class UxRunTests(unittest.TestCase):
    def setUp(self):
        import hideout_ux_run as ux
        self.ux = ux

    def test_fixture_is_adopted_vulpes_utf8_without_bom(self):
        with tempfile.TemporaryDirectory() as d:
            probe = Path(d) / 'probe.exe'
            probe.write_bytes(b'MZ')
            exe = self.ux.hello_fixture(Path(d) / 'lab', probe)
            lab = Path(d) / 'lab'
            self.assertTrue(exe.exists())
            toml = (lab / 'fx' / 'hideout' / 'module.toml').read_bytes()
            disc = (lab / 'lab-discover.json').read_bytes()
            for raw in (toml, disc):
                self.assertFalse(raw.startswith(bytes([0xEF, 0xBB, 0xBF])))
            self.assertIn(b'kind = "adopted"', toml)
            self.assertIn(b'id = "vulpes"', toml)
            self.assertIn(b'@EXE@', toml)
            self.assertIn(b'family = "vulpes"', toml)
            import json
            self.assertIn(chr(92).join(['Software', 'Vulpes', 'Installer']), json.loads(disc)['registry'])

    def test_allow_label_and_unnamed_nodes(self):
        s = {'main': {'nodes': [{'role': 'Button', 'name': 'Not now'}, {'role': 'Button', 'name': 'Allow and start'}]}}
        self.assertEqual(self.ux.allow_label(s), 'Allow and start')
        s['main']['nodes'].insert(0, {'role': 'Label', 'value': 'Allow Vulpes first.'})
        self.assertEqual(self.ux.allow_label(s), 'Allow and start')
        self.assertTrue(self.ux.dialog_open({'main': {'nodes': [{'role': 'Label', 'value': 'Let Vulpes run in Hideout?'}]}}))
        tree = {'role': 'Window', 'name': 'w', 'children': [{'role': 'Button', 'name': ''},
                                                           {'role': 'Button', 'name': 'ok'},
                                                           {'role': 'Text', 'name': ''}]}
        self.assertEqual(self.ux.unnamed_focusables(tree), ['Button'])

    def test_sensors_fixture_places_what_demo_up_places(self):
        import json
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            for n, b in (('hideout.exe', b'MZ1'), ('sensors.exe', b'MZ2')):
                (d / n).write_bytes(b)
            toml = d / 'module.toml'
            toml.write_text('id = "org.foxglove.sensors"' + chr(10) + 'version = "0.1.0"' + chr(10), encoding='utf-8')
            app, manifest = self.ux.sensors_fixture(d / 'lab', d / 'hideout.exe', d / 'sensors.exe', toml)
            lab = d / 'lab'
            self.assertEqual(app, lab / 'hub' / 'hideout.exe')
            self.assertEqual(manifest, lab / 'hub' / 'apps' / 'sensors' / 'module.toml')
            self.assertEqual((lab / 'hub' / 'apps' / 'sensors' / 'sensors.exe').read_bytes(), b'MZ2')
            disc = (lab / 'cfg' / 'lab-discover.json').read_bytes()
            self.assertFalse(disc.startswith(bytes([0xEF, 0xBB, 0xBF])))
            self.assertEqual(json.loads(disc)['registry'], {})
            self.assertEqual(self.ux.bump_version(manifest), '9.9.9')
            self.assertIn('version = "9.9.9"', manifest.read_text(encoding='utf-8'))
            self.assertIn('id = "org.foxglove.sensors"', manifest.read_text(encoding='utf-8'))

    def test_readings_never_pass_a_bare_zero_temperature(self):
        ok = self.ux.reading_ok
        self.assertTrue(ok('Not reported'))
        self.assertTrue(ok('54 °C'))
        self.assertTrue(ok('0 %'))
        self.assertFalse(ok('0 °C'))
        self.assertFalse(ok('0'))
        self.assertFalse(ok(None))
        s = {'main': {'nodes': [{'name': 'Temperature, 54 degrees'}, {'value': '54 °C'}, {'name': 'Processor'}]}}
        self.assertEqual(self.ux.value_after(s, 'Temperature'), '54 °C')
        self.assertIsNone(self.ux.value_after(s, 'Processor'))


if __name__ == '__main__':
    unittest.main()
