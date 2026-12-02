"""Board check for the Mic mute plugin (#210/#264) on this PC's default capture device.

The microphone's mute and volume are recorded first (straight from Core Audio, coreaudio.ps1) and put
back exactly in a `finally`, whatever happens: nothing stays muted. A killed run puts nothing back, so
the way back is noted before the first change, and restore_guard.py adds it to
%LOCALAPPDATA%\\Foxglove\\lab-restore.log (#1449). Foxglove runs on a temp config with
the plugin auto-installed (test hook) and `toggle`/`mute`/`unmute` bound to F15/F16/F17.
- Mute from outside (Core Audio): mic.state "muted", red high-priority underglow on both halves,
  the bright MUTED screen on the Info screen (and on the screen, D7 06 readback).
- Unmute: mic.state "unmuted", the lights go back, LIVE shows and then the panel returns.
- Keys from the keyboard (D7 02 &kp F15-F17): toggle mutes and unmutes, mute and unmute do just
  that; checked in Core Audio itself. Needs an unlocked PC (BLOCKED otherwise).

This case drives the REAL microphone on purpose (#1526). A lab Foxglove never changes a real volume
or mute, so it runs only with On-call's separate switch FOXGLOVE_LAB_REAL_MIC=1 (besides
FOXGLOVE_APP_OK=1) and is BLOCKED without it, before anything is read or set. The switch reaches
the test app, which then may set the microphone's mute and nothing else: no output volume.

    FOXGLOVE_APP_OK=1 FOXGLOVE_LAB_REAL_MIC=1 python scripts/lab/mic_mute.py --app app/target/lab/release/foxglove.exe
    (exit 0 PASS, 1 FAIL, 2 BLOCKED)
The lights are put back after the microphone, also when a step fails, and that is a check
(labkit.put_lights_back; a run that is killed says how to put them back).
Build first: cargo build --release -p plugin-mic-mute -p foxglove-cli -p foxglove-lab.
"""
import argparse, json, os, re, shutil, subprocess, time
from pathlib import Path
from labkit import (App, tool_arg, Checks, MICROPHONE_SAID, REPO, TARGET, given_back, leased_colour, lights_changing,
                    lights_put_back, locked,
                    microphone_way_back, put_lights_back, require_real_keyboard, require_real_mic, require_underglow_reading,
                    rgb, temp_config, underglow_way_back, wait)

PLUGIN = 'org.foxglove.mic-mute'
F15, F16, F17 = 0x7006A, 0x7006B, 0x7006C
ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
ap.add_argument('--app', required=True, type=tool_arg('--app'))
ap.add_argument('--target', default=str(TARGET), type=tool_arg('--target', 'dir'), help='where mic-mute.exe, foxglove-cli and foxglove-lab are built')
args = ap.parse_args()
require_real_mic()  # before the microphone is read or set, and before anything starts (#1526)
require_real_keyboard()  # its lights show the mute: On-call's keyboard switch too (#1528)
release = Path(args.target) / 'release'
lab, cli = release / 'foxglove-lab.exe', release / 'foxglove-cli.exe'
COREAUDIO = Path(__file__).with_name('coreaudio.ps1')


def audio(*a):
    r = subprocess.run(['powershell', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', str(COREAUDIO), *a],
                       capture_output=True, text=True, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
    if r.returncode:
        raise RuntimeError(f'coreaudio {a}: {r.stderr.strip()}')
    return json.loads(r.stdout) if a[0] == 'get' else None


def comms():
    return next(e for e in audio('get') if e['role'] == 'communications')


def set_mute(muted):
    e = comms()
    audio('set', 'communications', '1' if muted else '0', str(e['volume']))


check = Checks()


def start_unmuted():
    """The case starts from unmuted; the run's `finally` mutes a microphone that was muted again."""
    if comms()['muted']:
        print('the microphone starts muted: unmuted for the run, put back at the end', flush=True)
        set_mute(False)


def key_check(name, tap, usage, want):
    """One key from the keyboard, judged in Core Audio. A microphone that already reads `want`
    would pass with the key dropped, so nothing is tapped then."""
    if comms()['muted'] == want:
        return check(f'{name} (Core Audio)', False, f'the microphone already reads muted={want}, so the key would '
                     'prove nothing: fix the earlier failure and run again', blocked=True)
    tapped = tap(usage)
    ok, e = wait(comms, lambda e: e['muted'] == want, 5)
    return check(f'{name} (Core Audio)', tapped and ok, e)


def undone(name, seen, judge):
    """A check on what unmuting takes away: judged only after muting was `seen` to bring it."""
    if not seen:
        return check(name, False, 'muting was not seen to change this, so how it reads now proves nothing: fix the '
                     'earlier line and run again', blocked=True)
    return check(name, *judge())


original_audio = audio('get')
mic_back = microphone_way_back(original_audio, COREAUDIO)
print('microphone before:', original_audio, flush=True)
if not comms().get('id'):
    check('microphone', False, 'no default capture device on this PC: needs a human', blocked=True)
    check.finish()
original_lights = rgb(lab, dict(os.environ))
print('lights before:', original_lights, flush=True)
require_underglow_reading(check, original_lights)

cfg = temp_config('foxglove-micmute-', ''.join(f'''
[plugins.bindings.{key}]
plugin = "{PLUGIN}"
action = "{action}"
''' for key, action in (('F15', 'toggle'), ('F16', 'mute'), ('F17', 'unmute'))))
stage = cfg.parent / 'plugin'
stage.mkdir()
shutil.copy(REPO / 'crates/plugin-mic-mute/plugin.toml', stage)
shutil.copy(release / 'mic-mute.exe', stage)
dump = cfg / 'panel.pbm'
RIGHT_LAG = 10


def ink():
    """The share of lit pixels in the frame the app last sent to the Info screen."""
    raw = dump.read_bytes()
    bits = raw[raw.index(b'\n', raw.index(b'\n') + 1) + 1:]
    return sum(bin(b).count('1') for b in bits) / (len(bits) * 8)


changed = False
try:
    with App(args.app, cfg, {'FOXGLOVE_DEV_UNSIGNED_PLUGINS': '1', 'FOXGLOVE_PLUGINS_AUTOINSTALL': str(stage),
                             'FOXGLOVE_DUMP_PANEL': str(dump)}, plugins=['mic-mute'], real_mic=True, real_keyboard=True) as app:
        lights_changing(underglow_way_back(original_lights))
        changed = True
        lights_changing(mic_back, MICROPHONE_SAID)  # on record before the first change (#1449)
        start_unmuted()

        def facts():
            out = subprocess.run([str(cli), 'facts', 'mic.*'], capture_output=True, text=True, env=app.env, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0)).stdout
            return dict(re.findall(r'^(mic\.\w+) = (.*)$', out, re.M))

        def lab_run(name, step):
            suite = cfg / f'{name}.toml'
            suite.write_text(f'schema = 1\n[[cases]]\nname = "{name}"\ndescription = "{name}"\nsteps = [{step}]\n')
            r = subprocess.run([str(lab), '--allow-app', 'run', '--suite', str(suite), '--non-interactive', '--out',
                                str(cfg / f'{name}-{time.time_ns()}')], capture_output=True, text=True, env=app.env, cwd=REPO, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
            return f'PASS {name}' in r.stdout

        on_screen = lambda: lab_run('readback', f'{{ panel_dump = {{ path = "{dump.as_posix()}", within_ms = 4000 }} }}')
        tap = lambda usage: lab_run('tap', f'{{ invoke = {{ behavior = "kp", param1 = {usage}, hold_ms = 30 }} }}')
        read = lambda: rgb(lab, app.env)

        ok, f = wait(facts, lambda f: f.get('mic.state') == 'unmuted', 30)
        check('mic.state unmuted at start', ok, f)
        time.sleep(6)  # LIVE from the start has gone
        base = ink()

        set_mute(True)
        said_muted = check('Core Audio mute: mic.state muted', *wait(facts, lambda f: f.get('mic.state') == 'muted', 5))
        red = leased_colour(check, 'muted: red high-priority underglow on both halves', read, original_lights, 0,
                            RIGHT_LAG)
        ok, level = wait(ink, lambda v: v > 0.5, 5)
        screen = check('muted: the bright MUTED screen on the Info screen', ok, f'{level:.0%} lit (before {base:.0%})')
        check('muted: the MUTED frame is on the screen (D7 06)', on_screen(), 'panel_dump readback')

        set_mute(False)
        undone('Core Audio unmute: mic.state unmuted', said_muted,
               lambda: wait(facts, lambda f: f.get('mic.state') == 'unmuted', 5))

        def left_muted():
            ok, level = wait(ink, lambda v: v < 0.5, 3, poll=0.1)
            return ok, f'{level:.0%} lit'

        undone('unmuted: MUTED leaves the panel (LIVE)', screen, left_muted)
        given_back(check, 'unmuted: the lights go back', red, read, original_lights, RIGHT_LAG)
        time.sleep(5)
        undone('LIVE shows for a few seconds, then the panel is back', screen,
               lambda: (abs(ink() - base) < 0.1, f'{ink():.0%} lit, {base:.0%} before'))

        if locked():
            check('keys (toggle, mute, unmute)', False, 'the PC is locked, so Windows delivers no hotkeys', blocked=True)
        else:
            for name, usage, want in (('toggle mutes', F15, True), ('toggle unmutes', F15, False),
                                      ('mute key mutes', F16, True), ('unmute key unmutes', F17, False)):
                key_check(name, tap, usage, want)
                time.sleep(1)
finally:
    try:
        for e in original_audio:  # exactly as it was, even after a failure
            if e.get('id'):
                audio('set', e['role'], '1' if e['muted'] else '0', str(e['volume']))
        now = audio('get')
        back = [(e['muted'], e['volume']) for e in now] == [(e['muted'], e['volume']) for e in original_audio]
        print('microphone restored:' if back else 'MICROPHONE NOT RESTORED:', now, flush=True)
        if back:
            lights_put_back(mic_back)
    finally:  # the lights go back even when the microphone could not be read again
        if changed:
            put_lights_back(check, args.app, lab, original_lights)
check('microphone left exactly as it was', back, now if back else f'{now}. {mic_back}')
check.finish()
