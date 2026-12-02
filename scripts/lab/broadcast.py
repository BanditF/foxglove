"""Board check for Broadcast Status (#211/#276) against a stand-in for OBS's WebSocket server.

No OBS is needed (and nothing can go live): obs_mock.py speaks obs-websocket v5 on 127.0.0.1:4455 with
a password generated for this run. The password goes into the plugin's secret (Credential Manager,
plugin_secret.ps1) and is deleted at the end. Foxglove runs on a temp config with the plugin
auto-installed (test hook). Checks, on the real keyboard:
- connects with the password: broadcast.connected, READY briefly, then Foxglove's panel again;
- streaming: red on both halves, a held LIVE screen (also on the screen, D7 06); the scene shows and
  follows a switch; recording too: LIVE + REC; recording only: red; paused: amber;
- everything stopped: the lights as before, READY for a few seconds, then Foxglove's panel;
- OBS quits: NOT CONNECTED briefly, lights back; OBS back: reconnected within 30 s plus margin;
- a wrong password: refused (plugin.log says so) and tried again; the right one: connected.

    python scripts/lab/broadcast.py --app app/target/lab/release/foxglove.exe      (exit 0 PASS, 1 FAIL)

--real-obs: against real OBS instead (WebSocket server on, port 4455). The person at the PC saves its
password in the Plugins tab of the Foxglove window the script opens (the secret store is per plugin,
so a password saved earlier is used as is). That window is on the user's desktop, so this mode also
needs On-call's window switch (FOXGLOVE_LAB_REAL_WINDOWS=1, #1528); without --real-obs the lab app
shows no window. The script only watches and tells the person at the PC what to click in OBS:
recording, pause, resume, a scene switch, stop, quit, start again. Recording only: if streaming
ever shows, the run fails.
The lights are put back at the end, also when a step fails, and that is a check
(labkit.underglow_kept; a run that is killed says how to put them back).
Build first: cargo build --release -p plugin-broadcast-status -p foxglove-cli -p foxglove-lab.
"""
import argparse, os, re, secrets, shutil, subprocess, time
from pathlib import Path

from labkit import (App, tool_arg, Checks, REPO, TARGET, given_back, leased_colour, require_real_keyboard,
                    require_real_windows, rgb, temp_config, underglow_kept, wait)
from obs_mock import ObsMock

HERE = Path(__file__).resolve().parent
ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
ap.add_argument('--app', required=True, type=tool_arg('--app'))
ap.add_argument('--target', default=str(TARGET), type=tool_arg('--target', 'dir'), help='where broadcast-status.exe, foxglove-cli and foxglove-lab are built')
ap.add_argument('--real-obs', action='store_true', help='watch real OBS; a person clicks in OBS when asked')
args = ap.parse_args()
require_real_keyboard()  # the real keyboard: On-call's switch only (#1528)
if args.real_obs:
    require_real_windows()  # the password is saved by hand in the app's window (#1528)

PLUGIN = 'org.foxglove.broadcast-status'
release = Path(args.target) / 'release'
lab, cli = release / 'foxglove-lab.exe', release / 'foxglove-cli.exe'


def secret(command, value=None):
    env = {**os.environ, 'FOXGLOVE_LAB_SECRET': value or ''}
    subprocess.run(['powershell', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', str(HERE / 'plugin_secret.ps1'),
                    command, PLUGIN, 'obs-password'], env=env, check=True, capture_output=True, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))


class Done(Exception):
    """The case has said all it can: leave it, putting back what it changed."""


def waits_for_obs(connected, facts, connections):
    """The plugin runs (it publishes "not connected") and never even connected to the mock."""
    return not connected and facts.get('connected') == 'false' and not connections


check = Checks()
original = rgb(lab, dict(os.environ))
print('lights before:', original, flush=True)
cfg = temp_config('foxglove-broadcast-')
stage = cfg.parent / 'plugin'
stage.mkdir()
shutil.copy(REPO / 'crates/plugin-broadcast-status/plugin.toml', stage)
shutil.copy(release / 'broadcast-status.exe', stage)
dump = cfg / 'panel.pbm'
if args.real_obs:
    mock = None  # the user's OBS, with the password they saved in the Plugins tab
else:
    password = secrets.token_urlsafe(18)  # a test value for this run only; never printed
    secret('set', password)
    mock = ObsMock(password)
    mock.start()
RIGHT_LAG = 10
try:
    with underglow_kept(check, args.app, lab, original) as changing, App(args.app, cfg, {
            'FOXGLOVE_DEV_UNSIGNED_PLUGINS': '1', 'FOXGLOVE_PLUGINS_AUTOINSTALL': str(stage),
            'FOXGLOVE_DUMP_PANEL': str(dump)}, plugins=['broadcast-status'], real_keyboard=True,
            real_windows=args.real_obs) as app:
        changing()

        def facts():
            out = subprocess.run([str(cli), 'facts', 'broadcast.*'], capture_output=True, text=True, env=app.env, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0)).stdout
            return dict(re.findall(r'^broadcast\.(\w+) = (.*)$', out, re.M))

        def frame():
            try:
                return dump.read_bytes()
            except OSError:
                return b''

        def near(b, other=None):
            """Foxglove's own panel: the frame from before, give or take the clock's digits."""
            other = base if other is None else other
            return len(b) == len(other) and sum(x != y for x, y in zip(b, other)) < 0.08 * len(b)

        def on_screen():
            suite = cfg / 'readback.toml'
            suite.write_text('schema = 1\n[[cases]]\nname = "readback"\ndescription = "dump on screen"\n'
                             f'steps = [{{ panel_dump = {{ path = "{dump.as_posix()}", within_ms = 4000 }} }}]\n')
            r = subprocess.run([str(lab), '--allow-app', 'run', '--suite', str(suite), '--non-interactive', '--out',
                                str(cfg / f'rb-{time.time_ns()}')], capture_output=True, text=True, env=app.env, cwd=REPO, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
            return 'PASS readback' in r.stdout

        def plugin_log():
            logs = list(cfg.rglob('plugin.log'))
            return logs[0].read_text(errors='replace') if logs else ''

        read = lambda: rgb(lab, app.env)
        colour = lambda name, hue, tol=5: leased_colour(check, name, read, original, hue, RIGHT_LAG, tol)
        back = lambda name, taken, due=True: given_back(check, name, taken, read, original, RIGHT_LAG, due)
        if args.real_obs:
            print('>>> In the Foxglove window this script opened: Plugins → Broadcast Status → '
                  'OBS WebSocket password → Save (unless it is saved already)', flush=True)
        ok, f = wait(facts, lambda f: f.get('connected') == 'true', 300 if args.real_obs else 30)
        if not args.real_obs and waits_for_obs(ok, f, mock.connections):
            check('connects with the password from the secret store', False,
                  'the plugin never tried the mock: it connects only once an obs64.exe window appears, and this '
                  'run has no stand-in for one (#1565). Run with --real-obs', blocked=True)
            raise Done
        check('connects with the password from the secret store', ok, f)
        time.sleep(6)  # READY's few seconds pass
        base = frame()
        frames = {}

        if args.real_obs:
            def step(ask, name, pred, seconds=180):
                print(f'>>> In OBS: {ask}', flush=True)
                ok, f = wait(facts, lambda f: pred(f) or f.get('streaming') == 'true', seconds)
                if f.get('streaming') == 'true':
                    check('never streaming', False, 'OBS is streaming: stop it now')
                    raise Done
                return check(name, ok and pred(f), f)

            step('click Start Recording', 'recording: broadcast.recording', lambda f: f.get('recording') == 'true')
            colour('recording: red on both halves', 0)
            ok, frames['rec'] = wait(frame, lambda b: b and not near(b), 5)
            check('recording: the REC screen (D7 06 too)', ok and on_screen(), 'frame changed, on the screen')
            step('click Pause (the pause button next to Stop Recording)', 'paused: broadcast.paused',
                 lambda f: f.get('paused') == 'true')
            colour('paused: amber on both halves', 35, 10)
            step('click Resume', 'resumed', lambda f: f.get('paused') == 'false' and f.get('recording') == 'true')
            taken = colour('resumed: red again', 0)
            scene = facts().get('scene')
            step('switch to another scene (add one first if there is only one)', 'scene switch: broadcast.scene follows',
                 lambda f: f.get('scene') not in (None, scene))
            stopped = step('click Stop Recording', 'stopped: broadcast.recording false',
                           lambda f: f.get('recording') == 'false')
            back('stopped: the lights as before', taken, stopped)
            check("stopped: READY, then Foxglove's panel", *wait(lambda: near(frame()), bool, 10))
            step('quit OBS (File → Exit)', 'OBS quits: broadcast.connected false', lambda f: f.get('connected') == 'false')
            print('>>> In OBS: start OBS again', flush=True)
            t = time.time()
            ok, f = wait(facts, lambda f: f.get('connected') == 'true', 240)
            check('OBS back: reconnects (within 30 s of OBS being up)', ok, f'{time.time() - t:.0f} s after asking, {f}')
            raise Done

        mock.set(streaming=True)
        check('streaming: broadcast.streaming', *wait(facts, lambda f: f.get('streaming') == 'true', 5))
        colour('streaming: red on both halves', 0)
        ok, frames['live'] = wait(frame, lambda b: b and b != base, 5)
        check('streaming: the LIVE screen replaces the panel', ok, 'frame changed')
        check('streaming: LIVE is on the screen (D7 06)', on_screen(), 'panel_dump readback')
        mock.set(scene='Gaming')
        check('scene switch: broadcast.scene follows', *wait(facts, lambda f: f.get('scene') == 'Gaming', 5))
        ok, frames['live-gaming'] = wait(frame, lambda b: b not in (base, frames['live']), 5)
        check('scene switch: the panel shows the new scene', ok, 'frame changed')
        mock.set(recording=True)
        ok, frames['both'] = wait(frame, lambda b: b not in (base, frames['live'], frames['live-gaming']), 5)
        check('streaming + recording: the LIVE + REC screen', ok and facts().get('recording') == 'true', facts())
        mock.set(streaming=False)
        ok, frames['rec'] = wait(frame, lambda b: b not in (base, frames['both'], frames['live-gaming']), 5)
        check('recording only: the REC screen', ok, 'frame changed')
        colour('recording only: still red (normal lease)', 0)
        mock.set(paused=True)
        taken = colour('recording paused: amber on both halves', 35, 10)
        check('recording paused: broadcast.paused', facts().get('paused') == 'true', facts())
        mock.set(recording=False)
        back('everything stopped: the lights as before', taken)
        ok, ready = wait(frame, lambda b: b not in (frames['rec'],), 3, poll=0.1)
        check('everything stopped: READY shows', ok and not near(ready), 'frame changed')
        check("...then Foxglove's panel again", *wait(lambda: near(frame()), bool, 8))

        mock.set(recording=True)
        taken = colour('recording again: red on both halves', 0)
        mock.stop()
        ok, f = wait(facts, lambda f: f.get('connected') == 'false', 5)
        check('OBS quits: broadcast.connected false', ok, f)
        back('OBS quits: the lights come back', taken)
        check('OBS quits: NOT CONNECTED briefly, then the panel', *wait(lambda: near(frame()), bool, 10))
        time.sleep(5)  # let the retry back off a little
        mock = ObsMock(password)
        mock.start()
        t = time.time()
        ok, f = wait(facts, lambda f: f.get('connected') == 'true', 45)
        check('OBS back: reconnects within the 30 s retry', ok, f'{time.time() - t:.0f} s, {f}')

        mock.stop()
        mock = ObsMock(secrets.token_urlsafe(18))  # OBS now wants a different password
        mock.start()
        ok, _ = wait(lambda: mock.log.count('auth refused'), lambda n: n >= 2, 40)
        check('wrong password: refused and tried again', ok, f"{mock.log.count('auth refused')} attempts refused")
        check('wrong password: plugin.log says so', 'refused the password' in plugin_log(), plugin_log().strip().splitlines()[-1:])
        mock.stop()
        mock = ObsMock(password)
        mock.start()
        check('right password again: connected', *wait(facts, lambda f: f.get('connected') == 'true', 45))
except Done:
    pass
finally:
    if mock:
        mock.stop()
        secret('delete')
check.finish()
