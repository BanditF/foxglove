"""No console window from a child process: every `Command::new` under crates/ and app/ sets
CREATE_NO_WINDOW (`creation_flags(0x08000000)`, or the crate's helper that does) near the call.

A test or app started without a console (a detached gate, a service) otherwise pops a visible
window for each console program it starts (`cmd /c`, `ping`, `git`, `mklink`) and steals focus.

    python scripts/check_no_console.py [--self-test]

A site passes when `creation_flags`, `CREATE_NO_WINDOW` or a call of a flagging helper (`no_window(`, `quiet(`) is in
its own statement, or on the same `let` binding within WINDOW lines and before the next `Command::new(`
(comments never count), or the (file, text) is in ALLOW with its reason.
An ALLOW entry that matches nothing fails too. Exit 0 when clean, 1 with one line per problem.
"""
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
    print('check_no_console self-test ok')


def main():
    if '--self-test' in sys.argv:
        self_test()
        return 0
    problems = scan()
    for p in problems:
        print(p)
    return 1 if problems else 0


if __name__ == '__main__':
    sys.exit(main())
