"""Board check for key-triggered plugin actions (#212): a key on the keyboard pauses the focus timer.

Starts Foxglove on a temp FOXGLOVE_CONFIG_DIR with the focus timer auto-installed (test hook) and its
pause action bound to F13 in foxglove.toml [plugins.bindings]. The keyboard then taps F13
(tests/hil/app-actions.toml, D7 02 &kp F13), and foxglove-cli reads the timer's facts: focus.paused
turns true and focus.remaining stops; a second tap resumes it. The user's real settings are never
touched. Whatever Foxglove was running is stopped first and started again after (by path). The
focus timer takes the keyboard's underglow: it is read before anything is stopped (BLOCKED without
a reading), put back at the end and checked (labkit.put_lights_back); a run that is killed starts
the user's Foxglove again and says how to put the lights back (restore_guard.py).

    python scripts/lab/plugin_actions.py --app app/target/lab/release/foxglove.exe
Build first: scripts/pack-plugin.ps1 plugin-focus-timer, cargo build --release -p foxglove-cli
-p foxglove-lab, and the lab app (labkit.LAB_BUILD_COMMAND, #1449). Exit code 0 on PASS, 1 on FAIL,
2 when BLOCKED: On-call's FOXGLOVE_APP_OK=1 isn't set; the app isn't a lab build; the PC is locked
(Windows then delivers no hotkeys at all, so the case needs an unlocked session); or On-call's
keyboard switch FOXGLOVE_LAB_REAL_KEYBOARD=1 isn't set (the case types on the real keyboard,
#1528).
"""
import argparse, ctypes, os, re, shutil, subprocess, sys, time
from pathlib import Path

from labkit import (PIPE, REPO, TARGET, give_back, ps, said_before_timeout, lights_changing, put_lights_back, require_app_ok, require_lab_build,
                    require_real_keyboard, rgb, start_guard, temp_folder, tool_arg, underglow_way_back)  # tool_arg: absolute paths, relative ones from the repo root (#618)
import appdata_redirect  # in scripts/, which labkit puts on the path: after labkit
import lab_env
import realdesk
PLUGIN = 'org.foxglove.focus-timer'
# Exactly the app's process name: test binaries such as foxglove_plugin_host-*.exe are other
# sessions' work and must never be stopped.
STOP_FOXGLOVE = (f"Get-Process -Name foxglove -ErrorAction SilentlyContinue | {realdesk.NOT_A_LANE} | "
                 "% { $_.Path; Stop-Process -Id $_.Id -Confirm:$false }")
KEY_CHECKS = ('keyboard taps F13 (D7 02 &kp F13) and the timer pauses', 'paused timer holds still',
              'a second F13 resumes it', 'resumed timer counts down')

ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
ap.add_argument('--app', required=True, type=tool_arg('--app'), help='the Foxglove build under test')
ap.add_argument('--plugin', type=tool_arg('--plugin', 'dir'), default=str(TARGET / 'plugins' / PLUGIN), help='staged plugin folder')
ap.add_argument('--cli', type=tool_arg('--cli'), default=str(TARGET / 'release' / 'foxglove-cli.exe'))
ap.add_argument('--lab', type=tool_arg('--lab'), default=str(TARGET / 'release' / 'foxglove-lab.exe'))
args = ap.parse_args()
require_app_ok()  # this case launches Foxglove: On-call's OK only
require_lab_build(args.app)  # a lab build (#1449), asked before the user's app is stopped
require_real_keyboard()  # the real keyboard: On-call's switch only (#1528)
for p in (args.plugin / 'plugin.toml',):
    if not p.exists():
        sys.exit(f'missing {p}')

# A locked PC sends keys to the secure desktop, and no global hotkey fires.
if not ctypes.windll.user32.OpenInputDesktop(0, False, 0x0100):
    print('BLOCKED: the PC is locked (no input desktop), so Windows delivers no hotkeys; run it unlocked')
    sys.exit(2)

# The keymap cache the runner resolves &kp with, asked for before anything is stopped. A packaged
# app's shell (a Claude Code session) sees its own private copy of AppData: not the user's file.
keymaps = sorted((Path(os.environ['APPDATA']) / 'Foxglove' / 'config').glob('keymap-*.studio'))
private = [k for k in keymaps if appdata_redirect.check(k)]
if not keymaps or private:
    why = f"{private[0]} is a packaged app's private copy" if private else 'no keymap-*.studio in the settings folder'
    print(f'BLOCKED: {why}, so &kp may not resolve; run it from a normal PowerShell window, after Foxglove has '
          'read the keymap once; nothing was changed')
    sys.exit(2)

root = temp_folder('foxglove-actions-')
cfg = root / 'config'
cfg.mkdir()
for k in keymaps:
    shutil.copy(k, cfg)
(cfg / 'foxglove.toml').write_text(
    f'schema = 1\n\n[plugins.bindings.F13]\nplugin = "{PLUGIN}"\naction = "pause"\n', encoding='utf-8')
# The test app's environment is built, not copied (lab_env, #1528): no switch from the shell, the
# keyboard switch this case asked for, and this run's own local API name, which the command-line
# client and the lab tool below ask too. It carries the lab's launch marker (asked for above), so
# with the temp settings folder the lab build's pipe treats this as a lab run (#1449).
env = lab_env.child_env(os.environ, cfg, PIPE, real_keyboard=True)

results = []
blocked_checks = []
def check(name, ok, detail, blocked=False):
    (blocked_checks if blocked else results).append(name if blocked else ok)
    print(f"{'BLOCKED' if blocked else 'PASS' if ok else 'FAIL'} {name}: {detail}", flush=True)
    return ok and not blocked


def facts():
    out = subprocess.run([str(args.cli), 'facts', 'focus.*'], capture_output=True, text=True, env=env, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0)).stdout
    return dict(re.findall(r'^(focus\.\w+) = (.*)$', out, re.M))


def wait_facts(pred, seconds):
    end = time.time() + seconds
    while True:
        f = facts()
        if pred(f) or time.time() > end:
            return pred(f), f
        time.sleep(0.3)


def remaining(f):
    return int(f['focus.remaining']) if f.get('focus.remaining', '').lstrip('-').isdigit() else None


def counting(seconds=3.5):
    """True when focus.remaining goes down over `seconds`, False when it holds still."""
    a = remaining(facts())
    time.sleep(seconds)
    b = remaining(facts())
    return a is not None and b is not None and b < a, (a, b)


def tap_f13():
    r = subprocess.run([str(args.lab), '--allow-app', 'run', '--suite', str(REPO / 'tests/hil/app-actions.toml'),
                        '--non-interactive', '--out', str(root / f'lab-{time.time_ns()}')],
                       capture_output=True, text=True, env=env, cwd=REPO, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
    return 'PASS f13-tap' in r.stdout, (r.stdout + r.stderr).strip().splitlines()[-1:]


def kill_plugin():  # a hard-stopped app leaves its plugin running until its next ping fails
    subprocess.run(['powershell', '-NoProfile', '-Command',
                    'Get-Process focus-timer -ErrorAction SilentlyContinue | Stop-Process -Force'], capture_output=True, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))


desk = realdesk.acquire('the key-triggered action check')  # the real keyboard, and the user's app stopped
original = rgb(args.lab, dict(os.environ))  # before anything is stopped: no reading, no run
print('lights before:', original, flush=True)
if len(original) != 2:
    print(f'BLOCKED: no reading of the underglow to put back (RGB_STATE {original}); nothing was changed')
    sys.exit(2)

try:
    stopped = ps(STOP_FOXGLOVE)  # UTF-8 both ways, so a path outside ASCII starts again
except subprocess.TimeoutExpired as e:  # each path comes before its stop: start those again
    give_back(said_before_timeout(e))
    print("stopping the user's Foxglove timed out: check that it runs, then run again", flush=True)
    raise
previous = [p for p in stopped.splitlines() if p.strip()]  # one path a line, spaces and all
time.sleep(2)
kill_plugin()
app = subprocess.Popen([str(args.app)], env={**env, 'FOXGLOVE_DEV_UNSIGNED_PLUGINS': '1',
                                            'FOXGLOVE_PLUGINS_AUTOINSTALL': str(args.plugin)}, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
try:
    start_guard(app.pid, previous)  # a killed run: it starts the user's Foxglove and says what is left
    lights_changing(underglow_way_back(original))
    ok, f = wait_facts(lambda f: remaining(f) is not None, 30)
    check('focus timer installed and publishing', ok and f.get('focus.paused') == 'false', f)
    ok, ab = counting()
    check('timer counts down before the key', ok, f'focus.remaining {ab}')
    before = facts()
    if before.get('focus.paused') != 'false':  # a dropped key would look like one that worked
        for name in KEY_CHECKS:
            check(name, False, f'the timer did not read as running before the key ({before}), so nothing was '
                  'tapped: fix the earlier failure and run again', blocked=True)
    else:
        sent, out = tap_f13()
        # The keyboard answering "ok" does not say the key reached the PC (#1564): only the timer does.
        paused, f = wait_facts(lambda f: f.get('focus.paused') == 'true', 3)
        check(KEY_CHECKS[0], sent and paused,
              f'{out}; {f}' + ('; the keyboard accepted the tap but nothing acted on it: the key may be dropped '
                               '(F13-F24 need the firmware of #1564)' if sent and not paused else ''))
        ok, ab = counting()
        check(KEY_CHECKS[1], paused and not ok and ab[0] is not None and ab[0] == ab[1],
              f'focus.remaining {ab}' + ('' if paused else '; the timer was not seen to pause, so nothing to hold'),
              blocked=not paused)
        ok, out = tap_f13()
        ok2, f = wait_facts(lambda f: f.get('focus.paused') == 'false', 3)
        resumed = check(KEY_CHECKS[2], paused and ok and ok2, f)
        ok, ab = counting()
        check(KEY_CHECKS[3], resumed and ok,
              f'focus.remaining {ab}' + ('' if resumed else '; nothing was seen to resume'))
finally:
    app.terminate()
    try:
        app.wait(10)
    except subprocess.TimeoutExpired:
        app.kill()
    kill_plugin()
    try:
        put_lights_back(check, args.app, args.lab, original)  # while no other Foxglove is up
    finally:
        restored = give_back(previous)  # to the tray, on the user's own name; never a lab build
        print('restored:', restored, flush=True)
        desk.release()
failed = not results or not all(results)
print('RESULT', 'FAIL' if failed else 'BLOCKED' if blocked_checks else 'PASS')
sys.exit(1 if failed else 2 if blocked_checks else 0)
