"""Board check for lighting leases (#236/#250): who shows, giving back, and ending with the connection.

Two outside-tool connections on the local API hold leases on the keyboard's underglow:
A low green, then B normal blue (shows), then A high red (shows); A releases red → B's blue;
B's connection closes → A's green; A's closes → the lights as they were before the first lease.
Both halves are read back with RGB_STATE; the right half takes seconds to follow (split relay).
The leases end by themselves. When the run does not see the lights as before, they are put back
(labkit.put_lights_back; a run that is killed says how to put them back).

    python scripts/lab/leases.py --app app/target/lab/release/foxglove.exe      (exit 0 PASS, 1 FAIL, 2 BLOCKED)
"""
import argparse, sys, time
from labkit import (App, tool_arg, Checks, TARGET, connect, given_back, hue_is, leased_colour, lights_changing,
                    lights_put_back, put_lights_back,
                    require_real_keyboard, require_underglow_reading, rgb, same, temp_config, underglow_boards,
                    underglow_way_back, wait)

ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
ap.add_argument('--app', required=True, type=tool_arg('--app'))
ap.add_argument('--lab', default=str(TARGET / 'release' / 'foxglove-lab.exe'), type=tool_arg('--lab'))
args = ap.parse_args()
require_real_keyboard()  # the real keyboard: On-call's switch only (#1528)

cfg = temp_config('foxglove-leases-')
check = Checks()
RIGHT_LAG = 10  # seconds; the right half follows over the split link (median 1.7 s, max 5.9 s seen)

before, changed, confirmed = [], False, False
try:
    with App(args.app, cfg, real_keyboard=True) as app:
        read = lambda: rgb(args.lab, app.env)
        perms = ['devices.read', 'lighting.write']
        a = connect('test-lab-leases-a', perms)
        b = connect('test-lab-leases-b', perms)
        device = underglow_boards(a.call('devices.list', {})['devices'])[0]
        before = read()
        print('before:', before, flush=True)
        require_underglow_reading(check, before)
        lease = lambda api, hue, priority: api.call('lighting.lease', {
            'device': device, 'color': {'hue': hue, 'saturation': 100, 'brightness': 100}, 'priority': priority})['lease']

        lights_changing(underglow_way_back(before))
        changed = True

        last = [before]  # the reading of the step before: each colour is proven as a change from it

        def seen():
            last[0] = read()
            return last[0]

        def shows(name, hue):
            return leased_colour(check, name, seen, last[0], hue, RIGHT_LAG)

        lease(a, 120, 'low')
        shows('A low green shows', 120)
        lease(b, 240, 'normal')
        shows('B normal blue shows over A low', 240)
        red = lease(a, 0, 'high')
        on_top = shows('A high red shows over B normal', 0)
        lease(b, 60, 'low')
        name = 'B low yellow does not take over from red'
        yellow, s = wait(seen, hue_is(60), 4)
        if yellow or not hue_is(0)(s):  # anything but red here is wrong, whatever was seen before
            check(name, False, s)
        elif on_top:
            check(name, True, s)
        else:
            check(name, False, 'red was not proven on top, so there was nothing to take over: fix the earlier line '
                  f'and run again ({s})', blocked=True)
        a.call('lighting.release', {'lease': red})
        shows('A releases red: B normal blue is back', 240)
        b.close()
        green = shows("B's connection closes: A low green is back", 120)
        # reading as before ends the case only if A's green was proven and reads unlike before
        proof = green and not same(last[0], before)
        a.close()
        given_back(check, 'last lease ends: the lights are as before', proof, read, before, RIGHT_LAG)
        wait(read, lambda s: same(s, before), RIGHT_LAG)  # whatever the checks could prove
        time.sleep(5)
        s = read()
        confirmed = same(s, before)
        check('...and still as before 5 s later', confirmed, s, blocked=confirmed and not proof)
finally:
    if changed and confirmed:  # seen as before, and still so: nothing to write
        lights_put_back(underglow_way_back(before))
    elif changed:  # after the case's app is gone, so are its leases; what is left is put back
        put_lights_back(check, args.app, args.lab, before)
check.finish()
