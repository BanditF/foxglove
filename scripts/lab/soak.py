"""The 30-minute soak (#618 exit criteria, before the H/I sitting resumes): the build under test runs
on a temp FOXGLOVE_CONFIG_DIR for 30 minutes while the keyboard goes through. That build is a lab
build (labkit.LAB_BUILD_COMMAND, #1449): the soak measures the lab build, not the release build,
and summary.json and the last lines say so.

  1. one idle -> wake (HIL resilience/right-redraw-after-wake: the left idles, a left tap wakes it,
     the right's whole-screen rewrite count must grow; HELLO bit 24). The test app's lease holds a
     plugged-in keyboard lit (#651), so the case's idle wait sends PC_STATE away first and its end
     puts the lease back (foxglove-lab's pc_away, #618),
  2. one right re-link (the dev build's split-guard hook, D7 0B: the left drops the split link
     once and the relay comes back; BLOCKED on a GA build), and
  3. one display change (the lab hook: the overlay minimized, then labkit's display_change, which
     this lab run's app counts as changed monitors, a plain posted WM_DISPLAYCHANGE being ignored,
     #1189; after the app's 2.5 s settle overlay.window must be back on screen, with its
     "(display change)" restore line),

then idles to the 30-minute mark. At the end: the app still runs, foxglove.log has no error lines
(panics, "error", "failed", "can't"; --allow takes a regex for a known-harmless line), no keyboard
health count changed during the run, the right's screen readback works (a capture of the right), and
its redraw count grew since the start.

Health counts (#1542) are since each half's boot, so the soak reads them (health.read) after the
app's connect read and again at the end (soak_health.py). The connect's "keyboard health warning"
line is ignored only when every count in it reads the same in the line and both times. The only
expected changes are step 2's own: after a passing re-link each half's split_drops must be exactly 1
higher, between two more reads taken just before and after step 2, and unchanged before and after
them. The left's relay requests failed may be 0 or 1 higher between those two reads (a request in
flight when the link drops), unchanged before and after them; the line may then read either value.
That rise is BLOCKED where it can't be placed or sized: a re-link read missing, or no row (below the
warning level) before the re-link and one after it that may be more than 1 higher. Any other change,
the right's refused count included, fails, and so does a half that restarted. A split_drops count below its
warning level has no row: with none at either read its rise is not seen, and with one only at the
end the check is BLOCKED or FAIL. Without a row both just before and just after step 2, the rise is
judged from the start to the end. With a half not read at the start or the end, no line is ignored
and the count check is BLOCKED unless something else fails it. The two re-link reads also say
whether the relay's failed requests rose during it (printed, and in summary.json).

Bounded: a watchdog ends everything at --cap-min (35) whatever runs; each lab step has its own
timeout. Before anything starts the PC must have had no user input for --idle-s (120) seconds,
the harness's own injections left out (labkit's rule, #618); otherwise BLOCKED. Cleanup: the test
app is stopped by its own PID and the user's Foxglove (stopped by its
exact name at the start) is started again by its path, to the tray. It launches the app, so it
runs only with FOXGLOVE_APP_OK=1 (On-call). The PC must stay unlocked and the keyboard untouched
while it runs. It uses the real keyboard and moves the app's overlay on the user's desktop, so it
also needs On-call's keyboard and window switches (FOXGLOVE_LAB_REAL_KEYBOARD=1,
FOXGLOVE_LAB_REAL_WINDOWS=1; BLOCKED otherwise, #1528).

    FOXGLOVE_APP_OK=1 python scripts/lab/soak.py --app app/target/lab/release/foxglove.exe
    (exit 0 PASS, 1 FAIL, 2 BLOCKED)
"""
import argparse, json, os, re, subprocess, threading, time
import soak_health
from labkit import (App, tool_arg, Checks, REPO, TARGET, Windows, connect, log_lines, remove_temp_folders, require_app_ok,
                    require_real_keyboard, require_real_windows, require_user_idle, temp_config, wait)

ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
ap.add_argument('--app', required=True, type=tool_arg('--app'), help='the Foxglove lab build under test')
ap.add_argument('--lab', default=str(TARGET / 'release' / 'foxglove-lab.exe'), type=tool_arg('--lab'))
ap.add_argument('--minutes', type=float, default=30, help='how long the soak runs')
ap.add_argument('--cap-min', type=float, default=35, help='hard stop, whatever runs')
ap.add_argument('--allow', action='append', default=[], help='regex of a log line that is not an error')
ap.add_argument('--idle-s', type=float, default=120, help="the user's idle needed before it starts")
args = ap.parse_args()
require_app_ok()
require_real_keyboard()  # the real keyboard: On-call's switch only (#1528)
require_real_windows()  # the overlay on the desktop: On-call's switch only (#1528)
require_user_idle(args.idle_s)
if args.minutes >= args.cap_min:
    raise SystemExit('--minutes must be under --cap-min')
check = Checks()
start = time.time()
out = REPO / 'lab-reports' / time.strftime('soak-%Y%m%dT%H%M%SZ', time.gmtime())
out.mkdir(parents=True, exist_ok=True)
ERROR = re.compile(r"panick|\berror\b|\bfailed\b|can't|cannot", re.I)


def left():
    return max(0.0, start + args.cap_min * 60 - time.time())


def lab(*a, env=None, timeout=180):
    """One foxglove-lab command next to the test app, within the cap."""
    return subprocess.run([args.lab, '--allow-app', *a], capture_output=True, text=True, encoding='utf-8',
                          errors='replace', env=env, cwd=REPO,
                          timeout=min(timeout, max(1, left() - 30)), creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))


def suite(name, steps, env):
    path = out / f'{name}.toml'
    path.write_text(f'schema = 1\n[[cases]]\nname = "{name}"\ndescription = "{name}"\nsteps = [\n  ' +
                    ',\n  '.join(steps) + ',\n]\n', encoding='utf-8')
    try:
        lab('run', '--suite', str(path), '--non-interactive', '--out', str(out / name), env=env)
        case = json.loads((out / name / 'report.json').read_text(encoding='utf-8'))['cases'][0]
    except (OSError, subprocess.TimeoutExpired, json.JSONDecodeError, IndexError) as e:
        return 'FAIL', [f'{name}: {e}']
    return case['status'], [s['actual'] for s in case['steps']]


def health(api, when, seconds):
    """The keyboard's health counts, read again within `seconds` until both halves answer."""
    _, r = wait(lambda: soak_health.take(api), soak_health.Reading.complete, seconds, poll=10)
    (out / f'health-{when}.json').write_text(json.dumps({'rows': r.rows, 'missing': r.missing}, indent=1),
                                             encoding='utf-8')
    print(f'health reading {when}: {r.missing or "both halves read"}', flush=True)
    return r


def redraws(env):
    """The right's whole-screen rewrites as `foxglove-lab status` reads them, or None."""
    try:
        text = lab('status', env=env, timeout=60).stdout
    except (OSError, subprocess.TimeoutExpired):
        return None
    m = re.search(r'^RIGHT_REDRAWS: (\d+)', text, re.M)
    return int(m.group(1)) if m else None


cfg = temp_config('foxglove-soak-')
relay_failed = []
with App(args.app, cfg, real_keyboard=True, real_windows=True) as app:
    # The hard stop: the test app by its own PID, then out (App's cleanup can't run after this,
    # so the user's Foxglove is given back here, as that cleanup does it).
    def hard_stop():
        print(f'SOAK: hard stop at {args.cap_min} min', flush=True)
        app.proc.kill()
        try:
            app.restore()
        finally:
            print('RESULT FAIL', flush=True)
            remove_temp_folders()  # os._exit runs no atexit
            os._exit(1)
    watchdog = threading.Timer(args.cap_min * 60, hard_stop)
    watchdog.daemon = True
    watchdog.start()
    try:
        api = connect('test-lab-soak', ['devices.read', 'app.windows'], api='1.11')  # health.read
        # After the app's own connect read: an earlier one may find the relay to the right not up yet.
        wait(lambda: log_lines(cfg, 'on connect, keyboard health'), bool, 90, poll=2)
        health0 = health(api, 'start', 60)
        r0 = redraws(app.env)
        check('start: the right reports its redraw count', r0 is not None, r0, blocked=r0 is None)

        status, detail = 'BLOCKED', []
        try:
            r = lab('run', '--suite', 'tests/hil/resilience.toml', '--only', 'right-redraw-after-wake',
                    '--non-interactive', '--out', str(out / 'idle-wake'), env=app.env, timeout=240)
            case = next(c for c in json.loads((out / 'idle-wake' / 'report.json').read_text(encoding='utf-8'))['cases']
                        if c['name'] == 'right-redraw-after-wake')
            status, detail = case['status'], [s['actual'] for s in case['steps']][-2:]
        except (OSError, StopIteration, subprocess.TimeoutExpired, json.JSONDecodeError) as e:
            detail = [str(e)]
        check('1. idle -> wake: the right rewrote its panel', status == 'PASS', detail, blocked=status == 'BLOCKED')

        relink_before = health(api, 'before-relink', 30)
        status, detail = suite('relink', ['{ split_guard_test = { within_ms = 60000 } }'], app.env)
        check('2. right re-link (guard hook) and the relay back', status == 'PASS', detail,
              blocked=status == 'BLOCKED')
        relink_after = health(api, 'after-relink', 60)
        # Only a re-link that happened as asked accounts for a drop on each half.
        rise = soak_health.relink_rise() if status == 'PASS' else None

        win = Windows(app.proc.pid)
        o, lines = None, []
        try:
            o = api.call('overlay.window', {})
            hwnd = win.overlay(o['rect'])
            win.minimize(hwnd)
            seen = len(log_lines(cfg, '(display change)'))
            win.display_change()
            ok, o = wait(lambda: api.call('overlay.window', {}), lambda o: not o['iconic'] and o['on_screen'], 10)
            # The probe waits for a restore in progress, so its line is in the log by now.
            lines = [l for l in log_lines(cfg, '(display change)')[seen:] if 'restored to' in l]
        except RuntimeError as e:
            ok, o = False, str(e)
        check('3. display change (lab hook): the overlay is back on screen', ok and bool(lines),
              {'overlay': o, 'restore line': lines[-1:]})

        remaining = start + args.minutes * 60 - time.time()
        print(f'idling {remaining / 60:.1f} more min to the {args.minutes:.0f}-minute mark', flush=True)
        time.sleep(max(0, remaining))  # the soak itself: one bounded wait, nothing polled

        check('end: the app still runs', app.proc.poll() is None, f'exit {app.proc.poll()}')
        health1 = health(api, 'end', 30)  # before the log is read, so this read's own lines are judged
        log = cfg / 'logs' / 'foxglove.log'
        lines = log.read_text(encoding='utf-8-sig', errors='replace').splitlines() if log.exists() else []
        allowed = [re.compile(a) for a in args.allow]
        relink = (relink_before, relink_after)
        errors, excused = soak_health.split_errors(lines, ERROR, allowed, health0, health1, rise, relink)
        shown = ['\n  '.join([l, *why]) for l, why in errors]
        (out / 'error-lines.txt').write_text('\n'.join(shown), encoding='utf-8')
        (out / 'unchanged-health-lines.txt').write_text('\n'.join(excused), encoding='utf-8')
        check('end: no error lines in foxglove.log', bool(lines) and not errors,
              f'{len(errors)} of {len(lines)} lines, {len(excused)} explained health warning(s) ignored '
              f'(see {out / "error-lines.txt"})' + ''.join('\n    ' + e.replace('\n', '\n    ') for e in shown[:10]))
        status, detail = soak_health.compare(health0, health1, rise, relink)
        check("end: no health count changed during the soak, the re-link's own rises apart",
              status == 'PASS', detail, blocked=status == 'BLOCKED')
        relay_failed = soak_health.relay_timeline([
            ('at the start', health0), ('before the re-link', relink_before),
            ('after the re-link', relink_after), ('at the end', health1)])
        print('\n'.join(relay_failed), flush=True)
        status, detail = suite('readback', ['{ capture_screen = { half = "right" } }'], app.env)
        check("end: the right's screen readback works", status == 'PASS', detail, blocked=status == 'BLOCKED')
        r1 = redraws(app.env)
        check("end: the right's redraw count grew (the wake and the re-link rewrote it)",
              r0 is not None and r1 is not None and r1 > r0, f'{r0} -> {r1}', blocked=r0 is None or r1 is None)
        api.close()
    finally:
        watchdog.cancel()
        report = {'build': 'lab build', 'results': check.results, 'relay_failed': relay_failed,
                  'minutes': (time.time() - start) / 60}
        (out / 'summary.json').write_text(json.dumps(report), encoding='utf-8')
print('measured: the lab build, not the release build', flush=True)
print(f'report folder: {out}', flush=True)
check.finish()
