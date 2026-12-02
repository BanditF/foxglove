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
  decision 1); "unlocked" is #604's back: "awake, wake (session unlocked)". When old P1-P2 never
  proved a dark, old P3 and "locked" are not a PASS; with no LampArray, a half dark after
  "display on" or before the lock is a FAIL.
- PA3: pc-state reads Awake, reason 0: the app's last word was awake before the quit.
- old P4 (PA4): the test app is stopped (by its own handle, as Quit ends it: nothing more is sent),
  no key is pressed, and the keyboard is read for up to --dark-within-s (700): rgb-watch in
  segments with a pc-state read between them (about every 2 minutes). The lease holds it lit
  first (reason 0), then the USB idle time (reason 1), then it idles (reason 4).
- old P4-P5 (PA4): while the hold is on, no half may go dark and the halves must be seen lit.
  Then two verdicts: the hold has ended (pc-state: not held, or reason 4), and both halves read
  dark (foxglove-lab status) after it ended, and still 30 s later. A half already dark before
  the quit proves nothing; a dark while held, or lit after the end (a blink is not enough), is a
  FAIL. A right half on its battery never takes the hold, so while held (and at the lock) a dark
  of the right alone is a FAIL only with the right on USB (foxglove-lab usb), else BLOCKED. A
  keyboard that stops answering is a FAIL. The host link's frames time out after 30 s, so owner 3 later than
  that is a FAIL.
- old P6 (PA4): the user's Foxglove starts again by its path, and runs.

However the run ends, the test app is stopped, the user's Foxglove is started again and an
underglow the run turned on is put back, each tried even when another failed; a failed one is a
FAIL that says the way back. When the user's Foxglove is not running again at the end, the keyboard
is read once more: a half left lit and held by the PC is a FAIL saying the way back, a missing
reading BLOCKED. A killed run puts no lights back: it says the way back before the first change,
and its guard says it again (labkit.lights_changing). Who has the lights at the start is printed
(foxglove-lab status, LIGHTS_OWNER) and read again at each dark or lit step: they mean something
only with owner 0 (the keyboard's own effect). While a LampArray (the PC, over USB or Bluetooth)
has them, this run's test app cannot hold it (the run opens no lights), so those steps are
BLOCKED with what to do next (a dark first seen too late at display off stays a FAIL).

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
HOST_LINK = 3
HOST_TIMEOUT_S = 30  # the host link's frames time out (CONFIG_FOXGLOVE_HOST_FRAMES_TIMEOUT_S)
SETTLE_S = 30  # after the quit, dark has to last this long: a blink is not dark
HAND_BACK = ("Next: quit what draws the keyboard's lights (Windows Dynamic Lighting, other lighting programs, your "
             'own Foxglove), unplug its USB cable and plug it in again (over Bluetooth: disconnect it), and run again '
             'once `foxglove-lab status` says LIGHTS_OWNER 0.')
NEVER_DARK = ('not tested: P2 did not prove that both halves go dark. '
              'Next: put right what the P2 line says and run again.')
NO_ANSWER = ('the keyboard stopped answering. Next: check its left half is on USB, unplug it and plug it in again, '
             'and run again; keep the log if it happens again.')
NO_RIGHT = ('the right half was not read (the left was). Next: check the right half has power and is switched on, '
            'switch it off and on, and run again; keep the log if it happens again.')
RIGHT_BATTERY = ('not tested: only the right half went dark, and it is not seen on USB: on its battery it never takes '
                 'the hold and goes dark about 30 s after the last wake. Next: plug the right half into this PC with '
                 'its own USB cable and run again.')
NO_OWNER = 'not tested: the lights owner was not read. Next: run again once `foxglove-lab status` says LIGHTS_OWNER 0.'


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


def dark_halves(state):
    """The halves not lit in an RGB_SHOWN reading or an rgb-watch state; None when a half was not
    read."""
    halves = {h: state.get(h) for h in ('left', 'right')}
    if not all(isinstance(s, dict) and isinstance(s.get('lit'), bool) for s in halves.values()):
        return None
    return [h for h, s in halves.items() if not s['lit']]


def state_of(event):
    """An rgb-watch line's halves."""
    return event.get('rgb_state') or event.get('baseline') or {}


def any_dark(events, after=0.0):
    """The wall time of the first event at or after `after` with a half dark."""
    return next((t for t, e in events if t >= after and dark_halves(state_of(e))), None)


def dark_in(events, after=0.0):
    """The halves read dark in any event at or after `after`, whether or not the other was read."""
    return {h for t, e in events if t >= after for h, s in state_of(e).items()
            if h in ('left', 'right') and isinstance(s, dict) and s.get('lit') is False}


def only_right_dark(states):
    """Whether the right half is dark in one of these states and the left is lit in all of them."""
    def lit(state, half):
        return (state.get(half) or {}).get('lit')
    return any(lit(s, 'right') is False for s in states) and all(lit(s, 'left') is True for s in states)


def right_unread(shown):
    """Whether, of an RGB_SHOWN reading, the left half was read and the right was not."""
    return [isinstance((shown.get(h) or {}).get('lit'), bool) for h in ('left', 'right')] == [True, False]


def usb_has_right(out):
    """`foxglove-lab usb` output → whether it sees the right half's firmware on USB (its own power)."""
    return any(line.startswith('right: ') and ('right on USB power' in line or 'right exposes' in line)
               for line in out.splitlines())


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
# Each is (ok, detail, blocked), as Checks takes them after the name. `owner` is the lights owner
# byte (None: not read).

def latest(*owners):
    """The last of the lights owner bytes that was read; None when none was."""
    return next((o for o in reversed(owners) if o is not None), None)


def lamp_blocked(detail, owner):
    return False, (f"not tested ({detail}): the lights are {owner_words(owner)} and this run's test app cannot "
                   f'hold them. {HAND_BACK}'), True


def dark_verdict(ok, detail, was_dark, seen, owners):
    """P2's dark check. `ok`: both halves dark in time; `was_dark`: a half was before the edge;
    `seen`: both were seen to be dark, in time or late; `owners`: read before and after it."""
    if was_dark:
        return False, ('not tested: a half was dark before display off. Next: light the keyboard (its underglow on, '
                       'nothing drawing it black) and run again.'), True
    owner = latest(*owners)
    if owner in LAMP_ARRAY and (ok or not seen):
        return lamp_blocked(detail, owner)
    if ok and owners[-1] is None:
        return False, NO_OWNER, True
    return ok, detail, False


def lit_verdict(ok, detail, went_dark, dark_end, owners):
    """P3's lit check. `dark_end`: a half is dark after the wake, a FAIL (with no LampArray) even
    when P2 proved nothing. Halves that never went dark are lit whatever the wake does. `owners`:
    read at the start and again now; a pass needs the one read now."""
    owner = latest(*owners)
    if owner in LAMP_ARRAY:
        return lamp_blocked(detail, owner)
    if dark_end:
        return False, f'a half is dark after display on: {detail}', False
    if not went_dark:
        return False, NEVER_DARK, True
    if ok and owners[-1] is None:
        return False, NO_OWNER, True
    return ok, detail, False


def lock_verdict(told, dark_at, went_dark, watched, lit_before, owners, right_battery=False):
    """The lock alone: a told line is a FAIL, and so is a half dark before or during it unless a
    LampArray draws; "stays lit" passes only on a keyboard that was seen to go dark. `owners` as
    in lit_verdict. `right_battery`: only the right was dark, and it is not seen on USB."""
    owner = latest(*owners)
    detail = {'told': told, 'dark_at': dark_at, 'lit_before': lit_before}
    if told:
        return False, detail, False
    if not watched:
        return False, f'not tested: rgb-watch did not start. Next: run again. {detail}', True
    if owner in LAMP_ARRAY:
        return lamp_blocked(detail, owner)
    if dark_at is not None or not lit_before:
        if right_battery:
            return False, f'{RIGHT_BATTERY} {detail}', True
        return False, detail, False
    if not went_dark:
        return False, f'{NEVER_DARK} {detail}', True
    if owners[-1] is None:
        return False, NO_OWNER, True
    return True, detail, False


def hold_ended(read):
    """Whether a pc-state read (seconds, held, reason, words) says the hold is over."""
    return read[1] is False or read[2] == 4


def hold_verdict(reads, touched):
    """After the quit: the last pc-state read says the hold ended (reason 4: idle)."""
    last = reads[-1] if reads else None
    if last and hold_ended(last):
        return True, last, False
    if not last or last[1] is None:
        return False, f'pc-state not read: {last}; {NO_ANSWER}', False
    if touched:
        return False, f'a key or the mouse was used meanwhile: {last}. Next: run again and leave both alone.', True
    return False, last, False


def held_lit_verdict(reads, held, right_usb):
    """After the quit, while the hold is on. `held`: one (owner, the halves seen dark, both read
    lit) for each read that found it on, the last None when rgb-watch did not run before it; and
    one for a dark whose pc-state read failed with no later read showing the hold still on.
    `right_usb`: the right half is seen on USB."""
    first = reads[0] if reads else None
    if not first or first[1] is None:
        return False, f'pc-state not read: {first}; {NO_ANSWER}', False
    if first[1] is not True or first[2] != 0:
        return False, f'the first read is not held with reason 0: {first}', False
    early = [(owner, dark) for owner, dark, _ in held if dark]
    if early:
        said = 'a half went dark and the hold was not shown to be over by then'
        own = [dark for owner, dark in early if owner not in LAMP_ARRAY]
        if not own:
            return lamp_blocked(said, early[0][0])
        if not right_usb and set().union(*own) == {'right'}:
            return False, RIGHT_BATTERY, True
        return False, said, False
    lamp = next((owner for owner, _, _ in held if owner in LAMP_ARRAY), None)
    if lamp is not None:
        return lamp_blocked('while held', lamp)
    if any(lit is None for _, _, lit in held):
        return False, 'not tested: rgb-watch did not start while the hold was on. Next: run again.', True
    if any(owner == 0 and lit for owner, _, lit in held):
        return True, first, False
    if all(owner is None for owner, _, _ in held):
        return False, NO_OWNER, True
    return False, f"not seen lit on the keyboard's own effect while held: {held}", False


def quit_dark_verdict(owner, dark, ended, held_lit, was_dark, touched, after_s, no_right=False):
    """After the quit and the hold: both halves dark. `dark`: the halves the last status read found
    dark (None: not read), `after_s` after the quit; `ended`: the hold was seen to end;
    `held_lit`: held_lit_verdict's answer; `was_dark`: a half was dark before the quit;
    `no_right`: the last status read had the left half and not the right."""
    said = f'dark halves {dark}, read {after_s:.0f} s after the quit'
    if owner in LAMP_ARRAY:
        return lamp_blocked(said, owner)
    if dark is None:
        why = NO_RIGHT if no_right else NO_ANSWER
        return False, f'status not read {after_s:.0f} s after the quit; {why}', False
    if owner == HOST_LINK:
        return False, (f'{said}: the lights owner is {owner_words(owner)}. Its frames time out after '
                       f'{HOST_TIMEOUT_S} s; later than that, the hand-back failed, a host effect stayed set or '
                       'another sender draws. Next: quit other senders, unplug the keyboard, plug it in again and '
                       'run again.'), after_s <= HOST_TIMEOUT_S
    if len(dark) < 2:
        if touched:
            return False, f'{said}: a key or the mouse was used meanwhile. Next: run again and leave both alone.', True
        return False, f'{said}: lit', False
    if was_dark:
        return False, ('not tested: a half was dark before the quit. Next: put right what the lines above say, light '
                       'the keyboard and run again.'), True
    if not held_lit[0]:
        return False, f'{said}, but while held: {held_lit[1]}', held_lit[2]
    if owner is None:
        return False, NO_OWNER, True
    if not ended:
        return False, f'{said}, but the hold was not seen to end', False
    return True, said, False


# ----------------------------------------------------------------------------- the run

class Watch:
    """One `foxglove-lab rgb-watch` run in the background: its lines, each with the wall time it
    arrived (Rust's stdout flushes each line). Ends at its own deadline or on stop()."""

    def __init__(self, lab, env, seconds):
        self.events, self.base = [], threading.Event()
        self.proc = subprocess.Popen([str(lab), '--allow-app', 'rgb-watch', '--seconds', str(int(seconds))],
                                     stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding='utf-8',
                                     errors='replace', env=env, cwd=REPO, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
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
                       errors='replace', env=env, cwd=REPO, timeout=timeout, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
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


def right_on_usb(lab, env):
    return usb_has_right(lab_out(lab, env, 'usb')[1])


def edge(check, lab, env, hook, text, field, value, line, cfg, name, edge_s, judge):
    """Writes the hook, then waits for the log line and both halves' `field` == `value`;
    `judge(ok, detail, was_so, seen, dark_end)` gives the verdict on the halves: `was_so`, a half
    had `value` before the edge; `seen`, both came to it; `dark_end`, a half is dark at the end.
    True when both were seen to come to it from the other state and the verdict is not BLOCKED."""
    w = Watch(lab, env, edge_s + 8)
    if not w.started():
        check(f'{name}: rgb-watch starts', False, w.stop(), blocked=True)
        return False
    before = len(log_lines(cfg, line))
    state = state_of(w.events[-1][1]) if w.events else {}
    was_so = any(isinstance(s, dict) and s.get(field) == value for s in state.values())
    t0 = time.time()
    Path(hook).write_text(text + '\n', encoding='utf-8')
    ok_line, _ = wait(lambda: len(log_lines(cfg, line)), lambda n: n > before, 5, poll=0.1)
    seen, at = wait(lambda: first_both(w.events, field, value, t0), lambda t: t is not None, edge_s + 2, poll=0.05)
    w.stop()
    check(f'{name}: the app tells the keyboard ("{line}")', ok_line, log_lines(cfg, line)[-1:])
    lat = (at - t0) if at else None
    said = f'{lat:.2f} s' if lat is not None else f'no event: {[e for _, e in w.events][-2:]}'
    verdict = judge(bool(seen and lat <= edge_s), said, was_so, bool(seen), any_dark(w.events[-1:]) is not None)
    check(f'{name}: both halves {"lit" if value else "dark"} within {edge_s} s', *verdict)
    return bool(seen) and not was_so and not verdict[2]


def lock_edges(check, lab, env, hook, cfg, went_dark, owner):
    """A lock alone changes nothing (#609 decision 1): no PC-state line, both halves stay lit; the
    unlock is #604's "back": "awake, wake (session unlocked)"."""
    w = Watch(lab, env, 8)
    watched = w.started()
    lit_before = bool(w.events) and both(w.events[-1][1], 'lit', True)
    first = max(len(w.events) - 1, 0)  # the state the lock starts from
    before = len(log_lines(cfg, 'PC state to the keyboard:'))
    t0 = time.time()
    Path(hook).write_text('display on\nlocked\n', encoding='utf-8')
    time.sleep(4)  # bounded: an edge would have been told and reported within it
    w.stop()
    told = log_lines(cfg, 'PC state to the keyboard:')[before:]
    right_battery = only_right_dark([state_of(e) for _, e in w.events[first:]]) and not right_on_usb(lab, env)
    check('lock alone: nothing told, both halves stay lit (#609 decision 1)',
          *lock_verdict(told, any_dark(w.events, t0), went_dark, watched, lit_before,
                        (owner, read_owner(lab, env)), right_battery))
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
                     args.edge_s, lambda ok, said, was_dark, seen, _: dark_verdict(
                         ok, said, was_dark, seen, (owner, read_owner(args.lab, env))))
    edge(check, args.lab, env, hook, 'display on', 'lit', True, WAKE_LINE, cfg, 'P3 (display on)', args.edge_s,
         lambda ok, said, _, __, dark_end: lit_verdict(
             ok, said, went_dark, dark_end, (owner, read_owner(args.lab, env))))
    if went_dark:
        right_moves(check, args.lab, env)
    else:
        check("P3: the right's picture moves after the wake", False, NEVER_DARK, blocked=True)
    lock_edges(check, args.lab, env, hook, cfg, went_dark, owner)
    # PA3: the last word is awake.
    code, s = pc_state(args.lab, env)
    check('PA3: pc-state Awake, reason 0 before the quit', s.get('state') == 'Awake' and s.get('reason') == 0, s)
    last = log_lines(cfg, 'PC state to the keyboard:')[-1:]
    check("PA3: the app's last PC state line is awake", bool(last) and ': awake' in last[0], last)
    # PA4 (old P4): quit, no keys, the keyboard goes dark on its own.
    before = status_json(lab_out(args.lab, env, 'status')[1]).get('RGB_SHOWN', {})
    app.stop()
    after_quit(args, check, env, bool(dark_halves(before)))


def lights_read(lab, env):
    """(the halves dark now, or None when not read; the lights owner byte, or None; whether only
    the right half was not read)."""
    st = status_json(lab_out(lab, env, 'status')[1])
    shown = st.get('RGB_SHOWN', {})
    return dark_halves(shown), st.get('LIGHTS_OWNER', {}).get('owner'), right_unread(shown)


def after_quit(args, check, env, was_dark):
    """PA4: reads the keyboard until the hold is over and both halves are dark, or the time is up;
    halves found dark then are watched SETTLE_S more and read again."""
    quit_at = time.time()
    reads, held, seen_dark = [], [], set()
    pending, unplaced = set(), False  # darks no pc-state read has placed yet; such a read failed
    dark, owner, no_right = None, None, False
    while time.time() - quit_at < args.dark_within_s:
        seg = min(args.segment_s, args.dark_within_s - (time.time() - quit_at))
        w = Watch(args.lab, env, max(seg, 5))
        watched = w.started()
        # A half's first dark ends its segment, so the reads below say whether the hold was still on.
        while w.proc.poll() is None and not dark_in(w.events, quit_at) - seen_dark:
            time.sleep(0.5)
        w.stop()
        # The halves are read before the hold: dark here and then "held" was dark while held.
        dark, owner, no_right = lights_read(args.lab, env)
        code, s = pc_state(args.lab, env)
        reads.append((round(time.time() - quit_at), s.get('held'), s.get('reason'), s.get('reason_text')))
        print(f'  +{reads[-1][0]} s after the quit: held {s.get("held")}, reason {s.get("reason")} '
              f'({s.get("reason_text")}), dark halves {dark}', flush=True)
        went = dark_in(w.events, quit_at) | set(dark or ())
        seen_dark |= went
        pending |= went
        if hold_ended(reads[-1]):
            if unplaced:  # dark before a failed read: not shown to have come after the end
                held.append((owner, pending, None))
            pending, unplaced = set(), False
            if dark is not None and len(dark) == 2:
                break
        elif reads[-1][1] is True:
            held.append((owner, pending, dark == [] if watched else None))
            pending, unplaced = set(), False
        else:
            unplaced = bool(pending)
    if unplaced:
        held.append((owner, pending, None))
    if reads and hold_ended(reads[-1]) and dark is not None and len(dark) == 2:
        w = Watch(args.lab, env, SETTLE_S)
        w.started()
        end = time.time() + SETTLE_S
        while time.time() < end:
            time.sleep(0.5)
        w.stop()
        dark, owner, no_right = lights_read(args.lab, env)
        relit = {h for _, e in w.events for h, half in state_of(e).items()
                 if isinstance(half, dict) and half.get('lit') is True}
        dark = None if dark is None else [h for h in dark if h not in relit]
        print(f'  {SETTLE_S} s later: dark halves {dark} (lit meanwhile: {sorted(relit)})', flush=True)
    held_lit = held_lit_verdict(reads, held, right_on_usb(args.lab, env))
    check('P4: the lease holds the keyboard lit after the quit (first read reason 0, no dark while held)', *held_lit)
    idle, _ = user_idle()
    touched = idle is not None and idle < time.time() - quit_at
    check('P5: the hold has ended (not held, or reason 4: idle)', *hold_verdict(reads, touched))
    print(f'  who has the lights after the quit: {owner_words(owner)}', flush=True)
    check(f'P5: both halves dark within {args.dark_within_s:.0f} s of the quit, no key pressed',
          *quit_dark_verdict(owner, dark, bool(reads) and hold_ended(reads[-1]), held_lit, was_dark, touched,
                             reads[-1][0] if reads else 0, no_right))


if __name__ == '__main__':
    main()
