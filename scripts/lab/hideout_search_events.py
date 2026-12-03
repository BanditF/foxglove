r"""What the search for the app that breaks Hideout tells UI Automation (#1050, #90 X): the bar is a
region, each round change is announced once, the minute line is not announced.

Starts a lab hub in safe mode on its own hidden desktop (scripts/lab/quiet-launch.ps1), on a lab
folder with at least three modules (docs/hideout-lab.md, On-call steps). Safe mode comes from a
seeded run\hub-run.json that reads as two recent unclean closes and a third now. Then, on that
desktop: uia_tree.ps1 reads the Apps page, uia_events.ps1 subscribes to the live-region events,
presses "Find the app that breaks Hideout" and, one gap later, "It's fine", and listens past a
change of the minute line; uia_tree.ps1 reads the bar. At the end the search is stopped, the hub is
quit through its tray, and the folder's hideout.toml, run\hub-run.json and run\bisect.json are put
back as they were.

    FOXGLOVE_APP_OK=1 python scripts/lab/hideout_search_events.py --app <hideout.exe> --lab <folder>
    (exit 0 PASS, 1 FAIL, 2 BLOCKED; the last line is RESULT PASS|FAIL|BLOCKED)

Needs FOXGLOVE_APP_OK=1 (On-call). Run scripts/ops/game-check.ps1 first. The counts are of what the
hub tells UI Automation, never of what a screen reader says aloud; no named event at all is BLOCKED.
Human only: Narrator saying these, and the minutes left holding while the PC sleeps.
"""
import argparse
import json
import os
import re
import secrets
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from hideout_lab_checks import POWERSHELL, QuietHub, ps_quote  # noqa: E402
from labkit import Checks, require_app_ok, tool_arg  # noqa: E402
from uia_start import on_desktop  # noqa: E402

HERE = Path(__file__).resolve().parent
UIA, EVENTS = HERE / 'uia_tree.ps1', HERE / 'uia_events.ps1'
MIN_MODULES = 3
GAP_MS = 5000     # between the two presses
LISTEN_S = 80     # past the second press by more than a minute, so the minute line changes
FIND = 'Find the app that breaks Hideout'   # hideout-supervisor words.rs FIND_CULPRIT
FINE, STOP = "It's fine", 'Stop finding'    # bisect.rs words
REGION = 'Finding the app that breaks Hideout'
PAGE = 'Apps'
ROUND_1 = r'^Round 1 of \d+ started\. '
ROUND_2 = r'^Round 1 was fine\. Round 2 of \d+ started\. '
MINUTES = r'ends in \d+ min'
KEPT = ('hideout.toml', 'run/hub-run.json', 'run/bisect.json')


# ---- pure parts (tested window-free in scripts/test_hideout_search_events.py) --------------------------

def refusal(lab, local_appdata):
    """Why this folder is not used, or None."""
    lab = Path(lab).resolve()
    if local_appdata:
        local = Path(local_appdata).resolve()
        if lab == local or local in lab.parents:
            return 'the lab folder is below %LOCALAPPDATA%, where the user\'s hub lives'
    modules = lab / 'lab-modules'
    n = sum(1 for d in modules.iterdir() if (d / 'module.toml').is_file()) if modules.is_dir() else 0
    if n < MIN_MODULES:
        return f'{n} module(s) in lab-modules; the check needs {MIN_MODULES} (docs/hideout-lab.md, On-call steps)'
    return None


def seeded_run(now_ms):
    """run\\hub-run.json as two unclean closes and a run that never ended: the next start is the third."""
    return {'running': {'pid': 0, 'since_ms': now_ms - 30_000},
            'unclean_ms': [now_ms - 90_000, now_ms - 60_000], 'safe_mode_by_closes': False}


def keep(lab):
    """The bytes of the files the run changes (None: not there)."""
    return {rel: (Path(lab) / rel).read_bytes() if (Path(lab) / rel).is_file() else None for rel in KEPT}


def put_back(lab, kept):
    for rel, data in kept.items():
        path = Path(lab) / rel
        if data is None:
            path.unlink(missing_ok=True)
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)


def title_text():
    """The Apps page's window title, as PowerShell (the middle dot spelled out)."""
    return f"('Hideout (lab) ' + [char]0xB7 + ' {PAGE}')"


def doubled(text):
    """A PowerShell single-quoted string holding quotes of its own."""
    return "'" + text.replace("'", "''") + "'"


def tree_command(out_file):
    return (f"& {ps_quote(POWERSHELL)} -NoProfile -ExecutionPolicy Bypass -File {ps_quote(UIA)} -ProcessId {{pid}} "
            f"-ProcessName hideout -Title {title_text()} -TimeoutSec 20 -OutFile {ps_quote(out_file)}")


def events_command(out_file):
    """In-process, so the list arguments bind."""
    presses = ','.join(doubled(t) for t in (f'Hyperlink:{FIND}', f'Button:{FINE}'))
    return (f"& {ps_quote(EVENTS)} -ProcessId {{pid}} -ProcessName hideout -Title {title_text()} "
            f"-Seconds {LISTEN_S} -GapMs {GAP_MS} -Invoke {presses} -OutFile {ps_quote(out_file)}; exit $LASTEXITCODE")


def judge(code, heard, tree, said=''):
    """[(name, ok, detail, blocked)]: uia_events' exit code, its -OutFile (None: none written), the
    tree read afterwards (None: none) and uia_events' last words."""
    if heard is None:
        return [('the live-region events are recorded', False, f'uia_events exit {code}, no record: {said}', code == 3)]
    pressed = [p.get('target') for p in heard.get('pressed') or []]
    named = [e.get('name') for e in heard.get('events') or [] if e.get('name')]
    both = pressed == [f'Hyperlink:{FIND}', f'Button:{FINE}']
    res = [('Find and It\'s fine are pressed', both, f'pressed: {pressed}', not pressed),
           ('a live-region event arrives', bool(named),
            f'{len(named)} named event(s): {named[:6]}' if named else
            'none: nothing was announced, or this desktop delivers no events (look with Narrator)', not named)]
    for label, pattern in (('round 1 is announced once', ROUND_1), ('round 2 is announced once', ROUND_2)):
        hits = [n for n in named if re.search(pattern, n)]
        res.append((label, len(hits) == 1, f'matching events: {hits}', not named))
    minutes = [n for n in named if re.search(MINUTES, n)]
    res.append(('the minute line is not announced', bool(named) and not minutes, f'matching events: {minutes}', not named))
    rounds = [n for n in named if 'Round ' in n]
    twice = sorted({n for n in rounds if rounds.count(n) > 1})
    res.append(('no round text is announced twice', bool(rounds) and not twice, f'more than once: {twice}', not rounds))
    stack, groups = [tree] if tree else [], 0
    while stack:
        n = stack.pop()
        groups += n.get('role') == 'Group' and n.get('name') == REGION
        stack.extend(n.get('children') or [])
    res.append(('the bar is a named region', groups >= 1, f'{groups} Group(s) named "{REGION}"', tree is None))
    return res


# ---- the run -------------------------------------------------------------------------------------------

def load(path):
    try:
        return json.loads(Path(path).read_text(encoding='utf-8-sig'))
    except (OSError, ValueError):
        return None


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument('--app', required=True, type=tool_arg('--app'))
    ap.add_argument('--lab', required=True, type=tool_arg('--lab', kind='dir'),
                    help='a lab hub folder with at least three modules in lab-modules')
    args = ap.parse_args()
    require_app_ok()
    check = Checks()
    lab = Path(args.lab).resolve()
    why = refusal(lab, os.environ.get('LOCALAPPDATA'))
    if why:
        check('the lab folder can be used', False, why, blocked=True)
        check.finish()
    desktop = f'ql-find{secrets.token_hex(3)}'
    hub = QuietHub(args.app, lab, lab / 'shots', desktop, {}, seconds=300)
    if hub.do('state', check=False).get('ok'):
        check('no lab hub runs on this folder yet', False, 'one already answers on its pipe', blocked=True)
        check.finish()
    tree_file, events_file = lab / 'uia-search-tree.json', lab / 'uia-search-events.json'
    for f in (tree_file, events_file):
        f.unlink(missing_ok=True)
    kept = keep(lab)
    print(f'lab desktop {desktop}; to end it by hand: scripts/lab/quiet-launch.ps1 -Stop {desktop}', flush=True)
    try:
        (lab / 'run').mkdir(parents=True, exist_ok=True)
        (lab / 'run' / 'bisect.json').unlink(missing_ok=True)
        (lab / 'run' / 'hub-run.json').write_text(json.dumps(seeded_run(int(time.time() * 1000))), encoding='utf-8')
        hub.start()
        hub.show_main()
        hub.do('focus', PAGE)
        ok, state = hub.wait(lambda s: any(n.get('name') == FIND for n in s['main'].get('nodes', [])), 20)
        check('the hub starts in safe mode with the Find link', ok, f'link "{FIND}"')
        if ok:
            # The first read turns the accessibility tree on for UI Automation clients.
            env = dict(os.environ)  # require_app_ok: FOXGLOVE_APP_OK is in it
            rc, said = on_desktop(desktop, tree_command(tree_file), env, 60)
            check('uia_tree reads the lab hub', rc == 0, said[-200:], blocked=rc == 3)
            tree_file.unlink(missing_ok=True)
            if rc == 0:
                rc, said = on_desktop(desktop, events_command(events_file), env, LISTEN_S + 45)
                print(said, flush=True)
                on_desktop(desktop, tree_command(tree_file), env, 60)
                for name, passed, detail, blocked in judge(rc, load(events_file), load(tree_file), said[-300:]):
                    check(name, passed, detail, blocked=blocked and not passed)
            hub.do('click', STOP, check=False)
    except Exception as e:  # noqa: BLE001 (the folder is put back whatever happened)
        check('the run finishes', False, f'{type(e).__name__}: {e}')
    finally:
        try:
            hub.stop()
        finally:
            put_back(lab, kept)
    print('human only: Narrator saying these, and the minutes left holding while the PC sleeps (not run here)', flush=True)
    check.finish()


if __name__ == '__main__':
    main()
