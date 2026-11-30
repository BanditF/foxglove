"""The release build refuses an app nobody allowed (#1449): with a settings folder of its own, where
nothing is allowed, a script that asks to change the lights and the right screen's art is given
neither, and both calls are refused.

devices.read is free: it is given and devices.list answers (so a refusal is the rule at work, not a
dead pipe). lighting.write and art.write are not given; lighting.set and art.select each answer not
permitted (code 5). The calls name a keyboard that doesn't exist, and a lab run of this build opens
no keyboard and no light, so it needs no real-device switch.

Window-free; it launches the release build on a temp FOXGLOVE_CONFIG_DIR. On-call runs it
(scripts/release-test.ps1 does):

    FOXGLOVE_APP_OK=1 python scripts/lab/release_refuses.py --release-app app/target/release/foxglove.exe
Exit 0 PASS, 1 FAIL, 2 BLOCKED (no app OK, or the file isn't a new release build).
"""
import argparse, sys

from labkit import App, Checks, connect, require_app_ok, require_release_build, temp_config, tool_arg

ASKS = ('devices.read', 'lighting.write', 'art.write')
NOT_PERMITTED = 5  # the local API's refusal (docs/local-api.md)
NOBODY = 'no-such-keyboard'
CALLS = (('lighting.set', {'device': NOBODY, 'on': False}),
         ('art.select', {'device': NOBODY, 'target': {'set': 0}}))


def refusals(check, api):
    check('devices.read is given', 'devices.read' in api.granted, f'given {api.granted}')
    try:
        listed = api.call('devices.list', {})
        check('devices.list answers', 'devices' in listed, listed)
    except RuntimeError as e:
        check('devices.list answers', False, str(e))
    for permission in ('lighting.write', 'art.write'):
        check(f'{permission} is not given', permission not in api.granted, f'given {api.granted}')
    for method, params in CALLS:
        try:
            reply = api.call(method, params)
        except RuntimeError as e:
            check(f'{method} is refused', getattr(e, 'code', None) == NOT_PERMITTED, getattr(e, 'message', str(e)))
        else:
            check(f'{method} is refused', False, f'answered {reply}')


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument('--release-app', required=True, type=tool_arg('--release-app'))
    args = ap.parse_args()
    require_app_ok()
    require_release_build(args.release_app)
    check = Checks()
    with App(args.release_app, temp_config('foxglove-release-refuses-'), release=True):
        refusals(check, connect('release-refuses', list(ASKS), api='1.6', may_refuse=ASKS))
    check.finish()


if __name__ == '__main__':
    sys.exit(main())
