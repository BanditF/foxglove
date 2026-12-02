"""Keyboard-first rows that need the app or a fresh boot (docs/resilience.md, #25); the rest are
tests/hil/resilience.toml.

  --row 2a   A test instance of Foxglove (temp config) drives the Info screen; it is killed by its own
             PID (the user's Foxglove is stopped first and started again after, never killed mid-test).
             The last frame it sent must stay on the screen 10 s and 5 minutes later, and keys work.
  --row 1    Right after a flash or power cycle, before any Foxglove has run: the right link is up,
             the right shows a built-in set (an art select is allowed), and keys work on both halves.

Typing through the sink needs an unlocked PC (BLOCKED otherwise); the layer-key check runs either way.
While it types, a keyboard hook notes the four letters (keytrace.py), so a wrong character says
whether the keyboard, other input or the PC after the keyboard caused it.

Both rows need the GAME layer off (it changes what the layer keys hold). Each presses the middle left
thumb first and, when the keyboard answers with GAME in its layers, fails saying so and stops. Only a
key press tells: a layer report comes on a change, and an app started later assumes layer 0 until one.

    python scripts/lab/resilience.py --row 2a --app app/target/lab/release/foxglove.exe      (exit 0 PASS, 1 FAIL, 2 BLOCKED)
"""
import argparse, json, re, subprocess, time
import keytrace
from labkit import App, tool_arg, Checks, REPO, TARGET, locked, require_real_keyboard, temp_config

ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
ap.add_argument('--row', required=True, choices=['1', '2a'])
ap.add_argument('--app', type=tool_arg('--app'), help='the Foxglove build for row 2a')
ap.add_argument('--hold-s', type=int, default=300, help='row 2a: how long the frame must stay')
ap.add_argument('--lab', default=str(TARGET / 'release' / 'foxglove-lab.exe'), type=tool_arg('--lab'))
args = ap.parse_args()
require_real_keyboard()  # the real keyboard: On-call's switch only (#1528)
check = Checks()


def suite(name, steps, env=None):
    """Runs one case through foxglove-lab; returns (status, the steps' results)."""
    out = REPO / 'lab-reports' / f'resilience-{name}-{time.time_ns()}'
    path = out.with_suffix('.toml')
    out.parent.mkdir(exist_ok=True)
    path.write_text(f'schema = 1\n[[cases]]\nname = "{name}"\ndescription = "{name}"\nsteps = [\n  ' +
                    ',\n  '.join(steps) + ',\n]\n')
    subprocess.run([args.lab, '--allow-app', 'run', '--suite', str(path), '--non-interactive', '--out', str(out)],
                   capture_output=True, text=True, env=env, cwd=REPO, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
    case = json.loads((out / 'report.json').read_text(encoding='utf-8'))['cases'][0]
    return case['status'], [s['actual'] for s in case['steps']]


LAYER_KEYS = ['{ press_position = { pos = 43, state = "down" } }', '{ expect_layer = { active_contains = [1] } }',
              '{ press_position = { pos = 43, state = "up" } }', '{ expect_layer = { top = 0 } }',
              '{ press_position = { pos = 46, state = "down" } }', '{ expect_layer = { active_contains = [2] } }',
              '{ press_position = { pos = 46, state = "up" } }', '{ expect_layer = { top = 0 } }']
# Q and F on the left, P and J on the right (over the split link), as positions.toml types them.
TYPING = ['{ type_into_sink = { text = "qpfj", expect = "qpfj", via = [' + ', '.join(
    f'{{ press_position = {{ pos = {p}, state = "tap" }} }}' for p in (1, 11, 17, 23)) + '] } }']


# Position 43 holds NUMBER, or under GAME the GAME+ layer, whose report lists GAME (3) as well. The
# key types nothing either way, and the lab releases it also when the expectation fails. A press
# whose report got lost is pressed again.
GAME_ON = ['{ press_position = { pos = 43, state = "down" } }',
           '{ expect_layer = { active_contains = [3], within_ms = 2000, retrigger = 43 } }',
           '{ press_position = { pos = 43, state = "up" } }']


def game_layer_on(env=None):
    """True, with the failure recorded, when the keyboard reports the GAME layer on. A keyboard
    that doesn't answer is left to the row's own checks."""
    status, detail = suite('game-layer', GAME_ON, env)
    if status != 'PASS':
        return False
    check('the GAME layer is off', False,
          'the GAME layer is on, so the layer keys hold other layers: turn it off (Backspace + Esc, or '
          f'SYSTEM + G) and run again; the keyboard reported {detail[1:2]}')
    return True


def typing():
    if locked():
        return check('typing on both halves', False, 'the PC is locked: the typing sink needs it unlocked', blocked=True)
    with keytrace.Trace('qpfj') as trace:
        status, detail = suite('typing', TYPING)
    if status == 'FAIL':
        detail = detail + traced(trace, detail)
    check('typing on both halves', status == 'PASS', detail)


def unquoted(text):
    """The inside of a Rust `{:?}` string as the string it stands for."""
    return re.sub(r'\\u\{([0-9a-f]+)\}|\\(.)', lambda m: chr(int(m[1], 16)) if m[1] else
                  {'n': '\n', 'r': '\r', 't': '\t', '0': '\0'}.get(m[2], m[2]), text)


def traced(trace, detail):
    """For a wrong text: keytrace's verdict, and the trace kept beside the lab's reports."""
    read = re.search(r'actual "((?:[^"\\]|\\.)*)"', ' '.join(detail))
    if not read:
        return []  # the step failed some other way: nothing typed to explain
    out = REPO / 'lab-reports' / f'resilience-keys-{time.time_ns()}.json'
    typed = unquoted(read[1])
    out.write_text(json.dumps({'expect': 'qpfj', 'read': typed, 'events': trace.events,
                               'other_presses': trace.others, 'other_injected': trace.others_injected,
                               'error': trace.error}, indent=1), encoding='utf-8')
    return keytrace.verdict(typed, 'qpfj', trace) + [f'key trace: {out}']


if args.row == '2a':
    cfg = temp_config('foxglove-resilience-')
    dump = cfg / 'panel.pbm'
    with App(args.app, cfg, {'FOXGLOVE_DUMP_PANEL': str(dump)}, real_keyboard=True) as app:
        time.sleep(15)  # the app takes the panel and streams it
        if game_layer_on(app.env):
            check.finish()  # leaving the block stops the test app and restarts the user's
        status, detail = suite('app-drives-panel', [f'{{ panel_dump = {{ path = "{dump.as_posix()}" }} }}'], app.env)
        check('the app drives the Info screen', status == 'PASS', detail)
        app.proc.kill()  # its own PID only: "End task", mid-stream
        app.proc.wait(10)
        last = dump.read_bytes()
        frozen = cfg / 'last.pbm'
        frozen.write_bytes(last)
        time.sleep(10)
        status, detail = suite('kept-10s', [f'{{ panel_dump = {{ path = "{frozen.as_posix()}" }} }}'])
        check('app killed: the last frame stays (10 s)', status == 'PASS', detail)
        status, detail = suite('keys', LAYER_KEYS)
        check('app killed: keys work on both halves', status == 'PASS', detail[-1:])
        time.sleep(max(0, args.hold_s - 30))
        status, detail = suite('kept-long', [f'{{ panel_dump = {{ path = "{frozen.as_posix()}" }} }}'])
        check(f'app killed: the last frame stays ({args.hold_s // 60} min), no WPM', status == 'PASS', detail)
        typing()
        # Leave the screen as the firmware would have it: give the panel back.
        suite('release', ['{ panel_release = {} }'])
else:
    if game_layer_on():
        check.finish()
    # art_select refuses while pushed art shows, so a select that works means a built-in set.
    status, detail = suite('fresh-boot', ['{ art_select = { set = 0, restore = true } }'] + LAYER_KEYS)
    check('fresh boot: the right shows a built-in set (nothing pushed), keys work on both halves',
          status == 'PASS', detail)
    typing()
check.finish()
