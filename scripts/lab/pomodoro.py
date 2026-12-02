"""Board check for the Pomodoro plugin (#209/#255) on the real keyboard.

Foxglove runs on a temp config with the focus timer auto-installed (test hook), `pause` bound to F13
and `reset` to F14. Checks:
- facts: focus.state "focus", focus.remaining counting down;
- Info screen: the countdown frame changes every second in FOXGLOVE_DUMP_PANEL, and the frame the
  app sent is on the screen (D7 06 readback, tests/hil panel_dump);
- underglow: the focus lease shows red on both halves;
- F13 from the keyboard (D7 02 &kp F13, tests/hil/app-actions.toml) pauses: focus.paused, the
  lease is given back (lights as before), the panel stops ticking; F13 again resumes;
- F14 starts a new focus period (focus.remaining back near 25:00);
- a crash (focus-timer.exe killed): Foxglove restarts it, the countdown carries on from its
  deadline, and the lease is taken again. (A lease ending with its connection is leases.py's case.)
The lights are put back through the app's API at the end (a hard-stopped app can't give a lease
back), also when a step fails, and that is a check (labkit.underglow_kept; a run that is killed
says how to put them back).
The key steps need an unlocked PC (BLOCKED otherwise; the rest still runs).

    python scripts/lab/pomodoro.py --app app/target/lab/release/foxglove.exe      (exit 0 PASS, 1 FAIL, 2 BLOCKED)
Build first: cargo build --release -p plugin-focus-timer -p foxglove-cli -p foxglove-lab.
"""
import argparse, re, shutil, subprocess, time
from pathlib import Path
from labkit import (App, tool_arg, Checks, REPO, TARGET, given_back, kill, leased_colour, locked, ps,
                    require_real_keyboard, rgb, temp_config, underglow_kept, wait)

PLUGIN = 'org.foxglove.focus-timer'
ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
ap.add_argument('--app', required=True, type=tool_arg('--app'))
ap.add_argument('--target', default=str(TARGET), type=tool_arg('--target', 'dir'), help='where focus-timer.exe, foxglove-cli and foxglove-lab are built')
args = ap.parse_args()
require_real_keyboard()  # the real keyboard: On-call's switch only (#1528)
release = Path(args.target) / 'release'
lab, cli = release / 'foxglove-lab.exe', release / 'foxglove-cli.exe'

cfg = temp_config('foxglove-pomodoro-', f'''
[plugins.bindings.F13]
plugin = "{PLUGIN}"
action = "pause"

[plugins.bindings.F14]
plugin = "{PLUGIN}"
action = "reset"
''')
stage = cfg.parent / 'plugin'
stage.mkdir()
shutil.copy(REPO / 'crates/plugin-focus-timer/plugin.toml', stage)
shutil.copy(release / 'focus-timer.exe', stage)
dump = cfg / 'panel.pbm'
check = Checks()


def key_check(name, tap, usage, facts, took, known=bool):
    """One timer key, judged by what the timer does: the keyboard answering "ok" to the tap does
    not say the key reached the PC (#1564). A timer that already reads as the key would leave it
    proves nothing, so nothing is tapped then."""
    before = facts()
    if not known(before):
        return check(name, False, f'the timer could not be read before the key ({before}), so nothing was tapped: fix '
                     'the earlier failure and run again', blocked=True)
    if took(before):
        return check(name, False, f'the timer already reads as the key would leave it ({before}), so nothing was '
                     'tapped: fix the earlier failure and run again', blocked=True)
    sent = tap(usage)
    ok, f = wait(facts, took, 3)
    return check(name, sent and ok, f'tap sent {sent}; {f}')


def carried_on(facts, remaining, left, killed_at):
    """Whether the restarted plugin counts down from the old one's deadline: (ok, detail). A
    reading counts once a later, lower one shows a running timer (a fact the old process left does
    not tick). A new period would read at least 25:00 less the time since the kill."""
    first = []

    def ticking(f):
        r = remaining(f) if f else None
        if r is None:
            return False
        if not first:
            first.append(r)
        return r < first[0]

    ok, f = wait(facts, ticking, 15)
    ok = ok and remaining(f) <= left and remaining(f) < FRESH - (time.time() - killed_at) - 2
    return ok, f'{left} before -> {f}'


def crash_checks(pids, facts, remaining, read, original):
    """The plugin is killed: Foxglove restarts it, and the new one carries the countdown on and takes
    the lease again. BLOCKED when nothing crashed: not running, or still running after the kill. The
    countdown is BLOCKED unless it was read running, far enough into its period, before the kill."""
    names = ('crash: Foxglove restarts the plugin',
             'crash: the countdown carries on from its deadline (no reset)',
             'crash: the restarted plugin leases red again')

    def reading():
        f = facts()
        return f, remaining(f) if f else None

    crashed, ok, now = pids(), False, []
    if crashed:
        before, left = reading()
        if left is not None and left > FRESH - SETTLE and before.get('focus.paused') == 'false':
            time.sleep(left - (FRESH - SETTLE))  # a period just begun reads like a reset one
            before, left = reading()
        killed_at = time.time()
        kill('focus-timer')
        ok, now = wait(pids, lambda p: p and not set(p) & set(crashed), 15)
    if not crashed or set(now) & set(crashed):
        why = (f'focus-timer {crashed} still runs after the kill, so nothing crashed: end it in Task Manager '
               'and run again' if crashed else
               'focus-timer was not running, so there was nothing to crash: fix the earlier failure and run again')
        for name in names:
            check(name, False, why, blocked=True)
        return
    check(names[0], ok, f'{crashed} -> {now}')
    if not ok:
        for name in names[1:]:
            check(name, False, 'the plugin did not come back')
        return
    if left is None or left > FRESH - SETTLE or before.get('focus.paused') != 'false':
        check(names[1], False, f'the timer was not read running, {SETTLE} s or more into its period, before the kill '
              f'({before}), so a reset could not be told apart: fix the earlier failure and run again', blocked=True)
    else:
        check(names[1], *carried_on(facts, remaining, left, killed_at))
    leased_colour(check, names[2], read, original, 0, RIGHT_LAG)


RIGHT_LAG = 10
FRESH = 25 * 60  # a new focus period, in seconds
SETTLE = 15  # how far into its period the countdown must be at the kill
original = rgb(lab, {**__import__('os').environ})
print('lights before:', original, flush=True)

with underglow_kept(check, args.app, lab, original) as changing, App(args.app, cfg, {
        'FOXGLOVE_DEV_UNSIGNED_PLUGINS': '1', 'FOXGLOVE_PLUGINS_AUTOINSTALL': str(stage),
        'FOXGLOVE_DUMP_PANEL': str(dump)}, plugins=['focus-timer'], real_keyboard=True) as app:
    changing()

    def facts():
        out = subprocess.run([str(cli), 'facts', 'focus.*'], capture_output=True, text=True, env=app.env, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0)).stdout
        return dict(re.findall(r'^(focus\.\w+) = (.*)$', out, re.M))

    def remaining(f=None):
        v = (f or facts()).get('focus.remaining', '')
        return int(v) if v.isdigit() else None

    def frames(seconds):
        """Distinct panel frames the app sent over `seconds`."""
        seen, end = set(), time.time() + seconds
        while time.time() < end:
            try:
                seen.add(dump.read_bytes())
            except OSError:
                pass
            time.sleep(0.1)
        return len(seen)

    def on_screen():
        suite = cfg / 'readback.toml'
        suite.write_text('schema = 1\n[[cases]]\nname = "readback"\ndescription = "dump on screen"\n'
                         f'steps = [{{ panel_dump = {{ path = "{dump.as_posix()}", within_ms = 4000 }} }}]\n')
        r = subprocess.run([str(lab), '--allow-app', 'run', '--suite', str(suite), '--non-interactive', '--out',
                            str(cfg / f'rb-{time.time_ns()}')], capture_output=True, text=True, env=app.env, cwd=REPO, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
        return 'PASS readback' in r.stdout

    def tap(key_usage):
        suite = cfg / 'tap.toml'
        suite.write_text('schema = 1\n[[cases]]\nname = "tap"\ndescription = "tap an F13-F24 key"\n'
                         f'steps = [{{ invoke = {{ behavior = "kp", param1 = {key_usage}, hold_ms = 30 }} }}]\n')
        r = subprocess.run([str(lab), '--allow-app', 'run', '--suite', str(suite), '--non-interactive', '--out',
                            str(cfg / f'tap-{time.time_ns()}')], capture_output=True, text=True, env=app.env, cwd=REPO, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
        return 'PASS tap' in r.stdout

    read = lambda: rgb(lab, app.env)
    ok, f = wait(facts, lambda f: remaining(f) is not None, 30)
    check('Pomodoro installed and publishing', ok and f.get('focus.state') == 'focus', f)
    a = remaining(); time.sleep(3); b = remaining()
    check('focus.remaining counts down', a is not None and b is not None and b < a, (a, b))
    n = frames(4)
    check('Info screen ticks every second', n >= 3, f'{n} distinct frames in 4 s')
    check('the countdown frame is on the left screen (D7 06)', on_screen(), 'panel_dump readback')
    red = leased_colour(check, 'focus lease shows red on both halves', read, original, 0, RIGHT_LAG)

    if locked():
        check('keys (F13 pause, F14 reset)', False, 'the PC is locked, so Windows delivers no hotkeys', blocked=True)
    else:
        pausable = lambda f: 'focus.paused' in f
        paused = key_check('keyboard taps F13 (D7 02 &kp F13) and the timer pauses', tap, 0x70068, facts,
                           lambda f: f.get('focus.paused') == 'true', pausable)
        given_back(check, 'paused: the lease is given back (lights as before the plugin)', red, read,
                   original, RIGHT_LAG, due=paused)  # a timer not paused rightly keeps its lease
        if paused:
            a = remaining(); n = frames(3); b = remaining()
            check('paused: time and panel hold still', a is not None and a == b and n == 1,
                  f'remaining {a} -> {b}, {n} frames in 3 s')
        else:
            check('paused: time and panel hold still', False, 'the key was not seen to pause the timer: fix the '
                  'earlier line and run again', blocked=True)
        if key_check('F13 again resumes', tap, 0x70068, facts, lambda f: f.get('focus.paused') == 'false', pausable):
            leased_colour(check, 'resumed: red again', read, original, 0, RIGHT_LAG)
        time.sleep(3)
        key_check('keyboard taps F14 and a new focus period starts', tap, 0x70069, facts,
                  lambda f: (remaining(f) or 0) >= FRESH - 3,
                  lambda f: str(f.get('focus.remaining', '')).isdigit())

    pids = lambda: ps('(Get-Process focus-timer -ErrorAction SilentlyContinue).Id').split()
    crash_checks(pids, facts, remaining, read, original)

check.finish()
