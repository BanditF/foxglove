"""#672's three keyboard steps, window-free (#674): the Lights page follows what the keyboard shows,
read back through the local API's `lights.page` (API 1.7), the page's own view-model, next to
RGB_STATE (foxglove-lab status). No click and no glance at a window.

1. The effect is changed on the keyboard's side: `&rgb_ug RGB_EFF` (ZMK command 11) through
   foxglove-lab's INVOKE, as the key does, until RGB_STATE says Swirl (at most 4 steps). Then
   lights.page says Swirl as the keyboard says it draws it (RGB_STATE byte 29, #626): in the chosen
   colour, the colour row with swatches, Custom, hue, saturation, the accent switch, brightness and
   speed; otherwise the rainbow under "Looks like" with brightness and speed only. The app must not put the old look back (#672 B): the
   keyboard still reports Swirl 5 s later.
2. RGB_EFF again to Solid: the swatches, Custom, hue, saturation and the accent switch come back,
   and speed is hidden (Solid stands still).
3. The split link is dropped once by the dev build's guard hook (D7 0B, foxglove-lab
   split_guard_test) and comes back: lights.page still matches RGB_STATE (the effect name for the
   reported number, and its controls). --skip-guard leaves it out (a GA build has no hook).

The lights are put back as they were at the end, also when a step fails, and that is a check
(labkit.put_lights_back; a run that is killed says how to put them back). It launches the build
under test on a temp FOXGLOVE_CONFIG_DIR, so it runs only with FOXGLOVE_APP_OK=1 (On-call), and
needs the keyboard (BLOCKED without it).

    FOXGLOVE_APP_OK=1 python scripts/lab/lights_page.py --app app/target/lab/release/foxglove.exe [--lab <foxglove-lab.exe>] [--skip-guard]
    (exit 0 PASS, 1 FAIL, 2 BLOCKED)
"""
import argparse, json, subprocess, time
from labkit import (App, AppGone, Checks, REPO, TARGET, UNDERGLOW_EFFECTS as EFFECTS, colour_effects, connect, lights_changing,
                    put_lights_back, require_app_ok, require_real_keyboard, rgb, temp_config, tool_arg, underglow_boards,
                    underglow_way_back, wait)

ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
ap.add_argument('--app', required=True, type=tool_arg('--app'), help='the Foxglove lab build under test')
ap.add_argument('--lab', default=str(TARGET / 'release' / 'foxglove-lab.exe'), type=tool_arg('--lab'))
ap.add_argument('--skip-guard', action='store_true', help='leave out the split-link drop (GA build)')
args = ap.parse_args()
require_app_ok()
require_real_keyboard()  # the real keyboard: On-call's switch only (#1528)
check = Checks()

RGB_EFF = 11  # ZMK's &rgb_ug RGB_EFF: the next effect, as the key
SWIRL, SOLID = 3, 0  # ZMK's numbers (effect_controls.rs UNDERGLOW), as in EFFECTS
RAINBOW_CONTROLS = dict(swatches=False, custom=False, hue=False, sat=False, brightness=True, speed=True, accent=False)
SOLID_CONTROLS = dict(swatches=True, custom=True, hue=True, sat=True, brightness=True, speed=False, accent=True)
STEP_S = 10  # an RGB_EFF reaches RGB_STATE well inside this; the right follows over the relay


def lab_case(name, steps, env):
    """One foxglove-lab case next to the running test app; returns (status, the steps' results)."""
    out = REPO / 'lab-reports' / f'lights-page-{name}-{time.time_ns()}'
    path = out.with_suffix('.toml')
    out.parent.mkdir(exist_ok=True)
    path.write_text(f'schema = 1\n[[cases]]\nname = "{name}"\ndescription = "{name}"\nsteps = [\n  ' +
                    ',\n  '.join(steps) + ',\n]\n', encoding='utf-8')
    # --keep-lights: the run's own save/restore put the old effect back right after each RGB_EFF
    # (#677); this script restores the user's lights itself at the end.
    subprocess.run([args.lab, '--allow-app', 'run', '--suite', str(path), '--non-interactive', '--keep-lights',
                    '--out', str(out)],
                   capture_output=True, text=True, encoding='utf-8', errors='replace', env=env, cwd=REPO, timeout=180, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
    case = json.loads((out / 'report.json').read_text(encoding='utf-8'))['cases'][0]
    return case['status'], [s['actual'] for s in case['steps']]


def effect_eff(env):
    """RGB_EFF on the keyboard's side (INVOKE, as the key does)."""
    return lab_case('rgb-eff', [f'{{ invoke = {{ behavior = "rgb_ug", param1 = {RGB_EFF} }} }}'], env)


def left_effect(state):
    return state[0]['effect'] if len(state) == 2 else None


def step_to(effect, env):
    """RGB_EFF until RGB_STATE reports `effect` (at most 4 steps); (ok, last reading)."""
    s = rgb(args.lab, env)
    for _ in range(len(EFFECTS)):
        if left_effect(s) == effect:
            return True, s
        status, detail = effect_eff(env)
        if status != 'PASS':
            return False, f'RGB_EFF: {status} {detail}'
        _, s = wait(lambda: rgb(args.lab, env), lambda r: left_effect(r) != left_effect(s), STEP_S)
    return left_effect(s) == effect, s


def page(api, device):
    try:
        return api.call('lights.page', {'device': device})
    except AppGone:
        raise
    except RuntimeError as e:
        print(f'  lights.page: {e}', flush=True)
        return None


def expected(effect, in_colour):
    """What lights.page shows for underglow effect `effect`, with `in_colour` the keyboard's bits
    of the effects it draws in the chosen colour (effect_controls.rs underglow_as)."""
    rainbow = effect in (2, 3) and not in_colour & (1 << effect)
    return dict(effect=EFFECTS[effect], rainbow=rainbow, colour_label='Looks like' if rainbow else 'Colour',
                controls=RAINBOW_CONTROLS if rainbow else dict(SOLID_CONTROLS, speed=effect != 0))


def shows(p, want):
    return bool(p) and all(p.get(k) == v for k, v in want.items())


def matches(p, state, in_colour):
    """lights.page agrees with RGB_STATE: the reported effect by name, and its controls."""
    e = left_effect(state)
    return e is not None and e < len(EFFECTS) and shows(p, expected(e, in_colour))


cfg = temp_config('foxglove-lights-page-')
original, changing = [], False
try:
    with App(args.app, cfg, real_keyboard=True) as app:
        api = connect('test-lab-lights-page', ['devices.read'])
        device = next(iter(underglow_boards(api.call('devices.list', {})['devices'])), None)
        original = rgb(args.lab, app.env)
        print('before:', original, flush=True)
        if not device or len(original) != 2:
            check('keyboard', False, f'no lit keyboard (device {device}, RGB_STATE {original})', blocked=True)
        else:
            lights_changing(underglow_way_back(original))
            changing = True
            # Which effects the keyboard draws in the chosen colour decides what Swirl's page shows.
            in_colour = colour_effects(args.lab, app.env)
            if in_colour is None:
                check('colour effects', False, "foxglove-lab status doesn't say colour_effects, so Swirl's page "
                      "can't be judged: build foxglove-lab from this tree and run again", blocked=True)
            # 1. Swirl from the keyboard's side.
            ok, s = step_to(SWIRL, app.env)
            if check('keyboard side: RGB_EFF reaches Swirl', ok, s):
                if in_colour is not None:
                    p = page(api, device)
                    check(f'Swirl: lights.page shows it as the keyboard draws it (colour effects {in_colour:#x})',
                          shows(p, expected(SWIRL, in_colour)), p)
                time.sleep(5)
                s = rgb(args.lab, app.env)
                check('Swirl stays: the app puts no old look back (#672 B)', left_effect(s) == SWIRL, s)
            # 2. Solid: the swatches and the accent switch come back, speed is hidden.
            ok, s = step_to(SOLID, app.env)
            if check('keyboard side: RGB_EFF reaches Solid', ok, s):
                p = page(api, device)
                check('Solid: lights.page shows the colour row', bool(p) and p['effect'] == 'Solid'
                      and not p['rainbow'] and p['colour_label'] == 'Colour', p)
                check('Solid: swatches, Custom, hue, sat and the accent switch; no speed',
                      bool(p) and p['controls'] == SOLID_CONTROLS, p and p['controls'])
            # 3. A re-link: the page still matches what the keyboard reports.
            if args.skip_guard:
                check('re-link', False, 'left out (--skip-guard)', blocked=True)
            else:
                status, detail = lab_case('relink', ['{ split_guard_test = { within_ms = 60000 } }'], app.env)
                if status == 'BLOCKED':
                    check('re-link', False, detail, blocked=True)
                elif check('lab: the right re-linked (guard hook)', status == 'PASS', detail):
                    ok, s = wait(lambda: rgb(args.lab, app.env), lambda r: len(r) == 2 and r[0]['effect'] == r[1]['effect'], 15)
                    p = page(api, device)
                    if in_colour is not None:
                        check('after the re-link: lights.page matches RGB_STATE', ok and matches(p, s, in_colour),
                              {'page': p, 'rgb': s})
        api.close()
finally:
    if changing:  # whatever stopped the run, and after the case's own app is gone
        put_lights_back(check, args.app, args.lab, original)
check.finish()
