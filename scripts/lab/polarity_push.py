"""#666 push checks on hardware (On-call): with the app under test on a temp config, push the
light-background and dark-background versions of one drawing as encoded files
(tests/art/ink-fixture.bin, tests/art/dark-fixture.bin, the dark one stored as is), and check:
- a pushed piece flips with the panel (Light, then back to Dark);
- the light- and dark-background files look the same on the right (auto normalises the dark one);
- ink-fixture.bin with Ink: Invert is the inverse.
Captures are the right's readback through foxglove-lab (capture_screen); the status strip is
masked. Each check takes the best pair over 4 captures, so a capture mid-redraw doesn't fail it.

The run changes the right half's picture and the screens' Dark / Light, which the keyboard keeps.
Both are read first and put back at the end (a pushed set re-pushed from the user's [art_pushed]
record); when either can't be, the run is BLOCKED before it changes anything. Each way back is noted
before the first change and dropped once it is back, so a killed run has restore_guard.py add it to
%LOCALAPPDATA%\\Foxglove\\lab-restore.log (#1449).

  python scripts/lab/polarity_push.py --app app/target/lab/release/foxglove.exe --lab <foxglove-lab.exe> --out <dir> [--serial <left's>]
"""
import argparse
import json
import os
import subprocess
import sys
import time

from PIL import Image

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from labkit import (REPO, App, Checks, connect, lights_changing, lights_put_back, put_right_half_back,  # noqa: E402
                    require_real_keyboard, right_half_before, temp_config, tool_arg, users_keyboard)

DARK, LIGHT, READ = 0, 1, 0xFF  # D7 12's polarity byte; READ changes nothing
SCREENS = {DARK: 'Dark', LIGHT: 'Light'}
a = None  # the command line, set by main()


def lab(tag, steps):
    """One foxglove-lab case next to the app; the report's PNG attachments."""
    out = os.path.join(a.out, tag)
    suite = out + '.toml'
    with open(suite, 'w', encoding='utf-8') as f:
        f.write('schema = 1\n[[cases]]\nname = "%s"\ndescription = "%s"\nsteps = [%s]\n' % (tag, tag, ', '.join(steps)))
    subprocess.run([a.lab, '--allow-app', 'run', '--suite', suite, '--non-interactive', '--out', out],
                   capture_output=True, timeout=120, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
    c = json.load(open(os.path.join(out, 'report.json'), encoding='utf-8'))['cases'][0]
    return c, [os.path.join(out, x) for s in c['steps'] for x in s.get('attachments', []) if x.endswith('.png')]


def cap(tag):
    _, att = lab(tag, ['{ capture_screen = { half = "right" } }'])
    return Image.open(att[-1]).convert('L') if att else None


def caps(tag, k=4):
    r = []
    for i in range(k):
        im = cap(f'{tag}-{i}')
        if im:
            r.append(im)
        time.sleep(0.3)
    return r


def same_pct(p, q):
    """Share of pixels below the status strip that match."""
    w, h = p.size
    y0 = 20 * h // 160
    P, Q = p.load(), q.load()
    n = m = 0
    for y in range(y0, h):
        for x in range(w):
            n += 1
            m += (P[x, y] > 127) == (Q[x, y] > 127)
    return 100 * m / n


def polarity(value):
    """The host link's D7 12 on the left: sets the screens to `value` (DARK or LIGHT), or reads them
    with READ. Returns (the polarity the keyboard then has, or None when it didn't say; the D7 92
    reply in words)."""
    import hid
    found = [x for x in hid.enumerate(0x1D50, 0x615E) if x['usage_page'] == 0xFF60 and x['usage'] == 0x61
             and (not a.serial or x['serial_number'] == a.serial)]
    if not found:
        return None, 'no host-link device'
    h = hid.device()
    h.open_path(found[0]['path'])
    try:
        h.write(bytes([0, 0xD7, 0x12, value]).ljust(33, b'\0'))
        end = time.time() + 1.5
        while time.time() < end:
            r = h.read(32, 100)
            if r and r[:2] == [0xD7, 0x92]:
                now = r[3] if r[2] == 0 and r[3] in SCREENS else None
                return now, f'status {r[2]} polarity {r[3]} right {r[5]}'
        return None, 'no D7 92 reply'
    finally:
        h.close()


def ask_polarity(value):
    """polarity(), with a keyboard that can't be opened or written said in the words."""
    try:
        return polarity(value)
    except (OSError, ValueError) as e:
        return None, str(e)


def screens_way_back(was):
    """What a person does when the screens may not be back on `was` (DARK or LIGHT)."""
    return ('Keyboard screens, Dark or Light (the polarity run changes it): choose '
            f"{SCREENS[was]} beside Screens on Foxglove's Screens page, as before the run.")


def push_cases(check, api, dev):
    """The three push checks, between reading what they change and putting it back."""
    was, said = ask_polarity(READ)
    if was is None:
        check('the screens are read as Dark or Light before the run changes them', False, said, blocked=True)
        return
    start = api.call('art.status', {'device': dev})
    print('art.status before:', start, flush=True)
    kept = right_half_before(check, start)
    if kept is None:
        return
    way_back = screens_way_back(was)
    lights_changing(way_back)  # on record before the first change: a killed run puts nothing back
    try:
        push_checks(check, api, dev)
    finally:
        put_right_half_back(check, lambda target: api.call('art.select', {'device': dev, 'target': target}), kept)
        now, said = ask_polarity(was)
        if now == was:
            lights_put_back(way_back)
            check('the screens put back', True, SCREENS[was])
        else:
            check('the screens put back', False, f'{said}. {way_back}')


def push_checks(check, api, dev):
    light_bin = str(REPO / 'tests' / 'art' / 'ink-fixture.bin')
    dark_bin = str(REPO / 'tests' / 'art' / 'dark-fixture.bin')
    print('push light-background file:', api.call('art.select', {'device': dev, 'target': {'file': light_bin}}), flush=True)
    A = caps('light-file')
    print('panel Light:', ask_polarity(LIGHT)[1], flush=True)
    time.sleep(1.5)
    A2 = caps('light-file-on-light')
    print('panel Dark:', ask_polarity(DARK)[1], flush=True)
    time.sleep(1.5)
    flip = max((100 - same_pct(p, q) for p in A for q in A2), default=0)
    check('a pushed piece flips with the panel (Light)', flip >= 98, f'best inverse {flip:.1f}%')
    print('push dark-background file:', api.call('art.select', {'device': dev, 'target': {'file': dark_bin}}), flush=True)
    B = caps('dark-file')
    best = max((same_pct(p, q) for p in A for q in B), default=0)
    check('light- and dark-background files look the same', best >= 98, f'best match {best:.1f}% ({len(A)}x{len(B)} captures)')
    print('push light-background file, Ink: Invert:',
          api.call('art.select', {'device': dev, 'target': {'file': light_bin}, 'polarity': 'invert'}), flush=True)
    C = caps('invert')
    inv = max((100 - same_pct(p, q) for p in A for q in C), default=0)
    check('Ink: Invert flips the piece', inv >= 98, f'best inverse {inv:.1f}%')


def main():
    global a
    ap = argparse.ArgumentParser()
    ap.add_argument('--app', required=True, type=tool_arg('--app'))
    ap.add_argument('--lab', required=True, type=tool_arg('--lab'))
    ap.add_argument('--out', required=True)
    ap.add_argument('--serial', default='', help="the left's USB serial when more than one host-link device is attached")
    a = ap.parse_args()
    require_real_keyboard()  # the real keyboard: On-call's switch only (#1528)
    os.makedirs(a.out, exist_ok=True)
    check = Checks()
    cfg = temp_config('foxglove-polarity-push-', users_keyboard())
    with App(a.app, cfg, real_keyboard=True):
        api = connect('polarity-push', ['devices.read', 'art.write'])
        dev = None
        for _ in range(40):
            d = api.call('devices.list', {}).get('devices', [])
            if d:
                dev = d[0]['id']
                break
            time.sleep(0.5)
        if dev is None:
            check('a keyboard', False, 'none found: connect it, then run again', blocked=True)
        else:
            push_cases(check, api, dev)
    check.finish()


if __name__ == '__main__':
    main()
