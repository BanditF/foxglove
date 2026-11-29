"""The release gate's art selects through Foxglove (#1449): tests/hil/release-art.toml against a
lab build in a lab run, where the lab tool is given art.write with nobody clicking Allow. Any other
run gives it only where the user allowed that tool.

It starts the lab build on a temp FOXGLOVE_CONFIG_DIR with the keyboard, runs
`foxglove-lab run --suite tests/hil/release-art.toml --allow-app --non-interactive`, checks that the
selects went through the app (the report's art_select_path), and puts the right half back on what
it showed at the start (a built-in, a kept place, or a pushed set re-pushed from the user's
[art_pushed] record). When that can't be done it is BLOCKED before it changes anything.
foxglove-lab saves the underglow when the suite starts and puts it back when it ends. The way back to
the right half's picture is noted before the suite starts and dropped once the picture is back, so a run
that is killed, which may leave the right half on the suite's last picture, has restore_guard.py add it
to %LOCALAPPDATA%\\Foxglove\\lab-restore.log.

Window-free; it uses the real keyboard. On-call runs it (scripts/release-test.ps1 does):

    FOXGLOVE_APP_OK=1 FOXGLOVE_LAB_REAL_KEYBOARD=1 python scripts/lab/release_art.py
        --app app/target/lab/release/foxglove.exe --lab target/release/foxglove-lab.exe --out <folder>
    (one command line)
Exit 0 PASS, 1 FAIL, 2 BLOCKED (no app OK, no keyboard switch, no keyboard).
"""
import argparse, json, subprocess, sys
from pathlib import Path

from labkit import App, Checks, REAL_STORE, REPO, art_put_back, connect, lights_changing, lights_put_back, \
    require_app_ok, require_real_keyboard, temp_config, tool_arg, users_keyboard, wait_fact

SUITE = REPO / 'tests' / 'hil' / 'release-art.toml'
SUITE_SECONDS = 600  # the whole suite: a push, two selects and one screen readback
THROUGH_APP = 'app API art.select'  # how the report's art_select_path starts


def keyboard(api, seconds=30):
    """The keyboard's id once the app has it (the `keyboard.connected` event, bounded), else None."""
    if wait_fact('release-art-wait', 'keyboard.connected', lambda v: v is True, seconds) is None:
        return None
    d = api.call('devices.list', {}).get('devices', [])
    return d[0]['id'] if d else None


def run_suite(check, lab, out):
    """The suite through the app, each of its cases a check."""
    report = out / 'report.json'
    report.unlink(missing_ok=True)  # only this run's answers count
    command = [str(lab), 'run', '--suite', str(SUITE), '--allow-app', '--non-interactive', '--out', str(out)]
    try:
        # The environment carries the lab app's own API name, so the tool asks that app.
        code = subprocess.run(command, cwd=REPO, timeout=SUITE_SECONDS).returncode
    except (OSError, subprocess.TimeoutExpired) as e:
        check('the art suite ran', False, str(e))
        return
    try:
        data = json.loads(report.read_text(encoding='utf-8'))
        path = str(data['environment']['art_select_path'])
        cases = [(c['name'], c['status'], c['message']) for c in data['cases']]
    except (OSError, ValueError, KeyError, TypeError) as e:
        check('the art suite wrote its report', False, f'exit {code}, {report}: {e!r}')
        return
    check('the art selects went through the app', path.startswith(THROUGH_APP), path)
    if not cases:
        check('the art suite ran its cases', False, f'none in {report}')
    for name, status, message in cases:
        check(name, status == 'PASS', message or status, blocked=status in ('BLOCKED', 'SKIPPED'))
    if code and all(status == 'PASS' for _, status, _ in cases):
        check('foxglove-lab ended cleanly', False, f'exit {code} with every case passed: see its lines above')


def right_way_back(words):
    """What a person does when the right half may still show the suite's picture; `words` names what it
    showed before the run."""
    return ('Right half picture (the art suite changes it): pick it again in Foxglove (tray Next, or the art '
            f'picker); before the run it showed {words}.')


def art_cases(check, lab, out):
    api = connect('release-art', ['devices.read', 'art.write'])
    dev = keyboard(api)
    if dev is None:
        check('a keyboard', False, 'none found: connect it, then run again', blocked=True)
        return
    start = api.call('art.status', {'device': dev})
    print('art.status before:', start, flush=True)
    try:
        store = REAL_STORE.read_text(encoding='utf-8', errors='replace')
    except OSError:
        store = ''
    back, words = art_put_back(start, store)
    if back is None:
        check('the right half can be put back afterwards', False,
              f'it shows {words}; put it on a built-in (tray Next, or the art picker) and run again', blocked=True)
        return
    print('afterwards the right goes back to', words, flush=True)
    way_back = right_way_back(words)
    lights_changing(way_back)  # on record before the suite: a killed run puts nothing back
    try:
        run_suite(check, lab, out)
    finally:
        try:
            print('back to', words, api.call('art.select', {'device': dev, 'target': back}), flush=True)
            check('the right half put back', True, words)
            lights_put_back(way_back)
        except (OSError, RuntimeError, ValueError) as e:
            check('the right half put back', False, f'{e}. {way_back}')


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument('--app', required=True, type=tool_arg('--app'))
    ap.add_argument('--lab', required=True, type=tool_arg('--lab'))
    ap.add_argument('--out', required=True, type=Path, help="the suite's report folder (from the repo root)")
    args = ap.parse_args()
    require_app_ok()
    require_real_keyboard()  # the real keyboard: On-call's switch only (#1528)
    check = Checks()
    cfg = temp_config('foxglove-release-art-', users_keyboard())
    with App(args.app, cfg, real_keyboard=True):
        art_cases(check, args.lab, REPO / args.out)
    check.finish()


if __name__ == '__main__':
    sys.exit(main())
