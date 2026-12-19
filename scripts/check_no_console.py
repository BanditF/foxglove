"""No console window from a child process: every `Command::new` under crates/ and app/ sets
CREATE_NO_WINDOW (`creation_flags(0x08000000)`, or the crate's helper that does) near the call.
The scripts follow the same rule (the "scripts" section below): a Python `subprocess` call passes
`creationflags=`, and a PowerShell script starts no `cmd /c` and no `Start-Process` without
`-WindowStyle Hidden` / `-NoNewWindow`. Bash scripts (merge-pr.sh) are not scanned: they run under the
gate's own console and their children inherit it.

The PowerShell tests and gate scripts follow it too (the "ps native" section below): a test starts a console
program (`& $ps`, `& $mock` for a .cmd, `git`, `python`) through ops-common.ps1's Invoke-HiddenText / Start-Hidden
(CreateNoWindow), and Start-Process always says -WindowStyle Hidden or -NoNewWindow.

A test or app started without a console (a detached gate, a service) otherwise pops a visible
window for each console program it starts (`cmd /c`, `ping`, `git`, `mklink`) and steals focus.

    python scripts/check_no_console.py [--self-test]

A site passes when `creation_flags`, `CREATE_NO_WINDOW` or a call of a flagging helper (`no_window(`, `quiet(`) is in
its own statement, or on the same `let` binding within WINDOW lines and before the next `Command::new(`
(comments never count), or the (file, text) is in ALLOW with its reason.
An ALLOW entry that matches nothing fails too. Exit 0 when clean, 1 with one line per problem.
"""
import ast
import re
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
ROOTS = ('crates', 'app')
WINDOW = 25
NEW = re.compile(r'\bCommand::new\s*\(')
FLAG = re.compile(r'creation_flags|CREATE_NO_WINDOW|\bno_window\(|\bquiet\(')

# (file, substring of the Command::new line): why no flag is needed.
SUP = 'crates/hideout-supervisor/'
JOB = 'started through Job::spawn / spawn_with, which sets CREATE_NO_WINDOW (win.rs)'
GUI = 'a Windows-subsystem program the user is meant to see: CREATE_NO_WINDOW would not apply'
ALLOW = {
    (SUP + 'src/driver.rs', 'let mut cmd = Command::new(&exe);'): JOB,
    (SUP + 'src/driver.rs', 'let mut ping = Command::new("ping");'): JOB,
    (SUP + 'src/win.rs', 'let mut cmd = Command::new("cmd");'): JOB,
    (SUP + 'src/win.rs', 'let mut cmd = Command::new("ping");'): JOB,
    (SUP + 'tests/activation_caps.rs', 'Command::new(ping)'): JOB,
    (SUP + 'tests/appcontainer.rs', 'Command::new(&exe)'): JOB,
    ('crates/hideout-workbench/src/route_comfy/setup/uv.rs', 'let mut cmd = Command::new(uv);'):
        'started through EngineJob::spawn (hideout-acp job.rs), which sets CREATE_SUSPENDED, CREATE_NO_WINDOW and below normal priority',
    ('crates/hideout-shell/src/shell.rs', 'Command::new("explorer.exe")'):
        'opens a folder in Explorer for the user: a window on purpose',
    ('crates/hostpanel/src/main.rs', 'Command::new("notepad")'): 'opens the config in Notepad for the user: a window on purpose',
    ('crates/plugin-host/src/runner.rs', 'let mut cmd = Command::new(spec.dir.join(program));'):
        'the #[cfg(not(windows))] branch; Windows starts plugins through sandbox.rs, which sets CREATE_NO_WINDOW',
    ('app/src/foxglove/app_log.rs', 'Command::new(opener)'): 'opens the log folder in Explorer for the user: a window on purpose',
    ('app/src/foxglove/knob_master.rs', 'Command::new("control.exe")'): 'opens Sound settings for the user: a window on purpose',
    ('app/src/foxglove/gpu_reset.rs', 'Command::new(exe)'): 'restarts Foxglove itself (windows_subsystem = "windows"): ' + GUI,
    ('app/src/foxglove/hub_link.rs', 'Command::new(exe)'): 'restarts Foxglove itself (windows_subsystem = "windows"): ' + GUI,
    ('app/src/foxglove/identity.rs', 'Command::new(exe)'): 'restarts Foxglove itself (windows_subsystem = "windows"): ' + GUI,
    ('app/src/foxglove/update.rs', 'Command::new(helper)'): 'the update helper is a copy of Foxglove itself: ' + GUI,
    ('app/src/foxglove/update.rs', 'Command::new(exe)'): 'restarts Foxglove itself: ' + GUI,
}


def code(line):
    return line.split('//', 1)[0]


LET = re.compile(r'\blet\s+(?:mut\s+)?(\w+)\s*=\s*(?:[\w:]*::)?Command::new\s*\(')


def check_text(rel, text):
    """Problems in one file: (rel, line number, line text) of each unflagged `Command::new`.

    The flag must be in the same statement (chained, or a helper wrapping the call), or, for a plain
    `let c = Command::new(..);`, on that same binding `c` before the next `Command::new`. Comments
    never count.
    """
    lines = [code(l) for l in text.splitlines()]
    raw = text.splitlines()
    out = []
    for i, line in enumerate(lines):
        if not NEW.search(line):
            continue
        end = next((k for k in range(i, min(i + WINDOW, len(lines))) if lines[k].rstrip().endswith(';')), i)
        if any(FLAG.search(l) for l in lines[i:end + 1]):
            continue
        m = LET.search(line)
        if m and lines[i].rstrip().endswith(';'):
            name = re.escape(m.group(1))
            near = lines[end + 1:i + WINDOW]
            stop = next((k for k, l in enumerate(near) if NEW.search(l)), len(near))
            chained = False  # inside a statement that starts with the binding: `c.args(..)` then `.creation_flags(..)`
            ok = False
            for l in near[:stop]:
                if re.match(r'\s*(?:let\s+(?:mut\s+)?\w+\s*=\s*)?' + name + r'\b', l):
                    chained = True
                if FLAG.search(l) and (chained or re.search(r'\b' + name + r'\b', l)):
                    ok = True
                    break
                if l.rstrip().endswith(';'):
                    chained = False
            if ok:
                continue
        out.append((rel, i + 1, raw[i].strip()))
    return out


def scan(repo=REPO):
    problems, used = [], set()
    for root in ROOTS:
        for p in sorted((repo / root).rglob('*.rs')):
            rel = p.relative_to(repo).as_posix()
            if '/target/' in rel:
                continue
            for rel_, n, text in check_text(rel, p.read_text(encoding='utf-8', errors='replace')):
                key = next((k for k in ALLOW if k[0] == rel_ and k[1] in text), None)
                if key:
                    used.add(key)
                else:
                    problems.append(f'{rel_}:{n}: `{text}` has no creation_flags(0x08000000) nearby '
                                    '(set CREATE_NO_WINDOW or add it to ALLOW in scripts/check_no_console.py)')
    problems += [f'ALLOW entry matches nothing: {k}' for k in ALLOW if k not in used]
    return problems


# ---- scripts: Python subprocess and PowerShell child processes ---------------------------------------
SCRIPT_ROOTS = ('scripts', 'tests')
SUBPROC = {'run', 'Popen', 'check_output', 'check_call', 'call'}
PS_CMD = re.compile(r'(?<![\w.-])cmd(?:\.exe)?"?\s+/c\b|\bbash(?:\.exe)?\s+-c\b', re.I)
PS_START = re.compile(r'\bStart-Process\b', re.I)
PS_HIDDEN = re.compile(r'-WindowStyle\s+Hidden|-NoNewWindow', re.I)
# (file, substring of the line): why a script spawn needs no flag.
WIN = 'a GUI program started on purpose (no console to hide)'
SCRIPT_ALLOW = {
    ('scripts/lab/sitting.ps1', "Start-Process -FilePath $p -ArgumentList '--tray'"): 'gives the user app back: ' + WIN,
    ('scripts/release-test.ps1', "Start-Process -FilePath $p -ArgumentList '--tray'"): 'gives the user app back: ' + WIN,
    ('scripts/lab/quiet-launch-proof.ps1', 'cmd.exe /c ping'): 'the proof itself: a console grandchild that must not show',
    ('scripts/run_limited.py', 'proc = subprocess.Popen(command, start_new_session='): "the gate's test runs, on the gate's own console (#2093)",
}


def check_py(rel, text):
    """(rel, line, text) of each `subprocess.*` call with no `creationflags=`, and each os.system/os.popen/shell=True."""
    try:
        tree = ast.parse(text)
    except SyntaxError:
        return []
    lines = text.splitlines()
    out = []
    for n in ast.walk(tree):
        if not isinstance(n, ast.Call):
            continue
        f = n.func
        base = f.value.id if isinstance(f, ast.Attribute) and isinstance(f.value, ast.Name) else ''
        bad = False
        if base == 'subprocess' and f.attr in SUBPROC:
            bad = not any(k.arg in ('creationflags', None) for k in n.keywords)
        elif base == 'os' and f.attr in ('system', 'popen'):
            bad = True
        elif any(k.arg == 'shell' and isinstance(k.value, ast.Constant) and k.value.value for k in n.keywords):
            bad = True
        if bad:
            out.append((rel, n.lineno, lines[n.lineno - 1].strip()))
    return out


def check_ps(rel, text):
    """(rel, line, text) of each `cmd /c`, `bash -c` and Start-Process without a hidden window in a PowerShell script."""
    lines = [l.split(' #', 1)[0] if not l.lstrip().startswith('#') else '' for l in text.splitlines()]
    out = []
    for i, l in enumerate(lines):
        stmt = l
        k = i
        while stmt.rstrip().endswith('`') and k + 1 < len(lines):  # a backtick continues the statement
            k += 1
            stmt += ' ' + lines[k]
        if PS_CMD.search(l) or (PS_START.search(l) and not PS_HIDDEN.search(stmt)):
            out.append((rel, i + 1, text.splitlines()[i].strip()))
    return out


def scan_scripts(repo=REPO):
    problems, used = [], set()
    for root in SCRIPT_ROOTS:
        for p in sorted((repo / root).rglob('*')):
            rel = p.relative_to(repo).as_posix()
            if p.suffix not in ('.py', '.ps1') or 'node_modules' in rel or rel == 'scripts/check_no_console.py':
                continue
            check = check_py if p.suffix == '.py' else check_ps
            for rel_, n, text in check(rel, p.read_text(encoding='utf-8', errors='replace')):
                key = next((k for k in SCRIPT_ALLOW if k[0] == rel_ and k[1] in text), None)
                if key:
                    used.add(key)
                else:
                    problems.append(f'{rel_}:{n}: `{text}` can open a console window (Python: pass creationflags='
                                    'subprocess.CREATE_NO_WINDOW; PowerShell: -WindowStyle Hidden / -NoNewWindow, no `cmd /c`; '
                                    'or add it to SCRIPT_ALLOW in scripts/check_no_console.py)')
    problems += [f'SCRIPT_ALLOW entry matches nothing: {k}' for k in SCRIPT_ALLOW if k not in used]
    return problems


# ---- ps native: console programs started by the PowerShell tests and the gate -----------------------
# Scope (a flood otherwise): the files the gate runs (scripts/check.ps1) and every
# test-*.ps1 under scripts/. The scripts those tests start (demo-up.ps1, stall-watch.ps1 ...) run in the
# windowless console the test gives them, so only their Start-Process calls are checked (check_ps, all of
# scripts/ and tests/); scripts/lab and the other tools are run by hand with a console of their own.
PS_NATIVE_FILES = ('scripts/check.ps1',)
PS_CONSOLE = r'(?:powershell|pwsh|cmd|python|py|git|cargo|node|gh)'
# `& $ps ...`, `& $mockCmd ...`, `& (Join-Path $stub 'gh.cmd') ...`, `& git ...`
PS_CALL = re.compile(r"(?:^|[;{(|,]\s*|=\s*|-(?:and|or|not)\s+\(?\s*)&\s*(?P<t>\$\w+|\([^)]*\)|'[^']*'|\"[^\"]*\"|[\w.\\:/-]+)", re.I)
PS_TARGET = re.compile(r"^\$(?:ps|pwsh|powershell|py|python|git|cargo|node|gh)$|^\$\w*(?:exe|cmd|bat|mock)$|"
                       r"^[\"'(]?(?:[\w.\\:/$ -]*[\\/])?" + PS_CONSOLE + r"(?:\.exe)?[\"')]?$|\.(?:cmd|bat)\b", re.I)
# a bare statement: `git -C $x init`, `python scripts/x.py`, `$null = powershell -File ...`
PS_BARE = re.compile(r"(?:^|[;{(|,]\s*|=\s*|-(?:and|or|not)\s+\(?\s*)" + PS_CONSOLE + r"(?:\.exe)?\s+[-\w$\"'\\(.]", re.I)
WHY_INHERIT = "runs in the gate's own PowerShell host: its console (hidden when the gate is detached) is inherited by every child"
PS_NATIVE_ALLOW = {
    ('scripts/check.ps1', ''): 'every step: ' + WHY_INHERIT,
}


def check_ps_native(rel, text):
    """(rel, line, text) of each console program started with `&` or as a bare command (Start-Process is check_ps's)."""
    raw = text.splitlines()
    lines = [l.split(' #', 1)[0] if not l.lstrip().startswith('#') else '' for l in raw]
    scoped = rel in PS_NATIVE_FILES or (rel.startswith('scripts/') and Path(rel).name.startswith('test-'))
    out = []
    for i, l in enumerate(lines):
        bad = False
        if scoped:
            m = PS_CALL.search(l)
            bad = (m and PS_TARGET.search(m.group('t'))) or PS_BARE.search(re.sub(r"'[^']*'|\"[^\"]*\"", "''", l))
        if bad:
            out.append((rel, i + 1, raw[i].strip()))
    return out


def scan_ps_native(repo=REPO):
    problems, used = [], set()
    for root in ('scripts', 'tests'):
        for p in sorted((repo / root).rglob('*.ps1')):
            rel = p.relative_to(repo).as_posix()
            if 'node_modules' in rel:
                continue
            for rel_, n, text in check_ps_native(rel, p.read_text(encoding='utf-8', errors='replace')):
                key = next((k for k in PS_NATIVE_ALLOW if k[0] == rel_ and k[1] in text), None)
                if key:
                    used.add(key)
                else:
                    problems.append(f'{rel_}:{n}: `{text}` can open a console window when the gate has none (start it with '
                                    'Invoke-HiddenText / Start-Hidden from scripts/ops/ops-common.ps1, or Start-Process '
                                    '-WindowStyle Hidden; or add it to PS_NATIVE_ALLOW in scripts/check_no_console.py with a reason)')
    problems += [f'PS_NATIVE_ALLOW entry matches nothing: {k}' for k in PS_NATIVE_ALLOW if k not in used]
    return problems


def self_test_ps():
    def n(t, rel='scripts/ops/test-x.ps1'):
        return len(check_ps_native(rel, t))
    for bad in ('$o = & $ps @common 2>&1 | Out-String', '& $mock a b', "& (Join-Path $stub 'gh.cmd') x", '& git status',
                '$null = powershell -NoProfile -File x.ps1', 'x -and (git status)', '(Join-Path (git -C a rev-parse) b)', 'f $(python a.py)', 'git -C $gm init -q', "& 'C:\\x\\python.exe' a.py"):
        assert n(bad) == 1, bad
    for good in ('$o = Invoke-HiddenText $ps $args', '$p = Start-Hidden -File $ps', "& (Join-Path $PSScriptRoot 'game-check.ps1') -Quiet",
                 '# & $ps is only a comment',                 '$ps = (Get-Command powershell).Source', 'Write-Host "run git status"', '& $Callback 1'):
        assert n(good) == 0, good
    assert n('& $ps x', 'scripts/ops/demo-up.ps1') == 0  # not a test or gate file: only Start-Process counts (check_ps)
    assert n('python a.py', 'scripts/check.ps1') == 1


def self_test():
    flagged = 'let mut c = Command::new("cmd");\nc.creation_flags(0x08000000);\n'
    bare = 'fn f() {\n    let c = Command::new("ping");\n    c.arg("x");\n}\n'
    two = 'let a = Command::new("a");\nlet b = Command::new("b");\nb.creation_flags(1);\n'
    commented = '// Command::new("x")\n'
    assert check_text('a.rs', flagged) == []
    assert len(check_text('a.rs', bare)) == 1
    assert check_text('a.rs', commented) == []
    assert [n for _, n, _ in check_text('a.rs', two)] == [1]
    other = 'let python = || {\n    let mut c = Command::new("python");\n    c.arg("-I");\n    c\n};\nlet mut g = python();\ng.creation_flags(8);\n'
    assert len(check_text('a.rs', other)) == 1  # a flag on another binding
    note = 'let mut c = Command::new("x");\n// c.creation_flags(0x08000000)\n'
    assert len(check_text('a.rs', note)) == 1  # a comment is not a flag
    chain = 'let mut c = Command::new("x");\nlet r = c\n    .arg(1)\n    .creation_flags(1)\n    .spawn();\n'
    assert check_text('a.rs', chain) == []  # chained from the binding
    sub = 'import subprocess\n'
    assert check_py('a.py', sub + "subprocess.run(['git'], creationflags=subprocess.CREATE_NO_WINDOW)\n") == []
    assert len(check_py('a.py', sub + "subprocess.run(['git'], capture_output=True)\n")) == 1
    assert len(check_py('a.py', sub + "r = subprocess.Popen(\n    ['x'],\n    text=True)\n")) == 1
    assert len(check_py('a.py', "import os\nos.system('dir')\n")) == 1
    assert check_py('a.py', sub + "subprocess.run(['x'], **kw)\n") == []  # kwargs may carry it
    assert len(check_ps('a.ps1', 'cmd /c $line\n')) == 1
    assert len(check_ps('a.ps1', '& cmd.exe /c ping x\n')) == 1
    assert check_ps('a.ps1', '# cmd /c is not used\n$x = 1\n') == []
    assert len(check_ps('a.ps1', 'Start-Process powershell -ArgumentList x\n')) == 1
    assert check_ps('a.ps1', 'Start-Process powershell -WindowStyle Hidden -PassThru\n') == []
    assert check_ps('a.ps1', 'Start-Process $ps `\n    -NoNewWindow -Wait\n') == []  # on the continued line
    self_test_ps()
    print('check_no_console self-test ok')


def main():
    if '--self-test' in sys.argv:
        self_test()
        return 0
    problems = scan() + scan_scripts()
    for p in problems:
        print(p)
    return 1 if problems else 0


if __name__ == '__main__':
    sys.exit(main())
