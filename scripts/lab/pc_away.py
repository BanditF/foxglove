"""The sitting's batch P (#609, #604, PR #651) without the user: the PC asleep and awake, Foxglove quit,
and the keyboard going dark on its own, with no real display-off (on this PC that starts Modern
Standby, so the probes that did it are retired, #651).

The build under test runs on a temp FOXGLOVE_CONFIG_DIR with the away test hook
(FOXGLOVE_AWAY_OVERRIDE, app/src/foxglove/away.rs): a watched file stands in for Windows' display
notification, so everything after the edge is the app's real path (pc_state.rs telling the left
half, which tells the right). The keyboard is read with foxglove-lab: rgb-watch (each D7 83 event:
both halves' lit, wanted, idle) and pc-state (D7 11 read: held, reason).

- PA1: the app says "awake" when the keyboard connects; PC_STATE held, reason 0 (the lease).
  When both halves' underglow is off by the user's choice (wanted false) the run turns it on
  through the API for the run (dark against lit needs a lit keyboard) and puts it back at the end.
- old P1-P2 (PA2): the hook says "display off": the log has "PC state to the keyboard: away
  (display off)" and both halves report dark within --edge-s (D7 83 comes about 600 ms after a
  change).
- old P3 (PA2): "display on": "awake, wake (display on)" and both halves lit within --edge-s; the
  right's screen readback changes within 5 s (its art moves again).
- the lock (PA2): "locked" alone tells the keyboard nothing and both halves stay lit (#609
  decision 1); "unlocked" is #604's back: "awake, wake (session unlocked)". Halves that never
  went dark in old P1-P2 are lit anyway: old P3 and "locked" are then BLOCKED, not PASS.
- PA3: pc-state reads Awake, reason 0: the app's last word was awake before the quit.
- old P4 (PA4): the test app is stopped (by its own handle, as Quit ends it: nothing more is sent),
  no key is pressed, and the keyboard is read for up to --dark-within-s (700): rgb-watch in
  segments with a pc-state read between them (about every 2 minutes). The lease holds it lit
  first (reason 0), then the USB idle time (reason 1), then it idles (reason 4).
- old P5 (PA4): two verdicts: the hold has ended (pc-state: not held, or reason 4), and both
  halves report dark. The lights owner is read again after the quit: dark or lit means something
  only with owner 0 (the keyboard's own effect), since a computer's frames have no timeout; with
  any other owner, or none read, the dark verdict is BLOCKED.
- old P6 (PA4): the user's Foxglove starts again by its path, and runs.

However the run ends, the test app is stopped, the user's Foxglove is started again and an
underglow the run turned on is put back, each tried even when another failed; a failed one is a
FAIL that says the way back. When the user's Foxglove is not running again at the end, the keyboard
is read once more: a half left lit and held by the PC is a FAIL saying the way back, a missing
reading BLOCKED. A killed run puts no lights back: it says the way back before the first change,
and its guard says it again (labkit.lights_changing). Who has the lights at the start is printed
(foxglove-lab status, LIGHTS_OWNER). While a LampArray (the PC, over USB or Bluetooth) has them,
this run's test app cannot hold it (the run opens no lights), so a dark step that sees no dark is
BLOCKED with what to do next, not FAIL.

--history also reads the user's own foxglove.log for the real display edges of normal nights
("PC state to the keyboard: away (display off)" then "awake, wake (display on)"): the Windows
notification the hook stands in for, measured, never caused.

Needs both halves on firmware with PC_STATE (HELLO bit 26) and the left on USB. It launches the
app (FOXGLOVE_APP_OK=1, On-call), and the keyboard must stay untouched about 13 minutes (the user
away 2 min first; a key pressed meanwhile makes the dark step BLOCKED, not FAIL).

    FOXGLOVE_APP_OK=1 python scripts/lab/pc_away.py --app app/target/lab/release/foxglove.exe [--lab <foxglove-lab.exe>] [--history]
    (exit 0 PASS, 1 FAIL, 2 BLOCKED)
"""
import argparse
import json
import os
import subprocess
import threading
import time
import traceback
from pathlib import Path

from labkit import (App, Checks, REAL_CONFIG, REPO, TARGET, connect, lights_changing, lights_put_back, log_lines, require_app_ok,
                    require_real_keyboard, require_user_idle, restore_lights, rgb, running_apps, set_lights, temp_config, tool_arg,
                    underglow_boards, underglow_way_back, user_idle, users_keyboard, wait)

AWAY_LINE = 'PC state to the keyboard: away (display off)'
WAKE_LINE = 'PC state to the keyboard: awake, wake (display on)'
CONNECT_LINE = 'PC state to the keyboard: awake (keyboard connected)'
START_YOURS = 'Start your own Foxglove from the Start menu.'
# While the test app has the keyboard and the user's is stopped, a half can be left lit by the PC.
HELD_WAY_BACK = ('A keyboard half may be left lit and held by the PC: start your own Foxglove from the Start menu; '
                 "if a half stays lit, unplug the keyboard's USB cable and plug it in again.")
# The keyboard's lights owner byte (foxglove-link lights_owner.rs).
OWNERS = {0: "the keyboard's own effect", 1: 'LampArray over USB (the PC)', 2: 'LampArray over Bluetooth (the PC)',
          3: "Foxglove's host link"}
# The owners that are a computer's LampArray. This run never asks to open lights, so its test app
# cannot hold one, and the keyboard draws a computer's frames whatever the PC state says (#542).
LAMP_ARRAY = (1, 2)
HAND_BACK = ("Next: quit what draws the keyboard's lights (Windows Dynamic Lighting, other lighting programs, your "
             'own Foxglove), unplug its USB cable and plug it in again (over Bluetooth: disconnect it), and run again '
             'once `foxglove-lab status` says LIGHTS_OWNER 0.')
NEVER_DARK = ('not tested: P2 did not see both halves go dark. '
              'Next: put right what the P2 line says and run again.')


# ----------------------------------------------------------------------------- pure parts

def status_json(out):
    """`foxglove-lab status` output → {'RGB_SHOWN': {...}, 'PC_STATE': {...}, 'LIGHTS_OWNER': {...}}
    (the JSON lines; a line that holds no reading is left out)."""
    found = {}
    for line in out.splitlines():
        key, _, rest = line.partition(': ')
        if key in ('RGB_SHOWN', 'PC_STATE', 'LIGHTS_OWNER') and rest.startswith('{'):
            try:
                found[key] = json.loads(rest)
            except ValueError:
                pass
    return found


def owner_words(owner):
    """The lights owner byte in words; no reading is "not read", never the first owner."""
    if owner is None:
        return 'not read'
    return OWNERS.get(owner, f'owner {owner} (not known to this script)')


def held_and_lit(shown):
    """From RGB_SHOWN: the halves lit and held by the PC; None when a half was not read."""
    halves = {h: shown.get(h) for h in ('left', 'right')}
    if not all(isinstance(s, dict) and isinstance(s.get('lit'), bool) and isinstance(s.get('host'), bool)
               for s in halves.values()):
        return None
    return [h for h, s in halves.items() if s['lit'] and s['host']]


def both(event, field, value):
    """Whether an rgb-watch line's rgb_state (or baseline) has `field` == `value` on both halves."""
    s = event.get('rgb_state') or event.get('baseline') or {}
    return all(isinstance(s.get(h), dict) and s[h].get(field) == value for h in ('left', 'right'))


def first_both(events, field, value, after=0.0):
    """The wall time of the first event at or after `after` with `field` == `value` on both halves."""
    return next((t for t, e in events if t >= after and both(e, field, value)), None)


def history(lines):
    """The real display edges in a foxglove.log: [(away line time, wake line time or None)]."""
    pairs, away = [], None
    for l in lines:
        if AWAY_LINE in l:
            away = l[:20]
        elif WAKE_LINE in l and away:
            pairs.append((away, l[:20]))
            away = None
    if away:
        pairs.append((away, None))
    return pairs


# ----------------------------------------------------------------------------- verdicts
# Each is (ok, detail, blocked), as Checks takes them after the name.

def dark_verdict(ok, detail, was_dark, owners):
    """P2's dark check. `ok`: both halves dark in time; `was_dark`: they were before the edge;
    `owners`: the lights owner bytes read around it (None: not read)."""
    if was_dark:
        return False, ('not tested: both halves were dark before display off. Next: light the keyboard (its '
                       'underglow on, nothing drawing it black) and run again.'), True
    lamp = next((o for o in owners if o in LAMP_ARRAY), None)
    if not ok and lamp is not None:
        return False, (f"not tested ({detail}): the lights are {owner_words(lamp)} and this run's test app cannot "
                       f'hold them. {HAND_BACK}'), True
    return ok, detail, False


def lit_verdict(ok, detail, went_dark):
    """P3's lit check: halves that never went dark are lit whatever the wake does."""
    return (ok, detail, False) if went_dark else (False, NEVER_DARK, True)


def lock_verdict(told, dark_at, went_dark, watched):
    """The lock alone: a told line or a dark half is a FAIL; "stays lit" passes only on a keyboard
    that was seen to go dark, with rgb-watch running."""
    detail = {'told': told, 'dark_at': dark_at}
    if told or dark_at is not None:
        return False, detail, False
    if not went_dark:
        return False, f'{NEVER_DARK} {detail}', True
    if not watched:
        return False, f'not tested: rgb-watch did not start. Next: run again. {detail}', True
    return True, detail, False


def hold_ended(read):
    """Whether a pc-state read (seconds, held, reason, words) says the hold is over."""
    return read[1] is False or read[2] == 4


def hold_verdict(reads, touched):
    """After the quit: the last pc-state read says the hold ended (reason 4: idle)."""
    last = reads[-1] if reads else None
    if last and hold_ended(last):
        return True, last, False
    if touched:
        return False, f'a key or the mouse was used meanwhile: {last}. Next: run again and leave both alone.', True
    if not last or last[1] is None:
        return False, f'pc-state not read: {last}. Next: check the left half is on USB and run again.', True
    return False, last, False


def quit_dark_verdict(owner, dark_s, touched, reads):
    """After the quit: both halves dark, `dark_s` seconds after it (None: not seen). It says
    something only while the keyboard draws its own effect (owner 0)."""
    if owner != 0:
        seen = 'seen dark' if dark_s is not None else 'not seen dark'
        then = HAND_BACK if owner in LAMP_ARRAY else 'Next: run again once `foxglove-lab status` says LIGHTS_OWNER 0.'
        return False, (f'not tested ({seen}): the lights owner after the quit is {owner_words(owner)}; only the '
                       f"keyboard's own effect goes dark on its own (a computer's frames have no timeout). {then}"), True
    if dark_s is not None:
        return True, f'{dark_s:.0f} s after the quit; {reads[-1:]}', False
    return False, 'a key or the mouse was used meanwhile' if touched else reads, touched


# ----------------------------------------------------------------------------- the run

class Watch:
    """One `foxglove-lab rgb-watch` run in the background: its lines, each with the wall time it
    arrived (Rust's stdout flushes each line). Ends at its own deadline or on stop()."""

    def __init__(self, lab, env, seconds):
        self.events, self.base = [], threading.Event()
        self.proc = subprocess.Popen([str(lab), '--allow-app', 'rgb-watch', '--seconds', str(int(seconds))],
                                     stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding='utf-8',
                                     errors='replace', env=env, cwd=REPO)
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.proc.stdout:
            try:
                e = json.loads(line)
            except ValueError:
                continue
            self.events.append((time.time(), e))
            if 'baseline' in e:
                self.base.set()

    def started(self, seconds=20):
        return self.base.wait(seconds)

    def stop(self):
        if self.proc.poll() is None:
            self.proc.terminate()
        try:
            self.proc.wait(10)
        except subprocess.TimeoutExpired:
            self.proc.kill()
        return self.proc.stderr.read() if self.proc.stderr else ''


def lab_out(lab, env, *argv, timeout=60):
    r = subprocess.run([str(lab), '--allow-app', *argv], capture_output=True, text=True, encoding='utf-8',
                       errors='replace', env=env, cwd=REPO, timeout=timeout)
    return r.returncode, r.stdout, r.stderr


def pc_state(lab, env):
    code, out, err = lab_out(lab, env, 'pc-state')
    try:
        return code, json.loads(out.strip().splitlines()[-1])
    except (ValueError, IndexError):
        return code, {'error': (err or out).strip()[-200:]}


def read_owner(lab, env):
    """The lights owner byte now; None when not read."""
    return status_json(lab_out(lab, env, 'status')[1]).get('LIGHTS_OWNER', {}).get('owner')


def edge(check, lab, env, hook, text, field, value, line, cfg, name, edge_s, judge):
    """Writes the hook, then waits for the log line and both halves' `field` == `value`;
    `judge(ok, detail, was_so)` gives the verdict on the halves. True when they were seen to come
    to it from another state."""
    w = Watch(lab, env, edge_s + 8)
    if not w.started():
        check(f'{name}: rgb-watch starts', False, w.stop(), blocked=True)
        return False
    before = len(log_lines(cfg, line))
    was_so = bool(w.events) and both(w.events[-1][1], field, value)
    t0 = time.time()
    Path(hook).write_text(text + '\n', encoding='utf-8')
    ok_line, _ = wait(lambda: len(log_lines(cfg, line)), lambda n: n > before, 5, poll=0.1)
    seen, at = wait(lambda: first_both(w.events, field, value, t0), lambda t: t is not None, edge_s + 2, poll=0.05)
    w.stop()
    check(f'{name}: the app tells the keyboard ("{line}")', ok_line, log_lines(cfg, line)[-1:])
    lat = (at - t0) if at else None
    said = f'{lat:.2f} s' if lat is not None else f'no event: {[e for _, e in w.events][-2:]}'
    check(f'{name}: both halves {"lit" if value else "dark"} within {edge_s} s',
          *judge(bool(seen and lat <= edge_s), said, was_so))
    return bool(seen) and not was_so


def lock_edges(check, lab, env, hook, cfg, went_dark):
    """A lock alone changes nothing (#609 decision 1): no PC-state line, both halves stay lit; the
    unlock is #604's "back": "awake, wake (session unlocked)"."""
    w = Watch(lab, env, 8)
    watched = w.started()
    before = len(log_lines(cfg, 'PC state to the keyboard:'))
    t0 = time.time()
    Path(hook).write_text('display on\nlocked\n', encoding='utf-8')
    time.sleep(4)  # bounded: an edge would have been told and reported within it
    w.stop()
    told = log_lines(cfg, 'PC state to the keyboard:')[before:]
    dark = first_both(w.events, 'lit', False, t0)
    check('lock alone: nothing told, both halves stay lit (#609 decision 1)',
          *lock_verdict(told, dark, went_dark, watched))
    line = 'PC state to the keyboard: awake, wake (session unlocked)'
    before = len(log_lines(cfg, line))
    Path(hook).write_text('display on\nunlocked\n', encoding='utf-8')
    ok, _ = wait(lambda: len(log_lines(cfg, line)), lambda n: n > before, 5, poll=0.1)
    check(f'unlock: "{line}" (#604 back)', ok, log_lines(cfg, 'PC state to the keyboard:')[-1:])


def right_moves(check, lab, env):
    path = REPO / 'lab-reports' / f'pc-away-right-{time.time_ns()}.toml'
    path.parent.mkdir(exist_ok=True)
    path.write_text('schema = 1\n[[cases]]\nname = "right-moves"\ndescription = "the right\'s art moves after the wake"\n'
                    'steps = [\n  { capture_screen = { half = "right" } },\n'
                    '  { expect_screen_change = { half = "right", region = { x = 0, y = 20, width = 68, height = 140 }, '
                    'within_ms = 5000 } },\n]\n', encoding='utf-8')
    out = path.with_suffix('')
    code, _, err = lab_out(lab, env, 'run', '--suite', str(path), '--non-interactive', '--keep-lights', '--out', str(out),
                           timeout=120)
    try:
        case = json.loads((out / 'report.json').read_text(encoding='utf-8'))['cases'][0]
    except (OSError, ValueError, IndexError, KeyError):
        return check('P3: the right\'s picture moves after the wake', False, err[-200:], blocked=True)
    check("P3: the right's picture moves after the wake (readback changes, strip masked)",
          case['status'] == 'PASS', case['message'] or case['status'], blocked=case['status'] == 'BLOCKED')


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument('--app', required=True, type=tool_arg('--app'))
    ap.add_argument('--lab', default=str(TARGET / 'release' / 'foxglove-lab.exe'), type=tool_arg('--lab'))
    ap.add_argument('--edge-s', type=float, default=2.0, help='dark or lit within this after the edge')
    ap.add_argument('--dark-within-s', type=float, default=700, help='after the quit, dark within this')
    ap.add_argument('--segment-s', type=float, default=120, help='rgb-watch segments between pc-state reads')
    ap.add_argument('--history', action='store_true', help="also read the user's foxglove.log for real display edges")
    args = ap.parse_args()
    require_app_ok()
    require_real_keyboard()  # the real keyboard: On-call's switch only (#1528)
    require_user_idle(120)
    check = Checks()
    if args.history:
        log = REAL_CONFIG.parent / 'logs' / 'foxglove.log'
        lines = log.read_text(encoding='utf-8-sig', errors='replace').splitlines() if log.exists() else []
        pairs = history(lines)
        for away, back in pairs[-5:]:
            print(f'  real display edge: away {away}, back {back}', flush=True)
        check("history: the user's own nights have display-off and display-on edges", bool(pairs),
              f'{len(pairs)} in {log}', blocked=not pairs)
    cfg = temp_config('foxglove-pc-away-', users_keyboard())
    hook = cfg.parent / 'away.txt'
    hook.write_text('display on\n', encoding='utf-8')
    app = App(args.app, cfg, env={'FOXGLOVE_AWAY_OVERRIDE': str(hook), 'FOXGLOVE_APP_OK': '1'}, real_keyboard=True)  # the hook arms only with the lab marker
    app.__enter__()
    lights_changing(HELD_WAY_BACK)
    had = list(app.previous)
    lights = {}  # 'original': the underglow before the run changed it
    start = time.time()
    try:
        run(args, check, app, cfg, hook, lights)
    except SystemExit as e:  # one of labkit's own gates ended it, and has said why
        check('the run reaches its end', False, f'ended early (exit {e.code})', blocked=e.code == 2)
    except Exception as e:
        traceback.print_exc()
        check('the run reaches its end', False, repr(e))
    finally:
        put_back(args, check, app, lights, had)
        print(f'  ran {time.time() - start:.0f} s', flush=True)
    check.finish()


def attempt(check, name, action, way_back):
    """`action()`'s answer. When it raises, or a gate in it ends it, that is a FAIL of `name`
    saying `way_back`, and None: what comes after is still tried."""
    try:
        return action()
    except (Exception, SystemExit) as e:
        check(name, False, f'{e!r}. {way_back}')
        return None


def keyboard_left(args, check):
    """With the user's Foxglove not running again, nothing takes the keyboard back: it must not be
    left lit and held by the PC."""
    name = 'the keyboard is not left lit and held by the PC'
    said = attempt(check, name, lambda: lab_out(args.lab, dict(os.environ), 'status'), HELD_WAY_BACK)
    if said is None:
        return
    shown = status_json(said[1]).get('RGB_SHOWN', {})
    held = held_and_lit(shown)
    if held is None:
        check(name, False, f'not read. {HELD_WAY_BACK}', blocked=True)
    elif check(name, not held, shown if not held else f'lit and held by the PC: {held}. {HELD_WAY_BACK}'):
        lights_put_back(HELD_WAY_BACK)


def put_back(args, check, app, lights, had):
    """The end of a run, however it ended: the test app stopped, the user's Foxglove running again,
    the underglow as before. The user's app is given back first: that also gives up this run's API
    name, which the short test app run that sets the lights needs (it stops the user's app and
    gives it back itself)."""
    attempt(check, 'the test app is stopped', app.stop,
            f'End the foxglove.exe from {app.exe} in Task Manager.')
    attempt(check, "the user's Foxglove is started again", app.restore, START_YOURS)
    if 'original' in lights:
        name, before = 'the underglow is as before the run', lights['original']
        way_back = underglow_way_back(before)
        restored = attempt(check, name, lambda: bool(restore_lights(args.app, args.lab, before)), way_back)
        if restored is not None:
            check(name, restored, before if restored else way_back)
    # Asked last: what runs now, after everything above.
    name = "P6: the user's Foxglove runs again (started by its path)"
    alive = attempt(check, name, lambda: running_apps(had), START_YOURS)
    if alive is not None:
        said = alive or 'none was running before the run'
        check(name, alive == had, said if alive == had else f'running: {alive} of {had}. {START_YOURS}')
    if alive and alive == had:  # the user's Foxglove is back and has the keyboard
        lights_put_back(HELD_WAY_BACK)
    else:
        keyboard_left(args, check)


def run(args, check, app, cfg, hook, lights):
    env = app.env
    ok, _ = wait(lambda: log_lines(cfg, 'away test hook: following'), bool, 15)
    check('the app follows the away test hook', ok, str(hook))
    ok, _ = wait(lambda: log_lines(cfg, CONNECT_LINE), bool, 40)
    if not check(f'PA1: on connect the app says awake ("{CONNECT_LINE}")', ok, log_lines(cfg, 'PC state')[-2:],
                 blocked=not ok):
        return
    code, out, err = lab_out(args.lab, env, 'status')
    st = status_json(out)
    pcs, shown = st.get('PC_STATE', {}), st.get('RGB_SHOWN', {})
    owner = st.get('LIGHTS_OWNER', {}).get('owner')
    print(f'  who has the lights now: {owner_words(owner)}', flush=True)
    if owner in LAMP_ARRAY:
        print('  the PC draws the lights itself (LampArray) and the test app cannot hold it: dark steps that see no '
              'dark are BLOCKED', flush=True)
    check('PA1: PC_STATE held by the lease (reason 0)', pcs.get('held') is True and pcs.get('reason') == 0, pcs)
    wanted = [((shown.get(h) or {}).get('wanted')) for h in ('left', 'right')]
    if wanted != [True, True]:
        original = rgb(args.lab, env)
        if len(original) != 2:  # without a reading it couldn't be put back, so nothing is changed
            check('PA1: the underglow is read before the run turns it on', False, original, blocked=True)
            return
        lights['original'] = original  # before the first change, so any later end puts it back
        # On record before the first change: a killed run puts nothing back.
        print(f'  the underglow before the run: {original}. The run turns it on and puts it back at the end.', flush=True)
        lights_changing(underglow_way_back(original))
        api = connect('test-lab-pc-away', ['devices.read', 'lighting.write'])
        for device in underglow_boards(api.call('devices.list', {})['devices']):
            set_lights(api, {'device': device, 'on': True})
        api.close()
        print(f'  the underglow was off by choice ({wanted}); on for the run, put back at the end', flush=True)
        time.sleep(2)
    # PA2: display off, then on.
    went_dark = edge(check, args.lab, env, hook, 'display off', 'lit', False, AWAY_LINE, cfg, 'P2 (display off)',
                     args.edge_s, lambda ok, said, was_dark: dark_verdict(
                         ok, said, was_dark, (owner, None if ok else read_owner(args.lab, env))))
    edge(check, args.lab, env, hook, 'display on', 'lit', True, WAKE_LINE, cfg, 'P3 (display on)', args.edge_s,
         lambda ok, said, _: lit_verdict(ok, said, went_dark))
    if went_dark:
        right_moves(check, args.lab, env)
    else:
        check("P3: the right's picture moves after the wake", False, NEVER_DARK, blocked=True)
    lock_edges(check, args.lab, env, hook, cfg, went_dark)
    # PA3: the last word is awake.
    code, s = pc_state(args.lab, env)
    check('PA3: pc-state Awake, reason 0 before the quit', s.get('state') == 'Awake' and s.get('reason') == 0, s)
    last = log_lines(cfg, 'PC state to the keyboard:')[-1:]
    check("PA3: the app's last PC state line is awake", bool(last) and ': awake' in last[0], last)
    # PA4 (old P4): quit, no keys, the keyboard goes dark on its own.
    app.stop()
    quit_at = time.time()
    reads, dark_at = [], None
    # Until both are known: the halves dark, and the hold over (a computer can draw black early).
    while time.time() - quit_at < args.dark_within_s and (dark_at is None or not hold_ended(reads[-1])):
        seg = min(args.segment_s, args.dark_within_s - (time.time() - quit_at))
        w = Watch(args.lab, env, max(seg, 5))
        w.started()
        while w.proc.poll() is None and not (dark_at is None and first_both(w.events, 'lit', False, quit_at)):
            time.sleep(0.5)
        w.stop()
        dark_at = dark_at or first_both(w.events, 'lit', False, quit_at)
        code, s = pc_state(args.lab, env)
        reads.append((round(time.time() - quit_at), s.get('held'), s.get('reason'), s.get('reason_text')))
        print(f'  +{reads[-1][0]} s after the quit: held {s.get("held")}, reason {s.get("reason")} '
              f'({s.get("reason_text")})', flush=True)
    check('P4: the lease holds the keyboard lit after the quit (first read reason 0)',
          bool(reads) and reads[0][1] is True and reads[0][2] == 0, reads[:1])
    idle, _ = user_idle()
    touched = idle is not None and idle < time.time() - quit_at
    check('P5: the hold has ended (not held, or reason 4: idle)', *hold_verdict(reads, touched))
    owner = read_owner(args.lab, env)
    print(f'  who has the lights after the quit: {owner_words(owner)}', flush=True)
    check(f'P5: both halves dark within {args.dark_within_s:.0f} s of the quit, no key pressed',
          *quit_dark_verdict(owner, None if dark_at is None else dark_at - quit_at, touched, reads))


if __name__ == '__main__':
    main()
