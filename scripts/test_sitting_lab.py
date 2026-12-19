"""The resumed 0.2 sitting's lab checks (docs/test-lab/sitting-0.2-h-i-r.md), offline: the overlay's
click-through probes (#549, #405/#406), the wallpaper readers (#586, #527, #70, #571), the
right-panel redraw script (#621), and the hands-free sitting's pieces (#618: the desktop
primitives' pure parts, the flicker analysis, the PC-away readers, the runner's case names), on
fixed inputs. Nothing here launches anything, makes input or touches the keyboard.

    python -m unittest scripts/test_sitting_lab.py
"""
import os
import subprocess
import sys
import unittest
from datetime import timedelta
from pathlib import Path

LAB = Path(__file__).resolve().parent / 'lab'
os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
sys.path.insert(0, str(LAB))
import labkit  # noqa: E402
import wallpaper_check as wc  # noqa: E402
import desktop  # noqa: E402
import pc_away  # noqa: E402
import game_flicker  # noqa: E402
sys.path.pop(0)
import tomllib  # noqa: E402
import zlib  # noqa: E402


def run(script, *args, env=None):
    e = {k: v for k, v in os.environ.items() if k != 'FOXGLOVE_APP_OK'}
    e.setdefault('USERNAME', 'test')
    e.update(env or {})
    return subprocess.run([sys.executable, str(LAB / script), *args], capture_output=True, text=True,
                          env=e, cwd=LAB, timeout=60, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))


class ClickThrough(unittest.TestCase):
    def test_transparent_and_layered_pass_clicks_on(self):
        self.assertTrue(labkit.click_through(labkit.WS_EX_TRANSPARENT | labkit.WS_EX_LAYERED | 0x8))
        self.assertFalse(labkit.click_through(labkit.WS_EX_LAYERED), 'layered alone still takes clicks')
        self.assertFalse(labkit.click_through(labkit.WS_EX_TRANSPARENT), 'transparent alone is only paint order')
        self.assertTrue(labkit.click_through(0, visible=False), 'a hidden window takes nothing')

    def test_the_panel_region_matches_its_rect_rounded_outward(self):
        self.assertTrue(labkit.same_box([100, 200, 421, 641], [100, 201, 420, 640]))
        self.assertFalse(labkit.same_box([100, 200, 421, 641], [100, 260, 420, 640]))
        self.assertFalse(labkit.same_box(None, [0, 0, 1, 1]), 'no region at all')

    def test_a_point_beside_the_panel_is_inside_the_overlay_and_away_from_it(self):
        overlay, panel = [0, 0, 2560, 1440], [2100, 900, 2540, 1400]
        x, y = labkit.outside(panel, overlay)
        self.assertTrue(0 <= x <= 2560 and 0 <= y <= 1440)
        self.assertFalse(panel[0] - 40 < x < panel[2] + 40 and panel[1] - 40 < y < panel[3] + 40)
        self.assertIsNone(labkit.outside([0, 0, 2560, 1440], overlay), 'a panel over everything')
        self.assertEqual(labkit.centre([0, 0, 10, 20]), (5, 10))


CONFIG = '''{
 "someone": {"general": {"user": {"playbackfullscreen": "stop", "playbackmaximized": "stop",
                                "playbackfocus": "run", "pausevram": true},
   "wallpaperconfig": {"selectedwallpapers": {
     "Monitor0": {"file": "C:/w/workshop/scene.pkg"},
     "//?/DISPLAY#SAM0E3C#1": {"file": "C:\\\\we\\\\bandit-hud\\\\index.html"},
     "//?/DISPLAY#DEL40EA#1": {"file": "C:/we/bandit-fury-stars/index.html"}}}}},
 "version": 1
}'''


class Wallpaper(unittest.TestCase):
    def test_monitors_come_in_foxgloves_order(self):
        sel = wc.selected(CONFIG)
        self.assertEqual([m for m, _ in sel], ['//?/DISPLAY#DEL40EA#1', '//?/DISPLAY#SAM0E3C#1', 'Monitor0'])
        self.assertEqual(sel[1][1], 'C:/we/bandit-hud/index.html', 'backslashes become slashes')

    def test_the_playback_settings_behind_586(self):
        self.assertEqual(wc.playback(CONFIG)['playbackfullscreen'], 'stop')
        self.assertEqual(wc.playback('{"version": 1}'), {})

    def test_the_accent_is_foxgloves(self):
        # accent::hue_sat and wallpaper_manifest::most_colourful, worked by hand.
        self.assertEqual(wc.hue_sat(0x0f, 0xb5, 0xae), (177, 92))
        self.assertEqual(wc.hue_sat(0xd9, 0xa4, 0x41), (39, 70))
        self.assertEqual(wc.hue_sat(9, 9, 9), (0, 0))
        reef = {'palette': {'stops': ['#e8dcc0', '#0fb5ae', '#13294b']}}
        self.assertEqual(wc.manifest_accent(reef), (0x0f, 0xb5, 0xae))
        named = {'palette': {'accent': '#f2e8cf', 'stops': ['#0fb5ae', '#13294b']}}
        self.assertEqual(wc.manifest_accent(named), (0xf2, 0xe8, 0xcf))
        self.assertIsNone(wc.manifest_accent({'motifs': []}), 'no palette: the Windows accent')
        self.assertEqual(wc.most_colourful(['#ff0000', '#00ff00']), (255, 0, 0), 'a tie keeps the first')

    def test_follow_wallpaper_is_off_unless_the_store_says_so(self):
        self.assertFalse(wc.follow_wallpaper('[lighting]\nfollow_accent = true\n\n[overlay_place]\n'))
        self.assertTrue(wc.follow_wallpaper('[lighting]\nfollow_accent = true\nfollow_wallpaper = true\n'))
        self.assertFalse(wc.follow_wallpaper('[other]\nfollow_wallpaper = true\n'))

    def test_log_lines_since_a_time(self):
        since = wc.utc('2026-10-29T09:00:00Z')
        fox = ['2026-10-29 08:59:59Z Foxglove: wallpaper sync: sent to 1 monitor(s): layer GAME, game mode on',
               '2026-10-29 09:00:03Z Foxglove: wallpaper sync: sent to 1 monitor(s): layer GAME, game mode on']
        self.assertEqual(len(wc.log_since(fox, since, 'game mode on')), 1)
        we = ['2026-10-29T08:00:00Z, 1: Command ignored because Windows is reentrant.',
              '2026-10-29T09:01:00Z, 2: Command ignored because Windows is reentrant.',
              '2026-10-29T09:02:00Z, 3: DXGI device lost in render loop.']
        self.assertEqual(len(wc.we_log_since(we, since, 'reentrant')), 1)
        self.assertEqual(len(wc.we_log_since(we, since, 'DXGI device lost')), 1)

    def test_a_reload_is_a_gap_in_the_snapshots(self):
        def snap(s, game):
            t = wc.utc('2026-10-29T09:00:00Z') + timedelta(seconds=s)
            return {'at': t.isoformat().replace('+00:00', 'Z'), 'foxglove': {'game': game}}
        kept = [snap(0, True), snap(2, True), snap(40, True), snap(42, True)]
        gaps = wc.reloads(kept)
        self.assertEqual([(b - a).total_seconds() for a, b, *_ in gaps], [38.0])
        self.assertEqual(gaps[0][2:], (True, True))
        lost = [snap(0, True), snap(30, False)]
        self.assertEqual(wc.reloads(lost)[0][2:], (True, False))
        self.assertEqual(wc.reloads([snap(0, True), snap(2, True), snap(4, True)]), [], 'every 2 s: no gap')


class Scripts(unittest.TestCase):
    def test_wallpaper_follow_launches_only_with_on_calls_ok(self):
        r = run('wallpaper_follow.py', '--app', sys.executable, '--lab', sys.executable)
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn('FOXGLOVE_APP_OK=1', r.stdout)

    def test_right_redraws_is_blocked_without_a_redraw_count(self):
        # A "lab" that prints no RIGHT_REDRAWS line (no HELLO bit 25, or not the lab): BLOCKED, and
        # nothing after the first status read runs.
        # The stand-in lab is no lab tool, so the keyboard switch (#1528) opens nothing here.
        r = run('right_redraws.py', '--lab', sys.executable, env={'FOXGLOVE_LAB_REAL_KEYBOARD': '1'})
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn('BLOCKED the right reports its redraw count', r.stdout)
        self.assertNotIn('cycle 1', r.stdout)

    def test_the_redraw_count_is_read_from_status(self):
        sys.path.insert(0, str(LAB))
        try:
            from right_redraws import parse_redraws as parse
        finally:
            sys.path.pop(0)
        self.assertEqual(parse('HELLO ...\nRIGHT_REDRAWS: 87\nRGB_STATE ...'), 87)
        self.assertIsNone(parse('RIGHT_REDRAWS: unknown (no HELLO bit 25)'))
        self.assertIsNone(parse('RIGHT_REDRAWS: error timeout'))

    def test_the_overlay_cases_take_the_focus_only_with_focus(self):
        text = (LAB / 'overlay_tray.py').read_text(encoding='utf-8')
        self.assertIn('if args.focus or args.real_clicks:\n    require_user_idle(120)', text)
        self.assertIn('if args.real_clicks and hwnd:', text)
        self.assertIn('if args.focus and hwnd:', text)


class PreSittingRun(unittest.TestCase):
    """The 10/29 pre-sitting run's three failures (On-call, #90), each from its own inputs."""

    def test_the_panels_hit_test_is_waited_for_not_read_once(self):
        # overlay_tray --focus FAIL "panel open: the overlay takes the mouse (not transparent)":
        # tray.set_panel answers from the frame that drew the panel; the region follows in that
        # frame, the passthrough only after its paint. A style read once right after the region
        # sees WS_EX_TRANSPARENT still; waiting (bounded) sees the panel take the mouse.
        transparent = 0xC0138  # as the run read it: WS_EX_TRANSPARENT | WS_EX_LAYERED | topmost, …
        taking = transparent & ~labkit.WS_EX_TRANSPARENT & ~labkit.WS_EX_LAYERED  # winit's hittest on
        reads = iter([transparent, transparent, taking])
        style = lambda: next(reads, labkit.WS_EX_LAYERED)
        self.assertTrue(labkit.click_through(transparent), 'a single read right after the region: FAIL')
        ok, last = labkit.wait(style, lambda s: not labkit.click_through(s), 2, poll=0.01)
        self.assertTrue(ok, hex(last))
        text = (LAB / 'overlay_tray.py').read_text(encoding='utf-8')
        self.assertIn("ok, style = wait(lambda: win.exstyle(hwnd), lambda s: not click_through(s, win.visible(hwnd)), 5,",
                      text)
        self.assertNotIn('not click_through(win.exstyle(hwnd), win.visible(hwnd))', text, 'no one-shot read')

    def test_the_test_app_gets_the_users_keyboard(self):
        # FAIL "Settings focused: only over the keys (a window region): None": the temp store had
        # no [connection.last], so the test app's overlay never connected and drew no keys.
        store = ('schema = 1\n\n[connection.last]\nid = "COM4"\npid = 24926\ntransport = "serial"\nvid = 7504\n\n'
                 '[layers.names]\n0 = "QWERTY"\n')
        seed = labkit.remembered_keyboard(store)
        import tomllib
        self.assertEqual(tomllib.loads('schema = 1\n' + seed)['connection']['last'],
                         {'id': 'COM4', 'pid': 24926, 'transport': 'serial', 'vid': 7504})
        self.assertEqual(labkit.remembered_keyboard('schema = 1\n[lighting]\nfollow_accent = true\n'), '')
        self.assertEqual(labkit.remembered_keyboard('[connection.last]\nid = "COM4"\n'), '', 'incomplete')
        self.assertEqual(labkit.remembered_keyboard('not = [toml'), '')
        text = (LAB / 'overlay_tray.py').read_text(encoding='utf-8')
        self.assertIn("temp_config('foxglove-overlay-tray-', KEYBOARD)", text)

    def test_a_closed_pipe_says_the_app_ended(self):
        # The crash: OSError 22 writing the API pipe after the test app had gone.
        class Broken:
            def write(self, _):
                raise OSError(22, 'Invalid argument')

            def read(self, _):
                raise OSError(22, 'Invalid argument')
        api = object.__new__(labkit.Api)
        api.pipe, api.next = Broken(), 0
        with self.assertRaises(labkit.AppGone) as e:
            api.call('tray.panel', {})
        self.assertIn('the API pipe is closed', str(e.exception))
        self.assertTrue(issubclass(labkit.AppGone, RuntimeError))
        text = (LAB / 'overlay_tray.py').read_text(encoding='utf-8')
        self.assertIn('except AppGone:\n        raise', text, "call() doesn't swallow it")
        self.assertIn("check('Settings minimized: the test app keeps running (in the tray)'", text)

    def test_how_the_test_app_ended(self):
        # 10/29: no panic line, no crash event; it quit with code 0 when Settings was minimized
        # (KeyPeek's quit before the overlay ever connected; the app no longer does that).
        log = ['2026-10-29 09:08:57Z Foxglove 0.2.0 started (pid 650076, 228943 s after boot)',
               '2026-10-29 09:08:57Z Foxglove: already running; showing that one']
        self.assertIn('quit on its own (exit code 0), not a crash', labkit.exit_report(0, log))
        self.assertIn('already running', labkit.exit_report(0, log))
        now = log + ['2026-10-29 10:00:00Z Foxglove: the overlay window closed; quitting']
        self.assertIn('the overlay window closed; quitting', labkit.exit_report(0, now))
        self.assertIn('access violation', labkit.exit_report(-1073741819, log), 'signed 0xC0000005')
        self.assertIn('access violation', labkit.exit_report(0xC0000005, log))
        panic = log + ['2026-10-29 09:09:00Z Foxglove: panic in main: boom at src/x.rs:1']
        self.assertIn('a panic: ', labkit.exit_report(101, panic))
        self.assertEqual(labkit.exit_report(None, log), 'still running')

    def test_the_app_object_reports_its_exit(self):
        import tempfile
        tmp = tempfile.TemporaryDirectory(prefix='foxglove-lab-test-')
        self.addCleanup(tmp.cleanup)
        cfg = Path(tmp.name) / 'config'
        (cfg / 'logs').mkdir(parents=True)
        (cfg / 'logs' / 'foxglove.log').write_text('2026-10-29 09:08:53Z Foxglove 0.2.0 started (pid 1)\n',
                                                    encoding='utf-8')
        app = labkit.App(sys.executable, cfg)
        app.proc = subprocess.Popen([sys.executable, '-c', 'raise SystemExit(0)'], creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
        app.proc.wait(30)
        self.assertEqual(app.exited(), 0)
        self.assertIn('not a crash', app.exit_report())

    def test_the_windows_accent_is_the_one_foxglove_reads(self):
        # wallpaper_follow FAIL: fury-forest (no palette) expected 39/70, the app applied 42/97.
        # The test read DWM's AccentColor (the picked colour); accent.rs reads UISettings' Accent,
        # the accent palette's entry 3. Both from this PC's registry on 10/29.
        picked = wc.dwm_rgb(0xFF3F9FD3)
        self.assertEqual(picked, (0xd3, 0x9f, 0x3f))
        self.assertEqual(wc.hue_sat(*picked), (39, 70), "what the run expected")
        palette = bytes.fromhex('FAE76C00 F8D33400 C28E0600 9C6F0500 84570400 65380300 42140100 88179800')
        accent = wc.palette_accent(palette)
        self.assertEqual(accent, (0x9c, 0x6f, 0x05), "UISettings' Accent read the same on 10/29")
        self.assertEqual(wc.hue_sat(*accent), (42, 97), "what the app applied: right")
        self.assertIsNone(wc.palette_accent(b'\x00' * 8))
        forest = {'id': 'fury-forest', 'motifs': []}
        hs, source = wc.expected(forest, (accent, 'UISettings Accent'))
        self.assertEqual(hs, (42, 97))
        self.assertIn('the Windows accent #9c6f05', source)
        pattern = {'palette': {'accent': '#d9a441'}}
        hs, source = wc.expected(pattern, (accent, 'UISettings Accent'))
        self.assertEqual((hs, source.split(' #')[0]), ((39, 70), 'the wallpaper palette'), 'a palette wins')
        self.assertEqual(wc.expected(forest, (None, 'unreadable'))[0], None)
        text = (LAB / 'wallpaper_follow.py').read_text(encoding='utf-8')
        self.assertNotIn("'AccentColor'", text, 'the picked colour is never the expectation')

    def test_the_lighting_flags(self):
        store = '[lighting]\nfollow_accent = true\n\n[overlay_place]\nmonitor = ""\n'
        self.assertTrue(wc.follow_accent(store))
        self.assertFalse(wc.follow_wallpaper(store))


class Desktop(unittest.TestCase):
    """desktop.py's pure parts (scripts/lab/desktop.py): the real-input and capture primitives."""

    def test_sendinput_coordinates_span_the_virtual_desktop(self):
        virtual = [-1920, 0, 4480, 1440]  # a monitor left of the primary
        self.assertEqual(desktop.absolute(-1920, 0, virtual), (0, 0))
        self.assertEqual(desktop.absolute(2559, 1439, virtual), (65535, 65535))
        x, y = desktop.absolute(0, 720, virtual)
        self.assertAlmostEqual(x, 1920 * 65535 / 4479, delta=1)
        self.assertEqual(desktop.absolute(99999, -5, virtual), (65535, 0), 'clamped')

    def test_luma_and_change(self):
        white, black = bytes([255, 255, 255, 0]) * 4, bytes([0, 0, 0, 0]) * 4
        self.assertAlmostEqual(desktop.luma(white), 255, delta=0.5)
        self.assertEqual(desktop.luma(black), 0)
        self.assertEqual(desktop.luma(b''), 0.0)
        self.assertAlmostEqual(desktop.change(white, black), 255, delta=0.5)
        self.assertEqual(desktop.change(white, white), 0)
        alpha = bytes([0, 0, 0, 255]) * 4
        self.assertEqual(desktop.change(black, alpha), 0, 'alpha is not a change')

    def test_a_flicker_is_a_dark_or_flashing_frame(self):
        hud = [(120.0, 0.0), (118.0, 2.0), (121.0, 3.0)]  # animated: small changes
        steady = [(0.5, 119.0, 2.5), (0.6, 120.0, 1.0)]
        mean, seen = desktop.flicker(hud, steady)
        self.assertAlmostEqual(mean, 119.67, delta=0.01)
        self.assertEqual(seen, [], 'the HUD animating is no flicker')
        _, seen = desktop.flicker(hud, steady + [(0.7, 12.0, 100.0)])
        self.assertEqual(len(seen), 1)
        self.assertTrue(seen[0][1].startswith('dark'), seen)
        _, seen = desktop.flicker(hud, steady + [(0.8, 125.0, 40.0)])
        self.assertTrue(seen and seen[0][1].startswith('jump'), seen)
        _, seen = desktop.flicker([(10.0, 0.0)], [(0.5, 10.0, 5.0)])
        self.assertEqual(seen, [], 'under the floor a change is noise')

    def test_the_png_is_a_png(self):
        rgb = bytes([255, 0, 0, 0, 255, 0, 0, 0, 255, 9, 9, 9])  # 2x2
        data = desktop.png(2, 2, rgb)
        self.assertTrue(data.startswith(b'\x89PNG\r\n\x1a\n'))
        self.assertEqual(data[12:16], b'IHDR')
        self.assertEqual(int.from_bytes(data[16:20], 'big'), 2)
        idat = data.index(b'IDAT')
        size = int.from_bytes(data[idat - 4:idat], 'big')
        raw = zlib.decompress(data[idat + 4:idat + 4 + size])
        self.assertEqual(raw, b'\x00' + rgb[:6] + b'\x00' + rgb[6:])
        self.assertEqual(desktop.bgra_to_rgb(bytes([1, 2, 3, 4])), bytes([3, 2, 1]))

    def test_the_hud_monitor_by_wallpaper_engines_key(self):
        dev = '\\\\?\\DISPLAY#SAM0E3C#5&2b8f4a3&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}'
        self.assertTrue(desktop.monitor_matches(dev, 'SAM'))
        self.assertTrue(desktop.monitor_matches(dev, '//?/DISPLAY#SAM0E3C'))
        self.assertFalse(desktop.monitor_matches(dev, 'DEL40EA'))


class PcAway(unittest.TestCase):
    """pc_away.py's readers (batch P, #651)."""

    def test_status_lines(self):
        out = ('Eyelash Corne\nHELLO: {}\nRGB_SHOWN: {"left": {"lit": true, "wanted": false}, "right": null}\n'
               'PC_STATE: {"held": true, "reason": 0, "state": "Awake"}\nRIGHT_REDRAWS: 5\n')
        s = pc_away.status_json(out)
        self.assertEqual(s['PC_STATE'], {'held': True, 'reason': 0, 'state': 'Awake'})
        self.assertFalse(s['RGB_SHOWN']['left']['wanted'])
        self.assertEqual(pc_away.status_json('PC_STATE: unknown (no HELLO bit 26)'), {})

    def test_both_halves_dark_or_lit(self):
        lit = {'rgb_state': {'left': {'lit': True}, 'right': {'lit': True}}}
        half = {'rgb_state': {'left': {'lit': False}, 'right': {'lit': True}}}
        dark = {'rgb_state': {'left': {'lit': False}, 'right': {'lit': False}}}
        nothing = {'rgb_state': {'left': {'lit': False}, 'right': None}}
        self.assertTrue(pc_away.both({'baseline': lit['rgb_state']}, 'lit', True))
        self.assertFalse(pc_away.both(nothing, 'lit', False), 'a half that can\'t say is not dark')
        events = [(1.0, lit), (2.0, half), (3.0, dark), (4.0, lit)]
        self.assertEqual(pc_away.first_both(events, 'lit', False), 3.0)
        self.assertEqual(pc_away.first_both(events, 'lit', True, after=1.5), 4.0)
        self.assertIsNone(pc_away.first_both(events[:2], 'lit', False))

    def test_the_real_nights(self):
        log = ['2026-10-30 01:00:00Z Foxglove: PC state to the keyboard: away (display off)',
               '2026-10-30 07:30:00Z Foxglove: PC state to the keyboard: awake, wake (display on)',
               '2026-10-31 01:10:00Z Foxglove: PC state to the keyboard: away (display off)']
        self.assertEqual(pc_away.history(log), [('2026-10-30 01:00:00Z', '2026-10-30 07:30:00Z'),
                                                ('2026-10-31 01:10:00Z', None)])
        self.assertEqual(pc_away.history([]), [])

    def test_it_launches_only_with_on_calls_ok(self):
        r = run('pc_away.py', '--app', sys.executable, '--lab', sys.executable)
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn('FOXGLOVE_APP_OK=1', r.stdout)


class HandsFree(unittest.TestCase):
    """The hands-free sitting's runner and its scripts' gates."""

    def test_no_wallpaper_push_lands_in_the_reload(self):
        key = wc.utc('2026-11-02T19:57:34.400Z')
        log = ['2026-11-02 19:57:30Z Foxglove: wallpaper sync: sent to 1 monitor(s): layer GAME, game mode on',
               '2026-11-02 19:57:35Z Foxglove: wallpaper sync: sent to 1 monitor(s): layer GAME+, game mode on (layer change)',
               '2026-11-02 19:57:36Z Foxglove: PC state to the keyboard: awake (lease renewal)',
               '2026-11-02 19:57:37Z Foxglove: wallpaper sync: sent to 1 monitor(s): layer GAME, game mode on '
               "(after a full-screen program (Wallpaper Engine's reload); 1 in the last minute, 0 duplicate(s) suppressed)"]
        found = game_flicker.pushes(log, key)
        self.assertEqual([t.second for t, _ in found], [35, 37], 'the push before the key is not counted')
        self.assertEqual([t.second for t, _ in game_flicker.into_reload(found, key)], [35],
                         "the 19:57:34-37 pair of the user's log: the first lands inside the reload")
        self.assertEqual(game_flicker.into_reload(found[1:], key), [], 'the re-push after the quiet is fine')
        edge = wc.utc('2026-11-02T19:57:34.000Z')
        self.assertEqual(len(game_flicker.into_reload(found, edge)), 1, '35 is whole inside 34-36')
        self.assertIn(game_flicker.RELOAD_REASON, found[1][1])

    def test_the_game_stand_in_needs_on_calls_ok(self):
        r = run('game_flicker.py')
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn('FOXGLOVE_APP_OK=1', r.stdout)

    def test_the_presets_card_against_the_manifests(self):
        card = [{'name': 'Bandit Radar', 'wallpaper': 'bandit-radar', 'on_screen': False},
                {'name': 'FURY Constellations', 'wallpaper': 'bandit-fury-stars', 'on_screen': True}]
        names = ['Bandit Radar', 'FURY Constellations']
        self.assertEqual(wc.card_check(card, names, ['bandit-fury-stars', 'bandit-hud']), ([], [], [], []))
        self.assertEqual(wc.card_check(card, names + ['Moon Garden'], [])[0], ['Moon Garden'])
        self.assertEqual(wc.card_check(card, names[:1], ['bandit-fury-stars'])[1], ['FURY Constellations'])
        self.assertEqual(wc.card_check(card, names, [])[2], ['bandit-fury-stars'], 'tagged but not on screen')
        self.assertEqual(wc.card_check(card, names, ['bandit-radar', 'bandit-fury-stars'])[3], ['bandit-radar'])
        self.assertTrue(wc.hue_close(358, 2, 4) and not wc.hue_close(30, 40, 4))

    def test_the_runner_names_cases_that_exist_once(self):
        text = (LAB / 'sitting.ps1').read_text(encoding='utf-8')
        import re
        cases = re.findall(r"Case '(tests/hil/[a-z-]+\.toml)' '([a-z0-9-]+)'", text)
        self.assertGreaterEqual(len(cases), 6)
        root = LAB.parents[1]
        for suite, name in cases:
            names = [c['name'] for c in tomllib.loads((root / suite).read_text(encoding='utf-8'))['cases']]
            self.assertEqual(sum(name in n for n in names), 1, f'{suite} --only {name}')
        for script in re.findall(r'python (scripts/lab/[a-z_]+\.py)', text):
            self.assertTrue((root / script).is_file(), script)
        self.assertIn("Get-Process -Name foxglove ", text, 'the exact name, never a wildcard')
        self.assertNotIn('foxglove*', text)
        self.assertNotIn('foxglove_flash', text, 'the sitting never flashes')

    @unittest.skipUnless(sys.platform == 'win32', 'PowerShell')
    def test_the_runner_parses(self):
        ps1 = LAB / 'sitting.ps1'
        cmd = ("$e = $null; [System.Management.Automation.Language.Parser]::ParseFile("
               f"'{ps1}', [ref]$null, [ref]$e) | Out-Null; $e.Count")
        r = subprocess.run(['powershell', '-NoProfile', '-Command', cmd], capture_output=True, text=True, timeout=60, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
        self.assertEqual(r.stdout.strip(), '0', r.stdout + r.stderr)


class Batch0204(unittest.TestCase):
    """The 11/04 0.2 batch's lab faults (HA4, HA2, IA), each from its own inputs."""

    def test_ha4_the_test_app_gets_the_users_keyboard(self):
        # HA4 FAIL: lighting.set code 4 "keymap not read". The temp store had no [connection.last],
        # the copied keymap was from the build before the flash (#633 won't use it), so nothing
        # read the keymap and the lighting command stayed unknown.
        text = (LAB / 'wallpaper_follow.py').read_text(encoding='utf-8')
        self.assertIn("KEYBOARD = users_keyboard()", text)
        self.assertIn(r"'[lighting]\nfollow_wallpaper = true\n' + KEYBOARD)", text)
        store = 'schema = 1\n[lighting]\nfollow_wallpaper = true\n' + labkit.remembered_keyboard(
            '[connection.last]\nid = "COM4"\npid = 24926\ntransport = "serial"\nvid = 7504\n')
        parsed = tomllib.loads(store)
        self.assertTrue(parsed['lighting']['follow_wallpaper'])
        self.assertEqual(parsed['connection']['last']['id'], 'COM4')

    def test_ha2_a_quit_or_restarted_app_is_a_gap(self):
        since = wc.utc('2026-11-04T10:12:14Z')
        alive = lambda pid: pid == 100
        ran = ['2026-11-04 08:00:00Z Foxglove 0.2.0 started (pid 100, 5 s after boot)',
               '2026-11-04 10:12:30Z Foxglove 0.2.0 started (pid 200, 9 s after boot)',
               '2026-11-04 10:12:30Z Foxglove: already running; showing that one']
        self.assertIsNone(wc.user_app_gap(ran, since, alive), 'a second launch is not the running one')
        # The batch: the app (pid 9) ran, was stopped for the flash with no line, restarted at 10:55.
        stopped = ['2026-11-04 09:00:00Z Foxglove 0.1.0 started (pid 9, 5 s after boot)']
        self.assertIn("isn't running now", wc.user_app_gap(stopped, since, alive))
        later = stopped + ['2026-11-04 10:55:08Z Foxglove 0.2.0 started (pid 100, 152869 s after boot)']
        self.assertIn('after the window began', wc.user_app_gap(later, since, alive))
        quit = ran[:1] + ['2026-11-04 09:00:00Z Foxglove: quitting (tray Quit); handed everything back in 80 ms']
        self.assertIn("isn't running", wc.user_app_gap(quit, since, alive))
        self.assertIn("isn't running", wc.user_app_gap([], since, alive))

    def test_ha2_is_blocked_after_a_blocked_game(self):
        text = (LAB / 'sitting.ps1').read_text(encoding='utf-8')
        self.assertIn("-like 'BLOCKED*') { @('--game-blocked') }", text)
        self.assertIn('wallpaper_check.py game --since $since @noGame', text)

    def test_ia_the_art_reapply_line_by_its_stable_start(self):
        # IA FAIL "display change: one re-applied line: 0": #695 reworded the line.
        now = "2026-11-04 10:13:11Z Foxglove: re-applied the art on the art screen (display change)"
        old = "2026-11-02 17:51:55Z Foxglove: re-applied the right screen's art (display change)"
        relay = "2026-11-04 10:13:40Z Foxglove: re-applied the art on the art screen (right relay ready)"
        accent = "2026-11-04 10:13:41Z Foxglove: re-applied the accent colour 42/97 (display change)"
        self.assertTrue(labkit.is_art_reapply(now, 'display change'))
        self.assertFalse(labkit.is_art_reapply(relay, 'display change'))
        self.assertFalse(labkit.is_art_reapply(accent, 'display change'))
        self.assertFalse(labkit.is_art_reapply(old, 'display change'), 'the pre-#695 wording is gone')
        text = (LAB / 'overlay_tray.py').read_text(encoding='utf-8')
        self.assertNotIn("re-applied the right screen's art", text)
        self.assertIn("art_reapply_lines(cfg, 'display change')", text)

    def test_ia_hit_tests_say_what_they_reached(self):
        class Win:
            def describe(self, h):
                return f'{h} (SysListView32, explorer.exe, "FolderView")'

            def enabled(self, h):
                return False

            def visible(self, h):
                return True
        sys.path.insert(0, str(LAB))
        try:
            text = (LAB / 'overlay_tray.py').read_text(encoding='utf-8')
            src = text[text.index('def hit_detail'):text.index('def click_cases')]
            ns = {}
            exec(src, ns)
        finally:
            sys.path.pop(0)
        self.assertEqual(ns['hit_detail'](Win(), 789424, 6557032),
                         'reached 6557032 (SysListView32, explorer.exe, "FolderView"); '
                         'overlay enabled False, visible True')
        self.assertIn('reached nothing', ns['hit_detail'](Win(), 789424, None))
        self.assertIn("return check(name, ok, f'{detail}; {hit_detail(win, hwnd, at)}')", text)


class RestoreGuard(unittest.TestCase):
    """restore_guard.py (#737 follow-up): a lab run killed before App's exit still loses its
    test app. Stand-ins only: two sleeping Pythons as the lab and the test app, and no user paths,
    so nothing is started."""

    @unittest.skipUnless(sys.platform == 'win32', 'Windows process handles')
    def test_a_killed_lab_run_loses_its_test_app(self):
        sleep = [sys.executable, '-c', 'import time; time.sleep(60)']
        lab, app = subprocess.Popen(sleep, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0)), subprocess.Popen(sleep, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
        try:
            guard = subprocess.Popen([sys.executable, '-I', str(LAB / 'restore_guard.py'), str(lab.pid), str(app.pid)], creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
            lab.kill()  # the run dies without App's __exit__
            guard.wait(30)
            self.assertIsNotNone(app.wait(5), 'the guard stopped the test app')
        finally:
            for p in (lab, app):
                if p.poll() is None:
                    p.kill()

    def test_app_starts_the_guard_after_the_test_app(self):
        text = (LAB / 'labkit.py').read_text(encoding='utf-8')
        start = text.index('self.proc = subprocess.Popen([str(self.exe)]')
        self.assertLess(start, text.index('self.guard = start_guard(self.proc.pid, self.previous)'))
        self.assertIn("with_name('restore_guard.py')", text)


if __name__ == '__main__':
    unittest.main()
