"""broadcast.py, pomodoro.py and mic_mute.py, run whole against fakes: which of their lines pass,
fail or block when the plugin does not do its part. No app, window, hardware, audio, network or
child process; files go in a temp folder only. Run from scripts/lab:
python -m unittest test_colour_scripts -v
"""
import builtins
import contextlib
import importlib
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import types
import unittest
import unittest.mock as m
from pathlib import Path

os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
LAB = Path(__file__).resolve().parent
sys.path.insert(0, str(LAB))

import labkit  # noqa: E402
import obs_mock  # noqa: E402


def lights(hue, right=None, brt=100):
    return [dict(on=True, hue=h, sat=100, brt=brt, effect=0) for h in (hue, hue if right is None else right)]


BEFORE, RED, AMBER = lights(120, brt=60), lights(0), lights(35)
HALF_RED = [RED[0], BEFORE[1]]


def run(script, folder, rgb, command, patches=(), argv=(), on_sleep=lambda seconds: None):
    """Runs the real `script` with its board, app and child processes faked; {check name: verdict}."""
    cfg = folder / 'cfg'
    cfg.mkdir()
    clock, out = {'t': 1000.0}, io.StringIO()

    @contextlib.contextmanager
    def app(*a, **kw):
        yield types.SimpleNamespace(env={})

    @contextlib.contextmanager
    def kept(*a):
        yield lambda: None

    def child(args, **kw):
        return subprocess.CompletedProcess(args, 0, stdout=command(args, cfg), stderr='')

    nothing = lambda *a, **kw: None
    fakes = {'App': app, 'underglow_kept': kept, 'temp_config': lambda *a: cfg, 'rgb': lambda *a: [dict(h) for h in rgb()],
             'require_real_keyboard': nothing, 'require_real_mic': nothing, 'require_real_windows': nothing,
             'lights_changing': nothing, 'lights_put_back': nothing, 'put_lights_back': nothing}

    def sleep(seconds):
        clock['t'] += seconds
        on_sleep(seconds)

    active = [m.patch.object(labkit, k, v) for k, v in fakes.items()] + list(patches) + [
        m.patch.object(sys, 'argv', [script + '.py', '--app', sys.executable, '--target', str(folder), *argv]),
        m.patch.object(shutil, 'copy', nothing), m.patch.object(subprocess, 'run', child),
        m.patch.object(time, 'sleep', sleep),
        m.patch.object(time, 'time', lambda: clock.update(t=clock['t'] + 0.01) or clock['t'])]
    for p in active:
        p.start()
    try:
        sys.modules.pop(script, None)
        with contextlib.redirect_stdout(out), contextlib.suppress(SystemExit):
            importlib.import_module(script)
    finally:
        sys.modules.pop(script, None)
        for p in reversed(active):
            p.stop()
    said = {}
    for line in out.getvalue().splitlines():
        verdict, _, rest = line.partition(' ')
        if verdict in ('PASS', 'FAIL', 'BLOCKED') and ': ' in rest:
            said[rest] = verdict
    return said


class Scripts(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix='colour-scripts-test-')
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name)

    def verdicts(self, said, *names):
        """The verdict of each named line (the name up to the ': ' before its detail)."""
        found = []
        for name in names:
            lines = [v for line, v in said.items() if line.startswith(name + ': ')]
            self.assertEqual(len(lines), 1, f'{name}: {said}')
            found.append(lines[0])
        return found


class Broadcast(Scripts):
    def board(self, before=BEFORE, leases=True, quit_leaves=None, real=False, stop_clicked=True):
        obs = dict(streaming=False, recording=False, paused=False, scene='Scene', up=True)
        world = {'idle_since': -100.0, 'quit': False}

        class Mock:
            def __init__(self, password):
                self.password, self.log, self.connections = password, ['auth refused'] * 2, 1
                world.setdefault('password', password)

            def start(self):
                obs['up'] = True

            def stop(self):
                if obs['recording'] and obs['up']:
                    world['quit'] = True
                obs.update(up=False, streaming=False, recording=False, paused=False)

            def set(self, **change):
                was = obs['streaming'] or obs['recording']
                obs.update(change)
                if 'recording' in change:
                    obs['paused'] = change.get('paused', False) and obs['recording']
                if was and not (obs['streaming'] or obs['recording']):
                    world['idle_since'] = time.time()

        def rgb():
            if world['quit'] and quit_leaves is not None:
                return quit_leaves
            if not leases or not (obs['streaming'] or obs['recording']):
                return before
            return AMBER if obs['paused'] else RED

        def frame():
            if obs['streaming'] or obs['recording']:
                text = f"{obs['streaming']} {obs['recording']} {obs['scene']}"
                return text.encode().ljust(100, b'#')
            return b'R' * 100 if time.time() - world['idle_since'] < 2 else bytes(100)

        def command(args, cfg):
            (cfg / 'panel.pbm').write_bytes(frame())
            (cfg / 'plugin.log').write_text('OBS refused the password\n', encoding='utf-8')
            if 'facts' in args:
                facts = {k: str(obs[k]).lower() for k in ('streaming', 'recording', 'paused')}
                facts.update(scene=obs['scene'], connected=str(obs['up']).lower())
                return ''.join(f'broadcast.{k} = {v}\n' for k, v in facts.items())
            return 'PASS readback\n'

        def say(*a, **kw):  # the person at the PC does what the script asks
            text = ' '.join(map(str, a))
            for ask, change in (('Start Recording', dict(recording=True)), ('Click Pause', dict(paused=True)),
                                ('click Pause', dict(paused=True)), ('Resume', dict(paused=False)),
                                ('another scene', dict(scene='Two')), ('File → Exit', dict(up=False)),
                                ('start OBS again', dict(up=True))):
                if text.startswith('>>> In OBS') and ask in text:
                    obs.update(change)
            if text.startswith('>>> In OBS') and 'Stop Recording' in text and 'Pause' not in text and stop_clicked:
                obs.update(recording=False)
            sys.stdout.write(text + '\n')

        patches = [m.patch.object(obs_mock, 'ObsMock', Mock)]
        if real:
            patches.append(m.patch.object(builtins, 'print', say))
        return run('broadcast', self.folder, rgb, command, patches, ['--real-obs'] if real else [])

    STOPPED, QUIT, AGAIN = ('everything stopped: the lights as before', 'OBS quits: the lights come back',
                            'recording again: red on both halves')

    def test_a_working_plugin_passes_the_colour_lines(self):
        said = self.board()
        self.assertEqual(self.verdicts(said, 'streaming: red on both halves', 'recording only: still red (normal lease)',
                                       'recording paused: amber on both halves', self.STOPPED, self.AGAIN, self.QUIT),
                         ['PASS'] * 6)

    def test_a_red_underglow_proves_no_red_line(self):
        said = self.board(before=RED)
        self.assertEqual(self.verdicts(said, 'streaming: red on both halves', 'recording only: still red (normal lease)',
                                       self.AGAIN, self.QUIT, self.STOPPED),
                         ['BLOCKED', 'BLOCKED', 'BLOCKED', 'BLOCKED', 'PASS'])

    def test_lights_that_never_change_do_not_come_back(self):
        said = self.board(leases=False)
        self.assertEqual(self.verdicts(said, self.STOPPED, self.AGAIN, self.QUIT), ['BLOCKED', 'FAIL', 'BLOCKED'])

    def test_one_half_left_red_after_obs_quits_fails(self):
        said = self.board(leases=False, quit_leaves=HALF_RED)
        self.assertEqual(self.verdicts(said, self.AGAIN, self.QUIT), ['FAIL', 'FAIL'])

    def test_real_obs_judges_the_lights_after_stop(self):
        names = ('recording: red on both halves', 'paused: amber on both halves', 'resumed: red again',
                 'stopped: the lights as before')
        self.assertEqual(self.verdicts(self.board(real=True), *names), ['PASS'] * 4)

    def test_real_obs_lights_that_never_change_prove_nothing(self):
        said = self.board(real=True, leases=False)
        self.assertEqual(self.verdicts(said, 'resumed: red again', 'stopped: the lights as before'), ['FAIL', 'BLOCKED'])

    def test_real_obs_lights_held_while_still_recording_are_blocked(self):
        said = self.board(real=True, stop_clicked=False)
        self.assertEqual(self.verdicts(said, 'stopped: broadcast.recording false', 'stopped: the lights as before'),
                         ['FAIL', 'BLOCKED'])


class Pomodoro(Scripts):
    def board(self, before=BEFORE, drops=False, facts_without=(), dump_gone=False):
        world = {'paused': False, 'left': 1400, 'pid': 1, 'ticks': 0}

        def rgb():
            started, world['started'] = world.get('started'), True  # the first reading is from before the run
            return before if world['paused'] or not started else RED

        def command(args, cfg):
            dump = cfg / 'panel.pbm'
            if '--suite' in args:
                suite = Path(args[args.index('--suite') + 1])
                if suite.name == 'tap.toml':
                    if 'param1 = 458856' in suite.read_text() and not drops:
                        world['paused'] = not world['paused']
                    elif 'param1 = 458857' in suite.read_text():
                        world['left'] = 1500
                    return 'PASS tap\n'
                return 'PASS readback\n'
            if not world['paused']:
                world['left'] -= 1
            if world['paused'] and dump_gone:
                dump.unlink(missing_ok=True)
            else:
                dump.write_bytes(str(world['left']).encode())
            facts = {'state': 'focus', 'paused': str(world['paused']).lower(), 'remaining': world['left']}
            if world['paused'] or 'paused' in facts_without:
                for key in facts_without:
                    del facts[key]
            return ''.join(f'focus.{k} = {v}\n' for k, v in facts.items())

        # the panel ticks while the timer runs: each wait can bring a new frame
        def tick(seconds):
            dump = self.folder / 'cfg' / 'panel.pbm'
            if not world['paused']:
                world['ticks'] += 1
                dump.write_bytes(str(world['ticks']).encode())

        def ps(script):
            return str(world['pid'])

        def kill(name):
            world['pid'] += 1

        patches = [m.patch.object(labkit, 'locked', lambda: False), m.patch.object(labkit, 'ps', ps),
                   m.patch.object(labkit, 'kill', kill)]
        return run('pomodoro', self.folder, rgb, command, patches, on_sleep=tick)

    RED_LINE = 'focus lease shows red on both halves'
    F13 = 'keyboard taps F13 (D7 02 &kp F13) and the timer pauses'
    BACK = 'paused: the lease is given back (lights as before the plugin)'
    STILL = 'paused: time and panel hold still'

    def test_a_pause_that_works_passes(self):
        said = self.board()
        self.assertEqual(self.verdicts(said, self.RED_LINE, self.F13, self.BACK, self.STILL, 'resumed: red again'),
                         ['PASS'] * 5)

    def test_a_dropped_key_blocks_what_follows_the_pause(self):
        said = self.board(drops=True)
        self.assertEqual(self.verdicts(said, self.F13, self.BACK, self.STILL), ['FAIL', 'BLOCKED', 'BLOCKED'])

    def test_a_red_underglow_proves_neither_the_lease_nor_giving_it_back(self):
        said = self.board(before=RED)
        self.assertEqual(self.verdicts(said, self.RED_LINE, self.BACK, 'resumed: red again'), ['BLOCKED'] * 3)

    def test_no_panel_frame_is_not_holding_still(self):
        self.assertEqual(self.verdicts(self.board(dump_gone=True), self.STILL), ['FAIL'])

    def test_a_missing_time_is_not_holding_still(self):
        self.assertEqual(self.verdicts(self.board(facts_without=('remaining',)), self.STILL), ['FAIL'])

    def test_a_timer_that_does_not_say_paused_is_not_tapped(self):
        said = self.board(facts_without=('paused',))
        self.assertEqual(self.verdicts(said, self.F13, 'F13 again resumes'), ['BLOCKED'] * 2)


class MicMute(Scripts):
    def board(self, facts_follow=True, screen_follows=True, lights_follow=True, stuck=None):
        world = {'muted': False}
        dark, bright = b'P4\n8 1\n\x01', b'P4\n8 1\n\xff'

        def rgb():
            if stuck is not None and world.get('was_muted'):
                return stuck
            return RED if world['muted'] and lights_follow else BEFORE

        def command(args, cfg):
            (cfg / 'panel.pbm').write_bytes(bright if world['muted'] and screen_follows else dark)
            if 'get' in args:
                return json.dumps([dict(role='communications', id='mic', muted=world['muted'], volume=0.5)])
            if 'set' in args:
                world['muted'] = args[args.index('set') + 2] == '1'
                world['was_muted'] = world.get('was_muted') or world['muted']
                (cfg / 'panel.pbm').write_bytes(bright if world['muted'] and screen_follows else dark)
                return ''
            if 'facts' in args:
                return f"mic.state = {'muted' if world['muted'] and facts_follow else 'unmuted'}\n"
            return 'PASS readback\n'

        return run('mic_mute', self.folder, rgb, command, [m.patch.object(labkit, 'locked', lambda: True)])

    UNMUTED = 'Core Audio unmute: mic.state unmuted'
    LEFT = 'unmuted: MUTED leaves the panel (LIVE)'
    BACK = 'unmuted: the lights go back'
    PANEL = 'LIVE shows for a few seconds, then the panel is back'

    def lines(self, **kw):
        return self.verdicts(self.board(**kw), self.UNMUTED, self.LEFT, self.BACK, self.PANEL)

    def test_a_working_plugin_passes(self):
        self.assertEqual(self.lines(), ['PASS'] * 4)

    def test_facts_that_never_say_muted_block_only_the_fact(self):
        self.assertEqual(self.lines(facts_follow=False), ['BLOCKED', 'PASS', 'PASS', 'PASS'])

    def test_a_screen_that_never_shows_muted_blocks_the_panel_lines(self):
        self.assertEqual(self.lines(screen_follows=False), ['PASS', 'BLOCKED', 'PASS', 'BLOCKED'])

    def test_lights_that_never_change_do_not_go_back(self):
        self.assertEqual(self.lines(lights_follow=False), ['PASS', 'PASS', 'BLOCKED', 'PASS'])

    def test_a_half_left_red_fails_though_red_was_never_proven(self):
        self.assertEqual(self.lines(lights_follow=False, stuck=HALF_RED)[2], 'FAIL')


if __name__ == '__main__':
    unittest.main()
